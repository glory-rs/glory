use glory_render::memory::Memory;
use glory_render::*;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

fn declaration() -> Plan {
    let mut root = Descriptor::new(Props::View);
    root.classes = vec!["static".into()];
    root.style = style::Style::new().width(style::Length::Px(120.));
    Plan::new(vec![
        PlanNode {
            parent: None,
            descriptor: root,
        },
        PlanNode {
            parent: Some(0),
            descriptor: Descriptor::new(Props::Input(InputProps {
                value: "seed".into(),
                ..Default::default()
            })),
        },
    ])
    .unwrap()
}
fn create(tree: &mut Memory, plan: &Plan, ids: &[NodeId]) {
    tree.apply(&[Mutation::CreatePlan {
        plan: plan.clone(),
        ids: ids.to_vec(),
    }])
    .unwrap();
}

#[test]
fn memories_share_declaration_fields_but_never_editable_values_or_overrides() {
    let runtime = RuntimeId::new();
    let mut allocator = NodeIds::new(runtime);
    let ids = [allocator.allocate(), allocator.allocate()];
    let plan = declaration();
    let mut staged = Memory::new(runtime);
    let mut committed = Memory::new(runtime);
    create(&mut staged, &plan, &ids);
    create(&mut committed, &plan, &ids);
    let left = staged.node(ids[0]).unwrap().descriptor.view();
    let right = committed.node(ids[0]).unwrap().descriptor.view();
    assert!(std::ptr::eq(left.style, right.style));
    assert!(std::ptr::eq(left.style, &plan.nodes()[0].descriptor.style));
    assert!(std::ptr::eq(left.classes, right.classes));
    assert!(left.options.same_storage(right.options));
    let input = |tree: &Memory| match tree.node(ids[1]).unwrap().descriptor.view().props {
        Props::Input(p) => (p.value.clone(), p.revision, p.value.as_ptr()),
        _ => panic!(),
    };
    // Initial immutable Props are shared lazily with the Plan declaration until edited.
    assert_eq!(input(&staged).2, input(&committed).2);
    staged
        .apply(&[Mutation::Patch {
            id: ids[1],
            patch: Patch::Value {
                value: Change::Set("changed".into()),
                revision: 1,
            },
        }])
        .unwrap();
    assert_ne!(input(&staged).2, input(&committed).2);
    assert_eq!((input(&staged).0, input(&staged).1), ("changed".into(), 1));
    assert_eq!(
        (input(&committed).0, input(&committed).1),
        ("seed".into(), 0)
    );
    staged
        .apply(&[Mutation::Patch {
            id: ids[0],
            patch: Patch::Classes(Change::Set(vec!["edited".into()])),
        }])
        .unwrap();
    let left = staged.node(ids[0]).unwrap().descriptor.view();
    let right = committed.node(ids[0]).unwrap().descriptor.view();
    assert_eq!(left.classes, &["edited"]);
    assert_eq!(right.classes, &["static"]);
    assert!(!std::ptr::eq(left.classes, right.classes));
    assert!(std::ptr::eq(left.style, right.style));
    assert!(left.options.same_storage(right.options));
}

#[test]
fn rejected_dropped_and_unwound_patches_rejoin_shared_fields_without_advancing_receipts() {
    let runtime = RuntimeId::new();
    let mut allocator = NodeIds::new(runtime);
    let ids = [allocator.allocate(), allocator.allocate()];
    let plan = declaration();
    let mut tree = Memory::new(runtime);
    create(&mut tree, &plan, &ids);
    let receipt = tree.apply(&[]).unwrap();
    let stats = tree.stats();
    assert!(
        tree.prepare_patch(
            ids[0],
            &Patch::Classes(Change::Set(vec!["bad token".into()]))
        )
        .is_err()
    );
    assert!(
        tree.prepare_patch(ids[0], &Patch::Role(Change::Set(Some(Role::Separator))))
            .is_err()
    );
    {
        let guard = tree
            .prepare_patch(
                ids[0],
                &Patch::Classes(Change::Set(vec!["temporary".into()])),
            )
            .unwrap();
        assert_eq!(guard.descriptor().classes, &["temporary"]);
    }
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = tree
                .prepare_patch(
                    ids[0],
                    &Patch::Style(Change::Set(
                        style::Style::new().width(style::Length::Px(190.)),
                    )),
                )
                .unwrap();
            panic!("exercise rollback");
        }))
        .is_err()
    );
    let view = tree.node(ids[0]).unwrap().descriptor.view();
    assert!(std::ptr::eq(view.style, &plan.nodes()[0].descriptor.style));
    assert!(std::ptr::eq(
        view.classes,
        &plan.nodes()[0].descriptor.classes
    ));
    assert_eq!(tree.stats(), stats);
    assert_eq!(tree.apply(&[]).unwrap(), receipt);
    tree.apply(&[Mutation::Patch {
        id: ids[0],
        patch: Patch::Classes(Change::Set(vec!["kept".into()])),
    }])
    .unwrap();
    let classes = tree
        .node(ids[0])
        .unwrap()
        .descriptor
        .view()
        .classes
        .as_ptr();
    drop(
        tree.prepare_patch(
            ids[0],
            &Patch::Classes(Change::Set(vec!["rolled-back".into()])),
        )
        .unwrap(),
    );
    assert_eq!(
        tree.node(ids[0])
            .unwrap()
            .descriptor
            .view()
            .classes
            .as_ptr(),
        classes
    );
    assert_eq!(
        tree.node(ids[0]).unwrap().descriptor.view().classes,
        &["kept"]
    );
}

#[test]
fn declarations_release_options_after_the_last_memory_without_retaining_instance_values() {
    struct DropCount(Arc<AtomicUsize>);
    impl Drop for DropCount {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let mut descriptor = Descriptor::new(Props::View);
    descriptor.options.insert(DropCount(drops.clone()));
    let plan = Plan::new(vec![PlanNode {
        parent: None,
        descriptor,
    }])
    .unwrap();
    let weak = plan.downgrade();
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let mut staged = Memory::new(runtime);
    let mut committed = Memory::new(runtime);
    create(&mut staged, &plan, &[id]);
    create(&mut committed, &plan, &[id]);
    drop(plan);
    staged.apply(&[Mutation::Dispose { id }]).unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert!(weak.upgrade().is_some());
    committed.apply(&[Mutation::Dispose { id }]).unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(weak.upgrade().is_none());
    assert_eq!(staged.len(), 0);
    assert_eq!(committed.len(), 0);
}

#[test]
fn plans_share_declarations_across_threads_and_reject_thread_local_options() {
    let mut local_desc = Descriptor::new(Props::View);
    local_desc.options.insert_local(Rc::new(Cell::new(7usize)));
    assert_eq!(
        local_desc.options.get::<Rc<Cell<usize>>>().unwrap().get(),
        7
    );
    assert!(
        Plan::new(vec![PlanNode {
            parent: None,
            descriptor: local_desc,
        }])
        .is_err()
    );

    let mut shared_desc = Descriptor::new(Props::View);
    shared_desc.options.insert(42u64);
    shared_desc.classes = vec!["ssr-card".into()];
    let plan = Plan::new(vec![
        PlanNode {
            parent: None,
            descriptor: shared_desc,
        },
        PlanNode {
            parent: Some(0),
            descriptor: Descriptor::new(Props::Text(TextProps {
                content: "shared".into(),
                ..Default::default()
            })),
        },
    ])
    .unwrap();
    let base_style_ptr = &plan.nodes()[0].descriptor.style as *const _ as usize;

    std::thread::scope(|scope| {
        for worker in 0..4u32 {
            let worker_plan = plan.clone();
            scope.spawn(move || {
                let runtime = RuntimeId::new();
                let mut ids = NodeIds::new(runtime);
                let allocated = [ids.allocate(), ids.allocate()];
                let mut tree = Memory::new(runtime);
                create(&mut tree, &worker_plan, &allocated);
                let root_view = tree.node(allocated[0]).unwrap().descriptor.view();
                assert_eq!(root_view.options.get::<u64>(), Some(&42));
                assert_eq!(root_view.style as *const _ as usize, base_style_ptr);
                tree.apply(&[Mutation::Patch {
                    id: allocated[1],
                    patch: Patch::Text(Change::Set(format!("worker-{worker}"))),
                }])
                .unwrap();
                assert!(matches!(
                    tree.node(allocated[1]).unwrap().descriptor.view().props,
                    Props::Text(text) if text.content == format!("worker-{worker}")
                ));
            });
        }
    });
    assert!(matches!(
        &plan.nodes()[1].descriptor.props,
        Props::Text(text) if text.content == "shared"
    ));
}

#[test]
fn plan_and_memory_enforce_identical_parent_and_ancestor_context_rules() {
    let mut separator = Descriptor::new(Props::View);
    separator.role = Some(Role::Separator);

    let mut form = Descriptor::new(Props::View);
    form.semantics = Some(Box::new(Semantics {
        field_part: Some(FieldPart::Form),
        ..Semantics::default()
    }));

    let mut fieldset = Descriptor::new(Props::View);
    fieldset.semantics = Some(Box::new(Semantics {
        field_part: Some(FieldPart::Fieldset),
        ..Semantics::default()
    }));

    let mut legend = Descriptor::new(Props::View);
    legend.semantics = Some(Box::new(Semantics {
        field_part: Some(FieldPart::Legend),
        ..Semantics::default()
    }));

    let mut tooltip = Descriptor::new(Props::View);
    tooltip.role = Some(Role::Tooltip);

    let button = Descriptor::new(Props::Button(ButtonProps::default()));
    let leaf_text = Descriptor::new(Props::Text(TextProps::default()));

    for (parent_desc, child_desc) in [
        (separator, Descriptor::new(Props::View)),
        (Descriptor::new(Props::View), legend.clone()),
        (leaf_text, Descriptor::new(Props::View)),
        (form.clone(), form),
        (button.clone(), button.clone()),
        (tooltip, button),
    ] {
        let plan_err = Plan::new(vec![
            PlanNode {
                parent: None,
                descriptor: parent_desc.clone(),
            },
            PlanNode {
                parent: Some(0),
                descriptor: child_desc.clone(),
            },
        ])
        .unwrap_err();

        let runtime = RuntimeId::new();
        let mut ids = NodeIds::new(runtime);
        let mut tree = Memory::new(runtime);
        let parent_id = ids.allocate();
        let child_id = ids.allocate();
        tree.apply(&[
            Mutation::Create {
                id: parent_id,
                node: std::rc::Rc::new(parent_desc),
            },
            Mutation::Place {
                id: parent_id,
                parent: None,
                before: None,
            },
            Mutation::Create {
                id: child_id,
                node: std::rc::Rc::new(child_desc),
            },
        ])
        .unwrap();
        let memory_err = tree
            .apply(&[Mutation::Place {
                id: child_id,
                parent: Some(parent_id),
                before: None,
            }])
            .unwrap_err();

        assert_eq!(plan_err, memory_err.error);
    }

    // A Legend-rooted Plan remains valid when placed directly inside a live Fieldset.
    let legend_plan = Plan::new(vec![PlanNode {
        parent: None,
        descriptor: legend,
    }])
    .unwrap();
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let mut tree = Memory::new(runtime);
    let fs_id = ids.allocate();
    let lg_id = ids.allocate();
    tree.apply(&[
        Mutation::Create {
            id: fs_id,
            node: std::rc::Rc::new(fieldset),
        },
        Mutation::Place {
            id: fs_id,
            parent: None,
            before: None,
        },
        Mutation::CreatePlan {
            plan: legend_plan,
            ids: vec![lg_id],
        },
        Mutation::Place {
            id: lg_id,
            parent: Some(fs_id),
            before: None,
        },
    ])
    .unwrap();
}
