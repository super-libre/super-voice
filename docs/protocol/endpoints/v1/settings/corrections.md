# `/settings/corrections`

How to write the words the transcription model keeps mishearing: a list of
rules, each a word or phrase as the model writes it (`heard`) and how to write
it instead (`written`). Empty by default.

Every transcript has them applied: each live preview (published on
[`/events`](../events.md), streamed by `/stt/transcribe`, and typed while
preview typing is on) and the final transcript, before the post-processor and
before anything is typed, copied or answered, including to an assistant's MCP
`listen`. A change applies from the next preview. A take that keeps listening
is corrected once, after its parts are joined; a take that is nothing but a
[voice command](./voice_commands.md)'s repeat phrase is left as heard.

How a rule matches:

- **Whole words or phrases.** `claude` is not found in `Claudette`, nor `v2` in
  `v20`. A word is letters, digits, `_` and combining marks, in any script; in
  a script written without spaces (Chinese, Japanese, Thai) a rule matches
  wherever its characters are. An end of a rule that is not a word character
  (`C++`, `.NET`) needs no boundary there.
- **Any case.** `Super Boys` and `SUPER BOYS` match the rule for `super boys`.
- **Any spacing.** A space in `heard` matches any run of whitespace.
- **Exactly as written.** `written` goes in as given, and is not matched again.
- **Leftmost, then longest.** Where several rules match at one place, the
  longest `heard` wins.
- **An empty `written` takes the words out.** A rule like
  `{ "heard": "um", "written": "" }` removes a filler word. The text reads as
  if the words were never said:
  - One space stays between the words either side. `I um think` is
    `I think`.
  - No space is left before a mark. `I think um.` is `I think.`
  - A comma that set the words off goes with them where nothing needs it: at
    the start of the text or of a line, after another comma, or after the
    end of a sentence. `Um, I think` is `I think`, and `So, um, I think` is
    `So, I think`.
  - A sentence of nothing but the words goes. `Right. Um. Next.` is
    `Right. Next.`
  - Where the words started a sentence with a capital, the word that now
    starts it gets one. A sentence starts at the start of the text or of a
    line, or after `.`, `?` or `!` and a space. `Um, so we go.` is
    `So we go.`, and `Right. Um, next.` is `Right. Next.`
  - Only a word in lowercase gets a capital. A word with a capital, a digit
    or `_` in it stays as it is: `Um, iPhone sales rose.` is
    `iPhone sales rose.` A word in a script without case stays too.
  - Elsewhere the words around keep their case, as with any rule.
    `So, Um, we go` is `So, we go`.

There are no patterns or regular expressions: `heard` is the words to find.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/corrections`

Replaces the whole list.

**Request:**

```http
POST /settings/corrections HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "corrections": [
    { "heard": "super boys",  "written": "Super Voice" },
    { "heard": "clawed code", "written": "Claude Code" },
    { "heard": "um",          "written": "" }
  ]
}
```

| Field                     | Type   | Required | Notes                                              |
|---------------------------|--------|----------|----------------------------------------------------|
| `corrections`             | array  | yes      | Every rule, in order. `[]` clears them.            |
| `corrections[].heard`     | string | yes      | The word or phrase as the model writes it.         |
| `corrections[].written`   | string | yes      | What is written in its place, exactly as given. Empty takes the words out. |

Each side is trimmed and the whitespace inside `heard` collapsed to single
spaces. A rule with an empty `heard` is dropped, and so is one whose `heard`
an earlier rule already has, without regard to case: an editor that keeps an
empty row for the next rule can send it as it is. A rule with an empty
`written` is kept: it takes its words out. So an editor does not send a
rule whose `written` is still being typed. At most 500 rules, each side
at most 200 characters, counted after that.

**Response (200):** the list as stored.

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status": "success",
  "corrections": [
    { "heard": "super boys",  "written": "Super Voice" },
    { "heard": "clawed code", "written": "Claude Code" },
    { "heard": "um",          "written": "" }
  ]
}
```

**Errors:**

| HTTP | `message`                   | Meaning                                                              |
|------|-----------------------------|----------------------------------------------------------------------|
| 400  | `error_code: invalid_value` | More than 500 rules, a side over 200 characters, or not a list of rules |
| 401  | `invalid_session`           | Token unknown / expired / `exe_changed`                              |
| 403  | `scope_denied`              | Token lacks the `settings` scope                                     |

A refused list leaves the stored one unchanged.

A change is announced as `settings_changed` with `setting: "corrections"` and
`feature: "stt"` on [`/events`](../events.md).

## `GET /settings/corrections`

**Request:**

```http
GET /settings/corrections HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status": "success",
  "corrections": [
    { "heard": "super boys", "written": "Super Voice" }
  ]
}
```

The list in force, cleaned as a write is: a config file edited by hand reads
back as what is applied.

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
