//! Engine-independent native operating-system capabilities shared by Glory hosts.
//! Drivers own bounded worker/JNI admission and never touch UI or DOM engines.

/// Explicit application-owned mobile permissions; no implicit permission prompts.
#[cfg(all(feature = "permissions", not(target_arch = "wasm32")))]
pub mod permissions;

/// Explicit native clipboard drivers; no clipboard is opened by default.
#[cfg(all(feature = "clipboard", not(target_arch = "wasm32")))]
pub mod clipboard;

/// Explicit native file grants and asynchronous picker/read/drop drivers.
#[cfg(all(feature = "files", not(target_arch = "wasm32")))]
pub mod files;

#[cfg(all(
    test,
    not(target_arch = "wasm32"),
    any(feature = "clipboard", feature = "files")
))]
mod test_support;

#[cfg(all(
    not(target_arch = "wasm32"),
    any(target_os = "android", target_os = "ios", test),
    any(feature = "clipboard", feature = "files")
))]
mod mobile;
