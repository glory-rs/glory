//! Desktop lifecycle. Wry callbacks enqueue strings; Rust UI stays on this loop.
use crate::Renderer;
mod assets;
pub mod browser;
pub use assets::{AssetProvider, AssetSource, MAX_RANGE_BYTES};
use glory_core::executor::Executor;
use glory_ui::{App, Widget};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
    task::Waker,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop, EventLoopBuilder},
    platform::run_return::EventLoopExtRunReturn,
    window::WindowBuilder,
};
use wry::{WebViewBuilder, http::Response};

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
#[cfg(target_os = "windows")]
pub use tao::platform::windows::WindowExtWindows as NativeWindowExtWindows;
pub use tao::window::Window as NativeWindow;
pub use tao::{
    dpi::{LogicalSize, PhysicalPosition},
    window::Fullscreen,
};
pub struct Config {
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
            native: None,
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

enum Message {
    Wake,
}
const IPC_TURN_BUDGET: usize = 64;

fn drain_inbox_turn(
    inbox: &crate::host_inbox::Receiver,
    renderer: &crate::Renderer,
    ready: &mut bool,
    deadline: &mut Option<Instant>,
) -> Result<usize, ShellError> {
    let mut processed = 0;
    for _ in 0..IPC_TURN_BUDGET {
        match inbox.pop() {
            Ok(Some(message)) => {
                let flights_before = renderer.in_flight_batches();
                renderer.receive(&message)?;
                *ready |= renderer.0.borrow().transport.ready;
                if *ready && !renderer.in_flight() {
                    *deadline = None;
                } else if *ready && renderer.in_flight_batches() < flights_before {
                    *deadline = Some(Instant::now() + Duration::from_secs(15));
                }
                processed += 1;
            }
            Ok(None) => break,
            Err(_) if processed > 0 => break,
            Err(error) => return Err(ShellError(error.to_string())),
        }
    }
    inbox.resignal();
    Ok(processed)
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
        let builder = WebViewBuilder::new()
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
                let _ = ipc.post(request.into_body());
            })
            .with_url(initial_url);
        let builder = if let Some(script) = config.initialization_script {
            builder.with_initialization_script(script)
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
        let mut native = config.native;
        if let Some(host) = &mut native {
            host.opened(&window, &waker)?;
        }
        if app.renderer.outbound_pipeline() == 1 {
            app.renderer
                .set_outbound_pipeline(crate::DEFAULT_PIPELINE_BATCHES)?;
        }
        let mut result = Ok(());
        let mut ready = false;
        let mut exiting = false;
        let mut deadline = Some(Instant::now() + Duration::from_secs(15));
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
                drain_inbox_turn(&inbox, &app.renderer, &mut ready, &mut deadline)?;
                if deadline.is_some_and(|deadline|Instant::now()>=deadline) {return Err(ShellError("Wry document/acknowledgement timed out".into()));}
                if let Some(host)=&mut browser_host {host.poll(target);}
                if native.as_mut().is_some_and(|host|match host.poll(&window) {Ok(quit)=>quit,Err(error)=>{result=Err(error);true}}) {return Ok(true);}
                app.observe(&waker)?;
                while let Some(outbound)=app.renderer.take_outbound(crate::DEFAULT_PULL_THRESHOLD_BYTES)? {
                    let script=match outbound {
                        crate::Outbound::Inline(script)=>script,
                        crate::Outbound::Pull {script,session,sequence,payload}=>{
                            batch_slot.store(session,sequence,payload);
                            script
                        }
                    };
                    webview.evaluate_script(&script).map_err(|e|ShellError(e.to_string()))?;
                    deadline=Some(Instant::now()+Duration::from_secs(15));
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
    use super::*;
    use glory_render::Render;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
        let mut deadline = Some(Instant::now() + Duration::from_secs(15));
        let drained = drain_inbox_turn(&receiver, &renderer, &mut ready, &mut deadline).unwrap();
        assert_eq!(drained, IPC_TURN_BUDGET);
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
        let rest = drain_inbox_turn(&receiver, &renderer, &mut ready, &mut deadline).unwrap();
        assert_eq!(rest, 7);
        assert_eq!(wakes.load(Ordering::SeqCst), 3);

        inputs.clear();
        renderer.drain(&mut inputs);
        assert_eq!(inputs.len(), 1, "accepted prefix is observed before fault");

        receiver.acknowledge();
        assert!(drain_inbox_turn(&receiver, &renderer, &mut ready, &mut deadline).is_err());
    }
}
