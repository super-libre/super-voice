// SPDX-License-Identifier: GPL-3.0-only
//! The applet's four visualization styles, as shapes.
//!
//! Ported from the applet's `ui/components/visualizations`. The applet draws
//! in pixels onto an iced canvas; here each style returns [`Shape`]s in
//! points, and the front end paints them. Only the full spectrum is drawn.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::shapes::{Fill, Rect, Shape};

#[cfg(test)]
mod tests;

/// Which style the item draws. The serde names are the applet's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Style {
    /// Bars centred vertically.
    #[default]
    #[serde(rename = "c_equalizer")]
    CenteredBars,
    /// Bars standing on the bottom edge.
    #[serde(rename = "b_equalizer")]
    Equalizer,
    /// One pill across the width that thickens with the voice.
    #[serde(rename = "pulse")]
    Pulse,
    /// A smooth curve over the bottom edge.
    #[serde(rename = "waveform")]
    Waveform,
}

impl Style {
    /// Every style, in the order the menu offers them.
    #[must_use]
    pub fn all() -> [Style; 4] {
        [
            Style::CenteredBars,
            Style::Equalizer,
            Style::Pulse,
            Style::Waveform,
        ]
    }
}

/// Maximum number of frequency bands any bar or waveform style reads.
/// Frequency data may carry more; the extras are ignored so sizing stays
/// stable across inputs.
pub const MAX_VISUALIZATION_BANDS: usize = 32;

/// The level at which a band fills its style's height. Louder is capped.
pub const FREQUENCY_NORMALIZATION_MAX: f32 = 3.0;

/// How far apart bars sit, in points: a 2 pt bar and a 2 pt gap.
pub const BAR_PITCH_PT: f32 = 4.0;

/// The share of the pitch a bar takes.
const BAR_SHARE: f32 = 0.5;

const SMOOTHING_PASSES: usize = 4;
const STROKE_WIDTH: f32 = 1.5;
const FILL_OPACITY: f32 = 0.3;

use super::convert::{f32_to_usize, usize_to_f32};

/// The bands a style draws: all of them, up to [`MAX_VISUALIZATION_BANDS`].
/// (The applet also split the spectrum between a left and a right applet;
/// the menu bar item draws it whole.)
#[must_use]
pub fn visible_band_range(total_bands: usize) -> Range<usize> {
    0..total_bands.min(MAX_VISUALIZATION_BANDS)
}

/// How many bars fit along `length` points at [`BAR_PITCH_PT`]: at least one.
fn bar_count(length: f32) -> usize {
    f32_to_usize((length / BAR_PITCH_PT).round()).max(1)
}

/// The level of bar `bar` of `bars` spread evenly over `bands`: the two bands
/// its middle falls between, blended by how close it sits to each. With more
/// bars than bands, neighbors step smoothly between band levels; with fewer,
/// each bar reads the spectrum where it stands.
#[must_use]
pub fn bar_level(bands: &[f32], bar: usize, bars: usize) -> f32 {
    let Some(last) = bands.len().checked_sub(1) else {
        return 0.0;
    };
    let at = ((usize_to_f32(bar) + 0.5) * usize_to_f32(bands.len()) / usize_to_f32(bars) - 0.5)
        .clamp(0.0, usize_to_f32(last));
    let below = f32_to_usize(at);
    let above = (below + 1).min(last);
    let t = at - usize_to_f32(below);
    bands[below] * (1.0 - t) + bands[above] * t
}

/// The applet's per-style numbers, kept in points. The applet's pixels become
/// points one to one.
struct Config {
    /// Margins inside the bounds: top, right, bottom, left.
    margins: (f32, f32, f32, f32),
    corner_radius: f32,
    min_element_height: f32,
    height_safety_margin: f32,
}

impl Config {
    fn effective_bounds(&self, canvas: Rect) -> Rect {
        let (top, right, bottom, left) = self.margins;
        Rect {
            x: canvas.x + left,
            y: canvas.y + top,
            w: canvas.w - (left + right),
            h: canvas.h - (top + bottom),
        }
    }

    /// Maximum safe element height within the canvas.
    fn max_element_height(&self, canvas_height: f32) -> f32 {
        (canvas_height - self.height_safety_margin).max(1.0)
    }

    /// Minimum element height: a quarter of the canvas, up to the style's own.
    fn min_element_height(&self, canvas_height: f32) -> f32 {
        (canvas_height / 4.0).min(self.min_element_height).max(1.0)
    }

    fn clamped_element_height(&self, desired: f32, canvas_height: f32) -> f32 {
        desired
            .max(self.min_element_height(canvas_height))
            .min(self.max_element_height(canvas_height))
    }
}

const CENTERED_BARS: Config = Config {
    margins: (1.0, 0.0, 1.0, 0.0),
    corner_radius: 24.0,
    min_element_height: 4.0,
    height_safety_margin: 0.0,
};

const EQUALIZER: Config = Config {
    margins: (1.0, 2.0, 0.0, 2.0),
    corner_radius: 1.0,
    min_element_height: 4.0,
    height_safety_margin: 0.0,
};

const PULSE: Config = Config {
    margins: (2.0, 2.0, 2.0, 2.0),
    corner_radius: 0.0,
    min_element_height: 4.0,
    height_safety_margin: 1.0,
};

/// The waveform's margins are the applet's 1 pt above and below. It also
/// keeps half its stroke from each end, because its round caps would
/// otherwise reach past the bounds (the applet let them spill one pixel).
const WAVEFORM: Config = Config {
    margins: (1.0, STROKE_WIDTH / 2.0, 1.0, STROKE_WIDTH / 2.0),
    corner_radius: 0.0,
    min_element_height: 0.0,
    height_safety_margin: 0.0,
};

/// Replace what isn't a level (NaN, infinity, negative) with silence.
fn clean(level: f32) -> f32 {
    if level.is_finite() {
        level.max(0.0)
    } else {
        0.0
    }
}

/// What `style` draws inside `bounds`, for the frame's `bands` and
/// `total_energy`. Every shape lies inside `bounds`.
#[must_use]
pub fn draw(style: Style, bounds: Rect, bands: &[f32], total_energy: f32) -> Vec<Shape> {
    let bands: Vec<f32> = bands[visible_band_range(bands.len())]
        .iter()
        .map(|&b| clean(b))
        .collect();
    let total_energy = clean(total_energy);
    match style {
        Style::CenteredBars => bars(&CENTERED_BARS, false, bounds, &bands),
        Style::Equalizer => bars(&EQUALIZER, true, bounds, &bands),
        Style::Pulse => pulse(bounds, &bands, total_energy),
        Style::Waveform => waveform(bounds, &bands),
    }
}

/// The gradient running up `bounds`, deep at the bottom.
fn bottom_to_top(bounds: Rect) -> Fill {
    let x = bounds.x + bounds.w / 2.0;
    Fill::Along {
        from: (x, bounds.y + bounds.h),
        to: (x, bounds.y),
    }
}

/// The gradient deep at the middle of `bounds`, light toward both edges.
fn center_out(bounds: Rect) -> Fill {
    Fill::CenterOut {
        center: (bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
        radius: bounds.h / 2.0,
    }
}

/// The vertical-bar family (bottom and centered). They differ only in their
/// [`Config`] and where a bar is anchored; the rest is shared. One gradient
/// spans the whole band the way the bars grow, deep where they start, so a
/// bar takes the colors of the heights it reaches.
fn bars(config: &Config, from_bottom: bool, bounds: Rect, bands: &[f32]) -> Vec<Shape> {
    let effective = config.effective_bounds(bounds);
    // No room, nothing to draw. No bands (a take before its first ones
    // arrive, or malformed data) is silence: `bar_level` reads them as 0, so
    // every bar stands at its minimum.
    if effective.w <= 0.0 || effective.h <= 0.0 {
        return Vec::new();
    }

    // As many bars as the length holds, whatever the band count, so a longer
    // item draws more bars rather than wider ones.
    let bars_to_show = bar_count(effective.w);
    let bars_f32 = usize_to_f32(bars_to_show);
    let bar_width = effective.w / bars_f32 * BAR_SHARE;
    let spacing = effective.w / bars_f32 * (1.0 - BAR_SHARE);

    // Center the bars in the available width.
    let total_width = bar_width * bars_f32 + spacing * usize_to_f32(bars_to_show - 1);
    let start_x = effective.x + (effective.w - total_width) / 2.0;

    let fill = if from_bottom {
        bottom_to_top(bounds)
    } else {
        center_out(bounds)
    };
    let max_height = config.max_element_height(effective.h);

    (0..bars_to_show)
        .map(|bar| {
            let level = bar_level(bands, bar, bars_to_show);
            let factor = (level / FREQUENCY_NORMALIZATION_MAX).min(1.0);
            let height = config.clamped_element_height(max_height * factor, effective.h);
            let y = if from_bottom {
                effective.y + effective.h - height
            } else {
                effective.y + (effective.h - height) / 2.0
            };
            Shape::RoundedRect {
                rect: Rect {
                    x: start_x + usize_to_f32(bar) * (bar_width + spacing),
                    y,
                    w: bar_width,
                    h: height,
                },
                // Like the applet's canvas, a radius past half the shorter side
                // means a fully rounded end.
                radius: config.corner_radius.min(bar_width / 2.0).min(height / 2.0),
                fill,
                alpha: 1.0,
            }
        })
        .collect()
}

/// A horizontal pill that grows in thickness with audio intensity.
fn pulse(bounds: Rect, bands: &[f32], total_energy: f32) -> Vec<Shape> {
    let effective = PULSE.effective_bounds(bounds);
    if effective.w <= 0.0 || effective.h <= 0.0 {
        return Vec::new();
    }

    // Focus on vocal frequencies (bands 8-24) for pulse intensity.
    let vocal: Vec<f32> = bands.iter().copied().skip(8).take(16).collect();
    let average_vocal_energy = if vocal.is_empty() {
        total_energy
    } else {
        vocal.iter().sum::<f32>() / usize_to_f32(vocal.len())
    };
    let intensity = (average_vocal_energy / FREQUENCY_NORMALIZATION_MAX).min(1.0);

    // Thickness: 2 pt when silent, up to 80% of the available height.
    let min_height = 2.0;
    let max_height = effective.h * 0.8;
    let height = min_height + (max_height - min_height) * intensity;

    vec![Shape::RoundedRect {
        rect: Rect {
            x: effective.x,
            y: effective.y + (effective.h - height) / 2.0,
            w: effective.w,
            h: height,
        },
        // Fully rounded ends: a pill.
        radius: (height / 2.0).min(effective.w / 2.0),
        fill: center_out(bounds),
        alpha: 1.0,
    }]
}

/// Bottom-aligned frequency waveform: the bands as a smooth continuous wave
/// rising from the bottom edge.
fn waveform(bounds: Rect, bands: &[f32]) -> Vec<Shape> {
    let effective = WAVEFORM.effective_bounds(bounds);
    if effective.w <= 0.0 || effective.h <= 0.0 {
        return Vec::new();
    }
    let mut control_points = build_control_points(bands, effective);
    smooth_control_points(&mut control_points);
    let line = compute_wave_points(&control_points, effective);
    vec![Shape::Wave {
        line,
        baseline: effective.y + effective.h,
        stroke: STROKE_WIDTH,
        fill_alpha: FILL_OPACITY,
        fill: bottom_to_top(bounds),
        alpha: 1.0,
    }]
}

/// Map the bands to `(x, height)` control points, padding the ends with
/// virtual zero points so the spline enters and exits smoothly.
fn build_control_points(bands: &[f32], effective: Rect) -> Vec<(f32, f32)> {
    let max_height = WAVEFORM.max_element_height(effective.h);
    let count = usize_to_f32(bands.len());

    let mut points = vec![(-0.1, 0.0)];
    for (i, band) in bands.iter().enumerate() {
        let amplitude = band / FREQUENCY_NORMALIZATION_MAX;
        points.push((
            (usize_to_f32(i) + 0.5) / count,
            (amplitude * max_height).min(max_height),
        ));
    }
    points.push((1.1, 0.0));
    points
}

/// Smooth control-point heights with repeated 3-tap averaging passes.
fn smooth_control_points(points: &mut Vec<(f32, f32)>) {
    for _ in 0..SMOOTHING_PASSES {
        let mut smoothed = points.clone();
        for i in 1..points.len().saturating_sub(1) {
            let (prev, curr, next) = (points[i - 1].1, points[i].1, points[i + 1].1);
            smoothed[i].1 = prev * 0.25 + curr * 0.5 + next * 0.25;
        }
        *points = smoothed;
    }
}

/// Sample the Catmull-Rom spline through `control_points` at one point per
/// horizontal point, returning points along the curve in the bounds' space.
fn compute_wave_points(control_points: &[(f32, f32)], effective: Rect) -> Vec<(f32, f32)> {
    // No control points, no curve. The segment search below indexes
    // `control_points.len() - 1`, which underflows on an empty slice.
    if control_points.is_empty() {
        return Vec::new();
    }

    let render_points = f32_to_usize(effective.w).max(1);
    let bottom_y = effective.y + effective.h;

    let min_x = control_points
        .iter()
        .map(|p| p.0)
        .fold(f32::INFINITY, f32::min);
    let max_x = control_points
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let span = max_x - min_x;

    (0..=render_points)
        .map(|i| {
            let t = min_x + (usize_to_f32(i) / usize_to_f32(render_points)) * span;

            // Find the segment containing `t`.
            let mut prev_idx = 0;
            for j in 0..control_points.len().saturating_sub(1) {
                if t >= control_points[j].0 && t <= control_points[j + 1].0 {
                    prev_idx = j;
                    break;
                }
            }
            let next_idx = (prev_idx + 1).min(control_points.len() - 1);

            // Four points for Catmull-Rom interpolation.
            let p0 = control_points[prev_idx.saturating_sub(1)].1;
            let p1 = control_points[prev_idx].1;
            let p2 = control_points[next_idx].1;
            let p3 = control_points[(next_idx + 1).min(control_points.len() - 1)].1;

            // Local parameter within the segment; degenerate segments map to 0.
            let segment = control_points[next_idx].0 - control_points[prev_idx].0;
            let local_t = if segment.abs() < f32::EPSILON {
                0.0
            } else {
                (t - control_points[prev_idx].0) / segment
            };

            let t2 = local_t * local_t;
            let t3 = t2 * local_t;
            let height = 0.5
                * ((2.0 * p1)
                    + (-p0 + p2) * local_t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
            let clamped = height.max(0.0).min(effective.h);

            // Map `t` back into the 0.0..1.0 drawable range.
            let drawable_t = if span.abs() < f32::EPSILON {
                0.0
            } else {
                (t - min_x) / span
            }
            .clamp(0.0, 1.0);

            (effective.x + drawable_t * effective.w, bottom_y - clamped)
        })
        .collect()
}
