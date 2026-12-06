# `/settings/stop_after_silence`

How long the user stays silent, after speaking, before a recording stops by
itself, in milliseconds. Defaults to `3000`.

It applies when the [recording stop mode](./recording_stop_mode.md) listens
for silence: `silence_only` and `silence_and_manual`. In `manual_only` nothing
stops on silence, and the value is kept for when it does. A change applies from
the next recording on; one in progress keeps the value it started with.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/stop_after_silence`

**Request:**

```http
POST /settings/stop_after_silence HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "after_ms": 2500
}
```

| Field      | Type    | Required | Notes                                                         |
|------------|---------|----------|---------------------------------------------------------------|
| `after_ms` | integer | yes      | Milliseconds of silence, from `500` to `60000`.               |

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":                "success",
  "stop_after_silence_ms": 2500
}
```

**Errors:**

| HTTP | `message`                   | Meaning                                                    |
|------|-----------------------------|------------------------------------------------------------|
| 400  | `error_code: invalid_value` | `after_ms` outside `500..=60000`; `message` says the range |
| 401  | `invalid_session`           | Token unknown / expired / `exe_changed`                    |
| 403  | `scope_denied`              | Token lacks the `settings` scope                           |

A value outside the range is refused and leaves the stored setting unchanged.
A malformed body (missing, negative or not an integer) is also `400
invalid_value`, its `message` saying what did not parse; see
[error responses](../../../transport.md#error-responses).

A change is announced as `settings_changed` with `setting:
"stop_after_silence"` and `feature: "stt"` on [`/events`](../events.md).

## `GET /settings/stop_after_silence`

**Request:**

```http
GET /settings/stop_after_silence HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":                "success",
  "stop_after_silence_ms": 3000
}
```

The value is the one recordings use. One stored in the config file outside the
range reads back as the nearest end of it.

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
