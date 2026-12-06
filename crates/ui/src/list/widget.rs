use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use glory_core::{Vary, untracked};
use glory_render::profile::Phase;
use glory_render::{Action, Descriptor, FocusMode, Navigation, Props, Rect, Role, VirtualPart};
use glory_style::{Edges, Length, Overflow, Position, Style};

use super::builder::{List, ListStats, check_table_rows};
use super::measure::Measurements;
use super::navigation;
use super::rows::{Row, Rows, row_style};
use super::viewport::{
    ExpectedScroll, Focused, ScrollState, Viewport, install_navigation_listener,
    install_viewport_listeners,
};
use super::{Anchor, Cache, Error, ScrollSpace, check_rows};
use crate::app::{Error as UiError, Result, Scope, Widget};

impl<K: Clone + Eq + Hash + 'static> Widget for List<K> {
    fn build(&mut self, scope: &Scope) -> Result {
        let count = self.count.take().ok_or(UiError::Gone)?;
        let initial = untracked(|| count.try_get())?;
        let table_offset = self.table_offset.take();
        check_table_rows(initial, table_offset.as_ref())?;
        // Only accepted coordinates reach row bindings. An invalid future
        // offset/count must not overflow a binding after structure reports it.
        let accepted_table_offset = table_offset
            .as_ref()
            .map(|source| scope.cage(untracked(|| source.get())));
        let height = self.height;
        let row_height = self.row_height;
        let overscan = self.overscan;
        let row_limit = self.row_limit;
        if row_limit == 0 {
            return Err(UiError::List(Error::InvalidSize));
        }
        let desired = self.position.take();
        let initial_position = desired
            .as_ref()
            .map(|value| untracked(|| value.try_get()))
            .transpose()?
            .unwrap_or(0.0);
        let adaptive = self.adaptive;
        let measurements = Rc::new(RefCell::new(
            Measurements::new(initial, row_height, adaptive, self.measure_limit, overscan)
                .map_err(UiError::List)?,
        ));
        let total = measurements.borrow().layout.heights().total();
        check_rows(
            measurements
                .borrow()
                .layout
                .window(initial_position, height)
                .map_err(UiError::List)?
                .render
                .len(),
            row_limit,
        )
        .map_err(UiError::List)?;
        let space = ScrollSpace::new(total, height, self.limit).map_err(UiError::List)?;
        let extent = scope.cage(space.extent());
        let range = scope.cage(0..0);
        let measured = scope.cage(0_u64);
        let viewport = scope.cage(Viewport {
            physical: 0.0,
            height,
            width: 0.0,
            sequence: 0,
            ack: None,
            anchor: None,
        });
        let mut descriptor = Descriptor::new(Props::View);
        descriptor.style = (Style::new()
            .height(Length::Px(height))
            .overflow_y(Overflow::Auto)
            .scroll_anchor(false))
        .padding(Edges::all(0.0));
        descriptor.role = if table_offset.is_some() {
            None
        } else {
            Some(Role::List)
        };
        descriptor.focus = FocusMode::TabStop;
        descriptor.options.insert(VirtualPart::Root);
        let root = scope.create(descriptor)?;
        if let Some(name) = self.name.take() {
            let session = Rc::downgrade(&scope.session()?);
            let mut previous = None;
            scope.binding(move || {
                if let Some(session) = session.upgrade() {
                    let value = name.get();
                    if previous.as_ref() != Some(&value) {
                        match session.patch(
                            root,
                            glory_render::Patch::Name(glory_render::Change::Set(Some(
                                value.clone(),
                            ))),
                        ) {
                            Ok(()) => previous = Some(value),
                            Err(error) => session.report(error),
                        }
                    }
                }
            });
        }
        let content = scope.child_in(root)?;
        let mut descriptor = Descriptor::new(Props::View);
        // Overscan or a very tall row must not enlarge the physical scroll
        // surface. Clip does not create a second focus/scroll owner.
        descriptor.style = Style::new()
            .height(Length::Px(space.extent()))
            .position(Position::Relative)
            .overflow_x(Overflow::Clip)
            .overflow_y(Overflow::Clip);
        descriptor.options.insert(VirtualPart::Surface);
        let body = content.create(descriptor)?;
        let focus = scope.cage(Focused {
            node: None,
            sequence: 0,
        });
        let (navigation, navigation_revision) = install_navigation_listener(scope, root)?;
        let row_parent = content.child_in(body)?;
        let key_at = self.key.take().ok_or(UiError::Gone)?;
        let key_count = count.clone();
        let key = key_at.clone();
        let data_revision = self.revision.take();
        let key_revision = data_revision.clone();
        let keys = scope
            .bond(move || {
                if let Some(revision) = &key_revision {
                    revision.get();
                }
                let len = key_count.get();
                range.with(|range| {
                    (range.start.min(len)..range.end.min(len))
                        .map(|index| key(index))
                        .collect::<Vec<_>>()
                })
            })
            .with_partial_eq();
        let mut rows = Rows {
            table_offset: accepted_table_offset.map(Into::into),
            parent: row_parent.weak(),
            keys: Vec::new(),
            start: 0,
            count: initial,
            render: self.render.take().ok_or(UiError::Gone)?,
            origin: 0.0,
            height: row_height,
            adaptive,
            measurements: measurements.clone(),
            measured,
            error: None,
        };
        let mut cache: Cache<K, Option<Row>> = Cache::default();
        let mut cache_revision = 0_u64;
        let mut state = ScrollState::new(space, total, height);
        let mut navigation_target: Option<navigation::Target<K>> = None;
        let session = Rc::downgrade(&scope.session()?);
        let weak_scope = scope.weak();
        let locate = self.locate.take();
        let mut on_scroll = self.on_scroll.take();
        let mut inspect = self.inspect.take();
        scope.retain(row_parent)?;
        scope.retain(content)?;
        // One controller computes geometry/anchors before reconciling rows.
        // Independent observers could first destroy the old positional window,
        // losing keyed row state during prepend even though it stays visible.
        scope.structural(move || {
            let Some(scope) = weak_scope.upgrade() else {
                return;
            };
            let Some(session) = session.upgrade() else {
                return;
            };
            let profile = session.runtime.profile();
            let _window = profile.as_ref().map(|profile| profile.span(Phase::Window));
            let result = (|| -> Result {
                let logical_before = state.logical;
                let len = count.try_get()?;
                check_table_rows(len, table_offset.as_ref())?;
                if let (Some(source), Some(accepted)) = (&table_offset, accepted_table_offset) {
                    let offset = source.try_get()?;
                    if accepted.get_untracked() != offset {
                        accepted.try_revise(|current| *current = offset)?;
                    }
                }
                let input = viewport.get();
                navigation_revision.get();
                let requests = std::mem::take(&mut *navigation.borrow_mut());
                if !requests.is_empty() {
                    let capabilities = scope.capabilities()?;
                    if !capabilities.scroll
                        || (!capabilities.focus
                            && requests
                                .iter()
                                .any(|request| request.command != Navigation::Reveal))
                    {
                        return Err(glory_render::Error::Unsupported(
                            "list navigation requires focus and scroll",
                        )
                        .into());
                    }
                }
                let focused_state = focus.get();
                let focused = focused_state.node;
                let focused_row = focused
                    .map(|node| scope.child_containing(body, node))
                    .transpose()?
                    .flatten();
                let mut pin = focused_row.and_then(|node| {
                    cache.order().iter().find_map(|key| {
                        cache
                            .row(key)
                            .and_then(Option::as_ref)
                            .filter(|row| row.mounted.roots().contains(&node))
                            .map(|row| (row.index.get_untracked(), key.clone()))
                    })
                });
                // Track the one off-window source key too. A data edit can
                // leave every visible key equal while deleting/moving focus.
                let pin_changed = pin
                    .as_ref()
                    .is_some_and(|(index, key)| *index >= len || key_at(*index) != *key);
                let had_focus = pin.is_some();
                measured.get();
                let revision = data_revision.as_ref().map(Vary::try_get).transpose()?;
                let position = desired.as_ref().map(Vary::try_get).transpose()?;
                let native_changed = state.native_sequence != input.sequence;
                let mut user_scrolled = false;
                let mut user_moved = false;
                if native_changed {
                    state.native_sequence = input.sequence;
                    let previous_physical = state.physical;
                    state.physical = input.physical;
                    let mut applied = None;
                    let mut external = false;
                    if let Some(ack) = input.ack {
                        if let Some(expected) = state
                            .expected
                            .as_ref()
                            .filter(|e| e.requested == ack.requested.y)
                        {
                            state.bias = expected.projected - ack.y;
                            applied = Some(ack.y);
                            state.expected = None;
                        } else if state.ack != Some(ack) {
                            external = true;
                            state.bias = 0.;
                            state.expected = None;
                        }
                        state.ack = Some(ack);
                    } else if let Some(expected) = state
                        .expected
                        .as_ref()
                        .filter(|e| (input.physical - e.requested).abs() < 0.25)
                    {
                        state.bias = expected.projected - input.physical;
                        applied = Some(input.physical);
                        state.expected = None;
                    }
                    // Accepted coordinates distinguish quantization from real
                    // movement, even when both reach the same coalesced frame.
                    // A late/external acknowledged program scroll may cancel
                    // navigation without being physical user input. A user
                    // movement coalesced with an acknowledgement differs from
                    // that acknowledgement's actual coordinate.
                    user_moved = input.physical
                        != input
                            .ack
                            .map_or(applied.unwrap_or(previous_physical), |ack| ack.y);
                    if external || input.physical != applied.unwrap_or(previous_physical) {
                        user_scrolled = true;
                        state.expected = None;
                        state.logical = state
                            .space
                            .scrolled(input.physical + state.bias)
                            .map_err(UiError::List)?
                            .logical;
                    }
                }
                let previous_range = range.get_untracked();
                let keyed_change = pin_changed
                    || if adaptive || locate.is_some() {
                        keys.with(|snapshot| *snapshot != rows.keys)
                    } else {
                        false
                    };
                let mut metrics = measurements.borrow_mut();
                let data_changed = len != metrics.layout.heights().len()
                    || revision != state.revision
                    || keyed_change;
                let width_changed = adaptive && state.width > 0.0 && state.width != input.width;
                let mut anchor = metrics
                    .layout
                    .anchor(state.logical)
                    .map_err(UiError::List)?;
                let restored = input
                    .anchor
                    .filter(|(_, _, sequence)| *sequence != state.restore_sequence);
                if let Some((row, within, sequence)) = restored {
                    let index = rows
                        .keys
                        .iter()
                        .enumerate()
                        .find_map(|(index, key)| {
                            cache
                                .row(key)
                                .and_then(Option::as_ref)
                                .filter(|row_state| row_state.mounted.roots().contains(&row))
                                .map(|_| rows.start + index)
                        })
                        .ok_or(UiError::List(Error::InvalidAnchor))?;
                    anchor = Some(Anchor { index, within });
                    state.restore_sequence = sequence;
                }
                let old_key = anchor
                    .and_then(|anchor| anchor.index.checked_sub(rows.start))
                    .and_then(|index| rows.keys.get(index))
                    .cloned();
                if data_changed || width_changed {
                    let positions = if data_changed && locate.is_none() {
                        keys.with(|snapshot| {
                            snapshot
                                .iter()
                                .cloned()
                                .enumerate()
                                .map(|(index, key)| (key, previous_range.start + index))
                                .collect::<HashMap<_, _>>()
                        })
                    } else {
                        HashMap::new()
                    };
                    let resolve = |key: &K| -> std::result::Result<Option<usize>, Error> {
                        let index = if let Some(locate) = &locate {
                            untracked(|| locate(key))
                        } else {
                            positions.get(key).copied()
                        };
                        if let Some(index) = index
                            && (index >= len || untracked(|| key_at(index)) != *key)
                        {
                            return Err(Error::InvalidLookup);
                        }
                        Ok(index)
                    };
                    if data_changed && let Some(old) = anchor {
                        let located = old_key
                            .as_ref()
                            .map(resolve)
                            .transpose()
                            .map_err(UiError::List)?
                            .flatten();
                        let next = if located.is_some() {
                            located
                        } else {
                            let mut survivor = None;
                            for key in rows
                                .keys
                                .iter()
                                .skip(old.index.saturating_sub(rows.start).saturating_add(1))
                            {
                                if let Some(index) = resolve(key).map_err(UiError::List)? {
                                    survivor = Some(index);
                                    break;
                                }
                            }
                            survivor
                        };
                        anchor = (len > 0).then_some(Anchor {
                            index: next.unwrap_or(old.index.min(len.saturating_sub(1))),
                            within: if located.is_some() { old.within } else { 0.0 },
                        });
                    }
                    metrics
                        .rebuild(len, overscan, |key| {
                            if width_changed {
                                Ok(None)
                            } else {
                                resolve(key)
                            }
                        })
                        .map_err(UiError::List)?;
                }
                state.revision = revision;
                state.width = input.width;
                let mut dirty_from = (data_changed || width_changed).then_some(0);
                if adaptive {
                    let applied = metrics
                        .apply(|index, key| untracked(|| key_at(index)) == *key)
                        .map_err(UiError::List)?;
                    dirty_from = super::measure::merge_dirty(dirty_from, applied);
                }
                let mut changed = dirty_from.is_some();
                if (changed || restored.is_some())
                    && let Some(anchor) = anchor
                {
                    state.logical = metrics.layout.restore(anchor).map_err(UiError::List)?;
                }
                // Eviction restores estimates outside the live window. Correct
                // its prefix delta around the same anchor, never scale wheel motion.
                loop {
                    let next = metrics
                        .layout
                        .window(state.logical, input.height)
                        .map_err(UiError::List)?;
                    check_rows(next.render.len(), row_limit).map_err(UiError::List)?;
                    if !adaptive {
                        break;
                    }
                    let Some(evicted) = metrics.prune(&next.render).map_err(UiError::List)? else {
                        break;
                    };
                    dirty_from = super::measure::merge_dirty(dirty_from, Some(evicted));
                    changed = true;
                    if let Some(anchor) = anchor {
                        state.logical = metrics.layout.restore(anchor).map_err(UiError::List)?;
                    }
                }
                let total = metrics.layout.heights().total();
                if changed
                    || restored.is_some()
                    || total != state.total
                    || input.height != state.height
                {
                    state.logical = state
                        .space
                        .resize(total, input.height, state.logical)
                        .map_err(UiError::List)?
                        .logical;
                    state.total = total;
                    state.height = input.height;
                }
                if position != state.desired {
                    state.desired = position;
                    // Controlled on_scroll echoes acknowledge the reported
                    // value. Re-seeking would undo a measurement correction or
                    // retire the still-focused navigation intent.
                    if position != state.reported {
                        navigation_target = None;
                        state.bias = 0.;
                        state.expected = None;
                    }
                    if let Some(position) = position.filter(|value| Some(*value) != state.reported)
                    {
                        state.logical = state.space.seek(position).map_err(UiError::List)?.logical;
                    }
                }
                if user_scrolled || data_changed {
                    navigation_target = None;
                }
                if let Some(target) = &mut navigation_target
                    && target.focus_sequence != focused_state.sequence
                {
                    if pin.as_ref().is_some_and(|(_, key)| *key == target.key) {
                        target.focus_sequence = focused_state.sequence;
                    } else {
                        // A late row measurement must not scroll for an old
                        // navigation request after the user moves focus away.
                        navigation_target = None;
                    }
                }
                if !requests.is_empty() {
                    // A new logical destination establishes a fresh alignment;
                    // carrying a previous segment's quantization bias would
                    // accumulate error across repeated Home/End commands.
                    let mut cursor = None;
                    for request in requests {
                        let current = if let Some((_, index)) = cursor.filter(|(from, _)| {
                            *from == request.from && request.command != Navigation::Reveal
                        }) {
                            Some(index)
                        } else if let Some(wrapper) = scope.child_containing(body, request.from)? {
                            let entry = cache.order().iter().find_map(|key| {
                                cache
                                    .row(key)
                                    .and_then(Option::as_ref)
                                    .filter(|row| row.mounted.roots().contains(&wrapper))
                                    .map(|row| (key, row.index.get_untracked()))
                            });
                            if let Some((key, index)) = entry {
                                let index = if data_changed {
                                    if let Some(locate) = &locate {
                                        untracked(|| locate(key))
                                    } else if index < len && untracked(|| key_at(index)) == *key {
                                        Some(index)
                                    } else {
                                        None
                                    }
                                } else {
                                    Some(index)
                                };
                                if let Some(index) = index
                                    && (index >= len || untracked(|| key_at(index)) != *key)
                                {
                                    return Err(UiError::List(Error::InvalidLookup));
                                }
                                index
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(index) = navigation::target(
                            &metrics.layout,
                            current,
                            state.logical,
                            input.height,
                            request.command,
                        )
                        .map_err(UiError::List)?
                        {
                            state.bias = 0.;
                            state.expected = None;
                            cursor = Some((request.from, index));
                            navigation_target = Some(navigation::Target {
                                index,
                                key: untracked(|| key_at(index)),
                                focus: request.command != Navigation::Reveal,
                                focus_sequence: focused_state.sequence,
                            });
                        }
                    }
                }
                let mut focus_target = None;
                let navigating = navigation_target
                    .as_ref()
                    .is_some_and(|target| target.focus);
                if let Some(target) = &mut navigation_target {
                    state.logical = state
                        .space
                        .seek(
                            navigation::reveal(
                                &metrics.layout,
                                target.index,
                                state.logical,
                                input.height,
                            )
                            .map_err(UiError::List)?,
                        )
                        .map_err(UiError::List)?
                        .logical;
                    if target.focus {
                        focus_target = Some(target.index);
                        target.focus = false;
                    }
                    // A measured placeholder is not a final size: images,
                    // fonts and wrapping can resize the same focused row later.
                    // Keep one adaptive reveal intent until user movement,
                    // external position/data changes or focus elsewhere.
                    if !adaptive {
                        navigation_target = None;
                    }
                }
                let next = metrics
                    .layout
                    .window(state.logical, input.height)
                    .map_err(UiError::List)?;
                check_rows(next.render.len(), row_limit).map_err(UiError::List)?;
                let measured_count = metrics.measured();
                let height_slots = metrics.layout.heights().storage_len();
                let height_capacity = metrics.layout.heights().storage_capacity();
                drop(metrics);
                if previous_range != next.render {
                    range.revise(|range| *range = next.render.clone());
                }
                if extent.get_untracked() != state.space.extent() {
                    extent.revise(|extent| *extent = state.space.extent());
                }
                let projected = state.space.project(state.logical);
                let physical = (projected - state.bias)
                    .clamp(0., (state.space.extent() - input.height).max(0.));
                if physical != projected - state.bias {
                    state.bias = projected - physical;
                }
                // Ignore only arithmetic roundoff from logical/segment
                // coordinate conversion, never a subpixel height change.
                let roundoff =
                    4.0 * f64::EPSILON * projected.abs().max(input.physical.abs()).max(1.0);
                if scope.capabilities()?.scroll
                    && scope.is_active(root)?
                    && ((input.physical - physical).abs() > roundoff
                        || state
                            .expected
                            .as_ref()
                            .is_some_and(|expected| expected.projected != projected))
                    && !state
                        .expected
                        .as_ref()
                        .is_some_and(|expected| expected.projected == projected)
                {
                    scope.action(Action::ScrollTo {
                        node: root,
                        x: 0.0,
                        // Request the new projection itself. Subtracting the
                        // previous quantization error would accumulate bias
                        // across successive fractional measurements.
                        y: projected,
                    })?;
                    state.expected = Some(ExpectedScroll {
                        requested: projected,
                        projected,
                    });
                }
                // The same mapping must drive logical scrolling AND painting:
                // row_top = prefix - segment_origin - bias - host_scroll.
                // Host readback can differ from the requested projection while
                // the logical anchor and its exact within-row offset survive.
                let display_origin = state.space.origin() + state.bias;
                rows.origin = display_origin;
                let keys_changed = keys.with(|snapshot| {
                    if rows.start == next.render.start && rows.keys == *snapshot {
                        false
                    } else {
                        rows.start = next.render.start;
                        rows.keys.clone_from(snapshot);
                        true
                    }
                });
                rows.count = len;
                if keys_changed || data_changed {
                    cache_revision = cache_revision
                        .checked_add(1)
                        .expect("list revision exhausted");
                }
                if data_changed && let Some((index, key)) = &pin {
                    let located = if let Some(locate) = &locate {
                        untracked(|| locate(key))
                    } else if *index < len && untracked(|| key_at(*index)) == *key {
                        Some(*index)
                    } else {
                        // Without an index lookup only this bounded window is
                        // searchable. Never scan a large source for old focus.
                        rows.keys
                            .iter()
                            .position(|candidate| candidate == key)
                            .map(|at| rows.start + at)
                    };
                    if let Some(index) = located
                        && (index >= len || key_at(index) != *key)
                    {
                        cache.clear(&mut rows);
                        return Err(UiError::List(Error::InvalidLookup));
                    }
                    pin = located.map(|index| (index, key.clone()));
                }
                let restore_focus = had_focus && pin.is_none();
                let pinned = usize::from(
                    pin.as_ref()
                        .is_some_and(|(index, _)| !next.render.contains(index)),
                );
                let reconciled = {
                    let mut span = profile
                        .as_ref()
                        .map(|profile| profile.span(Phase::Reconcile).work(0));
                    let result =
                        cache.reconcile_pinned(next.render.clone(), cache_revision, pin, &mut rows);
                    if let (Some(span), Ok(stats)) = (&mut span, &result) {
                        span.set_work(stats.keys_read as u64);
                    }
                    result
                };
                if let Err(error) = reconciled {
                    // Geometry may already have changed. Do not leave old rows
                    // with now-out-of-range indices for the following prop phase.
                    cache.clear(&mut rows);
                    return Err(UiError::List(error));
                }
                if let Some(error) = rows.error.take() {
                    cache.clear(&mut rows);
                    return Err(error);
                }
                let origin_changed = state.display_origin != display_origin;
                state.display_origin = display_origin;
                if origin_changed || dirty_from.is_some() {
                    for key in cache.order() {
                        let Some(Some(row)) = cache.row(key) else {
                            continue;
                        };
                        let row_index = row.index.get_untracked();
                        if !origin_changed && dirty_from.is_some_and(|first| row_index <= first) {
                            continue;
                        }
                        let next_offset = rows.row_top(row_index) - display_origin;
                        if row.applied_offset.get() != next_offset {
                            row.data.patch(
                                row.mounted.roots()[0],
                                glory_render::Patch::Style(glory_render::Change::Set(row_style(
                                    next_offset,
                                    row_height,
                                    adaptive,
                                ))),
                            )?;
                            row.applied_offset.set(next_offset);
                        }
                    }
                }
                if let Some(index) = focus_target {
                    let key = rows
                        .keys
                        .get(
                            index
                                .checked_sub(rows.start)
                                .ok_or(UiError::List(Error::InvalidAnchor))?,
                        )
                        .ok_or(UiError::List(Error::InvalidAnchor))?;
                    let row = cache
                        .row(key)
                        .and_then(Option::as_ref)
                        .ok_or(UiError::List(Error::InvalidAnchor))?;
                    scope.action(Action::Focus(row.mounted.roots()[0]))?;
                } else if restore_focus && scope.capabilities()?.focus && scope.is_active(root)? {
                    scope.action(Action::Focus(root))?;
                }
                if (native_changed
                    || changed
                    || restored.is_some()
                    || navigating
                    || state.logical != logical_before)
                    && state.reported != Some(state.logical)
                    && let Some(callback) = &mut on_scroll
                {
                    state.reported = Some(state.logical);
                    untracked(|| callback(state.logical));
                }
                if let Some(inspect) = &mut inspect {
                    untracked(|| {
                        inspect(ListStats {
                            user_moved: user_moved || navigating,
                            range: next.render,
                            rows: cache.len(),
                            pinned,
                            measured: measured_count,
                            height_slots,
                            height_capacity,
                            logical: state.logical,
                            total,
                            viewport: Rect {
                                width: input.width,
                                height: input.height,
                                ..Rect::default()
                            },
                        })
                    });
                }
                Ok(())
            })();
            if let Err(error) = result {
                if matches!(
                    error,
                    UiError::List(Error::RowLimit { .. } | Error::Allocation)
                ) {
                    // A failed geometry/data edit may invalidate old row
                    // indices. Release them after the measurements borrow ends,
                    // without ever publishing the oversized source range.
                    let focused = focus.get_untracked().node;
                    let restore = focused.is_some_and(|node| {
                        scope.child_containing(body, node).ok().flatten().is_some()
                    });
                    cache.clear(&mut rows);
                    rows.keys.clear();
                    rows.start = 0;
                    navigation_target = None;
                    if !range.get_untracked().is_empty() {
                        range.revise(|range| *range = 0..0);
                    }
                    if restore
                        && scope.capabilities().is_ok_and(|caps| caps.focus)
                        && scope.is_active(root).unwrap_or(false)
                        && let Err(focus_error) = scope.action(Action::Focus(root))
                    {
                        session.report(focus_error);
                    }
                }
                session.report(error);
            }
        });
        install_viewport_listeners(scope, root, body, extent, focus, viewport)
    }
}
