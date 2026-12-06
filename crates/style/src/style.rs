use std::sync::Arc;

use crate::{
    Align, AspectRatio, BorderStyle, BoxShadow, CaptionSide, Color, Display, Edges, Family,
    FieldSizing, FlexDirection, FlexWrap, GridPlacement, GridTracks, Justify, Length, Limit,
    LinearGradient, ObjectFit, Overflow, PointerEvents, Position, Property, TextOverflow,
    WhiteSpace,
};

/// Cold positioning declarations grouped behind an optional heap box.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PositioningGroup {
    pub(crate) position: Option<Position>,
    pub(crate) top: Option<Length>,
    pub(crate) left: Option<Length>,
    pub(crate) right: Option<Length>,
    pub(crate) bottom: Option<Length>,
}

impl PositioningGroup {
    fn is_empty(&self) -> bool {
        let Self {
            position,
            top,
            left,
            right,
            bottom,
        } = self;
        position.is_none() && top.is_none() && left.is_none() && right.is_none() && bottom.is_none()
    }
}

/// Cold CSS Grid declarations grouped behind an optional heap box.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GridGroup {
    pub(crate) grid_columns: Option<GridTracks>,
    pub(crate) grid_rows: Option<GridTracks>,
    pub(crate) grid_column: Option<GridPlacement>,
    pub(crate) grid_row: Option<GridPlacement>,
}

impl GridGroup {
    fn is_empty(&self) -> bool {
        let Self {
            grid_columns,
            grid_rows,
            grid_column,
            grid_row,
        } = self;
        grid_columns.is_none() && grid_rows.is_none() && grid_column.is_none() && grid_row.is_none()
    }
}

/// Cold min/max/replaced-box sizing declarations grouped behind an optional heap box.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SizingGroup {
    pub(crate) min_width: Option<Length>,
    pub(crate) min_height: Option<Length>,
    pub(crate) max_width: Option<Limit>,
    pub(crate) max_height: Option<Limit>,
    pub(crate) aspect_ratio: Option<AspectRatio>,
    pub(crate) object_fit: Option<ObjectFit>,
    pub(crate) field_sizing: Option<FieldSizing>,
}

impl SizingGroup {
    fn is_empty(&self) -> bool {
        let Self {
            min_width,
            min_height,
            max_width,
            max_height,
            aspect_ratio,
            object_fit,
            field_sizing,
        } = self;
        min_width.is_none()
            && min_height.is_none()
            && max_width.is_none()
            && max_height.is_none()
            && aspect_ratio.is_none()
            && object_fit.is_none()
            && field_sizing.is_none()
    }
}

/// Cold overflow, hit-testing, and table-caption declarations.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OverflowGroup {
    pub(crate) overflow_x: Option<Overflow>,
    pub(crate) overflow_y: Option<Overflow>,
    pub(crate) scroll_anchor: Option<bool>,
    pub(crate) pointer_events: Option<PointerEvents>,
    pub(crate) caption_side: Option<CaptionSide>,
}

impl OverflowGroup {
    fn is_empty(&self) -> bool {
        let Self {
            overflow_x,
            overflow_y,
            scroll_anchor,
            pointer_events,
            caption_side,
        } = self;
        overflow_x.is_none()
            && overflow_y.is_none()
            && scroll_anchor.is_none()
            && pointer_events.is_none()
            && caption_side.is_none()
    }
}

/// Cold typography and text-decoration declarations.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TypographyGroup {
    pub(crate) line_height: Option<f64>,
    pub(crate) letter_spacing: Option<f64>,
    pub(crate) font_family: Option<Vec<Family>>,
    pub(crate) font_weight: Option<f64>,
    pub(crate) white_space: Option<WhiteSpace>,
    pub(crate) text_overflow: Option<TextOverflow>,
    pub(crate) line_clamp: Option<u16>,
    pub(crate) text_gradient: Option<LinearGradient>,
}

impl TypographyGroup {
    fn is_empty(&self) -> bool {
        let Self {
            line_height,
            letter_spacing,
            font_family,
            font_weight,
            white_space,
            text_overflow,
            line_clamp,
            text_gradient,
        } = self;
        line_height.is_none()
            && letter_spacing.is_none()
            && font_family.is_none()
            && font_weight.is_none()
            && white_space.is_none()
            && text_overflow.is_none()
            && line_clamp.is_none()
            && text_gradient.is_none()
    }
}

/// Cold border, gradient background, and shadow declarations.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct VisualGroup {
    pub(crate) background_image: Option<LinearGradient>,
    pub(crate) border_width: Option<Edges>,
    pub(crate) border_color: Option<Color>,
    pub(crate) border_style: Option<BorderStyle>,
    pub(crate) box_shadow: Option<BoxShadow>,
}

impl VisualGroup {
    fn is_empty(&self) -> bool {
        let Self {
            background_image,
            border_width,
            border_color,
            border_style,
            box_shadow,
        } = self;
        background_image.is_none()
            && border_width.is_none()
            && border_color.is_none()
            && border_style.is_none()
            && box_shadow.is_none()
    }
}

/// Copy-on-write payload of a non-empty [`Style`]: hot layout/spacing/color
/// fields live inline while cold property groups are boxed on demand.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StyleData {
    pub(crate) display: Option<Display>,
    pub(crate) flex_direction: Option<FlexDirection>,
    pub(crate) flex_wrap: Option<FlexWrap>,
    pub(crate) width: Option<Length>,
    pub(crate) height: Option<Length>,
    pub(crate) gap: Option<f64>,
    pub(crate) padding: Option<Edges>,
    pub(crate) margin: Option<Edges>,
    pub(crate) grow: Option<f64>,
    pub(crate) shrink: Option<f64>,
    pub(crate) align: Option<Align>,
    pub(crate) justify: Option<Justify>,
    pub(crate) color: Option<Color>,
    pub(crate) background: Option<Color>,
    pub(crate) font_size: Option<f64>,
    pub(crate) radius: Option<f64>,
    pub(crate) opacity: Option<f64>,
    pub(crate) positioning: Option<Box<PositioningGroup>>,
    pub(crate) grid: Option<Box<GridGroup>>,
    pub(crate) sizing: Option<Box<SizingGroup>>,
    pub(crate) overflow: Option<Box<OverflowGroup>>,
    pub(crate) typography: Option<Box<TypographyGroup>>,
    pub(crate) visual: Option<Box<VisualGroup>>,
}

impl StyleData {
    fn is_empty(&self) -> bool {
        let Self {
            display,
            flex_direction,
            flex_wrap,
            width,
            height,
            gap,
            padding,
            margin,
            grow,
            shrink,
            align,
            justify,
            color,
            background,
            font_size,
            radius,
            opacity,
            positioning,
            grid,
            sizing,
            overflow,
            typography,
            visual,
        } = self;
        display.is_none()
            && flex_direction.is_none()
            && flex_wrap.is_none()
            && width.is_none()
            && height.is_none()
            && gap.is_none()
            && padding.is_none()
            && margin.is_none()
            && grow.is_none()
            && shrink.is_none()
            && align.is_none()
            && justify.is_none()
            && color.is_none()
            && background.is_none()
            && font_size.is_none()
            && radius.is_none()
            && opacity.is_none()
            && positioning.is_none()
            && grid.is_none()
            && sizing.is_none()
            && overflow.is_none()
            && typography.is_none()
            && visual.is_none()
    }
}

/// A fine-grained update for one typed inline style property.
///
/// `Some(value)` sets the declaration; `None` clears it back to absent.
#[derive(Clone, Debug, PartialEq)]
pub enum StylePatch {
    Position(Option<Position>),
    Top(Option<Length>),
    Left(Option<Length>),
    Right(Option<Length>),
    Bottom(Option<Length>),
    Display(Option<Display>),
    GridColumns(Option<GridTracks>),
    GridRows(Option<GridTracks>),
    GridColumn(Option<GridPlacement>),
    GridRow(Option<GridPlacement>),
    AspectRatio(Option<AspectRatio>),
    ObjectFit(Option<ObjectFit>),
    PointerEvents(Option<PointerEvents>),
    FlexDirection(Option<FlexDirection>),
    FlexWrap(Option<FlexWrap>),
    Width(Option<Length>),
    Height(Option<Length>),
    MinWidth(Option<Length>),
    MinHeight(Option<Length>),
    MaxWidth(Option<Limit>),
    MaxHeight(Option<Limit>),
    Gap(Option<f64>),
    Padding(Option<Edges>),
    Margin(Option<Edges>),
    Grow(Option<f64>),
    Shrink(Option<f64>),
    Align(Option<Align>),
    Justify(Option<Justify>),
    OverflowX(Option<Overflow>),
    OverflowY(Option<Overflow>),
    ScrollAnchor(Option<bool>),
    Color(Option<Color>),
    Background(Option<Color>),
    BackgroundImage(Option<LinearGradient>),
    TextGradient(Option<LinearGradient>),
    FontSize(Option<f64>),
    LineHeight(Option<f64>),
    LetterSpacing(Option<f64>),
    FontFamily(Option<Vec<Family>>),
    FontWeight(Option<f64>),
    WhiteSpace(Option<WhiteSpace>),
    TextOverflow(Option<TextOverflow>),
    LineClamp(Option<u16>),
    FieldSizing(Option<FieldSizing>),
    BorderWidth(Option<Edges>),
    BorderColor(Option<Color>),
    BorderStyle(Option<BorderStyle>),
    Radius(Option<f64>),
    Opacity(Option<f64>),
    BoxShadow(Option<BoxShadow>),
    CaptionSide(Option<CaptionSide>),
}

impl StylePatch {
    /// Returns the typed style [`Property`] targeted by this patch.
    pub const fn property(&self) -> Property {
        match self {
            Self::Position(_) => Property::Position,
            Self::Top(_) => Property::Top,
            Self::Left(_) => Property::Left,
            Self::Right(_) => Property::Right,
            Self::Bottom(_) => Property::Bottom,
            Self::Display(_) => Property::Display,
            Self::GridColumns(_) => Property::GridColumns,
            Self::GridRows(_) => Property::GridRows,
            Self::GridColumn(_) => Property::GridColumn,
            Self::GridRow(_) => Property::GridRow,
            Self::AspectRatio(_) => Property::AspectRatio,
            Self::ObjectFit(_) => Property::ObjectFit,
            Self::PointerEvents(_) => Property::PointerEvents,
            Self::FlexDirection(_) => Property::Direction,
            Self::FlexWrap(_) => Property::FlexWrap,
            Self::Width(_) => Property::Width,
            Self::Height(_) => Property::Height,
            Self::MinWidth(_) => Property::MinWidth,
            Self::MinHeight(_) => Property::MinHeight,
            Self::MaxWidth(_) => Property::MaxWidth,
            Self::MaxHeight(_) => Property::MaxHeight,
            Self::Gap(_) => Property::Gap,
            Self::Padding(_) => Property::Padding,
            Self::Margin(_) => Property::Margin,
            Self::Grow(_) => Property::Grow,
            Self::Shrink(_) => Property::Shrink,
            Self::Align(_) => Property::Align,
            Self::Justify(_) => Property::Justify,
            Self::OverflowX(_) => Property::OverflowX,
            Self::OverflowY(_) => Property::OverflowY,
            Self::ScrollAnchor(_) => Property::ScrollAnchor,
            Self::Color(_) => Property::Color,
            Self::Background(_) => Property::Background,
            Self::BackgroundImage(_) => Property::BackgroundImage,
            Self::TextGradient(_) => Property::TextGradient,
            Self::FontSize(_) => Property::FontSize,
            Self::LineHeight(_) => Property::LineHeight,
            Self::LetterSpacing(_) => Property::LetterSpacing,
            Self::FontFamily(_) => Property::FontFamily,
            Self::FontWeight(_) => Property::FontWeight,
            Self::WhiteSpace(_) => Property::WhiteSpace,
            Self::TextOverflow(_) => Property::TextOverflow,
            Self::LineClamp(_) => Property::LineClamp,
            Self::FieldSizing(_) => Property::FieldSizing,
            Self::BorderWidth(_) => Property::BorderWidth,
            Self::BorderColor(_) => Property::BorderColor,
            Self::BorderStyle(_) => Property::BorderStyle,
            Self::Radius(_) => Property::Radius,
            Self::Opacity(_) => Property::Opacity,
            Self::BoxShadow(_) => Property::BoxShadow,
            Self::CaptionSide(_) => Property::CaptionSide,
        }
    }

    /// Validates this single property patch using the same rules as [`Style::validate`].
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::GridColumns(Some(tracks)) | Self::GridRows(Some(tracks)) => tracks.validate(),
            Self::GridColumn(Some(placement)) | Self::GridRow(Some(placement)) => {
                placement.validate()
            }
            Self::AspectRatio(Some(ratio)) => ratio.validate(),
            Self::Top(Some(v))
            | Self::Left(Some(v))
            | Self::Right(Some(v))
            | Self::Bottom(Some(v)) => {
                if !v.is_finite() {
                    return Err("position offsets must be finite");
                }
                Ok(())
            }
            Self::Width(Some(v))
            | Self::Height(Some(v))
            | Self::MinWidth(Some(v))
            | Self::MinHeight(Some(v)) => {
                if !v.is_size() {
                    return Err("sizes must be finite and nonnegative");
                }
                Ok(())
            }
            Self::MaxWidth(Some(v)) | Self::MaxHeight(Some(v)) => {
                if !v.is_size() {
                    return Err("sizes must be finite and nonnegative");
                }
                Ok(())
            }
            Self::Gap(Some(v)) => {
                if !v.is_finite() || *v < 0.0 {
                    return Err("invalid gap, padding or margin");
                }
                Ok(())
            }
            Self::Padding(Some(v)) => {
                if !v.is_nonnegative() {
                    return Err("invalid gap, padding or margin");
                }
                Ok(())
            }
            Self::Margin(Some(v)) => {
                if !v.is_finite() {
                    return Err("invalid gap, padding or margin");
                }
                Ok(())
            }
            Self::Grow(Some(v)) | Self::Shrink(Some(v)) => {
                if !v.is_finite() || *v < 0.0 {
                    return Err("flex factors must be finite and nonnegative");
                }
                Ok(())
            }
            Self::FontSize(Some(v)) | Self::LineHeight(Some(v)) => {
                if !v.is_finite() || *v <= 0.0 {
                    return Err("text sizes must be finite and positive");
                }
                Ok(())
            }
            Self::LetterSpacing(Some(v)) => {
                if !v.is_finite() {
                    return Err("letter spacing must be finite");
                }
                Ok(())
            }
            Self::BackgroundImage(Some(g)) | Self::TextGradient(Some(g)) => {
                if !g.angle.is_finite() || g.stops.len() < 2 {
                    return Err("linear gradients require a finite angle and at least two stops");
                }
                Ok(())
            }
            Self::LineClamp(Some(lines)) => {
                if *lines == 0 || *lines > 256 {
                    return Err("line clamp must be within 1..=256 lines");
                }
                Ok(())
            }
            Self::FontFamily(Some(families)) => {
                if families.is_empty()
                    || families.iter().any(|family| {
                        matches!(family, Family::Named(name) if name.is_empty() || name.contains('\0'))
                    })
                {
                    return Err("font families must be nonempty and names must not contain NUL");
                }
                Ok(())
            }
            Self::FontWeight(Some(v)) => {
                if !v.is_finite() || !(1.0..=1000.0).contains(v) {
                    return Err("font weight must be finite and in [1, 1000]");
                }
                Ok(())
            }
            Self::BorderWidth(Some(v)) => {
                if !v.is_nonnegative() {
                    return Err("border widths and radius must be finite and nonnegative");
                }
                Ok(())
            }
            Self::Radius(Some(v)) => {
                if !v.is_finite() || *v < 0.0 {
                    return Err("border widths and radius must be finite and nonnegative");
                }
                Ok(())
            }
            Self::Opacity(Some(v)) => {
                if !v.is_finite() || !(0.0..=1.0).contains(v) {
                    return Err("opacity must be finite and in [0, 1]");
                }
                Ok(())
            }
            Self::BoxShadow(Some(BoxShadow::Outset(shadow))) => {
                if ![shadow.x, shadow.y, shadow.blur, shadow.spread]
                    .into_iter()
                    .all(f64::is_finite)
                    || shadow.blur < 0.0
                {
                    return Err(
                        "shadow offsets/spread must be finite and blur finite and nonnegative",
                    );
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// The portable v1 style subset. An adapter diagnoses unsupported features;
/// full HTML stylesheets are a separate resource and are not restricted to v1.
/// None means "no inline declaration", distinct from explicit `auto`/`block`.
/// An empty style must not override a stylesheet or turn an inline Text into a
/// block. Engine defaults and Glory's baseline stylesheet supply initial values.
///
/// Stored as a pointer-sized copy-on-write handle (`Option<Arc<StyleData>>`)
/// with hot layout/spacing/color properties inline and cold property groups
/// boxed on demand, so empty styles allocate nothing and clones are `O(1)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    inner: Option<Arc<StyleData>>,
}

const _: () = assert!(std::mem::size_of::<Style>() == std::mem::size_of::<usize>());
const _: () = {
    fn assert_send_sync<T: Send + Sync>() {}
    let _ = assert_send_sync::<Style>;
};

impl Style {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.inner.is_none()
    }

    #[inline]
    pub(crate) fn data(&self) -> Option<&StyleData> {
        self.inner.as_deref()
    }

    fn data_mut(&mut self) -> &mut StyleData {
        Arc::make_mut(
            self.inner
                .get_or_insert_with(|| Arc::new(StyleData::default())),
        )
    }

    fn prune_if_empty(&mut self) {
        if self.inner.as_deref().is_some_and(StyleData::is_empty) {
            self.inner = None;
        }
    }

    // ---- Builder methods ----

    pub fn position(mut self, value: Position) -> Self {
        self.data_mut()
            .positioning
            .get_or_insert_with(Default::default)
            .position = Some(value);
        self
    }
    pub fn top(mut self, value: Length) -> Self {
        self.data_mut()
            .positioning
            .get_or_insert_with(Default::default)
            .top = Some(value);
        self
    }
    pub fn left(mut self, value: Length) -> Self {
        self.data_mut()
            .positioning
            .get_or_insert_with(Default::default)
            .left = Some(value);
        self
    }
    pub fn right(mut self, value: Length) -> Self {
        self.data_mut()
            .positioning
            .get_or_insert_with(Default::default)
            .right = Some(value);
        self
    }
    pub fn bottom(mut self, value: Length) -> Self {
        self.data_mut()
            .positioning
            .get_or_insert_with(Default::default)
            .bottom = Some(value);
        self
    }
    pub fn display(mut self, value: Display) -> Self {
        self.data_mut().display = Some(value);
        self
    }
    pub fn grid_columns(mut self, value: GridTracks) -> Self {
        self.data_mut()
            .grid
            .get_or_insert_with(Default::default)
            .grid_columns = Some(value);
        self
    }
    pub fn grid_rows(mut self, value: GridTracks) -> Self {
        self.data_mut()
            .grid
            .get_or_insert_with(Default::default)
            .grid_rows = Some(value);
        self
    }
    pub fn grid_column(mut self, value: GridPlacement) -> Self {
        self.data_mut()
            .grid
            .get_or_insert_with(Default::default)
            .grid_column = Some(value);
        self
    }
    pub fn grid_row(mut self, value: GridPlacement) -> Self {
        self.data_mut()
            .grid
            .get_or_insert_with(Default::default)
            .grid_row = Some(value);
        self
    }
    pub fn aspect_ratio(mut self, value: AspectRatio) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .aspect_ratio = Some(value);
        self
    }
    pub fn object_fit(mut self, value: ObjectFit) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .object_fit = Some(value);
        self
    }
    pub fn pointer_events(mut self, value: PointerEvents) -> Self {
        self.data_mut()
            .overflow
            .get_or_insert_with(Default::default)
            .pointer_events = Some(value);
        self
    }
    pub fn flex_direction(mut self, value: FlexDirection) -> Self {
        self.data_mut().flex_direction = Some(value);
        self
    }
    pub fn flex_wrap(mut self, value: FlexWrap) -> Self {
        self.data_mut().flex_wrap = Some(value);
        self
    }
    pub fn width(mut self, value: Length) -> Self {
        self.data_mut().width = Some(value);
        self
    }
    pub fn height(mut self, value: Length) -> Self {
        self.data_mut().height = Some(value);
        self
    }
    pub fn min_width(mut self, value: Length) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .min_width = Some(value);
        self
    }
    pub fn min_height(mut self, value: Length) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .min_height = Some(value);
        self
    }
    pub fn max_width(mut self, value: Limit) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .max_width = Some(value);
        self
    }
    pub fn max_height(mut self, value: Limit) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .max_height = Some(value);
        self
    }
    pub fn gap(mut self, value: f64) -> Self {
        self.data_mut().gap = Some(value);
        self
    }
    pub fn padding(mut self, value: Edges) -> Self {
        self.data_mut().padding = Some(value);
        self
    }
    pub fn margin(mut self, value: Edges) -> Self {
        self.data_mut().margin = Some(value);
        self
    }
    pub fn grow(mut self, value: f64) -> Self {
        self.data_mut().grow = Some(value);
        self
    }
    pub fn shrink(mut self, value: f64) -> Self {
        self.data_mut().shrink = Some(value);
        self
    }
    pub fn align(mut self, value: Align) -> Self {
        self.data_mut().align = Some(value);
        self
    }
    pub fn justify(mut self, value: Justify) -> Self {
        self.data_mut().justify = Some(value);
        self
    }
    pub fn overflow_x(mut self, value: Overflow) -> Self {
        self.data_mut()
            .overflow
            .get_or_insert_with(Default::default)
            .overflow_x = Some(value);
        self
    }
    pub fn overflow_y(mut self, value: Overflow) -> Self {
        self.data_mut()
            .overflow
            .get_or_insert_with(Default::default)
            .overflow_y = Some(value);
        self
    }
    pub fn scroll_anchor(mut self, value: bool) -> Self {
        self.data_mut()
            .overflow
            .get_or_insert_with(Default::default)
            .scroll_anchor = Some(value);
        self
    }
    pub fn color(mut self, value: Color) -> Self {
        self.data_mut().color = Some(value);
        self
    }
    pub fn background(mut self, value: Color) -> Self {
        self.data_mut().background = Some(value);
        self
    }
    pub fn background_image(mut self, value: LinearGradient) -> Self {
        self.data_mut()
            .visual
            .get_or_insert_with(Default::default)
            .background_image = Some(value);
        self
    }
    pub fn text_gradient(mut self, value: LinearGradient) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .text_gradient = Some(value);
        self
    }
    pub fn font_size(mut self, value: f64) -> Self {
        self.data_mut().font_size = Some(value);
        self
    }
    pub fn line_height(mut self, value: f64) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .line_height = Some(value);
        self
    }
    pub fn letter_spacing(mut self, value: f64) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .letter_spacing = Some(value);
        self
    }
    pub fn font_family(mut self, value: impl IntoIterator<Item = Family>) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .font_family = Some(value.into_iter().collect());
        self
    }
    pub fn font_weight(mut self, value: f64) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .font_weight = Some(value);
        self
    }
    pub fn white_space(mut self, value: WhiteSpace) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .white_space = Some(value);
        self
    }
    pub fn text_overflow(mut self, value: TextOverflow) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .text_overflow = Some(value);
        self
    }
    pub fn line_clamp(mut self, value: u16) -> Self {
        self.data_mut()
            .typography
            .get_or_insert_with(Default::default)
            .line_clamp = Some(value);
        self
    }
    pub fn field_sizing(mut self, value: FieldSizing) -> Self {
        self.data_mut()
            .sizing
            .get_or_insert_with(Default::default)
            .field_sizing = Some(value);
        self
    }
    pub fn border_width(mut self, value: Edges) -> Self {
        self.data_mut()
            .visual
            .get_or_insert_with(Default::default)
            .border_width = Some(value);
        self
    }
    pub fn border_color(mut self, value: Color) -> Self {
        self.data_mut()
            .visual
            .get_or_insert_with(Default::default)
            .border_color = Some(value);
        self
    }
    pub fn border_style(mut self, value: BorderStyle) -> Self {
        self.data_mut()
            .visual
            .get_or_insert_with(Default::default)
            .border_style = Some(value);
        self
    }
    pub fn radius(mut self, value: f64) -> Self {
        self.data_mut().radius = Some(value);
        self
    }
    pub fn opacity(mut self, value: f64) -> Self {
        self.data_mut().opacity = Some(value);
        self
    }
    pub fn box_shadow(mut self, value: BoxShadow) -> Self {
        self.data_mut()
            .visual
            .get_or_insert_with(Default::default)
            .box_shadow = Some(value);
        self
    }
    pub fn caption_side(mut self, side: CaptionSide) -> Self {
        self.data_mut()
            .overflow
            .get_or_insert_with(Default::default)
            .caption_side = Some(side);
        self
    }

    pub fn with_patch(mut self, patch: StylePatch) -> Self {
        self.apply_patch(patch);
        self
    }

    // ---- Fine-grained single-property patching ----

    /// Applies one single-property [`StylePatch`] in place, returning `true` if
    /// the stored declaration changed.
    pub fn apply_patch(&mut self, mut patch: StylePatch) -> bool {
        self.swap_patch(&mut patch)
    }

    /// Applies a sequence of [`StylePatch`]es in order, returning `true` if any
    /// stored declaration changed.
    pub fn apply_patches(&mut self, patches: impl IntoIterator<Item = StylePatch>) -> bool {
        let mut changed = false;
        for patch in patches {
            changed |= self.apply_patch(patch);
        }
        changed
    }

    /// Swaps the value of the property named by `patch` with the stored value in
    /// `self`, leaving the previous value inside `patch` for exact rollback.
    /// Returns `true` if the stored declaration changed.
    pub fn swap_patch(&mut self, patch: &mut StylePatch) -> bool {
        macro_rules! swap_hot {
            ($field:ident, $next:ident) => {{
                let current = self.inner.as_deref().and_then(|d| d.$field.as_ref());
                if current == $next.as_ref() {
                    return false;
                }
                if $next.is_none() {
                    let data = self.data_mut();
                    std::mem::swap(&mut data.$field, $next);
                    self.prune_if_empty();
                } else {
                    let data = self.data_mut();
                    std::mem::swap(&mut data.$field, $next);
                }
                true
            }};
        }
        macro_rules! swap_cold {
            ($group:ident, $field:ident, $next:ident) => {{
                let current = self
                    .inner
                    .as_deref()
                    .and_then(|d| d.$group.as_deref())
                    .and_then(|g| g.$field.as_ref());
                if current == $next.as_ref() {
                    return false;
                }
                if $next.is_none() {
                    let data = self.data_mut();
                    if let Some(group) = data.$group.as_deref_mut() {
                        std::mem::swap(&mut group.$field, $next);
                        if group.is_empty() {
                            data.$group = None;
                        }
                    }
                    self.prune_if_empty();
                } else {
                    let data = self.data_mut();
                    let group = data.$group.get_or_insert_with(Default::default);
                    std::mem::swap(&mut group.$field, $next);
                }
                true
            }};
        }

        match patch {
            StylePatch::Position(v) => swap_cold!(positioning, position, v),
            StylePatch::Top(v) => swap_cold!(positioning, top, v),
            StylePatch::Left(v) => swap_cold!(positioning, left, v),
            StylePatch::Right(v) => swap_cold!(positioning, right, v),
            StylePatch::Bottom(v) => swap_cold!(positioning, bottom, v),
            StylePatch::Display(v) => swap_hot!(display, v),
            StylePatch::GridColumns(v) => swap_cold!(grid, grid_columns, v),
            StylePatch::GridRows(v) => swap_cold!(grid, grid_rows, v),
            StylePatch::GridColumn(v) => swap_cold!(grid, grid_column, v),
            StylePatch::GridRow(v) => swap_cold!(grid, grid_row, v),
            StylePatch::AspectRatio(v) => swap_cold!(sizing, aspect_ratio, v),
            StylePatch::ObjectFit(v) => swap_cold!(sizing, object_fit, v),
            StylePatch::PointerEvents(v) => swap_cold!(overflow, pointer_events, v),
            StylePatch::FlexDirection(v) => swap_hot!(flex_direction, v),
            StylePatch::FlexWrap(v) => swap_hot!(flex_wrap, v),
            StylePatch::Width(v) => swap_hot!(width, v),
            StylePatch::Height(v) => swap_hot!(height, v),
            StylePatch::MinWidth(v) => swap_cold!(sizing, min_width, v),
            StylePatch::MinHeight(v) => swap_cold!(sizing, min_height, v),
            StylePatch::MaxWidth(v) => swap_cold!(sizing, max_width, v),
            StylePatch::MaxHeight(v) => swap_cold!(sizing, max_height, v),
            StylePatch::Gap(v) => swap_hot!(gap, v),
            StylePatch::Padding(v) => swap_hot!(padding, v),
            StylePatch::Margin(v) => swap_hot!(margin, v),
            StylePatch::Grow(v) => swap_hot!(grow, v),
            StylePatch::Shrink(v) => swap_hot!(shrink, v),
            StylePatch::Align(v) => swap_hot!(align, v),
            StylePatch::Justify(v) => swap_hot!(justify, v),
            StylePatch::OverflowX(v) => swap_cold!(overflow, overflow_x, v),
            StylePatch::OverflowY(v) => swap_cold!(overflow, overflow_y, v),
            StylePatch::ScrollAnchor(v) => swap_cold!(overflow, scroll_anchor, v),
            StylePatch::Color(v) => swap_hot!(color, v),
            StylePatch::Background(v) => swap_hot!(background, v),
            StylePatch::BackgroundImage(v) => swap_cold!(visual, background_image, v),
            StylePatch::TextGradient(v) => swap_cold!(typography, text_gradient, v),
            StylePatch::FontSize(v) => swap_hot!(font_size, v),
            StylePatch::LineHeight(v) => swap_cold!(typography, line_height, v),
            StylePatch::LetterSpacing(v) => swap_cold!(typography, letter_spacing, v),
            StylePatch::FontFamily(v) => swap_cold!(typography, font_family, v),
            StylePatch::FontWeight(v) => swap_cold!(typography, font_weight, v),
            StylePatch::WhiteSpace(v) => swap_cold!(typography, white_space, v),
            StylePatch::TextOverflow(v) => swap_cold!(typography, text_overflow, v),
            StylePatch::LineClamp(v) => swap_cold!(typography, line_clamp, v),
            StylePatch::FieldSizing(v) => swap_cold!(sizing, field_sizing, v),
            StylePatch::BorderWidth(v) => swap_cold!(visual, border_width, v),
            StylePatch::BorderColor(v) => swap_cold!(visual, border_color, v),
            StylePatch::BorderStyle(v) => swap_cold!(visual, border_style, v),
            StylePatch::Radius(v) => swap_hot!(radius, v),
            StylePatch::Opacity(v) => swap_hot!(opacity, v),
            StylePatch::BoxShadow(v) => swap_cold!(visual, box_shadow, v),
            StylePatch::CaptionSide(v) => swap_cold!(overflow, caption_side, v),
        }
    }

    // ---- Typed property getters ----

    #[inline]
    pub fn get_position(&self) -> Option<Position> {
        self.data()?.positioning.as_deref()?.position
    }
    #[inline]
    pub fn get_top(&self) -> Option<Length> {
        self.data()?.positioning.as_deref()?.top
    }
    #[inline]
    pub fn get_left(&self) -> Option<Length> {
        self.data()?.positioning.as_deref()?.left
    }
    #[inline]
    pub fn get_right(&self) -> Option<Length> {
        self.data()?.positioning.as_deref()?.right
    }
    #[inline]
    pub fn get_bottom(&self) -> Option<Length> {
        self.data()?.positioning.as_deref()?.bottom
    }
    #[inline]
    pub fn get_display(&self) -> Option<Display> {
        self.data()?.display
    }
    #[inline]
    pub fn get_grid_columns(&self) -> Option<&GridTracks> {
        self.data()?.grid.as_deref()?.grid_columns.as_ref()
    }
    #[inline]
    pub fn get_grid_rows(&self) -> Option<&GridTracks> {
        self.data()?.grid.as_deref()?.grid_rows.as_ref()
    }
    #[inline]
    pub fn get_grid_column(&self) -> Option<GridPlacement> {
        self.data()?.grid.as_deref()?.grid_column
    }
    #[inline]
    pub fn get_grid_row(&self) -> Option<GridPlacement> {
        self.data()?.grid.as_deref()?.grid_row
    }
    #[inline]
    pub fn get_aspect_ratio(&self) -> Option<AspectRatio> {
        self.data()?.sizing.as_deref()?.aspect_ratio
    }
    #[inline]
    pub fn get_object_fit(&self) -> Option<ObjectFit> {
        self.data()?.sizing.as_deref()?.object_fit
    }
    #[inline]
    pub fn get_pointer_events(&self) -> Option<PointerEvents> {
        self.data()?.overflow.as_deref()?.pointer_events
    }
    #[inline]
    pub fn get_flex_direction(&self) -> Option<FlexDirection> {
        self.data()?.flex_direction
    }
    #[inline]
    pub fn get_flex_wrap(&self) -> Option<FlexWrap> {
        self.data()?.flex_wrap
    }
    #[inline]
    pub fn get_width(&self) -> Option<Length> {
        self.data()?.width
    }
    #[inline]
    pub fn get_height(&self) -> Option<Length> {
        self.data()?.height
    }
    #[inline]
    pub fn get_min_width(&self) -> Option<Length> {
        self.data()?.sizing.as_deref()?.min_width
    }
    #[inline]
    pub fn get_min_height(&self) -> Option<Length> {
        self.data()?.sizing.as_deref()?.min_height
    }
    #[inline]
    pub fn get_max_width(&self) -> Option<Limit> {
        self.data()?.sizing.as_deref()?.max_width
    }
    #[inline]
    pub fn get_max_height(&self) -> Option<Limit> {
        self.data()?.sizing.as_deref()?.max_height
    }
    #[inline]
    pub fn get_gap(&self) -> Option<f64> {
        self.data()?.gap
    }
    #[inline]
    pub fn get_padding(&self) -> Option<Edges> {
        self.data()?.padding
    }
    #[inline]
    pub fn get_margin(&self) -> Option<Edges> {
        self.data()?.margin
    }
    #[inline]
    pub fn get_grow(&self) -> Option<f64> {
        self.data()?.grow
    }
    #[inline]
    pub fn get_shrink(&self) -> Option<f64> {
        self.data()?.shrink
    }
    #[inline]
    pub fn get_align(&self) -> Option<Align> {
        self.data()?.align
    }
    #[inline]
    pub fn get_justify(&self) -> Option<Justify> {
        self.data()?.justify
    }
    #[inline]
    pub fn get_overflow_x(&self) -> Option<Overflow> {
        self.data()?.overflow.as_deref()?.overflow_x
    }
    #[inline]
    pub fn get_overflow_y(&self) -> Option<Overflow> {
        self.data()?.overflow.as_deref()?.overflow_y
    }
    #[inline]
    pub fn get_scroll_anchor(&self) -> Option<bool> {
        self.data()?.overflow.as_deref()?.scroll_anchor
    }
    #[inline]
    pub fn get_color(&self) -> Option<Color> {
        self.data()?.color
    }
    #[inline]
    pub fn get_background(&self) -> Option<Color> {
        self.data()?.background
    }
    #[inline]
    pub fn get_background_image(&self) -> Option<&LinearGradient> {
        self.data()?.visual.as_deref()?.background_image.as_ref()
    }
    #[inline]
    pub fn get_text_gradient(&self) -> Option<&LinearGradient> {
        self.data()?.typography.as_deref()?.text_gradient.as_ref()
    }
    #[inline]
    pub fn get_font_size(&self) -> Option<f64> {
        self.data()?.font_size
    }
    #[inline]
    pub fn get_line_height(&self) -> Option<f64> {
        self.data()?.typography.as_deref()?.line_height
    }
    #[inline]
    pub fn get_letter_spacing(&self) -> Option<f64> {
        self.data()?.typography.as_deref()?.letter_spacing
    }
    #[inline]
    pub fn get_font_family(&self) -> Option<&[Family]> {
        self.data()?.typography.as_deref()?.font_family.as_deref()
    }
    #[inline]
    pub fn get_font_weight(&self) -> Option<f64> {
        self.data()?.typography.as_deref()?.font_weight
    }
    #[inline]
    pub fn get_white_space(&self) -> Option<WhiteSpace> {
        self.data()?.typography.as_deref()?.white_space
    }
    #[inline]
    pub fn get_text_overflow(&self) -> Option<TextOverflow> {
        self.data()?.typography.as_deref()?.text_overflow
    }
    #[inline]
    pub fn get_line_clamp(&self) -> Option<u16> {
        self.data()?.typography.as_deref()?.line_clamp
    }
    #[inline]
    pub fn get_field_sizing(&self) -> Option<FieldSizing> {
        self.data()?.sizing.as_deref()?.field_sizing
    }
    #[inline]
    pub fn get_border_width(&self) -> Option<Edges> {
        self.data()?.visual.as_deref()?.border_width
    }
    #[inline]
    pub fn get_border_color(&self) -> Option<Color> {
        self.data()?.visual.as_deref()?.border_color
    }
    #[inline]
    pub fn get_border_style(&self) -> Option<BorderStyle> {
        self.data()?.visual.as_deref()?.border_style
    }
    #[inline]
    pub fn get_radius(&self) -> Option<f64> {
        self.data()?.radius
    }
    #[inline]
    pub fn get_opacity(&self) -> Option<f64> {
        self.data()?.opacity
    }
    #[inline]
    pub fn get_box_shadow(&self) -> Option<BoxShadow> {
        self.data()?.visual.as_deref()?.box_shadow
    }
    #[inline]
    pub fn get_caption_side(&self) -> Option<CaptionSide> {
        self.data()?.overflow.as_deref()?.caption_side
    }

    /// Reject non-finite and invalid geometry at the semantic boundary instead
    /// of letting one engine serialize NaN and another panic inside layout.
    pub fn validate(&self) -> Result<(), &'static str> {
        let Some(data) = self.data() else {
            return Ok(());
        };
        if let Some(grid) = data.grid.as_deref() {
            for tracks in [grid.grid_columns.as_ref(), grid.grid_rows.as_ref()]
                .into_iter()
                .flatten()
            {
                tracks.validate()?;
            }
            for placement in [grid.grid_column, grid.grid_row].into_iter().flatten() {
                placement.validate()?;
            }
        }
        if let Some(sizing) = data.sizing.as_deref() {
            if let Some(ratio) = sizing.aspect_ratio {
                ratio.validate()?;
            }
            if ![sizing.min_width, sizing.min_height]
                .into_iter()
                .flatten()
                .all(Length::is_size)
                || ![sizing.max_width, sizing.max_height]
                    .into_iter()
                    .flatten()
                    .all(Limit::is_size)
            {
                return Err("sizes must be finite and nonnegative");
            }
        }
        if let Some(pos) = data.positioning.as_deref()
            && [pos.top, pos.left, pos.right, pos.bottom]
                .into_iter()
                .flatten()
                .any(|value| !value.is_finite())
        {
            return Err("position offsets must be finite");
        }
        if ![data.width, data.height]
            .into_iter()
            .flatten()
            .all(Length::is_size)
        {
            return Err("sizes must be finite and nonnegative");
        }
        if data.gap.is_some_and(|v| !v.is_finite() || v < 0.0)
            || data.padding.is_some_and(|v| !v.is_nonnegative())
            || data.margin.is_some_and(|v| !v.is_finite())
        {
            return Err("invalid gap, padding or margin");
        }
        if [data.grow, data.shrink]
            .into_iter()
            .flatten()
            .any(|v| !v.is_finite() || v < 0.0)
        {
            return Err("flex factors must be finite and nonnegative");
        }
        if data.font_size.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            return Err("text sizes must be finite and positive");
        }
        if let Some(typo) = data.typography.as_deref() {
            if typo.line_height.is_some_and(|v| !v.is_finite() || v <= 0.0) {
                return Err("text sizes must be finite and positive");
            }
            if typo.letter_spacing.is_some_and(|value| !value.is_finite()) {
                return Err("letter spacing must be finite");
            }
            if typo
                .text_gradient
                .as_ref()
                .is_some_and(|gradient| !gradient.angle.is_finite() || gradient.stops.len() < 2)
            {
                return Err("linear gradients require a finite angle and at least two stops");
            }
            if typo
                .line_clamp
                .is_some_and(|lines| lines == 0 || lines > 256)
            {
                return Err("line clamp must be within 1..=256 lines");
            }
            if typo.font_family.as_ref().is_some_and(|families| {
                families.is_empty()
                    || families
                        .iter()
                        .any(|family| matches!(family, Family::Named(name) if name.is_empty() || name.contains('\0')))
            }) {
                return Err("font families must be nonempty and names must not contain NUL");
            }
            if typo
                .font_weight
                .is_some_and(|v| !v.is_finite() || !(1.0..=1000.0).contains(&v))
            {
                return Err("font weight must be finite and in [1, 1000]");
            }
        }
        if data.radius.is_some_and(|v| !v.is_finite() || v < 0.0) {
            return Err("border widths and radius must be finite and nonnegative");
        }
        if data
            .opacity
            .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err("opacity must be finite and in [0, 1]");
        }
        if let Some(visual) = data.visual.as_deref() {
            if visual
                .background_image
                .as_ref()
                .is_some_and(|gradient| !gradient.angle.is_finite() || gradient.stops.len() < 2)
            {
                return Err("linear gradients require a finite angle and at least two stops");
            }
            if visual.border_width.is_some_and(|v| !v.is_nonnegative()) {
                return Err("border widths and radius must be finite and nonnegative");
            }
            if let Some(BoxShadow::Outset(shadow)) = visual.box_shadow
                && (![shadow.x, shadow.y, shadow.blur, shadow.spread]
                    .into_iter()
                    .all(f64::is_finite)
                    || shadow.blur < 0.0)
            {
                return Err("shadow offsets/spread must be finite and blur finite and nonnegative");
            }
        }
        Ok(())
    }
}
