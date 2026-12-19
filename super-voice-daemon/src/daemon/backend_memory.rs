// SPDX-License-Identifier: GPL-3.0-only
//! How much memory each loaded local backend is using, on the GPU and in RAM,
//! for the `backend_memory` event.
//!
//! The system is asked about each backend's own process: at once when the
//! first client subscribes and after every load and unload, and every
//! [`ASK_EVERY`] while a local model is loaded and someone subscribes. With
//! no subscriber, or nothing loaded, nothing is asked and no timer runs.
//!
//! An event is published only when it would change what a client shows: an
//! amount to a tenth of a GiB, a model come or gone, or an amount that became
//! known or unknown.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super_engine_daemon::events::{EventSource, TopicReceiver};
use super_engine_daemon::model_slot::ModelSlot;
use super_engine_daemon::stage::{ModelId, StageModel};
use super_voice_shared::models::backend_memory::{
    Amount, BackendMemory, BackendMemoryEvent, TOPIC,
};
use tokio::sync::Notify;
use tokio::sync::broadcast::error::RecvError;

use crate::daemon::events::{AnyReceiver, EventBus, Topic};

/// How often the system is asked while a model is loaded and someone
/// subscribes.
pub(crate) const ASK_EVERY: Duration = Duration::from_secs(5);

/// What a stage's slot holds, for what its backend uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Held {
    /// No model, or an online one, which uses no memory here.
    Nothing,
    /// The slot is taken by a request running on the model, or by a load or
    /// an unload. It says nothing until that ends.
    InUse,
    /// A local model, and its backend's process while that runs.
    Local { model: ModelId, pid: Option<u32> },
}

/// A pipeline stage, as this module sees it.
pub(crate) trait LocalStage: Send + Sync {
    /// Its feature (`stt`, `tts`) and its number within it.
    fn place(&self) -> (&'static str, u32);
    /// What it holds now.
    fn held(&self) -> Held;
}

/// What `slot` holds. `process` gives a local model's process, or `None` for
/// an online model.
pub(crate) fn held<M: StageModel>(
    slot: &ModelSlot<M>,
    process: impl FnOnce(&M) -> Option<Option<u32>>,
) -> Held {
    let Ok(slot) = slot.try_read() else {
        return Held::InUse;
    };
    match slot.as_ref().and_then(|m| Some((m.id(), process(m)?))) {
        Some((model, pid)) => Held::Local { model, pid },
        None => Held::Nothing,
    }
}

/// What a process holds, each `None` when the system can't say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Used {
    /// On the GPU, in bytes.
    pub gpu: Option<u64>,
    /// In RAM, in bytes, for itself.
    pub ram: Option<u64>,
}

/// What process `pid` holds. It blocks for a moment.
pub(crate) fn memory_of(pid: u32) -> Used {
    Used {
        gpu: gpu_probe::process_gpu_memory(pid).total_bytes(),
        ram: gpu_probe::process_ram(pid),
    }
}

/// What each loaded backend uses, and when to ask again.
#[derive(Default)]
pub(crate) struct BackendMemoryWatch {
    /// Signalled when something changed: see [`Self::ask`].
    changed: Notify,
    /// What subscribers were last told. `None` while there are none, so the
    /// first one is told what is true then.
    told: Mutex<Option<BackendMemoryEvent>>,
}

impl BackendMemoryWatch {
    /// Ask again now: a model was loaded or unloaded, or a client came or
    /// went.
    pub(crate) fn ask(&self) {
        self.changed.notify_one();
    }

    /// Watch `stages` until `shutdown` completes, asking `probe` what a
    /// process holds and publishing on `events`.
    pub(crate) fn spawn(
        self: &Arc<Self>,
        events: Arc<EventBus>,
        stages: Vec<Box<dyn LocalStage>>,
        probe: impl Fn(u32) -> Used + Clone + Send + Sync + 'static,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) {
        let watch = Arc::clone(self);
        tokio::spawn(async move {
            tokio::pin!(shutdown);
            let mut ask_again = false;
            loop {
                tokio::select! {
                    biased;
                    () = &mut shutdown => return,
                    () = watch.changed.notified() => {}
                    () = tokio::time::sleep(ASK_EVERY), if ask_again => {}
                }
                ask_again = watch.look(&events, &stages, &probe).await;
            }
        });
    }

    /// Ask about every stage's backend and tell subscribers what changed.
    /// Whether to ask again in [`ASK_EVERY`].
    async fn look(
        &self,
        events: &EventBus,
        stages: &[Box<dyn LocalStage>],
        probe: &(impl Fn(u32) -> Used + Clone + Send + Sync + 'static),
    ) -> bool {
        let before = {
            let mut told = self.told();
            if !events.has_backend_memory_subscriber() {
                *told = None;
                return false;
            }
            told.clone()
        };
        let mut ask_again = false;
        let mut backends = Vec::new();
        for stage in stages {
            match stage.held() {
                Held::Nothing => {}
                Held::InUse => {
                    ask_again = true;
                    backends.extend(last_told(before.as_ref(), stage.place()));
                }
                Held::Local { model, pid } => {
                    ask_again |= pid.is_some();
                    let used = match pid {
                        Some(pid) => used_by(stage.as_ref(), pid, probe.clone()).await,
                        None => Used::default(),
                    };
                    let (feature, number) = stage.place();
                    backends.push(BackendMemory {
                        feature: feature.to_string(),
                        stage: number,
                        source: model.source,
                        model: model.name,
                        gpu_bytes: used.gpu,
                        ram_bytes: used.ram,
                    });
                }
            }
        }
        let now = BackendMemoryEvent { backends };
        if before.is_none_or(|before| !read_the_same(&before, &now)) {
            // Kept and published under one lock, so a client subscribing
            // meanwhile gets it one way or the other, and once.
            let mut told = self.told();
            *told = Some(now.clone());
            events.publish_backend_memory(now);
        }
        ask_again
    }

    fn told(&self) -> MutexGuard<'_, Option<BackendMemoryEvent>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What process `pid`, `stage`'s backend, holds. Unknown when the backend has
/// exited: the system says 0 of a process that is gone.
async fn used_by(
    stage: &dyn LocalStage,
    pid: u32,
    probe: impl Fn(u32) -> Used + Send + 'static,
) -> Used {
    let used = tokio::task::spawn_blocking(move || probe(pid)).await;
    match stage.held() {
        Held::Local { pid: now, .. } if now != Some(pid) => Used::default(),
        _ => used.unwrap_or_default(),
    }
}

/// What subscribers were last told of the stage at `place`.
fn last_told(
    told: Option<&BackendMemoryEvent>,
    (feature, number): (&str, u32),
) -> Option<BackendMemory> {
    told?
        .backends
        .iter()
        .find(|b| b.feature == feature && b.stage == number)
        .cloned()
}

/// Whether a client would show `a` and `b` the same: the same models, and
/// amounts that read the same.
fn read_the_same(a: &BackendMemoryEvent, b: &BackendMemoryEvent) -> bool {
    let amount = |bytes: Option<u64>| bytes.map(Amount::of);
    a.backends.len() == b.backends.len()
        && a.backends.iter().zip(&b.backends).all(|(a, b)| {
            (&a.feature, a.stage, &a.source, &a.model) == (&b.feature, b.stage, &b.source, &b.model)
                && amount(a.gpu_bytes) == amount(b.gpu_bytes)
                && amount(a.ram_bytes) == amount(b.ram_bytes)
        })
}

/// What `GET /events` subscribes to: the bus, with the current
/// `backend_memory` for a new subscriber.
pub(crate) struct Subscriptions<'a> {
    bus: &'a EventBus,
    memory: &'a Arc<BackendMemoryWatch>,
}

impl<'a> Subscriptions<'a> {
    pub(crate) fn new(bus: &'a EventBus, memory: &'a Arc<BackendMemoryWatch>) -> Self {
        Self { bus, memory }
    }
}

impl EventSource for Subscriptions<'_> {
    type Topic = Topic;
    type Receiver = Subscription;

    fn subscribe(&self, topic: Topic) -> Subscription {
        if topic != Topic::BackendMemory {
            return Subscription {
                current: None,
                receiver: self.bus.subscribe(topic),
                _left: None,
            };
        }
        let told = self.memory.told();
        let subscription = Subscription {
            current: told.clone(),
            receiver: self.bus.subscribe(topic),
            _left: Some(Left(Arc::clone(self.memory))),
        };
        // The first one: nothing is known yet.
        if told.is_none() {
            self.memory.ask();
        }
        subscription
    }
}

/// A subscription to one topic, opening with the topic's current value where
/// it has one.
pub(crate) struct Subscription {
    /// What `backend_memory` subscribers were last told, until it is sent.
    current: Option<BackendMemoryEvent>,
    receiver: AnyReceiver,
    /// After `receiver`, since fields drop in order: the watch is told the
    /// client left once it no longer counts.
    _left: Option<Left>,
}

impl TopicReceiver for Subscription {
    async fn recv_json_str(&mut self) -> Result<(&'static str, String), RecvError> {
        if let Some(data) = self
            .current
            .take()
            .and_then(|current| serde_json::to_string(&current).ok())
        {
            return Ok((TOPIC, data));
        }
        self.receiver.recv_json_str().await
    }
}

/// Tells the watch a client left, so the last one stops the timer.
struct Left(Arc<BackendMemoryWatch>);

impl Drop for Left {
    fn drop(&mut self) {
        self.0.ask();
    }
}

#[cfg(test)]
#[path = "backend_memory_tests.rs"]
mod tests;
