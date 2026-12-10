use std::fmt::Write;

use glory_style::*;

fn length(value: Length) -> String {
    match value {
        Length::Auto => "auto".into(),
        Length::Px(value) => format!("{value}px"),
        Length::Percent(value) => format!("{value}%"),
        Length::Ch(value) => format!("{value}ch"),
        Length::ChPx { ch, px } => format!(
            "calc({ch}ch {} {}px)",
            if px < 0. { "-" } else { "+" },
            px.abs()
        ),
    }
}
fn limit(value: Limit) -> String {
    match value {
        Limit::None => "none".into(),
        Limit::Px(value) => format!("{value}px"),
        Limit::Percent(value) => format!("{value}%"),
    }
}
fn color(value: Color) -> String {
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        value.0, value.1, value.2, value.3
    )
}
// CSS strings also occur inside a <style> raw-text body. Hex-escape '<'
// regardless of quoting, so a face name cannot terminate that HTML element.
fn family(value: &Family) -> String {
    let Family::Named(name) = value else {
        return match value {
            Family::Serif => "serif",
            Family::Sans => "sans-serif",
            Family::Mono => "monospace",
            Family::System => "system-ui",
            Family::Cursive => "cursive",
            Family::Fantasy => "fantasy",
            Family::Named(_) => unreachable!(),
        }
        .into();
    };
    let mut out = String::from("\"");
    for c in name.chars() {
        match c {
            '\0' => out.push('\u{fffd}'),
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c == '<' || c.is_control() => {
                write!(out, "\\{:x} ", c as u32).expect("string write");
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
pub fn style(style: &Style) -> String {
    if style.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut declaration = |name: &str, value: String| {
        write!(out, "{name}:{value};").expect("string write");
    };
    if let Some(value) = style.get_pointer_events() {
        declaration(
            "pointer-events",
            match value {
                PointerEvents::Auto => "auto",
                PointerEvents::None => "none",
            }
            .into(),
        );
    }
    for (name, value) in [
        ("grid-template-columns", style.get_grid_columns()),
        ("grid-template-rows", style.get_grid_rows()),
    ] {
        if let Some(value) = value {
            declaration(
                name,
                match value {
                    GridTracks::None => "none".into(),
                    GridTracks::Tracks(tracks) => tracks
                        .iter()
                        .map(|track| match track {
                            GridTrack::Auto => "auto".into(),
                            GridTrack::Px(value) => format!("{value}px"),
                            GridTrack::Percent(value) => format!("{value}%"),
                            GridTrack::Fr(value) => format!("{value}fr"),
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                },
            );
        }
    }
    for (name, value) in [
        ("grid-column", style.get_grid_column()),
        ("grid-row", style.get_grid_row()),
    ] {
        if let Some(value) = value {
            declaration(
                name,
                match value {
                    GridPlacement::Auto => "auto".into(),
                    GridPlacement::Span(span) => format!("span {span}"),
                    GridPlacement::At { start, span } => format!("{start} / span {span}"),
                },
            );
        }
    }
    if let Some(value) = style.get_object_fit() {
        declaration(
            "object-fit",
            match value {
                ObjectFit::Fill => "fill",
                ObjectFit::Contain => "contain",
                ObjectFit::Cover => "cover",
                ObjectFit::None => "none",
                ObjectFit::ScaleDown => "scale-down",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_aspect_ratio() {
        declaration(
            "aspect-ratio",
            match value {
                AspectRatio::Auto => "auto".into(),
                AspectRatio::Ratio(value) => format!("{value}"),
            },
        );
    }
    if let Some(value) = style.get_flex_wrap() {
        declaration(
            "flex-wrap",
            match value {
                FlexWrap::NoWrap => "nowrap",
                FlexWrap::Wrap => "wrap",
            }
            .into(),
        );
    }
    for (name, value) in [
        ("width", style.get_width()),
        ("height", style.get_height()),
        ("min-width", style.get_min_width()),
        ("min-height", style.get_min_height()),
    ] {
        if let Some(value) = value {
            declaration(name, length(value));
        }
    }
    for (name, value) in [
        ("max-width", style.get_max_width()),
        ("max-height", style.get_max_height()),
    ] {
        if let Some(value) = value {
            declaration(name, limit(value));
        }
    }
    for (name, value) in [
        ("top", style.get_top()),
        ("left", style.get_left()),
        ("right", style.get_right()),
        ("bottom", style.get_bottom()),
    ] {
        if let Some(value) = value {
            declaration(name, length(value));
        }
    }
    if let Some(value) = style.get_position() {
        declaration(
            "position",
            match value {
                Position::Static => "static",
                Position::Relative => "relative",
                Position::Absolute => "absolute",
                Position::Sticky => "sticky",
                Position::Fixed => "fixed",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_display()
        && (style.get_line_clamp().is_none() || value == Display::None)
    {
        declaration(
            "display",
            match value {
                Display::Block => "block",
                Display::Flex => "flex",
                Display::InlineFlex => "inline-flex",
                Display::Grid => "grid",
                Display::None => "none",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_flex_direction() {
        declaration(
            "flex-direction",
            match value {
                FlexDirection::Row => "row",
                FlexDirection::Column => "column",
            }
            .into(),
        );
    }
    for (name, value) in [
        ("gap", style.get_gap()),
        ("font-size", style.get_font_size()),
        ("line-height", style.get_line_height()),
        ("letter-spacing", style.get_letter_spacing()),
        ("border-radius", style.get_radius()),
    ] {
        if let Some(value) = value {
            declaration(name, format!("{value}px"));
        }
    }
    for (name, value) in [
        ("padding", style.get_padding()),
        ("margin", style.get_margin()),
        ("border-width", style.get_border_width()),
    ] {
        if let Some(value) = value {
            declaration(
                name,
                format!(
                    "{}px {}px {}px {}px",
                    value.top, value.right, value.bottom, value.left
                ),
            );
        }
    }
    for (name, value) in [
        ("flex-grow", style.get_grow()),
        ("flex-shrink", style.get_shrink()),
        ("font-weight", style.get_font_weight()),
        ("opacity", style.get_opacity()),
    ] {
        if let Some(value) = value {
            declaration(name, value.to_string());
        }
    }
    for (name, value) in [
        (
            "color",
            if style.get_text_gradient().is_some() {
                None
            } else {
                style.get_color()
            },
        ),
        ("background-color", style.get_background()),
        ("border-color", style.get_border_color()),
    ] {
        if let Some(value) = value {
            declaration(name, color(value));
        }
    }
    if let Some(value) = &style.get_background_image()
        && style.get_text_gradient().is_none()
    {
        declaration(
            "background-image",
            format!(
                "linear-gradient({}deg,{})",
                value.angle,
                value
                    .stops
                    .iter()
                    .map(|stop| color(*stop))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        );
    }
    if let Some(value) = &style.get_text_gradient() {
        declaration(
            "background-image",
            format!(
                "linear-gradient({}deg,{})",
                value.angle,
                value
                    .stops
                    .iter()
                    .map(|stop| color(*stop))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        );
        declaration("background-clip", "text".into());
        declaration("-webkit-background-clip", "text".into());
        declaration("color", "transparent".into());
    }
    if let Some(value) = &style.get_font_family() {
        declaration(
            "font-family",
            value.iter().map(family).collect::<Vec<_>>().join(","),
        );
    }
    if let Some(value) = style.get_field_sizing() {
        declaration(
            "field-sizing",
            match value {
                FieldSizing::Fixed => "fixed",
                FieldSizing::Content => "content",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_text_overflow() {
        declaration(
            "text-overflow",
            match value {
                TextOverflow::Clip => "clip",
                TextOverflow::Ellipsis => "ellipsis",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_line_clamp() {
        if style.get_display() != Some(Display::None) {
            declaration("display", "-webkit-box".into());
        }
        declaration("-webkit-box-orient", "vertical".into());
        declaration("-webkit-line-clamp", value.to_string());
        declaration("overflow", "hidden".into());
    }
    if let Some(value) = style.get_white_space() {
        declaration(
            "white-space",
            match value {
                WhiteSpace::Normal => "normal",
                WhiteSpace::NoWrap => "nowrap",
                WhiteSpace::Pre => "pre",
                WhiteSpace::PreWrap => "pre-wrap",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_border_style() {
        declaration(
            "border-style",
            match value {
                BorderStyle::None => "none",
                BorderStyle::Solid => "solid",
                BorderStyle::Dashed => "dashed",
                BorderStyle::Dotted => "dotted",
            }
            .into(),
        );
    }
    if let Some(side) = style.get_caption_side() {
        declaration(
            "caption-side",
            match side {
                CaptionSide::Top => "top",
                CaptionSide::Bottom => "bottom",
            }
            .into(),
        );
    }
    if style.get_line_clamp().is_none() {
        for (name, value) in [
            ("overflow-x", style.get_overflow_x()),
            ("overflow-y", style.get_overflow_y()),
        ] {
            if let Some(value) = value {
                declaration(
                    name,
                    match value {
                        Overflow::Visible => "visible",
                        Overflow::Hidden => "hidden",
                        Overflow::Clip => "clip",
                        Overflow::Auto => "auto",
                        Overflow::Scroll => "scroll",
                    }
                    .into(),
                );
            }
        }
    }
    if let Some(value) = style.get_align() {
        declaration(
            "align-items",
            match value {
                Align::Start => "flex-start",
                Align::End => "flex-end",
                Align::Center => "center",
                Align::Stretch => "stretch",
            }
            .into(),
        );
    }
    if let Some(value) = style.get_scroll_anchor() {
        declaration(
            "overflow-anchor",
            if value { "auto" } else { "none" }.into(),
        );
    }
    if let Some(value) = style.get_justify() {
        declaration(
            "justify-content",
            match value {
                Justify::Start => "flex-start",
                Justify::End => "flex-end",
                Justify::Center => "center",
                Justify::Between => "space-between",
                Justify::Around => "space-around",
                Justify::Evenly => "space-evenly",
            }
            .into(),
        );
    }
    if let Some(shadow) = style.get_box_shadow() {
        declaration(
            "box-shadow",
            match shadow {
                BoxShadow::None => "none".into(),
                BoxShadow::Outset(shadow) => format!(
                    "{}px {}px {}px {}px {}",
                    shadow.x,
                    shadow.y,
                    shadow.blur,
                    shadow.spread,
                    color(shadow.color)
                ),
            },
        );
    }
    out
}
