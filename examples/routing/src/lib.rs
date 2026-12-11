use glory::routing::{
    self, Location, Params, RouteContext, RouteDef, RouteKey, RouteViews, RouterHandle, Routes,
};
use glory::ui::{input, text, view, widget};
use glory::{Cage, Widget};
pub const ROOT: RouteKey<()> = RouteKey::new("root");
pub const PAGE: RouteKey<Params> = RouteKey::new("page");
pub const HOME: RouteKey<()> = RouteKey::new("home");
pub const REPORT: RouteKey<()> = RouteKey::new("report");

fn navigation_result(result: routing::Result<routing::Navigation>) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    browser::record_link_result(result);
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    result.unwrap();
}
pub fn routes() -> Routes {
    Routes::builder()
        .root(
            RouteDef::layout(ROOT, "")
                .child(RouteDef::new(HOME, ""))
                .child(RouteDef::new(PAGE, "page/:id"))
                .child(RouteDef::new(REPORT, "report")),
        )
        .finish()
        .unwrap()
}
#[cfg(not(all(feature = "web", target_arch = "wasm32", glory_wasm_split)))]
pub fn page(scope: &glory::ui::Scope, routes: Routes, router: RouterHandle) -> routing::RouteView {
    page_with_report(scope, routes, router, |ctx, count| Ok(report(ctx, count)))
}

fn page_with_report(
    scope: &glory::ui::Scope,
    routes: Routes,
    router: RouterHandle,
    report_factory: impl Fn(RouteContext<()>, Cage<u32>) -> routing::Result<Box<dyn Widget>> + 'static,
) -> routing::RouteView {
    let count = scope.cage(0);
    RouteViews::new(routes)
        .route(ROOT, move |ctx| {
            widget(move |scope| {
                let router = ctx.router();
                view()
                    .class("shell")
                    .fill((
                        text().content("Routing demo"),
                        input().class("shell-editor").value("initial"),
                        text()
                            .class("report-count")
                            .content(scope.bond(move || count.get().to_string())),
                        routing::link_with(
                            scope,
                            router.clone(),
                            Location::parse("/").unwrap(),
                            navigation_result,
                        )
                        .unwrap()
                        .label("Home"),
                        routing::link_with(
                            scope,
                            router.clone(),
                            Location::parse("/report").unwrap(),
                            navigation_result,
                        )
                        .unwrap()
                        .label("Report"),
                        routing::link_with(
                            scope,
                            router.clone(),
                            Location::parse("/page/1").unwrap(),
                            navigation_result,
                        )
                        .unwrap()
                        .label("One"),
                        routing::link_with(
                            scope,
                            router,
                            Location::parse("/page/2").unwrap(),
                            navigation_result,
                        )
                        .unwrap()
                        .label("Two"),
                        ctx.outlet(),
                        view()
                            .style(
                                glory::style::Style::new().height(glory::style::Length::Px(1800.0)),
                            )
                            .fill(text().content("scroll space")),
                        text().content("anchor target").semantics(Some(Box::new(
                            glory::render::Semantics {
                                id: Some(glory::render::SemanticId::new("details").unwrap()),
                                ..Default::default()
                            },
                        ))),
                    ))
                    .show_in(scope)
            })
        })
        .unwrap()
        .route(HOME, |_| text().content("Home"))
        .unwrap()
        .route(PAGE, |ctx| {
            widget(move |scope| {
                let ctx = ctx.clone();
                text()
                    .class("route-value")
                    .content(scope.bond(move || {
                        let params = ctx.read_params().unwrap();
                        let snapshot = ctx.router().snapshot().unwrap();
                        format!(
                            "id={};tab={};hash={}",
                            params.required::<String>("id").unwrap(),
                            snapshot
                                .location()
                                .query()
                                .optional::<String>("tab")
                                .unwrap()
                                .unwrap_or_default(),
                            snapshot.location().fragment().unwrap_or_default()
                        )
                    }))
                    .show_in(scope)
            })
        })
        .unwrap()
        .try_route(REPORT, move |ctx| report_factory(ctx, count))
        .unwrap()
        .fallback(|router| {
            widget(move |scope| {
                text()
                    .content(scope.bond({
                        let router = router.clone();
                        move || format!("Not found: {}", router.snapshot().unwrap().location())
                    }))
                    .show_in(scope)
            })
        })
        .view(router)
        .unwrap()
}

fn report(_: RouteContext<()>, count: Cage<u32>) -> Box<dyn Widget> {
    use glory::ui::markdown::markdown_preview;
    use glory::ui::{button, events};
    Box::new(view().class("report").fill((
        markdown_preview(
            "# Monthly report\n\n| Quarter | Result |\n| --- | --- |\n| Q1 | **On track** |\n\n- [x] Reviewed",
        ),
        button().label("Acknowledge report").on(events::activate, move |_| {
            count.revise(|value| *value += 1);
        }),
    )))
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser {
    use std::cell::{Cell, RefCell};

    #[cfg(glory_wasm_split)]
    use glory::web::routing::{RouteChunks, hydrate_lazy_with, launch_lazy_with};
    use wasm_bindgen::prelude::*;

    use super::*;
    thread_local! {
        static APP:RefCell<Option<glory::web::routing::RoutingApp>>=const{RefCell::new(None)};
        static ASYNC_GUARD:Cell<bool>=const{Cell::new(false)};
        static GUARD_MODE:Cell<u8>=const{Cell::new(0)};
        static GUARD_CALLS:Cell<u32>=const{Cell::new(0)};
        static GUARD_DROPS:Cell<u32>=const{Cell::new(0)};
        static LINK_RESULTS:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
    }
    pub(super) fn record_link_result(result: routing::Result<routing::Navigation>) {
        LINK_RESULTS.with_borrow_mut(|results| {
            assert!(results.len() < 64, "bounded acceptance result log");
            results.push(format!("{result:?}"));
        });
    }
    /// Explicit acceptance controls; ordinary demo startup installs no guards.
    #[wasm_bindgen]
    pub fn async_guard_mode(mode: u8) -> Result<(), JsValue> {
        if mode > 2 {
            return Err(JsValue::from_str("guard mode must be allow/block/pending"));
        }
        GUARD_MODE.set(mode);
        if ASYNC_GUARD.get() {
            return Ok(());
        }
        APP.with_borrow(|app| {
            app.as_ref().unwrap().router().async_guard(|_| {
                GUARD_CALLS.set(GUARD_CALLS.get() + 1);
                let mode = GUARD_MODE.get();
                Box::pin(async move {
                    struct Receipt;
                    impl Drop for Receipt {
                        fn drop(&mut self) {
                            GUARD_DROPS.set(GUARD_DROPS.get() + 1);
                        }
                    }
                    let _receipt = Receipt;
                    match mode {
                        0 => Ok(routing::Decision::Allow),
                        1 => Ok(routing::Decision::Block),
                        _ => std::future::pending().await,
                    }
                })
            })
        })
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
        ASYNC_GUARD.set(true);
        Ok(())
    }
    #[wasm_bindgen]
    pub fn guard_calls() -> u32 {
        GUARD_CALLS.get()
    }
    #[wasm_bindgen]
    pub fn guard_drops() -> u32 {
        GUARD_DROPS.get()
    }
    #[wasm_bindgen]
    pub fn link_results() -> String {
        LINK_RESULTS.with_borrow(|results| results.join("\n"))
    }
    #[cfg(not(glory_wasm_split))]
    #[wasm_bindgen(start)]
    pub fn start() -> Result<(), JsValue> {
        let document = web_sys::window().unwrap().document().unwrap();
        let root = document.get_element_by_id("app").unwrap();
        let routes = routes();
        let views = routes.clone();
        let on_error =
            |error: glory::routing::Error| web_sys::console::error_1(&error.to_string().into());
        let app = if let Some(seed) = document.get_element_by_id("route-seed") {
            let seed =
                glory::routing::Bootstrap::from_payload(&seed.text_content().unwrap()).unwrap();
            glory::web::routing::hydrate_with(
                root,
                routes,
                &seed,
                "demo-v1",
                move |scope, router| page(scope, views, router),
                on_error,
            )
        } else {
            glory::web::routing::launch_with(
                root,
                routes,
                move |scope, router| page(scope, views, router),
                on_error,
            )
        }
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
        APP.with(|slot| *slot.borrow_mut() = Some(app));
        Ok(())
    }
    #[cfg(glory_wasm_split)]
    type ReportFactory = fn(RouteContext<()>, Cage<u32>) -> Box<dyn Widget>;

    #[cfg(glory_wasm_split)]
    #[wasm_split_helpers::wasm_split(report, fallible)]
    fn load_report() -> Result<ReportFactory, wasm_split_helpers::SplitLoaderError> {
        Ok(report)
    }

    #[cfg(glory_wasm_split)]
    #[wasm_bindgen]
    pub async fn start_split() -> Result<(), JsValue> {
        let document = web_sys::window().unwrap().document().unwrap();
        let root = document.get_element_by_id("app").unwrap();
        let routes = routes();
        let mut chunks = RouteChunks::new(routes.clone());
        let as_js = |error: &dyn std::fmt::Display| JsValue::from_str(&error.to_string());
        let chunk = chunks
            .route(REPORT, load_report)
            .map_err(|error| as_js(&error))?;
        let factory = move |scope: &glory::ui::Scope, router| {
            page_with_report(scope, routes, router, move |ctx, count| {
                Ok(chunk.get()?(ctx, count))
            })
        };
        let on_error = |error| record_link_result(Err(error));
        let app = if let Some(seed) = document.get_element_by_id("route-seed") {
            let seed = glory::web::routing::read_bootstrap(&seed).map_err(|error| as_js(&error))?;
            hydrate_lazy_with(root, chunks, &seed, "demo-v1", factory, on_error)
                .await
                .map_err(|error| as_js(&error))?
        } else {
            launch_lazy_with(root, chunks, factory, on_error)
                .await
                .map_err(|error| as_js(&error))?
        };
        APP.with(|slot| *slot.borrow_mut() = Some(app));
        Ok(())
    }
    #[wasm_bindgen]
    pub fn navigate(target: &str, replace: bool, force: bool) -> Result<(), JsValue> {
        APP.with(|slot| {
            let slot = slot.borrow();
            let router = slot.as_ref().unwrap().router();
            let location = Location::parse(target).unwrap();
            if replace {
                router.replace(location)
            } else if force {
                router.push_entry(location)
            } else {
                router.push(location)
            }
        })
        .map(|_| ())
        .map_err(|error| JsValue::from_str(&error.to_string()))
    }
    #[wasm_bindgen]
    pub fn stop() {
        APP.with(|slot| slot.borrow_mut().take());
    }
}
