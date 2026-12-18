// SPDX-License-Identifier: GPL-3.0-only
//! The desktop notification that says a feature is ready: "Speech to text is
//! ready", "Text to speech is ready".
//!
//! It answers one wait: the daemon started, or the user loaded a model or
//! changed where it runs, and the whole feature can be used again. So it is
//! sent once per feature, when every stage the user selected is up, however
//! short the wait was. Loads nobody waits for are not told: a model waking
//! up, or one loaded again because an option or a key changed. Neither is a
//! request that loads nothing, such as for the model already up.
//!
//! [`ReadyNotices`] keeps a feature's wait, from two sources:
//!
//! - The loads the user asked for go through [`wait_for`], which knows how
//!   each ended.
//! - Every stage's events go through [`heard`], so a load nobody asked for
//!   still holds the notice back while it runs.
//!
//! When nothing is left to wait for, the stages themselves are asked
//! ([`Feature::running`]) before anything is said: what was in memory a
//! moment ago may be gone.
//!
//! It is only ever a desktop notification, whatever the failure notices'
//! method is, and nothing here reads that setting. Where none can be shown,
//! a debug line says so.

use crate::config::DaemonConfig;
use crate::output::notice::sanitize;
use crate::output::notification::Notifier;
use log::{debug, info};
use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use super_engine_daemon::stage::{DeviceSwitch, Load, Stage, StageEvent, StageModel};

/// One of Super Voice's features, as its notice names it.
pub(crate) trait Feature: Clone + Send + Sync + 'static {
    /// The notification's title.
    const READY: &'static str;

    /// The feature's wait, and where its notices go.
    fn ready_notices(&self) -> &ReadyNotices;

    /// The daemon's config.
    fn daemon_config(&self) -> &Arc<tokio::sync::RwLock<DaemonConfig>>;

    /// The models in memory, the main one first, when every stage the user
    /// selected is up. Empty when any is not.
    ///
    /// A stage asleep while idle is as good as up: the next use wakes it, and
    /// clients are told it is ready. One that failed to load is not.
    fn running(&self) -> impl Future<Output = Vec<Running>> + Send;
}

/// A model in memory, and the framework it runs on (`cpu`, `vulkan`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Running {
    model: String,
    device: String,
}

impl Running {
    /// The model in `stage`, when it is the one the stage is set to run.
    pub(crate) async fn in_stage<S: Stage>(stage: &S) -> Option<Self> {
        let selected = stage.selected().await.ok()?;
        let slot = stage.slot().read().await;
        let model = slot.as_ref().filter(|model| model.id() == selected)?;
        Some(Self {
            device: model.device(),
            model: selected.name,
        })
    }

    /// The model's name. A backend names its models, so it is made safe to
    /// show as a backend's failures are.
    fn name(&self) -> String {
        sanitize(&self.model)
    }

    fn device_name(&self) -> Option<&str> {
        device_name(&self.device)
    }
}

/// The notification's body: each model and where it runs, said once when that
/// is the same for all of them.
fn body(running: &[Running]) -> String {
    let device = running.first().and_then(Running::device_name);
    if running.iter().all(|model| model.device_name() == device) {
        let names: Vec<String> = running.iter().map(Running::name).collect();
        let names = names.join(" and ");
        return match device {
            Some(device) => format!("{names} on {device}"),
            None => format!("{names}, online"),
        };
    }
    let each: Vec<String> = running
        .iter()
        .map(|model| match model.device_name() {
            Some(device) => format!("{} on {device}", model.name()),
            None => format!("{} online", model.name()),
        })
        .collect();
    each.join(", ")
}

/// A framework as people name it, or `None` for a model that runs online.
fn device_name(device: &str) -> Option<&str> {
    Some(match device {
        "remote" => return None,
        "cpu" => "CPU",
        "cuda" => "CUDA",
        "rocm" => "ROCm",
        "metal" => "Metal",
        "vulkan" => "Vulkan",
        other => other,
    })
}

/// One feature's wait for its models, and the notifier its notices go
/// through.
///
/// The notifier is its own, not the failures': a notification replaces the
/// last one its notifier sent, and the two features are often ready moments
/// apart.
pub struct ReadyNotices {
    wait: Mutex<Wait>,
    notifier: tokio::sync::Mutex<Notifier>,
}

#[derive(Default)]
struct Wait {
    /// Counts the loads asked for and the unloads: a notice whose turn comes
    /// after a newer one is not sent.
    changes: u64,
    /// The loads the user asked for, oldest first, until the feature has
    /// nothing left to wait for. A stage is waited for by its newest one.
    asked: Vec<Asked>,
    /// The stages loading a model now, whoever asked.
    loading: BTreeSet<u32>,
    /// The stages whose model was unloaded for being idle.
    asleep: BTreeSet<u32>,
    /// How many unloads the user asked for are under way.
    unloading: usize,
}

struct Asked {
    id: u64,
    stage: u32,
    /// The stage loaded a model since, whoever's load it was.
    loaded: bool,
    /// The load ended with the model up.
    up: bool,
}

/// A wait that ended with the feature ready: [`Wait::changes`] as it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Over {
    changes: u64,
}

/// A load the user asked for. See [`ReadyNotices::ask`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ask {
    stage: u32,
    id: u64,
}

impl ReadyNotices {
    #[must_use]
    pub fn new(notifier: Notifier) -> Self {
        Self {
            wait: Mutex::default(),
            notifier: tokio::sync::Mutex::new(notifier),
        }
    }

    /// Send through `notifier` from now on. For tests.
    #[cfg(test)]
    pub(crate) async fn send_through(&self, notifier: Notifier) {
        *self.notifier.lock().await = notifier;
    }

    fn wait(&self) -> MutexGuard<'_, Wait> {
        self.wait.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user asked `stage` for a load now. It takes the place of one they
    /// asked of it before, unless it turns out to load nothing.
    pub(crate) fn ask(&self, stage: u32) -> Ask {
        let mut wait = self.wait();
        wait.changes += 1;
        let id = wait.changes;
        wait.asked.push(Asked {
            id,
            stage,
            loaded: false,
            up: false,
        });
        Ask { stage, id }
    }

    /// The load `ask` is for ended this way.
    fn ended(&self, ask: Ask, end: End) -> Option<Over> {
        let mut wait = self.wait();
        // Not there: the user unloaded the stage, or a newer load of it ended.
        let at = wait.asked.iter().position(|asked| asked.id == ask.id)?;
        let newest = !wait.asked[at + 1..]
            .iter()
            .any(|asked| asked.stage == ask.stage);
        // Nothing to load because another load brought the model up meanwhile,
        // such as a dictation's right after a start.
        let end = match end {
            End::Nothing if wait.asked[at].loaded => End::Up,
            end => end,
        };
        match end {
            End::Up => {
                wait.asked[at].up = true;
                if newest {
                    wait.asked
                        .retain(|asked| asked.stage != ask.stage || asked.id == ask.id);
                }
            }
            End::Failed if newest => {
                wait.forget(ask.stage);
                // With no other load under way, the feature is not ready, and
                // the wait ends with nothing to say.
                if wait.asked.iter().all(|asked| asked.up) {
                    wait.asked.clear();
                }
            }
            End::Nothing | End::Failed => {
                wait.asked.remove(at);
            }
        }
        wait.over()
    }

    /// Whether `stage`'s model was unloaded for being idle, so its next use
    /// loads it.
    pub(crate) fn is_asleep(&self, stage: u32) -> bool {
        self.wait().asleep.contains(&stage)
    }
}

impl Wait {
    /// The user no longer waits for `stage`.
    fn forget(&mut self, stage: u32) {
        self.asked.retain(|asked| asked.stage != stage);
    }

    /// End the wait when nothing is left to wait for.
    fn over(&mut self) -> Option<Over> {
        if self.unloading > 0
            || !self.loading.is_empty()
            || self.asked.is_empty()
            || self.asked.iter().any(|asked| !asked.up)
        {
            return None;
        }
        self.asked.clear();
        Some(Over {
            changes: self.changes,
        })
    }
}

/// What a load came to, as the notices see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// It loaded the model.
    Up,
    /// There was nothing to load, so nothing changed.
    Nothing,
    /// It didn't load the model: it failed, was stopped, or was replaced.
    Failed,
}

/// A load's answer.
pub(crate) trait LoadEnd: Send + 'static {
    /// The answer when the daemon shut down under the load.
    const CANCELLED: Self;

    fn end(&self) -> End;
}

impl LoadEnd for Load {
    const CANCELLED: Self = Self::Cancelled;

    fn end(&self) -> End {
        match self {
            Self::Loaded { .. } => End::Up,
            Self::Unchanged => End::Nothing,
            Self::Superseded | Self::Cancelled | Self::Failed { .. } => End::Failed,
        }
    }
}

impl LoadEnd for DeviceSwitch {
    const CANCELLED: Self = Self::Cancelled;

    /// A switch that failed and went back is a failure, and one that only
    /// recorded the choice loaded nothing.
    fn end(&self) -> End {
        match self {
            Self::Switched { .. } => End::Up,
            Self::Recorded => End::Nothing,
            Self::Superseded | Self::Cancelled | Self::Recovered { .. } | Self::Failed { .. } => {
                End::Failed
            }
        }
    }
}

/// Run `load`, which the user just asked of `stage`, and say `feature` is
/// ready when it was the last thing to wait for.
pub(crate) async fn wait_for<F: Feature, L: LoadEnd>(
    feature: &F,
    stage: u32,
    load: impl Future<Output = L> + Send + 'static,
) -> L {
    let ask = feature.ready_notices().ask(stage);
    finish(feature, ask, load).await
}

/// [`wait_for`], for a load asked for already: a start asks every stage for
/// its model before the first load begins.
///
/// Its own task, as the load itself is: a client that gives up on its request
/// doesn't stop the load, so it must not lose the notice either.
pub(crate) async fn finish<F: Feature, L: LoadEnd>(
    feature: &F,
    ask: Ask,
    load: impl Future<Output = L> + Send + 'static,
) -> L {
    let task = tokio::spawn({
        let feature = feature.clone();
        async move {
            let end = load.await;
            say(&feature, feature.ready_notices().ended(ask, end.end()));
            end
        }
    });
    match task.await {
        Ok(end) => end,
        Err(e) if e.is_panic() => {
            let _ = feature.ready_notices().ended(ask, End::Failed);
            std::panic::resume_unwind(e.into_panic())
        }
        Err(_) => L::CANCELLED,
    }
}

/// Take in what `stage` tells its clients, whoever asked for the load.
pub(crate) fn heard<F: Feature>(feature: &F, stage: u32, event: &StageEvent<'_>) {
    let over = {
        let mut wait = feature.ready_notices().wait();
        match event {
            StageEvent::Loading { .. } | StageEvent::LoadingOnDevice { .. } => {
                wait.asleep.remove(&stage);
                wait.loading.insert(stage);
                None
            }
            StageEvent::Loaded { .. } | StageEvent::DeviceSwitched { .. } => {
                for asked in wait.asked.iter_mut().filter(|asked| asked.stage == stage) {
                    asked.loaded = true;
                }
                wait.loading.remove(&stage);
                wait.over()
            }
            StageEvent::LoadFailed { .. } => {
                wait.loading.remove(&stage);
                wait.over()
            }
            StageEvent::Unloaded { loads_on_demand } => {
                if *loads_on_demand {
                    wait.asleep.insert(stage);
                } else {
                    wait.asleep.remove(&stage);
                }
                None
            }
            // A switch can still give up here, and a failed one goes on to
            // load the model where it was.
            StageEvent::SwitchingDevice { .. } | StageEvent::DeviceSwitchFailed { .. } => None,
        }
    };
    say(feature, over);
}

/// The user asked to unload `stage`'s model: a load of it under way ends with
/// nothing to say. Hold what this returns until the stage is off, so a notice
/// for the rest of the feature doesn't find it half done.
#[must_use = "dropping it says the unload is done"]
pub(crate) fn unloading<F: Feature>(feature: &F, stage: u32) -> Unloading<F> {
    let mut wait = feature.ready_notices().wait();
    wait.changes += 1;
    wait.forget(stage);
    wait.unloading += 1;
    drop(wait);
    Unloading(feature.clone())
}

/// An unload under way. See [`unloading`].
pub(crate) struct Unloading<F: Feature>(F);

impl<F: Feature> Drop for Unloading<F> {
    fn drop(&mut self) {
        let over = {
            let mut wait = self.0.ready_notices().wait();
            wait.unloading -= 1;
            wait.over()
        };
        say(&self.0, over);
    }
}

/// Say `feature` is ready when its wait is over, in the background.
fn say<F: Feature>(feature: &F, over: Option<Over>) {
    let Some(over) = over else {
        return;
    };
    // None only as the daemon exits.
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let feature = feature.clone();
    runtime.spawn(async move { notify(&feature, over).await });
}

async fn notify<F: Feature>(feature: &F, over: Over) {
    if !feature.daemon_config().read().await.ready_notifications {
        return;
    }
    let running = feature.running().await;
    if running.is_empty() {
        debug!("Not saying \"{}\": a selected model is not up", F::READY);
        return;
    }
    let notices = feature.ready_notices();
    let mut notifier = notices.notifier.lock().await;
    if notices.wait().changes != over.changes {
        debug!(
            "Not saying \"{}\": the user changed a model since",
            F::READY
        );
        return;
    }
    let body = body(&running);
    match notifier.send(F::READY, &body).await {
        Ok(()) => info!("Said \"{}\": {body}", F::READY),
        Err(e) => debug!("Could not show \"{}\" ({body}): {e:#}", F::READY),
    }
}

#[cfg(test)]
#[path = "ready_notices_tests.rs"]
pub(crate) mod tests;
