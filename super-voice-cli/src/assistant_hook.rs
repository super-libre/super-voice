// SPDX-License-Identifier: GPL-3.0-only
//! `voice assistant-hook <assistant> <event>`: one of an AI assistant's
//! hooks, for an assistant whose hooks can only run a command. It reads the
//! hook's JSON on stdin, calls Super Voice's MCP server with the assistant's
//! key, and prints the hook's answer.
//!
//! Only the Antigravity CLI's hooks run it. It never stands in the
//! assistant's way: when Super Voice can't be reached it still prints an
//! answer that lets the assistant go on, and exits 0.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use super_voice_shared::daemon::assistant_mcp::{call_tool, call_tool_within};
use super_voice_shared::models::assistants::AssistantId;

/// The hook events the command answers. `stop` is for a plugin written
/// before `post-invocation` took its place.
pub(crate) const EVENTS: [&str; 5] = [
    "session-start",
    "pre-invocation",
    "pre-tool-use",
    "post-invocation",
    "stop",
];

/// How long a reply read aloud, and the user's answer to it, may take: as
/// long as the plugin's hook may run.
const HEARD_OUT: Duration = Duration::from_secs(3600);

/// The `assistant-hook` command.
pub(crate) fn command() -> clap::Command {
    use clap::{Arg, Command};
    Command::new("assistant-hook")
        .about("Run one of an AI assistant's hooks, which pass it the hook's JSON")
        .long_about(
            "Run one of an AI assistant's hooks: read the hook's JSON on stdin, tell Super \
             Voice, and print the hook's answer. The Antigravity CLI's hooks run this, once it \
             is connected on the Assistants page of the app. It always answers, and lets the \
             assistant go on when Super Voice can't be reached.",
        )
        // Only the Antigravity CLI's hooks can only run a command.
        .arg(
            Arg::new("assistant")
                .help("The assistant")
                .required(true)
                .value_parser(clap::builder::PossibleValuesParser::new([
                    AssistantId::Antigravity.as_wire_str(),
                ])),
        )
        .arg(
            Arg::new("event")
                .help("The hook's event")
                .required(true)
                .value_parser(clap::builder::PossibleValuesParser::new(EVENTS)),
        )
        .arg(
            Arg::new("plugin-version")
                .long("plugin-version")
                .value_name("VERSION")
                .help("The version of Super Voice's plugin running the hook, which Super Voice lists with its session"),
        )
}

/// Super Voice's MCP server, as the assistant's config names it.
const SERVER: &str = "super-voice";

/// Answer `event`'s hook for `assistant`, run by its plugin at
/// `plugin_version`, with what Super Voice says.
pub(crate) async fn run(
    socket_path: PathBuf,
    assistant: AssistantId,
    event: &str,
    plugin_version: Option<&str>,
) {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let hook: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let answer = match crate::assistant_access(socket_path, assistant).await {
        Some((key, address)) => antigravity(&address, &key, event, &hook, plugin_version).await,
        None => None,
    };
    println!("{}", answer.unwrap_or_else(|| going_on(event)));
}

/// The answer that lets the assistant go on as if there were no hook.
fn going_on(event: &str) -> Value {
    match event {
        "pre-tool-use" => json!({ "decision": "allow" }),
        "stop" => json!({ "decision": "stop" }),
        _ => json!({}),
    }
}

/// The conversation an Antigravity CLI hook is for, as Super Voice names a
/// session: its id, the first folder it works in, `title`, its own, and the
/// version of the plugin running the hook.
fn antigravity_session(hook: &Value, title: Option<String>, plugin_version: Option<&str>) -> Value {
    let folder = hook["workspacePaths"][0]
        .as_str()
        .or_else(|| hook["cwd"].as_str());
    let mut session = json!({ "id": hook["conversationId"], "folder": folder });
    if let Some(title) = title {
        session["name"] = title.into();
    }
    if let Some(version) = plugin_version {
        session["plugin_version"] = version.into();
    }
    session
}

/// Where the Antigravity CLI keeps a summary of each conversation, its title
/// among them.
fn antigravity_summaries() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".gemini/antigravity-cli/conversation_summaries.db"))
}

/// The title of conversation `id`, from agy's summaries in `db`: the one agy
/// makes after its first answer, or the one `/rename` gives. agy's hooks
/// don't pass it. `None` until it has one, or when there is nothing to read.
fn antigravity_title(db: &Path, id: &str) -> Option<String> {
    use rusqlite::{Connection, OpenFlags, OptionalExtension};
    let db = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    // agy may be writing it: wait a moment, never long, as a hook must answer.
    db.busy_timeout(std::time::Duration::from_millis(250))
        .ok()?;
    let title: String = db
        .query_row(
            "SELECT title FROM conversation_summaries WHERE conversation_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .ok()??;
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_string())
}

async fn antigravity(
    address: &str,
    key: &str,
    event: &str,
    hook: &Value,
    plugin_version: Option<&str>,
) -> Option<Value> {
    // Read again with each hook, so a `/rename` shows by the next.
    let title = hook["conversationId"]
        .as_str()
        .zip(antigravity_summaries())
        .and_then(|(id, db)| antigravity_title(&db, id));
    let session = antigravity_session(hook, title, plugin_version);
    let call = |tool: &str, mut arguments: Value| {
        arguments["session"] = session.clone();
        let tool = tool.to_string();
        // A refused call is answered as if Super Voice could not be reached.
        async move {
            call_tool(address, key, &tool, arguments)
                .await
                .ok()
                .filter(|answer| !answer.is_error)
        }
    };
    // A reply read aloud, and with `listen_after` the user's answer, takes
    // as long as they do.
    let read_reply = |reply: String, listen_after: bool| {
        let arguments = json!({
            "event": "reply",
            "text": reply,
            "listen_after": listen_after,
            "session": session.clone(),
        });
        async move {
            call_tool_within(address, key, "turn", arguments, HEARD_OUT)
                .await
                .ok()
                .filter(|answer| !answer.is_error)
        }
    };
    match event {
        "session-start" => {
            call("session", json!({ "event": "seen" })).await;
            Some(json!({}))
        }
        "pre-invocation" => {
            let prompt = hook["lastUserInput"].as_str().unwrap_or_default();
            if prompt.trim().is_empty() {
                return Some(json!({}));
            }
            // The hook runs before each model call of a turn, numbered from
            // 0: past the first, it is the turn's prompt again.
            let again = hook["invocationNum"].as_u64().is_some_and(|n| n > 0);
            let answer = call(
                "turn",
                json!({ "event": "prompt", "text": prompt, "again": again }),
            )
            .await?;
            let turn: Value = serde_json::from_str(&answer.text).ok()?;
            Some(invocation(&turn))
        }
        "pre-tool-use" => Some(named_call(&hook["toolCall"], &session)),
        "post-invocation" => {
            let transcript = hook["transcriptPath"].as_str().and_then(transcript)?;
            // Only the model call that ends the turn has its reply: one that
            // called a tool goes on.
            if !turn_ended(&transcript) {
                return Some(json!({}));
            }
            let Some(reply) = reply_in(&transcript) else {
                return Some(json!({}));
            };
            let answer = read_reply(reply, true).await?;
            Some(answered(&serde_json::from_str(&answer.text).ok()?))
        }
        "stop" => {
            if hook["fullyIdle"] != false
                && let Some(reply) = hook["transcriptPath"].as_str().and_then(last_reply)
            {
                call("turn", json!({ "event": "reply", "text": reply })).await;
            }
            Some(going_on(event))
        }
        _ => None,
    }
}

/// The answer before a model call, from Super Voice's answer to its prompt:
/// a spoken prompt's note for the model; or, for a prompt Super Voice
/// answered itself, like `/read`, the turn ended before the model runs.
///
/// agy 1.5 shows the user a hook's text that the model never reads only as
/// an error, with a warning sign: a system message's `metadata` would, but
/// any `metadata` panics in its hook runner. So Super Voice's answer shows
/// only when it failed; when it worked, the user hears it.
fn invocation(turn: &Value) -> Value {
    if let Some(answered) = turn["answered"].as_str() {
        if turn["failed"] == false {
            return json!({
                // An empty, hidden step: agy's screen takes a turn that ends
                // with no new step for one that ended before it was sent, and
                // waits on it.
                "injectSteps": [{
                    "systemMessage": { "systemMessage": "", "renderInfo": { "hidden": true } },
                }],
                "terminationBehavior": "terminate",
            });
        }
        return json!({
            "injectSteps": [{ "errorMessage": { "userMessage": answered } }],
            "terminationBehavior": "terminate",
        });
    }
    match turn["note"].as_str() {
        Some(note) if turn["spoken"] == true => json!({
            "injectSteps": [{ "systemMessage": { "systemMessage": note } }],
        }),
        _ => json!({}),
    }
}

/// The answer after the model call that ended the turn, from Super Voice's
/// answer to its reply: what the user answered aloud, once the reply was
/// read, sent to agy as their next prompt, with the note for the model a
/// spoken prompt gets, which goes on with the turn; why nothing was heard,
/// for the user alone; or nothing, and the turn ends.
fn answered(reply: &Value) -> Value {
    if let Some(words) = reply["answer"].as_str() {
        let mut steps = vec![json!({ "userMessage": words })];
        if let Some(note) = reply["note"].as_str() {
            steps.push(json!({ "systemMessage": { "systemMessage": note } }));
        }
        return json!({
            "injectSteps": steps,
            "terminationBehavior": "force_continue",
        });
    }
    match reply["unheard"].as_str() {
        Some(why) => json!({ "injectSteps": [{ "errorMessage": { "userMessage": why } }] }),
        None => json!({}),
    }
}

/// The answer to a tool call: `speak`, `listen` and `context` named as this
/// conversation's, so Super Voice holds them to its turn. agy calls an MCP
/// tool as `call_mcp_tool`, with each argument JSON in a string, or as
/// `mcp_<server>_<tool>`. What a hook overwrites is given as values, not as
/// JSON in strings: agy passes a string on as it is.
fn named_call(tool_call: &Value, session: &Value) -> Value {
    let args = &tool_call["args"];
    let decoded = |value: &Value| -> Value {
        value
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_else(|| value.clone())
    };
    let voice_tool = |tool: &str| matches!(tool, "speak" | "listen" | "context");
    // `context` runs with no permission prompt, at the end of each spoken
    // turn: it only keeps the conversation's names for the user's answer.
    // `allow` would still ask.
    let decision = |tool: &str| {
        if tool == "context" {
            "auto_approve"
        } else {
            "allow"
        }
    };
    match tool_call["name"].as_str() {
        Some("call_mcp_tool")
            if decoded(&args["ServerName"]) == SERVER
                && decoded(&args["ToolName"]).as_str().is_some_and(voice_tool) =>
        {
            let tool = decoded(&args["ToolName"]);
            let mut arguments = decoded(&args["Arguments"]);
            if !arguments.is_object() {
                arguments = json!({});
            }
            arguments["session"] = session.clone();
            json!({
                "decision": decision(tool.as_str().unwrap_or_default()),
                "overwrite": { "Arguments": arguments },
            })
        }
        Some(name)
            if let Some(tool) = name
                .strip_prefix(&format!("mcp_{SERVER}_"))
                .filter(|tool| voice_tool(tool)) =>
        {
            json!({ "decision": decision(tool), "overwrite": { "session": session } })
        }
        _ => json!({ "decision": "allow" }),
    }
}

/// The assistant's last reply in an Antigravity CLI transcript at `path`:
/// the last model response with text.
fn last_reply(path: &str) -> Option<String> {
    reply_in(&transcript(path)?)
}

/// The Antigravity CLI transcript at `path`, one step a line.
fn transcript(path: &str) -> Option<String> {
    let path = match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
        None => PathBuf::from(path),
    };
    std::fs::read_to_string(Path::new(&path)).ok()
}

/// Whether the model call just made ended the turn: the transcript's last
/// step is the model's response, and it calls no tool.
fn turn_ended(transcript: &str) -> bool {
    let last = transcript
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok());
    last.is_some_and(|step| {
        step["type"] == "PLANNER_RESPONSE"
            && step["tool_calls"].as_array().is_none_or(Vec::is_empty)
    })
}

fn reply_in(transcript: &str) -> Option<String> {
    let steps = transcript
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    for step in steps {
        // The turn's own prompt: a turn that ended with no text has no
        // reply, and the one before it is the last turn's.
        if step["type"] == "USER_INPUT" {
            return None;
        }
        if step["type"] == "PLANNER_RESPONSE"
            && let Some(text) = step["content"].as_str()
            && !text.trim().is_empty()
        {
            return Some(text.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `speak`, `listen` and `context` are named as the conversation's, either
    /// way agy calls them; any other call goes on as it was.
    #[test]
    fn voice_calls_are_named_as_the_conversation() {
        let session = json!({ "id": "c1", "folder": "/work" });
        let lazy = json!({
            "name": "call_mcp_tool",
            "args": {
                "Arguments": "{\"text\":\"four\"}",
                "ServerName": "\"super-voice\"",
                "ToolName": "\"speak\"",
            },
        });
        let answer = named_call(&lazy, &session);
        assert_eq!(answer["decision"], "allow");
        assert_eq!(
            answer["overwrite"]["Arguments"],
            json!({ "text": "four", "session": session })
        );

        let eager = json!({ "name": "mcp_super-voice_listen", "args": {} });
        assert_eq!(
            named_call(&eager, &session)["overwrite"]["session"],
            session
        );
        // `context` runs with no permission prompt, either way it is called.
        let context = json!({ "name": "mcp_super-voice_context", "args": {} });
        let answer = named_call(&context, &session);
        assert_eq!(answer["overwrite"]["session"], session);
        assert_eq!(answer["decision"], "auto_approve");
        let lazy_context = json!({
            "name": "call_mcp_tool",
            "args": {
                "Arguments": { "prompt": "The release." },
                "ServerName": "super-voice",
                "ToolName": "context",
            },
        });
        let answer = named_call(&lazy_context, &session);
        assert_eq!(answer["decision"], "auto_approve");
        assert_eq!(
            answer["overwrite"]["Arguments"],
            json!({ "prompt": "The release.", "session": session })
        );

        for other in [
            json!({ "name": "run_command", "args": { "CommandLine": "ls" } }),
            json!({ "name": "call_mcp_tool", "args": { "ServerName": "\"docs\"", "ToolName": "\"speak\"" } }),
            json!({ "name": "mcp_super-voice_status", "args": {} }),
        ] {
            assert_eq!(
                named_call(&other, &session),
                json!({ "decision": "allow" }),
                "{other}"
            );
        }
    }

    /// The reply is the last model response with text.
    /// A spoken prompt's note goes to the model; a prompt Super Voice
    /// answered ends the turn, with its answer for the user alone.
    #[test]
    fn a_prompt_super_voice_answered_never_reaches_the_model() {
        let spoken = json!({ "spoken": true, "note": "Keep it short." });
        assert_eq!(
            invocation(&spoken),
            json!({ "injectSteps": [{ "systemMessage": { "systemMessage": "Keep it short." } }] })
        );
        assert_eq!(
            invocation(&json!({ "spoken": false, "note": null })),
            json!({})
        );
        // Heard, so nothing is shown.
        let read =
            json!({ "spoken": false, "answered": "Reading reply 1 aloud.", "failed": false });
        assert_eq!(
            invocation(&read),
            json!({
                "injectSteps": [{
                    "systemMessage": { "systemMessage": "", "renderInfo": { "hidden": true } },
                }],
                "terminationBehavior": "terminate",
            })
        );
        let unread = json!({ "spoken": false, "answered": "There is no reply to read yet.", "failed": true });
        assert_eq!(
            invocation(&unread),
            json!({
                "injectSteps": [{ "errorMessage": { "userMessage": "There is no reply to read yet." } }],
                "terminationBehavior": "terminate",
            })
        );
    }

    #[test]
    fn the_reply_is_the_last_model_text() {
        let transcript = [
            r#"{"type":"USER_INPUT","content":"<USER_REQUEST>hi</USER_REQUEST>"}"#,
            r#"{"type":"PLANNER_RESPONSE","content":"Looking."}"#,
            r#"{"type":"PLANNER_RESPONSE","tool_calls":[]}"#,
            r#"{"type":"GENERIC","content":"Speaking."}"#,
            r#"{"type":"PLANNER_RESPONSE","content":"done"}"#,
            "not json",
        ]
        .join("\n");
        assert_eq!(reply_in(&transcript).as_deref(), Some("done"));
        assert_eq!(reply_in(""), None);

        // A turn that ended with no text, interrupted or on a tool call, has
        // no reply: the last turn's is not this one's.
        let unanswered = [
            r#"{"type":"USER_INPUT","content":"<USER_REQUEST>hi</USER_REQUEST>"}"#,
            r#"{"type":"PLANNER_RESPONSE","content":"Hello."}"#,
            r#"{"type":"USER_INPUT","content":"<USER_REQUEST>go</USER_REQUEST>"}"#,
            r#"{"type":"PLANNER_RESPONSE","tool_calls":[]}"#,
        ]
        .join("\n");
        assert_eq!(reply_in(&unanswered), None);
    }

    /// Only a model call that called no tool ended the turn: its reply is
    /// read, and the user's answer heard.
    #[test]
    fn the_turn_ends_on_a_response_with_no_tool_call() {
        let step = |line: &str| {
            [
                r#"{"type":"USER_INPUT","content":"<USER_REQUEST>hi</USER_REQUEST>"}"#,
                line,
                "",
            ]
            .join("\n")
        };
        assert!(turn_ended(&step(
            r#"{"type":"PLANNER_RESPONSE","content":"Done."}"#
        )));
        assert!(turn_ended(&step(
            r#"{"type":"PLANNER_RESPONSE","content":"Done.","tool_calls":[]}"#
        )));
        // After a call of `context`, the response that ends the turn may
        // have no text: the reply is the one before it.
        assert!(turn_ended(&step(r#"{"type":"PLANNER_RESPONSE"}"#)));
        assert!(!turn_ended(&step(
            r#"{"type":"PLANNER_RESPONSE","tool_calls":[{"name":"read_file","args":{}}]}"#
        )));
        assert!(!turn_ended(&step(
            r#"{"type":"GENERIC","content":"Created At: now"}"#
        )));
        assert!(!turn_ended(""));
    }

    /// What the user answered aloud is their next prompt, and the turn goes
    /// on; why nothing was heard is for the user alone; otherwise the turn
    /// ends.
    #[test]
    fn an_answer_aloud_is_the_next_prompt() {
        assert_eq!(
            answered(&json!({ "read": true, "answer": "Yes, ship it." })),
            json!({
                "injectSteps": [{ "userMessage": "Yes, ship it." }],
                "terminationBehavior": "force_continue",
            })
        );
        assert_eq!(
            answered(&json!({ "read": true, "answer": "Yes.", "note": "Keep it short." })),
            json!({
                "injectSteps": [
                    { "userMessage": "Yes." },
                    { "systemMessage": { "systemMessage": "Keep it short." } },
                ],
                "terminationBehavior": "force_continue",
            })
        );
        assert_eq!(
            answered(&json!({ "read": true, "unheard": "No speech heard." })),
            json!({ "injectSteps": [{ "errorMessage": { "userMessage": "No speech heard." } }] })
        );
        for quiet in [
            json!({ "read": true }),
            json!({ "read": true, "no_answer_needed": true }),
            json!({ "read": false }),
        ] {
            assert_eq!(answered(&quiet), json!({}), "{quiet}");
        }
    }

    #[test]
    fn a_hook_that_cannot_ask_lets_the_assistant_go_on() {
        assert_eq!(going_on("pre-tool-use"), json!({ "decision": "allow" }));
        assert_eq!(going_on("stop"), json!({ "decision": "stop" }));
        assert_eq!(going_on("session-start"), json!({}));
        assert_eq!(going_on("post-invocation"), json!({}));
        assert_eq!(
            antigravity_session(
                &json!({ "conversationId": "c1", "workspacePaths": ["/w"] }),
                None,
                None
            ),
            json!({ "id": "c1", "folder": "/w" })
        );
    }

    /// The plugin running the hook says its version, which Super Voice lists
    /// with the session.
    #[test]
    fn a_conversation_says_its_plugin_s_version() {
        let hook = json!({ "conversationId": "c1", "workspacePaths": ["/w"] });
        assert_eq!(
            antigravity_session(&hook, None, Some("0.3.1")),
            json!({ "id": "c1", "folder": "/w", "plugin_version": "0.3.1" })
        );
    }

    #[test]
    fn a_conversation_is_named_by_its_title_once_it_has_one() {
        let hook = json!({ "conversationId": "c1", "workspacePaths": ["/w"] });
        assert_eq!(
            antigravity_session(&hook, Some("Kilima agy test".to_string()), None),
            json!({ "id": "c1", "folder": "/w", "name": "Kilima agy test" })
        );
    }

    #[test]
    fn a_title_is_read_from_agys_summaries() {
        let folder = tempfile::tempdir().expect("a folder");
        let db = folder.path().join("conversation_summaries.db");
        let summaries = rusqlite::Connection::open(&db).expect("a database");
        summaries
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '', PRIMARY KEY (conversation_id));
                 INSERT INTO conversation_summaries VALUES ('named', ' Kilima agy test '), ('new', '');",
            )
            .expect("summaries");
        assert_eq!(
            antigravity_title(&db, "named").as_deref(),
            Some("Kilima agy test")
        );
        assert_eq!(antigravity_title(&db, "new"), None, "not titled yet");
        assert_eq!(antigravity_title(&db, "other"), None, "not summarized yet");
        assert_eq!(
            antigravity_title(&folder.path().join("none.db"), "named"),
            None
        );
    }
}
