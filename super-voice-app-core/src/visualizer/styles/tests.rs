// SPDX-License-Identifier: GPL-3.0-only
//! The styles, ported from the applet's tests, with pixel asserts turned into
//! shape asserts: where paint landed is a shape's bounds, how much is the
//! total height. The band is 32 × 16 pt, a 40 pt item less 4 pt each side.
use super::*;
use crate::visualizer::shapes::Shape;

const STYLES: [Style; 4] = [
    Style::CenteredBars,
    Style::Equalizer,
    Style::Pulse,
    Style::Waveform,
];

const BAND: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 32.0,
    h: 16.0,
};

/// A wider strip, for the tests that want many bars.
const STRIP: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 160.0,
    h: 40.0,
};

fn flat(count: usize, level: f32) -> Vec<f32> {
    vec![level; count]
}

fn union(shapes: &[Shape]) -> Rect {
    let boxes: Vec<Rect> = shapes.iter().map(Shape::bounds).collect();
    let left = boxes.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
    let top = boxes.iter().map(|b| b.y).fold(f32::INFINITY, f32::min);
    let right = boxes.iter().map(|b| b.x + b.w).fold(f32::MIN, f32::max);
    let bottom = boxes.iter().map(|b| b.y + b.h).fold(f32::MIN, f32::max);
    Rect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    }
}

fn rects(shapes: &[Shape]) -> Vec<Rect> {
    shapes
        .iter()
        .map(|s| match s {
            Shape::RoundedRect { rect, .. } => *rect,
            other => panic!("not a rounded rect: {other:?}"),
        })
        .collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

/// How much a style paints: the shapes' total height.
fn total_height(style: Style, bands: &[f32]) -> f32 {
    draw(style, STRIP, bands, 0.0)
        .iter()
        .map(|s| s.bounds().h)
        .sum()
}

mod bar_tests {
    use super::*;

    #[test]
    fn a_wider_item_draws_more_bars() {
        assert_eq!(bar_count(32.0), 8);
        assert_eq!(bar_count(56.0), 14);
        assert_eq!(bar_count(160.0), 40);
        assert_eq!(bar_count(0.0), 1, "always at least one");
    }

    #[test]
    fn as_many_bars_as_bands_read_each_band() {
        let bands = [0.0, 1.0, 2.0, 3.0];
        for (i, band) in bands.iter().enumerate() {
            assert!((bar_level(&bands, i, bands.len()) - band).abs() < 1e-6);
        }
    }

    #[test]
    fn more_bars_than_bands_step_smoothly_between_them() {
        let bands = [0.0, 2.0];
        let levels: Vec<f32> = (0..4).map(|i| bar_level(&bands, i, 4)).collect();
        assert_eq!(levels.first(), Some(&0.0));
        assert_eq!(levels.last(), Some(&2.0));
        assert!(levels.windows(2).all(|w| w[0] <= w[1]), "{levels:?}");
        assert!(levels[1] > 0.0 && levels[2] < 2.0, "{levels:?}");
    }

    #[test]
    fn no_bands_read_as_silence() {
        assert_eq!(bar_level(&[], 0, 10), 0.0);
    }
}

mod visible_band_range_tests {
    use super::*;

    #[test]
    fn takes_all_capped_bands_from_the_start() {
        assert_eq!(visible_band_range(32), 0..32);
        assert_eq!(visible_band_range(8), 0..8);
    }

    #[test]
    fn caps_at_max_visualization_bands() {
        // Frequency data can carry more than we render (e.g. 64 bands); the
        // extras are ignored so bar sizing stays stable.
        assert_eq!(visible_band_range(64), 0..MAX_VISUALIZATION_BANDS);
    }

    #[test]
    fn zero_bands_yields_an_empty_range() {
        assert!(visible_band_range(0).is_empty());
    }
}

mod config_tests {
    use super::*;

    const CONFIG: Config = Config {
        margins: (2.0, 4.0, 6.0, 8.0),
        corner_radius: 0.0,
        min_element_height: 4.0,
        height_safety_margin: 3.0,
    };

    #[test]
    fn effective_bounds_inset_every_margin() {
        let inner = CONFIG.effective_bounds(Rect {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 50.0,
        });
        assert_eq!(
            (inner.x, inner.y, inner.w, inner.h),
            (18.0, 22.0, 88.0, 42.0)
        );
    }

    #[test]
    fn heights_never_collapse_to_zero() {
        assert_eq!(CONFIG.max_element_height(0.0), 1.0);
        assert_eq!(CONFIG.min_element_height(0.0), 1.0);
    }

    #[test]
    fn the_minimum_element_height_is_capped_by_the_canvas() {
        assert_eq!(CONFIG.min_element_height(100.0), 4.0);
        assert_eq!(CONFIG.min_element_height(8.0), 2.0);
    }

    #[test]
    fn clamped_element_height_keeps_a_bar_between_its_floor_and_ceiling() {
        assert_eq!(CONFIG.clamped_element_height(0.0, 20.0), 4.0);
        assert_eq!(CONFIG.clamped_element_height(10.0, 20.0), 10.0);
        assert_eq!(CONFIG.clamped_element_height(99.0, 20.0), 17.0);
    }
}

mod centered_bars_tests {
    use super::*;

    fn draw_bars(bands: &[f32]) -> Vec<Rect> {
        rects(&draw(Style::CenteredBars, STRIP, bands, 0.0))
    }

    #[test]
    fn eight_bars_at_40_pt() {
        let shapes = draw(Style::CenteredBars, BAND, &flat(32, 1.0), 0.0);
        let bars = rects(&shapes);
        assert_eq!(bars.len(), 8);
        assert!(bars.iter().all(|b| near(b.w, 2.0)), "{bars:?}");
        assert!(
            bars.windows(2).all(|p| near(p[1].x - p[0].x, 4.0)),
            "a 4 pt pitch"
        );
    }

    /// Silence still shows the bars, at their minimum: a row of dots across
    /// the middle, so the item visibly listens.
    #[test]
    fn silence_leaves_a_row_of_minimum_bars_across_the_middle() {
        let all = union(&draw(Style::CenteredBars, STRIP, &flat(32, 0.0), 0.0));
        assert!(all.x <= 1.0 && all.x + all.w >= 159.0, "{all:?}");
        // The minimum is 4 pt at most, a quarter of the 38 pt inside the margin.
        assert!(near(all.h, 4.0), "{all:?}");
        assert!(near(all.y + all.h / 2.0, 20.0), "centered: {all:?}");
    }

    #[test]
    fn a_full_bar_fills_the_strip_inside_its_margin() {
        let all = union(&draw(Style::CenteredBars, STRIP, &flat(32, 3.0), 0.0));
        assert!(near(all.y, 1.0) && near(all.y + all.h, 39.0), "{all:?}");
    }

    #[test]
    fn bars_grow_from_the_middle_both_ways() {
        for level in [0.5, 1.0, 2.0] {
            for bar in draw_bars(&flat(32, level)) {
                assert!(near(bar.y + bar.h / 2.0, 20.0), "level {level}: {bar:?}");
            }
        }
    }

    /// A loud band lights the bars over it, where the band sits along the
    /// spectrum, and no others. At 40 bars over 32 bands, the band falls
    /// between two neighbours.
    #[test]
    fn a_band_drives_the_bars_over_it() {
        let mut levels = vec![0.0; 32];
        levels[10] = 3.0;
        let bars = draw_bars(&levels);
        let tall: Vec<usize> = (0..bars.len()).filter(|&i| bars[i].h > 10.0).collect();
        assert!(
            (1..=2).contains(&tall.len()) && tall.windows(2).all(|p| p[1] == p[0] + 1),
            "{tall:?}"
        );
        // Band 10 of 32 sits at 10.5 / 32 of the strip's 160 pt.
        let middle = tall
            .iter()
            .map(|&i| bars[i].x + bars[i].w / 2.0)
            .sum::<f32>()
            / usize_to_f32(tall.len());
        assert!((middle - 10.5 / 32.0 * 160.0).abs() < 4.0, "at {middle}");
    }

    /// A take starts before its first bands arrive, and malformed data
    /// decodes to none: either way the item reads silence, and draws its row
    /// of minimum bars.
    #[test]
    fn no_bands_draw_flat_bars() {
        let bars = draw_bars(&[]);
        assert_eq!(bars.len(), bar_count(STRIP.w));
        assert_eq!(bars, draw_bars(&flat(32, 0.0)));
    }

    #[test]
    fn the_gradient_runs_out_from_the_middle() {
        let shapes = draw(Style::CenteredBars, BAND, &flat(32, 1.0), 0.0);
        let Shape::RoundedRect { fill, .. } = &shapes[0] else {
            panic!()
        };
        assert_eq!(
            *fill,
            Fill::CenterOut {
                center: (16.0, 8.0),
                radius: 8.0
            }
        );
    }
}

mod equalizer_tests {
    use super::*;

    #[test]
    fn bars_stand_on_the_bottom_edge_at_any_level() {
        for level in [0.0, 0.7, 1.5, 3.0] {
            for bar in rects(&draw(Style::Equalizer, STRIP, &flat(32, level), 0.0)) {
                assert!(near(bar.y + bar.h, 40.0), "level {level}: {bar:?}");
                assert!(bar.x >= 2.0 && bar.x + bar.w <= 158.0, "{bar:?}");
                assert!(bar.y >= 1.0, "{bar:?}");
            }
        }
    }

    #[test]
    fn silence_leaves_minimum_bars_on_the_bottom() {
        let all = union(&draw(Style::Equalizer, STRIP, &flat(32, 0.0), 0.0));
        assert!(all.y >= 40.0 - 5.0, "silent bars reach up to {}", all.y);
    }

    #[test]
    fn the_gradient_runs_up_from_the_bottom() {
        let shapes = draw(Style::Equalizer, BAND, &flat(32, 1.0), 0.0);
        let Shape::RoundedRect { fill, .. } = &shapes[0] else {
            panic!()
        };
        assert_eq!(
            *fill,
            Fill::Along {
                from: (16.0, 16.0),
                to: (16.0, 0.0)
            }
        );
    }
}

mod pulse_tests {
    use super::*;

    fn thickness(bands: &[f32], total: f32) -> f32 {
        let shapes = draw(Style::Pulse, STRIP, bands, total);
        assert_eq!(shapes.len(), 1);
        shapes[0].bounds().h
    }

    #[test]
    fn silence_draws_a_thin_line_across_the_strip() {
        let shapes = draw(Style::Pulse, STRIP, &flat(32, 0.0), 0.0);
        let line = shapes[0].bounds();
        assert!(
            near(line.x, 2.0) && near(line.x + line.w, 158.0),
            "{line:?}"
        );
        assert!(near(line.h, 2.0), "{line:?}");
        assert!(near(line.y + line.h / 2.0, 20.0), "off center");
    }

    #[test]
    fn the_line_thickens_with_vocal_energy_and_stays_centered() {
        let mut previous = 0.0;
        for level in [0.0, 1.0, 2.0, 3.0] {
            let line = draw(Style::Pulse, STRIP, &flat(32, level), 0.0)[0].bounds();
            assert!(line.h > previous, "level {level}: {}", line.h);
            assert!(
                near(line.y + line.h / 2.0, 20.0),
                "level {level} off center"
            );
            previous = line.h;
        }
        // At its fullest the line takes 80% of the 36 pt inside the margin.
        assert!(near(previous, 28.8), "{previous}");
    }

    /// Only bands 8 to 23, the voice's, move the pulse: a hum below them or
    /// hiss above leaves it resting.
    #[test]
    fn only_the_vocal_bands_count() {
        let outside: Vec<f32> = (0..32)
            .map(|i| if (8..24).contains(&i) { 0.0 } else { 3.0 })
            .collect();
        let inside: Vec<f32> = (0..32)
            .map(|i| if (8..24).contains(&i) { 3.0 } else { 0.0 })
            .collect();
        assert!(near(
            thickness(&outside, 0.0),
            thickness(&flat(32, 0.0), 0.0)
        ));
        assert!(near(thickness(&inside, 0.0), 28.8));
    }

    /// Without bands to read, the pulse follows the total energy instead.
    #[test]
    fn without_bands_it_follows_the_total_energy() {
        assert!(near(thickness(&[], 3.0), 28.8));
    }

    #[test]
    fn the_ends_are_fully_rounded() {
        let Shape::RoundedRect { rect, radius, .. } =
            &draw(Style::Pulse, BAND, &flat(32, 3.0), 0.0)[0]
        else {
            panic!()
        };
        assert!(near(*radius, rect.h / 2.0));
    }
}

mod waveform_tests {
    use super::*;

    const EFFECTIVE: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 120.0,
        h: 40.0,
    };

    fn heights(points: &[(f32, f32)]) -> Vec<f32> {
        points.iter().map(|p| p.1).collect()
    }

    fn wave(bands: &[f32]) -> (Vec<(f32, f32)>, f32) {
        let Shape::Wave { line, baseline, .. } = draw(Style::Waveform, STRIP, bands, 0.0).remove(0)
        else {
            panic!("not a wave")
        };
        (line, baseline)
    }

    /// Bands 12 to 19 loud, the rest silent: a hump in the middle.
    fn hump() -> Vec<f32> {
        (0..32)
            .map(|i| if (12..20).contains(&i) { 3.0 } else { 0.0 })
            .collect()
    }

    #[test]
    fn the_full_wave_is_padded_with_zeros_at_both_ends() {
        let points = build_control_points(&flat(4, FREQUENCY_NORMALIZATION_MAX), EFFECTIVE);
        assert_eq!(points.first().unwrap().0, -0.1);
        assert_eq!(points.last().unwrap().0, 1.1);
    }

    #[test]
    fn amplitudes_are_normalized_and_capped_at_the_drawable_height() {
        let points = build_control_points(
            &[
                FREQUENCY_NORMALIZATION_MAX,
                FREQUENCY_NORMALIZATION_MAX / 2.0,
                FREQUENCY_NORMALIZATION_MAX * 100.0,
                0.0,
            ],
            EFFECTIVE,
        );
        // Index 0 is the leading virtual zero, so the bands start at 1.
        assert!((points[1].1 - 40.0).abs() < 1e-3);
        assert!((points[2].1 - 20.0).abs() < 1e-3);
        assert!(
            (points[3].1 - 40.0).abs() < 1e-3,
            "a band past the max has to cap"
        );
        assert_eq!(points[4].1, 0.0);
    }

    #[test]
    fn control_points_advance_left_to_right() {
        let points = build_control_points(&flat(8, 1.0), EFFECTIVE);
        assert!(
            points.windows(2).all(|pair| pair[1].0 > pair[0].0),
            "the spline needs strictly increasing x to find its segments",
        );
    }

    #[test]
    fn smoothing_keeps_the_ends_pinned() {
        let mut points = vec![
            (-0.1, 0.0),
            (0.25, 30.0),
            (0.5, 12.0),
            (0.75, 4.0),
            (1.1, 0.0),
        ];
        smooth_control_points(&mut points);
        assert_eq!(points.first().unwrap().1, 0.0);
        assert_eq!(points.last().unwrap().1, 0.0);
    }

    #[test]
    fn smoothing_spreads_a_spike_without_overshooting_it() {
        let original = vec![
            (0.0, 0.0),
            (0.25, 0.0),
            (0.5, 30.0),
            (0.75, 0.0),
            (1.0, 0.0),
        ];
        let mut points = original.clone();
        smooth_control_points(&mut points);
        assert!(points[2].1 < 30.0, "the peak has to come down");
        assert!(
            points[1].1 > 0.0 && points[3].1 > 0.0,
            "its neighbours come up"
        );
        // Each pass is a convex combination, so no height can leave the range
        // it started in.
        let ceiling = heights(&original).into_iter().fold(f32::MIN, f32::max);
        assert!(heights(&points).iter().all(|h| (0.0..=ceiling).contains(h)));
    }

    #[test]
    fn smoothing_leaves_a_flat_wave_alone() {
        let mut points: Vec<(f32, f32)> = (0..6).map(|i| (usize_to_f32(i), 5.0)).collect();
        smooth_control_points(&mut points);
        assert!(heights(&points).iter().all(|h| (h - 5.0).abs() < 1e-6));
    }

    #[test]
    fn smoothing_survives_a_wave_too_short_to_smooth() {
        for len in 0..3 {
            let mut points: Vec<(f32, f32)> = (0..len).map(|i| (usize_to_f32(i), 10.0)).collect();
            smooth_control_points(&mut points);
            assert_eq!(points.len(), len);
        }
    }

    #[test]
    fn the_curve_is_sampled_once_per_horizontal_point() {
        let effective = Rect {
            x: 10.0,
            y: 5.0,
            w: 120.0,
            h: 40.0,
        };
        let control = build_control_points(&flat(8, 1.0), effective);
        let wave = compute_wave_points(&control, effective);
        assert_eq!(wave.len(), 121);
        assert!((wave.first().unwrap().0 - 10.0).abs() < 1e-3);
        assert!((wave.last().unwrap().0 - 130.0).abs() < 1e-3);
        assert!(wave.windows(2).all(|pair| pair[1].0 >= pair[0].0));
    }

    #[test]
    fn a_spline_overshoot_is_clamped_inside_the_panel() {
        let effective = Rect {
            x: 0.0,
            y: 0.0,
            w: 60.0,
            h: 40.0,
        };
        let control = vec![(-0.1, 0.0), (0.2, 0.0), (0.4, 40.0), (0.6, 0.0), (1.1, 0.0)];
        for (x, y) in compute_wave_points(&control, effective) {
            assert!(
                (-1e-3..=40.0 + 1e-3).contains(&y),
                "sample at x={x} left at y={y}"
            );
        }
    }

    #[test]
    fn a_silent_wave_sits_flat_on_the_baseline() {
        let effective = Rect {
            x: 0.0,
            y: 0.0,
            w: 60.0,
            h: 40.0,
        };
        let control = vec![(-0.1, 0.0), (0.5, 0.0), (1.1, 0.0)];
        let wave = compute_wave_points(&control, effective);
        assert!(wave.iter().all(|p| (p.1 - 40.0).abs() < 1e-4));
    }

    #[test]
    fn no_control_points_yields_no_samples() {
        assert!(compute_wave_points(&[], EFFECTIVE).is_empty());
    }

    #[test]
    fn coincident_control_points_do_not_produce_nan() {
        let wave = compute_wave_points(&[(0.5, 0.0), (0.5, 10.0), (0.5, 0.0)], EFFECTIVE);
        assert!(wave.iter().all(|p| p.0.is_finite() && p.1.is_finite()));
    }

    #[test]
    fn silence_draws_a_flat_line_along_the_bottom() {
        let (line, baseline) = wave(&flat(32, 0.0));
        assert!(near(baseline, 39.0));
        assert!(line.iter().all(|p| (p.1 - baseline).abs() < 1e-3));
        let all = union(&draw(Style::Waveform, STRIP, &flat(32, 0.0), 0.0));
        assert!(all.x <= 0.01 && all.x + all.w >= 159.99, "{all:?}");
    }

    #[test]
    fn the_wave_rises_over_the_loud_bands() {
        let (line, _) = wave(&hump());
        let middle = line[line.len() / 2].1;
        let edge = line[4].1;
        assert!(
            middle + 10.0 < edge,
            "the middle rises to {middle}, the edge to {edge}"
        );
    }

    #[test]
    fn the_fill_is_fainter_than_the_curve() {
        let Shape::Wave {
            fill_alpha, stroke, ..
        } = draw(Style::Waveform, STRIP, &hump(), 0.0).remove(0)
        else {
            panic!()
        };
        assert!(near(fill_alpha, 0.3));
        assert!(near(stroke, 1.5));
    }
}

#[test]
fn nothing_leaves_the_bounds() {
    let spike = {
        let mut b = vec![0.0; 32];
        b[15] = 1000.0;
        b[16] = 1000.0;
        b
    };
    let cases: Vec<Vec<f32>> = vec![
        flat(32, 0.0),
        flat(32, 1.5),
        flat(32, 10.0),
        flat(64, 1000.0),
        Vec::new(),
        vec![f32::NAN; 64],
        vec![f32::INFINITY; 32],
        vec![-5.0; 32],
        spike,
    ];
    for bounds in [
        BAND,
        STRIP,
        Rect {
            x: 6.0,
            y: 4.0,
            w: 56.0,
            h: 16.0,
        },
    ] {
        for style in STYLES {
            for bands in &cases {
                for total in [0.0, 10.0, f32::NAN] {
                    for shape in draw(style, bounds, bands, total) {
                        let b = shape.bounds();
                        assert!(
                            [b.x, b.y, b.w, b.h].iter().all(|v| v.is_finite()),
                            "{style:?}: {b:?}"
                        );
                        assert!(
                            bounds.contains(&b, 1e-3),
                            "{style:?} in {bounds:?} drew {b:?}"
                        );
                    }
                }
            }
        }
    }
}

/// No bands is silence in every style: the bars at their minimum, the pulse's
/// thin line, the waveform flat on its baseline.
#[test]
fn no_bands_draw_each_style_silent() {
    for style in STYLES {
        let silent = draw(style, BAND, &flat(32, 0.0), 0.0);
        assert!(!silent.is_empty(), "{style:?}");
        assert_eq!(draw(style, BAND, &[], 0.0), silent, "{style:?}");
    }
}

#[test]
fn louder_is_taller() {
    let quiet = total_height(Style::CenteredBars, &flat(32, 0.5));
    let loud = total_height(Style::CenteredBars, &flat(32, 2.0));
    assert!(quiet < loud, "{quiet} vs {loud}");
}

#[test]
fn louder_audio_paints_more_in_every_style() {
    for style in STYLES {
        let (quiet, loud, louder) = (
            total_height(style, &flat(32, 0.3)),
            total_height(style, &flat(32, 1.5)),
            total_height(style, &flat(32, 3.0)),
        );
        assert!(
            quiet < loud && loud < louder,
            "{style:?}: {quiet} / {loud} / {louder}"
        );
    }
}

#[test]
fn a_style_is_named_as_the_applet_names_it() {
    for (style, name) in [
        (Style::CenteredBars, "c_equalizer"),
        (Style::Equalizer, "b_equalizer"),
        (Style::Pulse, "pulse"),
        (Style::Waveform, "waveform"),
    ] {
        assert_eq!(
            serde_json::to_string(&style).unwrap(),
            format!("\"{name}\"")
        );
    }
    assert_eq!(Style::default(), Style::CenteredBars);
}
