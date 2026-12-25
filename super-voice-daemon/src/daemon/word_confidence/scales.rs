// SPDX-License-Identifier: GPL-3.0-only
//! The scale each model's word confidence goes on, as the daemon measured it
//! on this computer.
//!
//! Nothing is measured in advance. The daemon measures a model once, the first
//! time it is loaded (see [`super::measure`]), and keeps the two numbers here,
//! by everything they depend on: its [`Identity`]. A model whose identity has
//! no scale gives the post-processor no words.
//!
//! They are kept in [`FILE`] in the daemon's state directory, beside its
//! secrets and the assistants' timings. Only the numbers are kept: never a
//! word.

use super_voice_shared::word_confidence::Scale;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The file the scales are kept in, under the daemon's state directory.
pub(crate) const FILE: &str = "word-confidence-scales.json";

/// Everything a model's numbers depend on. A scale is kept for one identity,
/// and a change to any part of it measures the model again.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Identity {
    /// The backend's `[backend].source`.
    pub source: String,
    /// The backend's version.
    pub version: String,
    /// The model's name in that backend.
    pub model: String,
    /// The framework the model runs on: `cpu`, `cuda`, `rocm`, `metal` or
    /// `vulkan`. A model's CPU and GPU builds give different numbers.
    pub framework: String,
    /// The reference it was measured on: the SHA-256 of its audio. Another
    /// reference measures every model again.
    pub reference: String,
}

/// One model's scale, as the file keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    identity: Identity,
    /// The mean of the model's clipped log-odds.
    centre: f64,
    /// Their standard deviation.
    spread: f64,
    /// How many words they were worked out from.
    words: u64,
}

impl Record {
    /// Whether this is `identity`'s model on its framework, at whatever
    /// version and on whatever reference: a record a new measurement of it
    /// replaces.
    fn same_model(&self, identity: &Identity) -> bool {
        let mine = &self.identity;
        mine.source == identity.source
            && mine.model == identity.model
            && mine.framework == identity.framework
    }
}

/// What the file holds.
#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    scales: Vec<Record>,
}

/// The scales the daemon has measured.
pub(crate) struct Scales {
    /// The file they are kept in, or `None` in memory only, as a test's
    /// daemon keeps them.
    path: Option<PathBuf>,
    records: Mutex<Vec<Record>>,
    /// Held while the file is written, so writes land in the order made.
    writing: tokio::sync::Mutex<()>,
}

impl Default for Scales {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl Scales {
    /// Scales kept in memory only, gone with the daemon.
    #[must_use]
    pub(crate) fn in_memory() -> Self {
        Self {
            path: None,
            records: Mutex::default(),
            writing: tokio::sync::Mutex::default(),
        }
    }

    /// Scales kept in the file at `path`, read from it now. A file that is
    /// missing or cannot be read holds none: the models it named are measured
    /// again.
    #[must_use]
    pub(crate) fn on_disk(path: PathBuf) -> Self {
        let records = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<File>(&bytes).map_or_else(
                |e| {
                    log::warn!(
                        "Could not read the word confidence scales in {}: {e}. \
                         Their models are measured again",
                        path.display()
                    );
                    Vec::new()
                },
                |file| file.scales,
            ),
            Err(_) => Vec::new(),
        };
        Self {
            path: Some(path),
            records: Mutex::new(records),
            writing: tokio::sync::Mutex::default(),
        }
    }

    /// The scale measured for `identity`, if any.
    pub(crate) fn get(&self, identity: &Identity) -> Option<Scale> {
        self.records
            .lock()
            .iter()
            .find(|r| r.identity == *identity)
            .map(|r| Scale::new(r.centre, r.spread))
    }

    /// Whether `model` of `source` at `version` was measured on `reference`,
    /// on any framework: what the daemon can say of a model that is not
    /// loaded, whose framework it does not know.
    pub(crate) fn measured_on_any_framework(
        &self,
        source: &str,
        version: &str,
        model: &str,
        reference: &str,
    ) -> bool {
        self.records.lock().iter().any(|r| {
            let id = &r.identity;
            id.source == source
                && id.version == version
                && id.model == model
                && id.reference == reference
        })
    }

    /// Keep `scale`, measured for `identity` over `words` words. It replaces
    /// the scale of the same model on the same framework at another version,
    /// or on another reference, which no load will use again.
    pub(crate) async fn put(&self, identity: Identity, scale: Scale, words: u64) {
        let _writing = self.writing.lock().await;
        let file = {
            let mut records = self.records.lock();
            records.retain(|r| !r.same_model(&identity));
            records.push(Record {
                identity,
                centre: scale.centre,
                spread: scale.spread,
                words,
            });
            File {
                scales: records.clone(),
            }
        };
        let Some(path) = self.path.clone() else {
            return;
        };
        let written = tokio::task::spawn_blocking(move || write(&path, &file))
            .await
            .map_err(std::io::Error::other)
            .and_then(|written| written);
        if let Err(e) = written {
            log::warn!("Could not keep the word confidence scales: {e}");
        }
    }
}

/// Write `file` to `path` in one piece, making its folder if need be.
fn write(path: &std::path::Path, file: &File) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec_pretty(file).map_err(std::io::Error::other)?;
    super_engine_spec::fs::write_atomic(path, &text)
}

#[cfg(test)]
mod tests {
    use super::{FILE, Identity, Scales};
    use super_voice_shared::word_confidence::Scale;

    fn identity() -> Identity {
        Identity {
            source: "github.com/x/asr".to_string(),
            version: "1.0.0".to_string(),
            model: "asr-large".to_string(),
            framework: "cuda".to_string(),
            reference: "abc123".to_string(),
        }
    }

    const SCALE: Scale = Scale::new(7.5, 2.5);

    /// A scale is found by everything its numbers depend on, and by nothing
    /// less: another version, framework, model, backend or reference has none.
    #[tokio::test]
    async fn a_scale_is_found_by_its_whole_identity() {
        let scales = Scales::in_memory();
        assert_eq!(scales.get(&identity()), None);
        scales.put(identity(), SCALE, 900).await;
        assert_eq!(scales.get(&identity()), Some(SCALE));
        let others = [
            Identity {
                version: "1.0.1".to_string(),
                ..identity()
            },
            Identity {
                framework: "cpu".to_string(),
                ..identity()
            },
            Identity {
                model: "asr-small".to_string(),
                ..identity()
            },
            Identity {
                source: "github.com/y/asr".to_string(),
                ..identity()
            },
            Identity {
                reference: "def456".to_string(),
                ..identity()
            },
        ];
        for other in others {
            assert_eq!(scales.get(&other), None, "{other:?}");
        }
    }

    /// A scale kept on disk is there for the next daemon, and the file holds
    /// numbers only.
    #[tokio::test]
    async fn a_kept_scale_outlives_the_daemon() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state").join(FILE);
        Scales::on_disk(path.clone())
            .put(identity(), SCALE, 900)
            .await;
        let next = Scales::on_disk(path.clone());
        assert_eq!(next.get(&identity()), Some(SCALE));
        let kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).expect("written")).expect("json");
        assert_eq!(
            kept,
            serde_json::json!({ "scales": [{
                "source": "github.com/x/asr",
                "version": "1.0.0",
                "model": "asr-large",
                "framework": "cuda",
                "reference": "abc123",
                "centre": 7.5,
                "spread": 2.5,
                "words": 900
            }]})
        );
    }

    /// A new version's scale replaces the old one's, which no load will use
    /// again. The same model on another framework keeps its own.
    #[tokio::test]
    async fn a_new_measurement_replaces_the_old_one() {
        let scales = Scales::in_memory();
        let cpu = Identity {
            framework: "cpu".to_string(),
            ..identity()
        };
        let newer = Identity {
            version: "2.0.0".to_string(),
            ..identity()
        };
        scales.put(identity(), SCALE, 900).await;
        scales.put(cpu.clone(), SCALE, 900).await;
        scales.put(newer.clone(), Scale::new(6.0, 3.0), 800).await;
        assert_eq!(scales.get(&identity()), None);
        assert_eq!(scales.get(&newer), Some(Scale::new(6.0, 3.0)));
        assert_eq!(scales.get(&cpu), Some(SCALE));
        let any = |version| {
            scales.measured_on_any_framework("github.com/x/asr", version, "asr-large", "abc123")
        };
        assert!(any("1.0.0"), "the CPU one is still there");
        assert!(any("2.0.0"));
        assert!(!any("3.0.0"));
    }

    /// A file that cannot be read holds no scales: those models are measured
    /// again, and the next scale kept writes the file anew.
    #[tokio::test]
    async fn an_unreadable_file_holds_no_scales() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(FILE);
        std::fs::write(&path, "not json").expect("write");
        let scales = Scales::on_disk(path.clone());
        assert_eq!(scales.get(&identity()), None);
        scales.put(identity(), SCALE, 900).await;
        assert_eq!(Scales::on_disk(path).get(&identity()), Some(SCALE));
    }
}
