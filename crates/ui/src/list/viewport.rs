use std::cell::RefCell;
use std::rc::Rc;

use glory_core::Cage;
use glory_render::{Event, EventKind, NodeId};
use glory_style::{Length, Overflow, Position, Style};

use super::ScrollSpace;
use super::navigation;
use crate::app::{Result, Scope};
use crate::events;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Viewport {
    pub(super) physical: f64,
    pub(super) height: f64,
    pub(super) width: f64,
    pub(super) sequence: u64,
    pub(super) ack: Option<glory_render::ScrollAck>,
    pub(super) anchor: Option<(NodeId, f64, u64)>,
}

#[derive(Clone, Copy)]
pub(super) struct Focused {
    pub(super) node: Option<NodeId>,
    pub(super) sequence: u64,
}

pub(super) struct ScrollState {
    pub(super) space: ScrollSpace,
    pub(super) total: f64,
    pub(super) height: f64,
    pub(super) width: f64,
    pub(super) logical: f64,
    pub(super) native_sequence: u64,
    pub(super) desired: Option<f64>,
    pub(super) reported: Option<f64>,
    pub(super) expected: Option<ExpectedScroll>,
    pub(super) bias: f64,
    pub(super) physical: f64,
    pub(super) ack: Option<glory_render::ScrollAck>,
    pub(super) revision: Option<u64>,
    pub(super) restore_sequence: u64,
    pub(super) display_origin: f64,
}

impl ScrollState {
    pub(super) fn new(space: ScrollSpace, total: f64, height: f64) -> Self {
        Self {
            space,
            total,
            height,
            width: 0.0,
            logical: 0.0,
            native_sequence: 0,
            desired: None,
            reported: None,
            expected: None,
            bias: 0.0,
            physical: 0.0,
            ack: None,
            revision: None,
            restore_sequence: 0,
            display_origin: 0.0,
        }
    }
}

pub(super) struct ExpectedScroll {
    pub(super) requested: f64,
    pub(super) projected: f64,
}

pub(super) fn install_navigation_listener(
    scope: &Scope,
    root: NodeId,
) -> Result<(Rc<RefCell<Vec<navigation::Request>>>, Cage<u64>)> {
    let navigation = Rc::new(RefCell::new(Vec::<navigation::Request>::new()));
    let requests = navigation.clone();
    let navigation_revision = scope.cage(0_u64);
    scope.on(root, events::navigate, move |event| {
        if let Event::Navigate { from, command } = event {
            requests
                .borrow_mut()
                .push(navigation::Request { from, command });
            navigation_revision.revise(|revision| {
                *revision = revision
                    .checked_add(1)
                    .expect("navigation revision exhausted")
            });
        }
    })?;
    Ok((navigation, navigation_revision))
}

pub(super) fn install_viewport_listeners(
    scope: &Scope,
    root: NodeId,
    body: NodeId,
    extent: Cage<f64>,
    focus: Cage<Focused>,
    viewport: Cage<Viewport>,
) -> Result {
    let session = Rc::downgrade(&scope.session()?);
    scope.binding(move || {
        if let Some(session) = session.upgrade() {
            let style = Style::new()
                .height(Length::Px(extent.get()))
                .position(Position::Relative)
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip);
            if let Err(error) = session.patch(
                body,
                glory_render::Patch::Style(glory_render::Change::Set(Box::new(style))),
            ) {
                session.report(error);
            }
        }
    });
    scope.on(root, events::focus_within, move |event| {
        if let Event::FocusWithin { node, focused } = event {
            let previous = focus.get_untracked();
            if focused && previous.node != Some(node) {
                focus.revise(|focus| {
                    focus.node = Some(node);
                    focus.sequence = focus
                        .sequence
                        .checked_add(1)
                        .expect("focus sequence exhausted");
                });
            } else if !focused && previous.node == Some(node) {
                focus.revise(|focus| {
                    focus.node = None;
                    focus.sequence = focus
                        .sequence
                        .checked_add(1)
                        .expect("focus sequence exhausted");
                });
            }
        }
    })?;
    scope.on(root, events::scroll, move |event| {
        if let Event::Scroll {
            y,
            viewport: bounds,
            ack,
            ..
        } = event
            && y.is_finite()
            && bounds.height.is_finite()
            && bounds.height >= 0.0
            && bounds.width.is_finite()
            && bounds.width >= 0.0
        {
            let previous = viewport.get_untracked();
            let ack = ack.filter(|ack| {
                ack.y.is_finite()
                    && ack.y >= 0.
                    && ack.requested.y.is_finite()
                    && ack.requested.y >= 0.
            });
            if previous.physical != y
                || previous.height != bounds.height
                || previous.width != bounds.width
                || previous.ack != ack
                || ack.is_some()
            {
                viewport.revise(|value| {
                    value.physical = y.max(0.0);
                    value.height = bounds.height;
                    value.width = bounds.width;
                    value.ack = ack;
                    value.sequence = value
                        .sequence
                        .checked_add(1)
                        .expect("scroll sequence exhausted");
                });
            }
        }
    })?;
    scope.on(root, EventKind::Anchor, move |event| {
        if let Event::Anchor {
            row,
            within,
            viewport: bounds,
        } = event
            && within.is_finite()
            && within >= 0.0
            && bounds.height.is_finite()
            && bounds.height >= 0.0
            && bounds.width.is_finite()
            && bounds.width >= 0.0
        {
            viewport.revise(|value| {
                let sequence = value
                    .anchor
                    .map_or(0, |(_, _, sequence)| sequence)
                    .checked_add(1)
                    .expect("anchor sequence exhausted");
                value.anchor = Some((row, within, sequence));
                value.height = bounds.height;
                value.width = bounds.width;
            });
        }
    })?;
    scope.on(root, EventKind::Resize, move |event| {
        if let Event::Resize {
            viewport: bounds, ..
        } = event
            && bounds.height.is_finite()
            && bounds.height >= 0.0
            && bounds.width.is_finite()
            && bounds.width >= 0.0
        {
            let previous = viewport.get_untracked();
            if previous.height != bounds.height || previous.width != bounds.width {
                viewport.revise(|value| {
                    value.height = bounds.height;
                    value.width = bounds.width;
                });
            }
        }
    })?;
    Ok(())
}
