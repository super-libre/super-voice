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
use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};
use super_voice_shared::word_confidence::{HeardBy, Transcript, Words};
use tokio::sync::watch;

use super::Undecoded;
use super::realtime::tests::start_language::finished_take;
use crate::daemon::backend_memory::{Held, LocalStage as _};
use crate::daemon::device_management::PipelineStage;
use crate::daemon::events::Topic;
use crate::daemon::test_fixtures::{install_backends, openai_backend, transcription_model};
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
    /// Previews the take at its `stop`, with words no preview should carry,
    /// then gives the transcript, with words when `start` asked for them.
    Finishes,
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
    /// What it was asked for words, at each `start` frame and each one-shot
    /// request: what the field said, `null` with no field.
    asked: Arc<Mutex<Vec<serde_json::Value>>>,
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
            asked: Arc::default(),
        }
    }

    /// The take's transcript as `result`, with its words when `asked`.
    fn transcript(&self, mut result: serde_json::Value, asked: &serde_json::Value) -> String {
        result["transcription"] = WORDS.into();
        if *asked == true {
            let words = WORDS.split(' ');
            result["words"] = words
                .map(|w| serde_json::json!({ "text": w, "confidence": 0.5 }))
                .collect();
        }
        self.asked.lock().unwrap().push(asked.clone());
        result.to_string()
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
        let reply = |status: u16, body: String| {
            Ok(hyper::Response::builder()
                .status(status)
                .body(Full::new(Bytes::from(body)))?)
        };
        let answer = |status: u16, body: serde_json::Value| reply(status, body.to_string());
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
        let request = request.into_body().collect().await?.to_bytes();
        match self.one_shot {
            OneShot::Transcribes => {
                let request: serde_json::Value = serde_json::from_slice(&request)?;
                let asked = &request["options"]["words"];
                reply(200, self.transcript(serde_json::json!({}), asked))
            }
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
            let start = heard.next().await;
            if process.session == Session::Finishes {
                let Some(WsFrame::Text(start)) = start else {
                    return;
                };
                let start: serde_json::Value = serde_json::from_str(&start).unwrap();
                while !matches!(heard.next().await, Some(WsFrame::Text(_)) | None) {}
                let preview = serde_json::json!({
                    "type": "preview",
                    "text": "the words",
                    "words": [
                        { "text": "the", "confidence": 0.9 },
                        { "text": "words", "confidence": 0.9 }
                    ]
                });
                let _ = said.unbounded_send(Ok(WsFrame::Text(preview.to_string())));
                let done = serde_json::json!({ "type": "done" });
                let done = process.transcript(done, &start["words"]);
                let _ = said.unbounded_send(Ok(WsFrame::Text(done)));
            } else if process.session == Session::GoesSilent {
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

/// The model every take here runs on. It is named as a model the daemon has a
/// scale for, so a take asks for its words when a post-processor reads them.
fn realtime_model() -> ModelDefinition {
    let mut model = transcription_model("github.com/super-libre/super-stt-qwen");
    model.name = "qwen3-asr-1.7b".to_string();
    model.supported_devices = vec![Device::Cpu];
    model.realtime = true;
    model.product.reports_word_confidence = true;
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
    )
    .with_backend_id(Some("app.x.local-realtime".to_string()));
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
    daemon_holding(loaded(running), next).await
}

/// A daemon with `model` loaded, and whose next loads of the model start
/// `next`.
async fn daemon_holding(model: LoadedModel, next: &[Process]) -> SuperSTTDaemon {
    let daemon = test_daemon().await;
    let name = realtime_model().name;
    for process in next {
        let model = loaded(process);
        daemon.scripted_loads.push(&name, async move { Ok(model) });
    }
    put_model(&daemon.model, model).await;
    daemon
}

/// [`daemon_with`], with a post-processor selected that reads words.
async fn daemon_that_reads_words(running: &Process, next: &[Process]) -> SuperSTTDaemon {
    with_a_reader(daemon_with(running, next).await).await
}

/// `daemon`, with a post-processor selected that reads words.
async fn with_a_reader(daemon: SuperSTTDaemon) -> SuperSTTDaemon {
    let source = "github.com/x/cleanup";
    let mut cleanup = transcription_model(source);
    cleanup.name = "cleanup".to_string();
    cleanup.product = VoiceModel {
        reads_word_confidence: true,
        ..VoiceModel::new(ModelRole::PostProcessor)
    };
    install_backends(&daemon, vec![openai_backend(source, vec![cleanup], None)]).await;
    let mut config = daemon.config.write().await;
    config.post_processor.enabled = true;
    config.post_processor.source = source.to_string();
    config.post_processor.model = "cleanup".to_string();
    drop(config);
    daemon
}

/// `heard` has the whole take's words, as the model under test sent them.
fn assert_has_its_words(heard: &Transcript) {
    assert_eq!(heard.text, WORDS);
    let words: &Words = heard.words.as_ref().expect("the take's words");
    assert!(words.aligns_with(WORDS));
    assert!(
        words
            .words
            .iter()
            .all(|w| w.confidence.to_bits() == 0.5_f64.to_bits())
    );
    let heard_by = HeardBy {
        backend: "app.x.local-realtime".to_string(),
        model: realtime_model().name,
    };
    assert_eq!(words.heard_by, heard_by);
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
    transcript_of(daemon, audio).await.map(|heard| heard.text)
}

/// [`take_of`], with the words the backend sent beside the text.
async fn transcript_of(
    daemon: &SuperSTTDaemon,
    audio: Vec<f32>,
) -> std::result::Result<Transcript, String> {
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
            Some(heard) => Ok(heard),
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

/// A live session is asked for words in its `start`, and gives them in its
/// `done`.
#[tokio::test]
async fn a_session_gives_the_takes_words() {
    let running = Process::new(Session::Finishes, OneShot::Refuses);
    let daemon = daemon_that_reads_words(&running, &[]).await;

    let heard = transcript_of(&daemon, vec![0.1; 1600]).await.unwrap();
    assert_has_its_words(&heard);
    let asked = running.asked.lock().unwrap().clone();
    assert_eq!(asked, [true]);
}

/// Only `done` carries words. A client gets a preview's text alone, and the
/// take's words, which the post-processor reads, are the `done` frame's.
#[tokio::test]
async fn a_preview_never_carries_words() {
    let running = Process::new(Session::Finishes, OneShot::Refuses);
    let daemon = daemon_that_reads_words(&running, &[]).await;
    let mut previews = daemon.events.subscribe(Topic::PartialStt);

    let heard = transcript_of(&daemon, vec![0.1; 1600]).await.unwrap();
    assert_has_its_words(&heard);
    let (_, preview) = previews.recv_json().await.expect("a live preview");
    assert_eq!(preview["text"], "The words", "{preview}");
    assert!(preview.get("words").is_none(), "{preview}");
}

/// The one-shot transcription that takes a failed session's place asks for
/// words too.
#[tokio::test]
async fn a_failed_sessions_one_shot_gives_the_takes_words() {
    let running = Process::new(Session::NeverOpens, OneShot::Transcribes);
    let daemon = daemon_that_reads_words(&running, &[]).await;

    let heard = transcript_of(&daemon, vec![0.1; 1600]).await.unwrap();
    assert_has_its_words(&heard);
}

/// So does the one retry, on the process loaded in place of a stuck one.
#[tokio::test]
async fn the_retry_gives_the_takes_words() {
    let running = Process::new(Session::GoesSilent, OneShot::NeverAnswers);
    let fresh = Process::new(Session::GoesSilent, OneShot::Transcribes);
    let daemon = daemon_that_reads_words(&running, std::slice::from_ref(&fresh)).await;

    let heard = transcript_of(&daemon, vec![0.1; 1600]).await.unwrap();
    assert_has_its_words(&heard);
    let asked = fresh.asked.lock().unwrap().clone();
    assert_eq!(asked, [true]);
}

/// With no post-processor to read them, neither a session nor a one-shot
/// transcription is asked for words, even of a model that has them.
#[tokio::test]
async fn words_nothing_reads_are_not_asked_for() {
    for session in [Session::Finishes, Session::NeverOpens] {
        let running = Process::new(session, OneShot::Transcribes);
        let daemon = daemon_with(&running, &[]).await;

        let heard = transcript_of(&daemon, vec![0.1; 1600]).await.unwrap();
        assert_eq!(heard, Transcript::text(WORDS));
        assert_eq!(*running.asked.lock().unwrap(), [serde_json::Value::Null]);
    }
}

/// A model the daemon has no scale for is not asked for words, though a
/// post-processor reads them, in a session or a one-shot transcription.
#[tokio::test]
async fn a_model_without_a_scale_is_not_asked_for_words() {
    for session in [Session::Finishes, Session::NeverOpens] {
        let running = Process::new(session, OneShot::Transcribes);
        let mut definition = realtime_model();
        definition.source = "github.com/x/local-realtime".to_string();
        let unmeasured = LoadedModel {
            definition,
            instance: instance(&running),
        };
        let daemon = with_a_reader(daemon_holding(unmeasured, &[]).await).await;

        let heard = transcript_of(&daemon, vec![0.1; 1600]).await.unwrap();
        assert_eq!(heard, Transcript::text(WORDS));
        assert_eq!(*running.asked.lock().unwrap(), [serde_json::Value::Null]);
    }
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
