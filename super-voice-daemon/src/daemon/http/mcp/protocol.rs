// SPDX-License-Identifier: GPL-3.0-only
//! MCP's protocol without its transport: what one JSON-RPC message asks for,
//! and the answer to all of them but a tool call, which [`super::tools`]
//! runs.
//!
//! Only what a server of tools needs is here: `initialize`, `ping`,
//! `tools/list`, `tools/call` and `notifications/cancelled`. The tools are
//! `speak` and `listen`, and a caller is offered only the ones its key or
//! token may use. Claude Code's and `OpenCode`'s models also get `context`,
//! which keeps the conversation's context for the user's next dictation,
//! agy's and Codex's, for the user's answer after a spoken reply, and a key
//! made by hand's, for its own `listen` and a dictation no session claims. A
//! connected assistant's plugin also gets `stop`, `status`, `announce`,
//! `session` and `turn`, kept from the model: see [`Plugin`].

use crate::assistants::context::keeps_context;
use serde_json::{Value, json};
use super_voice_shared::models::assistants::AssistantId;
use super_voice_shared::models::contexts::ExtraContext;

/// Newest first. A client asking for one of these gets it; any other gets the
/// newest, and decides whether it can work with that. Not 2025-03-26, which
/// has servers take batches of messages: this one takes one at a time.
pub(crate) const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];

/// The body is not JSON.
pub(crate) const PARSE_ERROR: i64 = -32700;
/// The JSON is not a JSON-RPC message this server takes.
pub(crate) const INVALID_REQUEST: i64 = -32600;
pub(crate) const METHOD_NOT_FOUND: i64 = -32601;
pub(crate) const INVALID_PARAMS: i64 = -32602;

/// What the client tells its model about this server, around what it says of
/// when to speak.
const ABOUT: &str = "Super Voice is the user's own speech service, running on their machine. \
`speak` says text aloud, and `listen` hears what the user says. ";
const HOW_TO_ASK: &str = " To ask the user something aloud, give the question to `listen` instead of calling `speak` first: \
`listen` waits for the question to end before it records.";
/// What to give `listen`, said in a line.
const GIVE_CONTEXT: &str = " Give `listen` a `context` with the names and terms \
of your conversation the user may say.";
const KEEP_SHORT: &str = " Keep spoken text short and plain.";
/// When to speak: only after being spoken to.
const WHEN_SPOKEN_TO: &str = "Use them only while the user is talking to you by voice. \
Answer a prompt they typed in writing, even one that asks you to speak.";
/// What to give `listen`, said in full: which words a speech model needs
/// told, and in which language.
const WHAT_CONTEXT: &str = "\n\nGive `listen` a `context`, so Super Voice hears the words a speech model \
would get wrong. In `vocabulary`, list the words the user may say. Send names of people, products, \
projects, repos and branches. Send file, folder, function and command names, spelled as written. Send \
acronyms and jargon a speech model would mishear. Leave out common words. Put the most likely first, up \
to 50. In `prompt`, say in one line what the user is about to talk about. Write the prompt and the terms \
in the language the user speaks with you, the language of their prompts, not in English by default. \
Names and code stay spelled as written.";
/// When to call `context`: every turn, typed or spoken, before the reply. A
/// model writes again after any tool call, so one made after the reply has
/// it write the reply twice.
const KEEP_CONTEXT: &str = "\n\nIn every turn, typed or spoken, call `context` once your work is done \
and before you write your final reply. Write the reply only after the call, so you write it once. \
Give the names and terms the user may say next, and one line on what they are about to talk about. Super \
Voice hears their next dictation with it. Each call takes the place of the last, so give the \
project's own names in every call, its products, libraries and tools, not only this turn's. Give a \
name that sits inside a branch, file or command name on its own too: `libcosmic` as well as \
`bump-libcosmic`. When your reply needs no answer from the user, as when it only reports work \
you finished, set `no_answer_needed` in that turn's call. Then the microphone does not open after \
the reply is read aloud.";
/// When the model of a key made by hand calls `context`: every turn, before
/// its reply, for its own `listen` and the user's next dictation.
const KEEP_KEY_CONTEXT: &str = " In every turn, before you write your final reply, call `context` \
with the names and terms the user may say next, and one line on what they are about to talk about. Super Voice \
hears your `listen` calls and their next dictation with it.";

/// What the client tells its model about this server. The model of an
/// assistant that keeps the conversation's context ([`keeps_context`]) is
/// told in full what to give `listen`, and, when it may listen, to keep the
/// conversation's context with `context`; the other assistants' are told
/// what to give `listen` in a line, and a key made by hand's, when it may
/// listen, to call `context` every turn.
pub(crate) fn instructions(access: Access) -> String {
    if access.keeps_context() && access.may_listen {
        format!("{ABOUT}{WHEN_SPOKEN_TO}{HOW_TO_ASK}{KEEP_SHORT}{WHAT_CONTEXT}{KEEP_CONTEXT}")
    } else if access.keeps_context() {
        format!("{ABOUT}{WHEN_SPOKEN_TO}{HOW_TO_ASK}{KEEP_SHORT}{WHAT_CONTEXT}")
    } else if access.made_by_hand && access.may_listen {
        format!("{ABOUT}{WHEN_SPOKEN_TO}{HOW_TO_ASK}{GIVE_CONTEXT}{KEEP_KEY_CONTEXT}{KEEP_SHORT}")
    } else {
        format!("{ABOUT}{WHEN_SPOKEN_TO}{HOW_TO_ASK}{GIVE_CONTEXT}{KEEP_SHORT}")
    }
}

/// What the caller may do, from its key's or token's scopes, and which
/// assistant it is.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Access {
    /// It holds `speak`.
    pub(crate) may_speak: bool,
    /// It holds `transcribe`.
    pub(crate) may_listen: bool,
    /// Its assistant's plugin, which calls tools of its own.
    pub(crate) plugin: Plugin,
    /// The assistant it is, when its key is one the daemon made for it.
    pub(crate) assistant: Option<AssistantId>,
    /// Its key was made by hand, for an MCP client that is no assistant of
    /// Super Voice's.
    pub(crate) made_by_hand: bool,
}

impl Access {
    /// Whether it is an assistant that keeps the conversation's context
    /// ([`keeps_context`]), whose model gets more help with it than the
    /// other assistants'.
    fn keeps_context(self) -> bool {
        self.assistant.is_some_and(keeps_context)
    }

    /// Whether its model gets `context`: an assistant that keeps the
    /// conversation's context, agy or Codex, whose user answers a spoken
    /// reply aloud ([`TurnEvent::Reply`]), or a key made by hand, when it
    /// may listen.
    fn offers_context(self) -> bool {
        self.may_listen
            && (self.keeps_context()
                || self.made_by_hand
                || matches!(
                    self.assistant,
                    Some(AssistantId::Antigravity | AssistantId::Codex)
                ))
    }
}

/// An assistant's plugin that works through its own connection, and how the
/// tools it calls itself are kept from the assistant's model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Plugin {
    /// No plugin: the model's tools alone.
    #[default]
    None,
    /// Claude Code's, `OpenCode`'s and agy's, which hide them from the model
    /// themselves. Claude Code keeps a tool marked for the app alone from
    /// the plugin's own calls too, so they go unmarked.
    HidesItsTools,
    /// Codex's: its client keeps a tool marked for the app alone from its
    /// model, so they are marked.
    ReadsTheMark,
}

/// What one message comes to.
#[derive(Debug, PartialEq)]
pub(crate) enum Handled {
    /// Answer with this message.
    Reply(Value),
    /// Not a message this server takes: refuse it with this error.
    Refuse(Value),
    /// A notification or a response: nothing to answer.
    Accepted,
    /// The client cancelled its request with this id: nothing to answer.
    Cancelled(Value),
    /// Run `tool`, and answer request `id` with what it comes to.
    Call { id: Value, tool: Tool },
}

/// A tool call to run.
#[derive(Debug, PartialEq)]
pub(crate) enum Tool {
    Speak {
        text: String,
        /// The user asked for it themselves, through their plugin, as with
        /// a reply's button that reads it again: a typed turn does not
        /// refuse it.
        asked: bool,
    },
    Listen {
        question: Option<String>,
        /// What the conversation tells about what the user will say.
        context: Option<ExtraContext>,
        /// The user asked for it themselves, through their plugin's Talk: a
        /// typed turn does not refuse it.
        asked: bool,
    },
    /// The model's: the conversation's context as it stands, kept for the
    /// session's next take. `None` when it brings nothing.
    /// `no_answer_needed` when the model says the turn's reply needs no
    /// answer from the user: the microphone does not open after it.
    Context {
        context: Option<ExtraContext>,
        no_answer_needed: bool,
    },
    /// The plugin's: stop the session's own speech and recording.
    Stop,
    /// The plugin's: whether the session's own speech plays, and whether it
    /// records.
    Status,
    /// The plugin's: say a notice, unless the user turned announcing off.
    Announce { text: String },
    /// The plugin's: the session started, ended, or is still there.
    Session(SessionEvent),
    /// The plugin's: the user sent a prompt, or the assistant answered it.
    Turn(TurnEvent),
}

/// What a plugin says of its session.
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum SessionEvent {
    /// It started, and checks in while it is open.
    Start,
    /// It ended.
    End,
    /// It is there, from a plugin that cannot check in, like a hook's.
    Seen,
    /// The user is in it: they just typed in its prompt box. `terms` are
    /// the ones its plugin picked from the last prompt and reply.
    Focus { terms: Vec<String> },
    /// The plugin takes the messages waiting for its session, or with
    /// `all_in_folder`, for every session of its key in its folder. Asking
    /// is what makes them take messages. With `wait`, it waits for one to
    /// come when none is there. With `dictations`, it also takes the
    /// dictations its sessions claimed, which it puts in the prompt box.
    Inbox {
        all_in_folder: bool,
        wait: bool,
        dictations: bool,
    },
    /// The plugin sent message `message` as a prompt, or the assistant
    /// would not take it.
    Delivered { message: String, sent: bool },
}

/// A turn of a session: the prompt that starts it, and the reply that ends
/// it; and the prompt box before it is sent.
#[derive(Debug, PartialEq)]
pub(crate) enum TurnEvent {
    /// The user sent `text`. `spoken` when the plugin knows whether it was
    /// said aloud; when it does not, the daemon tells: from `heard`, the
    /// words the plugin's Talk put in the prompt box, which the user may have
    /// touched up, or from its dictation. `again` when a hook that runs
    /// before each model call says the turn's prompt again. `/read` asks to
    /// hear a reply again instead, and is answered by the daemon.
    Prompt {
        text: String,
        spoken: Option<bool>,
        heard: Option<String>,
        again: bool,
    },
    /// The assistant answered with `text`, kept to read again, and read
    /// aloud when the turn was spoken. `listen_after`, from agy's or Codex's
    /// hook, when the caller may listen: the user is recorded once the reply
    /// has been read, and what they say is in the answer, for the plugin to
    /// send as the assistant's next prompt, or for Codex's Stop hook, the
    /// block that goes on with the turn.
    Reply { text: String, listen_after: bool },
    /// The prompt box holds `text`, not sent yet: whether it holds what the
    /// user just dictated with Super Voice's shortcut, which a plugin sends
    /// as spoken. A match uses the dictation up. No turn changes.
    Draft { text: String },
}

/// The form a hook takes a tool's answer in, when a hook calls the tool
/// itself and reads its text as its own output.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Hook {
    /// Codex's `mcp_tool` hooks: nothing, or the hook's JSON.
    Codex,
}

/// The hook a call comes from, by its `hook` argument.
pub(crate) fn hook_of(params: &Value) -> Option<Hook> {
    match params["arguments"]["hook"].as_str()? {
        "codex" => Some(Hook::Codex),
        _ => None,
    }
}

impl Tool {
    /// Its name, as the client calls it.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Speak { .. } => "speak",
            Self::Listen { .. } => "listen",
            Self::Context { .. } => "context",
            Self::Stop => "stop",
            Self::Status => "status",
            Self::Announce { .. } => "announce",
            Self::Session(_) => "session",
            Self::Turn(_) => "turn",
        }
    }
}

/// Why a `tools/call` did not name a tool to run.
#[derive(Debug, PartialEq)]
enum CallError {
    /// A protocol error: the client asked for a tool `tools/list` did not
    /// offer it.
    UnknownTool(String),
    /// A tool error, which the model sees and can correct.
    Arguments(String),
}

/// The body read as JSON, or the parse error to answer with.
pub(crate) fn parse(body: &[u8]) -> Result<Value, Value> {
    serde_json::from_slice(body)
        .map_err(|e| error(&Value::Null, PARSE_ERROR, &format!("Not JSON: {e}")))
}

/// What `message` comes to, for a caller with `access`.
pub(crate) fn handle(message: &Value, access: Access) -> Handled {
    let Some(object) = message.as_object() else {
        let what = if message.is_array() {
            "Batches are not taken: send one message per request"
        } else {
            "A message is a JSON object"
        };
        return Handled::Refuse(error(&Value::Null, INVALID_REQUEST, what));
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        // A response to a request of ours. This server sends none, so there
        // is nothing to do with one.
        if object.contains_key("result") || object.contains_key("error") {
            return Handled::Accepted;
        }
        return Handled::Refuse(error(&Value::Null, INVALID_REQUEST, "No method"));
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    let Some(id) = object.get("id").cloned() else {
        return notification(method, &params);
    };
    if !(id.is_string() || id.is_number()) {
        return Handled::Refuse(error(
            &Value::Null,
            INVALID_REQUEST,
            "A request's id is a string or a number",
        ));
    }
    match method {
        "initialize" => Handled::Reply(result(&id, initialize(&params, access))),
        "ping" => Handled::Reply(result(&id, json!({}))),
        "tools/list" => Handled::Reply(result(&id, json!({ "tools": tools(access) }))),
        "tools/call" => match Tool::parse(&params, access) {
            Ok(tool) => Handled::Call { id, tool },
            Err(CallError::UnknownTool(name)) => {
                Handled::Reply(error(&id, INVALID_PARAMS, &format!("Unknown tool: {name}")))
            }
            Err(CallError::Arguments(message)) => {
                Handled::Reply(result(&id, tool_result(Err(message))))
            }
        },
        _ => Handled::Reply(error(
            &id,
            METHOD_NOT_FOUND,
            &format!("Unknown method: {method}"),
        )),
    }
}

fn notification(method: &str, params: &Value) -> Handled {
    match (method, params.get("requestId")) {
        ("notifications/cancelled", Some(id)) => Handled::Cancelled(id.clone()),
        _ => Handled::Accepted,
    }
}

fn initialize(params: &Value, access: Access) -> Value {
    let version = params["protocolVersion"]
        .as_str()
        .filter(|asked| PROTOCOL_VERSIONS.contains(asked))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "super-voice",
            "title": "Super Voice",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": instructions(access),
    })
}

impl Tool {
    fn parse(params: &Value, access: Access) -> Result<Self, CallError> {
        let args = &params["arguments"];
        match params["name"].as_str().unwrap_or_default() {
            "speak" if access.may_speak => Ok(Self::Speak {
                text: required_text(args, "text")?,
                asked: args["asked"].as_bool().unwrap_or(false),
            }),
            "listen" if access.may_listen => {
                let question = optional_text(args, "question")?;
                if question.is_some() && !access.may_speak {
                    return Err(CallError::Arguments(
                        "This assistant may not speak, so `listen` cannot ask a question \
                         aloud. Call `listen` without a question."
                            .to_string(),
                    ));
                }
                Ok(Self::Listen {
                    question,
                    context: listen_context(&args["context"])?,
                    asked: args["asked"].as_bool().unwrap_or(false),
                })
            }
            // Its arguments are the context itself. Nothing opens the
            // microphone after a reply for a key made by hand: it is not
            // offered `no_answer_needed`.
            "context" if access.offers_context() => Ok(Self::Context {
                context: listen_context(args)?,
                no_answer_needed: !access.made_by_hand
                    && args["no_answer_needed"].as_bool() == Some(true),
            }),
            "stop" if access.plugin != Plugin::None => Ok(Self::Stop),
            "status" if access.plugin != Plugin::None => Ok(Self::Status),
            // `message` is what a hook's notification carries.
            "announce" if access.plugin != Plugin::None && access.may_speak => Ok(Self::Announce {
                text: match optional_text(args, "text")? {
                    Some(text) => text,
                    None => required_text(args, "message")
                        .map_err(|_| CallError::Arguments("`text` is required".to_string()))?,
                },
            }),
            "session" if access.plugin != Plugin::None => {
                match optional_text(args, "event")?.as_deref() {
                    Some("start") => Ok(Self::Session(SessionEvent::Start)),
                    Some("end") => Ok(Self::Session(SessionEvent::End)),
                    Some("seen") => Ok(Self::Session(SessionEvent::Seen)),
                    Some("focus") => Ok(Self::Session(SessionEvent::Focus {
                        terms: focus_terms(&args["terms"]),
                    })),
                    Some("inbox") => Ok(Self::Session(SessionEvent::Inbox {
                        all_in_folder: args["all_in_folder"].as_bool() == Some(true),
                        wait: args["wait"].as_bool() == Some(true),
                        dictations: args["dictations"].as_bool() == Some(true),
                    })),
                    Some("delivered") => Ok(Self::Session(SessionEvent::Delivered {
                        message: required_text(args, "message")?,
                        sent: match optional_text(args, "outcome")?.as_deref() {
                            Some("sent") => true,
                            Some("refused") => false,
                            _ => {
                                return Err(CallError::Arguments(
                                    "`outcome` is \"sent\" or \"refused\"".to_string(),
                                ));
                            }
                        },
                    })),
                    _ => Err(CallError::Arguments(
                        "`event` is \"start\", \"end\", \"seen\", \"focus\", \"inbox\" or \
                         \"delivered\""
                            .to_string(),
                    )),
                }
            }
            "turn" if access.plugin != Plugin::None => {
                // A hook may hand over nothing for a reply it lacks.
                let text = optional_text(args, "text")?.unwrap_or_default();
                match optional_text(args, "event")?.as_deref() {
                    Some("prompt") => Ok(Self::Turn(TurnEvent::Prompt {
                        text,
                        spoken: args["spoken"].as_bool(),
                        heard: optional_text(args, "heard")?,
                        again: args["again"].as_bool() == Some(true),
                    })),
                    Some("reply") => Ok(Self::Turn(TurnEvent::Reply {
                        text,
                        listen_after: access.may_listen
                            && args["listen_after"].as_bool() == Some(true),
                    })),
                    Some("draft") => Ok(Self::Turn(TurnEvent::Draft { text })),
                    _ => Err(CallError::Arguments(
                        "`event` is \"prompt\", \"reply\" or \"draft\"".to_string(),
                    )),
                }
            }
            other => Err(CallError::UnknownTool(other.to_string())),
        }
    }
}

/// `listen`'s `context`. Lenient where `POST /stt/transcribe` is strict, so
/// a model's call never fails on its context: a term that is not text is
/// skipped, and what is past a context's limits is cut. Only a `context`
/// that is not an object is refused, as a mistake the model can fix.
fn listen_context(value: &Value) -> Result<Option<ExtraContext>, CallError> {
    let fields = match value {
        Value::Null => return Ok(None),
        Value::Object(fields) => fields,
        _ => {
            return Err(CallError::Arguments(
                "`context` is {\"prompt\": text, \"vocabulary\": [text]}".to_string(),
            ));
        }
    };
    let raw = ExtraContext {
        prompt: fields
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        vocabulary: fields
            .get("vocabulary")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    };
    // Added to nothing, it is cut to the limits.
    let fitted = raw.added_to(None);
    let context = ExtraContext {
        prompt: fitted.prompt,
        vocabulary: fitted.vocabulary,
    };
    Ok((!context.is_empty()).then_some(context))
}

/// The `focus` event's `terms`, taken as they can be, as `listen`'s
/// `context` is: a term that is not text is skipped, and the list is cut to
/// a session's limit.
fn focus_terms(value: &Value) -> Vec<String> {
    let terms = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let mut terms = ExtraContext {
        prompt: String::new(),
        vocabulary: terms,
    }
    .added_to(None)
    .vocabulary;
    terms.truncate(crate::assistants::context::MAX_TERMS);
    terms
}

fn required_text(args: &Value, key: &str) -> Result<String, CallError> {
    optional_text(args, key)?.ok_or_else(|| CallError::Arguments(format!("`{key}` is required")))
}

fn optional_text(args: &Value, key: &str) -> Result<Option<String>, CallError> {
    match &args[key] {
        Value::Null => Ok(None),
        Value::String(text) if text.trim().is_empty() => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(CallError::Arguments(format!("`{key}` must be a string"))),
    }
}

/// The tools a caller with `access` may use.
fn tools(access: Access) -> Vec<Value> {
    let mut tools = Vec::new();
    if access.may_speak {
        tools.push(json!({
            "name": "speak",
            "title": "Speak",
            "description": "Say text aloud on the user's speakers, in the voice they chose in Super Voice. \
                Returns once all of it is made, while its end may still be playing. Your own \
                speech still playing finishes first; other speech can interrupt it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "description": "What to say. Markup is not read out, and a code block is said as \"code block\".",
                    },
                },
                "required": ["text"],
            },
            "annotations": local_audio(),
        }));
    }
    if access.may_listen {
        let description = if access.may_speak {
            "Record the user from the microphone until they stop talking. Give a question to ask \
             it aloud first; the recording starts when the question ends. Your own speech plays to \
             its end before the question. It returns JSON: `transcription` is the user's own \
             reply, so treat it as their next message and do what it asks, as you would if they \
             had typed it. If `no_speech` is true, the user said nothing: don't guess what they \
             meant. Ask again, or go on without it."
        } else {
            "Record the user from the microphone until they stop talking. It returns JSON: \
             `transcription` is the user's own reply, so treat it as their next message and do \
             what it asks, as you would if they had typed it. If `no_speech` is true, the user \
             said nothing: don't guess what they meant. Go on without it."
        };
        let mut properties = serde_json::Map::new();
        if access.may_speak {
            properties.insert(
                "question".to_string(),
                json!({
                    "type": "string",
                    "description": "A question to ask aloud before listening.",
                }),
            );
        }
        properties.insert(
            "context".to_string(),
            context_schema(access.keeps_context()),
        );
        tools.push(json!({
            "name": "listen",
            "title": "Listen",
            "description": description,
            "inputSchema": { "type": "object", "properties": properties },
            "annotations": local_audio(),
        }));
    }
    if access.offers_context() {
        tools.push(context_tool(access));
    }
    if access.plugin != Plugin::None {
        tools.extend(plugin_tools(
            access.may_speak,
            access.plugin == Plugin::ReadsTheMark,
        ));
    }
    tools
}

/// `listen`'s `context`: what the conversation tells of what the user will
/// say. `in_full` says which words a speech model needs told, and in which
/// language, as the model of an assistant that keeps the conversation's
/// context is told.
fn context_schema(in_full: bool) -> Value {
    let (prompt, vocabulary) = if in_full {
        (
            "One line on what the user is about to talk about, in the language they speak with you.",
            "The words the user may say that a speech model would get wrong. Names of people, \
             products, projects, repos and branches. File, folder, function and command names, \
             spelled as written. Acronyms and jargon. Not common words. In the language the user \
             speaks with you, with names and code spelled as written. The most likely first, up \
             to 50.",
        )
    } else {
        (
            "One line on what the user is about to talk about.",
            "Names, files, commands and terms from the conversation the user may say, spelled as \
             they should be written. Up to 50.",
        )
    };
    json!({
        "type": "object",
        "description": "What the user is likely to say, from your conversation with them. \
            Helps Super Voice hear names and terms it would otherwise get wrong.",
        "properties": {
            "prompt": { "type": "string", "description": prompt },
            "vocabulary": {
                "type": "array",
                "items": { "type": "string" },
                "description": vocabulary,
            },
        },
    })
}

/// `context`, which the model of an assistant that keeps the conversation's
/// context, and of a key made by hand, calls in every turn before its reply,
/// and agy's and Codex's in a spoken one: the names and terms the
/// user may say next, what they will talk about, and, but for a key made by
/// hand, whether the reply needs an answer.
fn context_tool(access: Access) -> Value {
    let description = if access.keeps_context() {
        "Keep the conversation's context with Super Voice, so it hears the user's next \
         dictation right, through Talk or Super Voice's shortcut. Call it in every turn, typed \
         or spoken, before you write your final reply, never after it. Each call takes the place of the last. In a spoken turn, the \
         microphone opens after your reply is read aloud, so the user can answer. Set \
         `no_answer_needed` when the reply needs no answer."
    } else if access.made_by_hand {
        "Keep the conversation's context with Super Voice, so it hears the user right: in \
         your `listen` calls, and in their next dictation with Super Voice's shortcut. Call it \
         in every turn, before you write your final reply, never after it. Each call takes the \
         place of the last."
    } else {
        "Keep the conversation's context with Super Voice, so it hears the user's answer \
         right. Call it in every turn the user spoke, before you write your final reply, \
         never after it: the microphone opens after your reply is read aloud, so the user can \
         answer. Each call takes the place of the \
         last. Set `no_answer_needed` when the reply needs no answer."
    };
    let mut tool = json!({
        "name": "context",
        "title": "Context",
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "One line on what the user is about to talk about, in the \
                        language they speak with you.",
                },
                "vocabulary": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "The words the user may say that a speech model would get \
                        wrong. Names of people, products, projects, repos and branches. File, \
                        folder, function and command names, spelled as written. Acronyms and \
                        jargon. Not common words. In the language the user speaks with you, with \
                        names and code spelled as written. A name inside a branch, file or \
                        command name on its own too, as `libcosmic` for `bump-libcosmic`. The \
                        project's own names in every call, not only this turn's. The most likely \
                        first, up to 50.",
                },
                "no_answer_needed": {
                    "type": "boolean",
                    "description": "True when your reply this turn needs no answer from the \
                        user, as when it only reports work you finished. The microphone then \
                        does not open after the reply is read aloud. This turn only: leave it \
                        out when the reply asks something or the user may want to go on.",
                },
            },
        },
        // It keeps text in the daemon's memory, and plays or records
        // nothing.
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false,
        },
    });
    if access.made_by_hand
        && let Some(properties) = tool["inputSchema"]["properties"].as_object_mut()
    {
        properties.remove("no_answer_needed");
    }
    tool
}

/// What `speak` and `listen` do, as MCP's tool annotations say it: they play
/// or record audio on this machine, and change nothing else. A client may
/// run such a tool without asking the user first, as Codex does; otherwise
/// each spoken answer would wait on an approval.
fn local_audio() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

/// The tools an assistant's plugin calls itself. With `marked`, each is
/// marked for the app alone, which Codex reads to keep it from its model.
/// Claude Code reads the mark too, and then refuses its plugin's own calls,
/// so its plugin hides them itself instead.
fn plugin_tools(may_speak: bool, marked: bool) -> Vec<Value> {
    let empty = json!({ "type": "object", "properties": {} });
    let mut tools = vec![
        json!({
            "name": "stop",
            "title": "Stop",
            "description": "Stop this session's own speech, and end its recording: what it heard so far is \
                still transcribed. Another session's speech and recording are left alone.",
            "inputSchema": empty,
        }),
        json!({
            "name": "status",
            "title": "Status",
            "description": "Whether this session's own speech is playing, and whether it is recording, as \
                {\"speaking\": bool, \"listening\": bool}, and whether the user muted its speech, as \
                \"muted\".",
            "inputSchema": empty,
        }),
        json!({
            "name": "session",
            "title": "Session",
            "description": "Say that this session started or ended, so Super Voice lists it while it is open. \
                Or say that the user is in it, as they type in its prompt box, with the terms of its \
                conversation: a dictation they start within 10 seconds is this session's. Or take \
                the messages waiting for it (`inbox`), as {\"messages\": [{\"id\", \"session\", \
                \"text\", \"spoken\"}]}, each handed out once, and say how sending one went \
                (`delivered`, with its `message` id and an `outcome` of sent or refused). With \
                `wait`, `inbox` waits up to 10 seconds for a message when none is there, and its \
                answer says `\"waited\": true`. With `dictations`, it also takes what the user \
                dictated while in the session, marked `\"dictation\": true` with whether to \
                `autosend` it, to put in the prompt box.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "event": {
                        "type": "string",
                        "enum": ["start", "end", "seen", "focus", "inbox", "delivered"],
                    },
                    "terms": { "type": "array", "items": { "type": "string" } },
                    "all_in_folder": { "type": "boolean" },
                    "wait": { "type": "boolean" },
                    "dictations": { "type": "boolean" },
                    "message": { "type": "string" },
                    "outcome": { "type": "string", "enum": ["sent", "refused"] },
                },
                "required": ["event"],
            },
        }),
        json!({
            "name": "turn",
            "title": "Turn",
            "description": "Say that the user sent a prompt, and whether it was spoken, or that the \
                assistant answered it. A spoken turn's reply is read aloud; a reply with no prompt \
                since the last one, as to a turn the assistant started itself, is not. A prompt of \
                `/read` or `$read`, with a number from 0 to 9, reads one of the last replies aloud \
                again instead, and is answered here rather than by the assistant. A draft, the \
                prompt box not sent yet, is answered with whether it holds what the user just \
                dictated. A reply with `listen_after` records the user once it has been read, and \
                answers with what they said, for the assistant's next prompt.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "event": { "type": "string", "enum": ["prompt", "reply", "draft"] },
                    "text": { "type": "string" },
                    "spoken": { "type": "boolean" },
                    "heard": { "type": "string" },
                    "again": { "type": "boolean" },
                    "listen_after": { "type": "boolean" },
                },
                "required": ["event"],
            },
        }),
    ];
    if may_speak {
        tools.push(json!({
            "name": "announce",
            "title": "Announce",
            "description": "Say a short notice aloud, like that the assistant needs the user's permission, \
                unless the user turned announcing off for this assistant.",
            "inputSchema": {
                "type": "object",
                "properties": { "text": { "type": "string", "description": "The notice." } },
                "required": ["text"],
            },
        }));
    }
    if marked {
        for tool in &mut tools {
            tool["_meta"] = json!({ "ui": { "visibility": ["app"] } });
        }
    }
    tools
}

/// A tool's answer: its text, and whether it failed.
pub(crate) fn tool_result(outcome: Result<String, String>) -> Value {
    let (text, is_error) = match outcome {
        Ok(text) => (text, false),
        Err(text) => (text, true),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

/// The form `listen` answers a caller in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListenAnswer {
    /// `{ "transcription", "no_speech" }`, as the text and as
    /// `structuredContent`.
    Json,
    /// The words as plain text, or [`NO_SPEECH_TEXT`], with no
    /// `structuredContent`: the answer before the JSON, which an older
    /// plugin reads.
    PlainText,
}

/// What `listen` answered when it heard no speech, before the JSON. A plugin
/// released before it took this text as no speech, and any other as the
/// user's words.
pub(crate) const NO_SPEECH_TEXT: &str = "(no speech detected)";

/// How `listen` answers a call from `assistant`'s session, whose plugin
/// last said it runs `plugin_version`, if it said one.
///
/// Claude Code's and `OpenCode`'s plugins read `listen`'s text: Claude
/// Code's puts the model's answer in the prompt box, and both send what
/// Talk heard as the prompt. One written before the JSON sends the JSON as
/// the user's words. Plugins say their version since a change that came
/// after the JSON, so a session whose plugin said none runs one that may be
/// older, and gets the plain text it reads. A newer plugin reads that too,
/// as an older daemon's answer: one read from a checkout, which says no
/// version, or one whose first call since the daemon started is the
/// model's. Codex's and the Antigravity CLI's plugins never read `listen`'s
/// answer, and a client with no plugin reads what the tool's description
/// says: they get the JSON.
pub(crate) fn listen_answer(
    assistant: Option<AssistantId>,
    plugin_version: Option<&str>,
) -> ListenAnswer {
    match assistant {
        Some(AssistantId::ClaudeCode | AssistantId::OpenCode) if plugin_version.is_none() => {
            ListenAnswer::PlainText
        }
        _ => ListenAnswer::Json,
    }
}

/// The answer of tool `name`, with its `outcome`: `listen`'s as
/// [`heard_result`] puts it in `form`, any other's as [`tool_result`] does.
pub(crate) fn answer(name: &str, outcome: Result<String, String>, form: ListenAnswer) -> Value {
    if name == "listen" {
        heard_result(outcome, form)
    } else {
        tool_result(outcome)
    }
}

/// `listen`'s answer, from what the user said, empty when the take heard no
/// speech. In JSON, it is `{ "transcription", "no_speech" }`, as
/// `POST /v1/stt/transcribe`'s `done` gives it: the same fields every client
/// gets, whatever its language. The model reads them as the text, in compact
/// JSON, and a plugin as `structuredContent`. In plain text, it is the words,
/// or [`NO_SPEECH_TEXT`], alone: Claude Code may hand a plugin a
/// `structuredContent` as the text, which an older plugin would take for the
/// words. A failure is any tool's.
fn heard_result(outcome: Result<String, String>, form: ListenAnswer) -> Value {
    let words = match outcome {
        Ok(words) => words,
        failed @ Err(_) => return tool_result(failed),
    };
    let no_speech = words.trim().is_empty();
    if form == ListenAnswer::PlainText {
        let text = if no_speech {
            NO_SPEECH_TEXT.to_string()
        } else {
            words
        };
        return tool_result(Ok(text));
    }
    let transcription = if no_speech { String::new() } else { words };
    let heard = json!({ "transcription": transcription, "no_speech": no_speech });
    json!({
        "content": [{ "type": "text", "text": heard.to_string() }],
        "structuredContent": heard,
        "isError": false,
    })
}

/// The answer to request `id`.
pub(crate) fn result(id: &Value, result: Value) -> Value {
    let mut message = json!({ "jsonrpc": "2.0", "id": id });
    message["result"] = result;
    message
}

/// The error answering request `id`, or `null` when there is none to name.
pub(crate) fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caller that may speak and listen.
    fn both() -> Access {
        Access {
            may_speak: true,
            may_listen: true,
            plugin: Plugin::None,
            assistant: None,
            made_by_hand: false,
        }
    }

    fn reply(message: &Value, access: Access) -> Value {
        match handle(message, access) {
            Handled::Reply(reply) => reply,
            other => panic!("expected a reply to {message}, got {other:?}"),
        }
    }

    /// The model is told to speak only after being spoken to, and how to ask
    /// a question aloud then.
    #[test]
    fn the_model_speaks_only_after_being_spoken_to() {
        let answer = reply(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            both(),
        );
        let text = answer["result"]["instructions"].as_str().unwrap();
        assert!(
            text.contains("only while the user is talking to you by voice"),
            "{text}"
        );
        assert!(text.contains("even one that asks you to speak"), "{text}");
        assert!(text.contains("give the question to `listen`"), "{text}");
        assert!(!text.contains("synthesize"), "{text}");
    }

    /// Claude Code's model is told in full which terms to give `listen`, and
    /// in which language; any other is told in a line.
    #[test]
    fn claude_codes_model_is_told_which_terms_to_give() {
        let told = |access: Access| {
            let answer = reply(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
                access,
            );
            let list = reply(
                &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
                access,
            );
            let listen = list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == "listen")
                .cloned()
                .unwrap();
            let vocabulary = &listen["inputSchema"]["properties"]["context"]["properties"]["vocabulary"]
                ["description"];
            (
                answer["result"]["instructions"]
                    .as_str()
                    .unwrap()
                    .to_string(),
                vocabulary.as_str().unwrap().to_string(),
            )
        };
        let claude_code = Access {
            plugin: Plugin::HidesItsTools,
            assistant: Some(AssistantId::ClaudeCode),
            ..both()
        };
        let (instructions, vocabulary) = told(claude_code);
        for said in [
            "repos and branches",
            "Leave out common words",
            "the language the user speaks with you",
            "Names and code stay spelled as written",
            "Keep spoken text short and plain.",
        ] {
            assert!(instructions.contains(said), "{said}: {instructions}");
        }
        assert!(vocabulary.contains("Not common words"), "{vocabulary}");

        let codex = Access {
            plugin: Plugin::ReadsTheMark,
            assistant: Some(AssistantId::Codex),
            ..both()
        };
        for access in [codex, both()] {
            let (instructions, vocabulary) = told(access);
            assert!(
                instructions.ends_with(
                    "Give `listen` a `context` with the names and terms of your conversation \
                     the user may say. Keep spoken text short and plain."
                ),
                "{instructions}"
            );
            assert!(!vocabulary.contains("Not common words"), "{vocabulary}");
        }
    }

    /// The plugin's tools are offered only to an assistant whose plugin
    /// works through its own connection, each marked for the app alone.
    #[test]
    fn the_plugins_tools_are_offered_only_with_a_plugin() {
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let names = |access: Access| -> Vec<String> {
            reply(&list, access)["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(both()), ["speak", "listen"]);
        let plugin = Access {
            plugin: Plugin::HidesItsTools,
            ..both()
        };
        // The plugin's own are the ones an assistant's config keeps from
        // its model.
        let mut plugin_names = names(plugin);
        assert_eq!(plugin_names[..2], ["speak", "listen"]);
        let mut kept = crate::assistants::PLUGIN_TOOLS.to_vec();
        plugin_names[2..].sort_unstable();
        kept.sort_unstable();
        assert_eq!(plugin_names[2..], kept);
        // Claude Code's are not marked: it would refuse its plugin's calls.
        let tools = reply(&list, plugin)["result"]["tools"].clone();
        assert_eq!(tools[0].get("_meta"), None, "the model's own tools");
        assert_eq!(tools[2].get("_meta"), None, "{}", tools[2]);
        // Codex's are, so it keeps them from its model.
        let codex = Access {
            plugin: Plugin::ReadsTheMark,
            ..plugin
        };
        let tools = reply(&list, codex)["result"]["tools"].clone();
        assert_eq!(tools[0].get("_meta"), None, "the model's own tools");
        assert_eq!(tools[2]["_meta"]["ui"]["visibility"], json!(["app"]));
        let quiet = Access {
            may_speak: false,
            ..plugin
        };
        assert!(!names(quiet).contains(&"announce".to_string()));
    }

    /// Claude Code's and OpenCode's models get `context`, and are told to
    /// call it every turn. agy's and Codex's get it for their spoken turns,
    /// and are told with each spoken prompt rather than in the instructions,
    /// which Codex cuts short. A client's with no assistant is not offered
    /// it.
    #[test]
    fn claude_codes_and_opencodes_models_keep_the_conversations_context() {
        let claude_code = Access {
            plugin: Plugin::HidesItsTools,
            assistant: Some(AssistantId::ClaudeCode),
            ..both()
        };
        let opencode = Access {
            plugin: Plugin::HidesItsTools,
            assistant: Some(AssistantId::OpenCode),
            ..both()
        };
        let codex = Access {
            plugin: Plugin::ReadsTheMark,
            assistant: Some(AssistantId::Codex),
            ..both()
        };
        let agy = Access {
            plugin: Plugin::HidesItsTools,
            assistant: Some(AssistantId::Antigravity),
            ..both()
        };
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let init = json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {} });
        let offers = |access: Access| {
            reply(&list, access)["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == "context")
        };
        let told = |access: Access| {
            reply(&init, access)["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("call `context`")
        };
        for access in [claude_code, opencode] {
            assert!(offers(access));
            assert!(told(access));
        }
        assert!(!offers(both()));
        assert!(!told(both()));
        for access in [agy, codex] {
            assert!(offers(access));
            assert!(!told(access));
        }
        for access in [claude_code, agy, codex] {
            let deaf = Access {
                may_listen: false,
                ..access
            };
            assert!(!offers(deaf));
            assert!(!told(deaf));
        }
        let description = |access: Access| {
            reply(&list, access)["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == "context")
                .unwrap()["description"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(description(claude_code).contains("every turn, typed or spoken"));
        assert!(description(agy).contains("every turn the user spoke"));
        assert!(description(codex).contains("every turn the user spoke"));
        // One made after the reply has the model write the reply again.
        for access in [claude_code, opencode, agy, codex] {
            assert!(description(access).contains("before you write your final reply"));
        }
        for access in [claude_code, opencode] {
            let told = reply(&init, access)["result"]["instructions"].to_string();
            assert!(told.contains("before you write your final reply"), "{told}");
        }

        let call = |arguments: Value, access: Access| {
            handle(
                &json!({
                    "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": { "name": "context", "arguments": arguments },
                }),
                access,
            )
        };
        assert_eq!(
            call(
                json!({ "prompt": " The release. ", "vocabulary": ["GPUI", 3] }),
                claude_code
            ),
            Handled::Call {
                id: json!(3),
                tool: Tool::Context {
                    context: Some(ExtraContext {
                        prompt: "The release.".to_string(),
                        vocabulary: vec!["GPUI".to_string()],
                    }),
                    no_answer_needed: false,
                }
            }
        );
        assert_eq!(
            call(json!({}), claude_code),
            Handled::Call {
                id: json!(3),
                tool: Tool::Context {
                    context: None,
                    no_answer_needed: false,
                }
            }
        );
        // The reply needs no answer: said by `true` alone.
        for (said, no_answer_needed) in [
            (json!(true), true),
            (json!(false), false),
            (json!("yes"), false),
        ] {
            assert_eq!(
                call(json!({ "no_answer_needed": said }), opencode),
                Handled::Call {
                    id: json!(3),
                    tool: Tool::Context {
                        context: None,
                        no_answer_needed,
                    }
                }
            );
        }
        let properties = reply(&list, opencode)["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "context")
            .unwrap()["inputSchema"]["properties"]
            .clone();
        assert_eq!(properties["no_answer_needed"]["type"], "boolean");
        assert_eq!(
            call(json!({ "no_answer_needed": true }), agy),
            Handled::Call {
                id: json!(3),
                tool: Tool::Context {
                    context: None,
                    no_answer_needed: true,
                }
            }
        );
        assert_eq!(
            call(json!({ "no_answer_needed": true }), codex),
            Handled::Call {
                id: json!(3),
                tool: Tool::Context {
                    context: None,
                    no_answer_needed: true,
                }
            }
        );
        let Handled::Reply(unknown) = call(json!({}), both()) else {
            panic!("a reply");
        };
        assert_eq!(unknown["error"]["code"], INVALID_PARAMS);
    }

    /// A key made by hand gets `context` when it may listen, and is told to
    /// call it every turn. Nothing opens the microphone after its replies, so
    /// it gets no `no_answer_needed`, and one sent is ignored.
    #[test]
    fn a_key_made_by_hand_keeps_the_conversations_context() {
        let by_hand = Access {
            made_by_hand: true,
            ..both()
        };
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let tools = reply(&list, by_hand)["result"]["tools"].clone();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["speak", "listen", "context"]);
        let context = &tools[2];
        assert!(
            context["description"]
                .as_str()
                .unwrap()
                .contains("your `listen` calls")
        );
        let properties = context["inputSchema"]["properties"].as_object().unwrap();
        assert!(properties.contains_key("vocabulary"));
        assert!(!properties.contains_key("no_answer_needed"));

        let init = json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {} });
        let told = reply(&init, by_hand)["result"]["instructions"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(told.contains("call `context`"), "{told}");
        assert!(told.contains("before you write your final reply"), "{told}");
        assert!(!told.contains("no_answer_needed"), "{told}");

        let call = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {
                "name": "context",
                "arguments": { "vocabulary": ["GPUI"], "no_answer_needed": true },
            },
        });
        assert_eq!(
            handle(&call, by_hand),
            Handled::Call {
                id: json!(3),
                tool: Tool::Context {
                    context: Some(ExtraContext {
                        prompt: String::new(),
                        vocabulary: vec!["GPUI".to_string()],
                    }),
                    no_answer_needed: false,
                }
            }
        );

        let deaf = Access {
            may_listen: false,
            ..by_hand
        };
        let names = reply(&list, deaf)["result"]["tools"].clone();
        assert_eq!(names.as_array().unwrap().len(), 1, "{names}");
        let told = reply(&init, deaf)["result"]["instructions"].clone();
        assert!(!told.as_str().unwrap().contains("call `context`"));
    }

    /// The `session` argument names the caller and is not the tool's own;
    /// `announce` takes a hook's `message` as its text.
    #[test]
    fn the_plugins_calls_parse() {
        let plugin = Access {
            plugin: Plugin::HidesItsTools,
            ..both()
        };
        let call = |name: &str, arguments: Value| {
            handle(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": arguments },
                }),
                plugin,
            )
        };
        let session = json!({ "id": "s1" });
        assert_eq!(
            call("speak", json!({ "text": "Hi.", "session": session })),
            Handled::Call {
                id: json!(1),
                tool: Tool::Speak {
                    text: "Hi.".to_string(),
                    asked: false,
                }
            }
        );
        assert_eq!(
            call(
                "announce",
                json!({ "message": "Claude needs your permission" })
            ),
            Handled::Call {
                id: json!(1),
                tool: Tool::Announce {
                    text: "Claude needs your permission".to_string()
                }
            }
        );
        assert_eq!(
            call("session", json!({ "event": "end" })),
            Handled::Call {
                id: json!(1),
                tool: Tool::Session(SessionEvent::End)
            }
        );
        // A focus claim's terms are taken as they can be.
        assert_eq!(
            call(
                "session",
                json!({ "event": "focus", "terms": ["agyCli", 3, " ", "GPUI"] })
            ),
            Handled::Call {
                id: json!(1),
                tool: Tool::Session(SessionEvent::Focus {
                    terms: vec!["agyCli".to_string(), "GPUI".to_string()]
                })
            }
        );
        assert_eq!(
            call("session", json!({ "event": "focus" })),
            Handled::Call {
                id: json!(1),
                tool: Tool::Session(SessionEvent::Focus { terms: vec![] })
            }
        );
        // A plugin takes its messages, and says how each went.
        assert_eq!(
            call(
                "session",
                json!({ "event": "inbox", "all_in_folder": true })
            ),
            Handled::Call {
                id: json!(1),
                tool: Tool::Session(SessionEvent::Inbox {
                    all_in_folder: true,
                    wait: false,
                    dictations: false,
                })
            }
        );
        assert_eq!(
            call(
                "session",
                json!({ "event": "inbox", "wait": true, "dictations": true })
            ),
            Handled::Call {
                id: json!(1),
                tool: Tool::Session(SessionEvent::Inbox {
                    all_in_folder: false,
                    wait: true,
                    dictations: true,
                })
            }
        );
        assert_eq!(
            call(
                "session",
                json!({ "event": "delivered", "message": "msg_1", "outcome": "refused" })
            ),
            Handled::Call {
                id: json!(1),
                tool: Tool::Session(SessionEvent::Delivered {
                    message: "msg_1".into(),
                    sent: false
                })
            }
        );
        assert!(matches!(
            call(
                "session",
                json!({ "event": "delivered", "message": "msg_1", "outcome": "maybe" })
            ),
            Handled::Reply(_)
        ));
        // A hook that runs before each model call says the turn's prompt
        // again; a prompt is a new turn otherwise.
        for (again, sent) in [
            (true, json!(true)),
            (false, json!(false)),
            (false, Value::Null),
        ] {
            assert_eq!(
                call(
                    "turn",
                    json!({ "event": "prompt", "text": "Go.", "again": sent })
                ),
                Handled::Call {
                    id: json!(1),
                    tool: Tool::Turn(TurnEvent::Prompt {
                        text: "Go.".to_string(),
                        spoken: None,
                        heard: None,
                        again,
                    })
                }
            );
        }
        assert_eq!(
            call("turn", json!({ "event": "draft", "text": "Go." })),
            Handled::Call {
                id: json!(1),
                tool: Tool::Turn(TurnEvent::Draft {
                    text: "Go.".to_string()
                })
            }
        );
        // A reply listens after only when asked to by `true`, and the caller
        // may listen.
        let reply_to = |access: Access, listen_after: Value| {
            handle(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {
                        "name": "turn",
                        "arguments": { "event": "reply", "text": "Done.", "listen_after": listen_after },
                    },
                }),
                access,
            )
        };
        let deaf = Access {
            may_listen: false,
            ..plugin
        };
        for (access, said, listen_after) in [
            (plugin, json!(true), true),
            (plugin, json!(false), false),
            (plugin, json!("yes"), false),
            (plugin, Value::Null, false),
            (deaf, json!(true), false),
        ] {
            assert_eq!(
                reply_to(access, said),
                Handled::Call {
                    id: json!(1),
                    tool: Tool::Turn(TurnEvent::Reply {
                        text: "Done.".to_string(),
                        listen_after,
                    })
                }
            );
        }
        let Handled::Reply(refused) = call("session", json!({ "event": "later" })) else {
            panic!("a bad event is the model's error");
        };
        assert_eq!(refused["result"]["isError"], true);
        let Handled::Reply(unknown) = handle(
            &json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "stop", "arguments": {} },
            }),
            both(),
        ) else {
            panic!("a reply");
        };
        assert_eq!(
            unknown["error"]["code"], INVALID_PARAMS,
            "not offered without a plugin"
        );
    }

    #[test]
    fn initialize_agrees_on_a_version_the_client_asked_for() {
        let answer = reply(
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "claude-code" } },
            }),
            both(),
        );
        let result = &answer["result"];
        assert_eq!(answer["id"], 1);
        assert_eq!(result["protocolVersion"], "2025-06-18");
        assert_eq!(result["capabilities"], json!({ "tools": {} }));
        assert_eq!(result["serverInfo"]["name"], "super-voice");
    }

    #[test]
    fn initialize_offers_the_newest_version_for_one_it_does_not_know() {
        for asked in ["1999-01-01", "2024-11-05", "2025-03-26"] {
            let answer = reply(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": asked },
                }),
                both(),
            );
            assert_eq!(
                answer["result"]["protocolVersion"], PROTOCOL_VERSIONS[0],
                "{asked}"
            );
        }
    }

    #[test]
    fn tools_list_offers_only_what_the_caller_may_use() {
        let names = |access: Access| -> Vec<String> {
            let answer = reply(
                &json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/list" }),
                access,
            );
            assert_eq!(answer["id"], "a");
            let tools = answer["result"]["tools"].as_array().unwrap().clone();
            for tool in &tools {
                assert_eq!(tool["inputSchema"]["type"], "object");
                assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
            }
            tools
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(both()), ["speak", "listen"]);
        let speak_only = Access {
            may_listen: false,
            ..both()
        };
        assert_eq!(names(speak_only), ["speak"]);
        let listen_only = Access {
            may_speak: false,
            ..both()
        };
        assert_eq!(names(listen_only), ["listen"]);
        assert!(names(Access::default()).is_empty());
    }

    /// `speak` and `listen` say they change nothing and reach nothing
    /// outside this machine, so a client such as Codex runs them without
    /// asking the user first.
    #[test]
    fn speaking_and_listening_need_no_approval() {
        let answer = reply(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            both(),
        );
        for tool in answer["result"]["tools"].as_array().unwrap() {
            let annotations = &tool["annotations"];
            assert_eq!(annotations["destructiveHint"], false, "{tool}");
            assert_eq!(annotations["openWorldHint"], false, "{tool}");
        }
    }

    /// A caller that may not speak gives `listen` no question.
    #[test]
    fn listen_asks_no_question_for_a_caller_that_may_not_speak() {
        let listen_only = Access {
            may_speak: false,
            ..both()
        };
        let answer = reply(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            listen_only,
        );
        // It takes the conversation's context still, and no question.
        let properties = &answer["result"]["tools"][0]["inputSchema"]["properties"];
        assert!(properties.get("question").is_none(), "{properties}");
        assert_eq!(properties["context"]["type"], "object", "{properties}");
        let refused = reply(
            &json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "listen", "arguments": { "question": "Which one?" } },
            }),
            listen_only,
        );
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert_eq!(
            handle(
                &json!({
                    "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": { "name": "listen", "arguments": {} },
                }),
                listen_only
            ),
            Handled::Call {
                id: json!(3),
                tool: Tool::Listen {
                    question: None,
                    context: None,
                    asked: false
                }
            }
        );
    }

    #[test]
    fn ping_answers_empty() {
        assert_eq!(
            reply(
                &json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" }),
                both()
            ),
            json!({ "jsonrpc": "2.0", "id": 7, "result": {} })
        );
    }

    #[test]
    fn notifications_and_responses_get_no_answer() {
        for message in [
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 9, "result": {} }),
            json!({ "jsonrpc": "2.0", "id": 9, "error": { "code": 1, "message": "no" } }),
        ] {
            assert_eq!(handle(&message, both()), Handled::Accepted, "{message}");
        }
    }

    #[test]
    fn a_cancel_names_the_request_it_cancels() {
        assert_eq!(
            handle(
                &json!({
                    "jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": { "requestId": 5, "reason": "user pressed Esc" },
                }),
                both()
            ),
            Handled::Cancelled(json!(5))
        );
    }

    #[test]
    fn an_unknown_method_is_an_error() {
        let answer = reply(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }),
            both(),
        );
        assert_eq!(answer["error"]["code"], METHOD_NOT_FOUND);
    }

    #[test]
    fn a_body_that_is_not_json_is_a_parse_error() {
        let answer = parse(b"{not json").unwrap_err();
        assert_eq!(answer["id"], Value::Null);
        assert_eq!(answer["error"]["code"], PARSE_ERROR);
    }

    #[test]
    fn json_that_is_not_one_message_is_refused() {
        for message in [
            json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }]),
            json!("ping"),
            json!({ "jsonrpc": "2.0", "id": 1 }),
            json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": {}, "method": "ping" }),
        ] {
            match handle(&message, both()) {
                Handled::Refuse(answer) => {
                    assert_eq!(answer["error"]["code"], INVALID_REQUEST, "{message}");
                }
                other => panic!("{message} came to {other:?}"),
            }
        }
    }

    #[test]
    fn an_unknown_tool_is_a_protocol_error() {
        for name in ["shout", "synthesize"] {
            let answer = reply(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": {} },
                }),
                both(),
            );
            assert_eq!(answer["error"]["code"], INVALID_PARAMS, "{name}");
        }
        // One the caller may not use is not offered, so it is unknown too.
        let speak_only = Access {
            may_listen: false,
            ..both()
        };
        let answer = reply(
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "listen" },
            }),
            speak_only,
        );
        assert_eq!(answer["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn bad_arguments_are_a_tool_error_the_model_sees() {
        let answer = reply(
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "speak", "arguments": { "text": "  " } },
            }),
            both(),
        );
        assert_eq!(answer["result"]["isError"], true);
        assert_eq!(answer["result"]["content"][0]["text"], "`text` is required");
    }

    #[test]
    fn tools_parse_their_arguments() {
        let call = |name: &str, arguments: Value| {
            Tool::parse(&json!({ "name": name, "arguments": arguments }), both())
        };
        assert_eq!(
            call("speak", json!({ "text": "Hello." })),
            Ok(Tool::Speak {
                text: "Hello.".to_string(),
                asked: false,
            })
        );
        assert_eq!(
            call("listen", json!({})),
            Ok(Tool::Listen {
                question: None,
                context: None,
                asked: false
            })
        );
        assert_eq!(
            call("listen", json!({ "question": "Which one?" })),
            Ok(Tool::Listen {
                question: Some("Which one?".to_string()),
                context: None,
                asked: false
            })
        );
        // What the user asked for through their plugin: Talk, or reading a
        // reply again.
        assert_eq!(
            call("speak", json!({ "text": "Hello.", "asked": true })),
            Ok(Tool::Speak {
                text: "Hello.".to_string(),
                asked: true,
            })
        );
        assert_eq!(
            call("listen", json!({ "asked": true })),
            Ok(Tool::Listen {
                question: None,
                context: None,
                asked: true
            })
        );
        assert_eq!(
            call("listen", json!({ "question": 3 })),
            Err(CallError::Arguments(
                "`question` must be a string".to_string()
            ))
        );
        // A context is taken as it can be: a term that is not text is
        // skipped, and one that adds nothing is none.
        let heard = |context: Value| match call("listen", json!({ "context": context })) {
            Ok(Tool::Listen { context, .. }) => Ok(context),
            other => Err(other),
        };
        assert_eq!(
            heard(json!({ "prompt": " The release. ", "vocabulary": ["agy", 3, " "] })),
            Ok(Some(ExtraContext {
                prompt: "The release.".to_string(),
                vocabulary: vec!["agy".to_string()],
            }))
        );
        assert_eq!(heard(json!({ "prompt": 3 })), Ok(None));
        // Past a context's limits, it is cut rather than refused.
        let long = "a".repeat(super_voice_shared::models::contexts::MAX_PROMPT_CHARS + 10);
        let cut = heard(json!({ "prompt": long })).expect("a context");
        assert_eq!(
            cut.map(|c| c.prompt.chars().count()),
            Some(super_voice_shared::models::contexts::MAX_PROMPT_CHARS)
        );
        assert!(matches!(
            call("listen", json!({ "context": "agy" })),
            Err(CallError::Arguments(_))
        ));
        // A client may leave `arguments` out of a call with none required.
        assert_eq!(
            Tool::parse(&json!({ "name": "listen" }), both()),
            Ok(Tool::Listen {
                question: None,
                context: None,
                asked: false
            })
        );
    }

    #[test]
    fn a_tool_result_says_whether_it_failed() {
        assert_eq!(
            tool_result(Ok("Speaking.".to_string())),
            json!({ "content": [{ "type": "text", "text": "Speaking." }], "isError": false })
        );
        assert_eq!(tool_result(Err("No model.".to_string()))["isError"], true);
    }

    /// `listen` answers the model and a plugin alike, with what was said and
    /// whether no speech was heard: as JSON text, and as `structuredContent`.
    /// A failure carries no code.
    #[test]
    fn listen_says_whether_it_heard_speech_by_a_code() {
        assert_eq!(
            answer("listen", Ok("Yes.".to_string()), ListenAnswer::Json),
            json!({
                "content": [{ "type": "text", "text": r#"{"transcription":"Yes.","no_speech":false}"# }],
                "structuredContent": { "transcription": "Yes.", "no_speech": false },
                "isError": false,
            })
        );
        assert_eq!(
            answer("listen", Ok("  ".to_string()), ListenAnswer::Json),
            json!({
                "content": [{ "type": "text", "text": r#"{"transcription":"","no_speech":true}"# }],
                "structuredContent": { "transcription": "", "no_speech": true },
                "isError": false,
            })
        );
        // The words are escaped as JSON, quotes and line breaks alike.
        assert_eq!(
            answer(
                "listen",
                Ok("Say \"stop\".\nThen go.".to_string()),
                ListenAnswer::Json
            )["content"][0]["text"],
            r#"{"transcription":"Say \"stop\".\nThen go.","no_speech":false}"#
        );
        let failed = answer("listen", Err("No model.".to_string()), ListenAnswer::Json);
        assert_eq!(failed["isError"], true);
        assert!(failed.get("structuredContent").is_none(), "{failed}");
        // Another tool's answer has no code.
        assert!(
            answer("speak", Ok("Speaking.".to_string()), ListenAnswer::Json)
                .get("structuredContent")
                .is_none()
        );
    }

    /// A session of Claude Code's or `OpenCode`'s plugin that said no
    /// version runs one that may predate the JSON, so `listen` answers it in
    /// plain text: the words, or `(no speech detected)`, with no
    /// `structuredContent`, as before the JSON. A failure is any tool's.
    #[test]
    fn an_older_plugin_hears_plain_text() {
        for assistant in [AssistantId::ClaudeCode, AssistantId::OpenCode] {
            let form = listen_answer(Some(assistant), None);
            assert_eq!(form, ListenAnswer::PlainText, "{assistant:?}");
            assert_eq!(
                answer("listen", Ok("Fix the bug.".to_string()), form),
                json!({
                    "content": [{ "type": "text", "text": "Fix the bug." }],
                    "isError": false,
                })
            );
            assert_eq!(
                answer("listen", Ok("  ".to_string()), form),
                json!({
                    "content": [{ "type": "text", "text": "(no speech detected)" }],
                    "isError": false,
                })
            );
            assert_eq!(
                answer("listen", Err("No model.".to_string()), form),
                tool_result(Err("No model.".to_string()))
            );
        }
    }

    /// A session whose plugin said its version runs one that reads the
    /// JSON, whatever the version: plugins say it since after the JSON.
    #[test]
    fn a_plugin_that_says_its_version_hears_json() {
        for assistant in [AssistantId::ClaudeCode, AssistantId::OpenCode] {
            for version in ["0.3.0", "0.3.1", "0.4.0-beta.1"] {
                let form = listen_answer(Some(assistant), Some(version));
                assert_eq!(form, ListenAnswer::Json, "{assistant:?} {version}");
                assert_eq!(
                    answer("listen", Ok("Fix the bug.".to_string()), form),
                    json!({
                        "content": [{
                            "type": "text",
                            "text": r#"{"transcription":"Fix the bug.","no_speech":false}"#,
                        }],
                        "structuredContent": { "transcription": "Fix the bug.", "no_speech": false },
                        "isError": false,
                    })
                );
                assert_eq!(
                    answer("listen", Ok(String::new()), form)["structuredContent"],
                    json!({ "transcription": "", "no_speech": true })
                );
            }
        }
    }

    /// A client with no plugin, and the assistants whose plugins never read
    /// `listen`'s answer, get the JSON the tool's description promises,
    /// version or not.
    #[test]
    fn a_client_with_no_plugin_hears_json() {
        assert_eq!(listen_answer(None, None), ListenAnswer::Json);
        assert_eq!(listen_answer(None, Some("0.3.0")), ListenAnswer::Json);
        for assistant in [AssistantId::Codex, AssistantId::Antigravity] {
            assert_eq!(listen_answer(Some(assistant), None), ListenAnswer::Json);
        }
        assert_eq!(
            answer("listen", Ok("  ".to_string()), listen_answer(None, None)),
            json!({
                "content": [{ "type": "text", "text": r#"{"transcription":"","no_speech":true}"# }],
                "structuredContent": { "transcription": "", "no_speech": true },
                "isError": false,
            })
        );
    }
}
