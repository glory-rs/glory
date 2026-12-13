# Incremental native painting

From the repository root, run `python scripts/ci/library_lockfiles.py --manifest-path Cargo.toml`
to create a missing workspace lock before using `--locked`. If a local lock
predates dependency changes, run `cargo metadata --format-version 1` once
without `--locked` to refresh it.

The regular `shell` feature uses the upstream Vello Hybrid window. Use the
opt-in `shell-incremental` feature (facade `apace-shell-incremental`) for
windows with frequent small changes. CPU window selection still takes
precedence if `shell-cpu` is also enabled. Headless raster and browser
rendering are independent. Only the Windows GPU path was exercised here.

```powershell
cargo run --locked -p glory-apace --features shell-incremental --example window
```

The adapter uses existing AnyRender, Vello Hybrid and wgpu APIs. Apace's
local paint caches can reduce the work of producing the frame independently.
Glory records a full command stream on every requested redraw. It still
runs normal document updates, layout, paint traversal and custom widget
callbacks. No user event or animation is suppressed.

## Damage and recovery

1. Compare ordered commands against one successfully submitted frame per
   surface. For changed lengths, strip the common prefix and suffix. Compare
   old and new bounds in physical pixels, expand by two pixels for antialiasing,
   round out and intersect with the surface and applicable clip envelopes.
   Glyph runs and strokes use enclosing clips. Unbounded changed runs and
   changed clip stacks require full redraw.
2. Merge overlaps and keep at most four disjoint regions. Overflow merges
   into a conservative envelope. At 60% coverage use a full redraw. These
   limits are heuristics. First use, invalidation, resize, scale changes,
   malformed clips, extreme coordinates, images, external textures, shadows,
   blend/filter layers and unsupported commands also force full replay.
   This protects dynamic resources even when their IDs stay the same.
3. Keep an opaque white base matching the default Hybrid window. Load the
   retained color texture, restore the base within each damage clip, then
   replay intersecting commands in order, including unchanged content that
   overlaps the damage. Control commands and unknown bounds always replay.
   Zero damage skips scene encoding and drawing. See the scrolling and
   output rules below for the additional transfer paths.
4. Commit history only after the presentation API returns success. An
   acquisition or handoff error invalidates history. wgpu_context handles
   recoverable swapchain reconfiguration internally while the independent
   intermediate texture survives. Suspend, surface recreation and zero
   size release the surface state. Backend panics use the existing shell
   error path. Recovery tests recreate a device and simulate a rejected
   handoff. They do not induce a physical GPU reset.

## Scrolling and output

For a previously admitted frame, compare the whole ordered stream before
rebuilding path bounds. If commands are identical or only solid fill colors
change, transfer the validated bounds to the new frame and mark the changed
fills. Changed clips, geometry, brush types or transforms use the general
analysis. Shadow mode always runs that general analysis.

When proposed damage covers at least 15% of the surface, check the full
ordered command stream for a common integer translation. Require at least
four moving commands, one rectangular scrollport covering at least 15% of
the surface, and at least 60% overlap within it. Each moving command must
match exactly after removing its translation. Static solid backgrounds
covering the port and stationary content outside it are safe. An overlapping
fixed overlay, a change in command count, a nonrectangular clip, a scale
transform or fractional movement falls back to ordinary damage processing.
Vertical scrolling accepts solid fills and solid text. Horizontal reuse is
limited to integer-aligned solid rectangles. Horizontal shifts of overlapping
rounded fills produced one-channel rounding differences in GPU readback.

The first qualifying scroll lazily allocates a second retained texture.
Copy the translated overlap and stationary surroundings into that texture,
then redraw the exposed strip. Swap the two roles for subsequent scrolls.
Failed output discards the history before another draw. An additional
1280×720 four-byte texture costs 3,686,400 logical bytes and survives until
resize or surface teardown. Small scrollports may still be bandwidth-bound.

Retainable frames encode rendering and final output together. Use a native
texture copy when the surface supports COPY_DST, otherwise a shader blit.
Both fully initialize each acquired swapchain texture, whose old contents
cannot be assumed valid. Frames excluded from history, such as dynamic
external textures, render straight to the acquired surface and avoid the
final copy. A full redraw of a reusable scene seeds the next frame.

History admission stops above 32,768 commands or 262,144 path elements
and glyphs combined. These are counts, not a byte limit. A 1280×720
four-byte color texture adds 3,686,400 logical bytes per window, separate
from depth, atlas, temporary allocations and CPU commands.

## Inspect a window

`Shell::damage_stats(id)` reports per-surface totals for full, partial,
reused and failed frames. Other fields describe the last successful frame.
`damage_pixels` counts proposed coverage after merging and fallback.
`blit_pixels` counts the final copy. It is zero on direct frames.
`history_copy_pixels` measures transfers between retained textures on the
last frame. `scroll_frames`, `texture_copies` and `direct_frames` count
successful scroll reuse, native final copies and direct draws respectively.
`commands` measures input length.
`replayed` can exceed it when several disjoint clips touch the same draw.
`Shell::set_damage_shadow(id, true)` keeps computing damage while forcing
full replay. Pass false to restore incremental drawing. This setting
persists on the renderer across a surface resume. The counters record
API handoff only. Hybrid `WindowStats::presented_frames` remains `None`.

## Reproduce

Run these commands from the Glory workspace. The ignored tests require an
adapter, system fonts and, for the Windows hidden-window test, a desktop.

```powershell
cargo test --locked -p glory-apace --lib --features shell-incremental,raster
cargo test --locked --release -p glory-apace --features shell-incremental,raster --lib incremental -- --include-ignored --nocapture --test-threads=1
cargo check --locked -p glory --no-default-features --features apace-shell-incremental
```

The suite checks coverage against CPU pixel changes and reads GPU pixels
after movement, deletion, overlap, transparency, rounded clips, compositing,
document text, texture mutation, failure recovery and resizing. A hidden
640×480 Windows window with Glory text and a 72×32 background produced
2,516 damaged pixels and a 307,200-pixel copy on a color change. The test
also drives reuse, shadow mode, invalidation, suspend and resume.

## Before scroll reuse · 2026-12-13

Windows, GeForce GTX 1060 6GB, rustc 1.100.0. The original offscreen benchmark
rotates three modes over 360 translucent rounded cards at 1280×720.
After ten warmups per case it measures 100 samples per mode. Mode 2 paints
directly through Hybrid. Mode 0 records, computes damage, forces full
replay and blits. Mode 1 records, computes damage, replays as needed and
blits. All modes submit and wait for the GPU on every sample. The test
checks the final pixels against direct drawing. Measurements include scene
construction and exclude DOM work, layout, swapchain waiting and display.
These are wall-clock costs for this synthetic scene, not application FPS.

| Case | Direct median / p95 µs | Shadow median / p95 µs | Incremental median / p95 µs |
| --- | ---: | ---: | ---: |
| Static redraw | 1623.4 / 2542.8 | 1807.4 / 2716.5 | 509.5 / 914.0 |
| One card toggles color | 1656.8 / 2448.9 | 1949.7 / 2708.1 | 665.9 / 1129.6 |
| Whole grid scrolls | 1577.4 / 2527.0 | 1834.9 / 2824.5 | 1937.8 / 2964.6 |

The static case replays zero commands after warmup. The color change
replays 9 of 360 with 2,665 damaged pixels. Both still copy 921,600
pixels. Scrolling forces full redraw and pays for recording, comparison
and the extra blit. Its median rose 22.8% over direct rendering in this
run. An earlier run also showed a scrolling regression (11.2%). Load
varied across runs. These results motivated the scroll and output changes below.

## Scroll and transfer comparison · 2026-12-13

The current `gpu_cost` test rotates four paths on the same adapter in each
iteration. Mode 1 retains the old separate shader blit and disables scroll
reuse. Mode 2 draws directly. Mode 0 exercises scroll reuse and a fused
shader blit on a destination without COPY_DST. Mode 3 uses scroll reuse
and a native texture copy. All retained modes include the full output
transfer. Direct drawing writes the destination once. Readback checks the
final pixels for each scenario after timing. Use the within-run reference
for comparisons because background CPU load varies.

The scrolling grid advances by one pixel and wraps every 18 steps. The
last one-pixel shift copies 920,320 pixels between history textures,
repairs a 1,280-pixel strip and transfers 921,600 pixels to the output.
The speedup comes from avoiding repeated scene rasterization even though
history migration adds bandwidth. Static frames require only the final
transfer. With an external texture, the direct path avoids the intermediate
and records zero output-copy pixels.

A separate test scrolls an actual Glory document with text in a 192×80
port. Seven of eight changes reuse the overlap. A one-pixel step repairs
192 pixels, down from 15,908 pixels of conservative damage. A jump that
changes the visible rows falls back. The test compares every frame with
full GPU replay. Other tests cover fixed headers, direction reversal,
horizontal rectangles, overlay rejection, fractional offsets, a failed
scroll handoff and native Windows surface acquisition.

Same machine and 360-card setup as above. Each entry gives median / p95
in microseconds. Report the median of each statistic across three runs
of 100 measured samples per case and mode, after ten warmups.

| Case | Direct | Previous incremental | Fused shader | Native copy | Median reduction vs previous |
| --- | ---: | ---: | ---: | ---: | ---: |
| static | 1421.1 / 1575.8 | 375.6 / 504.8 | 314.3 / 401.5 | 305.5 / 384.7 | 18.7% |
| hover | 1391.3 / 1583.5 | 489.7 / 654.6 | 428.8 / 562.5 | 429.1 / 595.6 | 12.4% |
| scroll | 1360.3 / 1600.9 | 1474.9 / 1690.7 | 528.1 / 679.4 | 534.5 / 644.7 | 63.8% |

The native transfer path has the best static median. Shader and native
copy medians are close on hover and scrolling. The previous-to-current
difference includes bounds reuse, scroll repair and submission changes,
so it cannot be attributed to the copy instruction alone. The direct
Hybrid window remains the default pending measurements on other devices
and larger application workloads.
