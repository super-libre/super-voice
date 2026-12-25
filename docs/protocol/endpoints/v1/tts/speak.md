# `POST /tts/speak`

Synthesize `text` with the active model and play it on the daemon's output
device.

The request is `text` and nothing else; see [the removed
fields](#the-removed-fields) if you are porting a client that sent more.

The request answers once the whole text is synthesized and **queued**, not when
it finishes playing. A client that disconnects before the answer does not stop
the utterance: the daemon keeps speaking either way, and
[`/tts/speak/stop`](./speak/stop.md) is what ends it early. To follow an
utterance to its end, subscribe to
[`speaking_state` and `speech_progress`](../events.md) with the
[`playback_events`](../../../scopes/playback_events.md) scope; those outlive any
one request, which is what a status widget actually needs.

**One utterance at a time, newest wins.** A `/tts/speak` while something is already
playing interrupts it — that is what "speak this instead" means. Taking the
model away does the same: unloading it, switching it, reloading it, moving it
to another device or changing its backend stops whatever it was saying rather
than waiting for it (see [`/tts/pipeline/{stage}/model`](./pipeline/model.md)).

Newest means the request that *arrived* last, not the one that got through
first. Two requests that find the model unloaded both wait for the same load,
and are ordered by when they arrived once it ends: the older one, overtaken
before it started, answers `202` with an `utterance_id` like any other and is
never spoken. A [stop](./speak/stop.md) overtakes every request that arrived
before it in the same way.

Speech that comes while the user records is the exception: it is
[held](#held-while-the-user-records), and said in order once the take ends.
Speech an assistant's session asks for over [MCP](../../../mcp.md) waits its
turn as well, behind other speech: see
[Held behind other speech](#held-behind-other-speech). A `/tts/speak` is the
user's own, so it is never held behind other speech.

When the daemon unloads idle models
([`/settings/idle_unload`](../settings/idle_unload.md)), a request that finds the selected model unloaded loads it first
and answers once it has: `409 model_not_loaded` then means no model is selected,
or the load failed. [`speaking_state`](../events.md) says the utterance started
before the load, so a widget shows the wait.

To stream text in as it is generated — an LLM reply spoken as it arrives —
use [`GET /tts/speak/stream`](./speak/stream.md) instead. This endpoint takes
complete text. To keep the audio rather than play it, use
[`POST /tts/synthesize`](./synthesize.md), under its own `synthesize` scope.

## Held while the user records

The microphone would hear speech played while the user records. So a request
that comes while a daemon-mic take is under way is held, not refused, and said
once the take ends. A take is under way from its start until its text is out:
dictation from the shortcut, [`POST /stt/transcribe`](../transcribe.md) from the
daemon's microphone, an assistant's `listen`.

1. It answers `202` with an `utterance_id` at once, as a request that started
   does. The id is the one it plays under, on [`speaking_state`](../events.md)
   and [`speech_progress`](../events.md), and nothing is said on those until it
   plays.
2. Once the take ends, held requests are said in the order they came, each
   once the one before has played to its end. An assistant's request that
   comes while they are still being said waits behind them; a `/tts/speak`,
   the user's own, plays at once.
3. At most 8 are held. Past that, the oldest is dropped. One held for more than
   4 minutes is dropped too.
4. [`POST /tts/speak/stop`](./speak/stop.md) drops everything held, as well as
   what is speaking.
5. A take that starts stops whatever is speaking, and it stays stopped: talking
   over speech asks it to stop. What is held stays held.

A failure found once a held request is said, such as no model, gets the desktop
notice described under [Errors](#errors). Its caller had its `202` already.

## Held behind other speech

Who asks for speech decides whether it cuts off what plays or waits its turn.

1. What the user asks to hear plays at once, and cuts off what plays: a
   `/tts/speak` or [`/tts/speak/read`](./speak/read.md) from the user's own
   clients, as reading a selection aloud or the app's test of a voice, and
   what the user asks an assistant's plugin for, as a reply read again with
   `/read`. Only a take holds it.
2. What an assistant's session says of its own accord through
   [MCP](../../../mcp.md#speech-waits-its-turn) waits its turn: the model's
   `speak`, a reply read aloud, a `listen`'s question, an announcement. While
   another's speech plays or waits for the model, while held speech is still
   to be said, or while the user's answer to a question is awaited, it is held
   in the same line as speech held while the user records, under the same
   rules: said first come, first said, each once the one before has played to
   its end; at most 8 held and none for more than 4 minutes; dropped by
   [`POST /tts/speak/stop`](./speak/stop.md).
3. Over the same session's own speech, it is said at once, as before: a
   session's `speak`, `listen` and reply wait for its own speech to end
   anyway.
4. Speech that asks the user something, a `listen`'s question or a reply that
   Talk answers, is followed by the user's answer, held or not. The next
   assistant speech, the same session's included, waits until the take that
   records the answer has started and its text is out. One that has not
   started 5 seconds after the speech ends is not waited for. What the user
   asks to hear does not wait for it.

## Auth

- **Required scope:** `speak`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `speak` scope get `403 scope_denied`.

## Request

```http
POST /tts/speak HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "text": "The kettle is boiling."
}
```

| Field  | Type   | Required | Meaning                                                        |
|--------|--------|----------|-----------------------------------------------------------------|
| `text` | string | yes      | What to speak. Text with nothing to say is `400 invalid_value`: empty, or no letter or digit in it once its markup is gone, as `---`. |

**That is the whole request.** How an utterance is spoken — which voice, which
language, how fast, in what manner — is the user's configuration, read per
utterance by the daemon:

| To change          | Use                                                                             |
|--------------------|----------------------------------------------------------------------------------|
| The voice          | [`POST /tts/pipeline/{stage}/model/{model}/voice`](./pipeline/voice.md) (`settings`) |
| The language       | [`POST /settings/language`](../settings/language.md) (`settings`)                 |

An app that can make the machine talk does not thereby get a say in which voice
it talks in. `speak` buys the speakers; choosing what comes out of them is a
separate grant the user makes separately.

### The removed fields

`voice`, `language`, `speed` and `instructions` used to be accepted here. A
request still carrying one is **refused**, not ignored — a client given a
different voice than it asked for has no way to find out:

```http
HTTP/1.1 400 Bad Request
Content-Type: application/json

{
  "status": "error",
  "error_code": "invalid_value",
  "message": "voice is no longer accepted on /tts/speak; how an utterance is spoken is configuration — set a voice with POST /tts/pipeline/{stage}/model/{model}/voice and a language with POST /settings/language"
}
```

A field present but `null` is not naming one: that is how a client spells "use
what is configured", which is what every request means now.

`speed` and `instructions` have no setting to move to yet. Rate and delivery are
not adjustable over the protocol until one exists.

The daemon normalizes `text` before synthesis — markup that would otherwise be
read out literally (emphasis markers, code fences, link targets, table pipes) is
stripped, and long text is split on sentence boundaries so playback can start
before the whole thing is synthesized. A line break that ends a line — a
heading, a list item, a paragraph — is a boundary too, period or no period, so
each is spoken as its own utterance rather than run into the next; a line break
that merely wraps a sentence is a space. A line with nothing to say, such as a
rule or the dashes under a table's header, is passed over, unless a
[pronunciation](../settings/pronunciations.md) gives it words. Numbers, dates,
and currency are passed through untouched: the model reads them, because a wrong
number-to-words is worse than none.

`text` is capped at **50 000 characters**, and more is refused with `400
text_too_long`. A model may declare a lower per-request cap in its manifest
(`max_input_chars`), which the daemon applies on top.

## Response (202)

```http
HTTP/1.1 202 Accepted
Content-Type: application/json

{
  "status": "success",
  "utterance_id": "utt_9f2c1e40"
}
```

`202`, not `200`: the audio has been accepted, and the device is still playing
it when you read this, or it is
[held while the user records](#held-while-the-user-records).

`utterance_id` is what correlates this call with the playback events, and what
[`/tts/speak/stop`](./speak/stop.md) reports having cancelled. It is returned from
the first version of this endpoint even though the current policy is
one-at-a-time — adding an id later would break every client written against it.

## Errors

| HTTP | `error_code`        | Meaning                                                                                     |
|------|---------------------|---------------------------------------------------------------------------------------------|
| 400  | `text_too_long`     | `text` is over the cap. `message` is `text_too_long` too. A daemon older than the code answers `invalid_value`, with the same `message`: a client that handles both reads the code, and `message` only under `invalid_value`. |
| 400  | `invalid_value`     | `text` missing or empty; a `voice` the model does not declare or whose shape it did not opt into (see [`voice_kinds`](../../../backend/config.md#voices)); or a malformed field. |
| 401  | `invalid_session`   | Token unknown / expired / `exe_changed` — re-auth and retry.                                |
| 403  | `scope_denied`      | Token lacks the `speak` scope.                                                              |
| 409  | `model_not_loaded`  | No model is loaded. Load one via [`POST /tts/pipeline/1/model`](./pipeline/model.md#post-ttspipelinestagemodel) and retry.        |
| 409  | `voice_required`    | The selected model speaks only in a voice the user chooses — its [`voice_kinds`](../../../backend/config.md#voices) offer no preset and it declares no `default_voice` — and none is chosen. Refused before the model is loaded; succeeds once a voice is set with [`POST /tts/pipeline/{stage}/model/{model}/voice`](./pipeline/voice.md). |
| 429  | `rate_limited`      | Too many requests; back off.                                                                |
| 500  | —                   | The backend failed, or the output device could not be opened. `message` carries the reason.  |

A failure the caller did not cause — no model, no voice chosen, a dead audio
device, a backend that refused — also raises a desktop notification, because a `speak` is as
likely to come from a keyboard shortcut as from an app with a UI to show the
error in. See [`/settings/notification_method`](../settings/notification_method.md).
