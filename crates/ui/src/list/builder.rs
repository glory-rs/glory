use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;

use glory_core::{Cage, Vary};
use glory_render::Rect;

use super::DEFAULT_ROW_LIMIT;
use crate::app::{Result, Widget};

pub(super) type KeyAt<K> = Rc<dyn Fn(usize) -> K>;
pub(super) type Locate<K> = Rc<dyn Fn(&K) -> Option<usize>>;
pub(super) type RenderRow<K> = Box<dyn FnMut(Cage<usize>, K) -> Box<dyn Widget>>;

pub(super) fn check_table_rows(count: usize, offset: Option<&Vary<u32>>) -> Result {
    if let Some(offset) = offset {
        let offset = offset.try_get()?;
        if count > (u32::MAX - offset) as usize {
            return Err(
                glory_render::Error::InvalidProps("virtual table coordinates exhausted").into(),
            );
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListStats {
    /// This commit accepted physical user scrolling or an explicit list
    /// navigation command. Measurement, anchoring and programmatic scroll
    /// acknowledgements alone do not set this flag.
    pub user_moved: bool,
    pub range: Range<usize>,
    pub rows: usize,
    /// Extra mounted rows outside range, currently at most one focused row.
    pub pinned: usize,
    pub measured: usize,
    pub height_slots: usize,
    pub height_capacity: usize,
    pub logical: f64,
    pub total: f64,
    pub viewport: Rect,
}

/// Lazily indexed rows with fixed height or measured height estimates. Factories
/// receive a reactive index and stable key and run once per mounted key. Only
/// the render window and one focused key are read. The focused row may stay
/// mounted outside that window; blur releases it. Ordinary each intentionally
/// renders everything.
pub struct List<K: Clone + Eq + Hash + 'static> {
    pub(super) table_offset: Option<Vary<u32>>,
    pub(super) count: Option<Vary<usize>>,
    pub(super) name: Option<Vary<String>>,
    pub(super) key: Option<KeyAt<K>>,
    pub(super) locate: Option<Locate<K>>,
    pub(super) revision: Option<Vary<u64>>,
    pub(super) render: Option<RenderRow<K>>,
    pub(super) height: f64,
    pub(super) row_height: f64,
    pub(super) adaptive: bool,
    pub(super) measure_limit: usize,
    pub(super) overscan: usize,
    pub(super) row_limit: usize,
    pub(super) limit: f64,
    pub(super) position: Option<Vary<f64>>,
    pub(super) on_scroll: Option<Box<dyn FnMut(f64)>>,
    pub(super) inspect: Option<Box<dyn FnMut(ListStats)>>,
}

pub fn list<K: Clone + Eq + Hash + 'static, W: Widget>(
    count: impl Into<Vary<usize>>,
    key: impl Fn(usize) -> K + 'static,
    mut render: impl FnMut(Cage<usize>, K) -> W + 'static,
) -> List<K> {
    List {
        table_offset: None,
        count: Some(count.into()),
        name: None,
        key: Some(Rc::new(key)),
        locate: None,
        revision: None,
        render: Some(Box::new(move |index, key| Box::new(render(index, key)))),
        height: 600.0,
        row_height: 24.0,
        adaptive: false,
        measure_limit: 1024,
        overscan: 4,
        row_limit: DEFAULT_ROW_LIMIT,
        limit: 1_000_000.0,
        position: None,
        on_scroll: None,
        inspect: None,
    }
}

impl<K: Clone + Eq + Hash> List<K> {
    /// Windowed structural rows inside an application's semantic Table. The
    /// scroll root/surface stay generic; callers supply ColumnHeader/Cell content.
    /// Coordinates include an explicit offset (for example one header row).
    pub fn table_rows(mut self, offset: impl Into<Vary<u32>>) -> Self {
        self.table_offset = Some(offset.into());
        self
    }

    pub fn name(mut self, value: impl Into<Vary<String>>) -> Self {
        self.name = Some(value.into());
        self
    }

    pub fn height(mut self, value: f64) -> Self {
        self.height = value;
        self
    }

    pub fn row_height(mut self, value: f64) -> Self {
        self.row_height = value;
        self.adaptive = false;
        self
    }

    /// Enable real row Resize measurements, using this estimate until known.
    /// Row wrappers have automatic height and a 1px minimum. The sparse index
    /// allocates no full-data array; unmeasured/evicted rows use the estimate.
    pub fn measure(mut self, estimate: f64) -> Self {
        self.row_height = estimate;
        self.adaptive = true;
        self
    }

    /// Retained height metadata, independent of UI instances. At least the live
    /// render window is protected, even if it contains more rows than this limit.
    pub fn measure_limit(mut self, value: usize) -> Self {
        self.measure_limit = value;
        self
    }

    /// O(1)/O(log n) stable-key lookup for anchoring across large data edits.
    /// No source scan is supplied by the framework. Results are validated.
    pub fn locate(mut self, locate: impl Fn(&K) -> Option<usize> + 'static) -> Self {
        self.locate = Some(Rc::new(locate));
        self
    }

    /// Explicit data edit version for sources whose key closure is not reactive.
    /// Ordinary scrolls never relocate cached height metadata.
    pub fn revision(mut self, value: impl Into<Vary<u64>>) -> Self {
        self.revision = Some(value.into());
        self
    }

    pub fn overscan(mut self, value: usize) -> Self {
        self.overscan = value;
        self
    }

    /// Reject an oversized render window before reading keys or mounting rows.
    /// Includes overscan; at most one additional focused row is allowed. This
    /// does not truncate visible data or silently change layout geometry.
    pub fn row_limit(mut self, value: usize) -> Self {
        self.row_limit = value;
        self
    }

    pub fn scroll_limit(mut self, value: f64) -> Self {
        self.limit = value;
        self
    }

    /// Programmatic logical offset. on_scroll may echo its reported value back
    /// into this source without issuing a new seek or cancelling navigation.
    pub fn position(mut self, value: impl Into<Vary<f64>>) -> Self {
        self.position = Some(value.into());
        self
    }

    pub fn on_scroll(mut self, callback: impl FnMut(f64) + 'static) -> Self {
        self.on_scroll = Some(Box::new(callback));
        self
    }

    pub fn inspect(mut self, callback: impl FnMut(ListStats) + 'static) -> Self {
        self.inspect = Some(Box::new(callback));
        self
    }
}
