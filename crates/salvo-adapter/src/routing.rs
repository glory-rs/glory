//! Resolve a request before rendering; retain real 404/3xx/HEAD semantics.
use glory_routing::{Bootstrap, RequestHistory, RequestResolution, Router, RouterHandle, Routes};
use glory_ui::{Scope, Widget};
use salvo::{
    Response,
    http::{HeaderValue, StatusCode, header},
};
use std::rc::Rc;

pub use glory_routing::{Decision, RequestLocation};

/// Non-executable `<script type="...">` MIME type carrying serialized [`Bootstrap`] payloads.
pub const ROUTE_SCRIPT_TYPE: &str = "application/x-glory-route";

/// Full-document SSR and hydration seed configuration for routed HTTP responses.
///
/// Wraps the versioned [`glory_ssr::Snapshot`] inside `<div id="{root_id}">...</div>`
/// and emits an inert `<script id="{route_id}" type="application/x-glory-route">`
/// outside the hydrated mount so [`glory_web`] can adopt the initial route.
#[derive(Clone, Copy, Debug)]
pub struct RouteDocument<'a> {
    pub document: &'a glory_ssr::Document,
    pub root_id: &'a str,
    pub route_id: &'a str,
    pub codec_schema: &'a str,
}

enum PreRender {
    Respond(Box<Response>),
    Render(StatusCode),
}

fn validate_html_id(id: &str, message: &'static str) -> glory_ui::Result<()> {
    if id.is_empty() || id.chars().any(|ch| ch.is_ascii_whitespace()) {
        Err(glory_render::Error::InvalidProps(message).into())
    } else {
        Ok(())
    }
}

fn validate_page(page: RouteDocument<'_>) -> glory_ui::Result<String> {
    validate_html_id(
        page.root_id,
        "root_id requires a non-empty HTML id without whitespace",
    )?;
    validate_html_id(
        page.route_id,
        "route_id requires a non-empty HTML id without whitespace",
    )?;
    if page.root_id == page.route_id {
        return Err(glory_render::Error::InvalidProps(
            "root_id and route_id must be distinct HTML ids",
        )
        .into());
    }
    page.document.opening_html()
}

fn pre_render(request: &RequestResolution, head: bool) -> glory_ui::Result<PreRender> {
    let status = StatusCode::from_u16(request.status)
        .map_err(|error| glory_render::Error::Backend(error.to_string()))?;
    if let Some(target) = &request.redirect {
        let mut response = Response::new();
        response.status_code(status);
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&target.to_string())
                .map_err(|error| glory_render::Error::Backend(error.to_string()))?,
        );
        return Ok(PreRender::Respond(Box::new(response)));
    }
    if (status != StatusCode::OK && status != StatusCode::NOT_FOUND)
        || !matches!(request.error, None | Some(glory_routing::Error::NoMatch))
    {
        let mut response = crate::html_response(format!(
            "<!doctype html><title>{}</title><p>{}</p>",
            status.as_u16(),
            status.canonical_reason().unwrap_or("Routing error")
        ));
        response.status_code(status);
        if head {
            response.take_body();
        }
        return Ok(PreRender::Respond(Box::new(response)));
    }
    Ok(PreRender::Render(status))
}

fn finish_response(html: String, status: StatusCode, head: bool) -> Response {
    let mut response = crate::html_response(html);
    response.status_code(status);
    if head {
        response.take_body();
    }
    response
}

fn route_script(id: &str, bootstrap: &Bootstrap, nonce: Option<&str>) -> String {
    let nonce = nonce
        .map(|nonce| format!(" nonce=\"{}\"", glory_html::escape(nonce)))
        .unwrap_or_default();
    format!(
        "<script id=\"{}\" type=\"{ROUTE_SCRIPT_TYPE}\"{nonce}>{}</script>",
        glory_html::escape(id),
        glory_html::escape_script_data(&bootstrap.to_payload()),
    )
}

/// Render a pre-resolved request with local, request-owned UI state. The caller
/// can run request guards through RequestLocation::resolve_with first.
pub fn render_response_with<W: Widget>(
    routes: Routes,
    request: RequestResolution,
    head: bool,
    factory: impl FnOnce(&Scope, RouterHandle) -> W + 'static,
) -> glory_ui::Result<Response> {
    let status = match pre_render(&request, head)? {
        PreRender::Respond(response) => return Ok(*response),
        PreRender::Render(status) => status,
    };
    let mut factory = Some(factory);
    let html = glory_ssr::render(glory_ui::widget(move |scope| {
        let router = Router::new(
            scope,
            routes.clone(),
            Rc::new(RequestHistory::new(request.location.clone())),
        )
        .map_err(|error| glory_render::Error::Backend(error.to_string()))?;
        let factory = factory.take().ok_or(glory_ui::Error::Gone)?;
        factory(scope, router.handle()).show_in(scope)
    }))?;
    Ok(finish_response(html, status, head))
}

/// Render a complete hydrate-ready HTML document for a pre-resolved request,
/// including the versioned mount container and inert route bootstrap script.
/// Redirects, guard denials, 404 Not Found and `HEAD` retain HTTP semantics.
pub fn render_document_with<W: Widget>(
    routes: Routes,
    request: RequestResolution,
    page: RouteDocument<'_>,
    head: bool,
    factory: impl FnOnce(&Scope, RouterHandle) -> W + 'static,
) -> glory_ui::Result<Response> {
    let prefix = validate_page(page)?;
    let status = match pre_render(&request, head)? {
        PreRender::Respond(response) => return Ok(*response),
        PreRender::Render(status) => status,
    };
    let bootstrap = Bootstrap::new(&routes, request.location.clone(), page.codec_schema)
        .map_err(|error| glory_render::Error::Backend(error.to_string()))?;
    let mut factory = Some(factory);
    let snapshot = glory_ssr::snapshot(glory_ui::widget(move |scope| {
        let router = Router::new(
            scope,
            routes.clone(),
            Rc::new(RequestHistory::new(request.location.clone())),
        )
        .map_err(|error| glory_render::Error::Backend(error.to_string()))?;
        let factory = factory.take().ok_or(glory_ui::Error::Gone)?;
        factory(scope, router.handle()).show_in(scope)
    }))?;
    let html = format!(
        "{prefix}<div id=\"{}\">{}</div>{}</body></html>",
        glory_html::escape(page.root_id),
        snapshot.html,
        route_script(page.route_id, &bootstrap, page.document.nonce.as_deref()),
    );
    Ok(finish_response(html, status, head))
}

/// Render a complete hydrate-ready HTML document with seeded [`glory_resource::Resources`]
/// exported before request `Owner` cleanup, placing both the inert route bootstrap
/// and the raw-text escaped JSON resource block outside the hydrated mount.
#[cfg(feature = "resources")]
pub fn render_resources_document_with<W: Widget>(
    routes: Routes,
    request: RequestResolution,
    page: RouteDocument<'_>,
    resource_id: &str,
    resources: &glory_resource::Resources,
    head: bool,
    factory: impl FnOnce(&Scope, RouterHandle, &glory_resource::Resources) -> W + 'static,
) -> Result<Response, glory_ssr::SnapshotError> {
    validate_html_id(
        resource_id,
        "resource_id requires a non-empty HTML id without whitespace",
    )?;
    if resource_id == page.root_id || resource_id == page.route_id {
        return Err(glory_ui::Error::from(glory_render::Error::InvalidProps(
            "resource_id must be distinct from root_id and route_id",
        ))
        .into());
    }
    let prefix = validate_page(page)?;
    let status = match pre_render(&request, head)? {
        PreRender::Respond(response) => return Ok(*response),
        PreRender::Render(status) => status,
    };
    let bootstrap = Bootstrap::new(&routes, request.location.clone(), page.codec_schema)
        .map_err(|error| glory_ui::Error::from(glory_render::Error::Backend(error.to_string())))?;
    let widget_resources = resources.clone();
    let mut factory = Some(factory);
    let snapshot = glory_ssr::snapshot_resources_with(resources, move |_| {
        glory_ui::widget(move |scope| {
            let router = Router::new(
                scope,
                routes.clone(),
                Rc::new(RequestHistory::new(request.location.clone())),
            )
            .map_err(|error| glory_render::Error::Backend(error.to_string()))?;
            let factory = factory.take().ok_or(glory_ui::Error::Gone)?;
            factory(scope, router.handle(), &widget_resources).show_in(scope)
        })
    })?;
    let data_script =
        glory_ssr::resource_script(resource_id, &snapshot.data, page.document.nonce.as_deref())?;
    let html = format!(
        "{prefix}<div id=\"{}\">{}</div>{}{}</body></html>",
        glory_html::escape(page.root_id),
        snapshot.view.html,
        route_script(page.route_id, &bootstrap, page.document.nonce.as_deref()),
        data_script,
    );
    Ok(finish_response(html, status, head))
}
