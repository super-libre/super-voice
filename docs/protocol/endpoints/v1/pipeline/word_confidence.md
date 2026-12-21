# `/stt/pipeline/{stage}/model/{model}/word_confidence`

Whether the daemon uses the confidence a speech model puts on each word. On by
default. Off, the daemon does not ask the model for its words, and the
post-processor gets the transcript alone.

The daemon puts each model's numbers on one scale before a post-processor sees
them (see [the contract](../../../backend/contract.md#words-for-a-post-processor)).
For that it needs two numbers for the model, and for now it has them only for
the models that were measured. A model it has none for gives the post-processor
no words for now, whatever its setting; `scaled` says which models those are.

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
  "word_confidence": { "reported": true, "scaled": true, "enabled": true }
}
```

| Field | Type | Notes |
|---|---|---|
| `reported` | bool | Whether the model reports word confidence, as its manifest declares. |
| `scaled` | bool | Whether the daemon has the two numbers it scales the model's word confidence with. For now, a model without them gives the post-processor no words. `false` from a daemon older than the field. |
| `enabled` | bool | Whether the daemon uses it. Present only when `reported` is `true`; absent, there is no setting to show. |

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
reload. The daemon publishes `settings_changed` with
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
