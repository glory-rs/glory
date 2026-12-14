//! Record AnyRender commands while keeping custom widgets on the window's
//! real device and resource table. The built-in Scene alone has no context.
use std::any::Any;
use std::sync::{Arc, Weak};

use anyrender::recording::{ClipCommand, FillCommand, GlyphRunCommand, RenderCommand as Cmd};
use anyrender::{
    Filter, Glyph, NormalizedCoord, Paint, PaintRef, PaintScene, RegisterResourceError,
    RegisterResourceErrorKind, RenderContext, ResourceId, Scene,
};
use kurbo::{Affine, BezPath, Rect, Shape, Stroke, Vec2};
use peniko::{BlendMode, Color, Fill, FontData, StyleRef};
use rustc_hash::FxHashMap;
use wgpu_context::DeviceHandle;

use super::wgpu::{Texture, TextureView};

// Matches Apace's MAX_GROUPS. Additional lists still replay normally.
#[cfg_attr(feature = "shell-cpu", allow(dead_code))]
const MAX_GROUPS: usize = 64;

pub(super) type Textures = FxHashMap<ResourceId, TextureView>;

pub(super) fn register(
    table: &mut Textures,
    resource: Box<dyn Any>,
) -> Result<ResourceId, RegisterResourceError> {
    let view = match resource.downcast::<Texture>() {
        Ok(texture) => texture.create_view(&Default::default()),
        Err(other) => *other
            .downcast::<TextureView>()
            .map_err(|_| RegisterResourceErrorKind::UnsupportedResourceKind)?,
    };
    let id = ResourceId::new();
    table.insert(id, view);
    Ok(id)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LocalBound {
    Fill(Rect),
    Clip(Rect),
    Pop,
    Unbounded,
}

// Weak identity cannot alias a later allocation while the marker exists.
// Keep the source immutable and let Apace retire it independently.
pub(super) struct Group {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) source: Weak<Scene>,
    pub(super) delta: Vec2,
    // Lazily derived from the immutable list on its first vertical scroll.
    pub(super) scroll_bounds: Vec<LocalBound>,
}

impl Group {
    #[cfg_attr(feature = "shell-cpu", allow(dead_code))]
    pub(super) fn new(start: usize, source: &Arc<Scene>, delta: Vec2) -> Self {
        Self {
            start,
            end: start + source.commands.len(),
            source: Arc::downgrade(source),
            scroll_bounds: Vec::new(),
            delta,
        }
    }

    // Merge the two ordered, non-overlapping marker lists. Identity implies
    // identical contents, but never implies the same placement on screen.
    pub(super) fn unchanged<'a>(
        mut old: &'a [Self],
        new: &'a [Self],
    ) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
        new.iter().filter_map(move |current| {
            while old.first().is_some_and(|prior| prior.start < current.start) {
                old = &old[1..];
            }
            let prior = old.first()?;
            (prior.start == current.start
                && prior.end == current.end
                && prior.delta == current.delta
                && prior.source.ptr_eq(&current.source))
            .then_some(current.start..current.end)
        })
    }
}

#[derive(Default)]
pub(super) struct Recording {
    pub scene: Scene,
    pub groups: Vec<Group>,
    pub hits: usize,
    pub skipped: usize,
}

impl From<Scene> for Recording {
    fn from(scene: Scene) -> Self {
        Self {
            scene,
            ..Self::default()
        }
    }
}

/// The scene painter used by the optional retained window.
pub struct Recorder<'a> {
    scene: Scene,
    cursor: usize,
    previous: Vec<Group>,
    groups: Vec<Group>,
    hits: usize,
    skipped: usize,
    pub(super) textures: &'a mut Textures,
    pub(super) device: &'a DeviceHandle,
}

// The working scene is two submissions old. Position is only a storage
// hint: every draw supplies all its current attributes, and damage is still
// computed against the independent last successful frame.
impl<'a> Recorder<'a> {
    pub(super) fn new(
        input: impl Into<Recording>,
        textures: &'a mut Textures,
        device: &'a DeviceHandle,
    ) -> Self {
        let input = input.into();
        Self {
            scene: input.scene,
            cursor: 0,
            previous: input.groups,
            groups: Vec::new(),
            hits: 0,
            skipped: 0,
            textures,
            device,
        }
    }

    pub(super) fn finish(mut self) -> Recording {
        self.scene.commands.truncate(self.cursor);
        Recording {
            scene: self.scene,
            groups: self.groups,
            hits: self.hits,
            skipped: self.skipped,
        }
    }

    // Apace replays this exact group immediately if we decline. Record the
    // marker on misses too so each of the two rotating buffers warms once.
    #[cfg_attr(feature = "shell-cpu", allow(dead_code))]
    pub(crate) fn group(&mut self, source: &Arc<Scene>, delta: Vec2) -> bool {
        if source.commands.is_empty() || self.groups.len() >= MAX_GROUPS {
            return false;
        }
        let start = self.cursor;
        let end = start + source.commands.len();
        self.groups.push(Group::new(start, source, delta));
        let Ok(index) = self.previous.binary_search_by_key(&start, |g| g.start) else {
            return false;
        };
        let old = &self.previous[index];
        if old.source.as_ptr() != Arc::as_ptr(source) || end > self.scene.commands.len() {
            return false;
        }
        if old.delta != delta {
            // Always translate the original transforms, never accumulate drift.
            for (slot, cmd) in self.scene.commands[start..end]
                .iter_mut()
                .zip(&source.commands)
            {
                match (slot, cmd) {
                    (Cmd::Fill(a), Cmd::Fill(b)) => a.transform = b.transform.then_translate(delta),
                    (Cmd::GlyphRun(a), Cmd::GlyphRun(b)) => {
                        a.transform = b.transform.then_translate(delta)
                    }
                    (Cmd::PushClipLayer(a), Cmd::PushClipLayer(b)) => {
                        a.transform = b.transform.then_translate(delta)
                    }
                    (Cmd::PopLayer, Cmd::PopLayer) => (),
                    _ => return false,
                }
            }
        }
        self.cursor = end;
        self.hits += 1;
        self.skipped += source.commands.len();
        true
    }

    // Delegate nonmatching commands to AnyRender. Move its single appended
    // command into the current slot without disturbing subsequent slots.
    fn append(&mut self, emit: impl FnOnce(&mut Scene)) {
        let len = self.scene.commands.len();
        emit(&mut self.scene);
        debug_assert_eq!(self.scene.commands.len(), len + 1);
        if self.cursor < len {
            self.scene.commands.swap_remove(self.cursor);
        }
        self.cursor += 1;
    }
}

fn update_path(path: &mut BezPath, input: &impl Shape, tolerance: f64) {
    if input.as_path_slice() == Some(path.elements()) {
        return;
    }
    // A large path migrating between slots must not leave a large buffer
    // in every slot. Replace it outright when its contents change.
    if path.elements().len() > 128 {
        *path = input.into_path(tolerance);
        return;
    }
    path.truncate(0);
    path.extend(input.path_elements(tolerance));
}

impl RenderContext for Recorder<'_> {
    fn try_register_custom_resource(
        &mut self,
        resource: Box<dyn Any>,
    ) -> Result<ResourceId, RegisterResourceError> {
        register(self.textures, resource)
    }
    fn unregister_resource(&mut self, id: ResourceId) {
        self.textures.remove(&id);
    }
    fn renderer_specific_context(&self) -> Option<Box<dyn Any>> {
        Some(Box::new(self.device.clone()))
    }
}

impl PaintScene for Recorder<'_> {
    fn reset(&mut self) {
        if self.cursor != 0 {
            self.previous.clear();
        }
        self.groups.clear();
        self.hits = 0;
        self.skipped = 0;
        self.cursor = 0;
    }
    fn push_layer(
        &mut self,
        fill: Fill,
        blend: impl Into<BlendMode>,
        alpha: f32,
        tx: Affine,
        clip: &impl Shape,
        filter: Option<Arc<Filter>>,
        backdrop: Option<Arc<Filter>>,
    ) {
        self.append(|s| s.push_layer(fill, blend, alpha, tx, clip, filter, backdrop));
    }
    fn push_clip_layer(&mut self, fill: Fill, tx: Affine, clip: &impl Shape) {
        if let Some(Cmd::PushClipLayer(c)) = self.scene.commands.get_mut(self.cursor) {
            let ClipCommand {
                fill: old_fill,
                transform,
                clip: path,
            } = c;
            update_path(path, clip, self.scene.tolerance);
            *old_fill = fill;
            *transform = tx;
            self.cursor += 1;
        } else {
            self.append(|s| s.push_clip_layer(fill, tx, clip));
        }
    }
    fn pop_layer(&mut self) {
        if matches!(self.scene.commands.get(self.cursor), Some(Cmd::PopLayer)) {
            self.cursor += 1;
        } else {
            self.append(|s| s.pop_layer());
        }
    }
    fn stroke<'a>(
        &mut self,
        style: &Stroke,
        tx: Affine,
        brush: impl Into<PaintRef<'a>>,
        bt: Option<Affine>,
        shape: &impl Shape,
    ) {
        self.append(|s| s.stroke(style, tx, brush, bt, shape));
    }
    fn fill<'a>(
        &mut self,
        style: Fill,
        tx: Affine,
        brush: impl Into<PaintRef<'a>>,
        bt: Option<Affine>,
        shape: &impl Shape,
    ) {
        let brush = brush.into();
        if let Paint::Solid(color) = brush
            && let Some(Cmd::Fill(f)) = self.scene.commands.get_mut(self.cursor)
        {
            let FillCommand {
                shape: path,
                fill,
                transform,
                brush,
                brush_transform,
            } = f;
            update_path(path, shape, self.scene.tolerance);
            *fill = style;
            *transform = tx;
            *brush = Paint::Solid(color);
            *brush_transform = bt;
            self.cursor += 1;
        } else {
            self.append(|s| s.fill(style, tx, brush, bt, shape));
        }
    }
    fn draw_glyphs<'a, 's: 'a>(
        &'s mut self,
        font: &'a FontData,
        size: f32,
        hint: bool,
        coords: &'a [NormalizedCoord],
        embolden: Vec2,
        style: impl Into<StyleRef<'a>>,
        brush: impl Into<PaintRef<'a>>,
        alpha: f32,
        tx: Affine,
        glyph_tx: Option<Affine>,
        glyphs: impl Iterator<Item = Glyph> + Clone,
    ) {
        let style = style.into();
        let brush = brush.into();
        if let Paint::Solid(color) = brush
            && let Some(Cmd::GlyphRun(g)) = self.scene.commands.get_mut(self.cursor)
        {
            let GlyphRunCommand {
                font_data,
                font_size,
                hint: old_hint,
                normalized_coords,
                embolden: old_embolden,
                style: old_style,
                brush,
                brush_alpha,
                transform,
                glyph_transform,
                glyphs: buffer,
            } = g;
            font_data.clone_from(font);
            *font_size = size;
            *old_hint = hint;
            normalized_coords.clear();
            normalized_coords.extend_from_slice(coords);
            *old_embolden = embolden;
            *old_style = style.to_owned();
            *brush = Paint::Solid(color);
            *brush_alpha = alpha;
            *transform = tx;
            *glyph_transform = glyph_tx;
            buffer.clear();
            buffer.extend(glyphs);
            if buffer.capacity() > buffer.len().saturating_mul(4).max(64) {
                buffer.shrink_to_fit();
            }
            if normalized_coords.capacity() > normalized_coords.len().saturating_mul(4).max(16) {
                normalized_coords.shrink_to_fit();
            }
            self.cursor += 1;
        } else {
            self.append(|s| {
                s.draw_glyphs(
                    font, size, hint, coords, embolden, style, brush, alpha, tx, glyph_tx, glyphs,
                )
            });
        }
    }
    fn draw_box_shadow(&mut self, tx: Affine, r: Rect, color: Color, radius: f64, dev: f64) {
        self.append(|s| s.draw_box_shadow(tx, r, color, radius, dev));
    }
}

// Borrow paths and glyph runs. append_scene would clone the entire display list.
pub(super) fn replay(s: &mut impl PaintScene, c: &Cmd) {
    match c {
        Cmd::Fill(f) => s.fill(f.fill, f.transform, &f.brush, f.brush_transform, &f.shape),
        Cmd::Stroke(t) => s.stroke(&t.style, t.transform, &t.brush, t.brush_transform, &t.shape),
        Cmd::PushLayer(l) => s.push_layer(
            l.fill,
            l.blend,
            l.alpha,
            l.transform,
            &l.clip,
            l.filter.clone(),
            l.backdrop_filter.clone(),
        ),
        Cmd::PushClipLayer(l) => s.push_clip_layer(l.fill, l.transform, &l.clip),
        Cmd::PopLayer => s.pop_layer(),
        Cmd::GlyphRun(g) => s.draw_glyphs(
            &g.font_data,
            g.font_size,
            g.hint,
            &g.normalized_coords,
            g.embolden,
            &g.style,
            &g.brush,
            g.brush_alpha,
            g.transform,
            g.glyph_transform,
            g.glyphs.iter().copied(),
        ),
        Cmd::BoxShadow(b) => s.draw_box_shadow(b.transform, b.rect, b.brush, b.radius, b.std_dev),
    }
}

pub(super) fn replay_shifted(s: &mut impl PaintScene, c: &Cmd, shift: Vec2) {
    if shift == Vec2::ZERO {
        return replay(s, c);
    }
    match c {
        Cmd::Fill(f) => s.fill(
            f.fill,
            f.transform.then_translate(shift),
            &f.brush,
            f.brush_transform,
            &f.shape,
        ),
        Cmd::Stroke(t) => s.stroke(
            &t.style,
            t.transform.then_translate(shift),
            &t.brush,
            t.brush_transform,
            &t.shape,
        ),
        Cmd::PushLayer(l) => s.push_layer(
            l.fill,
            l.blend,
            l.alpha,
            l.transform.then_translate(shift),
            &l.clip,
            l.filter.clone(),
            l.backdrop_filter.clone(),
        ),
        Cmd::PushClipLayer(l) => {
            s.push_clip_layer(l.fill, l.transform.then_translate(shift), &l.clip)
        }
        Cmd::PopLayer => s.pop_layer(),
        Cmd::GlyphRun(g) => s.draw_glyphs(
            &g.font_data,
            g.font_size,
            g.hint,
            &g.normalized_coords,
            g.embolden,
            &g.style,
            &g.brush,
            g.brush_alpha,
            g.transform.then_translate(shift),
            g.glyph_transform,
            g.glyphs.iter().copied(),
        ),
        Cmd::BoxShadow(b) => s.draw_box_shadow(
            b.transform.then_translate(shift),
            b.rect,
            b.brush,
            b.radius,
            b.std_dev,
        ),
    }
}
