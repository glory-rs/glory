# Glory Browser

This desktop browser uses Glory widgets for its tabs and toolbar and embeds
each page as an Apace HTML document through `glory-apace`. It supports
HTTP and HTTPS navigation, link and form actions,
per-tab back and forward history, local SQLite history and address suggestions,
favicons, page source, and PNG screenshots of the page viewport. Cache and
cookies are enabled by default.

```sh
cargo run --manifest-path apps/browser/Cargo.toml -- https://example.org
cargo test --manifest-path apps/browser/Cargo.toml --workspace
```

The browser uses the CPU window backend by default. To try Vello Hybrid,
select the GPU feature without the default CPU feature.

```sh
cargo run --manifest-path apps/browser/Cargo.toml --no-default-features --features gpu,cache,cookies -- https://example.org
```

This build needs a compatible graphics adapter. The default CPU build can also
export the active page viewport as a replayable AnyRender scene. Run with
`--features scene-capture` and choose **Export scene**.

Loaded pages run as HTML and CSS documents.

This application comes from [Apace's former browser](https://github.com/glory-rs/apace/tree/13d4397cd8f9abc9a2b6d4e7ca3cb85a9be24fea/apps/browser).
The history storage, favicon decoder, error pages and logo retain their
original copyright and are used under the upstream Apache-2.0 license.
