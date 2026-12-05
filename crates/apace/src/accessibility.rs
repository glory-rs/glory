//! The AccessKit tree follows live semantic identities, not physical wrapper IDs.
//! IDs are never recycled within a document; only the live snapshot is retained.
use super::*;
use ::accesskit::{
    Action as AxAction, ActionData, ActionRequest, Affine, Live, Node, NodeId as AxId,
    Role as AxRole, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use glory_render::{FocusMode, Props, Purpose, Role, TextKind};
use std::collections::{BTreeMap, HashMap, HashSet};

const ROOT: AxId = AxId(0);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Main(NodeId),
    Display(NodeId, EngineId),
    Label(NodeId),
    TreeChildren(NodeId),
    SelectList(NodeId),
    SelectGroup(NodeId, usize),
    SelectOption(NodeId, usize),
}

// Template elements have physical/AX identities only. Semantic outlet ranges
// rejoin the same traversal in their physical order.
type Pending = (
    NodeId,
    AxId,
    Option<AxId>,
    Option<EngineId>,
    bool,
    Option<Rc<str>>,
);
fn display_children(
    state: &State,
    owner: NodeId,
    parent: AxId,
    list: Option<AxId>,
    in_tree: bool,
    inherited_lang: &Option<Rc<str>>,
    physical: &[EngineId],
) -> Result<Vec<Pending>, Error> {
    let mut outlets = HashMap::new();
    for child in &state.mapper.tree().node(owner)?.children {
        let range = state.dom.range(*child)?;
        outlets.insert(range.first, (*child, range.last));
    }
    let mut result = Vec::new();
    let mut index = 0;
    while let Some(node) = physical.get(index) {
        if let Some((child, last)) = outlets.get(node) {
            result.push((*child, parent, list, None, in_tree, inherited_lang.clone()));
            while physical.get(index).is_some_and(|id| id != last) {
                index += 1;
            }
        } else {
            result.push((
                owner,
                parent,
                list,
                Some(*node),
                in_tree,
                inherited_lang.clone(),
            ));
        }
        index += 1;
    }
    Ok(result)
}

struct Relations {
    owner: AxId,
    controls: Option<AxId>,
    active_descendant: Option<AxId>,
    label: Option<AxId>,
    description: Option<AxId>,
    error: Option<AxId>,
    label_text: Option<String>,
    description_text: Option<String>,
    popup: Option<glory_render::PopupKind>,
}
impl Relations {
    fn is_empty(&self) -> bool {
        self.controls.is_none()
            && self.active_descendant.is_none()
            && self.label.is_none()
            && self.description.is_none()
            && self.error.is_none()
            && self.label_text.is_none()
            && self.description_text.is_none()
            && self.popup.is_none()
    }
}

fn needs_relation_pass(d: glory_render::DescriptorView<'_>, s: &glory_render::Semantics) -> bool {
    s.controls.is_some()
        || s.menu_search.is_some()
        || (s.combobox.is_some() && s.expanded == Some(true))
        || s.labelled_by.is_some()
        || (d.name.is_none()
            && (d.document_part() == Some(glory_render::DocumentPart::Table)
                || matches!(
                    d.role,
                    Some(Role::Cell | Role::ColumnHeader | Role::GridCell)
                )
                || matches!(
                    d.document_part(),
                    Some(
                        glory_render::DocumentPart::ColumnHeader
                            | glory_render::DocumentPart::RowHeader
                            | glory_render::DocumentPart::TableCell
                    )
                )))
        || s.described_by.is_some()
        || (s.invalid && s.error_message.is_some())
        || s.popup.is_some()
}

#[derive(PartialEq, Eq)]
struct LastBuild {
    ax_revision: u64,
    scale_bits: u64,
    inset_x_bits: u64,
    inset_y_bits: u64,
    focused: Option<NodeId>,
    raw_focused: Option<EngineId>,
    focus: AxId,
    title: String,
}

struct CachedMainNode {
    node_revision: u64,
    bounds_bits: Option<[u64; 4]>,
    flags: u8,
    language: Option<Rc<str>>,
    base_node: Node,
    label_node: Option<(Key, Node)>,
}

#[derive(Default)]
pub(super) struct Tree {
    next: u64,
    ids: HashMap<Key, AxId>,
    reverse: HashMap<AxId, Key>,
    previous: BTreeMap<AxId, Node>,
    cached_main: HashMap<NodeId, CachedMainNode>,
    pending_reveals: Vec<NodeId>,
    last_build: Option<LastBuild>,
    #[cfg(test)]
    last_reused_nodes: usize,
    #[cfg(test)]
    last_rebuilt_nodes: usize,
}
impl Tree {
    pub(super) fn clear(&mut self) {
        self.ids.clear();
        self.reverse.clear();
        self.previous.clear();
        self.cached_main.clear();
        self.pending_reveals.clear();
        self.last_build = None;
        // A late platform action must never address a new node after reactivation.
    }
    #[cfg(test)]
    pub(super) fn cache_stats(&self) -> (usize, usize, usize) {
        (
            self.last_reused_nodes,
            self.last_rebuilt_nodes,
            self.cached_main.len(),
        )
    }
    fn id(&mut self, key: Key) -> Result<AxId, Error> {
        if let Some(id) = self.ids.get(&key) {
            return Ok(*id);
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or(Error::InvalidProps("AccessKit identity space exhausted"))?;
        let id = AxId(self.next);
        self.ids.insert(key, id);
        self.reverse.insert(id, key);
        Ok(id)
    }
    pub(super) fn build(
        &mut self,
        state: &mut State,
        full: bool,
        inset: (f64, f64),
        title: &str,
    ) -> Result<TreeUpdate, Error> {
        if !full
            && !state.dom.dirty
            && self.pending_reveals.is_empty()
            && !self.previous.is_empty()
            && let Some(last) = &self.last_build
            && last.ax_revision == state.dom.ax_revision
            && last.scale_bits == state.dom.doc.viewport().scale_f64().to_bits()
            && last.inset_x_bits == inset.0.to_bits()
            && last.inset_y_bits == inset.1.to_bits()
            && last.focused == state.focused
            && last.raw_focused == state.dom.doc.get_focussed_node_id()
            && last.title == title
        {
            #[cfg(test)]
            {
                self.last_reused_nodes = 0;
                self.last_rebuilt_nodes = 0;
            }
            return Ok(TreeUpdate {
                tree_id: TreeId::ROOT,
                nodes: Vec::new(),
                tree: None,
                focus: last.focus,
            });
        }
        state.dom.resolve();
        // The UI controller has now committed the logical destination. Only
        // then may native ancestors/viewport use physical row geometry.
        for id in std::mem::take(&mut self.pending_reveals) {
            if state.mapper.tree().active(id) && revealable(state, id) {
                reveal_native(state, id)?;
            }
        }
        state.sync_focus();
        #[cfg(test)]
        let (mut reused_count, mut rebuilt_count) = (0usize, 0usize);
        let mut unchanged_candidates: HashSet<AxId> = HashSet::new();
        let mut nodes = BTreeMap::new();
        let mut root = Node::new(AxRole::Window);
        root.set_label(title);
        root.set_transform(Affine::new([
            state.dom.doc.viewport().scale_f64(),
            0.0,
            0.0,
            state.dom.doc.viewport().scale_f64(),
            inset.0,
            inset.1,
        ]));
        nodes.insert(ROOT, root);
        let mut alive = HashSet::with_capacity(self.ids.len());
        let mut totals: HashMap<AxId, (Option<usize>, bool)> = HashMap::new();
        let mut tree_items = Vec::new();
        let mut relation_owners = Vec::new();
        let mut pending: Vec<Pending> = state
            .mapper
            .tree()
            .roots()
            .iter()
            .rev()
            .map(|id| (*id, ROOT, None, None, false, None))
            .collect();
        while let Some((id, parent, list, raw, in_tree, inherited_lang)) = pending.pop() {
            let semantic = state.mapper.tree().node(id)?;
            if semantic.suspended
                || !state.layers.ax_branch(state.mapper.tree(), id)
                || semantic
                    .descriptor
                    .view()
                    .semantics
                    .as_ref()
                    .is_some_and(|s| s.inert)
            {
                continue;
            }
            let d = semantic.descriptor.view();
            let node_lang = d
                .semantics
                .as_ref()
                .and_then(|s| s.environment.as_ref())
                .map(|env| Rc::<str>::from(env.language.as_str()))
                .or(inherited_lang);
            let next_in_tree = in_tree || d.role == Some(Role::Tree);
            if let Some(physical) = raw {
                let host = state
                    .dom
                    .doc
                    .get_node(physical)
                    .ok_or(Error::NodeGone(id))?;
                if host.element_data().is_none() && !host.is_text_node() {
                    continue;
                }
                if !host.flags.is_in_document()
                    || host
                        .primary_styles()
                        .is_some_and(|s| s.clone_display().is_none())
                {
                    continue;
                }
                let children = host.children.clone();
                let mut node = if let Some(element) = host.element_data() {
                    if element.attr(apace_dom::LocalName::from("aria-hidden")) == Some("true") {
                        continue;
                    }
                    if host
                        .primary_styles()
                        .is_some_and(|s| s.clone_visibility() != Visibility::Visible)
                    {
                        pending.extend(
                            display_children(
                                state,
                                id,
                                parent,
                                list,
                                next_in_tree,
                                &node_lang,
                                &children,
                            )?
                            .into_iter()
                            .rev(),
                        );
                        continue;
                    }
                    let tag = element.name.local.as_ref();
                    let mut node = Node::new(match tag {
                        "button" => AxRole::Button,
                        "h1" => AxRole::Heading,
                        "a" => AxRole::Link,
                        "table" => AxRole::Table,
                        "tr" => AxRole::Row,
                        "td" => AxRole::Cell,
                        _ => AxRole::GenericContainer,
                    });
                    if tag == "h1" {
                        node.set_level(0);
                    }
                    if let Some(label) = element.attr(apace_dom::LocalName::from("aria-label")) {
                        node.set_label(label);
                    } else if matches!(tag, "button" | "a" | "h1") {
                        node.set_label(host.text_content());
                    }
                    if let Some((_, slot)) = state.dom.display_controls.get(&physical) {
                        if element
                            .attr(apace_dom::LocalName::from("disabled"))
                            .is_some()
                            || !state.mapper.tree().enabled(id)
                        {
                            node.set_disabled();
                        }
                        if host.is_focussable() {
                            node.add_action(AxAction::Focus);
                        }
                        if slot.is_some() {
                            node.add_action(AxAction::Click);
                        }
                    }
                    node
                } else if host.is_text_node() {
                    let text = host.text_content();
                    if text.is_empty() {
                        continue;
                    }
                    let mut node = Node::new(AxRole::Label);
                    node.set_value(text);
                    node
                } else {
                    continue;
                };
                // Apace text nodes share their parent's inline layout; asking
                // for a separate element box would panic in the pinned engine.
                if host.element_data().is_some()
                    && let Some(rect) = state.dom.doc.get_client_bounding_rect(physical)
                {
                    node.set_bounds(accesskit::Rect::new(
                        rect.x,
                        rect.y,
                        rect.x + rect.width,
                        rect.y + rect.height,
                    ));
                }
                let key = Key::Display(id, physical);
                let ax = self.id(key)?;
                alive.insert(key);
                nodes
                    .get_mut(&parent)
                    .expect("display AX parent")
                    .push_child(ax);
                nodes.insert(ax, node);
                pending.extend(
                    display_children(state, id, ax, list, next_in_tree, &node_lang, &children)?
                        .into_iter()
                        .rev(),
                );
                continue;
            }
            if !state.layers.allowed(state.mapper.tree(), id) {
                pending.extend(
                    semantic
                        .children
                        .iter()
                        .rev()
                        .map(|child| (*child, parent, list, None, next_in_tree, node_lang.clone())),
                );
                continue;
            }
            if matches!(d.props, Props::Group) {
                if state.dom.displays.contains_key(&id) {
                    pending.extend(
                        display_children(
                            state,
                            id,
                            parent,
                            list,
                            next_in_tree,
                            &node_lang,
                            &state.dom.nodes(id)?,
                        )?
                        .into_iter()
                        .rev(),
                    );
                    continue;
                }
                pending.extend(
                    semantic
                        .children
                        .iter()
                        .rev()
                        .map(|child| (*child, parent, list, None, next_in_tree, node_lang.clone())),
                );
                continue;
            }
            let physical = state.dom.main(id)?;
            let host = state
                .dom
                .doc
                .get_node(physical)
                .ok_or(Error::NodeGone(id))?;
            if !host.flags.is_in_document()
                || host
                    .primary_styles()
                    .is_some_and(|s| s.clone_display().is_none())
            {
                continue;
            }
            if host
                .primary_styles()
                .is_some_and(|s| s.clone_visibility() != Visibility::Visible)
            {
                // Visibility can be overridden by a descendant, unlike display:none.
                pending.extend(
                    semantic
                        .children
                        .iter()
                        .rev()
                        .map(|child| (*child, parent, list, None, next_in_tree, node_lang.clone())),
                );
                continue;
            }
            if matches!(&d.props, Props::Image(p) if p.alternative.is_none()) {
                continue;
            }
            if matches!(d.props, Props::Graphic(p) if p.alternative.is_none()) {
                continue;
            }
            let key = Key::Main(id);
            let ax_id = self.id(key)?;
            alive.insert(key);
            let ax_role = role(d);
            let bounds_rect = state
                .dom
                .doc
                .get_client_bounding_rect(physical)
                .map(|rect| {
                    let own = *host.scroll_offset();
                    ::accesskit::Rect::new(
                        rect.x + own.x,
                        rect.y + own.y,
                        rect.x + own.x + rect.width,
                        rect.y + own.y + rect.height,
                    )
                });
            let bounds_bits = bounds_rect.map(|r| {
                [
                    r.x0.to_bits(),
                    r.y0.to_bits(),
                    r.x1.to_bits(),
                    r.y1.to_bits(),
                ]
            });
            let tree_enabled = state.mapper.tree().enabled(id);
            let control = state.dom.control(id).ok();
            let focus_visible = control.is_some_and(|control| state.dom.focus_visible(control));
            let focus_allowed = tree_enabled && focus_visible && focus_scope::allowed(state, id);
            let control_focussable = focus_allowed
                && (d.focus != FocusMode::Auto
                    || control.is_some_and(|control| {
                        state
                            .dom
                            .doc
                            .get_node(control)
                            .is_some_and(|n| n.is_focussable())
                    }));
            let is_clickable = tree_enabled
                && focus_visible
                && d.activation_enabled()
                && clickable(state, id)
                && !d.readonly();
            let is_revealable = tree_enabled && focus_visible && revealable(state, id);
            let context_flags = u8::from(tree_enabled)
                | (u8::from(focus_visible) << 1)
                | (u8::from(control_focussable) << 2)
                | (u8::from(is_clickable) << 3)
                | (u8::from(is_revealable) << 4);
            let node_revision = state.dom.ax_node_revision(id);
            let cacheable = !next_in_tree
                && ax_role != AxRole::List
                && !matches!(
                    d.props,
                    Props::Input(_) | Props::Check(_) | Props::Select(_)
                )
                && d.semantics
                    .as_ref()
                    .is_none_or(|s| !needs_relation_pass(d, s) && s.tree_item.is_none());
            if cacheable
                && let Some(cached) = self.cached_main.get(&id)
                && cached.node_revision == node_revision
                && cached.bounds_bits == bounds_bits
                && cached.flags == context_flags
                && cached.language.as_deref() == node_lang.as_deref()
            {
                #[cfg(test)]
                {
                    reused_count += 1;
                }
                if let (Some(item), Some(list)) = (d.item, list) {
                    let entry = totals.entry(list).or_insert((item.count, true));
                    entry.1 &= entry.0 == item.count;
                }
                let mut node = cached.base_node.clone();
                let cached_label = cached.label_node.clone();
                if let Some((label_key, label_node)) = cached_label {
                    let label_id = self.id(label_key)?;
                    alive.insert(label_key);
                    node.push_child(label_id);
                    nodes.insert(label_id, label_node);
                    unchanged_candidates.insert(label_id);
                }
                nodes
                    .get_mut(&parent)
                    .expect("live accessibility parent")
                    .push_child(ax_id);
                nodes.insert(ax_id, node);
                unchanged_candidates.insert(ax_id);
                if d.role != Some(Role::Slider) {
                    pending.extend(
                        semantic.children.iter().rev().map(|child| {
                            (*child, ax_id, list, None, next_in_tree, node_lang.clone())
                        }),
                    );
                }
                continue;
            }
            #[cfg(test)]
            {
                rebuilt_count += 1;
            }
            let mut node = Node::new(ax_role);
            if d.role == Some(Role::Separator) {
                node.set_orientation(
                    match d
                        .semantics
                        .as_ref()
                        .and_then(|s| s.separator_axis)
                        .unwrap_or(glory_render::Orientation::Horizontal)
                    {
                        glory_render::Orientation::Horizontal => accesskit::Orientation::Horizontal,
                        glory_render::Orientation::Vertical => accesskit::Orientation::Vertical,
                    },
                );
            }
            if let Some(name) = &d.name {
                node.set_label(normalize_text(name, true).into_owned());
            }
            if !d.activation_enabled() || !tree_enabled {
                node.set_disabled();
            }
            if let Some(s) = &d.semantics {
                if needs_relation_pass(d, s) {
                    relation_owners.push((id, ax_id));
                }
                if s.layer.as_ref().is_some_and(|layer| layer.modal) {
                    node.set_modal();
                }
                if let Some(sort) = s.sort {
                    use glory_render::SortDirection;
                    match sort {
                        SortDirection::None => {}
                        SortDirection::Ascending => {
                            node.set_sort_direction(accesskit::SortDirection::Ascending)
                        }
                        SortDirection::Descending => {
                            node.set_sort_direction(accesskit::SortDirection::Descending)
                        }
                    }
                }
                if let Some(table) = &s.table {
                    use glory_render::TableMetadata;
                    match table {
                        TableMetadata::Table { rows, columns } => {
                            if let Some(rows) = rows.filter(|rows| *rows <= i32::MAX as u32) {
                                node.set_row_count(rows as usize);
                            }
                            if let Some(columns) = columns {
                                node.set_column_count(usize::from(*columns));
                            }
                        }
                        TableMetadata::Row { index } => {
                            if *index < i32::MAX as u32 {
                                node.set_row_index(*index as usize);
                            }
                        }
                        TableMetadata::Cell {
                            row,
                            column,
                            row_span,
                            column_span,
                            ..
                        } => {
                            if *row < i32::MAX as u32 {
                                node.set_row_index(*row as usize);
                            }
                            node.set_column_index(usize::from(*column));
                            node.set_row_span(usize::from(*row_span));
                            node.set_column_span(usize::from(*column_span));
                        }
                    }
                }
                if let Some(spin) = &s.spinbutton {
                    if let Some(min) = spin.min {
                        node.set_min_numeric_value(min);
                    }
                    if let Some(max) = spin.max {
                        node.set_max_numeric_value(max);
                    }
                    if let Some(value) = spin.value {
                        node.set_numeric_value(value);
                    }
                    node.set_numeric_value_step(spin.step);
                    if let Some(text) = &spin.value_text {
                        node.set_value(normalize_text(text, true).into_owned());
                    }
                }
                if let Some(slider) = &s.slider {
                    node.set_min_numeric_value(slider.range.min);
                    node.set_max_numeric_value(slider.range.max);
                    node.set_numeric_value(slider.range.value);
                    node.set_numeric_value_step(slider.step);
                    node.set_orientation(match slider.axis {
                        glory_render::Orientation::Horizontal => accesskit::Orientation::Horizontal,
                        glory_render::Orientation::Vertical => accesskit::Orientation::Vertical,
                    });
                    if let Some(text) = &slider.value_text {
                        node.set_value(normalize_text(text, true).into_owned());
                    }
                }
                if let Some(range) = s.splitter {
                    node.set_min_numeric_value(range.min);
                    node.set_max_numeric_value(range.max);
                    node.set_numeric_value(range.value);
                }
                if let Some(progress) = &s.progress {
                    node.set_min_numeric_value(progress.min);
                    node.set_max_numeric_value(progress.max);
                    if let Some(current) = progress.current {
                        node.set_numeric_value(current);
                    }
                    if let Some(text) = &progress.value_text {
                        node.set_value(normalize_text(text, true).into_owned());
                    }
                    node.set_read_only();
                }
                if s.busy == Some(true) {
                    node.set_busy();
                }
                if let Some(current) = s.current {
                    node.set_aria_current(match current {
                        glory_render::Current::Page => accesskit::AriaCurrent::Page,
                        glory_render::Current::Step => accesskit::AriaCurrent::Step,
                        glory_render::Current::Location => accesskit::AriaCurrent::Location,
                        glory_render::Current::Date => accesskit::AriaCurrent::Date,
                    });
                }
                if s.grid_multiple {
                    node.set_multiselectable();
                }
                if let Some(tree) = s.tree_navigation
                    && tree.multiple
                {
                    node.set_multiselectable();
                }
                if let Some(item) = s.tree_item {
                    node.set_level(usize::from(item.level - 1));
                    node.set_position_in_set(usize::from(item.position));
                    let mut ancestor = semantic.parent;
                    while let Some(current) = ancestor {
                        let parent_node = state.mapper.tree().node(current)?;
                        if parent_node.descriptor.view().role == Some(Role::Tree) {
                            if let Some(tree) = self.ids.get(&Key::Main(current)).copied() {
                                tree_items.push((id, ax_id, parent, tree, item));
                            }
                            break;
                        }
                        ancestor = parent_node.parent;
                    }
                }
                if s.listbox_multiple {
                    node.set_multiselectable();
                }
                if s.required {
                    node.set_required();
                }
                if s.readonly {
                    node.set_read_only();
                }
                if s.invalid {
                    node.set_invalid(accesskit::Invalid::True);
                }
                if let Some(expanded) = s.expanded {
                    node.set_expanded(expanded);
                }
                if let Some(selected) = s.selected {
                    node.set_selected(selected);
                }
                if let Some(checked) = s.tree_checked {
                    node.set_toggled(match checked {
                        glory_render::TreeCheckState::Unchecked => Toggled::False,
                        glory_render::TreeCheckState::Checked => Toggled::True,
                        glory_render::TreeCheckState::Mixed => Toggled::Mixed,
                    });
                }
                if let Some(pressed) = s.pressed {
                    node.set_toggled(if pressed {
                        Toggled::True
                    } else {
                        Toggled::False
                    });
                }
                if matches!(
                    d.role,
                    Some(Role::TabList | Role::Toolbar | Role::RadioGroup)
                ) && let Some(axis) = s.navigation
                {
                    node.set_orientation(match axis {
                        glory_render::Orientation::Horizontal => {
                            ::accesskit::Orientation::Horizontal
                        }
                        glory_render::Orientation::Vertical => ::accesskit::Orientation::Vertical,
                    });
                }
            }
            if let Some(Role::Heading(level)) = d.role {
                node.set_level(usize::from(level - 1));
            }
            if let Some(rect) = bounds_rect {
                node.set_bounds(rect);
            }
            if let Some(item) = d.item {
                // UIA has a one-based i32 position. The pinned Windows adapter
                // adds one after conversion, so i32::MAX itself would overflow.
                // Omit unrepresentable metadata rather than clamp a logical row.
                #[cfg(target_os = "windows")]
                let position = (item.index < i32::MAX as usize).then_some(item.index);
                #[cfg(not(target_os = "windows"))]
                let position = Some(item.index);
                if let Some(position) = position {
                    node.set_position_in_set(position);
                }
                if let Some(list) = list {
                    let entry = totals.entry(list).or_insert((item.count, true));
                    entry.1 &= entry.0 == item.count;
                }
            }
            let list = if node.role() == AxRole::List {
                Some(ax_id)
            } else {
                list
            };
            match &d.props {
                Props::Text(p) => {
                    if matches!(p.kind, TextKind::Inline | TextKind::Kbd) {
                        node.set_value(normalize_text(&p.content, true).into_owned());
                    }
                    if let TextKind::Heading(level) = p.kind {
                        node.set_level(usize::from(level - 1));
                        if d.name.is_none() {
                            node.set_label(normalize_text(&p.content, true).into_owned());
                        }
                    }
                }
                Props::Input(p) => {
                    if let Some(hint) = d.semantics.as_ref().and_then(|s| s.placeholder.as_ref()) {
                        node.set_placeholder(hint.clone());
                    }
                    // Do not even copy raw password bytes into the accessibility cache.
                    if p.purpose != Purpose::Password
                        && !d.semantics.as_ref().is_some_and(|s| {
                            s.spinbutton
                                .as_ref()
                                .is_some_and(|s| s.value_text.is_some())
                        })
                    {
                        node.set_value(state.dom.text_value(id)?);
                    }
                }
                Props::Check(p) => {
                    if d.name.is_none() {
                        node.set_label(normalize_text(&p.label, true).into_owned());
                    }
                    let element = state
                        .dom
                        .control(id)
                        .ok()
                        .and_then(|control| state.dom.doc.get_node(control))
                        .and_then(|node| node.element_data());
                    let checked = element
                        .and_then(|element| element.checkbox_input_checked())
                        .unwrap_or(p.checked);
                    let mixed = element
                        .and_then(|element| element.checkbox_input_indeterminate())
                        .unwrap_or(false);
                    node.set_toggled(if mixed {
                        Toggled::Mixed
                    } else if checked {
                        Toggled::True
                    } else {
                        Toggled::False
                    });
                }
                Props::Image(p) => {
                    if d.name.is_none() {
                        node.set_label(
                            normalize_text(p.alternative.as_deref().unwrap_or_default(), true)
                                .into_owned(),
                        );
                    }
                }
                Props::Graphic(p) => {
                    if d.name.is_none() {
                        node.set_label(
                            normalize_text(p.alternative.as_deref().unwrap_or_default(), true)
                                .into_owned(),
                        );
                    }
                }
                Props::Link(p) => node.set_url(normalize_text(&p.target, true).into_owned()),
                _ => {}
            }
            if matches!(d.effective_role(), Some(Role::Status | Role::Alert)) {
                node.set_live(if d.effective_role() == Some(Role::Alert) {
                    Live::Assertive
                } else {
                    Live::Polite
                });
                node.set_live_atomic();
            }
            if let Some(language) = node_lang.as_deref() {
                node.set_language(language.to_owned());
            }
            if tree_enabled && focus_visible {
                if control_focussable {
                    node.add_action(AxAction::Focus);
                }
                if is_clickable {
                    node.add_action(AxAction::Click);
                }
                if d.semantics
                    .as_ref()
                    .is_some_and(|s| s.splitter.is_some() || s.slider.is_some() && !d.readonly())
                {
                    node.add_action(AxAction::Increment);
                    node.add_action(AxAction::Decrement);
                    node.add_action(AxAction::SetValue);
                }
                if let Some(spin) = d.semantics.as_ref().and_then(|s| s.spinbutton.as_ref())
                    && !d.readonly()
                {
                    if spin.can_increase {
                        node.add_action(AxAction::Increment);
                    }
                    if spin.can_decrease {
                        node.add_action(AxAction::Decrement);
                    }
                }
                if matches!(d.props, Props::Input(_)) && !d.readonly() {
                    node.add_action(AxAction::SetValue);
                }
                if is_revealable {
                    node.add_action(AxAction::ScrollIntoView);
                }
            }
            if let Some(select) = state.dom.range(id)?.select.as_ref() {
                if select.inline {
                    node.set_role(AxRole::ListBox);
                    if select.multiple {
                        node.set_multiselectable();
                    }
                } else {
                    node.set_has_popup(accesskit::HasPopup::Listbox);
                    node.set_expanded(state.dom.open_select == Some(id));
                    let label = select
                        .rows
                        .iter()
                        .position(|r| r.selected)
                        .map(|i| select.option(i).0.label.as_str())
                        .unwrap_or("");
                    node.set_value(label.to_owned());
                    node.set_placeholder(
                        select
                            .options
                            .placeholder
                            .as_deref()
                            .unwrap_or("")
                            .to_owned(),
                    );
                    if state.mapper.tree().enabled(id)
                        && !d.readonly()
                        && focus_scope::allowed(state, id)
                    {
                        node.add_action(AxAction::Click);
                        node.add_action(if state.dom.open_select == Some(id) {
                            AxAction::Collapse
                        } else {
                            AxAction::Expand
                        });
                    }
                }
                if select.inline || state.dom.open_select == Some(id) {
                    let list = if select.inline {
                        ax_id
                    } else {
                        let key = Key::SelectList(id);
                        let list = self.id(key)?;
                        alive.insert(key);
                        node.push_child(list);
                        let mut list_node = Node::new(AxRole::ListBox);
                        list_node.set_labelled_by(vec![ax_id]);
                        nodes.insert(list, list_node);
                        node.set_controls(vec![list]);
                        list
                    };
                    let mut group_index = 0;
                    let mut index = 0;
                    for entry in select.options.entries.iter() {
                        let (count, group_parent) = match entry {
                            glory_render::SelectEntry::Divider => continue,
                            glory_render::SelectEntry::Option(_) => (1, None),
                            glory_render::SelectEntry::Group(group) => {
                                let key = Key::SelectGroup(id, group_index);
                                group_index += 1;
                                let ax = self.id(key)?;
                                alive.insert(key);
                                let mut group_node = Node::new(AxRole::Group);
                                group_node.set_label(group.label.clone());
                                if group.disabled {
                                    group_node.set_disabled();
                                }
                                if list == ax_id {
                                    node.push_child(ax);
                                } else {
                                    nodes.get_mut(&list).expect("select list").push_child(ax);
                                }
                                nodes.insert(ax, group_node);
                                (group.options.len(), Some(ax))
                            }
                        };
                        for _ in 0..count {
                            let key = Key::SelectOption(id, index);
                            let ax = self.id(key)?;
                            alive.insert(key);
                            let (option, disabled) = select.option(index);
                            let mut option_node = Node::new(AxRole::ListBoxOption);
                            option_node.set_label(option.label.clone());
                            option_node.set_selected(select.rows[index].selected);
                            option_node.set_position_in_set(index);
                            option_node.set_size_of_set(select.rows.len());
                            if disabled || !state.mapper.tree().enabled(id) {
                                option_node.set_disabled();
                            } else if !d.readonly() && focus_scope::allowed(state, id) {
                                option_node.add_action(AxAction::Click);
                                option_node.add_action(AxAction::ScrollIntoView);
                            }
                            if let Some(rect) = state
                                .dom
                                .doc
                                .get_client_bounding_rect(select.rows[index].physical)
                            {
                                option_node.set_bounds(accesskit::Rect::new(
                                    rect.x,
                                    rect.y,
                                    rect.x + rect.width,
                                    rect.y + rect.height,
                                ));
                            }
                            let parent = group_parent.unwrap_or(list);
                            if parent == ax_id {
                                node.push_child(ax);
                            } else {
                                nodes
                                    .get_mut(&parent)
                                    .expect("select option parent")
                                    .push_child(ax);
                            }
                            nodes.insert(ax, option_node);
                            if select.cursor == Some(index) {
                                node.set_active_descendant(ax);
                            }
                            index += 1;
                        }
                    }
                }
            }
            let base_for_cache = cacheable.then(|| node.clone());
            // Keep label text as a real child so names composed from label +
            // logical children use the platform's ordinary accessible-name rules.
            let label = match &d.props {
                Props::Button(p) => Some(p.label.as_str()),
                Props::Link(p) => Some(p.label.as_str()),
                Props::Text(p) if !matches!(p.kind, TextKind::Inline | TextKind::Kbd) => {
                    Some(p.content.as_str())
                }
                _ => None,
            };
            let mut cached_label = None;
            if let Some(label) = label.filter(|label| !label.is_empty()) {
                let key = Key::Label(id);
                let label_id = self.id(key)?;
                alive.insert(key);
                let mut text = Node::new(AxRole::Label);
                text.set_value(normalize_text(label, true).into_owned());
                if cacheable {
                    cached_label = Some((key, text.clone()));
                }
                node.push_child(label_id);
                nodes.insert(label_id, text);
            }
            if let Some(base_node) = base_for_cache {
                self.cached_main.insert(
                    id,
                    CachedMainNode {
                        node_revision,
                        bounds_bits,
                        flags: context_flags,
                        language: node_lang.clone(),
                        base_node,
                        label_node: cached_label,
                    },
                );
            } else {
                self.cached_main.remove(&id);
            }
            nodes
                .get_mut(&parent)
                .expect("live accessibility parent")
                .push_child(ax_id);
            nodes.insert(ax_id, node);
            // Slider descendants are presentational, matching the HTML/ARIA
            // range control. Passive track/thumb boxes are never AX children.
            if d.role != Some(Role::Slider) {
                pending.extend(
                    semantic
                        .children
                        .iter()
                        .rev()
                        .map(|child| (*child, ax_id, list, None, next_in_tree, node_lang.clone())),
                );
            }
        }
        // Flat ARIA trees carry explicit levels. AccessKit puts known sibling
        // size on the container, so lower the same live preorder to actual
        // TreeItem/Group ancestry. Scratch stacks contain live identities only;
        // synthetic groups retire as soon as their last live child disappears.
        let mut stacks: HashMap<AxId, Vec<(u8, NodeId, AxId)>> = HashMap::new();
        let mut tree_removals: HashMap<AxId, HashSet<AxId>> = HashMap::new();
        for (id, item_id, old_parent, tree, item) in tree_items {
            let stack = stacks.entry(tree).or_default();
            while stack
                .last()
                .is_some_and(|(level, _, _)| *level >= item.level)
            {
                stack.pop();
            }
            let container = if item.level == 1 {
                Some(tree)
            } else if let Some((_, parent, parent_id)) = stack
                .last()
                .copied()
                .filter(|(level, _, _)| *level + 1 == item.level)
            {
                let key = Key::TreeChildren(parent);
                let group = self.id(key)?;
                alive.insert(key);
                if let std::collections::btree_map::Entry::Vacant(entry) = nodes.entry(group) {
                    entry.insert(Node::new(AxRole::Group));
                    nodes
                        .get_mut(&parent_id)
                        .expect("live tree parent")
                        .push_child(group);
                }
                Some(group)
            } else {
                None
            };
            if let Some(container) = container {
                let count = Some(usize::from(item.count));
                let entry = totals.entry(container).or_insert((count, true));
                entry.1 &= entry.0 == count;
                if old_parent != container {
                    tree_removals.entry(old_parent).or_default().insert(item_id);
                    nodes
                        .get_mut(&container)
                        .expect("live tree container")
                        .push_child(item_id);
                }
            }
            stack.push((item.level, id, item_id));
        }
        for (parent, removed) in tree_removals {
            if let Some(parent) = nodes.get_mut(&parent) {
                let children = parent
                    .children()
                    .iter()
                    .copied()
                    .filter(|id| !removed.contains(id))
                    .collect::<Vec<_>>();
                parent.set_children(children);
            }
        }
        for (list, (count, consistent)) in totals {
            if consistent && let Some(count) = count {
                nodes
                    .get_mut(&list)
                    .expect("list exists")
                    .set_size_of_set(count);
            }
        }
        // All accessible target IDs now exist. Resolve only live, exported
        // nodes collected in deterministic preorder; forward references and
        // hidden targets allocate no AX history.
        let mut relations = Vec::with_capacity(relation_owners.len());
        for (id, ax_id) in relation_owners {
            let d = state.mapper.tree().node(id)?.descriptor.view();
            let Some(s) = &d.semantics else { continue };
            let resolve = |name: &glory_render::SemanticId| {
                state
                    .mapper
                    .tree()
                    .named(name)
                    .and_then(|target| self.ids.get(&Key::Main(target)).copied())
                    .filter(|target| nodes.contains_key(target))
            };
            let controls = s.controls.as_ref().and_then(resolve);
            let active_descendant =
                if s.menu_search.is_some() || (s.combobox.is_some() && s.expanded == Some(true)) {
                    state
                        .mapper
                        .tree()
                        .resolve_active_descendant(id)?
                        .and_then(|option| self.ids.get(&Key::Main(option)).copied())
                        .filter(|target| nodes.contains_key(target))
                } else {
                    None
                };
            let label = s.labelled_by.as_ref().and_then(resolve).or_else(|| {
                if d.name.is_some() || d.document_part() != Some(glory_render::DocumentPart::Table)
                {
                    return None;
                }
                // HTML tables receive their intrinsic name from a live caption.
                // Cross only transparent Groups; row contents are not captions.
                let mut pending = state
                    .mapper
                    .tree()
                    .node(id)
                    .ok()?
                    .children
                    .iter()
                    .copied()
                    .collect::<Vec<_>>();
                while let Some(child) = pending.pop() {
                    let child_node = state.mapper.tree().node(child).ok()?;
                    let descriptor = child_node.descriptor.view();
                    if matches!(descriptor.props, Props::Group) {
                        pending.extend(child_node.children.iter().rev().copied());
                    } else if descriptor.document_part()
                        == Some(glory_render::DocumentPart::TableCaption)
                    {
                        return self
                            .ids
                            .get(&Key::Main(child))
                            .copied()
                            .filter(|target| nodes.contains_key(target));
                    }
                }
                None
            });
            let description = s.described_by.as_ref().and_then(resolve);
            let error = s
                .error_message
                .as_ref()
                .filter(|_| s.invalid)
                .and_then(resolve);
            // Consumer naming does not recurse through a structural Label or
            // a generic description wrapper. Derive text from exported live
            // content only; never read editor values (especially passwords).
            let label_text = label
                .and_then(|target| relation_text(&nodes, target))
                .or_else(|| {
                    if matches!(
                        d.role,
                        Some(Role::Cell | Role::ColumnHeader | Role::GridCell)
                    ) || matches!(
                        d.document_part(),
                        Some(
                            glory_render::DocumentPart::ColumnHeader
                                | glory_render::DocumentPart::RowHeader
                                | glory_render::DocumentPart::TableCell
                        )
                    ) {
                        relation_text(&nodes, ax_id)
                    } else {
                        None
                    }
                });
            let mut description_text = description.and_then(|target| relation_text(&nodes, target));
            if let Some(error) = error.and_then(|target| relation_text(&nodes, target)) {
                if let Some(description) = &mut description_text {
                    description.push(' ');
                    description.push_str(&error);
                } else {
                    description_text = Some(error);
                }
            }
            let entry = Relations {
                owner: ax_id,
                controls,
                active_descendant,
                label,
                description,
                error,
                label_text: label_text.filter(|_| d.name.is_none()),
                description_text,
                popup: s.popup,
            };
            if !entry.is_empty() {
                relations.push(entry);
            }
        }
        // Read text before installing any derived names, so relation cycles
        // cannot depend on application order.
        for relation in relations {
            if let Some(node) = nodes.get_mut(&relation.owner) {
                if let Some(target) = relation.controls {
                    node.set_controls(vec![target]);
                }
                if let Some(target) = relation.active_descendant {
                    node.set_active_descendant(target);
                }
                if let Some(target) = relation.label {
                    node.set_labelled_by(vec![target]);
                }
                if let Some(text) = relation.label_text {
                    node.set_label(text);
                }
                if let Some(target) = relation.description {
                    node.set_described_by(vec![target]);
                }
                if let Some(target) = relation.error {
                    node.set_error_message(target);
                    node.push_described_by(target);
                }
                if let Some(text) = relation.description_text {
                    node.set_description(text);
                }
                if let Some(popup) = relation.popup {
                    node.set_has_popup(match popup {
                        glory_render::PopupKind::Dialog => accesskit::HasPopup::Dialog,
                        glory_render::PopupKind::Menu => accesskit::HasPopup::Menu,
                        glory_render::PopupKind::Listbox => accesskit::HasPopup::Listbox,
                        glory_render::PopupKind::Tree => accesskit::HasPopup::Tree,
                    });
                }
            }
        }
        if alive.len() < self.ids.len() {
            let reverse = &mut self.reverse;
            self.ids.retain(|key, id| {
                let keep = alive.contains(key);
                if !keep {
                    reverse.remove(id);
                }
                keep
            });
            self.cached_main
                .retain(|id, _| alive.contains(&Key::Main(*id)));
        }
        #[cfg(test)]
        {
            self.last_reused_nodes = reused_count;
            self.last_rebuilt_nodes = rebuilt_count;
        }
        let focus = state
            .focused
            .and_then(|id| self.ids.get(&Key::Main(id)).copied())
            .or_else(|| {
                state.dom.doc.get_focussed_node_id().and_then(|physical| {
                    state
                        .dom
                        .display_controls
                        .get(&physical)
                        .and_then(|(owner, _)| {
                            self.ids.get(&Key::Display(*owner, physical)).copied()
                        })
                })
            })
            .unwrap_or(ROOT);
        let initial = full || self.previous.is_empty();
        let changed = if initial {
            nodes.iter().map(|(id, node)| (*id, node.clone())).collect()
        } else {
            let mut previous = self.previous.iter().peekable();
            let mut changed = Vec::new();
            for (id, node) in &nodes {
                while previous.peek().is_some_and(|(prev_id, _)| *prev_id < id) {
                    previous.next();
                }
                if previous.peek().is_some_and(|(prev_id, prev_node)| {
                    *prev_id == id
                        && ((unchanged_candidates.contains(id)
                            && prev_node.children() == node.children())
                            || *prev_node == node)
                }) {
                    previous.next();
                } else {
                    changed.push((*id, node.clone()));
                }
            }
            changed
        };
        self.previous = nodes;
        self.last_build = Some(LastBuild {
            ax_revision: state.dom.ax_revision,
            scale_bits: state.dom.doc.viewport().scale_f64().to_bits(),
            inset_x_bits: inset.0.to_bits(),
            inset_y_bits: inset.1.to_bits(),
            focused: state.focused,
            raw_focused: state.dom.doc.get_focussed_node_id(),
            focus,
            title: title.to_owned(),
        });
        Ok(TreeUpdate {
            tree_id: TreeId::ROOT,
            nodes: changed,
            tree: initial.then(|| TreeInfo::new(ROOT)),
            focus,
        })
    }
    pub(super) fn action(
        &mut self,
        state: &mut State,
        request: &ActionRequest,
    ) -> Result<bool, Error> {
        if request.target_tree != TreeId::ROOT {
            return Ok(false);
        }
        let key = self.reverse.get(&request.target_node).copied();
        if let Some(Key::Display(owner, control)) = key {
            if request.data.is_some()
                || state
                    .dom
                    .display_controls
                    .get(&control)
                    .is_none_or(|(id, _)| *id != owner)
                || !state.mapper.tree().active(owner)
                || !state.mapper.tree().enabled(owner)
                || !state.layers.allowed(state.mapper.tree(), owner)
            {
                return Ok(false);
            }
            state.dom.resolve();
            if !state.dom.focus_visible(control)
                || state
                    .dom
                    .doc
                    .get_node(control)
                    .and_then(|n| n.element_data())
                    .is_none_or(|e| e.attr(apace_dom::LocalName::from("disabled")).is_some())
            {
                return Ok(false);
            }
            match request.action {
                AxAction::Focus => {
                    if !focus_scope::allowed(state, owner) {
                        return Ok(false);
                    }
                    if !state
                        .dom
                        .doc
                        .get_node(control)
                        .is_some_and(|node| node.is_focussable())
                    {
                        return Ok(false);
                    }
                    if state.dom.doc.set_focus_to(control) {
                        state.dom.invalidate();
                    }
                }
                AxAction::Click => {
                    let Some((_, Some(slot))) = state.dom.display_controls.get(&control) else {
                        return Ok(false);
                    };
                    if state
                        .subscriptions
                        .contains(&(owner, EventKind::DisplayClick))
                    {
                        state.inputs.push(Input::Event {
                            node: owner,
                            event: Event::DisplayClick(*slot),
                        });
                    }
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if let Some(Key::SelectOption(id, index)) = key {
            let Some(select) = state.dom.ranges.get(&id).and_then(|r| r.select.as_ref()) else {
                return Ok(false);
            };
            if (!select.inline && state.dom.open_select != Some(id))
                || index >= select.rows.len()
                || select.option(index).1
                || !native_select::available(state, id)
                || !state.dom.focus_visible(state.dom.control(id)?)
            {
                return Ok(false);
            }
            let inline = select.inline;
            match request.action {
                AxAction::Click if request.data.is_none() => {
                    state.focus(id)?;
                    native_select::choose(state, id, index, true, false)?;
                    if !inline {
                        native_select::close(&mut state.dom);
                    }
                }
                AxAction::ScrollIntoView
                    if matches!(request.data, None | Some(ActionData::ScrollHint(_))) =>
                {
                    native_select::reveal_row(state, id, index);
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        let Some(Key::Main(id)) = key else {
            return Ok(false);
        };
        if !state.mapper.tree().active(id) {
            return Ok(false);
        }
        let d = state.mapper.tree().node(id)?.descriptor.view();
        if !state.mapper.tree().enabled(id)
            || !state.layers.allowed(state.mapper.tree(), id)
            || d.readonly() && matches!(request.action, AxAction::SetValue | AxAction::Click)
        {
            return Ok(false);
        }
        state.dom.resolve();
        let control = state.dom.control(id)?;
        if !state.dom.focus_visible(control) {
            return Ok(false);
        }
        if matches!(d.props, Props::Select(_)) && request.data.is_none() {
            if d.readonly() {
                return Ok(false);
            }
            if state.dom.range(id)?.select.as_ref().expect("select").inline
                && matches!(
                    request.action,
                    AxAction::Expand | AxAction::Collapse | AxAction::Click
                )
            {
                return Ok(false);
            }
            match request.action {
                AxAction::Expand | AxAction::Click => {
                    state.focus(id)?;
                    if request.action == AxAction::Click && state.dom.open_select == Some(id) {
                        native_select::close(&mut state.dom);
                    } else {
                        native_select::open(state, id)?;
                    }
                    return Ok(true);
                }
                AxAction::Collapse => {
                    native_select::close(&mut state.dom);
                    return Ok(true);
                }
                _ => {}
            }
        }
        match (&request.action, &request.data) {
            (AxAction::Increment, None)
            | (AxAction::Decrement, None)
            | (AxAction::SetValue, Some(ActionData::NumericValue(_)))
                if d.semantics.as_ref().is_some_and(|s| s.spinbutton.is_some()) =>
            {
                if d.readonly() {
                    return Ok(false);
                }
                let command = match (&request.action, &request.data) {
                    (AxAction::Increment, _) => glory_render::RangeCommand::Increase,
                    (AxAction::Decrement, _) => glory_render::RangeCommand::Decrease,
                    (_, Some(ActionData::NumericValue(value))) => {
                        glory_render::RangeCommand::Set(*value)
                    }
                    _ => unreachable!(),
                };
                let spin = d
                    .semantics
                    .as_ref()
                    .and_then(|s| s.spinbutton.as_ref())
                    .expect("spin action branch");
                if matches!(command, glory_render::RangeCommand::Increase) && !spin.can_increase
                    || matches!(command, glory_render::RangeCommand::Decrease) && !spin.can_decrease
                {
                    return Ok(false);
                }
                let event = Event::Spin { from: id, command };
                event.validate_payload(id, d)?;
                state.inputs.push(Input::Event { node: id, event });
            }
            (AxAction::Increment, None)
            | (AxAction::Decrement, None)
            | (AxAction::SetValue, Some(ActionData::NumericValue(_)))
                if d.semantics.as_ref().is_some_and(|s| {
                    s.splitter.is_some() || s.slider.is_some() && !d.readonly()
                }) =>
            {
                let command = match (&request.action, &request.data) {
                    (AxAction::Increment, _) => glory_render::RangeCommand::Increase,
                    (AxAction::Decrement, _) => glory_render::RangeCommand::Decrease,
                    (_, Some(ActionData::NumericValue(value))) => {
                        glory_render::RangeCommand::Set(*value)
                    }
                    _ => unreachable!(),
                };
                let event = Event::Range { from: id, command };
                event.validate_payload(id, d)?;
                state.inputs.push(Input::Event { node: id, event });
            }
            (AxAction::ScrollIntoView, None | Some(ActionData::ScrollHint(_)))
                if revealable(state, id) =>
            {
                // The list owns logical coordinates, including a distant focus
                // pin. Native geometry cannot reconstruct its logical offset.
                state.inputs.push(Input::Event {
                    node: id,
                    event: Event::Navigate {
                        from: id,
                        command: glory_render::Navigation::Reveal,
                    },
                });
                if !self.pending_reveals.contains(&id) {
                    self.pending_reveals.push(id);
                }
                state.dom.invalidate();
            }
            (AxAction::Focus, None) => state.focus(id)?,
            (AxAction::Click, None) if clickable(state, id) => activate_control(state, id),
            (AxAction::SetValue, Some(ActionData::Value(value)))
                if matches!(d.props, Props::Input(_)) =>
            {
                let multiline = matches!(&d.props, Props::Input(p) if p.multiline);
                let value = normalize_text(value, multiline).into_owned();
                state.end_editing(id)?;
                state.dom.doc.with_text_input(control, |mut driver| {
                    driver.select_all();
                    driver.insert_or_replace_selection(&value);
                });
                let event = editing::text_event(state, id, &value)?;
                state.inputs.push(Input::Event { node: id, event });
                state.dom.invalidate();
            }
            _ => return Err(Error::Unsupported("AccessKit action/data on this target")),
        }
        Ok(true)
    }
}

fn reveal_native(state: &mut State, id: NodeId) -> Result<(), Error> {
    super::super::scroll_into_view::reveal(state, id)
}

fn revealable(state: &State, id: NodeId) -> bool {
    use glory_render::VirtualPart;
    let tree = state.mapper.tree();
    let Ok(node) = tree.node(id) else {
        return false;
    };
    if node.descriptor.view().options.get::<VirtualPart>() != Some(&VirtualPart::Row) {
        return false;
    }
    let mut cursor = node.parent;
    while let Some(id) = cursor {
        let Ok(node) = tree.node(id) else {
            return false;
        };
        if node.descriptor.view().options.get::<VirtualPart>() == Some(&VirtualPart::Root) {
            return state.subscriptions.contains(&(id, EventKind::Navigate));
        }
        cursor = node.parent;
    }
    false
}

#[cfg(test)]
#[path = "accessibility_tests.rs"]
mod tests;

fn clickable(state: &State, id: NodeId) -> bool {
    state.mapper.tree().node(id).is_ok_and(|node| {
        matches!(
            node.descriptor.view().props,
            Props::Button(_) | Props::Check(_) | Props::Link(_)
        )
    }) || state.subscriptions.contains(&(id, EventKind::Activate))
}
fn relation_text(nodes: &BTreeMap<AxId, Node>, target: AxId) -> Option<String> {
    let mut pending = vec![target];
    let mut text = String::new();
    while let Some(id) = pending.pop() {
        let Some(node) = nodes.get(&id) else { continue };
        let content = node.label().or_else(|| {
            (node.role() == AxRole::Label)
                .then(|| node.value())
                .flatten()
        });
        if let Some(content) = content.filter(|value| !value.is_empty()) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(content);
        } else {
            pending.extend(node.children().iter().rev().copied());
        }
    }
    (!text.is_empty()).then_some(text)
}

fn role(d: glory_render::DescriptorView<'_>) -> AxRole {
    if let Some(part) = d.document_part() {
        return match part {
            glory_render::DocumentPart::Blockquote => AxRole::Blockquote,
            glory_render::DocumentPart::OrderedList | glory_render::DocumentPart::UnorderedList => {
                AxRole::List
            }
            glory_render::DocumentPart::ListItem => AxRole::ListItem,
            glory_render::DocumentPart::DescriptionList => AxRole::DescriptionList,
            glory_render::DocumentPart::Term => AxRole::Term,
            glory_render::DocumentPart::Definition => AxRole::Definition,
            glory_render::DocumentPart::Table => AxRole::Table,
            glory_render::DocumentPart::TableCaption => AxRole::Caption,
            glory_render::DocumentPart::TableHead
            | glory_render::DocumentPart::TableBody
            | glory_render::DocumentPart::TableFoot => AxRole::RowGroup,
            glory_render::DocumentPart::TableRow => AxRole::Row,
            glory_render::DocumentPart::ColumnHeader => AxRole::ColumnHeader,
            glory_render::DocumentPart::RowHeader => AxRole::RowHeader,
            glory_render::DocumentPart::TableCell => AxRole::Cell,
            glory_render::DocumentPart::Strong
            | glory_render::DocumentPart::Emphasis
            | glory_render::DocumentPart::Strikethrough => AxRole::GenericContainer,
        };
    }
    if let Some(part) = d.field_part() {
        return match part {
            glory_render::FieldPart::Form => AxRole::Form,
            glory_render::FieldPart::Fieldset => AxRole::Group,
            _ => AxRole::Label,
        };
    }
    if d.semantics.as_ref().is_some_and(|s| s.tab) {
        return AxRole::Tab;
    }
    // AccessKit's protected-text role must survive an input refinement.
    if matches!(d.props, Props::Input(p) if p.purpose == Purpose::Password) {
        return AxRole::PasswordInput;
    }
    if let Some(kind) = d.semantics.as_ref().and_then(|s| s.combobox) {
        return if kind == glory_render::ComboboxKind::Select {
            AxRole::ComboBox
        } else {
            AxRole::EditableComboBox
        };
    }
    if d.semantics.as_ref().is_some_and(|s| s.option.is_some()) {
        return AxRole::ListBoxOption;
    }
    if let Some(item) = d.semantics.as_ref().and_then(|s| s.menu_item.as_ref()) {
        return match item.kind {
            glory_render::MenuItemKind::Action => AxRole::MenuItem,
            glory_render::MenuItemKind::Checkbox => AxRole::MenuItemCheckBox,
            glory_render::MenuItemKind::Radio => AxRole::MenuItemRadio,
        };
    }
    match &d.props {
        Props::View => match d.effective_role() {
            Some(Role::Group) => AxRole::Group,
            Some(Role::ProgressBar) => AxRole::ProgressIndicator,
            Some(Role::Slider) => AxRole::Slider,
            Some(Role::SpinButton) => AxRole::SpinButton,
            Some(Role::Separator) => AxRole::Splitter,
            Some(Role::Main) => AxRole::Main,
            Some(Role::Navigation) => AxRole::Navigation,
            Some(Role::Section) => AxRole::Region,
            Some(Role::List) => AxRole::List,
            Some(Role::ListItem) => AxRole::ListItem,
            Some(Role::Status) => AxRole::Status,
            Some(Role::Alert) => AxRole::Alert,
            Some(Role::Table) => AxRole::Table,
            Some(Role::Grid) => AxRole::Grid,
            Some(Role::GridCell) => AxRole::GridCell,
            Some(Role::Tree) => AxRole::Tree,
            Some(Role::TreeItem) => AxRole::TreeItem,
            Some(Role::Row) => AxRole::Row,
            Some(Role::ColumnHeader) => AxRole::ColumnHeader,
            Some(Role::Cell) => AxRole::Cell,
            Some(Role::Dialog) => AxRole::Dialog,
            Some(Role::AlertDialog) => AxRole::AlertDialog,
            Some(Role::Tooltip) => AxRole::Tooltip,
            Some(Role::TabList) => AxRole::TabList,
            Some(Role::TabPanel) => AxRole::TabPanel,
            Some(Role::RadioGroup) => AxRole::RadioGroup,
            Some(Role::Toolbar) => AxRole::Toolbar,
            Some(Role::Banner) => AxRole::Banner,
            Some(Role::ContentInfo) => AxRole::ContentInfo,
            Some(Role::Menu) => AxRole::Menu,
            Some(Role::Menubar) => AxRole::MenuBar,
            Some(Role::Listbox) => AxRole::ListBox,
            Some(Role::Heading(_)) => AxRole::Heading,
            None => AxRole::GenericContainer,
        },
        Props::Text(p) => match p.kind {
            TextKind::Heading(_) => AxRole::Heading,
            TextKind::Paragraph => AxRole::Paragraph,
            TextKind::Inline => AxRole::Label,
            TextKind::Code => AxRole::Code,
            TextKind::Kbd => AxRole::Label,
            TextKind::Mark => AxRole::Mark,
        },
        Props::Button(_) | Props::File(_) => AxRole::Button,
        Props::Select(_) => AxRole::ComboBox,
        Props::Input(_) if d.semantics.as_ref().is_some_and(|s| s.spinbutton.is_some()) => {
            AxRole::SpinButton
        }
        Props::Input(p) if p.multiline => AxRole::MultilineTextInput,
        Props::Input(p) => match p.purpose {
            Purpose::Password => AxRole::PasswordInput,
            Purpose::Email => AxRole::EmailInput,
            Purpose::Url => AxRole::UrlInput,
            Purpose::Search => AxRole::SearchInput,
            Purpose::Tel => AxRole::PhoneNumberInput,
            Purpose::Text | Purpose::Number => AxRole::TextInput,
        },
        Props::Check(p) if p.mode == glory_render::CheckMode::Switch => AxRole::Switch,
        Props::Check(p) if p.mode == glory_render::CheckMode::Radio => AxRole::RadioButton,
        Props::Check(_) => AxRole::CheckBox,
        Props::Image(_) => AxRole::Image,
        Props::Graphic(_) => AxRole::Image,
        Props::Link(_) => AxRole::Link,
        Props::RichEditor(_) => unreachable!("native rich editing is rejected during preflight"),
        Props::Group => unreachable!("transparent group"),
    }
}
