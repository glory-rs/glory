//! Prove that the pixels in a rectangular scrollport translate together.
//! Never infer a scroll from a few matching bounds.
use anyrender::recording::RenderCommand as Cmd;
use anyrender::{Paint, Scene};
use kurbo::{Affine, Rect, Shape, Vec2};

use super::damage::{Frame, MAX_COMMANDS, merge, project_translated_coverage};
use super::record::Group;
use super::wgpu;

#[derive(Default)]
pub(super) struct ScrollScratch {
    clips: Vec<Rect>,
    fixed: Vec<(Rect, bool)>,
    regions: Vec<Rect>,
    output: Vec<Rect>,
    bounds: Vec<Option<Rect>>,
    reuse_pairs: Vec<(usize, usize)>,
}

impl ScrollScratch {
    // The encoder borrows the damage list until submission. Keep it separate
    // from the temporary regions used to estimate the cost of scrolling.
    pub(super) fn exposed(&mut self, rect: Rect) -> Vec<Rect> {
        self.output.clear();
        self.output.push(rect);
        std::mem::take(&mut self.output)
    }

    pub(super) fn recycle_output(&mut self, mut output: Vec<Rect>) {
        output.clear();
        self.output = output;
    }

    fn clear_bounded(&mut self) {
        self.clips.clear();
        self.fixed.clear();
        self.regions.clear();
        self.output.clear();
        self.bounds.clear();
        if self.bounds.capacity() > MAX_COMMANDS {
            self.bounds = Vec::new();
        }
        self.reuse_pairs.clear();
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Scroll {
    port: Rect,
    delta: Vec2,
    pub exposed: Rect,
}

pub(super) fn rectangle(path: &kurbo::BezPath, tx: Affine) -> Option<Rect> {
    if tx != Affine::translate(tx.translation()) {
        return None;
    }
    // Filling implicitly closes Apace's four-point rectangle.
    let (p0, p1, p2, p3) = match path.elements() {
        [
            kurbo::PathEl::MoveTo(p0),
            kurbo::PathEl::LineTo(p1),
            kurbo::PathEl::LineTo(p2),
            kurbo::PathEl::LineTo(p3),
        ]
        | [
            kurbo::PathEl::MoveTo(p0),
            kurbo::PathEl::LineTo(p1),
            kurbo::PathEl::LineTo(p2),
            kurbo::PathEl::LineTo(p3),
            kurbo::PathEl::ClosePath,
        ] => (*p0, *p1, *p2, *p3),
        _ => return None,
    };
    if p0.x > p2.x
        || p0.y > p2.y
        || p1 != kurbo::Point::new(p2.x, p0.y)
        || p3 != kurbo::Point::new(p0.x, p2.y)
    {
        return None;
    }
    let r = Rect::new(p0.x, p0.y, p2.x, p2.y) + tx.translation();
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

fn stationary(
    command: &Cmd,
    bound: Option<Rect>,
    clips: &mut Vec<Rect>,
    fixed: &mut Vec<(Rect, bool)>,
) -> Option<()> {
    let port = *clips.last()?;
    match command {
        Cmd::PushClipLayer(c) => clips.push(port.intersect(rectangle(&c.clip, c.transform)?)),
        Cmd::PopLayer => {
            clips.pop()?;
        }
        Cmd::Fill(f)
            if matches!(f.brush, Paint::Solid(_))
                && rectangle(&f.shape, f.transform).is_some_and(|r| r.intersect(port) == port) =>
        {
            // A uniform backdrop is invariant only within its clip.
            fixed.push((port, true));
        }
        _ => fixed.push((bound?, false)),
    }

    Some(())
}

// Restrict cached translations to exact fixed-point coordinates. Together
// with the limit on group offsets this keeps additions and pixel rounding
// exact, and stays inside the regular coverage coordinate guard.
fn exact(x: f64) -> bool {
    x.abs() <= 250_000. && (x * 65536.).fract() == 0.
}

fn original_bounds(command: &Cmd) -> Option<Option<Rect>> {
    let tx = match command {
        Cmd::Fill(f) if matches!(f.brush, Paint::Solid(_)) => f.transform,
        Cmd::GlyphRun(g) if matches!(g.brush, Paint::Solid(_)) => g.transform,
        _ => return None,
    };
    let t = tx.translation();
    if tx != Affine::translate(t) || !exact(t.x) || !exact(t.y) {
        return None;
    }
    let Cmd::Fill(fill) = command else {
        return Some(None);
    };
    if !fill.shape.is_finite() {
        return None;
    }
    let r = fill.shape.bounding_box();
    if ![r.x0, r.y0, r.x1, r.y1]
        .into_iter()
        .all(|v| v.abs() <= 250_000.)
    {
        return None;
    }
    // Curves can have fractional extrema very close to an integer.
    // Preserve the original local box and round only after translation.
    Some(Some(r))
}

fn vertical_delta(prior: &Group, group: &Group) -> Option<Vec2> {
    let delta = group.delta - prior.delta;
    (delta.x == 0.
        && delta.y != 0.
        && [prior.delta, group.delta]
            .into_iter()
            .all(|v| v.round() == v && exact(v.x) && exact(v.y)))
    .then_some(delta)
}

// A deletion affects the place where the old pixels will land, not the
// old screen position. Include both sides of replacements; replay the whole
// stack in each merged region so overlapping translucent draws remain correct.
fn repair_gap(
    (before, old): (&[Cmd], &[Option<Rect>]),
    (after, new): (&mut [Cmd], &[Option<Rect>]),
    port: Rect,
    delta: Vec2,
    regions: &mut Vec<Rect>,
) -> Option<()> {
    let solid = |cmd: &Cmd| matches!(cmd, Cmd::Fill(f) if matches!(f.brush, Paint::Solid(_)));
    if !before.iter().all(solid) || !after.iter().all(solid) {
        return None;
    }
    for i in 0..before.len().max(after.len()) {
        if let (Some(a), Some(b)) = (before.get(i), after.get_mut(i))
            && moved(a, b) == Some(delta)
        {
            continue;
        }
        if let Some(r) = old.get(i) {
            merge(
                regions,
                (r.as_ref()?.intersect(port) + delta).intersect(port),
            );
        }
        if let Some(r) = new.get(i) {
            merge(regions, r.as_ref()?.intersect(port));
        }
    }
    Some(())
}

impl Scroll {
    // Try this after recolor fails. Only an unchanged command topology can
    // reuse span indices and element budgets. All stationary gaps (including
    // enclosing clips) are checked against the last submitted frame.
    #[cfg(test)]
    pub fn grouped(
        old: &mut Frame,
        input: &Scene,
        groups: &mut [Group],
        surface: Rect,
    ) -> Option<(Self, usize)> {
        Self::grouped_with(old, input, groups, surface, &mut ScrollScratch::default())
    }

    pub fn grouped_with(
        old: &mut Frame,
        input: &Scene,
        groups: &mut [Group],
        surface: Rect,
        scratch: &mut ScrollScratch,
    ) -> Option<(Self, usize)> {
        if !old.reusable
            || groups.is_empty()
            || groups.len() != old.groups.len()
            || old.scene.commands.len() != input.commands.len()
        {
            return None;
        }
        // Reject replacements, reordering and stationary-only input before
        // allocating scratch bounds or checking any paths.
        let mut moved_groups = 0;
        for (prior, group) in old.groups.iter().zip(groups.iter()) {
            if prior.start != group.start
                || prior.end != group.end
                || !prior.source.ptr_eq(&group.source)
            {
                return None;
            }
            if prior.delta != group.delta {
                moved_groups += 1;
            }
        }
        if moved_groups == 0 {
            return None;
        }
        scratch.clear_bounded();
        let mut cursor = 0;
        scratch.clips.push(surface);
        let mut motion = None;
        let mut count = 0;
        let mut enough_damage = false;
        scratch.bounds.reserve_exact(old.bounds.len());
        let clips = &mut scratch.clips;
        let fixed = &mut scratch.fixed;
        let regions = &mut scratch.regions;
        let bounds = &mut scratch.bounds;
        let mut gap = |range: std::ops::Range<usize>, clips: &mut Vec<Rect>| {
            for i in range {
                let cmd = &input.commands[i];
                if *cmd != old.scene.commands[i] {
                    return None;
                }
                stationary(cmd, old.bounds[i], clips, fixed)?;
            }
            Some(())
        };
        for (index, group) in groups.iter_mut().enumerate() {
            let prior = &old.groups[index];
            if group.delta == prior.delta {
                continue;
            }
            let delta = vertical_delta(prior, group)?;
            gap(cursor..group.start, clips)?;
            let port = *clips.last()?;
            if motion.is_some_and(|m| m != (port, delta)) {
                return None;
            }
            motion = Some((port, delta));
            let clip = old.enclosing_clip(group.start);
            let local_bounds = if prior.scroll_bounds.is_empty() {
                let source = group.source.upgrade()?;
                group.scroll_bounds = source
                    .commands
                    .iter()
                    .map(original_bounds)
                    .collect::<Option<Vec<_>>>()?;
                &group.scroll_bounds
            } else {
                &prior.scroll_bounds
            };
            bounds.extend_from_slice(&old.bounds[cursor..group.start]);
            for ((local, before), command) in local_bounds
                .iter()
                .zip(&old.bounds[group.start..group.end])
                .zip(&input.commands[group.start..group.end])
            {
                let after = match local {
                    Some(rect) => {
                        let Cmd::Fill(f) = command else { return None };
                        let r = project_translated_coverage(*rect, f.transform, surface)?;
                        Some(clip.map_or(r, |c| r.intersect(c)))
                    }
                    None => clip,
                };
                if !enough_damage {
                    if let (Some(a), Some(b)) = (*before, after) {
                        merge(regions, a);
                        merge(regions, b);
                    } else {
                        enough_damage = true;
                    }
                }
                bounds.push(after);
            }
            cursor = group.end;
            count += group.end - group.start;
            // Merging cannot reduce coverage. Once the normal scroll
            // threshold is met, only project the remaining bounds.
            enough_damage |= Self::worth_copying(regions.iter().map(Rect::area).sum(), surface);
        }
        let motion = motion?;
        gap(cursor..input.commands.len(), clips)?;
        if !enough_damage {
            return None;
        }
        let scroll = Self::finish(motion, count, fixed, surface)?;
        bounds.extend_from_slice(&old.bounds[cursor..]);
        // A rejected candidate must leave every visible bound intact.
        for (prior, group) in old.groups.iter_mut().zip(groups) {
            if group.scroll_bounds.is_empty() {
                group.scroll_bounds = std::mem::take(&mut prior.scroll_bounds);
            }
        }
        std::mem::swap(&mut old.bounds, bounds);
        Some((scroll, moved_groups))
    }

    // A visible row can enter or leave, or a local edit can replace a list.
    // Use the freshly validated frame (including its new clip spans). Only
    // keep pixels justified by an ordered subsequence of translated lists.
    #[cfg(test)]
    pub fn repair(
        old: &mut Frame,
        new: &mut Frame,
        surface: Rect,
        measure_damage: impl FnOnce(&Frame, &Frame) -> u64,
    ) -> Option<(Self, usize, Vec<Rect>)> {
        Self::repair_with(
            old,
            new,
            surface,
            &mut ScrollScratch::default(),
            measure_damage,
        )
    }

    pub fn repair_with(
        old: &mut Frame,
        new: &mut Frame,
        surface: Rect,
        scratch: &mut ScrollScratch,
        measure_damage: impl FnOnce(&Frame, &Frame) -> u64,
    ) -> Option<(Self, usize, Vec<Rect>)> {
        if !old.reusable || !new.reusable {
            return None;
        }
        let start = old.groups.first()?.start;
        let end = old.groups.last()?.end;
        let next_end = new.groups.last()?.end;
        let a = &old.scene.commands;
        let b = &mut new.scene.commands;
        if start != new.groups.first()?.start
            || a[..start] != b[..start]
            || a[end..] != b[next_end..]
        {
            return None;
        }
        scratch.clear_bounded();
        scratch.clips.push(surface);
        for (cmd, &bound) in a[..start].iter().zip(&old.bounds[..start]) {
            stationary(cmd, bound, &mut scratch.clips, &mut scratch.fixed)?;
        }
        let port = *scratch.clips.last()?;
        for (cmd, &bound) in a[end..].iter().zip(&old.bounds[end..]) {
            stationary(cmd, bound, &mut scratch.clips, &mut scratch.fixed)?;
        }

        // Marker lists are capped at 64. Never match a prior list twice.
        // Between anchors, compare actual draws to localize a change within
        // a rebuilt row. No control commands may occur inside this run.
        let mut old_cursor = 0usize;
        let mut prev = start;
        let mut next = start;
        let mut motion = None;
        let mut matched = 0;
        let mut count = 0;
        let regions = &mut scratch.output;
        let moved_regions = &mut scratch.regions;
        let mut enough_damage = false;
        let reuse_pairs = &mut scratch.reuse_pairs;
        for (new_idx, group) in new.groups.iter_mut().enumerate() {
            let Some(rel) = old.groups[old_cursor..]
                .iter()
                .position(|g| g.source.ptr_eq(&group.source))
            else {
                continue;
            };
            let old_idx = old_cursor + rel;
            let prior = &old.groups[old_idx];
            let len = group.end - group.start;
            if prior.end - prior.start != len {
                return None;
            }
            old_cursor = old_idx + 1;
            let delta = vertical_delta(prior, group)?;
            if motion.is_some_and(|d| d != delta) {
                return None;
            }
            motion = Some(delta);
            repair_gap(
                (&a[prev..prior.start], &old.bounds[prev..prior.start]),
                (&mut b[next..group.start], &new.bounds[next..group.start]),
                port,
                delta,
                regions,
            )?;
            if prior.scroll_bounds.len() == len {
                reuse_pairs.push((old_idx, new_idx));
            } else {
                for (before, after) in a[prior.start..prior.end]
                    .iter()
                    .zip(&mut b[group.start..group.end])
                {
                    if moved(before, after)? != delta {
                        return None;
                    }
                }
                if let Some(source) = group.source.upgrade()
                    && let Some(cached) = source
                        .commands
                        .iter()
                        .map(original_bounds)
                        .collect::<Option<Vec<_>>>()
                    && cached.len() == len
                {
                    group.scroll_bounds = cached;
                }
            }
            if !enough_damage {
                for (before, after) in old.bounds[prior.start..prior.end]
                    .iter()
                    .zip(&new.bounds[group.start..group.end])
                {
                    if let (Some(r0), Some(r1)) = (*before, *after) {
                        merge(moved_regions, r0);
                        merge(moved_regions, r1);
                    } else {
                        enough_damage = true;
                        break;
                    }
                }
                enough_damage |=
                    Self::worth_copying(moved_regions.iter().map(Rect::area).sum(), surface);
            }
            matched += 1;
            count += len;
            prev = prior.end;
            next = group.end;
        }
        let delta = motion?;
        let scroll = Self::finish((port, delta), count, &scratch.fixed, surface)?;
        repair_gap(
            (&a[prev..end], &old.bounds[prev..end]),
            (&mut b[next..next_end], &new.bounds[next..next_end]),
            port,
            delta,
            regions,
        )?;
        merge(regions, scroll.exposed);
        let area = regions.iter().map(Rect::area).sum::<f64>();
        if area > port.area() * 0.4 {
            return None;
        }
        // A small set of anchors can still accompany large insertions or
        // deletions. Measure those once, after all structural checks pass.
        if !enough_damage {
            let pixels = measure_damage(old, new) as f64;
            if !Self::worth_copying(pixels, surface) || area >= pixels {
                return None;
            }
        }
        // Only move cached scroll_bounds after the repair candidate is accepted.
        for (old_idx, new_idx) in reuse_pairs.drain(..) {
            new.groups[new_idx].scroll_bounds =
                std::mem::take(&mut old.groups[old_idx].scroll_bounds);
        }
        Some((scroll, matched, std::mem::take(regions)))
    }

    pub fn worth_copying(area: f64, surface: Rect) -> bool {
        area >= surface.area() * 0.15
    }

    #[cfg(test)]
    pub fn detect(old: &Frame, new: &mut Frame, surface: Rect) -> Option<Self> {
        Self::detect_with(old, new, surface, &mut ScrollScratch::default())
    }

    pub fn detect_with(
        old: &Frame,
        new: &mut Frame,
        surface: Rect,
        scratch: &mut ScrollScratch,
    ) -> Option<Self> {
        if !old.reusable || !new.reusable || old.scene.commands.len() != new.scene.commands.len() {
            return None;
        }
        scratch.clear_bounded();
        scratch.clips.push(surface);
        let mut motion = None;
        let mut count = 0;
        for (i, (a, b)) in old
            .scene
            .commands
            .iter()
            .zip(&mut new.scene.commands)
            .enumerate()
        {
            let port = *scratch.clips.last()?;
            if a == b {
                stationary(a, new.bounds[i], &mut scratch.clips, &mut scratch.fixed)?;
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
        Self::finish(motion?, count, &scratch.fixed, surface)
    }

    fn finish(
        (port, delta): (Rect, Vec2),
        count: usize,
        fixed: &[(Rect, bool)],
        surface: Rect,
    ) -> Option<Self> {
        if count < 4
            || !Self::worth_copying(port.area(), surface)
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
