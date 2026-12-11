# Portable routing example

The same page factory runs in CSR, synchronous SSR/hydration and a native
WindowApp. The shell editor retains identity across child-parameter changes.

With wasm-bindgen-cli 0.2.130 on PATH and the repository's Playwright installed,
run the acceptance script from the repository root.

```powershell
./examples/routing/check-split.ps1
```

The script uses the CLI to build the same Web example as a single bundle and
with `--split`. On the home route it measures the browser's encoded and decoded
JS and Wasm payload before the Markdown report is visited. The test also covers
HTTP 503 and retry during navigation and hydration, cached re-entry, navigation
supersession, and the split report updating a signal displayed by the shell.

The original eager routing regression suite can run against those artifacts.

```powershell
$routingTarget = (cargo metadata --no-deps --format-version 1 --manifest-path examples/routing/Cargo.toml | ConvertFrom-Json).target_directory
$env:GLORY_ROUTING_SITE = Join-Path $routingTarget 'routing-mono/web-release'
node examples/routing/browser.cjs
```

The browser scripts start their own loopback servers. Set `GLORY_CHROME` to an
existing Chrome executable if needed. The eager suite checks CSR/SSR adoption,
dirty editor identity/selection, query/hash, history,
duplicate-URL scroll restoration, cancellation of superseded anchor retries,
CSR initial fragments with delayed WASM, raw anchors, fallback and cleanup.
It also installs explicit allow/block/pending async guards after CSR and SSR
adoption, then clicks the Rust `link_with` controls to verify supersession,
retained editors and cancellation without a late callback on teardown.

```powershell
cargo run --locked --manifest-path examples/routing/Cargo.toml --features native --bin routing-native
```

The native entry uses the existing Wingy event loop on desktop/iOS. Android
applications build the same WindowApp using their NativeActivity/GameActivity
entry and attach_router; an application-owned AndroidApp is required.
NativeNavigation can also be used without Wingy or Apace.
