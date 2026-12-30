# `/settings/read_method`

Read and set where [`POST /tts/speak/read`](../tts/speak/read.md) takes the text
it speaks from. That endpoint is what a read-aloud keyboard shortcut runs, and
this is text to speech's counterpart to
[`/settings/write_method`](./write_method.md): that one decides how a
transcription reaches the screen, and this one how text on the screen reaches
the voice.

| Method      | Reads                                                                 |
|-------------|-----------------------------------------------------------------------|
| `selection` | The highlighted text. The default.                                    |
| `clipboard` | The text last copied.                                                 |

On Linux `selection` is Wayland's primary selection: whatever was last
highlighted, in any app, with nothing copied. Most apps keep that text after the
highlight is cleared, so it is the last text highlighted rather than what is
highlighted now. On a Mac it is what is highlighted now in the frontmost app,
asked of Accessibility or else copied, with the clipboard put back after (see
[`POST /tts/speak/read`](../tts/speak/read.md)). On Windows it is the same, asked
of UI Automation. `clipboard` reads only what was copied on purpose.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/read_method`

**Request:**

```http
POST /settings/read_method HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "method": "clipboard"
}
```

| Field    | Type   | Required | Notes                         |
|----------|--------|----------|-------------------------------|
| `method` | string | yes      | `selection` or `clipboard`    |

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":      "success",
  "read_method": "clipboard"
}
```

**Errors:**

| HTTP | `message`             | Meaning                                       |
|------|-----------------------|-----------------------------------------------|
| 400  | `error_code: invalid_value` | `method` wasn't `selection` or `clipboard`; `message` names it |
| 401  | `invalid_session`     | Token unknown / expired / `exe_changed`       |
| 403  | `scope_denied`        | Token lacks the `settings` scope              |

An unknown `method` is **rejected** (`400`) and leaves the stored setting
unchanged. The write is not silently coerced to the default.

## `GET /settings/read_method`

**Request:**

```http
GET /settings/read_method HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":      "success",
  "read_method": "selection"
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
