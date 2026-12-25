# `/stt/pipeline/{stage}/model/{model}/word_confidence`

Whether the daemon uses the confidence a speech model puts on each word. On by
default. Off, the daemon does not ask the model for its words, and the
post-processor gets the transcript alone.

The daemon puts each model's numbers on one scale before a post-processor sees
them. For that it needs two numbers for the model, which it
[measures itself](../../../backend/contract.md#scaling), once: the first time
the model is loaded, on public speech it ships. It keeps them, and measures
again when the model's backend, version or framework changes. A model not
measured yet gives the post-processor no words, whatever its setting; `scale`
says how far the daemon is with it.

Only a model declaring
[`reports_word_confidence = true`](../../../backend/config.md#word-confidence)
has the setting. A model that reports none has nothing to turn off.
[`GET /backend/list`](../backends.md) says which installed models report it, in
`models[].reports_word_confidence`.

It is stored per `(source, model)` and survives model switches.

Addressed through the stage that runs the model, like its
[language](./language.md) and its [device](./device.md). The model does not have
to be loaded. Every stage answers `GET`; a post-processor reports no confidence,
so its `reported` is `false`.

The setting is about the transcription model. Which post-processors read words is
in their own manifests, as
[`reads_word_confidence`](../../../backend/config.md#models).

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required on every request.
- A token without the `settings` scope gets `403 scope_denied`.

## `GET /stt/pipeline/{stage}/model/{model}/word_confidence`

```http
GET /stt/pipeline/1/model/qwen3-asr-1.7b/word_confidence HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```json
{
  "status": "success",
  "word_confidence": {
    "reported": true,
    "scale": "measuring",
    "clips_done": 12,
    "total_clips": 67,
    "enabled": true
  }
}
```

| Field | Type | Notes |
|---|---|---|
| `reported` | bool | Whether the model reports word confidence, as its manifest declares. |
| `scale` | string | How far the daemon is with the model's scale: `not_measured`, `measuring` or `measured`. Only a `measured` model gives the post-processor words. Present only when `reported` is `true`. |
| `clips_done` | number | While `scale` is `measuring`: how many clips of the public speech the model has heard. Measuring pauses while the user dictates, so it can stay here for a while. |
| `total_clips` | number | While `scale` is `measuring`: how many clips there are. |
| `enabled` | bool | Whether the daemon uses it. Present only when `reported` is `true`; absent, there is no setting to show. |

A model that is not loaded is `measured` when the daemon measured it on any
framework at its installed version. A model that runs online is
`not_measured`: the daemon does not measure it for now. The daemon publishes
`settings_changed` with `setting: "word_confidence"` on [`/events`](../events.md)
when it begins and when it finishes measuring a model.

## `POST /stt/pipeline/{stage}/model/{model}/word_confidence`

```http
POST /stt/pipeline/1/model/qwen3-asr-1.7b/word_confidence HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{ "enabled": false }
```

| Field     | Type | Required | Notes |
|-----------|------|----------|-------|
| `enabled` | bool | yes      | `true` to use the model's word confidence, `false` to leave it out. |

**Response (200):** the state, as `GET`. It applies from the next take, with no
reload. Turned on, a loaded model the daemon has not measured yet is measured.
The daemon publishes `settings_changed` with
`setting: "word_confidence"` on [`/events`](../events.md).

## Errors

| HTTP | `message`         | Meaning |
|------|-------------------|---------|
| 400  | `invalid_value`   | The model reports no word confidence, so there is nothing to set |
| 400  | `invalid_backend` | No backend is selected for the stage |
| 401  | `invalid_session` | Token unknown / expired / `exe_changed` |
| 403  | `scope_denied`    | Token lacks the `settings` scope |
| 404  | `unknown_stage`   | No such stage |
| 404  | `unknown_model`   | The backend filling the stage serves no such model |
