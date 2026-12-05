//! Finite template slot kinds and shared HTML profile validation.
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
/// Validate an anchor `href` target against the shared safe URL contract.
/// Percent-encoded colons remain relative path data; a scheme is possible only
/// before the first `/`, `?` or `#`.
pub fn valid_href(target: &str) -> bool {
    if target.contains('\\')
        || target
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return false;
    }
    let prefix = target.split(['/', '?', '#']).next().unwrap_or_default();
    if let Some((scheme, _)) = prefix.split_once(':') {
        let (_, rest) = target.split_once(':').unwrap_or_default();
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            rest.starts_with("//") && rest.len() > 2
        } else if scheme.eq_ignore_ascii_case("mailto") || scheme.eq_ignore_ascii_case("tel") {
            !rest.is_empty()
        } else {
            false
        }
    } else {
        true
    }
}
pub(crate) fn class_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(crate) fn context(parent: Option<&str>, child: &str, in_button: bool) -> bool {
    matches!(
        child,
        "div" | "span" | "button" | "a" | "h1" | "table" | "tbody" | "tr" | "td"
    ) && !(in_button && matches!(child, "button" | "a"))
        && match parent {
            Some("table") => child == "tbody",
            Some("tbody") => child == "tr",
            Some("tr") => child == "td",
            Some("span" | "button" | "a" | "h1") => child == "span",
            _ => !matches!(child, "tbody" | "tr" | "td") || parent.is_none(),
        }
}
