use anyrender::recording::RenderCommand as Cmd;
use anyrender::{Paint, PaintScene, Scene};
use anyrender_vello_hybrid::{ImageManager, VelloHybridScenePainter};
use kurbo::{Affine, Rect};
use peniko::{Color, Fill};
use rustc_hash::FxHashMap;
use vello_common::paint::PaintType;
use vello_gpu::{RenderSize, Renderer, Resources, TargetInit};
use wgpu_context::DeviceHandle;

use super::damage::{Damage, Frame};
use super::scroll::{Scroll, ScrollScratch};
use super::{DamageStats, FORMAT, record, wgpu};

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

pub(super) struct Pending(Frame, DamageStats);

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
    pub fn finish(&mut self, Pending(frame, stats): Pending, success: bool) {
        if success {
            self.history = frame.reusable.then_some(frame);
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
            grouped.map(|(s, _)| (Damage::Regions(self.scroll_scratch.exposed(s.exposed)), 0))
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
            history_copy_pixels: scroll.map_or(0, |s| (surface.area() - s.exposed.area()) as u64),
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
        if !present && regions.is_some_and(|r| r.is_empty()) {
            return Pending(frame, stats);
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
        if let Some(s) = scroll {
            let current = retained.as_mut().expect("scroll requires history");
            let next = self.spare.take().unwrap_or_else(|| self.new_target(handle));
            s.copy(&mut encoder, current.texture(), next.texture());
            self.spare = Some(std::mem::replace(current, next));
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
            && let Some((count, bytes, uploaded)) =
                self.patches
                    .encode(handle, &mut encoder, color.texture(), &frame, r)
        {
            stats.replayed = count;
            stats.patch_bytes = bytes;
            stats.patch_upload_bytes = uploaded;
        } else if regions.is_none_or(|r| !r.is_empty()) {
            let partial = regions.is_some();
            if frame.reusable && !self.shadow {
                self.encode_reusable(
                    handle,
                    color,
                    &mut encoder,
                    &frame,
                    regions,
                    surface,
                    &mut stats.replayed,
                );
            } else {
                self.encode(handle, color, &mut encoder, partial, |painter| {
                    for region in regions.unwrap_or(std::slice::from_ref(&surface)) {
                        if partial {
                            painter.push_clip_layer(Fill::NonZero, Affine::IDENTITY, region);
                        }
                        // Match Hybrid's opaque window base, including after a deletion.
                        painter.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, region);
                        let replay = |command: &_| {
                            record::replay(painter, command);
                            stats.replayed += 1;
                        };
                        if partial {
                            frame.visit_region(*region, replay);
                        } else {
                            frame.scene.commands.iter().for_each(replay);
                        }
                        if partial {
                            painter.pop_layer();
                        }
                    }
                });
            }
        }
        if let Some(view) = retained {
            let dest = target;
            if dest.usage().contains(wgpu::TextureUsages::COPY_DST) {
                encoder.copy_texture_to_texture(
                    view.texture().as_image_copy(),
                    dest.as_image_copy(),
                    dest.size(),
                );
                stats.texture_copies += 1;
            } else {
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
        Pending(frame, stats)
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
        surface: Rect,
        replayed: &mut usize,
    ) {
        let partial = regions.is_some();
        for region in regions.unwrap_or(std::slice::from_ref(&surface)) {
            if partial {
                self.scene.reset_transform();
                self.scene.push_clip_rect(region);
            }
            // Match Hybrid's opaque window base without flattening a BezPath.
            self.scene.reset_transform();
            self.scene.set_paint(PaintType::Solid(Color::WHITE));
            self.scene.reset_paint_transform();
            self.scene.fill_rect(region);
            let mut replay = |command: &Cmd| {
                match command {
                    Cmd::Fill(f) => {
                        if let Paint::Solid(c) = f.brush
                            && let Some(r) = super::scroll::rectangle(&f.shape, f.transform)
                        {
                            self.scene.reset_transform();
                            self.scene.set_paint(PaintType::Solid(c));
                            self.scene.reset_paint_transform();
                            self.scene.fill_rect(&r);
                        } else {
                            let paint = match &f.brush {
                                Paint::Solid(c) => PaintType::Solid(*c),
                                Paint::Gradient(g) => PaintType::Gradient(g.clone()),
                                _ => unreachable!("validated reusable fill"),
                            };
                            self.scene.set_transform(f.transform);
                            self.scene.set_fill_rule(f.fill);
                            self.scene.set_paint(paint);
                            self.scene
                                .set_paint_transform(f.brush_transform.unwrap_or(Affine::IDENTITY));
                            self.scene.fill_path(&f.shape);
                        }
                    }
                    Cmd::PushClipLayer(l) => {
                        if let Some(r) = super::scroll::rectangle(&l.clip, l.transform) {
                            self.scene.reset_transform();
                            self.scene.push_clip_rect(&r);
                        } else {
                            self.scene.set_transform(l.transform);
                            self.scene.set_fill_rule(l.fill);
                            self.scene.push_clip_path(&l.clip);
                        }
                    }
                    Cmd::PopLayer => self.scene.pop_clip(),
                    Cmd::Stroke(t) => {
                        let Paint::Solid(c) = t.brush else {
                            unreachable!("validated reusable stroke");
                        };
                        self.scene.set_transform(t.transform);
                        self.scene.set_stroke(t.style.clone());
                        self.scene.set_paint(PaintType::Solid(c));
                        self.scene
                            .set_paint_transform(t.brush_transform.unwrap_or(Affine::IDENTITY));
                        self.scene.stroke_path(&t.shape);
                    }
                    Cmd::GlyphRun(_) => {
                        let manager = ImageManager::new(
                            &mut self.renderer,
                            &mut self.resources,
                            &handle.device,
                            &handle.queue,
                            encoder,
                            &mut self.images,
                        );
                        let mut painter = VelloHybridScenePainter::new(
                            &mut self.scene,
                            manager,
                            &mut self.textures,
                            handle,
                        );
                        record::replay(&mut painter, command);
                    }
                    _ => unreachable!("validated reusable command"),
                }
                *replayed += 1;
            };
            if partial {
                frame.visit_region(*region, &mut replay);
            } else {
                frame.scene.commands.iter().for_each(&mut replay);
            }
            if partial {
                self.scene.pop_clip();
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
