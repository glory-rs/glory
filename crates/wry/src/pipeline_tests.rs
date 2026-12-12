use glory_render::*;
use serde_json::{Value, json};

use crate::{
    BatchSlot, DEFAULT_PIPELINE_BATCHES, DEFAULT_PULL_THRESHOLD_BYTES, MAX_PIPELINE_BATCHES,
    Outbound, Renderer, protocol,
};

fn send_ready(renderer: &Renderer) {
    let msg = json!({
        "v": protocol::VERSION,
        "session": renderer.session(),
        "type": "ready",
    })
    .to_string();
    assert!(renderer.receive(&msg).unwrap());
}

fn send_ack(renderer: &Renderer, seq: u64) -> Result<bool, Error> {
    let msg = json!({
        "v": protocol::VERSION,
        "session": renderer.session(),
        "type": "ack",
        "sequence": seq.to_string(),
    })
    .to_string();
    renderer.receive(&msg)
}

#[test]
fn shell_pipeline_defaults_preserve_explicit_depths() {
    let renderer = Renderer::new(RuntimeId::new());
    assert_eq!(renderer.outbound_pipeline(), 1);
    renderer.use_shell_pipeline_default().unwrap();
    assert_eq!(renderer.outbound_pipeline(), DEFAULT_PIPELINE_BATCHES);

    for depth in [1, MAX_PIPELINE_BATCHES] {
        let renderer = Renderer::new(RuntimeId::new());
        renderer.set_outbound_pipeline(depth).unwrap();
        renderer.use_shell_pipeline_default().unwrap();
        assert_eq!(renderer.outbound_pipeline(), depth);
    }
}

#[test]
fn pipelined_batches_stream_within_window_enforce_fifo_acks_and_share_byte_budget() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let node = ids.allocate();
    let mut renderer = Renderer::new(runtime);

    assert!(renderer.set_outbound_pipeline(0).is_err());
    assert!(
        renderer
            .set_outbound_pipeline(MAX_PIPELINE_BATCHES + 1)
            .is_err()
    );
    renderer
        .set_outbound_pipeline(DEFAULT_PIPELINE_BATCHES)
        .unwrap();
    assert_eq!(renderer.outbound_pipeline(), DEFAULT_PIPELINE_BATCHES);

    renderer
        .apply(&[
            Mutation::Create {
                id: node,
                node: std::rc::Rc::new(Descriptor::new(Props::Text(TextProps {
                    content: "step-0".into(),
                    ..Default::default()
                }))),
            },
            Mutation::Place {
                id: node,
                parent: None,
                before: None,
            },
        ])
        .unwrap();

    send_ready(&renderer);
    let mut dispatched = Vec::new();
    dispatched.push(
        renderer
            .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
            .unwrap()
            .unwrap(),
    );

    for step in 1..=DEFAULT_PIPELINE_BATCHES {
        renderer
            .apply(&[Mutation::Patch {
                id: node,
                patch: Patch::Text(Change::Set(format!("step-{step}"))),
            }])
            .unwrap();
        if step < DEFAULT_PIPELINE_BATCHES {
            dispatched.push(
                renderer
                    .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
                    .unwrap()
                    .expect("pipeline window has capacity"),
            );
        } else {
            // 4 batches (1..=4) are already in flight; step 4 waits until seq 1 is acknowledged.
            assert_eq!(renderer.in_flight_batches(), DEFAULT_PIPELINE_BATCHES);
            assert!(
                renderer
                    .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
                    .unwrap()
                    .is_none()
            );
        }
    }

    // Out-of-order acknowledgement is rejected without losing the FIFO flight queue.
    assert!(send_ack(&renderer, 2).is_err());
    assert_eq!(renderer.in_flight_batches(), DEFAULT_PIPELINE_BATCHES);

    // Acknowledge seq 1 -> frees one pipeline slot for step 4 (seq 5).
    send_ack(&renderer, 1).unwrap();
    assert_eq!(renderer.in_flight_batches(), DEFAULT_PIPELINE_BATCHES - 1);
    let fifth = renderer
        .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
        .unwrap()
        .expect("freed slot dispatches queued batch");
    if let Outbound::Inline(script) = fifth {
        let json_str = script
            .strip_prefix("window.__gloryWryReceive(")
            .unwrap()
            .strip_suffix(");")
            .unwrap();
        let parsed: Value = serde_json::from_str(json_str).unwrap();
        assert_eq!(parsed["sequence"], "5");
    } else {
        panic!("expected inline batch");
    }

    for seq in 2..=5 {
        send_ack(&renderer, seq).unwrap();
    }
    assert!(!renderer.in_flight());
    assert_eq!(renderer.in_flight_batches(), 0);
}

#[test]
fn batch_slot_stages_multiple_pipelined_pull_payloads_and_isolates_sessions() {
    let slot = BatchSlot::new();
    slot.store("wry.1".into(), 1, b"{\"seq\":1}".to_vec())
        .unwrap();
    slot.store("wry.1".into(), 2, b"{\"seq\":2}".to_vec())
        .unwrap();
    slot.store("wry.1".into(), 3, b"{\"seq\":3}".to_vec())
        .unwrap();

    assert_eq!(slot.take_for_query(Some("session=wry.2&seq=1")), Err(403));
    assert_eq!(slot.take_for_query(Some("session=wry.1&seq=9")), Err(409));

    // Concurrent custom-protocol requests may arrive out of order while JS chains execution.
    assert_eq!(
        slot.take_for_query(Some("session=wry.1&seq=2")).unwrap(),
        b"{\"seq\":2}"
    );
    assert_eq!(slot.take_for_query(Some("session=wry.1&seq=2")), Err(409));
    assert_eq!(
        slot.take_for_query(Some("session=wry.1&seq=1")).unwrap(),
        b"{\"seq\":1}"
    );
    assert_eq!(
        slot.take_for_query(Some("session=wry.1&seq=3")).unwrap(),
        b"{\"seq\":3}"
    );
    assert_eq!(slot.take_for_query(Some("session=wry.1&seq=3")), Err(404));
}

#[test]
fn pipelined_in_flight_bytes_count_against_total_pending_command_budget() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let a = ids.allocate();
    let b = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    renderer.set_outbound_pipeline(4).unwrap();
    send_ready(&renderer);

    let chunk = "a".repeat(protocol::MAX_PENDING_BYTES / 2 + 64 * 1024);
    renderer
        .apply(&[Mutation::Create {
            id: a,
            node: std::rc::Rc::new(Descriptor::new(Props::Text(TextProps {
                content: chunk.clone(),
                ..Default::default()
            }))),
        }])
        .unwrap();
    let first = renderer
        .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
        .unwrap()
        .unwrap();
    assert!(matches!(first, Outbound::Pull { sequence: 1, .. }));

    // While batch 1 (>4 MiB) remains unacknowledged, queueing another >4 MiB batch exceeds 8 MiB.
    assert!(
        renderer
            .apply(&[Mutation::Create {
                id: b,
                node: std::rc::Rc::new(Descriptor::new(Props::Text(TextProps {
                    content: chunk,
                    ..Default::default()
                }))),
            }])
            .is_err()
    );
}

#[test]
fn a_full_pull_window_preserves_every_advertised_batch() {
    let slot = BatchSlot::new();
    let stage = |n: usize| slot.store("wry.1".into(), n as u64, n.to_string().into_bytes());
    for n in 1..=MAX_PIPELINE_BATCHES {
        stage(n).unwrap();
    }
    stage(1).unwrap();
    assert!(slot.store("wry.1".into(), 1, b"changed".to_vec()).is_err());
    assert!(stage(MAX_PIPELINE_BATCHES + 1).is_err());
    for n in (1..=MAX_PIPELINE_BATCHES).rev() {
        let query = format!("session=wry.1&seq={n}");
        assert_eq!(
            slot.take_for_query(Some(&query)).unwrap(),
            n.to_string().into_bytes()
        );
    }
    stage(MAX_PIPELINE_BATCHES + 1).unwrap();
    slot.store("wry.2".into(), 1, vec![42]).unwrap();
    assert_eq!(slot.take_for_query(Some("session=wry.1&seq=1")), Err(403));
    assert_eq!(
        slot.take_for_query(Some("session=wry.2&seq=1")),
        Ok(vec![42])
    );
}
