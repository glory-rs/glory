use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use glory_core::{Cage, Vary};
use glory_render::{
    Action, Event, EventKind, NodeId, Query, QueryToken, QueryValue, Semantics, TextSelection,
};
use glory_style::{Length, Style};

use super::{Command, Edit, MAX_MARKDOWN_BYTES, edit};
use crate::{Error, Result, Scope, WeakScope, Widget};

const HISTORY_ENTRIES: usize = 64;
const HISTORY_BYTES: usize = 4 * MAX_MARKDOWN_BYTES;
type Changed = Box<dyn FnMut(String)>;

#[derive(Clone, Copy)]
enum Operation {
    Edit,
    Undo,
    Redo,
}
struct Pending {
    edit: Edit,
    before: TextSelection,
    operation: Operation,
    restore: bool,
    projection: Option<Projection>,
}
#[derive(Clone)]
struct Projection {
    physical: String,
    selection: TextSelection,
}
fn difference(before: &str, after: &str) -> (TextSelection, String, TextSelection) {
    let prefix = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let suffix = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let start = before[..prefix].encode_utf16().count();
    let end = before[..before.len() - suffix].encode_utf16().count();
    let inserted = after[prefix..after.len() - suffix].to_owned();
    let caret = start + inserted.encode_utf16().count();
    (
        TextSelection {
            start,
            end,
            ..Default::default()
        },
        inserted,
        TextSelection {
            start: caret,
            end: caret,
            ..Default::default()
        },
    )
}
struct State {
    scope: WeakScope,
    node: Cage<Option<NodeId>>,
    source: Vary<String>,
    local: Option<Cage<String>>,
    accepted: RefCell<Edit>,
    enabled: Vary<bool>,
    readonly: Vary<bool>,
    composing: Cage<bool>,
    composition_base: RefCell<Option<String>>,
    pulse: Cage<u64>,
    pending: RefCell<Option<Pending>>,
    changed: RefCell<Option<Changed>>,
    undo: RefCell<VecDeque<Edit>>,
    redo: RefCell<VecDeque<Edit>>,
    history: Cage<(bool, bool)>,
    request: Cell<Option<QueryToken>>,
    max_bytes: usize,
}
fn bounded_push(history: &mut VecDeque<Edit>, entry: Edit) {
    history.push_back(entry);
    while history.len() > HISTORY_ENTRIES
        || history.iter().map(|edit| edit.value.len()).sum::<usize>() > HISTORY_BYTES
    {
        history.pop_front();
    }
}
impl State {
    fn available(&self) -> Result<bool> {
        let scope = self.scope.upgrade().ok_or(Error::Gone)?;
        let node = self.node.try_get()?.ok_or(Error::Gone)?;
        Ok(self.enabled.try_get()?
            && !self.readonly.try_get()?
            && !self.composing.try_get()?
            && scope.is_enabled(node)?
            && scope.is_active(node)?)
    }
    fn propose(
        &self,
        edit: Edit,
        before: TextSelection,
        operation: Operation,
        restore: bool,
    ) -> Result {
        if !self.available()? {
            return Ok(());
        }
        if edit.value.len() > self.max_bytes || edit.value.contains('\0') {
            return Err(glory_render::Error::InvalidProps(
                "Markdown source exceeds its configured budget",
            )
            .into());
        }
        edit.selection.byte_range(&edit.value)?;
        let projection = restore.then(|| Projection {
            physical: self.source.get(),
            selection: before,
        });
        // Several native edits may share one host tick. The history entry is
        // the value accepted at its start, so retain that value's selection.
        let before = self
            .pending
            .borrow()
            .as_ref()
            .filter(|pending| {
                matches!(operation, Operation::Edit)
                    && matches!(pending.operation, Operation::Edit)
                    && pending.edit.value == self.source.get()
            })
            .map_or(before, |pending| pending.before);
        *self.pending.borrow_mut() = Some(Pending {
            edit: edit.clone(),
            before,
            operation,
            restore,
            projection,
        });
        if let Some(local) = self.local {
            local.try_revise(|value| *value = edit.value.clone())?;
        }
        let owner = self.scope.upgrade().ok_or(Error::Gone)?.id();
        let callback = self.changed.borrow_mut().take();
        if let Some(mut callback) = callback {
            callback(edit.value);
            if owner.is_alive() {
                *self.changed.borrow_mut() = Some(callback);
            }
        }
        if !owner.is_alive() {
            return Ok(());
        }
        self.pulse
            .try_revise(|value| *value = value.wrapping_add(1))?;
        Ok(())
    }
    fn reconcile(&self) -> Result {
        self.pulse.get();
        let value = self.source.try_get()?;
        if self.composing.try_get()? {
            return Ok(());
        }
        if value.len() > self.max_bytes || value.contains('\0') {
            return Err(glory_render::Error::InvalidProps(
                "Markdown source exceeds its configured budget",
            )
            .into());
        }
        let Some(scope) = self.scope.upgrade() else {
            return Ok(());
        };
        let Some(node) = self.node.try_get()? else {
            return Ok(());
        };
        let pending = self.pending.borrow_mut().take();
        let mut accepted = self.accepted.borrow_mut();
        let mut restore = None;
        if let Some(pending) = pending {
            if pending.edit.value == value {
                let mut previous = accepted.clone();
                previous.selection = pending.before;
                if previous.value != value {
                    match pending.operation {
                        Operation::Edit => {
                            bounded_push(&mut self.undo.borrow_mut(), previous);
                            self.redo.borrow_mut().clear();
                        }
                        Operation::Undo => {
                            self.undo.borrow_mut().pop_back();
                            bounded_push(&mut self.redo.borrow_mut(), previous);
                        }
                        Operation::Redo => {
                            self.redo.borrow_mut().pop_back();
                            bounded_push(&mut self.undo.borrow_mut(), previous);
                        }
                    }
                }
                if pending.restore {
                    restore = Some(pending.edit.selection);
                }
                *accepted = pending.edit;
            } else if accepted.value != value {
                self.undo.borrow_mut().clear();
                self.redo.borrow_mut().clear();
                *accepted = Edit {
                    value: value.clone(),
                    selection: TextSelection::default(),
                };
            }
        } else if accepted.value != value {
            self.undo.borrow_mut().clear();
            self.redo.borrow_mut().clear();
            *accepted = Edit {
                value: value.clone(),
                selection: TextSelection::default(),
            };
        }
        self.history.try_revise(|state| {
            *state = (
                !self.undo.borrow().is_empty(),
                !self.redo.borrow().is_empty(),
            )
        })?;
        scope.set_input_value(node, value)?;
        if let Some(selection) = restore {
            scope.set_input_selection(node, selection)?;
        }
        Ok(())
    }
}

/// Owned controller. Each command queries the real host selection and rejects
/// a reply if the controlled value changed while that query was in flight.
#[derive(Clone)]
pub struct MarkdownController(Rc<State>);
impl MarkdownController {
    pub fn history(&self) -> Cage<(bool, bool)> {
        self.0.history
    }
    pub fn composing(&self) -> Cage<bool> {
        self.0.composing
    }
    pub fn command(&self, command: Command) -> Result {
        self.with_selection(Some(command), Operation::Edit)
    }
    pub fn undo(&self) -> Result {
        self.with_selection(None, Operation::Undo)
    }
    pub fn redo(&self) -> Result {
        self.with_selection(None, Operation::Redo)
    }
    fn key_command(&self, command: glory_render::RichCommand, before: TextSelection) -> Result {
        use glory_render::RichCommand as Key;
        if !self.0.available()? {
            return Ok(());
        }
        let source = self.0.source.try_get()?;
        before.byte_range(&source)?;
        let operation = match command {
            Key::Undo => Operation::Undo,
            Key::Redo => Operation::Redo,
            _ => Operation::Edit,
        };
        let next = match command {
            Key::Undo | Key::Redo => {
                let history = if command == Key::Undo {
                    &self.0.undo
                } else {
                    &self.0.redo
                };
                let Some(entry) = history.borrow().back().cloned() else {
                    return Ok(());
                };
                entry
            }
            _ => edit(
                &source,
                before,
                &match command {
                    Key::Bold => Command::Bold,
                    Key::Italic => Command::Italic,
                    Key::Code => Command::InlineCode,
                    Key::ContinueLine => Command::ContinueLine,
                    Key::Indent => Command::Indent,
                    Key::Outdent => Command::Outdent,
                    _ => unreachable!(),
                },
            )?,
        };
        self.0.propose(next, before, operation, true)
    }
    fn with_selection(&self, command: Option<Command>, operation: Operation) -> Result {
        let state = &self.0;
        if !state.available()? {
            return Ok(());
        }
        let scope = state.scope.upgrade().ok_or(Error::Gone)?;
        if let Some(token) = state.request.take() {
            scope.cancel_request(token)?;
        }
        let node = state.node.try_get()?.ok_or(Error::Gone)?;
        let expected = state.source.try_get()?;
        let current = state.clone();
        let token = scope.request(Query::Selection(node), move |reply| {
            current.request.set(None);
            let Some(scope) = current.scope.upgrade() else {
                return;
            };
            let apply = || -> Result {
                if !current.available()? || current.source.try_get()? != expected {
                    return Ok(());
                }
                let QueryValue::Selection { start, end } = reply? else {
                    return Err(glory_render::Error::Unsupported("Markdown selection query").into());
                };
                let before = TextSelection {
                    start,
                    end,
                    ..Default::default()
                };
                let next = match command {
                    Some(command) => edit(&expected, before, &command)?,
                    None => {
                        let history = if matches!(operation, Operation::Undo) {
                            &current.undo
                        } else {
                            &current.redo
                        };
                        let Some(entry) = history.borrow().back().cloned() else {
                            return Ok(());
                        };
                        entry
                    }
                };
                current.propose(next, before, operation, true)?;
                scope.action(Action::Focus(node))?;
                Ok(())
            };
            if let Err(error) = apply() {
                scope.report_error(error);
            }
        })?;
        state.request.set(Some(token));
        Ok(())
    }
}

pub struct MarkdownInput {
    source: Option<Vary<String>>,
    initial: String,
    name: Vary<String>,
    class: Vary<String>,
    style: Vary<Style>,
    placeholder: Vary<String>,
    enabled: Vary<bool>,
    readonly: Vary<bool>,
    max_bytes: usize,
    node: Option<Cage<Option<NodeId>>>,
    controller: Option<Cage<Option<MarkdownController>>>,
    changed: Option<Changed>,
}
pub fn markdown_input() -> MarkdownInput {
    MarkdownInput {
        source: None,
        initial: String::new(),
        name: "Markdown editor".into(),
        class: String::new().into(),
        style: Style::new().into(),
        placeholder: String::new().into(),
        enabled: true.into(),
        readonly: false.into(),
        max_bytes: MAX_MARKDOWN_BYTES,
        node: None,
        controller: None,
        changed: None,
    }
}
impl MarkdownInput {
    pub fn value(mut self, source: impl Into<Vary<String>>) -> Self {
        self.source = Some(source.into());
        self
    }
    pub fn default_value(mut self, value: impl Into<String>) -> Self {
        self.initial = value.into();
        self
    }
    pub fn name(mut self, value: impl Into<Vary<String>>) -> Self {
        self.name = value.into();
        self
    }
    pub fn class(mut self, value: impl Into<Vary<String>>) -> Self {
        self.class = value.into();
        self
    }
    pub fn style(mut self, value: impl Into<Vary<Style>>) -> Self {
        self.style = value.into();
        self
    }
    pub fn placeholder(mut self, value: impl Into<Vary<String>>) -> Self {
        self.placeholder = value.into();
        self
    }
    pub fn enabled(mut self, value: impl Into<Vary<bool>>) -> Self {
        self.enabled = value.into();
        self
    }
    pub fn readonly(mut self, value: impl Into<Vary<bool>>) -> Self {
        self.readonly = value.into();
        self
    }
    pub fn max_bytes(mut self, value: usize) -> Self {
        self.max_bytes = value;
        self
    }
    pub fn node_ref(mut self, value: Cage<Option<NodeId>>) -> Self {
        self.node = Some(value);
        self
    }
    pub fn controller_ref(mut self, value: Cage<Option<MarkdownController>>) -> Self {
        self.controller = Some(value);
        self
    }
    pub fn on_value_change(mut self, callback: impl FnMut(String) + 'static) -> Self {
        self.changed = Some(Box::new(callback));
        self
    }
}
impl Widget for MarkdownInput {
    fn build(&mut self, scope: &Scope) -> Result {
        if self.max_bytes == 0 || self.max_bytes > MAX_MARKDOWN_BYTES {
            return Err(glory_render::Error::InvalidProps(
                "Markdown byte budget must be 1..=1048576",
            )
            .into());
        }
        let local = self
            .source
            .is_none()
            .then(|| scope.cage(self.initial.clone()));
        let source = self.source.clone().unwrap_or_else(|| local.unwrap().into());
        let initial = source.try_get()?;
        if initial.len() > self.max_bytes || initial.contains('\0') {
            return Err(glory_render::Error::InvalidProps(
                "Markdown source exceeds its configured budget",
            )
            .into());
        }
        let state = Rc::new(State {
            scope: scope.downgrade(),
            node: self.node.unwrap_or_else(|| scope.cage(None)),
            source,
            local,
            accepted: RefCell::new(Edit {
                value: initial.clone(),
                selection: TextSelection::default(),
            }),
            enabled: self.enabled.clone(),
            readonly: self.readonly.clone(),
            composing: scope.cage(false),
            composition_base: RefCell::new(None),
            pulse: scope.cage(0),
            pending: RefCell::new(None),
            changed: RefCell::new(self.changed.take()),
            undo: RefCell::new(VecDeque::new()),
            redo: RefCell::new(VecDeque::new()),
            history: scope.cage((false, false)),
            request: Cell::new(None),
            max_bytes: self.max_bytes,
        });
        let readonly = self.readonly.clone();
        let placeholder = self.placeholder.clone();
        let metadata = scope.bond(move || {
            Some(Box::new(Semantics {
                readonly: readonly.get(),
                placeholder: Some(placeholder.get()),
                ..Default::default()
            }))
        });
        let changed = state.clone();
        let composing = state.clone();
        let keys = MarkdownController(state.clone());
        let style = self.style.clone();
        let style = scope.bond(move || {
            let mut style = style.get();
            if style.get_width().is_none() {
                style = style.width(Length::Percent(100.));
            }
            if style.get_min_height().is_none() {
                style = style.min_height(Length::Px(180.));
            }
            style
        });
        crate::input()
            .multiline(true)
            .value(initial)
            .name(self.name.clone())
            .class(self.class.clone())
            .style(style)
            .enabled(self.enabled.clone())
            .semantics(metadata)
            .node_ref(state.node)
            .on(EventKind::RichCommand, move |event| {
                if let Event::RichCommand {
                    command,
                    selection: Some(selection),
                    ..
                } = event
                    && let Err(error) = keys.key_command(command, selection)
                    && let Some(scope) = keys.0.scope.upgrade()
                {
                    scope.report_error(error);
                }
            })
            .on(EventKind::Composition, move |event| {
                if let Event::Composition { active } = event {
                    if active && !composing.composing.get_untracked() {
                        *composing.composition_base.borrow_mut() = Some(composing.source.get());
                    }
                    composing.composing.revise(|value| *value = active);
                }
            })
            .on(EventKind::ValueChanged, move |event| {
                let Some(scope) = changed.scope.upgrade() else {
                    return;
                };
                if let Event::ValueChanged {
                    value, composing, ..
                } = event
                {
                    let apply = || -> Result {
                        if composing {
                            if !changed.composing.try_get()? {
                                *changed.composition_base.borrow_mut() =
                                    Some(changed.source.try_get()?);
                            }
                            changed.composing.try_revise(|state| *state = true)?;
                            return Ok(());
                        }
                        changed.composing.try_revise(|state| *state = false)?;
                        let stale = changed
                            .composition_base
                            .borrow_mut()
                            .take()
                            .is_some_and(|base| changed.source.get() != base);
                        if stale || !changed.available()? || value.len() > changed.max_bytes {
                            changed
                                .pulse
                                .try_revise(|value| *value = value.wrapping_add(1))?;
                            return Ok(());
                        }
                        let previous = changed.source.try_get()?;
                        let projection = changed.pending.borrow().as_ref().and_then(|pending| {
                            pending.projection.clone().map(|projection| {
                                (projection, pending.edit.clone(), pending.before)
                            })
                        });
                        if let Some((projection, accepted, history_before)) = projection {
                            let (range, inserted, caret) = difference(&projection.physical, &value);
                            if range.start == projection.selection.start
                                && range.end == projection.selection.end
                            {
                                let next = edit(
                                    &accepted.value,
                                    accepted.selection,
                                    &Command::Insert(inserted),
                                )?;
                                let physical = value;
                                changed.propose(next, history_before, Operation::Edit, true)?;
                                if let Some(pending) = changed.pending.borrow_mut().as_mut() {
                                    pending.projection = Some(Projection {
                                        physical,
                                        selection: caret,
                                    });
                                }
                                return Ok(());
                            }
                        }
                        let (before, _, caret) = difference(&previous, &value);
                        // Native input keeps its own exact caret. Only toolbar/history
                        // edits restore an explicit selection in reconciliation.
                        changed.propose(
                            Edit {
                                value,
                                selection: caret,
                            },
                            before,
                            Operation::Edit,
                            false,
                        )?;
                        Ok(())
                    };
                    if let Err(error) = apply() {
                        scope.report_error(error);
                    }
                }
            })
            .build(scope)?;
        let output = self.controller;
        if let Some(output) = output {
            output.try_revise(|value| *value = Some(MarkdownController(state.clone())))?;
        }
        let cleaned = state.clone();
        scope.on_cleanup(move || {
            cleaned.changed.borrow_mut().take();
            cleaned.pending.borrow_mut().take();
            cleaned.undo.borrow_mut().clear();
            cleaned.redo.borrow_mut().clear();
            if let Some(output) = output {
                let _ = output.try_revise(|value| *value = None);
            }
        })?;
        let weak = scope.downgrade();
        scope.effect(move || {
            if let Err(error) = state.reconcile()
                && let Some(scope) = weak.upgrade()
            {
                scope.report_error(error);
            }
        });
        Ok(())
    }
}
