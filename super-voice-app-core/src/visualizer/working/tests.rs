// SPDX-License-Identifier: GPL-3.0-only
//! The working animations, ported from the applet's tests, with pixel asserts
//! turned into shape asserts: where paint landed is a shape's bounds, how
//! much of it is its alpha and size. The band is 32 × 16 pt, a 40 pt item
//! less 4 pt each side. The applet's side-applet tests are not carried over:
//! the menu bar item draws the animations whole.
use super::*;
use crate::visualizer::shapes::{Fill, Shape};

const ALL: [Animation; 3] = [Animation::Droplet, Animation::Comet, Animation::Dots];

const BAND: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 32.0,
    h: 16.0,
};

const WIDE: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 56.0,
    h: 16.0,
};

fn circles(shapes: &[Shape]) -> Vec<((f32, f32), f32, f32)> {
    shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Circle {
                center,
                radius,
                alpha,
                ..
            } => Some((*center, *radius, *alpha)),
            _ => None,
        })
        .collect()
}

fn polygons(shapes: &[Shape]) -> Vec<(&Vec<(f32, f32)>, f32)> {
    shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Polygon { points, alpha, .. } => Some((points, *alpha)),
            _ => None,
        })
        .collect()
}

#[test]
fn smoothstep_eases_between_its_edges() {
    assert!(smoothstep(0.0, 10.0, -5.0).abs() < 1e-6);
    assert!((smoothstep(0.0, 10.0, 15.0) - 1.0).abs() < 1e-6);
    assert!((smoothstep(0.0, 10.0, 5.0) - 0.5).abs() < 1e-6);
}

#[test]
fn the_names_are_the_applets() {
    for (animation, name) in ALL.into_iter().zip(["droplet", "comet", "dots"]) {
        assert_eq!(
            serde_json::to_string(&animation).expect("serialize"),
            format!("\"{name}\"")
        );
    }
    assert_eq!(Animation::default(), Animation::Droplet);
}

#[test]
fn every_animation_is_drawn_deep_at_the_middle() {
    for animation in ALL {
        let shapes = draw(animation, BAND, 700.0);
        assert!(!shapes.is_empty(), "{animation:?}");
        for shape in &shapes {
            let fill = match shape {
                Shape::Circle { fill, .. } | Shape::Polygon { fill, .. } => *fill,
                other => panic!("{animation:?} drew {other:?}"),
            };
            assert_eq!(
                fill,
                Fill::CenterOut {
                    center: (16.0, 8.0),
                    radius: 8.0
                },
                "{animation:?}"
            );
        }
    }
}

#[test]
fn same_time_same_frame() {
    for animation in ALL {
        assert_eq!(
            draw(animation, BAND, 1234.0),
            draw(animation, BAND, 1234.0),
            "{animation:?}"
        );
    }
}

#[test]
fn every_animation_moves() {
    for animation in ALL {
        assert_ne!(
            draw(animation, BAND, 300.0),
            draw(animation, BAND, 700.0),
            "{animation:?} stood still"
        );
    }
}

#[test]
fn stays_inside() {
    for bounds in [BAND, WIDE] {
        for animation in ALL {
            let mut elapsed_ms = 0.0;
            while elapsed_ms <= 10_000.0 {
                for shape in draw(animation, bounds, elapsed_ms) {
                    assert!(
                        bounds.contains(&shape.bounds(), 1e-3),
                        "{animation:?} at {elapsed_ms} ms spilled: {:?}",
                        shape.bounds()
                    );
                }
                elapsed_ms += 37.0;
            }
        }
    }
}

#[test]
fn a_band_with_no_width_draws_nothing() {
    let none = Rect { w: 0.0, ..BAND };
    for animation in [Animation::Comet, Animation::Dots] {
        assert!(draw(animation, none, 500.0).is_empty(), "{animation:?}");
    }
}

#[test]
fn still_is_three_dots() {
    let dots = circles(&still(BAND));
    // Each dot is a glow and a dot.
    assert_eq!(dots.len(), 6);
    let xs: Vec<f32> = dots.iter().step_by(2).map(|d| d.0.0).collect();
    assert!((xs[1] - 16.0).abs() < 1e-4);
    assert!((xs[1] - xs[0] - (xs[2] - xs[1])).abs() < 1e-4);
    assert!(dots.iter().all(|d| (d.0.1 - 8.0).abs() < 1e-4));
    assert_eq!(still(BAND), still(BAND));
}

mod droplet_offset_tests {
    use super::super::droplet_offset;

    #[test]
    fn near_rest_at_start() {
        // The origin (d = 0) at the center.
        let (w, h) = (240.0_f32, 60.0_f32);
        let half = w / 2.0;
        let mut x = 0.0;
        while x <= w {
            let y = droplet_offset((x - half).abs(), half, 0.0, h);
            assert!(y.abs() <= 0.02 * h, "offset {y} at x={x} exceeds 2% of H");
            x += 2.0;
        }
    }

    #[test]
    fn moves_after_a_drop() {
        let (w, h) = (240.0_f32, 60.0_f32);
        let half = w / 2.0;
        let mut max = 0.0_f32;
        for i in 0..=120_u8 {
            let d = (f32::from(i) * 2.0 - half).abs();
            max = max.max(droplet_offset(d, half, 400.0, h).abs());
        }
        assert!(
            max > 0.05 * h,
            "expected visible motion mid-cycle, got {max}"
        );
    }
}

mod droplet_drawing_tests {
    //! The droplet, drawn: a line across the middle of the band that a drop
    //! ripples every 1.9 s, with a flash where it lands.
    use super::*;

    /// The glow, the line, and the flash if there is one.
    fn drawn(elapsed_ms: f32) -> Vec<Shape> {
        draw(Animation::Droplet, BAND, elapsed_ms)
    }

    fn line(elapsed_ms: f32) -> Vec<(f32, f32)> {
        let shapes = drawn(elapsed_ms);
        let polygons = polygons(&shapes);
        assert!(polygons.len() == 2, "{} polygons", polygons.len());
        polygons[1].0.clone()
    }

    /// The middle of the ribbon at each sample, and how thick it is there.
    fn spine(points: &[(f32, f32)]) -> Vec<((f32, f32), f32)> {
        let n = points.len() / 2;
        (0..n)
            .map(|i| {
                let (a, b) = (points[i], points[2 * n - 1 - i]);
                (
                    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
                    (a.0 - b.0).hypot(a.1 - b.1),
                )
            })
            .collect()
    }

    fn height(points: &[(f32, f32)]) -> f32 {
        let ys = points.iter().map(|p| p.1);
        ys.clone().fold(f32::MIN, f32::max) - ys.fold(f32::MAX, f32::min)
    }

    #[test]
    fn between_drops_the_line_lies_flat_across_the_middle() {
        let points = line(1850.0);
        let bounds = Shape::Polygon {
            points: points.clone(),
            fill: Fill::Solid,
            alpha: 1.0,
        }
        .bounds();
        assert!(bounds.x <= 0.5 && bounds.x + bounds.w >= 31.5, "{bounds:?}");
        assert!(bounds.h <= 3.0, "{bounds:?}");
        assert!((bounds.y + bounds.h / 2.0 - 8.0).abs() <= 0.5, "{bounds:?}");
    }

    #[test]
    fn a_drop_ripples_the_line() {
        let rest = height(&line(1850.0));
        let ripple = height(&line(400.0));
        assert!(ripple >= rest + 2.0, "{ripple} pt rippling, {rest} at rest");
    }

    /// How far the line has moved off the band's middle, over `columns`.
    fn displacement(points: &[(f32, f32)], columns: std::ops::Range<f32>) -> f32 {
        spine(points)
            .iter()
            .filter(|(p, _)| columns.contains(&p.0))
            .map(|(p, _)| (p.1 - 8.0).abs())
            .fold(0.0, f32::max)
    }

    /// A quarter second in, the ripple has only reached the line near where
    /// the drop landed: the band's center.
    #[test]
    fn the_ripple_spreads_out_from_where_the_drop_lands() {
        let points = line(250.0);
        let (near, far) = (
            displacement(&points, 11.0..21.0),
            displacement(&points, 0.0..4.0),
        );
        assert!(
            near >= 1.0 && far <= 0.2,
            "moved {near} pt near the landing, {far} pt far from it"
        );
    }

    /// For its first 180 ms a drop flashes where it lands.
    #[test]
    fn a_drop_flashes_where_it_lands() {
        let flash = circles(&drawn(20.0));
        assert_eq!(flash.len(), 1);
        let ((x, y), radius, alpha) = flash[0];
        assert!((x - 16.0).abs() < 1e-4 && (y - 8.0).abs() < 1e-4);
        assert!(radius > 5.0 && alpha > 0.6, "{radius} {alpha}");
        assert!(circles(&drawn(1850.0)).is_empty());
        assert!(circles(&drawn(200.0)).is_empty());
    }

    /// The line is full where the drop lands and thins toward its ends.
    #[test]
    fn the_line_thins_toward_its_outer_ends() {
        let spine = spine(&line(1850.0));
        let thickness = |i: usize| spine[i].1;
        let (middle, first, last) = (spine.len() / 2, 0, spine.len() - 1);
        assert!(thickness(middle) > thickness(first) * 2.0);
        assert!(thickness(middle) > thickness(last) * 2.0);
    }

    #[test]
    fn the_ripple_is_symmetric() {
        for elapsed_ms in [20.0, 400.0, 1100.0] {
            let spine = spine(&line(elapsed_ms));
            for (a, b) in spine.iter().zip(spine.iter().rev()) {
                assert!(
                    (a.0.1 - b.0.1).abs() < 0.2,
                    "{elapsed_ms} ms: {:?} against {:?}",
                    a.0,
                    b.0
                );
            }
        }
    }

    #[test]
    fn the_glow_is_fainter_and_thicker_than_the_line() {
        let shapes = drawn(1850.0);
        let polygons = polygons(&shapes);
        assert!(polygons[0].1 < polygons[1].1);
        let thickest =
            |points: &[(f32, f32)]| spine(points).iter().map(|s| s.1).fold(0.0, f32::max);
        assert!(thickest(polygons[0].0) > thickest(polygons[1].0));
    }
}

mod comet_tests {
    //! The comet, drawn: a bright head with a fading trail, travelling along
    //! a faint sine guide at 0.11 pt/ms. The head enters 20 pt before the
    //! animation's start and leaves 20 pt past its end.
    use super::*;

    /// The elapsed time that puts the head at x `head`, on a band `width` wide.
    fn when_head_at(head: f32, width: f32) -> f32 {
        ((head + 20.0) % (width + 40.0)) / 0.11
    }

    fn head(shapes: &[Shape]) -> Option<(f32, f32)> {
        circles(shapes)
            .iter()
            .find(|c| (c.1 - COMET_HEAD_RADIUS).abs() < 1e-6)
            .map(|c| c.0)
    }

    #[test]
    fn the_head_travels_left_to_right() {
        let mut last = f32::MIN;
        for at in [8.0, 14.0, 20.0, 26.0] {
            let shapes = draw(Animation::Comet, BAND, when_head_at(at, 32.0));
            let (x, _) = head(&shapes).expect("a head");
            assert!((x - at).abs() < 0.2, "head at {at}, drawn at {x}");
            assert!(x > last);
            last = x;
        }
    }

    #[test]
    fn the_head_rides_the_guide() {
        let shapes = draw(Animation::Comet, BAND, when_head_at(20.0, 32.0));
        let (x, y) = head(&shapes).expect("a head");
        let k = 2.0 * std::f32::consts::PI * 1.8 / 32.0;
        assert!((y - (8.0 + 16.0 * COMET_AMPLITUDE_SHARE * (x * k).sin())).abs() < 1e-4);
    }

    #[test]
    fn the_trail_fades_behind_the_head() {
        let shapes = draw(Animation::Comet, WIDE, when_head_at(40.0, 56.0));
        let trail: Vec<_> = circles(&shapes)
            .into_iter()
            .filter(|c| c.1 < COMET_HEAD_RADIUS && c.0.0 < 40.0)
            .collect();
        assert!(trail.len() > 5);
        // Drawn from the tail to the head: brighter and bigger each time.
        assert!(
            trail
                .windows(2)
                .all(|w| w[0].2 <= w[1].2 && w[0].1 <= w[1].1)
        );
    }

    /// Ahead of the head there is only the guide: faint, but there.
    #[test]
    fn ahead_of_the_head_only_the_faint_guide_shows() {
        let shapes = draw(Animation::Comet, WIDE, when_head_at(10.0, 56.0));
        assert!(circles(&shapes).iter().all(|c| c.0.0 <= 10.0 + 1e-3));
        let polygons = polygons(&shapes);
        assert_eq!(polygons.len(), 1);
        assert!((polygons[0].1 - 0.18).abs() < 1e-6);
    }

    /// Nothing is drawn of the head until it has come into the band.
    #[test]
    fn the_head_enters_and_leaves_through_the_ends() {
        let before = draw(Animation::Comet, BAND, 0.0);
        assert!(head(&before).is_none() && circles(&before).is_empty());
        assert_eq!(polygons(&before).len(), 1);
        let after = draw(Animation::Comet, BAND, when_head_at(31.0, 32.0) + 300.0);
        assert!(head(&after).is_none());
    }
}

mod dots_tests {
    //! The dots, drawn: three of them, evenly apart, centered on the band,
    //! pulsing in turn from left to right.
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    /// The three dots (not their glows), left to right.
    fn dots(shapes: &[Shape]) -> Vec<((f32, f32), f32, f32)> {
        circles(shapes).into_iter().skip(1).step_by(2).collect()
    }

    #[test]
    fn the_dots_are_centered_on_the_band() {
        let shapes = draw(Animation::Dots, BAND, 500.0);
        let dots = dots(&shapes);
        assert_eq!(dots.len(), 3);
        assert!((dots[1].0.0 - 16.0).abs() < 1e-4);
        assert!((dots[1].0.0 - dots[0].0.0 - (dots[2].0.0 - dots[1].0.0)).abs() < 1e-4);
        assert!(dots.iter().all(|d| (d.0.1 - 8.0).abs() < 1e-4));
        // At rest the three are equal, so the group is centered to the edge.
        let bounds = still(BAND).iter().map(Shape::bounds).collect::<Vec<_>>();
        let left = bounds.iter().map(|b| b.x).fold(f32::MAX, f32::min);
        let right = bounds.iter().map(|b| b.x + b.w).fold(f32::MIN, f32::max);
        assert!((left + right - 32.0).abs() < 1e-3, "{left}..{right}");
    }

    /// Each dot peaks a little after the one to its left.
    #[test]
    fn the_dots_pulse_in_turn_from_left_to_right() {
        let alpha = |shapes: &[Shape], dot: usize| dots(shapes)[dot].2;
        // The first dot's peak, then the last's.
        let first = draw(Animation::Dots, BAND, FRAC_PI_2 / 0.004);
        let last = draw(Animation::Dots, BAND, (FRAC_PI_2 + 1.2) / 0.004);
        assert!(alpha(&first, 0) > alpha(&first, 1) && alpha(&first, 1) > alpha(&first, 2));
        assert!(alpha(&last, 2) > alpha(&last, 1) && alpha(&last, 1) > alpha(&last, 0));
    }

    #[test]
    fn a_dot_has_a_fainter_glow_under_it() {
        let shapes = draw(Animation::Dots, BAND, 500.0);
        for pair in circles(&shapes).chunks(2) {
            assert!(pair[0].1 > pair[1].1 && pair[0].2 < pair[1].2);
            assert_eq!(pair[0].0, pair[1].0);
        }
    }
}
