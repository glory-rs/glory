use super::*;
mod clipboard;
mod files;

/// Narrow capability for host request admission and terminal delivery.
/// State stays on the generation-checked node and retires with it.
pub struct Requests<'a>(pub(super) &'a mut Memory);

impl Requests<'_> {
    pub fn admit(&mut self, action: Action) -> Result<(), Error> {
        match action {
            Action::CopyText { .. } => self.admit_clipboard(action),
            Action::PickFiles { .. } | Action::ClearFiles { .. } | Action::RemoveFile(_) => {
                self.admit_file(action)
            }
            _ => Ok(()),
        }
    }
}
