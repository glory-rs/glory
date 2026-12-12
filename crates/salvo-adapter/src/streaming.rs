use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak, mpsc as std_mpsc};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use futures_core::Stream;
use glory_ssr::stream::{Bootstrap, FrameKind, Stream as SsrStream};
use salvo::Response;
use salvo::http::{HeaderValue, header};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

/// Standard HTTP response headers required for unbuffered progressive HTML streaming.
pub const STREAM_HEADERS: [(&str, &str); 3] = [
    ("content-type", "text/html; charset=utf-8"),
    ("cache-control", "no-store"),
    ("x-accel-buffering", "no"),
];

/// Document and bootstrap configuration. Serve [`glory_ssr::STREAM_SCRIPT`] at
/// `bootstrap.script_url` under the application's CSP. Hydration is optional.
#[derive(Clone, Debug)]
pub struct StreamPage {
    pub document: glory_ssr::Document,
    pub bootstrap: Bootstrap,
}

/// Cooperative limits for admitted requests. Defaults are 60 seconds total
/// and 15 seconds idle. Synchronous application code runs to completion before
/// the next deadline check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamTimeouts {
    /// Total time from admission, including startup and all body demands.
    pub request: Option<Duration>,
    /// Time without a successful frame reply, including waiting for body demand
    /// or a pending loader. Starts after the shell is prepared.
    pub idle: Option<Duration>,
}
impl Default for StreamTimeouts {
    fn default() -> Self {
        Self {
            request: Some(Duration::from_secs(60)),
            idle: Some(Duration::from_secs(15)),
        }
    }
}
impl StreamTimeouts {
    /// Explicit opt-out for applications that manage their own deadlines.
    pub const UNLIMITED: Self = Self {
        request: None,
        idle: None,
    };
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Which configured deadline expired. No application state crosses threads.
pub enum StreamTimeout {
    /// The admitted request exceeded its total lifetime.
    Request,
    /// No frame reply was prepared within the configured idle interval.
    Idle,
}

#[derive(Debug)]
pub enum StreamError {
    /// No worker is admitted; retry or return HTTP 503. There is no wait queue.
    Busy,
    Config,
    Ui(glory_ui::Error),
    Render(glory_ssr::stream::Error),
    Io(io::Error),
    /// A worker exited (including a panic) without completing its reply.
    WorkerStopped,
    /// Cooperative request/idle expiration; the stream emits no successful End.
    Timeout(StreamTimeout),
}
impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for StreamError {}

const MAX_IDLE_WORKERS: usize = 64;
type WorkerJob = Box<dyn FnOnce() -> Option<OwnedSemaphorePermit> + Send>;

struct WorkerPool {
    max_idle: usize,
    idle: Mutex<IdleWorkers>,
}
struct IdleWorkers {
    closed: bool,
    senders: Vec<std_mpsc::SyncSender<WorkerJob>>,
}
impl WorkerPool {
    fn new(max_requests: usize) -> Arc<Self> {
        Arc::new(Self {
            max_idle: max_requests.min(MAX_IDLE_WORKERS),
            idle: Mutex::new(IdleWorkers {
                closed: false,
                senders: Vec::new(),
            }),
        })
    }

    fn dispatch(self: &Arc<Self>, mut job: WorkerJob) -> Result<(), io::Error> {
        loop {
            let sender = self.idle.lock().expect("stream worker pool").senders.pop();
            let Some(sender) = sender else {
                break;
            };
            match sender.send(job) {
                Ok(()) => return Ok(()),
                Err(disconnected) => job = disconnected.0,
            }
        }
        let pool = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("glory-salvo-ssr".into())
            .spawn(move || run_worker(pool, job))
            .map(|_| ())
    }
}
impl Drop for WorkerPool {
    fn drop(&mut self) {
        let mut idle = self.idle.lock().expect("stream worker pool");
        idle.closed = true;
        idle.senders.clear();
    }
}

fn run_worker(pool: Weak<WorkerPool>, first: WorkerJob) {
    let mut current = Some(first);
    while let Some(job) = current.take() {
        let permit = job();
        let Some(pool_strong) = pool.upgrade() else {
            drop(permit);
            return;
        };
        let (tx, rx) = std_mpsc::sync_channel(1);
        let parked = {
            let mut idle = pool_strong.idle.lock().expect("stream worker pool");
            if !idle.closed && idle.senders.len() < pool_strong.max_idle {
                idle.senders.push(tx);
                true
            } else {
                false
            }
        };
        drop(pool_strong);
        drop(permit);
        if !parked {
            return;
        }
        current = rx.recv().ok();
    }
}

/// Share one renderer across routes. At most `max_requests` native worker
/// threads run requests concurrently; idle worker threads are pooled for reuse
/// while each request owns a fresh current-thread Tokio runtime and !Send UI
/// that are dropped before the admission slot returns.
///
/// The network body requests exactly one frame per poll cycle. There is no
/// eager producer or queued frame backlog. Dropping it cancels idle workers
/// and workers awaiting resource I/O, without blocking the network thread.
#[derive(Clone)]
pub struct StreamRenderer {
    slots: Arc<Semaphore>,
    pool: Arc<WorkerPool>,
    timeouts: StreamTimeouts,
}
impl StreamRenderer {
    /// Limit request lifetimes using [`StreamTimeouts::default`].
    pub fn new(max_requests: usize) -> Result<Self, StreamError> {
        Self::with_timeouts(max_requests, StreamTimeouts::default())
    }

    /// Set explicit request/idle limits shared by cloned renderers. Zero and
    /// unrepresentable durations are rejected before any worker is admitted.
    pub fn with_timeouts(
        max_requests: usize,
        timeouts: StreamTimeouts,
    ) -> Result<Self, StreamError> {
        if max_requests == 0
            || max_requests > Semaphore::MAX_PERMITS
            || [timeouts.request, timeouts.idle]
                .into_iter()
                .flatten()
                .any(|time| time.is_zero() || Instant::now().checked_add(time).is_none())
        {
            return Err(StreamError::Config);
        }
        Ok(Self {
            slots: Arc::new(Semaphore::new(max_requests)),
            pool: WorkerPool::new(max_requests),
            timeouts,
        })
    }

    /// Construct the Stream, Resources and UI inside `factory` on the worker
    /// and return a framework-agnostic pull-driven HTML chunk stream.
    ///
    /// Captures must be `Send`; the UI and its resource futures need not be.
    /// Returns only after shell serialization succeeds, before polling any
    /// resource loader. Pair with [`STREAM_HEADERS`] when integrating with custom
    /// `http` / `http-body` / Tower servers.
    pub async fn render_body(
        &self,
        page: StreamPage,
        factory: impl FnOnce() -> Result<SsrStream, glory_ssr::stream::Error> + Send + 'static,
    ) -> Result<StreamBody, StreamError> {
        // Validate all outer configuration before executing application code.
        let mut opening = page.document.opening_html().map_err(StreamError::Ui)?;
        opening.push_str(&page.bootstrap.head_script().map_err(StreamError::Render)?);
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| StreamError::Busy)?;
        let (started, initial) = oneshot::channel();
        let (demand, requests) = mpsc::channel(1);
        let timing = Timing::new(self.timeouts)?;
        let terminal = Arc::new(Mutex::new(None));
        let worker_terminal = terminal.clone();
        let job: WorkerJob = Box::new(move || {
            // Release admission only after the UI, futures and runtime drop.
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = started.send(Err(StreamError::Io(error)));
                    return Some(permit);
                }
            };
            runtime.block_on(serve(
                page.bootstrap,
                opening,
                factory,
                started,
                requests,
                timing,
                worker_terminal,
            ));
            drop(runtime);
            Some(permit)
        });
        self.pool.dispatch(job).map_err(StreamError::Io)?;
        let first = initial.await.map_err(|_| StreamError::WorkerStopped)??;
        Ok(StreamBody {
            first: Some(first),
            demand: Some(demand),
            pending: None,
            done: false,
            terminal,
        })
    }

    /// Construct the Stream, Resources and UI inside `factory` on the worker.
    /// Captures must be Send; the UI and its resource futures need not be.
    ///
    /// Returns only after shell serialization succeeds, before polling any
    /// resource loader. Startup failures can still become an HTTP error response.
    /// Later failures are body errors and terminate the transport, never a false
    /// successful End. Middleware/proxies must preserve incremental flushing.
    pub async fn render(
        &self,
        page: StreamPage,
        factory: impl FnOnce() -> Result<SsrStream, glory_ssr::stream::Error> + Send + 'static,
    ) -> Result<Response, StreamError> {
        let body = self.render_body(page, factory).await?;
        let mut response = super::html_headers();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
            .headers_mut()
            .insert("x-accel-buffering", HeaderValue::from_static("no"));
        response.stream(body);
        Ok(response)
    }
}

struct Chunk {
    html: String,
    end: bool,
}
type Reply = oneshot::Sender<Result<Chunk, StreamError>>;
type Terminal = Arc<Mutex<Option<StreamTimeout>>>;

struct Timing {
    request: Option<Instant>,
    idle: Option<Instant>,
    idle_duration: Option<Duration>,
}
impl Timing {
    fn new(timeouts: StreamTimeouts) -> Result<Self, StreamError> {
        let now = Instant::now();
        let request = timeouts
            .request
            .map(|duration| now.checked_add(duration).ok_or(StreamError::Config))
            .transpose()?;
        Ok(Self {
            request,
            idle: None,
            idle_duration: timeouts.idle,
        })
    }
    fn progress(&mut self) -> Result<(), StreamError> {
        self.idle = self
            .idle_duration
            .map(|duration| {
                Instant::now()
                    .checked_add(duration)
                    .ok_or(StreamError::Config)
            })
            .transpose()?;
        Ok(())
    }
    fn deadline(&self) -> Option<(Instant, StreamTimeout)> {
        match (self.request, self.idle) {
            (Some(request), Some(idle)) if idle < request => Some((idle, StreamTimeout::Idle)),
            (Some(request), _) => Some((request, StreamTimeout::Request)),
            (_, Some(idle)) => Some((idle, StreamTimeout::Idle)),
            _ => None,
        }
    }
    fn expired(&self) -> Option<StreamTimeout> {
        self.deadline()
            .filter(|(deadline, _)| *deadline <= Instant::now())
            .map(|(_, kind)| kind)
    }
    async fn wait(&self) -> StreamTimeout {
        match self.deadline() {
            Some((deadline, kind)) => {
                tokio::time::sleep_until(deadline.into()).await;
                kind
            }
            None => std::future::pending().await,
        }
    }
}
fn expire(terminal: &Terminal, kind: StreamTimeout) -> StreamError {
    *terminal.lock().expect("stream terminal state") = Some(kind);
    StreamError::Timeout(kind)
}

async fn serve(
    bootstrap: Bootstrap,
    mut opening: String,
    factory: impl FnOnce() -> Result<SsrStream, glory_ssr::stream::Error>,
    started: oneshot::Sender<Result<String, StreamError>>,
    mut requests: mpsc::Receiver<Reply>,
    mut timing: Timing,
    terminal: Terminal,
) {
    if started.is_closed() {
        return;
    }
    if let Some(kind) = timing.expired() {
        let _ = started.send(Err(expire(&terminal, kind)));
        return;
    }
    let created = factory();
    if let Some(kind) = timing.expired() {
        let _ = started.send(Err(expire(&terminal, kind)));
        return;
    }
    let mut stream = match created {
        Ok(stream) => stream,
        Err(error) => {
            let _ = started.send(Err(StreamError::Render(error)));
            return;
        }
    };
    // next_frame yields the prebuilt shell without polling the local executor.
    let frame = tokio::select! {
        biased;
        kind = timing.wait() => {
            let _ = started.send(Err(expire(&terminal, kind)));
            return;
        }
        frame = stream.next_frame() => frame,
    };
    let shell = match frame {
        Some(Ok(frame)) => frame.to_html(&bootstrap).map_err(StreamError::Render),
        Some(Err(error)) => Err(StreamError::Render(error)),
        None => Err(StreamError::WorkerStopped),
    };
    match shell {
        Ok(shell) => opening.push_str(&shell),
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    }
    if let Some(kind) = timing.expired() {
        let _ = started.send(Err(expire(&terminal, kind)));
        return;
    }
    if let Err(error) = timing.progress() {
        let _ = started.send(Err(error));
        return;
    }
    if started.send(Ok(opening)).is_err() {
        return;
    }
    loop {
        let Some(mut reply) = (tokio::select! {
            biased;
            kind = timing.wait() => { expire(&terminal, kind); break; }
            reply = requests.recv() => reply,
        }) else {
            break;
        };
        let result = tokio::select! {
            biased;
            kind = timing.wait() => Err(expire(&terminal, kind)),
            _ = reply.closed() => break,
            frame = stream.next_frame() => Ok(frame),
        };
        let result = match result {
            Ok(Some(Ok(frame))) => frame
                .to_html(&bootstrap)
                .map(|mut html| {
                    let end = frame.kind() == FrameKind::End;
                    if end {
                        html.push_str("</body></html>");
                    }
                    Chunk { html, end }
                })
                .map_err(StreamError::Render),
            Ok(Some(Err(error))) => Err(StreamError::Render(error)),
            Ok(None) => Err(StreamError::WorkerStopped),
            Err(error) => Err(error),
        };
        let result = if let Some(kind) = timing.expired() {
            Err(expire(&terminal, kind))
        } else {
            result
        };
        let result = result.and_then(|chunk| {
            timing.progress()?;
            Ok(chunk)
        });
        let terminal = match &result {
            Ok(chunk) => chunk.end,
            Err(_) => true,
        };
        if reply.send(result).is_err() || terminal {
            break;
        }
    }
    // SsrStream::drop cancels its App and all resource futures here, locally.
}

/// Pull-driven HTML chunk stream backed by an admitted `!Send` worker.
///
/// Requests at most one frame per poll cycle; dropping cancels pending worker
/// work and releases the admission permit after local UI teardown.
pub struct StreamBody {
    first: Option<String>,
    demand: Option<mpsc::Sender<Reply>>,
    pending: Option<oneshot::Receiver<Result<Chunk, StreamError>>>,
    done: bool,
    terminal: Terminal,
}
impl std::fmt::Debug for StreamBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamBody")
            .field("done", &self.done)
            .finish()
    }
}
impl StreamBody {
    /// Returns `true` once the terminal `End` frame (or a terminal error) has completed.
    pub fn is_done(&self) -> bool {
        self.done
    }

    fn stopped(&self) -> StreamError {
        self.terminal
            .lock()
            .expect("stream terminal state")
            .map_or(StreamError::WorkerStopped, StreamError::Timeout)
    }
    fn finish(&mut self) {
        self.done = true;
        self.first = None;
        self.pending = None;
        self.demand = None;
    }
}
impl Stream for StreamBody {
    type Item = Result<String, StreamError>;
    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let timeout = *this.terminal.lock().expect("stream terminal state");
        if let Some(kind) = timeout {
            this.finish();
            return Poll::Ready(Some(Err(StreamError::Timeout(kind))));
        }
        if let Some(first) = this.first.take() {
            return Poll::Ready(Some(Ok(first)));
        }
        if this.pending.is_none() {
            let (reply, receive) = oneshot::channel();
            if this
                .demand
                .as_ref()
                .expect("active body")
                .try_send(reply)
                .is_err()
            {
                this.finish();
                return Poll::Ready(Some(Err(this.stopped())));
            }
            this.pending = Some(receive);
        }
        let result = ready!(Pin::new(this.pending.as_mut().expect("pending reply")).poll(context));
        this.pending = None;
        match result {
            Ok(Ok(chunk)) => {
                if chunk.end {
                    this.finish();
                }
                Poll::Ready(Some(Ok(chunk.html)))
            }
            Ok(Err(error)) => {
                this.finish();
                Poll::Ready(Some(Err(error)))
            }
            Err(_) => {
                this.finish();
                Poll::Ready(Some(Err(this.stopped())))
            }
        }
    }
}

#[cfg(test)]
mod deadline_tests {
    use super::*;

    #[test]
    fn streams_are_bounded_unless_the_caller_opts_out() {
        let renderer = StreamRenderer::new(1).unwrap();
        assert_eq!(renderer.timeouts.request, Some(Duration::from_secs(60)));
        assert_eq!(renderer.timeouts.idle, Some(Duration::from_secs(15)));
        let unlimited = StreamRenderer::with_timeouts(1, StreamTimeouts::UNLIMITED).unwrap();
        assert_eq!(
            unlimited.timeouts,
            StreamTimeouts {
                request: None,
                idle: None
            }
        );
    }
}
