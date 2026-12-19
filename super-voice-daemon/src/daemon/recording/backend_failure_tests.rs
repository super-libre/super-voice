// SPDX-License-Identifier: GPL-3.0-only
//! Takes whose subprocess backend gets stuck or exits: each must still end
//! with its words, and with the model free.
//!
//! The backend is the daemon's own [`SubprocessBackend`] over a [`Process`]
//! played here, so these run with no sandbox. One-shot requests go through a
//! real HTTP client and server, so a backend that hangs up fails them with
//! the error a real one gives.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use futures::channel::mpsc;
use futures::{SinkExt as _, StreamExt as _};
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper_util::rt::TokioIo;
use super_engine_daemon::realtime::WsFrame;
use super_engine_daemon::stage::ModelId;
use super_voice_registry_types::manifest::Device;
use tokio::sync::watch;

use super::Undecoded;
use super::realtime::tests::start_language::finished_take;
use crate::daemon::backend_memory::{Held, LocalStage as _};
use crate::daemon::device_management::PipelineStage;
use crate::daemon::test_fixtures::transcription_model;
use crate::daemon::types::{LoadedModel, SuperSTTDaemon, put_model, test_daemon};
use crate::stt_models::ModelDefinition;
use crate::stt_models::subprocess::{
    BackendProcess, Limits, SessionSink, SessionStream, SubprocessBackend,
};
use crate::stt_models::transcribe::{ModelInfoData, Transcribe};

/// What the backend makes of the take when its one-shot transcription works.
const WORDS: &str = "the words of the take";

/// Longer than any of these takes should need. Past it, the take hangs.
const HANG: Duration = Duration::from_secs(20);

const LIMITS: Limits = Limits {
    open: Duration::from_millis(100),
    idle: Duration::from_millis(100),
    exit_probe: Duration::from_millis(500),
    after_failed_session: Duration::from_millis(200),
};

/// What the backend does with a realtime session.
#[derive(Clone, Copy, PartialEq)]
enum Session {
    /// Takes the connection and never answers the upgrade.
    NeverOpens,
    /// Opens it, reads what it is sent, and never says a word.
    GoesSilent,
    /// Opens it, then closes it at the take's first frame.
    Closes,
}

/// What the backend does with a one-shot transcription.
#[derive(Clone, Copy)]
enum OneShot {
    Transcribes,
    /// Takes the request and never answers it.
    NeverAnswers,
    /// Answers that the transcription failed.
    Refuses,
    /// Hangs up without an answer, as a process that exits does.
    HangsUp,
}

/// A backend process: what it does, and whether it still runs.
#[derive(Clone)]
struct Process {
    session: Session,
    one_shot: OneShot,
    /// How long after its session closed the process exits, when it does.
    exits_after: Option<Duration>,
    /// How many pings it still hangs up on, its session closed and its
    /// listening socket not yet, before it exits.
    hangs_up_pings: Arc<AtomicUsize>,
    exited: Arc<watch::Sender<bool>>,
    /// The audio frames its session was sent.
    audio: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Process {
    fn new(session: Session, one_shot: OneShot) -> Self {
        Self {
            session,
            one_shot,
            exits_after: None,
            hangs_up_pings: Arc::default(),
            exited: Arc::new(watch::Sender::new(false)),
            audio: Arc::default(),
        }
    }

    /// One that exits `after` its session closes, and until then answers
    /// pings but no transcription.
    fn exiting(after: Duration) -> Self {
        Self {
            exits_after: Some(after),
            ..Self::new(Session::Closes, OneShot::HangsUp)
        }
    }

    fn has_exited(&self) -> bool {
        *self.exited.borrow()
    }

    /// The HTTP server's answer, or an error to hang up without one.
    async fn answer(
        &self,
        request: hyper::Request<Incoming>,
    ) -> Result<hyper::Response<Full<Bytes>>> {
        let answer = |status: u16, body: serde_json::Value| {
            Ok(hyper::Response::builder()
                .status(status)
                .body(Full::new(Bytes::from(body.to_string())))?)
        };
        if request.uri().path() == "/v1/ping" {
            let left = self.hangs_up_pings.load(Ordering::SeqCst);
            if left == 0 {
                return answer(200, serde_json::json!({}));
            }
            self.hangs_up_pings.store(left - 1, Ordering::SeqCst);
            if left == 1 {
                self.exited.send_replace(true);
            }
            anyhow::bail!("exiting");
        }
        request.into_body().collect().await?;
        match self.one_shot {
            OneShot::Transcribes => answer(200, serde_json::json!({ "transcription": WORDS })),
            OneShot::Refuses => answer(500, serde_json::json!({ "message": "no such language" })),
            OneShot::NeverAnswers => std::future::pending().await,
            OneShot::HangsUp => {
                if self.exits_after.is_some() {
                    self.exited.subscribe().wait_for(|exited| *exited).await?;
                }
                anyhow::bail!("hanging up")
            }
        }
    }
}

#[async_trait]
impl BackendProcess for Process {
    fn device(&self) -> String {
        "cpu".to_string()
    }

    /// The test's own, which it runs in.
    fn pid(&self) -> Option<u32> {
        (!self.has_exited()).then(std::process::id)
    }

    fn set_context_headers(&self, _headers: Vec<(String, String)>) {}

    async fn request(
        &self,
        method: &str,
        path: &str,
        _headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<(u16, Vec<u8>)> {
        if self.has_exited() {
            return Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused))
                .context("connect backend.sock");
        }
        let (ours, theirs) = tokio::io::duplex(64 * 1024);
        let process = self.clone();
        tokio::spawn(async move {
            let service = hyper::service::service_fn(|request| process.answer(request));
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(theirs), service)
                .await;
        });
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(ours)).await?;
        tokio::spawn(connection);
        let request = hyper::Request::builder()
            .method(method)
            .uri(path)
            .header("host", "backend.local")
            .body(Full::new(Bytes::from(body)))?;
        let response = sender.send_request(request).await?;
        let status = response.status().as_u16();
        let body = response.into_body().collect().await?.to_bytes().to_vec();
        Ok((status, body))
    }

    async fn open_session(
        &self,
        _path: &str,
        _headers: &[(String, String)],
    ) -> Result<(SessionSink, SessionStream)> {
        if self.session == Session::NeverOpens {
            std::future::pending::<()>().await;
        }
        let (to_backend, mut heard) = mpsc::unbounded::<WsFrame>();
        let (said, from_backend) = mpsc::unbounded::<Result<WsFrame>>();
        let process = self.clone();
        tokio::spawn(async move {
            let _said = said;
            let _ = heard.next().await;
            if process.session == Session::GoesSilent {
                while let Some(frame) = heard.next().await {
                    if let WsFrame::Binary(pcm) = frame {
                        process.audio.lock().unwrap().push(pcm);
                    }
                }
            } else if let Some(after) = process.exits_after {
                let exited = Arc::clone(&process.exited);
                tokio::spawn(async move {
                    tokio::time::sleep(after).await;
                    exited.send_replace(true);
                });
            }
        });
        Ok((
            Box::pin(to_backend.sink_map_err(anyhow::Error::from)),
            Box::pin(from_backend),
        ))
    }

    async fn shutdown(&mut self) {
        self.exited.send_replace(true);
    }
}

/// The model every take here runs on.
fn realtime_model() -> ModelDefinition {
    let mut model = transcription_model("github.com/x/local-realtime");
    model.supported_devices = vec![Device::Cpu];
    model.realtime = true;
    model
}

fn instance(process: &Process) -> Box<dyn Transcribe> {
    instance_with(process, LIMITS)
}

fn instance_with(process: &Process, limits: Limits) -> Box<dyn Transcribe> {
    let model = realtime_model();
    let info = ModelInfoData::new(
        model.name,
        model.source,
        model.is_multilingual,
        false,
        model.processing_interval,
    );
    Box::new(SubprocessBackend::over(
        Box::new(process.clone()),
        info,
        limits,
    ))
}

/// The model, loaded in `process`.
fn loaded(process: &Process) -> LoadedModel {
    LoadedModel {
        definition: realtime_model(),
        instance: instance(process),
    }
}

/// A daemon with the model loaded in `running`, and whose next loads of it
/// start `next`.
async fn daemon_with(running: &Process, next: &[Process]) -> SuperSTTDaemon {
    let daemon = test_daemon().await;
    let name = realtime_model().name;
    for process in next {
        let model = loaded(process);
        daemon.scripted_loads.push(&name, async move { Ok(model) });
    }
    put_model(&daemon.model, loaded(running)).await;
    daemon
}

/// How many of the loads a daemon was made with it has not run.
fn loads_left(daemon: &SuperSTTDaemon) -> usize {
    let name = realtime_model().name;
    std::iter::from_fn(|| daemon.scripted_loads.next(&name)).count()
}

/// [`take_of`] 0.1 s.
async fn take(daemon: &SuperSTTDaemon) -> std::result::Result<String, String> {
    take_of(daemon, vec![0.1; 1600]).await
}

/// Run one take of `audio` the way a recording does once its capture has ended:
/// its realtime session, then the one-shot transcription when that gave no
/// transcript. What it ends with, or why it has no text.
async fn take_of(daemon: &SuperSTTDaemon, audio: Vec<f32>) -> std::result::Result<String, String> {
    let load = daemon.load_for_recording().await.expect("a model");
    let session = finished_take().await;
    session.preview_buffer.lock().extend(&audio);
    let (sim, _screen) = crate::output::keyboard::Simulator::capture();
    let mut typer = crate::output::typer::Typer::new(sim);
    let transcript = async {
        let streamed = daemon
            .run_realtime_stream_loop(&session, &mut typer, false, None, None)
            .await;
        match streamed {
            Some(text) => Ok(text),
            None => {
                daemon
                    .transcribe_final_once_loaded(load, &audio, None, None)
                    .await
            }
        }
    };
    tokio::time::timeout(HANG, transcript)
        .await
        .expect("the take hangs")
        .map_err(|undecoded| match undecoded {
            Undecoded::NoModel(why) => format!("no model: {why}"),
            Undecoded::Failed(failure) => failure.detail(),
        })
}

/// The memory reading asks about the backend's own process, and about none
/// once that has exited.
#[tokio::test]
async fn the_memory_reading_follows_the_backends_process() {
    let running = Process::new(Session::Closes, OneShot::Transcribes);
    let daemon = daemon_with(&running, &[]).await;
    let stage = daemon.stage(PipelineStage::Transcription);
    let model = realtime_model();
    let held = |pid| Held::Local {
        model: ModelId::new(&model.name, &model.source),
        pid,
    };

    assert_eq!(stage.held(), held(Some(std::process::id())));
    running.exited.send_replace(true);
    assert_eq!(stage.held(), held(None));
}

/// A backend that takes the connection and never answers the upgrade does not
/// hold the take: its one-shot transcription gives the text.
#[tokio::test]
async fn a_session_that_never_opens_is_given_up_on() {
    let running = Process::new(Session::NeverOpens, OneShot::Transcribes);
    let daemon = daemon_with(&running, &[]).await;

    assert_eq!(take(&daemon).await.as_deref(), Ok(WORDS));
    assert!(!running.has_exited(), "a running backend was stopped");
}

/// A session that stops taking the audio does not hold the take past its
/// limit: capture is stopped then, the user is told once, and the session is
/// given up on soon after.
#[tokio::test(start_paused = true)]
async fn a_session_that_stops_reading_ends_at_the_take_limit() {
    let running = Process::new(Session::NeverOpens, OneShot::Transcribes);
    let mut daemon = daemon_with(&running, &[]).await;
    let patient = Limits {
        open: Duration::from_hours(10),
        ..LIMITS
    };
    let loaded = LoadedModel {
        definition: realtime_model(),
        instance: instance_with(&running, patient),
    };
    put_model(&daemon.model, loaded).await;
    let (notifier, notices) = crate::output::notification::Notifier::fake(false);
    daemon.notifier = Arc::new(tokio::sync::Mutex::new(notifier));

    // A recorder that captures 0.1 s at a time until it is told to stop.
    let recording = Arc::clone(&daemon.recording);
    let (claim, _cancelled) = recording.reserve().expect("nothing records");
    let mut stop = claim.start().expect("not cancelled");
    let mut session = finished_take().await;
    session.take_limit = Duration::from_mins(1);
    let buffer = Arc::clone(&session.preview_buffer);
    session.recorder_handle = tokio::spawn(async move {
        while stop.try_recv().is_err() {
            buffer.lock().extend([0.1; 1600]);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(Vec::new())
    });
    let (sim, _screen) = crate::output::keyboard::Simulator::capture();
    let mut typer = crate::output::typer::Typer::new(sim);

    let started = tokio::time::Instant::now();
    let streamed = tokio::time::timeout(
        Duration::from_hours(1),
        daemon.run_realtime_stream_loop(&session, &mut typer, false, None, None),
    )
    .await
    .expect("the take hangs");

    assert_eq!(streamed, None, "the one-shot transcription takes over");
    assert!(session.recorder_handle.is_finished(), "it still records");
    let took = started.elapsed();
    assert!(took < Duration::from_mins(2), "it took {took:?}");
    assert_eq!(notices.lock().unwrap().len(), 1, "notices of the limit");
}

/// A backend stuck in its session answers nothing else either: the one-shot
/// transcription is given up on, and a fresh process transcribes the take.
#[tokio::test]
async fn a_backend_stuck_for_good_is_replaced() {
    let running = Process::new(Session::GoesSilent, OneShot::NeverAnswers);
    let fresh = Process::new(Session::GoesSilent, OneShot::Transcribes);
    let daemon = daemon_with(&running, &[fresh]).await;

    assert_eq!(take(&daemon).await.as_deref(), Ok(WORDS));
    assert!(running.has_exited(), "the stuck backend still runs");
}

/// Only the transcription after a failed session has a limit: any other may
/// rightly take as long as it needs, as a slow machine's does.
#[tokio::test]
async fn an_ordinary_transcription_has_no_limit() {
    let running = Process::new(Session::GoesSilent, OneShot::NeverAnswers);
    let mut backend = instance(&running);

    let answer = tokio::time::timeout(
        Duration::from_secs(2),
        backend.transcribe_audio(&[0.1; 1600], 16000, None, None),
    )
    .await;
    assert!(answer.is_err(), "it was given up on: {answer:?}");
}

/// A backend that closes its session and exits a moment later is still
/// running when asked, so the one-shot transcription is what finds it gone.
/// The take is transcribed by a fresh process.
#[tokio::test]
async fn a_backend_that_exits_after_its_session_is_replaced() {
    let running = Process::exiting(Duration::from_millis(300));
    let fresh = Process::new(Session::Closes, OneShot::Transcribes);
    let daemon = daemon_with(&running, &[fresh]).await;

    assert_eq!(take(&daemon).await.as_deref(), Ok(WORDS));
}

/// What was said while the model loaded goes to the session a second at a
/// time, all of it and in order: many WebSocket servers refuse a message over
/// 1 MiB, which is half a minute of audio.
#[tokio::test]
async fn a_long_catch_up_is_sent_in_small_frames() {
    let running = Process::new(Session::GoesSilent, OneShot::Transcribes);
    let daemon = daemon_with(&running, &[]).await;
    // 40.5 s, every second at a level of its own.
    let levels =
        (0..41u8).flat_map(|second| std::iter::repeat_n(f32::from(second) / 100.0, 16_000));

    assert_eq!(
        take_of(&daemon, levels.take(648_000).collect())
            .await
            .as_deref(),
        Ok(WORDS)
    );
    let audio = running.audio.lock().unwrap();
    let sizes: Vec<usize> = audio.iter().map(Vec::len).collect();
    assert_eq!(sizes, [vec![32_000; 40], vec![16_000]].concat());
    let heard: Vec<i16> = audio
        .iter()
        .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
        .collect();
    assert!(heard.is_sorted() && heard[40] > heard[39], "{heard:?}");
}

/// A take is tried again once, not until something answers.
#[tokio::test]
async fn a_take_is_retried_only_once() {
    let hangs_up = Process::new(Session::Closes, OneShot::HangsUp);
    let next = [hangs_up.clone(), hangs_up.clone()];
    let daemon = daemon_with(&hangs_up.clone(), &next).await;

    take(&daemon).await.expect_err("nothing transcribes it");
    assert_eq!(loads_left(&daemon), 1, "loads of the model");
}

/// A backend that answers that the transcription failed is running, and its
/// answer is the take's: the model is not loaded again and nothing is retried.
#[tokio::test]
async fn an_error_answer_is_not_retried() {
    let running = Process::new(Session::Closes, OneShot::Refuses);
    let fresh = Process::new(Session::Closes, OneShot::Transcribes);
    let daemon = daemon_with(&running, &[fresh]).await;

    assert_eq!(take(&daemon).await, Err("no such language".to_string()));
    assert_eq!(loads_left(&daemon), 1, "the model was reloaded");
}

/// A backend that cannot be loaded again leaves the take with no model, and
/// the take says so.
#[tokio::test]
async fn a_backend_that_cannot_start_again_is_reported() {
    let running = Process::exiting(Duration::from_millis(300));
    let daemon = daemon_with(&running, &[]).await;
    daemon.scripted_loads.push(&realtime_model().name, async {
        anyhow::bail!("out of memory")
    });

    let why = take(&daemon).await.expect_err("no backend runs");
    assert!(
        why.starts_with("no model: ") && why.contains("out of memory"),
        "{why}"
    );
}

/// An exiting process closes its session before it stops listening, so the
/// first probes connect and are hung up on. It is asked until its socket is
/// gone.
#[tokio::test]
async fn a_backend_that_hangs_up_on_its_probes_has_exited() {
    let exiting = Process::new(Session::Closes, OneShot::HangsUp);
    exiting.hangs_up_pings.store(3, Ordering::SeqCst);
    assert!(instance(&exiting).has_exited().await);

    let running = Process::new(Session::Closes, OneShot::Refuses);
    assert!(!instance(&running).has_exited().await);
}
