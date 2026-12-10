use glory as renamed;
use glory::display::*;

#[test]
fn dense_xml_views_preserve_action_order_at_the_default_recursion_limit() {
    fn next(counter: &std::cell::Cell<usize>, value: usize) -> usize {
        assert_eq!(counter.get(), value);
        counter.set(value + 1);
        value
    }

    macro_rules! dense {
        ($counter:expr; $($index:literal),+) => {
            renamed::view! {
                <div> $(<span title={next($counter, $index * 2)}>{next($counter, $index * 2 + 1)}</span>)+ </div>
            }
        };
    }

    let counter = std::cell::Cell::new(0);
    let view = dense!(&counter;
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
        16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
        32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47,
        48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
    );
    assert_eq!(counter.get(), 128);
    let runtime = Runtime::new();
    view.validate(&runtime.scope()).unwrap();
    assert_eq!(view.template().cached().unwrap().slots.len(), 128);
    #[cfg(feature = "ssr")]
    {
        let html = glory::ssr::render(view).unwrap();
        assert!(html.contains("title=\"0\""));
        assert!(html.contains("title=\"126\""));
        assert!(html.contains(">127</span>"));
    }
}

#[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
#[test]
fn incremental_stream_accepts_raw_templates_with_widget_outlets() {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    let mut stream = glory::ssr::stream_with(
        glory::resources::Resources::default(),
        glory::ssr::stream::Config::default(),
        |_, _| renamed::view! {<div>"raw"<{glory::ui::button()} label="widget"/></div>},
    )
    .unwrap();
    let Poll::Ready(Some(Ok(frame))) =
        pin!(stream.next_frame()).poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("shell")
    };
    assert!(
        frame.body().contains("raw")
            && frame.body().contains("widget")
            && frame.body().contains("gly:slot:")
    );
    let html = frame
        .to_html(&glory::ssr::stream::Bootstrap {
            root_id: "root".into(),
            data_id: "data".into(),
            script_url: "/stream.js".into(),
            nonce: None,
        })
        .unwrap();
    assert!(
        html.contains("\"display\"")
            && html.contains("\"declaration\"")
            && html.contains("\"outlet\"")
    );
}

const LABEL: Field = Field::new("label");
const CLASS: Field = Field::new("class");
const CLICK: Click = Click::new("click");
const BODY: Outlet = Outlet::new("body");
static HAND: Template = Template::new(&[div(
    &[bind_attr("class", CLASS)],
    &[
        span(&[], &[field(LABEL)]),
        button(&[attr("type", "button"), on_click(CLICK)], &[text("+\"🙂")]),
        div(&[children(BODY)], &[]),
    ],
)]);
static XML: Template = renamed::template! {
    <div field:class={CLASS}>
        <span><field slot={LABEL}/></span>
        <button type="button" on:click={CLICK}>"+\"🙂"</button>
        <div children={BODY}/>
    </div>
};

#[test]
fn handwritten_and_xml_declarations_have_identical_wire_and_slots() {
    let a = HAND.compile().unwrap();
    let b = XML.compile().unwrap();
    assert_eq!(a.wire, b.wire);
    assert_eq!(a.node_count, b.node_count);
    assert_eq!(
        a.slots.iter().map(|s| (s.name, s.kind)).collect::<Vec<_>>(),
        b.slots.iter().map(|s| (s.name, s.kind)).collect::<Vec<_>>()
    );
}
#[test]
fn live_xml_uses_the_same_declaration_and_does_not_run_computations_during_construction() {
    let runtime = glory::Runtime::new();
    let scope = runtime.scope();
    let label: glory::Vary<String> = scope.cage("a".to_owned()).into();
    let called = std::rc::Rc::new(std::cell::Cell::new(0));
    let calls = called.clone();
    let live = renamed::view! {
        <div class={move || {calls.set(calls.get()+1);"counter"}}>
            <span>{label}</span>
            <button type="button" on:click={|| {}}>"+\"🙂"</button>
            <div children={BODY}/>
        </div>
    };
    assert_eq!(
        live.template().compile().unwrap().wire,
        HAND.compile().unwrap().wire
    );
    live.validate(&scope).unwrap();
    assert_eq!(called.get(), 0);
    assert_eq!(
        runtime.stats().nodes,
        1,
        "configuration does not install observers"
    );
}
#[test]
fn handwritten_bindings_can_skip_slots_and_bind_in_reverse_order() {
    let runtime = glory::Runtime::new();
    view(&HAND)
        .on_click(CLICK, || {})
        .bind(LABEL, "second binding")
        .validate(&runtime.scope())
        .unwrap();
}
#[test]
fn configuration_rejects_wrong_kind_duplicates_foreign_and_disposed_inputs() {
    let runtime = glory::Runtime::new();
    let scope = runtime.scope();
    assert!(
        view(&HAND)
            .bind(Field::new("click"), "wrong")
            .validate(&scope)
            .is_err()
    );
    assert!(
        view(&HAND)
            .bind(LABEL, "a")
            .bind(LABEL, "b")
            .validate(&scope)
            .is_err()
    );
    assert!(
        view(&HAND)
            .on_click(Click::new("label"), || {})
            .validate(&scope)
            .is_err()
    );
    let other = glory::Runtime::new();
    let other_scope = other.scope();
    let foreign = other_scope.cage(1);
    assert!(view(&HAND).bind(LABEL, foreign).validate(&scope).is_err());
    let child = scope.child();
    let retired = child.cage(2);
    drop(child);
    assert!(view(&HAND).bind(LABEL, retired).validate(&scope).is_err());
    assert_eq!(runtime.stats().nodes, 0);
}
#[renamed::widget(renamed)]
fn Counter(scope: &Scope, initial: i32) -> impl Widget {
    let count = scope.cage(initial);
    renamed::view! {<span>{count}</span>}
}
#[test]
fn widget_tags_preserve_sparse_templates_and_real_outlets() {
    fn is_view(_: impl Widget) {}
    is_view(renamed::view! {<Counter initial={3}/>});
    let nested = renamed::view! {<div>"before"<Counter initial={4}/><span>"after"</span></div>};
    let definition = nested.template().compile().unwrap();
    assert_eq!(definition.node_count, 5);
    assert!(definition.wire.contains("[2]"));
    assert_eq!(definition.slots[0].kind, glory::html::template::Kind::Range);
}
#[test]
fn fragments_and_plain_values_do_not_require_a_widget_or_a_bond() {
    let runtime = glory::Runtime::new();
    let scope = runtime.scope();
    let count = scope.cage(2);
    let literal = count.get();
    let view = renamed::view! {<><span>{literal}</span><span>{move || count.get()*2}</span></>};
    view.validate(&scope).unwrap();
    assert_eq!(runtime.stats().nodes, 1);
    assert_eq!(view.template().compile().unwrap().slots.len(), 2);
}

#[test]
fn rust_blocks_can_prepare_owned_captures_and_return_a_reactive_closure() {
    let runtime = glory::Runtime::new();
    let scope = runtime.scope();
    let count = scope.cage(2);
    let value = std::rc::Rc::new("prefix".to_owned());
    let display = renamed::view! {
        <span title={let label=value.clone();move || format!("{label} {}",count.get())}>
            {let label=value.clone();move || format!("{label} {}",count.get()*2)}
        </span>
    };
    display.validate(&scope).unwrap();
    assert_eq!(runtime.stats().nodes, 1);
    assert_eq!(std::rc::Rc::strong_count(&value), 3);
}

#[renamed::widget(renamed)]
fn Panel(children: glory::ui::Children) -> impl Widget {
    renamed::view! {<div><Content value={children}/></div>}
}
#[renamed::widget(renamed)]
fn Simple(scope: &Scope, initial: i32) -> impl Widget {
    let value = scope.cage(initial);
    renamed::view! {<span>{value}</span>}
}
#[test]
fn structural_content_widgets_and_fields_share_the_public_api() {
    let runtime = glory::Runtime::new();
    let scope = runtime.scope();
    let source = scope
        .keyed_list(vec![(1usize, "hello".to_owned())], |r| r.0)
        .unwrap();
    let flag = scope.cage(true);
    let config = renamed::view! {
        <Panel>
            <Each each={source} children={move |row| {
                let text=row.field("text",|r|&r.1,|r|&mut r.1);
                renamed::view! {<><span>{text}</span><Simple initial={3}/></>}
            }}/>
            <Show when={move || flag.get()} fallback={||renamed::view!{<span>"no"</span>}}>
                <Simple initial={2}/>
            </Show>
        </Panel>
    };
    fn is_view(_: impl Widget) {}
    is_view(config);
    struct Data {
        label: String,
    }
    let value = scope.cage(Data { label: "x".into() });
    let label = renamed::field!(value.label);
    label.revise(|v| v.push('!'));
    assert_eq!(value.with(|v| v.label.clone()), "x!");
    let foreign = glory::Runtime::new();
    let foreign_scope = foreign.scope();
    let other = foreign_scope
        .keyed_list(Vec::<usize>::new(), |v| *v)
        .unwrap();
    assert!(
        view(&HAND)
            .child(
                BODY,
                each(other).children(|v| renamed::view! {<span>{*v.key()}</span>})
            )
            .validate(&scope)
            .is_err()
    );
}
#[test]
fn class_flags_keep_static_class_data_and_typed_boolean_contracts() {
    let rt = glory::Runtime::new();
    let scope = rt.scope();
    let active = scope.cage(false);
    let view =
        renamed::view! {<div class="base active" class:active={active} class:other={move||true}/>};
    view.validate(&scope).unwrap();
    let compiled = view.template().compile().unwrap();
    assert_eq!(
        compiled.slots[0].kind,
        glory::html::template::Kind::Class("active", true)
    );
    assert_eq!(
        compiled.slots[1].kind,
        glory::html::template::Kind::Class("other", false)
    );
    assert_eq!(rt.stats().nodes, 1);
}

#[renamed::widget(renamed)]
fn Badge(label: Vary<String>, subtitle: Option<String>) -> impl Widget {
    glory::ui::col().fill((
        glory::ui::text().content(label),
        glory::ui::text().content(subtitle.unwrap_or_else(|| "none".into())),
    ))
}

#[test]
fn widget_optional_and_vary_props_and_semantic_event_attributes_work_in_view() {
    use std::cell::Cell;
    use std::rc::Rc;

    let app = glory::App::memory();
    let dynamic = app.scope().cage("live".to_owned());
    let derived = dynamic.map(|value| format!("{value}!"));
    let clicks = Rc::new(Cell::new(0usize));
    let counter = clicks.clone();
    app.mount(renamed::view! {
        <>
            <Badge label="static"/>
            <Badge label={dynamic} subtitle={Some("sub".into())}/>
            <Badge label={derived} subtitle={None}/>
            <{glory::ui::button()} label="Fire" on:activate={move |_| counter.set(counter.get() + 1)}/>
        </>
    })
    .unwrap();
    let roots = app.tree().roots().to_vec();
    assert_eq!(roots.len(), 4);
    let button_id = roots[3];
    assert!(
        app.dispatch(button_id, glory::render::Event::Activate)
            .unwrap()
    );
    assert_eq!(clicks.get(), 1);

    dynamic.revise(|value| *value = "updated".into());
    app.flush().unwrap();
    let second_badge = app.tree().node(roots[1]).unwrap().children[0];
    let third_badge = app.tree().node(roots[2]).unwrap().children[0];
    assert!(matches!(
        app.tree().node(second_badge).unwrap().descriptor.view().props,
        glory::render::Props::Text(text) if text.content == "updated"
    ));
    assert!(matches!(
        app.tree().node(third_badge).unwrap().descriptor.view().props,
        glory::render::Props::Text(text) if text.content == "updated!"
    ));
}

#[test]
fn anchor_href_and_route_marker_work_across_template_view_and_ssr_and_reject_unsafe_urls() {
    const HREF: Field = Field::new("href");
    static DECL: Template = renamed::template! {
        <a field:href={HREF} data-glory-route><span>"Docs"</span></a>
    };
    let compiled = DECL.compile().unwrap();
    assert_eq!(
        compiled.slot("href"),
        Some((0, glory::html::template::Kind::Attribute("href")))
    );

    let app = glory::App::memory();
    let target = app.scope().cage("/initial".to_owned());
    let dynamic = target;
    app.mount(renamed::view! {
        <div>
            <a href="/static" data-glory-route>"Static"</a>
            <a href={dynamic} data-glory-route>"Dynamic"</a>
        </div>
    })
    .unwrap();

    #[cfg(all(feature = "ssr", not(target_arch = "wasm32")))]
    {
        let html = glory::ssr::render(renamed::view! {
            <div>
                <a href="/guide" data-glory-route>"Guide"</a>
                <a href={"https://example.test/docs"}>"Docs"</a>
            </div>
        })
        .unwrap();
        assert!(html.contains("<a data-glory-route=\"\" href=\"/guide\">"));
        assert!(html.contains("<a href=\"https://example.test/docs\">"));
        let bad = String::from("javascript:alert(1)");
        assert!(glory::ssr::render(renamed::view! { <a href={bad}>"Bad"</a> }).is_err());
    }

    target.revise(|url| *url = "/updated?tab=1#top".into());
    app.flush().unwrap();

    let root = app.tree().roots()[0];
    let frame = app
        .tree()
        .node(root)
        .unwrap()
        .descriptor
        .view()
        .options
        .get::<glory::html::display::Placement>()
        .and_then(|placement| match placement {
            glory::html::display::Placement::Root(frame) => Some(frame.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        frame.value(0).unwrap(),
        glory::html::display::Value::Text("/updated?tab=1#top".into())
    );

    target.revise(|url| *url = "javascript:alert(1)".into());
    let err = app.flush().unwrap_err();
    assert!(err.to_string().contains("link target requires"));
    assert_eq!(
        frame.value(0).unwrap(),
        glory::html::display::Value::Text("/updated?tab=1#top".into()),
        "rejected runtime href must preserve the last valid value"
    );
}
