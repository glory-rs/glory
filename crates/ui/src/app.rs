use std::any::Any;
use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::rc::{Rc, Weak};

use glory_core::{AccessError, Host, InstanceId, Runtime, RuntimeStats};
use glory_render::memory::{Memory, Subtree};
use glory_render::profile::{Phase, Profile};
use glory_render::{
    Action, Descriptor, Error as RenderError, Event, EventKind, Input, Mutation, NodeId, NodeIds,
    Patch, Query, QueryToken, QueryValue, Render, RuntimeId,
};

#[path = "dispatch.rs"]
mod dispatch;
#[path = "queries.rs"]
mod queries;
use dispatch::{Handler, Subscription};
use queries::PendingQuery;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Access(AccessError),
    Render(RenderError),
    List(crate::list::Error),
    Gone,
    Faulted,
    QueryCancellationLimit { rounds: usize, pending: usize },
    SettleLimit { requested: usize, max: usize },
}
impl From<AccessError> for Error {
    fn from(error: AccessError) -> Self {
        Self::Access(error)
    }
}
impl From<RenderError> for Error {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}
impl From<glory_render::ApplyError> for Error {
    fn from(error: glory_render::ApplyError) -> Self {
        Self::Render(error.error)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

/// Result of a bounded local observation turn, not display completion or an
/// assertion that asynchronous tasks/resources/animations have finished.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settle {
    pub passes: usize,
    pub handled: usize,
    pub pending: bool,
}

#[derive(Default)]
struct Owned {
    nodes: BTreeSet<NodeId>,
    subscriptions: BTreeSet<(NodeId, EventKind)>,
    queries: BTreeSet<QueryToken>,
}
impl Owned {
    fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.subscriptions.is_empty() && self.queries.is_empty()
    }
}

struct Present {
    tree: Memory,
    ids: NodeIds,
    owners: HashMap<InstanceId, Owned>,
    node_owner_count: usize,
    query_owner_count: usize,
    node_owners: HashMap<NodeId, InstanceId>,
    disposal_boundaries: BTreeSet<NodeId>,
    handlers: HashMap<NodeId, BTreeMap<EventKind, Subscription>>,
    listeners: Vec<(NodeId, EventKind, bool)>,
    commands: Vec<Mutation>,
    actions: Vec<Action>,
    queries: HashMap<QueryToken, PendingQuery>,
    node_queries: HashMap<NodeId, BTreeSet<QueryToken>>,
    next_query: u64,
}

impl Present {
    fn register_nodes(&mut self, owner: InstanceId, nodes: &[NodeId]) {
        if nodes.is_empty() {
            return;
        }
        for &node in nodes {
            self.node_owners.insert(node, owner);
        }
        let owned = self.owners.entry(owner).or_default();
        let first = owned.nodes.is_empty();
        owned.nodes.extend(nodes.iter().copied());
        self.node_owner_count += usize::from(first);
    }

    fn take_owner(&mut self, owner: InstanceId) -> Option<Owned> {
        let owned = self.owners.remove(&owner)?;
        self.node_owner_count -= usize::from(!owned.nodes.is_empty());
        self.query_owner_count -= usize::from(!owned.queries.is_empty());
        Some(owned)
    }

    /// Memory supplies the actual retired identities. This only unlinks their
    /// presentation interests; it never walks the tree or drops user captures.
    fn retire_node(
        &mut self,
        node: NodeId,
        retiring_owner: InstanceId,
        discarded: &mut Vec<Handler>,
        cancelled: &mut Vec<QueryToken>,
    ) {
        self.ids.release(node);
        if !self.disposal_boundaries.is_empty() {
            self.disposal_boundaries.remove(&node);
        }
        let node_owner = self.node_owners.remove(&node);
        let handlers = self.handlers.remove(&node);
        // The retiring Owner's record may already be extracted. Occupied entry
        // avoids reserving insertion capacity when no record remains.
        if let Some(node_owner) = node_owner
            && node_owner != retiring_owner
            && let std::collections::hash_map::Entry::Occupied(mut entry) =
                self.owners.entry(node_owner)
        {
            let owned = entry.get_mut();
            owned.nodes.remove(&node);
            let empty_nodes = owned.nodes.is_empty();
            if let Some(handlers) = &handlers {
                for (kind, subscription) in handlers {
                    if subscription.owner == node_owner {
                        owned.subscriptions.remove(&(node, *kind));
                    }
                }
            }
            if owned.is_empty() {
                entry.remove();
            }
            self.node_owner_count -= usize::from(empty_nodes);
        }
        if let Some(handlers) = handlers {
            for (kind, subscription) in handlers {
                if Some(subscription.owner) != node_owner {
                    self.unlink_subscription(subscription.owner, node, kind);
                }
                discarded.push(subscription.callback);
            }
        }
        self.cancel_node_queries(node, cancelled);
    }
}

pub(crate) struct Session {
    command_buffer: crate::buffer::Pool<Mutation>,
    action_buffer: crate::buffer::Pool<Action>,
    listener_buffer: crate::buffer::Pool<(NodeId, EventKind, bool)>,
    input_buffer: crate::buffer::Pool<Input>,
    pub runtime: Rc<Runtime>,
    host_context: RefCell<Option<Rc<dyn Any>>>,
    present: RefCell<Present>,
    renderer: RefCell<Box<dyn Render>>,
    faulted: Cell<bool>,
    error: RefCell<Option<Error>>,
    last_apply_error: RefCell<Option<glory_render::ApplyError>>,
    style_profile: glory_style::Profile,
    applied: Cell<u64>,
    cancelled_queries: RefCell<VecDeque<QueryToken>>,
    cancellation_dispatch: RefCell<()>,
}

impl Session {
    fn new<R: Render + 'static>(
        runtime: Rc<Runtime>,
        factory: impl FnOnce(RuntimeId) -> R,
    ) -> Rc<Self> {
        let id = runtime.id();
        Self::with_presentation(runtime, id, factory)
    }
    fn with_presentation<R: Render + 'static>(
        runtime: Rc<Runtime>,
        id: RuntimeId,
        factory: impl FnOnce(RuntimeId) -> R,
    ) -> Rc<Self> {
        let renderer: Box<dyn Render> = Box::new(factory(id));
        let style_profile = renderer.style_profile();
        Rc::new(Self {
            runtime,
            host_context: RefCell::new(None),
            present: RefCell::new(Present {
                tree: Memory::new(id),
                ids: NodeIds::new(id),
                owners: HashMap::new(),
                node_owner_count: 0,
                query_owner_count: 0,
                node_owners: HashMap::new(),
                disposal_boundaries: BTreeSet::new(),
                handlers: HashMap::new(),
                listeners: Vec::new(),
                commands: Vec::new(),
                actions: Vec::new(),
                queries: HashMap::new(),
                node_queries: HashMap::new(),
                next_query: 1,
            }),
            renderer: RefCell::new(renderer),
            style_profile,
            applied: Cell::new(0),
            faulted: Cell::new(false),
            error: RefCell::new(None),
            last_apply_error: RefCell::new(None),
            cancelled_queries: RefCell::new(VecDeque::new()),
            cancellation_dispatch: RefCell::new(()),
            command_buffer: Default::default(),
            action_buffer: Default::default(),
            listener_buffer: Default::default(),
            input_buffer: Default::default(),
        })
    }

    pub fn report(&self, error: Error) {
        self.error.borrow_mut().get_or_insert(error);
    }
    fn check_style(&self, style: &glory_style::Style) -> Result {
        self.style_profile
            .inline
            .check(style)
            .map_err(|requirement| {
                RenderError::UnsupportedStyle {
                    profile: self.style_profile.name,
                    version: self.style_profile.version,
                    requirement,
                }
                .into()
            })
    }
    pub(crate) fn bound_patch(&self, node: NodeId, update: Patch) -> Result {
        use glory_render::Change;
        match update {
            Patch::RichDocument {
                document: Change::Set(value),
                ..
            } => self.rich_document(node, value),
            Patch::Value {
                value: Change::Set(value),
                ..
            } => self.input_value(node, value),
            Patch::SelectSelection {
                keys: Change::Set(keys),
                ..
            } => self.select_selection(node, keys),
            Patch::Source {
                source: Change::Set(value),
                ..
            } => self.image_source(node, value),
            update => self.patch(node, update),
        }
    }
    pub fn patch(&self, id: NodeId, patch: Patch) -> Result {
        if self.faulted.get() {
            return Err(Error::Faulted);
        }
        let _span = self
            .runtime
            .profile()
            .map(|profile| profile.span(Phase::Patch));
        let mut present = self.present.borrow_mut();
        present.tree.node(id)?;
        match &patch {
            Patch::Style(glory_render::Change::Set(style)) => {
                style.validate().map_err(RenderError::InvalidProps)?;
                self.check_style(style)?;
            }
            Patch::StyleProp(style_patch) => {
                style_patch.validate().map_err(RenderError::InvalidProps)?;
                let profile = self.style_profile;
                profile
                    .inline
                    .check_patch(style_patch)
                    .map_err(|requirement| RenderError::UnsupportedStyle {
                        profile: profile.name,
                        version: profile.version,
                        requirement,
                    })?;
            }
            _ => {}
        }
        self.renderer
            .borrow()
            .preflight(present.tree.node(id)?.descriptor.view(), Some(&patch))?;
        let mutation = Mutation::Patch { id, patch };
        present.tree.apply(std::slice::from_ref(&mutation))?;
        present.commands.push(mutation);
        Ok(())
    }

    pub(crate) fn input_value(&self, id: NodeId, value: String) -> Result {
        let revision = {
            let present = self.present.borrow();
            let glory_render::Props::Input(input) = &present.tree.node(id)?.descriptor.view().props
            else {
                return Err(RenderError::InvalidProps("value requires an input").into());
            };
            input
                .revision
                .checked_add(1)
                .ok_or(RenderError::InputRevisionExhausted)?
        };
        self.patch(
            id,
            Patch::Value {
                value: glory_render::Change::Set(value),
                revision,
            },
        )
    }

    pub(crate) fn rich_document(
        &self,
        id: NodeId,
        document: std::sync::Arc<glory_render::RichDocument>,
    ) -> Result {
        document.validate()?;
        let revision = {
            let present = self.present.borrow();
            let glory_render::Props::RichEditor(editor) =
                present.tree.node(id)?.descriptor.view().props
            else {
                return Err(RenderError::Unsupported("rich document requires a RichEditor").into());
            };
            editor
                .revision
                .checked_add(1)
                .ok_or(RenderError::InputRevisionExhausted)?
        };
        self.patch(
            id,
            Patch::RichDocument {
                document: glory_render::Change::Set(document),
                revision,
            },
        )
    }

    pub(crate) fn select_selection(
        &self,
        id: NodeId,
        keys: Vec<glory_render::SemanticId>,
    ) -> Result {
        let revision = {
            let present = self.present.borrow();
            let glory_render::Props::Select(select) =
                present.tree.node(id)?.descriptor.view().props
            else {
                return Err(RenderError::InvalidProps("selection requires a select").into());
            };
            select
                .selection
                .revision
                .checked_add(1)
                .ok_or(RenderError::SelectRevisionExhausted)?
        };
        self.patch(
            id,
            Patch::SelectSelection {
                keys: glory_render::Change::Set(keys),
                revision,
            },
        )
    }

    pub(crate) fn image_source(&self, id: NodeId, source: String) -> Result {
        let revision = {
            let present = self.present.borrow();
            let glory_render::Props::Image(image) = present.tree.node(id)?.descriptor.view().props
            else {
                return Err(RenderError::InvalidProps("source requires an image").into());
            };
            image
                .revision
                .checked_add(1)
                .ok_or(RenderError::ImageRevisionExhausted)?
        };
        self.patch(
            id,
            Patch::Source {
                source: glory_render::Change::Set(source),
                revision,
            },
        )
    }

    fn place(&self, id: NodeId, parent: Option<NodeId>, before: Option<NodeId>) -> Result {
        let mut present = self.present.borrow_mut();
        let node = present.tree.node(id)?;
        if node.placed
            && !node.suspended
            && node.parent == parent
            && present.tree.next_sibling(id)? == before
        {
            return Ok(());
        }
        let mutation = if node.suspended {
            Mutation::Resume { id, parent, before }
        } else {
            Mutation::Place { id, parent, before }
        };
        present
            .tree
            .validate_placement(id, parent, before, node.suspended)?;
        self.renderer
            .borrow()
            .preflight_place(&present.tree, Subtree::Existing(id), parent)?;
        present.tree.apply(std::slice::from_ref(&mutation))?;
        present.commands.push(mutation);
        Ok(())
    }

    fn dispose_owner(&self, owner: InstanceId) {
        let mut discarded = Vec::new();
        let mut discarded_queries = Vec::new();
        let mut cancelled = Vec::new();
        {
            let mut present = self.present.borrow_mut();
            // One record covers all presentation interests of this Owner.
            // Ancestor cleanup may already have removed its nodes/listeners;
            // an empty Scope needs no further hash lookups or tree work.
            let Some(owned) = present.take_owner(owner) else {
                return;
            };
            {
                for token in owned.queries {
                    if let Some(query) = present.remove_query(token) {
                        discarded_queries.push(query);
                    }
                }
            }
            {
                for (node, kind) in owned.subscriptions {
                    if let Some(subscription) = present.remove_subscription(node, kind) {
                        discarded.push(subscription.callback);
                    }
                }
            }
            for mut id in owned.nodes {
                if !present.ids.contains(id) {
                    continue;
                }
                // Core retires the complete Owner subtree before running any
                // cleanup callbacks. Remove the highest already-retired
                // semantic ancestor once, rather than disposing every leaf
                // separately. A live parent (even under a different Scope) is
                // a hard boundary. Later cleanup callbacks still run in their
                // original order; released identities cannot be removed twice.
                while let Some(parent) = present.tree.node(id).expect("owned node").parent {
                    let Some(parent_owner) = present.node_owners.get(&parent) else {
                        break;
                    };
                    if parent_owner.is_alive() {
                        break;
                    }
                    // An explicit boundary must survive until its own Owner's
                    // cleanup callback can move live foreign-owned ranges out.
                    // Ordinary disposal keeps its empty-set fast path.
                    if *parent_owner != owner
                        && !present.disposal_boundaries.is_empty()
                        && present.disposal_boundaries.contains(&parent)
                    {
                        break;
                    }
                    id = parent;
                }
                let (_, retired) = present.tree.dispose(id).expect("owned semantic subtree");
                for child in retired {
                    present.retire_node(child, owner, &mut discarded, &mut cancelled);
                }
                present.commands.push(Mutation::Dispose { id });
            }
        }
        self.cancelled_queries.borrow_mut().extend(cancelled);
        drop(discarded);
        drop(discarded_queries);
    }

    fn commit(&self) -> Result {
        if self.faulted.get() {
            return Err(Error::Faulted);
        }
        let mut commands = self.command_buffer.take();
        std::mem::swap(&mut *commands, &mut self.present.borrow_mut().commands);
        if !commands.is_empty() {
            let _span = self
                .runtime
                .profile()
                .map(|profile| profile.span(Phase::Commit).work(commands.len() as u64));
            let previous = self.applied.get();
            let receipt = match self.renderer.borrow_mut().apply(&commands) {
                Ok(receipt) => receipt,
                Err(apply_error) => {
                    let accepted = apply_error.applied.applied;
                    if apply_error
                        .failed_at
                        .is_some_and(|index| index >= commands.len())
                    {
                        self.faulted.set(true);
                        return Err(
                            RenderError::InvalidResponse("apply failure outside batch").into()
                        );
                    }
                    let valid_watermark = if apply_error.failed_at == Some(0) {
                        accepted >= previous
                    } else {
                        accepted > previous
                    };
                    if !valid_watermark {
                        self.faulted.set(true);
                        return Err(RenderError::InvalidReceipt {
                            previous,
                            applied: accepted,
                        }
                        .into());
                    }
                    self.applied.set(accepted);
                    *self.last_apply_error.borrow_mut() = Some(apply_error.clone());
                    self.faulted.set(true);
                    return Err(apply_error.error.into());
                }
            };
            if receipt.applied <= previous {
                self.faulted.set(true);
                return Err(RenderError::InvalidReceipt {
                    previous,
                    applied: receipt.applied,
                }
                .into());
            }
            self.applied.set(receipt.applied);
        }
        if let Err(error) = self.renderer.borrow_mut().flush_display() {
            self.faulted.set(true);
            return Err(error.into());
        }
        let mut actions = self.action_buffer.take();
        std::mem::swap(&mut *actions, &mut self.present.borrow_mut().actions);
        let mut listeners = self.listener_buffer.take();
        std::mem::swap(&mut *listeners, &mut self.present.borrow_mut().listeners);
        for (node, kind, enabled) in listeners.drain(..) {
            if !self.present.borrow().ids.contains(node) {
                continue;
            }
            if let Err(error) = self.renderer.borrow_mut().listen(node, kind, enabled) {
                self.report(error.into());
            }
        }
        for action in actions.drain(..) {
            let present = self.present.borrow();
            if let Action::PickFiles {
                node,
                revision,
                request,
            } = action
            {
                if !present
                    .tree
                    .file_pending(node, request, revision)
                    .unwrap_or(false)
                {
                    continue;
                }
                if present.tree.validate_file_action(action).is_err() {
                    drop(present);
                    if let Some(files) = self.renderer.borrow().capabilities().files {
                        self.present.borrow_mut().tree.push_event(
                            node,
                            file_picker_failure(files.document, revision, request),
                        )?;
                        self.runtime.request_observe();
                    }
                    continue;
                }
            }
            if let Action::ClearFiles{node,revision} | Action::RemoveFile(glory_render::FileToken{node,revision,..})=action
                && !present.tree.node(node).is_ok_and(|node|matches!(node.descriptor.view().props,glory_render::Props::File(props) if props.revision==revision)) {continue;}
            if let Action::CopyText {
                node,
                revision,
                request,
            } = action
            {
                if !present
                    .tree
                    .clipboard_pending(node, request, revision)
                    .unwrap_or(false)
                {
                    continue;
                }
                if !present.tree.active(node)
                    || !present.tree.enabled(node)
                    || present.tree.inert(node)
                {
                    drop(present);
                    self.present.borrow_mut().tree.push_event(
                        node,
                        Event::Clipboard {
                            revision,
                            request,
                            outcome: glory_render::ClipboardOutcome::Failed,
                        },
                    )?;
                    self.runtime.request_observe();
                    continue;
                }
            }
            if let Action::SelectRich{node,revision,..}=action && !present.tree.node(node).is_ok_and(|node|matches!(node.descriptor.view().props,glory_render::Props::RichEditor(p) if p.revision==revision)){continue;}
            if let Action::SelectText {node,revision,..}=action
                && !present.tree.node(node).is_ok_and(|node|matches!(node.descriptor.view().props,glory_render::Props::Input(p) if p.revision==revision))
            { continue; }
            // Menu close and exit commit together. The retained panel may now
            // be hidden, but the host must still move focus past its trigger.
            if present.tree.node(action.node()).is_err()
                || (!present.tree.active(action.node())
                    && !matches!(action, Action::ExitMenu { .. }))
            {
                continue;
            }
            if matches!(
                action,
                Action::Focus(_)
                    | Action::SelectRich { .. }
                    | Action::RaiseLayer(_)
                    | Action::ScrollIntoView(_)
                    | Action::ExitMenu { .. }
            ) && present.tree.inert(action.node())
            {
                continue;
            }
            drop(present);
            let _span = self
                .runtime
                .profile()
                .map(|profile| profile.span(Phase::Action));
            let file_document = if matches!(action, Action::PickFiles { .. }) {
                self.renderer
                    .borrow()
                    .capabilities()
                    .files
                    .map(|files| files.document)
            } else {
                None
            };
            if let Err(error) = self.renderer.borrow_mut().action(action) {
                if let Action::PickFiles {
                    node,
                    revision,
                    request,
                } = action
                    && let Some(document) = file_document
                {
                    self.present
                        .borrow_mut()
                        .tree
                        .push_event(node, file_picker_failure(document, revision, request))?;
                    self.runtime.request_observe();
                    continue;
                }

                if let Action::CopyText {
                    node,
                    revision,
                    request,
                } = action
                {
                    self.present.borrow_mut().tree.push_event(
                        node,
                        Event::Clipboard {
                            revision,
                            request,
                            outcome: glory_render::ClipboardOutcome::Failed,
                        },
                    )?;
                    self.runtime.request_observe();
                    continue;
                }
                // Focus can become unavailable after queuing (CSS/layout,
                // disabling, host policy). That ordinary refusal does not
                // desynchronize the semantic tree. Focus is a best-effort
                // intent; Query::Focus observes the actual result. Retain later
                // intents; actual backend failures remain fatal.
                if matches!(
                    action,
                    Action::Focus(_)
                        | Action::RaiseLayer(_)
                        | Action::ScrollIntoView(_)
                        | Action::SelectText { .. }
                        | Action::SelectRich { .. }
                ) && matches!(error, RenderError::Unsupported(_))
                {
                    continue;
                }
                self.faulted.set(true);
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn flush(&self) -> Result {
        self.flush_with_cancellation_limit(1024)
    }

    fn flush_with_cancellation_limit(&self, max_rounds: usize) -> Result {
        let mut rounds = 0;
        loop {
            self.runtime.flush()?;
            self.commit()?;
            let pending = self.cancelled_queries.borrow().len();
            if pending == 0 {
                break;
            }
            // Nested query barriers still commit, but only the outer dispatcher
            // may consume another batch or charge a round against the budget.
            let Ok(_dispatch) = self.cancellation_dispatch.try_borrow_mut() else {
                break;
            };
            if rounds == max_rounds {
                self.runtime.request_observe();
                return Err(Error::QueryCancellationLimit { rounds, pending });
            }
            self.reply_to_cancellations();
            rounds += 1;
        }
        if let Some(error) = self.error.borrow_mut().take() {
            return Err(error);
        }
        Ok(())
    }
}

/// A UI context carries semantic parent identity, never a DOM/GPU object.
/// Core ownership remains separate; all presentation helpers work on any Render.
#[derive(Clone)]
pub struct Scope(Rc<ScopeState>);
struct ScopeState {
    core: glory_core::Scope,
    session: Weak<Session>,
    parent: Option<NodeId>,
    roots: RefCell<Vec<NodeId>>,
    children: RefCell<Vec<Mounted>>,
    resources: RefCell<Vec<Box<dyn Any>>>,
}
pub struct WeakScope(Weak<ScopeState>);
impl Clone for WeakScope {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl WeakScope {
    pub fn upgrade(&self) -> Option<Scope> {
        self.0
            .upgrade()
            .filter(|scope| scope.core.is_alive())
            .map(Scope)
    }
}

impl Scope {
    pub fn instantiate(&self, plan: &crate::Plan) -> Result<crate::PlanInstance> {
        let session = self.session()?;
        {
            let present = session.present.borrow();
            present
                .tree
                .validate_child(Subtree::Plan(&plan.semantic), self.0.parent)?;
            let renderer = session.renderer.borrow();
            for node in plan.semantic.nodes() {
                session.check_style(node.descriptor.view().style)?;
                renderer.preflight(node.descriptor.view(), None)?;
            }
            renderer.preflight_place(
                &present.tree,
                Subtree::Plan(&plan.semantic),
                self.0.parent,
            )?;
        }
        let ids = {
            let mut present = session.present.borrow_mut();
            let ids: Vec<_> = plan
                .semantic
                .nodes()
                .iter()
                .map(|_| present.ids.allocate())
                .collect();
            let mutation = Mutation::CreatePlan {
                plan: plan.semantic.clone(),
                ids: ids.clone(),
            };
            if let Err(error) = present.tree.apply(std::slice::from_ref(&mutation)) {
                for id in ids {
                    present.ids.release(id);
                }
                return Err(error.into());
            }
            let owner = self.id();
            present.register_nodes(owner, &ids);
            present.commands.push(mutation);
            ids
        };
        self.0.roots.borrow_mut().push(ids[0]);
        session.place(ids[0], self.0.parent, None)?;
        Ok(crate::PlanInstance {
            scope: self.downgrade(),
            plan: plan.semantic.clone(),
            ids,
        })
    }
    pub fn mount_with<W: Widget>(&self, factory: impl FnOnce() -> W) -> Result<Mounted> {
        self.mount_at(self.0.parent, factory)
    }
    #[doc(hidden)]
    pub fn mount_scoped<W: Widget>(
        &self,
        factory: impl FnOnce(&glory_core::Scope) -> W,
    ) -> Result<Mounted> {
        self.mount_scoped_at(self.0.parent, factory)
    }
    fn mount_at<W: Widget>(
        &self,
        parent: Option<NodeId>,
        factory: impl FnOnce() -> W,
    ) -> Result<Mounted> {
        self.mount_scoped_at(parent, |_| factory())
    }
    fn mount_scoped_at<W: Widget>(
        &self,
        parent: Option<NodeId>,
        factory: impl FnOnce(&glory_core::Scope) -> W,
    ) -> Result<Mounted> {
        let _span = self
            .session()?
            .runtime
            .profile()
            .map(|profile| profile.span(Phase::Build));
        let scope = Self::new(self.0.core.child(), &self.session()?, parent)?;
        let widget = glory_core::untracked(|| {
            scope.owner().enter(|| {
                let mut widget = factory(&scope);
                widget.build(&scope)?;
                Ok::<_, Error>(widget)
            })
        })?;
        let roots = scope.roots();
        scope.retain(widget)?;
        Ok(Mounted { scope, roots })
    }
    pub(crate) fn fill(&self, node: NodeId, child: Box<dyn Widget>) -> Result {
        self.session()?.present.borrow().tree.node(node)?;
        let mounted = self.mount_at(Some(node), || child)?;
        // Content has a different semantic parent, so it is retained for
        // ownership but must not join this Scope's movable root range.
        self.retain(mounted)
    }
    fn new(core: glory_core::Scope, session: &Rc<Session>, parent: Option<NodeId>) -> Result<Self> {
        let scope = Self(Rc::new(ScopeState {
            core,
            session: Rc::downgrade(session),
            parent,
            roots: RefCell::new(Vec::new()),
            children: RefCell::new(Vec::new()),
            resources: RefCell::new(Vec::new()),
        }));
        let weak = Rc::downgrade(&scope.0);
        let session = Rc::downgrade(session);
        let id = scope.id();
        scope.on_cleanup(move || {
            if let Some(session) = session.upgrade() {
                session.dispose_owner(id);
            }
            if let Some(scope) = weak.upgrade() {
                let children = std::mem::take(&mut *scope.children.borrow_mut());
                let resources = std::mem::take(&mut *scope.resources.borrow_mut());
                scope.roots.borrow_mut().clear();
                drop(children);
                drop(resources);
            }
        })?;
        Ok(scope)
    }
    pub(crate) fn session(&self) -> Result<Rc<Session>> {
        if !self.0.core.is_alive() {
            return Err(Error::Gone);
        }
        let session = self.0.session.upgrade().ok_or(Error::Gone)?;
        if session.faulted.get() {
            return Err(Error::Faulted);
        }
        Ok(session)
    }
    pub(crate) fn weak(&self) -> WeakScope {
        WeakScope(Rc::downgrade(&self.0))
    }
    /// A callback may upgrade transiently without retaining its owning UI scope.
    pub fn downgrade(&self) -> WeakScope {
        self.weak()
    }
    /// Apply several writes as one observation boundary. Nested calls remain
    /// atomic and unwind releases the boundary. Host output still commits at
    /// the App's normal flush/event boundary.
    pub fn batch<R>(&self, callback: impl FnOnce() -> R) -> Result<R> {
        let session = self.session()?;
        Ok(session.runtime.batch(callback)?)
    }
    pub fn child(&self) -> Result<Self> {
        let session = self.session()?;
        Self::new(self.0.core.child(), &session, self.0.parent)
    }
    pub fn child_in(&self, parent: NodeId) -> Result<Self> {
        self.session()?.present.borrow().tree.node(parent)?;
        Self::new(self.0.core.child(), &self.session()?, Some(parent))
    }
    /// Whether this Scope's construction parent is the supplied live node or
    /// one of its staged descendants. Reads semantic ancestry only; hidden and
    /// suspended nodes remain valid, with no host query or commit barrier.
    pub fn is_within(&self, parent: NodeId) -> Result<bool> {
        let session = self.session()?;
        let present = session.present.borrow();
        present.tree.node(parent)?;
        let mut cursor = self.0.parent;
        while let Some(node) = cursor {
            let current = present.tree.node(node)?;
            if node == parent {
                return Ok(true);
            }
            cursor = current.parent;
        }
        Ok(false)
    }
    /// Whether the current staged semantic subtree rooted at `ancestor`
    /// contains `node`, including the ancestor itself. Both identities and
    /// this requesting Scope must still be live. Hidden, suspended and boxless
    /// nodes keep their logical ancestry; use `is_active` separately before a
    /// physical observation. No flush, host lookup or construction-parent
    /// assumption is involved, so explicit Place is visible immediately.
    pub fn contains_node(&self, ancestor: NodeId, node: NodeId) -> Result<bool> {
        let session = self.session()?;
        let present = session.present.borrow();
        present.tree.node(ancestor)?;
        present.tree.node(node)?;
        let mut cursor = Some(node);
        while let Some(current) = cursor {
            if current == ancestor {
                return Ok(true);
            }
            cursor = present.tree.node(current)?.parent;
        }
        Ok(false)
    }
    pub fn retain(&self, resource: impl Any) -> Result {
        self.session()?;
        self.0.resources.borrow_mut().push(Box::new(resource));
        Ok(())
    }
    /// Adapter-owned construction context. UI state never contains physical nodes.
    #[doc(hidden)]
    pub fn host_context<T: Any>(&self) -> Result<Rc<T>> {
        self.session()?
            .host_context
            .borrow()
            .as_ref()
            .cloned()
            .and_then(|value| value.downcast::<T>().ok())
            .ok_or_else(|| RenderError::Unsupported("widget host context").into())
    }
    #[doc(hidden)]
    pub fn construction_parent(&self) -> Option<NodeId> {
        self.0.parent
    }
    pub fn create(&self, mut descriptor: Descriptor) -> Result<NodeId> {
        descriptor.normalize_input()?;
        descriptor.validate()?;
        let session = self.session()?;
        session.check_style(&descriptor.style)?;
        session
            .renderer
            .borrow()
            .preflight(descriptor.view(), None)?;
        let id = {
            let mut present = session.present.borrow_mut();
            present
                .tree
                .validate_child(Subtree::New(descriptor.view()), self.0.parent)?;
            session.renderer.borrow().preflight_place(
                &present.tree,
                Subtree::New(descriptor.view()),
                self.0.parent,
            )?;
            let id = present.ids.allocate();
            let mutation = Mutation::Create {
                id,
                node: std::rc::Rc::new(descriptor),
            };
            if let Err(error) = present.tree.apply(std::slice::from_ref(&mutation)) {
                present.ids.release(id);
                return Err(error.into());
            }
            present.register_nodes(self.id(), &[id]);
            present.commands.push(mutation);
            id
        };
        self.0.roots.borrow_mut().push(id);
        session.place(id, self.0.parent, None)?;
        Ok(id)
    }
    pub fn patch(&self, id: NodeId, patch: Patch) -> Result {
        self.session()?.patch(id, patch)
    }
    /// Move a live semantic range to an explicit parent, retaining its original
    /// Owner. Shared placement rules and adapter preflight run before changing
    /// the model or queue; suspended ranges resume through the same path.
    pub fn place(&self, node: NodeId, parent: Option<NodeId>, before: Option<NodeId>) -> Result {
        self.session()?.place(node, parent, before)
    }
    /// Read the accepted semantic link target/context without host I/O or a
    /// commit barrier. A rejected source update never changes this snapshot.
    pub fn link_request(&self, id: NodeId) -> Result<(String, glory_render::LinkOpen)> {
        let session = self.session()?;
        let present = session.present.borrow();
        let descriptor = present.tree.node(id)?.descriptor.view();
        let glory_render::Props::Link(link) = &descriptor.props else {
            return Err(RenderError::InvalidProps("link request requires a link").into());
        };
        Ok((
            link.target.clone(),
            descriptor
                .semantics
                .as_ref()
                .and_then(|s| s.link_open)
                .unwrap_or_default(),
        ))
    }
    pub fn action(&self, action: Action) -> Result {
        let session = self.session()?;
        action.validate_target(
            &session
                .present
                .borrow()
                .tree
                .node(action.node())?
                .descriptor,
        )?;
        if matches!(action, Action::SelectRich { .. })
            && (!session.present.borrow().tree.active(action.node())
                || !session.present.borrow().tree.enabled(action.node())
                || session.present.borrow().tree.inert(action.node()))
        {
            return Err(RenderError::Unsupported(
                "rich selection requires an active enabled non-inert editor",
            )
            .into());
        }
        if matches!(action, Action::CopyText { .. })
            && (!session.present.borrow().tree.enabled(action.node())
                || session.present.borrow().tree.inert(action.node())
                || !session.present.borrow().tree.active(action.node()))
        {
            return Err(RenderError::Unsupported(
                "clipboard source is inactive, disabled or inert",
            )
            .into());
        }
        if matches!(action, Action::RaiseLayer(_) | Action::ScrollIntoView(_))
            && (!session.present.borrow().tree.active(action.node())
                || session.present.borrow().tree.inert(action.node()))
        {
            return Err(RenderError::Unsupported("raise on an inactive layer").into());
        }
        if matches!(action, Action::Focus(_) | Action::RaiseLayer(_))
            && !session.present.borrow().tree.enabled(action.node())
        {
            return Err(RenderError::Unsupported("focus in disabled fieldset").into());
        }
        session.present.borrow().tree.validate_file_action(action)?;
        let capabilities = session.renderer.borrow().capabilities();
        match action {
            Action::PickFiles { .. } if !capabilities.files.is_some_and(|files| files.picker) => {
                return Err(RenderError::Unsupported("file picker").into());
            }
            Action::ClearFiles { .. } | Action::RemoveFile(_) if capabilities.files.is_none() => {
                return Err(RenderError::Unsupported("file access").into());
            }
            Action::CopyText { .. } if !capabilities.clipboard_write => {
                return Err(RenderError::Unsupported("text clipboard write").into());
            }
            Action::SelectRich { .. } | Action::SelectText { .. } if !capabilities.input => {
                return Err(RenderError::Unsupported("text selection").into());
            }
            Action::Focus(_) | Action::RaiseLayer(_) | Action::ExitMenu { .. }
                if !capabilities.focus =>
            {
                return Err(RenderError::Unsupported("focus").into());
            }
            Action::ScrollTo { .. } | Action::ScrollIntoView(_) | Action::RevealOption { .. }
                if !capabilities.scroll =>
            {
                return Err(RenderError::Unsupported("scroll").into());
            }
            _ => {}
        }
        let mut present = session.present.borrow_mut();
        present.tree.node(action.node())?;
        present.tree.admit_clipboard(action)?;
        present.tree.admit_file_action(action)?;
        present.actions.push(action);
        Ok(())
    }
    /// Validate a complete finite configuration before allocating a revision.
    /// Equal declarations preserve the current selection and request lifetime.
    pub fn set_file_configuration(
        &self,
        node: NodeId,
        configuration: glory_render::FileConfig,
    ) -> Result<u64> {
        configuration.validate()?;
        let session = self.session()?;
        let revision = {
            let present = session.present.borrow();
            let glory_render::Props::File(props) = present.tree.node(node)?.descriptor.view().props
            else {
                return Err(
                    RenderError::Unsupported("file configuration requires a File control").into(),
                );
            };
            if props.configuration == configuration {
                return Ok(props.revision);
            }
            props
                .revision
                .checked_add(1)
                .ok_or(RenderError::InvalidProps(
                    "file configuration revision exhausted",
                ))?
        };
        self.patch(
            node,
            Patch::File {
                configuration: glory_render::Change::Set(Box::new(configuration)),
                revision,
            },
        )?;
        Ok(revision)
    }
    pub fn clear_files(&self, node: NodeId) -> Result {
        let revision = {
            let session = self.session()?;
            let present = session.present.borrow();
            let glory_render::Props::File(props) = present.tree.node(node)?.descriptor.view().props
            else {
                return Err(RenderError::Unsupported("clear requires a File control").into());
            };
            props.revision
        };
        self.action(Action::ClearFiles { node, revision })
    }
    pub fn remove_file(&self, file: glory_render::FileToken) -> Result {
        self.action(Action::RemoveFile(file))
    }
    pub fn pick_files(&self, node: NodeId) -> Result<u64> {
        let session = self.session()?;
        let (revision, request) = {
            let present = session.present.borrow();
            let glory_render::Props::File(props) = present.tree.node(node)?.descriptor.view().props
            else {
                return Err(RenderError::Unsupported("file picker requires a File control").into());
            };
            (props.revision, present.tree.next_file_request(node)?)
        };
        self.action(Action::PickFiles {
            node,
            revision,
            request,
        })?;
        Ok(request)
    }
    /// Queue an explicit text write from this live Button's accepted source.
    /// The returned identity is strictly increasing for its NodeId lifetime.
    pub fn copy_text(&self, node: NodeId) -> Result<u64> {
        let session = self.session()?;
        let (revision, request) = {
            let present = session.present.borrow();
            let descriptor = present.tree.node(node)?.descriptor.view();
            let source = descriptor
                .semantics
                .as_ref()
                .and_then(|s| s.clipboard.as_ref())
                .ok_or(RenderError::Unsupported("button has no clipboard source"))?;
            (source.revision, present.tree.next_clipboard_request(node)?)
        };
        self.action(Action::CopyText {
            node,
            revision,
            request,
        })?;
        Ok(request)
    }
    /// Queue an exact UTF-16 selection using this Input's current program
    /// revision. Call after set_input_value when formatting changed the value.
    /// Surrogate interiors are invalid; a host may refuse subcluster positions.
    pub fn set_input_selection(
        &self,
        node: NodeId,
        selection: glory_render::TextSelection,
    ) -> Result {
        let session = self.session()?;
        let revision = {
            let present = session.present.borrow();
            let glory_render::Props::Input(input) =
                present.tree.node(node)?.descriptor.view().props
            else {
                return Err(RenderError::Unsupported("text selection requires an Input").into());
            };
            input.revision
        };
        self.action(Action::SelectText {
            node,
            revision,
            selection,
        })
    }
    /// Explicit program document write, even when equal, acknowledges or rejects
    /// a physical draft using a new revision from the live node.
    pub fn set_rich_document(
        &self,
        node: NodeId,
        document: std::sync::Arc<glory_render::RichDocument>,
    ) -> Result<u64> {
        let session = self.session()?;
        session.rich_document(node, document)?;
        Ok(self.rich_editor_value(node)?.1)
    }
    /// Read staged accepted state, without a host query or flush.
    pub fn rich_editor_value(
        &self,
        node: NodeId,
    ) -> Result<(std::sync::Arc<glory_render::RichDocument>, u64)> {
        let session = self.session()?;
        let present = session.present.borrow();
        let glory_render::Props::RichEditor(editor) =
            present.tree.node(node)?.descriptor.view().props
        else {
            return Err(RenderError::Unsupported("rich document requires a RichEditor").into());
        };
        Ok((editor.document.clone(), editor.revision))
    }
    pub fn rich_editor_editable(&self, node: NodeId) -> Result<bool> {
        let session = self.session()?;
        let present = session.present.borrow();
        let descriptor = present.tree.node(node)?.descriptor.view();
        if !matches!(descriptor.props, glory_render::Props::RichEditor(_)) {
            return Err(RenderError::Unsupported("rich edit requires a RichEditor").into());
        }
        Ok(present.tree.active(node)
            && present.tree.enabled(node)
            && !present.tree.inert(node)
            && !descriptor.readonly())
    }
    pub fn set_rich_selection(
        &self,
        node: NodeId,
        selection: glory_render::RichSelection,
    ) -> Result {
        let revision = self.rich_editor_value(node)?.1;
        self.action(Action::SelectRich {
            node,
            revision,
            selection,
        })
    }
    /// Explicit finite plot input support, independent of ordinary Pointer.
    pub fn supports_plot_pointer(&self) -> Result<bool> {
        Ok(self.session()?.renderer.borrow().supports_plot_pointer())
    }
    pub fn capabilities(&self) -> Result<glory_render::Capabilities> {
        Ok(self.session()?.renderer.borrow().capabilities())
    }
    pub fn style_profile(&self) -> Result<glory_style::Profile> {
        Ok(self.session()?.style_profile)
    }
    pub fn is_active(&self, node: NodeId) -> Result<bool> {
        let session = self.session()?;
        let present = session.present.borrow();
        present.tree.node(node)?;
        Ok(present.tree.active(node))
    }
    /// Current semantic enabled ancestry, without a host query or flush. This
    /// is independent of placement/visibility, which `is_active` checks.
    pub fn is_enabled(&self, node: NodeId) -> Result<bool> {
        let session = self.session()?;
        let present = session.present.borrow();
        present.tree.node(node)?;
        Ok(present.tree.enabled(node))
    }
    /// Keep this owned node out of an earlier child's retired-ancestor
    /// coalescing. Its own Owner cleanup still disposes it normally. This lets
    /// that Owner move live foreign ranges before their semantic parent dies;
    /// it does not keep the Owner or its own descendants alive. The marker is
    /// reclaimed whenever the node is disposed, including ancestor disposal.
    pub fn defer_descendant_disposal(&self, node: NodeId) -> Result {
        let session = self.session()?;
        let mut present = session.present.borrow_mut();
        present.tree.node(node)?;
        if present.node_owners.get(&node) != Some(&self.id()) {
            return Err(RenderError::InvalidProps(
                "disposal boundary must belong to the registering Scope",
            )
            .into());
        }
        present.disposal_boundaries.insert(node);
        Ok(())
    }
    /// Current inherited inert state. This reads the logical live tree only.
    pub fn is_inert(&self, node: NodeId) -> Result<bool> {
        let session = self.session()?;
        let present = session.present.borrow();
        present.tree.node(node)?;
        Ok(present.tree.inert(node))
    }
    /// The immediate logical child of parent containing node. Retired focus
    /// targets are normal after removal; physical DOM ancestry is irrelevant.
    pub(crate) fn child_containing(&self, parent: NodeId, node: NodeId) -> Result<Option<NodeId>> {
        let session = self.session()?;
        let present = session.present.borrow();
        present.tree.node(parent)?;
        let mut cursor = node;
        while let Ok(current) = present.tree.node(cursor) {
            if current.parent == Some(parent) {
                return Ok(Some(cursor));
            }
            let Some(next) = current.parent else { break };
            cursor = next;
        }
        Ok(None)
    }
    fn roots(&self) -> Vec<NodeId> {
        let mut roots = self.0.roots.borrow().clone();
        for child in self.0.children.borrow().iter() {
            roots.extend(child.roots.iter().copied());
        }
        roots
    }
}
impl std::ops::Deref for Scope {
    type Target = glory_core::Scope;
    fn deref(&self) -> &Self::Target {
        &self.0.core
    }
}

/// A widget is built once; dynamic props/control flow install owned bindings.
pub trait Widget: 'static {
    #[doc(hidden)]
    fn mount_with_host<'scope, H: crate::WidgetHost<'scope>>(self, host: H) -> H::Output
    where
        Self: Sized,
    {
        host.mount(self)
    }
    /// Lets adapters represent empty optional/fragment content as a range.
    #[doc(hidden)]
    fn is_empty(&self) -> bool {
        false
    }
    #[doc(hidden)]
    fn static_plan(&mut self) -> Result<crate::Plan> {
        Err(RenderError::Unsupported("dynamic widget cannot be a static plan").into())
    }
    fn build(&mut self, scope: &Scope) -> Result {
        if self.is_empty() {
            return Ok(());
        }
        let mut child = self
            .compose(scope)?
            .ok_or(RenderError::Unsupported("widget build"))?;
        child.build(scope)?;
        scope.retain(child)
    }
    /// Function widgets compose once inside their owner, on every host.
    #[doc(hidden)]
    fn compose(&mut self, _scope: &glory_core::Scope) -> Result<Option<Box<dyn Widget>>> {
        Ok(None)
    }
    /// A complete native host path can bypass composition and the semantic
    /// fallback. The host must still call `mount_host` and check its result.
    #[doc(hidden)]
    fn native_host(&self) -> Option<std::any::TypeId> {
        None
    }
    /// Optional adapter fast path; ordinary widgets only implement `build`.
    #[doc(hidden)]
    fn mount_host(&mut self, _scope: &glory_core::Scope, _host: &mut dyn Any) -> Result<bool> {
        Ok(false)
    }
    fn mount(self, parent: &Scope) -> Result<Mounted>
    where
        Self: Sized,
    {
        parent.mount_with(|| self)
    }
    fn show_in(self, parent: &Scope) -> Result
    where
        Self: Sized,
    {
        let mounted = self.mount(parent)?;
        parent.0.children.borrow_mut().push(mounted);
        Ok(())
    }
}

pub struct Mounted {
    scope: Scope,
    roots: Vec<NodeId>,
}
impl Mounted {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }
    pub fn place_before(&self, before: Option<&Self>) -> Result {
        let session = self.scope.session()?;
        let before = before.and_then(|before| before.roots.first()).copied();
        for root in &self.roots {
            session.place(*root, self.scope.0.parent, before)?;
        }
        Ok(())
    }
    pub fn suspend(&self) -> Result {
        let session = self.scope.session()?;
        let mut present = session.present.borrow_mut();
        for root in &self.roots {
            let mutation = Mutation::Suspend { id: *root };
            present.tree.apply(std::slice::from_ref(&mutation))?;
            present.commands.push(mutation);
        }
        Ok(())
    }
}
impl Drop for Mounted {
    fn drop(&mut self) {
        self.scope.0.core.dispose();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiStats {
    pub nodes: usize,
    pub node_slots: usize,
    pub owners: usize,
    pub handlers: usize,
    pub queries: usize,
    pub query_owners: usize,
    pub query_targets: usize,
    pub pending: usize,
    pub disposal_boundaries: usize,
}

pub struct App {
    root: Scope,
    session: Rc<Session>,
}
impl App {
    pub const DEFAULT_SETTLE_PASSES: usize = 8;
    pub const MAX_SETTLE_PASSES: usize = 32;

    /// Observe/flush before drawing, with a strict pass budget. Pending work
    /// yields to the host rather than becoming a runaway error. Adapters opt
    /// into additional local passes; browser RAF and external I/O are not spun.
    pub fn settle(&self, limit: usize) -> Result<Settle> {
        if limit == 0 || limit > Self::MAX_SETTLE_PASSES {
            return Err(Error::SettleLimit {
                requested: limit,
                max: Self::MAX_SETTLE_PASSES,
            });
        }
        let mut turn = Settle::default();
        for _ in 0..limit {
            turn.handled = turn.handled.saturating_add(self.pump()?);
            turn.passes += 1;
            turn.pending = self.session.renderer.borrow().needs_observe()
                || self.session.present.borrow().tree.needs_observe();
            if !turn.pending {
                break;
            }
        }
        Ok(turn)
    }
    /// Pending and idle-spare capacity; excludes batches currently being
    /// processed. Slot/byte counts describe Vec storage, not RSS or live data.
    pub fn buffer_stats(&self) -> crate::BufferStats {
        let p = self.session.present.borrow();
        let commands = p.commands.capacity() + self.session.command_buffer.capacity();
        let actions = p.actions.capacity() + self.session.action_buffer.capacity();
        let listeners = p.listeners.capacity() + self.session.listener_buffer.capacity();
        let inputs = self.session.input_buffer.capacity();
        crate::BufferStats {
            commands,
            actions,
            listeners,
            inputs,
            bytes: commands * size_of::<Mutation>()
                + actions * size_of::<Action>()
                + listeners * size_of::<(NodeId, EventKind, bool)>()
                + inputs * size_of::<Input>(),
        }
    }
    /// Explicit live graph diagnostic; never called by the host frame loop.
    pub fn graph_stats(&self) -> glory_core::GraphStats {
        self.session.runtime.graph_stats()
    }
    pub fn profile(&self) -> Option<Profile> {
        self.session.runtime.profile()
    }
    /// Attach one shared collector to runtime, UI and supported renderer phases.
    /// None stops future spans; snapshots already retained by callers survive.
    pub fn set_profile(&self, profile: Option<Profile>) {
        self.session.runtime.set_profile(profile.clone());
        let previous = self.session.renderer.borrow_mut().set_profile(profile);
        drop(previous);
    }
    /// Construct maps/resources inside the mounted widget's owner. Use this
    /// for repeated root mounting when input signals belong to the app scope.
    pub fn mount_with<W: Widget>(&self, factory: impl FnOnce() -> W) -> Result {
        let built = self.root.mount_with(factory);
        match built {
            Ok(mounted) => {
                self.root.0.children.borrow_mut().push(mounted);
                self.flush()
            }
            Err(error) => {
                self.flush()?;
                Err(error)
            }
        }
    }
    pub fn new<R: Render + 'static>(factory: impl FnOnce(RuntimeId) -> R) -> Self {
        Self::from_runtime(Runtime::new(), factory)
    }
    pub fn with_host<R: Render + 'static>(
        host: Rc<dyn Host>,
        factory: impl FnOnce(RuntimeId) -> R,
    ) -> Self {
        Self::from_runtime(Runtime::with_host(host), factory)
    }
    fn from_runtime<R: Render + 'static>(
        runtime: Runtime,
        factory: impl FnOnce(RuntimeId) -> R,
    ) -> Self {
        let session = Session::new(Rc::new(runtime), factory);
        let root = Scope::new(session.runtime.scope(), &session, None).expect("new UI scope");
        Self { root, session }
    }
    /// Join an adapter-owned runtime under an existing owner.
    #[doc(hidden)]
    pub fn in_runtime<R: Render + 'static>(
        runtime: Rc<Runtime>,
        parent: &glory_core::Scope,
        factory: impl FnOnce(RuntimeId) -> R,
    ) -> Result<Self> {
        Self::in_owner(runtime, parent.id(), factory)
    }
    #[doc(hidden)]
    pub fn in_owner<R: Render + 'static>(
        runtime: Rc<Runtime>,
        parent: InstanceId,
        factory: impl FnOnce(RuntimeId) -> R,
    ) -> Result<Self> {
        if runtime.id() != parent.runtime() || !parent.is_alive() {
            return Err(Error::Gone);
        }
        // Distinct interpreters must never issue aliasing NodeIds even when
        // their reactive sources belong to the same graph.
        let session = Session::with_presentation(runtime, RuntimeId::new(), factory);
        let root = Scope::new(parent.child_scope()?, &session, None)?;
        Ok(Self { root, session })
    }
    #[doc(hidden)]
    pub fn shared_runtime(&self) -> Rc<Runtime> {
        self.session.runtime.clone()
    }
    #[doc(hidden)]
    pub fn set_host_context<T: Any>(&self, context: Rc<T>) {
        let previous = self.session.host_context.borrow_mut().replace(context);
        drop(previous);
    }
    pub fn memory() -> Self {
        Self::new(Memory::new)
    }
    pub fn scope(&self) -> &Scope {
        &self.root
    }
    pub fn runtime(&self) -> &Runtime {
        &self.session.runtime
    }
    pub fn style_profile(&self) -> glory_style::Profile {
        self.session.style_profile
    }
    pub fn runtime_stats(&self) -> RuntimeStats {
        self.session.runtime.stats()
    }
    /// Latest committed backend mutation watermark observed by this App,
    /// including any accepted prefix reported on a partial `Render::apply` failure.
    pub fn applied(&self) -> u64 {
        self.session.applied.get()
    }
    /// Detailed error watermark from a failed `Render::apply`, if any.
    pub fn last_apply_error(&self) -> Option<glory_render::ApplyError> {
        self.session.last_apply_error.borrow().clone()
    }
    /// The semantic model may include staged changes. This is not a screen snapshot.
    pub fn tree(&self) -> Ref<'_, Memory> {
        Ref::map(self.session.present.borrow(), |present| &present.tree)
    }
    pub fn stats(&self) -> UiStats {
        let present = self.session.present.borrow();
        UiStats {
            nodes: present.tree.len(),
            node_slots: present.ids.capacity(),
            owners: present.node_owner_count,
            handlers: present.handlers.values().map(BTreeMap::len).sum(),
            queries: present.queries.len(),
            query_owners: present.query_owner_count,
            query_targets: present.node_queries.len(),
            pending: present.commands.len() + present.actions.len() + present.listeners.len(),
            disposal_boundaries: present.disposal_boundaries.len(),
        }
    }
    pub fn mount(&self, widget: impl Widget) -> Result {
        let built = widget.show_in(&self.root);
        self.flush()?;
        built
    }
    pub fn clear(&self) -> Result {
        let children = std::mem::take(&mut *self.root.0.children.borrow_mut());
        drop(children);
        self.flush()
    }
    pub fn flush(&self) -> Result {
        self.session.flush()
    }
    /// Adapter diagnostic after flushing the shared Runtime. This does not
    /// poll I/O or imply that a frame has been displayed. Host input readiness
    /// is tracked separately by the adapter.
    #[doc(hidden)]
    pub fn has_pending_presentation(&self) -> bool {
        let present = self.session.present.borrow();
        !present.commands.is_empty()
            || !present.actions.is_empty()
            || !present.listeners.is_empty()
            || !self.session.cancelled_queries.borrow().is_empty()
            || self.session.error.borrow().is_some()
            || self.session.faulted.get()
            || present.tree.needs_observe()
            || self.session.renderer.borrow().needs_observe()
    }
}
impl Drop for App {
    fn drop(&mut self) {
        self.root.0.core.dispose();
        let _ = self.session.commit();
        // Dropping outstanding callbacks releases future senders. Do not call
        // application code after the app lifetime has ended.
        self.session.cancelled_queries.borrow_mut().clear();
    }
}

fn file_picker_failure(
    document: glory_render::FileDocumentId,
    revision: u64,
    request: u64,
) -> Event {
    Event::Files(Box::new(glory_render::FileEvent {
        document,
        revision,
        request: Some(request),
        batch: 1,
        origin: glory_render::FileOrigin::Picker,
        outcome: glory_render::FileOutcome::Rejected(glory_render::FileRejection::Failed),
    }))
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn retiring_subtree_emits_one_dispose_and_stops_at_a_live_semantic_parent() {
        let app = App::memory();
        let parent = app
            .scope()
            .create(Descriptor::new(glory_render::Props::View))
            .unwrap();
        let content = app.scope().child_in(parent).unwrap();
        let mounted = crate::view()
            .fill((
                crate::text().content("first"),
                crate::group().fill(crate::input().value("draft")),
            ))
            .mount(&content)
            .unwrap();
        let root = mounted.roots()[0];
        let instance = mounted.scope().id();
        app.flush().unwrap();
        assert!(instance.is_alive());
        drop(mounted);
        assert!(!instance.is_alive());
        assert!(content.id().is_alive());
        assert_eq!(app.stats().nodes, 1);
        assert!(app.tree().node(parent).unwrap().children.is_empty());
        assert_eq!(
            app.session.present.borrow().commands,
            [Mutation::Dispose { id: root }]
        );
        app.flush().unwrap();
        // Arena reuse must not make a retired generational instance live again.
        let replacement = crate::view().mount(&content).unwrap();
        assert!(replacement.scope().id().is_alive());
        assert!(!instance.is_alive());
        drop(replacement);
        app.flush().unwrap();
        assert_eq!(app.stats().nodes, 1);
    }

    /// A backend with an extra content restriction, exercising the public hook
    /// without pulling an HTML/platform dependency into the UI layer.
    struct Guard(Memory);
    impl Render for Guard {
        fn preflight_place(
            &self,
            tree: &Memory,
            child: Subtree<'_>,
            parent: Option<NodeId>,
        ) -> std::result::Result<(), RenderError> {
            if let Some(parent) = parent
                && tree.node(parent)?.descriptor.view().name.as_deref() == Some("restricted")
            {
                let descriptor = match child {
                    Subtree::Plan(plan) => plan.nodes()[0].descriptor.view(),
                    Subtree::New(descriptor) => descriptor,
                    Subtree::Existing(id) => tree.node(id)?.descriptor.view(),
                };
                if descriptor.name.as_deref() == Some("blocked") {
                    return Err(RenderError::Unsupported("guarded child"));
                }
            }
            Ok(())
        }
        fn capabilities(&self) -> glory_render::Capabilities {
            self.0.capabilities()
        }
        fn apply(
            &mut self,
            mutations: &[Mutation],
        ) -> std::result::Result<glory_render::Receipt, glory_render::ApplyError> {
            self.0.apply(mutations)
        }
        fn request(
            &mut self,
            query: Query,
            token: QueryToken,
        ) -> std::result::Result<(), RenderError> {
            self.0.request(query, token)
        }
        fn drain(&mut self, inputs: &mut Vec<Input>) {
            self.0.drain(inputs);
        }
    }

    #[test]
    fn refused_place_and_resume_use_staged_ancestors_and_preserve_model_queue_and_future_moves() {
        for resume in [false, true] {
            let app = App::new(|id| Guard(Memory::new(id)));
            let parent = app
                .scope()
                .create(Descriptor::new(glory_render::Props::View))
                .unwrap();
            let child = crate::view().name("blocked").mount(app.scope()).unwrap();
            let id = child.roots()[0];
            app.flush().unwrap();
            if resume {
                child.suspend().unwrap();
            }
            // The committed adapter still sees the original unrestricted parent.
            app.scope()
                .patch(
                    parent,
                    Patch::Name(glory_render::Change::Set(Some("restricted".into()))),
                )
                .unwrap();
            let before = (app.stats(), app.tree().stats());
            assert_eq!(
                app.session.place(id, Some(parent), None),
                Err(Error::Render(RenderError::Unsupported("guarded child")))
            );
            assert_eq!((app.stats(), app.tree().stats()), before);
            assert_eq!(app.tree().node(id).unwrap().parent, None);
            assert_eq!(app.tree().node(id).unwrap().suspended, resume);
            // The staged descriptor changes again, without a host/commit lookup.
            app.scope()
                .patch(parent, Patch::Name(glory_render::Change::Clear))
                .unwrap();
            app.session.place(id, Some(parent), None).unwrap();
            app.flush().unwrap();
            assert_eq!(app.tree().node(parent).unwrap().children, [id]);
            assert!(app.scope().is_active(id).unwrap());
            drop(child);
            app.flush().unwrap();
            assert!(app.tree().node(parent).unwrap().children.is_empty());
        }
    }
}

#[cfg(test)]
#[path = "buffer_tests.rs"]
mod buffer_tests;
