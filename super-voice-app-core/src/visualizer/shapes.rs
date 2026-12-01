// SPDX-License-Identifier: GPL-3.0-only
//! What a style draws: shapes in points, with the origin at the top left.
//!
//! The front end paints them with whatever it has. A shape names how the
//! feature's gradient maps onto it, and the colors come from the palette.

/// A rectangle, in points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Whether `other` lies inside this rectangle, give or take `slack`
    /// for floating point.
    #[must_use]
    pub fn contains(&self, other: &Rect, slack: f32) -> bool {
        other.x >= self.x - slack
            && other.y >= self.y - slack
            && other.x + other.w <= self.x + self.w + slack
            && other.y + other.h <= self.y + self.h + slack
    }
}

/// How the gradient's stops map onto a shape. Coordinates are absolute points,
/// in the space the shapes are in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fill {
    /// Stop 0 (the deep end) at `from`, the last stop at `to`. What grows
    /// from the bottom runs `from` the bottom edge `to` the top one.
    Along { from: (f32, f32), to: (f32, f32) },
    /// Stop 0 at `center`, the last stop `radius` away from it along the
    /// vertical, on both sides. What grows out of the middle.
    CenterOut { center: (f32, f32), radius: f32 },
    /// The gradient's first stop all over.
    Solid,
}

/// One thing to paint.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    RoundedRect {
        rect: Rect,
        radius: f32,
        fill: Fill,
        alpha: f32,
    },
    Circle {
        center: (f32, f32),
        radius: f32,
        fill: Fill,
        alpha: f32,
    },
    /// A circle's outline, `width` thick, centered on `radius`.
    Ring {
        center: (f32, f32),
        radius: f32,
        width: f32,
        fill: Fill,
        alpha: f32,
    },
    /// A curve with the area between it and `baseline` filled. The curve is
    /// stroked `stroke` thick, round-capped, in `fill`; the area is `fill` at
    /// `fill_alpha`. `alpha` multiplies both.
    Wave {
        line: Vec<(f32, f32)>,
        baseline: f32,
        stroke: f32,
        fill_alpha: f32,
        fill: Fill,
        alpha: f32,
    },
    /// A closed outline, filled. For what has no other shape: a band whose
    /// thickness varies along its length, such as the droplet's line.
    Polygon {
        points: Vec<(f32, f32)>,
        fill: Fill,
        alpha: f32,
    },
}

impl Shape {
    /// The smallest rectangle holding everything the shape paints.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        match self {
            Shape::RoundedRect { rect, .. } => *rect,
            Shape::Circle { center, radius, .. } => around(*center, *radius),
            Shape::Ring {
                center,
                radius,
                width,
                ..
            } => around(*center, radius + width / 2.0),
            Shape::Polygon { points, .. } => {
                let Some(first) = points.first() else {
                    return Rect::default();
                };
                let (mut left, mut right) = (first.0, first.0);
                let (mut top, mut bottom) = (first.1, first.1);
                for &(x, y) in points {
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
                Rect {
                    x: left,
                    y: top,
                    w: right - left,
                    h: bottom - top,
                }
            }
            Shape::Wave {
                line,
                baseline,
                stroke,
                ..
            } => {
                let Some(first) = line.first() else {
                    return Rect::default();
                };
                let (mut left, mut right) = (first.0, first.0);
                let (mut top, mut bottom) = (*baseline, *baseline);
                for &(x, y) in line {
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
                let half = stroke / 2.0;
                Rect {
                    x: left - half,
                    y: top - half,
                    w: right - left + stroke,
                    h: bottom - top + stroke,
                }
            }
        }
    }
}

/// The gradient deep at the middle of `bounds`, light toward the top and
/// bottom edges.
pub(crate) fn center_out(bounds: Rect) -> Fill {
    Fill::CenterOut {
        center: (bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
        radius: bounds.h / 2.0,
    }
}

fn around(center: (f32, f32), radius: f32) -> Rect {
    Rect {
        x: center.0 - radius,
        y: center.1 - radius,
        w: radius * 2.0,
        h: radius * 2.0,
    }
}
