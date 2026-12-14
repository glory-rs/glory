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

## Application-driven redraw

Hosts that drive extra frames on a timer can call
`Shell::redraw_if_changed(id)` on the event-loop thread. Continue forwarding
every native `RedrawRequested` event. Exposure and compositor recovery may
require the same image again even when the document has no changes.

The conditional path always polls and resolves. With Apace's
`redraw_with_reuse`, consecutive ticks can skip recording when a resolved
static document has unchanged paint inputs and the renderer still holds
reusable submitted history. Newer Apace builds also prime the paint stamp
during ordinary native redraws so the first subsequent tick can skip recording.
Older engines and uncertain inputs use the command comparison path. This
compares immutable groups by identity and position and checks remaining
commands individually before acquiring a surface. Dynamic textures, missing
history and shadow mode require a draw. A changed frame can pay for an
extra comparison before damage analysis.

`Some(true)` indicates a successful queue handoff. `None` means the window
has closed. For `Some(false)`, check the change in `DamageStats::skipped_frames`
to distinguish a verified match from hidden, blocked or failed draws. On a
match the last submitted frame's counters stay intact. The subset skipped
before recording increments `unrecorded_frames` and leaves `drawn_frames`
unchanged. These counters do not measure display completion.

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
   overlaps the damage. Validated reusable frames encode directly into the
   Vello GPU scene without cloning recorded Bezier paths, intersecting
   rectangular clips lazily on the CPU, reducing straight-band rounded-box
   strips and clips to `fill_rect` / rectangular clips, culling exterior
   rounded-corner cutouts, deduplicating full-region opaque initial fills,
   and omitting the full-surface depth attachment on partial passes. Control
   commands and unknown bounds always replay. Zero damage skips scene encoding
   and drawing. See the scrolling and output rules below for the additional
   transfer paths.
4. Commit history only after the presentation API returns success. An
   acquisition or handoff error invalidates history. wgpu_context handles
   recoverable swapchain reconfiguration internally while the independent
   intermediate texture survives. Suspend, surface recreation and zero
   size release the surface state. Backend panics use the existing shell
   error path. Recovery tests recreate a device and simulate a rejected
   handoff. They do not induce a physical GPU reset.

## Host-controlled View backgrounds

With the paint feature, use `Renderer::set_paint_background` for a native
View whose solid color is driven by the host. Supply a live Glory node ID,
not an Apace engine ID. For example, after mounting a View:

```rust,ignore
let id = app.tree().roots()[0];
let hot = app.scope().cage(false);
let host = renderer.clone();
app.scope().effect(move || {
    let red = glory_render::style::Color(255, 0, 0, 255);
    host.set_paint_background(id, hot.get().then_some(red)).unwrap();
});
app.flush()?;
```

Keep the effect within the target's lifetime. A removed ID returns an error.
The setter returns whether the override changed. Passing `None` reveals the
current CSS background color. The override replaces only the solid layer of
a painted box, under background images and subject to clipping and opacity.
It takes precedence over the CSS color even with `!important`. It does not
participate in transitions or selectors and never updates the semantic tree
or computed style. Keep using class and style bindings for CSS-driven state.
Apace versions without this API return `Error::Unsupported` through the
adapter. On those versions use the regular CSS path.

## Small opaque repairs

On a retained partial frame, try to build all dirty regions in CPU memory
before scheduling any upload. Start with the same opaque white base and
visit the same intersecting commands in paint order. Use integer-aligned
rectangles and clips, including straight bands of rounded boxes when no
curved edge touches the repair. A translucent solid fill is eligible only
when every pixel it covers is still white. Hybrid packs premultiplied
RGBA8, so each output channel then equals the packed color channel plus
255 minus the packed alpha. This avoids a blend rounding decision. On
Intel Vulkan and DX12 these strips bypass the Hybrid staging texture as well.
Stop at the first unsupported operation. Any failure
discards the entire plan and sends the damage through Hybrid.

Limit the combined upload to 64 KiB including 256-byte row alignment,
the clip stack to 15 nested clips, and overdraw to 65,536 filled pixels
per frame. Keep the last two distinct padded payloads per surface in
lazily allocated 64 KiB GPU buffers with corresponding CPU bytes. Compare
the entire byte slice before reusing a buffer. On a miss, queue a write
to the least recently used slot and rotate the CPU scratch vector into
that slot. After 32 consecutive misses, bypass full-buffer comparisons for
32 frames (clearing the overwritten slot's CPU mirror) and probe a 3-frame
window periodically so repetitive workloads recover hits. Buffer reuse is
independent of history texture validity. Each
copy uses the current region, row pitch and offset. Encode
buffer-to-texture copies after any history movement and before final
output so that scrolling cannot overwrite repairs. Full redraws and
shadow verification still use Hybrid.

## Scrolling and output

For a previously admitted frame, compare the whole ordered stream before
rebuilding path bounds. If commands are identical or only solid fill colors
change, transfer the validated bounds to the new frame and mark the changed
fills. If that fails, try the grouped vertical scroll proof described below.
Other changes use the general analysis. Shadow mode always runs that
general analysis.

When proposed damage covers at least 15% of the surface, check the full
ordered command stream for a common integer translation. Require at least
four moving commands, one rectangular scrollport covering at least 15% of
the surface, and at least 60% overlap within it. Each moving command must
match exactly after removing its translation. Static solid backgrounds
painted behind the scrollport whose clipped bounds cover the scrollport and
stationary content outside it are safe; overlays painted after moving content
are rejected. An overlapping fixed overlay, a nonrectangular scrollport clip,
a scale transform or fractional movement falls back to ordinary damage
processing. Vertical scrolling accepts solid fills, solid text and balanced
`PushClipLayer..PopLayer` subtrees; changed command counts inside a single
scrollport also attempt prefix/suffix unit alignment and bounded gap repair
before falling back. Horizontal reuse is limited to integer-aligned solid
rectangles and rectangular clips. Horizontal shifts of overlapping rounded
fills produced one-channel rounding differences in GPU readback.

On `COPY_DST` surfaces, scrolling advances a logical-to-physical ring offset
inside the active scrollport instead of copying the retained texture each
frame. Partial patch uploads and Hybrid repairs map
damage slices into their wrapped physical coordinates, and final presentation
unwraps the scrollport plus any stationary surroundings directly into the
acquired destination texture via partitioned non-overlapping native copies.
Switching to a different active scrollport while wrapped, or presenting to a
destination without `COPY_DST`, lazily allocates the spare retained texture to
unwrap or translate history (`Scroll::copy`) before continuing. After a
horizontal scroll, edits that introduce curves, glyphs or other draws that
require their original x coordinates also unwrap history before replay.
On Intel Vulkan and DX12, in-place Hybrid draws occasionally changed pixels next to
a wrapped repair strip. While the ring has a nonzero offset, draw Hybrid
repairs into the spare texture in logical coordinates and copy only the
damaged pixels back to the ring. Buffer uploads still go directly to the
ring. Other adapters can keep a single texture for a single scrollport.
Failed output discards the history and ring offset before another draw. When allocated, an
additional 1280×720 four-byte spare texture costs 3,686,400 logical bytes and
survives until resize or surface teardown.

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
`history_copy_pixels` measures migration of previously retained pixels on
the last frame. It excludes copies of freshly drawn repairs, which cost
an extra `damage_pixels` transfer on the Intel Vulkan and DX12 staging path.
`scroll_frames`, `texture_copies` and `direct_frames` count
successful scroll reuse, native final copies and direct draws respectively.
`patch_bytes` counts padded patch bytes used on the last successful frame.
`patch_upload_bytes` counts the portion written by the CPU. A buffer hit
leaves the latter at zero. The final transfer still covers the full acquired
image. Transfer-only frames use the texture directly and omit its view.
Direct rendering and shader blits still require a destination view.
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

## Partial replay with nested clips

When building frame bounds, record each clip's conservative device-space
coverage, the command after its pop and the next sibling or ancestor's
successor in preorder. A disjoint region skips the entire balanced span.
Controls keep their unbounded damage entries so structural changes still
force full replay. Color-only updates transfer the validated span index
along with bounds. The cost is one additional entry per clip.

The last mode of this benchmark clears the spare command vector and
reuses its allocation alone. The native window now also reuses individual
command slots as described below.

```powershell
cargo test --release --locked -p glory-apace --no-default-features --features shell-incremental,raster --lib gpu_clip_cost -- --ignored --nocapture
```

The 1280 × 720 offscreen test changes two distant cards among 360, each
with two rounded clips. The 1,800-command stream yields two damage regions.
The linear control disables span jumps. All three modes build the same
initial index. Modes rotate each iteration with 10 warmups and 100 samples.
The timer includes scene recording, damage, replay, texture copy and GPU
drain. It excludes DOM work, screen presentation and the pixel comparisons
against full redraw on iterations 1, 2 and 109 (zero-based).

Windows, GTX 1060 6 GB. Each timing is the median of the corresponding
statistic across three Release runs.

| Mode | Commands replayed | Median µs | p95 µs |
| --- | ---: | ---: | ---: |
| Linear replay, fresh allocation | 2882 | 1732.1 | 2595.4 |
| Clip jumps, fresh allocation | 10 | 723.4 | 1216.5 |
| Clip jumps, recycled allocation | 10 | 678.8 | 1177.9 |

Median time decreased 60.8% overall. Reusing the command vector reduced
the clip-jump median by another 6.2% relative to fresh allocation.
The workload favors sparse edits under many clips. A full redraw cannot
skip those clips, and frequent structural changes rebuild the index.

## Reusing recorded paths and glyph buffers

The native incremental recorder rotates two scenes. The last successful
frame stays read-only during recording and supplies the damage comparison.
An older reusable scene supplies mutable command slots in paint order.
A slot never proves that the element or command is unchanged. Apace
still calls the painter for each command in a cached display list.

Solid fills and clip pushes reuse equal path slices. Changed shapes can
reuse path capacity. Solid glyph runs refresh their glyphs, font, variation
coordinates, brush, style and transforms in place. Other draws go through
AnyRender and replace the corresponding slot. Reset rewinds the cursor.
Finishing a shorter stream discards its unused tail.

This keeps up to one extra scene of reusable history, including font
references. The spare is limited to 32,768 command slots, with the same
262,144 combined path-element and glyph admission limit as history.
Invalidation releases both. Direct frames cannot become spares.
The tradeoff is higher idle memory in exchange for fewer allocations.

```powershell
cargo test --release --locked -p glory-apace --no-default-features --features shell-incremental,raster --lib recorder_cost -- --ignored --nocapture
```

The test replays 360 already-recorded rounded cards, each with a clip,
solid fill, system-font glyph run and pop. Both modes alternate between
two buffers. The control clears the command vector and keeps its capacity.
The edit case changes one fill and one glyph position. Scroll changes
vertical translations. Every resulting command stream is checked against
the input. Timing covers CPU recording only, including reset and finish.
It excludes fixture construction, equality checks, DOM work and GPU work.
Each run alternates mode order with ten warmups and 100 timed samples.

Windows, Core i7-14700KF. Timings are the medians of seven Release runs
per statistic. The last column is the median of the seven within-run
reductions in median time. All samples, including the slower first run,
are included.

| Case | Vector only median / p95 µs | Slot reuse median / p95 µs | Paired reduction |
| --- | ---: | ---: | ---: |
| Static | 188.4 / 267.7 | 86.7 / 139.3 | 54.8% |
| Edit | 183.6 / 289.1 | 81.7 / 136.2 | 54.4% |
| Scroll | 198.7 / 249.7 | 89.2 / 114.6 | 55.1% |

The benefit depends on stable command order. Insertions, reordered layers
and changing command kinds can cause replacement. These measurements do
not predict complete frame time or stack with the GPU percentages above.

## Immutable group submission

With the Apace group sink installed, a window passes immutable display
lists to the incremental recorder. Both rotating buffers warm separately.
Each buffer associates up to 64 command ranges with weak references to
the Apace lists, keyed by start offset. A matching allocation and offset
can reuse the whole range. A translation change updates transforms from
the original list. It never accumulates offsets from successive scrolls.
Replacements and shifted ranges use the existing slot recorder. Reset
after a partial write drops the previous markers. Failed presentation,
resize and suspension invalidate the buffers.

The last successful frame reports `group_hits` and `skipped_recordings`.
These count recorder work avoided. Damage detection separately reports
`skipped_comparisons`. The GPU still replays damaged regions.
The pinned Apace 0.5 revision lacks the sink. Its windows keep using
ordinary paint calls with zero group hits. No dependency pins changed.

On Windows, require actual group reuse in the hidden native window with
the companion Apace checkout. Omit the environment flag for the pinned
engine compatibility check.

```powershell
$env:GLORY_REQUIRE_SHARED_GROUPS = "1"
cargo test --locked -p glory-apace --no-default-features --features shell-incremental,raster --lib native_surface -- --ignored --nocapture
```

The recording test above now also models Apace list submission. It
partitions the 360 cards into 12 groups of at most 32 cards. The edit
replaces just one full group per frame. The other groups retain their
original identity. Static and scroll cases skip all 1,440 individual
paint calls after warmup. Editing skips 1,312. Every output command
is checked against the original, including translated glyphs and clips.

Five final Release runs on Windows, 10 warmups and 100 timed samples per
mode in rotating order. The table gives the median of each statistic
across runs and the median paired reduction relative to slot reuse.
Other compilation activity overlapped this batch. Use within-run comparisons.
The fixture models the group boundary and excludes building the groups.
These are CPU recording measurements, excluding layout, damage, GPU
submission and presentation.

| Case | Slot median / p95 µs | Group median / p95 µs | Paired reduction |
| --- | ---: | ---: | ---: |
| Static | 128.3 / 222.0 | 1.9 / 3.8 | 98.5% |
| Edit | 139.7 / 208.7 | 16.1 / 23.5 | 88.8% |
| Scroll | 150.9 / 225.6 | 27.1 / 38.4 | 83.2% |

The hidden Windows surface test separately verified that four boxes
beside nested text skipped four paint calls in one group on the new
engine. A color edit invalidated the group and repaired 9,620 pixels
on both engines. The pinned engine used no shared groups.


## Comparing damage by immutable group

The comparison uses the last successfully submitted frame. A match in the
recorder's older spare buffer alone cannot establish that the visible
pixels are current. For equal-length streams, merge the ordered markers
from the two frames. Each matched range has the same start, end, weak
allocation identity and translation. Compare the intervening commands
normally, including clip controls outside a matched range.

Both the color-only bounds reuse path and general equal-length difference
use this check. Changes in command count keep the ordinary common-prefix
and common-suffix scan. Unsupported operations still force full replay.
`skipped_comparisons` counts commands skipped in the completed comparison.
An aborted fast path contributes nothing. A newly warmed window can skip
comparison on the second frame even before the recorder has a spare.

```powershell
cargo test --release --locked -p glory-apace --no-default-features --features shell-incremental,raster --lib gpu_group_damage_cost -- --ignored --nocapture
```

The benchmark compares identical materialized inputs with and without
group markers. Static and edit workloads use 360 double-clipped cards
in 12 groups at 1280 × 720. The edit alternates two colors on distant
cards in different groups. Scroll translates 360 individual rounded
fills and exercises the no-match path. Every frame checks the damage
classification, area and replay count. Iterations 10, 11 and 109 also
compare both GPU outputs byte for byte with full redraw.

The CPU interval isolates the damage decision with precomputed bounds.
The separate offscreen interval starts with the recorded input and includes
the actual damage analysis, any bounds rebuild, scroll detection, replay,
texture copy, queue submission and GPU drain. Both exclude layout,
recording, display and reference readback. Do not add the two intervals.

Windows, GTX 1060 6 GB, five Release runs. After 10 warmups each run
alternated the order of the two modes for 100 measured frames per mode.
Times are medians across runs of each statistic. Percentages are medians
of the within-run reductions in median time.

| Case | Skipped / total | CPU linear median / p95 µs | CPU grouped median / p95 µs | Offscreen linear median / p95 µs | Offscreen grouped median / p95 µs | Paired offscreen reduction |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Static | 1800 / 1800 | 80.6 / 148.2 | 0.4 / 0.9 | 285.9 / 482.8 | 215.5 / 351.9 | 24.6% |
| Two edits | 1480 / 1800 | 80.8 / 142.9 | 15.0 / 27.8 | 475.4 / 832.7 | 399.6 / 634.6 | 15.9% |
| Scroll | 0 / 360 | 9.2 / 17.9 | 9.4 / 17.7 | 366.4 / 593.8 | 375.9 / 580.6 | -0.7% |

Translation changed in every group during scrolling. The paired offscreen
change ranged from about 0.9% faster to 3.5% slower. There was no
consistent scroll improvement. These figures predate the grouped scroll proof. The scroll test uses a different command
mix and is intended for comparing the two modes within that row.

## Grouped vertical scroll detection

An immutable Apace list with the same allocation, start and end as the last
submitted list can prove that only its placement changed. All moving lists
must translate by the same nonzero integer vertical distance inside the
same rectangular scrollport. Verify every gap between moving ranges,
including stationary backgrounds, overlays and the enclosing clip stack.
Walk clip spans once in paint order across gaps and moving groups. Keep
the exact scrollport separate from clip coverage expanded for antialiasing.
Each moving group must restore the clip depth it inherited.
The ordinary minimum coverage, overlap and moving command count still apply.

On the first qualifying move, cache each solid fill's local path bounds.
Keep fractional curve extrema intact. Each frame translates these local
bounds, adds the antialiasing margin, rounds out, then intersects with
the surface and enclosing clip. This preserves geometry entering from
outside the previous viewport. Glyph runs keep the enclosing clip bound.
The extra CPU storage scales with the number of moving commands. The new
path uses the same two retained GPU textures and still projects bounds
per command. It skips repeated path analysis and command equality checks.

For cached fills, local coordinates are finite and bounded by 250,000.
The fast projection accepts only a translation with both offsets at most
500,000 in magnitude. These limits keep the sum within the general
1,000,000 coordinate budget. Both paths use the same pixel margin and
clipping. A fresh frame can fall back to general affine projection.

Each engine keeps scratch storage for clip and backdrop checks, projected
bounds, group matches and damage regions. Only a successful grouped move
swaps projected bounds into history. A rejected candidate leaves the
previous bounds intact. The encoder returns scroll regions for reuse after
encoding. Invalidating history releases the scratch storage. Rebuilding
groups or growing buffers can still allocate.

When rows enter or leave the viewport or a list is rebuilt, construct a
fresh frame with its own validated clip spans and bounds, reusing cached
local `scroll_bounds` for unchanged immutable lists. Cached and fresh
bounds use the same finite-coordinate and precision checks. A failed
cache match restores the clip stack and discards speculative spans, bounds
and element counts together.
Try `Scroll::repair` once before a full comparison. Align the old and new
lists in paint order by their weak identities, reuse validated `scroll_bounds`
on previously verified lists, and fall back to a command-by-command
translation check on first sight. The unchanged prefix and suffix must still
prove a single rectangular port with no interfering overlay. Moving groups
may contain balanced `PushClipLayer..PopLayer` subtrees, updating their
cached `ClipSpan` coverages only after acceptance so rejected candidates
leave history intact.

Between retained lists, strip unchanged translated prefix and suffix units
(leaf draws and balanced clipped subtrees), then align remaining units with
bounded lookahead. Unmatched solid fills and balanced clipped subtrees repair
both the old pixels at their translated destination and the current coverage,
clipped to the port; unmatched unclipped glyph runs still fall back rather
than approximating glyph ink bounds. Include the exposed strip and
merge overlapping regions before replaying the complete stack. The copy
still omits only the exposed strip. Reject a repair that would repaint
more than 40% of the port. If the moving lists alone do not reach the
15% surface threshold, measure full damage and require the repair to save
area and the damage to reach that threshold. Reuse this measurement if
repair fails. The linear detector remains available on rejection.
Horizontal scrolling retains its rectangle-only rule.

`DamageStats::scroll_groups` counts moving lists verified by either grouped
path on the last successful handoff. `scroll_frames` counts successful
scroll copies, including linear detection.

Check against full redraws in both directions with overlapping translucent
cards, row churn, edits and deletions. The second command measures the
unchanged-topology fast path.

```powershell
cargo test --release --locked -p glory-apace --no-default-features --features shell-incremental,raster --lib gpu_scroll_repair -- --ignored --nocapture
cargo test --release --locked -p glory-apace --no-default-features --features shell-incremental,raster --lib gpu_group_scroll_cost -- --ignored --nocapture
```

The control disables only grouped scroll detection. Both engines receive
the same recorded commands and group markers. Each scroll moves by one
pixel for 17 frames and then reverses by 17 pixels. The larger fixture
contains 360 rounded cards in 12 groups on a 1280 × 720 target. The
256 × 128 fixture has 28 cards in four groups inside a 214 × 97 clip,
a stationary header and a background. Both fixtures model stable lists.
Real windows can rebuild lists when culling changes membership.

Every frame checks the scroll count, exposed area, copy size and replay
count. Frames 1, 10, 17, 18 and 109 are compared byte for byte against
full GPU redraw. The CPU interval covers damage analysis, scroll detection
and preparation of history. The offscreen interval includes that work,
GPU replay, texture transfers, submission and queue drain. It excludes
DOM work, recording, display and verification readback.
The benchmark also reports host time from planning completion through
submission (`encode_submit_us`) and the subsequent blocking queue drain
(`wait_us`). GPU execution may overlap submission. These wall-clock
intervals do not measure individual GPU passes.

Windows, GTX 1060 6 GB. Five Release runs alternating mode order each
frame. Each mode has 10 warmups and 100 timed samples per run. Each
timing is the median across runs of that statistic. Reductions use the
median of within-run changes in median time.

| Target | Interval | Linear median / p95 µs | Grouped median / p95 µs | Paired reduction |
| --- | --- | ---: | ---: | ---: |
| Full | CPU planning | 87.6 / 104.5 | 7.2 / 8.4 | 91.8% |
| Full | Offscreen | 291.7 / 410.3 | 209.3 / 350.0 | 29.4% |
| Inset | CPU planning | 9.7 / 12.4 | 2.8 / 4.5 | 71.7% |
| Inset | Offscreen | 161.3 / 272.0 | 154.2 / 271.9 | 4.4% |

The smaller fixture saves little offscreen time and its p95 is essentially
unchanged. The optimization changes CPU planning. Both paths perform
the same texture copies and replay the same commands.
