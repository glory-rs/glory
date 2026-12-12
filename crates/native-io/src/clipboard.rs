//! Explicit native text clipboard I/O, separate from semantic request ownership.
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::AndroidClipboard;
#[cfg(any(target_os = "ios", test))]
mod ios;
#[cfg(any(target_os = "android", target_os = "ios", test))]
mod mobile;
#[cfg(target_os = "ios")]
pub use ios::{IosClipboard, IosClipboardHost};

pub type Reply<T> = Pin<Box<dyn Future<Output = Result<T, ClipboardError>> + Send + 'static>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardError {
    Unavailable,
    Denied,
    Failed,
    Busy,
    TooLong,
    InvalidLimits,
}
impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ClipboardError {}

/// Constructors must return promptly and never call UI/business code. Native
/// completions wake their future; the document alone delivers semantic events.
/// Dropping a future withdraws its receipt, not an OS operation already started.
/// Drivers must retain native admission until that operation actually settles.
pub trait ClipboardDriver: Send + Sync + 'static {
    fn write(&self, text: String) -> Reply<()>;
    fn read(&self, max_bytes: usize) -> Reply<String> {
        let _ = max_bytes;
        Box::pin(std::future::ready(Err(ClipboardError::Unavailable)))
    }
}

#[derive(Clone)]
pub struct Clipboard {
    driver: Arc<dyn ClipboardDriver>,
    timeout: Duration,
}
impl Clipboard {
    pub fn driver(&self) -> &Arc<dyn ClipboardDriver> {
        &self.driver
    }
    pub fn timeout(&self) -> Duration {
        self.timeout
    }
    pub fn new(driver: Arc<dyn ClipboardDriver>) -> Self {
        Self {
            driver,
            timeout: Duration::from_secs(30),
        }
    }
    pub fn with_timeout(
        driver: Arc<dyn ClipboardDriver>,
        timeout: Duration,
    ) -> Result<Self, ClipboardError> {
        if timeout.is_zero() || timeout > Duration::from_secs(120) {
            return Err(ClipboardError::InvalidLimits);
        }
        Ok(Self { driver, timeout })
    }
    /// One worker and native operation permit. OS clipboard creation is lazy
    /// and stays on that worker; failures are results, never initialization panics.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn desktop() -> Result<Self, ClipboardError> {
        Ok(Self::new(Arc::new(desktop::Desktop::new()?)))
    }
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
mod desktop {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, SyncSender};
    use std::task::{Context, Poll, Waker};

    use glory_render::MAX_CLIPBOARD_BYTES;

    use super::*;

    enum Payload {
        Written,
        Text(String),
    }
    enum Command {
        Write(String),
        Read(usize),
    }
    enum Delivery {
        Pending(Option<Waker>),
        Ready(Result<Payload, ClipboardError>),
        Abandoned,
    }
    struct Mailbox(Mutex<Delivery>);
    impl Mailbox {
        fn finish(&self, result: Result<Payload, ClipboardError>) {
            let previous = {
                let mut slot = self.0.lock().expect("clipboard reply");
                if matches!(*slot, Delivery::Abandoned) {
                    return;
                }
                std::mem::replace(&mut *slot, Delivery::Ready(result))
            };
            if let Delivery::Pending(Some(waker)) = previous {
                waker.wake();
            }
        }
    }
    struct Shared {
        busy: AtomicBool,
        closed: AtomicBool,
    }
    struct Job {
        command: Command,
        reply: Arc<Mailbox>,
    }
    pub(super) struct Desktop {
        sender: SyncSender<Option<Job>>,
        shared: Arc<Shared>,
    }
    impl Desktop {
        pub fn new() -> Result<Self, ClipboardError> {
            let (sender, receiver) = mpsc::sync_channel::<Option<Job>>(1);
            let shared = Arc::new(Shared {
                busy: AtomicBool::new(false),
                closed: AtomicBool::new(false),
            });
            let worker = shared.clone();
            std::thread::Builder::new()
                .name("glory-clipboard".into())
                .spawn(move || {
                    let mut clipboard = None;
                    while let Ok(Some(job)) = receiver.recv() {
                        let result = if worker.closed.load(Ordering::Acquire) {
                            Err(ClipboardError::Unavailable)
                        } else {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                if clipboard.is_none() {
                                    clipboard = Some(
                                        arboard::Clipboard::new()
                                            .map_err(|_| ClipboardError::Unavailable)?,
                                    );
                                }
                                let native = clipboard.as_mut().expect("initialized clipboard");
                                match job.command {
                                    Command::Write(text) => native
                                        .set_text(text)
                                        .map(|()| Payload::Written)
                                        .map_err(|_| ClipboardError::Failed),
                                    Command::Read(limit) => {
                                        // Arboard/OS allocation precedes this returned String.
                                        // Bound before normalization or handing a body to the UI.
                                        let text = native
                                            .get_text()
                                            .map_err(|_| ClipboardError::Unavailable)?;
                                        if text.len() > limit {
                                            return Err(ClipboardError::TooLong);
                                        }
                                        let canonical = glory_render::normalize_text(&text, true);
                                        if canonical.len() > limit {
                                            return Err(ClipboardError::TooLong);
                                        }
                                        Ok(Payload::Text(canonical.into_owned()))
                                    }
                                }
                            }))
                            .unwrap_or_else(|_| {
                                clipboard = None;
                                Err(ClipboardError::Failed)
                            })
                        };
                        worker.busy.store(false, Ordering::Release);
                        job.reply.finish(result);
                        if worker.closed.load(Ordering::Acquire) {
                            break;
                        }
                    }
                })
                .map_err(|_| ClipboardError::Unavailable)?;
            Ok(Self { sender, shared })
        }
        fn request(&self, command: Command) -> Ticket {
            Ticket {
                command: Some(command),
                sender: self.sender.clone(),
                shared: self.shared.clone(),
                reply: Arc::new(Mailbox(Mutex::new(Delivery::Pending(None)))),
                done: false,
            }
        }
    }
    impl Drop for Desktop {
        fn drop(&mut self) {
            self.shared.closed.store(true, Ordering::Release);
            // Wake an idle worker; a running OS call remains non-abortable.
            let _ = self.sender.try_send(None);
        }
    }
    struct Ticket {
        command: Option<Command>,
        sender: SyncSender<Option<Job>>,
        shared: Arc<Shared>,
        reply: Arc<Mailbox>,
        done: bool,
    }
    impl Future for Ticket {
        type Output = Result<Payload, ClipboardError>;
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if self.done {
                return Poll::Ready(Err(ClipboardError::Failed));
            }
            if self.command.is_some() {
                let failure = if self.shared.closed.load(Ordering::Acquire) {
                    Some(ClipboardError::Unavailable)
                } else if self.shared.busy.swap(true, Ordering::AcqRel) {
                    Some(ClipboardError::Busy)
                } else {
                    None
                };
                if let Some(error) = failure {
                    self.done = true;
                    self.command = None;
                    return Poll::Ready(Err(error));
                }
                let job = Job {
                    command: self.command.take().unwrap(),
                    reply: self.reply.clone(),
                };
                if self.sender.try_send(Some(job)).is_err() {
                    self.shared.busy.store(false, Ordering::Release);
                    self.done = true;
                    return Poll::Ready(Err(ClipboardError::Unavailable));
                }
            }
            let next_waker = cx.waker().clone();
            let (result, previous) = {
                let mut slot = self.reply.0.lock().expect("clipboard reply");
                match &mut *slot {
                    Delivery::Pending(waker) => (None, waker.replace(next_waker)),
                    Delivery::Ready(_) => (
                        Some(std::mem::replace(&mut *slot, Delivery::Abandoned)),
                        None,
                    ),
                    Delivery::Abandoned => (Some(Delivery::Abandoned), None),
                }
            };
            drop(previous);
            match result {
                Some(Delivery::Ready(value)) => {
                    self.done = true;
                    Poll::Ready(value)
                }
                Some(_) => {
                    self.done = true;
                    Poll::Ready(Err(ClipboardError::Unavailable))
                }
                None => Poll::Pending,
            }
        }
    }
    impl Drop for Ticket {
        fn drop(&mut self) {
            let previous = std::mem::replace(
                &mut *self.reply.0.lock().expect("clipboard reply"),
                Delivery::Abandoned,
            );
            drop(previous);
            // The worker, rather than this future, owns the physical permit.
        }
    }
    impl ClipboardDriver for Desktop {
        fn write(&self, text: String) -> Reply<()> {
            if text.len() > MAX_CLIPBOARD_BYTES {
                return Box::pin(std::future::ready(Err(ClipboardError::TooLong)));
            }
            let ticket = self.request(Command::Write(text));
            Box::pin(async move {
                match ticket.await? {
                    Payload::Written => Ok(()),
                    _ => Err(ClipboardError::Failed),
                }
            })
        }
        fn read(&self, limit: usize) -> Reply<String> {
            if limit == 0 || limit > MAX_CLIPBOARD_BYTES {
                return Box::pin(std::future::ready(Err(ClipboardError::InvalidLimits)));
            }
            let ticket = self.request(Command::Read(limit));
            Box::pin(async move {
                match ticket.await? {
                    Payload::Text(text) => Ok(text),
                    _ => Err(ClipboardError::Failed),
                }
            })
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        fn fixture() -> (Desktop, mpsc::Receiver<Option<Job>>) {
            let (sender, receiver) = mpsc::sync_channel(1);
            (
                Desktop {
                    sender,
                    shared: Arc::new(Shared {
                        busy: AtomicBool::new(false),
                        closed: AtomicBool::new(false),
                    }),
                },
                receiver,
            )
        }
        #[test]
        fn desktop_tickets_are_lazy_cancel_receipts_and_keep_the_native_permit() {
            let (driver, receiver) = fixture();
            let mut first = driver.read(32);
            assert!(receiver.try_recv().is_err());
            let mut cx = Context::from_waker(Waker::noop());
            assert!(first.as_mut().poll(&mut cx).is_pending());
            let job = receiver.try_recv().unwrap().unwrap();
            drop(first);
            assert!(driver.shared.busy.load(Ordering::Acquire));
            assert!(matches!(*job.reply.0.lock().unwrap(), Delivery::Abandoned));
            for _ in 0..100 {
                let mut next = driver.write("bounded".into());
                assert!(matches!(
                    next.as_mut().poll(&mut cx),
                    Poll::Ready(Err(ClipboardError::Busy))
                ));
            }
            assert!(receiver.try_recv().is_err());
            // The actual worker owns this release, even after the receipt drops.
            driver.shared.busy.store(false, Ordering::Release);
            job.reply.finish(Ok(Payload::Text("discarded".into())));
            assert!(matches!(*job.reply.0.lock().unwrap(), Delivery::Abandoned));
            let mut next = driver.write("new".into());
            assert!(next.as_mut().poll(&mut cx).is_pending());
            let job = receiver.try_recv().unwrap().unwrap();
            driver.shared.busy.store(false, Ordering::Release);
            job.reply.finish(Ok(Payload::Written));
            assert!(matches!(next.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        }
        #[test]
        fn desktop_bounds_and_close_fail_without_admitting_an_os_job() {
            let (driver, receiver) = fixture();
            let mut cx = Context::from_waker(Waker::noop());
            for limit in [0, MAX_CLIPBOARD_BYTES + 1] {
                assert!(matches!(
                    driver.read(limit).as_mut().poll(&mut cx),
                    Poll::Ready(Err(ClipboardError::InvalidLimits))
                ));
            }
            assert!(matches!(
                driver
                    .write("x".repeat(MAX_CLIPBOARD_BYTES + 1))
                    .as_mut()
                    .poll(&mut cx),
                Poll::Ready(Err(ClipboardError::TooLong))
            ));
            assert!(receiver.try_recv().is_err());
            let mut future = driver.read(8);
            drop(driver);
            assert!(receiver.try_recv().unwrap().is_none());
            assert!(matches!(
                future.as_mut().poll(&mut cx),
                Poll::Ready(Err(ClipboardError::Unavailable))
            ));
        }
    }
}
