// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn round_trip() {
    let dir = dir();
    let path = dir.path().join("nested").join("menu-bar.ron");
    let settings = MenuBarSettings {
        style: Style::Waveform,
        animation: Animation::default(),
        palette: Palette::default(),
        size: Size::Large,
        show_visualization: false,
    };
    save_to(&path, &settings).unwrap();
    assert_eq!(load_from(&path), settings);
}

#[test]
fn missing_file_is_default() {
    let dir = dir();
    assert_eq!(
        load_from(&dir.path().join("none.ron")),
        MenuBarSettings::default()
    );
}

#[test]
fn an_unknown_name_is_its_default() {
    let dir = dir();
    let path = dir.path().join("menu-bar.ron");
    std::fs::write(
        &path,
        "(palette: Ultraviolet, size: large, show_visualization: false)",
    )
    .unwrap();
    let got = load_from(&path);
    assert_eq!(got.palette, Palette::Accent);
    assert_eq!(got.size, Size::Large);
    assert!(!got.show_visualization);
}

#[test]
fn a_missing_field_keeps_the_rest() {
    let dir = dir();
    let path = dir.path().join("menu-bar.ron");
    std::fs::write(&path, "(size: large)").unwrap();
    let got = load_from(&path);
    assert_eq!(got.size, Size::Large);
    assert!(got.show_visualization);
}

#[test]
fn garbage_is_default() {
    let dir = dir();
    let path = dir.path().join("menu-bar.ron");
    std::fs::write(&path, "{{{").unwrap();
    assert_eq!(load_from(&path), MenuBarSettings::default());
}
