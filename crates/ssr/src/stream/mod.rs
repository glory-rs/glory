//! Pull-driven SSR. The first frame is available before any loader is polled;
//! demand polls ready local tasks and commits incremental HTML edits. Dropping
//! the body cancels its App and futures. HTTP/DOM bootstrap is an outer adapter.
pub(super) mod edits;
mod host;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use glory_render::RuntimeId;
#[cfg(test)]
use glory_render::{Input, Mutation, Query, QueryToken, Render};
use glory_resource::Resources;
use glory_ui::{App, Scope, Widget};

use super::Renderer;

#[derive(Clone, Debug)]
pub enum Error {
    Ui(glory_ui::Error),
    Resources(glory_resource::Error),
    Json(String),
    Limit(&'static str),
    Config,
}
impl From<glory_ui::Error> for Error {
    fn from(error: glory_ui::Error) -> Self {
        Self::Ui(error)
    }
}
impl From<glory_resource::Error> for Error {
    fn from(error: glory_resource::Error) -> Self {
        Self::Resources(error)
    }
}
impl From<glory_render::Error> for Error {
    fn from(error: glory_render::Error) -> Self {
        Self::Ui(error.into())
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.to_string())
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub chunk_bytes: usize,
    pub tasks: usize,
    pub polls_per_tick: usize,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            chunk_bytes: 8 * 1024 * 1024,
            tasks: 4096,
            polls_per_tick: 64,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Shell,
    Patch,
    End,
}
/// Shell body is a pending stream HTML fragment, deliberately not yet adoptable
/// by web::hydrate. Patch/End bodies are versioned JSON
/// envelopes; they never contain RuntimeId/NodeId. The receiver applies edits,
/// then relabels keys with End.rekey before ordinary final-state hydration.
#[derive(Clone, Debug)]
pub struct Frame {
    kind: FrameKind,
    sequence: u64,
    body: String,
    initial: Option<String>,
    raw_limit: usize,
}
impl Frame {
    pub fn kind(&self) -> FrameKind {
        self.kind
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn body(&self) -> &str {
        &self.body
    }
    /// Parser-blocking external bootstrap executes after its complete inert
    /// data block. Serve [`crate::STREAM_SCRIPT`] at script_url; no inline eval.
    /// Emit Bootstrap::head_script before the shell to capture early editing.
    pub fn to_html(&self, bootstrap: &Bootstrap) -> Result<String, Error> {
        self.to_html_with_limit(bootstrap, self.raw_limit)
    }

    /// Encode one atomic HTML block. The wire budget includes escaped content,
    /// attributes and bootstrap tags, independently of the raw frame budget.
    pub fn to_html_with_limit(
        &self,
        bootstrap: &Bootstrap,
        html_bytes: usize,
    ) -> Result<String, Error> {
        bootstrap.validate()?;
        if self.sequence > 9_007_199_254_740_991 {
            return Err(Error::Limit("HTML frame sequence"));
        }
        let mut output = HtmlBlock {
            text: String::new(),
            limit: html_bytes.min(8 * 1024 * 1024),
        };
        self.encode(bootstrap, &mut output)
            .map_err(|_| Error::Limit("HTML frame bytes"))?;
        Ok(output.text)
    }

    fn encode(&self, bootstrap: &Bootstrap, out: &mut HtmlBlock) -> std::fmt::Result {
        use std::fmt::Write;

        use glory_html::{write_escaped, write_script_data};
        let nonce = |out: &mut HtmlBlock| {
            if let Some(nonce) = &bootstrap.nonce {
                out.write_str(" nonce=\"")?;
                write_escaped(nonce, out)?;
                out.write_char('"')?;
            }
            Ok(())
        };
        if self.kind == FrameKind::Shell {
            out.write_str("<div id=\"")?;
            write_escaped(&bootstrap.root_id, out)?;
            out.write_str("\" data-gly-stream-pending=\"\">")?;
            out.write_str(&self.body)?;
            out.write_str("</div>")?;
        }
        out.write_str("<script type=\"application/json\" data-gly-stream=\"")?;
        write_escaped(&bootstrap.root_id, out)?;
        out.write_char('"')?;
        nonce(out)?;
        out.write_char('>')?;
        if self.kind == FrameKind::Shell {
            write!(
                out,
                r#"{{"version":2,"kind":"start","sequence":0,"html_version":{},"data_id":"#,
                glory_html::FORMAT_VERSION
            )?;
            let mut id = Vec::new();
            serde_json::to_writer(
                glory_html::LimitedJson {
                    bytes: &mut id,
                    limit: out.limit - out.text.len(),
                },
                &bootstrap.data_id,
            )
            .map_err(|_| std::fmt::Error)?;
            write_script_data(std::str::from_utf8(&id).expect("JSON is UTF-8"), out)?;
            out.write_str(",\"nodes\":")?;
            write_script_data(self.initial.as_deref().expect("shell manifest"), out)?;
            out.write_char('}')?;
        } else {
            write_script_data(&self.body, out)?;
        }
        out.write_str("</script><script src=\"")?;
        write_escaped(&bootstrap.script_url, out)?;
        out.write_char('"')?;
        nonce(out)?;
        out.write_str("></script>")
    }
}

struct HtmlBlock {
    text: String,
    limit: usize,
}
impl std::fmt::Write for HtmlBlock {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if s.len() > self.limit - self.text.len() {
            return Err(std::fmt::Error);
        }
        self.text.push_str(s);
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Bootstrap {
    pub root_id: String,
    pub data_id: String,
    pub script_url: String,
    pub nonce: Option<String>,
}
impl Bootstrap {
    fn validate(&self) -> Result<(), Error> {
        if self.root_id.is_empty()
            || self.data_id.is_empty()
            || self.root_id == self.data_id
            || self.script_url.is_empty()
        {
            Err(Error::Config)
        } else {
            Ok(())
        }
    }
    /// Install the shared preload event hub before parsing editable shell DOM.
    /// The HTTP host supplies script-src/nonce policy and serves STREAM_SCRIPT.
    pub fn head_script(&self) -> Result<String, Error> {
        self.validate()?;
        let nonce = self
            .nonce
            .as_ref()
            .map(|value| format!(" nonce=\"{}\"", glory_html::escape(value)))
            .unwrap_or_default();
        Ok(format!(
            "<script src=\"{}\"{nonce}></script>",
            glory_html::escape(&self.script_url)
        ))
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub tasks: usize,
    pub frames: u64,
    pub nodes: usize,
}
/// A local (!Send) request body. It owns the entire UI/request lifetime; keep
/// polling on the host's local executor. There is no eager producer or channel.
pub struct Stream {
    app: Option<App>,
    renderer: Option<Renderer>,
    edits: Rc<RefCell<edits::Edits>>,
    executor: Rc<host::Executor>,
    resources: Resources,
    shell: Option<String>,
    initial: Option<String>,
    sequence: u64,
    config: Config,
    done: bool,
}
pub fn stream_with<W: Widget>(
    resources: Resources,
    config: Config,
    factory: impl FnOnce(&Scope, &Resources) -> W,
) -> Result<Stream, Error> {
    if config.chunk_bytes == 0 || config.tasks == 0 || config.polls_per_tick == 0 {
        return Err(Error::Config);
    }
    let executor = Rc::new(host::Executor::new(config.tasks));
    let edits = Rc::new(RefCell::new(edits::Edits::new(config.chunk_bytes)));
    let mut renderer = None;
    let app = App::with_host(executor.clone(), |runtime: RuntimeId| {
        let host = Renderer::with_edits(runtime, edits.clone());
        renderer = Some(host.clone());
        host
    });
    app.mount_with(|| factory(app.scope(), &resources))?;
    let renderer = renderer.expect("renderer created");
    let (html, initial) = edits.borrow_mut().initial(&renderer.0.borrow().mapper)?;
    let shell = format!("<!--gly:stream:2-->{html}<!--gly:/stream:2-->");
    if shell.len().saturating_add(initial.len()) > config.chunk_bytes {
        return Err(Error::Limit("shell bytes"));
    }
    edits.borrow_mut().recording = true;
    Ok(Stream {
        app: Some(app),
        renderer: Some(renderer),
        edits,
        executor,
        resources,
        shell: Some(shell),
        initial: Some(initial),
        sequence: 0,
        config,
        done: false,
    })
}
impl Stream {
    pub fn stats(&self) -> Stats {
        Stats {
            tasks: self.executor.len(),
            frames: self.sequence,
            nodes: self.app.as_ref().map_or(0, |app| app.stats().nodes),
        }
    }
    pub fn cancel(&mut self) {
        self.done = true;
        self.shell = None;
        self.initial = None;
        drop(self.app.take());
        drop(self.renderer.take());
        self.executor.close();
        self.edits.borrow_mut().clear();
        self.resources.discard_unused();
    }
    pub async fn next_frame(&mut self) -> Option<Result<Frame, Error>> {
        futures_util::future::poll_fn(|context| Pin::new(&mut *self).poll_frame(context)).await
    }
    fn frame(&mut self, kind: FrameKind, body: String) -> Result<Frame, Error> {
        if body.len() > self.config.chunk_bytes {
            return Err(Error::Limit("frame bytes"));
        }
        let sequence = self.sequence;
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(Error::Limit("frame sequence"))?;
        let initial = if kind == FrameKind::Shell {
            self.initial.take()
        } else {
            None
        };
        Ok(Frame {
            kind,
            body,
            sequence,
            initial,
            raw_limit: self.config.chunk_bytes,
        })
    }
    fn finish_end(&mut self) -> Poll<Result<Frame, Error>> {
        let resources = match self.resources.snapshot().and_then(|s| s.to_json()) {
            Ok(resources) => resources,
            Err(error) => return Poll::Ready(Err(error.into())),
        };
        let pairs = match self
            .renderer
            .as_ref()
            .expect("renderer")
            .0
            .borrow_mut()
            .mapper
            .canonicalize()
        {
            Ok(pairs) => pairs,
            Err(error) => return Poll::Ready(Err(error.into())),
        };
        let pairs: Vec<_> = pairs
            .into_iter()
            .map(|(old, new)| [old.to_string(), new.to_string()])
            .collect();
        let serialized = match serde_json::to_string(&pairs) {
            Ok(serialized) => serialized,
            Err(error) => return Poll::Ready(Err(error.into())),
        };
        let body = format!(
            "{{\"version\":2,\"kind\":\"end\",\"sequence\":{},\"html_version\":{},\"rekey\":{serialized},\"resources\":{resources}}}",
            self.sequence,
            glory_html::FORMAT_VERSION,
        );
        let frame = self.frame(FrameKind::End, body);
        self.cancel();
        Poll::Ready(frame)
    }
    fn advance(&mut self, context: &mut Context<'_>) -> Poll<Result<Frame, Error>> {
        self.executor.observe(context.waker());
        if let Some(shell) = self.shell.take() {
            return Poll::Ready(self.frame(FrameKind::Shell, shell));
        }
        for _ in 0..self.config.polls_per_tick {
            let app = self.app.as_ref().expect("active stream");
            if self.executor.dirty() {
                app.flush()?;
            }
            let edits = self.edits.borrow_mut().take();
            if !edits.is_empty() {
                let body = format!(
                    r#"{{"kind":"patch","ops":[{edits}],"sequence":{},"version":2}}"#,
                    self.sequence
                );
                return Poll::Ready(self.frame(FrameKind::Patch, body));
            }
            if app.runtime_stats().blocking_tasks() == 0
                && self.executor.blocking_len() == 0
                && !self.executor.work()
            {
                return self.finish_end();
            }
            if !self.executor.poll_one() {
                return Poll::Pending;
            }
        }
        // Yield a busy local producer fairly. No future is polled while the
        // consumer is waiting for a network write or otherwise not demanding.
        if self.executor.work() {
            context.waker().wake_by_ref();
            return Poll::Pending;
        }
        if self
            .app
            .as_ref()
            .expect("active stream")
            .runtime_stats()
            .blocking_tasks()
            == 0
            && self.executor.blocking_len() == 0
        {
            return self.finish_end();
        }
        Poll::Pending
    }
    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame, Error>>> {
        if self.done {
            return Poll::Ready(None);
        }
        match self.advance(context) {
            Poll::Ready(Err(error)) => {
                self.cancel();
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(Ok(frame)) => Poll::Ready(Some(Ok(frame))),
            Poll::Pending => Poll::Pending,
        }
    }
}
impl futures_core::Stream for Stream {
    type Item = Result<Frame, Error>;
    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.poll_frame(context)
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.cancel();
    }
}
