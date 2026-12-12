use super::*;

fn message(renderer: &Renderer, payload: Value) -> String {
    let mut value = json!({"v":protocol::VERSION,"session":renderer.session()});
    value
        .as_object_mut()
        .unwrap()
        .extend(payload.as_object().unwrap().clone());
    value.to_string()
}
fn ready(renderer: &Renderer) {
    renderer
        .receive(&message(renderer, json!({"type":"ready"})))
        .unwrap();
}
#[test]
fn local_media_requires_explicit_host_opt_in_and_exact_local_paths() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(&mut renderer, id, Props::View);
    let media = || LocalMedia {
        kind: MediaKind::Audio,
        path: "/media/opaque",
        title: "Owned attachment",
    };
    assert!(renderer.set_local_media(id, Some(media())).is_err());
    renderer.enable_local_media();
    for path in [
        "https://example.org/file",
        "file:///private/a",
        "//host/file",
        "/a/../b",
        "/a?token=x",
        "/%2e%2e/a",
    ] {
        assert!(
            renderer
                .set_local_media(id, Some(LocalMedia { path, ..media() }))
                .is_err()
        );
    }
    renderer.set_local_media(id, Some(media())).unwrap();
    ready(&renderer);
    let value = batch(&renderer);
    assert_eq!(
        value["commands"].as_array().unwrap().last().unwrap()["op"],
        "local_media"
    );
    renderer.close();
    assert!(renderer.set_local_media(id, None).is_err());
}
fn batch(renderer: &Renderer) -> Value {
    let script = renderer.take_script().unwrap().unwrap();
    serde_json::from_str(
        script
            .strip_prefix("window.__gloryWryReceive(")
            .unwrap()
            .strip_suffix(");")
            .unwrap(),
    )
    .unwrap()
}
fn ack(renderer: &Renderer, value: &Value) {
    renderer
        .receive(&message(
            renderer,
            json!({"type":"ack","sequence":value["sequence"]}),
        ))
        .unwrap();
}
#[test]
fn author_styles_follow_document_order_without_rebuilding_or_parsing_markup() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(
        &mut renderer,
        id,
        Props::Text(TextProps {
            content: "retained".into(),
            ..Default::default()
        }),
    );
    let css = ".theme { color: #123456; } /* </style><script>literal</script> */";
    renderer.set_author_css(css).unwrap();
    assert!(renderer.take_script().unwrap().is_none());
    ready(&renderer);
    let first = batch(&renderer);
    assert_eq!(first["commands"][0]["op"], "create");
    assert_eq!(first["commands"][2], json!({"op":"css","value":css}));
    renderer
        .set_author_css(".theme { color: #abcdef }")
        .unwrap();
    assert!(renderer.take_script().unwrap().is_none());
    ack(&renderer, &first);
    let second = batch(&renderer);
    assert_eq!(second["commands"].as_array().unwrap().len(), 1);
    assert_eq!(second["commands"][0]["op"], "css");
    // A rejected oversized declaration does not poison the renderer or enqueue a prefix.
    assert!(
        renderer
            .set_author_css(&"x".repeat(1024 * 1024 + 1))
            .is_err()
    );
    ack(&renderer, &second);
    assert!(renderer.take_script().unwrap().is_none());
    renderer.set_author_css("").unwrap();
    assert_eq!(batch(&renderer)["commands"][0]["value"], "");
}
fn create(renderer: &mut Renderer, id: NodeId, props: Props) -> Receipt {
    renderer
        .apply(&[
            Mutation::Create {
                id,
                node: std::rc::Rc::new(Descriptor::new(props)),
            },
            Mutation::Place {
                id,
                parent: None,
                before: None,
            },
        ])
        .unwrap()
}
#[test]
fn batches_wait_for_ready_and_ack_and_never_serialize_full_snapshots() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(
        &mut renderer,
        id,
        Props::Text(TextProps {
            content: "</script>中文\u{2028}".into(),
            ..Default::default()
        }),
    );
    assert!(renderer.take_script().unwrap().is_none());
    ready(&renderer);
    let first = batch(&renderer);
    assert_eq!(first["commands"][0]["op"], "create");
    assert_eq!(
        first["commands"][0]["shape"]["pieces"][1]["kind"]["text"],
        "</script>中文\u{2028}"
    );
    renderer
        .apply(&[Mutation::Patch {
            id,
            patch: Patch::Text(Change::Set("next".into())),
        }])
        .unwrap();
    assert!(renderer.take_script().unwrap().is_none());
    ack(&renderer, &first);
    let second = batch(&renderer);
    assert_eq!(second["commands"].as_array().unwrap().len(), 1);
    assert_eq!(second["commands"][0]["op"], "patch");
    assert!(second["commands"][0].get("shape").is_none());
    assert!(
        renderer
            .receive(&message(
                &renderer,
                json!({"type":"ack","sequence":first["sequence"]})
            ))
            .is_err()
    );
}
#[test]
fn query_replies_keep_original_barriers_and_complete_once() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    let first = create(&mut renderer, id, Props::Input(InputProps::default()));
    renderer
        .request(Query::Focus(id), QueryToken(u64::MAX))
        .unwrap();
    renderer
        .apply(&[Mutation::Patch {
            id,
            patch: Patch::Name(Change::Set(Some("new".into()))),
        }])
        .unwrap();
    let reply = message(
        &renderer,
        json!({"type":"response","token":u64::MAX.to_string(),"value":true}),
    );
    assert!(renderer.receive(&reply).unwrap());
    assert!(!renderer.receive(&reply).unwrap());
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert_eq!(
        inputs,
        vec![Input::Response {
            token: QueryToken(u64::MAX),
            applied: first.applied,
            result: Ok(QueryValue::Focus(true))
        }]
    );
    renderer.request(Query::Bounds(id), QueryToken(5)).unwrap();
    renderer
        .receive(&message(
            &renderer,
            json!({"type":"response","token":"5","value":{"x":0,"y":0,"width":-1,"height":2}}),
        ))
        .unwrap();
    renderer.drain(&mut inputs);
    assert!(matches!(
        inputs.last(),
        Some(Input::Response {
            result: Err(Error::InvalidResponse(_)),
            ..
        })
    ));
}
#[test]
fn disposal_releases_waiters_and_recycled_nodes_reject_old_events() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let old = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(&mut renderer, old, Props::Button(ButtonProps::default()));
    renderer.request(Query::Bounds(old), QueryToken(7)).unwrap();
    renderer.apply(&[Mutation::Dispose { id: old }]).unwrap();
    ids.release(old);
    let next = ids.allocate();
    assert_eq!(old.slot(), next.slot());
    create(&mut renderer, next, Props::Button(ButtonProps::default()));
    assert!(
        !renderer
            .receive(&message(
                &renderer,
                json!({"type":"event","node":protocol::id(old),"event":{"kind":"activate"}})
            ))
            .unwrap()
    );
    assert!(
        !renderer
            .receive(&message(
                &renderer,
                json!({"type":"response","token":"7","value":null})
            ))
            .unwrap()
    );
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert_eq!(inputs.len(), 1);
    assert!(matches!(inputs[0],Input::Response{result:Err(Error::NodeGone(node)),..} if node==old));
    assert!(renderer.0.borrow().pending.is_empty());
}
#[test]
fn escaped_large_editor_snapshots_fit_the_same_bounded_native_and_script_transport() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(&mut renderer, id, Props::Input(InputProps::default()));
    let text = "\\".repeat(512 * 1024);
    let encoded = message(
        &renderer,
        json!({"type":"event","node":protocol::id(id),"event":{"kind":"value","value":text,"revision":"0","composing":false}}),
    );
    assert!(encoded.len() > 1024 * 1024);
    assert!(encoded.len() < protocol::MAX_IPC_BYTES);
    assert!(renderer.receive(&encoded).unwrap());
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert!(
        matches!(&inputs[0],Input::Event{event:Event::ValueChanged{value,..},..} if value==&text)
    );
    assert!(
        renderer
            .initialization_script()
            .contains(&format!("\"maxIpcBytes\":{}", protocol::MAX_IPC_BYTES))
    );
}
#[test]
fn malformed_foreign_stale_and_future_inputs_never_reenter_business_code() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(
        &mut renderer,
        id,
        Props::Input(InputProps {
            revision: 3,
            ..Default::default()
        }),
    );
    let edit = |revision: &str| {
        message(
            &renderer,
            json!({"type":"event","node":protocol::id(id),"event":{"kind":"value","value":"中文😀","revision":revision,"composing":false}}),
        )
    };
    assert!(!renderer.receive(&edit("2")).unwrap());
    assert!(matches!(
        renderer.receive(&edit("4")),
        Err(Error::InputRevision { .. })
    ));
    assert!(renderer.receive(&edit("03")).is_err());
    let foreign = Renderer::new(runtime);
    assert!(!foreign.receive(&edit("3")).unwrap());
    renderer.receive(&edit("3")).unwrap();
    assert_eq!(renderer.0.borrow().inputs.len(), 1);
    assert!(
        renderer
            .receive(&"x".repeat(protocol::MAX_IPC_BYTES + 1))
            .is_err()
    );
    renderer.close();
    assert!(!renderer.receive(&edit("3")).unwrap());
    assert!(renderer.take_script().is_err());
}
#[test]
fn native_multi_select_transports_keys_and_validates_changes() {
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let mut renderer = Renderer::new(runtime);
    let option = |key: &str, disabled| SelectOption {
        key: SemanticId::new(key).unwrap(),
        label: key.into(),
        value: "shared".into(),
        disabled,
    };
    create(
        &mut renderer,
        id,
        Props::Select(SelectProps {
            multiple: true,
            entries: std::sync::Arc::new(vec![SelectEntry::Group(SelectGroup {
                label: "Group".into(),
                disabled: false,
                options: vec![option("a", false), option("b", false), option("c", true)],
            })]),
            selection: SelectSelection {
                keys: vec![SemanticId::new("b").unwrap()],
                revision: 3,
            },
            ..Default::default()
        }),
    );
    renderer.listen(id, EventKind::SelectChanged, true).unwrap();
    ready(&renderer);
    let initial = batch(&renderer);
    let shape = &initial["commands"][0]["shape"];
    assert_eq!(
        shape["options"]["entries"][0]["options"][1]["value"],
        "shared"
    );
    assert_eq!(
        shape["pieces"][0]["kind"]["properties"]["selectedKeys"],
        json!(["b"])
    );
    let change = |keys: &[&str], revision| {
        renderer.receive(&message(&renderer, json!({
        "type":"event", "node":protocol::id(id), "event":{"kind":"select","keys":keys,"revision":revision}
    })))
    };
    assert!(change(&["a", "b"], "3").unwrap());
    assert!(change(&["b", "a"], "3").is_err());
    assert!(change(&["c"], "3").is_err());
    assert!(change(&["a"], "4").is_err());
    assert!(
        matches!(&renderer.0.borrow().inputs[..], [Input::Event {event: Event::SelectChanged{keys,revision:3},..}]
        if keys.iter().map(SemanticId::as_str).eq(["a","b"]))
    );
}

#[test]
fn preflight_and_direct_apply_reject_unsupported_metadata_with_accepted_prefix() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let bad = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    static TEMPLATE: glory_html::view::Template =
        glory_html::view::Template::new(&[glory_html::view::div(&[], &[])]);
    let mut unsupported = Descriptor::new(Props::View);
    unsupported
        .options
        .insert_local(glory_html::display::Placement::Root(
            glory_html::display::Frame::new(&TEMPLATE).unwrap(),
        ));
    assert!(renderer.preflight(unsupported.view(), None).is_err());
    assert!(
        renderer
            .apply(&[
                Mutation::Create {
                    id,
                    node: std::rc::Rc::new(Descriptor::new(Props::View))
                },
                Mutation::Create {
                    id: bad,
                    node: std::rc::Rc::new(unsupported)
                }
            ])
            .is_err()
    );
    assert!(renderer.0.borrow().mapper.tree().node(id).is_ok());
    assert!(renderer.0.borrow().mapper.tree().node(bad).is_err());
    let applied = renderer.0.borrow().mapper.receipt().applied;
    assert!(applied > 0);
    assert_eq!(renderer.apply(&[]).unwrap().applied, applied);
    assert!(renderer.listen(id, EventKind::DisplayClick, true).is_err());
    renderer.listen(id, EventKind::DisplayClick, false).unwrap();
}

#[test]
fn menu_search_maps_its_declared_editor_and_owner() {
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let mut renderer = Renderer::new(runtime);
    let mut editor = Descriptor::new(Props::Input(InputProps {
        purpose: Purpose::Search,
        ..Default::default()
    }));
    editor.semantics = Some(Box::new(Semantics {
        id: Some(SemanticId::new("search").unwrap()),
        controls: Some(SemanticId::new("menu").unwrap()),
        menu_search: Some(SemanticId::new("menu").unwrap()),
        ..Default::default()
    }));
    editor.validate().unwrap();
    renderer.preflight(editor.view(), None).unwrap();
    renderer
        .apply(&[Mutation::Create {
            id,
            node: std::rc::Rc::new(editor),
        }])
        .unwrap();
    ready(&renderer);
    let mapped = batch(&renderer).to_string();
    assert!(mapped.contains("data-gly-menu-search") && mapped.contains("menu"));
}
#[test]
fn presence_accepts_only_the_current_terminal_revision_while_hidden() {
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let mut renderer = Renderer::new(runtime);
    ready(&renderer);
    let mut descriptor = Descriptor::new(Props::View);
    descriptor.semantics = Some(Box::new(Semantics {
        hidden: true,
        inert: true,
        presence: Some(Box::new(PresenceConfig {
            open: false,
            revision: 2,
            duration_millis: 200,
            ..Default::default()
        })),
        ..Default::default()
    }));
    renderer.preflight(descriptor.view(), None).unwrap();
    renderer
        .apply(&[
            Mutation::Create {
                id,
                node: std::rc::Rc::new(descriptor),
            },
            Mutation::Place {
                id,
                parent: None,
                before: None,
            },
        ])
        .unwrap();
    renderer
        .listen(id, EventKind::PresenceComplete, true)
        .unwrap();
    let complete = |revision| {
        message(
            &renderer,
            json!({
                "type":"event", "node":protocol::id(id), "event":{"kind":"presence_complete","revision":revision}
            }),
        )
    };
    assert!(!renderer.receive(&complete("1")).unwrap());
    assert!(renderer.receive(&complete("2")).unwrap());
    assert!(renderer.receive(&complete("3")).is_err());
}
#[test]
fn captured_drag_is_supported_and_rejects_nonfinite_coordinates_and_unknown_phases() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    let mut descriptor = Descriptor::new(Props::View);
    descriptor.semantics = Some(Box::new(Semantics {
        drag_capture: Some(glory_render::DragCapture::Press),
        ..Default::default()
    }));
    renderer
        .apply(&[
            Mutation::Create {
                id,
                node: std::rc::Rc::new(descriptor),
            },
            Mutation::Place {
                id,
                parent: None,
                before: None,
            },
        ])
        .unwrap();
    renderer.listen(id, EventKind::Drag, true).unwrap();
    let event = |phase: &str| {
        serde_json::json!({"kind":"drag","phase":phase,"x":12.5,"y":22.5}).to_string()
    };
    for phase in ["start", "move", "drop", "cancel"] {
        let wire: WireEvent = serde_json::from_str(&event(phase)).unwrap();
        let event = wire.into_event(id, id, None).unwrap();
        assert!(
            renderer
                .0
                .borrow()
                .mapper
                .tree()
                .validate_event(id, &event)
                .unwrap()
        );
    }
    assert!(
        serde_json::from_str::<WireEvent>(&event("foreign"))
            .unwrap()
            .into_event(id, id, None)
            .is_err()
    );
    ready(&renderer);
    for phase in ["start", "move", "move", "drop"] {
        let wire: Value = serde_json::from_str(&event(phase)).unwrap();
        renderer
            .receive(&message(
                &renderer,
                json!({"type":"event","node":protocol::id(id),"event":wire}),
            ))
            .unwrap();
    }
    let state = renderer.0.borrow();
    assert_eq!(state.inputs.len(), 3);
    assert!(matches!(
        state.inputs[0],
        Input::Event {
            event: Event::Drag {
                phase: glory_render::DragPhase::Start,
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        state.inputs[1],
        Input::Event {
            event: Event::Drag {
                phase: glory_render::DragPhase::Move,
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        state.inputs[2],
        Input::Event {
            event: Event::Drag {
                phase: glory_render::DragPhase::Drop,
                ..
            },
            ..
        }
    ));
    drop(state);
    let bad = Event::Drag {
        from: id,
        phase: glory_render::DragPhase::Move,
        x: f64::NAN,
        y: 0.,
    };
    assert!(
        renderer
            .0
            .borrow()
            .mapper
            .tree()
            .validate_event(id, &bad)
            .is_err()
    );
}
#[test]
fn hit_tested_drop_preserves_the_threshold_source() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let source = ids.allocate();
    let target = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    let mut descriptor = Descriptor::new(Props::View);
    descriptor.semantics = Some(Box::new(Semantics {
        drag_capture: Some(glory_render::DragCapture::Threshold),
        ..Default::default()
    }));
    renderer
        .apply(&[
            Mutation::Create {
                id: source,
                node: std::rc::Rc::new(descriptor),
            },
            Mutation::Place {
                id: source,
                parent: None,
                before: None,
            },
            Mutation::Create {
                id: target,
                node: std::rc::Rc::new(Descriptor::new(Props::View)),
            },
            Mutation::Place {
                id: target,
                parent: None,
                before: None,
            },
        ])
        .unwrap();
    renderer.listen(source, EventKind::Drag, true).unwrap();
    renderer.listen(target, EventKind::Drag, true).unwrap();
    ready(&renderer);

    let drop = |source_id: NodeId, phase: &str| {
        message(
            &renderer,
            json!({
                "type":"event", "node":protocol::id(target),
                "event":{"kind":"drag","phase":phase,"x":12.5,"y":22.5,"from":protocol::id(source_id)}
            }),
        )
    };
    assert!(renderer.receive(&drop(source, "move")).is_err());
    assert!(renderer.receive(&drop(target, "drop")).is_err());
    assert!(renderer.receive(&drop(source, "drop")).unwrap());
    assert!(matches!(
        renderer.0.borrow().inputs.as_slice(),
        [Input::Event {
            node,
            event: Event::Drag { from, phase: glory_render::DragPhase::Drop, .. },
        }] if *node == target && *from == source
    ));
}

#[test]
fn selection_boundaries_validate_before_transport_changes() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(
        &mut renderer,
        id,
        Props::Input(InputProps {
            value: "中😀a".into(),
            ..Default::default()
        }),
    );
    let size = renderer.0.borrow().transport.commands.len();
    let action = |start, end| Action::SelectText {
        node: id,
        revision: 0,
        selection: TextSelection {
            start,
            end,
            ..Default::default()
        },
    };
    assert!(renderer.action(action(1, 2)).is_err());
    assert_eq!(renderer.0.borrow().transport.commands.len(), size);
    renderer.action(action(1, 3)).unwrap();
}

#[test]
fn text_receipts_follow_the_ui_commit_and_reset_rejected_program_barriers() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let id = ids.allocate();
    let mut renderer = Renderer::new(runtime);
    create(
        &mut renderer,
        id,
        Props::Input(InputProps {
            value: "initial".into(),
            revision: 3,
            ..Default::default()
        }),
    );
    ready(&renderer);
    let initial = batch(&renderer);
    ack(&renderer, &initial);
    let edit = message(
        &renderer,
        json!({"type":"event","node":protocol::id(id),"event":{"kind":"value","value":"typed ahead","revision":"3","composing":false}}),
    );
    assert!(renderer.receive(&edit).unwrap());
    assert!(
        renderer.take_script().unwrap().is_none(),
        "a queued proposal is not completed input"
    );
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert_eq!(inputs.len(), 1);
    renderer
        .apply(&[Mutation::Patch {
            id,
            patch: Patch::Value {
                value: Change::Set("typed ahead".into()),
                revision: 4,
            },
        }])
        .unwrap();
    let updated = batch(&renderer);
    assert_eq!(
        updated["commands"].as_array().unwrap().last().unwrap(),
        &json!({"op":"input_done","id":protocol::id(id),"revision":"4","reset":false})
    );
    ack(&renderer, &updated);
    assert!(
        !renderer.receive(&edit).unwrap(),
        "old program barriers remain rejected"
    );
    let rejected = batch(&renderer);
    assert_eq!(
        rejected["commands"][0],
        json!({"op":"input_done","id":protocol::id(id),"revision":"4","reset":true,"value":"typed ahead"})
    );
    assert!(renderer.0.borrow().inputs.is_empty());
    ack(&renderer, &rejected);
    assert!(renderer.0.borrow().edit_receipts.is_empty());
}

#[test]
fn clipboard_opt_in_revision_and_original_receipts_refuse_stale_duplicate_and_retired_events() {
    for plan_mode in [false, true] {
        let runtime = RuntimeId::new();
        let mut ids = NodeIds::new(runtime);
        let id = ids.allocate();
        let mut renderer = Renderer::new(runtime);
        let source = |text: &str, revision| {
            Some(Box::new(Semantics {
                clipboard: Some(ClipboardText {
                    text: text.into(),
                    revision,
                }),
                ..Default::default()
            }))
        };
        let mut descriptor = Descriptor::new(Props::Button(ButtonProps {
            label: "Copy".into(),
            ..Default::default()
        }));
        descriptor.semantics = source("literal <script>😀", 1);
        renderer
            .apply(&[
                if plan_mode {
                    Mutation::CreatePlan {
                        plan: Plan::new(vec![PlanNode {
                            parent: None,
                            descriptor,
                        }])
                        .unwrap(),
                        ids: vec![id],
                    }
                } else {
                    Mutation::Create {
                        id,
                        node: std::rc::Rc::new(descriptor),
                    }
                },
                Mutation::Place {
                    id,
                    parent: None,
                    before: None,
                },
            ])
            .unwrap();
        renderer.listen(id, EventKind::Clipboard, true).unwrap();
        assert!(!renderer.capabilities().clipboard_write);
        assert!(
            renderer
                .action(Action::CopyText {
                    node: id,
                    revision: 1,
                    request: 1
                })
                .is_err()
        );
        renderer.enable_text_clipboard();
        assert!(renderer.capabilities().clipboard_write);
        ready(&renderer);
        let before = batch(&renderer);
        assert!(!before.to_string().contains("literal"));
        ack(&renderer, &before);
        renderer
            .action(Action::CopyText {
                node: id,
                revision: 1,
                request: 1,
            })
            .unwrap();
        let copy = batch(&renderer);
        assert_eq!(copy["commands"][0]["action"]["text"], "literal <script>😀");
        ack(&renderer, &copy);
        let completion = |renderer: &Renderer, request, revision| {
            message(
                renderer,
                json!({"type":"event","node":protocol::id(id),"event":{"kind":"clipboard","request":request,"revision":revision,"outcome":"written"}}),
            )
        };
        assert!(renderer.receive(&completion(&renderer, "1", "1")).unwrap());
        assert!(!renderer.receive(&completion(&renderer, "1", "1")).unwrap());
        let mut inputs = vec![];
        renderer.drain(&mut inputs);
        assert_eq!(inputs.len(), 1);
        renderer
            .action(Action::CopyText {
                node: id,
                revision: 1,
                request: 2,
            })
            .unwrap();
        renderer
            .apply(&[Mutation::Patch {
                id,
                patch: Patch::Semantics(Change::Set(source("new", 2))),
            }])
            .unwrap();
        assert!(!renderer.receive(&completion(&renderer, "2", "1")).unwrap());
        assert!(
            renderer
                .action(Action::CopyText {
                    node: id,
                    revision: 1,
                    request: 3
                })
                .is_err()
        );
        renderer
            .action(Action::CopyText {
                node: id,
                revision: 2,
                request: 3,
            })
            .unwrap();
        renderer.apply(&[Mutation::Dispose { id }]).unwrap();
        assert!(!renderer.receive(&completion(&renderer, "3", "2")).unwrap());
    }
}

#[test]
fn file_tokens_require_opt_in_live_selection_and_exact_bounded_reads() {
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let mut renderer = Renderer::new(runtime);
    create(&mut renderer, id, Props::File(FileProps::default()));
    let pick = Action::PickFiles {
        node: id,
        revision: 0,
        request: 1,
    };
    assert!(renderer.action(pick).is_err());
    renderer.enable_files().unwrap();
    renderer.listen(id, EventKind::Files, true).unwrap();
    renderer.action(pick).unwrap();
    let selected = message(
        &renderer,
        json!({"type":"files","observation":{"node":protocol::id(id),"revision":"0","request":"1","batch":"1","outcome":{"kind":"selected","files":[{"serial":"1","name":"sample.txt","media_type":"text/plain","size":4}]}}}),
    );
    assert!(renderer.receive(&selected).unwrap());
    assert!(!renderer.receive(&selected).unwrap());
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    let Input::Event {
        event: Event::Files(observed),
        ..
    } = inputs.pop().unwrap()
    else {
        panic!("missing selection")
    };
    let FileOutcome::Selected(files) = observed.outcome else {
        panic!("unexpected outcome")
    };
    let file = files[0].token;
    let read = Query::FileRead(FileRead {
        file,
        offset: 1,
        length: 2,
    });
    renderer.request(read, QueryToken(1)).unwrap();
    assert!(
        renderer
            .receive(&message(
                &renderer,
                json!({"type":"response","token":"1","value":{"bytes":[65,66]}})
            ))
            .unwrap()
    );
    renderer.drain(&mut inputs);
    assert!(
        matches!(inputs.pop(),Some(Input::Response{result:Ok(QueryValue::FileBytes(chunk)),..}) if chunk.bytes==[65,66])
    );
    renderer.request(read, QueryToken(2)).unwrap();
    renderer.action(Action::RemoveFile(file)).unwrap();
    renderer
        .receive(&message(
            &renderer,
            json!({"type":"response","token":"2","value":{"bytes":[65,66]}}),
        ))
        .unwrap();
    renderer.drain(&mut inputs);
    assert!(matches!(
        inputs.pop(),
        Some(Input::Response { result: Err(_), .. })
    ));
}
#[test]
fn rich_snapshot_checks_links_text_budget_and_utf16_boundaries() {
    let snapshot = |link: Value, end: usize| {
        json!({"blocks":[{"tag":"p","runs":[{"text":"😀","bold":true,"italic":false,"code":false,"link":link}]}],
        "selection":{"anchor":{"block":0,"offset":0},"focus":{"block":0,"offset":end}},"revision":"0","composing":false})
    };
    let decode = |v: Value| {
        serde_json::from_value::<rich::Snapshot>(v)
            .unwrap()
            .decode()
    };
    assert!(decode(snapshot(json!("https://example.org"), 2)).is_ok());
    assert!(decode(snapshot(json!("javascript:alert(1)"), 2)).is_err());
    assert!(decode(snapshot(Value::Null, 1)).is_err());
    let mut large = snapshot(Value::Null, 0);
    large["blocks"][0]["runs"][0]["text"] = json!("x".repeat(MAX_RICH_TEXT_BYTES + 1));
    assert!(decode(large).is_err());
}

#[test]
fn sparse_display_templates_share_declarations_patch_slots_and_dispatch_clicks() {
    use glory_html::display::{Frame, Placement};
    use glory_html::view::{
        Click, Field, Outlet, Template, button, div, field, on_click, outlet, toggle_class,
    };

    const TEXT: Field = Field::new("text");
    const HOT: Field = Field::new("hot");
    const FIRE: Click = Click::new("fire");
    const CHILD: Outlet = Outlet::new("child");
    static TEMPLATE: Template = Template::new(&[div(
        &[toggle_class("hot", HOT)],
        &[field(TEXT), button(&[on_click(FIRE)], &[]), outlet(CHILD)],
    )]);

    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let first = ids.allocate();
    let second = ids.allocate();
    let child_outlet = ids.allocate();
    let orphan_outlet = ids.allocate();
    let mut renderer = Renderer::new(runtime);

    let frame_a = Frame::new(&TEMPLATE).unwrap();
    let hot_slot = frame_a.slot("hot").unwrap().0;
    let text_slot = frame_a.slot("text").unwrap().0;
    let fire_slot = frame_a.slot("fire").unwrap().0;
    let child_slot = frame_a.slot("child").unwrap().0;
    frame_a.text(text_slot, "hello".into()).unwrap();
    frame_a.flag(hot_slot, true).unwrap();

    let frame_b = Frame::new(&TEMPLATE).unwrap();
    frame_b.text(text_slot, "world".into()).unwrap();

    // Creating an outlet before its root owner is rejected cleanly without mutating mapper.
    let mut bad_outlet = Descriptor::new(Props::Group);
    bad_outlet.options.insert_local(Placement::Outlet {
        frame: frame_a.clone(),
        slot: child_slot,
    });
    assert!(
        renderer
            .apply(&[Mutation::Create {
                id: orphan_outlet,
                node: std::rc::Rc::new(bad_outlet),
            }])
            .is_err()
    );

    let make_root = |frame: Rc<Frame>| {
        let mut root = Descriptor::new(Props::Group);
        root.options.insert_local(Placement::Root(frame));
        root.options.insert(DisplayEvents(vec![fire_slot]));
        root
    };
    let mut outlet_desc = Descriptor::new(Props::Group);
    outlet_desc.options.insert_local(Placement::Outlet {
        frame: frame_a.clone(),
        slot: child_slot,
    });

    renderer
        .apply(&[
            Mutation::Create {
                id: first,
                node: std::rc::Rc::new(make_root(frame_a.clone())),
            },
            Mutation::Place {
                id: first,
                parent: None,
                before: None,
            },
            Mutation::Create {
                id: second,
                node: std::rc::Rc::new(make_root(frame_b)),
            },
            Mutation::Create {
                id: child_outlet,
                node: std::rc::Rc::new(outlet_desc),
            },
            Mutation::Place {
                id: child_outlet,
                parent: Some(first),
                before: None,
            },
        ])
        .unwrap();
    renderer
        .listen(first, EventKind::DisplayClick, true)
        .unwrap();

    // Placing an outlet inside a different template root is rejected cleanly.
    assert!(
        renderer
            .apply(&[Mutation::Place {
                id: child_outlet,
                parent: Some(second),
                before: None,
            }])
            .is_err()
    );

    ready(&renderer);
    let initial = batch(&renderer);
    let commands = initial["commands"].as_array().unwrap();
    assert!(commands[0]["shape"]["display"]["wire"].is_string());
    assert!(
        commands[2]["shape"]["display"]["wire"].is_null(),
        "second instance of the same Template must reuse the declaration id without resending wire"
    );
    assert_eq!(
        commands[0]["shape"]["display"]["declaration"],
        commands[2]["shape"]["display"]["declaration"]
    );
    assert_eq!(commands[3]["shape"]["display"]["kind"], "outlet");
    assert_eq!(
        commands[3]["shape"]["display"]["owner"],
        protocol::id(first)
    );
    ack(&renderer, &initial);

    // Mutating Frame slots queues one "display" batch on flush_display.
    frame_a.text(text_slot, "updated".into()).unwrap();
    frame_a.flag(hot_slot, false).unwrap();
    renderer.flush_display().unwrap();
    let patch_batch = batch(&renderer);
    let display_cmd = &patch_batch["commands"][0];
    assert_eq!(display_cmd["op"], "display");
    assert_eq!(display_cmd["id"], protocol::id(first));
    assert_eq!(
        display_cmd["values"],
        json!([[hot_slot, false], [text_slot, "updated"]])
    );
    ack(&renderer, &patch_batch);

    // Incoming display_click validates slot against DisplayEvents and queues Event::DisplayClick.
    assert!(
        renderer
            .receive(&message(
                &renderer,
                json!({"type":"event","node":protocol::id(first),"event":{"kind":"display_click","slot":fire_slot}}),
            ))
            .unwrap()
    );
    assert!(
        renderer
            .receive(&message(
                &renderer,
                json!({"type":"event","node":protocol::id(first),"event":{"kind":"display_click","slot":9}}),
            ))
            .is_err()
    );
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert_eq!(
        inputs,
        vec![Input::Event {
            node: first,
            event: Event::DisplayClick(fire_slot),
        }]
    );

    // Disposing both instances releases the cached declaration entry.
    renderer
        .apply(&[
            Mutation::Dispose { id: first },
            Mutation::Dispose { id: second },
        ])
        .unwrap();
    assert!(renderer.0.borrow().display.declarations.is_empty());
}

#[test]
fn explicit_plans_deduplicate_wire_shapes_and_retire_dropped_declarations() {
    let runtime = RuntimeId::new();
    let mut renderer = Renderer::new(runtime);
    let mut ids = NodeIds::new(runtime);

    let plan_a = Plan::new(vec![
        PlanNode {
            parent: None,
            descriptor: Descriptor::new(Props::View),
        },
        PlanNode {
            parent: Some(0),
            descriptor: Descriptor::new(Props::Text(TextProps {
                content: "Row label".into(),
                ..Default::default()
            })),
        },
        PlanNode {
            parent: Some(0),
            descriptor: Descriptor::new(Props::Button(ButtonProps::default())),
        },
    ])
    .unwrap();

    let row1 = vec![ids.allocate(), ids.allocate(), ids.allocate()];
    let row2 = vec![ids.allocate(), ids.allocate(), ids.allocate()];
    renderer
        .apply(&[
            Mutation::CreatePlan {
                plan: plan_a.clone(),
                ids: row1.clone(),
            },
            Mutation::Place {
                id: row1[0],
                parent: None,
                before: None,
            },
            Mutation::CreatePlan {
                plan: plan_a.clone(),
                ids: row2.clone(),
            },
            Mutation::Place {
                id: row2[0],
                parent: None,
                before: None,
            },
        ])
        .unwrap();
    renderer.listen(row1[2], EventKind::Activate, true).unwrap();

    ready(&renderer);
    let first_batch = batch(&renderer);
    let cmds = first_batch["commands"].as_array().unwrap();
    assert_eq!(cmds[0]["op"], "create_plan");
    let decl_a = cmds[0]["declaration"].as_str().unwrap().to_owned();
    assert!(cmds[0]["shapes"].is_array());
    assert_eq!(cmds[0]["parents"], json!([null, 0, 0]));
    assert_eq!(cmds[2]["op"], "create_plan");
    assert_eq!(cmds[2]["declaration"], decl_a);
    assert!(
        cmds[2].get("shapes").is_none(),
        "second instance of the same Plan must omit shapes on the wire"
    );
    assert!(cmds[2].get("parents").is_none());
    ack(&renderer, &first_batch);

    // Events on Plan-instantiated controls route normally.
    assert!(
        renderer
            .receive(&message(
                &renderer,
                json!({"type":"event","node":protocol::id(row1[2]),"event":{"kind":"activate"}}),
            ))
            .unwrap()
    );
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert_eq!(
        inputs,
        vec![Input::Event {
            node: row1[2],
            event: Event::Activate,
        }]
    );

    // Disposing instances and dropping plan_a causes the next CreatePlan to sweep & retire decl_a.
    renderer
        .apply(&[
            Mutation::Dispose { id: row1[0] },
            Mutation::Dispose { id: row2[0] },
        ])
        .unwrap();
    drop(plan_a);

    let plan_b = Plan::new(vec![PlanNode {
        parent: None,
        descriptor: Descriptor::new(Props::View),
    }])
    .unwrap();
    renderer
        .apply(&[Mutation::CreatePlan {
            plan: plan_b,
            ids: vec![ids.allocate()],
        }])
        .unwrap();

    let second_batch = batch(&renderer);
    let next_cmds = second_batch["commands"].as_array().unwrap();
    let create_b = next_cmds
        .iter()
        .find(|cmd| cmd["op"] == "create_plan")
        .unwrap();
    assert_eq!(create_b["retire"], json!([decl_a]));
    assert_eq!(renderer.0.borrow().plans.declarations.len(), 1);
}

#[test]
fn large_batches_stage_single_use_pull_payloads_and_protect_session_and_sequence() {
    let runtime = RuntimeId::new();
    let mut renderer = Renderer::new(runtime);
    let mut ids = NodeIds::new(runtime);
    let node = ids.allocate();
    let large_text = "x".repeat(DEFAULT_PULL_THRESHOLD_BYTES);
    renderer
        .apply(&[
            Mutation::Create {
                id: node,
                node: std::rc::Rc::new(Descriptor::new(Props::Text(TextProps {
                    content: large_text.clone(),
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

    ready(&renderer);
    let session = renderer.session();
    let outbound = renderer
        .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
        .unwrap()
        .expect("staged batch");
    let Outbound::Pull {
        script,
        session: staged_session,
        sequence,
        payload,
    } = outbound
    else {
        panic!("expected Pull transport for batch exceeding DEFAULT_PULL_THRESHOLD_BYTES");
    };
    assert_eq!(staged_session, session);
    assert_eq!(sequence, 1);
    assert!(script.starts_with("window.__gloryWryPull("));
    assert!(script.len() < 128);
    assert!(renderer.in_flight());

    let slot = BatchSlot::new();
    slot.store(staged_session, sequence, payload.clone())
        .unwrap();

    // Malformed queries, wrong session (403) and wrong sequence (409) do not consume the batch.
    assert_eq!(slot.take_for_query(None), Err(400));
    assert_eq!(
        slot.take_for_query(Some("session=bad/slash&seq=1")),
        Err(400)
    );
    assert_eq!(
        slot.take_for_query(Some("session=wrong.99&seq=1")),
        Err(403)
    );
    assert_eq!(
        slot.take_for_query(Some(&format!("session={session}&seq=2"))),
        Err(409)
    );

    // Matching session + sequence moves the payload out once; replay returns 404.
    let pulled = slot
        .take_for_query(Some(&format!("seq=1&session={session}")))
        .unwrap();
    assert_eq!(pulled, payload);
    assert_eq!(
        slot.take_for_query(Some(&format!("session={session}&seq=1"))),
        Err(404)
    );

    let parsed: Value = serde_json::from_slice(&pulled).unwrap();
    assert_eq!(parsed["session"], session);
    assert_eq!(parsed["sequence"], "1");
    ack(&renderer, &parsed);
    assert!(!renderer.in_flight());

    // Subsequent small patch stays on the zero-RTT Inline path.
    renderer
        .apply(&[Mutation::Patch {
            id: node,
            patch: Patch::Text(Change::Set("tiny".into())),
        }])
        .unwrap();
    let small = renderer
        .take_outbound(DEFAULT_PULL_THRESHOLD_BYTES)
        .unwrap()
        .expect("inline batch");
    assert!(matches!(small, Outbound::Inline(s) if s.starts_with("window.__gloryWryReceive(")));
}

#[cfg(all(
    feature = "shell",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
#[test]
fn shell_reserves_internal_glory_protocol_namespace_from_user_assets() {
    let mut config = crate::shell::Config::default();
    config.assets.insert(
        crate::BATCH_PULL_PATH.into(),
        crate::shell::Asset {
            mime: "application/json".into(),
            bytes: br#"{}"#.to_vec(),
        },
    );
    assert!(config.assets.contains_key(crate::BATCH_PULL_PATH));
    // Verify via a second reserved sub-path too.
    let mut bad = crate::shell::Config::default();
    bad.assets.insert(
        "/__glory/custom".into(),
        crate::shell::Asset {
            mime: "text/plain".into(),
            bytes: Vec::new(),
        },
    );
    // `Config::document` is exercised through `shell` internal test helper below.
    assert!(bad.validate_for_test().is_err());
    assert!(config.validate_for_test().is_err());
}
