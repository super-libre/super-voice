# `/stt/pipeline/{stage}/model/{model}/word_confidence`

Whether the daemon uses the confidence a speech model puts on each word, when
that confidence is **raw**: the model's own number, not a measured chance. On by
default. Off, the daemon does not ask the model for its words, and the
post-processor gets the transcript alone.

Only a model declaring
[`word_confidence = "raw"`](../../../backend/config.md#word-confidence) has the
setting. A calibrated model's confidence is always used, and a model that reports
none has nothing to turn off. [`GET /backend/list`](../backends.md) says which
kind each installed model has, in `models[].word_confidence`.

It is stored per `(source, model)` and survives model switches. When a model
later becomes calibrated, a stored "off" stays stored and has no effect.

Addressed through the stage that runs the model, like its
[language](./language.md) and its [device](./device.md). The model does not have
to be loaded. Every stage answers `GET`; a post-processor reports no confidence,
so its `kind` is `"none"`.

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
  "word_confidence": { "kind": "raw", "use_raw": true }
}
```

| Field | Type | Notes |
|---|---|---|
| `kind` | string | `"calibrated"`, `"raw"` or `"none"`. |
| `use_raw` | bool | Whether the raw confidence is used. Present only for `"raw"`; absent, there is no setting to show. |

## `POST /stt/pipeline/{stage}/model/{model}/word_confidence`

```http
POST /stt/pipeline/1/model/qwen3-asr-1.7b/word_confidence HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{ "use_raw": false }
```

| Field     | Type | Required | Notes |
|-----------|------|----------|-------|
| `use_raw` | bool | yes      | `true` to use the model's raw confidence, `false` to leave it out. |

**Response (200):** the state, as `GET`. It applies from the next take, with no
reload. The daemon publishes `settings_changed` with
`setting: "word_confidence"` on [`/events`](../events.md).

## Errors

| HTTP | `message`         | Meaning |
|------|-------------------|---------|
| 400  | `invalid_value`   | The model's confidence is not raw, so there is nothing to set |
| 400  | `invalid_backend` | No backend is selected for the stage |
| 401  | `invalid_session` | Token unknown / expired / `exe_changed` |
| 403  | `scope_denied`    | Token lacks the `settings` scope |
| 404  | `unknown_stage`   | No such stage |
| 404  | `unknown_model`   | The backend filling the stage serves no such model |
