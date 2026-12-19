use super::*;

pub(super) type Handler = Rc<RefCell<Box<dyn FnMut(Event)>>>;

pub(super) struct Subscription {
    pub(super) owner: InstanceId,
    pub(super) callback: Handler,
}

impl Present {
    pub(super) fn unlink_subscription(&mut self, owner: InstanceId, node: NodeId, kind: EventKind) {
        if let Some(owned) = self.owners.get_mut(&owner) {
            owned.subscriptions.remove(&(node, kind));
            if owned.is_empty() {
                self.owners.remove(&owner);
            }
        }
    }

    /// Return the old capture so its destructor runs outside the Present borrow.
    pub(super) fn register_subscription(
        &mut self,
        node: NodeId,
        kind: EventKind,
        subscription: Subscription,
    ) -> Option<Subscription> {
        let owner = subscription.owner;
        let previous = self
            .handlers
            .entry(node)
            .or_default()
            .insert(kind, subscription);
        if let Some(previous) = &previous {
            self.unlink_subscription(previous.owner, node, kind);
        } else {
            self.listeners.push((node, kind, true));
        }
        self.owners
            .entry(owner)
            .or_default()
            .subscriptions
            .insert((node, kind));
        previous
    }

    pub(super) fn remove_subscription(
        &mut self,
        node: NodeId,
        kind: EventKind,
    ) -> Option<Subscription> {
        let subscription = self.handlers.get_mut(&node)?.remove(&kind)?;
        if self.handlers.get(&node).is_some_and(BTreeMap::is_empty) {
            self.handlers.remove(&node);
        }
        self.unlink_subscription(subscription.owner, node, kind);
        self.listeners.push((node, kind, false));
        Some(subscription)
    }
}

impl Session {
    pub(super) fn route(&self, node: NodeId, event: Event) -> Result<bool> {
        let default_form_action = match &event {
            Event::Activate => Some(false),
            Event::Keyboard {
                command: glory_render::KeyboardCommand::Submit,
                ..
            } => Some(true),
            _ => None,
        };
        // Suspension preserves the scope/observers. Terminal focus/composition
        // loss still releases pins/editing after its physical range detaches.
        // Disposal remains guarded by generational identity and live handlers.
        let terminal_loss = event.is_terminal_loss();
        let (handlers, observed_tree) = {
            let mut present = self.present.borrow_mut();
            if !present.ids.contains(node) || !present.tree.active(node) && !terminal_loss {
                return Ok(false);
            }
            let props = &present.tree.node(node)?.descriptor.view().props;
            if matches!(event, Event::Activate)
                && !present
                    .tree
                    .node(node)?
                    .descriptor
                    .view()
                    .activation_enabled()
            {
                return Ok(false);
            }
            if let Event::ValueChanged { revision, .. }
            | Event::Commit { revision, .. }
            | Event::Tags { revision, .. } = &event
                && let glory_render::Props::Input(input) = props
                && *revision < input.revision
            {
                return Ok(false);
            }
            if let Event::InputEdit(edit) = &event
                && let glory_render::Props::Input(input) = props
                && edit.revision() < input.revision
            {
                return Ok(false);
            }
            if let Event::Sheet { revision, .. } = &event
                && present
                    .tree
                    .node(node)?
                    .descriptor
                    .view()
                    .semantics
                    .as_ref()
                    .and_then(|s| s.layer.as_ref())
                    .and_then(|l| l.sheet.as_ref())
                    .is_some_and(|s| *revision < s.revision)
            {
                return Ok(false);
            }
            if let Event::SelectChanged { revision, .. } = &event
                && let glory_render::Props::Select(select) = props
                && *revision < select.selection.revision
            {
                return Ok(false);
            }
            if let Event::ImageStatus { revision, .. } = &event
                && let glory_render::Props::Image(image) = props
                && *revision < image.revision
            {
                return Ok(false);
            }
            if !present.tree.validate_event(node, &event)? {
                return Ok(false);
            }
            if matches!(event, Event::PlotPointer { .. })
                && !self.renderer.borrow().supports_plot_pointer()
            {
                return Err(RenderError::Unsupported("finite plot pointer input").into());
            }
            if let Event::Files(result) = &event {
                let files = self.renderer.borrow().capabilities().files.ok_or(
                    RenderError::InvalidEvent("file observation without a file consumer"),
                )?;
                if !present
                    .tree
                    .requests()
                    .finish_files(node, files.document, result)?
                {
                    return Ok(false);
                }
            }
            if let Event::Clipboard {
                request, revision, ..
            } = event
                && !present
                    .tree
                    .requests()
                    .finish_clipboard(node, request, revision)?
            {
                return Ok(false);
            }
            if !present.tree.enabled(node)
                && !event.is_terminal_loss()
                && matches!(
                    event,
                    Event::Activate
                        | Event::Submit { .. }
                        | Event::Reset
                        | Event::Keyboard { .. }
                        | Event::Palette { .. }
                        | Event::Typeahead { .. }
                        | Event::Menu { .. }
                        | Event::ContextMenu { .. }
                        | Event::NavigationPanel { .. }
                        | Event::GridNavigate { .. }
                        | Event::TreeNavigate { .. }
                        | Event::Sheet { .. }
                        | Event::Choice { .. }
                        | Event::Drag { .. }
                        | Event::Range { .. }
                        | Event::Spin { .. }
                        | Event::ValueChanged { .. }
                        | Event::InputEdit(_)
                        | Event::CheckedChanged(_)
                        | Event::SelectChanged { .. }
                        | Event::Commit { .. }
                )
            {
                return Ok(false);
            }
            let mut cursor = Some(node);
            let mut handler = None;
            let mut nested_control = false;
            while let Some(id) = cursor {
                let current = present.tree.node(id)?;
                // A real tree item can contain editable/action controls. Their
                // clicks keep native policy even without a local app handler;
                // labels and other passive content still activate their item.
                if matches!(event, Event::Activate) {
                    if id != node
                        && current.descriptor.view().role == Some(glory_render::Role::TreeItem)
                        && nested_control
                    {
                        break;
                    }
                    nested_control |= matches!(
                        current.descriptor.view().props,
                        glory_render::Props::Input(_)
                            | glory_render::Props::Button(_)
                            | glory_render::Props::Check(_)
                            | glory_render::Props::Link(_)
                            | glory_render::Props::Select(_)
                            | glory_render::Props::RichEditor(_)
                    );
                }
                if matches!(
                    event,
                    Event::Activate
                        | Event::Keyboard { .. }
                        | Event::Palette { .. }
                        | Event::Typeahead { .. }
                        | Event::Menu { .. }
                        | Event::NavigationPanel { .. }
                        | Event::Choice { .. }
                ) && !current.descriptor.view().props.enabled()
                {
                    return Ok(false);
                }
                if handler.is_none() {
                    handler = present
                        .handlers
                        .get(&id)
                        .and_then(|handlers| handlers.get(&event.kind()))
                        .map(|subscription| (id, subscription.callback.clone()));
                }
                if !matches!(
                    event,
                    Event::Activate
                        | Event::Navigate { .. }
                        | Event::Keyboard { .. }
                        | Event::Palette { .. }
                        | Event::Typeahead { .. }
                        | Event::Menu { .. }
                        | Event::NavigationPanel { .. }
                        | Event::Choice { .. }
                ) {
                    break;
                }
                cursor = current.parent;
            }
            let mut handlers = Vec::new();
            let focused = if let Event::FocusChanged(focused) = &event {
                Some(*focused)
            } else {
                None
            };
            let pointer = if let Event::Pointer {
                from,
                related,
                phase,
            } = &event
            {
                Some((*from, *related, *phase))
            } else {
                None
            };
            if let Some((id, handler)) = handler {
                handlers.push((id, event.kind(), handler, event));
            }
            if let Some(focused) = focused {
                // Observation is broadcast along the semantic ancestry. A
                // control's direct listener must not hide focus from an outer
                // virtual list, nor may physical Group anchors change it.
                let mut cursor = Some(node);
                while let Some(id) = cursor {
                    if let Some(subscription) = present
                        .handlers
                        .get(&id)
                        .and_then(|handlers| handlers.get(&EventKind::FocusWithin))
                    {
                        handlers.push((
                            id,
                            EventKind::FocusWithin,
                            subscription.callback.clone(),
                            Event::FocusWithin { node, focused },
                        ));
                    }
                    cursor = present.tree.node(id)?.parent;
                }
            }
            if let Some((from, related, phase)) = pointer {
                // A boundary ends at the first common physical ancestry.
                // Each chain is walked once, with no stored visit history.
                let mut shared = BTreeSet::new();
                let mut cursor = related;
                while let Some(id) = cursor {
                    shared.insert(id);
                    cursor = present.tree.node(id)?.parent;
                }
                let mut cursor = Some(from);
                while let Some(id) = cursor {
                    if shared.contains(&id) {
                        break;
                    }
                    if let Some(subscription) = present
                        .handlers
                        .get(&id)
                        .and_then(|handlers| handlers.get(&EventKind::PointerWithin))
                    {
                        handlers.push((
                            id,
                            EventKind::PointerWithin,
                            subscription.callback.clone(),
                            Event::PointerWithin {
                                from,
                                related,
                                phase,
                            },
                        ));
                    }
                    cursor = present.tree.node(id)?.parent;
                }
            }
            (handlers, present.tree.stats())
        };
        let handled = !handlers.is_empty();
        for (id, kind, handler, event) in handlers {
            let owner = {
                let present = self.present.borrow();
                if (present.tree.active(id) || terminal_loss)
                    && !(event.is_user_interaction()
                        && present.tree.stats() != observed_tree
                        && !present.tree.validate_event(id, &event).unwrap_or(false))
                {
                    present
                        .handlers
                        .get(&id)
                        .and_then(|handlers| handlers.get(&kind))
                        .filter(|subscription| Rc::ptr_eq(&subscription.callback, &handler))
                        .map(|subscription| subscription.owner)
                } else {
                    None
                }
            };
            if let Some(owner) = owner {
                // An earlier direct/ancestor callback may have removed or moved
                // the focus origin. Only re-walk ancestry after tree changes;
                // the normal focus path stays linear in logical depth.
                if matches!(
                    event,
                    Event::FocusWithin { .. } | Event::PointerWithin { .. }
                ) {
                    let present = self.present.borrow();
                    if present.tree.stats() != observed_tree
                        && !present.tree.validate_event(id, &event).unwrap_or(false)
                    {
                        continue;
                    }
                }
                match self.runtime.enter(owner, || handler.borrow_mut()(event)) {
                    Ok(()) | Err(AccessError::Disposed) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        let request = default_form_action.and_then(|keyboard| {
            let present = self.present.borrow();
            let source = present.tree.node(node).ok()?;
            if !present.tree.active(node) || !present.tree.enabled(node) {
                return None;
            }
            let action = if keyboard {
                if !matches!(
                    &source.descriptor.view().props,
                    glory_render::Props::Input(input) if !input.multiline
                ) {
                    return None;
                }
                glory_render::FormAction::Submit
            } else {
                source.descriptor.view().semantics.as_ref()?.form_action?
            };
            let mut cursor = source.parent;
            while let Some(id) = cursor {
                let current = present.tree.node(id).ok()?;
                if current.descriptor.view().field_part() == Some(glory_render::FieldPart::Form) {
                    return Some((
                        id,
                        match action {
                            glory_render::FormAction::Submit => Event::Submit {
                                submitter: (!keyboard).then_some(node),
                            },
                            glory_render::FormAction::Reset => Event::Reset,
                        },
                    ));
                }
                cursor = current.parent;
            }
            None
        });
        if let Some((form, event)) = request {
            return Ok(self.route(form, event)? || handled);
        }
        Ok(handled)
    }
}

impl Scope {
    pub fn on(
        &self,
        node: NodeId,
        kind: EventKind,
        handler: impl FnMut(Event) + 'static,
    ) -> Result {
        let session = self.session()?;
        let previous = {
            let mut present = session.present.borrow_mut();
            kind.validate_target(&present.tree.node(node)?.descriptor)?;
            if kind == EventKind::PlotPointer {
                let renderer = session.renderer.borrow();
                if renderer.capabilities().input && !renderer.supports_plot_pointer() {
                    return Err(RenderError::Unsupported("finite plot pointer input").into());
                }
            }
            present.register_subscription(
                node,
                kind,
                Subscription {
                    owner: self.id(),
                    callback: Rc::new(RefCell::new(Box::new(handler))),
                },
            )
        };
        drop(previous);
        Ok(())
    }
}

impl App {
    pub fn dispatch(&self, node: NodeId, event: Event) -> Result<bool> {
        if matches!(event, Event::Clipboard { .. } | Event::Files(_)) {
            return Err(RenderError::InvalidEvent(
                "clipboard and file completions require the host input channel",
            )
            .into());
        }
        let handled = self.session.route(node, event)?;
        self.flush()?;
        Ok(handled)
    }

    /// All events delivered in this host tick share one reactive/render flush.
    pub fn pump(&self) -> Result<usize> {
        let mut inputs = self.session.input_buffer.take();
        {
            let _span = self.profile().map(|profile| profile.span(Phase::Observe));
            self.session.renderer.borrow_mut().drain(&mut inputs);
            self.session.present.borrow_mut().tree.drain(&mut inputs);
        }
        let mut handled = 0;
        let mut event_error = None;
        for input in inputs.drain(..) {
            match input {
                Input::Event { node, event } => match self.session.route(node, event) {
                    Ok(delivered) => handled += usize::from(delivered),
                    Err(error) => {
                        event_error.get_or_insert(error);
                    }
                },
                Input::Response {
                    token,
                    applied,
                    result,
                } => {
                    self.session.complete_query(token, applied, result);
                }
            }
        }
        self.flush()?;
        event_error.map_or(Ok(handled), Err)
    }
}
