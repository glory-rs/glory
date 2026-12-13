//! Damage is relative to the last successfully presented command stream.
//! Structural changes are compared in paint order, never by bounds alone.
use anyrender::recording::RenderCommand as Cmd;
use anyrender::{Paint, Scene};
use kurbo::{Affine, BezPath, Rect, Shape};

const MAX_COMMANDS: usize = 32_768;
// A single SVG path or glyph run can dominate a short command stream.
const MAX_ELEMENTS: usize = 262_144;
const MAX_REGIONS: usize = 4;
const MARGIN: f64 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Damage {
    Full,
    Regions(Vec<Rect>),
}

impl Damage {
    pub(super) fn pixels(&self, surface: Rect) -> u64 {
        match self {
            Self::Full => surface.area() as u64,
            Self::Regions(regions) => regions.iter().map(|r| r.area() as u64).sum(),
        }
    }
}

pub(super) struct Frame {
    pub scene: Scene,
    // None means a control command or unbounded draw. Never cull it.
    pub bounds: Vec<Option<Rect>>,
    pub reusable: bool,
}

fn coverage(path: &BezPath, tx: Affine, surface: Rect) -> Option<Rect> {
    if !tx.is_finite() || !path.is_finite() {
        return None;
    }
    let local = path.bounding_box();
    // Reject catastrophic cancellation, e.g. a huge translated path whose
    // final bounds alone look small after the transform.
    let [a, b, c, d, e, f] = tx.as_coeffs();
    let x = local.x0.abs().max(local.x1.abs());
    let y = local.y0.abs().max(local.y1.abs());
    if a.abs() * x + c.abs() * y + e.abs() > 1_000_000.
        || b.abs() * x + d.abs() * y + f.abs() > 1_000_000.
    {
        return None;
    }
    let r = tx.transform_rect_bbox(local);
    // Leave ample precision for the renderer's f32 transforms.
    if !r.is_finite() {
        return None;
    }
    Some(r.inflate(MARGIN, MARGIN).expand().intersect(surface))
}

impl Frame {
    pub fn new(scene: Scene, surface: Rect) -> Self {
        let mut bounds = Vec::with_capacity(scene.commands.len().min(MAX_COMMANDS));
        let mut clips = Vec::new();
        let mut reusable = scene.commands.len() <= MAX_COMMANDS;
        let mut elements = 0;
        for command in &scene.commands {
            if !reusable {
                break;
            }
            elements += match command {
                Cmd::Fill(f) => f.shape.elements().len(),
                Cmd::PushClipLayer(c) => c.clip.elements().len(),
                Cmd::GlyphRun(g) => g.glyphs.len(),
                Cmd::Stroke(s) => s.shape.elements().len(),
                _ => 0,
            };
            if elements > MAX_ELEMENTS {
                reusable = false;
                break;
            }
            let bound = match command {
                Cmd::Fill(f) if matches!(f.brush, Paint::Solid(_) | Paint::Gradient(_)) => {
                    let rect = coverage(&f.shape, f.transform, surface)
                        .map(|r| clips.last().map_or(r, |c| r.intersect(*c)));
                    reusable = rect.is_some();
                    rect
                }
                Cmd::PushClipLayer(c) => {
                    if let Some(r) = coverage(&c.clip, c.transform, surface) {
                        clips.push(clips.last().map_or(r, |c| r.intersect(*c)));
                    } else {
                        reusable = false;
                    }
                    None
                }
                Cmd::PopLayer => {
                    reusable = clips.pop().is_some();
                    None
                }
                // Never approximate glyph ink or stroke joins by advances/widths.
                // An unchanged unbounded run must still be replayed under damage.
                Cmd::GlyphRun(g) if matches!(g.brush, Paint::Solid(_)) => clips.last().copied(),
                Cmd::Stroke(s) if matches!(s.brush, Paint::Solid(_)) => clips.last().copied(),
                // Resource contents, shadows and nonlocal filters can change
                // without a change in the recorded geometry.
                _ => {
                    reusable = false;
                    None
                }
            };
            bounds.push(bound);
        }
        Self {
            scene,
            bounds,
            reusable: reusable && clips.is_empty(),
        }
    }

    // Unchanged clips, transforms and geometry imply identical bounds. Transfer
    // them as a unit only after validating every command, including controls.
    pub fn recolor(&self, scene: &Scene, surface: Rect) -> Option<Damage> {
        if !self.reusable || self.scene.commands.len() != scene.commands.len() {
            return None;
        }
        let mut regions = Vec::new();
        for (i, (old, new)) in self.scene.commands.iter().zip(&scene.commands).enumerate() {
            if old == new {
                continue;
            }
            let (Cmd::Fill(a), Cmd::Fill(b)) = (old, new) else {
                return None;
            };
            if !matches!((&a.brush, &b.brush), (Paint::Solid(_), Paint::Solid(_)))
                || a.transform != b.transform
                || a.fill != b.fill
                || a.brush_transform != b.brush_transform
                || a.shape != b.shape
            {
                return None;
            }
            merge(&mut regions, self.bounds[i]?);
        }
        Some(classify(regions, surface))
    }

    pub fn damage(&self, previous: Option<&Self>, surface: Rect) -> Damage {
        let Some(old) = previous.filter(|p| p.reusable && self.reusable) else {
            return Damage::Full;
        };
        let a = &old.scene.commands;
        let b = &self.scene.commands;
        let mut regions = Vec::new();
        if a.len() == b.len() {
            for (i, (before, after)) in a.iter().zip(b).enumerate() {
                if before == after {
                    continue;
                }
                let (Some(left), Some(right)) = (old.bounds[i], self.bounds[i]) else {
                    return Damage::Full;
                };
                merge(&mut regions, left);
                merge(&mut regions, right);
            }
        } else {
            let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
            let tail = a[head..]
                .iter()
                .rev()
                .zip(b[head..].iter().rev())
                .take_while(|(x, y)| x == y)
                .count();
            for frame in [old, self] {
                for rect in &frame.bounds[head..frame.bounds.len() - tail] {
                    let Some(r) = rect else { return Damage::Full };
                    merge(&mut regions, *r);
                }
            }
        }
        classify(regions, surface)
    }
}
fn classify(regions: Vec<Rect>, surface: Rect) -> Damage {
    if regions.iter().map(Rect::area).sum::<f64>() >= surface.area() * 0.6 {
        Damage::Full
    } else {
        Damage::Regions(regions)
    }
}

// Keep regions disjoint. Repeated source-over on an overlapping pixel would
// otherwise be wrong. Beyond the small cap use one conservative envelope.
fn merge(regions: &mut Vec<Rect>, mut r: Rect) {
    if r.is_zero_area() {
        return;
    }
    let mut i = 0;
    while i < regions.len() {
        if !regions[i].intersect(r).is_zero_area() {
            r = r.union(regions.swap_remove(i));
            i = 0;
        } else {
            i += 1;
        }
    }
    if regions.len() >= MAX_REGIONS {
        r = regions.drain(..).fold(r, |a, b| a.union(b));
    }
    regions.push(r);
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "raster")]
    use anyrender::ImageRenderer;
    use anyrender::PaintScene;
    use peniko::{Color, Fill};

    use super::*;
    const SCREEN: Rect = Rect::new(0., 0., 160., 120.);

    fn frame(items: &[(f64, Color)]) -> Frame {
        let mut s = Scene::new();
        for &(x, c) in items {
            s.fill(
                Fill::NonZero,
                Affine::translate((x, 12.25)),
                c,
                None,
                &kurbo::RoundedRect::new(0., 0., 23.5, 18.7, 3.),
            );
        }
        Frame::new(s, SCREEN)
    }

    #[test]
    fn moves_reorders_removals_and_clear_cover_old_and_new_pixels() {
        let a = Color::from_rgba8(255, 0, 0, 170);
        let b = Color::from_rgb8(0, 0, 240);
        let frames = [
            frame(&[]),
            frame(&[(7., a)]),
            frame(&[(96., a)]),
            frame(&[(96., a), (104., b)]),
            frame(&[(104., b), (96., a)]),
            frame(&[(104., b)]),
            frame(&[]),
        ];
        for pair in frames.windows(2) {
            let Damage::Regions(r) = pair[1].damage(Some(&pair[0]), SCREEN) else {
                panic!()
            };
            assert!(!r.is_empty());
            for (i, rect) in r.iter().enumerate() {
                assert!(r[..i].iter().all(|o| o.intersect(*rect).is_zero_area()));
            }
            #[cfg(feature = "raster")]
            {
                let pixels = |f: &Frame| {
                    let mut p = vec![0; 160 * 120 * 4];
                    let mut raster = anyrender_vello_cpu::VelloCpuImageRenderer::new(160, 120);
                    raster.render(
                        |s| s.append_scene(f.scene.clone(), Affine::IDENTITY),
                        &mut p,
                    );
                    p
                };
                let before = pixels(&pair[0]);
                let after = pixels(&pair[1]);
                assert!(before != after);
                for (i, (l, h)) in before
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(after.as_chunks::<4>().0)
                    .enumerate()
                {
                    if l != h {
                        assert!(
                            r.iter()
                                .any(|rect| rect.contains(((i % 160) as f64, (i / 160) as f64)))
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn clipping_and_unbounded_commands_are_conservative() {
        let clipped = |dx, color| {
            let mut s = Scene::new();
            s.push_clip_layer(
                Fill::NonZero,
                Affine::translate((dx, 0.)),
                &Rect::new(20., 30., 50., 60.),
            );
            s.push_clip_layer(
                Fill::NonZero,
                Affine::IDENTITY,
                &Rect::new(10., 20., 45., 70.),
            );
            s.fill(Fill::NonZero, Affine::IDENTITY, color, None, &SCREEN);
            s.pop_layer();
            s.pop_layer();
            Frame::new(s, SCREEN)
        };
        let old = clipped(0., Color::WHITE);
        assert_eq!(
            clipped(0., Color::BLACK).damage(Some(&old), SCREEN),
            Damage::Regions(vec![Rect::new(18., 28., 47., 62.)])
        );
        assert_eq!(
            clipped(1., Color::WHITE).damage(Some(&old), SCREEN),
            Damage::Full
        );
        let mut s = Scene::new();
        s.stroke(
            &kurbo::Stroke::new(1.),
            Affine::IDENTITY,
            Color::WHITE,
            None,
            &SCREEN,
        );
        assert_eq!(
            Frame::new(s, SCREEN).damage(Some(&frame(&[])), SCREEN),
            Damage::Full
        );
        assert!(!frame(&[(1e12, Color::BLACK)]).reusable);
        let mut s = Scene::new();
        s.pop_layer();
        assert!(!Frame::new(s, SCREEN).reusable);
    }

    #[test]
    fn bounds_reuse_is_limited_to_color_changes() {
        let a = frame(&[(10., Color::BLACK)]);
        for other in [frame(&[(10., Color::WHITE)]), frame(&[(10., Color::BLACK)])] {
            assert_eq!(
                a.recolor(&other.scene, SCREEN),
                Some(other.damage(Some(&a), SCREEN))
            );
        }
        assert!(
            a.recolor(&frame(&[(11., Color::BLACK)]).scene, SCREEN)
                .is_none()
        );
    }

    #[test]
    fn fragmented_damage_is_bounded_and_covers_every_input() {
        let mut regions = Vec::new();
        for x in 0..20 {
            let x = (x * 7) as f64;
            merge(&mut regions, Rect::new(x, 0., x + 2., 2.));
            assert!(regions.len() <= MAX_REGIONS);
        }
        for x in 0..20 {
            assert!(regions.iter().any(|r| r.contains(((x * 7) as f64, 1.))));
        }
    }

    #[test]
    fn missing_history_effects_and_large_changes_fall_back() {
        let f = frame(&[(5., Color::WHITE)]);
        assert_eq!(f.damage(None, SCREEN), Damage::Full);
        assert_eq!(f.damage(Some(&f), SCREEN), Damage::Regions(vec![]));
        let mut s = Scene::new();
        s.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &SCREEN);
        assert_eq!(Frame::new(s, SCREEN).damage(Some(&f), SCREEN), Damage::Full);
        let mut s = Scene::new();
        s.draw_box_shadow(Affine::IDENTITY, SCREEN, Color::WHITE, 4., 4.);
        let shadow = Frame::new(s, SCREEN);
        assert_eq!(shadow.damage(Some(&shadow), SCREEN), Damage::Full);
    }
}
