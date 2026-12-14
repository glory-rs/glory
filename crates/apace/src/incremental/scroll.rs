//! Prove that the pixels in a rectangular scrollport translate together.
//! Never infer a scroll from a few matching bounds.
use anyrender::recording::RenderCommand as Cmd;
use anyrender::{Paint, Scene};
use kurbo::{Affine, Rect, Shape, Vec2};

use super::damage::{Frame, MAX_COMMANDS, coverage, merge, project_translated_coverage};
use super::record::{Group, LocalBound};
use super::wgpu;

#[derive(Default)]
pub(super) struct ScrollScratch {
    clips: Vec<Rect>,
    fixed: Vec<(Rect, bool)>,
    regions: Vec<Rect>,
    output: Vec<Rect>,
    bounds: Vec<Option<Rect>>,
    reuse_pairs: Vec<(usize, usize)>,
    group_clips: Vec<Rect>,
    span_updates: Vec<(usize, Rect)>,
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
        self.group_clips.clear();
        self.span_updates.clear();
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
        (Cmd::PushClipLayer(a), Cmd::PushClipLayer(b)) => (a.transform, &mut b.transform),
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
        Cmd::PushClipLayer(c) => c.transform = saved,
        Cmd::GlyphRun(g) => g.transform = saved,
        _ => unreachable!(),
    }
    equal.then_some(delta)
}

// Horizontal shifts can change the rasterizer's row coverage rounding for
// curved edges. Only translate plain rectangles horizontally.
fn horizontal_safe(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Fill(f) => rectangle(&f.shape, f.transform).is_some(),
        Cmd::PushClipLayer(c) => rectangle(&c.clip, c.transform).is_some(),
        _ => false,
    }
}

// Length of one balanced top-level draw or PushClipLayer..PopLayer subtree.
fn unit_len(cmds: &[Cmd]) -> Option<usize> {
    match cmds.first()? {
        Cmd::PushClipLayer(_) => {
            let mut depth = 1usize;
            for (idx, cmd) in cmds[1..].iter().enumerate() {
                match cmd {
                    Cmd::PushClipLayer(_) => depth += 1,
                    Cmd::PopLayer => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(idx + 2);
                        }
                    }
                    Cmd::PushLayer(_) => return None,
                    _ => {}
                }
            }
            None
        }
        Cmd::PopLayer | Cmd::PushLayer(_) => None,
        _ => Some(1),
    }
}

fn tail_unit_len(cmds: &[Cmd]) -> Option<usize> {
    match cmds.last()? {
        Cmd::PopLayer => {
            let mut depth = 1usize;
            for (rev_idx, cmd) in cmds[..cmds.len() - 1].iter().rev().enumerate() {
                match cmd {
                    Cmd::PopLayer => depth += 1,
                    Cmd::PushClipLayer(_) => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(rev_idx + 2);
                        }
                    }
                    Cmd::PushLayer(_) => return None,
                    _ => {}
                }
            }
            None
        }
        Cmd::PushClipLayer(_) | Cmd::PushLayer(_) => None,
        _ => Some(1),
    }
}

// Check that two balanced command slices translate by the same delta.
fn slice_moved(before: &[Cmd], after: &mut [Cmd], expected: Option<Vec2>) -> Option<Vec2> {
    if before.is_empty() || before.len() != after.len() {
        return None;
    }
    let mut motion = expected;
    let mut depth = 0usize;
    for (a, b) in before.iter().zip(after.iter_mut()) {
        if depth > 0 && matches!((a, &*b), (Cmd::PopLayer, Cmd::PopLayer)) {
            depth -= 1;
            continue;
        }
        let delta = moved(a, b)?;
        if delta.x != 0. && !horizontal_safe(a) {
            return None;
        }
        if motion.is_some_and(|m| m != delta) {
            return None;
        }
        motion = Some(delta);
        if matches!(a, Cmd::PushClipLayer(_)) {
            depth += 1;
        }
    }
    (depth == 0).then_some(motion?)
}

fn unit_damage_rect(cmds: &[Cmd], bounds: &[Option<Rect>], port: Rect) -> Option<Rect> {
    if cmds.len() == 1 {
        let Cmd::Fill(f) = &cmds[0] else {
            return None;
        };
        if !matches!(f.brush, Paint::Solid(_)) {
            return None;
        }
        return bounds.first()?.map(|r| r.intersect(port));
    }
    let Cmd::PushClipLayer(c) = &cmds[0] else {
        return None;
    };
    coverage(&c.clip, c.transform, port)
}

fn stationary(
    command: &Cmd,
    bound: Option<Rect>,
    clips: &mut Vec<Rect>,
    fixed: &mut Vec<(Rect, bool)>,
    allow_backdrop: bool,
) -> Option<()> {
    let port = *clips.last()?;
    match command {
        Cmd::PushClipLayer(c) => clips.push(port.intersect(rectangle(&c.clip, c.transform)?)),
        Cmd::PopLayer => {
            clips.pop()?;
        }
        Cmd::Fill(f)
            if allow_backdrop
                && matches!(f.brush, Paint::Solid(_))
                && let Some(r) = rectangle(&f.shape, f.transform) =>
        {
            // A uniform solid backdrop behind the scrollport is invariant
            // whenever its clipped coverage fills the final scrollport.
            fixed.push((r.intersect(port), true));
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

fn local_shape_box(path: &kurbo::BezPath) -> Option<Rect> {
    if !path.is_finite() {
        return None;
    }
    let r = path.bounding_box();
    ([r.x0, r.y0, r.x1, r.y1]
        .into_iter()
        .all(|v| v.abs() <= 250_000.))
    .then_some(r)
}

fn original_bounds(command: &Cmd) -> Option<LocalBound> {
    if matches!(command, Cmd::PopLayer) {
        return Some(LocalBound::Pop);
    }
    let tx = match command {
        Cmd::Fill(f) if matches!(f.brush, Paint::Solid(_)) => f.transform,
        Cmd::PushClipLayer(c) => c.transform,
        Cmd::GlyphRun(g) if matches!(g.brush, Paint::Solid(_)) => g.transform,
        _ => return None,
    };
    let t = tx.translation();
    if tx != Affine::translate(t) || !exact(t.x) || !exact(t.y) {
        return None;
    }
    // Curves can have fractional extrema very close to an integer.
    // Preserve the original local box and round only after translation.
    match command {
        Cmd::Fill(f) => local_shape_box(&f.shape).map(LocalBound::Fill),
        Cmd::PushClipLayer(c) => local_shape_box(&c.clip).map(LocalBound::Clip),
        Cmd::GlyphRun(_) => Some(LocalBound::Unbounded),
        _ => None,
    }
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
    // Strip unchanged translated prefix and suffix units first so shifted
    // tails, sibling glyph runs, and balanced clipped rows need zero repair.
    let mut b_start = 0;
    let mut b_end = before.len();
    let mut a_start = 0;
    let mut a_end = after.len();
    while b_start < b_end && a_start < a_end {
        let ub = unit_len(&before[b_start..b_end])?;
        let ua = unit_len(&after[a_start..a_end])?;
        if ub != ua
            || slice_moved(
                &before[b_start..b_start + ub],
                &mut after[a_start..a_start + ua],
                Some(delta),
            ) != Some(delta)
        {
            break;
        }
        b_start += ub;
        a_start += ua;
    }
    while b_end > b_start && a_end > a_start {
        let ub = tail_unit_len(&before[b_start..b_end])?;
        let ua = tail_unit_len(&after[a_start..a_end])?;
        if ub != ua
            || slice_moved(
                &before[b_end - ub..b_end],
                &mut after[a_end - ua..a_end],
                Some(delta),
            ) != Some(delta)
        {
            break;
        }
        b_end -= ub;
        a_end -= ua;
    }
    let before = &before[b_start..b_end];
    let old = &old[b_start..b_end];
    let after = &mut after[a_start..a_end];
    let new = &new[a_start..a_end];
    let mut bi = 0usize;
    let mut ai = 0usize;
    while bi < before.len() || ai < after.len() {
        let ub = (bi < before.len())
            .then(|| unit_len(&before[bi..]))
            .flatten();
        let ua = (ai < after.len()).then(|| unit_len(&after[ai..])).flatten();
        if bi < before.len() && ub.is_none() || ai < after.len() && ua.is_none() {
            return None;
        }
        if let (Some(lb), Some(la)) = (ub, ua) {
            if lb == la
                && slice_moved(&before[bi..bi + lb], &mut after[ai..ai + la], Some(delta))
                    == Some(delta)
            {
                bi += lb;
                ai += la;
                continue;
            }
            // Bounded lookahead resyncs unchanged middle rows when a boundary
            // deletion or insertion coincides with an interior edit.
            let mut scan = bi + lb;
            let mut take_before_only = false;
            for _ in 0..4 {
                let Some(step) = (scan < before.len())
                    .then(|| unit_len(&before[scan..]))
                    .flatten()
                else {
                    break;
                };
                if step == la
                    && slice_moved(
                        &before[scan..scan + step],
                        &mut after[ai..ai + la],
                        Some(delta),
                    ) == Some(delta)
                {
                    take_before_only = true;
                    break;
                }
                scan += step;
            }
            if take_before_only {
                let r = unit_damage_rect(&before[bi..bi + lb], &old[bi..bi + lb], port)?;
                merge(regions, (r + delta).intersect(port));
                bi += lb;
                continue;
            }
            let mut scan = ai + la;
            let mut take_after_only = false;
            for _ in 0..4 {
                let Some(step) = (scan < after.len())
                    .then(|| unit_len(&after[scan..]))
                    .flatten()
                else {
                    break;
                };
                if lb == step
                    && slice_moved(
                        &before[bi..bi + lb],
                        &mut after[scan..scan + step],
                        Some(delta),
                    ) == Some(delta)
                {
                    take_after_only = true;
                    break;
                }
                scan += step;
            }
            if take_after_only {
                let r = unit_damage_rect(&after[ai..ai + la], &new[ai..ai + la], port)?;
                merge(regions, r);
                ai += la;
                continue;
            }
        }
        if let Some(lb) = ub {
            let r = unit_damage_rect(&before[bi..bi + lb], &old[bi..bi + lb], port)?;
            merge(regions, (r + delta).intersect(port));
            bi += lb;
        }
        if let Some(la) = ua {
            let r = unit_damage_rect(&after[ai..ai + la], &new[ai..ai + la], port)?;
            merge(regions, r);
            ai += la;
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
        let mut span_cursor = 0usize;
        scratch.clips.push(surface);
        let mut motion = None;
        let mut count = 0;
        let mut enough_damage = false;
        scratch.bounds.reserve_exact(old.bounds.len());
        let clips = &mut scratch.clips;
        let fixed = &mut scratch.fixed;
        let regions = &mut scratch.regions;
        let bounds = &mut scratch.bounds;
        let group_clips = &mut scratch.group_clips;
        let span_updates = &mut scratch.span_updates;
        let mut gap =
            |range: std::ops::Range<usize>, clips: &mut Vec<Rect>, allow_backdrop: bool| {
                for i in range {
                    let cmd = &input.commands[i];
                    if *cmd != old.scene.commands[i] {
                        return None;
                    }
                    stationary(cmd, old.bounds[i], clips, fixed, allow_backdrop)?;
                }
                Some(())
            };
        for (index, group) in groups.iter_mut().enumerate() {
            let prior = &old.groups[index];
            if group.delta == prior.delta {
                continue;
            }
            let delta = vertical_delta(prior, group)?;
            gap(cursor..group.start, clips, motion.is_none())?;
            let port = *clips.last()?;
            if motion.is_some_and(|m| m != (port, delta)) {
                return None;
            }
            motion = Some((port, delta));
            let outer_clip = old.enclosing_clip(group.start);
            group_clips.clear();
            while span_cursor < old.spans.len() && old.spans[span_cursor].start < group.start {
                span_cursor += 1;
            }
            let local_bounds = if prior.scroll_bounds.is_empty() {
                let source = group.source.upgrade()?;
                let mut clip_depth = 0usize;
                let mut parsed = Vec::with_capacity(source.commands.len());
                for cmd in &source.commands {
                    let b = original_bounds(cmd)?;
                    match b {
                        LocalBound::Clip(_) => clip_depth += 1,
                        LocalBound::Pop => {
                            if clip_depth == 0 {
                                return None;
                            }
                            clip_depth -= 1;
                        }
                        _ => {}
                    }
                    parsed.push(b);
                }
                if clip_depth != 0 {
                    return None;
                }
                group.scroll_bounds = parsed;
                &group.scroll_bounds
            } else {
                &prior.scroll_bounds
            };
            bounds.extend_from_slice(&old.bounds[cursor..group.start]);
            for (offset, ((local, before), command)) in local_bounds
                .iter()
                .zip(&old.bounds[group.start..group.end])
                .zip(&input.commands[group.start..group.end])
                .enumerate()
            {
                let cmd_idx = group.start + offset;
                let active_clip = group_clips.last().copied().or(outer_clip);
                let after = match *local {
                    LocalBound::Fill(rect) => {
                        let Cmd::Fill(f) = command else { return None };
                        let r = project_translated_coverage(rect, f.transform, surface)?;
                        let cov = Some(active_clip.map_or(r, |c| r.intersect(c)));
                        if !enough_damage {
                            if let (Some(a), Some(b)) = (*before, cov) {
                                merge(regions, a);
                                merge(regions, b);
                            } else {
                                enough_damage = true;
                            }
                        }
                        cov
                    }
                    LocalBound::Clip(rect) => {
                        let Cmd::PushClipLayer(c) = command else {
                            return None;
                        };
                        if old.spans.get(span_cursor).map(|s| s.start) != Some(cmd_idx) {
                            return None;
                        }
                        let r = project_translated_coverage(rect, c.transform, surface)?;
                        let cov = active_clip.map_or(r, |c| r.intersect(c));
                        span_updates.push((span_cursor, cov));
                        span_cursor += 1;
                        group_clips.push(cov);
                        enough_damage = true;
                        None
                    }
                    LocalBound::Pop => {
                        if !matches!(command, Cmd::PopLayer) {
                            return None;
                        }
                        group_clips.pop()?;
                        None
                    }
                    LocalBound::Unbounded => {
                        if !matches!(command, Cmd::GlyphRun(_)) {
                            return None;
                        }
                        if !enough_damage {
                            if let (Some(a), Some(b)) = (*before, active_clip) {
                                merge(regions, a);
                                merge(regions, b);
                            } else {
                                enough_damage = true;
                            }
                        }
                        active_clip
                    }
                };
                bounds.push(after);
            }
            if !group_clips.is_empty() {
                return None;
            }
            cursor = group.end;
            count += group.end - group.start;
            // Merging cannot reduce coverage. Once the normal scroll
            // threshold is met, only project the remaining bounds.
            enough_damage |= Self::worth_copying(regions.iter().map(Rect::area).sum(), surface);
        }
        let motion = motion?;
        gap(cursor..input.commands.len(), clips, false)?;
        if !enough_damage {
            return None;
        }
        let scroll = Self::finish(motion, count, fixed, surface)?;
        bounds.extend_from_slice(&old.bounds[cursor..]);
        // A rejected candidate must leave every visible bound and span intact.
        for (prior, group) in old.groups.iter_mut().zip(groups) {
            if group.scroll_bounds.is_empty() {
                group.scroll_bounds = std::mem::take(&mut prior.scroll_bounds);
            }
        }
        for &(idx, cov) in &*span_updates {
            old.spans[idx].coverage = cov;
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
            stationary(cmd, bound, &mut scratch.clips, &mut scratch.fixed, true)?;
        }
        let port = *scratch.clips.last()?;
        for (cmd, &bound) in a[end..].iter().zip(&old.bounds[end..]) {
            stationary(cmd, bound, &mut scratch.clips, &mut scratch.fixed, false)?;
        }

        // Marker lists are capped at 64. Never match a prior list twice.
        // Between anchors, compare actual draws and balanced clipped subtrees.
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
                slice_moved(
                    &a[prior.start..prior.end],
                    &mut b[group.start..group.end],
                    Some(delta),
                )?;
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
                for ((before, after), cmd) in old.bounds[prior.start..prior.end]
                    .iter()
                    .zip(&new.bounds[group.start..group.end])
                    .zip(&a[prior.start..prior.end])
                {
                    if matches!(cmd, Cmd::PopLayer) {
                        continue;
                    }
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
        let mut moving_clip_depth = 0usize;
        for (i, (a, b)) in old
            .scene
            .commands
            .iter()
            .zip(&mut new.scene.commands)
            .enumerate()
        {
            let port = *scratch.clips.last()?;
            if moving_clip_depth > 0 {
                if matches!((a, &*b), (Cmd::PopLayer, Cmd::PopLayer)) {
                    moving_clip_depth -= 1;
                    count += 1;
                    continue;
                }
                let delta = moved(a, b)?;
                if delta.x != 0. && !horizontal_safe(a) {
                    return None;
                }
                if motion.is_some_and(|m| m != (port, delta)) {
                    return None;
                }
                if matches!(a, Cmd::PushClipLayer(_)) {
                    moving_clip_depth += 1;
                }
                count += 1;
            } else if a == b {
                stationary(
                    a,
                    new.bounds[i],
                    &mut scratch.clips,
                    &mut scratch.fixed,
                    motion.is_none(),
                )?;
            } else {
                let delta = moved(a, b)?;
                if delta.x != 0. && !horizontal_safe(a) {
                    return None;
                }
                if motion.is_some_and(|m| m != (port, delta)) {
                    return None;
                }
                motion = Some((port, delta));
                if matches!(a, Cmd::PushClipLayer(_)) {
                    moving_clip_depth = 1;
                }
                count += 1;
            }
        }
        if moving_clip_depth != 0 {
            return None;
        }
        Self::finish(motion?, count, &scratch.fixed, surface)
    }

    pub fn detect_or_repair_with(
        old: &Frame,
        new: &mut Frame,
        surface: Rect,
        damage_pixels: u64,
        scratch: &mut ScrollScratch,
    ) -> Option<(Self, Vec<Rect>)> {
        if let Some(scroll) = Self::detect_with(old, new, surface, scratch) {
            let regions = scratch.exposed(scroll.exposed);
            return Some((scroll, regions));
        }
        Self::detect_boundary_with(old, new, surface, damage_pixels, scratch)
    }

    fn detect_boundary_with(
        old: &Frame,
        new: &mut Frame,
        surface: Rect,
        damage_pixels: u64,
        scratch: &mut ScrollScratch,
    ) -> Option<(Self, Vec<Rect>)> {
        if !old.reusable || !new.reusable {
            return None;
        }
        let a = &old.scene.commands;
        let b = &mut new.scene.commands;
        scratch.clear_bounded();
        scratch.clips.push(surface);
        let mut start = 0usize;
        while start < a.len() && start < b.len() && a[start] == b[start] {
            stationary(
                &a[start],
                new.bounds[start],
                &mut scratch.clips,
                &mut scratch.fixed,
                true,
            )?;
            start += 1;
        }
        let port = *scratch.clips.last()?;
        let (end_a, end_b) = if let Some(old_span) = old
            .spans
            .iter()
            .rev()
            .find(|s| s.start < start && start < s.end)
        {
            let new_span = new.spans.iter().find(|s| s.start == old_span.start)?;
            let ea = old_span.end.checked_sub(1)?;
            let eb = new_span.end.checked_sub(1)?;
            if ea < start || eb < start || a[ea..] != b[eb..] {
                return None;
            }
            for (cmd, &bound) in a[ea..].iter().zip(&old.bounds[ea..]) {
                stationary(cmd, bound, &mut scratch.clips, &mut scratch.fixed, false)?;
            }
            (ea, eb)
        } else {
            let mut ea = a.len();
            let mut eb = b.len();
            while ea > start
                && eb > start
                && !matches!(
                    a[ea - 1],
                    Cmd::PushClipLayer(_) | Cmd::PopLayer | Cmd::PushLayer(_)
                )
                && a[ea - 1] == b[eb - 1]
            {
                ea -= 1;
                eb -= 1;
            }
            for (cmd, &bound) in a[ea..].iter().zip(&old.bounds[ea..]) {
                stationary(cmd, bound, &mut scratch.clips, &mut scratch.fixed, false)?;
            }
            (ea, eb)
        };
        if scratch.clips.len() != 1 {
            return None;
        }
        let mut p_b = start;
        let mut p_a = start;
        let mut p_motion = None;
        let mut p_count = 0usize;
        while p_b < end_a && p_a < end_b {
            let Some(ub) = unit_len(&a[p_b..end_a]) else {
                break;
            };
            let Some(ua) = unit_len(&b[p_a..end_b]) else {
                break;
            };
            if ub != ua {
                break;
            }
            let Some(d) = slice_moved(&a[p_b..p_b + ub], &mut b[p_a..p_a + ua], p_motion) else {
                break;
            };
            if d.x != 0. || d.y == 0. {
                break;
            }
            p_motion = Some(d);
            p_count += ub;
            p_b += ub;
            p_a += ua;
        }
        let mut s_b = end_a;
        let mut s_a = end_b;
        let mut s_motion = None;
        let mut s_count = 0usize;
        while s_b > start && s_a > start {
            let Some(ub) = tail_unit_len(&a[start..s_b]) else {
                break;
            };
            let Some(ua) = tail_unit_len(&b[start..s_a]) else {
                break;
            };
            if ub != ua {
                break;
            }
            let Some(d) = slice_moved(&a[s_b - ub..s_b], &mut b[s_a - ua..s_a], s_motion) else {
                break;
            };
            if d.x != 0. || d.y == 0. {
                break;
            }
            s_motion = Some(d);
            s_count += ub;
            s_b -= ub;
            s_a -= ua;
        }
        // Uniform row backgrounds at a culled top edge can alias across one
        // row pitch on their first command before their text diverges. Select
        // the dominant motion instead of letting a 1-command alias win.
        let mut best = match (p_motion, s_motion) {
            (Some(dp), Some(ds)) if dp == ds => {
                let mut sb = end_a;
                let mut sa = end_b;
                let mut sc = 0usize;
                while sb > p_b && sa > p_a {
                    let Some(ub) = tail_unit_len(&a[p_b..sb]) else {
                        break;
                    };
                    let Some(ua) = tail_unit_len(&b[p_a..sa]) else {
                        break;
                    };
                    if ub != ua
                        || slice_moved(&a[sb - ub..sb], &mut b[sa - ua..sa], Some(dp)) != Some(dp)
                    {
                        break;
                    }
                    sc += ub;
                    sb -= ub;
                    sa -= ua;
                }
                Some((dp, start, start, p_b, sb, p_a, sa, p_count + sc))
            }
            (Some(dp), _) if p_count >= s_count => {
                Some((dp, start, start, p_b, end_a, p_a, end_b, p_count))
            }
            (_, Some(ds)) => Some((ds, start, start, start, s_b, start, s_a, s_count)),
            _ => None,
        };
        // When port height is an exact multiple of row pitch, a top row can
        // leave on the exact same frame a bottom row enters, so neither edge
        // starts aligned. Probe up to 4 leading units on each side to anchor
        // the shifted interior run.
        if best.is_none_or(|x| x.7 < 4) {
            let mut off_b = start;
            for _ in 0..4 {
                let Some(step) = (off_b < end_a)
                    .then(|| unit_len(&a[off_b..end_a]))
                    .flatten()
                else {
                    break;
                };
                off_b += step;
                let mut cb = off_b;
                let mut ca = start;
                let mut cm = None;
                let mut cc = 0usize;
                while cb < end_a && ca < end_b {
                    let (Some(ub), Some(ua)) = (unit_len(&a[cb..end_a]), unit_len(&b[ca..end_b]))
                    else {
                        break;
                    };
                    if ub != ua {
                        break;
                    }
                    let Some(d) = slice_moved(&a[cb..cb + ub], &mut b[ca..ca + ua], cm) else {
                        break;
                    };
                    if d.x != 0. || d.y == 0. {
                        break;
                    }
                    cm = Some(d);
                    cc += ub;
                    cb += ub;
                    ca += ua;
                }
                if let Some(d) = cm
                    && best.is_none_or(|x| cc > x.7)
                {
                    best = Some((d, off_b, start, cb, end_a, ca, end_b, cc));
                }
            }
            let mut off_a = start;
            for _ in 0..4 {
                let Some(step) = (off_a < end_b)
                    .then(|| unit_len(&b[off_a..end_b]))
                    .flatten()
                else {
                    break;
                };
                off_a += step;
                let mut cb = start;
                let mut ca = off_a;
                let mut cm = None;
                let mut cc = 0usize;
                while cb < end_a && ca < end_b {
                    let (Some(ub), Some(ua)) = (unit_len(&a[cb..end_a]), unit_len(&b[ca..end_b]))
                    else {
                        break;
                    };
                    if ub != ua {
                        break;
                    }
                    let Some(d) = slice_moved(&a[cb..cb + ub], &mut b[ca..ca + ua], cm) else {
                        break;
                    };
                    if d.x != 0. || d.y == 0. {
                        break;
                    }
                    cm = Some(d);
                    cc += ub;
                    cb += ub;
                    ca += ua;
                }
                if let Some(d) = cm
                    && best.is_none_or(|x| cc > x.7)
                {
                    best = Some((d, start, off_a, cb, end_a, ca, end_b, cc));
                }
            }
        }
        let (delta, lead_b, lead_a, b_start, b_end, a_start, a_end, count) = best?;
        let scroll = Self::finish((port, delta), count, &scratch.fixed, surface)?;
        if lead_b > start || lead_a > start {
            repair_gap(
                (&a[start..lead_b], &old.bounds[start..lead_b]),
                (&mut b[start..lead_a], &new.bounds[start..lead_a]),
                port,
                delta,
                &mut scratch.output,
            )?;
        }
        repair_gap(
            (&a[b_start..b_end], &old.bounds[b_start..b_end]),
            (&mut b[a_start..a_end], &new.bounds[a_start..a_end]),
            port,
            delta,
            &mut scratch.output,
        )?;
        merge(&mut scratch.output, scroll.exposed);
        let area = scratch.output.iter().map(Rect::area).sum::<f64>();
        if area > port.area() * 0.4 || area >= damage_pixels as f64 {
            return None;
        }
        Some((scroll, std::mem::take(&mut scratch.output)))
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
