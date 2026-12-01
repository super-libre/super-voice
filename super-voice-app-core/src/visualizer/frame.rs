// SPDX-License-Identifier: GPL-3.0-only
//! One frame of the menu bar item: where the glyph is and what the shapes
//! are, with the glyph splitting into the visualization as `morph` goes from
//! 0 to 1.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::Feature;
use super::phase::Showing;
use super::shapes::{Fill, Rect, Shape};
use super::styles::{self, Style};
use super::working::{self, Animation};

/// The width of the item at rest, in points: square.
pub const REST_WIDTH: f32 = 24.0;
/// The item's height, in points. The menu bar may be taller; the item is
/// centered in it.
pub const ITEM_HEIGHT: f32 = 24.0;
/// The template glyph's side, in points: the PDF's page, square.
pub const GLYPH_SIZE: f32 = 18.0;
/// The drawing band's height, in points.
const BAND_HEIGHT: f32 = 16.0;
/// Space between the item's edge and the drawing band, in points.
const BAND_INSET: f32 = 4.0;
/// How long the glyph takes to split, and to join again.
const MORPH: Duration = Duration::from_millis(300);
/// How long live audio may go without new bands before the item stops its
/// clock: nothing it draws would move until more arrive.
pub const BANDS_TIMEOUT: Duration = Duration::from_millis(250);

/// How wide the item is while it shows activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    /// Every size, in the order the menu offers them.
    #[must_use]
    pub fn all() -> [Size; 3] {
        [Size::Small, Size::Medium, Size::Large]
    }

    /// The item's width in points.
    #[must_use]
    pub fn points(self) -> f32 {
        match self {
            Self::Small => 32.0,
            Self::Medium => 40.0,
            Self::Large => 56.0,
        }
    }
}

/// The clock behind `morph`: eased between two values over 300 ms, and
/// re-aimed from wherever it is, so a reversal never jumps.
#[derive(Debug, Clone, Copy)]
pub struct Morph {
    from: f32,
    to: f32,
    started: Instant,
}

impl Morph {
    /// At rest: the glyph, whole.
    #[must_use]
    pub fn rest() -> Self {
        // Started a whole morph ago, so it has already arrived.
        let now = Instant::now();
        Self {
            from: 0.0,
            to: 0.0,
            started: now.checked_sub(MORPH).unwrap_or(now),
        }
    }

    /// Head for `target` (0 to 1) from the current value.
    pub fn toward(&mut self, target: f32, now: Instant) {
        self.from = self.value(now);
        self.to = target.clamp(0.0, 1.0);
        self.started = now;
    }

    /// The eased value at `now`.
    #[must_use]
    pub fn value(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / MORPH.as_secs_f32())
            .clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        self.from + (self.to - self.from) * eased
    }

    /// Whether it has arrived, so no more frames are owed.
    #[must_use]
    pub fn settled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= MORPH
    }

    /// How long until it arrives: zero once it has.
    #[must_use]
    pub fn settles_in(&self, now: Instant) -> Duration {
        MORPH.saturating_sub(now.saturating_duration_since(self.started))
    }
}

/// What the item draws across the morph. While a feature is active, it
/// draws what is shown now. Once nothing is, it keeps drawing the last
/// activity, held still and at its width, while the glyph joins again, and
/// rests only once the glyph is whole: the bars fold back rather than
/// vanish, and the item narrows only when they are gone.
#[derive(Debug, Clone, Copy)]
pub struct Scene {
    morph: Morph,
    /// The last activity shown: [`Showing::Rest`] only before the first.
    last: Showing,
    /// Whether something is shown now, so the morph heads for 1.
    active: bool,
}

impl Scene {
    /// At rest: the glyph, whole.
    #[must_use]
    pub fn rest() -> Self {
        Self {
            morph: Morph::rest(),
            last: Showing::Rest,
            active: false,
        }
    }

    /// Follow what the item shows at `now`. Returns whether it turned
    /// between rest and activity, which re-aims the morph from wherever it
    /// is.
    pub fn follow(&mut self, showing: Showing, now: Instant) -> bool {
        let active = showing != Showing::Rest;
        if active {
            self.last = showing;
        }
        let turned = active != self.active;
        if turned {
            self.active = active;
            self.morph.toward(if active { 1.0 } else { 0.0 }, now);
        }
        turned
    }

    /// Whether something is shown, whatever the morph.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether the morph has arrived, so it owes no more frames.
    #[must_use]
    pub fn settled(&self, now: Instant) -> bool {
        self.morph.settled(now)
    }

    /// Whether nothing is shown and the glyph is whole again.
    #[must_use]
    pub fn at_rest(&self, now: Instant) -> bool {
        !self.active && self.morph.settled(now)
    }

    /// How long until the item is at rest, when nothing is shown: zero once
    /// the glyph is whole. `None` while something is. A clock that can stop
    /// (a display link, while its display sleeps) can't be what rests the
    /// item, so this says when to rest it without one.
    #[must_use]
    pub fn rests_in(&self, now: Instant) -> Option<Duration> {
        (!self.active).then(|| self.morph.settles_in(now))
    }

    /// What to draw at `now`: what is shown, or while the glyph joins
    /// again, the last activity.
    #[must_use]
    pub fn showing(&self, now: Instant) -> Showing {
        if self.at_rest(now) {
            Showing::Rest
        } else {
            self.last
        }
    }

    /// The morph at `now`: 0 is the glyph, 1 the visualization.
    #[must_use]
    pub fn morph(&self, now: Instant) -> f32 {
        self.morph.value(now)
    }

    /// The item's width at `now`, for `size`.
    #[must_use]
    pub fn width(&self, now: Instant, size: Size) -> f32 {
        width(self.showing(now), size)
    }

    /// Whether the clock can stop until the next bands: the item shows one
    /// feature's live audio, the morph has settled, and no bands have come
    /// for [`BANDS_TIMEOUT`] (or none at all, `bands_at` being `None`). Live
    /// audio moves only with its bands. A working animation, the morph, and
    /// the two features' turns (`alternating`) move with the clock.
    #[must_use]
    pub fn waits_for_bands(
        &self,
        alternating: bool,
        bands_at: Option<Instant>,
        now: Instant,
    ) -> bool {
        self.active
            && matches!(self.last, Showing::Live(_))
            && !alternating
            && self.morph.settled(now)
            && bands_at.is_none_or(|at| now.saturating_duration_since(at) >= BANDS_TIMEOUT)
    }
}

/// The item's width while it draws `showing`: [`REST_WIDTH`] at rest, and
/// `size` while active.
#[must_use]
pub fn width(showing: Showing, size: Size) -> f32 {
    match showing {
        Showing::Rest => REST_WIDTH,
        Showing::Live(_) | Showing::Working { .. } => size.points(),
    }
}

/// What a frame is made of.
#[derive(Debug, Clone, Copy)]
pub struct FrameInput<'a> {
    pub showing: Showing,
    /// 0 is the glyph, 1 is the visualization.
    pub morph: f32,
    pub bands: &'a [f32],
    pub total_energy: f32,
    pub style: Style,
    pub animation: Animation,
    pub size: Size,
    pub reduce_motion: bool,
}

/// The template glyph's pose ([`GLYPH_SIZE`] square), centered vertically.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    pub x: f32,
    pub scale_x: f32,
    pub opacity: f32,
}

/// One frame to paint.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// The item's width in points; its height is [`ITEM_HEIGHT`].
    pub width: f32,
    pub glyph: Glyph,
    pub shapes: Vec<Shape>,
    /// Whose colors the shapes take.
    pub feature: Option<Feature>,
}

/// Compose the frame for `input`.
#[must_use]
pub fn frame(input: &FrameInput) -> Frame {
    let m = if input.morph.is_nan() {
        0.0
    } else {
        input.morph.clamp(0.0, 1.0)
    };
    let width = width(input.showing, input.size);
    let feature = match input.showing {
        Showing::Rest => None,
        Showing::Live(f) | Showing::Working { feature: f, .. } => Some(f),
    };
    let bounds = Rect {
        x: BAND_INSET,
        y: BAND_INSET,
        w: width - 2.0 * BAND_INSET,
        h: BAND_HEIGHT,
    };
    let targets = match input.showing {
        Showing::Rest => Vec::new(),
        Showing::Live(_) => styles::draw(input.style, bounds, input.bands, input.total_energy),
        Showing::Working { elapsed_ms, .. } => {
            if input.reduce_motion {
                working::still(bounds)
            } else {
                working::draw(input.animation, bounds, elapsed_ms)
            }
        }
    };
    let glyph_x = (width - GLYPH_SIZE) / 2.0;
    let (glyph, shapes) = if input.reduce_motion {
        (
            Glyph {
                x: glyph_x,
                scale_x: 1.0,
                opacity: 1.0 - m,
            },
            targets.into_iter().map(|s| fade(s, m)).collect(),
        )
    } else {
        let mid = width / 2.0;
        let appear = (1.6 * m).min(1.0);
        (
            Glyph {
                x: glyph_x,
                scale_x: (1.0 - m).max(0.02),
                opacity: 1.0 - 0.9 * m,
            },
            targets
                .into_iter()
                .map(|s| split(s, input.style, mid, m, appear))
                .collect(),
        )
    };
    Frame {
        width,
        glyph,
        shapes,
        feature,
    }
}

/// Multiply the shape's alpha by `by`.
fn fade(mut shape: Shape, by: f32) -> Shape {
    match &mut shape {
        Shape::RoundedRect { alpha, .. }
        | Shape::Circle { alpha, .. }
        | Shape::Ring { alpha, .. }
        | Shape::Polygon { alpha, .. }
        | Shape::Wave { alpha, .. } => *alpha *= by,
    }
    shape
}

/// Move `fill`'s coordinates sideways by `dx`.
fn shift_fill(fill: &mut Fill, dx: f32) {
    match fill {
        Fill::Along { from, to } => {
            from.0 += dx;
            to.0 += dx;
        }
        Fill::CenterOut { center, .. } => center.0 += dx,
        Fill::Solid => {}
    }
}

/// Place one target shape for morph `m`: its center runs from `mid` to its
/// own, the pill and the waveform also grow out of `mid` in width, a bar
/// grows from its width up to its height, and all of them fade in.
fn split(shape: Shape, style: Style, mid: f32, m: f32, appear: f32) -> Shape {
    let mut shape = fade(shape, appear);
    let cx = {
        let b = shape.bounds();
        b.x + b.w / 2.0
    };
    let dx = (mid - cx) * (1.0 - m);
    match &mut shape {
        Shape::RoundedRect {
            rect, radius, fill, ..
        } => {
            let min_h = rect.w.min(rect.h);
            let h = min_h + (rect.h - min_h) * m;
            if style == Style::Pulse {
                let center = rect.x + rect.w / 2.0 + dx;
                rect.w *= m;
                rect.x = center - rect.w / 2.0;
            } else {
                rect.x += dx;
            }
            if style == Style::Equalizer {
                rect.y += rect.h - h;
            } else {
                rect.y += (rect.h - h) / 2.0;
            }
            rect.h = h;
            *radius = radius.min(rect.w / 2.0).min(h / 2.0);
            shift_fill(fill, dx);
        }
        Shape::Circle { center, fill, .. } | Shape::Ring { center, fill, .. } => {
            center.0 += dx;
            shift_fill(fill, dx);
        }
        Shape::Polygon { points, fill, .. } => {
            for p in points {
                p.0 += dx;
            }
            shift_fill(fill, dx);
        }
        Shape::Wave { line, fill, .. } => {
            for p in line {
                p.0 = mid + (p.0 - mid) * m;
            }
            shift_fill(fill, dx);
        }
    }
    shape
}

#[cfg(test)]
mod tests;
