// SPDX-License-Identifier: GPL-3.0-only
//! The name Codex gives a session, which its hooks cannot send.
//!
//! A Codex hook can say its session's id and folder, but not its name. Codex
//! keeps the names in `session_index.jsonl` in its folder, a line each time a
//! thread is named: by Codex after the thread's first turn, and by the user
//! with `/rename`. The last line for an id is its name.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// How much of the index's end is read. Each line is one thread named, so
/// this holds the newest thousand or so; a session still at work was named
/// among them.
const TAIL_BYTES: u64 = 256 * 1024;

/// The index's line for a thread named.
#[derive(serde::Deserialize)]
struct Line {
    id: String,
    thread_name: String,
}

/// The name Codex last gave session `id`, from the index in `home`, Codex's
/// folder. `None` when it has none yet, or there is no index to read.
#[must_use]
pub fn codex(home: &Path, id: &str) -> Option<String> {
    let mut file = std::fs::File::open(home.join("session_index.jsonl")).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut tail).ok()?;
    // A tail that starts mid-line has a first line that parses as nothing.
    String::from_utf8_lossy(&tail)
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Line>(line).ok())
        .find(|line| line.id == id)
        .map(|line| line.thread_name)
}

#[cfg(test)]
mod tests {
    use super::{TAIL_BYTES, codex};
    use std::io::Write;

    fn index(lines: &[&str]) -> tempfile::TempDir {
        let home = tempfile::tempdir().expect("a folder");
        let mut file =
            std::fs::File::create(home.path().join("session_index.jsonl")).expect("the index");
        for line in lines {
            writeln!(file, "{line}").expect("a line");
        }
        home
    }

    #[test]
    fn a_session_is_named_by_its_last_line() {
        let home = index(&[
            r#"{"id":"a","thread_name":"Respond to greeting","updated_at":"2026-11-30T03:04:29Z"}"#,
            r#"{"id":"b","thread_name":"Another","updated_at":"2026-11-30T03:04:40Z"}"#,
            r#"{"id":"a","thread_name":"Kilima Codex test","updated_at":"2026-11-30T03:04:56Z"}"#,
        ]);
        assert_eq!(
            codex(home.path(), "a").as_deref(),
            Some("Kilima Codex test")
        );
        assert_eq!(codex(home.path(), "b").as_deref(), Some("Another"));
        assert_eq!(codex(home.path(), "c"), None, "not named yet");
    }

    #[test]
    fn without_an_index_a_session_has_no_name() {
        let home = tempfile::tempdir().expect("a folder");
        assert_eq!(codex(home.path(), "a"), None);
    }

    #[test]
    fn a_long_index_is_read_from_its_end() {
        let old = r#"{"id":"old","thread_name":"Long over","updated_at":"2026-01-01T00:00:00Z"}"#;
        let filler = r#"{"id":"x","thread_name":"Filler","updated_at":"2026-01-01T00:00:00Z"}"#;
        let count = usize::try_from(TAIL_BYTES).expect("small") / filler.len() + 10;
        let mut lines = vec![old];
        lines.extend(std::iter::repeat_n(filler, count));
        lines.push(r#"{"id":"new","thread_name":"At work","updated_at":"2026-11-30T00:00:00Z"}"#);
        let home = index(&lines);
        assert_eq!(codex(home.path(), "new").as_deref(), Some("At work"));
        assert_eq!(codex(home.path(), "old"), None, "past the end read");
    }
}
