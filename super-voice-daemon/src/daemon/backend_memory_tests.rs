// SPDX-License-Identifier: GPL-3.0-only
//! When the system is asked what each backend uses, and what subscribers are
//! told. The stages and the probe are fakes, and time is paused.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use super_engine_daemon::events::{EventSource as _, TopicReceiver as _};
use super_engine_daemon::stage::ModelId;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

use super::{ASK_EVERY, BackendMemoryWatch, Held, LocalStage, Subscriptions, Used};
use crate::daemon::events::{EventBus, Topic};

const GIB: u64 = 1 << 30;

/// Long enough for the watch to act on what it was told, and far shorter
/// than [`ASK_EVERY`].
const SOON: Duration = Duration::from_millis(100);

/// A stage whose slot a test sets.
#[derive(Clone)]
struct FakeStage {
    feature: &'static str,
    number: u32,
    held: Arc<Mutex<Held>>,
}

impl LocalStage for FakeStage {
    fn place(&self) -> (&'static str, u32) {
        (self.feature, self.number)
    }

    fn held(&self) -> Held {
        self.held.lock().unwrap().clone()
    }
}

/// What each process uses, and how often that was asked.
#[derive(Clone, Default)]
struct FakeProbe {
    used: Arc<Mutex<HashMap<u32, Used>>>,
    asked: Arc<AtomicUsize>,
}

struct Rig {
    events: Arc<EventBus>,
    watch: Arc<BackendMemoryWatch>,
    transcription: FakeStage,
    synthesis: FakeStage,
    probe: FakeProbe,
    stop: Option<oneshot::Sender<()>>,
}

/// A local model called `name`, served by process `pid`.
fn local(name: &str, pid: Option<u32>) -> Held {
    Held::Local {
        model: ModelId::new(name, format!("github.com/example/{name}")),
        pid,
    }
}

impl Rig {
    /// A running watch over a transcription and a synthesis stage, both
    /// empty.
    fn new() -> Self {
        let stage = |feature| FakeStage {
            feature,
            number: 1,
            held: Arc::new(Mutex::new(Held::Nothing)),
        };
        let (transcription, synthesis) = (stage("stt"), stage("tts"));
        let events = Arc::new(EventBus::new());
        let watch = Arc::new(BackendMemoryWatch::default());
        let probe = FakeProbe::default();
        let (stop, stopped) = oneshot::channel::<()>();
        watch.spawn(
            Arc::clone(&events),
            vec![Box::new(transcription.clone()), Box::new(synthesis.clone())],
            {
                let probe = probe.clone();
                move |pid| {
                    probe.asked.fetch_add(1, Ordering::SeqCst);
                    probe
                        .used
                        .lock()
                        .unwrap()
                        .get(&pid)
                        .copied()
                        .unwrap_or_default()
                }
            },
            async move {
                let _ = stopped.await;
            },
        );
        Self {
            events,
            watch,
            transcription,
            synthesis,
            probe,
            stop: Some(stop),
        }
    }

    /// Put `held` in `stage`'s slot and say so, as a load or an unload does.
    fn set(&self, stage: &FakeStage, held: Held) {
        *stage.held.lock().unwrap() = held;
        self.watch.ask();
    }

    /// Have process `pid` use `gpu` bytes on the GPU, or be unknown. Its RAM
    /// is unknown.
    fn uses(&self, pid: u32, gpu: Option<u64>) {
        self.uses_both(pid, gpu, None);
    }

    /// Have process `pid` use `gpu` bytes on the GPU and `ram` in RAM.
    fn uses_both(&self, pid: u32, gpu: Option<u64>, ram: Option<u64>) {
        self.probe
            .used
            .lock()
            .unwrap()
            .insert(pid, Used { gpu, ram });
    }

    fn subscribe(&self) -> super::Subscription {
        Subscriptions::new(&self.events, &self.watch).subscribe(Topic::BackendMemory)
    }

    fn asked(&self) -> usize {
        self.probe.asked.load(Ordering::SeqCst)
    }
}

/// The next event, which must come well before the next tick.
async fn told(subscription: &mut super::Subscription) -> Value {
    let (name, data) = timeout(SOON, subscription.recv_json_str())
        .await
        .expect("an event comes at once")
        .expect("the bus is open");
    assert_eq!(name, "backend_memory");
    serde_json::from_str::<Value>(&data).unwrap()["backends"].clone()
}

/// The bytes of the one backend in the next event.
async fn told_bytes(subscription: &mut super::Subscription) -> Option<u64> {
    let backends = told(subscription).await;
    assert_eq!(backends.as_array().unwrap().len(), 1, "{backends}");
    backends[0]["gpu_bytes"].as_u64()
}

/// Nothing is told for `for_how_long`.
async fn nothing_told(subscription: &mut super::Subscription, for_how_long: Duration) {
    if let Ok(event) = timeout(for_how_long, subscription.recv_json_str()).await {
        panic!("told {event:?}");
    }
}

/// Nobody is asking, so the system isn't asked either, however long a model
/// stays loaded.
#[tokio::test(start_paused = true)]
async fn nothing_is_asked_without_a_subscriber() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    sleep(ASK_EVERY * 10).await;
    assert_eq!(rig.asked(), 0);
}

/// A subscriber is told what is true now, at once, on both features.
#[tokio::test(start_paused = true)]
async fn the_first_subscriber_is_told_at_once() {
    let rig = Rig::new();
    rig.uses(7, Some(6 * GIB));
    rig.uses(8, None);
    rig.set(&rig.transcription, local("whisper", Some(7)));
    rig.set(&rig.synthesis, local("qwen", Some(8)));
    sleep(SOON).await;

    assert_eq!(
        told(&mut rig.subscribe()).await,
        json!([
            {
                "feature": "stt",
                "stage": 1,
                "source": "github.com/example/whisper",
                "model": "whisper",
                "gpu_bytes": 6 * GIB,
            },
            // Unknown: the bytes are absent.
            {
                "feature": "tts",
                "stage": 1,
                "source": "github.com/example/qwen",
                "model": "qwen",
            },
        ])
    );
}

/// With nothing loaded a subscriber is told that, and no timer runs.
#[tokio::test(start_paused = true)]
async fn nothing_loaded_is_said_once_and_asks_nothing() {
    let rig = Rig::new();
    let mut subscription = rig.subscribe();
    assert_eq!(told(&mut subscription).await, json!([]));
    nothing_told(&mut subscription, ASK_EVERY * 10).await;
    assert_eq!(rig.asked(), 0);
}

/// A later subscriber is told at once too, from what is known, and the first
/// isn't told again.
#[tokio::test(start_paused = true)]
async fn a_later_subscriber_is_told_at_once() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut first = rig.subscribe();
    assert_eq!(told_bytes(&mut first).await, Some(GIB));
    let asked = rig.asked();

    let mut second = rig.subscribe();
    assert_eq!(told_bytes(&mut second).await, Some(GIB));
    nothing_told(&mut first, SOON).await;
    assert_eq!(rig.asked(), asked, "the value was known");
}

/// While a model is loaded and someone listens, the system is asked every
/// five seconds, and a change is told.
#[tokio::test(start_paused = true)]
async fn a_loaded_model_is_asked_about_every_five_seconds() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;
    let asked = rig.asked();

    sleep(ASK_EVERY * 3 + SOON).await;
    assert_eq!(rig.asked(), asked + 3);

    rig.uses(7, Some(2 * GIB));
    // Until just before the fourth tick.
    nothing_told(&mut subscription, ASK_EVERY - SOON - SOON / 2).await;
    assert_eq!(told_bytes(&mut subscription).await, Some(2 * GIB));
}

/// Only a change of what is shown is told: a tenth of a GiB, or a value that
/// became unknown or known.
#[tokio::test(start_paused = true)]
async fn only_a_change_of_what_is_shown_is_told() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;

    // 1.0 GiB either way.
    rig.uses(7, Some(GIB + (10 << 20)));
    nothing_told(&mut subscription, ASK_EVERY * 2).await;

    let more = GIB + (200 << 20);
    for used in [Some(more), None, Some(0)] {
        rig.uses(7, used);
        sleep(ASK_EVERY).await;
        assert_eq!(told_bytes(&mut subscription).await, used);
    }
}

/// RAM is told beside the GPU's memory, each on its own: one can be unknown
/// while the other is known, and either changing is told.
#[tokio::test(start_paused = true)]
async fn ram_is_told_beside_the_gpu_s() {
    let rig = Rig::new();
    rig.uses_both(7, Some(0), Some(GIB));
    rig.set(&rig.synthesis, local("kokoro", Some(7)));
    let mut subscription = rig.subscribe();
    let first = told(&mut subscription).await;
    assert_eq!(first[0]["gpu_bytes"], 0);
    assert_eq!(first[0]["ram_bytes"], GIB);

    rig.uses_both(7, Some(0), Some(GIB + (10 << 20)));
    nothing_told(&mut subscription, ASK_EVERY * 2).await;

    rig.uses_both(7, None, Some(2 * GIB));
    sleep(ASK_EVERY).await;
    let then = told(&mut subscription).await;
    assert_eq!(then[0].get("gpu_bytes"), None);
    assert_eq!(then[0]["ram_bytes"], 2 * GIB);
}

/// A load and an unload are told at once, not at the next tick, and an
/// unload stops the timer.
#[tokio::test(start_paused = true)]
async fn a_load_and_an_unload_are_told_at_once() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.uses(8, Some(3 * GIB));
    let mut subscription = rig.subscribe();
    assert_eq!(told(&mut subscription).await, json!([]));

    rig.set(&rig.synthesis, local("qwen", Some(8)));
    assert_eq!(told_bytes(&mut subscription).await, Some(3 * GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    assert_eq!(told(&mut subscription).await.as_array().unwrap().len(), 2);
    rig.set(&rig.synthesis, Held::Nothing);
    assert_eq!(told_bytes(&mut subscription).await, Some(GIB));
    rig.set(&rig.transcription, Held::Nothing);
    assert_eq!(told(&mut subscription).await, json!([]));

    let asked = rig.asked();
    nothing_told(&mut subscription, ASK_EVERY * 5).await;
    assert_eq!(rig.asked(), asked);
}

/// Another model in the same stage is told, even when it uses the same.
#[tokio::test(start_paused = true)]
async fn another_model_is_told_even_when_it_uses_the_same() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.uses(9, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;

    rig.set(&rig.transcription, local("parakeet", Some(9)));
    assert_eq!(told(&mut subscription).await[0]["model"], "parakeet");
}

/// The last client leaving stops the timer, and the next one is told what is
/// true then, not what was.
#[tokio::test(start_paused = true)]
async fn the_last_subscriber_leaving_stops_the_timer() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;
    drop(subscription);

    sleep(SOON).await;
    let asked = rig.asked();
    sleep(ASK_EVERY * 10).await;
    assert_eq!(rig.asked(), asked);

    rig.uses(7, Some(4 * GIB));
    assert_eq!(told_bytes(&mut rig.subscribe()).await, Some(4 * GIB));
}

/// A backend that died uses nothing, but its model is still the loaded one:
/// what it uses is unknown. The system says 0 of a process that is gone.
#[tokio::test(start_paused = true)]
async fn a_dead_backend_uses_an_unknown_amount() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;

    rig.uses(7, Some(0));
    *rig.transcription.held.lock().unwrap() = local("whisper", None);
    sleep(ASK_EVERY).await;
    assert_eq!(told_bytes(&mut subscription).await, None);
}

/// One that dies while the system is being asked is unknown too.
#[tokio::test(start_paused = true)]
async fn a_backend_that_dies_while_asked_about_is_unknown() {
    let events = Arc::new(EventBus::new());
    let watch = Arc::new(BackendMemoryWatch::default());
    let stage = FakeStage {
        feature: "stt",
        number: 1,
        held: Arc::new(Mutex::new(local("whisper", Some(7)))),
    };
    let held = Arc::clone(&stage.held);
    watch.spawn(
        Arc::clone(&events),
        vec![Box::new(stage)],
        move |_| {
            *held.lock().unwrap() = local("whisper", None);
            Used {
                gpu: Some(0),
                ram: Some(0),
            }
        },
        std::future::pending(),
    );
    let mut subscription = Subscriptions::new(&events, &watch).subscribe(Topic::BackendMemory);
    assert_eq!(told_bytes(&mut subscription).await, None);
}

/// A model busy with a request keeps what was last known of it: the slot
/// can't be read until the request ends.
#[tokio::test(start_paused = true)]
async fn a_model_in_use_keeps_its_value() {
    let rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;

    *rig.transcription.held.lock().unwrap() = Held::InUse;
    rig.uses(7, Some(2 * GIB));
    nothing_told(&mut subscription, ASK_EVERY * 3).await;

    // The request over, the next tick tells.
    *rig.transcription.held.lock().unwrap() = local("whisper", Some(7));
    sleep(ASK_EVERY).await;
    assert_eq!(told_bytes(&mut subscription).await, Some(2 * GIB));
}

/// The watch ends with the daemon.
#[tokio::test(start_paused = true)]
async fn the_watch_stops_at_shutdown() {
    let mut rig = Rig::new();
    rig.uses(7, Some(GIB));
    rig.set(&rig.transcription, local("whisper", Some(7)));
    let mut subscription = rig.subscribe();
    told(&mut subscription).await;

    let _ = rig.stop.take().unwrap().send(());
    sleep(SOON).await;
    let asked = rig.asked();
    sleep(ASK_EVERY * 5).await;
    assert_eq!(rig.asked(), asked);
}

/// The probe blocks for a moment, so it never runs on an async thread.
#[tokio::test(start_paused = true)]
async fn the_probe_runs_off_the_async_threads() {
    let here = std::thread::current().id();
    let elsewhere = Arc::new(AtomicBool::new(false));
    let events = Arc::new(EventBus::new());
    let watch = Arc::new(BackendMemoryWatch::default());
    watch.spawn(
        Arc::clone(&events),
        vec![Box::new(FakeStage {
            feature: "stt",
            number: 1,
            held: Arc::new(Mutex::new(local("whisper", Some(7)))),
        })],
        {
            let elsewhere = Arc::clone(&elsewhere);
            move |_| {
                elsewhere.store(std::thread::current().id() != here, Ordering::SeqCst);
                Used::default()
            }
        },
        std::future::pending(),
    );
    let mut subscription = Subscriptions::new(&events, &watch).subscribe(Topic::BackendMemory);
    told(&mut subscription).await;
    assert!(elsewhere.load(Ordering::SeqCst));
}

/// The other topics go through as they are.
#[tokio::test(start_paused = true)]
async fn another_topic_is_the_bus_s_own() {
    let rig = Rig::new();
    let mut subscription =
        Subscriptions::new(&rig.events, &rig.watch).subscribe(Topic::SpeakingState);
    nothing_told(&mut subscription, SOON).await;
    assert!(!rig.events.has_backend_memory_subscriber());
}
