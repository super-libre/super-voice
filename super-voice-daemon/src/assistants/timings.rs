// SPDX-License-Identifier: GPL-3.0-only
//! How long each assistant's exchanges with the user take: kept per
//! assistant, for `GET /v1/assistants/{id}/timings`.
//!
//! The MCP server times each exchange ([`Exchange`]) as it happens and hands
//! it here. Only times, durations and yes or no are kept: never what was
//! said. On disk each assistant's are JSON Lines, one exchange a line, in
//! `<state dir>/assistant-timings/<id>.jsonl`, the oldest first. A file
//! grows to twice [`KEPT`] lines, and is then cut back to the last [`KEPT`].
//!
//! The file is written and read on a thread of its own, in the order the
//! exchanges came, so nothing waits on the disk: not the call that was
//! timed, and not the audio.

use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use super_voice_shared::models::assistant_timings::Exchange;
use super_voice_shared::models::assistants::AssistantId;
use tokio::sync::oneshot;

/// How many exchanges are kept per assistant.
pub const KEPT: usize = 500;

/// Where the timings are kept, under the daemon's state directory.
pub const FOLDER: &str = "assistant-timings";

/// The assistants' timings.
pub struct Timings {
    store: Store,
}

enum Store {
    /// In memory only, as a test's daemon keeps them.
    Memory(Mutex<HashMap<AssistantId, VecDeque<Exchange>>>),
    /// On disk, through the thread that writes and reads the files.
    Disk(Mutex<mpsc::Sender<Job>>),
}

/// What the files' thread is asked to do.
enum Job {
    Append(AssistantId, Exchange),
    Read(AssistantId, oneshot::Sender<Vec<Exchange>>),
}

impl Default for Timings {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl Timings {
    /// Timings kept in memory only, gone with the daemon.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            store: Store::Memory(Mutex::default()),
        }
    }

    /// Timings kept in `dir`, one file per assistant. The files are written
    /// and read on a thread of their own; one that cannot be started keeps
    /// them in memory.
    #[must_use]
    pub fn on_disk(dir: PathBuf) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let started = std::thread::Builder::new()
            .name("assistant-timings".into())
            .spawn(move || {
                let mut files = Files::new(dir);
                for job in inbox {
                    match job {
                        Job::Append(id, exchange) => files.append(id, &exchange),
                        Job::Read(id, answer) => {
                            let _ = answer.send(files.read(id));
                        }
                    }
                }
            });
        match started {
            Ok(_) => Self {
                store: Store::Disk(Mutex::new(jobs)),
            },
            Err(e) => {
                log::warn!("Could not start keeping the assistants' timings on disk: {e}");
                Self::in_memory()
            }
        }
    }

    /// Keep `exchange`, one of `id`'s. Returns at once.
    pub fn record(&self, id: AssistantId, exchange: Exchange) {
        log::debug!("{id} timing: {exchange:?}");
        match &self.store {
            Store::Memory(kept) => {
                let mut kept = kept.lock();
                let kept = kept.entry(id).or_default();
                kept.push_back(exchange);
                while kept.len() > KEPT {
                    kept.pop_front();
                }
            }
            Store::Disk(jobs) => {
                let _ = jobs.lock().send(Job::Append(id, exchange));
            }
        }
    }

    /// `id`'s exchanges kept, up to [`KEPT`], the oldest first: with every
    /// one recorded before this was asked.
    pub async fn kept(&self, id: AssistantId) -> Vec<Exchange> {
        match &self.store {
            Store::Memory(kept) => kept
                .lock()
                .get(&id)
                .map_or_else(Vec::new, |kept| kept.iter().cloned().collect()),
            Store::Disk(jobs) => {
                let (answer, answered) = oneshot::channel();
                if jobs.lock().send(Job::Read(id, answer)).is_err() {
                    return Vec::new();
                }
                answered.await.unwrap_or_default()
            }
        }
    }
}

/// The files, on the thread that writes and reads them.
struct Files {
    dir: PathBuf,
    /// How many lines each file has, once it has been counted.
    lines: HashMap<AssistantId, usize>,
}

impl Files {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lines: HashMap::new(),
        }
    }

    fn path(&self, id: AssistantId) -> PathBuf {
        self.dir.join(format!("{id}.jsonl"))
    }

    /// Add `exchange` to the end of `id`'s file, and cut the file back to the
    /// last [`KEPT`] once it has twice as many.
    fn append(&mut self, id: AssistantId, exchange: &Exchange) {
        let path = self.path(id);
        let lines = match self.lines.get(&id) {
            Some(lines) => *lines,
            None => read_lines(&path).len(),
        };
        let written = serde_json::to_string(exchange)
            .map_err(std::io::Error::other)
            .and_then(|line| append_line(&path, &line));
        if let Err(e) = written {
            log::warn!("Could not keep {id}'s timing in {}: {e}", path.display());
            self.lines.remove(&id);
            return;
        }
        let mut lines = lines + 1;
        if lines >= 2 * KEPT {
            match cut_back(&path) {
                Ok(left) => lines = left,
                Err(e) => log::warn!("Could not cut back {}: {e}", path.display()),
            }
        }
        self.lines.insert(id, lines);
    }

    /// `id`'s last [`KEPT`] exchanges, the oldest first. A line that is not
    /// one, like a line a crash cut short, is passed over.
    fn read(&self, id: AssistantId) -> Vec<Exchange> {
        let exchanges: Vec<Exchange> = read_lines(&self.path(id))
            .iter()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let skip = exchanges.len().saturating_sub(KEPT);
        exchanges.into_iter().skip(skip).collect()
    }
}

/// The lines of the file at `path`; none when there is no file.
fn read_lines(path: &Path) -> Vec<String> {
    std::fs::File::open(path).map_or_else(
        |_| Vec::new(),
        |file| {
            std::io::BufReader::new(file)
                .lines()
                .map_while(Result::ok)
                .filter(|line| !line.trim().is_empty())
                .collect()
        },
    )
}

/// Add `line` to the end of the file at `path`, made with its folder if new.
/// Only the user may read it.
fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    writeln!(file, "{line}")
}

/// Keep only the file's last [`KEPT`] lines: written beside it, then put in
/// its place, so a crash midway leaves the whole file. How many are left.
fn cut_back(path: &Path) -> std::io::Result<usize> {
    let lines = read_lines(path);
    let kept = &lines[lines.len().saturating_sub(KEPT)..];
    let next = path.with_extension("jsonl.next");
    let mut text = kept.join("\n");
    text.push('\n');
    std::fs::write(&next, text)?;
    std::fs::rename(&next, path)?;
    Ok(kept.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speak(first_audio_ms: u64) -> Exchange {
        Exchange::Speak {
            at: "2026-12-07T09:40:03Z".into(),
            session: Some("s1".into()),
            first_audio_ms: Some(first_audio_ms),
            played_ms: Some(1000),
            speech_model: None,
        }
    }

    /// Each assistant's are its own, the oldest first.
    #[tokio::test]
    async fn timings_are_kept_per_assistant() {
        let timings = Timings::in_memory();
        timings.record(AssistantId::ClaudeCode, speak(1));
        timings.record(AssistantId::Codex, speak(2));
        timings.record(AssistantId::ClaudeCode, speak(3));
        assert_eq!(
            timings.kept(AssistantId::ClaudeCode).await,
            [speak(1), speak(3)]
        );
        assert_eq!(timings.kept(AssistantId::Codex).await, [speak(2)]);
        assert!(timings.kept(AssistantId::OpenCode).await.is_empty());
    }

    /// In memory, only the last [`KEPT`] are kept.
    #[tokio::test]
    async fn memory_keeps_the_last_ones() {
        let timings = Timings::in_memory();
        for ms in 0..(KEPT as u64 + 5) {
            timings.record(AssistantId::Codex, speak(ms));
        }
        let kept = timings.kept(AssistantId::Codex).await;
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0], speak(5));
    }

    /// On disk, a file is one exchange a line, read back in order, with what
    /// was recorded just before; it is cut back to the last [`KEPT`] once it
    /// has twice as many, and a line that is not an exchange is passed over.
    #[tokio::test]
    async fn files_are_json_lines_cut_back_when_full() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FOLDER).join("codex.jsonl");
        let timings = Timings::on_disk(dir.path().join(FOLDER));
        timings.record(AssistantId::Codex, speak(1));
        assert_eq!(timings.kept(AssistantId::Codex).await, [speak(1)]);
        let text = std::fs::read_to_string(&path).expect("the file");
        assert_eq!(
            text,
            "{\"kind\":\"speak\",\"at\":\"2026-12-07T09:40:03Z\",\"session\":\"s1\",\
             \"first_audio_ms\":1,\"played_ms\":1000}\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // A line cut short, as by a crash, is passed over.
        append_line(&path, "{\"kind\":\"spe").expect("append");
        for ms in 2..=(2 * KEPT as u64) {
            timings.record(AssistantId::Codex, speak(ms));
        }
        let kept = timings.kept(AssistantId::Codex).await;
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept.last(), Some(&speak(2 * KEPT as u64)));
        // The file was cut back once it held twice as many lines, and has
        // grown since.
        let lines = read_lines(&path).len();
        assert!(lines < 2 * KEPT && lines >= KEPT, "{lines} lines");
        assert!(!path.with_extension("jsonl.next").exists());
        assert!(timings.kept(AssistantId::ClaudeCode).await.is_empty());
    }
}
