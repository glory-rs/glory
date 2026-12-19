use super::*;

impl Requests<'_> {
    pub(super) fn admit_file(&mut self, action: Action) -> Result<(), Error> {
        self.0.validate_file_action(action)?;
        let node = action.node();
        let state = &mut self
            .0
            .nodes
            .get_mut(&node)
            .expect("validated file action")
            .files;
        match action {
            Action::PickFiles {
                request, revision, ..
            } => state
                .get_or_insert_with(Default::default)
                .admit(request, revision),
            Action::ClearFiles { .. } => {
                if let Some(selection) = state {
                    selection.clear();
                }
                Ok(())
            }
            Action::RemoveFile(token) => state.as_mut().expect("validated selection").remove(token),
            _ => unreachable!("file actions only"),
        }
    }
    pub fn finish_files(
        &mut self,
        node: NodeId,
        document: FileDocumentId,
        event: &FileEvent,
    ) -> Result<bool, Error> {
        if !self.0.validate_file_event(node, document, event)? {
            return Ok(false);
        }
        let target = self.0.nodes.get_mut(&node).expect("validated file node");
        let Props::File(props) = target.descriptor.view().props else {
            unreachable!()
        };
        target
            .files
            .get_or_insert_with(Default::default)
            .observe(node, props, document, event)
    }
}
impl Memory {
    pub fn file_pending(&self, node: NodeId, request: u64, revision: u64) -> Result<bool, Error> {
        let node = self.node(node)?;
        Ok(node
            .files
            .as_ref()
            .is_some_and(|state| state.pending(request, revision))
            && matches!(node.descriptor.view().props,Props::File(props) if props.revision==revision))
    }
    pub fn validate_file_action(&self, action: Action) -> Result<(), Error> {
        if !matches!(
            action,
            Action::PickFiles { .. } | Action::ClearFiles { .. } | Action::RemoveFile(_)
        ) {
            return Ok(());
        }
        let node = action.node();
        action.validate_target(&self.node(node)?.descriptor)?;
        if matches!(action, Action::PickFiles { .. } | Action::RemoveFile(_))
            && (!self.active(node) || !self.enabled(node) || self.inert(node))
        {
            return Err(Error::Unsupported(
                "file control is inactive, disabled or inert",
            ));
        }
        if let Action::RemoveFile(file) = action {
            self.selected_file(file)?;
        }
        Ok(())
    }
    pub fn next_file_request(&self, node: NodeId) -> Result<u64, Error> {
        self.node(node)?
            .files
            .as_ref()
            .map_or(Ok(1), |state| state.next_request())
    }
    fn validate_file_event(
        &self,
        node: NodeId,
        document: FileDocumentId,
        event: &FileEvent,
    ) -> Result<bool, Error> {
        let target = self.node(node)?;
        let Props::File(props) = target.descriptor.view().props else {
            return Err(Error::InvalidEvent("file event requires a File control"));
        };
        if matches!(&event.outcome, FileOutcome::Selected(_))
            && (!self.active(node) || !self.enabled(node) || self.inert(node))
        {
            return Ok(false);
        }
        match target.files.as_ref() {
            Some(state) => state.validate_event(node, props, document, event),
            None => {
                crate::files::state::State::default().validate_event(node, props, document, event)
            }
        }
    }
    pub fn selected_file(&self, token: FileToken) -> Result<&FileInfo, Error> {
        token.validate()?;
        let target = self.node(token.node)?;
        let Props::File(props) = target.descriptor.view().props else {
            return Err(Error::Unsupported("file token requires a File control"));
        };
        if props.revision != token.revision {
            return Err(Error::Unsupported(
                "file token belongs to a retired configuration",
            ));
        }
        target
            .files
            .as_ref()
            .ok_or(Error::Unsupported("file token is not selected"))?
            .file(token)
    }
}
