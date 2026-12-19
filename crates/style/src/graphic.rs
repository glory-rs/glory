//! Host-independent path and stroke values.
use crate::Color;

pub const MAX_GRAPHIC_COMMANDS: usize = 256;
pub const MAX_GRAPHIC_COORDINATE: f64 = 1_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphicPoint {
    pub x: f64,
    pub y: f64,
}
impl GraphicPoint {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn is_valid(self) -> bool {
        [self.x, self.y]
            .into_iter()
            .all(|value| value.is_finite() && value.abs() <= MAX_GRAPHIC_COORDINATE)
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCommand {
    Move(GraphicPoint),
    Line(GraphicPoint),
    Cubic {
        first: GraphicPoint,
        second: GraphicPoint,
        end: GraphicPoint,
    },
    Close,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeCap {
    #[default]
    Butt,
    Round,
    Square,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphicStroke {
    pub color: Color,
    pub width: f64,
    pub cap: StrokeCap,
}
