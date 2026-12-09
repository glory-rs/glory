//! Incremental semantic-to-Apace document adapter. Optional paint/raster record
//! scenes and CPU images; optional shell adds a Hybrid GPU window/event-loop host.
//! shell-cpu selects the software window backend instead.
//! Headless, window, editor/IME and accessibility evidence remain distinct.
#[cfg(all(
    feature = "accesskit-base",
    any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "android",
        target_os = "ios"
    )
))]
pub use ::accesskit;
/// Native routing uses the same renderer-independent history and gesture
/// protocol. System event delivery belongs to the application/OS adapter.
#[cfg(all(feature = "routing", not(target_arch = "wasm32")))]
pub use glory_routing::native as routing;
#[cfg(not(target_arch = "wasm32"))]
mod document;
#[cfg(not(target_arch = "wasm32"))]
pub use document::*;

#[cfg(all(feature = "package", not(target_arch = "wasm32")))]
mod loader;

/// Explicit application-owned mobile permissions; no implicit permission prompts.
#[cfg(all(feature = "permissions", not(target_arch = "wasm32")))]
pub use glory_native_io::permissions;

/// Explicit native clipboard drivers; no clipboard is opened by default.
#[cfg(all(feature = "clipboard", not(target_arch = "wasm32")))]
pub mod clipboard {
    pub use glory_native_io::clipboard::*;

    #[cfg(all(test, target_os = "macos"))]
    mod macos_tests {
        use super::*;
        use std::{
            sync::Arc,
            task::{Context, Poll, Wake, Waker},
            time::{Duration, Instant},
        };
        struct Signal(std::thread::Thread);
        impl Wake for Signal {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        fn wait<T>(mut future: Reply<T>) -> Result<T, ClipboardError> {
            let waker = Waker::from(Arc::new(Signal(std::thread::current())));
            let mut context = Context::from_waker(&waker);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Poll::Ready(result) = future.as_mut().poll(&mut context) {
                    return result;
                }
                assert!(
                    Instant::now() < deadline,
                    "OS clipboard worker did not settle"
                );
                std::thread::park_timeout(Duration::from_millis(20));
            }
        }
        #[test]
        #[ignore = "requires scripts/check-macos-clipboard.sh to preserve the complete pasteboard"]
        fn guarded_system_clipboard_round_trip() {
            let token =
                std::env::var("GLORY_CLIPBOARD_TEST_TOKEN").expect("run the pasteboard guard");
            assert!(token.starts_with("glory-owned-clipboard-") && token.len() > 40);
            let service = Clipboard::desktop().unwrap();
            let text = format!("{token}:中😀\nsecond line");
            wait(service.driver().write(text.clone())).unwrap();
            assert!(
                wait(service.driver().read(glory_render::MAX_CLIPBOARD_BYTES)).unwrap() == text,
                "owned clipboard content changed during the system test"
            );
            assert!(matches!(
                wait(service.driver().read(8)),
                Err(ClipboardError::TooLong)
            ));
            let runtime = glory_render::RuntimeId::new();
            let mut renderer = crate::Renderer::with_config(
                runtime,
                crate::Config {
                    clipboard: Some(service.clone()),
                    ..Default::default()
                },
            );
            let node = glory_render::NodeIds::new(runtime).allocate();
            let mut descriptor = glory_render::Descriptor {
                props: glory_render::Props::Button(Default::default()),
                ..Default::default()
            };
            descriptor.semantics = Some(Box::new(glory_render::Semantics {
                clipboard: Some(glory_render::ClipboardText {
                    text: text.clone(),
                    revision: 0,
                }),
                ..Default::default()
            }));
            use glory_render::Render;
            renderer
                .apply(&[
                    glory_render::Mutation::Create {
                        id: node,
                        node: std::rc::Rc::new(descriptor),
                    },
                    glory_render::Mutation::Place {
                        id: node,
                        parent: None,
                        before: None,
                    },
                ])
                .unwrap();
            renderer
                .action(glory_render::Action::CopyText {
                    node,
                    request: 1,
                    revision: 0,
                })
                .unwrap();
            let mut events = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(10);
            while events.is_empty() {
                renderer.drain(&mut events);
                assert!(
                    Instant::now() < deadline,
                    "semantic clipboard result missing"
                );
                if events.is_empty() {
                    std::thread::park_timeout(Duration::from_millis(10));
                }
            }
            assert!(matches!(
                &events[0],
                glory_render::Input::Event {
                    event: glory_render::Event::Clipboard {
                        outcome: glory_render::ClipboardOutcome::Written,
                        ..
                    },
                    ..
                }
            ));
            assert!(
                wait(service.driver().read(glory_render::MAX_CLIPBOARD_BYTES)).unwrap() == text,
                "owned clipboard content changed during the semantic test"
            );
        }
    }
}

/// Explicit native file grants and asynchronous picker/read drivers.
#[cfg(all(feature = "files", not(target_arch = "wasm32")))]
pub(crate) mod files_preview;

/// Explicit native file grants and asynchronous picker/read drivers.
#[cfg(all(feature = "files", not(target_arch = "wasm32")))]
pub mod files {
    pub(crate) use crate::files_preview as preview;
    pub use glory_native_io::files::*;
}

/// Transport hooks stay in this adapter; core/UI do not depend on engine types.
#[cfg(not(target_arch = "wasm32"))]
pub mod assets {
    #[cfg(all(feature = "android-assets", target_os = "android"))]
    pub use crate::loader::AndroidAssets;
    #[cfg(all(feature = "network", target_os = "android"))]
    pub use crate::loader::AndroidTls;
    #[cfg(all(feature = "package", not(target_arch = "wasm32")))]
    pub use crate::loader::{LoadConfig, LoadLimits, LoadStats, Loader};
    pub use apace_dom::{ResourceLimits, ResourceStats};
    pub use apace_traits::net::{
        AbortSignal, Body, Bytes, Method, NetHandler, NetProvider, NetReady, Request, Url,
    };
}
