// SPDX-License-Identifier: GPL-3.0-only
use super::{
    Appearance, Gradient, MIN_CONTRAST, MURKY_HUES, Palette, Rgba, STOPS, contrast, gradient,
    linear_to_oklab, monochrome, rgba_to_linear, swatch,
};
use crate::visualizer::Feature::{self, Stt, Tts};

const APPEARANCES: [Appearance; 2] = [Appearance::Light, Appearance::Dark];

/// macOS blue, the system's default accent.
fn blue() -> Rgba {
    Rgba::rgb8(0x00, 0x7a, 0xff)
}

/// macOS graphite, the grey accent.
fn grey() -> Rgba {
    Rgba::rgb8(0x8e, 0x8e, 0x93)
}

fn name(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    }
}

fn every_gradient() -> Vec<(Palette, Feature, Appearance, Gradient)> {
    let mut all = Vec::new();
    for palette in Palette::all() {
        for feature in [Stt, Tts] {
            for appearance in APPEARANCES {
                all.push((
                    palette,
                    feature,
                    appearance,
                    gradient(palette, feature, appearance, blue()),
                ));
            }
        }
    }
    all
}

/// The distance between two colors in Oklab: about 0.02 is the least anyone
/// notices.
fn distance(a: Rgba, b: Rgba) -> f64 {
    let (a, b) = (
        linear_to_oklab(rgba_to_linear(a)),
        linear_to_oklab(rgba_to_linear(b)),
    );
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// A gradient's average color, in Oklab.
fn mean(gradient: &Gradient) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for stop in gradient.stops {
        let lab = linear_to_oklab(rgba_to_linear(stop));
        for (s, v) in sum.iter_mut().zip(lab) {
            *s += v;
        }
    }
    sum.map(|s| s / f64::from(u8::try_from(STOPS).unwrap()))
}

fn hue_and_chroma(color: Rgba) -> (f64, f64) {
    let [_, a, b] = linear_to_oklab(rgba_to_linear(color));
    (b.atan2(a).to_degrees().rem_euclid(360.0), a.hypot(b))
}

#[test]
fn the_menu_offers_every_palette_in_declaration_order() {
    assert_eq!(Palette::all()[0], Palette::Accent, "the accent leads");
    for (i, palette) in Palette::all().iter().enumerate() {
        assert_eq!(*palette as usize, i, "{palette:?}");
    }
}

#[test]
fn the_menu_bar_samples_are_the_measured_ones() {
    // Linear values of #ECECEC and #242424, to f32 precision.
    for (appearance, expected) in [
        (Appearance::Light, 0.838_799),
        (Appearance::Dark, 0.017_642),
    ] {
        for v in appearance.background() {
            assert!((v - expected).abs() < 1e-5, "{appearance:?}: {v}");
        }
    }
}

#[test]
fn every_color_keeps_3_to_1() {
    for accent in [blue(), grey()] {
        for palette in Palette::all() {
            for feature in [Stt, Tts] {
                for appearance in APPEARANCES {
                    let background = appearance.background();
                    for stop in gradient(palette, feature, appearance, accent).stops {
                        let ratio = contrast(rgba_to_linear(stop), background);
                        assert!(
                            ratio >= MIN_CONTRAST - 0.01,
                            "{palette:?} {feature:?} on a {} bar, accent {accent:?}: {stop:?} at {ratio:.2}:1",
                            name(appearance)
                        );
                    }
                }
            }
        }
    }
}

/// The point of a gradient: it moves, and it doesn't jump.
#[test]
fn every_gradient_moves_smoothly() {
    for (palette, feature, appearance, gradient) in every_gradient() {
        let ends = distance(gradient.stops[0], gradient.stops[STOPS - 1]);
        assert!(
            ends > 0.04,
            "{palette:?} {feature:?} {appearance:?}: flat ({ends:.3})"
        );
        for pair in gradient.stops.windows(2) {
            let step = distance(pair[0], pair[1]);
            assert!(
                step < 0.12,
                "{palette:?} {feature:?} {appearance:?}: jumps {step:.3}"
            );
        }
    }
}

/// No color sinks into olive or a dark yellow-green, the least liked colors:
/// a deep shade of a yellow-green hue is what makes one. (The accent's
/// companion keeps a wider berth, [`MURKY_HUES`], to land clearly away from
/// them; a deep emerald past it is a clean green.)
#[test]
fn no_color_turns_olive() {
    const OLIVE: std::ops::Range<f64> = 95.0..135.0;
    for (palette, feature, appearance, gradient) in every_gradient() {
        for stop in gradient.stops {
            let l = linear_to_oklab(rgba_to_linear(stop))[0];
            let (hue, chroma) = hue_and_chroma(stop);
            assert!(
                !(l < 0.7 && chroma > 0.05 && OLIVE.contains(&hue)),
                "{palette:?} {feature:?} {appearance:?}: {stop:?} at {hue:.0} degrees, lightness {l:.2}"
            );
        }
    }
}

/// The features stay apart on either menu bar, enough to tell which is in
/// front from its color alone.
#[test]
fn the_two_features_are_told_apart() {
    for palette in Palette::all() {
        for appearance in APPEARANCES {
            let [stt, tts] = [Stt, Tts].map(|f| mean(&gradient(palette, f, appearance, blue())));
            let apart = stt
                .iter()
                .zip(tts)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                .sqrt();
            assert!(
                apart > 0.10,
                "{palette:?} on a {} bar: {apart:.3}",
                name(appearance)
            );
        }
    }
}

/// Each gradient runs from its deep end to its light one, which the bars draw
/// from the bottom up.
#[test]
fn every_gradient_starts_deep() {
    for (palette, feature, appearance, gradient) in every_gradient() {
        let [first, last] = [gradient.stops[0], gradient.stops[STOPS - 1]]
            .map(|c| linear_to_oklab(rgba_to_linear(c))[0]);
        let ok = match appearance {
            Appearance::Dark => first < last,
            Appearance::Light => first <= last + 0.02,
        };
        assert!(
            ok,
            "{palette:?} {feature:?} {appearance:?}: {first:.2} to {last:.2}"
        );
    }
}

#[test]
fn the_accent_palette_follows_the_accent() {
    for accent in [Rgba::rgb(0.9, 0.2, 0.2), Rgba::rgb(0.2, 0.4, 0.9), blue()] {
        // Speech to text's bars reach the accent at their tips, wherever the
        // accent already clears 3:1 against the bar.
        let g = gradient(Palette::Accent, Stt, Appearance::Dark, accent);
        let tips = g.stops[STOPS - 1];
        assert!(distance(tips, accent) < 0.005, "{accent:?}: {tips:?}");
    }
    // Every other palette ignores it.
    let white = Rgba::rgb(1.0, 1.0, 1.0);
    let black = Rgba::rgb(0.0, 0.0, 0.0);
    assert_eq!(
        gradient(Palette::Sunset, Stt, Appearance::Dark, white),
        gradient(Palette::Sunset, Stt, Appearance::Dark, black)
    );
}

/// The menu shows a pair in its own colors on either menu bar: the dark
/// one's, which the light one's only deepen.
#[test]
fn the_designed_pairs_have_their_own_light_menu_bar_shades() {
    for palette in Palette::all() {
        if palette == Palette::Accent {
            continue;
        }
        for feature in [Stt, Tts] {
            assert_ne!(
                gradient(palette, feature, Appearance::Dark, blue()),
                gradient(palette, feature, Appearance::Light, blue()),
                "{palette:?} {feature:?} looks the same on either menu bar"
            );
        }
    }
}

/// Whatever the accent, pale like a sand, deep, or one of the system's own,
/// the pair shows it as the system has it wherever it already clears 3:1,
/// and its companion has a color of its own, never a murky yellow-green.
#[test]
fn the_accent_pair_shows_the_accent_as_it_is() {
    let accents = [
        ("orange", Rgba::rgb8(0xe0, 0x8a, 0x20)),
        ("purple", Rgba::rgb8(0xa2, 0x8a, 0xff)),
        ("blue", blue()),
        ("sand", Rgba::rgb8(0xee, 0xd4, 0x9f)),
    ];
    for ((name_, accent), appearance) in accents
        .into_iter()
        .flat_map(|a| APPEARANCES.map(|p| (a, p)))
    {
        let clears = contrast(rgba_to_linear(accent), appearance.background()) >= MIN_CONTRAST;
        let stt = gradient(Palette::Accent, Stt, appearance, accent);
        let shown = stt.stops[STOPS - 1];
        if clears {
            assert!(distance(shown, accent) < 0.005, "{name_}: shows {shown:?}");
        }

        let tts = gradient(Palette::Accent, Tts, appearance, accent);
        for stop in tts.stops {
            let (hue, chroma) = hue_and_chroma(stop);
            assert!(chroma > 0.05, "{name_}: a gray companion, {chroma:.3}");
            assert!(
                !MURKY_HUES.contains(&hue),
                "{name_}: a murky companion at {hue:.0} degrees"
            );
        }
    }
}

#[test]
fn a_grey_accent_is_deepened_only_as_far_as_the_light_bar_needs() {
    let light = gradient(Palette::Accent, Stt, Appearance::Light, grey());
    let tips = light.stops[STOPS - 1];
    assert!(distance(tips, grey()) > 0.005, "grey is under 3:1 on light");
    let dark = gradient(Palette::Accent, Stt, Appearance::Dark, grey());
    assert!(distance(dark.stops[STOPS - 1], grey()) < 0.005);
}

#[test]
fn settings_files_name_a_palette_by_its_variant() {
    assert_eq!(
        serde_json::to_string(&Palette::EmberAndAsh).unwrap(),
        "\"EmberAndAsh\""
    );
    assert_eq!(
        serde_json::from_str::<Palette>("\"Rose\"").unwrap(),
        Palette::Rose
    );
}

#[test]
fn accent_is_the_default() {
    assert_eq!(Palette::default(), Palette::Accent);
}

#[test]
fn monochrome_is_black_on_light_and_white_on_dark() {
    let light = monochrome(Appearance::Light);
    assert!(light.stops.iter().all(|c| *c
        == Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.85
        }));
    let dark = monochrome(Appearance::Dark);
    assert!(dark.stops.iter().all(|c| *c == Rgba::rgb(1.0, 1.0, 1.0)));
}

#[test]
fn a_swatch_is_the_two_ends() {
    let g = gradient(Palette::Aurora, Tts, Appearance::Dark, blue());
    assert_eq!(
        swatch(Palette::Aurora, Tts, Appearance::Dark, blue()),
        [g.stops[0], g.stops[STOPS - 1]]
    );
}
