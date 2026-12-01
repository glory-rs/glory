use super::*;
use glory_render::{
    Action, ButtonProps, ClipboardText, Descriptor, EventKind, NodeIds, Props, Semantics,
};
#[test]
fn stream_private_renderer_refuses_clipboard_actions_and_nonphysical_source_patch_emits_no_edits() {
    let runtime = RuntimeId::new();
    let id = NodeIds::new(runtime).allocate();
    let mut renderer = Renderer {
        mapper: Rc::new(RefCell::new(Mapper::new(runtime))),
        edits: Rc::new(RefCell::new(edits::Edits::new(4096))),
        inputs: Vec::new(),
        receipt: Receipt::default(),
    };
    let mut node = Descriptor::new(Props::Button(ButtonProps {
        label: "Copy".into(),
        ..Default::default()
    }));
    node.semantics = Some(Box::new(Semantics {
        clipboard: Some(ClipboardText {
            text: "private old".into(),
            revision: 0,
        }),
        ..Default::default()
    }));
    let nodes = [
        Mutation::Create {
            id,
            node: Box::new(node),
        },
        Mutation::Place {
            id,
            parent: None,
            before: None,
        },
    ];
    let mut sync = crate::Renderer::new(runtime);
    sync.apply(&nodes).unwrap();
    renderer.apply(&nodes).unwrap();
    renderer.listen(id, EventKind::Clipboard, true).unwrap();
    assert!(!renderer.capabilities().clipboard_write);
    for (action, expected) in [
        (
            Action::CopyText {
                node: id,
                revision: 0,
                request: 1,
            },
            glory_render::Error::Unsupported("SSR has no physical actions"),
        ),
        (
            Action::CopyText {
                node: id,
                revision: 1,
                request: 0,
            },
            glory_render::Error::InvalidProps(
                "clipboard request requires the exact source revision and a positive identity",
            ),
        ),
        (
            Action::Focus(id),
            glory_render::Error::Unsupported("SSR has no physical actions"),
        ),
    ] {
        assert_eq!(sync.action(action), Err(expected.clone()));
        assert_eq!(renderer.action(action), Err(expected));
    }
    let before = renderer.mapper.borrow().html().unwrap();
    renderer
        .apply(&[Mutation::Patch {
            id,
            patch: glory_render::Patch::Semantics(glory_render::Change::Set(Some(Box::new(
                Semantics {
                    clipboard: Some(ClipboardText {
                        text: "private new".into(),
                        revision: 1,
                    }),
                    ..Default::default()
                },
            )))),
        }])
        .unwrap();
    assert_eq!(renderer.mapper.borrow().html().unwrap(), before);
    assert!(!before.contains("private") && !before.contains("clipboard"));
    assert_eq!(renderer.receipt.applied, 3);
}
