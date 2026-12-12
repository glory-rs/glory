//! Machine-readable acceptance of the typed inline style contract. This is not
//! a CSS parser, cascade engine, or claim that every HTML stylesheet is portable.
use crate::style::{
    GridGroup, OverflowGroup, PositioningGroup, SizingGroup, StyleData, TypographyGroup,
    VisualGroup,
};
use crate::{
    Align, AspectRatio, BorderStyle, CaptionSide, Display, Family, FieldSizing, FlexDirection,
    FlexWrap, GridPlacement, GridTrack, GridTracks, Justify, Length, Limit, ObjectFit, Overflow,
    PointerEvents, Position, Style, StylePatch, TextOverflow, WhiteSpace,
};

const PROPERTY_WORDS: usize = 2;
const VALUE_WORDS: usize = 2;

const fn mask_all<const N: usize>(count: usize) -> [u64; N] {
    assert!(count <= N * 64);
    let mut words = [0u64; N];
    let mut i = 0;
    while i < N {
        let start = i * 64;
        if count > start {
            let rem = count - start;
            words[i] = if rem >= 64 {
                u64::MAX
            } else {
                (1u64 << rem) - 1
            };
        }
        i += 1;
    }
    words
}
const fn has_bit<const N: usize>(words: [u64; N], bit: u8) -> bool {
    let idx = (bit >> 6) as usize;
    (words[idx] & (1u64 << (bit & 63))) != 0
}
const fn set_bit<const N: usize>(mut words: [u64; N], bit: u8) -> [u64; N] {
    let idx = (bit >> 6) as usize;
    words[idx] |= 1u64 << (bit & 63);
    words
}
const fn clear_bit<const N: usize>(mut words: [u64; N], bit: u8) -> [u64; N] {
    let idx = (bit >> 6) as usize;
    words[idx] &= !(1u64 << (bit & 63));
    words
}

// Getters borrow the larger declarations. Only owned patches may cross the
// copy-on-write boundary. Direction has a distinct public patch name.
macro_rules! declaration_patch {
    (Direction, $v:expr) => {
        StylePatch::FlexDirection(Some($v))
    };
    ($variant:ident, $v:expr) => {
        StylePatch::$variant(Some($v.to_owned()))
    };
}

macro_rules! properties {
    ($($variant:ident => $getter:ident => $css:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Property { $($variant),+ }
        impl Property {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn name(self) -> &'static str { match self { $(Self::$variant => $css),+ } }
        }
        impl Style {
            /// Overlay explicit declarations onto this style. Omitted properties
            /// retain their previous values, including across shared style groups.
            #[must_use]
            pub fn overlay(mut self, overrides: Self) -> Self {
                if self.is_empty() {
                    return overrides;
                }
                if !overrides.is_empty() {
                    $(if let Some(value) = overrides.$getter() {
                        self.apply_patch(declaration_patch!($variant, value));
                    })+
                }
                self
            }

            /// Explicit declarations only, including an explicitly set default.
            pub fn properties(&self) -> impl Iterator<Item = Property> {
                let Some(data) = self.data() else {
                    return [None; Property::ALL.len()].into_iter().flatten();
                };
                // Exhaustive destructuring: adding any field to StyleData or its
                // cold groups requires updating the style profile.
                let StyleData {
                    display: _,
                    flex_direction: _,
                    flex_wrap: _,
                    width: _,
                    height: _,
                    gap: _,
                    padding: _,
                    margin: _,
                    grow: _,
                    shrink: _,
                    align: _,
                    justify: _,
                    color: _,
                    background: _,
                    font_size: _,
                    radius: _,
                    opacity: _,
                    positioning,
                    grid,
                    sizing,
                    overflow,
                    typography,
                    visual,
                } = data;
                if let Some(PositioningGroup {
                    position: _,
                    top: _,
                    left: _,
                    right: _,
                    bottom: _,
                }) = positioning.as_deref()
                {}
                if let Some(GridGroup {
                    grid_columns: _,
                    grid_rows: _,
                    grid_column: _,
                    grid_row: _,
                }) = grid.as_deref()
                {}
                if let Some(SizingGroup {
                    min_width: _,
                    min_height: _,
                    max_width: _,
                    max_height: _,
                    aspect_ratio: _,
                    object_fit: _,
                    field_sizing: _,
                }) = sizing.as_deref()
                {}
                if let Some(OverflowGroup {
                    overflow_x: _,
                    overflow_y: _,
                    scroll_anchor: _,
                    pointer_events: _,
                    caption_side: _,
                }) = overflow.as_deref()
                {}
                if let Some(TypographyGroup {
                    line_height: _,
                    letter_spacing: _,
                    font_family: _,
                    font_weight: _,
                    white_space: _,
                    text_overflow: _,
                    line_clamp: _,
                    text_gradient: _,
                }) = typography.as_deref()
                {}
                if let Some(VisualGroup {
                    background_image: _,
                    border_width: _,
                    border_color: _,
                    border_style: _,
                    box_shadow: _,
                }) = visual.as_deref()
                {}
                [$(self.$getter().map(|_| Property::$variant)),+].into_iter().flatten()
            }
            fn property_mask(&self) -> [u64; PROPERTY_WORDS] {
                let mut words = [0u64; PROPERTY_WORDS];
                let Some(data) = self.data() else {
                    return words;
                };
                macro_rules! mark {
                    ($present:expr, $prop:ident) => {
                        words[(Property::$prop as usize) >> 6] |=
                            u64::from($present) << ((Property::$prop as u8) & 63);
                    };
                }
                mark!(data.display.is_some(), Display);
                mark!(data.flex_direction.is_some(), Direction);
                mark!(data.flex_wrap.is_some(), FlexWrap);
                mark!(data.width.is_some(), Width);
                mark!(data.height.is_some(), Height);
                mark!(data.gap.is_some(), Gap);
                mark!(data.padding.is_some(), Padding);
                mark!(data.margin.is_some(), Margin);
                mark!(data.grow.is_some(), Grow);
                mark!(data.shrink.is_some(), Shrink);
                mark!(data.align.is_some(), Align);
                mark!(data.justify.is_some(), Justify);
                mark!(data.color.is_some(), Color);
                mark!(data.background.is_some(), Background);
                mark!(data.font_size.is_some(), FontSize);
                mark!(data.radius.is_some(), Radius);
                mark!(data.opacity.is_some(), Opacity);
                if let Some(pos) = data.positioning.as_deref() {
                    mark!(pos.position.is_some(), Position);
                    mark!(pos.top.is_some(), Top);
                    mark!(pos.left.is_some(), Left);
                    mark!(pos.right.is_some(), Right);
                    mark!(pos.bottom.is_some(), Bottom);
                }
                if let Some(g) = data.grid.as_deref() {
                    mark!(g.grid_columns.is_some(), GridColumns);
                    mark!(g.grid_rows.is_some(), GridRows);
                    mark!(g.grid_column.is_some(), GridColumn);
                    mark!(g.grid_row.is_some(), GridRow);
                }
                if let Some(s) = data.sizing.as_deref() {
                    mark!(s.min_width.is_some(), MinWidth);
                    mark!(s.min_height.is_some(), MinHeight);
                    mark!(s.max_width.is_some(), MaxWidth);
                    mark!(s.max_height.is_some(), MaxHeight);
                    mark!(s.aspect_ratio.is_some(), AspectRatio);
                    mark!(s.object_fit.is_some(), ObjectFit);
                    mark!(s.field_sizing.is_some(), FieldSizing);
                }
                if let Some(o) = data.overflow.as_deref() {
                    mark!(o.overflow_x.is_some(), OverflowX);
                    mark!(o.overflow_y.is_some(), OverflowY);
                    mark!(o.scroll_anchor.is_some(), ScrollAnchor);
                    mark!(o.pointer_events.is_some(), PointerEvents);
                    mark!(o.caption_side.is_some(), CaptionSide);
                }
                if let Some(t) = data.typography.as_deref() {
                    mark!(t.line_height.is_some(), LineHeight);
                    mark!(t.letter_spacing.is_some(), LetterSpacing);
                    mark!(t.font_family.is_some(), FontFamily);
                    mark!(t.font_weight.is_some(), FontWeight);
                    mark!(t.white_space.is_some(), WhiteSpace);
                    mark!(t.text_overflow.is_some(), TextOverflow);
                    mark!(t.line_clamp.is_some(), LineClamp);
                    mark!(t.text_gradient.is_some(), TextGradient);
                }
                if let Some(v) = data.visual.as_deref() {
                    mark!(v.background_image.is_some(), BackgroundImage);
                    mark!(v.border_width.is_some(), BorderWidth);
                    mark!(v.border_color.is_some(), BorderColor);
                    mark!(v.border_style.is_some(), BorderStyle);
                    mark!(v.box_shadow.is_some(), BoxShadow);
                }
                words
            }
        }
    };
}
properties! {
    Position => get_position => "position", Top => get_top => "top", Left => get_left => "left",
    Display => get_display => "display",
    GridColumns => get_grid_columns => "grid-template-columns", GridRows => get_grid_rows => "grid-template-rows",
    GridColumn => get_grid_column => "grid-column", GridRow => get_grid_row => "grid-row", AspectRatio => get_aspect_ratio => "aspect-ratio",
    ObjectFit => get_object_fit => "object-fit",
    PointerEvents => get_pointer_events => "pointer-events",
    Direction => get_flex_direction => "flex-direction",
    FlexWrap => get_flex_wrap => "flex-wrap",
    Width => get_width => "width", Height => get_height => "height",
    MinWidth => get_min_width => "min-width", MinHeight => get_min_height => "min-height",
    MaxWidth => get_max_width => "max-width", MaxHeight => get_max_height => "max-height",
    Gap => get_gap => "gap", Padding => get_padding => "padding", Margin => get_margin => "margin",
    Grow => get_grow => "flex-grow", Shrink => get_shrink => "flex-shrink",
    Align => get_align => "align-items", Justify => get_justify => "justify-content",
    OverflowX => get_overflow_x => "overflow-x", OverflowY => get_overflow_y => "overflow-y",
    ScrollAnchor => get_scroll_anchor => "overflow-anchor", Color => get_color => "color",
    Background => get_background => "background-color", BackgroundImage => get_background_image => "background-image", TextGradient => get_text_gradient => "text-gradient", FontSize => get_font_size => "font-size",
    LineHeight => get_line_height => "line-height",
    LetterSpacing => get_letter_spacing => "letter-spacing",
    FontFamily => get_font_family => "font-family", FontWeight => get_font_weight => "font-weight",
    WhiteSpace => get_white_space => "white-space", TextOverflow => get_text_overflow => "text-overflow", LineClamp => get_line_clamp => "line-clamp", FieldSizing => get_field_sizing => "field-sizing", BorderWidth => get_border_width => "border-width",
    BorderColor => get_border_color => "border-color", BorderStyle => get_border_style => "border-style",
    Radius => get_radius => "border-radius", Opacity => get_opacity => "opacity", BoxShadow => get_box_shadow => "box-shadow",
    Right => get_right => "right", Bottom => get_bottom => "bottom",
    CaptionSide => get_caption_side => "caption-side",
}

macro_rules! values {
    ($($variant:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Value { $($variant),+ }
        impl Value { pub const ALL: &'static [Self] = &[$(Self::$variant),+]; }
    };
}
values! {
    Auto, Px, Percent, Block, Flex, InlineFlex, None, Static, Relative, Absolute, Sticky,
    Visible, Hidden, Clip, OverflowAuto, Scroll, AnchorAuto, AnchorNone,
    Start, End, Center, AlignStretch, CaptionTop, CaptionBottom,
    BorderDashed, Between, Around, Evenly, Row, Column,
    Normal, NoWrap, Pre, PreWrap, BorderNone, BorderSolid,
    FontNamed, Serif, Sans, Mono, System, Cursive, Fantasy, FieldFixed, FieldContent,
    ShadowNone, ShadowOutset, BorderDotted, FlexWrap,
    TextClip, TextEllipsis,
    Grid, TrackList, Fr, PlacementSpan, PlacementAt, Ratio,
    FitFill, FitContain, FitCover, FitNone, FitScaleDown,
    Fixed, Ch,
}
macro_rules! convert {
    ($ty:ty, $($from:ident => $to:ident),+ $(,)?) => {
        impl From<$ty> for Value {
            fn from(value: $ty) -> Self { match value { $(<$ty>::$from => Self::$to),+ } }
        }
    };
}
convert!(Display, Block => Block, Flex => Flex, InlineFlex => InlineFlex, Grid => Grid, None => None);
convert!(Position, Static => Static, Relative => Relative, Absolute => Absolute, Sticky => Sticky, Fixed => Fixed);
convert!(Overflow, Visible => Visible, Hidden => Hidden, Clip => Clip, Auto => OverflowAuto, Scroll => Scroll);
convert!(Align, Start => Start, End => End, Center => Center, Stretch => AlignStretch);
convert!(Justify, Start => Start, End => End, Center => Center, Between => Between, Around => Around, Evenly => Evenly);
convert!(FlexDirection, Row => Row, Column => Column);
convert!(FlexWrap, NoWrap => NoWrap, Wrap => FlexWrap);
convert!(WhiteSpace, Normal => Normal, NoWrap => NoWrap, Pre => Pre, PreWrap => PreWrap);
convert!(ObjectFit, Fill => FitFill, Contain => FitContain, Cover => FitCover, None => FitNone, ScaleDown => FitScaleDown);
convert!(TextOverflow, Clip => TextClip, Ellipsis => TextEllipsis);
convert!(PointerEvents, Auto => Auto, None => None);
convert!(FieldSizing, Fixed => FieldFixed, Content => FieldContent);
convert!(BorderStyle, None => BorderNone, Solid => BorderSolid, Dashed => BorderDashed, Dotted => BorderDotted);
convert!(CaptionSide, Top => CaptionTop, Bottom => CaptionBottom);
impl From<&Family> for Value {
    fn from(value: &Family) -> Self {
        match value {
            Family::Named(_) => Self::FontNamed,
            Family::Serif => Self::Serif,
            Family::Sans => Self::Sans,
            Family::Mono => Self::Mono,
            Family::System => Self::System,
            Family::Cursive => Self::Cursive,
            Family::Fantasy => Self::Fantasy,
        }
    }
}
impl From<Length> for Value {
    fn from(value: Length) -> Self {
        match value {
            Length::Auto => Self::Auto,
            Length::Px(_) => Self::Px,
            Length::Percent(_) => Self::Percent,
            Length::Ch(_) => Self::Ch,
            Length::ChPx { .. } => Self::Ch,
        }
    }
}
impl From<&GridTracks> for Value {
    fn from(value: &GridTracks) -> Self {
        match value {
            GridTracks::None => Self::None,
            GridTracks::Tracks(_) => Self::TrackList,
        }
    }
}
impl From<GridTrack> for Value {
    fn from(value: GridTrack) -> Self {
        match value {
            GridTrack::Auto => Self::Auto,
            GridTrack::Px(_) => Self::Px,
            GridTrack::Percent(_) => Self::Percent,
            GridTrack::Fr(_) => Self::Fr,
        }
    }
}
impl From<GridPlacement> for Value {
    fn from(value: GridPlacement) -> Self {
        match value {
            GridPlacement::Auto => Self::Auto,
            GridPlacement::Span(_) => Self::PlacementSpan,
            GridPlacement::At { .. } => Self::PlacementAt,
        }
    }
}
impl From<AspectRatio> for Value {
    fn from(value: AspectRatio) -> Self {
        match value {
            AspectRatio::Auto => Self::Auto,
            AspectRatio::Ratio(_) => Self::Ratio,
        }
    }
}
impl From<Limit> for Value {
    fn from(value: Limit) -> Self {
        match value {
            Limit::None => Self::None,
            Limit::Px(_) => Self::Px,
            Limit::Percent(_) => Self::Percent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsupported {
    pub property: Property,
    /// None means the entire property is unsupported; Some identifies its value.
    pub value: Option<Value>,
}

/// A conservative acceptance declaration. Advertising a property accepts its
/// valid numeric domain; finite enum/unit restrictions can be declared separately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    properties: [u64; PROPERTY_WORDS],
    values: [u64; VALUE_WORDS],
}
const _: () = {
    assert!(Property::ALL.len() <= PROPERTY_WORDS * 64);
    assert!(Value::ALL.len() <= VALUE_WORDS * 64);
};
impl Support {
    pub const NONE: Self = Self {
        properties: [0; PROPERTY_WORDS],
        values: [0; VALUE_WORDS],
    };
    pub const ALL: Self = Self {
        properties: mask_all(Property::ALL.len()),
        values: mask_all(Value::ALL.len()),
    };
    pub const fn supports_property(self, property: Property) -> bool {
        has_bit(self.properties, property as u8)
    }
    pub const fn supports_value(self, value: Value) -> bool {
        has_bit(self.values, value as u8)
    }
    pub const fn with_property(self, property: Property) -> Self {
        Self {
            properties: set_bit(self.properties, property as u8),
            ..self
        }
    }
    pub const fn without_property(self, property: Property) -> Self {
        Self {
            properties: clear_bit(self.properties, property as u8),
            ..self
        }
    }
    pub const fn with_value(self, value: Value) -> Self {
        Self {
            values: set_bit(self.values, value as u8),
            ..self
        }
    }
    pub const fn without_value(self, value: Value) -> Self {
        Self {
            values: clear_bit(self.values, value as u8),
            ..self
        }
    }
    pub const fn union(self, other: Self) -> Self {
        let mut properties = [0; PROPERTY_WORDS];
        let mut i = 0;
        while i < PROPERTY_WORDS {
            properties[i] = self.properties[i] | other.properties[i];
            i += 1;
        }
        let mut values = [0; VALUE_WORDS];
        let mut j = 0;
        while j < VALUE_WORDS {
            values[j] = self.values[j] | other.values[j];
            j += 1;
        }
        Self { properties, values }
    }
    pub const fn intersection(self, other: Self) -> Self {
        let mut properties = [0; PROPERTY_WORDS];
        let mut i = 0;
        while i < PROPERTY_WORDS {
            properties[i] = self.properties[i] & other.properties[i];
            i += 1;
        }
        let mut values = [0; VALUE_WORDS];
        let mut j = 0;
        while j < VALUE_WORDS {
            values[j] = self.values[j] & other.values[j];
            j += 1;
        }
        Self { properties, values }
    }
    pub const fn contains(self, other: Self) -> bool {
        let mut i = 0;
        while i < PROPERTY_WORDS {
            if (self.properties[i] & other.properties[i]) != other.properties[i] {
                return false;
            }
            i += 1;
        }
        let mut j = 0;
        while j < VALUE_WORDS {
            if (self.values[j] & other.values[j]) != other.values[j] {
                return false;
            }
            j += 1;
        }
        true
    }

    /// Check support, not numeric validity; call Style::validate for the latter.
    pub fn check(self, style: &Style) -> Result<(), Unsupported> {
        if self == Self::ALL || style.is_empty() {
            return Ok(());
        }
        let Some(data) = style.data() else {
            return Ok(());
        };
        if self.properties != Self::ALL.properties {
            let present = style.property_mask();
            for (word_index, (&present_word, &allowed_word)) in
                present.iter().zip(&self.properties).enumerate()
            {
                let disallowed = present_word & !allowed_word;
                if disallowed != 0 {
                    return Err(Unsupported {
                        property: Property::ALL
                            [word_index * 64 + disallowed.trailing_zeros() as usize],
                        value: None,
                    });
                }
            }
        }
        if self.values == Self::ALL.values {
            return Ok(());
        }
        let require = |property: Property, value: Value| -> Result<(), Unsupported> {
            if self.supports_value(value) {
                Ok(())
            } else {
                Err(Unsupported {
                    property,
                    value: Some(value),
                })
            }
        };
        let check_length = |property: Property, value: Length| -> Result<(), Unsupported> {
            require(property, value.into())?;
            if matches!(value, Length::ChPx { .. }) {
                require(property, Value::Px)?;
            }
            Ok(())
        };
        if let Some(o) = data.overflow.as_deref() {
            if let Some(v) = o.caption_side {
                require(Property::CaptionSide, v.into())?;
            }
            if let Some(v) = o.pointer_events {
                require(Property::PointerEvents, v.into())?;
            }
            if let Some(v) = o.overflow_x {
                require(Property::OverflowX, v.into())?;
            }
            if let Some(v) = o.overflow_y {
                require(Property::OverflowY, v.into())?;
            }
            if let Some(v) = o.scroll_anchor {
                require(
                    Property::ScrollAnchor,
                    if v {
                        Value::AnchorAuto
                    } else {
                        Value::AnchorNone
                    },
                )?;
            }
        }
        if let Some(pos) = data.positioning.as_deref() {
            if let Some(v) = pos.position {
                require(Property::Position, v.into())?;
            }
            if let Some(v) = pos.top {
                check_length(Property::Top, v)?;
            }
            if let Some(v) = pos.left {
                check_length(Property::Left, v)?;
            }
            if let Some(v) = pos.right {
                check_length(Property::Right, v)?;
            }
            if let Some(v) = pos.bottom {
                check_length(Property::Bottom, v)?;
            }
        }
        if let Some(v) = data.display {
            require(Property::Display, v.into())?;
        }
        if let Some(g) = data.grid.as_deref() {
            if let Some(v) = g.grid_columns.as_ref() {
                require(Property::GridColumns, v.into())?;
                if let GridTracks::Tracks(tracks) = v {
                    for track in tracks {
                        require(Property::GridColumns, (*track).into())?;
                    }
                }
            }
            if let Some(v) = g.grid_rows.as_ref() {
                require(Property::GridRows, v.into())?;
                if let GridTracks::Tracks(tracks) = v {
                    for track in tracks {
                        require(Property::GridRows, (*track).into())?;
                    }
                }
            }
            if let Some(v) = g.grid_column {
                require(Property::GridColumn, v.into())?;
            }
            if let Some(v) = g.grid_row {
                require(Property::GridRow, v.into())?;
            }
        }
        if let Some(s) = data.sizing.as_deref() {
            if let Some(v) = s.object_fit {
                require(Property::ObjectFit, v.into())?;
            }
            if let Some(v) = s.aspect_ratio {
                require(Property::AspectRatio, v.into())?;
            }
            if let Some(v) = s.min_width {
                check_length(Property::MinWidth, v)?;
            }
            if let Some(v) = s.min_height {
                check_length(Property::MinHeight, v)?;
            }
            if let Some(v) = s.max_width {
                require(Property::MaxWidth, v.into())?;
            }
            if let Some(v) = s.max_height {
                require(Property::MaxHeight, v.into())?;
            }
            if let Some(v) = s.field_sizing {
                require(Property::FieldSizing, v.into())?;
            }
        }
        if let Some(v) = data.flex_direction {
            require(Property::Direction, v.into())?;
        }
        if let Some(v) = data.flex_wrap {
            require(Property::FlexWrap, v.into())?;
        }
        if let Some(v) = data.width {
            check_length(Property::Width, v)?;
        }
        if let Some(v) = data.height {
            check_length(Property::Height, v)?;
        }
        if let Some(v) = data.align {
            require(Property::Align, v.into())?;
        }
        if let Some(v) = data.justify {
            require(Property::Justify, v.into())?;
        }
        if data.gap.is_some() {
            require(Property::Gap, Value::Px)?;
        }
        if data.padding.is_some() {
            require(Property::Padding, Value::Px)?;
        }
        if data.margin.is_some() {
            require(Property::Margin, Value::Px)?;
        }
        if data.font_size.is_some() {
            require(Property::FontSize, Value::Px)?;
        }
        if data.radius.is_some() {
            require(Property::Radius, Value::Px)?;
        }
        if let Some(t) = data.typography.as_deref() {
            if t.line_height.is_some() {
                require(Property::LineHeight, Value::Px)?;
            }
            if t.letter_spacing.is_some() {
                require(Property::LetterSpacing, Value::Px)?;
            }
            if let Some(v) = t.white_space {
                require(Property::WhiteSpace, v.into())?;
            }
            if let Some(v) = t.text_overflow {
                require(Property::TextOverflow, v.into())?;
            }
            for family in t.font_family.iter().flatten() {
                require(Property::FontFamily, family.into())?;
            }
        }
        if let Some(vis) = data.visual.as_deref() {
            if let Some(v) = vis.border_style {
                require(Property::BorderStyle, v.into())?;
            }
            if vis.border_width.is_some() {
                require(Property::BorderWidth, Value::Px)?;
            }
            if let Some(shadow) = vis.box_shadow {
                require(
                    Property::BoxShadow,
                    match shadow {
                        crate::BoxShadow::None => Value::ShadowNone,
                        crate::BoxShadow::Outset(_) => Value::ShadowOutset,
                    },
                )?;
                if matches!(shadow, crate::BoxShadow::Outset(_)) {
                    require(Property::BoxShadow, Value::Px)?;
                }
            }
        }
        Ok(())
    }

    /// Check support for a single-property [`StylePatch`] without constructing
    /// or cloning a full [`Style`]. Clearing (`None`) is always supported.
    pub fn check_patch(self, patch: &StylePatch) -> Result<(), Unsupported> {
        if self == Self::ALL {
            return Ok(());
        }
        let property = patch.property();
        let is_clear = matches!(
            patch,
            StylePatch::Position(None)
                | StylePatch::Top(None)
                | StylePatch::Left(None)
                | StylePatch::Right(None)
                | StylePatch::Bottom(None)
                | StylePatch::Display(None)
                | StylePatch::GridColumns(None)
                | StylePatch::GridRows(None)
                | StylePatch::GridColumn(None)
                | StylePatch::GridRow(None)
                | StylePatch::AspectRatio(None)
                | StylePatch::ObjectFit(None)
                | StylePatch::PointerEvents(None)
                | StylePatch::FlexDirection(None)
                | StylePatch::FlexWrap(None)
                | StylePatch::Width(None)
                | StylePatch::Height(None)
                | StylePatch::MinWidth(None)
                | StylePatch::MinHeight(None)
                | StylePatch::MaxWidth(None)
                | StylePatch::MaxHeight(None)
                | StylePatch::Gap(None)
                | StylePatch::Padding(None)
                | StylePatch::Margin(None)
                | StylePatch::Grow(None)
                | StylePatch::Shrink(None)
                | StylePatch::Align(None)
                | StylePatch::Justify(None)
                | StylePatch::OverflowX(None)
                | StylePatch::OverflowY(None)
                | StylePatch::ScrollAnchor(None)
                | StylePatch::Color(None)
                | StylePatch::Background(None)
                | StylePatch::BackgroundImage(None)
                | StylePatch::TextGradient(None)
                | StylePatch::FontSize(None)
                | StylePatch::LineHeight(None)
                | StylePatch::LetterSpacing(None)
                | StylePatch::FontFamily(None)
                | StylePatch::FontWeight(None)
                | StylePatch::WhiteSpace(None)
                | StylePatch::TextOverflow(None)
                | StylePatch::LineClamp(None)
                | StylePatch::FieldSizing(None)
                | StylePatch::BorderWidth(None)
                | StylePatch::BorderColor(None)
                | StylePatch::BorderStyle(None)
                | StylePatch::Radius(None)
                | StylePatch::Opacity(None)
                | StylePatch::BoxShadow(None)
                | StylePatch::CaptionSide(None)
        );
        if is_clear {
            return Ok(());
        }
        if !self.supports_property(property) {
            return Err(Unsupported {
                property,
                value: None,
            });
        }
        if self.values == Self::ALL.values {
            return Ok(());
        }
        let require = |value: Value| -> Result<(), Unsupported> {
            if self.supports_value(value) {
                Ok(())
            } else {
                Err(Unsupported {
                    property,
                    value: Some(value),
                })
            }
        };
        let check_length = |value: Length| -> Result<(), Unsupported> {
            require(value.into())?;
            if matches!(value, Length::ChPx { .. }) {
                require(Value::Px)?;
            }
            Ok(())
        };
        match patch {
            StylePatch::Position(Some(v)) => require((*v).into()),
            StylePatch::Top(Some(v))
            | StylePatch::Left(Some(v))
            | StylePatch::Right(Some(v))
            | StylePatch::Bottom(Some(v))
            | StylePatch::Width(Some(v))
            | StylePatch::Height(Some(v))
            | StylePatch::MinWidth(Some(v))
            | StylePatch::MinHeight(Some(v)) => check_length(*v),
            StylePatch::Display(Some(v)) => require((*v).into()),
            StylePatch::GridColumns(Some(v)) | StylePatch::GridRows(Some(v)) => {
                require(v.into())?;
                if let GridTracks::Tracks(tracks) = v {
                    for track in tracks {
                        require((*track).into())?;
                    }
                }
                Ok(())
            }
            StylePatch::GridColumn(Some(v)) | StylePatch::GridRow(Some(v)) => require((*v).into()),
            StylePatch::AspectRatio(Some(v)) => require((*v).into()),
            StylePatch::ObjectFit(Some(v)) => require((*v).into()),
            StylePatch::PointerEvents(Some(v)) => require((*v).into()),
            StylePatch::FlexDirection(Some(v)) => require((*v).into()),
            StylePatch::FlexWrap(Some(v)) => require((*v).into()),
            StylePatch::MaxWidth(Some(v)) | StylePatch::MaxHeight(Some(v)) => require((*v).into()),
            StylePatch::Gap(Some(_))
            | StylePatch::Padding(Some(_))
            | StylePatch::Margin(Some(_))
            | StylePatch::FontSize(Some(_))
            | StylePatch::LineHeight(Some(_))
            | StylePatch::LetterSpacing(Some(_))
            | StylePatch::BorderWidth(Some(_))
            | StylePatch::Radius(Some(_)) => require(Value::Px),
            StylePatch::Align(Some(v)) => require((*v).into()),
            StylePatch::Justify(Some(v)) => require((*v).into()),
            StylePatch::OverflowX(Some(v)) | StylePatch::OverflowY(Some(v)) => require((*v).into()),
            StylePatch::ScrollAnchor(Some(v)) => require(if *v {
                Value::AnchorAuto
            } else {
                Value::AnchorNone
            }),
            StylePatch::FontFamily(Some(families)) => {
                for family in families {
                    require(family.into())?;
                }
                Ok(())
            }
            StylePatch::WhiteSpace(Some(v)) => require((*v).into()),
            StylePatch::TextOverflow(Some(v)) => require((*v).into()),
            StylePatch::FieldSizing(Some(v)) => require((*v).into()),
            StylePatch::BorderStyle(Some(v)) => require((*v).into()),
            StylePatch::BoxShadow(Some(shadow)) => {
                require(match shadow {
                    crate::BoxShadow::None => Value::ShadowNone,
                    crate::BoxShadow::Outset(_) => Value::ShadowOutset,
                })?;
                if matches!(shadow, crate::BoxShadow::Outset(_)) {
                    require(Value::Px)?;
                }
                Ok(())
            }
            StylePatch::CaptionSide(Some(v)) => require((*v).into()),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Css {
    #[default]
    None,
    /// HTML-family CSS, interpreted by the selected engine with its own coverage.
    Html,
    /// A named toolkit dialect; it must not be presented as HTML/portable CSS.
    Toolkit(&'static str),
}

/// Per-renderer, immutable for an App lifetime. Version identifies this profile,
/// not an upstream engine release or a promise of cross-engine pixel equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: &'static str,
    pub version: u32,
    pub inline: Support,
    pub css: Css,
}
impl Profile {
    pub const NONE: Self = Self {
        name: "none",
        version: 1,
        inline: Support::NONE,
        css: Css::None,
    };
    /// Reference storage accepts typed declarations but performs no CSS/layout.
    pub const RECORD: Self = Self {
        name: "record",
        version: 14,
        inline: Support::ALL,
        css: Css::None,
    };
    /// Common HTML lowering accepts the current typed subset. Host CSS coverage
    /// remains engine-specific; this is not a complete stylesheet validator.
    pub const HTML: Self = Self {
        name: "html",
        version: 14,
        inline: Support::ALL,
        css: Css::Html,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, Edges};

    #[test]
    fn maximum_limit_keywords_and_units_obey_the_selected_profile() {
        for (limit, value) in [
            (Limit::None, Value::None),
            (Limit::Px(20.0), Value::Px),
            (Limit::Percent(50.0), Value::Percent),
        ] {
            for (style, property) in [
                (Style::new().max_width(limit), Property::MaxWidth),
                (Style::new().max_height(limit), Property::MaxHeight),
            ] {
                assert!(Profile::HTML.inline.check(&style).is_ok());
                assert!(Profile::RECORD.inline.check(&style).is_ok());
                assert_eq!(
                    Support::ALL.without_value(value).check(&style),
                    Err(Unsupported {
                        property,
                        value: Some(value)
                    })
                );
                assert_eq!(
                    Support::ALL.without_property(property).check(&style),
                    Err(Unsupported {
                        property,
                        value: None
                    })
                );
            }
        }
        assert_eq!((Profile::HTML.version, Profile::RECORD.version), (14, 14));
    }

    #[test]
    fn overlay_distinguishes_omission_from_explicit_defaults() {
        let base = Style::new()
            .width(Length::Px(12.0))
            .max_width(Limit::Px(20.0))
            .font_family([Family::Mono])
            .grow(3.0);
        let overrides = Style::new().max_width(Limit::None).grow(0.0);
        let result = base.clone().overlay(overrides.clone());
        assert_eq!(result, base.clone().max_width(Limit::None).grow(0.0));
        assert_eq!(base.get_grow(), Some(3.0));
        assert_eq!(base.clone().overlay(Style::new()), base);
        assert_eq!(Style::new().overlay(overrides.clone()), overrides);
    }

    #[test]
    fn every_declared_property_can_be_queried_and_rejected_independently() {
        let style = Style::new()
            .position(Position::Relative)
            .top(Length::Auto)
            .left(Length::Px(-1.0))
            .right(Length::Auto)
            .bottom(Length::Percent(12.0))
            .display(Display::Flex)
            .grid_columns(GridTracks::Tracks(vec![GridTrack::Fr(1.0)]))
            .grid_rows(GridTracks::None)
            .grid_column(GridPlacement::At { start: 1, span: 1 })
            .grid_row(GridPlacement::Span(1))
            .aspect_ratio(AspectRatio::Ratio(2.0))
            .object_fit(ObjectFit::Cover)
            .pointer_events(PointerEvents::None)
            .flex_direction(FlexDirection::Row)
            .flex_wrap(FlexWrap::Wrap)
            .width(Length::Percent(100.0))
            .height(Length::Auto)
            .min_width(Length::Px(1.0))
            .min_height(Length::Auto)
            .max_width(Limit::None)
            .max_height(Limit::Px(999.0))
            .gap(2.0)
            .padding(Edges::all(2.0))
            .margin(Edges::all(-1.0))
            .grow(1.0)
            .shrink(1.0)
            .align(Align::Center)
            .justify(Justify::Evenly)
            .overflow_x(Overflow::Clip)
            .overflow_y(Overflow::Auto)
            .scroll_anchor(false)
            .color(Color(0, 0, 0, 255))
            .background(Color(255, 255, 255, 255))
            .background_image(crate::LinearGradient {
                angle: 90.0,
                stops: vec![Color(0, 0, 0, 0), Color(255, 255, 255, 255)],
            })
            .text_gradient(crate::LinearGradient {
                angle: 45.0,
                stops: vec![Color(255, 0, 0, 255), Color(0, 0, 255, 255)],
            })
            .font_size(16.0)
            .line_height(24.0)
            .letter_spacing(2.0)
            .font_family(vec![Family::System])
            .font_weight(450.5)
            .white_space(WhiteSpace::PreWrap)
            .text_overflow(TextOverflow::Ellipsis)
            .line_clamp(3)
            .field_sizing(FieldSizing::Content)
            .border_width(Edges::all(1.0))
            .border_color(Color(0, 0, 0, 255))
            .border_style(BorderStyle::Solid)
            .radius(4.0)
            .opacity(0.5)
            .box_shadow(crate::BoxShadow::None)
            .caption_side(CaptionSide::Top);
        // Start nonempty so every generated setter participates.
        assert_eq!(Style::new().grow(0.0).overlay(style.clone()), style);

        style.validate().unwrap();
        assert_eq!(style.properties().collect::<Vec<_>>(), Property::ALL);
        assert_eq!(Support::ALL.check(&style), Ok(()));
        for property in Property::ALL {
            assert!(!property.name().is_empty());
            assert_eq!(
                Support::ALL.without_property(*property).check(&style),
                Err(Unsupported {
                    property: *property,
                    value: None
                })
            );
        }
        assert_eq!(Support::NONE.check(&Style::default()), Ok(()));
        assert_eq!(Style::default().properties().count(), 0);
    }

    #[test]
    fn canonical_css_keywords_use_word_array_masks_with_headroom_and_set_algebra() {
        assert_eq!(
            std::mem::size_of::<Support>(),
            (PROPERTY_WORDS + VALUE_WORDS) * std::mem::size_of::<u64>()
        );
        assert!(Property::ALL.len() <= PROPERTY_WORDS * 64);
        assert!(Value::ALL.len() >= 64 && Value::ALL.len() <= VALUE_WORDS * 64);
        // Verify cross-word indexing helper across both 64-bit words.
        assert_eq!(mask_all::<2>(0), [0, 0]);
        assert_eq!(mask_all::<2>(64), [u64::MAX, 0]);
        assert_eq!(mask_all::<2>(65), [u64::MAX, 1]);
        assert_eq!(mask_all::<2>(128), [u64::MAX, u64::MAX]);
        assert!(has_bit(set_bit([0u64; 2], 64), 64));
        assert!(!has_bit(clear_bit(set_bit([0u64; 2], 127), 127), 127));
        let a = Support::NONE
            .with_property(Property::Width)
            .with_value(Value::Px);
        let b = Support::NONE
            .with_property(Property::Height)
            .with_value(Value::Ch);
        let combined = a.union(b);
        assert!(combined.contains(a) && combined.contains(b));
        assert!(!a.contains(combined));
        assert_eq!(combined.intersection(a), a);
        assert_eq!(a.intersection(b), Support::NONE);
        assert!(Support::ALL.contains(combined));
        for (property, value, style) in [
            (
                Property::Justify,
                Value::Start,
                (Style::new()).justify(Justify::Start),
            ),
            (
                Property::Justify,
                Value::End,
                (Style::new()).justify(Justify::End),
            ),
            (
                Property::Justify,
                Value::Center,
                (Style::new()).justify(Justify::Center),
            ),
            (
                Property::FlexWrap,
                Value::NoWrap,
                Style::new().flex_wrap(FlexWrap::NoWrap),
            ),
        ] {
            assert_eq!(Support::ALL.check(&style), Ok(()));
            assert_eq!(
                Support::ALL.without_property(property).check(&style),
                Err(Unsupported {
                    property,
                    value: None
                })
            );
            assert_eq!(
                Support::ALL.without_value(value).check(&style),
                Err(Unsupported {
                    property,
                    value: Some(value)
                })
            );
        }
    }

    #[test]
    fn finite_enum_values_and_length_units_are_all_checked() {
        for value in Value::ALL {
            let (property, style) = match value {
                Value::FitFill => (
                    Property::ObjectFit,
                    Style::new().object_fit(ObjectFit::Fill),
                ),
                Value::FitContain => (
                    Property::ObjectFit,
                    Style::new().object_fit(ObjectFit::Contain),
                ),
                Value::FitCover => (
                    Property::ObjectFit,
                    Style::new().object_fit(ObjectFit::Cover),
                ),
                Value::FitNone => (
                    Property::ObjectFit,
                    Style::new().object_fit(ObjectFit::None),
                ),
                Value::FitScaleDown => (
                    Property::ObjectFit,
                    Style::new().object_fit(ObjectFit::ScaleDown),
                ),
                Value::TextClip => (
                    Property::TextOverflow,
                    Style::new().text_overflow(TextOverflow::Clip),
                ),
                Value::TextEllipsis => (
                    Property::TextOverflow,
                    Style::new().text_overflow(TextOverflow::Ellipsis),
                ),
                Value::FlexWrap => (Property::FlexWrap, Style::new().flex_wrap(FlexWrap::Wrap)),
                Value::ShadowNone => (
                    Property::BoxShadow,
                    Style::new().box_shadow(crate::BoxShadow::None),
                ),
                Value::ShadowOutset => (
                    Property::BoxShadow,
                    Style::new().box_shadow(crate::BoxShadow::Outset(crate::Shadow {
                        x: 0.0,
                        y: 2.0,
                        blur: 4.0,
                        spread: 0.0,
                        color: Color(0, 0, 0, 30),
                    })),
                ),
                Value::FieldFixed => (
                    Property::FieldSizing,
                    Style::new().field_sizing(FieldSizing::Fixed),
                ),
                Value::FieldContent => (
                    Property::FieldSizing,
                    Style::new().field_sizing(FieldSizing::Content),
                ),
                Value::Auto => (Property::Width, Style::new().width(Length::Auto)),
                Value::Px => (Property::Width, Style::new().width(Length::Px(1.0))),
                Value::Percent => (Property::Width, Style::new().width(Length::Percent(1.0))),
                Value::Block => (Property::Display, Style::new().display(Display::Block)),
                Value::Flex => (Property::Display, Style::new().display(Display::Flex)),
                Value::Grid => (Property::Display, Style::new().display(Display::Grid)),
                Value::TrackList => (
                    Property::GridColumns,
                    Style::new().grid_columns(GridTracks::Tracks(vec![GridTrack::Auto])),
                ),
                Value::Fr => (
                    Property::GridRows,
                    Style::new().grid_rows(GridTracks::Tracks(vec![GridTrack::Fr(1.0)])),
                ),
                Value::PlacementSpan => (
                    Property::GridRow,
                    Style::new().grid_row(GridPlacement::Span(1)),
                ),
                Value::PlacementAt => (
                    Property::GridColumn,
                    Style::new().grid_column(GridPlacement::At { start: 1, span: 1 }),
                ),
                Value::Ratio => (
                    Property::AspectRatio,
                    Style::new().aspect_ratio(AspectRatio::Ratio(1.0)),
                ),
                Value::InlineFlex => (Property::Display, Style::new().display(Display::InlineFlex)),
                Value::None => (Property::Display, Style::new().display(Display::None)),
                Value::Static => (Property::Position, Style::new().position(Position::Static)),
                Value::Relative => (
                    Property::Position,
                    Style::new().position(Position::Relative),
                ),
                Value::Absolute => (
                    Property::Position,
                    Style::new().position(Position::Absolute),
                ),
                Value::Sticky => (Property::Position, Style::new().position(Position::Sticky)),
                Value::Fixed => (Property::Position, Style::new().position(Position::Fixed)),
                Value::Ch => (Property::Width, Style::new().width(Length::Ch(1.0))),
                Value::Visible => (
                    Property::OverflowY,
                    Style::new().overflow_y(Overflow::Visible),
                ),
                Value::Hidden => (
                    Property::OverflowY,
                    Style::new().overflow_y(Overflow::Hidden),
                ),
                Value::Clip => (Property::OverflowY, Style::new().overflow_y(Overflow::Clip)),
                Value::OverflowAuto => {
                    (Property::OverflowY, Style::new().overflow_y(Overflow::Auto))
                }
                Value::Scroll => (
                    Property::OverflowY,
                    Style::new().overflow_y(Overflow::Scroll),
                ),
                Value::AnchorAuto => (Property::ScrollAnchor, Style::new().scroll_anchor(true)),
                Value::AnchorNone => (Property::ScrollAnchor, Style::new().scroll_anchor(false)),
                Value::Start => (Property::Align, (Style::new()).align(Align::Start)),
                Value::End => (Property::Align, (Style::new()).align(Align::End)),
                Value::Center => (Property::Align, (Style::new()).align(Align::Center)),
                Value::AlignStretch => (Property::Align, (Style::new()).align(Align::Stretch)),
                Value::Between => (Property::Justify, (Style::new()).justify(Justify::Between)),
                Value::Around => (Property::Justify, (Style::new()).justify(Justify::Around)),
                Value::Evenly => (Property::Justify, (Style::new()).justify(Justify::Evenly)),
                Value::Row => (
                    Property::Direction,
                    Style::new().flex_direction(FlexDirection::Row),
                ),
                Value::Column => (
                    Property::Direction,
                    Style::new().flex_direction(FlexDirection::Column),
                ),
                Value::Normal => (
                    Property::WhiteSpace,
                    Style::new().white_space(WhiteSpace::Normal),
                ),
                Value::NoWrap => (
                    Property::WhiteSpace,
                    Style::new().white_space(WhiteSpace::NoWrap),
                ),
                Value::Pre => (
                    Property::WhiteSpace,
                    Style::new().white_space(WhiteSpace::Pre),
                ),
                Value::PreWrap => (
                    Property::WhiteSpace,
                    Style::new().white_space(WhiteSpace::PreWrap),
                ),
                Value::BorderNone => (
                    Property::BorderStyle,
                    Style::new().border_style(BorderStyle::None),
                ),
                Value::BorderSolid => (
                    Property::BorderStyle,
                    Style::new().border_style(BorderStyle::Solid),
                ),
                Value::BorderDashed => (
                    Property::BorderStyle,
                    Style::new().border_style(BorderStyle::Dashed),
                ),
                Value::BorderDotted => (
                    Property::BorderStyle,
                    Style::new().border_style(BorderStyle::Dotted),
                ),
                Value::CaptionTop => (
                    Property::CaptionSide,
                    Style::new().caption_side(CaptionSide::Top),
                ),
                Value::CaptionBottom => (
                    Property::CaptionSide,
                    Style::new().caption_side(CaptionSide::Bottom),
                ),
                Value::FontNamed => (
                    Property::FontFamily,
                    Style::new().font_family([Family::Named("serif".into())]),
                ),
                Value::Serif => (
                    Property::FontFamily,
                    Style::new().font_family([Family::Serif]),
                ),
                Value::Sans => (
                    Property::FontFamily,
                    Style::new().font_family([Family::Sans]),
                ),
                Value::Mono => (
                    Property::FontFamily,
                    Style::new().font_family([Family::Mono]),
                ),
                Value::System => (
                    Property::FontFamily,
                    Style::new().font_family([Family::System]),
                ),
                Value::Cursive => (
                    Property::FontFamily,
                    Style::new().font_family([Family::Cursive]),
                ),
                Value::Fantasy => (
                    Property::FontFamily,
                    Style::new().font_family([Family::Fantasy]),
                ),
            };
            assert_eq!(
                Support::ALL.without_value(*value).check(&style),
                Err(Unsupported {
                    property,
                    value: Some(*value)
                })
            );
        }
        let px_only = Support::NONE
            .with_property(Property::Width)
            .with_value(Value::Px);
        assert!(px_only.check(&Style::new().width(Length::Px(1.0))).is_ok());
        assert!(
            px_only
                .check(&Style::new().width(Length::Percent(1.0)))
                .is_err()
        );
        assert_eq!(Profile::RECORD.css, Css::None);
        assert_eq!(Profile::HTML.css, Css::Html);
    }

    #[test]
    fn implicit_pixel_declarations_obey_the_same_unit_support() {
        let support = Support::ALL.without_value(Value::Px);
        for (property, style) in [
            (
                Property::BorderWidth,
                Style::new().border_width(Edges::all(2.0)),
            ),
            (Property::Radius, Style::new().radius(4.0)),
            (Property::Gap, (Style::new()).gap(1.0)),
            (Property::Padding, (Style::new()).padding(Edges::all(1.0))),
            (Property::Margin, (Style::new()).margin(Edges::all(-1.0))),
            (Property::FontSize, (Style::new()).font_size(16.0)),
            (Property::LineHeight, (Style::new()).line_height(24.0)),
            (Property::LetterSpacing, Style::new().letter_spacing(2.0)),
        ] {
            assert_eq!(
                support.check(&style),
                Err(Unsupported {
                    property,
                    value: Some(Value::Px)
                })
            );
        }
    }
}
