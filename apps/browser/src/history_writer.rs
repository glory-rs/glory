//! A single FIFO writer. The UI holds the queue lock only for memory operations.
//! Clearing replaces the entire backlog, even when a write is already in flight.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};

use apace_traits::net::Url;
use browser_persistence::{HistoryEntry, HistoryStore};
use tokio::sync::oneshot;

const MAX_PENDING: usize = 128;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

enum Write {
    Record(HistoryEntry),
    Favicon(Url, Url),
    Clear(oneshot::Sender<Result<(), String>>),
}

impl Write {
    fn bytes(&self) -> usize {
        match self {
            Self::Record(entry) => {
                entry.url.as_str().len()
                    + entry.title.len()
                    + entry
                        .favicon_url
                        .as_ref()
                        .map_or(0, |url| url.as_str().len())
            }
            Self::Favicon(page, icon) => page.as_str().len() + icon.as_str().len(),
            Self::Clear(_) => 0,
        }
    }
}

#[derive(Default)]
struct Pending {
    writes: VecDeque<Write>,
    bytes: usize,
}

impl Pending {
    fn pop(&mut self) -> Option<Write> {
        let write = self.writes.pop_front()?;
        self.bytes -= write.bytes();
        Some(write)
    }
}

pub(crate) struct HistoryWriter {
    epoch: u64,
    pending: std::sync::Weak<Mutex<Pending>>,
    wake: mpsc::SyncSender<()>,
}

impl HistoryWriter {
    pub(crate) fn new(disk: HistoryStore) -> Self {
        let (writer, drain) = Self::channel(disk);
        tokio::task::spawn_blocking(drain);
        writer
    }

    fn channel(disk: HistoryStore) -> (Self, impl FnOnce()) {
        let (wake, events) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(Pending::default()));
        let queue = pending;
        let pending = Arc::downgrade(&queue);
        let drain = move || {
            while events.recv().is_ok() {
                loop {
                    // Release the lock before touching SQLite.
                    let write = queue.lock().unwrap().pop();
                    match write {
                        Some(Write::Record(entry)) => disk.record_visit(&entry),
                        Some(Write::Favicon(page, icon)) => disk.set_favicon_by_url(&page, &icon),
                        Some(Write::Clear(reply)) => {
                            let _ = reply.send(disk.clear());
                        }
                        None => break,
                    }
                }
            }
        };
        let writer = Self {
            epoch: 0,
            pending,
            wake,
        };
        (writer, drain)
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn clear(&mut self) -> oneshot::Receiver<Result<(), String>> {
        self.epoch += 1;
        let (reply, result) = oneshot::channel();
        self.enqueue(Write::Clear(reply));
        result
    }

    pub(crate) fn record(&self, entry: HistoryEntry) {
        self.enqueue(Write::Record(entry));
    }

    pub(crate) fn favicon(&self, epoch: u64, page: Url, icon: Url) {
        // All producers run on the UI thread. Once queued, Clear supersedes
        // old writes and is ordered after any operation the worker has taken.
        if epoch == self.epoch {
            self.enqueue(Write::Favicon(page, icon));
        }
    }

    fn enqueue(&self, write: Write) {
        let bytes = write.bytes();
        let Some(queue) = self.pending.upgrade() else {
            return;
        };
        let mut pending = queue.lock().unwrap();
        if matches!(write, Write::Clear(_)) {
            pending.writes.clear();
            pending.bytes = 0;
        } else if pending.writes.len() >= MAX_PENDING || bytes > MAX_PAYLOAD_BYTES - pending.bytes {
            drop(pending);
            eprintln!("History backlog full, skipping a best-effort write");
            return;
        }
        pending.bytes += bytes;
        pending.writes.push_back(write);
        drop(pending);
        // One wake drains the entire queue. Shutdown also drains accepted writes.
        if let Err(mpsc::TrySendError::Disconnected(())) = self.wake.try_send(()) {
            eprintln!("History writer unavailable");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(path: &str) -> HistoryEntry {
        HistoryEntry::new(
            Url::parse(&format!("https://example.org/{path}")).unwrap(),
            path.into(),
            None,
        )
    }

    // Stall the consumer before the first write, then drain it on shutdown.
    fn stalled_writer(run: impl FnOnce(&mut HistoryWriter)) -> Vec<HistoryEntry> {
        let disk = HistoryStore::in_memory().unwrap();
        disk.record_visit(&visit("before"));
        let (mut writer, drain) = HistoryWriter::channel(disk.clone());
        run(&mut writer);
        drop(writer);
        drain();
        disk.load_recent(10)
    }

    #[test]
    fn delayed_icon_cannot_cross_clear_but_still_fills_matching_visits() {
        let rows = stalled_writer(|writer| {
            writer.record(visit("a"));
            let stale = writer.epoch();
            drop(writer.clear());
            writer.record(visit("a"));
            let current = writer.epoch();
            writer.record(visit("b"));
            writer.record(visit("a"));
            writer.favicon(stale, visit("a").url, visit("old.ico").url);
            writer.favicon(current, visit("a").url, visit("new.ico").url);
        });
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].favicon_url, Some(visit("new.ico").url));
        assert_eq!(rows[1].title, "b");
        assert_eq!(rows[1].favicon_url, None);
        assert_eq!(rows[2].favicon_url, Some(visit("new.ico").url));
    }

    #[test]
    fn repeated_clears_supersede_a_full_queue_without_losing_later_visits() {
        let rows = stalled_writer(|writer| {
            for _ in 0..=MAX_PENDING {
                writer.record(visit("a"));
            }
            assert_eq!(
                writer
                    .pending
                    .upgrade()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .writes
                    .len(),
                MAX_PENDING
            );
            drop(writer.clear());

            let mut large = visit("large");
            large.title = "x".repeat(MAX_PAYLOAD_BYTES - large.url.as_str().len());
            writer.record(large);
            writer.record(visit("overflow"));
            {
                let queue = writer.pending.upgrade().unwrap();
                let pending = queue.lock().unwrap();
                assert_eq!(pending.writes.len(), 2);
                assert_eq!(pending.bytes, MAX_PAYLOAD_BYTES);
            }
            drop(writer.clear());
            writer.record(visit("first"));
            writer.record(visit("last"));
        });
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "last");
        assert_eq!(rows[1].title, "first");
    }

    #[test]
    fn clear_waits_for_commit_and_detects_worker_exit() {
        let disk = HistoryStore::in_memory().unwrap();
        disk.record_visit(&visit("before"));
        let (mut writer, drain) = HistoryWriter::channel(disk.clone());
        let mut reply = writer.clear();
        assert!(matches!(
            reply.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        writer.record(visit("after"));
        drop(writer);
        drain();
        reply.blocking_recv().unwrap().unwrap();
        assert_eq!(disk.load_recent(2).len(), 1);
        assert_eq!(disk.load_recent(2)[0].title, "after");
        let (mut writer, drain) = HistoryWriter::channel(disk);
        let pending = writer.clear();
        drop(drain);
        assert!(pending.blocking_recv().is_err());
        assert!(writer.clear().blocking_recv().is_err());
    }
}
