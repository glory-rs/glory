use glory_style::{Align, Color, Display, Justify, LinearGradient, Overflow, Style};

#[test]
fn line_clamp_and_text_gradient_lower_to_complete_css_contracts() {
    let gradient = LinearGradient {
        angle: 90.0,
        stops: vec![Color(255, 0, 0, 255), Color(0, 0, 255, 255)],
    };
    let css = glory_html::style(
        &Style::new()
            .color(Color(10, 20, 30, 255))
            .background_image(LinearGradient {
                angle: 0.0,
                stops: vec![Color(0, 0, 0, 255), Color(1, 1, 1, 255)],
            })
            .overflow_x(Overflow::Visible)
            .overflow_y(Overflow::Auto)
            .line_clamp(2)
            .text_gradient(gradient.clone()),
    );
    for expected in [
        "background-image:linear-gradient(90deg,#ff0000ff,#0000ffff)",
        "background-clip:text",
        "-webkit-background-clip:text",
        "color:transparent",
        "display:-webkit-box",
        "-webkit-box-orient:vertical",
        "-webkit-line-clamp:2",
        "overflow:hidden",
    ] {
        assert!(css.contains(expected), "missing {expected} in {css}");
    }
    assert!(
        !css.contains("overflow-x:"),
        "unexpected overflow-x in {css}"
    );
    assert!(
        !css.contains("overflow-y:"),
        "unexpected overflow-y in {css}"
    );
    assert_eq!(css.matches("color:").count(), 1, "{css}");
    assert_eq!(css.matches("background-image:").count(), 1, "{css}");

    let hidden = glory_html::style(
        &Style::new()
            .display(Display::None)
            .line_clamp(2)
            .grow(1.0)
            .shrink(0.0)
            .align(Align::Center)
            .justify(Justify::Between)
            .background(Color(255, 255, 255, 255))
            .font_size(14.0)
            .line_height(20.0),
    );
    assert!(hidden.contains("display:none;"), "{hidden}");
    assert!(!hidden.contains("display:-webkit-box"), "{hidden}");
}
