# Display API / XML example

Enable `glory`'s opt-in `dsl` feature and import `glory::display::prelude::*`.
This example deliberately names the dependency `g` to verify macro hygiene.

The default build uses `view!`; `--features hand` uses the equivalent static
Template plus configuration chain. Both display a counter, a conditional read,
one-time text, dynamic class, and an independently owned Counter widget.
The acceptance-only exports exercise temporary rows/widgets and cleanup.

```powershell
./scripts/web/build-display-web.ps1
./scripts/web/build-display-web.ps1 -Hand
node examples/display-web/acceptance.cjs my-run
```

Builds, temporary files and evidence default to `target/verification/glory-dsl-20261028`.
The Node driver owns its local HTTP server and browser and closes both.
Open the built `dsl/site` with a local HTTP server to use it interactively.

`App::render` installs the root once; later writes to Cage update its fields.
For lists, `view(...).mount(app, scope)` creates an unplaced instance; place it
in an Outlet and keep its Scope. Dropping that Scope retires it. Dropping only
the Mounted handle does not dispose a live Scope.

For a normal application without acceptance glue, use
[src/bin/counter.rs](src/bin/counter.rs): `#[widget]`, `App::launch`, `<Each>`,
`<Show>`, widget children, `field!` and typed class toggles.

```powershell
./scripts/web/build-display-web.ps1 -Bin counter
```

The profile supports div/span/button/a/h1/table/tbody/tr/td, text, finite static
attributes, class/title/aria-label bindings, boolean class toggles and click.
`<Content value={...}/>` accepts a view, optional view or sequence; fragments
and widget children retain real DOM ranges without a visible wrapper.
`Show` retires its branch when hidden and creates fresh state on reentry.
`Each` retains keyed row state across movement and same-key value replacement.
See the [API guide](../../docs/v2-display-keyed-content-guide-2026-10-28.md)
for ownership and error contracts. Mixed trees also work with standard
`web::launch` / `web::hydrate`, `ssr::snapshot` and the native Widget host.
Controlled editors use Widget tags within the same DSL.

Browser drivers accept `PLAYWRIGHT_MODULE` and `BROWSER_EXECUTABLE` overrides.
Use `GLORY_WIDGET_SITE`, `GLORY_MIXED_SITE` or `GLORY_MIXED_STREAM_SITE` to select
an explicitly built fixture directory; streaming also uses `GLORY_MIXED_STREAM_BIN`.

The same `Widget` contract now backs XML widget tags, semantic controls and function
widgets; see the [unification guide](../../docs/v2-widget-dsl-unification-2026-10-29.md).
`unified-acceptance.cjs` tests the mixed HTML/semantic-widget fixture, including keyed
focus preservation, a self-dismissing branch and owned cleanup. Point
`GLORY_WIDGET_SITE` at the built fixture's `site` directory when using a custom
build root.

`src/mixed.rs` is shared by the actual SSR generator and browser CSR/adoption.
All widgets in these fixtures are Glory-owned; downstream widget compatibility
belongs in the consumer repository. Run
`../../scripts/web/build-mixed-display.ps1 -Verify` from this directory to build and
exercise it. Existing `fn button(...) -> impl Widget` factories use
`<{button(...)}/>`; concrete builders also accept setters and children, e.g.
`<{g::ui::view()}><g::ui::Button label="Save"/></>`.

`../../scripts/web/build-mixed-stream.ps1 -Verify` exercises a real gated Rust HTTP
stream and final WASM adoption using `src/stream_mixed.rs`. It also checks dirty
editors/focus, keyed tables, template suspension, declaration retirement, invalid
slot payloads and pending-response cancellation. The Node driver owns and closes
its HTTP server, Chrome process and server children; evidence goes to the D-drive
`mixed-stream-site` directory.

`../../scripts/web/build-island-readiness.ps1 -Verify` builds the dedicated Widget
island fixture and runs real Chrome acceptance at 1/32/64/65/128/256 live islands.
The driver checks raw updates, shared and local reactive updates, pending host
input, real editing, dirty query barriers, teardown and recreation. It writes
fixed pump counts and seven debug timing samples to
`target/verification/glory-semantic-ui/island-readiness-site/island-readiness-evidence.json`.
`GLORY_ISLAND_COUNTS` may select a smaller comma-separated matrix.
`island_flushes` counts explicit calls from the display app to pump its shared
semantic host. The timing samples describe the local debug fixture.
Each document admits up to 64 independently launched or hydrated semantic WebApps.
Widget islands mounted inside a display App share its runtime and semantic host.
The host is released when the last island retires. The fixture grows a live
list from 64 to 65 islands while all standalone slots are occupied, checks
rejection and reuse of standalone slots,
and verifies modal isolation across display Apps and cleanup after a widget error.
