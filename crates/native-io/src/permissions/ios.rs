//! Explicit iOS permission driver over the application-owned scalar v1 bridge.
//! No native object or pointer crosses this boundary; Swift validates every
//! integer and serializes UIKit / framework calls on the main actor.
use super::*;

/// Application-owned UIKit/Swift scalar v1 permission host.
/// Implementations must validate every integer argument, own native lifetimes,
/// and never call back into Rust UI state.
pub trait IosPermissionHost: 'static {
    fn open(&self) -> i64;
    fn begin(&self, client: i64, request: i64, kind: i64, action: i64) -> i64;
    fn poll(&self, client: i64, request: i64) -> i64;
    fn cancel(&self, client: i64, request: i64);
    fn close(&self, client: i64);
    fn stats(&self, client: i64) -> i64;
}

/// Convenience function-table adapter for application-owned `@_cdecl` integer
/// exports (e.g., `glory_permissions_{open,begin,poll,cancel,close,stats}`).
#[derive(Clone, Copy)]
pub struct IosPermissionFns {
    pub open: fn() -> i64,
    pub begin: fn(i64, i64, i64, i64) -> i64,
    pub poll: fn(i64, i64) -> i64,
    pub cancel: fn(i64, i64),
    pub close: fn(i64),
    pub stats: fn(i64) -> i64,
}

impl IosPermissionHost for IosPermissionFns {
    fn open(&self) -> i64 {
        (self.open)()
    }
    fn begin(&self, client: i64, request: i64, kind: i64, action: i64) -> i64 {
        (self.begin)(client, request, kind, action)
    }
    fn poll(&self, client: i64, request: i64) -> i64 {
        (self.poll)(client, request)
    }
    fn cancel(&self, client: i64, request: i64) {
        (self.cancel)(client, request);
    }
    fn close(&self, client: i64) {
        (self.close)(client);
    }
    fn stats(&self, client: i64) -> i64 {
        (self.stats)(client)
    }
}

/// A single application-owned iOS permission client. Opening a client does not
/// query or request OS authorization; dropping or closing retires the client.
pub struct IosPermissions {
    host: Box<dyn IosPermissionHost>,
    client: Cell<Option<i64>>,
}

impl IosPermissions {
    pub fn open(host: impl IosPermissionHost) -> Result<Self, PermissionError> {
        let client = host.open();
        if client <= 0 {
            return Err(bridge::error(client));
        }
        Ok(Self {
            host: Box::new(host),
            client: Cell::new(Some(client)),
        })
    }

    /// Active host-assigned client handle, or `None` after `close()`.
    pub fn client_id(&self) -> Option<i64> {
        self.client.get()
    }

    fn client(&self) -> Result<i64, PermissionError> {
        self.client.get().ok_or(PermissionError::Closed)
    }

    fn id(id: u64) -> Result<i64, PermissionError> {
        let id = i64::try_from(id).map_err(|_| PermissionError::Exhausted)?;
        if id == 0 {
            return Err(PermissionError::InvalidReply);
        }
        Ok(id)
    }
}

impl PermissionDriver for IosPermissions {
    fn begin(&self, id: u64, kind: Permission, action: Action) -> Result<(), PermissionError> {
        bridge::accepted(
            self.host
                .begin(self.client()?, Self::id(id)?, kind as i64, action as i64),
        )
    }

    fn poll(&self, id: u64) -> Result<Option<PermissionState>, PermissionError> {
        bridge::reply(self.host.poll(self.client()?, Self::id(id)?))
    }

    fn cancel(&self, id: u64) {
        if let (Some(client), Ok(id)) = (self.client.get(), Self::id(id)) {
            self.host.cancel(client, id);
        }
    }

    fn close(&self) {
        if let Some(client) = self.client.take() {
            self.host.close(client);
        }
    }

    fn stats(&self) -> Result<NativeStats, PermissionError> {
        bridge::stats(self.host.stats(self.client()?))
    }
}

impl Drop for IosPermissions {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use super::*;

    #[derive(Default)]
    struct MockHost {
        next_client: Cell<i64>,
        fail_open: Cell<i64>,
        clients: RefCell<BTreeMap<i64, BTreeMap<i64, i64>>>,
        closed_count: Cell<usize>,
        active_prompt: Cell<bool>,
    }

    impl MockHost {
        fn new() -> Rc<Self> {
            Rc::new(Self {
                next_client: Cell::new(1),
                ..Default::default()
            })
        }
    }

    struct RcHost(Rc<MockHost>);

    impl IosPermissionHost for RcHost {
        fn open(&self) -> i64 {
            let err = self.0.fail_open.get();
            if err != 0 {
                return err;
            }
            let id = self.0.next_client.get();
            self.0.next_client.set(id + 1);
            self.0.clients.borrow_mut().insert(id, BTreeMap::new());
            id
        }
        fn begin(&self, client: i64, request: i64, kind: i64, action: i64) -> i64 {
            let mut clients = self.0.clients.borrow_mut();
            let Some(records) = clients.get_mut(&client) else {
                return -3;
            };
            if request <= 0 || !(1..=6).contains(&kind) || !(0..=1).contains(&action) {
                return -6;
            }
            if action == 1 {
                if self.0.active_prompt.get() {
                    return -2;
                }
                self.0.active_prompt.set(true);
            }
            records.insert(request, 0);
            0
        }
        fn poll(&self, client: i64, request: i64) -> i64 {
            let mut clients = self.0.clients.borrow_mut();
            let Some(records) = clients.get_mut(&client) else {
                return -3;
            };
            let Some(&reply) = records.get(&request) else {
                return -3;
            };
            if reply != 0 {
                records.remove(&request);
            }
            reply
        }
        fn cancel(&self, client: i64, request: i64) {
            if let Some(records) = self.0.clients.borrow_mut().get_mut(&client) {
                records.remove(&request);
            }
        }
        fn close(&self, client: i64) {
            if self.0.clients.borrow_mut().remove(&client).is_some() {
                self.0.closed_count.set(self.0.closed_count.get() + 1);
            }
        }
        fn stats(&self, client: i64) -> i64 {
            let clients = self.0.clients.borrow();
            let Some(records) = clients.get(&client) else {
                return -3;
            };
            let prompt_bit = if self.0.active_prompt.get() {
                0x10000
            } else {
                0
            };
            (records.len() as i64) | prompt_bit
        }
    }

    #[test]
    fn ios_permissions_open_poll_cancel_and_idempotent_close() {
        let host = MockHost::new();
        host.fail_open.set(-2);
        assert_eq!(
            IosPermissions::open(RcHost(host.clone())).err(),
            Some(PermissionError::Busy)
        );
        host.fail_open.set(0);

        let driver = IosPermissions::open(RcHost(host.clone())).unwrap();
        let client = driver.client_id().unwrap();
        assert_eq!(client, 1);

        // Zero request ID is rejected without touching host.
        assert_eq!(
            driver.begin(0, Permission::Camera, Action::Query),
            Err(PermissionError::InvalidReply)
        );

        driver
            .begin(1, Permission::Camera, Action::Request)
            .unwrap();
        assert_eq!(driver.poll(1), Ok(None));
        assert_eq!(
            driver.stats().unwrap(),
            NativeStats {
                records: 1,
                active_prompts: 1,
                active_queries: 0,
            }
        );

        // Cancel withdraws record delivery without refunding active_prompt.
        driver.cancel(1);
        assert_eq!(
            driver.stats().unwrap(),
            NativeStats {
                records: 0,
                active_prompts: 1,
                active_queries: 0,
            }
        );

        // Ready response decodes granted status.
        driver
            .begin(2, Permission::PhotosRead, Action::Query)
            .unwrap();
        host.clients
            .borrow_mut()
            .get_mut(&client)
            .unwrap()
            .insert(2, 0x100 | 5); // Limited
        assert_eq!(
            driver.poll(2),
            Ok(Some(PermissionState {
                status: Status::Limited,
                rationale: false,
            }))
        );

        // Close is idempotent across explicit close and Drop.
        driver.close();
        assert_eq!(driver.client_id(), None);
        assert_eq!(driver.stats(), Err(PermissionError::Closed));
        assert_eq!(
            driver.begin(3, Permission::Notifications, Action::Query),
            Err(PermissionError::Closed)
        );
        drop(driver);
        assert_eq!(host.closed_count.get(), 1);

        // Verify IosPermissionFns adapter delegates cleanly.
        let fns = IosPermissionFns {
            open: || -5,
            begin: |_, _, _, _| -3,
            poll: |_, _| -3,
            cancel: |_, _| {},
            close: |_| {},
            stats: |_| -3,
        };
        assert_eq!(
            IosPermissions::open(fns).err(),
            Some(PermissionError::Unavailable)
        );
    }
}
