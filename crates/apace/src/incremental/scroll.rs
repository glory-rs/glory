//! Prove that the pixels in a rectangular scrollport translate together.
//! Never infer a scroll from a few matching bounds.
use anyrender::Paint;
use anyrender::recording::RenderCommand as Cmd;
use kurbo::{Affine, Rect, Shape, Vec2};

use super::damage::Frame;
use super::wgpu;

#[derive(Debug, Clone, Copy)]
pub(super) struct Scroll {
    port: Rect,
    delta: Vec2,
    pub exposed: Rect,
}

fn rectangle(path: &kurbo::BezPath, tx: Affine) -> Option<Rect> {
    let r = path.bounding_box();
    // Filling implicitly closes Apace's four-point rectangle.
    let expected = r.to_path(0.1);
    if (path != &expected && path.elements() != &expected.elements()[..4])
        || tx != Affine::translate(tx.translation())
    {
        return None;
    }
    let r = r + tx.translation();
    (r == r.expand()).then_some(r)
}

// Temporarily normalize only the translation, so equality includes every
// other field (even future ones) without cloning paths or glyph buffers.
fn moved(before: &Cmd, after: &mut Cmd) -> Option<Vec2> {
    let (a, b) = match (before, &mut *after) {
        (Cmd::Fill(a), Cmd::Fill(b)) if matches!(a.brush, Paint::Solid(_)) => {
            (a.transform, &mut b.transform)
        }
        (Cmd::GlyphRun(a), Cmd::GlyphRun(b)) => (a.transform, &mut b.transform),
        _ => return None,
    };
    let delta = b.translation() - a.translation();
    if !delta.is_finite()
        || delta.round() != delta
        || (delta.x == 0.) == (delta.y == 0.)
        || a != Affine::translate(a.translation())
        || *b != Affine::translate(b.translation())
    {
        return None;
    }
    let saved = std::mem::replace(b, a);
    let equal = before == after;
    match after {
        Cmd::Fill(f) => f.transform = saved,
        Cmd::GlyphRun(g) => g.transform = saved,
        _ => unreachable!(),
    }
    equal.then_some(delta)
}

impl Scroll {
    pub fn detect(old: &Frame, new: &mut Frame, surface: Rect) -> Option<Self> {
        if !old.reusable || !new.reusable || old.scene.commands.len() != new.scene.commands.len() {
            return None;
        }
        let mut clips = vec![surface];
        let mut motion = None;
        let mut fixed = Vec::new();
        let mut count = 0;
        for (i, (a, b)) in old
            .scene
            .commands
            .iter()
            .zip(&mut new.scene.commands)
            .enumerate()
        {
            let port = *clips.last()?;
            if a == b {
                match a {
                    Cmd::PushClipLayer(c) => {
                        clips.push(port.intersect(rectangle(&c.clip, c.transform)?))
                    }
                    Cmd::PopLayer => {
                        clips.pop()?;
                    }
                    Cmd::Fill(f)
                        if matches!(f.brush, Paint::Solid(_))
                            && rectangle(&f.shape, f.transform)
                                .is_some_and(|r| r.intersect(port) == port) =>
                    {
                        // A uniform backdrop is invariant only within its clip.
                        fixed.push((port, true));
                    }
                    _ => fixed.push((new.bounds[i]?, false)),
                }
            } else {
                let delta = moved(a, b)?;
                // Horizontal shifts can change the rasterizer's row coverage
                // rounding for curved edges. Only translate plain rectangles.
                if delta.x != 0.
                    && !matches!(a,Cmd::Fill(f) if rectangle(&f.shape,f.transform).is_some())
                {
                    return None;
                }
                if motion.is_some_and(|m| m != (port, delta)) {
                    return None;
                }
                motion = Some((port, delta));
                count += 1;
            }
        }
        let (port, delta) = motion?;
        if count < 4
            || port.area() < surface.area() * 0.15
            || fixed.iter().any(|(r, uniform)| {
                let hit = r.intersect(port);
                !hit.is_zero_area() && !(*uniform && hit == port)
            })
        {
            return None;
        }
        let overlap = port.intersect(port + delta);
        if overlap.area() < port.area() * 0.6 {
            return None;
        }
        let mut exposed = port;
        if delta.x > 0. {
            exposed.x1 = overlap.x0;
        } else if delta.x < 0. {
            exposed.x0 = overlap.x1;
        } else if delta.y > 0. {
            exposed.y1 = overlap.y0;
        } else {
            exposed.y0 = overlap.y1;
        }
        Some(Self {
            port,
            delta,
            exposed,
        })
    }

    // Different source and destination textures avoid overlapping copies.
    // Preserve the stationary frame around an inset scrollport as well.
    pub fn copy(
        self,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
    ) {
        let p = self.port;
        let w = f64::from(src.width());
        let h = f64::from(src.height());
        let mut copy = |r: Rect, offset: Vec2| {
            if r.is_zero_area() {
                return;
            }
            let origin = |x: f64, y: f64| wgpu::Origin3d {
                x: x as u32,
                y: y as u32,
                z: 0,
            };
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: origin(r.x0 - offset.x, r.y0 - offset.y),
                    ..src.as_image_copy()
                },
                wgpu::TexelCopyTextureInfo {
                    origin: origin(r.x0, r.y0),
                    ..dst.as_image_copy()
                },
                wgpu::Extent3d {
                    width: r.width() as u32,
                    height: r.height() as u32,
                    depth_or_array_layers: 1,
                },
            );
        };
        copy(p.intersect(p + self.delta), self.delta);
        copy(Rect::new(0., 0., w, p.y0), Vec2::ZERO);
        copy(Rect::new(0., p.y1, w, h), Vec2::ZERO);
        copy(Rect::new(0., p.y0, p.x0, p.y1), Vec2::ZERO);
        copy(Rect::new(p.x1, p.y0, w, p.y1), Vec2::ZERO);
    }
}
