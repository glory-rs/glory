use std::cell::Cell;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Wake, Waker};

use glory_core::{AccessError, Resource, ResourceState};
use glory_ui::{Widget, group, list, text, view, when, widget};

use super::*;
#[path = "presence_tests.rs"]
mod presence;

#[test]
fn empty_shell_has_an_empty_node_manifest() {
    let mut stream = stream_with(Resources::default(), Config::default(), |_, _| {
        widget(|_| Ok(()))
    })
    .unwrap();
    let shell = frame(&mut stream);
    assert_eq!(shell.initial.as_deref(), Some("[]"));
}

#[test]
fn stream_links_reject_executable_targets_and_keep_safe_shell_output() {
    use glory_render::{Change, Descriptor, LinkProps, Patch, Props};
    let mut stream = stream_with(Resources::default(), Config::default(), |_, _| {
        widget(|scope| {
            assert!(
                scope
                    .create(Descriptor::new(Props::Link(LinkProps {
                        target: "javascript:alert(1)".into(),
                        label: "bad".into()
                    })))
                    .is_err()
            );
            let id = scope.create(Descriptor::new(Props::Link(LinkProps {
                target: "/safe".into(),
                label: "Open".into(),
            })))?;
            assert!(
                scope
                    .patch(id, Patch::Target(Change::Set("data:text/html,bad".into())))
                    .is_err()
            );
            scope.patch(id, Patch::Target(Change::Set("#recovered".into())))
        })
    })
    .unwrap();
    let shell = frame(&mut stream);
    assert!(shell.body().contains("href=\"#recovered\""));
    assert!(!shell.body().contains("javascript:") && !shell.body().contains("data:text/html"));
    assert!(matches!(frame(&mut stream).kind, FrameKind::End));
}
#[path = "anchor_tests.rs"]
mod anchor;
#[path = "choice_tests.rs"]
mod choice;
#[path = "clipboard_tests.rs"]
mod clipboard;
#[path = "collapse_tests.rs"]
mod collapse;
#[path = "command_tests.rs"]
mod command;
#[path = "display_tests.rs"]
mod display;
#[path = "document_tests.rs"]
mod document;
#[path = "drag_capture_tests.rs"]
mod drag_capture;
#[path = "environment_tests.rs"]
mod environment;
#[path = "files_tests.rs"]
mod files;
#[path = "focus_scope_tests.rs"]
mod focus_scope;
#[path = "graphic_tests.rs"]
mod graphic;
#[path = "graphic_transition_tests.rs"]
mod graphic_transition;
#[path = "hints_tests.rs"]
mod hints;
#[path = "image_tests.rs"]
mod image;
#[path = "inert_tests.rs"]
mod inert;
#[path = "menu_tests.rs"]
mod menu;
#[path = "motion_tests.rs"]
mod motion;
#[path = "progress_tests.rs"]
mod progress;
#[path = "rich_tests.rs"]
mod rich;
#[path = "sheet_tests.rs"]
mod sheet;
#[path = "table_tests.rs"]
mod table;
#[path = "table_virtual_tests.rs"]
mod table_virtual;
#[path = "translation_tests.rs"]
mod translation;

#[test]
fn stream_preflight_rejects_structural_and_grouped_child_changes_before_model_or_queue_updates() {
    use glory_render::{ButtonProps, Change, Descriptor, Patch, Props, Role, TextProps};
    let mut stream = stream_with(Resources::default(), Config::default(), |_, _| {
        widget(|scope| {
            let parent = scope.create(Descriptor::new(Props::View))?;
            assert!(
                scope
                    .patch(parent, Patch::Role(Change::Set(Some(Role::Main))))
                    .is_err()
            );
            let parent_children = scope.child_in(parent)?;
            let button =
                parent_children.create(Descriptor::new(Props::Button(ButtonProps::default())))?;
            let children = scope.child_in(button)?;
            let group = children.create(Descriptor::new(Props::Group))?;
            let nested = children.child_in(group)?;
            let mut paragraph = Descriptor::new(Props::Text(TextProps::default()));
            paragraph
                .options
                .insert(glory_html::HtmlTextOptions::default().tag(glory_html::TextTag::P));
            assert_eq!(
                nested.create(paragraph),
                Err(glory_ui::Error::Render(glory_render::Error::InvalidProps(
                    "button text cannot map to an HTML paragraph"
                )))
            );
            let text = nested.create(Descriptor::new(Props::Text(TextProps {
                content: "recovered".into(),
                ..Default::default()
            })))?;
            assert_eq!(text.slot(), group.slot() + 1);
            scope.retain((parent_children, children, nested))
        })
    })
    .unwrap();
    let app = stream.app.as_ref().unwrap();
    assert_eq!(app.stats().nodes, 4);
    assert_eq!(app.stats().pending, 0);
    let shell = frame(&mut stream);
    assert!(shell.body().contains(">recovered</span>"));
    assert!(!shell.body().contains("<main"));
    let end = frame(&mut stream);
    assert!(matches!(end.kind, FrameKind::End));
}

#[test]
fn stream_renderer_obeys_the_same_target_contract_as_synchronous_ssr() {
    let runtime = RuntimeId::new();
    let renderer = Renderer::with_edits(
        runtime,
        Rc::new(RefCell::new(edits::Edits::new(128 * 1024))),
    );
    glory_render::conformance::verify(renderer, runtime, false);
}

#[test]
fn both_renderer_outputs_preserve_the_rejected_batch_prefix_and_query_watermarks() {
    use glory_render::{Change, Descriptor, NodeIds, Patch, Props, Role};
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let results = [
        Renderer::new(runtime),
        Renderer::with_edits(runtime, Rc::new(RefCell::new(edits::Edits::new(4096)))),
    ]
    .map(|mut renderer| {
        let error = renderer
            .apply(&[
                Mutation::Create {
                    id,
                    node: std::rc::Rc::new(Descriptor::new(Props::View)),
                },
                Mutation::Place {
                    id,
                    parent: None,
                    before: None,
                },
                Mutation::Patch {
                    id,
                    patch: Patch::Role(Change::Set(Some(Role::Main))),
                },
            ])
            .unwrap_err();
        assert_eq!(error.failed_at, Some(2));
        assert_eq!(error.applied.applied, 2);
        renderer.request(Query::Bounds(id), QueryToken(1)).unwrap();
        let mut inputs = Vec::new();
        renderer.drain(&mut inputs);
        assert!(matches!(
            inputs.as_slice(),
            [Input::Response {
                token: QueryToken(1),
                applied: 2,
                result: Err(glory_render::Error::Unsupported(_))
            }]
        ));
        assert_eq!(
            renderer
                .apply(&[Mutation::Patch {
                    id,
                    patch: Patch::Name(Change::Set(Some("usable".into())))
                }])
                .unwrap()
                .applied,
            3
        );
        renderer.request(Query::Focus(id), QueryToken(2)).unwrap();
        inputs.clear();
        renderer.drain(&mut inputs);
        assert!(matches!(
            inputs.as_slice(),
            [Input::Response {
                applied: 3,
                result: Err(_),
                ..
            }]
        ));
        (error, renderer.html().unwrap())
    });
    assert_eq!(results[0], results[1]);
}

#[derive(Clone, Default)]
struct Gate(Rc<RefCell<GateState>>);
#[derive(Default)]
struct GateState {
    ready: Option<Result<String, String>>,
    waker: Option<Waker>,
    polls: usize,
    drops: usize,
}
struct Waiting(Gate);
impl Future for Waiting {
    type Output = Result<String, String>;
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut gate = self.0.0.borrow_mut();
        gate.polls += 1;
        if let Some(result) = gate.ready.take() {
            Poll::Ready(result)
        } else {
            gate.waker = Some(context.waker().clone());
            Poll::Pending
        }
    }
}
impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.0.borrow_mut().drops += 1;
    }
}
impl Gate {
    fn waiting(&self) -> Waiting {
        Waiting(self.clone())
    }
    fn resolve(&self, value: Result<String, String>) {
        let waker = {
            let mut gate = self.0.borrow_mut();
            gate.ready = Some(value);
            gate.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}
fn poll(stream: &mut Stream) -> Poll<Option<Result<Frame, Error>>> {
    Pin::new(stream).poll_frame(&mut Context::from_waker(Waker::noop()))
}
fn frame(stream: &mut Stream) -> Frame {
    match poll(stream) {
        Poll::Ready(Some(Ok(frame))) => frame,
        other => panic!("expected frame: {other:?}"),
    }
}
fn label(state: &ResourceState<u64, String, String>) -> String {
    match state {
        ResourceState::Ready { value, .. } => value.to_string(),
        ResourceState::Failed { error, .. } => error.to_string(),
        _ => "pending".into(),
    }
}
fn ui(scope: &Scope, resources: &Resources, a: Gate, b: Gate) -> impl Widget + use<> {
    let a = resources
        .bind(scope.owner(), "a", "v1", || 1_u64, move |_| a.waiting())
        .unwrap();
    let b = resources
        .bind(scope.owner(), "b", "v1", || 2_u64, move |_| b.waiting())
        .unwrap();
    let ready = |resource: Resource<u64, String, String>| {
        resource.map(|state| matches!(state, ResourceState::Ready { .. }))
    };
    view().fill((
        when(ready(a), move || group().fill(text().content(a.map(label))))
            .otherwise(|| group().fill(text().content("waiting a"))),
        when(ready(b), move || group().fill(text().content(b.map(label))))
            .otherwise(|| group().fill(text().content("waiting b"))),
    ))
}

#[test]
fn shell_precedes_loader_polling_and_backpressure_stops_execution() {
    let a = Gate::default();
    let b = Gate::default();
    let resources = Resources::default();
    let mut stream = stream_with(resources.clone(), Config::default(), |scope, resources| {
        ui(scope, resources, a.clone(), b.clone())
    })
    .unwrap();
    assert_eq!(a.0.borrow().polls, 0);
    assert_eq!(b.0.borrow().polls, 0);
    let shell = frame(&mut stream);
    assert!(shell.body().starts_with("<!--gly:stream:2-->"));
    assert_eq!(shell.kind(), FrameKind::Shell);
    assert!(shell.body().contains("waiting a"));
    assert_eq!(a.0.borrow().polls, 0);
    assert!(poll(&mut stream).is_pending()); // Only demand starts the loaders.
    assert_eq!(a.0.borrow().polls, 1);
    assert_eq!(b.0.borrow().polls, 1);
    b.resolve(Ok("second first".into()));
    // I/O completion can wake, but no queued HTML producer renders ahead.
    assert_eq!(b.0.borrow().polls, 1);
    assert_eq!(stream.stats().frames, 1);
    let patch_b = frame(&mut stream);
    assert_eq!(patch_b.kind(), FrameKind::Patch);
    assert!(patch_b.body().contains("second first"));
    assert!(!patch_b.body().contains("waiting a"));
    assert_eq!(a.0.borrow().polls, 1);
    a.resolve(Ok("first last".into()));
    let patch_a = frame(&mut stream);
    assert!(patch_a.body().contains("first last"));
    assert_eq!(patch_a.sequence(), 2);
    let end = frame(&mut stream);
    assert_eq!(end.kind(), FrameKind::End);
    assert_eq!(end.sequence(), 3);
    let data: serde_json::Value = serde_json::from_str(end.body()).unwrap();
    assert_eq!(data["html_version"], glory_html::FORMAT_VERSION);
    assert_eq!(data["resources"]["records"].as_array().unwrap().len(), 2);
    let keys: std::collections::BTreeSet<_> = data["rekey"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| pair[1].as_str().unwrap().parse::<u64>().unwrap())
        .collect();
    assert_eq!(keys.len(), data["rekey"].as_array().unwrap().len());
    assert_eq!(
        keys.into_iter().collect::<Vec<_>>(),
        (0..data["rekey"].as_array().unwrap().len() as u64).collect::<Vec<_>>()
    );
    assert!(matches!(poll(&mut stream), Poll::Ready(None)));
    assert!(resources.is_empty());
    assert_eq!(stream.stats().tasks, 0);
    assert_eq!(stream.stats().nodes, 0);
}

#[test]
fn dropping_or_cancelling_a_pending_body_releases_futures_and_publication_rights() {
    let gate = Gate::default();
    let resources = Resources::default();
    let handle = Rc::new(Cell::new(None));
    let mut stream = stream_with(resources.clone(), Config::default(), |scope, resources| {
        let g = gate.clone();
        let resource = resources
            .bind(scope.owner(), "r", "v1", || 1_u64, move |_| g.waiting())
            .unwrap();
        handle.set(Some(resource));
        text().content(resource.map(label))
    })
    .unwrap();
    frame(&mut stream);
    assert!(poll(&mut stream).is_pending());
    let late = gate.0.borrow().waker.clone().unwrap();
    stream.cancel();
    assert_eq!(gate.0.borrow().drops, 1);
    assert!(resources.is_empty());
    assert!(matches!(
        handle.get().unwrap().try_get(),
        Err(AccessError::Disposed | AccessError::RuntimeGone)
    ));
    late.wake();
    assert!(matches!(poll(&mut stream), Poll::Ready(None)));
    let g = gate.clone();
    let stream = stream_with(resources.clone(), Config::default(), |scope, _| {
        scope
            .spawn(async move {
                let _ = g.waiting().await;
            })
            .unwrap();
        text().content("new body")
    })
    .unwrap();
    // This independent body has not polled its loader; dropping still removes
    // its queued task and invalidates all UI lifetime, without running it.
    assert_eq!(stream.stats().tasks, 1);
    drop(stream);
    assert!(resources.is_empty());
}

#[derive(Default)]
struct Observer(AtomicUsize);
impl Wake for Observer {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
#[test]
fn external_thread_wakes_local_request_without_crossing_ui_state() {
    let gate = Gate::default();
    let g = gate.clone();
    let mut stream = stream_with(Resources::default(), Config::default(), |scope, _| {
        let resource = scope.resource(|| 1_u64, move |_| g.waiting());
        text().content(resource.map(label))
    })
    .unwrap();
    frame(&mut stream);
    let observer = Arc::new(Observer::default());
    let waker = Waker::from(observer.clone());
    assert!(
        Pin::new(&mut stream)
            .poll_frame(&mut Context::from_waker(&waker))
            .is_pending()
    );
    let task_waker = {
        let mut gate = gate.0.borrow_mut();
        gate.ready = Some(Ok("thread woke".into()));
        gate.waker.take().unwrap()
    };
    std::thread::spawn(move || task_waker.wake())
        .join()
        .unwrap();
    assert!(observer.0.load(Ordering::SeqCst) > 0);
    assert!(frame(&mut stream).body().contains("thread woke"));
    assert_eq!(frame(&mut stream).kind(), FrameKind::End);
}

#[test]
fn per_tick_budget_preserves_dirty_commits_and_fairly_polls_other_tasks() {
    let mut stream = stream_with(
        Resources::default(),
        Config {
            polls_per_tick: 1,
            ..Config::default()
        },
        |scope, _| {
            let count = scope.cage(0);
            scope
                .spawn(async move {
                    count.revise(|count| *count = 1);
                    std::future::pending::<()>().await;
                })
                .unwrap();
            text().content(count.map(|n| n.to_string()))
        },
    )
    .unwrap();
    frame(&mut stream);
    assert!(poll(&mut stream).is_pending());
    assert!(frame(&mut stream).body().contains("\"value\":\"1\""));
    stream.cancel();
    let mut stream = stream_with(
        Resources::default(),
        Config {
            polls_per_tick: 1,
            ..Config::default()
        },
        |scope, _| {
            scope
                .spawn(std::future::poll_fn(|context| {
                    context.waker().wake_by_ref();
                    Poll::<()>::Pending
                }))
                .unwrap();
            let source =
                scope.resource(|| 1_u64, |_| async { Ok::<_, String>("other task".into()) });
            text().content(source.map(label))
        },
    )
    .unwrap();
    frame(&mut stream);
    let mut found = false;
    for _ in 0..10 {
        if let Poll::Ready(Some(Ok(next))) = poll(&mut stream) {
            found |= next.body().contains("other task");
            break;
        }
    }
    assert!(found, "self-waking producer must not starve another task");
}

#[test]
fn bounded_frames_report_errors_and_release_the_whole_request() {
    let resources = Resources::default();
    let a = Gate::default();
    let b = Gate::default();
    let mut stream = stream_with(
        resources.clone(),
        Config {
            chunk_bytes: 8192,
            ..Config::default()
        },
        |scope, resources| ui(scope, resources, a.clone(), b.clone()),
    )
    .unwrap();
    frame(&mut stream);
    assert!(poll(&mut stream).is_pending());
    a.resolve(Ok("x".repeat(32000)));
    assert!(matches!(poll(&mut stream), Poll::Ready(Some(Err(_)))));
    assert!(resources.is_empty());
    assert_eq!(stream.stats().tasks, 0);
    assert_eq!(b.0.borrow().drops, 1);
    assert!(matches!(poll(&mut stream), Poll::Ready(None)));
    let resources = Resources::default();
    let a = Gate::default();
    let b = Gate::default();
    let result = stream_with(
        resources.clone(),
        Config {
            chunk_bytes: 1,
            ..Config::default()
        },
        |scope, resources| ui(scope, resources, a, b),
    );
    assert!(matches!(result, Err(Error::Limit("shell bytes"))));
    assert!(resources.is_empty());
}

#[test]
fn huge_list_shell_and_owned_requests_remain_window_bounded() {
    let resources = Resources::default();
    let gate = Gate::default();
    let reads = Rc::new(Cell::new(0));
    let mut stream = stream_with(resources.clone(), Config::default(), |_, resources| {
        let reads = reads.clone();
        let resources = resources.clone();
        let gate = gate.clone();
        list(
            100_000_000_usize,
            move |index| {
                reads.set(reads.get() + 1);
                index
            },
            move |_, key| {
                let resources = resources.clone();
                let gate = gate.clone();
                widget(move |scope| {
                    let gate = gate.clone();
                    let data = resources
                        .bind(
                            scope.owner(),
                            &format!("row/{key}"),
                            "v1",
                            move || key as u64,
                            move |_| gate.waiting(),
                        )
                        .unwrap();
                    text().content(data.map(label)).show_in(scope)?;
                    Ok(())
                })
            },
        )
        .height(600.0)
        .row_height(24.0)
        .overscan(4)
    })
    .unwrap();
    let shell = frame(&mut stream);
    assert!(shell.body().len() < 30_000);
    assert!(reads.get() <= 34);
    assert!(resources.len() <= 34);
    assert_eq!(resources.len(), stream.stats().tasks);
    assert!(stream.stats().nodes < 75);
    assert!(poll(&mut stream).is_pending());
    let polled = gate.0.borrow().polls;
    assert!(polled <= 34);
    assert!(poll(&mut stream).is_pending());
    assert_eq!(gate.0.borrow().polls, polled);
    drop(stream);
    assert!(resources.is_empty());
    assert_eq!(gate.0.borrow().drops, polled);
}

#[test]
fn html_frames_describe_hidden_nodes_and_escape_the_complete_data_block() {
    let mut stream = stream_with(Resources::default(), Config::default(), |_, _| {
        view().fill((
            text().content("visible"),
            widget(|scope| {
                let hidden = group()
                    .fill(text().content("</script><script>bad()</script>"))
                    .mount(scope)?;
                hidden.suspend()?;
                scope.retain(hidden)
            }),
        ))
    })
    .unwrap();
    let shell = frame(&mut stream);
    let initial: serde_json::Value = serde_json::from_str(shell.initial.as_ref().unwrap()).unwrap();
    assert!(
        initial
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["suspended"] == true)
    );
    assert!(!shell.body().contains("bad()"));
    let bootstrap = Bootstrap {
        root_id: "app\"&".into(),
        data_id: "data".into(),
        script_url: "/stream.js".into(),
        nonce: Some("nonce\"&".into()),
    };
    let html = shell.to_html(&bootstrap).unwrap();
    assert!(
        bootstrap
            .head_script()
            .unwrap()
            .contains("nonce=\"nonce&quot;&amp;\"")
    );
    assert!(!html.contains("</script><script>bad()"));
    assert!(html.contains("\\u003c/script\\u003e"));
    assert!(html.contains("id=\"app&quot;&amp;\""));
    assert!(html.contains("nonce=\"nonce&quot;&amp;\""));
    assert_eq!(html.matches("<script ").count(), 2);
    assert!(
        shell
            .to_html(&Bootstrap {
                root_id: "same".into(),
                data_id: "same".into(),
                ..bootstrap
            })
            .is_err()
    );
}

#[test]
fn html_escaping_expansion_obeys_the_transport_frame_limit() {
    let mut stream = stream_with(
        Resources::default(),
        Config {
            chunk_bytes: 1024,
            ..Config::default()
        },
        |_, _| text().content("<".repeat(100)),
    )
    .unwrap();
    let shell = frame(&mut stream);
    assert!(matches!(
        shell.to_html(&Bootstrap {
            root_id: "app".into(),
            data_id: "data".into(),
            script_url: "/stream.js".into(),
            nonce: None
        }),
        Err(Error::Limit("HTML frame bytes"))
    ));
}

#[test]
fn standing_background_tasks_do_not_block_stream_end_and_clean_up_on_completion() {
    use std::rc::Rc;

    let fg_gate = Rc::new(Cell::new(false));
    let fg_waker: Rc<std::cell::RefCell<Option<Waker>>> = Rc::default();
    let bg_started = Rc::new(Cell::new(false));
    let bg_dropped = Rc::new(Cell::new(false));
    let bg_cancelled = Rc::new(Cell::new(false));

    let gate = fg_gate.clone();
    let waker_slot = fg_waker.clone();
    let started = bg_started.clone();
    let dropped = bg_dropped.clone();
    let cancelled = bg_cancelled.clone();

    let mut stream = stream_with(Resources::default(), Config::default(), move |scope, _| {
        let status = scope.cage(String::from("shell"));
        let data = scope.cage(String::from("loading"));

        // Foreground data task: must block `End` until it completes.
        let data_writer = data;
        scope
            .spawn(async move {
                std::future::poll_fn(|cx| {
                    if gate.get() {
                        Poll::Ready(())
                    } else {
                        *waker_slot.borrow_mut() = Some(cx.waker().clone());
                        Poll::Pending
                    }
                })
                .await;
                data_writer.revise(|value| *value = "loaded".into());
            })
            .unwrap();

        // Standing background future: runs initial setup, then parks forever.
        struct DropGuard(Rc<Cell<bool>>);
        impl Drop for DropGuard {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let status_writer = status;
        scope
            .spawn_background(async move {
                let _guard = DropGuard(dropped);
                started.set(true);
                status_writer.revise(|value| *value = "listening".into());
                std::future::pending::<()>().await;
            })
            .unwrap();

        // Standing manual background task handle: must cancel on stream close.
        let manual = scope.background_task();
        manual
            .on_cancel(move || {
                cancelled.set(true);
            })
            .unwrap();
        manual.detach();

        group().fill((text().content(status), text().content(data)))
    })
    .unwrap();

    // 1. Initial shell frame.
    let shell = frame(&mut stream);
    assert_eq!(shell.kind, FrameKind::Shell);
    assert!(shell.body().contains("shell") && shell.body().contains("loading"));

    // 2. Background task's initial poll publishes "listening", producing a Patch, while the pending
    //    foreground task keeps the stream open (`Poll::Pending`).
    let bg_patch = frame(&mut stream);
    assert_eq!(bg_patch.kind, FrameKind::Patch);
    assert!(bg_patch.body().contains("listening"));
    assert!(bg_started.get());
    assert!(!bg_dropped.get() && !bg_cancelled.get());

    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    assert!(matches!(
        Pin::new(&mut stream).poll_frame(&mut cx),
        Poll::Pending
    ));

    // 3. Complete the foreground task: its Patch flushes, and then `End` arrives immediately
    //    without waiting for the parked background tasks, dropping and cancelling them cleanly.
    fg_gate.set(true);
    fg_waker.borrow_mut().take().unwrap().wake();

    let fg_patch = frame(&mut stream);
    assert_eq!(fg_patch.kind, FrameKind::Patch);
    assert!(fg_patch.body().contains("loaded"));

    let end = frame(&mut stream);
    assert_eq!(end.kind, FrameKind::End);
    assert!(
        bg_dropped.get(),
        "parked background future must be dropped on End"
    );
    assert!(
        bg_cancelled.get(),
        "detached background_task must cancel on End"
    );
}

#[test]
fn background_tasks_parking_on_exact_poll_budget_still_emit_end() {
    for (polls_per_tick, count) in [(1, 1), (1, 3), (2, 2)] {
        let polled = Rc::new(Cell::new(0usize));
        let counter = polled.clone();
        let mut stream = stream_with(
            Resources::default(),
            Config {
                polls_per_tick,
                ..Config::default()
            },
            move |scope, _| {
                for _ in 0..count {
                    let counter = counter.clone();
                    scope
                        .spawn_background(async move {
                            counter.set(counter.get() + 1);
                            std::future::pending::<()>().await;
                        })
                        .unwrap();
                }
                text().content("budget")
            },
        )
        .unwrap();

        let shell = frame(&mut stream);
        assert_eq!(shell.kind, FrameKind::Shell);

        // Drive with a real wake flag so multi-tick budgets also verify wake_by_ref.
        let woke = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        struct WakeFlag(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl std::task::Wake for WakeFlag {
            fn wake(self: std::sync::Arc<Self>) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            fn wake_by_ref(self: &std::sync::Arc<Self>) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let waker = Waker::from(std::sync::Arc::new(WakeFlag(woke.clone())));
        let mut cx = Context::from_waker(&waker);

        let mut ticks = 0;
        let end = loop {
            assert!(
                woke.swap(false, std::sync::atomic::Ordering::SeqCst),
                "stream returned Pending without waking consumer at polls_per_tick={polls_per_tick}, count={count}"
            );
            ticks += 1;
            assert!(ticks <= count + 2);
            match Pin::new(&mut stream).poll_frame(&mut cx) {
                Poll::Ready(Some(Ok(frame))) => break frame,
                Poll::Ready(other) => panic!("unexpected stream frame: {other:?}"),
                Poll::Pending => continue,
            }
        };
        assert_eq!(end.kind, FrameKind::End);
        assert_eq!(polled.get(), count);
    }
}

#[path = "select_tests.rs"]
mod select;

#[test]
fn html_budget_counts_the_final_escaped_block_exactly() {
    let mut stream = stream_with(Resources::default(), Config::default(), |_, _| {
        text().content("<&>".repeat(100))
    })
    .unwrap();
    let bootstrap = Bootstrap {
        root_id: "app".into(),
        data_id: "meta</script>".into(),
        script_url: "/a&b".into(),
        nonce: Some("n&".into()),
    };
    for frame in [frame(&mut stream), frame(&mut stream)] {
        let block = frame.to_html(&bootstrap).unwrap();
        assert_eq!(block.matches("</script>").count(), 2);
        assert_eq!(block.matches("n&amp;").count(), 2);
        assert!(block.contains("/a&amp;b"));
        assert_eq!(
            frame.to_html_with_limit(&bootstrap, block.len()).unwrap(),
            block
        );
        assert!(
            frame
                .to_html_with_limit(&bootstrap, block.len() - 1)
                .is_err()
        );
    }
}
