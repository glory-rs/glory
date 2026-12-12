//! Explicit iOS file picker/reader driver over an application-owned protocol-v1
//! UIKit host (`UIDocumentPickerViewController` + security-scoped URL handles).
pub use mobile::Stats as IosFileStats;

use super::*;
use crate::mobile::Client;

/// Application-owned protocol-v1 iOS file host (`UIDocumentPickerViewController`
/// and `FileHandle` over security-scoped regular files).
///
/// Implementations must retain original open handles rather than reopening
/// display names, never persist security-scoped bookmarks implicitly, and keep
/// foreign UIKit/file work outside Rust UI locks.
pub trait IosFileHost: Send + Sync + 'static {
    fn protocol_version(&self) -> i64;
    fn claim(&self) -> bool;
    /// Begin a picker session with the encoded v1 `FileConfig` packet.
    /// Returns `0` on admission or a negative protocol-v1 `FileRejection` code.
    fn begin_pick(&self, id: i64, config_packet: &[u8]) -> i64;
    /// `0` pending, `1` cancelled by user, `2` selection ready, `< 0` error.
    fn poll_pick(&self, id: i64) -> i64;
    /// Return the encoded v1 selection metadata packet (without transferring ownership yet).
    fn metadata(&self, id: i64) -> Option<Vec<u8>>;
    /// Atomically adopt the file handles from pick `id` into live `FileReader`s.
    fn adopt(&self, id: i64) -> bool;
    /// Cancel pick `id` and release unadopted handles without refunding active OS work.
    fn cancel_pick(&self, id: i64);
    /// Begin an exact bounded read on an adopted file handle.
    fn begin_read(&self, id: i64, file: i64, offset: i64, length: i64) -> i64;
    /// `0` pending, `2` chunk ready, `< 0` error.
    fn poll_read(&self, id: i64) -> i64;
    /// Consume the exact-length byte chunk for completed read `id`.
    fn take_read(&self, id: i64) -> Option<Vec<u8>>;
    /// Withdraw delivery for read `id` without refunding an in-flight OS read.
    fn cancel_read(&self, id: i64);
    /// Release an adopted file handle once its `FileReader` drops.
    fn release(&self, file: i64);
    /// Close this client session; idempotent.
    fn close(&self);
    /// Return the 8 bounded ledger counters matching `IosFileStats`.
    fn stats(&self) -> Option<[i64; 8]>;
}

struct Inner {
    bridge: Box<dyn IosFileHost>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.bridge.close();
    }
}

/// Clone one driver/service to share monotonic non-wrapping request IDs.
/// A host may be claimed once and closes when the last clone drops.
#[derive(Clone)]
pub struct IosFiles(Arc<Client<Inner>>);

impl IosFiles {
    pub fn new(host: impl IosFileHost) -> Result<Self, FileRejection> {
        if host.protocol_version() != 1 {
            return Err(FileRejection::Failed);
        }
        if !host.claim() {
            return Err(FileRejection::Busy);
        }
        Ok(Self(Client::new(Inner {
            bridge: Box::new(host),
        })))
    }

    pub fn stats(&self) -> Result<IosFileStats, FileRejection> {
        let values = self.0.host.bridge.stats().ok_or(FileRejection::Failed)?;
        IosFileStats::decode(values)
    }
}

impl mobile::Host for Inner {
    fn begin_pick(&self, id: i64, packet: &[u8]) -> Result<i64, FileRejection> {
        Ok(self.bridge.begin_pick(id, packet))
    }
    fn poll_pick(&self, id: i64) -> Result<i64, FileRejection> {
        Ok(self.bridge.poll_pick(id))
    }
    fn metadata(&self, id: i64) -> Result<Vec<u8>, FileRejection> {
        self.bridge.metadata(id).ok_or(FileRejection::Metadata)
    }
    fn adopt(&self, id: i64) -> Result<bool, FileRejection> {
        Ok(self.bridge.adopt(id))
    }
    fn cancel_pick(&self, id: i64) {
        self.bridge.cancel_pick(id);
    }
    fn begin_read(
        &self,
        id: i64,
        file: i64,
        offset: i64,
        length: i64,
    ) -> Result<i64, FileRejection> {
        Ok(self.bridge.begin_read(id, file, offset, length))
    }
    fn poll_read(&self, id: i64) -> Result<i64, FileRejection> {
        Ok(self.bridge.poll_read(id))
    }
    fn take_read(&self, id: i64, _length: usize) -> Result<Vec<u8>, FileRejection> {
        self.bridge.take_read(id).ok_or(FileRejection::Bytes)
    }
    fn cancel_read(&self, id: i64) {
        self.bridge.cancel_read(id);
    }
    fn release(&self, file: i64) {
        self.bridge.release(file);
    }
}

impl FilePicker for IosFiles {
    fn pick(&self, config: FileConfig) -> Reply<Option<Vec<SelectedFile>>> {
        mobile::pick(&self.0, config)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::test_support::wait_for_reply;

    #[derive(Default)]
    struct MockState {
        version: i64,
        claimed: bool,
        closed: bool,
        pick_status: BTreeMap<i64, i64>,
        pick_metadata: BTreeMap<i64, Vec<u8>>,
        adopted: Vec<i64>,
        cancelled_picks: Vec<i64>,
        released_files: Vec<i64>,
        read_status: BTreeMap<i64, i64>,
        read_data: BTreeMap<i64, Vec<u8>>,
        cancelled_reads: Vec<i64>,
        stats: [i64; 8],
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

    impl IosFileHost for MockHost {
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
        fn begin_pick(&self, id: i64, _config_packet: &[u8]) -> i64 {
            let mut s = self.0.lock().unwrap();
            if s.closed {
                return -6;
            }
            s.pick_status.insert(id, 0);
            0
        }
        fn poll_pick(&self, id: i64) -> i64 {
            *self.0.lock().unwrap().pick_status.get(&id).unwrap_or(&-6)
        }
        fn metadata(&self, id: i64) -> Option<Vec<u8>> {
            self.0.lock().unwrap().pick_metadata.get(&id).cloned()
        }
        fn adopt(&self, id: i64) -> bool {
            let mut s = self.0.lock().unwrap();
            s.pick_status.remove(&id);
            s.pick_metadata.remove(&id);
            s.adopted.push(id);
            true
        }
        fn cancel_pick(&self, id: i64) {
            let mut s = self.0.lock().unwrap();
            s.pick_metadata.remove(&id);
            s.cancelled_picks.push(id);
            s.pick_status.remove(&id);
        }
        fn begin_read(&self, id: i64, _file: i64, _offset: i64, _length: i64) -> i64 {
            let mut s = self.0.lock().unwrap();
            if s.closed {
                return -6;
            }
            s.read_status.insert(id, 0);
            0
        }
        fn poll_read(&self, id: i64) -> i64 {
            *self.0.lock().unwrap().read_status.get(&id).unwrap_or(&-6)
        }
        fn take_read(&self, id: i64) -> Option<Vec<u8>> {
            let mut s = self.0.lock().unwrap();
            s.read_status.remove(&id);
            s.read_data.remove(&id)
        }
        fn cancel_read(&self, id: i64) {
            let mut s = self.0.lock().unwrap();
            s.cancelled_reads.push(id);
            s.read_status.remove(&id);
        }
        fn release(&self, file: i64) {
            self.0.lock().unwrap().released_files.push(file);
        }
        fn close(&self) {
            self.0.lock().unwrap().closed = true;
        }
        fn stats(&self) -> Option<[i64; 8]> {
            Some(self.0.lock().unwrap().stats)
        }
    }

    fn meta_packet(id: i64, size: u64, name: &str, mime: &str) -> Vec<u8> {
        let mut bytes = 1u32.to_be_bytes().to_vec();
        bytes.extend(id.to_be_bytes());
        bytes.extend(size.to_be_bytes());
        bytes.extend((name.len() as u16).to_be_bytes());
        bytes.extend((mime.len() as u16).to_be_bytes());
        bytes.extend(name.as_bytes());
        bytes.extend(mime.as_bytes());
        bytes
    }

    #[test]
    fn ios_files_pick_adopt_read_release_and_reject_oversized_stats() {
        let (host, state) = MockHost::new();
        let driver = IosFiles::new(host).unwrap();
        assert_eq!(
            IosFiles::new(MockHost(state.clone())).err(),
            Some(FileRejection::Busy)
        );

        // Bounds check on stats.
        state.lock().unwrap().stats = [1, 4, 160, 170, 32, 4, 160 * 1024, 1 << 30];
        assert_eq!(driver.stats().unwrap().handles, 160);
        state.lock().unwrap().stats[0] = 2;
        assert_eq!(driver.stats().err(), Some(FileRejection::Failed));

        let mut cx = Context::from_waker(Waker::noop());
        let mut pick = driver.pick(FileConfig::default());
        assert!(pick.as_mut().poll(&mut cx).is_pending());

        // Complete pick with valid metadata packet.
        {
            let mut s = state.lock().unwrap();
            s.pick_status.insert(1, 2);
            s.pick_metadata
                .insert(1, meta_packet(42, 5, "hello.txt", "text/plain"));
        }
        let files = wait_for_reply(pick.as_mut())
            .expect("pick should succeed")
            .expect("expected adopted files");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "hello.txt");
        assert_eq!(state.lock().unwrap().adopted, vec![1]);

        // Oversized chunk rejected before host admission.
        assert!(matches!(
            files[0]
                .reader
                .read(0, glory_render::MAX_FILE_CHUNK_BYTES + 1)
                .as_mut()
                .poll(&mut cx),
            Poll::Ready(Err(FileRejection::Bytes))
        ));

        // Exact bounded read.
        let mut read = files[0].reader.read(0, 5);
        assert!(read.as_mut().poll(&mut cx).is_pending());
        {
            let mut s = state.lock().unwrap();
            s.read_status.insert(2, 2);
            s.read_data.insert(2, b"hello".to_vec());
        }
        assert_eq!(wait_for_reply(read.as_mut()).unwrap(), b"hello");

        // Dropping a pending read withdraws delivery exactly once. A completed
        // short read has already consumed the reply and must not cancel it.
        let mut cancelled = files[0].reader.read(0, 1);
        assert!(cancelled.as_mut().poll(&mut cx).is_pending());
        drop(cancelled);
        let mut short = files[0].reader.read(0, 2);
        assert!(short.as_mut().poll(&mut cx).is_pending());
        {
            let mut s = state.lock().unwrap();
            s.read_status.insert(4, 2);
            s.read_data.insert(4, vec![0]);
        }
        assert_eq!(wait_for_reply(short.as_mut()), Err(FileRejection::Bytes));
        drop(short);
        {
            let s = state.lock().unwrap();
            assert!(s.read_status.is_empty());
            assert_eq!(s.cancelled_reads, vec![3]);
            assert!(s.cancelled_picks.is_empty());
        }
        // Dropping the SelectedFile releases handle 42; dropping all futures + driver closes host.
        drop((pick, read, files, driver));
        assert_eq!(state.lock().unwrap().released_files, vec![42]);
        assert!(state.lock().unwrap().closed);
    }

    #[test]
    fn pick_cancellation_and_failures_release_once_before_the_future_is_dropped() {
        let (host, state) = MockHost::new();
        let driver = IosFiles::new(host).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        drop(driver.pick(FileConfig::default()));
        assert!(state.lock().unwrap().pick_status.is_empty());

        let mut pending = driver.pick(FileConfig::default());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        drop(pending);
        for (id, code, expected) in [
            (2, 1, None),
            (3, 2, Some(FileRejection::Metadata)),
            (4, -5, Some(FileRejection::Busy)),
            (5, 7, Some(FileRejection::Failed)),
        ] {
            let mut pick = driver.clone().pick(FileConfig::default());
            assert!(pick.as_mut().poll(&mut cx).is_pending());
            {
                let mut s = state.lock().unwrap();
                assert_eq!(s.pick_status.insert(id, code), Some(0));
                s.pick_metadata.insert(id, vec![0]);
            }
            match wait_for_reply(pick.as_mut()) {
                Ok(None) => assert_eq!(expected, None),
                Err(error) => assert_eq!(Some(error), expected),
                Ok(Some(_)) => panic!("invalid packet was adopted"),
            }
            assert!(state.lock().unwrap().pick_status.is_empty());
        }
        let s = state.lock().unwrap();
        assert!(s.adopted.is_empty());
        assert_eq!(s.cancelled_picks, [1, 2, 3, 4, 5]);
    }
}
