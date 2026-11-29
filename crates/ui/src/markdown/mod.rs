//! Source-preserving CommonMark/GFM editing and semantic previews.
//!
//! Markdown is the canonical value. Rendering never serializes back into the
//! source, so incomplete syntax, extensions and whitespace survive view changes.
mod document;
mod editor;
mod preview;
pub use document::{Command, Edit, MAX_MARKDOWN_BYTES, edit, safe_destination};
pub use editor::{MarkdownController, MarkdownInput, markdown_input};
pub use preview::{MarkdownPreview, markdown_preview};
