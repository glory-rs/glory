//! Common HTML lowering. No UI/core runtime, DOM, HTTP or window dependencies.
pub mod display;
mod graphic;
mod mapping;
mod patch;
mod plan;
#[cfg(test)]
mod rich_tests;
/// Experimental sparse HTML display declarations, independent of semantic nodes.
pub mod template;
pub mod view;
pub use plan::PlanShape;
#[cfg(test)]
mod anchor_tests;
#[cfg(test)]
mod choice_tests;
#[cfg(test)]
mod collapse_tests;
#[cfg(test)]
mod context_menu_tests;
#[cfg(test)]
mod drag_capture_tests;
#[cfg(test)]
mod environment_tests;
#[cfg(test)]
mod focus_scope_tests;
#[cfg(test)]
mod menubar_tests;
#[cfg(test)]
mod patch_tests;
#[cfg(test)]
mod placeholder_tests;
#[cfg(test)]
mod presence_tests;
mod semantics;
#[cfg(test)]
mod semantics_tests;

#[cfg(test)]
mod role_tests;
mod serialize;
#[cfg(feature = "css")]
mod sheets;
mod styles;
#[cfg(test)]
mod tags_tests;
#[cfg(test)]
mod translation_tests;
use std::collections::{BTreeMap, HashMap};

use glory_render::memory::{Memory, Subtree};
use glory_render::{Error, Mutation, NodeId, Receipt, Render, RuntimeId};
#[cfg(feature = "css")]
pub use glory_style::Sheet;
pub use mapping::{preflight, shape, shape_in};
#[doc(hidden)]
pub use serialize::serialize_with_shapes;
pub use serialize::{escape, rich_document, select_options, serialize, write_escaped};
#[cfg(feature = "css")]
pub use sheets::sheet;
pub use styles::style;
pub const FORMAT_VERSION: u32 = 19;
/// Namespace is determined solely by the mapper's finite element vocabulary.
pub fn element_namespace(tag: &str) -> &'static str {
    if matches!(tag, "svg" | "path") {
        "http://www.w3.org/2000/svg"
    } else {
        "http://www.w3.org/1999/xhtml"
    }
}

pub const BASE_CSS: &str = concat!(
    "[data-gly-kind=graphic]>path:not([data-gly-path-transition]){transition:none}",
    "[data-gly-path-transition]{transition-property:d;transition-timing-function:linear}",
    "@media(prefers-reduced-motion:reduce){[data-gly-path-transition]{transition:none!important}}",
    "@keyframes gly-rotate{from{transform:rotate(0deg)}to{transform:rotate(360deg)}}",
    "[data-gly-rotate]{animation-name:gly-rotate;animation-timing-function:linear;animation-iteration-count:infinite;transform-box:view-box;transform-origin:50% 50%}",
    "@media(prefers-reduced-motion:reduce){[data-gly-rotate]{animation-name:none;transform:none}}",
    "@keyframes gly-pulse{0%,100%{opacity:.25}50%{opacity:1}}",
    "[data-gly-pulse]{animation-name:gly-pulse;animation-timing-function:linear;animation-iteration-count:infinite}",
    "@media(prefers-reduced-motion:reduce){[data-gly-pulse]{animation-name:none;opacity:1}}",
    "[data-gly-swipe-axis=horizontal]{touch-action:pan-y pinch-zoom;user-select:none}[data-gly-swipe-axis=vertical]{touch-action:pan-x pinch-zoom;user-select:none}",
    "[data-gly-splitter],[data-gly-slider],[data-gly-sheet-grip],[data-gly-drag-capture]{touch-action:none}",
    "[data-gly-splitter]{user-select:none}",
    "[data-gly-sheet][data-gly-layer=left],[data-gly-sheet][data-gly-layer=right]{width:var(--gly-sheet-extent,100vw)!important;min-width:0!important;max-width:100vw!important}",
    "[data-gly-sheet][data-gly-layer=top],[data-gly-sheet][data-gly-layer=bottom]{height:var(--gly-sheet-extent,100dvh)!important;min-height:0!important;max-height:100dvh!important}",
    "[data-gly-sheet][data-gly-layer=left]{left:var(--gly-sheet-x,0px);top:var(--gly-sheet-y,0px);height:var(--gly-sheet-height,100dvh)!important}",
    "[data-gly-sheet][data-gly-layer=right]{left:calc(var(--gly-sheet-x,0px) + var(--gly-sheet-width,100vw) - var(--gly-sheet-extent,100vw));right:auto;top:var(--gly-sheet-y,0px);height:var(--gly-sheet-height,100dvh)!important}",
    "[data-gly-sheet][data-gly-layer=top]{left:var(--gly-sheet-x,0px);top:var(--gly-sheet-y,0px);width:var(--gly-sheet-width,100vw)!important}",
    "[data-gly-sheet][data-gly-layer=bottom]{left:var(--gly-sheet-x,0px);top:calc(var(--gly-sheet-y,0px) + var(--gly-sheet-height,100dvh) - var(--gly-sheet-extent,100dvh));bottom:auto;width:var(--gly-sheet-width,100vw)!important}",
    "[data-gly-sheet]{transition:width var(--gly-sheet-settle,0ms) ease-out,height var(--gly-sheet-settle,0ms) ease-out,left var(--gly-sheet-settle,0ms) ease-out,top var(--gly-sheet-settle,0ms) ease-out}",
    "@media(prefers-reduced-motion:reduce){[data-gly-sheet]{transition:none}}",
    "[data-gly-sheet-grip]{position:absolute;z-index:1}",
    "[data-gly-sheet][data-gly-layer=bottom]>[data-gly-sheet-grip]{left:0;right:0;top:0;height:24px}",
    "[data-gly-sheet][data-gly-layer=top]>[data-gly-sheet-grip]{left:0;right:0;bottom:0;height:24px}",
    "[data-gly-sheet][data-gly-layer=left]>[data-gly-sheet-grip]{right:0;top:0;bottom:0;width:24px}",
    "[data-gly-sheet][data-gly-layer=right]>[data-gly-sheet-grip]{left:0;top:0;bottom:0;width:24px}",
    "[data-gly-sheet][data-gly-layer=left]>[data-gly-sheet-grip]>*,[data-gly-sheet][data-gly-layer=right]>[data-gly-sheet-grip]>*{width:4px!important;height:48px!important}",
    "[data-gly-layer]:not(:popover-open){display:none!important}",
    "[data-gly-layer]{position:fixed;inset:auto;margin:0;max-width:calc(100vw - 24px);max-height:calc(100dvh - 24px);overflow:auto;overscroll-behavior:contain}",
    "[data-gly-anchor-match-width]{width:var(--gly-anchor-width)!important}",
    "[data-gly-anchor-arrow]{overflow:visible}",
    "[data-gly-anchor-arrow]::before{content:\"\";position:absolute;z-index:-1;width:var(--gly-anchor-arrow-size);height:var(--gly-anchor-arrow-size);border-radius:var(--gly-anchor-arrow-radius);background:inherit;border:inherit;transform:rotate(45deg);box-sizing:border-box}",
    "[data-gly-anchor-arrow][data-gly-anchor-resolved=bottom]::before{left:calc(var(--gly-anchor-arrow-cross) - var(--gly-anchor-arrow-size)/2);top:calc(var(--gly-anchor-arrow-size)/-2)}",
    "[data-gly-anchor-arrow][data-gly-anchor-resolved=top]::before{left:calc(var(--gly-anchor-arrow-cross) - var(--gly-anchor-arrow-size)/2);bottom:calc(var(--gly-anchor-arrow-size)/-2)}",
    "[data-gly-anchor-arrow][data-gly-anchor-resolved=right]::before{top:calc(var(--gly-anchor-arrow-cross) - var(--gly-anchor-arrow-size)/2);left:calc(var(--gly-anchor-arrow-size)/-2)}",
    "[data-gly-anchor-arrow][data-gly-anchor-resolved=left]::before{top:calc(var(--gly-anchor-arrow-cross) - var(--gly-anchor-arrow-size)/2);right:calc(var(--gly-anchor-arrow-size)/-2)}",
    "[data-gly-drag-preview]{position:fixed;top:0;left:0;z-index:2147483647;pointer-events:none;user-select:none;",
    "max-width:min(220px,calc(100vw - 16px));padding:6px 12px;border-radius:8px;",
    "border:1px solid var(--gly-drag-preview-line,GrayText);background:var(--gly-drag-preview-bg,Canvas);",
    "color:var(--gly-drag-preview-text,CanvasText);box-shadow:0 6px 18px #0004;",
    "text-overflow:ellipsis;white-space:nowrap;overflow:hidden}",
    "[data-gly-layer=center]{top:50%;left:50%;transform:translate(-50%,-50%)}",
    "[data-gly-layer=left]{left:0;top:0;height:100dvh;max-height:100dvh}",
    "[data-gly-layer=right]{right:0;top:0;height:100dvh;max-height:100dvh}",
    "[data-gly-layer=top]{left:0;top:0;width:100vw;max-width:100vw}",
    "[data-gly-layer=bottom]{left:0;bottom:0;width:100vw;max-width:100vw}",
    "[data-gly-layer=anchor],[data-gly-layer=context-point],[data-gly-layer=viewport]{left:var(--gly-layer-x,12px);top:var(--gly-layer-y,12px)}",
    "[data-gly-layer][aria-modal=true]::backdrop{background:rgba(0,0,0,.35)}",
    "[data-gly-hidden]:not([data-gly-collapse]):not([data-gly-presence]){display:none!important}",
    "[data-gly-presence]{--gly-presence-transform:translate(attr(data-gly-presence-x type(<length>),0px),attr(data-gly-presence-y type(<length>),0px)) scale(attr(data-gly-presence-scale-x type(<number>),1),attr(data-gly-presence-scale-y type(<number>),1)) rotate(attr(data-gly-presence-rotate type(<angle>),0deg)) skew(attr(data-gly-presence-skew-x type(<angle>),0deg),attr(data-gly-presence-skew-y type(<angle>),0deg));opacity:1;transform:none;transform-origin:attr(data-gly-presence-origin-x type(<percentage>),50%) attr(data-gly-presence-origin-y type(<percentage>),50%);transition:opacity attr(data-gly-presence-duration type(<time>),0ms) ease attr(data-gly-presence-delay type(<time>),0ms),transform attr(data-gly-presence-duration type(<time>),0ms) ease attr(data-gly-presence-delay type(<time>),0ms),display attr(data-gly-presence-duration type(<time>),0ms) allow-discrete attr(data-gly-presence-delay type(<time>),0ms)}",
    "[data-gly-presence-timing=linear]{transition-timing-function:linear}[data-gly-presence-timing=ease-in]{transition-timing-function:ease-in}[data-gly-presence-timing=ease-out]{transition-timing-function:ease-out}[data-gly-presence-timing=ease-in-out]{transition-timing-function:ease-in-out}",
    "[data-gly-presence=closed]{display:none;opacity:attr(data-gly-presence-opacity type(<number>),0);transform:var(--gly-presence-transform);pointer-events:none}",
    "@starting-style{[data-gly-presence=open][data-gly-presence-appear],[data-gly-presence=open]:not([data-gly-presence-revision=\"0\"]){opacity:attr(data-gly-presence-opacity type(<number>),0);transform:var(--gly-presence-transform)}}",
    "[data-gly-presence-settled],[data-gly-presence-duration=\"0ms\"],[data-gly-presence-effect=none],[data-gly-app][data-gly-presence-static] [data-gly-presence]{transition:none!important}",
    "@media(prefers-reduced-motion:reduce){[data-gly-presence]{transition:none!important}}",
    "[data-gly-collapse]{interpolate-size:allow-keywords;overflow:hidden!important;transition:height attr(data-gly-collapse-duration type(<time>),0ms) linear}",
    "[data-gly-collapse=open]{height:auto!important}",
    "[data-gly-collapse=closed]{height:0!important}",
    "[data-gly-collapse-duration=\"0ms\"]{transition:none}",
    "@media(prefers-reduced-motion:reduce){[data-gly-collapse]{transition:none!important}}",
    "[data-gly-app][data-gly-collapse-static] [data-gly-collapse]{transition:none!important}",
    "[data-gly-kind]{box-sizing:border-box}[data-gly-kind=text]{margin:0;font:inherit}",
    "[data-gly-kind=select],[data-gly-kind=button],[data-gly-kind=file],[data-gly-kind=input],[data-gly-kind=check] input{font:inherit}",
    "[data-gly-virtual=surface]:not([data-gly-live]){height:auto!important;overflow:visible!important}",
    "[data-gly-virtual=row]:not([data-gly-live]){display:flow-root!important;position:relative!important;top:auto!important;left:auto!important}",
);

/// HTML parsing canonicalizes CR/CRLF and NUL. DOM creation must do so too.
pub fn normalize(value: &str) -> String {
    glory_render::normalize_text(value, true).into_owned()
}

/// Escape already serialized JSON for an HTML script raw-text body. HTML
/// entity escaping is wrong here: script text does not decode &quot;/&lt;.
pub fn escape_script_data(json: &str) -> String {
    let mut escaped = String::with_capacity(json.len());
    write_script_data(json, &mut escaped).expect("String writes are infallible");
    escaped
}

pub fn write_script_data(json: &str, escaped: &mut impl std::fmt::Write) -> std::fmt::Result {
    for ch in json.chars() {
        match ch {
            '<' => escaped.write_str("\\u003c"),
            '>' => escaped.write_str("\\u003e"),
            '&' => escaped.write_str("\\u0026"),
            '\u{2028}' => escaped.write_str("\\u2028"),
            '\u{2029}' => escaped.write_str("\\u2029"),
            _ => escaped.write_char(ch),
        }?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    Main,
    Control,
    Content,
    Picker,
}
impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Control => "control",
            Self::Content => "content",
            Self::Picker => "picker",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Property {
    Text(String),
    Bool(bool),
    SelectedKeys(Vec<String>),
    RichDocument(std::sync::Arc<glory_render::RichDocument>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Element {
        tag: &'static str,
        attributes: BTreeMap<&'static str, String>,
        properties: BTreeMap<&'static str, Property>,
    },
    Text(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub part: Part,
    pub parent: Option<Part>,
    pub kind: Kind,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditKind {
    #[default]
    None,
    Text,
    Check,
    Select,
    Rich,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOptions {
    pub entries: std::sync::Arc<Vec<glory_render::SelectEntry>>,
    /// Single controls always own one private, disabled empty-selection option.
    pub placeholder: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub display: Option<display::Placement>,
    /// Empty pieces describe a comment-delimited Group, not an element.
    pub pieces: Vec<Piece>,
    pub select_options: Option<SelectOptions>,
    pub children: Option<Part>,
    pub control: Option<Part>,
    pub edit: EditKind,
    pub revision: u64,
    pub prevent_activate_default: bool,
}
impl Shape {
    /// The physical range root may differ from the semantic main/control node.
    /// Groups have comment boundaries and therefore no physical root part.
    pub fn root_part(&self) -> Result<Part, Error> {
        let mut seen = std::collections::BTreeSet::new();
        let mut root = None;
        for piece in &self.pieces {
            if !seen.insert(piece.part) {
                return Err(Error::InvalidProps("duplicate HTML part"));
            }
            match piece.parent {
                Some(parent) if parent == piece.part || !seen.contains(&parent) => {
                    return Err(Error::InvalidProps("HTML part parent order"));
                }
                None if root.replace(piece.part).is_some() => {
                    return Err(Error::InvalidProps("multiple HTML part roots"));
                }
                _ => {}
            }
        }
        if !seen.contains(&Part::Main)
            || self.control.is_some_and(|part| !seen.contains(&part))
            || self.children.is_some_and(|part| !seen.contains(&part))
        {
            return Err(Error::InvalidProps("missing HTML part"));
        }
        root.ok_or(Error::Unsupported("Group has no physical root part"))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Revision(u64),
    Attribute {
        part: Part,
        name: &'static str,
        value: Option<String>,
    },
    Property {
        part: Part,
        name: &'static str,
        value: Property,
    },
    Text {
        part: Part,
        value: String,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Create {
        id: NodeId,
        key: u64,
        shape: Shape,
    },
    Patch {
        id: NodeId,
        edits: Vec<Edit>,
    },
    Place {
        id: NodeId,
        parent: Option<NodeId>,
        before: Option<NodeId>,
    },
    Suspend {
        id: NodeId,
    },
    Dispose {
        id: NodeId,
        subtree: Vec<NodeId>,
    },
}
pub trait Sink {
    fn apply(&mut self, op: Op) -> Result<(), Error>;
    /// Opt in to updating an existing inline flex-grow declaration alone.
    fn supports_flex_grow_patch(&self) -> bool {
        false
    }
    fn set_flex_grow(&mut self, _id: NodeId, _value: f64) -> Result<(), Error> {
        Err(Error::Unsupported("incremental flex-grow"))
    }
    /// A detached semantic construction unit. Hosts without subtree cloning
    /// expand it into their existing finite operations; stream v3 stays intact.
    fn create_plan(
        &mut self,
        plan: &glory_render::Plan,
        ids: &[NodeId],
        keys: &[u64],
        shape: &PlanShape,
    ) -> Result<(), Error> {
        shape.validate_instance(plan, ids, keys)?;
        for (index, node) in shape.shapes.iter().enumerate() {
            self.apply(Op::Create {
                id: ids[index],
                key: keys[index],
                shape: node.clone(),
            })?;
            if let Some(parent) = shape.parents[index] {
                self.apply(Op::Place {
                    id: ids[index],
                    parent: Some(ids[parent]),
                    before: None,
                })?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTag {
    Span,
    Code,
    Kbd,
    Mark,
    P,
    H1,
    H2,
    H3,
    H4,
    H5,
    H6,
}
#[derive(Clone, Debug, Default)]
pub struct HtmlTextOptions {
    pub tag: Option<TextTag>,
}
impl HtmlTextOptions {
    pub fn tag(mut self, tag: TextTag) -> Self {
        self.tag = Some(tag);
        self
    }
}
#[derive(Clone, Debug, Default)]
pub struct HtmlEventOptions {
    pub prevent_default: bool,
}
impl HtmlEventOptions {
    pub fn prevent_default(mut self, value: bool) -> Self {
        self.prevent_default = value;
        self
    }
}

pub struct Mapper {
    tree: Memory,
    keys: HashMap<NodeId, u64>,
    next_key: u64,
    receipt: Receipt,
    plans: plan::Plans,
}
mod submission;
pub use submission::{PreparedOp, Submission};
fn active_before(tree: &Memory, mut cursor: Option<NodeId>) -> Option<NodeId> {
    while let Some(id) = cursor {
        if !tree.node(id).expect("sibling").suspended {
            return Some(id);
        }
        cursor = tree.next_sibling(id).expect("sibling");
    }
    None
}

impl Mapper {
    pub fn new(runtime: RuntimeId) -> Self {
        Self {
            tree: Memory::new(runtime),
            keys: HashMap::new(),
            next_key: 0,
            receipt: Receipt::default(),
            plans: plan::Plans::default(),
        }
    }
    pub fn tree(&self) -> &Memory {
        &self.tree
    }
    pub fn requests(&mut self) -> glory_render::memory::Requests<'_> {
        self.tree.requests()
    }
    pub fn key(&self, id: NodeId) -> Option<u64> {
        self.keys.get(&id).copied()
    }
    /// Last successful prefix, including when a later mutation failed.
    pub fn receipt(&self) -> Receipt {
        self.receipt
    }
    pub fn html(&self) -> Result<String, Error> {
        serialize(&self.tree, |id| self.key(id))
    }
    /// Final snapshot keys follow the logical tree, independent of asynchronous
    /// completion/creation order. Hidden/unplaced nodes get unique trailing
    /// keys; only visible tree keys participate in HTML adoption. A streaming
    /// consumer uses the returned pairs to relabel metadata without remounting.
    pub fn canonicalize(&mut self) -> Result<Vec<(u64, u64)>, Error> {
        let mut order = Vec::with_capacity(self.keys.len());
        let mut seen = std::collections::HashSet::new();
        let mut pending: Vec<_> = self.tree.roots().iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            if self.tree.node(id)?.suspended {
                continue;
            }
            if !seen.insert(id) {
                continue;
            }
            order.push(id);
            pending.extend(self.tree.node(id)?.children.iter().rev().copied());
        }
        let mut trailing: Vec<_> = self
            .keys
            .iter()
            .filter(|(id, _)| !seen.contains(id))
            .map(|(id, key)| (*key, *id))
            .collect();
        trailing.sort_by_key(|(key, _)| *key);
        order.extend(trailing.into_iter().map(|(_, id)| id));
        let mut pairs = Vec::with_capacity(order.len());
        for (index, id) in order.into_iter().enumerate() {
            let key = u64::try_from(index)
                .map_err(|_| Error::InvalidProps("HTML key space exhausted"))?;
            let old = self.keys.insert(id, key).expect("live HTML key");
            pairs.push((old, key));
        }
        self.next_key = u64::try_from(self.keys.len())
            .map_err(|_| Error::InvalidProps("HTML key space exhausted"))?;
        Ok(pairs)
    }
    pub fn apply(
        &mut self,
        mutations: &[Mutation],
        sink: &mut impl Sink,
    ) -> Result<Receipt, glory_render::ApplyError> {
        let mut receipt = self.receipt;
        for (index, mutation) in mutations.iter().enumerate() {
            let step = (|| -> Result<(), Error> {
                let op = match mutation {
                    Mutation::CreatePlan { plan, ids } => {
                        preflight_place(&self.tree, Subtree::Plan(plan), None)?;
                        let shape = self.plans.shape(plan)?;
                        let end = self
                            .next_key
                            .checked_add(ids.len() as u64)
                            .ok_or(Error::InvalidProps("HTML key space exhausted"))?;
                        receipt = self.tree.apply(std::slice::from_ref(mutation))?;
                        let keys: Vec<_> = (self.next_key..end).collect();
                        for (id, key) in ids.iter().zip(&keys) {
                            self.keys.insert(*id, *key);
                        }
                        self.next_key = end;
                        sink.create_plan(plan, ids, &keys, &shape)?;
                        self.receipt = receipt;
                        return Ok(());
                    }
                    Mutation::Create { id, node } => {
                        let shape = shape(node.view())?;
                        let key = self.next_key;
                        self.next_key = self
                            .next_key
                            .checked_add(1)
                            .ok_or(Error::InvalidProps("HTML key space exhausted"))?;
                        receipt = self.tree.apply(std::slice::from_ref(mutation))?;
                        self.keys.insert(*id, key);
                        Op::Create {
                            id: *id,
                            key,
                            shape,
                        }
                    }
                    Mutation::Patch { id, patch } => {
                        let descriptor = self.tree.node(*id)?.descriptor.view();
                        preflight(descriptor, Some(patch))?;
                        let prepared = self.tree.prepare_patch(*id, patch)?;
                        if sink.supports_flex_grow_patch()
                            && let Some(grow) =
                                patch::flex_grow(prepared.descriptor(), prepared.previous())
                        {
                            receipt = prepared.commit();
                            sink.set_flex_grow(*id, grow)?;
                            self.receipt = receipt;
                            return Ok(());
                        }
                        let edits = patch::lower(prepared.descriptor(), prepared.previous());
                        receipt = prepared.commit();
                        Op::Patch { id: *id, edits }
                    }
                    Mutation::Place { id, parent, before }
                    | Mutation::Resume { id, parent, before } => {
                        self.tree.validate_placement(
                            *id,
                            *parent,
                            *before,
                            matches!(mutation, Mutation::Resume { .. }),
                        )?;
                        preflight_place(&self.tree, Subtree::Existing(*id), *parent)?;
                        receipt = self.tree.apply(std::slice::from_ref(mutation))?;
                        let before = active_before(&self.tree, *before);
                        Op::Place {
                            id: *id,
                            parent: *parent,
                            before,
                        }
                    }
                    Mutation::Suspend { id } => {
                        receipt = self.tree.apply(std::slice::from_ref(mutation))?;
                        Op::Suspend { id: *id }
                    }
                    Mutation::Dispose { id } => {
                        let (accepted, subtree) = self.tree.dispose(*id)?;
                        receipt = accepted;
                        for id in &subtree {
                            self.keys.remove(id);
                        }
                        Op::Dispose { id: *id, subtree }
                    }
                };
                sink.apply(op)?;
                self.receipt = receipt;
                Ok(())
            })();
            if let Err(error) = step {
                return Err(glory_render::ApplyError::new(error, self.receipt, index));
            }
        }
        Ok(receipt)
    }
}

/// HTML ancestor checks over the supplied staged semantic tree, never a host
/// lookup. New children need no subtree allocation; ordinary list moves only
/// walk ancestors. A button destination additionally examines live descendants.
pub fn preflight_place(
    tree: &Memory,
    child: Subtree<'_>,
    parent: Option<NodeId>,
) -> Result<(), Error> {
    let descriptor = match child {
        Subtree::New(descriptor) => Some(descriptor),
        Subtree::Existing(id) => Some(tree.node(id)?.descriptor.view()),
        _ => None,
    };
    if let Some(parent) = parent
        && let Some(display::Placement::Root(frame)) = tree
            .node(parent)?
            .descriptor
            .view()
            .options
            .get::<display::Placement>()
        && !matches!(descriptor.and_then(|d|d.options.get::<display::Placement>()),Some(display::Placement::Outlet{frame:child_frame,slot}) if std::rc::Rc::ptr_eq(frame,child_frame)&&frame.compiled().slots.get(*slot as usize).is_some_and(|slot|matches!(slot.kind,template::Kind::Children|template::Kind::Range)))
    {
        return Err(Error::InvalidPlacement(
            "display root children require their declared outlet",
        ));
    }
    if let Subtree::Plan(plan) = child
        && plan.nodes().iter().any(|node| {
            node.descriptor
                .view()
                .options
                .get::<display::Placement>()
                .is_some()
        })
    {
        return Err(Error::InvalidProps(
            "display instance state cannot be shared in a static Plan",
        ));
    }
    let mut cursor = parent;
    let mut raw_context = None;
    while let Some(id) = cursor {
        let node = tree.node(id)?;
        let descriptor = node.descriptor.view();
        if let Some(display::Placement::Outlet { frame, slot }) =
            descriptor.options.get::<display::Placement>()
        {
            raw_context = frame.context(*slot);
            break;
        }
        if let Some(tag) = mapping::physical_tag(descriptor)? {
            if let Some(display::Placement::Root(frame)) = match child {
                Subtree::New(descriptor) => descriptor.options.get::<display::Placement>(),
                Subtree::Existing(id) => tree
                    .node(id)?
                    .descriptor
                    .view()
                    .options
                    .get::<display::Placement>(),
                _ => None,
            } && !frame.accepts(tag)
            {
                return Err(Error::InvalidPlacement(
                    "display template physical parent context",
                ));
            }
            break;
        }
        cursor = node.parent;
    }
    if let Some(context) = raw_context {
        let check = |descriptor: glory_render::DescriptorView<'_>| -> Result<(), Error> {
            if let Some(display::Placement::Root(frame)) =
                descriptor.options.get::<display::Placement>()
            {
                if !frame.accepts(context) {
                    return Err(Error::InvalidPlacement(
                        "display template root content context",
                    ));
                }
            } else if let Some(tag) = mapping::physical_tag(descriptor)? {
                let accepted = match context {
                    "table" => matches!(tag, "tbody" | "thead" | "tfoot" | "caption" | "colgroup"),
                    "tbody" => tag == "tr",
                    "tr" => matches!(tag, "td" | "th"),
                    _ => !matches!(tag, "tbody" | "thead" | "tfoot" | "tr" | "td" | "th"),
                };
                if !accepted {
                    return Err(Error::InvalidPlacement("widget root content context"));
                }
            }
            Ok(())
        };
        match child {
            Subtree::New(descriptor) => check(descriptor)?,
            Subtree::Existing(id) => {
                let mut pending = vec![id];
                while let Some(id) = pending.pop() {
                    let node = tree.node(id)?;
                    let descriptor = node.descriptor.view();
                    check(descriptor)?;
                    if mapping::physical_tag(descriptor)?.is_none()
                        && descriptor.options.get::<display::Placement>().is_none()
                    {
                        pending.extend(node.children.iter().copied());
                    }
                }
            }
            Subtree::Plan(plan) => {
                for node in plan.nodes().iter().filter(|node| node.parent.is_none()) {
                    check(node.descriptor.view())?;
                }
            }
        }
    }
    if let Subtree::Existing(id) = child {
        tree.node(id)?;
    }
    let mut cursor = parent;
    let mut button = false;
    while let Some(ancestor) = cursor {
        if matches!(child, Subtree::Existing(id) if ancestor == id) {
            return Err(Error::InvalidPlacement("tree cycle"));
        }
        let node = tree.node(ancestor)?;
        button |= matches!(
            node.descriptor.view().props,
            glory_render::Props::Button(_)
                | glory_render::Props::File(_)
                | glory_render::Props::Link(_)
        );
        cursor = node.parent;
    }
    // Semantic Inline text may explicitly map to <p>. That extension must
    // not bypass the button's phrasing-only content model, including when
    // a previously built Group is moved into a button. Ordinary list moves
    // do not scan their subtree.
    if button || matches!(child, Subtree::Plan(_)) {
        let check = |descriptor: glory_render::DescriptorView<'_>| {
            if let Some(display::Placement::Root(frame)) =
                descriptor.options.get::<display::Placement>()
                && !frame.phrasing()
            {
                return Err(Error::InvalidProps(
                    "interactive widget display content must be text or spans without dynamic outlets",
                ));
            }
            if matches!(descriptor.props, glory_render::Props::Text(_))
                && descriptor
                    .options
                    .get::<HtmlTextOptions>()
                    .is_some_and(|options| options.tag == Some(TextTag::P))
            {
                return Err(Error::InvalidProps(
                    "button text cannot map to an HTML paragraph",
                ));
            }
            Ok(())
        };
        match child {
            Subtree::Plan(plan) => {
                for (index, node) in plan.nodes().iter().enumerate() {
                    let mut ancestor = plan.nodes()[index].parent;
                    let mut in_button = button;
                    while let Some(parent) = ancestor {
                        in_button |= matches!(
                            plan.nodes()[parent].descriptor.view().props,
                            glory_render::Props::Button(_) | glory_render::Props::File(_)
                        );
                        ancestor = plan.nodes()[parent].parent;
                    }
                    if in_button {
                        check(node.descriptor.view())?;
                    }
                }
            }
            Subtree::New(descriptor) => check(descriptor)?,
            Subtree::Existing(id) => {
                let mut pending = vec![id];
                while let Some(id) = pending.pop() {
                    let node = tree.node(id)?;
                    check(node.descriptor.view())?;
                    pending.extend(node.children.iter().copied());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn difference(
    old: &Shape,
    new: &Shape,
    checked_write: bool,
    mode_write: bool,
    select_write: bool,
) -> Result<Vec<Edit>, Error> {
    if old.pieces.len() != new.pieces.len()
        || old.control != new.control
        || old.edit != new.edit
        || old.prevent_activate_default != new.prevent_activate_default
        || old.select_options != new.select_options
    {
        return Err(Error::InvalidProps(
            "HTML structure changes require remount",
        ));
    }
    let mut edits = Vec::new();
    let revision = old.revision != new.revision;
    if revision {
        edits.push(Edit::Revision(new.revision));
    }
    for (old, new) in old.pieces.iter().zip(&new.pieces) {
        if old.part != new.part || old.parent != new.parent {
            return Err(Error::InvalidProps(
                "HTML structure changes require remount",
            ));
        }
        match (&old.kind, &new.kind) {
            (Kind::Text(old), Kind::Text(new_value)) => {
                if old != new_value {
                    edits.push(Edit::Text {
                        part: new.part,
                        value: new_value.clone(),
                    });
                }
            }
            (
                Kind::Element {
                    tag: a,
                    attributes: old,
                    properties: old_props,
                },
                Kind::Element {
                    tag: b,
                    attributes: attrs,
                    properties,
                },
            ) if a == b => {
                for (name, value) in attrs {
                    if old.get(name) != Some(value) || revision && *name == "src" && *a == "img" {
                        edits.push(Edit::Attribute {
                            part: new.part,
                            name,
                            value: Some(value.clone()),
                        });
                    }
                }
                for name in old.keys() {
                    if !attrs.contains_key(name) {
                        edits.push(Edit::Attribute {
                            part: new.part,
                            name,
                            value: None,
                        });
                    }
                }
                for (name, value) in properties {
                    if old_props.get(name) != Some(value)
                        || revision && matches!(*name, "value" | "richDocument")
                        || select_write && *name == "selectedKeys"
                        || checked_write && *name == "checked"
                        || *name == "checked" && old.get("type") != attrs.get("type")
                        || mode_write && *name == "indeterminate"
                    {
                        edits.push(Edit::Property {
                            part: new.part,
                            name,
                            value: value.clone(),
                        });
                    }
                }
            }
            _ => return Err(Error::InvalidProps("HTML tag changes require remount")),
        }
    }
    Ok(edits)
}

#[cfg(test)]
mod clipboard_tests;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod tree_tests;

#[cfg(test)]
mod file_shape_tests {
    use glory_render::{Descriptor, FileConfig, FileFilter, FileProps, Mutation, NodeIds, Props};

    use super::*;

    #[test]
    fn file_range_root_keeps_real_button_and_hidden_picker_siblings() {
        let runtime = RuntimeId::new();
        let id = NodeIds::new(runtime).allocate();
        let node = Descriptor::new(Props::File(FileProps {
            label: "Select <file>".into(),
            configuration: FileConfig {
                multiple: true,
                max_files: 2,
                filters: vec![FileFilter::Mime("image/png".into())],
                ..Default::default()
            },
            ..Default::default()
        }));
        let shape = shape(&node).unwrap();
        assert_eq!(shape.root_part().unwrap(), Part::Control);
        assert_eq!(shape.control, Some(Part::Main));
        assert_eq!(shape.children, None);
        for part in [Part::Main, Part::Picker] {
            assert_eq!(
                shape.pieces.iter().find(|p| p.part == part).unwrap().parent,
                Some(Part::Control)
            );
        }
        let mut tree = Memory::new(runtime);
        tree.apply(&[
            Mutation::Create {
                id,
                node: std::rc::Rc::new(node),
            },
            Mutation::Place {
                id,
                parent: None,
                before: None,
            },
        ])
        .unwrap();
        let html = serialize(&tree, |_| Some(1)).unwrap();
        assert!(html.starts_with("<span data-gly-key=\"1\" data-gly-part=\"control\""));
        assert!(html.contains("<button "));
        assert!(html.contains("Select &lt;file&gt;</button><input "));
        assert!(html.contains("accept=\"image/png\""));
        assert!(html.contains("type=\"file\""));
        assert!(html.ends_with("></span>"));
        assert!(!html.contains("value="));
    }

    #[test]
    fn physical_root_validation_rejects_missing_duplicate_and_disconnected_parts() {
        let mut shape = shape(&Descriptor::new(Props::File(FileProps::default()))).unwrap();
        let original = shape.clone();
        shape.pieces[1].parent = None;
        assert!(shape.root_part().is_err());
        shape = original.clone();
        shape.pieces[1].part = Part::Picker;
        assert!(shape.root_part().is_err());
        shape = original.clone();
        shape.pieces[0].parent = Some(Part::Main);
        assert!(shape.root_part().is_err());
        shape = original;
        shape.pieces.retain(|p| p.part != Part::Main);
        assert!(shape.root_part().is_err());
        assert!(Shape::default().root_part().is_err());
    }
}

#[cfg(test)]
mod swipe_tests;
/// The browser bootstrap matching this crate's HTML format.
#[doc(hidden)]
#[cfg(feature = "stream-script")]
pub const STREAM_SCRIPT: &str = include_str!("stream.js");

#[cfg(all(test, feature = "stream-script"))]
#[test]
fn stream_script_accepts_the_current_html_format_at_start_and_end() {
    for envelope in ["initial", "frame"] {
        assert!(
            STREAM_SCRIPT.contains(&format!("{envelope}.html_version !== {FORMAT_VERSION} ||"))
        );
    }
}

// Reserve the final byte for the shell closing bracket or the edit separator.
// Reject a large write before it can grow the destination buffer.
pub struct LimitedJson<'a> {
    pub bytes: &'a mut Vec<u8>,
    pub limit: usize,
}

impl std::io::Write for LimitedJson<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() >= self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
