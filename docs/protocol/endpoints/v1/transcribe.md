# `POST /stt/transcribe`

> **Realtime models** (`realtime = true` in their backend configuration) are
> served by this route too. Only the daemon records: when it records with a
> realtime model, it streams the recording to the model at 16 kHz as it
> captures it, and the model's own previews come back as `preview` frames with
> `source: "stream"`. No client sends the daemon live audio. See
> [backend/contract.md: Realtime transcription](../../backend/contract.md#realtime-transcription).

Start a transcription. The same endpoint covers four use cases,
dispatched on the request body:

| Use case                                  | `audio_data`    | `stream_realtime` | `wait`   | Response shape                                          |
|-------------------------------------------|-----------------|-------------------|----------|---------------------------------------------------------|
| Daemon-mic, fire-and-forget               | absent          | (ignored)         | `false`  | `202` with `{ message: "Recording started" }`           |
| Daemon-mic, wait for final result         | absent          | `false`           | `true`   | `200 text/event-stream` with a single `event: done`     |
| Daemon-mic, stream preview + final        | absent          | `true`            | `true`   | `200 text/event-stream` with `event: preview` frames then `event: done` |
| Pre-captured audio (one-shot)             | `[f32]` present | (must be `false` or absent) | (implicit `true`) | `200` JSON with `{ "transcription": "...", "no_speech": false }` |

To stop an in-flight daemon-mic capture, see
[`POST /stt/transcribe/stop`](./transcribe/stop.md).

A daemon-mic capture stops any speech before it opens the microphone: dictating
over the voice asks it to stop, and the take must not hear it. Unlike
[`POST /tts/speak/stop`](./tts/speak/stop.md), it keeps what is held. While the
take is under way, from its start until its text is out, a
[`POST /tts/speak`](./tts/speak.md) is held and said once the take ends: see
[held while the user records](./tts/speak.md#held-while-the-user-records). A
[stream](./tts/speak/stream.md) is refused with `recording_in_progress`.

## Auth

- **Required scope:** `transcribe`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `transcribe` scope get `403 scope_denied`.

## `POST /stt/transcribe`

**Request body:**

```jsonc
{
  // Optional. Present = pre-captured audio; daemon will not touch the mic.
  // Absent = daemon captures from its own microphone.
  "audio_data":  [0.012, -0.034, …],
  "sample_rate": 16000,

  // BCP-47 tag or "auto". When omitted, the daemon supplies the configured
  // language for the active model (see /v1/settings/language and
  // /v1/stt/pipeline/{stage}/model/{model}/language); a model that doesn't support the resolved
  // value falls back to its primary_language.
  "language":    "en",

  // All remaining options are top-level fields of the request body.
  //
  // Default false. true = hold the response open until the transcription
  // is delivered (`200 text/event-stream`); false = fire-and-forget
  // (`202 { "message": "Recording started" }`, recording runs in the
  // background — stop it with POST /stt/transcribe/stop).
  "wait":            true,

  // Stream incremental `event: preview` SSE frames before the final
  // `event: done` (only with wait:true). Default: false. Independent of
  // write-mode typing.
  "stream_realtime": true,

  // Mic-capture options (ignored when audio_data is present).
  // Default false. When true the final transcription is typed into the
  // focused window via the configured WriteMethod.
  "write_mode":      false,

  // Per-request override for the configured stop mode. One of:
  //   "silence_only" | "silence_and_manual" | "manual_only"
  "stop_mode":       "manual_only",

  // Per-request override for the preview_typing config flag (on-screen
  // typing of incremental preview text).
  "preview":         true,

  // Per-request override for the start and stop cues. Absent follows the
  // configured audio theme; false plays none; true plays them even when the
  // theme is "silent", using the default theme's. The configured volume
  // still applies. Anything but a boolean is a 400.
  "audio_cues":      false,

  // Optional, on both paths. Context for this transcription alone, added to
  // the user's: the prompt after theirs, the terms after theirs. Either half
  // may be left out. Past a context's limits, or of another shape, it is a
  // 400.
  "context": {
    "prompt":     "The user is answering a question about the release notes.",
    "vocabulary": ["agy", "Antigravity"]
  }
}
```

`context` is how an app that knows what the user is about to say helps the
model hear it: the names in a document being dictated into, the terms of a
conversation the user is answering. The daemon adds it to the context the user
selected, under [the rule for a dictation's own context](./context.md#a-dictations-own-context),
and only a model that takes a context hears it. Its limits are a context's:
a 4000-character prompt, and 200 terms of 4000 characters in all. Nothing is
stored.

The body may be up to 64 MiB, which holds about ten minutes of 16 kHz
`audio_data` sent at four decimals. A larger body is refused with `413`. For
longer audio, send it in parts.

`audio_cues` changes this recording only. It never writes the configured
theme, so a client that wants a silent take does not need the `settings`
scope, and a crash mid-take leaves nothing to restore. See
[`/settings/audio_theme`](./settings/audio_theme.md).

**Response shapes** (per use case):

| Path                                | Response                                                                |
|-------------------------------------|-------------------------------------------------------------------------|
| Daemon-mic, `wait: false`           | `202` with `{ "status": "success", "message": "Recording started" }`     |
| Daemon-mic, `wait: true`, no stream | `200 text/event-stream` with a single `event: done` carrying `{ "transcription": "...", "no_speech": false }` |
| Daemon-mic, `wait: true`, streaming | `200 text/event-stream`: zero or more `event: preview` / `data: { "text": "...", "source": "..." }` blocks, then a single `event: done` / `data: { "transcription": "...", "no_speech": false }` block |
| Pre-captured (`audio_data`)         | `200` with `{ "status": "success", "transcription": "...", "no_speech": false }` |

**SSE events emitted on a streaming response:**

| `event:`   | `data:` payload                       | When                                                                  |
|------------|---------------------------------------|-----------------------------------------------------------------------|
| `preview`  | `{ "text": "hello wor…", "source": "window" }` | Streaming preview while audio keeps arriving; see [previews](#previews) for what `text` spans |
| `done`     | `{ "transcription": "hello world", "no_speech": false }` | Final transcription; stream closes after this. See [no speech](#no-speech). |
| `error`    | `{ "message": "..." }`                | Fatal error before `done`; stream closes after this                   |

The daemon also writes SSE comment frames (lines starting with `:`) —
an initial `: stream-open` right after the response headers and
periodic `: keepalive` comments every few seconds while no event is
flowing. Clients should ignore these per the SSE spec. They exist
because the daemon has long silent phases (stretches of a capture
that the model hasn't produced preview text for yet, plus the final
transcription pass after capture ends, which on CPU can run for
tens of seconds). Without the comment frames the underlying HTTP
connection would go idle and intermediaries (hyper's client, any
proxy in between) would drop it before the `done` event lands.

## No speech

A take that heard no speech is not a failure: it completes successfully, with
an empty `transcription` and `"no_speech": true`. That is the `done` frame of a
daemon-mic capture, and the JSON of pre-captured audio. `no_speech` is `false`
on every result that holds words.

`no_speech` is a code, not words. A client that tells the user nothing was
heard says it in its own words and language, keyed off this field. A daemon
older than the field omits it; there, an empty `transcription` says the same.
The [events](./events.md#no-speech) carry the same code.

## Previews

Whether `preview` frames arrive at all, and what their `text` spans, depend
on the active model, not on the request. A `stream_realtime: true` request
only asks for them. Each frame's `source` says which kind it is:

| `source`   | Produced by                                                        | `text` is                                                                 |
|------------|--------------------------------------------------------------------|---------------------------------------------------------------------------|
| `stream`   | A **realtime** model (`realtime = true` in its manifest), which streams its own incremental transcript | everything heard so far; each frame extends the one before it |
| `window`   | The daemon, for any other model, which has no incremental output: every `processing_interval_ms` it re-transcribes a sliding window of the most recent capture | only the last few seconds; each frame replaces the one before it |

A client rendering "the transcript so far" cannot do it from `window` frames,
and one showing "what was just said" gets the whole take from `stream` frames.
Neither kind is a delta, and neither is the final transcript: `done` is.

A simulated pass is a full transcription that the final pass repeats, and for
an online model a billed request whose output is then discarded. Simulation
is therefore off unless the model's manifest turns it on with
[`[[models]].force_preview_support`](../../backend/config.md#models). A take on a model
with no previews still streams normally: the response carries the keep-alive
comments and then the single `done` frame.

A daemon older than the `source` field omits it.

**Stopping early via socket disconnect:** for any `POST /stt/transcribe`
issued with `wait: true`, closing the HTTP connection acts as an
implicit stop signal — the disconnect is detected on the next SSE
write, the capture ends, and any output not yet sent is dropped.
For `wait: false` (fire-and-forget) the connection is closed *by
design* immediately after `202 Accepted`; to stop a fire-and-forget
recording use [`POST /stt/transcribe/stop`](./transcribe/stop.md).

**`POST /stt/transcribe` never doubles as a stop signal.** Issuing it
while a daemon-mic capture is already running returns
`409 recording_in_progress`. To implement toggle behavior, clients
should consult `busy` on [`GET /status`](./status.md) and
route the request to [`POST /stt/transcribe/stop`](./transcribe/stop.md)
when a capture is already in progress.

**Errors:**

| HTTP | `message`                          | Meaning                                                                |
|------|------------------------------------|------------------------------------------------------------------------|
| 400  | `stream_realtime_with_audio_data`  | Request carried both `audio_data` and `stream_realtime: true`           |
| 400  | (names the field)                  | A microphone option had an invalid value, such as an unknown `stop_mode` or a non-boolean `audio_cues`. Refused before capture, whatever `wait` is |
| 401  | `invalid_session`                  | Token unknown / expired / `exe_changed` — re-auth and retry             |
| 403  | `scope_denied`                     | Token lacks the `transcribe` scope                                      |
| 409  | `model_not_loaded`                 | No model is loaded, so no transcription is possible; load one via `POST /stt/pipeline/1/model` and retry |
| 409  | `recording_in_progress`            | A daemon-mic capture was already running; check `busy` on `/status` and call `/stt/transcribe/stop` instead |
| 429  | `rate_limited`                     | Per-client rate limit hit; back off and retry                           |
| 503  | `connection_rejected`              | Server refused the connection                                           |

When the daemon unloads idle models
([`/settings/idle_unload`](./settings/idle_unload.md)), a daemon-mic request that finds the selected model unloaded is accepted at once,
and the recording starts capturing while the model loads. `409 model_not_loaded`
then means no model is selected.

- **Previews** start once the model has loaded. A realtime model's live
  session then catches up on what was said meanwhile.
- **Stopping** before the load has finished keeps the take: its transcript is
  decoded once the model is in.
- **A load that fails** ends the take at once, since nothing it captures could
  be transcribed. It is reported like any failure after the `202`/SSE
  envelope: as the `error` event with `wait: true`, and to the user only with
  `wait: false`.
- **A request carrying `audio_data`** waits for the load and answers with the
  transcription.

When the model gives no answer for a recording, because its backend hung up or
exited, the daemon loads the model again and transcribes the recording once
more before it reports a failure.

A failure is also surfaced to the user according to the
[`/settings/notification_method`](./settings/notification_method.md) setting. With the default,
`auto`, the daemon sends a desktop notification; typing a short fixed notice
into the focused window — for example `[Super Voice: no model loaded]` — happens
only as a fallback when notification delivery fails, and only for a request
that set `write_mode: true`. A typed notice is a fixed daemon-authored string
and never carries error detail; a notification names the failure in its summary
and gives the reason in its body. The failure is still reported
normally — as the direct error response (e.g. `409 model_not_loaded`, checked
and answered before the `202`/SSE envelope for a daemon-mic capture commits)
or, once an SSE stream has started, via the `error` event — with an empty
transcription.

Once an SSE response has started (`200 text/event-stream`), late
errors arrive as an in-stream `event: error` block followed by the
connection closing.
