// SPDX-License-Identifier: GPL-3.0-only
use super::*;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn a_missing_file_shows_the_item() {
    let dir = dir();
    assert!(load_from(&dir.path().join("app.ron")).show_menu_bar_item);
}

#[test]
fn an_empty_struct_shows_the_item() {
    let dir = dir();
    let path = dir.path().join("app.ron");
    std::fs::write(&path, "()").unwrap();
    assert!(load_from(&path).show_menu_bar_item);
}

#[test]
fn a_saved_choice_reads_back() {
    let dir = dir();
    let path = dir.path().join("nested").join("app.ron");
    save_to(
        &path,
        &AppSettings {
            show_menu_bar_item: false,
        },
    )
    .unwrap();
    assert!(!load_from(&path).show_menu_bar_item);
}

#[test]
fn a_file_that_does_not_parse_gives_the_defaults_and_stays() {
    let dir = dir();
    let path = dir.path().join("app.ron");
    std::fs::write(&path, "not ron (").unwrap();
    assert!(load_from(&path).show_menu_bar_item);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not ron (");
}

#[test]
fn an_unknown_field_is_ignored() {
    let dir = dir();
    let path = dir.path().join("app.ron");
    std::fs::write(&path, r#"(show_menu_bar_item: false, theme: "dark")"#).unwrap();
    assert!(!load_from(&path).show_menu_bar_item);
}
