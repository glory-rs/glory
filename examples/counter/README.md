# Cross-platform counter

The same Counter can also run in native Rust with the system WebView. Set the
repository's approved build/cache environment, then run from the repository root:

```sh
cargo run --manifest-path examples/counter/Cargo.toml --bin counter-wry --features desktop-wry
```

`desktop`/`counter-desktop` continue selecting Apace. `desktop-wry`/`counter-wry`
select the independent `glory-wry` backend; desktop logic does not use WASM.
The Apace window defaults to Vello Hybrid GPU drawing. CPU windows are available
through `glory/apace-accesskit-cpu` instead of `glory/apace-accesskit` (or
`apace-shell-cpu` without the accessibility bridge).

The project-local CLI explicitly selects `counter-desktop` by default, since
the package now contains both desktop binaries.

To select it for project-local CLI build/bundle commands, configure the existing
desktop host with `bin = "counter-wry"` and `features = ["desktop-wry"]` in
`package.metadata.glory.desktop`. Native packaging remains owned by `glory-cli`.

One semantic `Counter` widget runs in a browser, an Apace desktop window, or a Wry system WebView.
All hosts mount exactly the same widget, including its state, event handlers
and typed styles. No DOM event conversion or host-specific CSS is used by it.

- `src/lib.rs`: shared `Widget`, Owner-owned text `Cage` with a derived integer, semantic
  `activate` / `value_changed` handlers and portable styles.
- `src/web.rs`: WASM startup, DOM mount lookup and the retained `WebApp` guard.
- `src/main.rs`: desktop `WindowApp`, window attributes and event loop.

Clear resets to zero; -1/+1 decrement/increment; the text field accepts signed
32-bit integers. In-progress text (including a lone minus) stays editable;
empty, invalid or out-of-range text displays a numeric value of zero. Committing
the input with Enter or pressing a button normalizes the text.
Arithmetic saturates at the integer limits. State belongs to each mounted widget, so
independent mounts do not share a counter.

An owned Effect uses the semantic `Scope::set_input_value` helper after each host
tick. It acknowledges edits even when typing and Enter/Clear in one tick restore
the previous value; canonical echoes preserve the host's caret/composition. The
Effect holds a weak Scope and a live node reference, with no host-specific code.

This is a standalone example workspace. Its default features select no host.
`web` enables the DOM host; `desktop` enables Apace's desktop shell and AccessKit.
The desktop entry targets Windows, Linux and macOS; Android still needs a mobile
host. Platform device/OS input acceptance follows Glory's adapter support, not
the fact that the shared widget compiles.

## Project-local commands

This example owns a small `counter-tools` workspace package, a shared Cargo.lock,
a `cargo glory` alias, and `bin/` launchers. It depends on the new library-only
`glory-cli` through a repository-relative path. No global Glory CLI is installed.
The tool package does not depend on the application's library, so it can start
and diagnose the project even when application Rust code fails to compile.

Windows (from the repository root):

```powershell
./examples/counter/bin/glory.ps1 doctor
./examples/counter/bin/glory.ps1 serve --platform web
./examples/counter/bin/glory.ps1 run --platform desktop
./examples/counter/bin/glory.ps1 build --platform web --release
./examples/counter/bin/glory.ps1 bundle --platform web
```

The Web server uses loopback port 8080 by default (`--port` overrides it).
`serve` watches sources/assets and refreshes the page after a successful build.
A failed rebuild preserves the previous output and displays compiler errors.
A refresh starts a new app; reactive state is not preserved across rebuilds.
`run --platform web` starts the server without watching.

No extra project configuration is needed here: the CLI infers the cdylib Web
entry, the `web` feature, and the unique desktop binary's required features.
See [the tool package README](../../tools/cli/README.md) for manifest overrides,
other applications, workspace selection and reproducible tool installation.

The launchers set caches, native tool output and temporary files under
`target/verification/glory-projects/<project-path-hash>` before Cargo starts. Application
builds use a separate `app-target` directory. `GLORY_BUILD_ROOT` can select another
project directory in the project-local verification directory. A matching wasm-bindgen is installed in
that project's versioned tools directory on first build. No global bindgen is
selected implicitly; `--bindgen` accepts an explicitly supplied, checked binary.

For WSL, first verify the D: mount, then use the shell launcher:

```sh
sh ./examples/counter/bin/glory doctor
sh ./examples/counter/bin/glory serve --platform web
```

With an already configured D: Cargo environment, `cargo glory ...` also works
inside the example. It is a project alias for the private tool package. Prefer
the bin launcher when Cargo's default target is configured for cross-compilation.

`build.ps1` remains a small forwarding convenience for existing CI commands;
`-BuildRoot` selects the CLI build root and `-Bindgen` passes an explicit binary.
Its Web output is now `<BuildRoot>/web-debug`, or `web-release` in release mode.
Desktop installers, mobile hosts and Rust hot-patching are not implemented.

## Checks

Set Cargo home, target and temporary directories on D: and verify metadata first.
Then the shared widget can still be tested directly:

```powershell
cargo test --locked --manifest-path examples/counter/Cargo.toml
./examples/counter/bin/glory.ps1 check --platform web
./examples/counter/bin/glory.ps1 check --platform desktop
./examples/counter/bin/glory.ps1 fmt --check
```

The dedicated Playwright counter project verifies actual buttons, controlled
input, Enter commits and reset. The CLI package also has a disposable-project
browser acceptance driver for rebuild/error recovery. OS IME, screen-reader and
other device acceptance follow the adapters' documented boundaries.
## Seven GUIs on Apace

Run the desktop gallery with `cargo run --features seven-guis --bin seven-guis`
from this directory. It mounts the seven benchmark tasks on the CPU window
backend. Click the circle canvas to draw or select a circle, then edit its
radius. Cells supports arithmetic, references and ranges, with rows shown in
pages.

The gallery ports the native tasks from
[Apace's Seven GUIs example](https://github.com/glory-rs/apace/tree/13d4397cd8f9abc9a2b6d4e7ca3cb85a9be24fea/examples/seven_guis).
The reused cell expression parser retains its original copyright and is
used under the upstream Apache-2.0 license.
