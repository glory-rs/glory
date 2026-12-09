//! Synchronous HTML snapshots using the same mapper as the browser backend.
//! Request resources, hydration and streaming build on this model separately.
use std::cell::RefCell;
use std::rc::Rc;

use glory_html::{Mapper, Op, Sink};
use glory_render::{
    Action, Capabilities, Error, EventKind, Input, Mutation, Query, QueryToken, Receipt, Render,
    RuntimeId,
};
use glory_ui::{App, Widget};

#[cfg(feature = "resources")]
mod resources;
#[cfg(feature = "resources")]
pub use resources::*;
/// Browser bootstrap script to serve at the stream's configured script URL.
#[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
pub const STREAM_SCRIPT: &str = glory_html::STREAM_SCRIPT;
#[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
pub mod stream;
#[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
pub use stream::stream_with;

fn physical_action(mapper: &Mapper, action: Action) -> Result<(), Error> {
    let tree = mapper.tree();
    if matches!(action, Action::CopyText { .. }) {
        tree.validate_clipboard_action(action)?;
    } else {
        action.validate_target(&tree.node(action.node())?.descriptor)?;
    }
    Err(Error::Unsupported("SSR has no physical actions"))
}

fn validate_listener(
    mapper: &Mapper,
    node: glory_render::NodeId,
    kind: EventKind,
    enabled: bool,
) -> Result<(), Error> {
    let descriptor = mapper.tree().node(node)?.descriptor.view();
    if enabled {
        kind.validate_target(descriptor)?;
    }
    Ok(())
}

fn query_response(mapper: &Mapper, query: Query, token: QueryToken) -> Result<Input, Error> {
    let node = mapper.tree().node(query.node())?;
    let result = query
        .validate_target(&node.descriptor)
        .and(Err(Error::Unsupported(
            "SSR has no physical geometry, selection or focus",
        )));
    Ok(Input::Response {
        token,
        applied: mapper.receipt().applied,
        result,
    })
}

struct Discard;
impl Sink for Discard {
    fn apply(&mut self, _op: Op) -> Result<(), Error> {
        Ok(())
    }
}
struct State {
    mapper: Mapper,
    inputs: Vec<Input>,
    #[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
    edits: Option<Rc<RefCell<stream::edits::Edits>>>,
}
#[derive(Clone)]
pub struct Renderer(Rc<RefCell<State>>);
impl Renderer {
    pub fn new(runtime: RuntimeId) -> Self {
        Self(Rc::new(RefCell::new(State {
            mapper: Mapper::new(runtime),
            inputs: Vec::new(),
            #[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
            edits: None,
        })))
    }
    #[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
    fn with_edits(runtime: RuntimeId, edits: Rc<RefCell<stream::edits::Edits>>) -> Self {
        Self(Rc::new(RefCell::new(State {
            mapper: Mapper::new(runtime),
            inputs: Vec::new(),
            edits: Some(edits),
        })))
    }
    pub fn html(&self) -> Result<String, Error> {
        self.0.borrow().mapper.html()
    }
    pub fn snapshot(&self) -> Result<String, Error> {
        let mut state = self.0.borrow_mut();
        state.mapper.canonicalize()?;
        state.mapper.html()
    }
}
impl Render for Renderer {
    #[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
    fn flush_display(&mut self) -> Result<(), Error> {
        if let Some(edits) = &self.0.borrow().edits {
            edits.borrow_mut().flush_display()?;
        }
        Ok(())
    }
    fn preflight(
        &self,
        node: glory_render::DescriptorView<'_>,
        patch: Option<&glory_render::Patch>,
    ) -> Result<(), Error> {
        glory_html::preflight(node, patch)
    }
    fn preflight_place(
        &self,
        tree: &glory_render::memory::Memory,
        child: glory_render::memory::Subtree<'_>,
        parent: Option<glory_render::NodeId>,
    ) -> Result<(), Error> {
        glory_html::preflight_place(tree, child, parent)
    }
    fn listen(
        &mut self,
        node: glory_render::NodeId,
        kind: EventKind,
        enabled: bool,
    ) -> Result<(), Error> {
        validate_listener(&self.0.borrow().mapper, node, kind, enabled)
    }
    fn action(&mut self, action: Action) -> Result<(), Error> {
        physical_action(&self.0.borrow().mapper, action)
    }
    fn style_profile(&self) -> glory_render::style::Profile {
        glory_render::style::Profile::HTML
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn apply(&mut self, mutations: &[Mutation]) -> Result<Receipt, glory_render::ApplyError> {
        let mut state = self.0.borrow_mut();
        #[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
        {
            let State { mapper, edits, .. } = &mut *state;
            if let Some(edits) = edits {
                return mapper.apply(mutations, &mut *edits.borrow_mut());
            }
        }
        state.mapper.apply(mutations, &mut Discard)
    }
    fn request(&mut self, query: Query, token: QueryToken) -> Result<(), Error> {
        let mut state = self.0.borrow_mut();
        let response = query_response(&state.mapper, query, token)?;
        state.inputs.push(response);
        Ok(())
    }
    fn drain(&mut self, inputs: &mut Vec<Input>) {
        inputs.append(&mut self.0.borrow_mut().inputs);
    }
}

pub fn render(widget: impl Widget) -> glory_ui::Result<String> {
    render_with(move |_| widget)
}
pub fn render_with<W: Widget>(
    factory: impl FnOnce(&glory_ui::Scope) -> W,
) -> glory_ui::Result<String> {
    let (_app, output) = mount_with(factory)?;
    Ok(output.snapshot()?)
}
fn mount_with<W: Widget>(
    factory: impl FnOnce(&glory_ui::Scope) -> W,
) -> glory_ui::Result<(App, Renderer)> {
    let mut output = None;
    let app = App::new(|runtime| {
        let renderer = Renderer::new(runtime);
        output = Some(renderer.clone());
        renderer
    });
    app.mount_with(|| factory(app.scope()))?;
    Ok((app, output.expect("created renderer")))
}

/// Insert this versioned fragment verbatim into an exclusively owned mount.
/// Request resource values use a separate, explicitly serialized payload.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub html: String,
}
pub fn snapshot(widget: impl Widget) -> glory_ui::Result<Snapshot> {
    snapshot_with(move |_| widget)
}
pub fn snapshot_with<W: Widget>(
    factory: impl FnOnce(&glory_ui::Scope) -> W,
) -> glory_ui::Result<Snapshot> {
    let body = render_with(factory)?;
    Ok(fragment(body))
}
fn fragment(body: String) -> Snapshot {
    Snapshot {
        html: format!(
            "<!--gly:v:{}-->{body}<!--gly:/v:{}-->",
            glory_html::FORMAT_VERSION,
            glory_html::FORMAT_VERSION
        ),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub title: String,
    pub lang: Option<String>,
    pub stylesheets: Vec<String>,
    #[cfg(feature = "css")]
    pub sheets: Vec<glory_html::Sheet>,
    pub nonce: Option<String>,
}
pub fn render_document(widget: impl Widget, document: &Document) -> glory_ui::Result<String> {
    let mut html = document.opening_html()?;
    html.push_str(&render(widget)?);
    html.push_str("</body></html>");
    Ok(html)
}
fn validate_stylesheet_href(href: &str) -> Result<(), Error> {
    let invalid =
        || Error::InvalidProps("stylesheet href requires a non-empty relative or http/https URL");
    if href.is_empty()
        || href.starts_with('#')
        || (href.starts_with("//") && href.len() <= 2)
        || href.contains('\\')
        || href.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(invalid());
    }
    let prefix = href.split(['/', '?', '#']).next().unwrap_or_default();
    if let Some((scheme, _)) = prefix.split_once(':') {
        let (_, rest) = href.split_once(':').unwrap_or_default();
        let valid = (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && rest.starts_with("//")
            && rest.len() > 2;
        if !valid {
            return Err(invalid());
        }
    }
    Ok(())
}

impl Document {
    /// Shared document prefix for complete and progressive HTML responses.
    /// Validates styles before mounting UI; append body content and closing tags.
    pub fn opening_html(&self) -> glory_ui::Result<String> {
        let document = self;
        // Validate all sheets and stylesheet URLs before constructing widgets or
        // executing business factories. Compiling assets must not partially mount
        // a failed request.
        for href in &document.stylesheets {
            validate_stylesheet_href(href)?;
        }
        #[cfg(feature = "css")]
        let css = document
            .sheets
            .iter()
            .map(|value| glory_html::sheet(value, glory_render::style::Profile::HTML))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| Error::Backend(err.to_string()))?;
        let mut html = String::from("<!doctype html><html");
        if let Some(lang) = &document.lang {
            html.push_str(&format!(" lang=\"{}\"", glory_html::escape(lang)));
        }
        let nonce = document
            .nonce
            .as_ref()
            .map(|value| format!(" nonce=\"{}\"", glory_html::escape(value)))
            .unwrap_or_default();
        html.push_str(&format!(
        "><head><meta charset=\"utf-8\"><title>{}</title><style data-gly-base=\"v1\"{nonce}>{}</style>",
        glory_html::escape(&document.title),
        glory_html::BASE_CSS
    ));
        let mut seen = std::collections::HashSet::new();
        #[cfg(feature = "css")]
        for value in &css {
            html.push_str(&format!(
                "<style data-gly-sheet=\"v1\"{nonce}>{value}</style>"
            ));
        }
        for href in document
            .stylesheets
            .iter()
            .filter(|href| seen.insert(href.as_str()))
        {
            html.push_str(&format!(
                "<link rel=\"stylesheet\" href=\"{}\">",
                glory_html::escape(href)
            ));
        }
        html.push_str("</head><body>");
        Ok(html)
    }
}
