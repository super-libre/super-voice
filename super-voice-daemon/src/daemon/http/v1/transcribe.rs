// SPDX-License-Identifier: GPL-3.0-only
use crate::daemon::device_management::PipelineStage;
use crate::daemon::http::api_router::{ApiRouter, routes};
use crate::daemon::http::internal::helpers::dispatch::{
    build_request, build_transcribe_request, dispatch, json_response, narrowed,
};
use crate::daemon::http::internal::helpers::responses::{
    model_not_loaded_response, recording_in_progress_response,
};
use crate::daemon::http::state::AppState;
use crate::daemon::http::wire::{Ack, ErrorEnvelope, ReasonEnvelope};
use crate::daemon::types::PreviewFrame;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use std::sync::Arc;
use super_engine_daemon::stage::StageExt;
use super_voice_shared::models::protocol::{Command, DaemonResponse, ErrorCode};

/// One SSE frame for a `serde_json::Value` payload — the unbounded
/// `/stt/transcribe` stream ([`emit_sse_event`]) holds `Value`s. The framing is
/// `super_engine_daemon::events::sse_frame`, which `/events` uses too.
pub(crate) fn format_sse_frame(event: &str, data: &serde_json::Value) -> axum::body::Bytes {
    super_engine_daemon::events::sse_frame(event, &serde_json::to_string(data).unwrap_or_default())
}

/// Emit a single SSE frame onto the unbounded `/stt/transcribe` stream. Returns
/// `false` if the receiver is gone (client disconnected).
pub(crate) fn emit_sse_event(
    tx: &tokio::sync::mpsc::UnboundedSender<Result<axum::body::Bytes, std::io::Error>>,
    event: &str,
    data: &serde_json::Value,
) -> bool {
    tx.send(Ok(format_sse_frame(event, data))).is_ok()
}

/// Monotonic id identifying one `/stt/transcribe` request's claim on the shared
/// preview slot, so a racing request clears only its own sender.
fn next_preview_slot_id() -> u64 {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Read an optional bool control field (`stream_realtime`, `wait`) from a
/// request body. Per the contract these live under `data`; a flat top-level
/// form is also accepted so the check is robust to either body shape. Absent →
/// `default`.
fn body_flag(body: &serde_json::Value, key: &str, default: bool) -> bool {
    let nested = body
        .get("data")
        .and_then(|d| d.get(key))
        .and_then(serde_json::Value::as_bool);
    body.get(key)
        .and_then(serde_json::Value::as_bool)
        .or(nested)
        .unwrap_or(default)
}

/// Pre-captured one-shot: transcribe a supplied `audio_data` buffer without
/// touching the microphone and return a single JSON `{ transcription }` (or a
/// coded error). Rejects `stream_realtime` combined with `audio_data` per the
/// contract.
/// The body of `POST /stt/transcribe`. Every field is optional; which combination
/// you send selects one of the four behaviours the endpoint documents.
///
/// Declared, not deserialized. The handler reads the body as raw JSON so it can
/// *move* a large `audio_data` buffer out of it rather than copying it into a
/// second owned `Vec`; this type is what that body's shape is, published in the
/// `OpenAPI` document and kept beside the handler that parses it.
#[derive(serde::Deserialize, utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct TranscribeBody {
    /// Mono PCM samples in `-1.0..=1.0`. Present means "transcribe this buffer"
    /// — the daemon does not touch the microphone, and answers with one JSON
    /// result rather than a stream.
    #[serde(default)]
    pub(crate) audio_data: Option<Vec<f32>>,
    /// Sample rate of `audio_data`, in Hz. Ignored on the microphone paths.
    #[serde(default)]
    #[schema(example = 16000)]
    pub(crate) sample_rate: Option<u32>,
    /// BCP-47 tag, or `auto`, overriding the configured language for this
    /// request only.
    #[serde(default)]
    #[schema(example = "es")]
    pub(crate) language: Option<String>,
    /// Microphone paths only. `false` (the default) starts the recording and
    /// returns immediately; `true` holds the connection open and streams the
    /// result.
    #[serde(default)]
    pub(crate) wait: Option<bool>,
    /// Microphone paths only, and only with `wait: true`: also emit incremental
    /// `preview` frames as the transcript forms. Rejected with `400` alongside
    /// `audio_data`, which has nothing to stream.
    #[serde(default)]
    pub(crate) stream_realtime: Option<bool>,
    /// Microphone paths only: the start and stop cues for this recording.
    /// Absent follows the configured audio theme; `false` plays none; `true`
    /// plays them even when the theme is `silent`, using the default theme's.
    /// The configured volume still applies. Anything but a boolean is a `400`.
    #[serde(default)]
    pub(crate) audio_cues: Option<bool>,
    /// Context for this transcription alone, added to the user's: what the
    /// app or conversation knows about what the user will say. The prompt
    /// goes after the user's own, and the terms after theirs. Held to a
    /// context's limits; past them, or of another shape, it is a `400`. Only
    /// a model that takes a context hears it.
    #[serde(default)]
    pub(crate) context: Option<super_voice_shared::models::contexts::ExtraContext>,
}

/// A one-shot transcription result, for the pre-captured path.
#[derive(serde::Serialize, utoipa::ToSchema)]
#[allow(clippy::struct_field_names, reason = "the fields are the wire's names")]
pub(crate) struct Transcription {
    /// Always `success`.
    #[schema(example = "success")]
    status: &'static str,
    /// The recognized text. Empty when the audio held no speech — which is a
    /// successful transcription, not a failure.
    #[schema(example = "hello world")]
    transcription: String,
    /// Whether the audio held no speech, so `transcription` is empty. A
    /// client keys off this, and says so in its own words.
    #[schema(example = false)]
    no_speech: bool,
}

async fn transcribe_precaptured(s: &AppState, body: serde_json::Value) -> axum::response::Response {
    if body_flag(&body, "stream_realtime", false) {
        return json_response(&DaemonResponse::error_with_code(
            ErrorCode::InvalidValue,
            "stream_realtime_with_audio_data",
        ))
        .into_response();
    }
    let req = match build_transcribe_request(body) {
        Ok(req) => req,
        Err(resp) => return json_response(&resp).into_response(),
    };
    let resp = dispatch(&s.daemon, req).await;
    narrowed(resp, |r| Transcription {
        status: "success",
        no_speech: r.heard_no_speech(),
        transcription: r.transcription.unwrap_or_default(),
    })
}

/// `POST /stt/transcribe`. One endpoint, four use cases dispatched on the body
/// (see `docs/protocol/endpoints/v1/transcribe.md`):
/// - top-level `audio_data` → pre-captured one-shot, `200` JSON `{transcription}`;
/// - mic `wait:false` → fire-and-forget, `202 {message:"Recording started"}`;
/// - mic `wait:true`, `stream_realtime:false` → `200` SSE with a single `done`;
/// - mic `wait:true`, `stream_realtime:true` → `200` SSE, `preview` frames then `done`.
///
/// On the SSE paths a daemon-side failure arrives as a single `error` frame and
/// closing the connection stops the recording. A start while already recording
/// returns `409 recording_in_progress`; a start with no model loaded returns
/// `409 model_not_loaded` (both mic sub-paths, before the `202`/SSE envelope
/// commits).
#[utoipa::path(
    post,
    path = "/transcribe",
    tag = "transcribe",
    summary = "Transcribe supplied audio, or start a microphone recording",
    description = "\
One endpoint with four behaviours, selected by the body:

| Body | Behaviour | Response |
|---|---|---|
| `audio_data` present | Transcribe the supplied buffer; the microphone is never opened | `200` JSON with `transcription` |
| no `audio_data`, `wait: false` (default) | Start recording and detach; stop it with `POST /stt/transcribe/stop` | `202` with `message: \"Recording started\"` |
| `wait: true` | Record, then stream the result | `200 text/event-stream`, one `done` frame |
| `wait: true`, `stream_realtime: true` | As above, plus incremental previews | `200 text/event-stream`, `preview` frames then `done` |

On the streaming paths a daemon-side failure arrives as a single `error` frame, and \
closing the connection stops the recording. Frames are:

| `event:` | `data:` |
|---|---|
| `preview` | `{ \"text\": \"hello wor…\", \"source\": \"window\" }` |
| `done` | `{ \"transcription\": \"hello world\", \"no_speech\": false }` |
| `error` | `{ \"message\": \"…\" }` |

`no_speech` is `true` when the take heard no speech, and its `transcription` is \
then empty. It is a code, not words: a client says so in its own language. The \
pre-captured result carries it too.

A preview's `source` says what its text spans: `stream` is a realtime model's own \
running transcript, everything heard so far, and each frame extends the last; \
`window` is a few seconds of capture the daemon re-transcribed, and each frame \
replaces the last. Whether previews arrive at all is the model's call, not the \
request's — a batch model streams only `done` unless its manifest sets \
`force_preview_support`.

Starting while a recording is already in flight is `409 recording_in_progress` — \
this endpoint only ever *starts* one. Read `busy` from `GET /status` and call \
`POST /stt/transcribe/stop` to end the running capture.",
    request_body(content = TranscribeBody, description = "All fields optional; the combination selects the behaviour."),
    security(("session_token" = ["transcribe"])),
    responses(
        (status = 200, description = "Pre-captured audio: the finished transcription.", body = Transcription),
        (status = 202, description = "Microphone recording started and detached.", body = Ack,
         example = json!({ "status": "success", "message": "Recording started" })),
        (status = 400, description = "`audio_data` was not an array of numbers, `stream_realtime` was sent with it, or a microphone option such as `stop_mode` had an invalid value.", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `transcribe` scope.", body = ErrorEnvelope),
        (status = 409, description = "A recording is already in flight (`recording_in_progress`), or no model is loaded (`model_not_loaded`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn transcribe(
    State(s): State<AppState>,
    body: Option<axum::Json<serde_json::Value>>,
) -> impl IntoResponse {
    let data = body.map(|axum::Json(v)| v);

    // Pre-captured audio path: a top-level `audio_data` array means "transcribe
    // this supplied buffer" — the daemon must NOT touch the microphone. Returns
    // a single JSON result rather than the SSE recording stream below.
    let has_audio = data
        .as_ref()
        .and_then(|b| b.get("audio_data"))
        .is_some_and(|v| !v.is_null());
    if has_audio {
        return transcribe_precaptured(&s, data.unwrap_or(serde_json::Value::Null))
            .await
            .into_response();
    }
    transcribe_mic(s, data).await
}

/// Daemon-mic capture path. Response shape follows the `wait`/`stream_realtime`
/// controls (see `docs/protocol/endpoints/v1/transcribe.md`):
/// - already busy → `409 recording_in_progress`; no model loaded → `409
///   model_not_loaded` — both checked (in that order) before either shape
///   below commits.
/// - `wait:false` → `202 {message:"Recording started"}`, recording detaches and
///   runs in the background (stop via `POST /stt/transcribe/stop`).
/// - `wait:true` → `200 text/event-stream`, ending with `done`/`error`;
///   `stream_realtime:true` additionally streams incremental `preview` frames.
///   Closing the connection stops the recording.
async fn transcribe_mic(s: AppState, data: Option<serde_json::Value>) -> axum::response::Response {
    // Read the response-shape controls before `data` is moved into the request.
    // Absent `wait` → fire-and-forget per the contract.
    let wait = data.as_ref().is_some_and(|b| body_flag(b, "wait", false));
    let stream_realtime = data
        .as_ref()
        .is_some_and(|b| body_flag(b, "stream_realtime", false));
    let req = build_request("record", data);

    // Parse the options before anything commits to a response shape. After
    // this point a bad option could only fail inside the detached recording,
    // as a log line behind a `202` or an SSE `error` frame behind a `200`,
    // never as the `400` a malformed request is. `handle_command` parses the
    // command again; only the error matters here.
    if let Err(e) = Command::try_from(req.clone()) {
        return json_response(&DaemonResponse::error_with_code(
            ErrorCode::InvalidValue,
            &e,
        ))
        .into_response();
    }

    // Reject with `409 recording_in_progress` if a cycle is already
    // in progress. `/v1/stt/transcribe` is "start a fresh recording" only —
    // toggle semantics live in the client (see
    // `docs/protocol/endpoints/v1/transcribe.md`). The client is
    // expected to consult `GET /v1/status::busy` and call
    // `/v1/stt/transcribe/stop` to end an in-flight capture.
    if s.daemon.recording.is_busy() {
        return recording_in_progress_response();
    }

    // Fail fast when no model is loaded: `handle_record_internal`'s own
    // preflight (further down the stack) rejects this the same way
    // regardless of `wait`, but only after the `202`/SSE envelope below has
    // already committed — which is why `409 model_not_loaded` was previously
    // unreachable here (see docs/protocol/endpoints/v1/transcribe.md). This is
    // a plain read racing that authoritative preflight, same trade-off as the
    // busy check above. Dispatch the real command anyway (cheap: no model
    // means no capture starts) so a write-mode request's on-screen failure
    // notice still fires exactly as it would deeper in the stack; only the
    // wire response is the established `409` shape below (mirroring
    // `recording_in_progress_response`) rather than whatever `handle_command`
    // itself produced.
    //
    // Re-check `busy` immediately before dispatching. `handle_command` routes
    // a `record` command through `handle_record_command`, which treats an
    // already-busy daemon as a TOGGLE and sends a stop signal to whatever
    // recording is in flight (see `handle_record_command` in
    // `daemon/core.rs`). The busy read above and the `model.is_none()` read
    // just above this comment are two separate plain reads, so a legitimate
    // recording can start (and the model can be unloaded out from under it)
    // in the gap between them. If that happened, dispatching here would stop
    // that unrelated in-flight recording — silently, and without telling its
    // caller — merely because *this* request decided no model was loaded.
    // Skip the dispatch in that case: no capture needs starting (one is
    // already running), so nothing regresses by not calling
    // `handle_record_internal` for this specific request; the `409` response
    // below still stands.
    //
    // A model the daemon unloaded for being idle is not this case. The
    // recording loads it, after the `202`/SSE envelope below: loading it here
    // would hold the response headers for as long as the load takes, past the
    // time a client waits for them.
    if s.daemon.model.read().await.is_none()
        && !s
            .daemon
            .stage(PipelineStage::Transcription)
            .loads_on_demand()
            .await
    {
        if !s.daemon.recording.is_busy() {
            let _ = s.daemon.handle_command(req).await;
        }
        return model_not_loaded_response();
    }

    // Fire-and-forget: detach the recording from this connection and return
    // `202` immediately. The recording owns its busy/stop lifecycle (stopped via
    // `POST /stt/transcribe/stop`); write-mode still types the result on completion.
    //
    // The `202` is optimistic and carries no completion guarantee (by design):
    // the busy check above is a plain read, and the authoritative claim is inside
    // `setup_recording_session`. A request that loses that race after passing the
    // read still gets `202`, but its detached task is rejected as busy and only
    // logs — there is no open connection to report on, unlike the SSE path which
    // emits an `error` frame. Acceptable for a fire-and-forget contract.
    if !wait {
        let daemon = Arc::clone(&s.daemon);
        tokio::spawn(async move {
            let resp = daemon.handle_command(req).await;
            if resp.status != "success" {
                log::warn!(
                    "fire-and-forget recording ended with error: {:?}",
                    resp.message
                );
            }
        });
        let ack = DaemonResponse::success().with_message("Recording started".to_string());
        let body = serde_json::to_string(&ack)
            .unwrap_or_else(|_| String::from("{\"status\":\"success\"}"));
        return (
            StatusCode::ACCEPTED,
            [("content-type", "application/json")],
            body,
        )
            .into_response();
    }

    transcribe_mic_sse(&s, req, stream_realtime)
}

/// `wait:true` mic capture: drive the recording while streaming SSE back on the
/// response body. Ends with `done`/`error`; `stream_realtime` gates the
/// incremental `preview` frames (via the shared preview slot). Closing the
/// connection signals the recording to stop. Returns immediately; the recording
/// is driven by the spawned task.
fn transcribe_mic_sse(
    s: &AppState,
    req: super_voice_shared::models::protocol::DaemonRequest,
    stream_realtime: bool,
) -> axum::response::Response {
    // mpsc channel that produces SSE byte chunks into the HTTP response body.
    let (line_tx, line_rx) =
        tokio::sync::mpsc::unbounded_channel::<Result<axum::body::Bytes, std::io::Error>>();

    // Initial `: stream-open` comment sent BEFORE the spawn returns
    // its response so hyper on the client side sees response bytes
    // immediately. Without this, a short silent recording finishes
    // before the first 5 s keep-alive arm fires, and the client's
    // hyper drops the connection on idle — which then cancels the
    // spawn task's `cmd_fut` mid-take (`record_and_transcribe` never
    // reaches `finalize_recording_session`, and its recorder runs on).
    let _ = line_tx.send(Ok(axum::body::Bytes::from_static(b": stream-open\n\n")));

    let daemon = Arc::clone(&s.daemon);
    tokio::spawn(async move {
        // Hook into the daemon's preview-text channel so each preview
        // update gets forwarded as an SSE `preview` event. Claim the shared slot
        // atomically: if another `/stt/transcribe` already holds it we lost the
        // busy-check race (line 203 is a plain read), so bail with an error
        // frame rather than clobbering the winner's stream.
        let (preview_tx, mut preview_rx) = tokio::sync::mpsc::unbounded_channel::<PreviewFrame>();
        let slot_id = next_preview_slot_id();
        // Claim the shared preview slot only when the client asked to stream
        // preview frames (`stream_realtime`). Otherwise the response carries just
        // the terminal `done`/`error`. When we claim, do it atomically: if
        // another `/stt/transcribe` already holds it we lost the busy-check race
        // (the check above is a plain read), so bail with an error frame rather
        // than clobbering the winner's stream. When we don't claim, keep the
        // sender alive so `preview_rx.recv()` pends (never yields `None`).
        let _retained_tx = if stream_realtime {
            let mut slot = daemon.preview_text.write().await;
            if slot.is_some() {
                let _ = emit_sse_event(
                    &line_tx,
                    "error",
                    &serde_json::json!({ "message": "recording_in_progress" }),
                );
                return;
            }
            *slot = Some((slot_id, preview_tx));
            None
        } else {
            Some(preview_tx)
        };

        let cmd_fut = daemon.handle_command(req);
        let mut cmd_fut = std::pin::pin!(cmd_fut);
        let mut final_response: Option<DaemonResponse> = None;
        let mut client_disconnected = false;

        // SSE keep-alive: write `: keepalive\n\n` every 2 s of
        // inactivity so the hyper client (and any intermediate proxy)
        // doesn't drop the connection during a silent recording or a
        // slow CPU transcription pass. Short cadence is intentional —
        // `/v1/stt/transcribe` with preview disabled has long stretches
        // with zero events, and the CLI's hyper has been observed to
        // disconnect after ~4 s of body silence.
        let keepalive_interval = tokio::time::Duration::from_secs(2);

        // Phase 1: drive `cmd_fut` to completion. Forward preview
        // events to the client and emit periodic keep-alive comments.
        // Break out only if `cmd_fut` finishes OR the client closes
        // the connection — and in the disconnect case we MUST still
        // run `cmd_fut` to completion in Phase 2 below so the daemon
        // cleanup chain runs.
        loop {
            tokio::select! {
                biased;
                resp = &mut cmd_fut => {
                    final_response = Some(resp);
                    break;
                }
                preview = preview_rx.recv() => {
                    if let Some(frame) = preview {
                        let payload = serde_json::json!({
                            "text": frame.text,
                            "source": frame.source,
                        });
                        if !emit_sse_event(&line_tx, "preview", &payload) {
                            client_disconnected = true;
                            break;
                        }
                    }
                    // preview_rx.recv() returning None during Phase 1
                    // would mean our sender was dropped, which we
                    // don't do until Phase 3. Fall through and keep
                    // looping; cmd_fut should resolve soon.
                }
                () = tokio::time::sleep(keepalive_interval) => {
                    let bytes = axum::body::Bytes::from_static(b": keepalive\n\n");
                    if line_tx.send(Ok(bytes)).is_err() {
                        client_disconnected = true;
                        break;
                    }
                }
            }
        }

        // Phase 2: if the client gave up before the recording
        // finished, signal stop AND await `cmd_fut` to completion.
        // Cancelling `cmd_fut` here (by letting the async block end)
        // would leave `record_and_transcribe` mid-execution — it
        // would never reach `finalize_recording_session`, and its
        // recorder would run on without anyone to collect it.
        if client_disconnected {
            // Cancels it while it is starting; stops its capture after.
            daemon.recording.stop();
            final_response = Some(cmd_fut.await);
        }

        // Phase 3: clear our preview slot and emit the terminal event.
        // If the client is gone, the SSE sends are silent no-ops. Clear the slot
        // only if it is still ours — a racing request must not null a sender it
        // doesn't own.
        {
            let mut slot = daemon.preview_text.write().await;
            if slot.as_ref().is_some_and(|(id, _)| *id == slot_id) {
                *slot = None;
            }
        }
        if let Some(resp) = final_response {
            if resp.status == "success" {
                let payload = serde_json::json!({
                    "transcription": resp.transcription,
                    "no_speech": resp.heard_no_speech(),
                });
                let _ = emit_sse_event(&line_tx, "done", &payload);
            } else {
                let payload = serde_json::json!({
                    "message": resp.message,
                });
                let _ = emit_sse_event(&line_tx, "error", &payload);
            }
        }
    });

    let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(line_rx);
    let body = axum::body::Body::from_stream(stream);

    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-store")
        .header("x-accel-buffering", "no") // disable proxy buffering, just in case
        .body(body)
        .unwrap_or_else(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                [("content-type", "application/json")],
                String::from("{\"status\":\"error\"}"),
            )
                .into_response()
        })
        .into_response()
}

#[utoipa::path(
    post,
    path = "/transcribe/stop",
    tag = "transcribe",
    summary = "Stop the in-flight microphone recording",
    description = "\
Ends a recording started by `POST /stt/transcribe`. Idempotent: stopping when nothing \
is recording succeeds with `No recording in progress`.

`message` says what happened — `Recording stop signal sent`, `Manual stop not \
enabled in current mode`, `Transcription in progress, please wait`, or `Stop \
ignored: it came with the space typed to find the assistant session`. The \
transcript itself does not come back here; it arrives on the `final_stt` event \
topic, or on the stream if the recording was started with `wait: true`.",
    security(("session_token" = ["transcribe"])),
    responses(
        (status = 200, description = "Stop signal sent, or nothing was recording.", body = Ack,
         example = json!({ "status": "success", "message": "Recording stop signal sent" })),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `transcribe` scope.", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn transcribe_stop(State(s): State<AppState>) -> Response {
    // Stops directly, never through `handle_record_command`: that path is
    // shared with `record`'s start case, so a recording that ended between a
    // check here and its dispatch would have been answered with a new one.
    // One of the documented stop messages comes back:
    //   - "Recording stop signal sent" (also when it was still starting)
    //   - "Manual stop not enabled in current mode"
    //   - "Transcription in progress, please wait"
    //   - "No recording in progress"
    //   - "Stop ignored: it came with the space typed to find the assistant
    //     session"
    // (See `docs/protocol/endpoints/v1/transcribe/stop.md`.)
    let manual_stop = s
        .daemon
        .config
        .read()
        .await
        .transcription
        .recording_stop_mode
        .manual_stop_enabled();
    narrowed(s.daemon.stop_recording(manual_stop), |r| Ack {
        status: "success",
        message: r.message,
    })
}

/// The largest body `POST /stt/transcribe` takes: 64 MiB, in place of axum's
/// default of 2 MiB.
///
/// Pre-captured audio travels as a JSON array of samples, a few bytes each
/// (`-0.0123,` is eight), so the default took only about 15 seconds of 16 kHz
/// audio. This takes about ten minutes of it sent at four decimals, as `voice
/// transcribe` sends a file.
pub(crate) const MAX_TRANSCRIBE_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Client-scope transcription routes.
pub(crate) fn routes<R: ApiRouter<AppState>>() -> R {
    R::new()
        .routes(routes!(transcribe))
        .layer(axum::extract::DefaultBodyLimit::max(
            MAX_TRANSCRIBE_BODY_BYTES,
        ))
        .routes(routes!(transcribe_stop))
}
