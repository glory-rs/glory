//! A numeric watermark per mobile client, shared by all its clones.
//! Only submission is serialized. Platform polling and cleanup run outside the lock.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_timer::Delay;

pub(crate) struct Client<H> {
    pub host: H,
    last: Mutex<i64>,
}

impl<H> Client<H> {
    pub fn new(host: H) -> Arc<Self> {
        Arc::new(Self {
            host,
            last: Mutex::new(0),
        })
    }

    pub fn submit<E: Copy>(
        &self,
        failed: E,
        cancel: fn(&H, i64),
        begin: impl FnOnce(i64) -> Result<(), E>,
    ) -> Result<Receipt<'_, H>, E> {
        // A later ID must not overtake an earlier submission at the native ledger.
        let mut last = self.last.lock().map_err(|_| failed)?;
        *last = last.checked_add(1).ok_or(failed)?;
        let receipt = Receipt {
            host: &self.host,
            id: *last,
            cancel: Some(cancel),
        };
        let result = begin(*last);
        drop(last);
        result?;
        Ok(receipt)
    }
}

/// Dropping the receipt withdraws delivery. Only the platform may release the
/// physical permit when its operation actually settles.
pub(crate) struct Receipt<'a, H> {
    host: &'a H,
    pub id: i64,
    cancel: Option<fn(&H, i64)>,
}

impl<H> Receipt<'_, H> {
    /// The host already consumed the reply or transferred its handles.
    pub fn consumed(mut self) {
        self.cancel = None;
    }
}

impl<H> Drop for Receipt<'_, H> {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel {
            cancel(self.host, self.id);
        }
    }
}

pub(crate) fn poll_delay() -> Delay {
    Delay::new(Duration::from_millis(8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_clients_preserve_native_submission_order() {
        let client = Client::new(Mutex::new(Vec::new()));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let client = client.clone();
                scope.spawn(move || {
                    for _ in 0..16 {
                        let receipt = client
                            .submit(
                                (),
                                |_, _| panic!("already consumed"),
                                |id| {
                                    std::thread::yield_now();
                                    client.host.lock().unwrap().push(id);
                                    Ok(())
                                },
                            )
                            .unwrap();
                        receipt.consumed();
                    }
                });
            }
        });
        assert_eq!(*client.host.lock().unwrap(), (1..=64).collect::<Vec<_>>());
    }

    #[test]
    fn failure_withdraws_once_and_exhaustion_never_reuses_an_id() {
        let client = Client::new(Mutex::new(Vec::new()));
        *client.last.lock().unwrap() = i64::MAX - 1;
        let cancel = |host: &Mutex<Vec<i64>>, id| host.lock().unwrap().push(id);
        assert!(matches!(
            client.submit("exhausted", cancel, |_| Err("bridge failed")),
            Err("bridge failed")
        ));
        assert!(matches!(
            client.submit("exhausted", cancel, |_| panic!("exhausted")),
            Err("exhausted")
        ));
        assert_eq!(*client.host.lock().unwrap(), [i64::MAX]);
    }
}
