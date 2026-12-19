//! Finite template slot kinds and shared HTML profile validation.
pub use glory_href::valid_href;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Attribute(&'static str),
    Click,
    Children,
    Range,
    Class(&'static str, bool),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub &'static str);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}

pub(crate) fn attribute(name: &str) -> bool {
    matches!(
        name,
        "id" | "class" | "role" | "title" | "disabled" | "type" | "href" | "data-glory-route"
    ) || name.starts_with("aria-")
}
pub(crate) fn class_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(crate) use glory_href::content::context;
