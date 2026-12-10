# `/settings/assistants_muted`

Whether the user muted every assistant. Defaults to `false`.

While it is on, every session of every assistant, and of every key made by
hand, is quiet, as a [muted session](../assistants.md#patch-assistantssessions)
is, whatever its own `muted` and its assistant's `speaks_aloud` say:

1. The model's `speak` says nothing. It answers "Not said: the user muted
   speech for this session. Answer in writing." This is not an error.
2. A `listen` with a question is refused, and asks the model to ask in
   writing. A `listen` with no question still records.
3. A reply to a spoken prompt is not read aloud: `turn` `reply` answers
   `{"read": false, "muted": true}`.
4. `announce` says nothing.
5. A spoken prompt gets no note that its reply is read aloud.
6. What the user asks to hear still plays: Talk, a reply read again, any
   `speak` with `asked: true`.

Turning it on stops the speech the sessions are making now. A session's
`status` says `muted` while it is on. The user's own clients, which reach the
MCP server with a session token rather than a key, are not muted by it.

[`GET /assistants`](../assistants.md#get-assistants) says it as a top-level
`muted`, absent while it is off, and the
[`assistants` topic](../events.md#assistants) says `assistants_changed` when
it changes.

Stored as `assistants.muted` in `daemon.ron`. A `daemon.ron` without it, such
as one from a release before it, reads as off. The next call reads it.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/assistants_muted`

**Request:**

```http
POST /settings/assistants_muted HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "enabled": true
}
```

| Field     | Type | Required | Notes                                         |
|-----------|------|----------|-----------------------------------------------|
| `enabled` | bool | yes      | `true` mutes every assistant, `false` unmutes them. |

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":           "success",
  "assistants_muted": true
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |

`enabled` is required and must be a bool. A malformed body (missing or wrong
type) is `400 invalid_value`, its `message` saying what did not parse, the
same as [`/settings/preview_typing`](./preview_typing.md); see
[error responses](../../../transport.md#error-responses).

A change is announced on `daemon_status_changed` as `settings_changed` with
`setting: "assistants_muted"`, to every client, and on the `assistants` topic
as `assistants_changed` (see [events](../events.md)).

## `GET /settings/assistants_muted`

**Request:**

```http
GET /settings/assistants_muted HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":           "success",
  "assistants_muted": true
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
