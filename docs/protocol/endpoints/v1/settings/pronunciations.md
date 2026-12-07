# `/settings/pronunciations`

How to say words text to speech would otherwise read as they are spelled: a
list of rules, each a word or phrase as it is written (`written`) and what to
say in its place (`said_as`), spelled the way it sounds. Empty by default.

Every text Super Voice speaks has them applied before synthesis:
[`/tts/speak`](../tts/speak.md) and its stream, the read-aloud shortcut and
`/tts/speak/read`, replies an assistant reads aloud, and `/tts/synthesize`.
They match the text after markup is stripped, so `` `kubectl` `` and
`**kubectl**` are found as `kubectl` is. An utterance already speaking keeps
the list it began with.

The rules are applied to each chunk of an utterance: the text the daemon
sends a backend in one request, which ends where a sentence or a line ends. A
word or phrase is therefore found however the text was streamed in, unless a
sentence end is inside it, or it straddles the break the daemon makes in a
single sentence longer than the model takes. A chunk that the pronunciations
make longer than the model takes is split again at its sentence or word
breaks.

How a rule matches:

- **Whole words or phrases.** `Claude` is not found in `Claudette`. A word is
  letters, digits, `_` and combining marks, in any script; in a script written
  without spaces (Chinese, Japanese, Thai) a rule matches wherever its
  characters are. An end of a rule that is not a word character (`C++`,
  `.NET`) needs no boundary there.
- **Any case.** `NGINX` and `Nginx` match the rule for `nginx`.
- **Any spacing.** A space in `written` matches any run of whitespace.
- **Exactly as written.** `said_as` goes in as given, and is not matched again.
- **Leftmost, then longest.** Where several rules match at one place, the
  longest `written` wins.

There are no patterns or regular expressions: `written` is the words to find.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## `POST /settings/pronunciations`

Replaces the whole list.

**Request:**

```http
POST /settings/pronunciations HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{
  "pronunciations": [
    { "written": "kubectl", "said_as": "cube control" },
    { "written": "nginx",   "said_as": "engine x" }
  ]
}
```

| Field                        | Type   | Required | Notes                                           |
|------------------------------|--------|----------|-------------------------------------------------|
| `pronunciations`             | array  | yes      | Every rule, in order. `[]` clears them.         |
| `pronunciations[].written`   | string | yes      | The word or phrase as it is written.            |
| `pronunciations[].said_as`   | string | yes      | What is said in its place, exactly as given.    |

Each side is trimmed and the whitespace inside `written` collapsed to single
spaces. A rule missing either side is dropped, and so is one whose `written`
an earlier rule already has, without regard to case. At most 500 rules, each
side at most 200 characters, counted after that.

**Response (200):** the list as stored.

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status": "success",
  "pronunciations": [
    { "written": "kubectl", "said_as": "cube control" },
    { "written": "nginx",   "said_as": "engine x" }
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

A change is announced as `settings_changed` with `setting: "pronunciations"`
and `feature: "tts"` on [`/events`](../events.md).

## `GET /settings/pronunciations`

**Request:**

```http
GET /settings/pronunciations HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status": "success",
  "pronunciations": [
    { "written": "kubectl", "said_as": "cube control" }
  ]
}
```

The list in force, cleaned as a write is.

**Errors:**

| HTTP | `message`         | Meaning                                  |
|------|-------------------|------------------------------------------|
| 401  | `invalid_session` | Token unknown / expired / `exe_changed`  |
| 403  | `scope_denied`    | Token lacks the `settings` scope         |
