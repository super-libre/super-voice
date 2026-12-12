# `/assistants`

The AI assistants Super Voice connects to, so they can speak to the user and
hear them through Super Voice's MCP server ([`/mcp`](../../mcp.md)): where each
one stands, connecting one, disconnecting one, updating its plugin, whether
Super Voice says aloud when it needs the user, and how long its exchanges with
the user take. Also the
keys made by hand, for any other MCP client.

The daemon owns them, as it owns the [keyboard shortcuts](./shortcuts.md). It
makes each assistant a key of its own and writes Super Voice into the
assistant's config, so every client sees the same answer, and a client that
cannot write another program's files, like a sandboxed app, can still connect
one.

| `id`          | Assistant   | How Super Voice gets in                                                                 | How it gets its key                          |
|---------------|-------------|-----------------------------------------------------------------------------------------|----------------------------------------------|
| `claude-code` | Claude Code | Super Voice's plugin, from a marketplace the daemon writes to `~/.local/share/super-voice/assistants/claude-code`, with `claude plugin install`. Claude Code reads it in place from there. | Set as the plugin's secret option `key`, with `claude plugin configure --values-stdin`, which Claude Code keeps with its credentials. |
| `codex`       | Codex       | An entry in `$CODEX_HOME/config.toml`, or `~/.codex/config.toml`, and Super Voice's plugin, from a marketplace the daemon writes to `~/.local/share/super-voice/assistants/codex`, with `codex plugin add`. Codex runs the plugin's hooks once the user trusts them in `/hooks`. | Written into the entry, as its `http_headers`. |
| `opencode`    | OpenCode    | An entry in its global `opencode.json`, under `$XDG_CONFIG_HOME/opencode`, or `~/.config/opencode`, and Super Voice's plugin, written to `plugins/super-voice` beside it, which OpenCode loads by itself. | Written into the entry, which the plugin reads too. |
| `antigravity` | Antigravity CLI (`agy`) | An entry in `~/.gemini/config/mcp_config.json`, which the Antigravity App and IDE read too, and Super Voice's plugin, written to `~/.local/share/super-voice/assistants/antigravity` and installed with `agy plugin install`. Its hooks run `voice assistant-hook antigravity <event> --plugin-version <version>`. | Written into the entry. The hooks get it from `voice`. |

The entry is named `super-voice` in every file, and everything else in the file
is kept. `OpenCode`'s file is edited in place, so its comments and trailing
commas stay. Any other JSON file with them is refused rather than rewritten,
since rewriting it would lose them.

Each plugin carries the version of the daemon that wrote it: in its manifest
for Claude Code, Codex and the Antigravity CLI, so an assistant that keeps a
plugin per version takes a new release's, and in a `version.json` beside
OpenCode's. A plugin is out of date whenever the assistant has another version
than the daemon's own, and [updating it](#post-assistantsidplugin) writes and
installs the daemon's again. Disconnecting uninstalls the plugin too.

Each assistant's `state`:

| `state`     | Meaning                                                                                       |
|-------------|-----------------------------------------------------------------------------------------------|
| `not_found` | The daemon finds neither its program nor its config. It cannot be connected.                  |
| `found`     | It is here, and Super Voice is not in its config with a key of its own. It can be connected.  |
| `connected` | Super Voice is in its config, and the daemon holds its key.                                   |

The daemon looks for an assistant's program on its own `PATH`, then in the
directories assistants install to that a service's `PATH` usually lacks:
`~/.local/bin`, `~/.npm-global/bin`, `~/.bun/bin`, `~/.claude/local`,
`~/.local/share/pnpm`, `~/.volta/bin`, the Node version managers' (asdf's and
mise's shims, fnm's default version, and each of nvm's versions, the newest
first), `/home/linuxbrew/.linuxbrew/bin`, `/opt/homebrew/bin` and
`/usr/local/bin`. Its config is the directory it keeps its config in, which is
there once it has run. Claude Code is found only by its program, which
connecting it runs. For Claude Code, `connected`
also takes Super Voice's plugin listed under `enabledPlugins` in Claude Code's
user settings, `~/.claude/settings.json`, or the one in `$CLAUDE_CONFIG_DIR`.

The daemon reads the configs on every request, so an entry changed by hand
shows here at once. An assistant reads its config when it starts, so one
already running is connected or disconnected from its next start.

## Keys

An assistant's key lets it speak and hear the user: the scopes `speak` and
`transcribe`, and no other. It never expires, and it works only on the daemon's
TCP listener, sent as `Authorization: Bearer <key>` with no `Origin` (see
[auth.md](../../auth.md#assistant-keys)). The daemon names an assistant's key by
the assistant's `id`.

A key made by hand has the same scopes, under a name the user gives it. It is
for an MCP client that is not one of the four above, which the user sets up
with the key and `address` themselves.

Disconnecting an assistant or revoking a key made by hand also cancels its
calls in flight on `/mcp`: a `listen` waiting for the user ends then, rather
than at its next request.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.
- The routes that make a key or show one, or install a plugin with a key,
  `POST /assistants/{id}/connect`, `POST /assistants/{id}/plugin`,
  `POST /assistants/keys` and `GET /assistants/{id}/key`, are for Super Voice's
  own clients alone: the app, the applet and the CLI, installed beside
  the daemon. Any other caller gets `403 auth_denied` with reason
  `not_official_client`, whatever scopes it holds. An assistant must not be
  able to make itself another key, and neither must any other program the user
  once let in.
- So are the routes that prompt an assistant as the user:
  `PUT /assistants/target`, `DELETE /assistants/target` and
  `POST /assistants/messages`.

## `GET /assistants`

```http
GET /assistants HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```json
{
  "assistants": [
    {
      "id": "claude-code", "state": "connected", "announce_when_needed": false, "conversation_context": true, "show_talk": true, "autosend_dictated_prompts": true, "speaks_aloud": true,
      "sessions": [
        {
          "id": "4f1c…", "folder": "/home/me/super-voice", "name": "Super Voice macOS", "agents": 0,
          "speaking": true, "utterance_id": "utt_7f3a", "listening": false, "accepts_messages": true,
          "started_at": "2026-11-20T09:15:00Z", "last_used_at": "2026-11-20T09:42:10Z",
          "plugin_version": "0.3.0"
        }
      ],
      "plugin": { "installed_version": "0.3.0", "shipped_version": "0.3.1", "update_available": true }
    },
    { "id": "codex",       "state": "found",     "announce_when_needed": true, "conversation_context": false, "show_talk": true, "autosend_dictated_prompts": true, "speaks_aloud": true, "sessions": [] },
    { "id": "opencode",    "state": "not_found", "announce_when_needed": true, "conversation_context": true, "show_talk": false, "autosend_dictated_prompts": true, "speaks_aloud": true, "sessions": [] },
    { "id": "antigravity", "state": "not_found", "announce_when_needed": true, "conversation_context": true, "show_talk": true, "autosend_dictated_prompts": true, "speaks_aloud": true, "sessions": [] }
  ],
  "custom_keys": [
    { "id": "0f3c9a1e", "name": "My editor", "created_at": "2026-11-19T20:15:00Z", "sessions": [] }
  ],
  "address": "http://127.0.0.1:7300/v1/mcp",
  "muted": true,
  "focus": { "assistant": "claude-code", "session": "4f1c…", "by": "claim", "until": "2026-11-20T09:42:20Z" }
}
```

`plugin` is Super Voice's plugin in a connected assistant, absent for one not
connected:

| Field               | Meaning                                                                                       |
|---------------------|-----------------------------------------------------------------------------------------------|
| `installed_version` | The version the assistant has, as it says. Absent when it has none, or says none.            |
| `shipped_version`   | The version this daemon writes: its own.                                                      |
| `update_available`  | The installed version is not the shipped one: [updating](#post-assistantsidplugin) installs it. Absent is false. |
| `from_folder`       | The assistant reads the plugin from a folder of the user's own, like a checkout: never out of date. Absent is false. |

Claude Code, Codex and the Antigravity CLI say which plugin they have only
through their own programs (`claude plugin list --json`, `codex plugin list
--json`, `agy plugin list --json`), which may take seconds. So the daemon keeps
what each said, and asks again in the background when the files it keeps its
plugins in change: Claude Code's `installed_plugins.json`,
`known_marketplaces.json` and `settings.json`, Codex's `config.toml` and plugin
cache, agy's installed copy, and the daemon's own copies. A request never waits
for one: `plugin` is absent for a connected assistant until the first answer,
which a request a moment later has. Connecting and updating ask again at once,
and answer with what the assistant then says. OpenCode's plugin says its
version in `version.json` beside it.

A Claude Code plugin read in place from the daemon's own marketplace has the
version written there. One read from any other folder, like a checkout added by
hand, is `from_folder`. A copy from GitHub, as earlier releases installed it,
has a commit for its version, and so is out of date. With
`SUPER_VOICE_CLAUDE_MARKETPLACE` set, Claude Code's plugin is never out of
date: it comes from where the variable says.

`address` is where an MCP client reaches Super Voice: `/v1/mcp` on the daemon's
TCP listener, on the port its config names. The listener has to be on, which it
is unless the config turns it off.

`conversation_context` says whether the assistant's `listen` calls are heard
with the context they bring from the conversation, on top of the user's own;
see [the MCP server](../../mcp.md#context-from-the-conversation). For Claude
Code and OpenCode it also says whether its session's context is kept and added
to Talk and to a dictation the session holds the focus for; see
[the session's context](../../mcp.md#the-sessions-context). On until the user
turns it off.

`show_talk` says whether the assistant's plugin shows Talk above its prompt.
Only Claude Code's and OpenCode's plugins have Talk. Codex and the Antigravity
CLI hear the user's answer to a spoken reply only while it is on (`turn`'s
`listen_after` in [the MCP server](../../mcp.md#the-plugins-tools)). On until
the user turns it off.

`autosend_dictated_prompts` says whether the assistant's plugin sends a prompt
the user dictated into it with Super Voice's shortcut by itself, after a
countdown. Off, the dictation is put in the prompt box with no countdown, and
waits for Enter. Only Claude Code's and OpenCode's plugins can read and send
their prompt box; the others keep it on and make nothing of it. On until the
user turns it off.

`sessions` are the assistant's, or the key's, open sessions, oldest first: one
conversation each, as [the MCP server tells them apart](../../mcp.md#sessions).
`plugin_version` is the version of Super Voice's plugin the session runs, as its
plugin last said, absent until it says, as an older plugin doesn't. A session
open as its plugin is updated runs the copy it started with until it reloads
it, so the app marks a session whose `plugin_version` is not the plugin's
`installed_version`.
`id` is absent when the client names none; `folder` when it doesn't say;
`name`, the session's own as its assistant shows it, like a Claude Code
session's title, when nothing says it yet: the app then names it by its
folder's last part;
`agents` counts the agents besides the session's own that have made calls;
`speaking` is whether speech it started is playing. `last_used_at` is when it
last spoke or listened, absent until it does: a call that only checks in, like
its plugin's heartbeat, is not a use.

Each session also says what it is doing now. Each flag is absent while false:

| Field              | Meaning |
|--------------------|---------|
| `utterance_id`     | The speech it is playing, while `speaking`, as `speaking_state` and `speech_progress` name it. |
| `listening`        | One of its own `listen` calls is recording the user, its Talk among them. Always present. |
| `dictating`        | A dictation the user started with Super Voice's shortcut is recording for it: it held the focus as the take began, or it is the target. |
| `muted`            | The user muted its speech ([`PATCH /assistants/sessions`](#patch-assistantssessions)). |
| `accepts_messages` | Its plugin takes messages now: a client may [send it one](#post-assistantsmessages), or [pick it](#put-assistantstarget) as the target. |

`speaks_aloud` on an assistant is false while the user muted all its sessions.
On until the user turns it off.

`muted` at the top of the list is true while the user muted every assistant
([`/settings/assistants_muted`](./settings/assistants_muted.md)): then every
session, of every assistant and every key made by hand, is quiet, whatever its
own `muted` and its assistant's `speaks_aloud` say. Absent is false.

`focus` is the session a dictation started with Super Voice's shortcut goes to
now, absent when none:

| Field       | Meaning |
|-------------|---------|
| `assistant` | The session's assistant. |
| `session`   | The session's id, absent for an assistant's one session that names none. |
| `by`        | `claim` when the user typed in its prompt box, and its plugin said so. `pin` when the user picked it as the target. |
| `until`     | When a claim stops holding, in RFC 3339: 10 seconds after it came, unless a new claim moves it. `null` for a pin, which holds until it is cleared. |

The [`assistants` event topic](./events.md#assistants) says when any of this
changes.

## Messages

A client can send a session a prompt, as if the user had typed it. Super Voice
cannot reach into an assistant, so it holds the message until the session's
plugin takes it, and the plugin sends it. A session whose plugin asked for its
messages within the last 15 seconds `accepts_messages`. Only those sessions can
be sent a message, or picked as the target.

| `id`          | Takes messages | How |
|---------------|----------------|-----|
| `claude-code` | Yes | The plugin waits for its session's messages, asking again as soon as Super Voice answers, so each arrives within milliseconds. It sends each message once Claude is free: no turn running, no Talk under way, no question waiting. A spoken one gets the note that the reply is read aloud. |
| `opencode`    | Yes | The plugin's server part waits for its folder's sessions' messages the same way, and queues each message behind the turn under way. |
| `codex`       | No  | Its plugin is hooks alone, which run only on Codex's own events. A hook can add a prompt only as it blocks a turn's end, which would not reach an idle session. |
| `antigravity` | No  | Its hooks have no way to send a prompt. |

A key made by hand has no plugin, so its sessions never take messages.

A message is handed to the plugin once. The plugin says how it went: `delivered`
when the assistant took the prompt, `refused` when it would not, as after the
user stopped it. One no plugin took within 10 minutes, or whose session ended
first, `expired`. A session has at most 10 messages waiting. Messages are kept
in memory: a restart drops them.

## The target

The user can pick a session as the target. While it holds, a dictation started
with Super Voice's shortcut goes to that session, and is not typed:

1. Super Voice types nothing: not the space that finds the session the user is
   in, and none of the words.
2. The sessions' claims are set aside.
3. The take is heard with the target's context, as a dictation typed into it
   would be.
4. Its words go to the session as a spoken message, and the reply is read
   aloud. When the session has 10 messages waiting already, the words go to the
   clipboard.

The target holds until it is cleared, until its session ends or leaves the
list, or until the daemon restarts. Without one, a dictation goes to the
session that claimed it, into its prompt box for the user's Enter, or else
where the user types, as before (see
[a dictation goes to its session's prompt box](../../mcp.md#a-dictation-goes-to-its-sessions-prompt-box)).

## `POST /assistants/{id}/connect`

Make the assistant a key of its own, or use the one it has, and write Super
Voice into its config. For Claude Code, the daemon writes its plugin as a
marketplace of one to `~/.local/share/super-voice/assistants/claude-code`
(`$XDG_DATA_HOME/super-voice/…`), its manifest stamped with the daemon's
version, and runs, with the `claude` it found:

```sh
claude plugin marketplace add ~/.local/share/super-voice/assistants/claude-code --scope user
claude plugin install super-voice@super-voice --scope user
claude plugin configure super-voice@super-voice --values-stdin
```

The options go in on stdin, `{"address": <address>, "key": <key>}`, so the key
is never on a command line: `<address>` is the server's, as the list gives it,
and the key is the plugin's secret option, which Claude Code keeps with its
credentials. Claude Code reads a plugin from a marketplace added from a folder
in place, so writing the folder again is what updates it. A marketplace already
added or a plugin already installed counts as done; the options are set all
the same. Each command may run for up to two minutes.

A plugin installed before from another marketplace by the same name moves to
the daemon's, before the commands above:

1. The marketplace on GitHub that Super Voice's plugin came from before,
   `super-libre/super-voice`, is removed with `claude plugin marketplace remove
   super-voice` when no other installed plugin came from it, which uninstalls
   the plugin. Another marketplace is left to `marketplace add`, which points
   the name at the daemon's.
2. A plugin still read from somewhere else once the marketplace is added is
   uninstalled with `claude plugin uninstall super-voice@super-voice --scope
   user`, then installed again.

The options are set again after either, so the key survives the move.

When the daemon's environment sets `SUPER_VOICE_CLAUDE_MARKETPLACE`, it adds
that marketplace instead of writing its own: anything `claude plugin
marketplace add` takes, like a checkout's directory, to try the plugin as it is
being changed. Its marketplace must be named `super-voice` too. A plugin from a
directory loads in place, so edits there reach Claude Code at its next start or
`/reload-plugins`, and the plugin is never out of date. Connecting again
without the variable moves it to the daemon's own.

The repository's own `.claude-plugin/marketplace.json` stays, for anyone adding
Super Voice's marketplace by hand, but the daemon's copy is the supported way:
it is the one whose version matches the daemon's, and the one updating
installs.

Connecting one that is connected already writes its entry and plugin again. No
request body. Answers the whole list, as `GET /assistants` does, with its
`plugin` read again.

When the config cannot be changed, or the plugin cannot be installed, a key made
for this request is revoked again.

**Errors:**

| HTTP | `error_code`          | Meaning                                                                         |
|------|-----------------------|---------------------------------------------------------------------------------|
| 403  | `auth_denied`         | Not one of Super Voice's own clients (reason `not_official_client`)             |
| 404  | `not_found`           | No assistant has that id (`unknown_assistant`)                                  |
| 409  | `assistant_not_found` | The daemon finds no sign of the assistant on this computer                      |
| 500  | `internal`            | `could_not_write_assistant_config`, `could_not_change_plugin` or `could_not_save_key`, with the reason |

## `POST /assistants/{id}/plugin`

Update a connected assistant's plugin: write and install the daemon's own
version again, as connecting does, with the key it has. The key, the entry in
its config and its switches stay. No request body, and no question first:
nothing is taken away. Answers the whole list, as `GET /assistants` does, with
its `plugin` read again.

| `id`          | What updating does                                                                                |
|---------------|---------------------------------------------------------------------------------------------------|
| `claude-code` | Writes the daemon's marketplace again and runs the commands Connect runs, moving a copy from GitHub to it. Sessions open then keep the copy they loaded until `/reload-plugins`, or a restart. |
| `codex`       | Writes its marketplace again, then `codex plugin remove` and `codex plugin add`. Codex reads its plugins when it starts. |
| `opencode`    | Writes its files and `version.json` again. OpenCode loads them by itself.                          |
| `antigravity` | Writes its plugin again and runs `agy plugin install`. agy reads its plugins when it starts.       |

Each command may run for up to two minutes. A session open as the plugin is
updated keeps saying the version it started with, as its `plugin_version`, until
it reloads.

For Super Voice's own clients alone, as connecting is.

**Errors:**

| HTTP | `error_code`          | Meaning                                                                       |
|------|-----------------------|-------------------------------------------------------------------------------|
| 403  | `auth_denied`         | Not one of Super Voice's own clients (reason `not_official_client`)           |
| 404  | `not_found`           | No assistant has that id (`unknown_assistant`), or it is not connected (`not_connected`) |
| 409  | `assistant_not_found` | The daemon no longer finds Claude Code's program                              |
| 500  | `internal`            | `could_not_change_plugin`, with the reason: a file could not be written, or a command failed or ran too long |

## `DELETE /assistants/{id}`

Take Super Voice out of the assistant's config, revoke its key, and cancel its
calls in flight. For Claude Code, the daemon runs
`claude plugin uninstall super-voice@super-voice --scope user`, and leaves the
marketplace, which the user may use for more. A plugin not installed counts as
done. Disconnecting one that is not connected changes nothing. Answers the whole
list.

The key is revoked even when the config cannot be changed: the entry left
behind does nothing without it.

**Errors:**

| HTTP | `error_code` | Meaning                                                                    |
|------|--------------|----------------------------------------------------------------------------|
| 404  | `not_found`  | No assistant has that id (`unknown_assistant`)                             |
| 500  | `internal`   | `could_not_write_assistant_config` or `could_not_change_plugin`, and the key is revoked; or `could_not_save_key`: the key could not be revoked, and still works. |

## `PATCH /assistants/{id}`

Change the assistant's switches, one or more. Each is on for every assistant
until the user turns it off, and kept in the daemon's config. Answers the whole
list.

1. `announce_when_needed`: whether Super Voice says aloud when the assistant
   needs the user, like Claude Code's own notices that it needs a permission
   or an answer. Claude Code, Codex and OpenCode announce, through their
   plugins; the Antigravity CLI has no hook for it.
2. `conversation_context`: whether its `listen` calls are heard with the
   context they bring from the conversation.
3. `show_talk`: whether its plugin shows Talk above the prompt, for Claude
   Code and OpenCode. Off, the plugin shows nothing there, the `0` key types a
   `0`, and the microphone does not open after a reply is read, for Codex and
   the Antigravity CLI too.
4. `autosend_dictated_prompts`: whether Claude Code's or OpenCode's plugin
   sends a prompt the user dictated into it with Super Voice's shortcut by
   itself, as spoken, after a 5 second countdown that editing the prompt
   stops. The countdown shows above the prompt even with Talk hidden. Off,
   the prompt waits for Enter, and still counts as spoken.
5. `speaks_aloud`: whether its sessions speak aloud. Off mutes every one of
   them, as [muting a session](#patch-assistantssessions) does, and stops
   their speech at once.

```json
{ "announce_when_needed": false, "conversation_context": true, "show_talk": false }
```

**Errors:**

| HTTP | `error_code`    | Meaning                                         |
|------|-----------------|-------------------------------------------------|
| 400  | `invalid_value` | The body names no switch, or one is not a boolean |
| 404  | `not_found`     | No assistant has that id (`unknown_assistant`)  |

## `PATCH /assistants/sessions`

Mute or unmute one session's speech. Muting stops its speech at once. Answers
the whole list.

```json
{ "assistant": "claude-code", "session": "4f1c…", "muted": true }
```

While a session is muted, or its assistant's `speaks_aloud` is off, or the
user muted every assistant
([`/settings/assistants_muted`](./settings/assistants_muted.md)):

1. The model's `speak` says nothing. It answers "Not said: the user muted
   speech for this session. Answer in writing." This is not an error.
2. A `listen` with a question is refused, and asks the model to ask in
   writing. A `listen` with no question still records.
3. A reply to a spoken prompt is not read aloud: `turn` `reply` answers
   `{"read": false, "muted": true}`.
4. `announce` says nothing.
5. A spoken prompt gets no note that its reply is read aloud: `turn` `prompt`
   answers `muted: true` and no `note`.
6. What the user asks to hear still plays: Talk, a reply read again with 🔊 or
   `/read`, any `speak` with `asked: true`.

`status` says `muted`. A session is unmuted when the daemon restarts.

**Errors:**

| HTTP | `error_code`    | Meaning |
|------|-----------------|---------|
| 400  | `invalid_value` | The body is not a session and `muted` |
| 404  | `not_found`     | The assistant is not connected (`not_connected`), or has no such session listed (`unknown_session`) |

## `PUT /assistants/target`

Pick a session as [the target](#the-target). Picking another replaces it.
Answers the whole list, whose `focus` then says `by: "pin"`.

```json
{ "assistant": "claude-code", "session": "4f1c…" }
```

**Errors:**

| HTTP | `error_code`                   | Meaning |
|------|--------------------------------|---------|
| 403  | `auth_denied`                  | Not one of Super Voice's own clients (reason `not_official_client`) |
| 404  | `not_found`                    | The assistant is not connected (`not_connected`), or has no such session listed (`unknown_session`) |
| 409  | `session_cannot_take_messages` | The session does not take messages |

## `DELETE /assistants/target`

Clear the target: a dictation goes where the user types again. Clearing
none changes nothing. Answers the whole list.

## `POST /assistants/messages`

Send a session a prompt, as the user. See [Messages](#messages).

```json
{ "assistant": "claude-code", "session": "4f1c…", "text": "Run the tests again.", "spoken": true }
```

`spoken` makes it count as said aloud, so the reply is read aloud. False when
absent.

**Response (202):**

```json
{ "id": "msg_5d1e9a0c2b47", "state": "queued" }
```

The [`assistants` event topic](./events.md#assistants) then says where it went,
by `id`, in `message_state` events.

**Errors:**

| HTTP | `error_code`                   | Meaning |
|------|--------------------------------|---------|
| 400  | `invalid_value`                | The text is blank (`text_required`), or the body is not a message |
| 403  | `auth_denied`                  | Not one of Super Voice's own clients (reason `not_official_client`) |
| 404  | `not_found`                    | The assistant is not connected (`not_connected`), or has no such session listed (`unknown_session`) |
| 409  | `session_cannot_take_messages` | The session does not take messages |
| 409  | `outbox_full`                  | The session has 10 messages waiting already |

## `POST /assistants/keys`

Make a key by hand, for an MCP client that is not one of the assistants above.

```json
{ "name": "My editor" }
```

**Response (200):**

```json
{
  "id": "0f3c9a1e",
  "name": "My editor",
  "key": "sva_…64hex…",
  "address": "http://127.0.0.1:7300/v1/mcp"
}
```

This is the only time the key is shown. The list names it by `id` and `name`
alone. The name is trimmed.

**Errors:**

| HTTP | `error_code`    | Meaning                                                              |
|------|-----------------|----------------------------------------------------------------------|
| 400  | `invalid_value` | The name is blank (`name_required`) or an assistant's id (`name_reserved`) |
| 403  | `auth_denied`   | Not one of Super Voice's own clients (reason `not_official_client`)  |
| 500  | `internal`      | The key could not be saved (`could_not_save_key`)                    |

## `DELETE /assistants/keys/{id}`

Revoke a key made by hand, and cancel its calls in flight. It stops working at
once. An assistant's own key is not one of these: disconnecting the assistant
revokes it. Answers the whole list.

**Errors:**

| HTTP | `error_code` | Meaning                                         |
|------|--------------|-------------------------------------------------|
| 404  | `not_found`  | No key made by hand has that id (`unknown_key`) |
| 500  | `internal`   | The key could not be revoked, and still works (`could_not_save_key`) |

## `GET /assistants/{id}/key`

The key the daemon made for the assistant when it was connected, and the
address it reaches the MCP server at with it. `voice assistant-hook` calls the MCP server with both, for an assistant whose
hooks can only run a command.

**Response (200):**

```json
{ "key": "sva_…64hex…", "address": "http://127.0.0.1:7300/v1/mcp" }
```

**Errors:**

| HTTP | `error_code`  | Meaning                                                             |
|------|---------------|---------------------------------------------------------------------|
| 403  | `auth_denied` | Not one of Super Voice's own clients (reason `not_official_client`) |
| 404  | `not_found`   | No assistant has that id (`unknown_assistant`), or it is not connected (`not_connected`) |

## `GET /assistants/{id}/timings`

How long the assistant's exchanges with the user took, as the daemon timed
them: its last 50 `exchanges`, the newest first, the `summary` of the last
500 it keeps, and each wait's last 50 times in `waits`. Every time is in
milliseconds. The numbers behind latency work:
how soon a reply read aloud starts, how long the assistant takes to answer, how
long the user spoke and how soon their words came back.

```json
{
  "exchanges": [
    {
      "kind": "turn", "at": "2026-12-07T09:42:10.512Z", "session": "0f3c…",
      "spoken": true, "answer_ms": 12400, "read_aloud": true,
      "reply_first_audio_ms": 820, "reply_played_ms": 6300, "reply_model": "loaded"
    },
    {
      "kind": "listen", "at": "2026-12-07T09:41:52.004Z", "session": "0f3c…",
      "asked": false, "recording_ms": 4200, "transcript_ms": 3900, "heard": true,
      "transcript_model": "idle"
    },
    {
      "kind": "speak", "at": "2026-12-07T09:40:03.871Z", "session": "0f3c…",
      "first_audio_ms": 700, "played_ms": 3100, "speech_model": "loaded"
    }
  ],
  "summary": {
    "turns": 1, "spoken_turns": 1, "listens": 1, "listens_heard": 1, "speaks": 1,
    "answer": { "count": 1, "median_ms": 12400, "p90_ms": 12400, "idle_count": 0 },
    "reply_first_audio": {
      "count": 1, "median_ms": 820, "p90_ms": 820, "idle_count": 0,
      "loaded": { "median_ms": 820, "p90_ms": 820 }
    },
    "reply_played": {
      "count": 1, "median_ms": 6300, "p90_ms": 6300, "idle_count": 0,
      "loaded": { "median_ms": 6300, "p90_ms": 6300 }
    },
    "recording": { "count": 1, "median_ms": 4200, "p90_ms": 4200, "idle_count": 0 },
    "transcript": {
      "count": 1, "median_ms": 3900, "p90_ms": 3900, "idle_count": 1,
      "idle": { "median_ms": 3900, "p90_ms": 3900 }
    },
    "speak_first_audio": {
      "count": 1, "median_ms": 700, "p90_ms": 700, "idle_count": 0,
      "loaded": { "median_ms": 700, "p90_ms": 700 }
    }
  },
  "waits": {
    "reply_first_audio": [
      { "at": "2026-12-07T09:42:10.512Z", "session": "0f3c…", "ms": 820, "model": "loaded" }
    ],
    "question_first_audio": [],
    "speak_first_audio": [
      { "at": "2026-12-07T09:40:03.871Z", "session": "0f3c…", "ms": 700, "model": "loaded" }
    ],
    "transcript": [
      { "at": "2026-12-07T09:41:52.004Z", "session": "0f3c…", "ms": 3900, "model": "idle" }
    ],
    "answer": [
      { "at": "2026-12-07T09:42:10.512Z", "session": "0f3c…", "ms": 12400 }
    ]
  }
}
```

Each exchange is one of three `kind`s, with `at`, when it ended, and
`session`, the session's id as the assistant names it:

| `kind`   | Field                     | Meaning |
|----------|---------------------------|---------|
| `turn`   | `spoken`                  | Whether the user said the prompt aloud. |
|          | `answer_ms`               | From the prompt to the reply: how long the assistant took. Absent for a reply with no prompt before it. |
|          | `read_aloud`              | Whether the reply was read aloud. |
|          | `reply_first_audio_ms`    | From the reply to the first of it heard. A wait for the session's own speech to end counts. |
|          | `reply_played_ms`         | How long the reply played, to its end or until it was stopped. |
|          | `reply_model`             | Where the text to speech model stood when the reply's speech was asked for. |
| `listen` | `asked`                   | Whether a question was spoken first. |
|          | `question_first_audio_ms` | From the call to the first of the question heard. |
|          | `recording_ms`            | How long the microphone recorded. |
|          | `transcript_ms`           | From the end of the recording to the user's words. |
|          | `heard`                   | Whether speech was heard. |
|          | `question_model`          | Where the text to speech model stood when the question was asked. |
|          | `transcript_model`        | Where the speech to text model stood when the take began. |
| `speak`  | `first_audio_ms`          | From the call to the first of it heard. |
|          | `played_ms`               | How long it played, to its end or until it was stopped. |
|          | `speech_model`            | Where the text to speech model stood when the call came. |

A time that could not be taken, like the first audio of speech stopped before
it played, is absent. A `listen` that failed, was cancelled, or was stopped
before the microphone opened is not kept, nor a `speak` that never started. The
first audio is taken from `speech_progress`: the first report that has played
some of the utterance, less what it has played.

A `*_model` field says where the model serving the wait stood as it began, as
the app's model states say it: `loaded`, `idle` (out of memory, and this
request loads it) or `not_loaded` (out of memory, and nothing loads it). It is
read from the model's slot without waiting on it, and is absent when it is
unknown: while a load or an unload holds the slot, on a line kept before the
field was, or for a reply that was not read.

`summary` counts each kind (`turns`, `spoken_turns`, `listens`,
`listens_heard`, `speaks`) and gives each number's `count`, `median_ms` and
`p90_ms`, both by nearest rank, so each is a time that was measured: `answer`,
`reply_first_audio`, `reply_played`, `question_first_audio`, `recording`,
`transcript` and `speak_first_audio`. A number no exchange had is absent. An
assistant with no exchange yet answers empty `exchanges`, a `summary` of
zeros, and `waits` of empty lists.

Each number is also split by where the model serving its wait stood as it
began. `idle_count` is how many of its samples began with the model `idle` or
`not_loaded`. `loaded` and `idle` hold the `median_ms` and `p90_ms` of those
that began `loaded`, and of those that began `idle` or `not_loaded`, each
absent when it has no samples. A sample whose model's state is unknown counts
only in the whole. The number and its model: `reply_first_audio` and
`reply_played`, `reply_model`; `question_first_audio`, `question_model`;
`transcript`, `transcript_model`; `speak_first_audio`, `speech_model`.
`answer` and `recording` wait on no model of Super Voice's, so they are never
split, and their `idle_count` is 0.

`waits` gives each wait's last 50 times, the newest first, taken from every
exchange kept, not only from the last 50 `exchanges`. So a wait that few
exchanges have, like a `speak`'s first audio among many turns, still has its
last 50 when the daemon keeps that many. Its lists are named as the summary's
numbers are: `reply_first_audio`, `question_first_audio`, `speak_first_audio`,
`transcript` and `answer`. Each time has the exchange's `at` and `session`, its
`ms`, and `model`, where the model serving the wait stood as it began, as the
exchange's `*_model` field says it: absent when it is unknown, and always for
`answer`. A wait no exchange kept has is an empty list. A daemon older than
`waits` leaves it out; an app reading such a daemon finds each wait's times
among the last `exchanges`, as it did before.

Only times, durations, yes or no and the models' states are kept: never what
the user or the assistant said. The daemon keeps each assistant's as JSON Lines, one exchange
a line, the oldest first, in `assistant-timings/<id>.jsonl` under its state
directory (`$XDG_STATE_HOME/super-voice`, or `~/.local/state/super-voice`; on
macOS `~/Library/Application Support/super-voice`). A file is cut back to its
last 500 lines once it has 1000. A key made by hand, and a client with a
session token, are not timed.

**Errors:**

| HTTP | `error_code` | Meaning                                         |
|------|--------------|-------------------------------------------------|
| 404  | `not_found`  | No assistant has that id (`unknown_assistant`)  |

## Errors on every route

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
| 429  | `rate_limited`    | Too many requests; back off              |
