//! HTML content and link policies shared by the XML compiler and runtime hosts.
#![no_std]

pub mod content;

/// Check the allowed scheme and characters of an anchor target.
///
/// This is a lexical policy, not a URL parser. Empty targets, relative paths
/// and network-path references are allowed. A colon introduces a scheme only
/// before the first slash, query or fragment. Encoded colons remain path data.
pub fn valid_href(target: &str) -> bool {
    if target
        .chars()
        .any(|ch| ch == '\\' || ch.is_control() || ch.is_whitespace())
    {
        return false;
    }
    let Some((scheme, rest)) = target.split_once(':') else {
        return true;
    };
    if scheme.contains(['/', '?', '#']) {
        return true;
    }
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        rest.starts_with("//") && rest.len() > 2
    } else if scheme.eq_ignore_ascii_case("mailto") || scheme.eq_ignore_ascii_case("tel") {
        !rest.is_empty()
    } else {
        false
    }
}
