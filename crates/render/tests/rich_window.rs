use std::sync::Arc;

use glory_render::*;

fn paragraph(value: &str) -> RichBlock {
    RichBlock {
        kind: RichBlockKind::Paragraph,
        runs: vec![RichRun {
            text: value.to_owned(),
            marks: Default::default(),
        }],
    }
}
fn at(block: usize, offset: usize) -> RichPoint {
    RichPoint { block, offset }
}
fn snapshot(blocks: Vec<RichBlock>, selection: RichSelection) -> RichSnapshot {
    RichSnapshot {
        document: Arc::new(RichDocument::new(blocks).unwrap()),
        revision: 1,
        composing: false,
        selection,
    }
}
#[test]
fn long_flow_reads_only_bounded_windows_and_keeps_unrelated_objects() {
    #[derive(Debug, PartialEq)]
    enum Object {
        Image(Box<[u8]>),
        Table(Vec<Vec<RichPart<()>>>),
        PageBreak,
    }
    let mut source: Vec<_> = (0..10000)
        .map(|i| RichPart::Text(paragraph(&format!("section {i}"))))
        .collect();
    source.push(RichPart::Object(Object::Image(
        vec![42; 1024].into_boxed_slice(),
    )));
    let mut cell = vec![RichPart::Text(paragraph("old"))];
    let window = RichWindow::at(&cell, 0).unwrap().unwrap();
    let edit = window
        .edit(&snapshot(vec![paragraph("new")], Default::default()))
        .unwrap()
        .unwrap();
    edit.apply(&mut cell).unwrap();
    source.push(RichPart::Object(Object::Table(vec![cell])));
    source.push(RichPart::Object(Object::PageBreak));
    source.push(RichPart::Text(paragraph("last")));
    let mut count = 0;
    let first = RichWindow::project(
        0,
        source.iter().map(|p| {
            count += 1;
            match p {
                RichPart::Text(b) => b,
                _ => panic!(),
            }
        }),
    )
    .unwrap()
    .unwrap();
    assert!(count <= MAX_RICH_BLOCKS);
    assert!(first.range().end <= count);
    let tail = RichWindow::at(&source, 9998).unwrap().unwrap();
    assert_eq!(tail.range(), 9998..10000);
    assert!(RichWindow::at(&source, 10000).unwrap().is_none());
    let RichPart::Object(Object::Image(image)) = &source[10000] else {
        panic!()
    };
    let ptr = image.as_ptr();
    let change = tail
        .edit(&snapshot(
            vec![paragraph("section 9998"), paragraph("A"), paragraph("B")],
            RichSelection {
                anchor: at(2, 1),
                focus: at(1, 0),
            },
        ))
        .unwrap()
        .unwrap();
    assert_eq!(change.removed(), 9999..10000);
    assert_eq!(change.inserted().len(), 2);
    assert_eq!(
        change.selection(),
        RichSelection {
            anchor: at(10000, 1),
            focus: at(9999, 0)
        }
    );
    change.apply(&mut source).unwrap();
    assert!(change.apply(&mut source).is_err());
    assert!(matches!(&source[10001],RichPart::Object(Object::Image(bytes)) if bytes.as_ptr()==ptr));
    change.undo(&mut source).unwrap();
    assert_eq!(source.len(), 10004);
    assert!(matches!(&source[10000],RichPart::Object(Object::Image(bytes)) if bytes.as_ptr()==ptr));
    assert!(
        matches!(&source[10001],RichPart::Object(Object::Table(rows)) if rows[0][0]==RichPart::Text(paragraph("new")))
    );
    assert_eq!(source[10002], RichPart::Object(Object::PageBreak));
    assert_eq!(source[10003], RichPart::Text(paragraph("last")));
}
#[test]
fn mixed_marks_and_backward_selection_survive_a_multi_paragraph_edit() {
    let mut source: Vec<RichPart<()>> = ["before", "a🦀b", "word", "after"]
        .into_iter()
        .map(|s| RichPart::Text(paragraph(s)))
        .collect();
    let window = RichWindow::at(&source, 1).unwrap().unwrap();
    let selection = RichSelection {
        anchor: at(2, 2),
        focus: at(1, 3),
    };
    let local = window.to_local(selection).unwrap();
    assert_eq!(window.to_source(local).unwrap(), selection);
    for invalid in [at(1, 2), at(0, 0), at(4, 0), at(2, 99)] {
        assert!(window.to_local(RichSelection::collapsed(invalid)).is_err());
    }
    let doc = window
        .document()
        .format(local, RichFormat::Bold(true))
        .unwrap();
    let mut update = snapshot(doc.blocks, local);
    update.composing = true;
    assert!(window.edit(&update).unwrap().is_none());
    update.composing = false;
    let edit = window.edit(&update).unwrap().unwrap();
    assert_eq!(edit.removed(), 1..3);
    assert_eq!(edit.selection(), selection);
    assert_eq!(edit.unchanged_edges(), (3, 2));
    assert_eq!(edit.inserted()[0].runs[0].text, "a🦀");
    assert!(edit.inserted()[0].runs[1].marks.bold);
    assert!(edit.inserted()[1].runs[0].marks.bold);
    source[2] = RichPart::Object(());
    assert!(edit.apply(&mut source).is_err());
    assert_eq!(source[1], RichPart::Text(paragraph("a🦀b")));
}
#[test]
fn budgets_and_indices_are_checked_before_projection() {
    let full = paragraph(&"x".repeat(MAX_RICH_TEXT_BYTES));
    let tiny = paragraph("x");
    assert_eq!(
        RichWindow::project(5, [&tiny, &full])
            .unwrap()
            .unwrap()
            .range(),
        5..6
    );
    assert_eq!(
        RichWindow::project(6, [&full, &tiny])
            .unwrap()
            .unwrap()
            .range(),
        6..7
    );
    let huge = paragraph(&"x".repeat(MAX_RICH_TEXT_BYTES + 1));
    assert!(RichWindow::project(0, [&huge]).is_err());
    assert!(RichWindow::project(usize::MAX, [&tiny]).is_err());
    assert!(RichWindow::at::<()>(&[], 1).is_err());
    assert!(RichWindow::at::<()>(&[], 0).unwrap().is_none());
    let mut invalid = paragraph("x");
    invalid.runs.push(RichRun::default());
    assert!(RichWindow::project(0, [&invalid]).is_err());
}

#[test]
fn changed_run_edges_never_overlap_or_split_utf16_pairs() {
    let block = paragraph("a🦀b");
    let window = RichWindow::project(4, [&block]).unwrap().unwrap();
    for (new, edges) in [
        ("a🦀xb", (3, 1)),
        ("a🦀b🦀b", (4, 0)),
        ("ab", (1, 1)),
        ("a😀b", (1, 1)),
    ] {
        let edit = window
            .edit(&snapshot(vec![paragraph(new)], Default::default()))
            .unwrap()
            .unwrap();
        assert_eq!(edit.unchanged_edges(), edges);
    }
    let change = window
        .replace(RichSelection::collapsed(at(4, 1)), "\n", Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(change.unchanged_edges(), (1, 3));
    assert!(
        window
            .replace(
                RichSelection {
                    anchor: at(4, 0),
                    focus: at(5, 0)
                },
                "",
                Default::default()
            )
            .is_err()
    );
}
