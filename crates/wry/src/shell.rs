//! Desktop lifecycle. Wry callbacks enqueue strings; Rust UI stays on this loop.
use crate::Renderer;
mod assets;
pub mod browser;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Waker;
use std::time::{Duration, Instant};

pub use assets::{AssetProvider, AssetSource, MAX_RANGE_BYTES};
use glory_core::executor::Executor;
use glory_ui::{App, Widget};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::WebViewBuilder;
use wry::http::Response;

#[derive(Debug)]
pub struct ShellError(pub String);
impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ShellError {}
impl From<glory_ui::Error> for ShellError {
    fn from(error: glory_ui::Error) -> Self {
        Self(error.to_string())
    }
}
impl From<glory_render::Error> for ShellError {
    fn from(error: glory_render::Error) -> Self {
        Self(error.to_string())
    }
}

/// Explicit immutable local resources. Paths are exact URL paths, never files.
pub struct Asset {
    pub mime: String,
    pub bytes: Vec<u8>,
}
/// Optional application-owned native shell integration. Every method runs on
/// the window thread, outside UI runtime borrows. Native callbacks must enqueue
/// work and wake this loop; they must not invoke application UI closures.
pub trait NativeLifecycle {
    /// Bounded OS URL-open notifications; data only, never resource authority.
    fn opened_urls(&mut self, _urls: &[String]) -> Result<(), ShellError> {
        Ok(())
    }
    fn opened(&mut self, _window: &NativeWindow, _wake: &Waker) -> Result<(), ShellError> {
        Ok(())
    }
    /// Return false to keep a reachable application window alive (e.g. tray).
    fn close_requested(&mut self, _window: &NativeWindow) -> Result<bool, ShellError> {
        Ok(true)
    }
    /// Return true to finish the shell. The application still owns shutdown.
    fn poll(&mut self, _window: &NativeWindow) -> Result<bool, ShellError> {
        Ok(false)
    }
    fn closed(&mut self, _window: &NativeWindow) {}
}
pub use tao::dpi::{LogicalSize, PhysicalPosition};
#[cfg(target_os = "windows")]
pub use tao::platform::windows::WindowExtWindows as NativeWindowExtWindows;
pub use tao::window::{Fullscreen, Window as NativeWindow};
/// One-time platform setup for the main WebView.
#[cfg(windows)]
pub type WebViewCreated = Box<dyn FnOnce(&wry::WebView) -> Result<(), ShellError>>;
/// Absolute paths and logical drop coordinates on the UI loop (AppKit points
/// on macOS, GDK logical pixels on Linux). Do not divide by the scale factor.
#[cfg(not(windows))]
pub type FileDropHandler = Box<dyn Fn(&wry::WebView, Vec<std::path::PathBuf>, (i32, i32))>;

pub struct Config {
    /// Reserve only the IPC prefix handled by a separate WebView2 listener.
    #[cfg(windows)]
    pub native_ipc_prefix: Option<&'static str>,
    /// Called once after creation. Does not change IPC routing.
    /// Navigation has already started. Register `add_WebMessageReceived` synchronously
    /// before any call that pumps messages (e.g. `wait_with_pump`) to catch early IPC.
    #[cfg(windows)]
    pub webview_created: Option<WebViewCreated>,
    /// Receive absolute file paths. macOS forwards the drop to WebKit as well.
    /// On Linux, Wry may finish the GTK drop before HTML receives it.
    /// Drops exceeding 1024 entries or 1 MiB of path data are rejected as a whole.
    #[cfg(not(windows))]
    pub file_drop: Option<FileDropHandler>,
    /// Optional profile directory for the main WebView only.
    pub webview_data_directory: Option<std::path::PathBuf>,
    /// No tray, startup registration, updater, or platform hooks by default.
    pub native: Option<Box<dyn NativeLifecycle>>,
    pub title: String,
    /// Explicit isolated native HTTP(S) reader windows; absent by default.
    pub browser: Option<browser::Controller>,
    pub width: f64,
    pub height: f64,
    pub css: String,
    pub assets: BTreeMap<String, Asset>,
    /// Explicit capability provider for bounded asynchronous local range reads.
    pub asset_provider: Option<Arc<dyn AssetProvider>>,
    /// Trusted application bootstrap, run at document start after the bridge.
    pub initialization_script: Option<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            webview_data_directory: None,
            native: None,
            #[cfg(windows)]
            native_ipc_prefix: None,
            #[cfg(windows)]
            webview_created: None,
            #[cfg(not(windows))]
            file_drop: None,
            title: "Glory".into(),
            browser: None,
            width: 800.,
            height: 600.,
            css: String::new(),
            assets: BTreeMap::new(),
            asset_provider: None,
            initialization_script: None,
        }
    }
}
impl Config {
    #[cfg(test)]
    pub(crate) fn validate_for_test(&self) -> Result<(), ShellError> {
        self.document().map(|_| ())
    }
    fn document(&self) -> Result<String, ShellError> {
        #[cfg(windows)]
        if self
            .native_ipc_prefix
            .is_some_and(|prefix| prefix.starts_with('{'))
        {
            return Err(ShellError(
                "native IPC prefix overlaps Glory JSON messages".into(),
            ));
        }
        if !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.
            || self.height <= 0.
        {
            return Err(ShellError("invalid Wry window dimensions".into()));
        }
        let mut bytes = self.css.len();
        for (path, asset) in &self.assets {
            if !path.starts_with('/')
                || path.contains(['?', '#', '\\'])
                || path.split('/').any(|p| p == ".." || p == ".")
                || path == "/index.html"
                || path.starts_with("/__glory/")
            {
                return Err(ShellError("invalid Wry asset path".into()));
            }
            if wry::http::HeaderValue::from_str(&asset.mime).is_err() {
                return Err(ShellError("invalid Wry asset MIME type".into()));
            }
            bytes = bytes.saturating_add(asset.bytes.len());
        }
        if bytes > 32 * 1024 * 1024 {
            return Err(ShellError("Wry local asset budget exceeded".into()));
        }
        let css = self.css.replace('<', "\\3c ");
        Ok(format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{}</style><style id=\"glory-author\">{css}</style></head><body><div id=\"glory-root\"></div></body></html>",
            glory_html::escape(&self.title),
            glory_html::BASE_CSS
        ))
    }
}

pub struct WindowApp {
    app: Option<App>,
    renderer: Renderer,
    executor: Rc<Executor>,
}
impl Default for WindowApp {
    fn default() -> Self {
        Self::new()
    }
}
impl WindowApp {
    pub fn new() -> Self {
        let executor = Rc::new(Executor::new(4096));
        let mut renderer = None;
        let app = App::with_host(executor.clone(), |runtime| {
            let output = Renderer::new(runtime);
            renderer = Some(output.clone());
            output
        });
        Self {
            app: Some(app),
            renderer: renderer.expect("renderer factory"),
            executor,
        }
    }
    pub fn app(&self) -> &App {
        self.app.as_ref().expect("live Wry app")
    }
    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }
    pub fn mount(&self, widget: impl Widget) -> glory_ui::Result {
        self.app().mount(widget)
    }
    pub fn mount_with<W: Widget>(&self, factory: impl FnOnce() -> W) -> glory_ui::Result {
        self.app().mount_with(factory)
    }
    fn observe(&self, waker: &Waker) -> Result<(), ShellError> {
        self.executor.observe(waker);
        self.executor.dirty();
        for _ in 0..64 {
            if !self.executor.poll_one() {
                break;
            }
        }
        let turn = self.app().settle(App::DEFAULT_SETTLE_PASSES)?;
        self.executor.dirty();
        if turn.pending || self.executor.work() {
            waker.wake_by_ref();
        }
        Ok(())
    }
}
impl Drop for WindowApp {
    fn drop(&mut self) {
        drop(self.app.take());
        self.renderer.close();
        self.executor.close();
    }
}

// WebKitGTK also turns non-file URIs into PathBuf values. Filter them
// without performing potentially blocking filesystem I/O on the UI thread.
#[cfg(any(not(windows), test))]
fn drop_paths(mut paths: Vec<std::path::PathBuf>) -> Option<Vec<std::path::PathBuf>> {
    if paths.len() > 1024 {
        return None;
    }
    let mut remaining = 1024 * 1024usize;
    for path in &paths {
        remaining = remaining.checked_sub(path.as_os_str().len())?;
    }
    paths.retain(|path| path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&0));
    (!paths.is_empty()).then_some(paths)
}

enum Message {
    Wake,
    #[cfg(not(windows))]
    FileDrop(Vec<std::path::PathBuf>, (i32, i32)),
}
const IPC_TURN_BUDGET: usize = 64;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const BATCH_ACK_TIMEOUT: Duration = Duration::from_secs(30);
const HOST_STALL_THRESHOLD: Duration = Duration::from_secs(1);

/// Account for host-side modal loops (native file dialogs, Win32 move/resize),
/// OS sleep/Modern Standby clock jumps, and minimized/hidden window WebView
/// occlusion throttling before charging elapsed wall time to the WebView.
fn update_deadline_for_host_state(
    deadline: &mut Option<Instant>,
    now: Instant,
    last_turn: &mut Instant,
    ready: bool,
    window_throttled: bool,
) {
    let gap = now.saturating_duration_since(*last_turn);
    *last_turn = now;
    let Some(until) = deadline else {
        return;
    };
    if gap >= HOST_STALL_THRESHOLD {
        *until += gap;
    }
    if ready && window_throttled {
        let resume_until = now + BATCH_ACK_TIMEOUT;
        if *until < resume_until {
            *until = resume_until;
        }
    }
}

fn drain_inbox_turn(
    inbox: &crate::host_inbox::Receiver,
    renderer: &crate::Renderer,
    ready: &mut bool,
    deadline: &mut Option<Instant>,
) -> Result<(usize, bool), ShellError> {
    let mut processed = 0;
    for _ in 0..IPC_TURN_BUDGET {
        match inbox.pop() {
            Ok(Some(message)) => {
                let flights_before = renderer.in_flight_batches();
                let accepted = renderer.receive(&message)?;
                *ready |= renderer.0.borrow().transport.ready;
                if *ready && !renderer.in_flight() {
                    *deadline = None;
                } else if (*ready && renderer.in_flight_batches() < flights_before)
                    || (accepted && deadline.is_some())
                {
                    *deadline = Some(
                        Instant::now()
                            + if *ready {
                                BATCH_ACK_TIMEOUT
                            } else {
                                STARTUP_TIMEOUT
                            },
                    );
                }
                processed += 1;
            }
            Ok(None) => break,
            Err(_) if processed > 0 => break,
            Err(error) => return Err(ShellError(error.to_string())),
        }
    }
    let has_pending = inbox.resignal();
    Ok((processed, has_pending))
}

pub struct Shell {
    event_loop: EventLoop<Message>,
}
impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}
impl Shell {
    /// Construct on the platform UI/main thread.
    pub fn new() -> Self {
        Self {
            event_loop: EventLoopBuilder::with_user_event().build(),
        }
    }
    pub fn run(self, app: WindowApp, config: Config) -> Result<(), ShellError> {
        self.run_until(app, config, |_| Ok(false))
    }
    /// A local lifecycle hook for application shutdown and native acceptance.
    /// Called after bounded host turns, outside renderer and executor borrows.
    pub fn run_until(
        mut self,
        app: WindowApp,
        config: Config,
        mut finished: impl FnMut(&WindowApp) -> Result<bool, ShellError>,
    ) -> Result<(), ShellError> {
        let html = config.document()?;
        let window = WindowBuilder::new()
            .with_title(&config.title)
            .with_inner_size(tao::dpi::LogicalSize::new(config.width, config.height))
            .build(&self.event_loop)
            .map_err(|e| ShellError(e.to_string()))?;
        let proxy = self.event_loop.create_proxy();
        let (ipc, inbox) = crate::host_inbox::channel(move || {
            let _ = proxy.send_event(Message::Wake);
        });
        let waker = Waker::from(Arc::new(ipc.clone()));
        let mut browser_host = config
            .browser
            .map(|controller| browser::Host::new(controller, waker.clone()))
            .transpose()?;
        let initial_url = if cfg!(target_os = "windows") {
            "http://glory.localhost/index.html"
        } else {
            "glory://localhost/index.html"
        };
        let index = html.into_bytes();
        let assets = config.assets;
        let local_media = app.renderer.0.borrow().local_media;
        let preview_policy = if app.renderer.0.borrow().files.is_some() {
            " blob:"
        } else {
            ""
        };
        let media_policy = if local_media {
            "; media-src glory: http://glory.localhost"
        } else {
            ""
        };
        let policy: Arc<str> = format!(
            "default-src 'none'; script-src 'none'; connect-src 'self' glory: http://glory.localhost; style-src 'unsafe-inline' glory: http://glory.localhost; img-src glory: http://glory.localhost data:{preview_policy}; font-src glory: http://glory.localhost; base-uri 'none'; frame-src 'none'; form-action 'none'{media_policy}"
        )
        .into();
        let batch_slot = crate::BatchSlot::new();
        let protocol_batches = batch_slot.clone();
        let asset_pool = config
            .asset_provider
            .map(|provider| assets::Pool::new(provider, policy.clone()))
            .transpose()?;
        let mut context = config
            .webview_data_directory
            .map(|dir| wry::WebContext::new(Some(dir)));
        let builder = match context.as_mut() {
            Some(context) => WebViewBuilder::new_with_web_context(context),
            None => WebViewBuilder::new(),
        };
        #[cfg(windows)]
        let native_prefix = config.native_ipc_prefix.filter(|p| !p.is_empty());
        let builder = builder
            .with_asynchronous_custom_protocol("glory".into(), move |_, request, responder| {
                let path = request.uri().path();
                if path == crate::BATCH_PULL_PATH {
                    let allowed_host = request
                        .uri()
                        .host()
                        .is_none_or(|host| host == "localhost" || host == "glory.localhost");
                    let (status, mime, body) = if request.method() != "GET" || !allowed_host {
                        (403, "text/plain", Vec::new())
                    } else {
                        match protocol_batches.take_for_query(request.uri().query()) {
                            Ok(bytes) => (200, "application/json; charset=utf-8", bytes),
                            Err(code) => (code, "text/plain", Vec::new()),
                        }
                    };
                    responder.respond(
                        Response::builder()
                            .status(status)
                            .header("Content-Type", mime)
                            .header("Cache-Control", "no-store")
                            .header("X-Content-Type-Options", "nosniff")
                            .header("Content-Security-Policy", &*policy)
                            .body(Cow::Owned(body))
                            .expect("validated batch response headers"),
                    );
                    return;
                }
                if request
                    .uri()
                    .host()
                    .is_none_or(|host| host == "localhost" || host == "glory.localhost")
                    && path != "/index.html"
                    && !path.starts_with("/__glory/")
                    && !assets.contains_key(path)
                    && let Some(pool) = &asset_pool
                {
                    pool.submit(request, responder);
                    return;
                }
                let (status, mime, body) = if request.method() != "GET"
                    || request
                        .uri()
                        .host()
                        .is_some_and(|host| host != "localhost" && host != "glory.localhost")
                {
                    (403, "text/plain", Vec::new())
                } else if path == "/index.html" {
                    (200, "text/html; charset=utf-8", index.clone())
                } else if let Some(asset) = assets.get(path) {
                    (200, asset.mime.as_str(), asset.bytes.clone())
                } else {
                    (404, "text/plain", Vec::new())
                };
                responder.respond(
                    Response::builder()
                        .status(status)
                        .header("Content-Type", mime)
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Content-Security-Policy", &*policy)
                        .body(Cow::Owned(body))
                        .expect("validated static response headers"),
                );
            })
            .with_initialization_script(app.renderer.initialization_script())
            .with_navigation_handler(move |url| url == initial_url)
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_ipc_handler(move |request| {
                // Callbacks never borrow UI or invoke user closures.
                #[cfg(windows)]
                if native_prefix.is_some_and(|prefix| request.body().starts_with(prefix)) {
                    return;
                }
                let _ = ipc.post(request.into_body());
            })
            .with_url(initial_url);
        let builder = if let Some(script) = config.initialization_script {
            builder.with_initialization_script(script)
        } else {
            builder
        };
        #[cfg(not(windows))]
        let builder = if config.file_drop.is_some() {
            let proxy = self.event_loop.create_proxy();
            builder.with_drag_drop_handler(move |event| {
                if let wry::DragDropEvent::Drop { paths, position } = event
                    && let Some(paths) = drop_paths(paths)
                {
                    let _ = proxy.send_event(Message::FileDrop(paths, position));
                }
                false
            })
        } else {
            builder
        };
        #[cfg(target_os = "linux")]
        let webview = {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            builder.build_gtk(window.default_vbox().expect("Tao GTK container"))
        };
        #[cfg(not(target_os = "linux"))]
        let webview = builder.build(&window);
        let webview = webview.map_err(|e| ShellError(e.to_string()))?;
        #[cfg(windows)]
        if let Some(created) = config.webview_created {
            created(&webview)?;
        }
        let mut native = config.native;
        if let Some(host) = &mut native {
            host.opened(&window, &waker)?;
        }
        app.renderer.use_shell_pipeline_default()?;
        let mut result = Ok(());
        let mut ready = false;
        let mut exiting = false;
        let mut last_turn = Instant::now();
        let mut deadline = Some(last_turn + STARTUP_TIMEOUT);
        self.event_loop.run_return(|event,target,flow| {
            if exiting {*flow=ControlFlow::Exit;return;}
            *flow=deadline.map_or(ControlFlow::Wait,ControlFlow::WaitUntil);
            if let Event::Opened {ref urls}=event && let Some(host)=&mut native {
                let urls=urls.iter().filter(|url|url.as_str().len()<=8192).take(16).map(ToString::to_string).collect::<Vec<_>>();
                if let Err(error)=host.opened_urls(&urls){result=Err(error);exiting=true;*flow=ControlFlow::Exit;return;}
            }
            if let Event::WindowEvent {window_id,event:ref window_event,..}=event
                && browser_host.as_mut().is_some_and(|host|host.window_event(window_id,window_event)) {return;}
            if matches!(event,Event::WindowEvent{window_id,event:WindowEvent::CloseRequested,..} if window_id==window.id()) {
                match native.as_mut().map_or(Ok(true),|host|host.close_requested(&window)) {
                    Ok(false)=>return,
                    Err(error)=>result=Err(error),
                    Ok(true)=>{},
                }
                exiting=true;*flow=ControlFlow::Exit;return;
            }
            let turn=(||->Result<bool,ShellError>{
                if matches!(event,Event::UserEvent(Message::Wake)) {inbox.acknowledge();}
                if !matches!(event,Event::MainEventsCleared|Event::UserEvent(_)|Event::NewEvents(_)) {return Ok(false);}
                #[cfg(not(windows))]
                if let Event::UserEvent(Message::FileDrop(paths, position)) = event
                    && let Some(handler) = &config.file_drop
                {
                    handler(&webview, paths, position);
                }
                let now = Instant::now();
                let window_throttled = window.is_minimized() || !window.is_visible();
                update_deadline_for_host_state(&mut deadline, now, &mut last_turn, ready, window_throttled);
                let (_, has_pending) = drain_inbox_turn(&inbox, &app.renderer, &mut ready, &mut deadline)?;
                if !has_pending && deadline.is_some_and(|deadline|Instant::now()>=deadline) {return Err(ShellError("Wry document/acknowledgement timed out".into()));}
                if let Some(host)=&mut browser_host {host.poll(target);}
                if native.as_mut().is_some_and(|host|match host.poll(&window) {Ok(quit)=>quit,Err(error)=>{result=Err(error);true}}) {return Ok(true);}
                app.observe(&waker)?;
                while let Some(outbound)=app.renderer.take_outbound(crate::DEFAULT_PULL_THRESHOLD_BYTES)? {
                    let script=match outbound {
                        crate::Outbound::Inline(script)=>script,
                        crate::Outbound::Pull {script,session,sequence,payload}=>{
                            batch_slot.store(session,sequence,payload).map_err(|message|ShellError(message.into()))?;
                            script
                        }
                    };
                    webview.evaluate_script(&script).map_err(|e|ShellError(e.to_string()))?;
                    deadline=Some(Instant::now()+BATCH_ACK_TIMEOUT);
                }
                finished(&app)
            })();
            match turn {Ok(true)=>{exiting=true;*flow=ControlFlow::Exit;},Err(error)=>{result=Err(error);exiting=true;*flow=ControlFlow::Exit;},_=>{}}
            if !matches!(*flow,ControlFlow::Exit) {*flow=deadline.map_or(ControlFlow::Wait,ControlFlow::WaitUntil);}
        });
        inbox.close();
        batch_slot.clear();
        if let Some(host) = &mut native {
            host.closed(&window);
        }
        drop(native);
        drop(browser_host);
        drop(app);
        drop(webview);
        drop(window);
        result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use glory_render::Render;

    use super::*;

    #[test]
    fn drop_paths_filter_uris_and_reject_oversized_drops_without_partial_delivery() {
        let local = std::env::current_dir().unwrap().join("file with spaces");
        let uri = std::path::PathBuf::from("https://example.org/file");
        assert!(drop_paths(vec![uri.clone(), "relative".into()]).is_none());
        assert_eq!(
            drop_paths(vec![uri, local.clone()]),
            Some(vec![local.clone()])
        );
        assert_eq!(drop_paths(vec![local.clone(); 1024]).unwrap().len(), 1024);
        assert!(drop_paths(vec![local.clone(); 1025]).is_none());
        assert!(drop_paths(vec![local, "x".repeat(1024 * 1024).into()]).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn native_ipc_cannot_reserve_glory_json() {
        for prefix in ["{", "{\"v\":"] {
            assert!(
                Config {
                    native_ipc_prefix: Some(prefix),
                    ..Default::default()
                }
                .document()
                .is_err()
            );
        }
        assert!(
            Config {
                native_ipc_prefix: Some(""),
                ..Default::default()
            }
            .document()
            .is_ok()
        );
    }

    #[test]
    fn turn_drains_bounded_ipc_batch_enabling_event_coalescing_and_resignals_remainder() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        let (sender, receiver) = crate::host_inbox::channel(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        let runtime = glory_render::RuntimeId::new();
        let mut ids = glory_render::NodeIds::new(runtime);
        let root = ids.allocate();
        let mut renderer = crate::Renderer::new(runtime);
        renderer
            .apply(&[
                glory_render::Mutation::Create {
                    id: root,
                    node: std::rc::Rc::new(glory_render::Descriptor::new(
                        glory_render::Props::View,
                    )),
                },
                glory_render::Mutation::Place {
                    id: root,
                    parent: None,
                    before: None,
                },
            ])
            .unwrap();
        renderer
            .listen(root, glory_render::EventKind::Scroll, true)
            .unwrap();
        let session = renderer.session();
        let node = format!(
            "{}.{}.{}",
            root.runtime().value(),
            root.slot(),
            root.generation()
        );

        sender
            .post(
                serde_json::json!({"v": crate::protocol::VERSION, "session": session, "type": "ready"})
                    .to_string(),
            )
            .unwrap();
        for step in 1..=70 {
            sender
                .post(
                    serde_json::json!({
                        "v": crate::protocol::VERSION,
                        "session": session,
                        "type": "event",
                        "node": node,
                        "event": {
                            "kind": "scroll",
                            "x": 0.0,
                            "y": step as f64,
                            "viewport_width": 200.0,
                            "viewport_height": 100.0
                        }
                    })
                    .to_string(),
                )
                .unwrap();
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1);

        receiver.acknowledge();
        let mut ready = false;
        let mut deadline = Some(Instant::now() + STARTUP_TIMEOUT);
        let (drained, has_pending) =
            drain_inbox_turn(&receiver, &renderer, &mut ready, &mut deadline).unwrap();
        assert_eq!(drained, IPC_TURN_BUDGET);
        assert!(has_pending);
        assert!(ready && deadline.is_none());
        // Remaining 7 messages must trigger a single coalesced wake for the next turn.
        assert_eq!(wakes.load(Ordering::SeqCst), 2);

        let mut inputs = Vec::new();
        renderer.drain(&mut inputs);
        assert_eq!(
            inputs.len(),
            1,
            "63 scroll inputs in one turn coalesce to 1"
        );

        assert!(
            sender
                .post("x".repeat(crate::protocol::MAX_IPC_BYTES + 1))
                .is_err()
        );
        receiver.acknowledge();
        let (rest, has_fault_pending) =
            drain_inbox_turn(&receiver, &renderer, &mut ready, &mut deadline).unwrap();
        assert_eq!(rest, 7);
        assert!(has_fault_pending);
        assert_eq!(wakes.load(Ordering::SeqCst), 3);

        inputs.clear();
        renderer.drain(&mut inputs);
        assert_eq!(inputs.len(), 1, "accepted prefix is observed before fault");

        receiver.acknowledge();
        assert!(drain_inbox_turn(&receiver, &renderer, &mut ready, &mut deadline).is_err());
    }

    #[test]
    fn host_stalls_minimized_windows_and_queued_acks_do_not_false_timeout() {
        let start = Instant::now();
        let mut last_turn = start;
        let mut deadline = Some(start + BATCH_ACK_TIMEOUT);

        // A 45-second native modal dialog or OS sleep jump extends the deadline
        // instead of charging the blocked host loop against the WebView.
        let after_modal = start + Duration::from_secs(45);
        update_deadline_for_host_state(&mut deadline, after_modal, &mut last_turn, true, false);
        assert!(deadline.unwrap() > after_modal);

        // While minimized/hidden (WebView2 EcoQoS / occlusion suspension),
        // background updates keep a fresh post-restore acknowledgement window.
        let while_minimized = after_modal + Duration::from_millis(500);
        deadline = Some(while_minimized + Duration::from_secs(1));
        update_deadline_for_host_state(&mut deadline, while_minimized, &mut last_turn, true, true);
        assert_eq!(deadline, Some(while_minimized + BATCH_ACK_TIMEOUT));

        // Once visible and polling normally without IPC progress, the deadline expires.
        let after_hang = while_minimized + BATCH_ACK_TIMEOUT;
        for step in 1..=60 {
            let tick = while_minimized + Duration::from_millis(500 * step);
            update_deadline_for_host_state(&mut deadline, tick, &mut last_turn, true, false);
        }
        assert!(after_hang >= deadline.unwrap());

        // An Ack queued behind > IPC_TURN_BUDGET input events keeps has_pending=true
        // and refreshes the deadline until the Ack is drained on the next turn.
        let (sender, receiver) = crate::host_inbox::channel(|| {});
        let runtime = glory_render::RuntimeId::new();
        let mut ids = glory_render::NodeIds::new(runtime);
        let root = ids.allocate();
        let mut renderer = crate::Renderer::new(runtime);
        renderer
            .apply(&[
                glory_render::Mutation::Create {
                    id: root,
                    node: std::rc::Rc::new(glory_render::Descriptor::new(
                        glory_render::Props::View,
                    )),
                },
                glory_render::Mutation::Place {
                    id: root,
                    parent: None,
                    before: None,
                },
            ])
            .unwrap();
        renderer
            .listen(root, glory_render::EventKind::Scroll, true)
            .unwrap();
        let session = renderer.session();
        let node = format!(
            "{}.{}.{}",
            root.runtime().value(),
            root.slot(),
            root.generation()
        );
        sender
            .post(
                serde_json::json!({"v": crate::protocol::VERSION, "session": session, "type": "ready"})
                    .to_string(),
            )
            .unwrap();
        let mut ready = false;
        let mut ack_deadline = Some(Instant::now() + STARTUP_TIMEOUT);
        drain_inbox_turn(&receiver, &renderer, &mut ready, &mut ack_deadline).unwrap();
        assert!(ready && ack_deadline.is_none());

        let script = renderer.take_script().unwrap().unwrap();
        assert!(renderer.in_flight() && script.contains("__gloryWryReceive"));
        // Simulate an already-expired deadline when a burst of 70 scroll events + Ack arrives.
        let expired = Instant::now() - Duration::from_secs(1);
        ack_deadline = Some(expired);
        for step in 1..=70 {
            sender
                .post(
                    serde_json::json!({
                        "v": crate::protocol::VERSION,
                        "session": session,
                        "type": "event",
                        "node": node,
                        "event": {
                            "kind": "scroll",
                            "x": 0.0,
                            "y": step as f64,
                            "viewport_width": 200.0,
                            "viewport_height": 100.0
                        }
                    })
                    .to_string(),
                )
                .unwrap();
        }
        sender
            .post(
                serde_json::json!({"v": crate::protocol::VERSION, "session": session, "type": "ack", "sequence": "1"})
                    .to_string(),
            )
            .unwrap();

        let (first_turn, has_pending) =
            drain_inbox_turn(&receiver, &renderer, &mut ready, &mut ack_deadline).unwrap();
        assert_eq!(first_turn, IPC_TURN_BUDGET);
        assert!(has_pending);
        assert!(ack_deadline.unwrap() > Instant::now());

        let (second_turn, has_pending) =
            drain_inbox_turn(&receiver, &renderer, &mut ready, &mut ack_deadline).unwrap();
        assert_eq!(second_turn, 7);
        assert!(!has_pending);
        assert!(!renderer.in_flight());
        assert!(ack_deadline.is_none());
    }
}
