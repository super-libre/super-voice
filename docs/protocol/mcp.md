# `/v1/mcp`: Super Voice's MCP server

The daemon serves the [Model Context Protocol](https://modelcontextprotocol.io)
at `/v1/mcp`, so an AI assistant such as Claude Code, Codex, OpenCode or the
Antigravity CLI can speak to the user and hear them. It is one server for every assistant,
on the daemon's TCP listener: `http://127.0.0.1:7300/v1/mcp`, or the port
`http.tcp.port` names in `daemon.ron`.

The user connects an assistant on the Assistants page of the app,
which asks the daemon ([`/assistants`](./endpoints/v1/assistants.md)) to make
the assistant a key and write Super Voice into its config. An MCP client that is
not one of those assistants gets a key made by hand there, with the address.

MCP is JSON-RPC: the operation is a method in the body, not a path. So
`/v1/mcp` is not in the [OpenAPI document](./README.md#build-a-client), and this
page is its contract.

## Who gets in

Over TCP, an assistant presents its key and nothing else
([auth.md](./auth.md#assistant-keys)):

```http
POST /v1/mcp HTTP/1.1
Host: 127.0.0.1:7300
Authorization: Bearer sva_…64hex…
Content-Type: application/json
Accept: application/json, text/event-stream
```

1. **No `Origin`.** An assistant is a program and never sends one, and a browser
   always does on a request like this, so a request with an `Origin` is a page
   and is refused with `403`, reason `browser_not_allowed`, whatever key it
   holds. That is also how this server checks `Origin`, as MCP asks it to.
2. **A loopback `Host`**: `127.0.0.1`, `localhost` or `[::1]`, on any port. Any
   other is a name pointed at the listener from outside, as DNS rebinding does,
   and is refused with `403`, reason `host_not_allowed`.
3. **An assistant key** as the bearer, in the `Authorization` header. A session
   token is not one, even a valid one: `401 invalid_session`.

The origin allowlist the rest of the TCP listener has does not apply here: it is
for pages, and no page gets in.

Over the Unix socket a client with a session token gets in too, as a test or the
CLI does. An assistant key presented there is refused with `401
invalid_session`, reason `wrong_caller`, and is not revoked.

Each assistant is rate-limited by its key, apart from every other client.

## The tools

| Tool     | What it does                                                                                       | Scope it takes |
|----------|----------------------------------------------------------------------------------------------------|----------------|
| `speak`  | Says `text` aloud, in the voice the user chose. Returns once the speech is queued and playing. Waits first for the session's own speech to finish playing, and isn't said if that speech is stopped while it waits. | `speak`        |
| `listen` | Records the user until they stop talking, and returns what they said. With a `question`, asks it aloud first, and starts recording once it has finished playing. With a `context`, hears them with it. Waits first for the session's own speech to finish playing, so it never cuts off what the assistant just said. | `transcribe`, and `speak` for a question |
| `context` | Claude Code's, OpenCode's, the Antigravity CLI's, Codex's and a key made by hand's. Keeps `{"prompt", "vocabulary"}` as the conversation's context, for the session's next take, or a key made by hand's own. `no_answer_needed: true` says the turn's reply needs no answer, so the microphone does not open after it. A key made by hand doesn't get it. Answers `Kept.`, or why not, and in a turn the user didn't speak, not to repeat a reply already written. See [The session's context](#the-sessions-context). | `transcribe` |

`tools/list` lists only the tools the caller's key or token may use, and a tool
call names only one of those: any other is the JSON-RPC error `-32602`. A key
the daemon makes has both scopes.

`speak` and `listen` carry MCP's annotations `destructiveHint: false` and
`openWorldHint: false`: they play or record audio on this machine, and change
nothing else. A client may run them without asking the user first, as Codex
does, so a spoken answer doesn't wait on an approval.

`listen` records with the stop mode "silence or manual": it ends when the user
stops talking, and the user's own shortcut stops it early. It never toggles a
recording someone else started: when one is running, the call answers with an
error. It types nothing.

Speech that comes while the user records is
[held](./endpoints/v1/tts/speak.md#held-while-the-user-records) and said once
the take ends:

1. `speak` answers at once that it will be said once the user stops talking.
2. A reply the `turn` tool reads aloud is read then.
3. `listen` asks its question then, and records once it has finished playing.
4. `stop` drops the session's own held speech, and `status` counts it as
   speaking.
5. Held speech that the user answers is followed by their answer: a `listen`'s
   question, a `speak` a `listen` waits on, a reply read aloud that needs an
   answer. Nothing held after it is said until the take that records the answer
   has ended. One that has not started 5 seconds after the speech ends is not
   waited for.

### Speech waits its turn

Speech a session says of its own accord never cuts off another's. The model's
`speak`, a reply the `turn` tool reads aloud, a `listen`'s question and
`announce` that come while other speech plays or waits for the model are
[held behind it](./endpoints/v1/tts/speak.md#held-behind-other-speech), in the
same line as speech held while the user records, and said once it has played,
first come, first said:

1. `speak` answers at once that it will be said after what's playing.
2. `stop` drops the session's own speech waiting its turn, and `status` counts
   it as speaking.
3. Over the session's own speech, it is said at once, as it always was. The
   model's `speak` and `listen` and a reply already wait for the session's own
   speech to end.
4. Speech the user answers, a `listen`'s question or a reply read aloud that
   needs an answer, is followed by the answer whether or not it was held. A
   reply is followed by one when the user shows Talk for the assistant, and
   the plugin's Talk records it, or with `listen_after`, the daemon itself,
   once the reply has played. The next speech of any session, its own
   included, waits until the take that
   records the answer has ended, or 5 seconds after the speech ends with no
   take. Another session's `speak` answers at once that it will be said after
   the user answers. The session's own `speak`, `listen` and reply wait for
   the answer before they speak, as they wait for its own speech, so `status`
   does not count them as speaking and the plugin opens the microphone for
   the answer meanwhile.
5. What the user asked for is said at once and cuts off what plays: `speak`
   with `asked`, a reply read again with `/read`, Talk's `listen`.

The [voice commands](./endpoints/v1/settings/voice_commands.md) apply to its
takes. One that ends with a keep-listening phrase ("hang on") after the user
went silent goes on recording, and answers once with the parts joined. With a
`question`, an answer that is nothing but a repeat phrase ("say that again")
asks the question again and listens again, up to 3 times; the model never sees
it.

### Context from the conversation

`listen` takes an optional `context`, `{"prompt": text, "vocabulary": [text]}`:
what the conversation tells about what the user is about to say, a one-line
topic and the names, files and terms they may use. The daemon adds it to the
user's own context for that take, as it adds
[a request's own context](endpoints/v1/context.md#a-dictations-own-context),
and the `question`, when there is one, goes at the front of its prompt as "The
user is answering: …". Where `POST /stt/transcribe` refuses a context past the
limits, `listen` cuts it to fit: a model's call never fails on its context.

The user decides per assistant, with **Use the conversation as context** on the
Assistants page (`conversation_context` on
[`PATCH /assistants/{id}`](endpoints/v1/assistants.md)). It is on until they
turn it off. Off, a `listen` is heard with the user's context alone, as if it
brought none. A key made by hand has no switch: its client chose to send it.

### The session's context

Claude Code's and OpenCode's models get one more tool, `context`, and are told
to call it in every turn, typed or spoken, before they write their reply, with
the names and terms the user may say next and one line on what they are about to
talk about. A model writes again after any tool call, so a call made after the
reply has it write the reply twice. In a turn the user didn't speak, the answer
also says not to repeat a reply already written. In a spoken one it doesn't:
only what the model writes after the call is read aloud. Only
these two: their plugins claim the focus as the user types
([`session`'s `focus`](#the-plugins-tools)). Codex and agy fire no event while
the user types in their prompt box, so a dictation could never be theirs. It
takes what `listen`'s `context` takes, as leniently. The daemon keeps the
latest one per session, in memory, until the session is forgotten. With
**Use the conversation as context** off for the assistant, it keeps none, and
answers so. The plugin lets the call run without a permission prompt.

The Antigravity CLI's and Codex's models get `context` too, when their key
may listen, for the user's answer to a spoken reply
([`turn`'s `reply`](#the-plugins-tools) with `listen_after`). Its tool says to
call it in every turn the user spoke, before the reply, and their models are told so
beside each spoken prompt, not in the instructions: Codex shows its model only
the start of them.

A key made by hand gets `context` too, when it may listen, and its model is
told to call it in every turn, before its reply. Its client has no session, so the
daemon keeps the latest one for the key, in memory, until the key is revoked.
It is used in two places:

1. The key's own `listen` calls. Each is heard with the `context` it brings,
   then the one the key kept.
2. A dictation with Super Voice's shortcut that no session holds the focus
   for. It is heard with its own context, then what every key made by hand
   kept, newest first, each term once, case ignored.

It takes no `no_answer_needed`: no plugin opens the microphone after its
replies.

The call also takes `no_answer_needed`, a boolean. The model sets it when its
reply needs no answer from the user, as when it only reports finished work.
Then the reply of that turn's `turn` says `"no_answer_needed": true`, and the
plugin reads the reply aloud without opening the microphone after it. Left
out, or false, the microphone opens as before. It holds for the turn it was
sent in: the next turn's prompt clears it, and each call takes the place of
the last. It is kept with **Use the conversation as context** off too: it is
about the microphone, not the context.

A take meant for a Claude Code or OpenCode session, or an answer to a spoken
reply, is heard with that session's context:
the prompt its model last kept, and one list of terms, each once, case
ignored, up to 50, in this order:

1. The terms its model last kept with `context`.
2. The keywords of the session's name: a run of capitalized words, acronyms,
   identifiers, files and paths. Common words are left out.
3. The assistant's name, as "Claude Code".
4. The terms the plugin picked from the last prompt and reply.

Two takes are meant for a session: Talk's `listen`, whose own terms are the
plugin's, and a dictation with Super Voice's shortcut that starts while the
session holds the focus ([`session`'s `focus`](#the-plugins-tools)). With
[`type_space_to_find_session`](./endpoints/v1/settings/type_space_to_find_session.md)
on, such a dictation types a space as it starts, and only a session that
claims the focus on that key, or within the second before it, holds it. The
space is erased as soon as a session claims the focus on it, or after a
second when none does. A take the model asks for with its own `listen` is heard with the
`context` it brings, as before.

### A dictation goes to its session's prompt box

A dictation with Super Voice's shortcut that a session claimed is not typed
where the focus is when it ends. The user may have clicked another window
meanwhile. Its words go to the session's plugin instead, which puts them in
the session's prompt box:

1. The plugin waits for them with
   [`session`'s `inbox`](#the-plugins-tools), with `wait` and `dictations`.
   The daemon hands them over as soon as the take ends, with
   `"dictation": true`.
2. The plugin puts them in the box at the cursor, as typing them would. They
   are spaced from the words on either side, and what the user had typed
   stays.
3. The plugin says so with `delivered`, `sent` when the box took them.
4. With the assistant's `autosend_dictated_prompts` on, Claude Code's and
   OpenCode's plugins ask with a `draft` turn whether the box holds the
   dictation, then count down and send the box, as for a dictation typed
   into it. Off, the words wait for the user's Enter, with no countdown.
5. The words still count as dictated. The `draft` and `prompt` turns that
   hold them are told so, as for words typed in.

The daemon types the words as before when the plugin cannot take them: a
plugin from before this, Codex's or agy's, one that has not asked within 15
seconds, or one that says `refused`. It also types them when the plugin does
not say `sent` within 1.5 seconds, and takes the message back, so the words
are never lost. The daemon logs at info which way the words went. A
dictation for the session the user [picked](./endpoints/v1/assistants.md#the-target)
is not one of these: it is sent as a spoken prompt.

The daemon logs each `listen` at info as it arrives, before anything records:
the assistant, its session (by name, as the Assistants page shows it, and
id), whether the model or the user asked, and the `question`, the `context`'s
`prompt` and its `vocabulary` whole, as the client sent them, one line each.
It never logs a key or a token.

A tool that cannot do its work answers with a result whose `isError` is `true`
and whose text says why, so the model can tell the user: no model loaded, a
recording in the way, and so on.

### What `listen` heard

Silence is not an error. `listen` answers with the same fields
[`POST /stt/transcribe`](endpoints/v1/transcribe.md#no-speech) gives a take,
`transcription` and `no_speech`, whether it heard speech or not: as its
`structuredContent`, and as its text, in compact JSON, for the model.
`transcription` is what the user said, empty when `no_speech` is `true`.

When the user spoke:

```json
{
  "content": [{ "type": "text", "text": "{\"transcription\":\"Fix the bug.\",\"no_speech\":false}" }],
  "structuredContent": { "transcription": "Fix the bug.", "no_speech": false },
  "isError": false
}
```

When the take heard no speech:

```json
{
  "content": [{ "type": "text", "text": "{\"transcription\":\"\",\"no_speech\":true}" }],
  "structuredContent": { "transcription": "", "no_speech": true },
  "isError": false
}
```

A client, like an assistant's plugin, reads `structuredContent` first, then
the text, and says no speech in its own words. `listen` declares no `outputSchema`, so a
client that validates one has nothing to hold the result to. A failed
`listen` carries no `structuredContent`, and its text says why.

A daemon older than this JSON answers the text alone: the words as plain
text, or `(no speech detected)` when the take heard no speech. A plugin that
has to work with one takes `(no speech detected)` as no speech, and any other
text as the words.

Claude Code's and OpenCode's plugins from before the JSON took any text but
`(no speech detected)` as the user's words, and would send the JSON as the
user's prompt. So `listen` answers a session of either one's key in that old
form, with no `structuredContent`, until its plugin says its
`plugin_version` ([Sessions](#sessions), item 1). Plugins say it since a
change that came after the JSON, so any version said is one that reads it. A
newer plugin that says none, as one read from a checkout, reads the old form
too. Codex's and the Antigravity CLI's plugins never read `listen`'s answer,
and a client with no plugin gets the JSON.

### The plugin's tools

Every assistant Super Voice connects also gets five tools its plugin calls
itself, never the model. For Codex each is marked
`"_meta": {"ui": {"visibility": ["app"]}}`, which Codex reads to keep it from
its model. For the others they go unmarked, and the plugin hides them from the
model itself: Claude Code reads the mark too, and then refuses its plugin's own
calls to the tool. A key made by hand doesn't get them.

| Tool       | What it does                                                                                     |
|------------|--------------------------------------------------------------------------------------------------|
| `stop`     | Stops this session's own speech, even one still waiting for the model, and ends its own recording, which is still transcribed. Another session's are left alone. |
| `status`   | Whether this session's own speech plays or is on its way, and whether it records, whether the user shows the plugin's Talk (the assistant's `show_talk`), whether the plugin sends a prompt dictated into it by itself (`autosend_dictated_prompts`), and whether the user muted the session's speech, or its assistant's: `{"speaking": bool, "listening": bool, "talk": bool, "autosend": bool, "muted": bool}`. |
| `announce` | Says `text` (or a hook's `message`) aloud, unless the user turned off **Announce when it needs you** for the assistant. Then it says nothing, and answers so. |
| `session`  | `{"event": "start"}` or `{"event": "end"}`: the session opened or closed, so it is listed while it is open, checking in at least once a minute. `{"event": "seen"}`: it is there, from a plugin that cannot check in, like a hook's; it is listed until it has been quiet for 30 minutes. `{"event": "focus", "terms"?: [text]}`: the user is in this session, as they type in its prompt box, and `terms` are the ones the plugin picked from the last prompt and reply. The daemon keeps one claim, the newest, for 10 seconds from when it arrives, and drops it after, or when its session ends. A dictation with Super Voice's shortcut that starts while it holds is meant for the session: it is heard with [the session's context](#the-sessions-context), and only this session's draft is told it holds it, so only this session sends it by itself. Whichever session sends a prompt that holds it counts it as spoken. Claude Code's plugin sends it on a key, once a second at most, and on each space at once, so it answers the space a dictation types to find the session. OpenCode's sends it the same way on a key or a paste in a session's prompt, not on its home screen or while a dialog or a menu has the keys, and at once when its terminal gets the focus on a session. `{"event": "inbox", "all_in_folder"?: bool, "wait"?: bool, "dictations"?: bool}`: the plugin takes the [messages](./endpoints/v1/assistants.md#messages) waiting for this session, or with `all_in_folder`, for every session of its key in the folder it names. Answers `{"messages": [{"id", "session", "text", "spoken"}]}`, oldest first. Each is handed out once. Asking is what makes a session take messages, for 15 seconds after. It neither lists the session nor counts as a use. With `wait`, a call that finds no message waits up to 10 seconds for one and answers as soon as one comes, and the answer adds `"waited": true`: the plugin asks again at once, so a message reaches it within milliseconds. A cancelled wait answers nothing and hands out nothing. With `dictations`, the plugin also takes the dictations its sessions claimed ([a dictation goes to its session's prompt box](#a-dictation-goes-to-its-sessions-prompt-box)), each with `"dictation": true` and `"autosend": bool`, the assistant's `autosend_dictated_prompts`. A plugin that does not ask for them is never handed one. `{"event": "delivered", "message": id, "outcome": "sent" \| "refused"}`: how sending a message went, as a prompt, `sent` when the assistant took it, or for a dictation, `sent` when it is in the prompt box. Answers `Noted.`, or that no such message is waiting, as one that expired or that the daemon took back and typed. A dictation's delivery sends no `message_state` event. |
| `turn`     | `{"event": "prompt", "text", "spoken"?, "heard"?, "again"?}`: the user sent a prompt. `spoken` says whether it was said aloud. Left out, it is spoken when it holds `heard`, the words the plugin's Talk put in the prompt box, or what the user last dictated into a window, within 90 seconds. Either holds: the dictation's words in order, but for about one in four the user corrected by hand, with anything typed around them; or most of the prompt is the dictation cut down, keeping at least half of it. A dictation of three words or fewer must be there whole. In a script written without spaces between words, as Chinese, Japanese and Thai are, each character counts as a word. Answers `{"spoken": bool, "note": text}`, `note` being what the assistant is told beside a spoken prompt. Sent again with `"again": true`, as a hook that runs before each model call of a turn does, the prompt keeps its turn, and `note` is null; the same text sent without it is a new turn. A prompt of `/read`, or of the plugin's skill as agy (`/super-voice:read`) or Codex (`$read`, `$super-voice:read`) names it, alone or with a number from 0 to 9, is answered by Super Voice instead, as a typed turn the assistant never sees: it reads the session's last reply aloud again, or the one that many before it, and plain `/read` while the session's speech plays stops it. Answers `{"spoken": false, "answered": text, "failed": bool}`, `answered` being what it did, or why it could not, and `failed` saying which. A spoken prompt that is nothing but one of the [repeat command's phrases](./endpoints/v1/settings/voice_commands.md) ("say that again") is answered the same way, reading the last reply aloud again, unless it was sent `again`; OpenCode's plugin, which cannot drop a prompt, gets it as a prompt. `{"event": "reply", "text"}`: the assistant answered. Super Voice keeps the session's last 10 replies for `/read`, and reads a spoken turn's reply aloud once the session's own speech has ended, as the reply to the turn before may still be read. Only a reply to a prompt sent since the last reply is read: a turn the assistant starts itself, as for a background task's end, has none, so its reply is not read, though the turn before it was spoken. Stopped meanwhile, it is not read. Answers `{"read": bool}`, with `"no_answer_needed": true` when the model said so with `context` in this turn: the plugin then leaves the microphone closed after the reply. In a [muted](#muted-sessions) session a prompt answers `"muted": true` and no `note`, and a reply is not read: `{"read": false, "muted": true}`. Sent with `"listen_after": true`, as the Antigravity CLI's plugin and Codex's Stop hook send it, by a caller that may listen, the call goes on once a reply it read has played to its end: it records the user as Talk does, heard with all the session brings, and answers with `"answer": text`, what they said, and `"note": text`, what the assistant is told beside it as beside a spoken prompt. The answer starts a turn of theirs as a spoken prompt does, for the plugin to send as the assistant's next prompt. A take that heard no speech, or could not record, answers `"unheard": text`, why, for the user. Neither when the reply was not read, the model said it needs no answer, the user turned Talk off for the assistant, or stopped the reply while it played, which asks for quiet. A take that is nothing but a repeat phrase reads the reply again and records again, up to 3 times. Cancelled, as when the user interrupts the assistant, it answers nothing. Codex's hook gets the answer as its own output instead: see [Codex's answer](#codexs-answer). `{"event": "draft", "text"}`: the prompt box holds `text`, not sent yet. Answers `{"dictated": bool}`: whether it holds what the user dictated with Super Voice's shortcut, by the same rule and within the same 90 seconds as a prompt. A match uses the dictation up, and the plugin sends the box as spoken. No turn changes. A dictation that is nothing but a repeat phrase reads the session's last reply aloud again instead, answering `{"dictated": true, "answered": text, "failed": bool}` as a prompt's `/read` does: the plugin clears the box rather than send it. A dictation that started while a session held the focus is held by that session's drafts alone, so only it sends the dictation by itself; one that started while none did may be any session's draft. A prompt sent is held by whichever session sends it, as the user may have gone on to another session and dictated there. |

Once a plugin has said a turn was typed, `speak` and `listen` refuse in it, so
the assistant answers in writing. A session whose plugin says nothing of its
turns is not held to it. A plugin's own call for what the user asked for
themselves, as Talk's `listen` or a button that reads a reply again, takes
`"asked": true` and is not refused. It doesn't wait for the session's speech
either: the user means to talk over it, or to hear the reply now. No tool
declares `asked`, as with `session`.

A tool a hook calls itself takes `"hook": "codex"`, and then answers as Codex's
hooks read a hook's output: the `UserPromptSubmit` JSON with the note beside a
spoken prompt, `{"decision": "block", "reason": text}` for a `$read` prompt
and for the user's answer to a reply, `{"systemMessage": text}` when that
answer was not heard, and nothing for anything else.

### Codex's answer

Codex has no key for a plugin to add, so there is no Talk to press. Its Stop
hook sends the reply with `listen_after` instead, and the user's answer comes
back as the hook's output. Said, it is `{"decision": "block", "reason": "The
user answered aloud, through Super Voice: …"}`. Codex then goes on with the
same turn, and sends its model the reason as the next prompt, shown in its
terminal under "Blocked by hook". No `UserPromptSubmit` runs for it, so the
daemon starts the user's turn itself, as for any answer: it stays spoken, it
is timed from the answer, and `no_answer_needed` is cleared. The reply to it is
read aloud, and the answer to that listened for, in turn.

1. Nothing heard, or the recording failed: `{"systemMessage": text}`, why,
   which Codex shows, and the turn ends.
2. No answer listened for, as when the user stopped the reply: nothing, and
   the turn ends.
3. The user interrupts Codex (Esc): Codex cancels the call, which stops the
   recording, and what it heard goes nowhere. A reply still playing goes on.

The hook's `timeout` is an hour, not Codex's ten minutes: reading a long reply
and the answer to it may take longer.

### Muted sessions

The user can mute one session's speech, every session of an assistant
([`PATCH /assistants/sessions`](./endpoints/v1/assistants.md#patch-assistantssessions),
`speaks_aloud`), or every assistant
([`/settings/assistants_muted`](./endpoints/v1/settings/assistants_muted.md)).
Then the session speaks only when the user asks:

1. `speak` says nothing. It answers "Not said: the user muted speech for this
   session. Answer in writing." This is not an error.
2. `listen` with a `question` is refused, and asks the model to ask in
   writing. Without one it still records.
3. A spoken turn's reply is not read aloud, and its prompt gets no note.
4. `announce` says nothing.
5. A call with `"asked": true`, as Talk's and a reply read again, still plays.

## Sessions

The daemon tells apart the sessions of one assistant: one Claude Code session,
one Codex thread. A tool call names its session by what the client says of
itself, first match wins:

1. The argument `session`, `{"id", "agent", "folder", "name"?,
   "plugin_version"?}`. No tool
   declares it, and it is not a tool's own argument. `name` is the
   session's name as its assistant shows it: the title of a Claude Code or
   OpenCode session, or an Antigravity CLI conversation, which their plugins
   send. Codex's hooks can't say a thread's name, so for a Codex call that
   names none the daemon reads it from Codex's own `session_index.jsonl`, by
   the session's id. The daemon keeps the last one said, so the model's
   calls, which send none, keep it. The session is named by it, or by its
   folder's last part when no call has said one, as with an older plugin.
   Super Voice's plugins add `session` to every call they make themselves.
   OpenCode's and the Antigravity CLI's set it on the model's calls too, over
   anything the model put there. Claude Code's leaves the model's calls as
   they are, since auto mode approves a call only as the model made it, and
   refuses one that fills `session`. The daemon names the model's calls by
   their connection, item 3. `plugin_version` is the version of the plugin
   making the call, which is the version of the Super Voice that wrote it:
   Claude Code's from its manifest, OpenCode's from the `version.json` beside
   it, Codex's and the Antigravity CLI's filled into their hooks as the
   daemon writes them. The daemon keeps the last one said, and lists it with
   the session, so the app can mark a session still running an older copy
   after the plugin is updated. A placeholder left unfilled,
   `{plugin_version}`, as in a plugin's files read from a checkout, is none.
2. `_meta`: Claude Code's `claudecode/sessionId` and `claudecode/agentId`;
   Codex's `sessionId` (the conversation) and `threadId` (an agent's thread,
   when it differs), with the folder from the first git root in
   `x-codex-turn-metadata`; OpenCode's `ai.opencode/sessionID`.
3. The connection: the `Mcp-Session-Id` the daemon gives each connection at
   `initialize`, which clients before the 2026-07-28 revision send back. A
   call that names its session ties its connection to it, so a later call
   over the same connection that names nothing is that session's too; a
   connection nothing named is a session of its own.
4. Otherwise all the caller's calls are one session.

A session is listed from its first call, or from its plugin's `session`
start, until its plugin says it ended, its assistant is disconnected, or it
goes quiet: 3 minutes for one its plugin opened, which checks in at least once a
minute, and 30 minutes for any other. One still recording stays listed. Off
the list, a session that went quiet is remembered for a day: its turn,
spoken or typed, and its replies, so a long task that said nothing to Super
Voice ends in the turn it began. The speech and the
recording a session starts are its own: `stop` and `status` see only those.
[`GET /assistants`](endpoints/v1/assistants.md) lists each assistant's open
sessions.

## Instructions

`initialize` answers with instructions for the model: what the tools do, to give
a question to `listen` rather than call `speak` first, and to use them only
while the user is talking to it by voice. A prompt the user typed gets a
written answer, even one that asks it to speak. Claude Code's and OpenCode's
models are also told to call `context` in every turn, typed or spoken,
before they write their reply, and to set `no_answer_needed` when the reply needs no answer. The
Antigravity CLI's and Codex's models are told the same of their spoken turns
in the note beside each spoken prompt, when their key may listen. The model of
a key made by hand that may listen is told to call `context` in every
turn, before its reply, and that Super Voice hears its `listen` calls and the user's next
dictation with it.

Claude Code's and OpenCode's models are also told in full what to give
`listen` as its `context`, and `listen`'s schema says the same:

1. Names of people, products, projects, repos and branches.
2. File, folder, function and command names, spelled as written.
3. Acronyms and jargon a speech model would mishear.
4. Not common words.
5. The most likely first, up to 50.
6. `prompt`: one line on what the user is about to talk about.
7. The prompt and the terms in the language the user speaks with the model,
   the language of their prompts, not English by default. Names and code stay
   spelled as written.

The other assistants' models are told in a line, for now.

Where Super Voice has a plugin, it holds the model to this: the plugin says
whether each prompt was spoken, with the `turn` tool, and `speak` and `listen`
refuse in a typed turn. An assistant connected without one, as with a key made
by hand, is only told.

## Transport

[Streamable HTTP](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports),
with every message a `POST` of its own. The server sends an `Mcp-Session-Id`
with its answer to `initialize`, and uses the one a client sends back only to
tell its sessions apart (see [Sessions](#sessions)) and to match a cancel to
its call. It never refuses a request for a missing or unknown one, so a
client whose id is from before a restart goes on as it was. Between
messages it keeps the tool calls in flight and each session's turn and
replies, in memory: a restart forgets them.

| Message                                   | Answer                                                     |
|-------------------------------------------|------------------------------------------------------------|
| `initialize`, `ping`, `tools/list`        | `200` `application/json`, the JSON-RPC response            |
| `tools/call`                              | `200` `text/event-stream`, see below                       |
| A notification, such as `notifications/initialized` | `202`, no body                                   |
| A JSON-RPC response                       | `202`, no body. This server sends no requests to answer.   |
| An unknown method                         | `200` `application/json`, the JSON-RPC error `-32601`     |
| A body that is not JSON                   | `400`, the JSON-RPC error `-32700`, with `id` `null`      |
| JSON that is not one message, a batch included | `400`, the JSON-RPC error `-32600`                   |

`GET` and any other method but `POST` are `405`: the server opens no stream of
its own. A request whose `MCP-Protocol-Version` header names a version this
server does not speak is `400`.

The versions it speaks are `2025-11-25` and `2025-06-18`. It does not speak
`2025-03-26`, whose servers take batches of messages.
`initialize` agrees on the one the client asks for, or offers `2025-11-25` when
it asks for another.

### A tool call's stream

A tool call can take minutes: `listen` waits for the user. Its answer is a
stream, which starts at once and stays busy:

```
: stream-open

: keepalive

: keepalive

event: message
data: {"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"Yes, the second one."}],"isError":false}}

```

1. `: stream-open`, a comment, as soon as the call starts, so the client sees
   the response begin.
2. `: keepalive`, a comment, every two seconds while the tool runs, so neither
   the connection nor a timer the client keeps on it runs out.
3. One `message` event with the JSON-RPC response, and the stream ends.

A call whose request names a `progressToken` in `params._meta` gets each
keepalive as a `message` event instead: a `notifications/progress` under that
token, its `progress` counting the keepalives from 1. A client counts that as
the tool's progress, where it may not count a comment: Claude Code stops a
call that sends no response or progress for five minutes.

```
event: message
data: {"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":3,"progress":1}}

```

The response headers are `content-type: text/event-stream`, `cache-control:
no-store` and `x-accel-buffering: no`.

## Cancelling a call

A call ends without an answer, and its stream ends with no `message` event,
when:

1. The client sends `notifications/cancelled` naming the call's request id.
   Sent with the connection's `Mcp-Session-Id`, it reaches that connection's
   call only: two sessions of one assistant each count their own ids. Sent
   without one, it reaches every call the assistant has running under that
   id.
2. The client closes the connection. The server notices at the next keepalive,
   within two seconds.
3. The user disconnects the assistant, or revokes the key made by hand. The key
   stops working for new requests at once, and its calls running are cancelled.

What cancelling does depends on where the call is:

1. `speak` goes on speaking, as `POST /v1/tts/speak` does when its client hangs
   up. Only the wait for it ends. `POST /v1/tts/speak/stop`, or the user's own
   shortcut, stops it.
2. `listen` asking its question stops the question, if it is still the one
   speaking. Speech started since is left alone.
3. `listen` recording stops the recording. The take still finishes, so the
   microphone is freed as at any other stop, and its text goes nowhere.

## Example

With a key in `$KEY`:

```bash
curl -s http://127.0.0.1:7300/v1/mcp \
     -H "Authorization: Bearer $KEY" \
     -H 'Content-Type: application/json' \
     -H 'Accept: application/json, text/event-stream' \
     -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"listen","arguments":{"question":"Which one should I open?"}}}'
```
