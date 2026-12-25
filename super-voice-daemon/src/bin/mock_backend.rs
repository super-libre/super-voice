// SPDX-License-Identifier: GPL-3.0-only
//! Mock subprocess backend for `tests/subprocess_mock.rs`. Serves the `/v1`
//! contract over `SUPER_VOICE_BACKEND_SOCKET` with canned responses — loads no
//! model and needs no GPU or network. Built only with the `test-fixtures`
//! feature.
//!
//! `GET /v1/transcribe/realtime` is a WebSocket session: it counts the samples
//! it is sent, previews after each binary frame, and answers `stop` with a
//! `done` naming the count, the sample rate and the model (`x-voice-model`).
//! The model `mock-realtime-fails` refuses the session at `start`,
//! `mock-realtime-crashes` exits at its first binary frame, and
//! `mock-realtime-busy` refuses it and then holds every `/v1/ping` for
//! [`BUSY_PING_DELAY`].
//!
//! Word confidence: `POST /v1/transcribe` with `options.words` asked sends
//! words for the model [`WORDS`] (lined up) and for [`WORDS_MISALIGNED`]
//! (one word short, which the daemon must drop); every
//! other model ignores the option, as a backend from before it does.
//! `POST /v1/process` echoes a request that came with `words` whole, as
//! ` request=<json>`.

#[path = "mock/serve.rs"]
mod serve;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

struct AppState {
    loaded: AtomicBool,
    /// Status polls left before a [`BUILDS_KERNELS`] load is ready; zero when
    /// no such load is under way.
    kernel_polls_left: AtomicU32,
    /// A prepare finished and no load has started since.
    prepared: AtomicBool,
    /// A [`REALTIME_BUSY`] session ran: pings answer late from then on.
    busy: AtomicBool,
}

#[tokio::main]
async fn main() {
    let state = Arc::new(AppState {
        loaded: AtomicBool::new(false),
        kernel_polls_left: AtomicU32::new(0),
        prepared: AtomicBool::new(false),
        busy: AtomicBool::new(false),
    });
    let app = Router::new()
        .route("/v1/ping", get(ping))
        .route("/v1/status", get(status))
        .route("/v1/load", post(load))
        .route("/v1/prepare", post(prepare))
        .route("/v1/transcribe", post(transcribe))
        .route("/v1/process", post(process))
        .route("/v1/transcribe/realtime", get(realtime))
        .route(
            "/v1/cancel",
            post(|| async { Json(json!({ "status": "success", "message": "Cancelled" })) }),
        )
        .layer(DefaultBodyLimit::disable())
        .with_state(state);

    serve::serve(app).await;
}

/// How long a busy backend holds a ping: longer than the daemon waits for one.
const BUSY_PING_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

async fn ping(State(s): State<Arc<AppState>>) -> Json<Value> {
    if s.busy.load(Ordering::SeqCst) {
        tokio::time::sleep(BUSY_PING_DELAY).await;
    }
    Json(json!({ "status": "success", "message": "pong" }))
}

/// Polls a [`BUILDS_KERNELS`] load reports progress for before it is ready.
const KERNEL_POLLS: u32 = 4;

async fn status(State(s): State<Arc<AppState>>) -> Json<Value> {
    // A first load building its kernels: a quarter further on each poll, the
    // way a backend reports its tuning results, then ready.
    let left = s.kernel_polls_left.load(Ordering::SeqCst);
    if left > 0 {
        s.kernel_polls_left.store(left - 1, Ordering::SeqCst);
        if left == 1 {
            s.loaded.store(true, Ordering::SeqCst);
        } else {
            let done = KERNEL_POLLS - left;
            return Json(json!({
                "status": "success",
                "state": "loading",
                "phase": "initial_setup",
                "step": "building_kernels",
                "progress": f64::from(done) / f64::from(KERNEL_POLLS),
            }));
        }
    }
    if s.loaded.load(Ordering::SeqCst) {
        Json(json!({
            "status": "success",
            "state": "ready",
            "device": "cpu",
            "model": { "name": "mock" }
        }))
    } else if s.prepared.load(Ordering::SeqCst) {
        Json(json!({ "status": "success", "state": "prepared" }))
    } else {
        Json(json!({ "status": "success", "state": "starting" }))
    }
}

/// The model a test loads to have the backend die partway through its load.
const DIES_ON_LOAD: &str = "mock-dies-on-load";

/// The model a test loads to have the backend report building its kernels.
const BUILDS_KERNELS: &str = "mock-builds-kernels";

/// The model a test prepares to have the prepare fail, which must leave its
/// load unharmed.
const PREPARE_FAILS: &str = "mock-prepare-fails";

/// The model a test prepares to have the backend exit during the prepare, so
/// the daemon has to start it again before the load.
const DIES_ON_PREPARE: &str = "mock-dies-on-prepare";

/// The file a successful prepare leaves in the cache directory: the files the
/// backend directory held when the prepare arrived, one per line, sorted. The
/// daemon does not poll a prepare, so this is how a test sees that one ran
/// and what was on disk for it.
const PREPARED_MARKER: &str = "prepared";

/// The `name` of a load or prepare body.
fn model_name(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_string))
}

async fn prepare(State(s): State<Arc<AppState>>, body: String) -> impl IntoResponse {
    if s.loaded.load(Ordering::SeqCst) || s.kernel_polls_left.load(Ordering::SeqCst) > 0 {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "status": "error", "message": "already_loading" })),
        );
    }
    match model_name(&body).as_deref() {
        // A failed prepare is only logged, and the state stays `starting`.
        Some(PREPARE_FAILS) => eprintln!("mock: the prepare failed"),
        Some(DIES_ON_PREPARE) => {
            eprintln!("mock: the driver crashed while preparing");
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                std::process::exit(139);
            });
        }
        _ => {
            record_prepare();
            s.prepared.store(true, Ordering::SeqCst);
        }
    }
    (
        StatusCode::ACCEPTED,
        Json(json!({ "status": "success", "message": "Preparing started" })),
    )
}

/// Write [`PREPARED_MARKER`] into the cache directory.
fn record_prepare() {
    let (Ok(dir), Ok(cache)) = (
        std::env::var("SUPER_VOICE_BACKEND_DIR"),
        std::env::var("SUPER_VOICE_BACKEND_CACHE_DIR"),
    ) else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut files = Vec::new();
    let mut pending = vec![dir.clone()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if let Ok(relative) = path.strip_prefix(&dir) {
                files.push(relative.display().to_string());
            }
        }
    }
    files.sort();
    let _ = std::fs::write(
        std::path::Path::new(&cache).join(PREPARED_MARKER),
        files.join("\n"),
    );
}

async fn load(State(s): State<Arc<AppState>>, body: String) -> impl IntoResponse {
    s.prepared.store(false, Ordering::SeqCst);
    let name = model_name(&body);
    if name.as_deref() == Some(BUILDS_KERNELS) {
        s.kernel_polls_left.store(KERNEL_POLLS, Ordering::SeqCst);
    } else if name.as_deref() == Some(DIES_ON_LOAD) {
        // Accept the load, say why it is failing, and exit: the daemon's poll
        // then finds nobody answering, and the line below is what it should
        // hand back. Exiting after a moment, so the 202 reaches the daemon.
        eprintln!("mock: the model thread panicked while loading");
        tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            std::process::exit(101);
        });
    } else {
        s.loaded.store(true, Ordering::SeqCst);
    }
    (
        StatusCode::ACCEPTED,
        Json(json!({ "status": "success", "message": "Loading started" })),
    )
}

/// The model that sends words when asked, lined up with its transcript.
const WORDS: &str = "mock-words";

/// The model that sends words when asked, one short of its transcript.
const WORDS_MISALIGNED: &str = "mock-words-misaligned";

async fn transcribe(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, Json<Value>) {
    if !s.loaded.load(Ordering::SeqCst) {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "status": "error", "message": "not_ready" })),
        );
    }
    let asked = serde_json::from_str::<Value>(&body).is_ok_and(|v| v["options"]["words"] == true);
    let model = headers
        .get("x-voice-model")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mut answer = json!({ "status": "success", "transcription": "mock transcription" });
    if asked && (model == WORDS || model == WORDS_MISALIGNED) {
        let mut words = vec![
            json!({ "text": "mock", "confidence": 0.25, "alternatives": ["mop"] }),
            json!({ "text": "transcription", "confidence": 0.75 }),
        ];
        if model == WORDS_MISALIGNED {
            words.pop();
        }
        answer["words"] = json!(words);
    }
    (StatusCode::OK, Json(answer))
}

/// `POST /v1/process` — echoes the submitted text back prefixed, behind the
/// same `loaded` gate as `transcribe`, so a test can assert both that the route
/// is reached and that the text round-tripped. Any `x-voice-option-*` headers
/// on the request are echoed too, sorted, as ` [name=value …]`, so a test can
/// assert the daemon injected them.
async fn process(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, Json<Value>) {
    if !s.loaded.load(Ordering::SeqCst) {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "status": "error", "message": "not_ready" })),
        );
    }
    let request = serde_json::from_str::<Value>(&body).unwrap_or_default();
    let text = request
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "status": "error", "message": "invalid_text" })),
        );
    }
    let mut options: Vec<String> = headers
        .iter()
        .filter_map(|(k, v)| {
            let name = k.as_str().strip_prefix("x-voice-option-")?;
            Some(format!("{name}={}", v.to_str().unwrap_or("?")))
        })
        .collect();
    options.sort();
    let mut echoed = if options.is_empty() {
        String::new()
    } else {
        format!(" [{}]", options.join(" "))
    };
    if request.get("words").is_some() {
        echoed = format!("{echoed} request={request}");
    }
    (
        StatusCode::OK,
        Json(json!({ "status": "success", "text": format!("processed: {text}{echoed}") })),
    )
}

/// The model a test opens a realtime session on to have the backend refuse it.
const REALTIME_FAILS: &str = "mock-realtime-fails";

/// The model a test opens a realtime session on to have the backend exit in
/// the middle of it, as a driver crash would end it.
const REALTIME_CRASHES: &str = "mock-realtime-crashes";

/// The model a test opens a realtime session on to have the backend refuse it
/// and then answer pings late, as one busy on its GPU would.
const REALTIME_BUSY: &str = "mock-realtime-busy";

/// `GET /v1/transcribe/realtime`: upgrade to a WebSocket, if the model is
/// loaded, and serve one session.
async fn realtime(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let loaded = s.loaded.load(Ordering::SeqCst);
    let model = headers
        .get("x-voice-model")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    ws.on_upgrade(move |socket| realtime_session(socket, s, loaded, model))
}

async fn realtime_session(mut socket: WebSocket, s: Arc<AppState>, loaded: bool, model: String) {
    if !loaded {
        send_error(&mut socket, "not_ready").await;
        return;
    }
    let mut rate = 16000u64;
    let mut samples = 0usize;
    while let Some(Ok(message)) = socket.recv().await {
        match message {
            Message::Text(text) => {
                let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                match frame.get("type").and_then(Value::as_str) {
                    Some("start") => {
                        if model == REALTIME_FAILS || model == REALTIME_BUSY {
                            s.busy.store(model == REALTIME_BUSY, Ordering::SeqCst);
                            send_error(&mut socket, "mock refused the session").await;
                            return;
                        }
                        rate = frame
                            .get("sample_rate")
                            .and_then(Value::as_u64)
                            .unwrap_or(rate);
                    }
                    Some("stop") => {
                        let done = json!({
                            "type": "done",
                            "transcription": format!(
                                "mock realtime: {samples} samples at {rate} Hz, model {model}"
                            ),
                        });
                        let _ = socket.send(Message::Text(done.to_string().into())).await;
                        let _ = socket.send(Message::Close(None)).await;
                        return;
                    }
                    _ => {}
                }
            }
            Message::Binary(bytes) => {
                if model == REALTIME_CRASHES {
                    eprintln!("mock: the driver crashed during the session");
                    std::process::exit(134);
                }
                samples += bytes.len() / 2;
                let preview =
                    json!({ "type": "preview", "text": format!("heard {samples} samples") });
                if socket
                    .send(Message::Text(preview.to_string().into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Message::Close(_) => return,
            _ => {}
        }
    }
}

/// Send an `error` frame and close.
async fn send_error(socket: &mut WebSocket, message: &str) {
    let frame = json!({ "type": "error", "message": message });
    let _ = socket.send(Message::Text(frame.to_string().into())).await;
    let _ = socket.send(Message::Close(None)).await;
}
