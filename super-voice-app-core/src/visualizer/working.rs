// SPDX-License-Identifier: GPL-3.0-only
//! The three working animations, ported from the applet's
//! `working_animations`. They are time-driven: no audio, only the wall-clock
//! milliseconds since the wait began.
//!
//! The applet drew them over a "logical span" so two side applets could share
//! one animation. The menu bar item draws it whole, so the span is the band
//! (`Full`) and `logical_span` is gone. The animations move about the
//! middle, so each is drawn in the gradient running out from there, deep at
//! the middle and light at the edges.
//!
//! The applet's numbers are in pixels on a band about 40 tall; ours is 16 pt,
//! so where one would spill, it is scaled down and says so below. Every
//! shape is kept inside the bounds.

use std::f32::consts::PI;

use serde::{Deserialize, Serialize};

use super::convert::usize_to_f32;
use super::shapes::{Fill, Rect, Shape};

#[cfg(test)]
mod tests;

/// Which working animation the item draws. The serde names are the applet's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Animation {
    /// Damped water-droplet ripple radiating from the center.
    #[default]
    Droplet,
    /// Glowing dot tracing a sine path with a fading trail.
    Comet,
    /// Three dots pulsing in sequence, a compact loading indicator.
    Dots,
}

impl Animation {
    /// Every animation, in the order the menu offers them.
    #[must_use]
    pub fn all() -> [Animation; 3] {
        [Animation::Droplet, Animation::Comet, Animation::Dots]
    }
}

/// The shapes of `animation` at `elapsed_ms` since the wait began.
#[must_use]
pub fn draw(animation: Animation, bounds: Rect, elapsed_ms: f32) -> Vec<Shape> {
    match animation {
        Animation::Droplet => droplet(bounds, elapsed_ms),
        Animation::Comet => comet(bounds, elapsed_ms),
        Animation::Dots => dots(bounds, |i| dot_pulse(elapsed_ms, i)),
    }
}

/// The dots animation's rest pose: three dots at the middle of their pulse.
/// Shown under Reduce Motion.
#[must_use]
pub fn still(bounds: Rect) -> Vec<Shape> {
    dots(bounds, |_| STILL_PULSE)
}

/// Smoothstep ease in `[edge0, edge1]`.
pub(crate) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let u = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// The gradient deep at the middle of `bounds`, light toward both edges.
fn center_out(bounds: Rect) -> Fill {
    Fill::CenterOut {
        center: (bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
        radius: bounds.h / 2.0,
    }
}

/// A circle that keeps to `bounds`: `None` when it would stick out.
fn circle(bounds: Rect, center: (f32, f32), radius: f32, alpha: f32) -> Option<Shape> {
    let shape = Shape::Circle {
        center,
        radius,
        fill: center_out(bounds),
        alpha,
    };
    bounds.contains(&shape.bounds(), 0.0).then_some(shape)
}

// ---- Droplet ----

const PERIOD_MS: f32 = 1900.0;
const RAMP_MS: f32 = 260.0;

/// How tall the ripple stands, as a share of the band: 0.30, where the
/// applet's 0.38 of a 40 px band would push the glow out of a 16 pt one.
const DROPLET_AMPLITUDE_SHARE: f32 = 0.30;

/// Vertical offset (pt, upward positive) of the rippling line at distance `d`
/// (pt) from the ripple origin. `half_width` is the distance from the origin
/// to the far edge of the animation, so the full width is `2 * half_width`.
/// Pure and deterministic.
#[allow(clippy::many_single_char_names)] // math variables: d, h, c, k are standard notation
pub(crate) fn droplet_offset(d: f32, half_width: f32, elapsed_ms: f32, h: f32) -> f32 {
    if half_width <= 0.0 {
        return 0.0;
    }
    let wfull = 2.0 * half_width;
    let c = wfull / 1700.0;
    let k = 3.0 * 4.0 * PI / wfull;
    let omega = c * k;
    let a0 = h * DROPLET_AMPLITUDE_SHARE;
    let spatial = 2.2 / wfull;
    let tdecay = 0.0026;
    let drop = |age: f32| -> f32 {
        let la = age - d / c;
        if la <= 0.0 {
            return 0.0;
        }
        a0 * (-d * spatial).exp()
            * (-la * tdecay).exp()
            * smoothstep(0.0, RAMP_MS, la)
            * (omega * la).sin()
    };
    let age_now = elapsed_ms % PERIOD_MS;
    drop(age_now) + drop(age_now + PERIOD_MS)
}

/// The line's thickness where the drop lands, and at its far ends.
const LINE_WIDTH: (f32, f32) = (2.6, 0.7);

/// The glow's thickness where the drop lands, and at its far ends.
const GLOW_WIDTH: (f32, f32) = (5.0, 1.2);

/// How thick a band of `widths` (at the origin, at the ends) is `d` from the
/// origin, `half_width` being as far as the line runs: full near the origin,
/// thinning mostly toward the ends.
fn taper(widths: (f32, f32), d: f32, half_width: f32) -> f32 {
    let t = (d / half_width).clamp(0.0, 1.0);
    let (full, thin) = widths;
    thin + (full - thin) * (1.0 - t * t)
}

/// The band along `samples`, each a point and its distance from the
/// origin, as thick as [`taper`] says there. A stroke has one width, so the
/// band is a filled outline: one side out along each point's normal, the
/// other side back. Its points are kept inside `bounds`.
fn ribbon(
    samples: &[((f32, f32), f32)],
    widths: (f32, f32),
    half_width: f32,
    bounds: Rect,
) -> Vec<(f32, f32)> {
    let Some(last) = samples.len().checked_sub(1) else {
        return Vec::new();
    };
    let edge = |i: usize, side: f32| {
        let (point, d) = samples[i];
        // The normal to the line here, from its neighbours on either side.
        let (before, after) = (samples[i.saturating_sub(1)].0, samples[(i + 1).min(last)].0);
        let (tx, ty) = (after.0 - before.0, after.1 - before.1);
        let length = tx.hypot(ty).max(f32::EPSILON);
        let reach = side * taper(widths, d, half_width) / 2.0;
        (
            (point.0 - ty / length * reach).clamp(bounds.x, bounds.x + bounds.w),
            (point.1 + tx / length * reach).clamp(bounds.y, bounds.y + bounds.h),
        )
    };
    (0..=last)
        .map(|i| edge(i, 1.0))
        .chain((0..=last).rev().map(|i| edge(i, -1.0)))
        .collect()
}

fn droplet(bounds: Rect, elapsed_ms: f32) -> Vec<Shape> {
    let (w, h) = (bounds.w, bounds.h);
    let mid_y = bounds.y + h / 2.0;
    let half_width = w / 2.0;

    // Sample the line every 2 pt, and at the far edge too, each point with
    // how far it lies from the ripple's origin, the middle.
    let mut samples = Vec::new();
    let mut lx = 0.0;
    loop {
        let d = (lx - half_width).abs();
        let y = droplet_offset(d, half_width, elapsed_ms, h);
        samples.push(((bounds.x + lx, mid_y - y), d));
        if lx >= w {
            break;
        }
        lx = (lx + 2.0).min(w);
    }

    // Glow approximation: a wide, faint band beneath the line. Both thin
    // toward the ends, away from the origin.
    let mut shapes = vec![
        Shape::Polygon {
            points: ribbon(&samples, GLOW_WIDTH, half_width, bounds),
            fill: center_out(bounds),
            alpha: 0.25,
        },
        Shape::Polygon {
            points: ribbon(&samples, LINE_WIDTH, half_width, bounds),
            fill: center_out(bounds),
            alpha: 1.0,
        },
    ];

    // Impact flash at the ripple origin for the first ~180ms of each droplet.
    let impact = (1.0 - (elapsed_ms % PERIOD_MS) / 180.0).max(0.0);
    if impact > 0.0 {
        let origin = (bounds.x + half_width, mid_y);
        shapes.extend(circle(bounds, origin, 2.4 + 3.0 * impact, 0.8 * impact));
    }
    shapes
}

// ---- Comet ----

/// How tall the sine path stands, as a share of the band: 0.25, where the
/// applet's 0.30 of a 40 px band leaves no room for the head in 16 pt.
const COMET_AMPLITUDE_SHARE: f32 = 0.25;
/// The head's radius: 2.5, from the applet's 4, so head and path fit the band.
const COMET_HEAD_RADIUS: f32 = 2.5;
/// The head's glow: 3.5, from the applet's 7.
const COMET_GLOW_RADIUS: f32 = 3.5;
/// The trail's radius, `a` being how near the head: `1.2 * a + 0.4`, from the
/// applet's `2 * a + 0.6`, so a dot never outgrows the head.
const COMET_TRAIL_RADIUS: (f32, f32) = (1.2, 0.4);
/// How thick the guide line is, in points: the applet's 1.4.
const COMET_GUIDE_WIDTH: f32 = 1.4;
const COMET_TRAIL_DOTS: usize = 44;

fn comet(bounds: Rect, elapsed_ms: f32) -> Vec<Shape> {
    let (w, h) = (bounds.w, bounds.h);
    if w <= 0.0 {
        return Vec::new();
    }
    let mid_y = bounds.y + h / 2.0;
    let amp = h * COMET_AMPLITUDE_SHARE;
    let k = 2.0 * PI * 1.8 / w;
    // `lx` is an x within the band.
    let path_y = |lx: f32| mid_y + amp * (lx * k).sin();

    // Faint guide line across the band, as a ribbon of one thickness.
    let mut guide = Vec::new();
    let mut local = 0.0;
    while local <= w {
        guide.push(((bounds.x + local, path_y(local)), 0.0));
        local += 3.0;
    }
    let mut shapes = vec![Shape::Polygon {
        points: ribbon(&guide, (COMET_GUIDE_WIDTH, COMET_GUIDE_WIDTH), w, bounds),
        fill: center_out(bounds),
        alpha: 0.18,
    }];

    // Comet head + fading trail. The head enters 20 pt before the band and
    // leaves 20 pt past it; what would stick out of the band is not drawn.
    let head = (elapsed_ms * 0.11) % (w + 40.0) - 20.0;
    for i in (0..=COMET_TRAIL_DOTS).rev() {
        let lx = head - usize_to_f32(i) * 3.0;
        if lx < 0.0 || lx > w {
            continue;
        }
        let center = (bounds.x + lx, path_y(lx));
        let a = 1.0 - usize_to_f32(i) / usize_to_f32(COMET_TRAIL_DOTS);
        let radius = if i == 0 {
            COMET_HEAD_RADIUS
        } else {
            COMET_TRAIL_RADIUS.0 * a + COMET_TRAIL_RADIUS.1
        };
        let glow = if i == 0 {
            circle(bounds, center, COMET_GLOW_RADIUS, 0.3)
        } else {
            None
        };
        let dot = circle(bounds, center, radius, a * a * 0.9);
        // The glow goes under the head, and goes with it.
        if i == 0 && glow.is_none() {
            continue;
        }
        shapes.extend(glow);
        shapes.extend(dot);
    }
    shapes
}

// ---- Dots ----

/// Where in its pulse a dot rests under Reduce Motion: the middle of its range.
const STILL_PULSE: f32 = 0.55;

/// How far into its pulse dot `i` is, 0.1 to 1.0: each dot is offset in phase
/// so they ripple left to right.
fn dot_pulse(elapsed_ms: f32, i: usize) -> f32 {
    0.45f32.mul_add((elapsed_ms * 0.004 - usize_to_f32(i) * 0.6).sin(), 0.55)
}

/// Three dots pulsing in sequence, a compact "working" indicator, centred on
/// `bounds`. `pulse` gives each dot's place in its pulse.
///
/// The applet's gap (8.5% of the width) and radius (18% of the height) suit
/// a 160 px strip. On a 32 pt band the gap would be under 3 pt, so it is 20%
/// of the width, and the radius 12% of the height, so the dots stay apart.
fn dots(bounds: Rect, pulse: impl Fn(usize) -> f32) -> Vec<Shape> {
    let (w, h) = (bounds.w, bounds.h);
    if w <= 0.0 {
        return Vec::new();
    }
    let cy = bounds.y + h / 2.0;
    let gap = (w * 0.2).min(28.0);
    let r = (h * 0.12).min(7.0);
    // Centre the three-dot group on the band centre (dots at -gap, 0, +gap).
    let cx = bounds.x + w / 2.0 - gap;

    let mut shapes = Vec::new();
    for i in 0..3 {
        let s = pulse(i);
        let alpha = 0.7f32.mul_add(s, 0.3);
        let radius = r * 0.5f32.mul_add(s, 0.7);
        let center = (cx + usize_to_f32(i) * gap, cy);
        // Soft glow under-dot, 1.5 wide, from the applet's 2.
        shapes.extend(circle(bounds, center, radius + 1.5, alpha * 0.3));
        shapes.extend(circle(bounds, center, radius, alpha));
    }
    shapes
}
