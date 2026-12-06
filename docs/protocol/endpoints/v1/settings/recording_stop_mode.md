# `/settings/recording_stop_mode`

Read and set the default stop behavior for
[`POST /stt/transcribe`](../transcribe.md) when no per-request
`stop_mode` is sent.

| Mode                 | Stops on silence (VAD) | Stops on manual signal                      |
|----------------------|------------------------|---------------------------------------------|
| `silence_only`            | yes                    | no                                          |
| `silence_and_manual` | yes                    | yes                                         |
| `manual_only`        | no                     | yes — explicit [`/stt/transcribe/stop`](../transcribe/stop.md) or socket disconnect |

Per-request overrides on `/stt/transcribe` take precedence over the
default set here.

How long a silence has to last before it stops a recording is set at
[`/settings/stop_after_silence`](./stop_after_silence.md).

Whatever the mode, a take also stops at a time limit, as if stopped by hand:
10 minutes in the modes with a manual stop, 1 minute in `silence_only`, where
nothing but silence would end it. The take is transcribed as far as it got, and
the user is told with a notification (unless `notification_method` is `off`).

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/recording_stop_mode`

**Request:**

```http
POST /settings/recording_stop_mode HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "mode": "manual_only"
}
```

| Field  | Type   | Required | Notes                                                       |
|--------|--------|----------|-------------------------------------------------------------|
| `mode` | string | yes      | One of `silence_only`, `silence_and_manual`, `manual_only`       |

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":              "success",
  "recording_stop_mode": "manual_only"
}
```

**Errors:**

| HTTP | `message`                    | Meaning                                                       |
|------|------------------------------|---------------------------------------------------------------|
| 400  | `error_code: invalid_value` | `mode` wasn't one of the three known values; `message` names it |
| 401  | `invalid_session`            | Token unknown / expired / `exe_changed`                       |
| 403  | `scope_denied`               | Token lacks the `settings` scope                              |

An unknown `mode` is **rejected** (`400`) and leaves the stored setting unchanged —
the write is not silently coerced to the default.

## `GET /settings/recording_stop_mode`

**Request:**

```http
GET /settings/recording_stop_mode HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":              "success",
  "recording_stop_mode": "silence_and_manual"
}
```

**Errors:**

| HTTP | `message`         | Meaning                                                       |
|------|-------------------|---------------------------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`                       |
| 403  | `scope_denied`    | Token lacks the `settings` scope                             |
