# `/settings/ready_notifications`

Whether a desktop notification says when speech to text or text to speech is
ready to use. One setting covers both features. Defaults to `true`.

The daemon sends it after it starts and loads the selected models, and after a
model is loaded, switched, or moved to another device.

| Feature        | Summary                   | Body, for example                  |
|----------------|---------------------------|------------------------------------|
| Speech to text | `Speech to text is ready` | `qwen3-asr-0.6b and s1-mini on Vulkan` |
| Text to speech | `Text to speech is ready` | `kokoro-82m on CPU`                |

The body names the models in memory and the framework they run on. For speech
to text that is the transcription model, and the post-processor when
post-processing is on. When the two run on different frameworks, each has its
own: `qwen3-asr-0.6b on Vulkan, s1-mini on CPU`. An online model reads
`nova-3, online`, or `nova-3 online, s1-mini on CPU` beside one that runs on
this computer.

1. It is sent once per feature, when every stage the user selected is up,
   however short the load was. Speech to text waits for post-processing too
   when it is on.
2. A model unloaded for being idle counts as up, since the next use loads it.
   The body then names only the models in memory.
3. A model that loads on demand after an idle unload is not announced, nor is
   one reloaded in place because an option or a key changed. Turning the idle
   unload off, which loads every selected model, is not announced either.
4. A load that fails, is cancelled, or is replaced by a newer one is not
   announced. Neither is a request for the model already loaded, nor a
   post-processor without a transcription model.

It is a desktop notification on Linux and macOS, and is never typed. On
Windows, the daemon shows no desktop notifications, so nothing is shown. Where a
notification cannot be shown, the daemon logs it at debug level.
[`/settings/notification_method`](./notification_method.md) is about failures
only, and neither setting affects the other.

Stored as `ready_notifications` in `daemon.ron`. A `daemon.ron` without it reads
as on. A change applies from the next notification.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/ready_notifications`

**Request:**

```http
POST /settings/ready_notifications HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "enabled": false
}
```

| Field     | Type | Required | Notes                                           |
|-----------|------|----------|-------------------------------------------------|
| `enabled` | bool | yes      | `true` says when a feature's models are ready.  |

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":              "success",
  "ready_notifications": false
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |

`enabled` is required and must be a bool. A malformed body (missing or wrong
type) is `400 invalid_value`, its `message` saying what did not parse; see
[error responses](../../../transport.md#error-responses).

A change is announced on `daemon_status_changed` as `settings_changed` with
`setting: "ready_notifications"`, to every client (see
[events](../events.md)).

## `GET /settings/ready_notifications`

**Request:**

```http
GET /settings/ready_notifications HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":              "success",
  "ready_notifications": true
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
