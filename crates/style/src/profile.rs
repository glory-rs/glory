//! Machine-readable acceptance of the typed inline style contract. This is not
//! a CSS parser, cascade engine, or claim that every HTML stylesheet is portable.
use crate::{
    Align, AspectRatio, BorderStyle, CaptionSide, Display, Family, FieldSizing, FlexDirection,
    FlexWrap, GridPlacement, GridTrack, GridTracks, Justify, Length, Limit, ObjectFit, Overflow,
    PointerEvents, Position, Style, TextOverflow, WhiteSpace,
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

macro_rules! properties {
    ($($variant:ident => $field:ident => $css:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Property { $($variant),+ }
        impl Property {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn name(self) -> &'static str { match self { $(Self::$variant => $css),+ } }
        }
        impl Style {
            /// Explicit declarations only, including an explicitly set default.
            pub fn properties(&self) -> impl Iterator<Item = Property> {
                // Exhaustive: adding a Style field requires updating its profile.
                let Style { $($field),+ } = self;
                [$($field.as_ref().map(|_| Property::$variant)),+].into_iter().flatten()
            }
            fn property_mask(&self) -> [u64; PROPERTY_WORDS] {
                let Style { $($field),+ } = self;
                let mut words = [0u64; PROPERTY_WORDS];
                $(
                    words[(Property::$variant as usize) >> 6] |=
                        u64::from($field.is_some()) << ((Property::$variant as u8) & 63);
                )+
                words
            }
        }
    };
}
properties! {
    Position => position => "position", Top => top => "top", Left => left => "left",
    Display => display => "display",
    GridColumns => grid_columns => "grid-template-columns", GridRows => grid_rows => "grid-template-rows",
    GridColumn => grid_column => "grid-column", GridRow => grid_row => "grid-row", AspectRatio => aspect_ratio => "aspect-ratio",
    ObjectFit => object_fit => "object-fit",
    PointerEvents => pointer_events => "pointer-events",
    Direction => flex_direction => "flex-direction",
    FlexWrap => flex_wrap => "flex-wrap",
    Width => width => "width", Height => height => "height",
    MinWidth => min_width => "min-width", MinHeight => min_height => "min-height",
    MaxWidth => max_width => "max-width", MaxHeight => max_height => "max-height",
    Gap => gap => "gap", Padding => padding => "padding", Margin => margin => "margin",
    Grow => grow => "flex-grow", Shrink => shrink => "flex-shrink",
    Align => align => "align-items", Justify => justify => "justify-content",
    OverflowX => overflow_x => "overflow-x", OverflowY => overflow_y => "overflow-y",
    ScrollAnchor => scroll_anchor => "overflow-anchor", Color => color => "color",
    Background => background => "background-color", BackgroundImage => background_image => "background-image", TextGradient => text_gradient => "text-gradient", FontSize => font_size => "font-size",
    LineHeight => line_height => "line-height",
    LetterSpacing => letter_spacing => "letter-spacing",
    FontFamily => font_family => "font-family", FontWeight => font_weight => "font-weight",
    WhiteSpace => white_space => "white-space", TextOverflow => text_overflow => "text-overflow", LineClamp => line_clamp => "line-clamp", FieldSizing => field_sizing => "field-sizing", BorderWidth => border_width => "border-width",
    BorderColor => border_color => "border-color", BorderStyle => border_style => "border-style",
    Radius => radius => "border-radius", Opacity => opacity => "opacity", BoxShadow => box_shadow => "box-shadow",
    Right => right => "right", Bottom => bottom => "bottom",
    CaptionSide => caption_side => "caption-side",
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
        if self == Self::ALL {
            return Ok(());
        }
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
        if let Some(v) = style.caption_side {
            require(Property::CaptionSide, v.into())?;
        }
        if let Some(v) = style.position {
            require(Property::Position, v.into())?;
        }
        if let Some(v) = style.top {
            require(Property::Top, v.into())?;
        }
        if let Some(v) = style.left {
            require(Property::Left, v.into())?;
        }
        if let Some(v) = style.right {
            require(Property::Right, v.into())?;
        }
        if let Some(v) = style.bottom {
            require(Property::Bottom, v.into())?;
        }
        if let Some(v) = style.display {
            require(Property::Display, v.into())?;
        }
        if let Some(v) = style.grid_columns.as_ref() {
            require(Property::GridColumns, v.into())?;
        }
        if let Some(v) = style.grid_rows.as_ref() {
            require(Property::GridRows, v.into())?;
        }
        if let Some(v) = style.object_fit {
            require(Property::ObjectFit, v.into())?;
        }
        if let Some(v) = style.pointer_events {
            require(Property::PointerEvents, v.into())?;
        }
        if let Some(v) = style.grid_column {
            require(Property::GridColumn, v.into())?;
        }
        if let Some(v) = style.grid_row {
            require(Property::GridRow, v.into())?;
        }
        if let Some(v) = style.aspect_ratio {
            require(Property::AspectRatio, v.into())?;
        }
        if let Some(v) = style.flex_direction {
            require(Property::Direction, v.into())?;
        }
        if let Some(v) = style.flex_wrap {
            require(Property::FlexWrap, v.into())?;
        }
        if let Some(v) = style.width {
            require(Property::Width, v.into())?;
        }
        if let Some(v) = style.height {
            require(Property::Height, v.into())?;
        }
        if let Some(v) = style.min_width {
            require(Property::MinWidth, v.into())?;
        }
        if let Some(v) = style.min_height {
            require(Property::MinHeight, v.into())?;
        }
        if let Some(v) = style.max_width {
            require(Property::MaxWidth, v.into())?;
        }
        if let Some(v) = style.max_height {
            require(Property::MaxHeight, v.into())?;
        }
        if let Some(v) = style.align {
            require(Property::Align, v.into())?;
        }
        if let Some(v) = style.justify {
            require(Property::Justify, v.into())?;
        }
        if let Some(v) = style.overflow_x {
            require(Property::OverflowX, v.into())?;
        }
        if let Some(v) = style.overflow_y {
            require(Property::OverflowY, v.into())?;
        }
        if let Some(v) = style.scroll_anchor {
            require(
                Property::ScrollAnchor,
                if v {
                    Value::AnchorAuto
                } else {
                    Value::AnchorNone
                },
            )?;
        }
        if style.gap.is_some() {
            require(Property::Gap, Value::Px)?;
        }
        if style.padding.is_some() {
            require(Property::Padding, Value::Px)?;
        }
        if style.margin.is_some() {
            require(Property::Margin, Value::Px)?;
        }
        if style.font_size.is_some() {
            require(Property::FontSize, Value::Px)?;
        }
        if style.line_height.is_some() {
            require(Property::LineHeight, Value::Px)?;
        }
        if style.letter_spacing.is_some() {
            require(Property::LetterSpacing, Value::Px)?;
        }
        if let Some(v) = style.white_space {
            require(Property::WhiteSpace, v.into())?;
        }
        if let Some(v) = style.text_overflow {
            require(Property::TextOverflow, v.into())?;
        }
        if let Some(v) = style.field_sizing {
            require(Property::FieldSizing, v.into())?;
        }
        if let Some(v) = style.border_style {
            require(Property::BorderStyle, v.into())?;
        }
        if style.border_width.is_some() {
            require(Property::BorderWidth, Value::Px)?;
        }
        if style.radius.is_some() {
            require(Property::Radius, Value::Px)?;
        }
        if let Some(shadow) = style.box_shadow {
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
        // ChPx needs both existing unit capabilities, without treating a partial
        // unit profile as support.
        for (property, value) in [
            (Property::Width, style.width),
            (Property::Height, style.height),
            (Property::MinWidth, style.min_width),
            (Property::MinHeight, style.min_height),
            (Property::Top, style.top),
            (Property::Left, style.left),
            (Property::Right, style.right),
            (Property::Bottom, style.bottom),
        ] {
            if matches!(value, Some(Length::ChPx { .. })) && !self.supports_value(Value::Px) {
                return Err(Unsupported {
                    property,
                    value: Some(Value::Px),
                });
            }
        }
        for family in style.font_family.iter().flatten() {
            let value = family.into();
            if !self.supports_value(value) {
                return Err(Unsupported {
                    property: Property::FontFamily,
                    value: Some(value),
                });
            }
        }
        for (property, tracks) in [
            (Property::GridColumns, style.grid_columns.as_ref()),
            (Property::GridRows, style.grid_rows.as_ref()),
        ] {
            if let Some(GridTracks::Tracks(tracks)) = tracks {
                for track in tracks {
                    let value = (*track).into();
                    if !self.supports_value(value) {
                        return Err(Unsupported {
                            property,
                            value: Some(value),
                        });
                    }
                }
            }
        }
        Ok(())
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
    fn every_declared_property_can_be_queried_and_rejected_independently() {
        let style = Style {
            position: Some(Position::Relative),
            top: Some(Length::Auto),
            left: Some(Length::Px(-1.0)),
            right: Some(Length::Auto),
            bottom: Some(Length::Percent(12.0)),
            display: Some(Display::Flex),
            grid_columns: Some(GridTracks::Tracks(vec![GridTrack::Fr(1.0)])),
            grid_rows: Some(GridTracks::None),
            grid_column: Some(GridPlacement::At { start: 1, span: 1 }),
            grid_row: Some(GridPlacement::Span(1)),
            aspect_ratio: Some(AspectRatio::Ratio(2.0)),
            object_fit: Some(ObjectFit::Cover),
            pointer_events: Some(PointerEvents::None),
            flex_direction: Some(FlexDirection::Row),
            flex_wrap: Some(FlexWrap::Wrap),
            width: Some(Length::Percent(100.0)),
            height: Some(Length::Auto),
            min_width: Some(Length::Px(1.0)),
            min_height: Some(Length::Auto),
            max_width: Some(Limit::None),
            max_height: Some(Limit::Px(999.0)),
            gap: Some(2.0),
            padding: Some(Edges::all(2.0)),
            margin: Some(Edges::all(-1.0)),
            grow: Some(1.0),
            shrink: Some(1.0),
            align: Some(Align::Center),
            justify: Some(Justify::Evenly),
            overflow_x: Some(Overflow::Clip),
            overflow_y: Some(Overflow::Auto),
            scroll_anchor: Some(false),
            color: Some(Color(0, 0, 0, 255)),
            background: Some(Color(255, 255, 255, 255)),
            background_image: Some(crate::LinearGradient {
                angle: 90.0,
                stops: vec![Color(0, 0, 0, 0), Color(255, 255, 255, 255)],
            }),
            text_gradient: Some(crate::LinearGradient {
                angle: 45.0,
                stops: vec![Color(255, 0, 0, 255), Color(0, 0, 255, 255)],
            }),
            font_size: Some(16.0),
            line_height: Some(24.0),
            letter_spacing: Some(2.0),
            font_family: Some(vec![Family::System]),
            font_weight: Some(450.5),
            white_space: Some(WhiteSpace::PreWrap),
            text_overflow: Some(TextOverflow::Ellipsis),
            line_clamp: Some(3),
            field_sizing: Some(FieldSizing::Content),
            border_width: Some(Edges::all(1.0)),
            border_color: Some(Color(0, 0, 0, 255)),
            border_style: Some(BorderStyle::Solid),
            radius: Some(4.0),
            opacity: Some(0.5),
            box_shadow: Some(crate::BoxShadow::None),
            caption_side: Some(CaptionSide::Top),
        };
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
                Style {
                    justify: Some(Justify::Start),
                    ..Style::new()
                },
            ),
            (
                Property::Justify,
                Value::End,
                Style {
                    justify: Some(Justify::End),
                    ..Style::new()
                },
            ),
            (
                Property::Justify,
                Value::Center,
                Style {
                    justify: Some(Justify::Center),
                    ..Style::new()
                },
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
                Value::Start => (
                    Property::Align,
                    Style {
                        align: Some(Align::Start),
                        ..Style::new()
                    },
                ),
                Value::End => (
                    Property::Align,
                    Style {
                        align: Some(Align::End),
                        ..Style::new()
                    },
                ),
                Value::Center => (
                    Property::Align,
                    Style {
                        align: Some(Align::Center),
                        ..Style::new()
                    },
                ),
                Value::AlignStretch => (
                    Property::Align,
                    Style {
                        align: Some(Align::Stretch),
                        ..Style::new()
                    },
                ),
                Value::Between => (
                    Property::Justify,
                    Style {
                        justify: Some(Justify::Between),
                        ..Style::new()
                    },
                ),
                Value::Around => (
                    Property::Justify,
                    Style {
                        justify: Some(Justify::Around),
                        ..Style::new()
                    },
                ),
                Value::Evenly => (
                    Property::Justify,
                    Style {
                        justify: Some(Justify::Evenly),
                        ..Style::new()
                    },
                ),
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
            (
                Property::Gap,
                Style {
                    gap: Some(1.0),
                    ..Style::new()
                },
            ),
            (
                Property::Padding,
                Style {
                    padding: Some(Edges::all(1.0)),
                    ..Style::new()
                },
            ),
            (
                Property::Margin,
                Style {
                    margin: Some(Edges::all(-1.0)),
                    ..Style::new()
                },
            ),
            (
                Property::FontSize,
                Style {
                    font_size: Some(16.0),
                    ..Style::new()
                },
            ),
            (
                Property::LineHeight,
                Style {
                    line_height: Some(24.0),
                    ..Style::new()
                },
            ),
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
