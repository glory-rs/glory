//! Immutable semantic construction, shared by explicit Rust declarations.
//! There are no instructions, callbacks, reactive handles or host objects here.
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use glory_style::Style;

use crate::{
    Descriptor, DescriptorView, Error, FocusMode, ItemPosition, OptionsRef, Props, Role,
    SharedOptions, TextKind, TextProps,
};

pub const MAX_PLAN_NODES: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct PlanNode {
    pub parent: Option<usize>,
    pub descriptor: Descriptor,
}

/// Cross-thread immutable node descriptor retained inside a [`Plan`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeclaredDescriptor {
    pub props: Props,
    pub classes: Vec<String>,
    pub style: Style,
    pub role: Option<Role>,
    pub name: Option<String>,
    pub focus: FocusMode,
    pub item: Option<ItemPosition>,
    pub options: SharedOptions,
    pub semantics: Option<Box<crate::Semantics>>,
}

impl DeclaredDescriptor {
    #[inline]
    pub fn view(&self) -> DescriptorView<'_> {
        self.into()
    }
    pub fn semantic_id(&self) -> Option<&crate::SemanticId> {
        self.view().semantic_id()
    }
    pub fn hidden(&self) -> bool {
        self.view().hidden()
    }
    pub fn activation_enabled(&self) -> bool {
        self.view().activation_enabled()
    }
    pub fn readonly(&self) -> bool {
        self.view().readonly()
    }
    pub fn field_part(&self) -> Option<crate::FieldPart> {
        self.view().field_part()
    }
    pub fn document_part(&self) -> Option<crate::DocumentPart> {
        self.view().document_part()
    }
    pub fn effective_role(&self) -> Option<Role> {
        self.view().effective_role()
    }
}

impl<'a> From<&'a DeclaredDescriptor> for DescriptorView<'a> {
    fn from(d: &'a DeclaredDescriptor) -> Self {
        Self {
            props: &d.props,
            classes: &d.classes,
            style: &d.style,
            role: d.role,
            name: &d.name,
            focus: d.focus,
            item: d.item,
            options: OptionsRef::Shared(&d.options),
            semantics: &d.semantics,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeclaredNode {
    pub parent: Option<usize>,
    pub descriptor: DeclaredDescriptor,
}

#[derive(Clone, Debug)]
pub struct Plan(Arc<Declaration>);
#[derive(Clone, Debug)]
pub struct WeakPlan(Weak<Declaration>);

/// Only facts about the immutable declaration. No identity, live parent,
/// adapter configuration or instance override may enter this shared storage.
#[derive(Debug)]
struct Declaration {
    nodes: Box<[DeclaredNode]>,
    facts: Box<[Facts]>,
    layers: usize,
    focus_scopes: usize,
    semantic_nodes: Box<[usize]>,
    document_roots: Box<[usize]>,
    choice_roots: Box<[usize]>,
    external_options: bool,
    submission: bool,
}
#[derive(Debug)]
pub(crate) struct Facts {
    pub layer: bool,
    pub live_names: bool,
    // A plan contains at most 256 nodes; zero means no declared focus scope.
    pub focus_nodes: u16,
}
impl Declaration {
    fn new(nodes: Vec<DeclaredNode>) -> Self {
        let mut facts = Vec::with_capacity(nodes.len());
        let mut semantic_nodes = Vec::new();
        let mut document_roots = Vec::new();
        let mut choice_roots = Vec::new();
        let mut document_contexts = Vec::with_capacity(nodes.len());
        let mut choice_contexts = Vec::with_capacity(nodes.len());
        let mut layers = 0;
        let mut focus_scopes = 0;
        let mut external_options = false;
        let mut submission = true;
        for (index, node) in nodes.iter().enumerate() {
            let d = node.descriptor.view();
            submission &= d.semantics.is_none()
                && matches!(
                    d.props,
                    Props::View | Props::Text(_) | Props::Button(_) | Props::Link(_)
                );
            let layer = d.semantics.as_ref().is_some_and(|s| s.layer.is_some());
            let focus = crate::focus_scope::declared(d);
            let live_names = d.semantics.is_some();
            layers += usize::from(layer);
            focus_scopes += usize::from(focus);
            facts.push(Facts {
                layer,
                live_names,
                focus_nodes: u16::from(focus),
            });
            if live_names {
                semantic_nodes.push(index);
            }
            let exposed = node.parent.is_none_or(|parent| {
                document_contexts[parent] && matches!(nodes[parent].descriptor.props, Props::Group)
            });
            document_contexts.push(exposed);
            if exposed {
                document_roots.push(index);
            }
            let owned = node.parent.is_some_and(|parent| choice_contexts[parent]);
            let option = d.semantics.as_ref().is_some_and(|s| s.option.is_some());
            if !owned {
                external_options |= option;
                if option || d.props.interactive() || d.role == Some(crate::Role::Listbox) {
                    choice_roots.push(index);
                }
            }
            choice_contexts.push(owned || d.role == Some(crate::Role::Listbox));
        }
        if focus_scopes > 0 {
            let mut sizes = vec![1u16; nodes.len()];
            for (index, node) in nodes.iter().enumerate().rev() {
                if let Some(parent) = node.parent {
                    sizes[parent] += sizes[index];
                }
                if facts[index].focus_nodes != 0 {
                    facts[index].focus_nodes = sizes[index];
                }
            }
        }
        Self {
            nodes: nodes.into_boxed_slice(),
            facts: facts.into_boxed_slice(),
            layers,
            focus_scopes,
            semantic_nodes: semantic_nodes.into_boxed_slice(),
            document_roots: document_roots.into_boxed_slice(),
            choice_roots: choice_roots.into_boxed_slice(),
            external_options,
            submission,
        }
    }
}
impl Plan {
    /// One root followed by its descendants in parent-before-child order.
    /// Construction validates the complete declaration once; instances still
    /// check live identity/name/context and the selected adapter's limits.
    pub fn new(mut nodes: Vec<PlanNode>) -> Result<Self, Error> {
        if nodes.is_empty() || nodes.len() > MAX_PLAN_NODES {
            return Err(Error::InvalidProps("plan requires 1..=256 nodes"));
        }
        let mut names = HashSet::new();
        let mut contexts = Vec::with_capacity(nodes.len());
        for index in 0..nodes.len() {
            let parent = nodes[index].parent;
            if parent.is_none_or(|parent| parent < index) {
                let mut boxed_parent = parent;
                while let Some(index) = boxed_parent {
                    if !matches!(nodes[index].descriptor.view().props, Props::Group) {
                        break;
                    }
                    boxed_parent = nodes[index].parent;
                }
                crate::document::validate_child(
                    nodes[index].descriptor.view(),
                    boxed_parent.map(|parent| nodes[parent].descriptor.view()),
                    boxed_parent.is_none(),
                )?;
            }
            let context = match parent {
                None if index == 0 => AncestorContext::NONE,
                Some(parent) if parent < index => {
                    let parent_view = nodes[parent].descriptor.view();
                    validate_separator_parent(parent_view)?;
                    validate_legend_parent(nodes[index].descriptor.view(), Some(parent_view))?;
                    validate_parent_accepts_children(parent_view)?;
                    contexts[parent]
                }
                _ => {
                    return Err(Error::InvalidPlacement(
                        "plan parent must precede its child",
                    ));
                }
            };
            let descriptor = &mut nodes[index].descriptor;
            descriptor.normalize_input()?;
            descriptor.validate()?;
            context.validate_descendant(descriptor.view(), true)?;
            if let Some(name) = descriptor.semantic_id()
                && !names.insert(name.clone())
            {
                return Err(Error::InvalidProps("duplicate semantic id"));
            }
            contexts.push(context.extend(descriptor.view()));
        }
        let mut declared = Vec::with_capacity(nodes.len());
        for node in nodes {
            let options = node.descriptor.options.into_shared()?;
            declared.push(DeclaredNode {
                parent: node.parent,
                descriptor: DeclaredDescriptor {
                    props: node.descriptor.props,
                    classes: node.descriptor.classes,
                    style: node.descriptor.style,
                    role: node.descriptor.role,
                    name: node.descriptor.name,
                    focus: node.descriptor.focus,
                    item: node.descriptor.item,
                    options,
                    semantics: node.descriptor.semantics,
                },
            });
        }
        let plan = Self(Arc::new(Declaration::new(declared)));
        crate::choice::validate_plan_owners(&plan, None, true)?;
        Ok(plan)
    }
    pub fn nodes(&self) -> &[DeclaredNode] {
        &self.0.nodes
    }
    pub(crate) fn supports_submission(&self) -> bool {
        self.0.submission
    }
    pub(crate) fn facts(&self, index: usize) -> &Facts {
        &self.0.facts[index]
    }
    pub(crate) fn layers(&self) -> usize {
        self.0.layers
    }
    pub(crate) fn focus_scopes(&self) -> usize {
        self.0.focus_scopes
    }
    /// Declaration indices with a Semantics payload, in construction order.
    /// Adapters can inspect those immutable facets without visiting every
    /// instance. Live overrides still arrive through explicit field patches.
    pub fn semantic_nodes(&self) -> &[usize] {
        &self.0.semantic_nodes
    }
    pub(crate) fn document_roots(&self) -> &[usize] {
        &self.0.document_roots
    }
    pub(crate) fn choice_roots(&self) -> &[usize] {
        &self.0.choice_roots
    }
    pub(crate) fn external_options(&self) -> bool {
        self.0.external_options
    }
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn downgrade(&self) -> WeakPlan {
        WeakPlan(Arc::downgrade(&self.0))
    }
    pub fn identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
}
impl WeakPlan {
    pub fn upgrade(&self) -> Option<Plan> {
        self.0.upgrade().map(Plan)
    }
}
impl PartialEq for Plan {
    fn eq(&self, other: &Self) -> bool {
        self.same(other)
    }
}
impl Eq for Plan {}
impl Hash for Plan {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.identity().hash(state);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AncestorContext {
    pub interactive: bool,
    pub button: bool,
    pub form: bool,
    pub tooltip: bool,
}

impl AncestorContext {
    pub const NONE: Self = Self {
        interactive: false,
        button: false,
        form: false,
        tooltip: false,
    };

    pub fn extend(self, ancestor: crate::DescriptorView<'_>) -> Self {
        Self {
            interactive: self.interactive
                || ancestor.props.interactive()
                || matches!(
                    ancestor.field_part(),
                    Some(crate::FieldPart::Label | crate::FieldPart::Legend)
                ),
            button: self.button || matches!(ancestor.props, Props::Button(_) | Props::File(_)),
            form: self.form || ancestor.field_part() == Some(crate::FieldPart::Form),
            tooltip: self.tooltip
                || matches!(
                    ancestor.role,
                    Some(crate::Role::Tooltip | crate::Role::ProgressBar | crate::Role::Slider)
                ),
        }
    }

    pub const fn is_empty(self, check_form: bool) -> bool {
        !self.interactive && !self.button && !(check_form && self.form) && !self.tooltip
    }

    pub fn validate_descendant(
        self,
        descriptor: crate::DescriptorView<'_>,
        check_form: bool,
    ) -> Result<(), Error> {
        if check_form && self.form && descriptor.field_part() == Some(crate::FieldPart::Form) {
            return Err(Error::InvalidPlacement("forms cannot be nested"));
        }
        validate_context(descriptor, self.interactive, self.button, self.tooltip)
    }
}

pub(crate) fn validate_separator_parent(parent: crate::DescriptorView<'_>) -> Result<(), Error> {
    if parent.role == Some(crate::Role::Separator) {
        return Err(Error::InvalidProps(
            "passive separators cannot contain children",
        ));
    }
    Ok(())
}

pub(crate) fn validate_legend_parent(
    child: crate::DescriptorView<'_>,
    parent: Option<crate::DescriptorView<'_>>,
) -> Result<(), Error> {
    if child.field_part() == Some(crate::FieldPart::Legend)
        && parent.is_none_or(|parent| parent.field_part() != Some(crate::FieldPart::Fieldset))
    {
        return Err(Error::InvalidPlacement(
            "legend requires a direct fieldset parent",
        ));
    }
    Ok(())
}

pub(crate) fn validate_parent_accepts_children(
    parent: crate::DescriptorView<'_>,
) -> Result<(), Error> {
    if !parent.props.accepts_children() {
        return Err(Error::InvalidProps("leaf widget cannot contain children"));
    }
    Ok(())
}

pub(crate) fn validate_context<'a>(
    descriptor: impl Into<crate::DescriptorView<'a>>,
    interactive: bool,
    button: bool,
    tooltip: bool,
) -> Result<(), Error> {
    let descriptor = descriptor.into();
    if tooltip
        && (descriptor.props.interactive()
            || descriptor.focus != FocusMode::Auto
            || matches!(
                descriptor.role,
                Some(
                    crate::Role::Dialog
                        | crate::Role::AlertDialog
                        | crate::Role::Menu
                        | crate::Role::Toolbar
                        | crate::Role::TabList
                        | crate::Role::RadioGroup
                )
            )
            || descriptor.semantics.as_ref().is_some_and(|s| {
                s.layer.is_some()
                    || s.navigation.is_some()
                    || s.tab
                    || s.pressed.is_some()
                    || s.popup.is_some()
                    || s.expanded.is_some()
                    || s.menu_item.is_some()
                    || s.menu_search.is_some()
                    || s.form_action.is_some()
                    || s.swipe_capture.is_some()
            }))
    {
        return Err(Error::InvalidProps(
            "tooltip/progress content must remain passive",
        ));
    }
    if interactive
        && (descriptor.props.interactive()
            || descriptor.focus != FocusMode::Auto
            || descriptor
                .semantics
                .as_ref()
                .is_some_and(|s| s.swipe_capture.is_some()))
    {
        return Err(Error::InvalidProps("interactive controls cannot be nested"));
    }
    if button
        && !matches!(
            descriptor.props,
            Props::Group
                | Props::Text(TextProps {
                    kind: TextKind::Inline | TextKind::Code | TextKind::Kbd | TextKind::Mark,
                    ..
                })
                | Props::Image(_)
                | Props::Graphic(_)
        )
    {
        return Err(Error::InvalidProps(
            "button children must be inline text, images or groups",
        ));
    }
    Ok(())
}
