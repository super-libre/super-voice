// SPDX-License-Identifier: GPL-3.0-only
//! The color pairs the menu bar item draws the two features in.
//!
//! Each feature gets a [`Gradient`], and the two gradients of a [`Palette`]
//! are designed as a family:
//!
//! - their hues are related, as similar hues make the most liked and most
//!   harmonious pairs (Schloss & Palmer 2011), while each feature keeps a hue
//!   family of its own;
//! - each runs from a deeper, cooler end to a lighter, warmer one (hue
//!   shifting), over a moderate lightness range (Ou & Luo 2006);
//! - no browns, olives or ochres, the least liked colors (Palmer & Schloss
//!   2010): on a light menu bar a yellow turns toward amber and orange instead
//!   of darkening into olive;
//! - every color clears WCAG's 3:1 non-text contrast against its menu bar.
//!
//! The pairs are designed in OKLCH for the dark menu bar, in
//! [`Palette::design`], the one place to tailor them. The light menu bar's
//! shades are derived from that design, and each gradient is spread over
//! [`STOPS`] colors in OKLCH, so its middle stays as vivid as its ends.
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::Feature;

/// How many colors a gradient holds. Between neighbors a drawing blends in
/// sRGB, so the stops sit close enough together that the blend can't gray out.
pub const STOPS: usize = 7;

/// A color in sRGB, each channel from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    /// An opaque color.
    #[must_use]
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    /// An opaque color from 8-bit channels.
    #[must_use]
    pub fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::rgb(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        )
    }
}

/// One feature's gradient: [`STOPS`] colors from its deep, cool end to its
/// light, warm one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    pub stops: [Rgba; STOPS],
}

impl Gradient {
    /// `color` all the way along.
    #[must_use]
    pub fn solid(color: Rgba) -> Self {
        Self {
            stops: [color; STOPS],
        }
    }
}

/// Where stop `i` of [`STOPS`] sits along a gradient, from 0 to 1.
#[must_use]
pub fn offset(i: usize) -> f32 {
    // reason: `i` is below STOPS, so it is exact in f32
    #[allow(clippy::cast_precision_loss)]
    let (i, last) = (i as f32, (STOPS - 1) as f32);
    i / last
}

/// A pair of gradients, one for each feature, the user picks from the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Palette {
    /// Built around the system's accent color, so it follows the theme. The
    /// menu offers it first, apart from the pairs with colors of their own.
    #[default]
    Accent,
    Sunset,
    Synthwave,
    Nebula,
    Aurora,
    Candy,
    Glacier,
    Rose,
    EmberAndAsh,
    CitrusAndSea,
    Harbor,
    FernAndPlum,
    Graphite,
}

/// The two looks the menu bar has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    /// The menu bar's background, in linear RGB: the samples `#ECECEC` for
    /// light and `#242424` for dark.
    fn background(self) -> [f64; 3] {
        let level = srgb_to_linear(match self {
            Self::Light => f64::from(0xec_u8) / 255.0,
            Self::Dark => f64::from(0x24_u8) / 255.0,
        });
        [level; 3]
    }
}

impl Palette {
    /// Every palette, in the order the menu offers them, which is their
    /// declaration order.
    #[must_use]
    pub fn all() -> [Palette; 13] {
        [
            Palette::Accent,
            Palette::Sunset,
            Palette::Synthwave,
            Palette::Nebula,
            Palette::Aurora,
            Palette::Candy,
            Palette::Glacier,
            Palette::Rose,
            Palette::EmberAndAsh,
            Palette::CitrusAndSea,
            Palette::Harbor,
            Palette::FernAndPlum,
            Palette::Graphite,
        ]
    }

    /// The pairs themselves, the one place to tailor them: speech to text's
    /// gradient, then text to speech's, as OKLCH (lightness, chroma, hue)
    /// ends on the dark menu bar, deep and cool end first. The light menu
    /// bar's shades are derived from these, unless a design gives its own.
    /// `None` for [`Self::Accent`], which is built from the accent.
    fn design(self) -> Option<Design> {
        let pair = |stt, tts| {
            Some(Design {
                stt,
                tts,
                light: [None, None],
            })
        };
        match self {
            // Coral into amber, against violet into pink.
            Palette::Sunset => pair(
                [lch(0.70, 0.19, 28.0), lch(0.86, 0.15, 72.0)],
                [lch(0.60, 0.21, 303.0), lch(0.74, 0.19, 352.0)],
            ),
            // Hot pink into orange, against purple into cyan.
            Palette::Synthwave => pair(
                [lch(0.66, 0.24, 355.0), lch(0.82, 0.16, 58.0)],
                [lch(0.56, 0.23, 296.0), lch(0.84, 0.13, 205.0)],
            ),
            // Magenta into rose, against indigo into cyan.
            Palette::Nebula => pair(
                [lch(0.62, 0.25, 330.0), lch(0.82, 0.12, 12.0)],
                [lch(0.52, 0.21, 280.0), lch(0.82, 0.12, 212.0)],
            ),
            // Teal into mint, against violet into sky.
            Palette::Aurora => pair(
                [lch(0.74, 0.14, 192.0), lch(0.89, 0.16, 152.0)],
                [lch(0.60, 0.19, 292.0), lch(0.78, 0.13, 236.0)],
            ),
            Palette::Accent => None,
            // Bubblegum into peach, against lilac into baby blue.
            Palette::Candy => pair(
                [lch(0.80, 0.13, 358.0), lch(0.90, 0.08, 60.0)],
                [lch(0.75, 0.12, 296.0), lch(0.86, 0.08, 232.0)],
            ),
            // Cyan into ice, against indigo into periwinkle.
            Palette::Glacier => pair(
                [lch(0.80, 0.12, 214.0), lch(0.95, 0.045, 198.0)],
                [lch(0.56, 0.18, 280.0), lch(0.80, 0.09, 266.0)],
            ),
            // Rose into champagne, against mauve into silver lilac.
            Palette::Rose => pair(
                [lch(0.74, 0.12, 14.0), lch(0.90, 0.06, 72.0)],
                [lch(0.62, 0.10, 322.0), lch(0.84, 0.045, 300.0)],
            ),
            // Glowing red into gold, against slate into ash.
            Palette::EmberAndAsh => pair(
                [lch(0.64, 0.21, 30.0), lch(0.88, 0.16, 82.0)],
                [lch(0.58, 0.05, 258.0), lch(0.80, 0.025, 240.0)],
            ),
            // Tangerine into lemon, against deep teal into aqua.
            Palette::CitrusAndSea => pair(
                [lch(0.78, 0.17, 58.0), lch(0.93, 0.16, 104.0)],
                [lch(0.60, 0.11, 205.0), lch(0.82, 0.13, 178.0)],
            ),
            // Orange into amber, against blue into sky: the clearest pair for
            // color-blind viewers.
            Palette::Harbor => pair(
                [lch(0.76, 0.17, 52.0), lch(0.88, 0.15, 80.0)],
                [lch(0.58, 0.17, 262.0), lch(0.77, 0.13, 238.0)],
            ),
            // Silver into white, against graphite into steel; on a light
            // menu bar, black into charcoal against slate.
            Palette::Graphite => Some(Design {
                stt: [lch(0.86, 0.0, 0.0), lch(0.99, 0.0, 0.0)],
                tts: [lch(0.56, 0.02, 262.0), lch(0.72, 0.015, 255.0)],
                light: [
                    Some([lch(0.20, 0.0, 0.0), lch(0.34, 0.0, 0.0)]),
                    Some([lch(0.46, 0.025, 262.0), lch(0.56, 0.02, 255.0)]),
                ],
            }),
            // Emerald into lime, against plum into orchid: the green the
            // others lack. On a light menu bar the lime would darken into olive,
            // so its speech to text runs deep emerald into a clean green
            // there.
            Palette::FernAndPlum => Some(Design {
                stt: [lch(0.68, 0.17, 150.0), lch(0.90, 0.17, 132.0)],
                tts: [lch(0.52, 0.18, 315.0), lch(0.74, 0.15, 330.0)],
                light: [Some([lch(0.40, 0.13, 158.0), lch(0.56, 0.16, 146.0)]), None],
            }),
        }
    }
}

/// `feature`'s gradient in `palette`, in the shades for a dark or a light menu
/// bar: what the bars draw in, and the menu's swatches show.
///
/// [`Palette::Accent`] is built on `accent`, the system's own accent color.
/// It keeps the accent as it is wherever it already clears [`MIN_CONTRAST`]
/// against the menu bar, and is deepened or lightened only as far as that
/// takes. The other palettes ignore `accent`.
#[must_use]
pub fn gradient(
    palette: Palette,
    feature: Feature,
    appearance: Appearance,
    accent: Rgba,
) -> Gradient {
    if palette.design().is_some() {
        return DESIGNED[palette as usize][feature as usize][appearance as usize];
    }
    build(&accent_ends(accent, feature), appearance)
}

/// The one-color look: black at 85% on a light menu bar, white on a dark one.
#[must_use]
pub fn monochrome(appearance: Appearance) -> Gradient {
    Gradient::solid(match appearance {
        Appearance::Light => Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.85,
        },
        Appearance::Dark => Rgba::rgb(1.0, 1.0, 1.0),
    })
}

/// A gradient's two ends, for the menu's swatch images.
#[must_use]
pub fn swatch(
    palette: Palette,
    feature: Feature,
    appearance: Appearance,
    accent: Rgba,
) -> [Rgba; 2] {
    let stops = gradient(palette, feature, appearance, accent).stops;
    [stops[0], stops[STOPS - 1]]
}

/// The least chroma the accent pair's other colors have, however pale the
/// accent: a typical system accent has about 0.10. The accent itself is never
/// changed.
const ACCENT_CHROMA: f64 = 0.10;

/// Below this chroma an accent is a gray, with no hue to build on.
const GRAY_CHROMA: f64 = 0.02;

/// How far round the hue circle text to speech's color sits from the accent,
/// at its light end and its deep one.
const COMPANION_TURN: (f64, f64) = (60.0, 95.0);

/// Hues where a companion would land in yellow-green and olive, the least
/// liked colors: a turn that lands here goes the other way instead.
const MURKY_HUES: std::ops::Range<f64> = 95.0..150.0;

/// How far round the hue circle text to speech's light and deep ends sit
/// from an accent of hue `h`: [`COMPANION_TURN`] one way, or the other way
/// where that would land in [`MURKY_HUES`].
fn companion_turns(h: f64) -> (f64, f64) {
    let (near, far) = COMPANION_TURN;
    if MURKY_HUES.contains(&(h + near).rem_euclid(360.0)) {
        (-near, -far)
    } else {
        (near, far)
    }
}

/// The contrast every color keeps with its menu bar: WCAG's for meaningful
/// graphics.
pub const MIN_CONTRAST: f64 = 3.0;

/// A color as OKLCH: lightness from 0 to 1, chroma, and hue in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Lch {
    l: f64,
    c: f64,
    h: f64,
}

const fn lch(l: f64, c: f64, h: f64) -> Lch {
    Lch { l, c, h }
}

/// A pair's two gradients, each as its two ends.
struct Design {
    stt: [Lch; 2],
    tts: [Lch; 2],
    /// A feature's own shades for a light menu bar, speech to text's then text
    /// to speech's, instead of the derived ones.
    light: [Option<[Lch; 2]>; 2],
}

/// Every designed palette's gradients, by palette, feature and appearance,
/// worked out once.
static DESIGNED: LazyLock<Vec<[[Gradient; 2]; 2]>> = LazyLock::new(|| {
    Palette::all()
        .iter()
        .map(|palette| {
            let Some(design) = palette.design() else {
                // Built from the accent when drawn; never read from here.
                return [[Gradient::solid(Rgba::rgb(0.0, 0.0, 0.0)); 2]; 2];
            };
            let light = [
                design.light[0].unwrap_or_else(|| for_light_panel(&design.stt)),
                design.light[1].unwrap_or_else(|| for_light_panel(&design.tts)),
            ];
            let both = |dark: &[Lch; 2], light: &[Lch; 2]| {
                let mut pair = [build(light, Appearance::Light); 2];
                pair[Appearance::Dark as usize] = build(dark, Appearance::Dark);
                pair
            };
            [both(&design.stt, &light[0]), both(&design.tts, &light[1])]
        })
        .collect()
});

/// The accent palette's two gradients: speech to text runs from a slightly
/// deeper shade of the accent up to the accent itself, and text to speech is
/// a neighboring hue at the accent's lightness, deepening a little. The pair
/// reads as the accent and its companion, not as colors drifted away from it.
/// [`fit`] deepens or lightens what the menu bar needs, as for every pair.
fn accent_design(accent: Rgba) -> [[Lch; 2]; 2] {
    let Lch { l, c, h } = linear_to_lch(rgba_to_linear(accent));
    // The other colors keep some chroma however pale the accent, unless it's
    // a gray, which has no hue to give them.
    let other = if c < GRAY_CHROMA {
        c
    } else {
        c.max(ACCENT_CHROMA)
    };
    let (near, far) = companion_turns(h);
    [
        [lch(l - 0.10, other * 1.1, h - 15.0), lch(l, c, h)],
        [
            lch(l - 0.12, other * 1.3, h + far),
            lch(l, other * 1.05, h + near),
        ],
    ]
}

/// A dark-menu-bar design, deepened for a light menu bar.
///
/// A light menu bar leaves lightness from about 0.25 to 0.58 for 3:1, so the
/// design's lightness maps into that band, keeping its spread. Yellows and
/// ambers compress toward orange rather than darkening into olive, keeping
/// their order, so a gradient through them still moves.
fn for_light_panel(ends: &[Lch; 2]) -> [Lch; 2] {
    let top = ends[0].l.max(ends[1].l);
    ends.map(|Lch { l, c, h }| {
        let h = if (40.0..125.0).contains(&h) && c > 0.03 {
            35.0 + (h - 40.0) * (35.0 / 85.0)
        } else {
            h
        };
        lch(0.56 - (top - l) * 0.8, c * 1.05, h)
    })
}

/// `feature`'s ends in the accent pair built on `accent`.
fn accent_ends(accent: Rgba, feature: Feature) -> [Lch; 2] {
    let [stt, tts] = accent_design(accent);
    match feature {
        Feature::Stt => stt,
        Feature::Tts => tts,
    }
}

/// [`STOPS`] colors from one end to the other, evenly in OKLCH, the shorter
/// way round the hue circle.
fn spread(ends: &[Lch; 2]) -> [Lch; STOPS] {
    let [from, to] = *ends;
    let turn = (to.h - from.h + 180.0).rem_euclid(360.0) - 180.0;
    std::array::from_fn(|i| {
        let t = f64::from(offset(i));
        lch(
            from.l + (to.l - from.l) * t,
            from.c + (to.c - from.c) * t,
            from.h + turn * t,
        )
    })
}

/// The gradient between `ends`, spread over [`STOPS`], each stop fitted into
/// sRGB and to `appearance`.
fn build(ends: &[Lch; 2], appearance: Appearance) -> Gradient {
    Gradient {
        stops: spread(ends).map(|point| linear_to_rgba(fit(point, appearance))),
    }
}

/// `color` in linear RGB, darkened on a light menu bar or lightened on a dark
/// one until it clears [`MIN_CONTRAST`].
fn fit(color: Lch, appearance: Appearance) -> [f64; 3] {
    let background = appearance.background();
    let step = match appearance {
        Appearance::Dark => 0.005,
        Appearance::Light => -0.005,
    };
    let mut l = color.l;
    let mut rgb = in_gamut(lch(l, color.c, color.h));
    while contrast(rgb, background) < MIN_CONTRAST && l > 0.05 && l < 0.98 {
        l += step;
        rgb = in_gamut(lch(l, color.c, color.h));
    }
    rgb
}

/// `color` in linear RGB, its chroma lowered until it fits in sRGB.
fn in_gamut(color: Lch) -> [f64; 3] {
    let at = |c: f64| {
        let (sin, cos) = color.h.to_radians().sin_cos();
        oklab_to_linear([color.l, c * cos, c * sin])
    };
    let fits = |rgb: &[f64; 3]| rgb.iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v));
    let (mut low, mut high) = (0.0, color.c);
    let mut rgb = at(0.0);
    for _ in 0..24 {
        let mid = f64::midpoint(low, high);
        let candidate = at(mid);
        if fits(&candidate) {
            low = mid;
            rgb = candidate;
        } else {
            high = mid;
        }
    }
    if fits(&at(color.c)) {
        rgb = at(color.c);
    }
    rgb.map(|v| v.clamp(0.0, 1.0))
}

/// WCAG's contrast ratio between two linear RGB colors.
pub(crate) fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let luminance = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

pub(crate) fn rgba_to_linear(color: Rgba) -> [f64; 3] {
    [color.r, color.g, color.b].map(|v| srgb_to_linear(f64::from(v)))
}

fn linear_to_rgba(rgb: [f64; 3]) -> Rgba {
    // reason: sRGB values are in 0..=1, so narrowing loses nothing visible
    #[allow(clippy::cast_possible_truncation)]
    let [r, g, b] = rgb.map(|v| linear_to_srgb(v) as f32);
    Rgba::rgb(r, g, b)
}

/// Linear sRGB to Oklab, with Ottosson's published matrices.
// reason: the published constants, kept as written so they can be checked
// against the source, and the color channels' standard one-letter names
#[allow(clippy::unreadable_literal, clippy::many_single_char_names)]
pub(crate) fn linear_to_oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// Oklab to linear sRGB, with Ottosson's published matrices.
// reason: the published constants, kept as written so they can be checked
// against the source, and the color channels' standard one-letter names
#[allow(clippy::unreadable_literal, clippy::many_single_char_names)]
fn oklab_to_linear([l, a, b]: [f64; 3]) -> [f64; 3] {
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    ]
}

fn linear_to_lch(rgb: [f64; 3]) -> Lch {
    let [l, a, b] = linear_to_oklab(rgb);
    lch(l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

#[cfg(test)]
mod tests;
