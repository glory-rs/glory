//! Explicit Android / iOS native accessibility bridge over `accessibility::Tree`.
//! Foreign-thread platform callbacks (TalkBack `AccessibilityNodeProvider`,
//! VoiceOver `UIAccessibilityContainer`) only enqueue events onto the UI loop;
//! `Shell` builds incremental `accesskit::TreeUpdate` snapshots and validates
//! incoming `ActionRequest`s on the UI thread.
use std::fmt;

use ::accesskit::{
    Action as AxAction, ActionData, ActionRequest, Live, Node, NodeId as AxId, Rect,
    Role as AxRole, Toggled, TreeUpdate,
};

use super::*;

/// Protocol v1 bounds for crossing JNI / Swift accessibility boundaries.
pub const ACCESSIBILITY_PROTOCOL_VERSION: u32 = 1;
pub const MAX_PROTOCOL_NODES: usize = 4096;
pub const MAX_PROTOCOL_CHILDREN: usize = 2048;
pub const MAX_PROTOCOL_STRING_BYTES: usize = 16 * 1024;
pub const MAX_PROTOCOL_PACKET_BYTES: usize = 4 * 1024 * 1024;

/// Supported action bitmask in protocol v1 node packets.
pub const ACTION_BIT_CLICK: u32 = 1 << 0;
pub const ACTION_BIT_FOCUS: u32 = 1 << 1;
pub const ACTION_BIT_SCROLL_INTO_VIEW: u32 = 1 << 2;
pub const ACTION_BIT_SET_VALUE: u32 = 1 << 3;

/// Node state flag bitmask in protocol v1 node packets.
pub const FLAG_HIDDEN: u32 = 1 << 0;
pub const FLAG_DISABLED: u32 = 1 << 1;
pub const FLAG_SELECTED: u32 = 1 << 2;
pub const FLAG_EXPANDED_TRUE: u32 = 1 << 3;
pub const FLAG_EXPANDED_FALSE: u32 = 1 << 4;
pub const FLAG_TOGGLED_TRUE: u32 = 1 << 5;
pub const FLAG_TOGGLED_MIXED: u32 = 1 << 6;
pub const FLAG_MODAL: u32 = 1 << 7;
pub const FLAG_READ_ONLY: u32 = 1 << 8;
pub const FLAG_REQUIRED: u32 = 1 << 9;
pub const FLAG_LIVE_POLITE: u32 = 1 << 10;
pub const FLAG_LIVE_ASSERTIVE: u32 = 1 << 11;
pub const FLAG_HAS_BOUNDS: u32 = 1 << 12;
pub const FLAG_HAS_TRANSFORM: u32 = 1 << 13;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessibilityProtocolError {
    TooManyNodes,
    TooManyChildren,
    StringTooLong,
    PacketTooLarge,
    NonFiniteBounds,
    MalformedPacket,
    UnsupportedVersion,
    UnsupportedAction,
}

impl fmt::Display for AccessibilityProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for AccessibilityProtocolError {}

/// Lifecycle and assistive-technology events delivered from the mobile host.
#[derive(Clone, Debug, PartialEq)]
pub enum MobileAccessibilityEvent {
    InitialTreeRequested,
    AccessibilityDeactivated,
    ActionRequested(ActionRequest),
}

#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
pub(super) struct MobileMessage {
    pub window: WindowId,
    pub runtime: RuntimeId,
    pub event: MobileAccessibilityEvent,
}

/// Thread-safe handle passed to `MobileAccessibilityHost::attach` so foreign
/// platform callbacks can enqueue events onto the owning UI loop without ever
/// borrowing UI or DOM state.
#[derive(Clone)]
pub struct MobileAccessibilityHandle {
    window: WindowId,
    runtime: RuntimeId,
    proxy: ApaceShellProxy,
}

impl MobileAccessibilityHandle {
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub(super) fn new(window: WindowId, runtime: RuntimeId, proxy: ApaceShellProxy) -> Self {
        Self {
            window,
            runtime,
            proxy,
        }
    }

    pub fn send(&self, event: MobileAccessibilityEvent) {
        self.proxy
            .send_event(ApaceShellEvent::embedder_event(MobileMessage {
                window: self.window,
                runtime: self.runtime,
                event,
            }));
    }

    pub fn request_initial_tree(&self) {
        self.send(MobileAccessibilityEvent::InitialTreeRequested);
    }

    pub fn deactivate(&self) {
        self.send(MobileAccessibilityEvent::AccessibilityDeactivated);
    }

    pub fn request_action(&self, request: ActionRequest) {
        self.send(MobileAccessibilityEvent::ActionRequested(request));
    }
}

/// Explicit application-owned mobile accessibility bridge (Android TalkBack
/// `AccessibilityNodeProvider` or iOS VoiceOver `UIAccessibilityContainer`).
/// All methods are invoked on the UI thread; never re-enter Glory synchronously
/// from inside these callbacks.
pub trait MobileAccessibilityHost: Send + Sync + 'static {
    fn attach(&self, handle: MobileAccessibilityHandle);
    /// Publish an initial or incremental `TreeUpdate`. Return `false` if
    /// encoding or platform delivery failed so the bridge resets its
    /// incremental cache and retries once with a full tree. Repeated failure
    /// waits for a change or an explicit initial-tree request.
    fn update(&self, update: TreeUpdate) -> bool;
    fn set_focus(&self, focused: bool) {
        let _ = focused;
    }
    fn set_window_bounds(&self, outer: Rect, inner: Rect) {
        let _ = (outer, inner);
    }
    fn detach(&self) {}
}

// A host owns one native tree and one return handle. Select the first
// registered app before the window map can reorder it, and never reuse a
// host that may already have been closed by MobilePlatform::drop.
#[derive(Default)]
pub(super) struct Registration {
    primary: Option<RuntimeId>,
    pub(super) host: Option<Arc<dyn MobileAccessibilityHost>>,
}

impl Registration {
    pub(super) fn register(&mut self, runtime: RuntimeId) {
        self.primary.get_or_insert(runtime);
    }

    pub(super) fn take_for(
        &mut self,
        runtime: RuntimeId,
    ) -> Option<Arc<dyn MobileAccessibilityHost>> {
        if self.primary == Some(runtime) {
            self.host.take()
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Delivery {
    revision: Option<u64>,
    title: String,
    incremental: bool,
    retry_pending: bool,
}

impl Delivery {
    fn should_send(&self, revision: u64, title: &str) -> bool {
        self.retry_pending || self.revision != Some(revision) || self.title != title
    }

    fn record(&mut self, revision: u64, title: String, delivered: bool) {
        let retry = self.retry_pending && self.revision == Some(revision) && self.title == title;
        self.retry_pending = !delivered && !retry;
        self.incremental = delivered;
        self.revision = Some(revision);
        self.title = title;
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(super) struct MobilePlatform {
    host: Arc<dyn MobileAccessibilityHost>,
    window: Arc<dyn wingy::window::Window>,
    active: bool,
    delivery: Delivery,
}

#[cfg(any(target_os = "android", target_os = "ios"))]
impl MobilePlatform {
    pub(super) fn new(
        view: &mut apace_shell::View<SelectedRenderer>,
        host: Arc<dyn MobileAccessibilityHost>,
    ) -> Self {
        let window = view.window.clone();
        let runtime = view.downcast_doc_mut::<WindowApp>().app.runtime().id();
        let handle = MobileAccessibilityHandle::new(window.id(), runtime, view.proxy.clone());
        host.attach(handle);
        let mut platform = Self {
            host,
            window,
            active: false,
            delivery: Delivery::default(),
        };
        platform.bounds();
        platform
    }

    fn bounds(&mut self) {
        let outer: (f64, f64) = self
            .window
            .outer_position()
            .unwrap_or_default()
            .cast::<f64>()
            .into();
        let size: (f64, f64) = self.window.outer_size().cast::<f64>().into();
        let inner: (f64, f64) = self.window.surface_position().cast::<f64>().into();
        let inner_size: (f64, f64) = self.window.surface_size().cast::<f64>().into();
        self.host.set_window_bounds(
            Rect::from_origin_size(outer, size),
            Rect::from_origin_size(inner, inner_size),
        );
        self.delivery.revision = None;
    }

    pub(super) fn window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::Focused(focused) => self.host.set_focus(*focused),
            WindowEvent::Moved(_)
            | WindowEvent::SurfaceResized(_)
            | WindowEvent::ScaleFactorChanged { .. } => self.bounds(),
            _ => {}
        }
    }

    pub(super) fn event(
        &mut self,
        view: &mut apace_shell::View<SelectedRenderer>,
        event: &MobileAccessibilityEvent,
    ) {
        match event {
            MobileAccessibilityEvent::InitialTreeRequested => {
                self.active = true;
                self.delivery = Delivery::default();
            }
            MobileAccessibilityEvent::AccessibilityDeactivated => {
                self.active = false;
                self.delivery = Delivery::default();
                view.downcast_doc_mut::<WindowApp>()
                    .accessibility
                    .borrow_mut()
                    .clear();
            }
            MobileAccessibilityEvent::ActionRequested(request) => {
                if self.active {
                    view.poll();
                    let app = view.downcast_doc_mut::<WindowApp>();
                    let accepted = app
                        .accessibility
                        .borrow_mut()
                        .action(&mut app.renderer.0.borrow_mut(), request)
                        .unwrap_or(false);
                    if accepted && request.action == AxAction::Focus {
                        self.window.focus_window();
                    }
                    view.poll();
                }
            }
        }
    }

    pub(super) fn update(
        &mut self,
        view: &mut apace_shell::View<SelectedRenderer>,
    ) -> glory_ui::Result {
        if !self.active {
            return Ok(());
        }
        let insets = view.safe_area_insets;
        let title = self.window.title();
        let app = view.downcast_doc_mut::<WindowApp>();
        let mut state = app.renderer.0.borrow_mut();
        if !self.delivery.should_send(state.dom.ax_revision, &title) {
            return Ok(());
        }
        let next_revision = state.dom.ax_revision;
        let full = !self.delivery.incremental;
        let update = app.accessibility.borrow_mut().build(
            &mut state,
            full,
            (f64::from(insets.left), f64::from(insets.top)),
            &title,
        )?;
        let needs_poll = !state.inputs.is_empty() || state.observation_pending;
        drop(state);
        let delivered = self.host.update(update);
        self.delivery.record(next_revision, title, delivered);
        if !delivered {
            app.accessibility.borrow_mut().clear();
        }
        if needs_poll || self.delivery.retry_pending {
            view.proxy.send_event(ApaceShellEvent::Poll {
                window_id: view.window.id(),
            });
        }
        Ok(())
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
impl Drop for MobilePlatform {
    fn drop(&mut self) {
        self.host.detach();
    }
}

/// Stable protocol-v1 role codes shared with Android Java and iOS Swift hosts.
pub fn role_code(role: AxRole) -> u16 {
    match role {
        AxRole::Window => 1,
        AxRole::GenericContainer => 2,
        AxRole::Group => 3,
        AxRole::Label => 4,
        AxRole::Heading => 5,
        AxRole::Button => 6,
        AxRole::Link => 7,
        AxRole::Image => 8,
        AxRole::TextInput => 9,
        AxRole::MultilineTextInput => 10,
        AxRole::PasswordInput => 11,
        AxRole::CheckBox => 12,
        AxRole::RadioButton => 13,
        AxRole::Switch => 14,
        AxRole::ComboBox => 15,
        AxRole::ListBox => 16,
        AxRole::ListBoxOption => 17,
        AxRole::List => 18,
        AxRole::ListItem => 19,
        AxRole::Menu => 20,
        AxRole::MenuBar => 21,
        AxRole::MenuItem => 22,
        AxRole::Dialog => 23,
        AxRole::Alert => 24,
        AxRole::AlertDialog => 25,
        AxRole::ProgressIndicator => 26,
        AxRole::Splitter => 27,
        AxRole::Tab => 28,
        AxRole::TabList => 29,
        AxRole::TabPanel => 30,
        AxRole::Table => 31,
        AxRole::Row => 32,
        AxRole::Cell => 33,
        AxRole::ColumnHeader => 34,
        AxRole::RowHeader => 35,
        AxRole::Tree => 36,
        AxRole::TreeItem => 37,
        AxRole::ScrollView => 38,
        AxRole::Region => 39,
        AxRole::Navigation => 40,
        AxRole::Main => 41,
        AxRole::Search => 42,
        AxRole::Status => 43,
        AxRole::Paragraph => 44,
        _ => 0,
    }
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), AccessibilityProtocolError> {
    if out.len().saturating_add(bytes.len()) > MAX_PROTOCOL_PACKET_BYTES {
        return Err(AccessibilityProtocolError::PacketTooLarge);
    }
    out.extend_from_slice(bytes);
    Ok(())
}

fn push_str(out: &mut Vec<u8>, value: Option<&str>) -> Result<(), AccessibilityProtocolError> {
    let bytes = value.map_or(&[][..], str::as_bytes);
    if bytes.len() > MAX_PROTOCOL_STRING_BYTES {
        return Err(AccessibilityProtocolError::StringTooLong);
    }
    push_bytes(out, &(bytes.len() as u16).to_be_bytes())?;
    push_bytes(out, bytes)
}

fn node_flags(node: &Node) -> u32 {
    let mut flags = 0u32;
    if node.is_hidden() {
        flags |= FLAG_HIDDEN;
    }
    if node.is_disabled() {
        flags |= FLAG_DISABLED;
    }
    if node.is_selected() == Some(true) {
        flags |= FLAG_SELECTED;
    }
    match node.is_expanded() {
        Some(true) => flags |= FLAG_EXPANDED_TRUE,
        Some(false) => flags |= FLAG_EXPANDED_FALSE,
        None => {}
    }
    match node.toggled() {
        Some(Toggled::True) => flags |= FLAG_TOGGLED_TRUE,
        Some(Toggled::Mixed) => flags |= FLAG_TOGGLED_MIXED,
        _ => {}
    }
    if node.is_modal() {
        flags |= FLAG_MODAL;
    }
    if node.is_read_only() {
        flags |= FLAG_READ_ONLY;
    }
    if node.is_required() {
        flags |= FLAG_REQUIRED;
    }
    match node.live() {
        Some(Live::Polite) => flags |= FLAG_LIVE_POLITE,
        Some(Live::Assertive) => flags |= FLAG_LIVE_ASSERTIVE,
        _ => {}
    }
    if node.bounds().is_some() {
        flags |= FLAG_HAS_BOUNDS;
    }
    if node.transform().is_some() {
        flags |= FLAG_HAS_TRANSFORM;
    }
    flags
}

fn node_actions(node: &Node) -> u32 {
    let mut mask = 0u32;
    if node.supports_action(AxAction::Click) {
        mask |= ACTION_BIT_CLICK;
    }
    if node.supports_action(AxAction::Focus) {
        mask |= ACTION_BIT_FOCUS;
    }
    if node.supports_action(AxAction::ScrollIntoView) {
        mask |= ACTION_BIT_SCROLL_INTO_VIEW;
    }
    if node.supports_action(AxAction::SetValue) {
        mask |= ACTION_BIT_SET_VALUE;
    }
    mask
}

/// Encode an `accesskit::TreeUpdate` into a bounded big-endian v1 packet for
/// safe transfer across Android JNI (`byte[]`) or iOS Swift (`Data`).
///
/// Header (28 bytes):
/// - `u32` version (`1`)
/// - `u8` has_tree (`0` or `1`)
/// - `u64` root_id (`0` if `has_tree == 0`)
/// - `u64` focus_id
/// - `u32` node_count
/// - `u8` reserved[3] (zeros)
///
/// Per node:
/// - `u64` id
/// - `u16` role_code
/// - `u32` flags
/// - `u32` actions
/// - `f64 x0, y0, x1, y1` (only if `FLAG_HAS_BOUNDS` is set; logical document coordinates)
/// - `f64 a, b, c, d, e, f` (only if `FLAG_HAS_TRANSFORM` is set; affine matrix coefficients)
/// - `u16` label_len + UTF-8 bytes
/// - `u16` value_len + UTF-8 bytes (omitted for `PasswordInput`)
/// - `u16` description_len + UTF-8 bytes
/// - `u32` child_count + `child_count * u64` child IDs
pub fn encode_tree_update(update: &TreeUpdate) -> Result<Vec<u8>, AccessibilityProtocolError> {
    if update.nodes.len() > MAX_PROTOCOL_NODES {
        return Err(AccessibilityProtocolError::TooManyNodes);
    }
    let mut out = Vec::with_capacity(28 + update.nodes.len() * 64);
    push_bytes(&mut out, &ACCESSIBILITY_PROTOCOL_VERSION.to_be_bytes())?;
    let (has_tree, header_root_id) = match &update.tree {
        Some(tree) => (1u8, tree.root.0),
        None => (0u8, 0u64),
    };
    push_bytes(&mut out, &[has_tree])?;
    push_bytes(&mut out, &header_root_id.to_be_bytes())?;
    push_bytes(&mut out, &update.focus.0.to_be_bytes())?;
    push_bytes(&mut out, &(update.nodes.len() as u32).to_be_bytes())?;
    push_bytes(&mut out, &[0u8; 3])?;

    for (id, node) in &update.nodes {
        push_bytes(&mut out, &id.0.to_be_bytes())?;
        push_bytes(&mut out, &role_code(node.role()).to_be_bytes())?;
        let flags = node_flags(node);
        push_bytes(&mut out, &flags.to_be_bytes())?;
        push_bytes(&mut out, &node_actions(node).to_be_bytes())?;
        if let Some(rect) = node.bounds() {
            if !rect.x0.is_finite()
                || !rect.y0.is_finite()
                || !rect.x1.is_finite()
                || !rect.y1.is_finite()
            {
                return Err(AccessibilityProtocolError::NonFiniteBounds);
            }
            push_bytes(&mut out, &rect.x0.to_be_bytes())?;
            push_bytes(&mut out, &rect.y0.to_be_bytes())?;
            push_bytes(&mut out, &rect.x1.to_be_bytes())?;
            push_bytes(&mut out, &rect.y1.to_be_bytes())?;
        }
        if let Some(transform) = node.transform() {
            let coeffs = transform.as_coeffs();
            if !coeffs.iter().all(|v| v.is_finite()) {
                return Err(AccessibilityProtocolError::NonFiniteBounds);
            }
            for coeff in coeffs {
                push_bytes(&mut out, &coeff.to_be_bytes())?;
            }
        }
        push_str(&mut out, node.label())?;
        // Never export PasswordInput values across the native bridge.
        let value = if node.role() == AxRole::PasswordInput {
            None
        } else {
            node.value()
        };
        push_str(&mut out, value)?;
        push_str(&mut out, node.description())?;
        let children = node.children();
        if children.len() > MAX_PROTOCOL_CHILDREN {
            return Err(AccessibilityProtocolError::TooManyChildren);
        }
        push_bytes(&mut out, &(children.len() as u32).to_be_bytes())?;
        for child in children {
            push_bytes(&mut out, &child.0.to_be_bytes())?;
        }
    }
    Ok(out)
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> Result<&'a [u8], AccessibilityProtocolError> {
    if len > input.len() {
        return Err(AccessibilityProtocolError::MalformedPacket);
    }
    let (head, rest) = input.split_at(len);
    *input = rest;
    Ok(head)
}

/// Decode a bounded big-endian v1 `ActionRequest` packet sent from Android
/// (`AccessibilityNodeProvider.performAction`) or iOS (`UIAccessibility`).
///
/// Format:
/// - `u32` version (`1`)
/// - `u8` action_kind: `1` = Click, `2` = Focus, `3` = ScrollIntoView, `4` = SetValue
/// - `u64` target_node_id
/// - For `SetValue` only: `u16` text_len (<= 16 KiB) + UTF-8 bytes
pub fn decode_action_request(bytes: &[u8]) -> Result<ActionRequest, AccessibilityProtocolError> {
    if bytes.len() > 15 + MAX_PROTOCOL_STRING_BYTES {
        return Err(AccessibilityProtocolError::PacketTooLarge);
    }
    let mut input = bytes;
    let version = u32::from_be_bytes(take(&mut input, 4)?.try_into().expect("u32"));
    if version != ACCESSIBILITY_PROTOCOL_VERSION {
        return Err(AccessibilityProtocolError::UnsupportedVersion);
    }
    let kind = take(&mut input, 1)?[0];
    let target = AxId(u64::from_be_bytes(
        take(&mut input, 8)?.try_into().expect("u64"),
    ));
    let (action, data) = match kind {
        1 => (AxAction::Click, None),
        2 => (AxAction::Focus, None),
        3 => (AxAction::ScrollIntoView, None),
        4 => {
            let len = u16::from_be_bytes(take(&mut input, 2)?.try_into().expect("u16")) as usize;
            if len > MAX_PROTOCOL_STRING_BYTES {
                return Err(AccessibilityProtocolError::StringTooLong);
            }
            let text = std::str::from_utf8(take(&mut input, len)?)
                .map_err(|_| AccessibilityProtocolError::MalformedPacket)?;
            (AxAction::SetValue, Some(ActionData::Value(text.into())))
        }
        _ => return Err(AccessibilityProtocolError::UnsupportedAction),
    };
    if !input.is_empty() {
        return Err(AccessibilityProtocolError::MalformedPacket);
    }
    Ok(ActionRequest {
        action,
        target_tree: ::accesskit::TreeId::ROOT,
        target_node: target,
        data,
    })
}

/// Safe-JNI Android accessibility host connecting `glory-apace` to an
/// application-owned protocol-v1 Java `GloryAccessibilityHost`
/// (`AccessibilityNodeProvider`). Zero `unsafe`, no global Activity.
#[cfg(target_os = "android")]
pub struct AndroidAccessibilityHost {
    vm: jni::JavaVM,
    host: jni::objects::Global<jni::objects::JObject<'static>>,
    handle: std::sync::Mutex<Option<MobileAccessibilityHandle>>,
}

#[cfg(target_os = "android")]
impl AndroidAccessibilityHost {
    pub fn new(
        env: &mut jni::Env<'_>,
        host: jni::objects::JObject<'_>,
    ) -> Result<Self, AccessibilityProtocolError> {
        use jni::{jni_sig, jni_str};
        if host.is_null() {
            return Err(AccessibilityProtocolError::MalformedPacket);
        }
        let version = env
            .call_method(&host, jni_str!("protocolVersion"), jni_sig!(() -> i64), &[])
            .and_then(|v| v.j());
        if version.is_err() {
            env.exception_clear();
        }
        if version.map_err(|_| AccessibilityProtocolError::UnsupportedVersion)? != 1 {
            return Err(AccessibilityProtocolError::UnsupportedVersion);
        }
        let claimed = env
            .call_method(&host, jni_str!("claim"), jni_sig!(() -> bool), &[])
            .and_then(|v| v.z());
        if claimed.is_err() {
            env.exception_clear();
        }
        if !claimed.map_err(|_| AccessibilityProtocolError::MalformedPacket)? {
            return Err(AccessibilityProtocolError::MalformedPacket);
        }
        Ok(Self {
            vm: env
                .get_java_vm()
                .map_err(|_| AccessibilityProtocolError::MalformedPacket)?,
            host: env
                .new_global_ref(host)
                .map_err(|_| AccessibilityProtocolError::MalformedPacket)?,
            handle: std::sync::Mutex::new(None),
        })
    }

    fn call<T>(
        &self,
        f: impl FnOnce(
            &mut jni::Env<'_>,
            &jni::objects::Global<jni::objects::JObject<'static>>,
        ) -> jni::errors::Result<T>,
    ) -> Option<T> {
        self.vm
            .attach_current_thread(|env| {
                let result = f(env, &self.host);
                if result.is_err() {
                    env.exception_clear();
                }
                result
            })
            .ok()
    }

    /// Poll pending assistive-technology events from the Java host (activation,
    /// deactivation, or bounded v1 `ActionRequest` packets) and enqueue them
    /// onto the UI loop. Safe to call from any thread.
    pub fn drain_events(&self) {
        use jni::objects::JByteArray;
        use jni::{jni_sig, jni_str};
        let Some(handle) = self.handle.lock().ok().and_then(|g| g.clone()) else {
            return;
        };
        for _ in 0..32 {
            let next = self.call(|env, host| {
                let obj = env
                    .call_method(host, jni_str!("pollEvent"), jni_sig!(() -> [i8]), &[])?
                    .l()?;
                let arr = JByteArray::cast_local(env, obj)?;
                if arr.is_null() {
                    return Ok(None);
                }
                let len = arr.len(env)?;
                if len > 15 + MAX_PROTOCOL_STRING_BYTES {
                    return Ok(None);
                }
                Ok(Some(env.convert_byte_array(&arr)?))
            });
            let Some(Some(bytes)) = next else {
                break;
            };
            if bytes.len() == 1 {
                match bytes[0] {
                    1 => handle.request_initial_tree(),
                    2 => handle.deactivate(),
                    _ => {}
                }
            } else if let Ok(request) = decode_action_request(&bytes) {
                handle.request_action(request);
            }
        }
    }
}

#[cfg(target_os = "android")]
impl MobileAccessibilityHost for AndroidAccessibilityHost {
    fn attach(&self, handle: MobileAccessibilityHandle) {
        if let Ok(mut slot) = self.handle.lock() {
            *slot = Some(handle);
        }
    }

    fn update(&self, update: TreeUpdate) -> bool {
        use jni::objects::JValue;
        use jni::{jni_sig, jni_str};
        let Ok(packet) = encode_tree_update(&update) else {
            return false;
        };
        self.call(|env, host| {
            let bytes = env.byte_array_from_slice(&packet)?;
            env.call_method(
                host,
                jni_str!("applyUpdate"),
                jni_sig!(([i8]) -> bool),
                &[JValue::Object(bytes.as_ref())],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn set_focus(&self, focused: bool) {
        use jni::objects::JValue;
        use jni::{jni_sig, jni_str};
        let _ = self.call(|env, host| {
            env.call_method(
                host,
                jni_str!("setFocus"),
                jni_sig!((bool) -> ()),
                &[JValue::Bool(focused)],
            )?;
            Ok(())
        });
    }

    fn set_window_bounds(&self, _outer: Rect, inner: Rect) {
        use jni::objects::JValue;
        use jni::{jni_sig, jni_str};
        let _ = self.call(|env, host| {
            env.call_method(
                host,
                jni_str!("setBounds"),
                jni_sig!((f64, f64, f64, f64) -> ()),
                &[
                    JValue::Double(inner.x0),
                    JValue::Double(inner.y0),
                    JValue::Double(inner.x1),
                    JValue::Double(inner.y1),
                ],
            )?;
            Ok(())
        });
    }

    fn detach(&self) {
        use jni::{jni_sig, jni_str};
        if let Ok(mut slot) = self.handle.lock() {
            *slot = None;
        }
        let _ = self.call(|env, host| {
            env.call_method(host, jni_str!("close"), jni_sig!(() -> ()), &[])?;
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use ::accesskit::{Affine, TreeId, TreeInfo};

    use super::*;

    #[test]
    fn host_belongs_to_first_app_even_when_windows_arrive_in_reverse_order() {
        struct Host;
        impl MobileAccessibilityHost for Host {
            fn attach(&self, _: MobileAccessibilityHandle) {}
            fn update(&self, _: TreeUpdate) -> bool {
                true
            }
        }
        let first = WindowApp::new();
        let second = WindowApp::new();
        let a = first.app.runtime().id();
        let b = second.app.runtime().id();
        let mut registration = Registration::default();
        registration.register(a);
        registration.register(b);
        registration.host = Some(Arc::new(Host));
        assert!(registration.take_for(b).is_none());
        assert!(registration.take_for(a).is_some());
        assert!(registration.take_for(a).is_none());
        assert!(registration.take_for(b).is_none());
    }

    #[test]
    fn transient_failure_gets_a_full_retry_without_a_document_change() {
        let mut d = Delivery::default();
        assert!(d.should_send(1, "Title"));
        d.record(1, "Title".into(), true);
        assert!(d.incremental);
        assert!(!d.should_send(1, "Title"));
        d.record(2, "Title".into(), false);
        assert!(d.should_send(2, "Title"));
        assert!(!d.incremental);
        d.record(2, "Title".into(), true);
        assert!(d.incremental);
        assert!(!d.should_send(2, "Title"));
    }

    #[test]
    fn persistent_failure_stops_until_title_or_revision_changes() {
        let mut d = Delivery::default();
        d.record(1, "Title".into(), false);
        d.record(1, "Title".into(), false);
        assert!(!d.should_send(1, "Title"));
        assert!(!d.incremental);
        assert!(d.should_send(1, "New"));
        d.record(1, "New".into(), false);
        assert!(d.retry_pending);
        d.record(2, "New".into(), false);
        assert!(d.retry_pending);
        d.record(2, "New".into(), false);
        assert!(!d.should_send(2, "New"));
    }

    #[test]
    fn tree_update_protocol_encodes_bounds_flags_actions_and_omits_password_values() {
        let mut root = Node::new(AxRole::Window);
        root.set_label("Counter");
        root.set_children(vec![AxId(1), AxId(2)]);

        let mut button = Node::new(AxRole::Button);
        button.set_label("Increment");
        button.set_bounds(Rect::new(10.0, 20.0, 110.0, 60.0));
        button.add_action(AxAction::Click);
        button.add_action(AxAction::Focus);

        let mut password = Node::new(AxRole::PasswordInput);
        password.set_label("PIN");
        password.set_value("secret-1234");
        password.set_toggled(Toggled::Mixed);
        password.add_action(AxAction::SetValue);

        let update = TreeUpdate {
            nodes: vec![(AxId(0), root), (AxId(1), button), (AxId(2), password)],
            tree: Some(TreeInfo::new(AxId(0))),
            tree_id: TreeId::ROOT,
            focus: AxId(1),
        };
        let packet = encode_tree_update(&update).unwrap();
        assert_eq!(&packet[0..4], &1u32.to_be_bytes());
        assert_eq!(packet[4], 1); // has_tree
        assert_eq!(&packet[5..13], &0u64.to_be_bytes()); // root_id
        assert_eq!(&packet[13..21], &1u64.to_be_bytes()); // focus_id
        assert_eq!(&packet[21..25], &3u32.to_be_bytes()); // node_count
        // Password value must never appear anywhere in the encoded packet.
        assert!(
            !packet
                .windows(b"secret-1234".len())
                .any(|w| w == b"secret-1234")
        );
    }

    #[test]
    fn tree_update_protocol_encodes_root_affine_transform_and_logical_child_bounds() {
        let mut root = Node::new(AxRole::Window);
        root.set_transform(Affine::new([2.5, 0.0, 0.0, 2.5, 12.0, 48.0]));
        root.set_children(vec![AxId(1)]);

        let mut button = Node::new(AxRole::Button);
        button.set_bounds(Rect::new(10.0, 20.0, 110.0, 60.0));

        let update = TreeUpdate {
            nodes: vec![(AxId(0), root), (AxId(1), button)],
            tree: Some(TreeInfo::new(AxId(0))),
            tree_id: TreeId::ROOT,
            focus: AxId(1),
        };
        let packet = encode_tree_update(&update).unwrap();
        let read_u32 = |off: usize| u32::from_be_bytes(packet[off..off + 4].try_into().unwrap());
        let read_f64 = |off: usize| f64::from_be_bytes(packet[off..off + 8].try_into().unwrap());
        // Header (28) + Root node id(8)+role(2) = 38 -> flags at 38, transform at 28+18=46 (48
        // bytes).
        assert_ne!(read_u32(38) & FLAG_HAS_TRANSFORM, 0);
        assert_eq!(read_f64(46), 2.5);
        assert_eq!(read_f64(70), 2.5);
        assert_eq!(read_f64(78), 12.0);
        assert_eq!(read_f64(86), 48.0);
        // Root node ends at 28 + 18 + 48 + 6 + 4 + 8 = 112; button bounds start at 112 + 18 = 130.
        assert_eq!(read_f64(130), 10.0);
        assert_eq!(read_f64(138), 20.0);
        assert_eq!(read_f64(146), 110.0);
        assert_eq!(read_f64(154), 60.0);
    }

    #[test]
    fn tree_update_protocol_rejects_non_finite_bounds_and_oversized_strings() {
        let mut bad = Node::new(AxRole::Button);
        bad.set_bounds(Rect::new(f64::NAN, 0.0, 10.0, 10.0));
        let update = TreeUpdate {
            nodes: vec![(AxId(1), bad)],
            tree: None,
            tree_id: TreeId::ROOT,
            focus: AxId(0),
        };
        assert_eq!(
            encode_tree_update(&update),
            Err(AccessibilityProtocolError::NonFiniteBounds)
        );

        let mut huge = Node::new(AxRole::Label);
        huge.set_label("a".repeat(MAX_PROTOCOL_STRING_BYTES + 1));
        let update = TreeUpdate {
            nodes: vec![(AxId(1), huge)],
            tree: None,
            tree_id: TreeId::ROOT,
            focus: AxId(0),
        };
        assert_eq!(
            encode_tree_update(&update),
            Err(AccessibilityProtocolError::StringTooLong)
        );
    }

    #[test]
    fn action_request_protocol_decodes_valid_requests_and_rejects_malformed_ones() {
        let mut click = Vec::new();
        click.extend(1u32.to_be_bytes());
        click.push(1);
        click.extend(42u64.to_be_bytes());
        let req = decode_action_request(&click).unwrap();
        assert_eq!(req.action, AxAction::Click);
        assert_eq!(req.target_node, AxId(42));
        assert_eq!(req.data, None);

        let mut set_val = Vec::new();
        set_val.extend(1u32.to_be_bytes());
        set_val.push(4);
        set_val.extend(7u64.to_be_bytes());
        set_val.extend(5u16.to_be_bytes());
        set_val.extend(b"hello");
        let req = decode_action_request(&set_val).unwrap();
        assert_eq!(req.action, AxAction::SetValue);
        assert_eq!(req.target_node, AxId(7));
        assert_eq!(req.data, Some(ActionData::Value("hello".into())));

        // Bad version
        let mut bad_ver = click.clone();
        bad_ver[3] = 2;
        assert_eq!(
            decode_action_request(&bad_ver),
            Err(AccessibilityProtocolError::UnsupportedVersion)
        );

        // Trailing bytes rejected
        let mut trailing = click.clone();
        trailing.push(0);
        assert_eq!(
            decode_action_request(&trailing),
            Err(AccessibilityProtocolError::MalformedPacket)
        );

        // Unknown action kind rejected
        let mut bad_action = click.clone();
        bad_action[4] = 99;
        assert_eq!(
            decode_action_request(&bad_action),
            Err(AccessibilityProtocolError::UnsupportedAction)
        );
    }
}
