// SPDX-License-Identifier: GPL-3.0-only
//! Why each stage's last load failed, for as long as that says something of
//! the stage.
//!
//! A failed load leaves its model selected, so the next request tries it
//! again, and the stage reads as `idle` just as after an idle unload. The
//! failure is kept beside that, for a client to say the model failed: in the
//! `ready` event the load ends with, and in the stage's model slot, which a
//! client opened later reads.
//!
//! One rule for every stage of both features: a failure is the stage's until
//! its next load starts, its selection changes, or it is unloaded.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use super_engine_daemon::stage::{ModelId, StageEvent};
use super_voice_shared::models::protocol::LoadFailure;

/// One feature's failed loads, by stage number.
#[derive(Default)]
pub(crate) struct LoadFailures(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// The model that failed in each stage, and why.
    failed: BTreeMap<u32, (ModelId, String)>,
    /// The stages whose load the user cancelled, until it ends.
    cancelled: BTreeSet<u32>,
}

impl LoadFailures {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take in what `stage` is about to tell its clients, and return the
    /// failure to tell with it: that of a load that just failed.
    pub(crate) fn heard(&self, stage: u32, event: &StageEvent<'_>) -> Option<LoadFailure> {
        let mut known = self.known();
        match event {
            StageEvent::LoadFailed { model, error, .. } => {
                if known.cancelled.remove(&stage) {
                    return None;
                }
                known
                    .failed
                    .insert(stage, ((*model).clone(), (*error).to_string()));
                Some(failure(model, error))
            }
            StageEvent::Loading { .. }
            | StageEvent::LoadingOnDevice { .. }
            | StageEvent::Loaded { .. }
            | StageEvent::DeviceSwitched { .. }
            | StageEvent::Unloaded { .. } => {
                known.failed.remove(&stage);
                known.cancelled.remove(&stage);
                None
            }
            // A load follows, and says how it ended.
            StageEvent::SwitchingDevice { .. } | StageEvent::DeviceSwitchFailed { .. } => None,
        }
    }

    /// The user cancelled `stage`'s load, which now ends as a failed one
    /// does. It is not one: nothing went wrong.
    pub(crate) fn cancelled(&self, stage: u32) {
        self.known().cancelled.insert(stage);
    }

    /// Why `stage`'s last load failed, when it was of `model` of `source`,
    /// the ones the stage is pointed at now.
    pub(crate) fn of(&self, stage: u32, model: &str, source: &str) -> Option<LoadFailure> {
        let known = self.known();
        let (failed, error) = known.failed.get(&stage)?;
        (failed.name == model && failed.source == source).then(|| failure(failed, error))
    }
}

fn failure(model: &ModelId, error: &str) -> LoadFailure {
    LoadFailure {
        model: model.name.clone(),
        error: error.to_string(),
    }
}

#[cfg(test)]
#[path = "load_failures_tests.rs"]
mod tests;
