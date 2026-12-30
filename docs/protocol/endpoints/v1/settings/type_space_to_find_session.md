# `/settings/type_space_to_find_session`

Whether a dictation started with Super Voice's shortcut types a space into the
focused window as the microphone opens, to find the assistant session the user
is in. Defaults to `true`.

A terminal learns it has the focus only from a key, so an assistant session
the user clicked into without typing has not claimed the focus, and one they
typed in a few seconds before still holds it. With this on, the session whose
prompt box has the focus claims the dictation on the space, so the dictation
is heard with that session's context and sent from there by itself (see
[`session`'s `focus`](../../../mcp.md#the-plugins-tools)). Its words then go
to the session's prompt box through its plugin, not typed where the focus is
when the take ends (see
[a dictation goes to its session's prompt box](../../../mcp.md#a-dictation-goes-to-its-sessions-prompt-box)). The space is typed
once the user has let go of the shortcut's keys: a space typed while Space is
still down is dropped, and one typed while Super is still down makes the
shortcut again. When the shortcut is the daemon's own through the
`GlobalShortcuts` portal (see [shortcuts](../shortcuts.md)), the portal says
when it comes up, and the space is typed 150 ms after that, so Super, which
GNOME does not wait for, is up too. On Windows the daemon sees the keys come up
itself, and the space is typed 150 ms after the last of them. When the shortcut
is still down 2 seconds after its press, or the portal says it was pressed again
before it came up, no space is typed, and the dictation is for the session that holds the focus, as
with this off. A dictation started any other way, such as
by COSMIC's shortcut, which runs `voice`, is not told when the keys come up,
and types the space 300 ms after it starts. A desktop's portal that has not
said a shortcut came up since the daemon started is treated the same way. It
is typed as the Space key itself, not a character. The daemon waits up to 1
second from the space for a claim. When one comes, it erases the space with a
backspace at once. When none comes, it erases the space when the second ends.
Either way it sends one backspace, before any of the dictation's words are
typed or go to the prompt box. When no space is typed, no backspace is sent. Recording does not wait:
the microphone opens at once.

A stop that comes within 500 ms of the space does nothing, and says so
([`POST /stt/transcribe/stop`](../transcribe/stop.md)): it is the shortcut
again, from a user who held Super past the space.

The space is a real key. Text that is selected in the focused window is
replaced by it. In a window that is not a text field, Space can act, for
example scrolling a page or pausing a video. A take whose words are not typed
into a window (`write_mode: false` on
[`POST /stt/transcribe`](../transcribe.md)) types no space.

Stored as `assistants.type_space_to_find_session` in `daemon.ron`, written
whether it is on or off. A `daemon.ron` without it, such as one from a release
before it, reads as on. The next dictation reads it.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/type_space_to_find_session`

**Request:**

```http
POST /settings/type_space_to_find_session HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "enabled": true
}
```

| Field     | Type | Required | Notes                                                                  |
|-----------|------|----------|------------------------------------------------------------------------|
| `enabled` | bool | yes      | `true` types a space as a shortcut dictation starts, then erases it. |

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":                     "success",
  "type_space_to_find_session": true
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|--------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |

`enabled` is required and must be a bool. A malformed body (missing or wrong
type) is `400 invalid_value`, its `message` saying what did not parse, the
same as [`/settings/preview_typing`](./preview_typing.md); see
[error responses](../../../transport.md#error-responses).

A change is announced on `daemon_status_changed` as `settings_changed` with
`setting: "type_space_to_find_session"`, to every client (see
[events](../events.md)).

## `GET /settings/type_space_to_find_session`

**Request:**

```http
GET /settings/type_space_to_find_session HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status":                     "success",
  "type_space_to_find_session": true
}
```

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|--------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
