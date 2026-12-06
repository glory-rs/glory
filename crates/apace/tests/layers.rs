#![cfg(not(target_arch = "wasm32"))]
use glory_apace::Renderer;
use glory_render::*;

fn layer() -> Descriptor {
    let mut d = Descriptor::new(Props::View);
    d.role = Some(Role::Tooltip);
    d.semantics = Some(Box::new(Semantics {
        id: Some(SemanticId::new("layer").unwrap()),
        layer: Some(Layer {
            modal: false,
            focus: LayerFocus::Preserve,
            ..Default::default()
        }),
        ..Default::default()
    }));
    d
}
#[test]
fn native_unimplemented_tooltip_layers_reject_before_mutation_and_keep_prefix() {
    let runtime = RuntimeId::new();
    let mut renderer = Renderer::new(runtime);
    let error = Error::Unsupported("native top layers");
    let d = layer();
    assert_eq!(renderer.preflight((d).view(), None), Err(error.clone()));
    let mut ids = NodeIds::new(runtime);
    let first = ids.allocate();
    let rejected = ids.allocate();
    assert_eq!(
        renderer.apply(&[
            Mutation::Create {
                id: first,
                node: std::rc::Rc::new(Descriptor::new(Props::View))
            },
            Mutation::Place {
                id: first,
                parent: None,
                before: None
            },
            Mutation::Create {
                id: rejected,
                node: std::rc::Rc::new(d.clone())
            },
        ]),
        Err(glory_render::ApplyError::new(
            error.clone(),
            glory_render::Receipt { applied: 2 },
            2
        ))
    );
    assert_eq!(renderer.stats().applied, 2);
    assert_eq!(renderer.stats().nodes, 1);
    renderer
        .request(Query::Bounds(first), QueryToken(1))
        .unwrap();
    let mut inputs = Vec::new();
    renderer.drain(&mut inputs);
    assert!(matches!(
        inputs.as_slice(),
        [Input::Response {
            applied: 2,
            result: Ok(_),
            ..
        }]
    ));
    let patch = Patch::Semantics(Change::Set(d.semantics));
    assert_eq!(
        renderer.preflight((Descriptor::new(Props::View)).view(), Some(&patch)),
        Err(error.clone())
    );
    assert_eq!(
        renderer.apply(&[Mutation::Patch { id: first, patch }]),
        Err(glory_render::ApplyError::new(
            error,
            glory_render::Receipt { applied: 2 },
            0
        ))
    );
    assert_eq!(renderer.stats().applied, 2);
}
