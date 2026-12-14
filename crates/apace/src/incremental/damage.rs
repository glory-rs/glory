//! Damage is relative to the last successfully presented command stream.
//! Structural changes are compared in paint order, never by bounds alone.
use anyrender::recording::RenderCommand as Cmd;
use anyrender::{Paint, Scene};
use kurbo::{Affine, BezPath, Rect, Shape, Vec2};

use super::record::{Group, LocalBound};

pub(super) const MAX_COMMANDS: usize = 32_768;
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

// Preorder spans allow a jump over nested clips without visiting their children.
// Keep the damage bounds of both control commands unbounded for structural edits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClipSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) next: usize,
    pub(super) coverage: Rect,
}

pub(super) struct Frame {
    pub(super) spans: Vec<ClipSpan>,
    pub scene: Scene,
    pub groups: Vec<Group>,
    // None means a control command or unbounded draw. Never cull it.
    pub bounds: Vec<Option<Rect>>,
    pub reusable: bool,
}

fn pixel_bounds(rect: Rect) -> Rect {
    rect.inflate(MARGIN, MARGIN).expand()
}

pub(super) fn coverage(path: &BezPath, tx: Affine, surface: Rect) -> Option<Rect> {
    if !path.is_finite() {
        return None;
    }
    project_coverage(path.bounding_box(), tx, surface)
}

pub(super) fn project_coverage(local: Rect, tx: Affine, surface: Rect) -> Option<Rect> {
    if !local.is_finite() {
        return None;
    }
    let [a, b, c, d, e, f] = tx.as_coeffs();
    let x = local.x0.abs().max(local.x1.abs());
    let y = local.y0.abs().max(local.y1.abs());
    // Fast path for pure translations: avoids 4-corner affine projection while
    // enforcing the same finite coordinate and cancellation guard.
    if a == 1. && b == 0. && c == 0. && d == 1. {
        if !(x + e.abs() <= 1_000_000. && y + f.abs() <= 1_000_000.) {
            return None;
        }
        return Some(pixel_bounds(local + Vec2::new(e, f)).intersect(surface));
    }
    if !tx.is_finite() {
        return None;
    }
    // Reject catastrophic cancellation, e.g. a huge translated path whose
    // final bounds alone look small after the transform.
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
    Some(pixel_bounds(r).intersect(surface))
}

/// Specialized coverage projection for cached `scroll_bounds` whose local rect
/// was already validated by `original_bounds` to be finite with `|v| <= 250_000`.
pub(super) fn project_translated_coverage(local: Rect, tx: Affine, surface: Rect) -> Option<Rect> {
    debug_assert!(
        local.is_finite()
            && local.x0.abs().max(local.x1.abs()) <= 250_000.
            && local.y0.abs().max(local.y1.abs()) <= 250_000.
    );
    let [a, b, c, d, e, f] = tx.as_coeffs();
    if a != 1. || b != 0. || c != 0. || d != 1. || !(e.abs() <= 500_000. && f.abs() <= 500_000.) {
        return None;
    }
    Some(pixel_bounds(local + Vec2::new(e, f)).intersect(surface))
}

impl Frame {
    pub fn new(scene: Scene, surface: Rect) -> Self {
        Self::new_reusing(scene, Vec::new(), None, surface)
    }

    pub fn new_reusing(
        scene: Scene,
        groups: Vec<Group>,
        previous: Option<&Self>,
        surface: Rect,
    ) -> Self {
        let mut bounds = Vec::with_capacity(scene.commands.len().min(MAX_COMMANDS));
        let mut clips: Vec<usize> = Vec::new();
        let mut spans: Vec<ClipSpan> = Vec::new();
        let mut reusable = scene.commands.len() <= MAX_COMMANDS;
        let mut elements = 0;
        let old_groups = previous.filter(|p| p.reusable).map(|p| p.groups.as_slice());
        let mut next_group = 0usize;
        let mut old_cursor = 0usize;
        let mut last_path: Option<(&[kurbo::PathEl], Option<Rect>)> = None;
        let mut i = 0usize;
        while i < scene.commands.len() {
            if !reusable {
                break;
            }
            if let Some(prev_groups) = old_groups {
                while next_group < groups.len() && groups[next_group].start < i {
                    next_group += 1;
                }
                if let Some(group) = groups.get(next_group)
                    && group.start == i
                    && group.end <= scene.commands.len()
                    && let Some(rel) = prev_groups[old_cursor..]
                        .iter()
                        .position(|p| p.source.ptr_eq(&group.source))
                {
                    let prior = &prev_groups[old_cursor + rel];
                    let len = group.end - group.start;
                    if !prior.scroll_bounds.is_empty() && prior.scroll_bounds.len() == len {
                        old_cursor += rel + 1;
                        next_group += 1;
                        let spans_checkpoint = spans.len();
                        let clips_checkpoint = clips.len();
                        let mut group_elements = 0;
                        let mut ok = true;
                        for (local, command) in prior
                            .scroll_bounds
                            .iter()
                            .zip(&scene.commands[group.start..group.end])
                        {
                            group_elements += match command {
                                Cmd::Fill(f) => f.shape.elements().len(),
                                Cmd::PushClipLayer(c) => c.clip.elements().len(),
                                Cmd::GlyphRun(g) => g.glyphs.len(),
                                _ => 0,
                            };
                            if elements + group_elements > MAX_ELEMENTS {
                                reusable = false;
                                ok = false;
                                break;
                            }
                            let parent = clips.last().map(|&idx| spans[idx].coverage);
                            let bound = match (*local, command) {
                                (LocalBound::Fill(rect), Cmd::Fill(f)) => {
                                    let Some(r) =
                                        project_translated_coverage(rect, f.transform, surface)
                                            .or_else(|| {
                                                project_coverage(rect, f.transform, surface)
                                            })
                                    else {
                                        ok = false;
                                        break;
                                    };
                                    Some(parent.map_or(r, |c| r.intersect(c)))
                                }
                                (LocalBound::Clip(rect), Cmd::PushClipLayer(c)) => {
                                    let Some(r) =
                                        project_translated_coverage(rect, c.transform, surface)
                                            .or_else(|| {
                                                project_coverage(rect, c.transform, surface)
                                            })
                                    else {
                                        ok = false;
                                        break;
                                    };
                                    clips.push(spans.len());
                                    spans.push(ClipSpan {
                                        start: bounds.len(),
                                        end: 0,
                                        next: 0,
                                        coverage: parent.map_or(r, |c| r.intersect(c)),
                                    });
                                    None
                                }
                                (LocalBound::Pop, Cmd::PopLayer) => {
                                    if clips.len() <= clips_checkpoint {
                                        ok = false;
                                        break;
                                    }
                                    let idx = clips.pop().expect("checked group clip depth");
                                    spans[idx].end = bounds.len() + 1;
                                    spans[idx].next = spans.len();
                                    None
                                }
                                (LocalBound::Unbounded, Cmd::GlyphRun(_)) => parent,
                                _ => {
                                    ok = false;
                                    break;
                                }
                            };
                            bounds.push(bound);
                        }
                        if ok && clips.len() == clips_checkpoint {
                            elements += group_elements;
                            i = group.end;
                            continue;
                        }
                        // Roll back partial group bounds and spans on unexpected mismatch.
                        bounds.truncate(i);
                        spans.truncate(spans_checkpoint);
                        clips.truncate(clips_checkpoint);
                        if !reusable {
                            break;
                        }
                    }
                }
            }
            let command = &scene.commands[i];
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
            fn cached_coverage<'s>(
                path: &'s BezPath,
                tx: Affine,
                surface: Rect,
                last_path: &mut Option<(&'s [kurbo::PathEl], Option<Rect>)>,
            ) -> Option<Rect> {
                let elems = path.elements();
                let local = match *last_path {
                    Some((prev, bbox)) if prev == elems => bbox?,
                    _ => {
                        let bbox = path.is_finite().then(|| path.bounding_box());
                        *last_path = Some((elems, bbox));
                        bbox?
                    }
                };
                project_coverage(local, tx, surface)
            }
            let parent = clips.last().map(|&idx| spans[idx].coverage);
            let bound = match command {
                Cmd::Fill(f) if matches!(f.brush, Paint::Solid(_) | Paint::Gradient(_)) => {
                    let rect = cached_coverage(&f.shape, f.transform, surface, &mut last_path)
                        .map(|r| parent.map_or(r, |c| r.intersect(c)));
                    reusable = rect.is_some();
                    rect
                }
                Cmd::PushClipLayer(c) => {
                    if let Some(r) = cached_coverage(&c.clip, c.transform, surface, &mut last_path)
                    {
                        clips.push(spans.len());
                        spans.push(ClipSpan {
                            start: bounds.len(),
                            end: 0,
                            next: 0,
                            coverage: parent.map_or(r, |c| r.intersect(c)),
                        });
                    } else {
                        reusable = false;
                    }
                    None
                }
                Cmd::PopLayer => {
                    if let Some(idx) = clips.pop() {
                        spans[idx].end = bounds.len() + 1;
                        spans[idx].next = spans.len();
                    } else {
                        reusable = false;
                    }
                    None
                }
                // Never approximate glyph ink or stroke joins by advances/widths.
                // An unchanged unbounded run must still be replayed under damage.
                Cmd::GlyphRun(g) if matches!(g.brush, Paint::Solid(_)) => parent,
                Cmd::Stroke(s) if matches!(s.brush, Paint::Solid(_)) => parent,
                // Resource contents, shadows and nonlocal filters can change
                // without a change in the recorded geometry.
                _ => {
                    reusable = false;
                    None
                }
            };
            bounds.push(bound);
            i += 1;
        }
        Self {
            scene,
            groups,
            spans,
            bounds,
            reusable: reusable && clips.is_empty(),
        }
    }

    #[cfg(test)]
    pub fn disable_clip_skips(&mut self) {
        self.spans.clear();
    }

    // Partial replay is only used after validating a balanced command stream.
    pub fn visit_region(&self, region: Rect, mut draw: impl FnMut(&Cmd)) {
        self.try_visit_region(region, |cmd| {
            draw(cmd);
            Some(())
        });
    }

    pub(super) fn try_visit_region<'a>(
        &'a self,
        region: Rect,
        mut draw: impl FnMut(&'a Cmd) -> Option<()>,
    ) -> Option<()> {
        debug_assert!(self.reusable);
        let mut i = 0;
        let mut clip = 0;
        while i < self.scene.commands.len() {
            if let Some(span) = self.spans.get(clip)
                && span.start == i
            {
                if span.coverage.intersect(region).is_zero_area() {
                    i = span.end;
                    clip = span.next;
                    continue;
                }
                clip += 1;
            }
            if self.bounds[i].is_none_or(|r| !r.intersect(region).is_zero_area()) {
                draw(&self.scene.commands[i])?;
            }
            i += 1;
        }
        Some(())
    }

    pub fn identical(&self, scene: &Scene, groups: &[Group]) -> bool {
        self.reusable
            && self.scene.commands.len() == scene.commands.len()
            && self.compare(scene, groups, |_, _, _| None).is_some()
    }

    // The recorder's spare scene can be two frames old. Compare markers
    // against submitted history independently, including on recorder misses.
    fn compare(
        &self,
        scene: &Scene,
        groups: &[Group],
        mut changed: impl FnMut(usize, &Cmd, &Cmd) -> Option<()>,
    ) -> Option<usize> {
        let a = &self.scene.commands;
        let b = &scene.commands;
        debug_assert_eq!(a.len(), b.len());
        let mut compare_range = |range: std::ops::Range<usize>| {
            for (offset, (old, new)) in a[range.clone()].iter().zip(&b[range.clone()]).enumerate() {
                if old != new {
                    changed(range.start + offset, old, new)?;
                }
            }
            Some(())
        };
        let mut cursor = 0;
        let mut skipped = 0;
        for range in Group::unchanged(&self.groups, groups) {
            compare_range(cursor..range.start)?;
            skipped += range.len();
            cursor = range.end;
        }
        compare_range(cursor..a.len())?;
        Some(skipped)
    }

    // Control commands outside matched groups still participate in comparison.
    pub fn recolor(
        &self,
        scene: &Scene,
        groups: &[Group],
        surface: Rect,
    ) -> Option<(Damage, usize)> {
        if !self.reusable || self.scene.commands.len() != scene.commands.len() {
            return None;
        }
        let mut regions = Vec::new();
        let skipped = self.compare(scene, groups, |i, old, new| {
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
            Some(())
        })?;
        Some((classify(regions, surface), skipped))
    }

    #[cfg(test)]
    fn damage(&self, previous: Option<&Self>, surface: Rect) -> Damage {
        self.damage_with_stats(previous, surface).0
    }

    pub fn damage_with_stats(&self, previous: Option<&Self>, surface: Rect) -> (Damage, usize) {
        let Some(old) = previous.filter(|p| p.reusable && self.reusable) else {
            return (Damage::Full, 0);
        };
        let a = &old.scene.commands;
        let b = &self.scene.commands;
        let mut regions = Vec::new();
        if a.len() == b.len() {
            let skipped = old.compare(&self.scene, &self.groups, |i, _, _| {
                merge(&mut regions, old.bounds[i]?);
                merge(&mut regions, self.bounds[i]?);
                Some(())
            });
            return match skipped {
                Some(count) => (classify(regions, surface), count),
                None => (Damage::Full, 0),
            };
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
                    let Some(r) = rect else {
                        return (Damage::Full, 0);
                    };
                    merge(&mut regions, *r);
                }
            }
        }
        (classify(regions, surface), 0)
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
pub(super) fn merge(regions: &mut Vec<Rect>, mut r: Rect) {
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

    #[test]
    fn cached_bounds_apply_the_same_coordinate_guards_as_fresh_bounds() {
        let mut scene = Scene::new();
        scene.fill(Fill::NonZero, Affine::IDENTITY, Color::BLACK, None, &SCREEN);
        let source = std::sync::Arc::new(scene);
        let mut old = Frame::new((*source).clone(), SCREEN);
        let mut group = Group::new(0, &source, kurbo::Vec2::ZERO);
        group.scroll_bounds.push(LocalBound::Fill(SCREEN));
        old.groups.push(group);
        for x in [12., 999_841., f64::INFINITY, f64::NAN] {
            let delta = kurbo::Vec2::new(x, 0.);
            let mut input = (*source).clone();
            let Cmd::Fill(f) = &mut input.commands[0] else {
                unreachable!()
            };
            f.transform = Affine::translate(delta);
            let fresh = Frame::new(input.clone(), SCREEN);
            let cached = Frame::new_reusing(
                input,
                vec![Group::new(0, &source, delta)],
                Some(&old),
                SCREEN,
            );
            assert_eq!(cached.reusable, x == 12.);
            assert_eq!(cached.reusable, fresh.reusable);
            assert_eq!(cached.bounds, fresh.bounds);
        }
    }

    #[test]
    fn rejected_cached_group_charges_its_elements_only_once() {
        let mut scene = Scene::new();
        let mut path = BezPath::new();
        path.move_to((0., 0.));
        for i in 0..MAX_ELEMENTS / 2 {
            path.line_to(((i % 100) as f64, 1.));
        }
        scene.fill(Fill::NonZero, Affine::IDENTITY, Color::BLACK, None, &path);
        scene.fill(Fill::NonZero, Affine::IDENTITY, Color::BLACK, None, &SCREEN);
        let source = std::sync::Arc::new(scene);
        let mut old = Frame::new((*source).clone(), SCREEN);
        assert!(old.reusable);
        let mut group = Group::new(0, &source, kurbo::Vec2::ZERO);
        // A mismatched second entry forces fallback after the large first path.
        group.scroll_bounds = vec![LocalBound::Fill(path.bounding_box()), LocalBound::Unbounded];
        old.groups.push(group);
        let frame = Frame::new_reusing(
            (*source).clone(),
            vec![Group::new(0, &source, kurbo::Vec2::ZERO)],
            Some(&old),
            SCREEN,
        );
        assert!(frame.reusable);
        assert_eq!(frame.bounds, old.bounds);
    }

    #[test]
    fn region_replay_skips_nested_clips_and_resumes_at_siblings() {
        let mut scene = Scene::new();
        scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &SCREEN);
        for x in [0., 50., 100.] {
            let rect = Rect::new(x, 0., x + 30., 30.);
            scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &rect);
            scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &SCREEN);
            scene.fill(Fill::NonZero, Affine::IDENTITY, Color::BLACK, None, &SCREEN);
            scene.pop_layer();
            scene.pop_layer();
        }
        scene.pop_layer();
        let frame = Frame::new(scene, SCREEN);
        assert!(frame.reusable);
        let mut replayed = Vec::new();
        frame.visit_region(Rect::new(60., 2., 65., 5.), |cmd| {
            replayed.push(cmd.clone())
        });
        let commands = &frame.scene.commands;
        assert_eq!(
            replayed,
            [&commands[..1], &commands[6..11], &commands[16..]].concat()
        );
        let mut changed = frame.scene.clone();
        changed.commands.remove(1);
        changed.commands.remove(4);
        assert_eq!(
            Frame::new(changed, SCREEN).damage(Some(&frame), SCREEN),
            Damage::Full
        );
    }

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
    fn compare_groups_against_linear_damage_across_edits_and_moves() {
        use std::sync::Arc;

        use kurbo::Vec2;
        let left = Arc::new(frame(&[(1., Color::BLACK), (3., Color::WHITE)]).scene);
        let right = Arc::new(frame(&[(90., Color::BLACK)]).scene);
        let replacement = Arc::new((*right).clone());
        let build = |groups: &[(&Arc<Scene>, f64)], color, clip_x| {
            let mut scene = Scene::new();
            let mut markers = Vec::new();
            scene.push_clip_layer(Fill::NonZero, Affine::translate((clip_x, 0.)), &SCREEN);
            for (source, x) in groups {
                let delta = Vec2::new(*x, 0.);
                markers.push(Group::new(scene.commands.len(), source, delta));
                scene.append_scene((***source).clone(), Affine::translate(delta));
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    color,
                    None,
                    &Rect::new(120., 4., 130., 10.),
                );
            }
            scene.pop_layer();
            let mut frame = Frame::new(scene, SCREEN);
            frame.groups = markers;
            frame
        };
        let both = [(&left, 0.), (&right, 0.)];
        let old = build(&both, Color::BLACK, 0.);
        let reference = Frame::new(old.scene.clone(), SCREEN);
        for (new, count) in [
            (build(&both, Color::BLACK, 0.), 3),
            (build(&both, Color::WHITE, 0.), 3),
            (
                build(&[(&left, 0.), (&replacement, 0.)], Color::BLACK, 0.),
                2,
            ),
            (build(&[(&left, 5.), (&right, 0.)], Color::BLACK, 0.), 1),
            (build(&[(&right, 0.), (&left, 0.)], Color::BLACK, 0.), 0),
            (build(&[(&left, 0.)], Color::BLACK, 0.), 0),
            (build(&both, Color::BLACK, 1.), 0),
        ] {
            assert_eq!(
                old.identical(&new.scene, &new.groups),
                old.scene.commands == new.scene.commands
            );
            let linear = Frame::new(new.scene.clone(), SCREEN);
            assert_eq!(
                new.damage_with_stats(Some(&old), SCREEN),
                (linear.damage(Some(&reference), SCREEN), count)
            );
            let fast = old.recolor(&new.scene, &new.groups, SCREEN);
            assert_eq!(
                fast,
                reference
                    .recolor(&new.scene, &[], SCREEN)
                    .map(|(damage, _)| (damage, count))
            );
        }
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
                a.recolor(&other.scene, &[], SCREEN),
                Some((other.damage(Some(&a), SCREEN), 0))
            );
        }
        assert!(
            a.recolor(&frame(&[(11., Color::BLACK)]).scene, &[], SCREEN)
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
        assert!(!shadow.identical(&shadow.scene, &[]));
        assert_eq!(shadow.damage(Some(&shadow), SCREEN), Damage::Full);
    }

    #[test]
    fn translated_coverage_matches_general_projection_and_rejects_invalid_inputs() {
        let local = Rect::new(-12.25, 3.5, 48.75, 29.125);
        for (dx, dy) in [
            (0., 0.),
            (10.5, -4.25),
            (-100., 200.),
            (500_000., -500_000.),
            (-500_000., 500_000.),
        ] {
            let tx = Affine::translate((dx, dy));
            // Keep the reference independent of both translation fast paths.
            let expected = pixel_bounds(tx.transform_rect_bbox(local)).intersect(SCREEN);
            assert_eq!(project_coverage(local, tx, SCREEN), Some(expected));
            assert_eq!(
                project_translated_coverage(local, tx, SCREEN),
                Some(expected)
            );
        }
        for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 999_952.] {
            assert_eq!(
                project_coverage(local, Affine::translate((x, 0.)), SCREEN),
                None
            );
        }
        let scaled = Affine::scale(2.);
        assert_eq!(
            project_coverage(local, scaled, SCREEN),
            Some(pixel_bounds(scaled.transform_rect_bbox(local)).intersect(SCREEN))
        );
        for bad in [
            Affine::translate((500_001., 0.)),
            Affine::translate((0., -500_001.)),
            Affine::translate((f64::NAN, 0.)),
            Affine::translate((0., f64::INFINITY)),
            Affine::translate((f64::NEG_INFINITY, 0.)),
            Affine::scale(2.),
            Affine::rotate(0.5),
            Affine::skew(0.25, 0.),
        ] {
            assert_eq!(
                project_translated_coverage(local, bad, SCREEN),
                None,
                "expected None for {bad:?}"
            );
        }
    }
}
