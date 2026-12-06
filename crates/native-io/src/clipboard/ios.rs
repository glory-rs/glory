//! Explicit iOS clipboard driver over an application-owned protocol-v1 UIKit host.
//! The Swift/UIKit host serializes `UIPasteboard.general` work on the main actor
//! and retains physical operation admission until UIKit settles.
use super::*;
use futures_timer::Delay;
use std::{
    sync::atomic::{AtomicI64, Ordering},
    task::{Context, Poll},
};

/// Application-owned protocol-v1 UIKit clipboard host (`UIPasteboard.general`).
/// Implementations must never call back into Rust UI state and must retain
/// physical operation admission even after `cancel(id)` withdraws delivery.
pub trait IosClipboardHost: Send + Sync + 'static {
    fn protocol_version(&self) -> i64;
    fn claim(&self) -> bool;
    /// Begin a write (`data = Some(bytes)`) or read (`data = None`).
    /// Returns `0` on admission or a negative error code:
    /// `-1` Unavailable, `-2` Denied, `-4` Busy, `-5` TooLong, `-6` InvalidLimits.
    fn begin(&self, id: i64, data: Option<&[u8]>, limit: i64) -> i64;
    /// Poll an admitted request: `0` pending, `1` write done, `2` read ready, `< 0` error.
    fn poll(&self, id: i64) -> i64;
    /// Take the UTF-8 payload for a completed read (`poll == 2`).
    fn take(&self, id: i64) -> Option<Vec<u8>>;
    /// Withdraw delivery for `id` without refunding an unsettled UIKit operation.
    fn cancel(&self, id: i64);
    /// Close this client session; idempotent.
    fn close(&self);
    /// Low 16 bits: current result records (`0` or `1`). Bit 16: physical admission.
    fn stats(&self) -> i64;
}

struct Inner {
    host: Box<dyn IosClipboardHost>,
    next: AtomicI64,
}

/// Clone one driver/service to share monotonic non-wrapping request IDs.
/// A host may be claimed once and closes when the last clone drops.
#[derive(Clone)]
pub struct IosClipboard(Arc<Inner>);

impl IosClipboard {
    pub fn new(host: impl IosClipboardHost) -> Result<Self, ClipboardError> {
        if host.protocol_version() != 1 {
            return Err(ClipboardError::Failed);
        }
        if !host.claim() {
            return Err(ClipboardError::Busy);
        }
        Ok(Self(Arc::new(Inner {
            host: Box::new(host),
            next: AtomicI64::new(1),
        })))
    }

    /// Low 16 bits: current result records (0/1). Bit 16: physical admission.
    pub fn stats(&self) -> Result<u64, ClipboardError> {
        u64::try_from(self.0.host.stats()).map_err(|_| ClipboardError::Failed)
    }

    fn job(&self, command: Command) -> Job {
        let limit = match command {
            Command::Write(_) => glory_render::MAX_CLIPBOARD_BYTES,
            Command::Read(limit) => limit,
        };
        Job {
            inner: self.0.clone(),
            command: Some(command),
            id: None,
            limit,
            timer: None,
            done: false,
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.host.close();
    }
}

enum Command {
    Write(String),
    Read(usize),
}

struct Job {
    inner: Arc<Inner>,
    command: Option<Command>,
    id: Option<i64>,
    limit: usize,
    timer: Option<Delay>,
    done: bool,
}

fn code(value: i64) -> Result<(), ClipboardError> {
    match value {
        0..=2 => Ok(()),
        -1 => Err(ClipboardError::Unavailable),
        -2 => Err(ClipboardError::Denied),
        -4 => Err(ClipboardError::Busy),
        -5 => Err(ClipboardError::TooLong),
        -6 => Err(ClipboardError::InvalidLimits),
        _ => Err(ClipboardError::Failed),
    }
}

impl Future for Job {
    type Output = Result<Option<String>, ClipboardError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.done {
            return Poll::Ready(Err(ClipboardError::Failed));
        }
        if let Some(timer) = &mut self.timer {
            if Pin::new(timer).poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.timer = None;
        }
        let result = (|| {
            if let Some(command) = self.command.take() {
                let id = self
                    .inner
                    .next
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
                    .map_err(|_| ClipboardError::Failed)?;
                self.id = Some(id);
                let status = match &command {
                    Command::Write(text) => {
                        self.inner
                            .host
                            .begin(id, Some(text.as_bytes()), self.limit as i64)
                    }
                    Command::Read(_) => self.inner.host.begin(id, None, self.limit as i64),
                };
                code(status)?;
            }
            let id = self.id.ok_or(ClipboardError::Failed)?;
            let status = self.inner.host.poll(id);
            code(status)?;
            if status == 0 {
                return Ok(None);
            }
            if status == 1 {
                self.id = None;
                return Ok(Some(Ok(None)));
            }
            let bytes = self
                .inner
                .host
                .take(id)
                .ok_or(ClipboardError::Unavailable)?;
            self.id = None;
            if bytes.len() > self.limit {
                return Ok(Some(Err(ClipboardError::TooLong)));
            }
            let text = String::from_utf8(bytes).map_err(|_| ClipboardError::Failed)?;
            let canonical = glory_render::normalize_text(&text, true);
            if canonical.len() > self.limit {
                return Err(ClipboardError::TooLong);
            }
            Ok(Some(Ok(Some(canonical.into_owned()))))
        })();
        match result {
            Ok(None) => {
                let mut timer = Delay::new(Duration::from_millis(8));
                if Pin::new(&mut timer).poll(cx).is_ready() {
                    cx.waker().wake_by_ref();
                }
                self.timer = Some(timer);
                Poll::Pending
            }
            Ok(Some(result)) => {
                self.done = true;
                Poll::Ready(result)
            }
            Err(error) => {
                self.done = true;
                if let Some(id) = self.id.take() {
                    self.inner.host.cancel(id);
                }
                Poll::Ready(Err(error))
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.inner.host.cancel(id);
        }
    }
}

impl ClipboardDriver for IosClipboard {
    fn write(&self, text: String) -> Reply<()> {
        if text.len() > glory_render::MAX_CLIPBOARD_BYTES {
            return Box::pin(std::future::ready(Err(ClipboardError::TooLong)));
        }
        let job = self.job(Command::Write(text));
        Box::pin(async move {
            match job.await? {
                None => Ok(()),
                Some(_) => Err(ClipboardError::Failed),
            }
        })
    }

    fn read(&self, limit: usize) -> Reply<String> {
        if limit == 0 || limit > glory_render::MAX_CLIPBOARD_BYTES {
            return Box::pin(std::future::ready(Err(ClipboardError::InvalidLimits)));
        }
        let job = self.job(Command::Read(limit));
        Box::pin(async move { job.await?.ok_or(ClipboardError::Failed) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::task::Waker;

    #[derive(Default)]
    struct MockState {
        version: i64,
        claimed: bool,
        closed: bool,
        busy: bool,
        record: Option<(i64, i64, Option<Vec<u8>>)>,
        stored: Option<Vec<u8>>,
        begins: usize,
        cancels: usize,
    }

    struct MockHost(Arc<Mutex<MockState>>);

    impl MockHost {
        fn new() -> (Self, Arc<Mutex<MockState>>) {
            let state = Arc::new(Mutex::new(MockState {
                version: 1,
                ..Default::default()
            }));
            (Self(state.clone()), state)
        }
    }

    impl IosClipboardHost for MockHost {
        fn protocol_version(&self) -> i64 {
            self.0.lock().unwrap().version
        }
        fn claim(&self) -> bool {
            let mut s = self.0.lock().unwrap();
            if s.claimed {
                return false;
            }
            s.claimed = true;
            true
        }
        fn begin(&self, id: i64, data: Option<&[u8]>, _limit: i64) -> i64 {
            let mut s = self.0.lock().unwrap();
            s.begins += 1;
            if s.closed {
                return -1;
            }
            if s.busy {
                return -4;
            }
            s.busy = true;
            if let Some(bytes) = data {
                s.stored = Some(bytes.to_vec());
            }
            s.record = Some((id, 0, None));
            0
        }
        fn poll(&self, id: i64) -> i64 {
            let s = self.0.lock().unwrap();
            match &s.record {
                Some((rid, status, _)) if *rid == id => *status,
                _ => -1,
            }
        }
        fn take(&self, id: i64) -> Option<Vec<u8>> {
            let mut s = self.0.lock().unwrap();
            if s.record.as_ref().is_some_and(|(rid, _, _)| *rid == id) {
                s.record.take().and_then(|(_, _, bytes)| bytes)
            } else {
                None
            }
        }
        fn cancel(&self, id: i64) {
            let mut s = self.0.lock().unwrap();
            s.cancels += 1;
            if s.record.as_ref().is_some_and(|(rid, _, _)| *rid == id) {
                s.record = None;
            }
            // Note: s.busy remains true until UIKit settles!
        }
        fn close(&self) {
            let mut s = self.0.lock().unwrap();
            s.closed = true;
            s.record = None;
        }
        fn stats(&self) -> i64 {
            let s = self.0.lock().unwrap();
            let count = i64::from(s.record.is_some());
            count | if s.busy { 0x10000 } else { 0 }
        }
    }

    #[test]
    fn ios_clipboard_validates_protocol_claim_bounds_normalization_and_cancel() {
        let (host, state) = MockHost::new();
        state.lock().unwrap().version = 2;
        assert_eq!(IosClipboard::new(host).err(), Some(ClipboardError::Failed));

        let (host, state) = MockHost::new();
        let driver = IosClipboard::new(host).unwrap();
        assert_eq!(
            IosClipboard::new(MockHost(state.clone())).err(),
            Some(ClipboardError::Busy)
        );

        let mut cx = Context::from_waker(Waker::noop());

        // Bounds rejected before host admission.
        assert!(matches!(
            driver
                .write("x".repeat(glory_render::MAX_CLIPBOARD_BYTES + 1))
                .as_mut()
                .poll(&mut cx),
            Poll::Ready(Err(ClipboardError::TooLong))
        ));
        assert!(matches!(
            driver.read(0).as_mut().poll(&mut cx),
            Poll::Ready(Err(ClipboardError::InvalidLimits))
        ));
        assert_eq!(state.lock().unwrap().begins, 0);

        // Lazy start + cancellation preserves native busy permit.
        let mut first = driver.read(32);
        assert_eq!(state.lock().unwrap().begins, 0);
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert_eq!(state.lock().unwrap().begins, 1);
        assert_eq!(driver.stats().unwrap(), 0x10001);
        drop(first);
        assert_eq!(state.lock().unwrap().cancels, 1);
        assert_eq!(driver.stats().unwrap(), 0x10000);

        // Second request sees Busy until UIKit settles.
        let mut second = driver.write("hello".into());
        assert!(matches!(
            second.as_mut().poll(&mut cx),
            Poll::Ready(Err(ClipboardError::Busy))
        ));

        // Settle UIKit operation, then verify read normalization (CRLF -> LF).
        state.lock().unwrap().busy = false;
        let mut read = driver.read(32);
        assert!(read.as_mut().poll(&mut cx).is_pending());
        {
            let mut s = state.lock().unwrap();
            let id = s.record.as_ref().unwrap().0;
            s.record = Some((id, 2, Some(b"a\r\nb".to_vec())));
            s.busy = false;
        }
        // Sleep slightly past 8ms poll delay or poll until ready.
        std::thread::sleep(Duration::from_millis(12));
        match read.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(text)) => assert_eq!(text, "a\nb"),
            other => panic!("expected normalized read, got {other:?}"),
        }

        // Dropping the last clone closes the host.
        let cloned = driver.clone();
        drop(driver);
        assert!(!state.lock().unwrap().closed);
        drop(cloned);
        assert!(state.lock().unwrap().closed);
    }
}
