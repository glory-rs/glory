"""Check real downstream compiler diagnostics, including a renamed facade dependency."""
from pathlib import Path as _BuildPath
import sys as _build_sys
_build_sys.path.insert(0, str(_BuildPath(__file__).resolve().parents[1] / "scripts"))
from local_build_paths import local_build_path
import json
import os
from pathlib import Path
import subprocess

repo = Path(__file__).resolve().parent.parent
root = Path(os.environ.get("GLORY_DSL_BUILD_ROOT", local_build_path('glory-dsl-20261028'))).resolve()
project = root / "diagnostics-project"
(project / "src").mkdir(parents=True, exist_ok=True)
(root / "tmp").mkdir(exist_ok=True)
env = dict(os.environ, CARGO_HOME=os.environ.get("CARGO_HOME", local_build_path('glory-semantic-ui/cargo')),
           CARGO_TARGET_DIR=str(root / "check-target"), TEMP=str(root / "tmp"), TMP=str(root / "tmp"))
(project / "Cargo.toml").write_text(
    '[package]\nname="display-diagnostics"\nversion="0.0.0"\nedition="2024"\n'
    '[workspace]\n[dependencies]\ng={package="glory",path=' + json.dumps((repo / "crates/glory").as_posix())
    + ',default-features=false,features=["dsl"]}\n', encoding="utf-8")
widget = """use g::display::*;
#[g::widget(g)] fn Counter(initial:u32)->impl Widget {g::view!{<span>{initial}</span>}}
fn accept(_:impl Widget){}
"""
cases = [
    ("renamed_facade", 'fn main(){let _=g::view!{<div><span>"ok"</span></div>};}', None),
    ("closing_tag", 'fn main(){let _=g::view!{<div></span>};}', "closing tag does not match"),
    ("unquoted_text", 'fn main(){let _=g::view!{<span>hello</span>};}', "quoted text"),
    ("invalid_content", 'fn main(){let _=g::view!{<button><div/></button>};}', "invalid HTML content context"),
    ("unsupported_tag", 'fn main(){let _=g::view!{<input/>};}', "unsupported HTML tag"),
    ("missing_prop", widget+'fn main(){accept(g::view!{<Counter/>});}', "trait bound"),
    ("unknown_prop", widget+'fn main(){let _=g::view!{<Counter inital={1}/>};}', "no method named `inital`"),
    ("wrong_prop_type", widget+'fn main(){let _=g::view!{<Counter initial={"bad"}/>};}', "mismatched types"),
    ("wrong_slot_kind", 'fn main(){let _=g::template!{<span><field slot={g::display::Click::new("click")}/></span>};}', "mismatched types"),
    ("not_displayable", 'fn main(){let _=g::view!{<span>{vec![1,2]}</span>};}', "TextValue"),
    ("empty_fragment", 'fn main(){let _=g::view!{<></>};}', "empty XML view"),
    ("private_template_cache", 'fn main(){let _=g::display::Template{roots:&[],compiled:Default::default()};}', "private"),
    ("renamed_widget_and_children", 'use g::display::*; #[g::widget(g)] fn Panel(children:g::ui::Children)->impl Widget {g::view!{<div><Content value={children}/></div>}} fn main(){let _=g::view!{<Panel><span>"ok"</span></Panel>};}', None),
    ("macro_and_closure_builder", 'use g::widget; use g::ui::widget; #[widget(g)] fn Local()->impl g::Widget {widget(|_| Ok(()))} fn main(){let _:Box<dyn g::Widget>=Box::new(Local::default());}', None),
    ("prelude_widget", 'use g::display::*; #[widget(g)] fn Counter(scope:&Scope,initial:i32)->impl Widget {let value=scope.cage(initial);view!{<span>{value}</span>}} fn main(){let _=view!{<Counter initial={1}/>};}', None),
    ("wrong_injected_scope", 'use g::display::*; #[g::widget(g)] fn Counter(scope:&g::Scope)->impl Widget {view!{<span>"bad"</span>}} fn main(){}', "mismatched types"),
    ("each_missing_factory", 'fn main(){let _=g::view!{<Each each={items}/>};}', "requires children"),
    ("each_unknown_property", 'fn main(){let _=g::view!{<Each each={items} unknown={key} children={factory}/>};}', "unknown structural property"),
    ("vector_each_missing_key", 'fn main(){let _=g::view!{<Each each={vec![1usize]} children={|_|g::view!{<span>"row"</span>}}/>};}', "unsatisfied trait bounds"),
    ("vector_each", 'fn main(){let _:Box<dyn g::Widget>=Box::new(g::view!{<Each each={vec![1usize]} key={|id|*id} children={|row|g::view!{<span>{row.value}{row.index}</span>}}/>});}', None),
    ("vector_each_seed", 'fn main(){let _:Box<dyn g::Widget>=Box::new(g::view!{<Each each={vec![1usize]} key={|id|*id} seed={|id|g::view!{<span>{id}</span>}}/>});}', None),
    ("each_children_and_seed", 'fn main(){let _=g::view!{<Each each={items} children={factory} seed={factory}/>};}', "either children or seed"),
    ("show_missing_condition", 'fn main(){let _=g::view!{<Show children={factory}/>};}', "requires when"),
    ("children_twice", widget+'fn main(){let _=g::view!{<Counter initial={1} children={children}><span>"bad"</span></Counter>};}', "children supplied twice"),
    ("generic_widget", 'use g::display::*; #[g::widget(g)] fn Example<T>(value:T)->impl Widget {g::view!{<span>"bad"</span>}} fn main(){}', "concrete property types"),
    ("unsafe_widget", 'use g::display::*; #[g::widget(g)] unsafe fn Example()->impl Widget {g::view!{<span>"bad"</span>}} fn main(){}', "widget requires a synchronous function with concrete property types"),
    ("async_widget", 'use g::display::*; #[g::widget(g)] async fn Example()->impl Widget {g::view!{<span>"bad"</span>}} fn main(){}', "widget requires a synchronous function with concrete property types"),
    ("const_widget", 'use g::display::*; #[g::widget(g)] const fn Example()->impl Widget {g::view!{<span>"bad"</span>}} fn main(){}', "widget requires a synchronous function with concrete property types"),
    ("extern_widget", 'use g::display::*; #[g::widget(g)] extern "C" fn Example()->impl Widget {g::view!{<span>"bad"</span>}} fn main(){}', "widget requires a synchronous function with concrete property types"),
    ("opaque_factory", 'use g::Widget; fn button()->impl Widget {g::ui::button().label("factory")} fn main(){let _:Box<dyn Widget>=Box::new(g::view!{<div><{button()}/></div>});}', None),
    ("opaque_factory_setter", 'use g::Widget; fn button()->impl Widget {g::ui::button()} fn main(){let _=g::view!{<{button()} label="hidden"/>};}', "no method named `label`"),
    ("concrete_factory_children", 'fn main(){let _:Box<dyn g::Widget>=Box::new(g::view!{<{g::ui::group()}><span>"child"</span></>});}', None),
    ("field_expression", 'fn main(){let _=g::field!(a+b);}', "requires handle.named_field"),
    ("field_tuple", 'fn main(){let _=g::field!(a.0);}', "named struct field"),
    ("invalid_table_child", 'fn main(){let _=g::view!{<table><tr/></table>};}', "invalid HTML content context"),
    ("invalid_table_text", 'fn main(){let _=g::view!{<table>"bad"</table>};}', "cannot contain direct text"),
    ("whole_class_and_toggle", 'fn main(){let _=g::view!{<div class={value} class:active={true}/>};}', "cannot share a dynamic whole class"),
    ("non_boolean_toggle", 'fn main(){let _=g::view!{<div class:active={"yes"}/>};}', "BoolValue"),
    ("widget_optional_and_vary", 'use g::display::*; #[g::widget(g)] fn Badge(label:Vary<String>,sub:Option<String>)->impl Widget {g::ui::button().label(label).name(sub.unwrap_or_default())} fn main(){accept_w(g::view!{<Badge label="ok" on:activate={|_|{}}/>});} fn accept_w(_:impl Widget){}', "no method named `on`"),
    ("widget_optional_omitted_and_vary_str", 'use g::display::*; #[g::widget(g)] fn Badge(label:Vary<String>,sub:Option<String>)->impl Widget {g::ui::button().label(label).name(sub.unwrap_or_default())} fn main(){let _:Box<dyn Widget>=Box::new(g::view!{<Badge label="ok"/>});}', None),
    ("semantic_widget_event", 'fn main(){let _:Box<dyn g::Widget>=Box::new(g::view!{<{g::ui::button()} label="ok" on:activate={|_|{}}/>});}', None),
    ("semantic_widget_event_flag", 'fn main(){let _=g::view!{<{g::ui::button()} label="ok" on:activate/>};}', "widget event requires {handler}"),
    ("anchor_href_and_route", 'const H:g::display::Field=g::display::Field::new("h"); static T:g::display::Template=g::template!{<a field:href={H} data-glory-route>"ok"</a>}; fn main(){let _:Box<dyn g::Widget>=Box::new(g::view!{<div><a href="/docs" data-glory-route>"Docs"</a><a href={"https://example.test"}>"Ext"</a></div>});let _=&T;}', None),
    ("anchor_href_unsafe_static", 'fn main(){let _=g::view!{<a href="javascript:alert(1)">"bad"</a>};}', "anchor href requires"),
    ("div_href_rejected", 'fn main(){let _=g::view!{<div href="/docs"/>};}', "anchor href requires"),
    ("div_dynamic_href_rejected", 'fn main(){let _=g::view!{<div href={"/docs"}/>};}', "dynamic attributes support"),
    ("div_route_marker_rejected", 'fn main(){let _=g::view!{<div data-glory-route/>};}', "boolean attribute requires"),
    ("ide_recovery_preserves_sibling_widget_types", widget+'fn broken()->impl Widget{g::view!{<div><Counter initial={"bad"}/><span>{1}</span>}} fn main(){}', "mismatched types"),
    ("ide_recovery_incomplete_field_dot", 'struct S{x:i32} fn main(){let s=g::Runtime::new().scope().cage(S{x:1});let _=g::field!(s.);}', "expected"),
    ("ide_recovery_incomplete_widget_body", 'use g::display::*; #[g::widget(g)] fn Broken(scope:&Scope)->impl Widget {let c=scope.cage(1);c.} fn main(){}', "expected"),
]
(project / "src/main.rs").write_text("fn main() {}\n", encoding="utf-8")
metadata = subprocess.run(["cargo", "metadata", "--manifest-path", str(project / "Cargo.toml"),
                           "--no-deps", "--format-version", "1"], env=env, capture_output=True, text=True, check=True)
assert Path(json.loads(metadata.stdout)["target_directory"]).resolve() == (root / "check-target").resolve()
# Fetch once for a fresh CI cache; individual diagnostic cases stay offline.
subprocess.run(["cargo", "fetch", "--manifest-path", str(project / "Cargo.toml")], env=env, check=True)
results = []
for name, source, expected in cases:
    (project / "src/main.rs").write_text(source, encoding="utf-8")
    result = subprocess.run(["cargo", "check", "--offline", "--manifest-path", str(project / "Cargo.toml")],
                            env=env, capture_output=True, text=True, encoding="utf-8")
    (root / f"diagnostic-{name}.txt").write_text(result.stderr, encoding="utf-8")
    assert (result.returncode == 0) if expected is None else (result.returncode != 0 and expected in result.stderr), result.stderr
    results.append({"name": name, "expected": expected, "returncode": result.returncode, "source": source})
(root / "diagnostics.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
print(f"Passed {len(results)} downstream compile/diagnostic cases")
