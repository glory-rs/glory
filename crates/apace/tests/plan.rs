#![cfg(not(target_arch = "wasm32"))]

use glory_apace::Renderer;
use glory_html::Part;
use glory_render::style::Style;
use glory_render::{
    Change, CheckMode, CheckProps, Descriptor, Input, InputProps, Mutation, NodeIds, Patch, Plan,
    PlanNode, Props, Query, QueryToken, QueryValue, Render, RuntimeId, TextProps,
};

#[test]
fn plan_instantiation_wires_groups_controls_and_avoiding_redundant_detached_writes() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let mut renderer = Renderer::new(runtime);

    let mut root = Descriptor::new(Props::View);
    root.style = Style::new().width(glory_render::style::Length::Px(240.0));
    let group = Descriptor::new(Props::Group);
    let label = Descriptor::new(Props::Text(TextProps {
        content: "Plan row".into(),
        ..Default::default()
    }));
    let editor = Descriptor::new(Props::Input(InputProps {
        value: "initial".into(),
        ..Default::default()
    }));
    let check = Descriptor::new(Props::Check(CheckProps {
        checked: true,
        mode: CheckMode::Checkbox,
        ..Default::default()
    }));

    let plan = Plan::new(vec![
        PlanNode {
            parent: None,
            descriptor: root,
        },
        PlanNode {
            parent: Some(0),
            descriptor: group,
        },
        PlanNode {
            parent: Some(1),
            descriptor: label,
        },
        PlanNode {
            parent: Some(1),
            descriptor: editor,
        },
        PlanNode {
            parent: Some(0),
            descriptor: check,
        },
    ])
    .unwrap();

    for index in 0..2 {
        let root_id = ids.allocate();
        let group_id = ids.allocate();
        let label_id = ids.allocate();
        let editor_id = ids.allocate();
        let check_id = ids.allocate();

        let writes_before = renderer.stats().property_writes;
        renderer
            .apply(&[Mutation::CreatePlan {
                plan: plan.clone(),
                ids: vec![root_id, group_id, label_id, editor_id, check_id],
            }])
            .unwrap();
        let detached_writes = renderer.stats().property_writes - writes_before;
        // Initial detached creation writes only once per declared live property
        // (Input disabled + Check checked/disabled/indeterminate = 4), not once
        // per ancestor placement inside the detached Plan.
        assert_eq!(detached_writes, 4, "instance {index}");

        renderer
            .apply(&[Mutation::Place {
                id: root_id,
                parent: None,
                before: None,
            }])
            .unwrap();

        let token = QueryToken(10 + index);
        renderer.request(Query::Bounds(root_id), token).unwrap();
        let mut responses = Vec::new();
        renderer.drain(&mut responses);
        assert!(matches!(
            responses.as_slice(),
            [Input::Response {
                result: Ok(QueryValue::Bounds(bounds)),
                ..
            }] if (bounds.width - 240.0).abs() < 0.5 && bounds.height > 0.0
        ));

        let check_engine = renderer.engine_id(check_id, Part::Control).unwrap();
        let editor_engine = renderer.engine_id(editor_id, Part::Main).unwrap();
        renderer.inspect(|doc| {
            let check_el = doc.get_node(check_engine).unwrap().element_data().unwrap();
            assert_eq!(check_el.checkbox_input_checked(), Some(true));
            let editor_el = doc.get_node(editor_engine).unwrap().element_data().unwrap();
            assert_eq!(
                editor_el.attr(apace_dom::LocalName::from("value")),
                Some("initial")
            );
        });

        renderer
            .apply(&[Mutation::Patch {
                id: editor_id,
                patch: Patch::Value {
                    value: Change::Set(format!("updated-{index}")),
                    revision: 1,
                },
            }])
            .unwrap();
        renderer.inspect(|doc| {
            let editor_el = doc.get_node(editor_engine).unwrap().element_data().unwrap();
            let expected = format!("updated-{index}");
            assert_eq!(
                editor_el.attr(apace_dom::LocalName::from("value")),
                Some(expected.as_str())
            );
        });
    }
}

#[test]
fn group_rooted_plan_attaches_and_suspends_all_members_atomically() {
    let runtime = RuntimeId::new();
    let mut ids = NodeIds::new(runtime);
    let mut renderer = Renderer::new(runtime);

    let mut first = Descriptor::new(Props::View);
    first.style = Style::new()
        .width(glory_render::style::Length::Px(80.0))
        .height(glory_render::style::Length::Px(24.0));
    let mut second = Descriptor::new(Props::View);
    second.style = Style::new()
        .width(glory_render::style::Length::Px(120.0))
        .height(glory_render::style::Length::Px(24.0));

    let plan = Plan::new(vec![
        PlanNode {
            parent: None,
            descriptor: Descriptor::new(Props::Group),
        },
        PlanNode {
            parent: Some(0),
            descriptor: first,
        },
        PlanNode {
            parent: Some(0),
            descriptor: second,
        },
    ])
    .unwrap();

    let group_id = ids.allocate();
    let first_id = ids.allocate();
    let second_id = ids.allocate();
    renderer
        .apply(&[
            Mutation::CreatePlan {
                plan,
                ids: vec![group_id, first_id, second_id],
            },
            Mutation::Place {
                id: group_id,
                parent: None,
                before: None,
            },
        ])
        .unwrap();

    renderer
        .request(Query::Bounds(second_id), QueryToken(1))
        .unwrap();
    let mut out = Vec::new();
    renderer.drain(&mut out);
    assert!(matches!(
        out.as_slice(),
        [Input::Response {
            result: Ok(QueryValue::Bounds(bounds)),
            ..
        }] if (bounds.width - 120.0).abs() < 0.5
    ));

    renderer
        .apply(&[
            Mutation::Suspend { id: group_id },
            Mutation::Dispose { id: group_id },
        ])
        .unwrap();
    assert_eq!(renderer.stats().nodes, 0);
}
