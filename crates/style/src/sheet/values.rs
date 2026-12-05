use super::{Error, ErrorKind, custom};
use crate::*;
use cssparser::{ParseError, Parser, Token};
type Result<T> = std::result::Result<T, ParseError<Error>>;

fn invalid<'i>(input: &Parser<'i>, expected: &str) -> ParseError<Error> {
    custom(input, ErrorKind::Value(expected.into()))
}
fn length<'i>(input: &mut Parser<'i>) -> Result<Length> {
    match input.next()?.clone() {
        Token::Function(name) if name.eq_ignore_ascii_case("calc") => {
            input.parse_nested_block(|input| {
                let ch = match input.next()?.clone() {
                    Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("ch") => {
                        f64::from(value)
                    }
                    _ => return Err(invalid(input, "expected calc(ch + px)")),
                };
                let sign = match input.next()?.clone() {
                    Token::Delim('+') => 1.,
                    Token::Delim('-') => -1.,
                    _ => return Err(invalid(input, "expected + or -")),
                };
                let px = match input.next()?.clone() {
                    Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("px") => {
                        f64::from(value) * sign
                    }
                    _ => return Err(invalid(input, "expected px term")),
                };
                input.expect_exhausted()?;
                Ok(Length::ChPx { ch, px })
            })
        }
        Token::Ident(name) if name.eq_ignore_ascii_case("auto") => Ok(Length::Auto),
        Token::Percentage { unit_value, .. } => Ok(Length::Percent(f64::from(unit_value) * 100.0)),
        Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("px") => {
            Ok(Length::Px(value.into()))
        }
        Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("ch") => {
            Ok(Length::Ch(value.into()))
        }
        Token::Number { value: 0.0, .. } => Ok(Length::Px(0.0)),
        _ => Err(invalid(input, "expected px, ch, %, auto or unitless zero")),
    }
}
fn limit<'i>(input: &mut Parser<'i>) -> Result<Limit> {
    if input.try_parse(|p| p.expect_ident_matching("none")).is_ok() {
        return Ok(Limit::None);
    }
    match length(input)? {
        Length::Px(v) => Ok(Limit::Px(v)),
        Length::Percent(v) => Ok(Limit::Percent(v)),
        Length::Auto | Length::Ch(_) | Length::ChPx { .. } => {
            Err(invalid(input, "max sizes require px, % or none"))
        }
    }
}
fn px<'i>(input: &mut Parser<'i>) -> Result<f64> {
    match length(input)? {
        Length::Px(v) => Ok(v),
        _ => Err(invalid(input, "expected px or unitless zero")),
    }
}
fn edges<'i>(input: &mut Parser<'i>) -> Result<Edges> {
    let mut values = [0.0; 4];
    let mut n = 0;
    while !input.is_exhausted() {
        if n == 4 {
            return Err(invalid(input, "expected one to four px lengths"));
        }
        values[n] = px(input)?;
        n += 1;
    }
    Ok(match n {
        1 => Edges::all(values[0]),
        2 => Edges {
            top: values[0],
            right: values[1],
            bottom: values[0],
            left: values[1],
        },
        3 => Edges {
            top: values[0],
            right: values[1],
            bottom: values[2],
            left: values[1],
        },
        4 => Edges {
            top: values[0],
            right: values[1],
            bottom: values[2],
            left: values[3],
        },
        _ => return Err(invalid(input, "expected a length")),
    })
}
fn color<'i>(input: &mut Parser<'i>) -> Result<Color> {
    let token = input.next()?.clone();
    if let Token::Ident(name) = &token {
        return match name.to_ascii_lowercase().as_str() {
            "transparent" => Ok(Color(0, 0, 0, 0)),
            "black" => Ok(Color(0, 0, 0, 255)),
            "white" => Ok(Color(255, 255, 255, 255)),
            "red" => Ok(Color(255, 0, 0, 255)),
            "green" => Ok(Color(0, 128, 0, 255)),
            "blue" => Ok(Color(0, 0, 255, 255)),
            _ => Err(invalid(
                input,
                "expected hex color or a supported color keyword",
            )),
        };
    }
    let (Token::Hash(hex) | Token::IDHash(hex)) = token else {
        return Err(invalid(input, "expected hex color"));
    };
    let mut out = [0, 0, 0, 255];
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid(input, "invalid hex color"));
    }
    let mut digits = hex
        .chars()
        .map(|c| c.to_digit(16).expect("validated hex") as u8);
    let count = if hex.len() <= 4 {
        hex.len()
    } else {
        hex.len() / 2
    };
    for value in &mut out[..count] {
        let high = digits.next().expect("validated hex length");
        *value = high * 16
            + if hex.len() <= 4 {
                high
            } else {
                digits.next().expect("validated hex length")
            };
    }
    Ok(Color(out[0], out[1], out[2], out[3]))
}

fn linear_gradient<'i>(input: &mut Parser<'i>) -> Result<LinearGradient> {
    input.expect_function_matching("linear-gradient")?;
    input.parse_nested_block(|input| {
        let angle = match input.next()?.clone() {
            Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("deg") => {
                value.into()
            }
            _ => return Err(invalid(input, "expected a linear-gradient angle in deg")),
        };
        input.expect_comma()?;
        let stops = input.parse_comma_separated(color)?;
        Ok(LinearGradient { angle, stops })
    })
}

fn box_shadow<'i>(input: &mut Parser<'i>) -> Result<BoxShadow> {
    if input.try_parse(|p| p.expect_ident_matching("none")).is_ok() {
        return Ok(BoxShadow::None);
    }
    let x = px(input)?;
    let y = px(input)?;
    let blur = input.try_parse(px).unwrap_or(0.0);
    let spread = input.try_parse(px).unwrap_or(0.0);
    let color = color(input)?;
    Ok(BoxShadow::Outset(Shadow {
        x,
        y,
        blur,
        spread,
        color,
    }))
}
macro_rules! keyword {
    ($input:expr, $($name:literal => $value:expr),+ $(,)?) => {{
        match $input.expect_ident()?.to_ascii_lowercase().as_str() {
            $($name => $value,)+ _ => return Err(invalid($input, "unsupported keyword")),
        }
    }};
}
fn overflow<'i>(input: &mut Parser<'i>) -> Result<Overflow> {
    Ok(
        keyword!(input, "visible"=>Overflow::Visible,"hidden"=>Overflow::Hidden,"clip"=>Overflow::Clip,"auto"=>Overflow::Auto,"scroll"=>Overflow::Scroll),
    )
}
fn families<'i>(input: &mut Parser<'i>) -> Result<Vec<Family>> {
    input.parse_comma_separated(|input| {
        if let Ok(name) = input.try_parse(|p| p.expect_string_cloned()) {
            input.expect_exhausted()?;
            return Ok(Family::Named(name.to_string()));
        }
        let first = input.expect_ident_cloned()?.to_string();
        let generic = match first.to_ascii_lowercase().as_str() {
            "serif" => Some(Family::Serif),
            "sans-serif" => Some(Family::Sans),
            "monospace" => Some(Family::Mono),
            "system-ui" => Some(Family::System),
            "cursive" => Some(Family::Cursive),
            "fantasy" => Some(Family::Fantasy),
            _ => None,
        };
        if let Some(family) = generic {
            input.expect_exhausted()?;
            return Ok(family);
        }
        let mut names = vec![first];
        while !input.is_exhausted() {
            names.push(input.expect_ident_cloned()?.to_string());
        }
        if names.iter().any(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "initial"
                    | "inherit"
                    | "unset"
                    | "revert"
                    | "revert-layer"
                    | "default"
                    | "serif"
                    | "sans-serif"
                    | "monospace"
                    | "system-ui"
                    | "cursive"
                    | "fantasy"
                    | "ui-serif"
                    | "ui-sans-serif"
                    | "ui-monospace"
                    | "ui-rounded"
                    | "math"
                    | "fangsong"
            )
        }) {
            return Err(invalid(input, "unsupported or reserved font family"));
        }
        Ok(Family::Named(names.join(" ")))
    })
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ParsedProperty {
    Position(Position),
    Top(Length),
    Left(Length),
    Right(Length),
    Bottom(Length),
    Display(Display),
    GridColumns(Box<GridTracks>),
    GridRows(Box<GridTracks>),
    GridColumn(GridPlacement),
    GridRow(GridPlacement),
    AspectRatio(AspectRatio),
    ObjectFit(ObjectFit),
    PointerEvents(PointerEvents),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    Width(Length),
    Height(Length),
    MinWidth(Length),
    MinHeight(Length),
    MaxWidth(Limit),
    MaxHeight(Limit),
    Gap(f64),
    Padding(Edges),
    Margin(Edges),
    Grow(f64),
    Shrink(f64),
    Align(Align),
    Justify(Justify),
    OverflowX(Overflow),
    OverflowY(Overflow),
    Overflow(Overflow, Overflow),
    ScrollAnchor(bool),
    Color(Color),
    Background(Color),
    BackgroundImage(Box<LinearGradient>),
    TextGradient(Box<LinearGradient>),
    FontSize(f64),
    LineHeight(f64),
    LetterSpacing(f64),
    FontFamily(Box<[Family]>),
    FontWeight(f64),
    WhiteSpace(WhiteSpace),
    TextOverflow(TextOverflow),
    LineClamp(u16),
    FieldSizing(FieldSizing),
    BorderWidth(Edges),
    BorderColor(Color),
    BorderStyle(BorderStyle),
    Radius(f64),
    Opacity(f64),
    BoxShadow(Box<BoxShadow>),
    CaptionSide(CaptionSide),
}

impl ParsedProperty {
    pub(super) fn apply_to(&self, style: &mut Style) {
        match self {
            Self::Position(v) => style.position = Some(*v),
            Self::Top(v) => style.top = Some(*v),
            Self::Left(v) => style.left = Some(*v),
            Self::Right(v) => style.right = Some(*v),
            Self::Bottom(v) => style.bottom = Some(*v),
            Self::Display(v) => style.display = Some(*v),
            Self::GridColumns(v) => style.grid_columns = Some((**v).clone()),
            Self::GridRows(v) => style.grid_rows = Some((**v).clone()),
            Self::GridColumn(v) => style.grid_column = Some(*v),
            Self::GridRow(v) => style.grid_row = Some(*v),
            Self::AspectRatio(v) => style.aspect_ratio = Some(*v),
            Self::ObjectFit(v) => style.object_fit = Some(*v),
            Self::PointerEvents(v) => style.pointer_events = Some(*v),
            Self::FlexDirection(v) => style.flex_direction = Some(*v),
            Self::FlexWrap(v) => style.flex_wrap = Some(*v),
            Self::Width(v) => style.width = Some(*v),
            Self::Height(v) => style.height = Some(*v),
            Self::MinWidth(v) => style.min_width = Some(*v),
            Self::MinHeight(v) => style.min_height = Some(*v),
            Self::MaxWidth(v) => style.max_width = Some(*v),
            Self::MaxHeight(v) => style.max_height = Some(*v),
            Self::Gap(v) => style.gap = Some(*v),
            Self::Padding(v) => style.padding = Some(*v),
            Self::Margin(v) => style.margin = Some(*v),
            Self::Grow(v) => style.grow = Some(*v),
            Self::Shrink(v) => style.shrink = Some(*v),
            Self::Align(v) => style.align = Some(*v),
            Self::Justify(v) => style.justify = Some(*v),
            Self::OverflowX(v) => style.overflow_x = Some(*v),
            Self::OverflowY(v) => style.overflow_y = Some(*v),
            Self::Overflow(x, y) => {
                style.overflow_x = Some(*x);
                style.overflow_y = Some(*y);
            }
            Self::ScrollAnchor(v) => style.scroll_anchor = Some(*v),
            Self::Color(v) => style.color = Some(*v),
            Self::Background(v) => style.background = Some(*v),
            Self::BackgroundImage(v) => style.background_image = Some((**v).clone()),
            Self::TextGradient(v) => style.text_gradient = Some((**v).clone()),
            Self::FontSize(v) => style.font_size = Some(*v),
            Self::LineHeight(v) => style.line_height = Some(*v),
            Self::LetterSpacing(v) => style.letter_spacing = Some(*v),
            Self::FontFamily(v) => style.font_family = Some(v.to_vec()),
            Self::FontWeight(v) => style.font_weight = Some(*v),
            Self::WhiteSpace(v) => style.white_space = Some(*v),
            Self::TextOverflow(v) => style.text_overflow = Some(*v),
            Self::LineClamp(v) => style.line_clamp = Some(*v),
            Self::FieldSizing(v) => style.field_sizing = Some(*v),
            Self::BorderWidth(v) => style.border_width = Some(*v),
            Self::BorderColor(v) => style.border_color = Some(*v),
            Self::BorderStyle(v) => style.border_style = Some(*v),
            Self::Radius(v) => style.radius = Some(*v),
            Self::Opacity(v) => style.opacity = Some(*v),
            Self::BoxShadow(v) => style.box_shadow = Some(**v),
            Self::CaptionSide(v) => style.caption_side = Some(*v),
        }
    }

    pub(super) fn to_style(&self) -> Style {
        let mut style = Style::new();
        self.apply_to(&mut style);
        style
    }
}

pub(super) fn parse<'i>(name: &str, input: &mut Parser<'i>) -> Result<ParsedProperty> {
    let value = match name {
        "grid-template-columns" => ParsedProperty::GridColumns(Box::new(grid_tracks(input)?)),
        "grid-template-rows" => ParsedProperty::GridRows(Box::new(grid_tracks(input)?)),
        "grid-column" => ParsedProperty::GridColumn(grid_placement(input)?),
        "grid-row" => ParsedProperty::GridRow(grid_placement(input)?),
        "aspect-ratio" => ParsedProperty::AspectRatio(aspect_ratio(input)?),
        "pointer-events" => ParsedProperty::PointerEvents(
            keyword!(input,"auto"=>PointerEvents::Auto,"none"=>PointerEvents::None),
        ),
        "object-fit" => ParsedProperty::ObjectFit(
            keyword!(input,"fill"=>ObjectFit::Fill,"contain"=>ObjectFit::Contain,"cover"=>ObjectFit::Cover,"none"=>ObjectFit::None,"scale-down"=>ObjectFit::ScaleDown),
        ),
        "width" => ParsedProperty::Width(length(input)?),
        "height" => ParsedProperty::Height(length(input)?),
        "min-width" => ParsedProperty::MinWidth(length(input)?),
        "min-height" => ParsedProperty::MinHeight(length(input)?),
        "max-width" => ParsedProperty::MaxWidth(limit(input)?),
        "max-height" => ParsedProperty::MaxHeight(limit(input)?),
        "top" => ParsedProperty::Top(length(input)?),
        "left" => ParsedProperty::Left(length(input)?),
        "right" => ParsedProperty::Right(length(input)?),
        "bottom" => ParsedProperty::Bottom(length(input)?),
        "gap" => ParsedProperty::Gap(px(input)?),
        "padding" => ParsedProperty::Padding(edges(input)?),
        "margin" => ParsedProperty::Margin(edges(input)?),
        "font-size" => ParsedProperty::FontSize(px(input)?),
        "line-height" => ParsedProperty::LineHeight(px(input)?),
        "flex-grow" => ParsedProperty::Grow(input.expect_number()?.into()),
        "flex-shrink" => ParsedProperty::Shrink(input.expect_number()?.into()),
        "color" => ParsedProperty::Color(color(input)?),
        "background-color" => ParsedProperty::Background(color(input)?),
        "background-image" => ParsedProperty::BackgroundImage(Box::new(linear_gradient(input)?)),
        "text-gradient" => ParsedProperty::TextGradient(Box::new(linear_gradient(input)?)),
        "font-family" => ParsedProperty::FontFamily(families(input)?.into_boxed_slice()),
        "letter-spacing" => ParsedProperty::LetterSpacing(
            if input
                .try_parse(|p| p.expect_ident_matching("normal"))
                .is_ok()
            {
                0.
            } else {
                px(input)?
            },
        ),
        "font-weight" => {
            ParsedProperty::FontWeight(if let Ok(value) = input.try_parse(|p| p.expect_number()) {
                value.into()
            } else {
                keyword!(input, "normal"=>400.0, "bold"=>700.0)
            })
        }
        "field-sizing" => ParsedProperty::FieldSizing(keyword!(input,
            "fixed" => FieldSizing::Fixed, "content" => FieldSizing::Content)),
        "caption-side" => ParsedProperty::CaptionSide(keyword!(input,
            "top" => CaptionSide::Top, "bottom" => CaptionSide::Bottom)),
        "white-space" => ParsedProperty::WhiteSpace(keyword!(input,
            "normal"=>WhiteSpace::Normal, "nowrap"=>WhiteSpace::NoWrap,
            "pre"=>WhiteSpace::Pre, "pre-wrap"=>WhiteSpace::PreWrap)),
        "border-width" => ParsedProperty::BorderWidth(edges(input)?),
        "border-color" => ParsedProperty::BorderColor(color(input)?),
        "border-style" => ParsedProperty::BorderStyle(
            keyword!(input,"none"=>BorderStyle::None,"solid"=>BorderStyle::Solid,"dashed"=>BorderStyle::Dashed,"dotted"=>BorderStyle::Dotted),
        ),
        "border-radius" => ParsedProperty::Radius(px(input)?),
        "opacity" => ParsedProperty::Opacity(input.expect_number()?.into()),
        "box-shadow" => ParsedProperty::BoxShadow(Box::new(box_shadow(input)?)),
        "text-overflow" => ParsedProperty::TextOverflow(
            keyword!(input,"clip"=>TextOverflow::Clip,"ellipsis"=>TextOverflow::Ellipsis),
        ),
        "line-clamp" => {
            let value = input.expect_integer()?;
            ParsedProperty::LineClamp(
                u16::try_from(value).map_err(|_| invalid(input, "line clamp within 1..=256"))?,
            )
        }
        "position" => ParsedProperty::Position(
            keyword!(input,"static"=>Position::Static,"relative"=>Position::Relative,"absolute"=>Position::Absolute,"sticky"=>Position::Sticky,"fixed"=>Position::Fixed),
        ),
        "display" => ParsedProperty::Display(
            keyword!(input,"block"=>Display::Block,"flex"=>Display::Flex,"inline-flex"=>Display::InlineFlex,"grid"=>Display::Grid,"none"=>Display::None),
        ),
        "flex-direction" => ParsedProperty::FlexDirection(
            keyword!(input,"row"=>FlexDirection::Row,"column"=>FlexDirection::Column),
        ),
        "flex-wrap" => ParsedProperty::FlexWrap(
            keyword!(input,"nowrap"=>FlexWrap::NoWrap,"wrap"=>FlexWrap::Wrap),
        ),
        "align-items" => ParsedProperty::Align(
            keyword!(input,"flex-start"=>Align::Start,"start"=>Align::Start,"flex-end"=>Align::End,"end"=>Align::End,"center"=>Align::Center,"stretch"=>Align::Stretch),
        ),
        "justify-content" => ParsedProperty::Justify(
            keyword!(input,"flex-start"=>Justify::Start,"start"=>Justify::Start,"flex-end"=>Justify::End,"end"=>Justify::End,"center"=>Justify::Center,"space-between"=>Justify::Between,"space-around"=>Justify::Around,"space-evenly"=>Justify::Evenly),
        ),
        "overflow-x" => ParsedProperty::OverflowX(overflow(input)?),
        "overflow-y" => ParsedProperty::OverflowY(overflow(input)?),
        "overflow" => {
            let x = overflow(input)?;
            let y = if input.is_exhausted() {
                x
            } else {
                overflow(input)?
            };
            ParsedProperty::Overflow(x, y)
        }
        "overflow-anchor" => {
            ParsedProperty::ScrollAnchor(keyword!(input,"auto"=>true,"none"=>false))
        }
        _ => return Err(custom(input, ErrorKind::Property(name.to_owned()))),
    };
    input.expect_exhausted()?;
    Ok(value)
}

fn grid_tracks<'i>(input: &mut Parser<'i>) -> Result<GridTracks> {
    if input
        .try_parse(|parser| parser.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(GridTracks::None);
    }
    let mut tracks = Vec::new();
    while !input.is_exhausted() {
        if tracks.len() == MAX_GRID_TRACKS {
            return Err(invalid(input, "at most 64 grid tracks"));
        }
        let track = match input.next()?.clone() {
            Token::Ident(name) if name.eq_ignore_ascii_case("auto") => GridTrack::Auto,
            Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("px") => {
                GridTrack::Px(value.into())
            }
            Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("fr") => {
                GridTrack::Fr(value.into())
            }
            Token::Percentage { unit_value, .. } => {
                GridTrack::Percent(f64::from(unit_value) * 100.0)
            }
            Token::Number { value: 0.0, .. } => GridTrack::Px(0.0),
            _ => return Err(invalid(input, "expected grid auto/px/%/fr tracks")),
        };
        tracks.push(track);
    }
    Ok(GridTracks::Tracks(tracks))
}
fn grid_integer<'i>(input: &mut Parser<'i>) -> Result<u16> {
    let value = input.expect_integer()?;
    u16::try_from(value).map_err(|_| invalid(input, "expected positive grid line/span integer"))
}
fn grid_placement<'i>(input: &mut Parser<'i>) -> Result<GridPlacement> {
    if input
        .try_parse(|parser| parser.expect_ident_matching("auto"))
        .is_ok()
    {
        return Ok(GridPlacement::Auto);
    }
    if input
        .try_parse(|parser| parser.expect_ident_matching("span"))
        .is_ok()
    {
        return Ok(GridPlacement::Span(grid_integer(input)?));
    }
    let start = grid_integer(input)?;
    input.expect_delim('/')?;
    input.expect_ident_matching("span")?;
    Ok(GridPlacement::At {
        start,
        span: grid_integer(input)?,
    })
}
fn aspect_ratio<'i>(input: &mut Parser<'i>) -> Result<AspectRatio> {
    if input
        .try_parse(|parser| parser.expect_ident_matching("auto"))
        .is_ok()
    {
        return Ok(AspectRatio::Auto);
    }
    let width = ratio_number(input)?;
    let height = if input.try_parse(|parser| parser.expect_delim('/')).is_ok() {
        ratio_number(input)?
    } else {
        1.0
    };
    if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
        return Err(invalid(
            input,
            "expected finite positive aspect-ratio terms",
        ));
    }
    Ok(AspectRatio::Ratio(width / height))
}
fn ratio_number<'i>(input: &mut Parser<'i>) -> Result<f64> {
    // Token numbers use f32. Preserve the declared f64 boundary so the minimum
    // legal 0.000001 does not round below the accepted ratio domain.
    input.skip_whitespace();
    let start = input.position();
    input.expect_number()?;
    input
        .slice_from(start)
        .parse()
        .map_err(|_| invalid(input, "expected finite numeric ratio term"))
}
