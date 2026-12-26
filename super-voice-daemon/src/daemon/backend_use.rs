// SPDX-License-Identifier: GPL-3.0-only
//! Which backends are in use, and keeping one that is being uninstalled out
//! of use.
//!
//! A backend can be uninstalled while the daemon records or speaks, unless
//! what is under way uses it:
//!
//! - A recording uses the transcription backend and the post-processor, from
//!   the moment it is asked for, its models loaded or not, until its words are
//!   out. A realtime session is part of its recording.
//! - Speech uses the synthesis backend: speech that plays, speech made for a
//!   client to keep, and speech that waits for its model, for a recording to
//!   end, or for its turn.
//!
//! A backend that serves several stages is in use while any of them is.
//!
//! Measuring a model's word confidence is not use, and neither is a
//! transcription of audio a client sent. Emptying the stage waits for the pass
//! either has under way, so the files go only once nothing runs from them.

use crate::daemon::device_management::PipelineStage;
use crate::daemon::types::SuperSTTDaemon;
use parking_lot::Mutex;
use super_engine_daemon::stage::{Stage, StageModel as _};

/// What is under way that uses a backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnderWay {
    Recording,
    Speech,
}

/// The backends being uninstalled, by source. No recording starts on one, and
/// no model of one loads.
#[derive(Debug, Default)]
pub(crate) struct Uninstalling(Mutex<Vec<String>>);

impl Uninstalling {
    /// Whether the backend `source` is being uninstalled.
    pub(crate) fn contains(&self, source: &str) -> bool {
        self.0.lock().iter().any(|leaving| leaving == source)
    }

    /// Mark the backend `source` until what this returns is dropped.
    fn mark(&self, source: &str) -> Leaving<'_> {
        self.0.lock().push(source.to_string());
        Leaving {
            uninstalling: self,
            source: source.to_string(),
        }
    }
}

/// A backend being uninstalled. See [`SuperSTTDaemon::begin_uninstall`].
#[derive(Debug)]
#[must_use = "dropping it lets the backend be used again"]
pub(crate) struct Leaving<'a> {
    uninstalling: &'a Uninstalling,
    source: String,
}

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        let mut leaving = self.uninstalling.0.lock();
        if let Some(at) = leaving.iter().position(|source| *source == self.source) {
            leaving.swap_remove(at);
        }
    }
}

impl SuperSTTDaemon {
    /// Keep the backend `source` out of use, to uninstall it: until what this
    /// returns is dropped, no recording starts on it and no model of it loads.
    ///
    /// # Errors
    /// What is under way that uses it.
    pub(crate) async fn begin_uninstall(&self, source: &str) -> Result<Leaving<'_>, UnderWay> {
        // Before it is marked, so a refusal never stands in the way of the
        // recording it is refused for.
        if let Some(under_way) = self.uses_backend(source).await {
            return Err(under_way);
        }
        let leaving = self.uninstalling.mark(source);
        // And after: a recording may have started in between. It takes the
        // microphone first and looks for the mark second, so of the two, one
        // always sees the other.
        match self.uses_backend(source).await {
            Some(under_way) => Err(under_way),
            None => Ok(leaving),
        }
    }

    /// What is under way that uses the backend `source`, if anything is.
    async fn uses_backend(&self, source: &str) -> Option<UnderWay> {
        if self.recording.is_busy() {
            for stage in PipelineStage::ALL {
                if runs(&self.stage(stage), source).await {
                    return Some(UnderWay::Recording);
                }
            }
        }
        if self.tts.speech_under_way() && runs(&self.tts.stage(), source).await {
            return Some(UnderWay::Speech);
        }
        None
    }

    /// Whether the transcription stage runs a backend being uninstalled.
    pub(in crate::daemon) async fn transcription_is_leaving(&self) -> bool {
        let leaving = self.uninstalling.0.lock().clone();
        for source in leaving {
            if runs(&self.stage(PipelineStage::Transcription), &source).await {
                return true;
            }
        }
        false
    }
}

/// Whether `stage` runs a model of the backend `source`: the one selected,
/// which it loads when it holds none, or the one it holds. They differ while a
/// switch is under way, and both are then in use.
///
/// Reading what the stage holds waits for a pass running on it, so the
/// selection, which is nearly always the answer, is read first.
async fn runs(stage: &impl Stage, source: &str) -> bool {
    if stage
        .selected()
        .await
        .is_ok_and(|model| model.source == source)
    {
        return true;
    }
    stage
        .slot()
        .read()
        .await
        .as_ref()
        .is_some_and(|model| model.id().source == source)
}
