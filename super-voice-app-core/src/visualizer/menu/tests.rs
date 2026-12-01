// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::i18n::LANGUAGE_LOADER;
use crate::visualizer::phase::FeatureState;

#[test]
fn every_pick_comes_back_from_its_index() {
    let all = Pick::all();
    for (index, pick) in all.iter().enumerate() {
        assert_eq!(pick.index(), index, "{pick:?}");
        assert_eq!(Pick::from_index(index), Some(*pick));
    }
    assert_eq!(Pick::from_index(all.len()), None);
}

#[test]
fn every_choice_is_offered_once() {
    let all = Pick::all();
    let count = |f: fn(&Pick) -> bool| all.iter().filter(|p| f(p)).count();
    assert_eq!(count(|p| matches!(p, Pick::Style(_))), 4);
    assert_eq!(count(|p| matches!(p, Pick::Animation(_))), 3);
    assert_eq!(count(|p| matches!(p, Pick::Palette(_))), 13);
    assert_eq!(count(|p| matches!(p, Pick::Size(_))), 3);
    assert_eq!(count(|p| matches!(p, Pick::ShowVisualization)), 1);
    for (i, a) in all.iter().enumerate() {
        assert!(!all[i + 1..].contains(a), "{a:?} twice");
    }
}

#[test]
fn the_submenus_hold_every_pick_but_the_toggle() {
    let mut offered: Vec<Pick> = SUBMENUS.into_iter().flat_map(Submenu::picks).collect();
    offered.push(Pick::ShowVisualization);
    assert_eq!(offered, Pick::all());
}

/// Each submenu has one checkmark, on the default, until something is
/// picked.
#[test]
fn the_defaults_are_checked() {
    let settings = MenuBarSettings::default();
    for submenu in SUBMENUS {
        let checked: Vec<Pick> = submenu.picks().filter(|p| p.is_chosen(&settings)).collect();
        assert_eq!(checked.len(), 1, "{submenu:?}");
    }
    assert!(Pick::Style(Style::CenteredBars).is_chosen(&settings));
    assert!(Pick::Animation(Animation::Droplet).is_chosen(&settings));
    assert!(Pick::Palette(Palette::Accent).is_chosen(&settings));
    assert!(Pick::Size(Size::Medium).is_chosen(&settings));
    assert!(Pick::ShowVisualization.is_chosen(&settings));
}

#[test]
fn a_pick_moves_its_checkmark_and_changes_nothing_else() {
    let mut settings = MenuBarSettings::default();
    Pick::Palette(Palette::Harbor).apply(&mut settings);
    assert_eq!(
        settings,
        MenuBarSettings {
            palette: Palette::Harbor,
            ..MenuBarSettings::default()
        }
    );
    assert!(Pick::Palette(Palette::Harbor).is_chosen(&settings));
    assert!(!Pick::Palette(Palette::Accent).is_chosen(&settings));

    Pick::Style(Style::Waveform).apply(&mut settings);
    Pick::Animation(Animation::Comet).apply(&mut settings);
    Pick::Size(Size::Large).apply(&mut settings);
    assert_eq!(
        settings,
        MenuBarSettings {
            style: Style::Waveform,
            animation: Animation::Comet,
            palette: Palette::Harbor,
            size: Size::Large,
            show_visualization: true,
        }
    );
}

#[test]
fn show_visualization_toggles() {
    let mut settings = MenuBarSettings::default();
    Pick::ShowVisualization.apply(&mut settings);
    assert!(!settings.show_visualization);
    assert!(!Pick::ShowVisualization.is_chosen(&settings));
    Pick::ShowVisualization.apply(&mut settings);
    assert!(settings.show_visualization);
}

#[test]
fn every_word_the_menu_shows_is_in_the_catalog() {
    let mut keys: Vec<&str> = Pick::all().iter().map(|p| p.key()).collect();
    keys.extend(SUBMENUS.map(Submenu::title));
    keys.extend([Feature::Stt, Feature::Tts].map(status_key));
    keys.extend(
        [
            FeatureState::Ready,
            FeatureState::Listening,
            FeatureState::Transcribing,
            FeatureState::Preparing,
            FeatureState::Speaking,
        ]
        .map(state_key),
    );
    keys.extend([OPEN, QUIT]);
    for key in keys {
        assert!(LANGUAGE_LOADER.has(key), "no message {key}");
    }
}

#[test]
fn a_status_line_names_its_feature_and_state() {
    assert_eq!(
        crate::i18n::text(
            status_key(Feature::Tts),
            &[(
                "state",
                &crate::i18n::text(state_key(FeatureState::Preparing), &[])
            )]
        )
        .replace(['\u{2068}', '\u{2069}'], ""),
        "Text to speech: Preparing speech"
    );
}
