use anyrender::recording::RenderCommand as Cmd;
use anyrender::{Paint, PaintScene, Scene};
use anyrender_vello_hybrid::{ImageManager, VelloHybridScenePainter};
use kurbo::{Affine, Rect, Vec2};
use peniko::{Color, Fill};
use rustc_hash::FxHashMap;
use vello_common::paint::PaintType;
use vello_gpu::{RenderSize, Renderer, Resources, TargetInit};
use wgpu_context::DeviceHandle;

use super::damage::{Damage, Frame};
use super::scroll::{RoundedBox, RoundedClip, Scroll, ScrollScratch};
use super::{DamageStats, FORMAT, record, wgpu};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Ring {
    port: Option<Rect>,
    ox: u32,
    oy: u32,
}

impl Ring {
    pub fn is_flat(&self) -> bool {
        self.port.is_none() || (self.ox == 0 && self.oy == 0)
    }

    pub fn splits_rows_only(&self, r: Rect) -> bool {
        let Some(p) = self.port else {
            return true;
        };
        if self.ox == 0 && self.oy == 0 {
            return true;
        }
        r.intersect(p).is_zero_area() || (self.ox == 0 && r.x0 >= p.x0 && r.x1 <= p.x1)
    }

    pub fn can_advance(&self, port: Rect) -> bool {
        self.is_flat() || self.port == Some(port)
    }

    // A later edit can introduce curves or glyphs after a rectangle-only
    // horizontal scroll. Replaying them at a different x can change coverage.
    fn needs_flat_replay(&self, frame: &Frame, regions: &[Rect]) -> bool {
        let Some(port) = self.port.filter(|_| self.ox != 0) else {
            return false;
        };
        regions.iter().any(|r| {
            let inside = r.intersect(port);
            !inside.is_zero_area()
                && frame
                    .try_visit_region(inside, |cmd| {
                        super::scroll::horizontal_safe(cmd).then_some(())
                    })
                    .is_none()
        })
    }

    pub fn advance(&mut self, scroll: Scroll) {
        let p = scroll.port;
        let pw = p.width() as i64;
        let ph = p.height() as i64;
        debug_assert!(pw > 0 && ph > 0);
        let base_x = if self.port == Some(p) {
            i64::from(self.ox)
        } else {
            0
        };
        let base_y = if self.port == Some(p) {
            i64::from(self.oy)
        } else {
            0
        };
        let ox = (base_x - scroll.delta.x as i64).rem_euclid(pw) as u32;
        let oy = (base_y - scroll.delta.y as i64).rem_euclid(ph) as u32;
        if ox == 0 && oy == 0 {
            *self = Self::default();
        } else {
            self.port = Some(p);
            self.ox = ox;
            self.oy = oy;
        }
    }

    pub fn map_rect(&self, r: Rect, out: &mut Vec<(Rect, Vec2)>) {
        if r.is_zero_area() {
            return;
        }
        let Some(p) = self.port.filter(|_| self.ox != 0 || self.oy != 0) else {
            out.push((r, Vec2::ZERO));
            return;
        };
        let inside = r.intersect(p);
        if inside.is_zero_area() {
            out.push((r, Vec2::ZERO));
            return;
        }
        for ext in [
            Rect::new(r.x0, r.y0, r.x1, inside.y0),
            Rect::new(r.x0, inside.y1, r.x1, r.y1),
            Rect::new(r.x0, inside.y0, inside.x0, inside.y1),
            Rect::new(inside.x1, inside.y0, r.x1, inside.y1),
        ] {
            if !ext.is_zero_area() {
                out.push((ext, Vec2::ZERO));
            }
        }
        let pw = p.width();
        let ph = p.height();
        let ox = f64::from(self.ox);
        let oy = f64::from(self.oy);
        let split_x = p.x1 - ox;
        let split_y = p.y1 - oy;
        let xs = [
            (inside.x0, inside.x1.min(split_x), ox),
            (inside.x0.max(split_x), inside.x1, ox - pw),
        ];
        let ys = [
            (inside.y0, inside.y1.min(split_y), oy),
            (inside.y0.max(split_y), inside.y1, oy - ph),
        ];
        for (xa, xb, sx) in xs {
            if xa >= xb {
                continue;
            }
            for (ya, yb, sy) in ys {
                if ya >= yb {
                    continue;
                }
                out.push((Rect::new(xa, ya, xb, yb), Vec2::new(sx, sy)));
            }
        }
    }

    pub fn copy_unwrapped(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        surface: Rect,
        scratch: &mut Vec<(Rect, Vec2)>,
    ) {
        if self.is_flat() {
            encoder.copy_texture_to_texture(src.as_image_copy(), dst.as_image_copy(), dst.size());
            return;
        }
        scratch.clear();
        self.map_rect(surface, scratch);
        for &(logical, shift) in scratch.iter() {
            copy_rect(encoder, src, dst, logical + shift, -shift);
        }
    }
}

fn copy_rect(
    encoder: &mut wgpu::CommandEncoder,
    src: &wgpu::Texture,
    dst: &wgpu::Texture,
    r: Rect,
    shift: Vec2,
) {
    let origin = |rect: Rect| wgpu::Origin3d {
        x: rect.x0 as u32,
        y: rect.y0 as u32,
        z: 0,
    };
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            origin: origin(r),
            ..src.as_image_copy()
        },
        wgpu::TexelCopyTextureInfo {
            origin: origin(r + shift),
            ..dst.as_image_copy()
        },
        wgpu::Extent3d {
            width: r.width() as u32,
            height: r.height() as u32,
            depth_or_array_layers: 1,
        },
    );
}

fn can_ring_scroll(s: Scroll, surface: Rect) -> bool {
    s.port == s.port.expand()
        && s.port.width() >= 1.
        && s.port.height() >= 1.
        && s.port.x0 >= surface.x0
        && s.port.y0 >= surface.y0
        && s.port.x1 <= surface.x1
        && s.port.y1 <= surface.y1
        && s.delta.round() == s.delta
}

enum ClipEntry {
    Rect { rect: Rect, pushed: bool },
    Path { parent_rect: Rect },
}

#[derive(Clone, Copy)]
enum LocalShape {
    Rect(Rect),
    Rounded(RoundedBox),
    Other,
}

pub(super) struct Engine {
    renderer: Renderer,
    resources: Resources,
    size: RenderSize,
    depth: wgpu::TextureView,
    scene: vello_gpu::Scene,
    images: FxHashMap<u64, vello_common::paint::ImageId>,
    pub textures: record::Textures,
    history: Option<Frame>,
    recording: record::Recording,
    retained: Option<wgpu::TextureView>,
    spare: Option<wgpu::TextureView>,
    ring: Ring,
    isolate_ring_draws: bool,
    ring_pieces: Vec<(Rect, Vec2)>,
    encode_pieces: Vec<(Rect, Vec2)>,
    clip_stack: Vec<ClipEntry>,
    scroll_scratch: ScrollScratch,
    patches: super::patch::Patches,
    blitter: Option<wgpu::util::TextureBlitter>,
    pub stats: DamageStats,
    pub shadow: bool,
    #[cfg(test)]
    pub linear_replay: bool,
    #[cfg(test)]
    pub linear_scroll: bool,
    #[cfg(test)]
    pub planning_time: std::time::Duration,
}

pub(super) struct Pending(Frame, DamageStats, Ring);

impl Engine {
    pub fn new(handle: &DeviceHandle, width: u32, height: u32) -> Self {
        let size = RenderSize {
            width: width as u16,
            height: height as u16,
        };
        let (renderer, resources) = Renderer::new(
            &handle.device,
            &vello_gpu::RenderTargetConfig {
                format: FORMAT,
                width: size.width,
                height: size.height,
            },
        );
        let depth = Renderer::create_depth_texture_view(&handle.device, &size);
        let scene = vello_gpu::Scene::new(size.width, size.height);
        let adapter = handle.adapter.get_info();
        Self {
            renderer,
            resources,
            depth,
            size,
            scene,
            images: Default::default(),
            textures: Default::default(),
            history: None,
            recording: Default::default(),
            retained: None,
            spare: None,
            ring: Ring::default(),
            isolate_ring_draws: adapter.vendor == 0x8086
                && matches!(adapter.backend, wgpu::Backend::Vulkan | wgpu::Backend::Dx12),
            ring_pieces: Vec::new(),
            encode_pieces: Vec::new(),
            clip_stack: Vec::new(),
            scroll_scratch: Default::default(),
            patches: Default::default(),
            blitter: None,
            stats: Default::default(),
            shadow: false,
            #[cfg(test)]
            linear_replay: false,
            #[cfg(test)]
            linear_scroll: false,
            #[cfg(test)]
            planning_time: std::time::Duration::ZERO,
        }
    }
    pub fn resize(&mut self, handle: &DeviceHandle, width: u32, height: u32) {
        self.invalidate();
        self.retained = None;
        self.spare = None;
        self.size = RenderSize {
            width: width as u16,
            height: height as u16,
        };
        self.depth = Renderer::create_depth_texture_view(&handle.device, &self.size);
        self.scene
            .reset_and_resize(self.size.width, self.size.height);
    }
    pub fn invalidate(&mut self) {
        self.history = None;
        self.ring = Ring::default();
        self.ring_pieces = Vec::new();
        self.encode_pieces = Vec::new();
        self.clip_stack = Vec::new();
        self.scroll_scratch = ScrollScratch::default();
        self.recording = Default::default();
    }
    pub fn take_recording(&mut self) -> record::Recording {
        std::mem::take(&mut self.recording)
    }

    fn recycle(&mut self, scene: Scene, groups: Vec<record::Group>) {
        // Only bounded, reusable history reaches here. Never retain a direct
        // frame's dynamic resources, or keep a large mostly empty allocation.
        if scene.commands.capacity() <= super::damage::MAX_COMMANDS
            && scene.commands.capacity() <= scene.commands.len().saturating_mul(4).max(64)
        {
            self.recording = record::Recording {
                scene,
                groups,
                ..Default::default()
            };
        }
    }

    #[cfg_attr(feature = "shell-cpu", allow(dead_code))]
    pub fn reuse_static(&mut self) -> bool {
        if self.shadow || self.retained.is_none() || self.history.is_none() {
            return false;
        }
        self.stats.skipped_frames += 1;
        self.stats.unrecorded_frames += 1;
        true
    }

    pub fn unchanged(&self, input: &record::Recording) -> bool {
        !self.shadow
            && self.retained.is_some()
            && self
                .history
                .as_ref()
                .is_some_and(|old| old.identical(&input.scene, &input.groups))
    }

    pub fn skip(&mut self, input: record::Recording) {
        // Keep the submitted frame as the reference, including its spatial index.
        self.recycle(input.scene, input.groups);
        self.stats.skipped_frames += 1;
    }

    pub fn failed(&mut self) {
        self.invalidate();
        self.stats.failed_frames += 1;
    }
    pub fn finish(&mut self, Pending(frame, stats, ring): Pending, success: bool) {
        if success {
            self.history = frame.reusable.then_some(frame);
            self.ring = if self.history.is_some() {
                ring
            } else {
                Ring::default()
            };
            self.stats = stats;
        } else {
            self.failed();
        }
    }
    fn new_target(&self, d: &DeviceHandle) -> wgpu::TextureView {
        d.device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Glory retained color"),
                size: wgpu::Extent3d {
                    width: self.size.width.into(),
                    height: self.size.height.into(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
            .create_view(&Default::default())
    }

    /// Previous two-submission path, kept for interleaved reference tests.
    #[cfg(test)]
    pub fn draw(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::TextureView,
        input: Scene,
    ) -> Pending {
        self.draw_inner(handle, target.texture(), Some(target), input.into(), false)
    }

    #[cfg(test)]
    pub fn present(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::TextureView,
        input: impl Into<record::Recording>,
    ) -> Pending {
        self.draw_inner(handle, target.texture(), Some(target), input.into(), true)
    }

    pub fn present_texture(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::Texture,
        recording: record::Recording,
    ) -> Pending {
        self.draw_inner(handle, target, None, recording, true)
    }

    fn draw_inner(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::Texture,
        supplied_view: Option<&wgpu::TextureView>,
        recording: record::Recording,
        present: bool,
    ) -> Pending {
        let record::Recording {
            scene: input,
            mut groups,
            hits,
            skipped,
        } = recording;
        let surface = Rect::new(0., 0., self.size.width.into(), self.size.height.into());
        #[cfg(test)]
        let start = std::time::Instant::now();
        let mut previous = self.history.take();
        let reused = if present && !self.shadow {
            previous
                .as_ref()
                .and_then(|old| old.recolor(&input, &groups, surface))
        } else {
            None
        };
        let try_groups = present && !self.shadow && reused.is_none();
        #[cfg(test)]
        let try_groups = try_groups && !self.linear_scroll;
        let grouped = if try_groups {
            previous.as_mut().and_then(|old| {
                Scroll::grouped_with(old, &input, &mut groups, surface, &mut self.scroll_scratch)
            })
        } else {
            None
        };
        let reused = reused.or_else(|| {
            grouped.map(|(s, _)| (Damage::Regions(self.scroll_scratch.grouped_regions(s)), 0))
        });
        let mut repaired = None;
        let (mut frame, mut damage, skipped_comparisons) = if let Some((damage, count)) = reused {
            let mut frame = previous.take().expect("validated history");
            self.recycle(
                std::mem::replace(&mut frame.scene, input),
                std::mem::take(&mut frame.groups),
            );
            frame.groups = groups;
            (frame, damage, count)
        } else {
            let mut measured = None;
            let mut frame = if try_groups {
                Frame::new_reusing(input, groups, previous.as_ref(), surface)
            } else {
                let mut frame = Frame::new(input, surface);
                frame.groups = groups;
                frame
            };
            if try_groups
                && let Some(old) = previous.as_mut()
                && let Some((scroll, matched, regions)) = Scroll::repair_with(
                    old,
                    &mut frame,
                    surface,
                    &mut self.scroll_scratch,
                    |old, new| {
                        let diff = new.damage_with_stats(Some(old), surface);
                        let pixels = diff.0.pixels(surface);
                        measured = Some(diff);
                        pixels
                    },
                )
            {
                repaired = Some((scroll, matched));
                (frame, Damage::Regions(regions), 0)
            } else {
                let (damage, count) =
                    measured.unwrap_or_else(|| frame.damage_with_stats(previous.as_ref(), surface));
                (frame, damage, count)
            }
        };
        let scroll_groups = grouped.or(repaired).map_or(0, |(_, n)| n);
        let scroll = if let Some((s, _)) = grouped.or(repaired) {
            Some(s)
        } else if present
            && !self.shadow
            && let damage_pixels = damage.pixels(surface)
            && Scroll::worth_copying(damage_pixels as f64, surface)
        {
            previous.as_ref().and_then(|old| {
                let (scroll, regions) = Scroll::detect_or_repair_with(
                    old,
                    &mut frame,
                    surface,
                    damage_pixels,
                    &mut self.scroll_scratch,
                )?;
                damage = Damage::Regions(regions);
                Some(scroll)
            })
        } else {
            None
        };
        if let Some(old) = previous.filter(|_| frame.reusable) {
            self.recycle(old.scene, old.groups);
        }
        #[cfg(test)]
        {
            self.planning_time = start.elapsed();
        }
        let direct = present && !frame.reusable;
        let can_copy_dst =
            present && !direct && target.usage().contains(wgpu::TextureUsages::COPY_DST);
        let mut stats = DamageStats {
            skipped_comparisons,
            group_hits: hits,
            skipped_recordings: skipped,
            commands: frame.scene.commands.len(),
            replayed: 0,
            patch_bytes: 0,
            patch_upload_bytes: 0,
            damage_pixels: damage.pixels(surface),
            regions: match &damage {
                Damage::Full => 1,
                Damage::Regions(r) => r.len(),
            },
            blit_pixels: if direct { 0 } else { surface.area() as u64 },
            scroll_groups,
            scroll_frames: self.stats.scroll_frames + u64::from(scroll.is_some()),
            history_copy_pixels: 0,
            direct_frames: self.stats.direct_frames + u64::from(direct),
            ..self.stats
        };
        let regions = match &damage {
            Damage::Regions(r) if !self.shadow => {
                if r.is_empty() {
                    stats.reused_frames += 1;
                } else {
                    stats.partial_frames += 1;
                }
                Some(r.as_slice())
            }
            _ => {
                stats.full_frames += 1;
                None
            }
        };
        let mut ring = if present && !direct && regions.is_some() {
            self.ring
        } else {
            Ring::default()
        };
        if !present && regions.is_some_and(|r| r.is_empty()) {
            return Pending(frame, stats, ring);
        }
        let mut encoder = handle.device.create_command_encoder(&Default::default());
        let mut retained = if present && !direct {
            Some(
                self.retained
                    .take()
                    .unwrap_or_else(|| self.new_target(handle)),
            )
        } else {
            None
        };
        if let Some(repairs) = regions
            && let Some(current) = retained.as_mut()
        {
            let need_unwrap = !ring.is_flat()
                && (!can_copy_dst
                    || (scroll.is_none_or(|s| s.delta.x == 0.)
                        && ring.needs_flat_replay(&frame, repairs))
                    || scroll.is_some_and(|s| {
                        !can_ring_scroll(s, surface) || !ring.can_advance(s.port)
                    }));
            if need_unwrap {
                let next = self.spare.take().unwrap_or_else(|| self.new_target(handle));
                ring.copy_unwrapped(
                    &mut encoder,
                    current.texture(),
                    next.texture(),
                    surface,
                    &mut self.ring_pieces,
                );
                self.spare = Some(std::mem::replace(current, next));
                ring = Ring::default();
                stats.history_copy_pixels += surface.area() as u64;
            }
            if let Some(s) = scroll {
                if can_copy_dst && can_ring_scroll(s, surface) {
                    debug_assert!(ring.can_advance(s.port));
                    ring.advance(s);
                } else {
                    let next = self.spare.take().unwrap_or_else(|| self.new_target(handle));
                    s.copy(&mut encoder, current.texture(), next.texture());
                    self.spare = Some(std::mem::replace(current, next));
                    stats.history_copy_pixels += (surface.area() - s.exposed.area()) as u64;
                }
            }
        }
        let view = std::cell::OnceCell::new();
        let target_view = || {
            supplied_view
                .unwrap_or_else(|| view.get_or_init(|| target.create_view(&Default::default())))
        };
        let color = match &retained {
            Some(view) => view,
            None => target_view(),
        };
        #[cfg(test)]
        if self.linear_replay {
            frame.disable_clip_skips();
        }
        if let Some(r) = regions
            && !r.is_empty()
            && retained.is_some()
            && let Some((count, bytes, uploaded)) = self.patches.encode(
                handle,
                &mut encoder,
                color.texture(),
                &frame,
                r,
                &ring,
                &mut self.ring_pieces,
            )
        {
            stats.replayed = count;
            stats.patch_bytes = bytes;
            stats.patch_upload_bytes = uploaded;
        } else if regions.is_none_or(|r| !r.is_empty()) {
            let partial = regions.is_some();
            // On Intel Vulkan and DX12, in-place Hybrid repairs sometimes changed
            // pixels just outside a wrapped strip. Stage the draw in logical
            // coordinates and commit only the damaged texels to history.
            let staging = (self.isolate_ring_draws && !ring.is_flat())
                .then(|| self.spare.take().unwrap_or_else(|| self.new_target(handle)));
            let draw_target = staging.as_ref().unwrap_or(color);
            let draw_ring = if staging.is_some() {
                Ring::default()
            } else {
                ring
            };
            if frame.reusable && !self.shadow {
                self.encode_reusable(
                    handle,
                    draw_target,
                    &mut encoder,
                    &frame,
                    regions,
                    &draw_ring,
                    surface,
                    &mut stats.replayed,
                );
            } else {
                self.encode_pieces.clear();
                for &region in regions.unwrap_or(std::slice::from_ref(&surface)) {
                    draw_ring.map_rect(region, &mut self.encode_pieces);
                }
                let pieces = std::mem::take(&mut self.encode_pieces);
                self.encode(handle, draw_target, &mut encoder, partial, |painter| {
                    for &(region, shift) in &pieces {
                        let physical = region + shift;
                        if partial {
                            painter.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &physical);
                        }
                        // Match Hybrid's opaque window base, including after a deletion.
                        painter.fill(
                            Fill::NonZero,
                            Affine::IDENTITY,
                            Color::WHITE,
                            None,
                            &physical,
                        );
                        let replay = |command: &_| {
                            record::replay_shifted(painter, command, shift);
                            stats.replayed += 1;
                        };
                        if partial {
                            frame.visit_region(region, replay);
                        } else {
                            frame.scene.commands.iter().for_each(replay);
                        }
                        if partial {
                            painter.pop_layer();
                        }
                    }
                });
                self.encode_pieces = pieces;
            }
            if let Some(staging) = staging {
                self.ring_pieces.clear();
                for &r in regions.expect("wrapped frames have damage regions") {
                    ring.map_rect(r, &mut self.ring_pieces);
                }
                for &(r, shift) in &self.ring_pieces {
                    copy_rect(&mut encoder, staging.texture(), color.texture(), r, shift);
                }
                self.spare = Some(staging);
            }
        }
        if let Some(view) = retained {
            let dest = target;
            if dest.usage().contains(wgpu::TextureUsages::COPY_DST) {
                ring.copy_unwrapped(
                    &mut encoder,
                    view.texture(),
                    dest,
                    surface,
                    &mut self.ring_pieces,
                );
                stats.texture_copies += 1;
            } else {
                debug_assert!(ring.is_flat());
                let blitter = self
                    .blitter
                    .get_or_insert_with(|| wgpu::util::TextureBlitter::new(&handle.device, FORMAT));
                blitter.copy(&handle.device, &mut encoder, &view, target_view());
            }
            self.retained = Some(view);
        }
        if scroll.is_some()
            && let Damage::Regions(output) = damage
        {
            self.scroll_scratch.recycle_output(output);
        }
        handle.queue.submit([encoder.finish()]);
        Pending(frame, stats, ring)
    }

    #[cfg(test)]
    pub(super) fn render(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::TextureView,
        partial: bool,
        paint: impl FnOnce(&mut VelloHybridScenePainter<'_>),
    ) {
        let mut encoder = handle.device.create_command_encoder(&Default::default());
        self.encode(handle, target, &mut encoder, partial, paint);
        handle.queue.submit([encoder.finish()]);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "borrows split Engine fields alongside the command encoder"
    )]
    fn encode_reusable(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::TextureView,
        encoder: &mut wgpu::CommandEncoder,
        frame: &Frame,
        regions: Option<&[Rect]>,
        ring: &Ring,
        surface: Rect,
        replayed: &mut usize,
    ) {
        fn project_exact_rect(local: Rect, tx: Affine) -> Option<Rect> {
            if tx != Affine::translate(tx.translation()) {
                return None;
            }
            let r = local + tx.translation();
            (r == r.expand()).then_some(r)
        }

        fn f32_rect_disjoint(local: Rect, tx: Affine, clip: Rect) -> bool {
            let t = tx.translation();
            if tx != Affine::translate(t) || !t.is_finite() {
                return false;
            }
            let r = Rect::new(
                f64::from((local.x0 + t.x) as f32),
                f64::from((local.y0 + t.y) as f32),
                f64::from((local.x1 + t.x) as f32),
                f64::from((local.y1 + t.y) as f32),
            );
            r.expand().intersect(clip.expand()).is_zero_area()
        }

        struct ShapeCache {
            elems: [kurbo::PathEl; 20],
            len: usize,
            shape: Option<LocalShape>,
        }

        impl Default for ShapeCache {
            fn default() -> Self {
                Self {
                    elems: [kurbo::PathEl::ClosePath; 20],
                    len: 0,
                    shape: None,
                }
            }
        }

        fn classify_local(path: &kurbo::BezPath, cache: &mut ShapeCache) -> LocalShape {
            let elems = path.elements();
            if let Some(shape) = cache.shape
                && elems.len() == cache.len
                && cache.elems[..cache.len] == *elems
            {
                return shape;
            }
            let shape = if let Some(r) = super::scroll::local_rectangle(path) {
                LocalShape::Rect(r)
            } else if let Some(b) = super::scroll::rounded_box(path) {
                LocalShape::Rounded(b)
            } else {
                LocalShape::Other
            };
            if elems.len() <= cache.elems.len() {
                cache.len = elems.len();
                cache.elems[..cache.len].copy_from_slice(elems);
                cache.shape = Some(shape);
            } else {
                cache.shape = None;
            }
            shape
        }

        fn active_rect(stack: &[ClipEntry], base: Rect) -> Rect {
            match stack.last() {
                Some(ClipEntry::Rect { rect, .. }) => *rect,
                Some(ClipEntry::Path { parent_rect }) => *parent_rect,
                None => base,
            }
        }

        fn flush_white(
            scene: &mut vello_gpu::Scene,
            pending_white: &mut bool,
            base: Rect,
            shift: Vec2,
        ) {
            if *pending_white {
                scene.reset_transform();
                scene.set_paint(PaintType::Solid(Color::WHITE));
                scene.reset_paint_transform();
                scene.fill_rect(&(base + shift));
                *pending_white = false;
            }
        }

        fn materialize_top_clip(
            scene: &mut vello_gpu::Scene,
            stack: &mut [ClipEntry],
            shift: Vec2,
        ) {
            if let Some(ClipEntry::Rect { rect, pushed }) = stack.last_mut()
                && !*pushed
            {
                scene.reset_transform();
                scene.push_clip_rect(&(*rect + shift));
                *pushed = true;
            }
        }

        fn is_opaque(c: Color) -> bool {
            c.components[3] == 1. && c.components.iter().all(|v| (0.0..=1.0).contains(v))
        }

        fn emit_solid_rect(
            scene: &mut vello_gpu::Scene,
            pending_white: &mut bool,
            base_rect: Rect,
            shift: Vec2,
            c: Color,
            hit: Rect,
        ) {
            if hit.is_zero_area() {
                return;
            }
            if *pending_white && hit == base_rect && is_opaque(c) {
                *pending_white = false;
            } else {
                flush_white(scene, pending_white, base_rect, shift);
            }
            scene.reset_transform();
            scene.set_paint(PaintType::Solid(c));
            scene.reset_paint_transform();
            scene.fill_rect(&(hit + shift));
        }

        let partial = regions.is_some();
        self.encode_pieces.clear();
        for &region in regions.unwrap_or(std::slice::from_ref(&surface)) {
            ring.map_rect(region, &mut self.encode_pieces);
        }
        let Self {
            renderer,
            resources,
            scene,
            images,
            textures,
            encode_pieces,
            clip_stack,
            ..
        } = self;
        let mut last_shape = ShapeCache::default();

        for &(region, shift) in encode_pieces.iter() {
            let base_rect = if partial { region } else { surface };
            clip_stack.clear();
            if partial {
                clip_stack.push(ClipEntry::Rect {
                    rect: region,
                    pushed: false,
                });
            }
            let mut pending_white = true;

            let mut replay = |command: &Cmd| {
                let clip = active_rect(clip_stack, base_rect);
                match command {
                    Cmd::Fill(f) => {
                        if !clip.is_zero_area() {
                            match classify_local(&f.shape, &mut last_shape) {
                                LocalShape::Rect(local) => {
                                    if let Paint::Solid(c) = f.brush
                                        && let Some(r) = project_exact_rect(local, f.transform)
                                    {
                                        emit_solid_rect(
                                            scene,
                                            &mut pending_white,
                                            base_rect,
                                            shift,
                                            c,
                                            clip.intersect(r),
                                        );
                                    } else if !f32_rect_disjoint(local, f.transform, clip) {
                                        flush_white(scene, &mut pending_white, base_rect, shift);
                                        materialize_top_clip(scene, clip_stack, shift);
                                        let paint = match &f.brush {
                                            Paint::Solid(c) => PaintType::Solid(*c),
                                            Paint::Gradient(g) => PaintType::Gradient(g.clone()),
                                            _ => unreachable!("validated reusable fill"),
                                        };
                                        scene.set_transform(f.transform.then_translate(shift));
                                        scene.set_fill_rule(f.fill);
                                        scene.set_paint(paint);
                                        scene.set_paint_transform(
                                            f.brush_transform.unwrap_or(Affine::IDENTITY),
                                        );
                                        scene.fill_path(&f.shape);
                                    }
                                }
                                LocalShape::Rounded(rounded) => {
                                    match rounded.classify(f.transform, clip) {
                                        Some(RoundedClip::Empty) => {}
                                        Some(RoundedClip::FullRect(hit))
                                            if matches!(f.brush, Paint::Solid(_)) =>
                                        {
                                            let Paint::Solid(c) = f.brush else {
                                                unreachable!();
                                            };
                                            emit_solid_rect(
                                                scene,
                                                &mut pending_white,
                                                base_rect,
                                                shift,
                                                c,
                                                hit,
                                            );
                                        }
                                        _ => {
                                            flush_white(
                                                scene,
                                                &mut pending_white,
                                                base_rect,
                                                shift,
                                            );
                                            materialize_top_clip(scene, clip_stack, shift);
                                            let paint = match &f.brush {
                                                Paint::Solid(c) => PaintType::Solid(*c),
                                                Paint::Gradient(g) => {
                                                    PaintType::Gradient(g.clone())
                                                }
                                                _ => unreachable!("validated reusable fill"),
                                            };
                                            scene.set_transform(f.transform.then_translate(shift));
                                            scene.set_fill_rule(f.fill);
                                            scene.set_paint(paint);
                                            scene.set_paint_transform(
                                                f.brush_transform.unwrap_or(Affine::IDENTITY),
                                            );
                                            scene.fill_path(&f.shape);
                                        }
                                    }
                                }
                                LocalShape::Other => {
                                    flush_white(scene, &mut pending_white, base_rect, shift);
                                    materialize_top_clip(scene, clip_stack, shift);
                                    let paint = match &f.brush {
                                        Paint::Solid(c) => PaintType::Solid(*c),
                                        Paint::Gradient(g) => PaintType::Gradient(g.clone()),
                                        _ => unreachable!("validated reusable fill"),
                                    };
                                    scene.set_transform(f.transform.then_translate(shift));
                                    scene.set_fill_rule(f.fill);
                                    scene.set_paint(paint);
                                    scene.set_paint_transform(
                                        f.brush_transform.unwrap_or(Affine::IDENTITY),
                                    );
                                    scene.fill_path(&f.shape);
                                }
                            }
                        }
                    }
                    Cmd::PushClipLayer(l) => {
                        if clip.is_zero_area() {
                            clip_stack.push(ClipEntry::Rect {
                                rect: Rect::ZERO,
                                pushed: false,
                            });
                        } else {
                            match classify_local(&l.clip, &mut last_shape) {
                                LocalShape::Rect(local) => {
                                    if let Some(r) = project_exact_rect(local, l.transform) {
                                        clip_stack.push(ClipEntry::Rect {
                                            rect: clip.intersect(r),
                                            pushed: false,
                                        });
                                    } else if f32_rect_disjoint(local, l.transform, clip) {
                                        clip_stack.push(ClipEntry::Rect {
                                            rect: Rect::ZERO,
                                            pushed: false,
                                        });
                                    } else {
                                        flush_white(scene, &mut pending_white, base_rect, shift);
                                        materialize_top_clip(scene, clip_stack, shift);
                                        scene.set_transform(l.transform.then_translate(shift));
                                        scene.set_fill_rule(l.fill);
                                        scene.push_clip_path(&l.clip);
                                        clip_stack.push(ClipEntry::Path { parent_rect: clip });
                                    }
                                }
                                LocalShape::Rounded(rounded) => {
                                    match rounded.classify(l.transform, clip) {
                                        Some(RoundedClip::Empty) => {
                                            clip_stack.push(ClipEntry::Rect {
                                                rect: Rect::ZERO,
                                                pushed: false,
                                            });
                                        }
                                        Some(RoundedClip::FullRect(hit)) => {
                                            clip_stack.push(ClipEntry::Rect {
                                                rect: hit,
                                                pushed: false,
                                            });
                                        }
                                        _ => {
                                            flush_white(
                                                scene,
                                                &mut pending_white,
                                                base_rect,
                                                shift,
                                            );
                                            materialize_top_clip(scene, clip_stack, shift);
                                            scene.set_transform(l.transform.then_translate(shift));
                                            scene.set_fill_rule(l.fill);
                                            scene.push_clip_path(&l.clip);
                                            clip_stack.push(ClipEntry::Path { parent_rect: clip });
                                        }
                                    }
                                }
                                LocalShape::Other => {
                                    flush_white(scene, &mut pending_white, base_rect, shift);
                                    materialize_top_clip(scene, clip_stack, shift);
                                    scene.set_transform(l.transform.then_translate(shift));
                                    scene.set_fill_rule(l.fill);
                                    scene.push_clip_path(&l.clip);
                                    clip_stack.push(ClipEntry::Path { parent_rect: clip });
                                }
                            }
                        }
                    }
                    Cmd::PopLayer => match clip_stack.pop() {
                        Some(ClipEntry::Rect { pushed: true, .. } | ClipEntry::Path { .. }) => {
                            scene.pop_clip();
                        }
                        Some(ClipEntry::Rect { pushed: false, .. }) => {}
                        None => scene.pop_clip(),
                    },
                    Cmd::Stroke(t) => {
                        if !clip.is_zero_area() {
                            let Paint::Solid(c) = t.brush else {
                                unreachable!("validated reusable stroke");
                            };
                            flush_white(scene, &mut pending_white, base_rect, shift);
                            materialize_top_clip(scene, clip_stack, shift);
                            scene.set_transform(t.transform.then_translate(shift));
                            scene.set_stroke(t.style.clone());
                            scene.set_paint(PaintType::Solid(c));
                            scene
                                .set_paint_transform(t.brush_transform.unwrap_or(Affine::IDENTITY));
                            scene.stroke_path(&t.shape);
                        }
                    }
                    Cmd::GlyphRun(_) => {
                        if !clip.is_zero_area() {
                            flush_white(scene, &mut pending_white, base_rect, shift);
                            materialize_top_clip(scene, clip_stack, shift);
                            let manager = ImageManager::new(
                                renderer,
                                resources,
                                &handle.device,
                                &handle.queue,
                                encoder,
                                images,
                            );
                            let mut painter =
                                VelloHybridScenePainter::new(scene, manager, textures, handle);
                            record::replay_shifted(&mut painter, command, shift);
                        }
                    }
                    _ => unreachable!("validated reusable command"),
                }
                *replayed += 1;
            };
            if partial {
                frame.visit_region(region, &mut replay);
            } else {
                frame.scene.commands.iter().for_each(&mut replay);
            }
            drop(replay);
            flush_white(scene, &mut pending_white, base_rect, shift);
            while let Some(entry) = clip_stack.pop() {
                if matches!(
                    entry,
                    ClipEntry::Rect { pushed: true, .. } | ClipEntry::Path { .. }
                ) {
                    scene.pop_clip();
                }
            }
        }
        self.flush_scene(handle, target, encoder, partial);
    }

    fn encode(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::TextureView,
        encoder: &mut wgpu::CommandEncoder,
        partial: bool,
        paint: impl FnOnce(&mut VelloHybridScenePainter<'_>),
    ) {
        let manager = ImageManager::new(
            &mut self.renderer,
            &mut self.resources,
            &handle.device,
            &handle.queue,
            encoder,
            &mut self.images,
        );
        let mut painter =
            VelloHybridScenePainter::new(&mut self.scene, manager, &mut self.textures, handle);
        paint(&mut painter);
        drop(painter);
        self.flush_scene(handle, target, encoder, partial);
    }

    fn flush_scene(
        &mut self,
        handle: &DeviceHandle,
        target: &wgpu::TextureView,
        encoder: &mut wgpu::CommandEncoder,
        partial: bool,
    ) {
        let mut bindings = vello_gpu::TextureBindings::new();
        for (id, view) in &self.textures {
            bindings.insert(vello_common::TextureId(id.into_ffi()), view.clone());
        }
        let init = if partial {
            TargetInit::SrcOver
        } else {
            TargetInit::Clear(Default::default())
        };
        self.renderer
            .render(
                &self.scene,
                &mut self.resources,
                &handle.device,
                &handle.queue,
                encoder,
                &self.size,
                target,
                (!partial).then_some(&self.depth),
                &bindings,
                init,
            )
            .expect("render retained Hybrid scene");
        // Keep transient image streams from growing the atlas indefinitely.
        if self.images.len() > 256 {
            for (_, id) in self.images.drain() {
                self.renderer
                    .destroy_image(&mut self.resources, encoder, id);
            }
        }
        self.scene.reset();
    }
}
