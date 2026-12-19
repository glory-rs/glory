use super::*;
impl Requests<'_> {
    /// Shared request admission. Call after capability checks, immediately
    /// before queuing/performing the host action. No payload or callback cache.
    pub(super) fn admit_clipboard(&mut self, action: Action) -> Result<(), Error> {
        let Action::CopyText {
            node,
            revision,
            request,
        } = action
        else {
            return Ok(());
        };
        self.0.validate_clipboard_action(action)?;
        self.0
            .nodes
            .get_mut(&node)
            .expect("validated node")
            .clipboard
            .get_or_insert_with(Default::default)
            .admit(request, revision)
    }
    /// First terminal delivery consumes the current pending numeric request.
    pub fn finish_clipboard(
        &mut self,
        node: NodeId,
        request: u64,
        revision: u64,
    ) -> Result<bool, Error> {
        self.0.node(node)?;
        self.0
            .nodes
            .get_mut(&node)
            .expect("validated node")
            .clipboard
            .as_mut()
            .ok_or(Error::InvalidEvent(
                "clipboard completion names an unadmitted request",
            ))?
            .observe(request, revision)
    }
}

impl Memory {
    /// Numeric identity belongs to this live NodeId, even if the source facet
    /// is cleared and declared again. Merely reading it does not reserve it.
    pub fn next_clipboard_request(&self, node: NodeId) -> Result<u64, Error> {
        self.node(node)?
            .clipboard
            .as_ref()
            .map_or(Ok(1), |state| state.next())
    }
    pub fn clipboard_pending(
        &self,
        node: NodeId,
        request: u64,
        revision: u64,
    ) -> Result<bool, Error> {
        let node = self.node(node)?;
        Ok(node
            .clipboard
            .as_ref()
            .is_some_and(|state| state.matches(request, revision))
            && node
                .descriptor
                .view()
                .semantics
                .as_ref()
                .and_then(|s| s.clipboard.as_ref())
                .is_some_and(|source| source.revision == revision))
    }
    pub fn validate_clipboard_action(&self, action: Action) -> Result<(), Error> {
        if !matches!(action, Action::CopyText { .. }) {
            return Ok(());
        }
        let node = action.node();
        action.validate_target(&self.node(node)?.descriptor)?;
        if !self.active(node) || !self.enabled(node) || self.inert(node) {
            return Err(Error::Unsupported(
                "clipboard source is inactive, disabled or inert",
            ));
        }
        Ok(())
    }
}
