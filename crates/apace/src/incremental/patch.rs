//! Bounded replacement of small opaque, pixel-aligned patches. Complex
//! content always goes through Hybrid, including when only one patch fails.
use anyrender::Paint;
use anyrender::recording::RenderCommand as Cmd;
use kurbo::{Affine, BezPath, Rect, Vec2};
use wgpu_context::DeviceHandle;

use super::damage::Frame;
use super::gpu::Ring;
use super::{FORMAT, scroll, wgpu};

const CAP: usize = 64 * 1024;
// Skip full-buffer comparisons after sustained misses on unique payloads,
// probing periodically so repetitive workloads recover cache hits.
const BYPASS_MISSES: u8 = 32;
const PROBE_INTERVAL: u8 = 32;
// Allow three probe frames so both single and two-slot alternating payloads
// can populate and hit before re-entering bypass.
const PROBE_WINDOW: u8 = 3;

#[derive(Default)]
struct UploadPolicy {
    misses: u8,
    bypass: u8,
}

impl UploadPolicy {
    fn should_probe(&mut self) -> bool {
        if self.bypass > 0 {
            self.bypass -= 1;
            return false;
        }
        if self.misses >= BYPASS_MISSES {
            self.misses = BYPASS_MISSES - PROBE_WINDOW;
        }
        true
    }

    fn record(&mut self, hit: bool) {
        if hit {
            self.misses = 0;
            self.bypass = 0;
        } else if self.misses + 1 >= BYPASS_MISSES {
            self.misses = BYPASS_MISSES;
            self.bypass = PROBE_INTERVAL;
        } else {
            self.misses += 1;
        }
    }
}

#[derive(Default)]
pub(super) struct Patches {
    bytes: Vec<u8>,
    // Two entries cover alternating colors. The GPU only reads these
    // buffers, and queue writes are ordered after earlier submissions.
    uploads: [Option<Upload>; 2],
    policy: UploadPolicy,
}

struct Upload {
    bytes: Vec<u8>,
    buffer: wgpu::Buffer,
}

fn rect(path: &BezPath, tx: Affine) -> Option<Rect> {
    // Both local vertices and placement must be exactly representable on
    // the GPU. Do not rely on cancellation of fractional translations.
    let t = tx.translation();
    if t.round() != t || t.x.abs().max(t.y.abs()) > 65536. || path.elements().len() > 5 {
        return None;
    }
    let r = scroll::rectangle(path, tx)?;
    let local = r - t;
    if local != local.expand() {
        return None;
    }
    (r.is_finite() && !r.is_zero_area()).then_some(r)
}

struct Patch {
    region: Rect,
    shift: Vec2,
    offset: usize,
    stride: usize,
}

impl Patch {
    fn draw(&self, frame: &Frame, pixels: &mut [u8], budget: &mut usize) -> Option<usize> {
        let mut clips = vec![self.region];
        let mut count = 0;
        let draw = |cmd: &Cmd| {
            count += 1;
            let clip = *clips.last()?;
            match cmd {
                Cmd::PushClipLayer(c) if clips.len() < 16 => {
                    clips.push(clip.intersect(rect(&c.clip, c.transform)?));
                }
                Cmd::PopLayer => {
                    clips.pop()?;
                }
                Cmd::Fill(f) => {
                    let Paint::Solid(c) = &f.brush else {
                        return None;
                    };
                    if c.components[3] != 1.
                        || !c.components.iter().all(|v| (0.0..=1.0).contains(v))
                    {
                        return None;
                    }
                    let r = clip.intersect(rect(&f.shape, f.transform)?);
                    if r.is_zero_area() {
                        return Some(());
                    }
                    *budget = budget.checked_sub(r.area() as usize)?;
                    let c = c.to_rgba8();
                    let color = match FORMAT {
                        wgpu::TextureFormat::Bgra8Unorm => [c.b, c.g, c.r, 255],
                        wgpu::TextureFormat::Rgba8Unorm => [c.r, c.g, c.b, 255],
                        _ => return None,
                    };
                    let x = (r.x0 - self.region.x0) as usize * 4;
                    let y = (r.y0 - self.region.y0) as usize;
                    for row in y..y + r.height() as usize {
                        let start = self.offset + row * self.stride + x;
                        pixels[start..start + 4 * r.width() as usize]
                            .as_chunks_mut::<4>()
                            .0
                            .fill(color);
                    }
                }
                _ => return None,
            }
            Some(())
        };
        frame.try_visit_region(self.region, draw)?;
        (clips.len() == 1).then_some(count)
    }
}

impl Patches {
    #[expect(
        clippy::too_many_arguments,
        reason = "borrows split Engine fields alongside the command encoder"
    )]
    pub fn encode(
        &mut self,
        handle: &DeviceHandle,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        frame: &Frame,
        regions: &[Rect],
        ring: &Ring,
        pieces: &mut Vec<(Rect, Vec2)>,
    ) -> Option<(usize, usize, usize)> {
        let row_split_only = ring.is_flat() || regions.iter().all(|&r| ring.splits_rows_only(r));
        let mut patches = Vec::with_capacity(regions.len());
        let mut len = 0usize;
        if row_split_only {
            for &region in regions {
                let stride = (4 * region.width() as usize)
                    .next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
                patches.push(Patch {
                    region,
                    shift: Vec2::ZERO,
                    offset: len,
                    stride,
                });
                len = len.checked_add(stride.checked_mul(region.height() as usize)?)?;
                if len > CAP {
                    return None;
                }
            }
        } else {
            pieces.clear();
            for &region in regions {
                ring.map_rect(region, pieces);
            }
            for &(region, shift) in pieces.iter() {
                let stride = (4 * region.width() as usize)
                    .next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
                patches.push(Patch {
                    region,
                    shift,
                    offset: len,
                    stride,
                });
                len = len.checked_add(stride.checked_mul(region.height() as usize)?)?;
                if len > CAP {
                    return None;
                }
            }
        }
        if len == 0 {
            return None;
        }
        self.bytes.clear();
        self.bytes.resize(len, 255); // Same opaque white base as Hybrid.
        // Bound overdraw independently of the padded byte count.
        let mut budget = 65_536;
        let mut count = 0;
        for patch in &patches {
            count += patch.draw(frame, &mut self.bytes, &mut budget)?;
        }
        // Queue writes precede the entire encoder. Stage bytes separately so
        // the texture updates execute AFTER any scroll copy in that encoder.
        // Compare all padded bytes. Offsets, strides and destinations
        // come from this frame even if the source data is identical.
        let probe = self.policy.should_probe();
        let hit = if probe {
            let hit = self
                .uploads
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|entry| entry.bytes == self.bytes));
            self.policy.record(hit.is_some());
            hit
        } else {
            None
        };
        if probe {
            let index = hit.unwrap_or(1);
            self.uploads.swap(0, index);
        }
        let entry = self.uploads[0].get_or_insert_with(|| Upload {
            bytes: Vec::new(),
            buffer: handle.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Glory opaque patch upload"),
                size: CAP as u64,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        });
        if hit.is_none() {
            handle.queue.write_buffer(&entry.buffer, 0, &self.bytes);
            if probe {
                std::mem::swap(&mut entry.bytes, &mut self.bytes);
            } else {
                // Keep CPU mirror empty while bypassed so stale bytes never
                // match the overwritten GPU buffer on a later probe.
                entry.bytes.clear();
            }
        }
        let buffer = &entry.buffer;
        if row_split_only && !ring.is_flat() {
            for Patch {
                region,
                offset,
                stride,
                ..
            } in patches
            {
                pieces.clear();
                ring.map_rect(region, pieces);
                for &(piece, shift) in pieces.iter() {
                    let row_offset = offset + (piece.y0 - region.y0) as usize * stride;
                    encoder.copy_buffer_to_texture(
                        wgpu::TexelCopyBufferInfo {
                            buffer,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: row_offset as u64,
                                bytes_per_row: Some(stride as u32),
                                rows_per_image: None,
                            },
                        },
                        wgpu::TexelCopyTextureInfo {
                            origin: wgpu::Origin3d {
                                x: (piece.x0 + shift.x) as u32,
                                y: (piece.y0 + shift.y) as u32,
                                z: 0,
                            },
                            ..target.as_image_copy()
                        },
                        wgpu::Extent3d {
                            width: piece.width() as u32,
                            height: piece.height() as u32,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
        } else {
            for Patch {
                region,
                shift,
                offset,
                stride,
            } in patches
            {
                encoder.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo {
                        buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: offset as u64,
                            bytes_per_row: Some(stride as u32),
                            rows_per_image: None,
                        },
                    },
                    wgpu::TexelCopyTextureInfo {
                        origin: wgpu::Origin3d {
                            x: (region.x0 + shift.x) as u32,
                            y: (region.y0 + shift.y) as u32,
                            z: 0,
                        },
                        ..target.as_image_copy()
                    },
                    wgpu::Extent3d {
                        width: region.width() as u32,
                        height: region.height() as u32,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        Some((count, len, if hit.is_some() { 0 } else { len }))
    }
}

#[test]
fn patch_limits_overdraw_and_preserves_row_padding() {
    use anyrender::{PaintScene, Scene};
    use peniko::{Color, Fill};

    let region = Rect::new(2., 1., 5., 3.);
    let mut scene = Scene::new();
    for color in [Color::WHITE, Color::BLACK] {
        scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &region);
    }
    let frame = Frame::new(scene, Rect::new(0., 0., 32., 32.));
    let patch = Patch {
        region,
        shift: Vec2::ZERO,
        offset: 4,
        stride: 256,
    };
    let mut bytes = [17; 516];
    let mut budget = 11;
    assert_eq!(patch.draw(&frame, &mut bytes, &mut budget), None);
    let mut budget = 12;
    assert_eq!(patch.draw(&frame, &mut bytes, &mut budget), Some(2));
    assert_eq!(budget, 0);
    assert_eq!(bytes[..4], [17; 4]);
    for row in bytes[4..].as_chunks::<256>().0 {
        assert_eq!(row[..12], [0, 0, 0, 255].repeat(3));
        assert_eq!(row[12..], [17; 244]);
    }
}

#[test]
fn upload_policy_bypasses_unique_streams_and_recovers_on_repeats() {
    let mut policy = UploadPolicy::default();
    for _ in 0..BYPASS_MISSES {
        assert!(policy.should_probe());
        policy.record(false);
    }
    for _ in 0..PROBE_INTERVAL {
        assert!(!policy.should_probe());
    }
    // Unique payloads across the probe window re-enter bypass.
    for _ in 0..PROBE_WINDOW {
        assert!(policy.should_probe());
        policy.record(false);
    }
    assert!(!policy.should_probe());
    for _ in 1..PROBE_INTERVAL {
        assert!(!policy.should_probe());
    }
    // Two alternating payloads miss twice to repopulate, then hit and recover.
    assert!(policy.should_probe());
    policy.record(false);
    assert!(policy.should_probe());
    policy.record(false);
    assert!(policy.should_probe());
    policy.record(true);
    assert!(policy.should_probe());
    assert_eq!(policy.misses, 0);
    assert_eq!(policy.bypass, 0);
}
