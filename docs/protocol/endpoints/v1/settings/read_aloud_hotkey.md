# `/settings/read_aloud_hotkey`

Read, set and reset the keys the macOS shortcut listener reads aloud with. The
listener (`voice hotkey`, the app bundle's second LaunchAgent) holds two global
shortcuts: Dictate, whose keys are [`/settings/hotkey`](./hotkey.md), and Read
aloud, whose keys are this. A press of Read aloud does what `voice speak
--read` does: it speaks the selected or copied text through
[`POST /tts/speak/read`](../tts/speak/read.md), or stops the speech when
something is speaking. The listener reads this setting when it starts, and
again whenever a `settings_changed` event names `read_aloud_hotkey` (see
[`/events`](../events.md)), and swaps the shortcut it holds at once.

Linux and Windows have no listener: there the desktop, or on Windows the daemon,
binds `voice speak --read`, through [`/shortcuts`](../shortcuts.md). The setting
is stored on every platform all the same.

## The binding

Written, checked and stored as [`/settings/hotkey`](./hotkey.md#the-binding)
describes, with one more refusal: the keys Dictate has, since the listener
could not tell the two apart.

The default is `ctrl+alt+shift+space` (⌃⌥⇧Space): Dictate's default with Shift,
as Linux has Super+Shift+Space beside Super+Space. Setting the default, however
it is spelled, stores no binding, as `DELETE` does.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `GET /settings/read_aloud_hotkey`

```http
GET /settings/read_aloud_hotkey HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```json
{ "status": "success", "read_aloud_hotkey": "ctrl+alt+shift+space" }
```

`read_aloud_hotkey` is the binding set, or the default when none is. It is
always present.

## `POST /settings/read_aloud_hotkey`

```http
POST /settings/read_aloud_hotkey HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{ "read_aloud_hotkey": "cmd+shift+e" }
```

| Field               | Type   | Required | Notes                         |
|---------------------|--------|----------|-------------------------------|
| `read_aloud_hotkey` | string | yes      | A binding, as described above |

**Response (200):** the binding as stored.

```json
{ "status": "success", "read_aloud_hotkey": "shift+cmd+KeyE" }
```

Announced with `settings_changed`, `setting: "read_aloud_hotkey"`,
`feature: "tts"`.

## `DELETE /settings/read_aloud_hotkey`

Back to the default.

```json
{ "status": "success", "read_aloud_hotkey": "ctrl+alt+shift+space" }
```

Announced as `POST` is. Refused with `400 invalid_value` while Dictate has the
default keys.

**Errors (`POST`, `DELETE`):**

| HTTP | `error_code`    | Meaning                                                                       |
|------|-----------------|-------------------------------------------------------------------------------|
| 400  | `invalid_value` | Not a binding, one the listener could not use, or Dictate's; `message` says why |

**Errors (all methods):**

| HTTP | `message`         | Meaning                                 |
|------|-------------------|-----------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed` |
| 403  | `scope_denied`    | Token lacks the `settings` scope        |
