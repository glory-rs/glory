# Markdown editing

Enable `glory/markdown` or `glory-ui/markdown`. The default graph does not acquire
a Markdown parser. `ui::markdown::{markdown_input, markdown_preview, Command}`
provides a source editor, a semantic preview and selection-aware commands.

```rust
use glory::ui::{Widget, widget};
use glory::ui::markdown::{markdown_input, markdown_preview};

fn editor() -> impl Widget {
    widget(|scope| {
        let source = scope.cage("# Notes\n\n- [ ] A task".to_owned());
        markdown_input().value(source)
            .on_value_change(move |next| source.revise(|value| *value = next))
            .show_in(scope)?;
        markdown_preview(source).show_in(scope)
    })
}
```

Markdown is the only content value. Preview never serializes back into source;
incomplete syntax, extensions and untouched whitespace survive. Hosts retain
their existing normalized-newline input contract. Commands transform exact
UTF-16 selections and reject surrogate interiors. Supported commands include
inline formatting, headings, blockquotes, lists/tasks, code fences, tables,
links/images, horizontal rules, indentation, list continuation and raw insertion.

`controller_ref` exposes `MarkdownController`. Commands query the real host
selection and discard stale replies if content changed. Controllers use weak
owners, and owner retirement cancels queries. Read-only, disabled and composing
inputs refuse commands. Accepted typing and toolbar edits share bounded undo
history (64 entries and 4 MiB per stack). Controlled sources are proposal-only;
reconciliation happens after the whole host tick. Rejected edits do not enter
history; external values reset history.

Preview builds semantic nodes using pulldown-cmark CommonMark plus GFM tables,
tasks, strikethrough and footnotes. Raw HTML is literal; unsafe URL schemes and
protocol-relative URLs are inert. Images require explicit `images(true)` or an
application-owned renderer, preventing automatic remote image requests. Parsing
is bounded by source size, event count and nesting; over-complex content displays
as literal text.

The editing host is an intrinsic multiline input. Clipboard, composition,
selection and accessibility use existing platform contracts. This API provides
source editing with a live preview; it does not implement inline WYSIWYG syntax
hiding or direct table-cell editing. Protocol tests do not establish real OS IME
or screen-reader speech acceptance.
