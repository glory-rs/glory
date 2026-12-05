use std::cell::{Cell, RefCell};
use std::hash::Hash;
use std::rc::Rc;

use glory_core::{Cage, Vary};
use glory_render::{Event, FocusMode, ItemPosition, Role, Semantics, TableMetadata, VirtualPart};
use glory_style::{Length, Position, Style};

use super::RowHost;
use super::builder::RenderRow;
use super::measure::Measurements;
use crate::app::{Error as UiError, Mounted, Scope, WeakScope, Widget};
use crate::{events, view};

pub(super) fn row_style(offset: f64, height: f64, adaptive: bool) -> Style {
    let mut style = Style::new()
        .position(Position::Absolute)
        .top(Length::Px(offset))
        .left(Length::Px(0.0))
        .width(Length::Percent(100.0));
    if adaptive {
        style.min_height = Some(Length::Px(1.0));
    } else {
        style.height = Some(Length::Px(height));
    }
    style
}

pub(super) struct Row {
    pub(super) mounted: Mounted,
    pub(super) data: Scope,
    pub(super) index: Cage<usize>,
    pub(super) applied_offset: Cell<f64>,
    pub(super) item: ItemPosition,
}

pub(super) struct Rows<K> {
    pub(super) table_offset: Option<Vary<u32>>,
    pub(super) parent: WeakScope,
    pub(super) keys: Vec<K>,
    pub(super) start: usize,
    pub(super) count: usize,
    pub(super) render: RenderRow<K>,
    pub(super) origin: f64,
    pub(super) height: f64,
    pub(super) adaptive: bool,
    pub(super) measurements: Rc<RefCell<Measurements<K>>>,
    pub(super) measured: Cage<u64>,
    pub(super) error: Option<UiError>,
}

impl<K> Rows<K> {
    pub(super) fn row_top(&self, index: usize) -> f64 {
        if self.adaptive {
            self.measurements
                .borrow()
                .layout
                .heights()
                .prefix(index)
                .expect("live row index")
        } else {
            index as f64 * self.height
        }
    }
}

impl<K: Clone + Eq + Hash + 'static> RowHost for Rows<K> {
    type Key = K;
    type Row = Option<Row>;

    fn key(&mut self, index: usize) -> K {
        self.keys[index - self.start].clone()
    }

    fn mount(&mut self, index: usize, key: &K) -> Self::Row {
        let row = (|| {
            let data = self.parent.upgrade().ok_or(UiError::Gone)?.child()?;
            let index = data.cage(index);
            let offset = self.row_top(index.get_untracked()) - self.origin;
            let style = row_style(offset, self.height, self.adaptive);
            let body = data.owner().enter(|| (self.render)(index, key.clone()));
            let item = ItemPosition {
                index: index.get_untracked(),
                count: Some(self.count),
            };
            let mut wrapper = view()
                .focus(FocusMode::Programmatic)
                .backend_options(VirtualPart::Row)
                .style(style)
                .fill(body);
            if let Some(offset) = self.table_offset.clone() {
                wrapper = wrapper.role(Role::Row).semantics(data.bond(move || {
                    Some(Box::new(Semantics {
                        table: Some(TableMetadata::Row {
                            index: offset.get() + index.get() as u32,
                        }),
                        ..Default::default()
                    }))
                }));
            } else {
                wrapper = wrapper.role(Role::ListItem).item(Some(item));
            }
            if self.adaptive {
                let measurements = self.measurements.clone();
                let measured = self.measured;
                let key = key.clone();
                wrapper = wrapper.on(events::resize, move |event| {
                    if let Event::Resize { size, .. } = event
                        && size.height.is_finite()
                        && size.height >= 1.0
                    {
                        measurements.borrow_mut().queue(
                            key.clone(),
                            index.get_untracked(),
                            size.height,
                        );
                        measured.revise(|version| {
                            *version = version
                                .checked_add(1)
                                .expect("measurement revision exhausted")
                        });
                    }
                });
            }
            let mounted = wrapper.mount(&data)?;
            Ok(Row {
                mounted,
                data,
                index,
                applied_offset: Cell::new(offset),
                item,
            })
        })();
        match row {
            Ok(row) => Some(row),
            Err(error) => {
                self.error.get_or_insert(error);
                None
            }
        }
    }

    fn update(&mut self, index: usize, _: &K, row: &mut Self::Row) {
        if let Some(row) = row {
            let index_changed = row.index.get_untracked() != index;
            if index_changed {
                row.index.revise(|value| *value = index);
            }
            if index_changed || self.adaptive {
                let next_offset = self.row_top(index) - self.origin;
                if row.applied_offset.get() != next_offset {
                    if let Err(error) =
                        row.data.patch(
                            row.mounted.roots()[0],
                            glory_render::Patch::Style(glory_render::Change::Set(Box::new(
                                row_style(next_offset, self.height, self.adaptive),
                            ))),
                        )
                    {
                        self.error.get_or_insert(error);
                    } else {
                        row.applied_offset.set(next_offset);
                    }
                }
            }
            let item = ItemPosition {
                index,
                count: Some(self.count),
            };
            if row.item != item && self.table_offset.is_none() {
                if let Err(error) = row.data.patch(
                    row.mounted.roots()[0],
                    glory_render::Patch::Item(glory_render::Change::Set(Some(item))),
                ) {
                    self.error.get_or_insert(error);
                } else {
                    row.item = item;
                }
            }
        }
    }

    fn place(&mut self, row: &Self::Row, before: Option<&Self::Row>) {
        if let Some(row) = row
            && let Err(error) = row
                .mounted
                .place_before(before.and_then(Option::as_ref).map(|row| &row.mounted))
        {
            self.error.get_or_insert(error);
        }
    }

    fn dispose(&mut self, row: Self::Row) {
        drop(row);
    }
}
