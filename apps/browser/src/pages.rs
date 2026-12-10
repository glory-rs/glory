use std::fmt::Write;

use apace_traits::net::Url;
use browser_persistence::HistoryEntry;
use glory::html::escape;

pub(crate) fn about(url: &Url, entries: &[HistoryEntry]) -> Option<(String, &'static str)> {
    if url.scheme() != "about" {
        return None;
    }
    let (body, title) = match url.path() {
        "newtab" | "" => (
            format!(
                "<div class='home'>{}<h1>New Tab</h1><a href='about:history'>History</a> · <a href='about:bookmarks'>Bookmarks</a> · <a href='about:settings'>Settings</a></div>",
                include_str!("../assets/apace-logo-with-text3.svg")
            ),
            "New Tab",
        ),
        "bookmarks" => ("<h1>Bookmarks</h1>".into(), "Bookmarks"),
        "settings" => ("<h1>Settings</h1>".into(), "Settings"),
        "history" => {
            let mut body =
                "<h1>History</h1><a id='clear' href='about:clear-history'>Clear history</a><ul>"
                    .to_owned();
            for entry in entries {
                if !matches!(entry.url.scheme(), "http" | "https") {
                    continue;
                }
                let link = escape(entry.url.as_str());
                let title = escape(&entry.title);
                let _ = write!(
                    body,
                    "<li><a href=\"{link}\">{title}</a><small>{link}</small></li>"
                );
            }
            body.push_str("</ul>");
            (body, "History")
        }
        _ => ("<h1>Unknown browser page</h1>".into(), "Unknown page"),
    };
    Some((
        format!(
            "<!doctype html><meta charset='utf-8'><title>{title}</title><style>body{{font:16px system-ui;margin:36px;color:#212733}}.home{{text-align:center;margin-top:15vh}}svg{{width:220px;height:auto}}li{{margin:10px 0}}small{{display:block;color:#546172}}a{{color:#1749a3}}</style>{body}"
        ),
        title,
    ))
}

pub(crate) fn source(html: &str) -> String {
    format!(
        "<!doctype html><meta charset='utf-8'><title>Page source</title><pre>{}</pre>",
        escape(html)
    )
}
