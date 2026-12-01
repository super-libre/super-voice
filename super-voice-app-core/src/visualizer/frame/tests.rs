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

/// Every dictation starts before its first bands arrive: the bars are there
/// at their minimum from the first frame, so the glyph has bars to split into.
#[test]
fn a_take_starts_with_flat_bars() {
    for style in STYLES {
        let mut i = input(&[], Showing::Live(Feature::Stt), 1.0);
        i.style = style;
        assert!(!frame(&i).shapes.is_empty(), "{style:?}");
    }
}

#[test]
fn the_width_is_the_size_while_active() {
    assert_eq!(width(Showing::Rest, Size::Large), REST_WIDTH);
    for size in SIZES {
        assert_eq!(width(Showing::Live(Feature::Tts), size), size.points());
        let working = Showing::Working {
            feature: Feature::Stt,
            elapsed_ms: 10.0,
        };
        assert_eq!(width(working, size), size.points());
        assert_eq!(
            frame(&input(&[], working, 0.5)).width,
            width(working, Size::Medium)
        );
    }
}

/// The vertical axis a fill lays the gradient along: its kind, and the y of
/// its two ends. `None` when it isn't vertical.
fn vertical_axis(fill: Fill) -> Option<(u8, f32, f32)> {
    match fill {
        Fill::Along { from, to } => ((from.0 - to.0).abs() < 1e-3).then_some((0, from.1, to.1)),
        Fill::CenterOut { center, radius } => Some((1, center.1 - radius, center.1 + radius)),
        Fill::Solid => Some((2, 0.0, 0.0)),
    }
}

fn fill(shape: &Shape) -> Fill {
    match shape {
        Shape::RoundedRect { fill, .. }
        | Shape::Circle { fill, .. }
        | Shape::Ring { fill, .. }
        | Shape::Wave { fill, .. }
        | Shape::Polygon { fill, .. } => *fill,
    }
}

/// The front end paints every shape of a frame through one gradient layer,
/// so their fills share one vertical axis, whatever is drawn and however far
/// the glyph has split. The macOS view asserts it in debug builds.
#[test]
fn every_frame_shares_one_vertical_fill() {
    let b = bands();
    let working = Showing::Working {
        feature: Feature::Tts,
        elapsed_ms: 900.0,
    };
    for reduce_motion in [false, true] {
        for morph in [0.1, 0.5, 0.9, 1.0] {
            let mut inputs = Vec::new();
            for style in Style::all() {
                let mut i = input(&b, Showing::Live(Feature::Stt), morph);
                i.style = style;
                inputs.push(i);
            }
            for animation in Animation::all() {
                let mut i = input(&b, working, morph);
                i.animation = animation;
                inputs.push(i);
            }
            for mut i in inputs {
                i.reduce_motion = reduce_motion;
                let shapes = frame(&i).shapes;
                let axes: Vec<_> = shapes.iter().map(|s| vertical_axis(fill(s))).collect();
                assert!(
                    axes.iter().all(|a| a.is_some() && *a == axes[0]),
                    "{:?} {:?} at {morph}: {axes:?}",
                    i.style,
                    i.animation,
                );
            }
        }
    }
}

mod scene_tests {
    use super::*;

    const WORKING: Showing = Showing::Working {
        feature: Feature::Tts,
        elapsed_ms: 700.0,
    };

    /// The frame `scene` draws at `now`.
    fn drawn(scene: &Scene, bands: &[f32], style: Style, now: Instant) -> Frame {
        let mut i = input(bands, scene.showing(now), scene.morph(now));
        i.style = style;
        frame(&i)
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn it_says_when_it_turns() {
        let t = Instant::now();
        let mut scene = Scene::rest();
        assert!(!scene.follow(Showing::Rest, t));
        assert!(scene.follow(Showing::Live(Feature::Stt), t));
        assert!(!scene.follow(WORKING, t + ms(50)));
        assert!(scene.is_active());
        assert!(scene.follow(Showing::Rest, t + ms(100)));
        assert!(!scene.follow(Showing::Rest, t + ms(150)));
        assert!(!scene.is_active());
    }

    /// The feature stops mid-split: the drawing turns back from where it
    /// is, with nothing jumping, rather than vanishing.
    #[test]
    fn stopping_mid_morph_reverses_with_no_jump() {
        let b = bands();
        for showing in [Showing::Live(Feature::Stt), WORKING] {
            for style in STYLES {
                let t0 = Instant::now();
                let mut scene = Scene::rest();
                scene.follow(showing, t0);
                let t1 = t0 + ms(150);
                let before = drawn(&scene, &b, style, t1);
                assert!(scene.follow(Showing::Rest, t1));
                let after = drawn(&scene, &b, style, t1);
                assert_eq!(before, after, "{showing:?} {style:?}");
                assert!(!after.shapes.is_empty(), "{showing:?} {style:?}");

                // A frame later it has moved a little, not leapt.
                let next = drawn(&scene, &b, style, t1 + ms(33));
                assert_eq!(next.shapes.len(), after.shapes.len());
                for (n, a) in next.shapes.iter().zip(&after.shapes) {
                    let (nb, ab) = (n.bounds(), a.bounds());
                    for (x, y) in [(nb.x, ab.x), (nb.y, ab.y), (nb.w, ab.w), (nb.h, ab.h)] {
                        assert!(
                            (x - y).abs() < 4.0,
                            "{showing:?} {style:?}: {nb:?} vs {ab:?}"
                        );
                    }
                    assert!((alpha(n) - alpha(a)).abs() < 0.3, "{showing:?} {style:?}");
                }
                assert!((next.glyph.opacity - after.glyph.opacity).abs() < 0.3);
            }
        }
    }

    /// Joining again, the item keeps its active width, and the last
    /// activity's shapes, until the glyph is whole. Only then is it at rest.
    #[test]
    fn the_width_stays_active_until_the_morph_settles() {
        let b = bands();
        let t0 = Instant::now();
        let mut scene = Scene::rest();
        scene.follow(Showing::Live(Feature::Stt), t0);
        let t1 = t0 + ms(400);
        assert!((scene.morph(t1) - 1.0).abs() < 1e-6);
        scene.follow(Showing::Rest, t1);
        for later in [0, 100, 200, 299] {
            let now = t1 + ms(later);
            let f = drawn(&scene, &b, Style::CenteredBars, now);
            assert_eq!(f.width, 40.0, "{later} ms");
            assert_eq!(scene.width(now, Size::Medium), 40.0, "{later} ms");
            assert_eq!(f.feature, Some(Feature::Stt), "{later} ms");
            assert!(!f.shapes.is_empty(), "{later} ms");
            assert!(!scene.at_rest(now), "{later} ms");
        }
        let end = t1 + ms(300);
        assert!(scene.at_rest(end));
        assert_eq!(scene.showing(end), Showing::Rest);
        assert_eq!(scene.width(end, Size::Medium), REST_WIDTH);
        let f = drawn(&scene, &b, Style::CenteredBars, end);
        assert_eq!(f.width, REST_WIDTH);
        assert!(f.shapes.is_empty());
        assert_eq!(f.glyph.opacity, 1.0);
    }

    /// While active the scene draws what is shown now; once it leaves, the
    /// last thing shown, held still.
    #[test]
    fn it_leaves_with_the_last_activity() {
        let t0 = Instant::now();
        let mut scene = Scene::rest();
        scene.follow(WORKING, t0);
        let later = Showing::Working {
            feature: Feature::Tts,
            elapsed_ms: 900.0,
        };
        scene.follow(later, t0 + ms(200));
        assert_eq!(scene.showing(t0 + ms(200)), later);
        scene.follow(Showing::Rest, t0 + ms(400));
        assert_eq!(scene.showing(t0 + ms(500)), later);
    }

    /// Activity coming back mid-join splits the glyph again from where it is.
    #[test]
    fn coming_back_mid_reverse_turns_again() {
        let t0 = Instant::now();
        let mut scene = Scene::rest();
        scene.follow(Showing::Live(Feature::Stt), t0);
        scene.follow(Showing::Rest, t0 + ms(400));
        let t2 = t0 + ms(550);
        let m = scene.morph(t2);
        assert!(m > 0.0 && m < 1.0);
        assert!(scene.follow(Showing::Live(Feature::Tts), t2));
        assert!((scene.morph(t2) - m).abs() < 1e-6);
        assert_eq!(scene.showing(t2), Showing::Live(Feature::Tts));
        assert!((scene.morph(t2 + ms(300)) - 1.0).abs() < 1e-6);
        assert!(!scene.at_rest(t2 + ms(1000)));
    }

    #[test]
    fn a_new_scene_is_at_rest() {
        let scene = Scene::rest();
        let now = Instant::now();
        assert_eq!(scene.showing(now), Showing::Rest);
        assert_eq!(scene.width(now, Size::Large), REST_WIDTH);
        assert!(!scene.is_active());
    }
}

mod waits_for_bands_tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A scene that split into `showing` at `t0` and has settled by `t0 + 300 ms`.
    fn settled(showing: Showing, t0: Instant) -> Scene {
        let mut scene = Scene::rest();
        scene.follow(showing, t0);
        scene
    }

    #[test]
    fn live_audio_waits_once_the_bands_stop() {
        let t0 = Instant::now();
        let scene = settled(Showing::Live(Feature::Stt), t0);
        let now = t0 + ms(1000);
        assert!(scene.waits_for_bands(false, Some(now - BANDS_TIMEOUT), now));
        assert!(scene.waits_for_bands(false, None, now), "none yet");
        assert!(!scene.waits_for_bands(false, Some(now - ms(100)), now));
    }

    #[test]
    fn the_morph_keeps_the_clock() {
        let t0 = Instant::now();
        let scene = settled(Showing::Live(Feature::Stt), t0);
        assert!(!scene.waits_for_bands(false, None, t0 + ms(150)));
    }

    #[test]
    fn a_working_animation_keeps_the_clock() {
        let t0 = Instant::now();
        let scene = settled(
            Showing::Working {
                feature: Feature::Stt,
                elapsed_ms: 0.0,
            },
            t0,
        );
        assert!(!scene.waits_for_bands(false, None, t0 + ms(1000)));
    }

    #[test]
    fn the_alternation_keeps_the_clock() {
        let t0 = Instant::now();
        let scene = settled(Showing::Live(Feature::Tts), t0);
        assert!(!scene.waits_for_bands(true, None, t0 + ms(1000)));
    }

    #[test]
    fn joining_again_keeps_the_clock_and_rest_needs_none() {
        let t0 = Instant::now();
        let mut scene = settled(Showing::Live(Feature::Stt), t0);
        let t1 = t0 + ms(1000);
        scene.follow(Showing::Rest, t1);
        assert!(!scene.waits_for_bands(false, None, t1 + ms(100)));
        assert!(!scene.waits_for_bands(false, None, t1 + ms(1000)));
        assert!(!Scene::rest().waits_for_bands(false, None, t1));
    }
}

mod rests_in_tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn an_active_scene_does_not_rest() {
        let t0 = Instant::now();
        let mut scene = Scene::rest();
        scene.follow(Showing::Live(Feature::Tts), t0);
        assert_eq!(scene.rests_in(t0 + ms(1000)), None);
    }

    #[test]
    fn leaving_rests_once_the_glyph_is_whole() {
        let t0 = Instant::now();
        let mut scene = Scene::rest();
        scene.follow(Showing::Live(Feature::Tts), t0);
        let t1 = t0 + ms(1000);
        scene.follow(Showing::Rest, t1);
        assert_eq!(scene.rests_in(t1), Some(ms(300)));
        assert_eq!(scene.rests_in(t1 + ms(100)), Some(ms(200)));
        assert_eq!(scene.rests_in(t1 + ms(300)), Some(Duration::ZERO));
        assert!(scene.at_rest(t1 + ms(300)));
    }

    #[test]
    fn a_scene_at_rest_rests_now() {
        assert_eq!(Scene::rest().rests_in(Instant::now()), Some(Duration::ZERO));
    }
}
