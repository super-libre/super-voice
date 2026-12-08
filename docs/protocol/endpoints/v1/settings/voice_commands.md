# `/settings/voice_commands`

The phrases each voice command listens for. A voice command is words said in
a take that ask Super Voice for something instead of being typed, sent or
returned. It applies to every take the daemon transcribes: a dictation started
with a shortcut, one from an app through
[`/stt/transcribe`](../transcribe.md), and an assistant's `listen` through
[MCP](../../../mcp.md).

| Command          | Default phrases (English)                 | Default phrases (French)             | Default phrases (Spanish)              | What it does |
|------------------|-------------------------------------------|--------------------------------------|----------------------------------------|--------------|
| `keep_listening` | `hang on`, `wait`, `hold on`              | `attends`, `attendez`, `une seconde` | `espera`, `un momento`, `aguarda`      | A take that stops on silence and ends with one of these goes on recording. The phrase is dropped, the words before it are kept, and the next part may wait up to a minute for the user to go on. The parts are joined with a space into one transcript, typed, sent or returned once. It can happen again in the same take, up to 10 parts. Only in a stop mode that listens for silence (`silence_only`, `silence_and_manual`): a take stopped by hand, or by its limit, ends there. |
| `repeat`         | `repeat`, `say that again`, `come again`  | `répète`, `répétez`, `redis`         | `repite`, `repítelo`, `otra vez`       | A take that is nothing but one of these asks for the last thing said again: an assistant's `listen` asks its question again and listens again, up to 3 times, and the model never sees it; a prompt said aloud, or dictated into an assistant's prompt box, reads that session's last reply aloud again, as `/read` does, and never reaches the assistant ([MCP `turn`](../../../mcp.md)). "Can you repeat the test?" is a prompt. |

Between the parts of a take that keeps listening the user hears the end cue,
as the silence stops a part, then the start cue, once the phrase is heard and
the microphone is open again. The microphone is closed while a part is
transcribed. The widget events follow the parts: each opens with
`recording_started` and closes with `recording_stopped` and
`transcribing_started`, and the take ends once, with `final_stt` and
`transcribing_stopped`.

Phrases match by their words: case, punctuation and spacing don't matter, and
only whole words match (`wait` is not the end of `await`). A command uses the
defaults for `language` until its phrases are set, and again once they are
reset. `language` is the [primary language](./language.md) when one is set,
else the system's (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, then `LANG`), as its
base language (`fr` for `fr-CA`). A language Super Voice has no defaults for
uses English's.

Phrases are matched on what the model heard, before the user's
[corrections](./corrections.md) and the post-processor. A keep-listening phrase
is found in each part's own transcript, and the corrections then apply once,
to the joined one. A take that is nothing but a repeat phrase is passed on as
heard, neither corrected nor post-processed, so neither can keep it from
reading as the command.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `GET /settings/voice_commands`

**Request:**

```http
GET /settings/voice_commands HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status": "success",
  "voice_commands": {
    "language": "en",
    "repeat": {
      "phrases": ["repeat", "say that again", "come again"],
      "default": true
    },
    "keep_listening": {
      "phrases": ["one moment"],
      "default": false
    }
  }
}
```

| Field                            | Type     | Notes                                                                         |
|----------------------------------|----------|-------------------------------------------------------------------------------|
| `voice_commands.language`        | string   | The language whose defaults a command uses until its phrases are set.        |
| `voice_commands.<command>.phrases` | string[] | The phrases in force, as written. Empty turns the command off.             |
| `voice_commands.<command>.default` | bool     | Whether they are the defaults for `language`, which follow it.              |

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |

## `POST /settings/voice_commands`

Sets one command's phrases, or resets them to the defaults.

**Request:**

```http
POST /settings/voice_commands HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "command": "keep_listening",
  "phrases": ["one moment", "let me think"]
}
```

| Field     | Type             | Required | Notes                                                                                     |
|-----------|------------------|----------|-------------------------------------------------------------------------------------------|
| `command` | string           | yes      | `repeat` or `keep_listening`.                                                             |
| `phrases` | string[] \| null | yes      | The phrases, or `null` for the defaults for the language. An empty list turns it off.    |

Phrases are kept as written, trimmed, without empty ones, and without one that
has the same words as one before it. A command takes up to 20 phrases, each up
to 8 words and 80 characters.

**Response (200):** every command's phrases, as `GET` answers them.

**Errors:**

| HTTP | `message`                   | Meaning                                                                                                     |
|------|-----------------------------|-------------------------------------------------------------------------------------------------------------|
| 400  | `error_code: invalid_value` | A phrase with no words, one too long, too many phrases, or a phrase the other command has; `message` says which |
| 400  | `error_code: invalid_value` | A malformed body: `command` unknown, `phrases` missing or not a list of strings or `null`                   |
| 401  | `invalid_session`           | Token unknown / expired / `exe_changed`                                                                     |
| 403  | `scope_denied`              | Token lacks the `settings` scope                                                                            |

A refused list leaves the stored phrases unchanged.

A change is announced as `settings_changed` with `setting: "voice_commands"` on
[`/events`](../events.md), with no feature: both features use the commands. A
change of the primary language changes the defaults too, and is announced as
`language`.
