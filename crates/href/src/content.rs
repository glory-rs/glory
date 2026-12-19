//! Shared content model for the portable HTML template profile.
pub const OUTLET_ERROR: &str = "outlets require a div, tbody or td parent or a template root";

pub fn outlet(parent: Option<&str>) -> bool {
    matches!(parent, None | Some("div" | "tbody" | "td"))
}

pub fn supported(child: &str) -> bool {
    matches!(
        child,
        "div" | "span" | "button" | "a" | "h1" | "table" | "tbody" | "tr" | "td"
    )
}

pub fn context(parent: Option<&str>, child: &str, in_button: bool) -> bool {
    supported(child)
        && !(in_button && matches!(child, "button" | "a"))
        && match parent {
            Some("table") => child == "tbody",
            Some("tbody") => child == "tr",
            Some("tr") => child == "td",
            Some("span" | "button" | "a" | "h1") => child == "span",
            _ => !matches!(child, "tbody" | "tr" | "td") || parent.is_none(),
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_matrix() {
        let tags = [
            "div", "span", "button", "a", "h1", "table", "tbody", "tr", "td", "unknown",
        ];
        for parent in core::iter::once(None).chain(tags.into_iter().map(Some)) {
            assert_eq!(
                outlet(parent),
                [None, Some("div"), Some("td"), Some("tbody")].contains(&parent)
            );
            for tag in tags {
                let valid = match parent {
                    None => tag != "unknown",
                    Some("table") => tag == "tbody",
                    Some("tbody") => tag == "tr",
                    Some("tr") => tag == "td",
                    Some("button" | "span" | "h1" | "a") => tag == "span",
                    _ => tags[..6].contains(&tag),
                };
                assert_eq!(context(parent, tag, false), valid);
                assert_eq!(
                    context(parent, tag, true),
                    valid && tag != "button" && tag != "a"
                );
            }
        }
    }
}
