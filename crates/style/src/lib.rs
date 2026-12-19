//! Style values shared by semantic UI and rendering adapters.
//!
//! This crate has no reactive runtime, CSS engine, window or platform dependencies.
//! CSS cascade and geometry belong to the selected engine, not to these values.

pub mod graphic;
mod grid;
mod profile;
mod style;
pub use grid::{
    AspectRatio, GridPlacement, GridTrack, GridTracks, MAX_ASPECT_RATIO, MAX_GRID_TRACKS,
    MIN_ASPECT_RATIO,
};
pub use profile::{Css, Profile, Property, Support, Unsupported, Value};
pub use style::{Style, StylePatch};
#[cfg(feature = "css")]
pub mod sheet;
#[cfg(feature = "css")]
pub use sheet::Sheet;

/// A logical CSS length. Coordinates use f64 so very long lists do not lose
/// individual pixel increments before reaching the platform adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Px(f64),
    Percent(f64),
    /// Advance of the current font's zero glyph, resolved by the host font engine.
    Ch(f64),
    /// A finite sum of font-relative zero-glyph advances and CSS pixels.
    /// Dimensions require nonnegative coefficients; insets may be signed.
    ChPx {
        ch: f64,
        px: f64,
    },
}

impl Length {
    pub fn is_finite(self) -> bool {
        match self {
            Self::Auto => true,
            Self::Px(value) | Self::Percent(value) | Self::Ch(value) => value.is_finite(),
            Self::ChPx { ch, px } => ch.is_finite() && px.is_finite(),
        }
    }

    fn is_size(self) -> bool {
        self.is_finite()
            && match self {
                Self::Auto => true,
                Self::Px(value) | Self::Percent(value) | Self::Ch(value) => value >= 0.0,
                Self::ChPx { ch, px } => ch >= 0.0 && px >= 0.0,
            }
    }
}

/// A maximum box size. `None` explicitly removes a stylesheet's upper bound;
/// an absent `Style::max_width`/`max_height` leaves the stylesheet in charge.
/// Maximum sizes do not accept the `auto` keyword used by preferred/minimum
/// sizes. Keep that distinction in Rust instead of emitting ignored CSS.
///
/// ```
/// use glory_style::{Limit, Style};
/// let style = Style::new()
///     .max_width(Limit::None)
///     .max_height(Limit::Px(400.0));
/// assert!(style.validate().is_ok());
/// ```
/// ```compile_fail
/// use glory_style::{Length, Style};
/// let style = Style::new().max_width(Length::Auto);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Limit {
    #[default]
    None,
    Px(f64),
    Percent(f64),
}

impl Limit {
    pub fn is_finite(self) -> bool {
        match self {
            Self::None => true,
            Self::Px(value) | Self::Percent(value) => value.is_finite(),
        }
    }

    fn is_size(self) -> bool {
        self.is_finite()
            && match self {
                Self::None => true,
                Self::Px(value) | Self::Percent(value) => value >= 0.0,
            }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Display {
    #[default]
    Block,
    Flex,
    InlineFlex,
    Grid,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlexDirection {
    #[default]
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlexWrap {
    #[default]
    NoWrap,
    Wrap,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overflow {
    #[default]
    Visible,
    Hidden,
    /// Clip overflowing content without creating an inner scroll container.
    Clip,
    Auto,
    Scroll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Sticky,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
    Center,
    #[default]
    Stretch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    End,
    Center,
    Between,
    Around,
    Evenly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Edges {
    pub const fn all(value: f64) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    fn is_finite(self) -> bool {
        [self.top, self.right, self.bottom, self.left]
            .into_iter()
            .all(f64::is_finite)
    }

    fn is_nonnegative(self) -> bool {
        self.is_finite()
            && [self.top, self.right, self.bottom, self.left]
                .into_iter()
                .all(|v| v >= 0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u8, pub u8, pub u8, pub u8);

/// A CSS linear gradient with evenly spaced color stops.
#[derive(Clone, Debug, PartialEq)]
pub struct LinearGradient {
    pub angle: f64,
    pub stops: Vec<Color>,
}

/// One finite outset shadow, expressed in CSS pixels. Insets, multiple layers
/// and currentColor are outside this explicit portable declaration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub x: f64,
    pub y: f64,
    pub blur: f64,
    pub spread: f64,
    pub color: Color,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BoxShadow {
    /// Explicitly remove an author stylesheet's shadow.
    #[default]
    None,
    Outset(Shadow),
}

/// A named face is always serialized as a CSS string, distinct from a generic
/// family (including a face literally named "serif"). Resolution is host-owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Family {
    Named(String),
    Serif,
    Sans,
    Mono,
    System,
    Cursive,
    Fantasy,
}

/// Whitespace collapsing and line wrapping, independently of word breaking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WhiteSpace {
    #[default]
    Normal,
    NoWrap,
    Pre,
    PreWrap,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObjectFit {
    #[default]
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextOverflow {
    #[default]
    Clip,
    Ellipsis,
}

/// Physical pointer targeting. This does not disable focus or keyboard input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerEvents {
    #[default]
    Auto,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderStyle {
    #[default]
    None,
    Solid,
    Dashed,
    Dotted,
}

/// Physical placement of a table caption in the table formatting context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptionSide {
    #[default]
    Top,
    Bottom,
}

/// Intrinsic control sizing. Content sizing requires host support; native
/// adapters must reject it until their editors participate in intrinsic layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldSizing {
    #[default]
    Fixed,
    Content,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_decoration_values_validate_without_erasing_explicit_defaults() {
        assert!(
            Style::new()
                .font_family([Family::Named("serif".into()), Family::Sans])
                .validate()
                .is_ok()
        );
        assert!(Style::new().font_family([]).validate().is_err());
        for name in ["", "nul\0name"] {
            assert!(
                Style::new()
                    .font_family([Family::Named(name.into())])
                    .validate()
                    .is_err()
            );
        }
        for value in [1.0, 450.5, 1000.0] {
            assert!(Style::new().font_weight(value).validate().is_ok());
        }
        for value in [0.0, 1000.1, f64::NAN, f64::INFINITY] {
            assert!(Style::new().font_weight(value).validate().is_err());
        }
        for value in [0.0, 0.5, 1.0] {
            assert!(Style::new().opacity(value).validate().is_ok());
        }
        for value in [-0.1, 1.1, f64::NAN, f64::INFINITY] {
            assert!(Style::new().opacity(value).validate().is_err());
        }
        for value in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(
                Style::new()
                    .border_width(Edges::all(value))
                    .validate()
                    .is_err()
            );
            assert!(Style::new().radius(value).validate().is_err());
        }
        assert_ne!(
            Style::new(),
            Style::new()
                .white_space(WhiteSpace::Normal)
                .border_style(BorderStyle::None)
                .radius(0.0)
                .opacity(1.0)
        );
    }

    #[test]
    fn maximum_limits_validate_both_axes_and_distinguish_absent_from_unbounded() {
        let absent = Style::default();
        let unlimited = Style::new().max_width(Limit::None).max_height(Limit::None);
        assert_ne!(absent, unlimited);
        assert_eq!(absent.properties().count(), 0);
        assert_eq!(
            unlimited.properties().collect::<Vec<_>>(),
            [Property::MaxWidth, Property::MaxHeight]
        );
        assert!(unlimited.validate().is_ok());
        for limit in [
            Limit::None,
            Limit::Px(0.0),
            Limit::Px(-0.0),
            Limit::Px(120.5),
            Limit::Percent(0.0),
            Limit::Percent(125.0),
        ] {
            assert!(
                Style::new()
                    .max_width(limit)
                    .max_height(limit)
                    .validate()
                    .is_ok()
            );
        }
        for value in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for limit in [Limit::Px(value), Limit::Percent(value)] {
                assert!(Style::new().max_width(limit).validate().is_err());
                assert!(Style::new().max_height(limit).validate().is_err());
            }
        }
        // A minimum larger than its maximum is valid CSS: the minimum wins.
        assert!(
            Style::new()
                .min_width(Length::Px(100.0))
                .max_width(Limit::Px(10.0))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn invalid_geometry_is_rejected_but_negative_margins_are_valid() {
        let mut style = Style::new().margin(Edges::all(-2.0));
        assert!(style.validate().is_ok());
        assert!(style.apply_patch(StylePatch::Height(Some(Length::Px(f64::INFINITY)))));
        assert!(style.validate().is_err());
        assert!(style.apply_patch(StylePatch::Height(Some(Length::Px(-1.0)))));
        assert!(style.validate().is_err());
        assert!(style.apply_patch(StylePatch::Height(Some(Length::Auto))));
        assert!(style.apply_patch(StylePatch::Padding(Some(Edges::all(-1.0)))));
        assert!(style.validate().is_err());
    }

    #[test]
    fn style_is_pointer_sized_cow_and_patches_prune_empty_groups() {
        assert_eq!(std::mem::size_of::<Style>(), std::mem::size_of::<usize>());
        assert!(Style::default().is_empty());

        let base = Style::new().display(Display::Flex).gap(8.0);
        let mut copy = base.clone();
        // No-op patch does not report a change or break equality.
        assert!(!copy.apply_patch(StylePatch::Gap(Some(8.0))));
        assert!(!copy.apply_patch(StylePatch::Position(None)));
        assert_eq!(base, copy);

        // Cold group set + clear returns exact canonical equality with original.
        assert!(copy.apply_patch(StylePatch::Position(Some(Position::Absolute))));
        assert_ne!(base, copy);
        assert_eq!(copy.get_position(), Some(Position::Absolute));
        assert!(copy.apply_patch(StylePatch::Position(None)));
        assert_eq!(base, copy);
        assert_eq!(copy.get_position(), None);

        // Clearing every property prunes back to an empty zero-allocation Style.
        assert!(copy.apply_patches([StylePatch::Display(None), StylePatch::Gap(None)]));
        assert!(copy.is_empty());
        assert_eq!(copy, Style::default());

        // swap_patch yields the exact inverse for rollback.
        let mut style = Style::new().opacity(0.5);
        let mut patch = StylePatch::Opacity(Some(0.25));
        assert!(style.swap_patch(&mut patch));
        assert_eq!(style.get_opacity(), Some(0.25));
        assert_eq!(patch, StylePatch::Opacity(Some(0.5)));
        assert!(style.swap_patch(&mut patch));
        assert_eq!(style.get_opacity(), Some(0.5));
        assert_eq!(patch, StylePatch::Opacity(Some(0.25)));

        // StylePatch::validate matches Style::validate.
        assert!(StylePatch::Opacity(Some(1.5)).validate().is_err());
        assert!(StylePatch::Opacity(None).validate().is_ok());
        assert!(StylePatch::LineClamp(Some(0)).validate().is_err());
        assert!(StylePatch::FontWeight(Some(450.0)).validate().is_ok());
    }
}
