use glory_render::*;

use crate::*;

#[derive(Default)]
struct Record(Vec<Op>);
impl Sink for Record {
    fn apply(&mut self, op: Op) -> Result<(), Error> {
        self.0.push(op);
        Ok(())
    }
}

#[test]
fn swipe_axis_revision_keep_clear_and_reset_match_full_shape_oracle() {
    let mut base = Descriptor::new(Props::View);
    base.focus = FocusMode::TabStop;
    base.semantics = Some(Box::new(Semantics {
        swipe_capture: Some(SwipeCapture {
            axis: Orientation::Horizontal,
            revision: 1,
        }),
        ..Default::default()
    }));
    for patch in [
        Patch::Semantics(Change::Keep),
        Patch::Semantics(Change::Set(Some(Box::new(Semantics {
            swipe_capture: Some(SwipeCapture {
                axis: Orientation::Vertical,
                revision: 2,
            }),
            ..Default::default()
        })))),
        Patch::Semantics(Change::Set(Some(Box::new(Semantics::default())))),
        Patch::Semantics(Change::Clear),
    ] {
        let next = base.patched(patch.clone()).unwrap();
        let expected = crate::difference(
            &shape(&base).unwrap(),
            &shape(&next).unwrap(),
            false,
            false,
            false,
        )
        .unwrap();
        let runtime = RuntimeId::new();
        let id = NodeIds::new(runtime).allocate();
        let mut mapper = Mapper::new(runtime);
        let mut sink = Record::default();
        mapper
            .apply(
                &[
                    Mutation::Create {
                        id,
                        node: std::rc::Rc::new(base.clone()),
                    },
                    Mutation::Place {
                        id,
                        parent: None,
                        before: None,
                    },
                ],
                &mut sink,
            )
            .unwrap();
        sink.0.clear();
        mapper
            .apply(&[Mutation::Patch { id, patch }], &mut sink)
            .unwrap();
        assert!(matches!(&sink.0[0], Op::Patch { edits, .. } if edits == &expected));
    }
    assert!(crate::BASE_CSS.contains("touch-action:pan-y pinch-zoom"));
    let shaped = shape(&base).unwrap();
    let Kind::Element { attributes, .. } = &shaped.pieces[0].kind else {
        panic!()
    };
    assert_eq!(attributes["data-gly-swipe-axis"], "horizontal");
    assert_eq!(attributes["data-gly-swipe-revision"], "1");
}
