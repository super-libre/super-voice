# `/shortcuts`

Super Voice's keyboard shortcuts on this desktop: where each one stands, adding
one, and removing one. The daemon owns them, so every client sees the same
answer, and a client that cannot write desktop settings, like a sandboxed app,
can still add one. On a Mac, [`/shortcuts/pause`](#shortcutspause) lets go of
the shortcuts while an app records new keys for one.

| `id`         | Does                                   | Its keys          | What it runs           |
|--------------|----------------------------------------|-------------------|------------------------|
| `dictate`    | Record, transcribe, and type the text  | Super+Space       | `voice record --write` |
| `read_aloud` | Read the selected or copied text aloud | Super+Shift+Space | `voice speak --read`   |

How the daemon puts a shortcut on the desktop is the `method`:

| `method`  | Desktop                                     | What the daemon does                                                                                   |
|-----------|---------------------------------------------|--------------------------------------------------------------------------------------------------------|
| `cosmic`  | COSMIC                                      | Writes an entry to COSMIC's custom shortcuts, which runs the command.                                 |
| `portal`  | One with the `GlobalShortcuts` portal, such as KDE Plasma, GNOME or Hyprland | Binds it in a portal session it holds, and runs the command when it is pressed. |
| `manual`  | Any other                                   | Nothing. The user binds `command` in the desktop's own keyboard settings.                             |

`removable` says whether `DELETE /shortcuts/{id}` takes a shortcut off the
desktop, so a client offers to remove one. It is true on COSMIC, and through the
portal on KDE Plasma and GNOME. Through the portal elsewhere it is false: see
below.

`desktop` is the desktop the daemon runs in, as `XDG_CURRENT_DESKTOP` names it,
such as `GNOME`, `KDE` or `ubuntu:GNOME`, and empty when that is not set. A client
can say by it where the user finds a shortcut in the desktop's settings: GNOME
keeps an app's shortcuts on the app's page in its Settings, under Apps.

Each shortcut's `state`:

| `state`     | Meaning                                                                                   |
|-------------|-------------------------------------------------------------------------------------------|
| `installed` | Set up, on `keys`. Those can be other keys than its own, if the user rebound it.         |
| `missing`   | Not set up, and `keys` are free. `POST /shortcuts/{id}` adds it.                         |
| `taken`     | Not set up, and another shortcut holds `keys`. The user binds `command` to other keys.   |
| `manual`    | The `manual` method: the user binds `command` in the desktop's settings.                 |

The daemon asks the desktop on every request, so a shortcut changed in its
settings shows here at once.

### Through the portal

The portal keeps a shortcut only while the daemon holds the session it is bound
in. So the daemon keeps the ones the user added in its config, by desktop
(`XDG_CURRENT_DESKTOP`), and binds them again at every start on that desktop.
One added on another desktop is left for that one: binding it would have this
desktop ask the user about it, unasked. It registers as the app, `super-voice-app`, so
the desktop names Super Voice in its dialog and its shortcut settings. The portal
registers that id only when it finds `super-voice-app.desktop`, and the program it
runs on the portal's own `PATH`. Otherwise it finds an id itself, from the systemd
unit the daemon runs in, and the daemon logs a warning naming that id.

1. The desktop may ask the user before it binds one, in a dialog of its own,
   and may put it on other keys than it asked for. `keys` are the desktop's
   description of the keys it is on, like `Meta+Space`, and empty when it does
   not say. KDE Plasma takes its dialog's Cancel as binding the shortcut with
   no keys, so on KDE one bound with none is `shortcut_refused`, and KDE is
   told to forget it.
2. On Hyprland nothing is bound until the user binds
   `super-voice-app:dictate` or `super-voice-app:read_aloud` to keys in its
   config, with `global`.
3. The portal cannot unbind a shortcut, and the desktop keeps one in its own
   settings, keys and all, until the user removes it there.
   1. On KDE Plasma, `DELETE` also tells KDE's shortcut service to forget it,
      so it leaves KDE's settings and frees its keys. KDE's own settings
      cannot remove a shortcut while the daemon holds it: they hide it until
      they reload, and it keeps working.
   2. On GNOME, `DELETE` also takes it out of GNOME's record of the app's
      shortcuts, which its Settings lists under Apps, as Settings' own
      "Remove All Shortcuts" does for all of them.
   3. Elsewhere a shortcut is changed or removed in the desktop's settings,
      and `removable` is false. `DELETE` only stops Super Voice binding it.
4. At each start the daemon binds the saved shortcuts again, and forgets one
   the user removed in the desktop's settings, so `GET /shortcuts` lists it
   as `missing` again:
   1. KDE Plasma says which it kept before they are bound, so only those are
      bound.
   2. GNOME lists nothing until a bind, so every saved one is bound, and
      GNOME asks again in its dialog for one removed in its settings. One the
      user turns down there is forgotten.
   3. Hyprland lists nothing until a bind either, so every saved one is
      bound. Its portal keeps a shortcut registered for the app until
      Hyprland quits, and leaves one registered in an earlier session out of
      a new session's list, though the bind answers it and its presses
      arrive. So on Hyprland the daemon counts what the bind answered as
      bound too, after a change or a restart of the daemon alike.
5. GNOME switches the input source on Super+Space, and back on
   Super+Shift+Space, and its own binding gets a press before Super Voice's.
   So, as Dictate's entry does on COSMIC, the daemon takes a shortcut's keys
   from GNOME's input-source switching before it binds the shortcut, at each
   add and each start, and gives them back once it no longer binds it.
   Input-source switching keeps its other keys, such as the keyboard's own
   switch key. Only keys the daemon took are given back: ones the user freed
   stay free.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `GET /shortcuts`

```http
GET /shortcuts HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```json
{
  "status": "success",
  "method": "cosmic",
  "removable": true,
  "desktop": "COSMIC",
  "shortcuts": [
    { "id": "dictate",    "state": "installed", "keys": "Super+Space",       "command": "voice record --write" },
    { "id": "read_aloud", "state": "missing",   "keys": "Super+Shift+Space", "command": "voice speak --read" }
  ]
}
```

## `POST /shortcuts/{id}`

Add the shortcut on its own keys. Adding one that is set up already changes
nothing and succeeds. No request body. Answers the whole list, as
`GET /shortcuts` does.

It is never added on keys another shortcut holds. On COSMIC, the entry runs the
`voice` installed beside the daemon.

Through the portal, the request waits on the desktop's answer, up to 60 seconds,
since the desktop may ask the user first.

**Errors:**

| HTTP | `error_code`            | Meaning                                                                 |
|------|-------------------------|-------------------------------------------------------------------------|
| 404  | `not_found`             | No shortcut has that id (`unknown_shortcut`)                            |
| 409  | `shortcut_keys_taken`   | Another shortcut holds its keys. Bind `command` to other keys instead.  |
| 409  | `shortcuts_unsupported` | The `manual` method: bind `command` in the desktop's settings instead.  |
| 409  | `shortcut_refused`      | The user said no in the desktop's dialog. Asking again asks again.      |
| 500  | `internal`              | The desktop's settings could not be changed                             |

## `DELETE /shortcuts/{id}`

Remove the shortcut, from whatever keys it is on. Removing one that is not set
up changes nothing and succeeds. Answers the whole list.

On COSMIC, removing `dictate` hands Super+Space back to COSMIC's own binding for
it, switching the input source. Through the portal on KDE Plasma, KDE's shortcut
service forgets it, and on GNOME it is taken out of GNOME's record of the app's
shortcuts. Through the portal elsewhere, it only stops Super Voice binding it:
the desktop keeps it until the user removes it in its own settings.

**Errors:**

| HTTP | `error_code` | Meaning                                       |
|------|--------------|-----------------------------------------------|
| 404  | `not_found`  | No shortcut has that id (`unknown_shortcut`)  |
| 500  | `internal`   | The desktop's settings could not be changed   |

## `/shortcuts/pause`

On a Mac the shortcuts are held by the shortcut listener (`voice hotkey`), a
process of its own that listens for the keys in
[`/settings/hotkey`](./settings/hotkey.md) (Dictate) and
[`/settings/read_aloud_hotkey`](./settings/read_aloud_hotkey.md) (Read aloud).
macOS hands it those keys before any app sees them. So while an app records new
keys for a shortcut, a press of keys the listener holds would start a recording
or read aloud, and never reach the app: the app could not say that Read aloud
already has the keys pressed for Dictate.

So the app pauses the listener while it records. The listener lets go of every
key it holds, and takes them again when the pause ends.

1. `POST /shortcuts/pause` pauses it, or renews the pause. A pause lasts 30
   seconds unless it is renewed, so a client renews it every 10 seconds while it
   records.
2. `DELETE /shortcuts/pause` ends it, when the recording is done or cancelled,
   or the window that recorded is gone.
3. A client that stops renewing, by crashing or quitting, leaves the shortcuts
   off for no longer than the 30 seconds. Then the daemon ends the pause itself.
4. A pause that begins is announced on [`/events`](./events.md) as a
   `daemon_status_changed` of status `shortcuts_paused`, and its end as
   `shortcuts_resumed`. A renewal announces nothing. Each names no feature.
5. The listener reads `GET /shortcuts/pause` whenever it reaches the daemon, so
   a pause that began while it could not hear the events is not missed. It
   takes its keys again when it loses the daemon.

Linux has no listener: there the desktop holds the shortcuts, and a pause
changes nothing for them.

Every method answers where the pause stands:

```json
{ "status": "success", "paused": true, "seconds_left": 30 }
```

| Field          | Meaning                                                                 |
|----------------|-------------------------------------------------------------------------|
| `paused`       | Whether the listener holds no keys now.                                 |
| `seconds_left` | How long the pause lasts unless it is renewed, in whole seconds. `0` when not paused. |

### `GET /shortcuts/pause`

Where the pause stands.

### `POST /shortcuts/pause`

Pause, or renew the pause, for 30 seconds from now. No request body.

### `DELETE /shortcuts/pause`

End the pause. Ending one that is not on changes nothing and succeeds.

## Errors on every route

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
| 429  | `rate_limited`    | Too many requests; back off              |
