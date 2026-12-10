#![cfg(all(feature = "routing", not(target_arch = "wasm32")))]
use glory_routing::{Bootstrap, Location, RouteDef, RouteKey, Routes};
use glory_salvo::routing::{
    Decision, ROUTE_SCRIPT_TYPE, RequestLocation, RouteDocument, render_document_with,
    render_response_with,
};
use glory_salvo::ssr;
use glory_ui::text;
use http_body_util::BodyExt;
use salvo::Response;
use salvo::http::StatusCode;

fn routes() -> Routes {
    Routes::builder()
        .root(RouteDef::new(RouteKey::<()>::new("home"), ""))
        .finish()
        .unwrap()
}

fn response(target: &str, head: bool) -> Response {
    let routes = routes();
    let request = RequestLocation::parse(target).unwrap().resolve(&routes);
    render_response_with(routes, request, head, |_, handle| {
        text().content(format!(
            "page:{}",
            handle.current().unwrap().location().path()
        ))
    })
    .unwrap()
}

async fn read_body(mut response: Response) -> String {
    String::from_utf8(
        response
            .take_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap()
}

#[tokio::test]
async fn renders_request_status_and_head_without_changing_ssr_markup() {
    let home = response("/", false);
    assert_eq!(home.status_code, Some(StatusCode::OK));
    assert!(read_body(home).await.contains("page:/"));

    let missing = response("/missing", false);
    assert_eq!(missing.status_code, Some(StatusCode::NOT_FOUND));
    assert!(read_body(missing).await.contains("page:/missing"));

    let head = response("/", true);
    assert!(read_body(head).await.is_empty());
}

#[test]
fn redirects_and_denials_do_not_invoke_the_page_factory() {
    let routes = routes();
    let request =
        RequestLocation::parse("/legacy")
            .unwrap()
            .resolve_with(&routes, |location, _| {
                if location.path() == "/legacy" {
                    Ok(Decision::Redirect(Location::parse("/").unwrap()))
                } else {
                    Ok(Decision::Allow)
                }
            });
    let response = render_response_with(routes.clone(), request, false, |_, _| {
        panic!("redirect cannot render");
        #[allow(unreachable_code)]
        text()
    })
    .unwrap();
    assert_eq!(response.status_code, Some(StatusCode::FOUND));
    assert_eq!(response.headers()["location"], "/");

    let request = RequestLocation::parse("/")
        .unwrap()
        .resolve_with(&routes, |_, _| Ok(Decision::Denied(403)));
    let response = render_response_with(routes, request, false, |_, _| {
        panic!("denial cannot render");
        #[allow(unreachable_code)]
        text()
    })
    .unwrap();
    assert_eq!(response.status_code, Some(StatusCode::FORBIDDEN));
}

#[tokio::test]
async fn not_found_denials_never_render_the_matched_page_for_get_or_head() {
    for head in [false, true] {
        for via_error in [false, true] {
            let routes = routes();
            let request = RequestLocation::parse("/")
                .unwrap()
                .resolve_with(&routes, |_, _| {
                    if via_error {
                        Err(glory_routing::Error::Denied(404))
                    } else {
                        Ok(Decision::Denied(404))
                    }
                });
            let mut response = render_response_with(routes, request, head, |_, _| {
                panic!("Denied(404) must not invoke the matched page factory");
                #[allow(unreachable_code)]
                text().content("private page content")
            })
            .unwrap();
            assert_eq!(response.status_code, Some(StatusCode::NOT_FOUND));
            let bytes = response.take_body().collect().await.unwrap().to_bytes();
            if head {
                assert!(bytes.is_empty());
            } else {
                let body = String::from_utf8(bytes.to_vec()).unwrap();
                assert!(body.contains("Not Found"));
                assert!(!body.contains("private page content"));
            }
        }
    }
}

#[tokio::test]
async fn document_route_emits_hydrate_snapshot_and_verified_bootstrap_seed() {
    let routes = routes();
    let document = ssr::Document {
        title: "Routed <App>".into(),
        nonce: Some("csp-123".into()),
        ..Default::default()
    };
    let page = RouteDocument {
        document: &document,
        root_id: "app",
        route_id: "route-seed",
        codec_schema: "schema-v1",
    };

    for (target, expected_status) in [
        ("/?tab=1", StatusCode::OK),
        ("/missing", StatusCode::NOT_FOUND),
    ] {
        let request = RequestLocation::parse(target).unwrap().resolve(&routes);
        let response = render_document_with(routes.clone(), request, page, false, |_, handle| {
            text().content(format!("at:{}", handle.current().unwrap().location()))
        })
        .unwrap();
        assert_eq!(response.status_code, Some(expected_status));
        let html = read_body(response).await;
        assert!(html.starts_with(&document.opening_html().unwrap()));
        assert!(html.contains("<div id=\"app\"><!--gly:v:"));
        assert!(html.contains(&format!("at:{target}")));
        let marker =
            format!("<script id=\"route-seed\" type=\"{ROUTE_SCRIPT_TYPE}\" nonce=\"csp-123\">");
        let payload_start = html.find(&marker).unwrap() + marker.len();
        let payload_end = html[payload_start..].find("</script>").unwrap() + payload_start;
        let restored = Bootstrap::from_payload(&html[payload_start..payload_end]).unwrap();
        assert_eq!(
            restored.validate(&routes, "schema-v1").unwrap(),
            Location::parse(target).unwrap()
        );
        assert!(html.ends_with("</body></html>"));
    }

    let head_request = RequestLocation::parse("/").unwrap().resolve(&routes);
    let head_response = render_document_with(routes.clone(), head_request, page, true, |_, _| {
        text().content("head")
    })
    .unwrap();
    assert_eq!(head_response.status_code, Some(StatusCode::OK));
    assert!(read_body(head_response).await.is_empty());

    let bad_doc = ssr::Document {
        stylesheets: vec!["javascript:alert(1)".into()],
        ..Default::default()
    };
    for invalid_page in [
        RouteDocument {
            root_id: "",
            ..page
        },
        RouteDocument {
            route_id: "bad id",
            ..page
        },
        RouteDocument {
            root_id: "dup",
            route_id: "dup",
            ..page
        },
        RouteDocument {
            document: &bad_doc,
            ..page
        },
    ] {
        let req = RequestLocation::parse("/").unwrap().resolve(&routes);
        let result = render_document_with(routes.clone(), req, invalid_page, false, |_, _| {
            panic!("invalid page config must fail before invoking factory");
            #[allow(unreachable_code)]
            text()
        });
        assert!(result.is_err());
    }
}

#[cfg(feature = "resources")]
#[tokio::test]
async fn resources_document_route_exports_live_seeds_outside_mount_and_cleans_up() {
    use glory::prelude::*;
    use glory_salvo::routing::render_resources_document_with;

    let routes = routes();
    let document = ssr::Document {
        title: "Resources Route".into(),
        nonce: Some("nonce-xyz".into()),
        ..Default::default()
    };
    let page = RouteDocument {
        document: &document,
        root_id: "app",
        route_id: "route-seed",
        codec_schema: "res-v1",
    };

    let mut seed = glory::resources::Snapshot::default();
    seed.seed(
        "user",
        "v1",
        &42_u64,
        Ok::<_, &String>(&"Ada <Lovelace>".to_owned()),
    )
    .unwrap();
    let resources = Resources::restore(seed).unwrap();
    let request = RequestLocation::parse("/").unwrap().resolve(&routes);
    let response = render_resources_document_with(
        routes.clone(),
        request,
        page,
        "app-data",
        &resources,
        false,
        |scope, handle, resources| {
            let user = resources
                .bind(
                    scope.owner(),
                    "user",
                    "v1",
                    || 42_u64,
                    |_| {
                        std::future::poll_fn(
                            |_| -> std::task::Poll<std::result::Result<String, String>> {
                                panic!("seeded resource must suppress loader during SSR")
                            },
                        )
                    },
                )
                .unwrap();
            let path = handle.current().unwrap().location().path().to_owned();
            text().content(user.map(move |state| match state {
                ResourceState::Ready { value, .. } => format!("{path}:{value}"),
                _ => "loading".into(),
            }))
        },
    )
    .unwrap();
    assert!(resources.is_empty());
    assert_eq!(response.status_code, Some(StatusCode::OK));
    let html = read_body(response).await;
    let mount_end = html.find("</div><script id=\"route-seed\"").unwrap();
    assert!(html[..mount_end].contains("/:Ada &lt;Lovelace&gt;"));
    assert!(html[mount_end..].contains("id=\"app-data\" type=\"application/json\""));
    assert!(html[mount_end..].contains("nonce=\"nonce-xyz\""));
    assert!(html[mount_end..].contains("Ada \\u003cLovelace\\u003e"));

    for bad_resource_id in ["", "app", "route-seed", "has space"] {
        let req = RequestLocation::parse("/").unwrap().resolve(&routes);
        let err = render_resources_document_with(
            routes.clone(),
            req,
            page,
            bad_resource_id,
            &resources,
            false,
            |_, _, _| {
                panic!("invalid resource_id must fail before invoking factory");
                #[allow(unreachable_code)]
                text()
            },
        );
        assert!(err.is_err());
    }

    let redirect_req =
        RequestLocation::parse("/old")
            .unwrap()
            .resolve_with(&routes, |location, _| {
                if location.path() == "/old" {
                    Ok(Decision::Redirect(Location::parse("/").unwrap()))
                } else {
                    Ok(Decision::Allow)
                }
            });
    let redirect_res = render_resources_document_with(
        routes,
        redirect_req,
        page,
        "app-data",
        &resources,
        false,
        |_, _, _| {
            panic!("redirect must not invoke factory");
            #[allow(unreachable_code)]
            text()
        },
    )
    .unwrap();
    assert_eq!(redirect_res.status_code, Some(StatusCode::FOUND));
    assert_eq!(redirect_res.headers()["location"], "/");
}
