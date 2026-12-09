// SPDX-License-Identifier: GPL-3.0-only
//! `v1/transcribe` — the Behavior tab's test recording, and the Notes tab's
//! takes.

use futures_util::StreamExt;
use serde_json::json;
use super_voice_shared::models::protocol::PreviewSource;

use super::fake_daemon::{FakeDaemon, Reply};
use crate::daemon::client::v1::transcribe::{self, RecordEvent, TakeError, Transcript};

/// An SSE body, as the daemon writes it: blocks of `event:`/`data:` lines
/// separated by a blank line.
fn sse(blocks: &[(&str, serde_json::Value)]) -> String {
    blocks
        .iter()
        .map(|(event, data)| format!("event: {event}\ndata: {data}\n\n"))
        .collect()
}

async fn drain() -> Vec<RecordEvent> {
    Box::pin(transcribe::record_command_stream())
        .collect::<Vec<_>>()
        .await
}

fn preview_of(event: &RecordEvent) -> (&str, Option<PreviewSource>) {
    match event {
        RecordEvent::Preview { text, source } => (text.as_str(), *source),
        RecordEvent::Final(_) => panic!("expected a preview"),
    }
}

fn final_of(event: &RecordEvent) -> Result<&Transcript, &TakeError> {
    match event {
        RecordEvent::Final(result) => result.as_ref(),
        RecordEvent::Preview { .. } => panic!("expected the final event"),
    }
}

/// The panel renders live text, so it asks for incremental frames and holds the
/// connection open for the result. `manual_only` because the panel's own Stop
/// button ends the recording — silence detection cutting it short would make
/// the test say nothing about the microphone.
#[tokio::test]
async fn the_test_panel_asks_for_a_held_open_realtime_stream() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::raw(
        200,
        "text/event-stream",
        sse(&[("done", json!({ "transcription": "hello" }))]),
    ));

    drain().await;

    let request = daemon.request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path(), "/stt/transcribe");
    assert_eq!(
        request.json(),
        json!({
            "write_mode": false,
            "wait": true,
            "stream_realtime": true,
            "stop_mode": "manual_only",
        })
    );
}

/// Previews arrive as they are produced and the final transcript closes the
/// stream. `source` is what tells the panel whether a frame extends the last
/// one or replaces it.
#[tokio::test]
async fn previews_stream_before_the_final_transcript() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::raw(
        200,
        "text/event-stream",
        sse(&[
            ("preview", json!({ "text": "hello", "source": "stream" })),
            (
                "preview",
                json!({ "text": "hello wor", "source": "window" }),
            ),
            ("done", json!({ "transcription": "hello world" })),
        ]),
    ));

    let events = drain().await;

    assert_eq!(events.len(), 3);
    assert_eq!(
        preview_of(&events[0]),
        ("hello", Some(PreviewSource::Stream))
    );
    assert_eq!(
        preview_of(&events[1]),
        ("hello wor", Some(PreviewSource::Window))
    );
    assert_eq!(
        final_of(&events[2]),
        Ok(&Transcript::Words("hello world".into()))
    );
}

/// A take that heard no speech is a successful recording of nothing, not a
/// failure, and the daemon says so by its code: what to show for it is the
/// caller's. The test panel says so in words; a note is simply not made.
#[tokio::test]
async fn no_speech_comes_back_by_its_code() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::raw(
        200,
        "text/event-stream",
        sse(&[("done", json!({ "transcription": "", "no_speech": true }))]),
    ));

    let events = drain().await;

    assert_eq!(final_of(&events[0]), Ok(&Transcript::NoSpeech));
}

/// A daemon older than `no_speech` says it with an empty transcript.
#[tokio::test]
async fn an_older_daemons_empty_transcript_is_no_speech() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::raw(
        200,
        "text/event-stream",
        sse(&[("done", json!({ "transcription": "   " }))]),
    ));

    let events = drain().await;

    assert_eq!(final_of(&events[0]), Ok(&Transcript::NoSpeech));
}

#[tokio::test]
async fn a_daemon_side_error_ends_the_stream_as_a_failure() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::raw(
        200,
        "text/event-stream",
        sse(&[("error", json!({ "message": "no model loaded" }))]),
    ));

    let events = drain().await;

    assert_eq!(
        final_of(&events[0]),
        Err(&TakeError::Failed("no model loaded".into()))
    );
}

/// A refusal before the stream opens is a JSON envelope, not SSE. Reading it
/// as an event stream would report "ended unexpectedly" and bury the reason the
/// daemon actually gave.
#[tokio::test]
async fn a_refused_recording_reports_the_daemons_reason() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::status(
        409,
        &json!({ "status": "error", "error_code": "model_not_loaded" }),
    ));

    let events = drain().await;

    assert_eq!(
        final_of(&events[0]),
        Err(&TakeError::Failed("model_not_loaded (HTTP 409)".into()))
    );
}

/// Another recording holding the microphone is told by the daemon's
/// `error_code`, whatever its message says: the Notes tab tells the user in
/// its own words.
#[tokio::test]
async fn a_take_refused_for_another_recording_says_so_by_its_code() {
    for message in [
        "recording_in_progress",
        "Recording already in progress. Please wait.",
        "",
    ] {
        let daemon = FakeDaemon::start().await;
        daemon.reply(Reply::status(
            409,
            &json!({
                "status": "error",
                "error_code": "recording_in_progress",
                "message": message,
            }),
        ));

        let events = drain().await;

        assert_eq!(
            final_of(&events[0]),
            Err(&TakeError::RecordingInProgress),
            "{message:?}"
        );
    }
}

/// The message is never read for the code: another error that only mentions
/// `recording_in_progress` in its words is a failure like any other.
#[tokio::test]
async fn a_message_that_names_the_code_is_not_the_code() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::status(
        500,
        &json!({
            "status": "error",
            "error_code": "internal",
            "message": "recording_in_progress",
        }),
    ));

    let events = drain().await;

    assert_eq!(
        final_of(&events[0]),
        Err(&TakeError::Failed(
            "internal: recording_in_progress (HTTP 500)".into()
        ))
    );
}

/// A stream that ends with neither `done` nor `error` leaves the panel waiting
/// forever unless the absence is itself reported.
#[tokio::test]
async fn a_stream_that_just_stops_is_reported_rather_than_hung_on() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::raw(
        200,
        "text/event-stream",
        sse(&[("preview", json!({ "text": "hello" }))]),
    ));

    let events = drain().await;

    assert_eq!(preview_of(&events[0]), ("hello", None));
    assert_eq!(
        final_of(&events[1]),
        Err(&TakeError::Failed(
            "transcribe stream ended unexpectedly".into()
        ))
    );
}

#[tokio::test]
async fn stopping_a_recording_posts_to_the_stop_path() {
    let daemon = FakeDaemon::start().await;

    transcribe::stop_record_command()
        .await
        .expect("recording stopped");

    let request = daemon.request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path(), "/stt/transcribe/stop");
    assert_eq!(request.json(), json!({}));
}

#[tokio::test]
async fn a_stop_the_daemon_refuses_surfaces_its_message() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "error",
        "message": "no recording in progress",
    })));

    let error = transcribe::stop_record_command()
        .await
        .expect_err("stop refused");

    assert_eq!(error.to_string(), "no recording in progress");
}
