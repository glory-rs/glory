# glory-wry

A native Rust backend for Glory's semantic UI. Rust owns the App, Cage/Bond
state, callbacks and asynchronous tasks. A small JavaScript interpreter applies
typed HTML edits in the system WebView. This backend does not compile the UI to
WASM or replace its document with snapshots. Apace remains a separate backend.

Enable the facade's `wry` feature to select the Wry/Tao desktop shell:

```rust
use glory::{prelude::*, wry::shell::{Config, Shell, WindowApp}};

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let window = WindowApp::new();
    let count = window.app().scope().cage(0);
    window.mount(col().fill((
        text().content(count.map(|n| format!("Count: {n}"))),
        button().label("+1").on(activate, move |_| count.revise(|n| *n += 1)),
    )))?;
    Shell::new().run(window, Config::default())?;
    Ok(())
}
```

Run `cargo run -p glory --example semantic_wry --features wry`. The existing
Counter component also has a `counter-wry` binary; see its README. Use the
repository's approved cache environment before Cargo (on macOS, source
`scripts/apple/apple-env.sh`). No global CLI or JavaScript build tool is needed.

## Structured inputs and local files

Input controls with `InputEditCapture` report bounded UTF-8 values, the native
UTF-16 selection, the selection before editing, input intent and composition
state. RichEditor projects Glory's finite block and mark model into a native
contenteditable element. Selection, formatting commands and plain-text paste
use revisioned Rust observations. Invalid or oversized DOM edits restore the
last program document.

Call `window.renderer().enable_files()?` before mounting a File control or
starting the shell to enable the system WebView picker, file drops, range
reads and previews. The WebView retains the handles selected by the user.
Rust receives display metadata and opaque tokens scoped to the document,
control and configuration revision. Range reads are limited to 64 KiB, with
at most four outstanding reads or previews. The preview path checks PNG/JPEG
headers against the configured byte, dimension and pixel limits in Rust before
issuing a document-local image URL. Removal, replacement, configuration
changes and disposal revoke the corresponding handles and preview URLs.

The opt-in `window` test exercises bounded input edits, restoration of an
invalid rich document, file transfer, range reads and decoded preview pixels
in the actual system WebView.

## Current support

| Facility | Boundary |
| --- | --- |
| Basic UI | View, Group, Text, Button, Input/textarea, Check, native single/multiple Select and Image/Link |
| Updates | Shared HTML create/field patch/place/suspend/resume/dispose, including detached Groups and explicit Plans |
| State | Native Cage/Bond and Owner lifecycle; one ready-task executor per WindowApp |
| Input | Activation, canonical text, controlled revision echoes, composition protocol, commit and checked state, native radio groups with directional keyboard navigation |
| Focus | Actual focus observations and queries, focus without scrolling, exact UTF-16 selection actions/queries |
| Geometry | Bounds, scroll offsets/metrics, ResizeObserver interests and scroll acknowledgements |
| Keyboard | Directional navigation, grids, trees, menus, comboboxes, tags, ranges and scroll areas use the renderer's semantic keyboard commands |
| Layers | Anchored, context-point and viewport placement, nested modal and nonmodal panels, dismissal, focus scopes and return targets |
| Motion | Graphic rotation and pulse, translation, swipe, collapse and presence completion |
| Graphics | SVG geometry and live attribute updates, fractional plot pointer coordinates and measured viewports |
| Styles | Shared HTML inline profile, raw app CSS, optional validated `css` Sheet replacement |
| Resources | Explicit immutable `Config::assets` served by exact URL path; no implicit filesystem or remote-network access |
| Local media | Explicit `Renderer::enable_local_media` and scoped `set_local_media`; native audio/video controls and original image zoom/pan/rotate/fit, revoked on suspend/dispose |
| Text clipboard | Explicit `Renderer::enable_text_clipboard` before shell initialization; write-only, 64 KiB, source revision and single-use request receipts, actual platform outcomes |
| Range reads | Optional `Config::asset_provider`; four owned workers, queue 16, 1 MiB ranges, 8 MiB full responses, exact capability paths |
| Web readers | Optional `Config::browser`; 16 isolated HTTP(S) native windows, no application IPC or application resource protocol |
| Native lifecycle | Optional `Config::native` on the window thread; application-owned tray/close/shutdown integration, absent by default |
| Platform | Wry system WebView and Tao event loop on Windows/macOS/Linux; Linux uses Tao's GTK container for X11/Wayland |

Sparse HTML display templates deduplicate static markup across instances while
routing slot updates and `DisplayClick` events; arbitrary XML templates return
`Unsupported`. The HTML mapper retains its remount requirement
for physical tag changes.

`Renderer::set_author_css` updates the trusted application CSS layer (up to 1 MiB)
without remounting widgets. It uses the same ordered ready/ack transport and shell
CSP as the initial `Config::css`; CSS is installed as style text, never HTML.

Link activation can reach Rust handlers. The stock shell denies document
navigation and new windows. An explicit `browser::Controller` opens separate
untrusted HTTP(S) reader windows; it never navigates the application document.
Downloads, popups and supported permission requests are denied there. Navigation
observations are bounded and generation checked; callbacks only enqueue work.
Media providers must retain real read operations until completion and check
scope/account liveness before and after reads. Revocation prevents publication;
it does not promise to abort foreign OS work already in progress.
Network I/O for application logic can use ordinary native Rust libraries; renderer
resources are local. System WebViews differ in CSS and HTML feature support;
identical pixels, OS IME gestures, screen-reader output and mobile support are not
established by this adapter's tests.

## Transport and lifecycle

`Renderer` can be used without `shell`. A custom host installs
`initialization_script()`, forwards IPC to `receive()`, sends `take_script()`
(or `take_outbound(threshold)` paired with `BatchSlot`) through its WebView
and pumps the native App on its own event loop. In the stock `Shell`, batches
below `DEFAULT_PULL_THRESHOLD_BYTES` (16 KiB) evaluate inline via
`window.__gloryWryReceive(...)`, while larger batches stage raw UTF-8 JSON in
a single-use `BatchSlot` fetched over `/__glory/batch` so the WebView JS parser
never compiles multi-megabyte JSON literals as script source. Callbacks
enqueue only; business code runs during App observation. One document session
and monotonically ordered/acknowledged batches prevent stale windows from
addressing another consumer. Node addresses include runtime, slot and generation;
all u64 identities/revisions are decimal strings across JavaScript.

Queries retain their acceptance watermark across later native commits.
Responses validate type and finite geometry. Duplicate replies, retired nodes
and stale input revisions cannot call application handlers. Disposal retires
per-node pending queries; closing drops App before closing its executor and
revoking its document. DOM acknowledgement does not imply pixel presentation.

Limits are 8 MiB per incoming message and pending command/queued input payload,
including JSON escaping of large controlled editor snapshots,
4096 queued inputs, 1024 pending queries, and 32 MiB explicit shell resources.
Before callbacks notify the native event loop, a separate raw IPC inbox admits
at most 4096 messages and 8 MiB total UTF-8 payload. The native event queue receives
only a shared, coalesced body-free wake. Inbox overflow or an oversized message
is terminal: the shell processes the accepted FIFO prefix and then fails,
rather than discarding acknowledgements or terminal input and continuing.
Closing the inbox releases its bodies and refuses late callbacks. WebView's
allocation of an incoming callback body remains outside this inbox budget.
At most `MAX_PIPELINE_BATCHES` (`8`) outbound command batches may be in flight
concurrently, sharing the 8 MiB total pending-command
byte budget across queued and unacknowledged batches. `Shell` defaults to
`DEFAULT_PIPELINE_BATCHES = 4`, and standalone `Renderer` callers default to `1`.
Both honor explicit depths from `1..=8` set via `Renderer::set_outbound_pipeline`.
The stock shell fails on document startup timeout after 60 seconds
or batch acknowledgement timeout after 30 seconds without IPC progress, while discounting host modal-loop/sleep gaps
and minimized/hidden window occlusion suspension. These are transfer/admission limits,
not limits on WebView or OS allocation. The shell serves a local document with
CSP and blocks navigation; bootstrap scripts are explicit trusted application
code, not IPC commands.

## Main WebView integration

All hooks on `shell::Config` are optional and apply only to the main WebView.
Set `webview_data_directory` to supply a profile directory to Wry.
On Windows, `webview_created` runs once before the native lifecycle opens.
Use `native_ipc_prefix` only for messages handled by a separate WebView2
listener. An empty prefix leaves all messages on the Glory IPC channel.
Prefixes starting with `{` are rejected to protect Glory JSON messages.
Navigation starts before the callback. Register `add_WebMessageReceived`
before pumping messages to avoid missing early initialization messages.

On macOS and Linux, `file_drop` receives absolute paths and logical coordinates
(AppKit points or GDK logical pixels) on the UI loop. The shell discards
relative paths and non-file URI strings without checking file existence.
It rejects entire drops over 1024 entries or 1 MiB of path data.
On macOS the drop also goes to WebKit. On Linux, Wry 0.58.2 can finish the
GTK drop before invoking the handler, so HTML drop delivery is not guaranteed.
Leave the hook unset if relying on WebKitGTK's default HTML behavior.

## Verification

```sh
cargo test --locked -p glory-wry --all-features
cargo clippy --locked -p glory-wry --all-features --all-targets -- -D warnings
GLORY_WRY_WINDOW=1 cargo test --locked -p glory-wry --all-features --test window
GLORY_WRY_MEDIA=1 cargo test --locked -p glory-wry --all-features --test media_window
GLORY_WRY_BROWSER=1 cargo test --locked -p glory-wry --all-features --test browser_window
```

The opt-in window test runs the actual system WebView on the UI/main thread.
It drives DOM input, verifies native Rust state and query callbacks, and checks
controlled Chinese/emoji text, UTF-16 selection, commit, checkbox, conditional
disposal/recreation, Group move/suspend/resume, task cancellation and asynchronous
native wakeups. Its injected DOM events are
protocol acceptance, not real keyboard/OS IME or assistive-technology acceptance.
macOS is the currently tested runtime; Windows/Linux runtime acceptance is open.
Windows cross-compilation has been checked; it does not establish WebView2
runtime behavior. The facade has also been checked with Wry and Apace enabled
together and on WASM without acquiring native WebView dependencies.

Text proposals use protocol v2 acknowledgements after the Rust UI turn. Each
live editor has one outstanding proposal; newer native typing remains in the
editor and its latest value follows the receipt. Controlled echoes preserve
that newer text. Explicit differing writes and rejected old program barriers
still replace it. Activation, commit, keyboard and focus events wait for preceding
text proposals, so handlers observe the latest accepted value. Deferred actions
are bounded and retired targets are discarded. Native window acceptance includes
a rapid-input burst followed immediately by activation, alongside the existing
UTF-16, composition, identity and lifecycle checks.

Captured primary-pointer dragging is supported on a View with explicit
\`Semantics::drag_capture\` and an \`EventKind::Drag\` observer. The host owns
pointer capture and queues Start/Move/Drop/Cancel with viewport CSS coordinates.
Adjacent moves coalesce while preserving Start/Drop boundaries. Escape, window
blur, lost capture and retired sources cancel the gesture. Scrollable ancestors
scroll near their edges; the application performs hit testing and owns its data
mutation. Provide separate keyboard controls. Threshold/hit-target dragging
without explicit source capture remains unsupported.

Enabled button tab stops take actual focus on primary pointer press, including
macOS WebKit. This lets focus-within editors distinguish their own actions from
outside focus transitions before click activation. Disabled and programmatic-only
buttons keep their existing focus policy. Native window acceptance checks these
press cases; physical macOS pointer acceptance is recorded by the consumer.
