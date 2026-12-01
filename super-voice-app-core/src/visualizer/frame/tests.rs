// SPDX-License-Identifier: GPL-3.0-only
use super::*;

const STYLES: [Style; 4] = [
    Style::CenteredBars,
    Style::Equalizer,
    Style::Pulse,
    Style::Waveform,
];
const SIZES: [Size; 3] = [Size::Small, Size::Medium, Size::Large];

fn bands() -> Vec<f32> {
    (0..32_u8).map(|i| 0.2 + 0.02 * f32::from(i)).collect()
}

fn input(bands: &[f32], showing: Showing, morph: f32) -> FrameInput<'_> {
    FrameInput {
        showing,
        morph,
        bands,
        total_energy: 0.6,
        style: Style::CenteredBars,
        animation: Animation::default(),
        size: Size::Medium,
        reduce_motion: false,
    }
}

fn alpha(shape: &Shape) -> f32 {
    match shape {
        Shape::RoundedRect { alpha, .. }
        | Shape::Circle { alpha, .. }
        | Shape::Ring { alpha, .. }
        | Shape::Polygon { alpha, .. }
        | Shape::Wave { alpha, .. } => *alpha,
    }
}

#[test]
fn rest_is_the_glyph() {
    let b = bands();
    let f = frame(&input(&b, Showing::Rest, 0.0));
    assert_eq!(f.width, 24.0);
    assert_eq!(f.glyph.opacity, 1.0);
    assert!(f.shapes.is_empty());
    assert_eq!(f.feature, None);
}

#[test]
fn full_morph_is_the_style() {
    let b = bands();
    for style in STYLES {
        let mut i = input(&b, Showing::Live(Feature::Stt), 1.0);
        i.style = style;
        let f = frame(&i);
        let bounds = Rect {
            x: 4.0,
            y: 4.0,
            w: 32.0,
            h: 16.0,
        };
        let want = styles::draw(style, bounds, &b, 0.6);
        assert_eq!(f.shapes.len(), want.len());
        for (got, want) in f.shapes.iter().zip(&want) {
            let (g, w) = (got.bounds(), want.bounds());
            for (a, b) in [(g.x, w.x), (g.y, w.y), (g.w, w.w), (g.h, w.h)] {
                assert!((a - b).abs() < 1e-4, "{style:?}: {g:?} vs {w:?}");
            }
            assert!((alpha(got) - alpha(want)).abs() < 1e-6);
        }
        assert!((f.glyph.opacity - 0.1).abs() < 1e-6);
        assert!((f.glyph.scale_x - 0.02).abs() < 1e-6);
    }
}

#[test]
fn half_morph_stays_inside() {
    let b = bands();
    for style in STYLES {
        for size in SIZES {
            for showing in [
                Showing::Live(Feature::Tts),
                Showing::Working {
                    feature: Feature::Stt,
                    elapsed_ms: 700.0,
                },
            ] {
                for m in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let mut i = input(&b, showing, m);
                    i.style = style;
                    i.size = size;
                    let f = frame(&i);
                    let item = Rect {
                        x: 0.0,
                        y: 0.0,
                        w: f.width,
                        h: 24.0,
                    };
                    for s in &f.shapes {
                        assert!(item.contains(&s.bounds(), 1e-3), "{style:?} {size:?} {m}");
                    }
                }
            }
        }
    }
}

#[test]
fn morph_reverses_smoothly() {
    let t0 = Instant::now();
    let mut morph = Morph::rest();
    morph.toward(1.0, t0);
    let t1 = t0 + Duration::from_millis(150);
    let before = morph.value(t1);
    assert!(before > 0.0 && before < 1.0);
    morph.toward(0.0, t1);
    assert!((morph.value(t1) - before).abs() < 1e-6);
    assert!(morph.value(t0 + Duration::from_millis(450)).abs() < 1e-6);
    assert!(morph.settled(t0 + Duration::from_millis(450)));
    assert!(!morph.settled(t1));
}

#[test]
fn reduce_motion_fades() {
    let b = bands();
    let full = frame(&input(&b, Showing::Live(Feature::Stt), 1.0));
    let mut i = input(&b, Showing::Live(Feature::Stt), 0.5);
    i.reduce_motion = true;
    let half = frame(&i);
    for (h, f) in half.shapes.iter().zip(&full.shapes) {
        assert_eq!(h.bounds(), f.bounds());
        assert!((alpha(h) - alpha(f) * 0.5).abs() < 1e-6);
    }
    assert_eq!(half.glyph.scale_x, 1.0);
    assert!((half.glyph.opacity - 0.5).abs() < 1e-6);

    let working = Showing::Working {
        feature: Feature::Tts,
        elapsed_ms: 400.0,
    };
    let mut i = input(&b, working, 1.0);
    i.reduce_motion = true;
    let bounds = Rect {
        x: 4.0,
        y: 4.0,
        w: 32.0,
        h: 16.0,
    };
    assert_eq!(frame(&i).shapes, working::still(bounds));
}

#[test]
fn a_bad_morph_is_clamped() {
    let b = bands();
    let nan = frame(&input(&b, Showing::Live(Feature::Stt), f32::NAN));
    let zero = frame(&input(&b, Showing::Live(Feature::Stt), 0.0));
    assert_eq!(nan, zero);
    let big = frame(&input(&b, Showing::Live(Feature::Stt), 7.0));
    let one = frame(&input(&b, Showing::Live(Feature::Stt), 1.0));
    assert_eq!(big, one);
}

#[test]
fn nothing_shows_at_zero() {
    let b = bands();
    for style in STYLES {
        for showing in [
            Showing::Live(Feature::Stt),
            Showing::Working {
                feature: Feature::Tts,
                elapsed_ms: 500.0,
            },
        ] {
            for reduce_motion in [false, true] {
                let mut i = input(&b, showing, 0.0);
                i.style = style;
                i.reduce_motion = reduce_motion;
                let f = frame(&i);
                assert!(!f.shapes.is_empty());
                for s in &f.shapes {
                    assert!(
                        alpha(s).abs() < 1e-6,
                        "{style:?} {showing:?} {reduce_motion}"
                    );
                }
            }
        }
    }
}
