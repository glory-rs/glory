use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use glory_render::*;
use glory_ui::{App, Widget, rich_editor};

fn document(text: &str) -> Arc<RichDocument> {
    Arc::new(
        RichDocument::default()
            .replace(Default::default(), text, Default::default())
            .unwrap()
            .0,
    )
}
fn input(text: &str, revision: u64, composing: bool) -> Event {
    Event::RichEdit(Box::new(RichSnapshot {
        document: document(text),
        selection: Default::default(),
        revision,
        composing,
    }))
}

#[test]
fn widget_commits_once_rejects_stale_input_and_restores_on_veto() {
    let app = App::memory();
    let state = Rc::new(RefCell::new(vec![]));
    let sink = state.clone();
    let window = RichWindow::new(12, document("base")).unwrap();
    let reference = app.scope().cage(None);
    let mounted = rich_editor()
        .node_ref(reference)
        .window(window, move |edit| {
            if edit.after().document().plain_text() == "veto" {
                return false;
            }
            sink.borrow_mut()
                .push((edit.removed(), edit.after().document().plain_text()));
            true
        })
        .mount(app.scope())
        .unwrap();
    let node = mounted.roots()[0];
    assert_eq!(reference.get(), Some(node));
    let current = || app.scope().rich_editor_value(node).unwrap();
    let (_, first) = current();
    app.dispatch(node, input("zhong", first, true)).unwrap();
    assert!(state.borrow().is_empty());
    assert_eq!(current(), (document("base"), first));
    app.dispatch(node, input("中文\ntext", first, false))
        .unwrap();
    let (doc, second) = current();
    assert_eq!(doc, document("中文\ntext"));
    assert!(second > first);
    assert!(!app.dispatch(node, input("stale", first, false)).unwrap());
    app.dispatch(node, input("veto", second, false)).unwrap();
    let (doc, third) = current();
    assert_eq!(doc, document("中文\ntext"));
    assert!(third > second);
    app.dispatch(node, input("中文\nupdated", third, false))
        .unwrap();
    assert_eq!(
        *state.borrow(),
        vec![
            (12..13, "中文\ntext".to_string()),
            (13..14, "中文\nupdated".to_string())
        ]
    );
    drop(mounted);
    app.flush().unwrap();
    assert_eq!(reference.get(), None);
    assert_eq!(Rc::strong_count(&state), 1);
}

#[test]
fn toolbar_edits_and_undo_keep_the_mounted_editor_live() {
    let app = App::memory();
    let base = RichWindow::new(22, document("one\ntwo")).unwrap();
    let edits = Rc::new(RefCell::new(Vec::new()));
    let out = edits.clone();
    let mounted = rich_editor()
        .window(base.clone(), move |change| {
            out.borrow_mut().push(change.clone());
            true
        })
        .mount(app.scope())
        .unwrap();
    let node = mounted.roots()[0];
    let selection = RichSelection {
        anchor: RichPoint {
            block: 23,
            offset: 3,
        },
        focus: RichPoint {
            block: 22,
            offset: 1,
        },
    };
    let bold = base
        .format(selection, RichFormat::Bold(true))
        .unwrap()
        .unwrap();
    let rev = app
        .scope()
        .set_rich_document(node, bold.after().document().clone())
        .unwrap();
    let next = bold
        .after()
        .replace(selection, "word", RichMarks::default())
        .unwrap()
        .unwrap();
    let snapshot = RichSnapshot {
        document: next.after().document().clone(),
        selection: next.after().to_local(next.selection()).unwrap(),
        revision: rev,
        composing: false,
    };
    app.dispatch(node, Event::RichEdit(Box::new(snapshot)))
        .unwrap();
    let edits = edits.borrow();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].before().document(), bold.after().document());
    assert_eq!(edits[0].after().document().plain_text(), "oword");
    assert_eq!(
        edits[0].selection(),
        RichSelection::collapsed(RichPoint {
            block: 22,
            offset: 5
        })
    );
    let undo = edits[0].before().document().clone();
    drop(edits);
    let rev = app.scope().set_rich_document(node, undo).unwrap();
    app.dispatch(node, input("another edit", rev, false))
        .unwrap();
    assert_eq!(
        app.scope().rich_editor_value(node).unwrap().0.plain_text(),
        "another edit"
    );
}
