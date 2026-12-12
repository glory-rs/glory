//! Explicit iOS clipboard driver over an application-owned protocol-v1 UIKit host.
//! The Swift/UIKit host serializes `UIPasteboard.general` work on the main actor
//! and retains physical operation admission until UIKit settles.
use super::*;
use crate::mobile::Client;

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
    /// A write or error consumes the reply. A read stays available until
    /// `take` or `cancel`. Neither cancellation nor polling releases OS admission.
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
    bridge: Box<dyn IosClipboardHost>,
}

/// Clone one driver/service to share monotonic non-wrapping request IDs.
/// A host may be claimed once and closes when the last clone drops.
#[derive(Clone)]
pub struct IosClipboard(Arc<Client<Inner>>);

impl IosClipboard {
    pub fn new(host: impl IosClipboardHost) -> Result<Self, ClipboardError> {
        if host.protocol_version() != 1 {
            return Err(ClipboardError::Failed);
        }
        if !host.claim() {
            return Err(ClipboardError::Busy);
        }
        Ok(Self(Client::new(Inner {
            bridge: Box::new(host),
        })))
    }

    /// Low 16 bits: current result records (0/1). Bit 16: physical admission.
    pub fn stats(&self) -> Result<u64, ClipboardError> {
        u64::try_from(self.0.host.bridge.stats()).map_err(|_| ClipboardError::Failed)
    }
}
impl mobile::Host for Inner {
    fn begin(&self, id: i64, data: Option<&[u8]>, limit: i64) -> Result<i64, ClipboardError> {
        Ok(self.bridge.begin(id, data, limit))
    }
    fn poll(&self, id: i64) -> Result<i64, ClipboardError> {
        Ok(self.bridge.poll(id))
    }
    fn take(&self, id: i64, _limit: usize) -> Result<Vec<u8>, ClipboardError> {
        self.bridge.take(id).ok_or(ClipboardError::Unavailable)
    }
    fn cancel(&self, id: i64) {
        self.bridge.cancel(id)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.bridge.close();
    }
}

impl ClipboardDriver for IosClipboard {
    fn write(&self, text: String) -> Reply<()> {
        mobile::write(&self.0, text)
    }
    fn read(&self, limit: usize) -> Reply<String> {
        mobile::read(&self.0, limit)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::test_support::wait_for_reply;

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
            if s.busy || s.record.is_some() {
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
            let mut s = self.0.lock().unwrap();
            let status = match &s.record {
                Some((rid, status, _)) if *rid == id => *status,
                _ => return -1,
            };
            if !matches!(status, 0 | 2) {
                s.record = None;
            }
            status
        }
        fn take(&self, id: i64) -> Option<Vec<u8>> {
            let mut s = self.0.lock().unwrap();
            if s.record.as_ref().is_some_and(|(rid, ..)| *rid == id) {
                s.record.take().and_then(|(_, _, bytes)| bytes)
            } else {
                None
            }
        }
        fn cancel(&self, id: i64) {
            let mut s = self.0.lock().unwrap();
            s.cancels += 1;
            if s.record.as_ref().is_some_and(|(rid, ..)| *rid == id) {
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
        assert_eq!(wait_for_reply(read.as_mut()).unwrap(), "a\nb");

        // Dropping the last clone closes the host.
        let cloned = driver.clone();
        drop(driver);
        assert!(!state.lock().unwrap().closed);
        drop(cloned);
        assert!(state.lock().unwrap().closed);
    }

    #[test]
    fn terminal_clipboard_receipts_do_not_hold_or_cancel_the_next_reply() {
        let (host, state) = MockHost::new();
        let driver = IosClipboard::new(host).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut write = driver.write("text".into());
        assert!(write.as_mut().poll(&mut cx).is_pending());
        {
            let mut s = state.lock().unwrap();
            assert_eq!(s.stored.as_deref(), Some(b"text".as_slice()));
            s.record = Some((1, 1, None));
            s.busy = false;
        }
        wait_for_reply(write.as_mut()).unwrap();
        assert_eq!(driver.stats().unwrap(), 0);

        let mut read = driver.clone().read(4);
        assert!(read.as_mut().poll(&mut cx).is_pending());
        drop(write);
        assert_eq!(driver.stats().unwrap(), 0x10001);
        {
            let mut s = state.lock().unwrap();
            assert_eq!(s.record.as_ref().unwrap().0, 2);
            let data = s.stored.take();
            s.record = Some((2, 2, data));
            s.busy = false;
        }
        assert_eq!(wait_for_reply(read.as_mut()).unwrap(), "text");
        drop(read);
        assert_eq!(driver.stats().unwrap(), 0);
        assert_eq!(state.lock().unwrap().cancels, 0);
    }

    #[test]
    fn malformed_clipboard_reads_consume_payload_once_and_fail_closed() {
        let (host, state) = MockHost::new();
        let driver = IosClipboard::new(host).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        for (data, error) in [
            (vec![0xff], ClipboardError::Failed),
            (vec![b'x'; 5], ClipboardError::TooLong),
        ] {
            let mut read = driver.read(4);
            assert!(read.as_mut().poll(&mut cx).is_pending());
            {
                let mut s = state.lock().unwrap();
                let id = s.record.as_ref().unwrap().0;
                s.record = Some((id, 2, Some(data)));
                s.busy = false;
            }
            assert_eq!(wait_for_reply(read.as_mut()), Err(error));
            assert_eq!(driver.stats().unwrap(), 0);
        }
        assert_eq!(state.lock().unwrap().cancels, 0);
    }
}
