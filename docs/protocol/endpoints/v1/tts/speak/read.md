# `POST /tts/speak/read`

Read text from the screen and speak it, like [`POST /tts/speak`](../speak.md).
Where it reads from is the user's read method,
[`/settings/read_method`](../../settings/read_method.md): `selection`, the
highlighted text, or `clipboard`, the text last copied. The request carries no
text. Which text is read is the user's choice, like the voice.

This is what a read-aloud keyboard shortcut runs. `voice speak --read` runs it,
and the installer binds that to Super+Shift+Space on COSMIC. On Windows the
daemon runs it on Win+Alt+Shift+Space ([`/shortcuts`](../../shortcuts.md)). On a
Mac the shortcut listener (`voice hotkey`) runs it on its Read aloud keys,
[`/settings/read_aloud_hotkey`](../../settings/read_aloud_hotkey.md).

**Every refusal is also a desktop notification**, unless
[`/settings/notification_method`](../../settings/notification_method.md) is
`off`. Nobody is looking at a shortcut's response, so the user hears nothing and
sees why: nothing to read, too much to read, the text could not be read, and
every failure `POST /tts/speak` notifies on its own (no model loaded, the audio
device, the backend). On Windows the daemon shows no notifications, so it only
logs why.

**Not a toggle.** Like `POST /tts/speak`, it interrupts whatever is playing. A
shortcut that should fall silent on a second press reads `busy` on
[`GET /status`](../../status.md) first, and calls
[`POST /tts/speak/stop`](./stop.md) when it is `true`. `voice speak --read` does
exactly that.

**Held while the user records.** The text is read at once, and said once the
take ends, as a `POST /tts/speak` is
([held while the user records](../speak.md#held-while-the-user-records)).

On Linux the text is read through Wayland's data-control protocol
(`ext_data_control_v1`, or `zwlr_data_control_v1`) where the compositor offers
it. COSMIC offers both, and so do KDE Plasma and wlroots compositors.

GNOME offers neither. There the daemon reads the clipboard through the desktop
portal (`org.freedesktop.portal.Clipboard`), on the `RemoteDesktop` session it
also types through. The first read, or the first dictation that types, opens it,
and GNOME asks the user once, in one dialog, to allow remote interaction and
clipboard access. With clipboard access switched off, the request fails with
`500`, and the next one asks again. The portal has no primary selection, so for
`selection` the daemon saves the clipboard, presses Ctrl+Insert through the
session, waits up to 500 ms for the copy, reads it, and puts the saved clipboard
back: the daemon owns the clipboard with the same content and hands it to whoever
pastes, until something else is copied. A clipboard of more than 32 MiB is not
put back, and the copy stays on it.

Ctrl+Insert, not Ctrl+C: it copies in GTK and Qt apps, Firefox and Chromium,
and in a terminal it does not interrupt the program running there. The session
presses it on a virtual keyboard of its own, so the user's keyboard needs no
Insert key.

On a Mac, `clipboard` is the general pasteboard's text. `selection` is asked of
Accessibility first: the focused element's selected text. Many apps (browsers,
Electron apps) don't answer it, so then the daemon saves the clipboard, sends
⌘C to the frontmost app, waits up to 300 ms for the copy, reads it, and puts the
saved clipboard back. Both need the daemon to hold Device Control (Accessibility
before macOS 27); without it the request is refused with `409 not_allowed`, and
`message` says where to switch it on. While another app has secure keyboard
entry on (a password field), no ⌘C is sent, and the request is refused with
`409 secure_input`, saying what to do instead.

On Windows, `clipboard` is the clipboard's text. `selection` is asked of UI
Automation first: the text selected in the element that has the focus. For an
app that doesn't answer it, or says nothing is selected, the daemon waits until
the user lets go of the shortcut's keys, saves the clipboard, presses
Ctrl+Insert, waits up to 500 ms for the copy, reads it, and puts the saved
clipboard back. The copy is replaced too soon for Windows' clipboard history to
keep it, and what is put back is marked to stay out of the history, which has it
already. When the user still holds the keys after 10 seconds, nothing is copied,
and the request fails with `500`. A password field is never read: with the focus
in one, the request is refused with `409 nothing_to_read`. An app that runs as
administrator can't be read, since Windows keeps other programs out of it.

Each refusal the user can fix has a code of its own, and a `message` that says
how, fit to show as it is: `nothing_to_read`, `not_allowed` and `secure_input`.
`voice speak --read` and the Mac's shortcut listener print or log just that
`message`. Too much text is `400 text_too_long`, whose `message` is the code
again, so a client says that one in its own words.

## Auth

- **Required scope:** `speak`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `speak` scope get `403 scope_denied`.

## Request

```http
POST /tts/speak/read HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

No request body.

## Response (202)

```http
HTTP/1.1 202 Accepted
Content-Type: application/json

{
  "status": "success",
  "utterance_id": "utt_9f2c1e40"
}
```

The same as [`POST /tts/speak`](../speak.md#response-202): the text was read,
and the utterance is queued and playing out, or held until the take ends.

## Errors

| HTTP | `error_code`       | Meaning                                                                      |
|------|--------------------|------------------------------------------------------------------------------|
| 400  | `text_too_long`    | More than one utterance may be: over 50 000 characters. `message` is `text_too_long` too; a daemon older than the code answers `invalid_value` with that `message` |
| 401  | —                  | `invalid_session`: token unknown / expired / `exe_changed`                   |
| 403  | —                  | `scope_denied`: token lacks the `speak` scope                                |
| 409  | `nothing_to_read`  | Nothing selected, or nothing copied, or only something that is not text      |
| 409  | `not_allowed`      | On a Mac: the daemon may not read the selection. `message` says to switch on Super Voice under Device Control (Accessibility before macOS 27) |
| 409  | `secure_input`     | On a Mac: another app has secure keyboard entry on, so the selection could not be copied |
| 409  | `model_not_loaded` | No text to speech model is loaded                                            |
| 409  | `voice_required`   | The selected model speaks only in a voice the user chooses, and none is chosen |
| 429  | —                  | `rate_limited`: too many requests; back off                                  |
| 500  | `internal`         | The text could not be read (`could_not_read: …`), or speaking failed         |
