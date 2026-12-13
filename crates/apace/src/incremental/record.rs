//! Record AnyRender commands while keeping custom widgets on the window's
//! real device and resource table. The built-in Scene alone has no context.
use std::any::Any;
use std::sync::Arc;

use anyrender::recording::RenderCommand as Cmd;
use anyrender::{
    Filter, Glyph, NormalizedCoord, PaintRef, PaintScene, RegisterResourceError,
    RegisterResourceErrorKind, RenderContext, ResourceId, Scene,
};
use kurbo::{Affine, Rect, Shape, Stroke, Vec2};
use peniko::{BlendMode, Color, Fill, FontData, StyleRef};
use rustc_hash::FxHashMap;
use wgpu_context::DeviceHandle;

use super::wgpu::{Texture, TextureView};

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

/// The scene painter used by the optional retained window.
pub struct Recorder<'a> {
    pub(super) scene: Scene,
    pub(super) textures: &'a mut Textures,
    pub(super) device: &'a DeviceHandle,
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
        self.scene.reset();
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
        self.scene
            .push_layer(fill, blend, alpha, tx, clip, filter, backdrop);
    }
    fn push_clip_layer(&mut self, fill: Fill, tx: Affine, clip: &impl Shape) {
        self.scene.push_clip_layer(fill, tx, clip);
    }
    fn pop_layer(&mut self) {
        self.scene.pop_layer();
    }
    fn stroke<'a>(
        &mut self,
        style: &Stroke,
        tx: Affine,
        brush: impl Into<PaintRef<'a>>,
        bt: Option<Affine>,
        shape: &impl Shape,
    ) {
        self.scene.stroke(style, tx, brush, bt, shape);
    }
    fn fill<'a>(
        &mut self,
        style: Fill,
        tx: Affine,
        brush: impl Into<PaintRef<'a>>,
        bt: Option<Affine>,
        shape: &impl Shape,
    ) {
        self.scene.fill(style, tx, brush, bt, shape);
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
        self.scene.draw_glyphs(
            font, size, hint, coords, embolden, style, brush, alpha, tx, glyph_tx, glyphs,
        );
    }
    fn draw_box_shadow(&mut self, tx: Affine, r: Rect, color: Color, radius: f64, dev: f64) {
        self.scene.draw_box_shadow(tx, r, color, radius, dev);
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
