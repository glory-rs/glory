//! Runtime identity and optional measurements shared by the graph and renderers.
//! This layer depends only on the standard library.

pub mod profile;

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

/// An application instance, independent of the selected backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuntimeId(NonZeroU64);

impl Default for RuntimeId {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeId {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let raw = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .expect("runtime identity space exhausted");
        Self(NonZeroU64::new(raw).expect("runtime identity starts at 1"))
    }

    pub fn value(self) -> u64 {
        self.0.get()
    }
}
