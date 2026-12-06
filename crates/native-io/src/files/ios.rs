//! Explicit iOS file picker/reader driver over an application-owned protocol-v1
//! UIKit host (`UIDocumentPickerViewController` + security-scoped URL handles).
use super::{android_protocol as protocol, *};
use futures_timer::Delay;
use std::{
    sync::atomic::{AtomicI64, Ordering},
    task::{Context, Poll},
};

/// Bounded native file admission statistics reported by the Swift/UIKit ledger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IosFileStats {
    pub picker: usize,
    pub read_records: usize,
    pub handles: usize,
    pub jobs: usize,
    pub clients: usize,
    pub active_reads: usize,
    pub metadata_bytes: usize,
    pub declared_bytes: u64,
}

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
    host: Box<dyn IosFileHost>,
    next: AtomicI64,
    submit: Mutex<()>,
}

impl Inner {
    fn id(&self) -> Result<i64, FileRejection> {
        self.next
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
            .map_err(|_| FileRejection::Failed)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.host.close();
    }
}

/// Clone one driver/service to share monotonic non-wrapping request IDs.
/// A host may be claimed once and closes when the last clone drops.
#[derive(Clone)]
pub struct IosFiles(Arc<Inner>);

impl IosFiles {
    pub fn new(host: impl IosFileHost) -> Result<Self, FileRejection> {
        if host.protocol_version() != 1 {
            return Err(FileRejection::Failed);
        }
        if !host.claim() {
            return Err(FileRejection::Busy);
        }
        Ok(Self(Arc::new(Inner {
            host: Box::new(host),
            next: AtomicI64::new(1),
            submit: Mutex::new(()),
        })))
    }

    pub fn stats(&self) -> Result<IosFileStats, FileRejection> {
        let values = self.0.host.stats().ok_or(FileRejection::Failed)?;
        if values.iter().any(|v| *v < 0)
            || values[0] > 1
            || values[1] > 4
            || values[2] > 160
            || values[3] > 170
            || values[4] > 32
            || values[5] > 4
            || values[6] > 160 * 1024
            || values[7] > 2 * (1i64 << 30)
        {
            return Err(FileRejection::Failed);
        }
        Ok(IosFileStats {
            picker: values[0] as usize,
            read_records: values[1] as usize,
            handles: values[2] as usize,
            jobs: values[3] as usize,
            clients: values[4] as usize,
            active_reads: values[5] as usize,
            metadata_bytes: values[6] as usize,
            declared_bytes: values[7] as u64,
        })
    }
}

struct Reader {
    inner: Arc<Inner>,
    file: i64,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.inner.host.release(self.file);
    }
}

fn timer(timer: &mut Option<Delay>, cx: &mut Context<'_>) -> bool {
    if let Some(timer) = timer
        && Pin::new(timer).poll(cx).is_pending()
    {
        return false;
    }
    *timer = None;
    true
}

fn wait(timer: &mut Option<Delay>, cx: &mut Context<'_>) {
    let mut delay = Delay::new(Duration::from_millis(8));
    if Pin::new(&mut delay).poll(cx).is_ready() {
        cx.waker().wake_by_ref();
    }
    *timer = Some(delay);
}

struct Pick {
    inner: Arc<Inner>,
    packet: Option<Vec<u8>>,
    id: Option<i64>,
    timer: Option<Delay>,
    done: bool,
}

impl Future for Pick {
    type Output = Result<Option<Vec<SelectedFile>>, FileRejection>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.done {
            return Poll::Ready(Err(FileRejection::Failed));
        }
        if !timer(&mut self.timer, cx) {
            return Poll::Pending;
        }
        let result = (|| {
            if let Some(packet) = self.packet.take() {
                let inner = self.inner.clone();
                let _submission = inner.submit.lock().map_err(|_| FileRejection::Failed)?;
                let id = inner.id()?;
                self.id = Some(id);
                let code = inner.host.begin_pick(id, &packet);
                protocol::status(code)?;
            }
            let id = self.id.ok_or(FileRejection::Failed)?;
            let code = self.inner.host.poll_pick(id);
            protocol::status(code)?;
            if code == 0 {
                return Ok(None);
            }
            if code == 1 {
                return Ok(Some(None));
            }
            let bytes = self
                .inner
                .host
                .metadata(id)
                .ok_or(FileRejection::Metadata)?;
            if bytes.len() > protocol::MAX_REPLY {
                return Err(FileRejection::Metadata);
            }
            let metadata = protocol::decode(&bytes)?;
            if !self.inner.host.adopt(id) {
                return Err(FileRejection::Unavailable);
            }
            self.id = None;
            Ok(Some(Some(
                metadata
                    .into_iter()
                    .map(|file| SelectedFile {
                        name: file.name,
                        media_type: file.media_type,
                        size: file.size,
                        reader: Arc::new(Reader {
                            inner: self.inner.clone(),
                            file: file.id,
                        }),
                    })
                    .collect(),
            )))
        })();
        match result {
            Ok(None) => {
                wait(&mut self.timer, cx);
                Poll::Pending
            }
            Ok(Some(files)) => {
                self.done = true;
                if let Some(id) = self.id.take() {
                    self.inner.host.cancel_pick(id);
                }
                Poll::Ready(Ok(files))
            }
            Err(error) => {
                self.done = true;
                if let Some(id) = self.id.take() {
                    self.inner.host.cancel_pick(id);
                }
                Poll::Ready(Err(error))
            }
        }
    }
}

impl Drop for Pick {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.inner.host.cancel_pick(id);
        }
    }
}

struct Read {
    inner: Arc<Inner>,
    file: i64,
    offset: u64,
    length: u32,
    id: Option<i64>,
    timer: Option<Delay>,
    done: bool,
}

impl Future for Read {
    type Output = Result<Vec<u8>, FileRejection>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.done {
            return Poll::Ready(Err(FileRejection::Failed));
        }
        if !timer(&mut self.timer, cx) {
            return Poll::Pending;
        }
        let result = (|| {
            if self.id.is_none() {
                let inner = self.inner.clone();
                let _submission = inner.submit.lock().map_err(|_| FileRejection::Failed)?;
                let id = inner.id()?;
                self.id = Some(id);
                let code = inner.host.begin_read(
                    id,
                    self.file,
                    self.offset as i64,
                    i64::from(self.length),
                );
                protocol::status(code)?;
            }
            let id = self.id.ok_or(FileRejection::Failed)?;
            let code = self.inner.host.poll_read(id);
            protocol::status(code)?;
            if code == 0 {
                return Ok(None);
            }
            if code != 2 {
                return Err(FileRejection::Failed);
            }
            let bytes = self.inner.host.take_read(id).ok_or(FileRejection::Bytes)?;
            if bytes.len() != self.length as usize {
                return Err(FileRejection::Bytes);
            }
            Ok(Some(bytes))
        })();
        match result {
            Ok(None) => {
                wait(&mut self.timer, cx);
                Poll::Pending
            }
            Ok(Some(bytes)) => {
                self.done = true;
                self.id = None;
                Poll::Ready(Ok(bytes))
            }
            Err(error) => {
                self.done = true;
                if let Some(id) = self.id.take() {
                    self.inner.host.cancel_read(id);
                }
                Poll::Ready(Err(error))
            }
        }
    }
}

impl Drop for Read {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.inner.host.cancel_read(id);
        }
    }
}

impl FileReader for Reader {
    fn read(&self, offset: u64, length: u32) -> Reply<Vec<u8>> {
        if length > glory_render::MAX_FILE_CHUNK_BYTES
            || offset
                .checked_add(u64::from(length))
                .is_none_or(|end| end > glory_render::MAX_FILE_BYTES)
        {
            return Box::pin(std::future::ready(Err(FileRejection::Bytes)));
        }
        Box::pin(Read {
            inner: self.inner.clone(),
            file: self.file,
            offset,
            length,
            id: None,
            timer: None,
            done: false,
        })
    }
}

impl FilePicker for IosFiles {
    fn pick(&self, config: FileConfig) -> Reply<Option<Vec<SelectedFile>>> {
        match protocol::encode(&config) {
            Ok(packet) => Box::pin(Pick {
                inner: self.0.clone(),
                packet: Some(packet),
                id: None,
                timer: None,
                done: false,
            }),
            Err(error) => Box::pin(std::future::ready(Err(error))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::task::Waker;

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
            s.adopted.push(id);
            true
        }
        fn cancel_pick(&self, id: i64) {
            let mut s = self.0.lock().unwrap();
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
            self.0.lock().unwrap().read_data.remove(&id)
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
        std::thread::sleep(Duration::from_millis(12));
        let files = match pick.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(Some(files))) => files,
            Poll::Ready(Err(err)) => panic!("expected adopted files, got Err({err:?})"),
            Poll::Ready(Ok(None)) => panic!("expected adopted files, got Ok(None)"),
            Poll::Pending => panic!("expected adopted files, got Pending"),
        };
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
        std::thread::sleep(Duration::from_millis(12));
        match read.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(bytes)) => assert_eq!(bytes, b"hello"),
            other => panic!("expected read bytes, got {other:?}"),
        }

        // Dropping the SelectedFile releases handle 42; dropping all futures + driver closes host.
        drop((pick, read, files, driver));
        assert_eq!(state.lock().unwrap().released_files, vec![42]);
        assert!(state.lock().unwrap().closed);
    }
}
