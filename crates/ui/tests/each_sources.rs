use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glory_core::Vary;
use glory_render::Props;
use glory_ui::{App, Widget, each, text};

#[test]
fn keyed_members_remain_non_clone_and_field_updates_do_not_reconcile_order() {
    struct Item {
        id: usize,
        label: String,
    }
    let app = App::memory();
    let source = app
        .scope()
        .keyed_list(
            vec![Item {
                id: 1,
                label: "one".into(),
            }],
            |row| row.id,
        )
        .unwrap();
    let made = Rc::new(Cell::new(0));
    let calls = made.clone();
    let handles = Rc::new(RefCell::new(Vec::new()));
    let captured = handles.clone();
    app.mount(each(source).children(move |row| {
        calls.set(calls.get() + 1);
        let label = row.field("label", |row| &row.label, |row| &mut row.label);
        captured.borrow_mut().push(label);
        text().content(label)
    }))
    .unwrap();
    let id = app.tree().node(app.tree().roots()[0]).unwrap().children[0];
    let runs = app.runtime_stats().structural_runs;
    source
        .update_key(&1, |row| row.label = "edited".into())
        .unwrap();
    app.flush().unwrap();
    assert_eq!(app.runtime_stats().structural_runs, runs);
    assert!(
        matches!(app.tree().node(id).unwrap().descriptor.view().props, Props::Text(value) if value.content == "edited")
    );
    // Even without an intervening observation, a new membership retires the old row.
    source.remove_key(&1).unwrap();
    source
        .extend(vec![Item {
            id: 1,
            label: "new".into(),
        }])
        .unwrap();
    app.flush().unwrap();
    assert_eq!(made.get(), 2);
    assert!(!handles.borrow()[0].is_alive());
    assert!(handles.borrow()[1].is_alive());
    assert!(app.tree().node(id).is_err());
    app.clear().unwrap();
    assert!(handles.borrow().iter().all(|value| !value.is_alive()));
}

#[test]
fn direct_swaps_preserve_rows_and_fall_back_for_batched_edits() {
    let app = App::memory();
    let rows = app
        .scope()
        .keyed_list(vec![0, 1, 2, 3, 4], |id| *id)
        .unwrap();
    let made = Rc::new(Cell::new(0));
    let calls = made.clone();
    app.mount(each(rows).children(move |row| {
        calls.set(calls.get() + 1);
        text().content(row.key().to_string())
    }))
    .unwrap();
    let root = app.tree().roots()[0];
    let children = || app.tree().node(root).unwrap().children.to_vec();
    let original = children();
    let mut expected = original.clone();
    for (a, b) in [(0, 4), (1, 2), (4, 3), (1, 3), (0, 1)] {
        rows.swap(a, b).unwrap();
        expected.swap(a, b);
        app.flush().unwrap();
        assert_eq!(children(), expected);
    }
    // The first two differences alone look like a swap.
    for (a, b) in [(0, 1), (2, 4)] {
        rows.swap(a, b).unwrap();
        expected.swap(a, b);
    }
    app.flush().unwrap();
    assert_eq!(children(), expected);
    assert_eq!(made.get(), 5);

    // Same keys and length, but a new membership must remount.
    rows.replace(vec![0, 1, 2, 3, 4]).unwrap();
    app.flush().unwrap();
    assert_eq!(children(), original);
    rows.remove_key(&3).unwrap();
    rows.extend(vec![3]).unwrap();
    app.flush().unwrap();
    let final_rows = children();
    assert_eq!(&final_rows[..3], &original[..3]);
    assert_eq!(final_rows[3], original[4]);
    assert_ne!(final_rows[4], original[3]);
    assert_eq!(made.get(), 6);
}

#[test]
fn values_vary_cage_and_bond_use_the_same_key_and_row_builder() {
    let app = App::memory();
    let source = app.scope().cage(vec![1usize, 2]);
    fn widget(
        source: impl glory_ui::each::source::IntoSource<Source = glory_ui::each::source::Unkeyed<usize>>,
    ) -> impl Widget {
        each(source)
            .key(|id| *id)
            .children(|row| text().content(row.value.map(|id| id.to_string())))
    }
    app.mount(widget(vec![1, 2])).unwrap();
    app.mount(widget(source)).unwrap();
    app.mount(widget(source.map(Clone::clone))).unwrap();
    app.mount(widget(Vary::from(source))).unwrap();
    app.clear().unwrap();
    assert_eq!(app.stats().nodes, 0);
}

#[test]
fn foreign_and_disposed_sources_are_refused_before_creating_semantic_nodes() {
    let app = App::memory();
    let foreign = glory_core::Runtime::new();
    let owner = foreign.scope();
    let source = owner.cage(vec![1usize]);
    assert!(
        app.mount(each(source).key(|id| *id).children(|_| text()))
            .is_err()
    );
    assert!(app.tree().is_empty());
    let keyed = owner.keyed_list(vec![1usize], |id| *id).unwrap();
    assert!(app.mount(each(keyed).children(|_| text())).is_err());
    assert!(app.tree().is_empty());
    owner.owner().dispose();
    assert!(app.mount(each(keyed).children(|_| text())).is_err());
    assert!(app.tree().is_empty());
}

#[test]
fn disposing_a_live_order_source_reports_an_error_and_allows_owned_cleanup() {
    for keyed in [false, true] {
        let app = App::memory();
        let owner = app.scope().owner().child();
        if keyed {
            let source = owner.keyed_list(vec![1usize], |id| *id).unwrap();
            app.mount(each(source).children(|_| text())).unwrap();
        } else {
            let source = owner.cage(vec![1usize]);
            app.mount(each(source).key(|id| *id).children(|_| text()))
                .unwrap();
        }
        owner.dispose();
        assert!(app.flush().is_err());
        // A faulted App still owns and releases all row scopes on drop.
        let runtime = app.shared_runtime();
        drop(app);
        assert_eq!(runtime.stats().nodes, 0);
    }
}

#[test]
fn partial_eq_and_custom_equal_skip_unchanged_row_value_revisions() {
    #[derive(Clone, PartialEq)]
    struct Item {
        id: usize,
        label: String,
    }

    let app = App::memory();
    let source = app.scope().cage(vec![
        Item {
            id: 1,
            label: "one".into(),
        },
        Item {
            id: 2,
            label: "two".into(),
        },
        Item {
            id: 3,
            label: "three".into(),
        },
    ]);
    let value_evals = Rc::new(RefCell::new([0usize; 3]));
    let index_evals = Rc::new(RefCell::new([0usize; 3]));
    let values = value_evals.clone();
    let indices = index_evals.clone();
    app.mount(
        each(source)
            .key(|item| item.id)
            .partial_eq()
            .children(move |row| {
                let slot = row.key() - 1;
                let values = values.clone();
                let indices = indices.clone();
                let pos = row.index.map(move |idx| {
                    indices.borrow_mut()[slot] += 1;
                    *idx
                });
                text().content(row.value.map(move |item| {
                    values.borrow_mut()[slot] += 1;
                    format!("{}:{}", pos.get(), item.label)
                }))
            }),
    )
    .unwrap();
    assert_eq!(*value_evals.borrow(), [1, 1, 1]);
    assert_eq!(*index_evals.borrow(), [1, 1, 1]);

    // Mutate only row 2: rows 1 and 3 must not re-evaluate value or index bonds.
    source.revise(|items| items[1].label = "two!".into());
    app.flush().unwrap();
    assert_eq!(*value_evals.borrow(), [1, 2, 1]);
    assert_eq!(*index_evals.borrow(), [1, 1, 1]);

    // Swap rows 1 and 3 without changing their payloads: only moved indices update.
    source.revise(|items| items.swap(0, 2));
    app.flush().unwrap();
    assert_eq!(*index_evals.borrow(), [2, 1, 2]);
    assert_eq!(*value_evals.borrow(), [2, 2, 2]);

    // Custom `.equal(...)` works without `PartialEq` and runs untracked.
    #[derive(Clone)]
    struct Custom {
        id: usize,
        revision: u32,
        text: &'static str,
    }
    let app = App::memory();
    let unrelated = app.scope().cage(0usize);
    let rows = app.scope().cage(vec![
        Custom {
            id: 1,
            revision: 1,
            text: "a",
        },
        Custom {
            id: 2,
            revision: 1,
            text: "b",
        },
    ]);
    let custom_evals = Rc::new(Cell::new(0usize));
    let calls = custom_evals.clone();
    app.mount(
        each(rows)
            .key(|row| row.id)
            .equal(move |left, right| {
                let _ = unrelated.get();
                left.revision == right.revision
            })
            .children(move |row| {
                let calls = calls.clone();
                text().content(row.value.map(move |item| {
                    calls.set(calls.get() + 1);
                    item.text.to_string()
                }))
            }),
    )
    .unwrap();
    assert_eq!(custom_evals.get(), 2);
    let structural_runs = app.runtime_stats().structural_runs;
    unrelated.revise(|value| *value = 99);
    app.flush().unwrap();
    assert_eq!(app.runtime_stats().structural_runs, structural_runs);

    rows.revise(|items| {
        items[0].text = "ignored-same-revision";
        items[1].revision = 2;
        items[1].text = "b2";
    });
    app.flush().unwrap();
    assert_eq!(custom_evals.get(), 3);
}
