//! Opt-in retained Hybrid surface. Only a successful queue handoff commits history.
mod damage;
mod gpu;
mod patch;
mod record;
mod scroll;
use std::any::Any;
use std::sync::Arc;

use anyrender::{
    RegisterResourceError, RegisterResourceErrorKind, RenderContext, ResourceId, WindowHandle,
    WindowRenderer,
};
use anyrender_vello_hybrid::wgpu;
use gpu::Engine;
pub use record::Recorder;
use wgpu_context::{DeviceHandle, SurfaceRenderer, SurfaceRendererConfiguration, WGPUContext};

#[cfg(target_os = "android")]
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
#[cfg(not(target_os = "android"))]
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// Per-surface totals and last successful frame. A handoff does not confirm display.
#[non_exhaustive]
#[derive(Debug, Default, Clone, Copy)]
pub struct DamageStats {
    pub full_frames: u64,
    pub partial_frames: u64,
    pub reused_frames: u64,
    /// Identical application ticks that did not acquire a surface or submit.
    pub skipped_frames: u64,
    /// Subset of skipped frames proven unchanged before scene recording.
    pub unrecorded_frames: u64,
    pub failed_frames: u64,
    /// Partial frames repaired from a translated previous frame.
    pub scroll_frames: u64,
    /// Moving groups proven by immutable identity on the last submitted frame.
    pub scroll_groups: usize,
    /// Pixels transferred between history textures, including stationary surroundings.
    pub history_copy_pixels: u64,
    /// Successful frames rendered straight into the acquired surface.
    pub direct_frames: u64,
    /// Final transfers using a native texture copy instead of a shader blit.
    pub texture_copies: u64,
    /// Proposed redraw area even when shadow mode forces full replay.
    pub damage_pixels: u64,
    /// Pixels copied into the swapchain, including on a reused frame.
    pub blit_pixels: u64,
    pub regions: usize,
    pub commands: usize,
    /// Immutable Apace groups reused by the recorder on this frame.
    pub group_hits: usize,
    /// Per-command PaintScene calls avoided by those group hits.
    pub skipped_recordings: usize,
    /// Commands skipped by the completed damage comparison with submitted history.
    pub skipped_comparisons: usize,
    /// Commands issued across all damage clips, excluding the base and repair clips.
    pub replayed: usize,
    /// Padded bytes copied from patch buffers to the history texture.
    pub patch_bytes: usize,
    /// Padded patch bytes written by the CPU this frame, excluding cache hits.
    pub patch_upload_bytes: usize,
}

struct Active {
    surface: SurfaceRenderer<'static>,
    engine: Engine,
}

/// Device and history are scoped to one native surface.
#[derive(Default)]
pub(super) struct RetainedWindow {
    active: Option<Active>,
    pub(super) conditional: bool,
}

impl RetainedWindow {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn current_device_handle(&self) -> Option<&DeviceHandle> {
        Some(&self.active.as_ref()?.surface.device_handle)
    }
    pub fn stats(&self) -> Option<DamageStats> {
        Some(self.active.as_ref()?.engine.stats)
    }
    #[cfg_attr(feature = "shell-cpu", allow(dead_code))]
    pub fn reuse_static(&mut self) -> bool {
        self.conditional
            && self
                .active
                .as_mut()
                .is_some_and(|a| a.engine.reuse_static())
    }
    pub fn invalidate(&mut self) {
        if let Some(a) = &mut self.active {
            a.engine.invalidate();
        }
    }
    /// In shadow mode keep computing damage while rendering the entire frame.
    pub fn set_shadow(&mut self, shadow: bool) {
        if let Some(a) = &mut self.active {
            a.engine.shadow = shadow;
        }
    }
}

impl RenderContext for RetainedWindow {
    fn try_register_custom_resource(
        &mut self,
        resource: Box<dyn Any>,
    ) -> Result<ResourceId, RegisterResourceError> {
        let a = self
            .active
            .as_mut()
            .ok_or(RegisterResourceErrorKind::Other)?;
        record::register(&mut a.engine.textures, resource)
    }
    fn unregister_resource(&mut self, id: ResourceId) {
        if let Some(a) = &mut self.active {
            a.engine.textures.remove(&id);
        }
    }
    fn renderer_specific_context(&self) -> Option<Box<dyn Any>> {
        Some(Box::new(self.current_device_handle()?.clone()))
    }
}

impl WindowRenderer for RetainedWindow {
    type ScenePainter<'a> = Recorder<'a>;
    fn resume<F: FnOnce() + 'static>(
        &mut self,
        window: Arc<dyn WindowHandle>,
        width: u32,
        height: u32,
        on_ready: F,
    ) {
        self.suspend();
        let mut surface = pollster::block_on(WGPUContext::new().create_surface_renderer(
            window,
            SurfaceRendererConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                formats: vec![FORMAT],
                width,
                height,
                present_mode: wgpu::PresentMode::AutoVsync,
                desired_maximum_frame_latency: 1,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: vec![],
            },
            None,
        ))
        .expect("create retained Hybrid surface");
        // Swapchain contents are unspecified on acquire. Always populate the
        // whole image, preferring the transfer path where supported.
        let caps = surface
            .surface
            .get_capabilities(&surface.device_handle.adapter);
        if caps.usages.contains(wgpu::TextureUsages::COPY_DST) {
            surface.config.usage |= wgpu::TextureUsages::COPY_DST;
            surface.surface.configure(surface.device(), &surface.config);
        }
        let engine = Engine::new(&surface.device_handle, width, height);
        self.active = Some(Active { surface, engine });
        on_ready();
    }
    fn complete_resume(&mut self) -> bool {
        self.is_active()
    }
    fn is_active(&self) -> bool {
        self.active.is_some()
    }
    fn is_pending(&self) -> bool {
        false
    }
    fn suspend(&mut self) {
        self.active = None;
    }
    fn set_size(&mut self, width: u32, height: u32) {
        if let Some(Active { surface, engine }) = &mut self.active {
            surface.resize(width, height);
            engine.resize(&surface.device_handle, width, height);
        }
    }
    fn render<F: FnOnce(&mut Self::ScenePainter<'_>)>(&mut self, draw: F) {
        let Some(Active { surface, engine }) = &mut self.active else {
            return;
        };
        let conditional = std::mem::take(&mut self.conditional);
        if !conditional && surface.ensure_current_surface_texture().is_err() {
            engine.failed();
            return;
        }
        let device = &surface.device_handle;
        let mut recorder = Recorder::new(engine.take_recording(), &mut engine.textures, device);
        draw(&mut recorder);
        let scene = recorder.finish();
        if conditional {
            if engine.unchanged(&scene) {
                engine.skip(scene);
                return;
            }
            if surface.ensure_current_surface_texture().is_err() {
                engine.failed();
                return;
            }
        }
        // This surface was created without an intermediate texture.
        // A transfer-only destination needs no texture view.
        let target = surface
            .ensure_current_surface_texture()
            .expect("acquired surface")
            .texture
            .clone();
        let device = &surface.device_handle;
        let pending = engine.present_texture(device, &target, scene);
        engine.finish(pending, surface.maybe_blit_and_present().is_ok());
    }
}

#[cfg(test)]
mod tests;
