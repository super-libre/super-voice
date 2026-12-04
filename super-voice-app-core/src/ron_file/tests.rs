// SPDX-License-Identifier: GPL-3.0-only
use super::*;

#[test]
fn save_leaves_no_temp_file_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("some.ron");
    save(&path, &(1_u8, "two")).unwrap();
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["some.ron"]);
}

#[test]
fn a_missing_file_is_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let value: Vec<u8> = load_or_default(&dir.path().join("none.ron"));
    assert!(value.is_empty());
}
