# Glory Browser

This desktop browser uses Glory widgets for its tabs and toolbar and embeds
each page as an Apace HTML document through `glory-apace`. It uses the CPU
window backend and supports HTTP and HTTPS navigation, link and form actions,
per-tab back and forward history, local SQLite history and address suggestions,
favicons, page source, and PNG screenshots of the page viewport. Cache and
cookies are enabled by default.

```sh
cargo run --manifest-path apps/browser/Cargo.toml -- https://example.org
cargo test --manifest-path apps/browser/Cargo.toml --workspace
```

The port targets desktop. Loaded pages run as HTML and CSS documents. The
former experimental Boa JavaScript, scene capture, and Dioxus hot reload
options are outside this application. The Apace engine keeps its independent
HTML harness and script-engine tests.

This application comes from [Apace's former browser](https://github.com/glory-rs/apace/tree/13d4397cd8f9abc9a2b6d4e7ca3cb85a9be24fea/apps/browser).
The history storage, favicon decoder, error pages and logo retain their
original copyright and are used under the upstream Apache-2.0 license.
