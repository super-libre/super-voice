// SPDX-License-Identifier: GPL-3.0-only
//! The tools: `speak`, `listen` and `context`, and the plugin's `stop`,
//! `status`, `announce`, `session` and `turn`, run on the daemon itself.
//!
//! What a session speaks and records is its own
//! ([`crate::assistants::sessions::Sessions`]): `stop` and `status` see only
//! the caller's.
//!
//! A tool runs on a task of its own, so it ends as the daemon's work does,
//! never midway because its client went away. It is cancelled through its
//! [`CancellationToken`], by `notifications/cancelled`, by its connection
//! closing, or by its key being revoked, and then answers nothing:
//!
//! 1. `speak` goes on speaking, as `POST /v1/tts/speak` does when its client
//!    hangs up. Only the wait for it ends.
//! 2. `listen` asking its question stops the question, if it is still the one
//!    speaking.
//! 3. `listen` recording stops the recording, and the take is finished all
//!    the same, so the microphone is freed as at any other stop.

use super::protocol::{Hook, SessionEvent, Tool, TurnEvent};
use super::timing::{self, CaptureWatch, SpeechTimes, model_state_now};
use crate::assistants::calls::Caller;
use crate::assistants::context::{joined, keeps_context, session_context};
use crate::assistants::dictation::holds_what_was_said;
use crate::assistants::focus::Claim;
use crate::assistants::sessions::{Sessions, Who};
use crate::daemon::device_management::PipelineStage;
use crate::daemon::events::Topic;
use crate::daemon::recording::{FindFocus, Stopped, TakeFocus, TakeSettings};
use crate::daemon::take_context::{How, TakeFor, session_name};
use crate::daemon::types::SuperSTTDaemon;
use crate::output::typer::Typer;
use crate::tts::daemon::held::{HeldFor, Speaker};
use std::sync::Arc;
use std::time::Duration;
use super_voice_shared::models::assistant_timings::{Exchange, ModelState};
use super_voice_shared::models::assistants::AssistantId;
use super_voice_shared::models::contexts::ExtraContext;
use super_voice_shared::models::protocol::{DaemonResponse, ErrorCode};
use super_voice_shared::models::recording_stop_mode::RecordingStopMode;
use super_voice_shared::models::voice_commands::{self, VoiceCommand};
use super_voice_shared::tts::models::protocol::{
    DaemonResponse as SpeechResponse, ErrorCode as SpeechErrorCode,
};
use tokio::sync::oneshot;
use tokio::task::{JoinError, JoinHandle};
use tokio_util::sync::CancellationToken;

/// How often `listen` looks again whether its question is still playing,
/// besides when speech starts or stops.
const TICK: Duration = Duration::from_millis(100);

/// Who a call is for: its session, its assistant, whether the user lets its
/// assistant announce, whether its `listen` calls are heard with the context
/// they bring, whether its plugin shows Talk, whether it sends a prompt
/// dictated into it by itself, and the hook that made the call, if one did.
#[allow(
    clippy::struct_excessive_bools,
    reason = "each flag is one of the assistant's switches, as the call found them"
)]
pub(crate) struct CallContext {
    pub(crate) who: Who,
    /// The assistant whose key made the call, whose exchanges are timed.
    /// `None` for a key made by hand, or the user's own client.
    pub(crate) assistant: Option<AssistantId>,
    pub(crate) announces: bool,
    pub(crate) uses_context: bool,
    pub(crate) shows_talk: bool,
    pub(crate) autosends: bool,
    pub(crate) hook: Option<Hook>,
    /// Whether the caller drops a prompt the daemon answered itself, like
    /// `/read`, rather than send it to the assistant. A spoken prompt that is
    /// only a repeat phrase is answered so only for one that does.
    pub(crate) drops_answered: bool,
    /// Whether the user muted the session's speech, or its assistant's:
    /// only what the user asks to hear plays.
    pub(crate) muted: bool,
    /// Whether the caller may listen: its key or token holds `transcribe`.
    pub(crate) listens: bool,
}

/// Why `speak` and `listen` are refused in a turn the user typed.
const NOT_SPOKEN_TO: &str = "The user typed this prompt, so answer in writing. Super Voice \
    speaks and listens only while the user is talking to you by voice.";

/// What a muted session's `speak` answers: not an error, so the model
/// carries on in writing.
const NOT_SAID_MUTED: &str = "Not said: the user muted speech for this session. Answer in writing.";

/// Why a muted session's `listen` with a question is refused.
const NOT_ASKED_MUTED: &str = "Not asked: the user muted speech for this session. Ask your \
    question in writing instead.";

/// Why a `speak` waiting for the session's speech to end was not said.
const NOT_SAID_STOPPED: &str = "Not said: the user stopped your speech while this waited its turn.";

/// What `speak` answers when the speech is held for a recording.
const SAID_ONCE_THE_USER_STOPS: &str =
    "The user is talking to Super Voice, so this will be said once they stop.";

/// What `speak` answers when the speech waits for other speech to play.
const SAID_AFTER_WHAT_PLAYS: &str = "Other speech is playing, so this will be said after it.";

/// What `speak` answers when the speech waits for the user's answer to a
/// question.
const SAID_AFTER_THE_ANSWER: &str =
    "Super Voice is waiting for the user to answer a question, so this will be said after.";

/// What the assistant is told beside a prompt the user said aloud, so it
/// answers for listening and works as it always does.
const SPOKEN_NOTE: &str = "The user said this aloud, through Super Voice. Do the work as you \
    normally would. Only your final reply is read aloud to them: keep that reply short and \
    plain to listen to, and end it with any question you have.";

/// What agy's model is told beside a spoken prompt, when agy may listen:
/// the note, and that the microphone opens after its reply is read
/// ([`hear_answer`]), unless it says the reply needs no answer. Told here,
/// as agy's model is told of `context` nowhere else.
const AGY_SPOKEN_NOTE: &str = "The user said this aloud, through Super Voice. Do the work as you \
    normally would. Only your final reply is read aloud to them: keep that reply short and plain \
    to listen to, and end it with any question you have. Once it is read, the microphone opens \
    for their answer, which comes back to you as their next prompt. Before you write that reply, \
    call Super Voice's `context` tool with the names and terms they may say in their answer, and set \
    `no_answer_needed` when your reply needs no answer, as when it only reports work you \
    finished. Then the microphone does not open.";

/// What Codex's model is told beside a spoken prompt, when Codex may
/// listen: agy's note, with where `context` is. Codex shows its model only
/// the start of the server's instructions, and defers the server's tools
/// behind a search, so this is where it learns of `context`.
const CODEX_SPOKEN_NOTE: &str = "The user said this aloud, through Super Voice. Do the work as \
    you normally would. Only your final reply is read aloud to them: keep that reply short and \
    plain to listen to, and end it with any question you have. Once it is read, the microphone \
    opens for their answer, which comes back to you. Before you write that reply, call Super \
    Voice's `context` tool (`mcp__super_voice`) with the names and terms they may say in their answer, \
    and set `no_answer_needed` when your reply needs no answer, as when it only reports work you \
    finished. Then the microphone does not open.";

/// What `call`'s assistant is told beside a prompt the user said aloud.
fn spoken_note(call: &CallContext) -> &'static str {
    if !(call.listens && call.shows_talk) {
        return SPOKEN_NOTE;
    }
    match call.assistant {
        Some(AssistantId::Antigravity) => AGY_SPOKEN_NOTE,
        Some(AssistantId::Codex) => CODEX_SPOKEN_NOTE,
        _ => SPOKEN_NOTE,
    }
}

/// Whether `who`'s plugin said the turn under way was typed.
fn is_typed_turn(daemon: &SuperSTTDaemon, who: &Who) -> bool {
    daemon.assistants.sessions.spoken(who) == Some(false)
}

/// `answer`, or for a hook, which reads the text as its own output,
/// nothing.
fn for_caller(call: &CallContext, answer: String) -> String {
    if call.hook.is_some() {
        String::new()
    } else {
        answer
    }
}

/// What `tool` comes to: its text, or the error the model sees. `None` when
/// it was cancelled, which is answered with nothing.
#[allow(clippy::too_many_lines)]
pub(crate) async fn run(
    daemon: &Arc<SuperSTTDaemon>,
    tool: Tool,
    call: &CallContext,
    cancel: &CancellationToken,
) -> Option<Result<String, String>> {
    let who = &call.who;
    let sessions = &daemon.assistants.sessions;
    match tool {
        Tool::Speak { asked: false, .. } | Tool::Listen { asked: false, .. }
            if is_typed_turn(daemon, who) =>
        {
            Some(Err(NOT_SPOKEN_TO.to_string()))
        }
        // Muted, the model's own speech says nothing, and it asks in
        // writing. A `listen` with no question only records, which the user
        // asked for by talking.
        Tool::Speak { asked: false, .. } if call.muted => Some(Ok(NOT_SAID_MUTED.to_string())),
        Tool::Listen {
            question: Some(_),
            asked: false,
            ..
        } if call.muted => Some(Err(NOT_ASKED_MUTED.to_string())),
        // What the user asked to hear, like a reply read again, speaks at once.
        Tool::Speak { text, asked: true } => {
            let timed = time_speak(daemon, call).await;
            speak(daemon, who, Speaker::User, text, cancel, timed).await
        }
        Tool::Speak { text, asked: false } => {
            let timed = time_speak(daemon, call).await;
            speak_in_turn(daemon, who, text, cancel, timed).await
        }
        Tool::Listen {
            question,
            context,
            asked,
        } => {
            // The model's own speech plays to its end first: `speak` answers
            // as soon as the speech starts, and a question or a recording
            // would cut it off. What the user asked for, like Talk, does not
            // wait: they mean to talk over it.
            //
            // Held until its turn, that speech is followed by this
            // take before anything held after it.
            if !asked && let Some(utterance) = sessions.utterance(who) {
                daemon.tts.held.expect_answer(&utterance);
            }
            if !asked && !own_speech_ended(daemon, who, cancel).await {
                return None;
            }
            let context = heard_with(daemon, call, context, asked);
            let extra = take_context(question.as_deref(), context, call.uses_context);
            let heard_for = TakeFor::Session {
                how: if asked { How::Talk } else { How::Listen },
                session: session_name(sessions, who, call.assistant),
                uses_context: call.uses_context,
            };
            // The model's question waits its turn; one the user asked for is
            // asked at once.
            let speaker = if asked {
                Speaker::User
            } else {
                session_speaker(who)
            };
            listen(daemon, call, question, speaker, extra, heard_for, cancel).await
        }
        Tool::Context {
            context,
            no_answer_needed,
        } => Some(Ok(keep_context(daemon, call, context, no_answer_needed))),
        Tool::Stop => Some(Ok(stop(daemon, who).await)),
        Tool::Status => Some(Ok(status(daemon, who, call))),
        Tool::Announce { .. } if call.muted => {
            Some(Ok(for_caller(call, NOT_SAID_MUTED.to_string())))
        }
        Tool::Announce { text } if call.announces => {
            speak(daemon, who, session_speaker(who), text, cancel, None)
                .await
                .map(|said| said.map(|answer| for_caller(call, answer)))
        }
        Tool::Announce { .. } => Some(Ok(for_caller(
            call,
            "Not said: the user turned announcing off for this assistant.".to_string(),
        ))),
        // A plugin that waits for its messages is answered as soon as one
        // comes. Cancelled, it takes none.
        Tool::Session(SessionEvent::Inbox {
            all_in_folder,
            wait: true,
            dictations,
        }) => {
            use crate::assistants::outbox::INBOX_WAITS;
            let asking = asking_of(who, all_in_folder);
            let outbox = &daemon.assistants.outbox;
            tokio::select! {
                biased;
                () = cancel.cancelled() => None,
                taken = outbox.take_waiting(&asking, dictations, INBOX_WAITS) => {
                    Some(Ok(for_caller(call, inbox_answer(taken, call, true))))
                }
            }
        }
        Tool::Session(event) => Some(Ok(for_caller(call, session_event(daemon, call, event)))),
        Tool::Turn(TurnEvent::Prompt {
            text,
            spoken,
            heard,
            again,
        }) => Some(Ok(if let Some(request) = read_request(&text) {
            // A turn of its own, typed, that ends before the assistant runs.
            sessions.set_spoken(who, false);
            let outcome = read_again(daemon, who, request).await;
            read_answer(call.hook, outcome)
        } else {
            // The same prompt said again keeps its turn: its dictation is
            // used up by now.
            let again = sessions.prompted(who, &text, again);
            let spoken = spoken.or(again).unwrap_or_else(|| {
                // Whichever session the dictation was meant for: it is the
                // one's that sends it.
                heard.is_some_and(|heard| holds_what_was_said(&text, &heard))
                    || daemon
                        .assistants
                        .dictation
                        .sent_in(&text, std::time::Instant::now())
            });
            if spoken && again.is_none() && call.drops_answered && is_repeat(daemon, &text).await {
                // Said aloud, it asks for the last reply again, as `/read`
                // does, and the turn ends before the assistant runs.
                sessions.set_spoken(who, false);
                let outcome = read_again(daemon, who, ReadRequest::Back(0)).await;
                read_answer(call.hook, outcome)
            } else {
                sessions.set_spoken(who, spoken);
                prompt_answer(call, spoken, again.is_none())
            }
        })),
        Tool::Turn(TurnEvent::Reply { text, listen_after }) => {
            read_reply(daemon, call, text, listen_after, cancel).await
        }
        Tool::Turn(TurnEvent::Draft { text }) => {
            // Only the session the dictation was meant for sends it by
            // itself.
            let dictated =
                daemon
                    .assistants
                    .dictation
                    .drafted_in(&text, who, std::time::Instant::now());
            Some(Ok(if dictated && is_repeat(daemon, &text).await {
                // Dictated into the box, it asks for the last reply again:
                // the plugin clears the box rather than send it.
                let outcome = read_again(daemon, who, ReadRequest::Back(0)).await;
                let failed = outcome.is_err();
                serde_json::json!({
                    "dictated": true,
                    "answered": outcome.unwrap_or_else(|error| error),
                    "failed": failed,
                })
            } else {
                serde_json::json!({ "dictated": dictated })
            }
            .to_string()))
        }
    }
}

/// What a plugin says of `call`'s session, done: what to answer.
fn session_event(daemon: &SuperSTTDaemon, call: &CallContext, event: SessionEvent) -> String {
    let who = &call.who;
    let assistants = &daemon.assistants;
    match event {
        SessionEvent::Start => {
            assistants.sessions.open(who);
            "Started.".to_string()
        }
        SessionEvent::End => {
            assistants.sessions.close(who);
            assistants.focus.forget(who);
            "Ended.".to_string()
        }
        SessionEvent::Seen => {
            assistants.sessions.touch(who);
            "Seen.".to_string()
        }
        SessionEvent::Inbox {
            all_in_folder,
            dictations,
            ..
        } => {
            let taken = assistants
                .outbox
                .take(&asking_of(who, all_in_folder), dictations);
            inbox_answer(taken, call, false)
        }
        SessionEvent::Delivered { message, sent } => delivered(daemon, call, &message, sent),
        SessionEvent::Focus { terms } => {
            let claimed = assistants.focus.claim(Claim {
                who: who.clone(),
                assistant: call.assistant,
                terms,
            });
            // The `assistants` topic says when the focus moves.
            assistants.sessions.changed.notify_one();
            // Each claim, at most once a second while the user types and on
            // each space, so the log shows when one came, and how long after
            // the space a dictation typed to find the session.
            let session = session_name(&assistants.sessions, who, call.assistant);
            let moved = if claimed.moved {
                ", which moved it there"
            } else {
                ""
            };
            match claimed.after_space {
                Some(after) => log::info!(
                    "Focus claimed by {session} {} ms after the space{moved}",
                    after.as_millis()
                ),
                None => log::info!("Focus claimed by {session}{moved}"),
            }
            "Focused.".to_string()
        }
    }
}

/// Which messages a plugin that calls for `who`'s session asks for: its
/// session's, or with `all_in_folder`, every session of its key in its
/// folder.
fn asking_of(who: &Who, all_in_folder: bool) -> crate::assistants::outbox::Asking {
    use crate::assistants::outbox::Asking;
    match (&who.named.folder, all_in_folder) {
        (Some(folder), true) => Asking::Folder {
            caller: who.caller.clone(),
            folder: folder.clone(),
        },
        _ => Asking::Session(who.clone()),
    }
}

/// The answer to `inbox`: the messages `taken`, now handed out, as JSON,
/// each with the session it is for. A dictation for the prompt box says so,
/// and whether the user lets `call`'s assistant send it by itself. `waited`
/// when the plugin asked to wait for messages, so it asks again at once.
fn inbox_answer(
    taken: Vec<crate::assistants::outbox::Message>,
    call: &CallContext,
    waited: bool,
) -> String {
    use crate::assistants::outbox::Kind;
    let messages: Vec<serde_json::Value> = taken
        .into_iter()
        .map(|message| {
            log::info!("Message {} handed to its plugin", message.id);
            let mut said = serde_json::json!({
                "id": message.id,
                "session": message.who.named.id,
                "text": message.text,
                "spoken": message.spoken,
            });
            if message.kind == Kind::Dictation {
                said["dictation"] = true.into();
                said["autosend"] = call.autosends.into();
            }
            said
        })
        .collect();
    let mut answer = serde_json::json!({ "messages": messages });
    if waited {
        answer["waited"] = true.into();
    }
    answer.to_string()
}

/// `call`'s plugin says how sending message `id` went: `sent` when the
/// assistant took it as a prompt.
fn delivered(daemon: &SuperSTTDaemon, call: &CallContext, id: &str, sent: bool) -> String {
    use crate::assistants::outbox::Outcome;
    use crate::daemon::assistant_handlers::Owner;
    use crate::daemon::events::AssistantsEvent;
    let outcome = if sent {
        Outcome::Sent
    } else {
        Outcome::Refused
    };
    let Some((message, state)) = daemon
        .assistants
        .outbox
        .settle(&call.who.caller, id, outcome)
    else {
        return "No such message: it expired, or was settled already.".to_string();
    };
    log::info!("Message {} {state}", message.id);
    // A dictation is no client's message: its delivery is told to whoever
    // queued it, and no `message_state` goes out.
    if message.kind == crate::assistants::outbox::Kind::Dictation {
        return "Noted.".to_string();
    }
    daemon
        .events
        .publish_assistants(AssistantsEvent::MessageState {
            id: message.id,
            session: Owner::Assistant(message.assistant).name(message.who.named.id),
            state,
        });
    "Noted.".to_string()
}

/// What `context` adds to its answer, but in a spoken turn: a model that
/// wrote its reply before the call would write it again after it. Left out of
/// a spoken turn, as only what the model writes after its last tool call is
/// read aloud, so a reply it wrote before has to be written again.
const WRITE_ONCE: &str = " If your reply this turn is already written, end the turn without \
    repeating it. Otherwise write it now.";

/// Keep `context` as the conversation's, for `call`'s session's next take:
/// what to answer. Not kept when the user turned the conversation's context
/// off for the assistant, and the one kept before is let go. Whether the
/// turn's reply needs no answer is kept either way: it is about the
/// microphone, not the context. A key made by hand has no session: its
/// context is the key's, for its `listen` takes and a dictation no session
/// claims.
fn keep_context(
    daemon: &SuperSTTDaemon,
    call: &CallContext,
    context: Option<ExtraContext>,
    no_answer_needed: bool,
) -> String {
    if let Some(key) = hand_made_key(call) {
        daemon.assistants.key_contexts.keep(key, context);
        return format!("Kept.{WRITE_ONCE}");
    }
    let sessions = &daemon.assistants.sessions;
    sessions.set_no_answer_needed(&call.who, no_answer_needed);
    let kept = if call.uses_context {
        sessions.keep_context(&call.who, context);
        "Kept."
    } else {
        sessions.keep_context(&call.who, None);
        "Not kept: the user turned the conversation's context off for this assistant."
    };
    if sessions.spoken(&call.who) == Some(true) {
        kept.to_string()
    } else {
        format!("{kept}{WRITE_ONCE}")
    }
}

/// The answer to a prompt's turn: for a Codex hook, the context that goes
/// beside a spoken prompt, or nothing; for a plugin, whether it was spoken
/// and, when the turn is `new`, that context. A plugin whose hook runs before
/// each model call adds it to the turn once. A muted session's reply is not
/// read aloud, so it gets no note, and its plugin is told so.
fn prompt_answer(call: &CallContext, spoken: bool, new: bool) -> String {
    match call.hook {
        Some(Hook::Codex) if spoken && !call.muted => serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": spoken_note(call),
            },
        })
        .to_string(),
        Some(Hook::Codex) => String::new(),
        None if call.muted => serde_json::json!({ "spoken": spoken, "muted": true }).to_string(),
        None => serde_json::json!({
            "spoken": spoken,
            "note": (spoken && new).then(|| spoken_note(call)),
        })
        .to_string(),
    }
}

/// Whether `text` is nothing but one of the repeat command's phrases, which
/// ask for the last reply again.
async fn is_repeat(daemon: &SuperSTTDaemon, text: &str) -> bool {
    let phrases = daemon.voice_command_phrases(VoiceCommand::Repeat).await;
    voice_commands::is_only(text, &phrases)
}

/// What a `/read` prompt asks for.
#[derive(Debug, PartialEq)]
enum ReadRequest {
    /// Plain `/read`: the last reply, or to stop what the session says.
    Last,
    /// `/read 3`: the reply that many before the last one.
    Back(usize),
    /// `/read` with something other than a number from 0 to 9.
    Unclear,
}

/// How a prompt asks to read a reply again: as a command, or as the
/// plugin's skill is named, typed or picked from the assistant's list: agy
/// names it `/super-voice:read`, and Codex `$super-voice:read`.
const READ_COMMANDS: [&str; 4] = ["/read", "/super-voice:read", "$read", "$super-voice:read"];

/// What `prompt` asks, when it is one of [`READ_COMMANDS`], alone or with
/// what follows it after a space.
fn read_request(prompt: &str) -> Option<ReadRequest> {
    let prompt = prompt.trim();
    let rest = READ_COMMANDS
        .iter()
        .find_map(|command| prompt.strip_prefix(command))?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim();
    Some(match rest.parse::<usize>() {
        _ if rest.is_empty() => ReadRequest::Last,
        Ok(back) if rest.len() == 1 => ReadRequest::Back(back),
        _ => ReadRequest::Unclear,
    })
}

/// What `/read` takes.
const READ_USAGE: &str = "Read takes a number from 0, the last reply, to 9. Alone, it reads \
    the last reply, or stops the one being read.";

/// How long `/read` waits for its reply to start being read, so what keeps
/// it from being read is told at once. A long reply goes on being made after.
const READ_START: Duration = Duration::from_secs(2);

/// Read one of `who`'s kept replies aloud again, or stop the one it reads.
/// What to tell the user that it did, or why it could not.
async fn read_again(
    daemon: &Arc<SuperSTTDaemon>,
    who: &Who,
    request: ReadRequest,
) -> Result<String, String> {
    let back = match request {
        ReadRequest::Unclear => return Err(READ_USAGE.to_string()),
        ReadRequest::Last if is_speaking(daemon, who) => {
            stop(daemon, who).await;
            return Ok("Stopped reading.".to_string());
        }
        ReadRequest::Last => 0,
        ReadRequest::Back(back) => back,
    };
    let reply = match daemon.assistants.sessions.reply(who, back) {
        Ok(reply) => reply,
        Err(0) => return Err("There is no reply to read yet.".to_string()),
        Err(1) => return Err("There is only one reply to read: 0.".to_string()),
        Err(count) => {
            return Err(format!(
                "There are {count} replies to read: 0 to {}.",
                count - 1
            ));
        }
    };
    // The user asked for it: it is read at once.
    let mut spoken = start_speaking(daemon, who, Speaker::User, reply, None);
    let started = match tokio::time::timeout(READ_START, &mut spoken).await {
        Ok(joined) => spoken_outcome(joined).map(|_| ()),
        // Still being made: it is read as it is.
        Err(_) => Ok(()),
    };
    started.map(|()| {
        if back == 0 {
            "Reading the last reply aloud.".to_string()
        } else {
            format!("Reading reply {back} aloud.")
        }
    })
}

/// The answer to a `/read` prompt, which the assistant never sees: for a
/// Codex hook, the prompt blocked with what was done, or why not, as the
/// reason; for a plugin, that as what answered it, and whether it `failed`,
/// so a plugin that can only show it as an error shows it only then.
fn read_answer(hook: Option<Hook>, outcome: Result<String, String>) -> String {
    let failed = outcome.is_err();
    let said = outcome.unwrap_or_else(|error| error);
    match hook {
        Some(Hook::Codex) => serde_json::json!({ "decision": "block", "reason": said }),
        None => serde_json::json!({ "spoken": false, "answered": said, "failed": failed }),
    }
    .to_string()
}

/// `who`'s session, as the [`Speaker`] of what it says of its own accord:
/// one key for each caller and session id, as
/// [`Who::is_same_session`] tells sessions apart.
fn session_speaker(who: &Who) -> Speaker {
    Speaker::Session(format!("{:?}/{:?}", who.caller, who.named.id))
}

/// Speak `text` for `who`, asked for by `speaker`, and answer once it starts
/// or is held. `timed` is told its utterance, when the speech is timed.
async fn speak(
    daemon: &Arc<SuperSTTDaemon>,
    who: &Who,
    speaker: Speaker,
    text: String,
    cancel: &CancellationToken,
    timed: Option<oneshot::Sender<String>>,
) -> Option<Result<String, String>> {
    let mut spoken = start_speaking(daemon, who, speaker, text, timed);
    tokio::select! {
        biased;
        // The utterance is the session's from its start: a newer one of the
        // session's may have started by now, and stays the one recorded.
        joined = &mut spoken => {
            let held = held_for(&joined);
            Some(spoken_outcome(joined).map(|_| {
                match held {
                    Some(HeldFor::Recording) => SAID_ONCE_THE_USER_STOPS,
                    Some(HeldFor::Speech) => SAID_AFTER_WHAT_PLAYS,
                    Some(HeldFor::Answer) => SAID_AFTER_THE_ANSWER,
                    None => "Speaking.",
                }
                .to_string()
            }))
        }
        // The speech goes on: it is on a task of its own.
        () = cancel.cancelled() => None,
    }
}

/// The model's `speak`: said once `who`'s own speech has ended, not over it,
/// as `speak` answers as soon as the speech starts. Stopped meanwhile, it is
/// not said at all.
async fn speak_in_turn(
    daemon: &Arc<SuperSTTDaemon>,
    who: &Who,
    text: String,
    cancel: &CancellationToken,
    timed: Option<oneshot::Sender<String>>,
) -> Option<Result<String, String>> {
    if !turn_to_speak(daemon, who, cancel).await? {
        return Some(Ok(NOT_SAID_STOPPED.to_string()));
    }
    speak(daemon, who, session_speaker(who), text, cancel, timed).await
}

/// The time now, as an exchange says when it happened.
fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Keep `exchange` among `call`'s assistant's timings, if it has one.
fn record(daemon: &SuperSTTDaemon, call: &CallContext, exchange: Exchange) {
    if let Some(id) = call.assistant {
        daemon.assistants.timings.record(id, exchange);
    }
}

/// Keep, once `watch` has followed a speech to its end, what `exchange`
/// makes of its times. Nothing when the speech never started.
fn record_when_heard(
    daemon: &Arc<SuperSTTDaemon>,
    assistant: AssistantId,
    watch: JoinHandle<Option<SpeechTimes>>,
    exchange: impl FnOnce(SpeechTimes) -> Exchange + Send + 'static,
) {
    let timings = Arc::clone(&daemon.assistants.timings);
    tokio::spawn(async move {
        if let Ok(Some(times)) = watch.await {
            timings.record(assistant, exchange(times));
        }
    });
}

/// Where the text to speech model stands now. See [`model_state_now`].
async fn speech_model_now(daemon: &SuperSTTDaemon) -> Option<ModelState> {
    model_state_now(&daemon.tts.stage()).await
}

/// Time a `speak` of `call`'s, from now to the end of its playing: the
/// sender its utterance is told on. `None` for a call no assistant made.
async fn time_speak(
    daemon: &Arc<SuperSTTDaemon>,
    call: &CallContext,
) -> Option<oneshot::Sender<String>> {
    let assistant = call.assistant?;
    let since = tokio::time::Instant::now();
    let speech_model = speech_model_now(daemon).await;
    let (note, watch) = timing::watch_speech(&daemon.events, since);
    let session = call.who.named.id.clone();
    record_when_heard(daemon, assistant, watch, move |times| Exchange::Speak {
        at: now_rfc3339(),
        session,
        first_audio_ms: times.first_audio_ms,
        played_ms: times.played_ms,
        speech_model,
    });
    Some(note)
}

/// A turn's times, as its reply came.
struct Turn {
    at: String,
    session: Option<String>,
    spoken: bool,
    answer_ms: Option<u64>,
}

impl Turn {
    /// The turn as kept, with its reply's speech when it was read aloud,
    /// and where the text to speech model stood when it was asked for.
    fn exchange(self, read: Option<(SpeechTimes, Option<ModelState>)>) -> Exchange {
        Exchange::Turn {
            at: self.at,
            session: self.session,
            spoken: self.spoken,
            answer_ms: self.answer_ms,
            read_aloud: read.is_some(),
            reply_first_audio_ms: read.and_then(|(times, _)| times.first_audio_ms),
            reply_played_ms: read.and_then(|(times, _)| times.played_ms),
            reply_model: read.and_then(|(_, model)| model),
        }
    }
}

/// The reply to `call`'s turn, kept, and read aloud when the turn was
/// spoken. Only a reply to a prompt the user sent is: one with no prompt
/// since the last reply answers a turn the assistant started itself, as for
/// a background task's end, and is not read, though the turn before it was
/// spoken. Read once the session's own speech has ended, like the model's
/// `speak`: a turn can end while the reply to the one before is still read.
/// Stopped meanwhile, it is not read. The answer says whether it is read, and
/// `no_answer_needed` when the model said, in this turn, that the reply needs
/// no answer: a plugin that opens the microphone after a reply it reads then
/// leaves it closed.
///
/// With `listen_after`, the user's answer once the reply has been read
/// ([`hear_answer`]) is in the answer too: `answer`, what they said, with
/// `note`, what the assistant is told beside it, as beside a spoken prompt;
/// or `unheard`, why nothing was. Neither when the reply needs no answer, the
/// user turned Talk off for the assistant, or stopped the reply.
async fn read_reply(
    daemon: &Arc<SuperSTTDaemon>,
    call: &CallContext,
    text: String,
    listen_after: bool,
    cancel: &CancellationToken,
) -> Option<Result<String, String>> {
    let who = &call.who;
    let sessions = &daemon.assistants.sessions;
    let replied_at = tokio::time::Instant::now();
    let answered = sessions.answered(who);
    sessions.replied(who, &text);
    let spoken = sessions.spoken(who) == Some(true);
    let turn = Turn {
        at: now_rfc3339(),
        session: who.named.id.clone(),
        spoken,
        answer_ms: answered.map(timing::ms),
    };
    let mut read = spoken && answered.is_some() && !call.muted && !text.trim().is_empty();
    if read {
        read = turn_to_speak(daemon, who, cancel).await?;
    }
    // Before the reply starts, so a stop of it is never missed.
    let stops = sessions.stops(who);
    if read {
        // Timed from the reply, so a wait for the session's own speech to
        // end counts: the user waited for it too.
        let (note, watch) = match call.assistant {
            Some(assistant) => {
                let reply_model = speech_model_now(daemon).await;
                let (note, watch) = timing::watch_speech(&daemon.events, replied_at);
                (Some(note), Some((assistant, watch, reply_model)))
            }
            None => (None, None),
        };
        match speak(
            daemon,
            who,
            session_speaker(who),
            text.clone(),
            cancel,
            note,
        )
        .await
        {
            Some(Ok(_)) => {}
            other => {
                if answered.is_some() {
                    record(daemon, call, turn.exchange(None));
                }
                return other;
            }
        }
        if let Some((assistant, watch, reply_model)) = watch {
            record_when_heard(daemon, assistant, watch, move |times| {
                turn.exchange(Some((times, reply_model)))
            });
        }
    } else if answered.is_some() {
        record(daemon, call, turn.exchange(None));
    }
    let no_answer_needed = sessions.no_answer_needed(who);
    let mut answer = serde_json::json!({ "read": read });
    if call.muted {
        answer["muted"] = true.into();
    }
    // Absent when the reply may need an answer, as from a Super Voice
    // before the field.
    if no_answer_needed {
        answer["no_answer_needed"] = true.into();
    }
    let awaits_answer = read && !no_answer_needed && answer_follows(call, listen_after);
    let hears_answer = awaits_answer && listen_after;
    if awaits_answer && let Some(utterance) = sessions.utterance(who) {
        // The reply is followed by the take that records the answer before
        // any assistant speech after it, held or not.
        daemon.tts.expect_answer(&utterance, &session_speaker(who));
    }
    if call.hook == Some(Hook::Codex) {
        // Codex's Stop hook reads the answer as its own output.
        return Some(Ok(if hears_answer {
            codex_stop_output(hear_answer(daemon, call, &text, stops, cancel).await?)
        } else {
            String::new()
        }));
    }
    if hears_answer && call.hook.is_none() {
        match hear_answer(daemon, call, &text, stops, cancel).await? {
            Answer::Said(words) => {
                answer["answer"] = words.into();
                // A spoken prompt's, told again with each answer.
                answer["note"] = spoken_note(call).into();
            }
            Answer::Unheard(why) => answer["unheard"] = why.into(),
            Answer::Quiet => {}
        }
    }
    Some(Ok(for_caller(call, answer.to_string())))
}

/// What the user answered is, for Codex's Stop hook: said, a block of the
/// stop, whose reason Codex sends its model as the turn's next prompt, so
/// the turn goes on, and its reply is read and answered in turn; not heard,
/// a message for the user; quiet, nothing. Codex ends the turn on either of
/// the last two.
fn codex_stop_output(answer: Answer) -> String {
    match answer {
        Answer::Said(words) => serde_json::json!({
            "decision": "block",
            "reason": format!("{ANSWERED_ALOUD}{words}"),
        })
        .to_string(),
        Answer::Unheard(why) => serde_json::json!({ "systemMessage": why }).to_string(),
        Answer::Quiet => String::new(),
    }
}

/// What Codex's model is told before the words the user answered with.
const ANSWERED_ALOUD: &str = "The user answered aloud, through Super Voice: ";

/// Whether the user's answer is recorded once a reply of `call`'s, read
/// aloud, has played: by the daemon itself, with `listen_after`, or by the
/// plugin's Talk, which agy's and Codex's have not. Never when the user
/// turned Talk off for the assistant.
fn answer_follows(call: &CallContext, listen_after: bool) -> bool {
    call.shows_talk
        && (listen_after
            || (call.listens
                && !matches!(
                    call.assistant,
                    Some(AssistantId::Codex | AssistantId::Antigravity)
                )))
}

/// What the user answered a spoken reply with ([`hear_answer`]).
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// Their words, which start a turn of theirs.
    Said(String),
    /// Nothing was heard, and why, for the user.
    Unheard(String),
    /// They stopped the reply, which asks for quiet: nothing was recorded.
    Quiet,
}

/// What the user says once `reply`, a spoken turn's, has started to be
/// read: recorded as Talk records, with all the session brings, once the
/// reply has played to its end. `stops` is the session's count of stops
/// before the reply started. Said, the words are a turn of the user's, as a
/// spoken prompt starts one: the plugin sends them as the assistant's next
/// prompt, whose reply is read and answered in turn. A repeat phrase ("say
/// that again") reads the reply again and listens again instead, up to
/// [`MAX_REPEATS`] times. `None` when the call was cancelled, as when the
/// user interrupts the assistant.
async fn hear_answer(
    daemon: &Arc<SuperSTTDaemon>,
    call: &CallContext,
    reply: &str,
    mut stops: u64,
    cancel: &CancellationToken,
) -> Option<Answer> {
    let who = &call.who;
    let sessions = &daemon.assistants.sessions;
    let mut read_again = 0;
    loop {
        // Not for the answer the reply awaits: this take is that answer.
        if !own_speech_played(daemon, who, cancel).await {
            return None;
        }
        if sessions.stops(who) != stops {
            return Some(Answer::Quiet);
        }
        let context = take_context(None, talk_context(daemon, call, None), call.uses_context);
        let heard_for = TakeFor::Session {
            how: How::Talk,
            session: session_name(sessions, who, call.assistant),
            uses_context: call.uses_context,
        };
        // Recorded as Talk records: the user means to talk.
        let words = match listen(
            daemon,
            call,
            None,
            Speaker::User,
            context,
            heard_for,
            cancel,
        )
        .await?
        {
            Ok(words) if words.trim().is_empty() => {
                return Some(Answer::Unheard(NO_ANSWER_HEARD.to_string()));
            }
            Ok(words) => words.trim().to_string(),
            Err(e) => return Some(Answer::Unheard(e)),
        };
        if read_again < MAX_REPEATS && is_repeat(daemon, &words).await {
            read_again += 1;
            log::info!("The user asked to hear the reply again");
            stops = sessions.stops(who);
            // The user asked for it: it is read at once, as `/read` reads.
            let again = speak(daemon, who, Speaker::User, reply.to_string(), cancel, None);
            if let Err(e) = again.await? {
                return Some(Answer::Unheard(e));
            }
            // Read again, it awaits the answer as it did the first time.
            if let Some(utterance) = sessions.utterance(who) {
                daemon.tts.expect_answer(&utterance, &session_speaker(who));
            }
            continue;
        }
        answer_starts_turn(sessions, who, &words);
        return Some(Answer::Said(words));
    }
}

/// The user answered `who`'s spoken reply aloud with `words`: a turn of
/// theirs, as a prompt starts one. Timed from now, what the model says of its
/// reply is that turn's, and that reply is read aloud, though no plugin says
/// a prompt came: Codex runs no prompt hook for the answer its Stop hook
/// sends on. agy's hook says it again before the model runs, and finds it
/// spoken.
fn answer_starts_turn(sessions: &Sessions, who: &Who, words: &str) {
    sessions.prompted(who, words, false);
    sessions.set_spoken(who, true);
}

/// Why the user's answer to a spoken reply is not sent: they said nothing.
const NO_ANSWER_HEARD: &str = "No speech heard.";

/// Wait for `who`'s turn to speak: its own speech has ended. `false` when
/// the user stopped that speech meanwhile, which asks for quiet, so what
/// waited is not said; `None` when the call was cancelled first.
async fn turn_to_speak(
    daemon: &SuperSTTDaemon,
    who: &Who,
    cancel: &CancellationToken,
) -> Option<bool> {
    let sessions = &daemon.assistants.sessions;
    let stops = sessions.stops(who);
    if !own_speech_ended(daemon, who, cancel).await {
        return None;
    }
    Some(sessions.stops(who) == stops)
}

/// Stop `who`'s own speech, if it still plays, and end its own recording,
/// which is transcribed all the same. Another session's are left alone.
async fn stop(daemon: &SuperSTTDaemon, who: &Who) -> String {
    let sessions = &daemon.assistants.sessions;
    let mut stopped = Vec::new();
    // Its speech still waiting for the model, or still being made, is called
    // off; what of it already plays is silenced.
    if daemon.silence_session(who).await {
        stopped.push("speech");
    }
    if sessions.is_recording(who)
        && matches!(
            daemon.recording.stop(),
            Stopped::Signalled | Stopped::Cancelled
        )
    {
        stopped.push("recording");
    }
    if stopped.is_empty() {
        "Nothing of this session's was playing or recording.".to_string()
    } else {
        format!("Stopped its {}.", stopped.join(" and "))
    }
}

/// Whether `utterance` is the speech playing.
fn is_playing(daemon: &SuperSTTDaemon, utterance: &str) -> bool {
    daemon.tts.speech.current().as_deref() == Some(utterance)
}

/// Whether `utterance` is held until its turn, to be said then.
fn is_held(daemon: &SuperSTTDaemon, utterance: &str) -> bool {
    daemon.tts.held.contains(utterance)
}

/// What a finished speech was held for, if it was held.
fn held_for(joined: &Result<SpeechResponse, JoinError>) -> Option<HeldFor> {
    joined
        .as_ref()
        .ok()
        .and_then(|response| HeldFor::of(response.message.as_deref()))
}

/// Whether `who`'s own speech plays, or is on its way: held until its
/// turn, waiting for the model, or being made.
fn is_speaking(daemon: &SuperSTTDaemon, who: &Who) -> bool {
    let sessions = &daemon.assistants.sessions;
    sessions.speaking(who).is_some()
        || sessions
            .utterance(who)
            .is_some_and(|utterance| is_playing(daemon, &utterance) || is_held(daemon, &utterance))
}

/// Wait until `who`'s own speech has ended: waited for the model, been made,
/// and played. And when it asked the user something, until their answer is
/// recorded, or none comes: the session's next speech is not held for the
/// answer, where `status` would count it as speaking, and the plugin would
/// not open the microphone for the answer while it is. `false` when the
/// call was cancelled first.
async fn own_speech_ended(daemon: &SuperSTTDaemon, who: &Who, cancel: &CancellationToken) -> bool {
    wait_for_own_speech(daemon, who, true, cancel).await
}

/// Wait until `who`'s own speech has played, as [`own_speech_ended`] waits,
/// but not for the answer to it: for the take that records that answer,
/// which would wait for itself.
async fn own_speech_played(daemon: &SuperSTTDaemon, who: &Who, cancel: &CancellationToken) -> bool {
    wait_for_own_speech(daemon, who, false, cancel).await
}

/// Wait until `who`'s own speech has ended, and with `for_answer`, the
/// answer it awaits. `false` when the call was cancelled first.
async fn wait_for_own_speech(
    daemon: &SuperSTTDaemon,
    who: &Who,
    for_answer: bool,
    cancel: &CancellationToken,
) -> bool {
    // Before looking, so the speech's end is never missed.
    let mut states = daemon.events.subscribe(Topic::SpeakingState);
    let mut listening = true;
    let speaker = session_speaker(who);
    while is_speaking(daemon, who) || (for_answer && daemon.tts.held.answer_awaited_by(&speaker)) {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return false,
            // Speech started or stopped: look again.
            changed = states.recv_json_str(), if listening => {
                if matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                    listening = false;
                }
            }
            () = tokio::time::sleep(TICK) => {}
        }
    }
    true
}

/// Whether `who`'s own speech plays and whether it records; whether the user
/// shows its plugin's Talk, and lets it send a prompt dictated into it by
/// itself; as JSON.
fn status(daemon: &SuperSTTDaemon, who: &Who, call: &CallContext) -> String {
    serde_json::json!({
        "speaking": is_speaking(daemon, who),
        "listening": daemon.assistants.sessions.is_recording(who),
        "talk": call.shows_talk,
        "autosend": call.autosends,
        "muted": call.muted,
    })
    .to_string()
}

/// `text` spoken on a task of its own, so it is never dropped midway: a
/// speech dropped while it is produced stops speaking. The task is `who`'s
/// from the moment it is asked for, and its utterance from the moment it
/// starts, so `who`'s `stop` finds the speech while it waits for the model
/// and while the rest of a long text is still being made. `timed`, when the
/// speech is timed, is told its utterance then too.
fn start_speaking(
    daemon: &Arc<SuperSTTDaemon>,
    who: &Who,
    speaker: Speaker,
    text: String,
    timed: Option<oneshot::Sender<String>>,
) -> JoinHandle<SpeechResponse> {
    let tts = daemon.tts.clone();
    let owner = Arc::clone(daemon);
    let session = who.clone();
    let task = tokio::spawn(async move {
        tts.handle_speak_noting(text, speaker, move |utterance| {
            owner
                .assistants
                .sessions
                .spoke(&session, utterance.to_string());
            if let Some(timed) = timed {
                let _ = timed.send(utterance.to_string());
            }
        })
        .await
    });
    daemon
        .assistants
        .sessions
        .asked_to_speak(who, task.abort_handle());
    task
}

/// The utterance a finished speech is speaking, or what the model is told
/// when it could not speak. A speech stopped before it played has none.
fn spoken_outcome(joined: Result<SpeechResponse, JoinError>) -> Result<Option<String>, String> {
    let response = match joined {
        Ok(response) => response,
        // Stopped before anything of it played: nothing of it is playing.
        Err(e) if e.is_cancelled() => return Ok(None),
        Err(e) => return Err(format!("Super Voice could not speak: {e}")),
    };
    if response.status == "success" {
        return Ok(response.utterance_id);
    }
    Err(match response.error_code {
        Some(SpeechErrorCode::ModelNotLoaded) => {
            "Super Voice has no text to speech model loaded. The user can choose one in the \
             Super Voice app."
                .to_string()
        }
        Some(SpeechErrorCode::RecordingInProgress) => {
            "Super Voice is recording the user, so it cannot speak until the recording ends."
                .to_string()
        }
        Some(SpeechErrorCode::VoiceRequired) => {
            "The text to speech model speaks only in a voice the user chooses, and none is \
             chosen. The user can choose one in the Super Voice app."
                .to_string()
        }
        _ => response
            .message
            .unwrap_or_else(|| "Super Voice could not speak.".to_string()),
    })
}

/// How asking the question went.
enum Asked {
    /// It was spoken, and has finished.
    Done,
    Failed(String),
    Cancelled,
}

/// The key `call` was made with, when it was made by hand: a key that is no
/// assistant's.
fn hand_made_key(call: &CallContext) -> Option<&str> {
    match (&call.who.caller, call.assistant) {
        (Caller::Key(key), None) => Some(key),
        _ => None,
    }
}

/// What a `listen` take is heard with, from `own`, the context the call
/// brings. Talk's take in an assistant that keeps the conversation's context
/// is heard with all the session brings, its own terms among them. A key made
/// by hand's is heard with `own`, then the context its model last kept.
fn heard_with(
    daemon: &SuperSTTDaemon,
    call: &CallContext,
    own: Option<ExtraContext>,
    asked: bool,
) -> Option<ExtraContext> {
    if asked && call.assistant.is_some_and(keeps_context) {
        talk_context(daemon, call, own)
    } else if let Some(key) = hand_made_key(call) {
        joined(own, daemon.assistants.key_contexts.of(key))
    } else {
        own
    }
}

/// What Talk's take is heard with, from `talk`, the context Talk sent: all
/// that `call`'s session brings, with Talk's terms as its plugin's, and
/// Talk's prompt, if it sent one, after the session's.
fn talk_context(
    daemon: &SuperSTTDaemon,
    call: &CallContext,
    talk: Option<ExtraContext>,
) -> Option<ExtraContext> {
    let talk = talk.unwrap_or_default();
    let session = session_context(
        &daemon.assistants.sessions,
        &call.who,
        call.assistant,
        &talk.vocabulary,
    );
    let prompt = (!talk.prompt.trim().is_empty()).then(|| ExtraContext {
        prompt: talk.prompt,
        vocabulary: Vec::new(),
    });
    joined(session, prompt)
}

/// What a `listen` take is heard with besides the user's own context: the
/// conversation's, with the question it answers at the front of its prompt.
/// Nothing when the user turned the conversation's context off for the
/// assistant.
fn take_context(
    question: Option<&str>,
    context: Option<ExtraContext>,
    uses_context: bool,
) -> Option<ExtraContext> {
    if !uses_context {
        return None;
    }
    let mut context = context.unwrap_or_default();
    if let Some(question) = question.map(str::trim).filter(|q| !q.is_empty()) {
        let answering = format!("The user is answering: {question}");
        let prompt = context.prompt.trim();
        context.prompt = if prompt.is_empty() {
            answering
        } else {
            format!("{answering}\n{prompt}")
        };
    }
    (!context.is_empty()).then_some(context)
}

/// How many times `listen` asks its question again when the user says a
/// repeat phrase, before what they said goes to the model as their answer.
const MAX_REPEATS: usize = 3;

/// Ask `question`, if there is one, and record the answer; a take that is
/// nothing but one of `repeats` ("say that again") asks the question again
/// and records again, up to [`MAX_REPEATS`] times, so the model never sees
/// it. `ask` and `record` answer `None` when the call was cancelled, which
/// this answers too.
async fn answer_to<A, Asking, R, Recording>(
    question: Option<&str>,
    repeats: &[String],
    mut ask: A,
    mut record: R,
) -> Option<Result<String, String>>
where
    A: FnMut(String) -> Asking,
    Asking: Future<Output = Option<Result<(), String>>>,
    R: FnMut() -> Recording,
    Recording: Future<Output = Option<Result<String, String>>>,
{
    let mut asked_again = 0;
    loop {
        if let Some(question) = question
            && let Err(e) = ask(question.to_string()).await?
        {
            return Some(Err(e));
        }
        let heard = record().await?;
        match &heard {
            Ok(text)
                if question.is_some()
                    && asked_again < MAX_REPEATS
                    && voice_commands::is_only(text, repeats) =>
            {
                asked_again += 1;
                log::info!("The user asked to hear the question again");
            }
            _ => return Some(heard),
        }
    }
}

async fn listen(
    daemon: &Arc<SuperSTTDaemon>,
    call: &CallContext,
    question: Option<String>,
    speaker: Speaker,
    extra: Option<ExtraContext>,
    heard_for: TakeFor,
    cancel: &CancellationToken,
) -> Option<Result<String, String>> {
    let who = &call.who;
    let timed = call.assistant.is_some();
    let asked = question.is_some();
    // The question last asked, for the take that answers it: asked again on
    // a repeat phrase, each asking has its own.
    let question_asked = std::sync::Mutex::new(None);
    let question_asked = &question_asked;
    let repeats = daemon.voice_command_phrases(VoiceCommand::Repeat).await;
    let speaker = &speaker;
    answer_to(
        question.as_deref(),
        &repeats,
        |question| async move {
            let note = if timed {
                let model = speech_model_now(daemon).await;
                let (note, heard) =
                    timing::watch_speech(&daemon.events, tokio::time::Instant::now());
                *question_asked
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(QuestionWatch { heard, model });
                Some(note)
            } else {
                None
            };
            match ask(daemon, who, speaker.clone(), question, cancel, note).await {
                Asked::Done => Some(Ok(())),
                Asked::Failed(e) => Some(Err(e)),
                Asked::Cancelled => None,
            }
        },
        || {
            let question = question_asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            record_answer(
                daemon,
                call,
                asked,
                question,
                extra.clone(),
                heard_for.clone(),
                cancel,
            )
        },
    )
    .await
}

/// A question an assistant's `listen` asked, timed: the watch on its speech,
/// and where the text to speech model stood as it was asked for.
struct QuestionWatch {
    heard: JoinHandle<Option<SpeechTimes>>,
    model: Option<ModelState>,
}

/// Record the user's answer: what they said, or what the model is told when
/// nothing was recorded. `None` when the call was cancelled. An assistant's
/// take is timed, as one exchange, with `question` watching the question it
/// answers when there was one.
async fn record_answer(
    daemon: &Arc<SuperSTTDaemon>,
    call: &CallContext,
    asked: bool,
    question: Option<QuestionWatch>,
    extra: Option<ExtraContext>,
    heard_for: TakeFor,
    cancel: &CancellationToken,
) -> Option<Result<String, String>> {
    let who = &call.who;
    let timed = call.assistant.is_some();
    let (question_heard, question_model) = match question {
        Some(QuestionWatch { heard, model }) => (Some(heard), model),
        None => (None, None),
    };
    if cancel.is_cancelled() {
        return None;
    }
    // Before the take, so its start is never missed, and the model's state
    // before the take starts loading it.
    let capture = timed.then(|| CaptureWatch::new(&daemon.events));
    let transcript_model = if timed {
        model_state_now(&daemon.stage(PipelineStage::Transcription)).await
    } else {
        None
    };
    // Never the toggling `record` command: that would stop someone else's
    // recording. This one reserves the microphone or is refused.
    let _recording = daemon.assistants.sessions.recording(who);
    let mut typer = Typer::without_keyboard();
    let take = daemon.handle_record_internal(
        &mut typer,
        false,
        TakeSettings {
            // Ends when the user stops talking, and their shortcut still
            // stops it early.
            stop_mode: RecordingStopMode::SilenceAndManual,
            preview_typing: false,
            cue_theme: daemon.get_audio_theme(),
            focus: FindFocus::Known(Box::new(TakeFocus {
                context: extra,
                // Its words go to the model, not into a prompt box.
                session: None,
                assistant: None,
                heard_for,
            })),
        },
        None,
    );
    let mut take = std::pin::pin!(take);
    let response = tokio::select! {
        biased;
        response = &mut take => response,
        () = cancel.cancelled() => {
            // Cancels it while it is starting; stops its capture after. The
            // take is finished, never dropped, so the microphone is freed as
            // at any other stop.
            let _ = daemon.recording.stop();
            let _ = take.await;
            return None;
        }
    };
    // A take stopped before it took the microphone recorded nothing.
    let took = capture.map(|capture| capture.times(chrono::Utc::now()));
    if let Some(took) = took
        && response.status == "success"
        && took.recording_ms.is_some()
    {
        let heard_speech = response
            .transcription
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        // The question played to its end before the take began: its watch
        // has its times, or is about to.
        let question = match question_heard {
            Some(watch) => tokio::time::timeout(Duration::from_secs(2), watch)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten(),
            None => None,
        };
        record(
            daemon,
            call,
            Exchange::Listen {
                at: now_rfc3339(),
                session: who.named.id.clone(),
                asked,
                question_first_audio_ms: question.and_then(|times| times.first_audio_ms),
                recording_ms: took.recording_ms,
                transcript_ms: took.transcript_ms,
                heard: heard_speech,
                question_model: question_model.filter(|_| asked),
                transcript_model,
            },
        );
    }
    Some(heard(response))
}

/// What the user said: empty when the take heard no speech, which `listen`'s
/// answer says by its code. Or what the model is told when nothing was
/// recorded.
fn heard(response: DaemonResponse) -> Result<String, String> {
    if response.status == "success" {
        return Ok(if response.heard_no_speech() {
            String::new()
        } else {
            response.transcription.unwrap_or_default()
        });
    }
    Err(match response.error_code {
        Some(ErrorCode::ModelNotLoaded) => {
            "Super Voice has no speech to text model loaded. The user can choose one in the \
             Super Voice app."
                .to_string()
        }
        Some(ErrorCode::RecordingInProgress) => {
            "Super Voice is already recording. Try again once that recording ends.".to_string()
        }
        _ => response
            .message
            .unwrap_or_else(|| "Super Voice could not record.".to_string()),
    })
}

/// Speak `question`, asked for by `speaker`, and wait for it to finish
/// playing, so the recording after it hears the answer and not the question.
async fn ask(
    daemon: &Arc<SuperSTTDaemon>,
    who: &Who,
    speaker: Speaker,
    question: String,
    cancel: &CancellationToken,
    timed: Option<oneshot::Sender<String>>,
) -> Asked {
    // Before speaking, so the question's end is never missed.
    let mut states = daemon.events.subscribe(Topic::SpeakingState);
    let mut spoken = start_speaking(daemon, who, speaker.clone(), question, timed);
    let utterance = tokio::select! {
        biased;
        joined = &mut spoken => match spoken_outcome(joined) {
            Ok(utterance) => utterance,
            Err(e) => return Asked::Failed(e),
        },
        () = cancel.cancelled() => {
            call_off(daemon, spoken).await;
            return Asked::Cancelled;
        }
    };
    // A question a newer speech overtook was never spoken, and has no
    // utterance of its own playing.
    let Some(utterance) = utterance else {
        return Asked::Done;
    };
    // The question is followed by the take that records its answer before
    // any assistant speech after it, held or not.
    daemon.tts.expect_answer(&utterance, &speaker);
    let mut listening = true;
    loop {
        // A question held until its turn is asked then.
        if !is_playing(daemon, &utterance) && !is_held(daemon, &utterance) {
            return Asked::Done;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                silence_if_speaking(daemon, &utterance).await;
                return Asked::Cancelled;
            }
            // Speech started or stopped: look again.
            changed = states.recv_json_str(), if listening => {
                if matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                    listening = false;
                }
            }
            () = tokio::time::sleep(TICK) => {}
        }
    }
}

/// Stop `utterance`, if it is still the one speaking, or drop it, if it is
/// still held. Speech the user or another client started since is left
/// alone.
async fn silence_if_speaking(daemon: &SuperSTTDaemon, utterance: &str) {
    if daemon.tts.held.withdraw(utterance) {
        return;
    }
    // Playing, or held and taken to be said, waiting for its model.
    if is_playing(daemon, utterance) || is_held(daemon, utterance) {
        let _ = daemon.tts.stop_speaking().await;
    }
}

/// Call off the question `spoken` is asking: the call asking it was
/// cancelled. Still waiting for the model or being made, the question never
/// plays, and what of it was made stops; made already, it is silenced if it
/// still plays.
async fn call_off(daemon: &SuperSTTDaemon, spoken: JoinHandle<SpeechResponse>) {
    spoken.abort();
    if let Ok(Some(utterance)) = spoken_outcome(spoken.await) {
        silence_if_speaking(daemon, &utterance).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistants::calls::Caller;
    use crate::assistants::sessions::Named;
    use crate::daemon::types::test_daemon;

    fn call() -> CallContext {
        CallContext {
            who: Who {
                caller: Caller::Key("k".to_string()),
                named: Named::default(),
                connection: None,
            },
            assistant: None,
            announces: true,
            uses_context: true,
            shows_talk: true,
            autosends: true,
            hook: None,
            drops_answered: true,
            muted: false,
            listens: true,
        }
    }

    /// A take is heard with the conversation's context and the question it
    /// answers, unless the user turned the conversation's context off.
    #[test]
    fn a_take_is_heard_with_its_conversation() {
        let context = || {
            Some(ExtraContext {
                prompt: "About the release.".to_string(),
                vocabulary: vec!["agy".to_string()],
            })
        };
        let heard = take_context(Some("Which one? "), context(), true).expect("a context");
        assert_eq!(
            heard.prompt,
            "The user is answering: Which one?\nAbout the release."
        );
        assert_eq!(heard.vocabulary, ["agy"]);
        let asked = take_context(Some("Which one?"), None, true).expect("the question");
        assert_eq!(asked.prompt, "The user is answering: Which one?");
        assert_eq!(take_context(None, None, true), None);
        assert_eq!(take_context(Some("Which one?"), context(), false), None);
    }

    /// agy, as its hooks call through `voice assistant-hook`.
    fn agy() -> CallContext {
        CallContext {
            who: Who {
                caller: Caller::Key("agy".to_string()),
                named: Named {
                    id: Some("agy-1".into()),
                    ..Named::default()
                },
                connection: None,
            },
            assistant: Some(AssistantId::Antigravity),
            ..call()
        }
    }

    /// agy's model is told beside a spoken prompt that the user answers its
    /// reply aloud, and of `context`, unless that answer is not heard: its
    /// key may not listen, or the user turned Talk off for agy.
    #[test]
    fn agy_is_told_of_the_answer_it_hears() {
        let note = |call: &CallContext| {
            serde_json::from_str::<serde_json::Value>(&prompt_answer(call, true, true)).unwrap()
                ["note"]
                .clone()
        };
        assert_eq!(note(&agy()), AGY_SPOKEN_NOTE);
        let deaf = CallContext {
            listens: false,
            ..agy()
        };
        let no_talk = CallContext {
            shows_talk: false,
            ..agy()
        };
        assert_eq!(note(&deaf), SPOKEN_NOTE);
        assert_eq!(note(&no_talk), SPOKEN_NOTE);
        assert_eq!(note(&call()), SPOKEN_NOTE, "another plugin's");
        let typed: serde_json::Value =
            serde_json::from_str(&prompt_answer(&agy(), false, true)).unwrap();
        assert_eq!(typed["note"], serde_json::Value::Null);
    }

    /// The reply to a typed turn is not read, so nothing is heard after it.
    #[tokio::test]
    async fn no_answer_is_heard_to_a_typed_turn() {
        let daemon = Arc::new(test_daemon().await);
        let agy = agy();
        daemon.assistants.sessions.set_spoken(&agy.who, false);
        let reply = Tool::Turn(TurnEvent::Reply {
            text: "Done.".to_string(),
            listen_after: true,
        });
        let outcome = run(&daemon, reply, &agy, &CancellationToken::new()).await;
        let Some(Ok(answer)) = outcome else {
            panic!("expected an answer, got {outcome:?}");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&answer).unwrap(),
            serde_json::json!({ "read": false })
        );
        assert!(!daemon.recording.is_busy());
    }

    /// Codex, as its hooks call.
    fn codex() -> CallContext {
        CallContext {
            who: Who {
                caller: Caller::Key("codex".to_string()),
                named: Named {
                    id: Some("codex-1".into()),
                    ..Named::default()
                },
                connection: None,
            },
            assistant: Some(AssistantId::Codex),
            hook: Some(Hook::Codex),
            ..call()
        }
    }

    /// Codex's model is told beside a spoken prompt, in its hook's output,
    /// that the user answers its reply aloud, and where `context` is, unless
    /// that answer is not heard.
    #[test]
    fn codex_is_told_of_the_answer_it_hears() {
        let note = |call: &CallContext| {
            serde_json::from_str::<serde_json::Value>(&prompt_answer(call, true, true)).unwrap()
                ["hookSpecificOutput"]["additionalContext"]
                .clone()
        };
        assert_eq!(note(&codex()), CODEX_SPOKEN_NOTE);
        let deaf = CallContext {
            listens: false,
            ..codex()
        };
        let no_talk = CallContext {
            shows_talk: false,
            ..codex()
        };
        assert_eq!(note(&deaf), SPOKEN_NOTE);
        assert_eq!(note(&no_talk), SPOKEN_NOTE);
        assert_eq!(prompt_answer(&codex(), false, true), "");
    }

    /// Codex's Stop hook reads the answer as its own output: the user's words
    /// go on with the turn as its next prompt; nothing heard tells the user
    /// why; a reply the user stopped ends the turn quietly.
    #[test]
    fn codex_goes_on_with_the_turn_on_an_answer() {
        let output =
            |answer| serde_json::from_str::<serde_json::Value>(&codex_stop_output(answer)).unwrap();
        assert_eq!(
            output(Answer::Said("Yes, ship it.".to_string())),
            serde_json::json!({
                "decision": "block",
                "reason": "The user answered aloud, through Super Voice: Yes, ship it.",
            })
        );
        assert_eq!(
            output(Answer::Unheard(NO_ANSWER_HEARD.to_string())),
            serde_json::json!({ "systemMessage": "No speech heard." })
        );
        assert_eq!(codex_stop_output(Answer::Quiet), "");
    }

    /// Codex's hook hears nothing after the reply to a typed turn, which is
    /// not read, and the turn ends.
    #[tokio::test]
    async fn codex_hears_no_answer_to_a_typed_turn() {
        let daemon = Arc::new(test_daemon().await);
        let codex = codex();
        daemon.assistants.sessions.set_spoken(&codex.who, false);
        let reply = Tool::Turn(TurnEvent::Reply {
            text: "Done.".to_string(),
            listen_after: true,
        });
        let outcome = run(&daemon, reply, &codex, &CancellationToken::new()).await;
        assert_eq!(outcome, Some(Ok(String::new())));
        assert!(!daemon.recording.is_busy());
    }

    /// Once the reply has been read, the user is recorded. A take that cannot
    /// record says why, for the user.
    #[tokio::test]
    async fn an_answer_that_cannot_be_recorded_says_why() {
        let daemon = Arc::new(test_daemon().await);
        let agy = agy();
        let stops = daemon.assistants.sessions.stops(&agy.who);
        let outcome = hear_answer(&daemon, &agy, "Done?", stops, &CancellationToken::new()).await;
        let Some(Answer::Unheard(why)) = outcome else {
            panic!("expected why nothing was heard, got {outcome:?}");
        };
        assert!(why.contains("speech to text model"), "{why}");
        assert!(!daemon.recording.is_busy());
    }

    /// The reply that awaits the user's answer holds other sessions' speech
    /// until the take that records it; the daemon's own take is that answer,
    /// and does not wait for itself: it starts as soon as the reply has
    /// played, not once the wait for an answer gives up.
    #[tokio::test]
    async fn an_answer_does_not_wait_for_itself() {
        let daemon = Arc::new(test_daemon().await);
        let agy = agy();
        let speaker = session_speaker(&agy.who);
        let playing = daemon.tts.speech.claim_for_test("utt_reply");
        daemon.tts.expect_answer("utt_reply", &speaker);
        drop(playing);
        assert!(daemon.tts.held.answer_awaited_by(&speaker));

        let stops = daemon.assistants.sessions.stops(&agy.who);
        let outcome = tokio::time::timeout(
            crate::tts::daemon::held::ANSWER_STARTS_WITHIN / 2,
            hear_answer(&daemon, &agy, "Done?", stops, &CancellationToken::new()),
        )
        .await
        .expect("it records at once");
        assert!(matches!(outcome, Some(Answer::Unheard(_))), "{outcome:?}");
    }

    /// A reply held while the user records elsewhere is read once that take
    /// ends, and the answer is listened for only after it has been.
    #[tokio::test]
    async fn an_answer_waits_for_a_held_reply() {
        let daemon = Arc::new(test_daemon().await);
        let who = agy().who;
        let (dictation, _cancelled) = daemon.recording.reserve().expect("free");
        let _ = daemon.tts.hold_speech(
            "utt_held".to_string(),
            "Done?".to_string(),
            session_speaker(&who),
            HeldFor::Recording,
            None::<fn(&str)>,
        );
        daemon
            .assistants
            .sessions
            .spoke(&who, "utt_held".to_string());
        let stops = daemon.assistants.sessions.stops(&who);
        let hearing = tokio::spawn({
            let daemon = Arc::clone(&daemon);
            async move { hear_answer(&daemon, &agy(), "Done?", stops, &CancellationToken::new()).await }
        });
        tokio::time::sleep(TICK * 3).await;
        assert!(!hearing.is_finished(), "it waits while the reply is held");

        // The dictation ends: the reply is said (with no model, it fails),
        // and then the answer is listened for.
        drop(dictation);
        let outcome = tokio::time::timeout(Duration::from_secs(5), hearing)
            .await
            .expect("it listens once the reply is out")
            .expect("the call runs to its end");
        assert!(matches!(outcome, Some(Answer::Unheard(_))), "{outcome:?}");
    }

    /// Who records the answer to a reply read aloud: the daemon, with
    /// `listen_after`, for any caller; else the plugin's Talk, which agy's
    /// and Codex's have not, and which a key that may not listen cannot
    /// record with. Talk off, nobody does, and nothing waits for an answer.
    #[test]
    fn an_answer_follows_a_reply_only_when_someone_records_it() {
        let claude = CallContext {
            assistant: Some(AssistantId::ClaudeCode),
            ..call()
        };
        assert!(answer_follows(&claude, false));
        assert!(answer_follows(&claude, true));
        for hooked in [agy(), codex()] {
            assert!(!answer_follows(&hooked, false), "no Talk of its own");
            assert!(answer_follows(&hooked, true));
        }
        for assistant in [claude, agy(), codex()] {
            let no_talk = CallContext {
                shows_talk: false,
                ..assistant
            };
            assert!(!answer_follows(&no_talk, false));
            assert!(!answer_follows(&no_talk, true));
        }
        let deaf = CallContext {
            listens: false,
            assistant: Some(AssistantId::ClaudeCode),
            ..call()
        };
        assert!(!answer_follows(&deaf, false));
    }

    /// The user's answer aloud starts a turn of theirs, though no plugin
    /// says a prompt came, as Codex's does not: the reply to it is read,
    /// where a reply with no prompt before it is not.
    #[tokio::test]
    async fn the_reply_to_an_answer_aloud_is_read() {
        let daemon = Arc::new(test_daemon().await);
        let codex = codex();
        let cancel = CancellationToken::new();
        let sessions = &daemon.assistants.sessions;
        let reply = || {
            Tool::Turn(TurnEvent::Reply {
                text: "Shipped.".to_string(),
                listen_after: true,
            })
        };
        sessions.set_spoken(&codex.who, true);
        assert_eq!(
            run(&daemon, reply(), &codex, &cancel).await,
            Some(Ok(String::new())),
            "no prompt came: not read, and nothing heard"
        );

        answer_starts_turn(sessions, &codex.who, "Yes, ship it.");
        assert_eq!(sessions.spoken(&codex.who), Some(true));
        // The test daemon has no model to read with: a reply it tries to
        // read fails.
        let read = run(&daemon, reply(), &codex, &cancel).await;
        assert!(matches!(read, Some(Err(_))), "{read:?}");
    }

    /// A muted session's reply is not read, so no answer is listened for,
    /// and nothing waits for one.
    #[tokio::test]
    async fn a_muted_reply_hears_no_answer() {
        let daemon = Arc::new(test_daemon().await);
        let agy = CallContext {
            muted: true,
            ..agy()
        };
        let sessions = &daemon.assistants.sessions;
        sessions.prompted(&agy.who, "Ship it?", false);
        sessions.set_spoken(&agy.who, true);
        let reply = Tool::Turn(TurnEvent::Reply {
            text: "Shipped.".to_string(),
            listen_after: true,
        });
        let outcome = run(&daemon, reply, &agy, &CancellationToken::new()).await;
        let Some(Ok(answer)) = outcome else {
            panic!("expected an answer, got {outcome:?}");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&answer).unwrap(),
            serde_json::json!({ "read": false, "muted": true })
        );
        assert!(!daemon.recording.is_busy());
        assert!(!daemon.tts.held.answer_awaited());
    }

    /// The answer is listened for once the reply has played to its end. A
    /// reply the user stopped asks for quiet, and nothing records. One whose
    /// call was cancelled answers nothing, and the reply goes on.
    #[tokio::test]
    async fn an_answer_waits_for_the_reply_to_end() {
        let daemon = Arc::new(test_daemon().await);
        let who = agy().who;
        let hear = |cancel: CancellationToken| {
            let daemon = Arc::clone(&daemon);
            let stops = daemon.assistants.sessions.stops(&who);
            tokio::spawn(async move { hear_answer(&daemon, &agy(), "Done?", stops, &cancel).await })
        };
        let reading = || {
            let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
            daemon
                .assistants
                .sessions
                .asked_to_speak(&who, speech.abort_handle());
            speech
        };

        let speech = reading();
        let hearing = hear(CancellationToken::new());
        tokio::time::sleep(TICK * 3).await;
        assert!(!hearing.is_finished(), "it waits while the reply plays");
        assert_eq!(stop(&daemon, &who).await, "Stopped its speech.");
        let outcome = tokio::time::timeout(Duration::from_secs(5), hearing)
            .await
            .expect("the stop ends the wait")
            .expect("the call runs to its end");
        assert_eq!(outcome, Some(Answer::Quiet));
        assert!(speech.await.is_err_and(|e| e.is_cancelled()));
        assert!(!daemon.recording.is_busy());

        let speech = reading();
        let cancel = CancellationToken::new();
        let hearing = hear(cancel.clone());
        tokio::time::sleep(TICK * 3).await;
        cancel.cancel();
        let outcome = tokio::time::timeout(Duration::from_secs(5), hearing)
            .await
            .expect("the cancel ends the wait")
            .expect("the call runs to its end");
        assert_eq!(outcome, None);
        assert!(!speech.is_finished(), "the reply goes on");
        speech.abort();
    }

    #[tokio::test]
    async fn listen_with_no_model_says_so_and_records_nothing() {
        let daemon = Arc::new(test_daemon().await);
        let outcome = run(
            &daemon,
            Tool::Listen {
                question: None,
                context: None,
                asked: false,
            },
            &call(),
            &CancellationToken::new(),
        )
        .await;
        let Some(Err(text)) = outcome else {
            panic!("expected an error, got {outcome:?}");
        };
        assert!(text.contains("speech to text model"), "{text}");
        assert!(!daemon.recording.is_busy());
    }

    #[tokio::test]
    async fn speak_with_no_model_is_an_error() {
        let daemon = Arc::new(test_daemon().await);
        let outcome = run(
            &daemon,
            Tool::Speak {
                text: "Hello.".to_string(),
                asked: false,
            },
            &call(),
            &CancellationToken::new(),
        )
        .await;
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
    }

    /// A `speak` while the user records is held: it answers that it will be
    /// said once they stop, counts as the session's speech, and the
    /// session's `stop` drops it.
    #[tokio::test]
    async fn a_speak_while_the_user_records_is_said_once_they_stop() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let cancel = CancellationToken::new();
        let (_claim, _cancelled) = daemon.recording.reserve().expect("free");

        let outcome = run(
            &daemon,
            Tool::Speak {
                text: "Done with the build.".to_string(),
                asked: false,
            },
            &mine,
            &cancel,
        )
        .await;
        assert_eq!(outcome, Some(Ok(SAID_ONCE_THE_USER_STOPS.to_string())));
        assert!(
            is_speaking(&daemon, &mine.who),
            "held is the session's speech"
        );

        let stopped = run(&daemon, Tool::Stop, &mine, &cancel).await;
        assert_eq!(stopped, Some(Ok("Stopped its speech.".to_string())));
        assert!(!is_speaking(&daemon, &mine.who));
    }

    /// The model's `speak` and an announcement that come while another's
    /// speech plays wait their turn: they answer that they will be said after
    /// it, and count as the session's speech. What the user asked to hear
    /// does not wait: it is said at once, and with no model, fails.
    #[tokio::test]
    async fn a_speak_while_another_speech_plays_waits_its_turn() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let cancel = CancellationToken::new();
        let _playing = daemon.tts.speech.claim_for_test("utt_another");

        for tool in [
            Tool::Speak {
                text: "Done with the build.".to_string(),
                asked: false,
            },
            Tool::Announce {
                text: "Claude needs your permission.".to_string(),
            },
        ] {
            let outcome = run(&daemon, tool, &mine, &cancel).await;
            assert_eq!(outcome, Some(Ok(SAID_AFTER_WHAT_PLAYS.to_string())));
        }
        assert!(
            is_speaking(&daemon, &mine.who),
            "waiting is the session's speech"
        );
        assert_eq!(
            daemon.tts.speech.current().as_deref(),
            Some("utt_another"),
            "what plays goes on"
        );

        let asked = run(
            &daemon,
            Tool::Speak {
                text: "Read again.".to_string(),
                asked: true,
            },
            &mine,
            &cancel,
        )
        .await;
        assert!(matches!(asked, Some(Err(_))), "{asked:?}");

        let stopped = run(&daemon, Tool::Stop, &mine, &cancel).await;
        assert_eq!(stopped, Some(Ok("Stopped its speech.".to_string())));
    }

    /// A call cancelled before it records answers nothing, and never opens
    /// the microphone.
    #[tokio::test]
    async fn a_cancelled_listen_answers_nothing() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let outcome = run(
            &daemon,
            Tool::Listen {
                question: None,
                context: None,
                asked: false,
            },
            &call(),
            &cancel,
        )
        .await;
        assert_eq!(outcome, None);
        assert!(!daemon.recording.is_busy());
    }

    /// `stop` and `status` see only the caller's own speech and recording.
    #[tokio::test]
    async fn stop_and_status_see_only_the_callers_own() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let cancel = CancellationToken::new();
        let Some(Ok(status)) = run(&daemon, Tool::Status, &mine, &cancel).await else {
            panic!("status answers");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&status).expect("JSON"),
            serde_json::json!({
                "speaking": false,
                "listening": false,
                "talk": true,
                "autosend": true,
                "muted": false,
            })
        );
        // An utterance of its own that is not the one playing is not stopped.
        daemon
            .assistants
            .sessions
            .spoke(&mine.who, "utt_gone".to_string());
        let stopped = run(&daemon, Tool::Stop, &mine, &cancel).await;
        assert_eq!(
            stopped,
            Some(Ok(
                "Nothing of this session's was playing or recording.".to_string()
            ))
        );
    }

    /// A session's speech is its own from the moment it is asked for:
    /// `status` and `stop` see it while it still waits for the model.
    #[tokio::test]
    async fn stop_reaches_speech_still_waiting_to_start() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let waiting = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, waiting.abort_handle());
        assert!(is_speaking(&daemon, &mine.who));
        assert!(!is_speaking(
            &daemon,
            &Who {
                named: Named {
                    id: Some("other".into()),
                    ..Named::default()
                },
                ..call().who
            }
        ));

        assert_eq!(stop(&daemon, &mine.who).await, "Stopped its speech.");
        let joined = waiting.await;
        assert!(joined.as_ref().is_err_and(JoinError::is_cancelled));
        assert_eq!(
            spoken_outcome(joined),
            Ok(None),
            "a stopped speech has nothing playing"
        );
        assert!(!is_speaking(&daemon, &mine.who));
        assert_eq!(
            stop(&daemon, &mine.who).await,
            "Nothing of this session's was playing or recording."
        );
    }

    /// The model's `listen` lets the session's own speech finish first, so
    /// its question or recording never cuts off what the model just said.
    #[tokio::test]
    async fn a_models_listen_waits_for_its_own_speech() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let listening = tokio::spawn({
            let daemon = Arc::clone(&daemon);
            async move {
                run(
                    &daemon,
                    Tool::Listen {
                        question: Some("Did you hear it?".to_string()),
                        context: None,
                        asked: false,
                    },
                    &call(),
                    &CancellationToken::new(),
                )
                .await
            }
        });
        tokio::time::sleep(TICK * 3).await;
        assert!(!listening.is_finished(), "it waits while the speech plays");

        speech.abort();
        let outcome = tokio::time::timeout(Duration::from_secs(5), listening)
            .await
            .expect("it goes on once the speech ends")
            .expect("the call runs to its end");
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
    }

    /// The user's own `listen`, as Talk asks for it, records at once: the
    /// user means to talk over the speech.
    #[tokio::test]
    async fn a_listen_the_user_asked_for_does_not_wait() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            run(
                &daemon,
                Tool::Listen {
                    question: None,
                    context: None,
                    asked: true,
                },
                &mine,
                &CancellationToken::new(),
            ),
        )
        .await
        .expect("it does not wait for the speech");
        let Some(Err(text)) = outcome else {
            panic!("expected an error, got {outcome:?}");
        };
        assert!(text.contains("speech to text model"), "{text}");
        speech.abort();
    }

    /// A model's `listen` cancelled while it waits for the session's speech
    /// answers nothing, and never asks or records.
    #[tokio::test]
    async fn a_listen_cancelled_while_it_waits_answers_nothing() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let cancel = CancellationToken::new();
        let listening = tokio::spawn({
            let daemon = Arc::clone(&daemon);
            let cancel = cancel.clone();
            async move {
                run(
                    &daemon,
                    Tool::Listen {
                        question: None,
                        context: None,
                        asked: false,
                    },
                    &call(),
                    &cancel,
                )
                .await
            }
        });
        tokio::time::sleep(TICK * 3).await;
        cancel.cancel();
        let outcome = tokio::time::timeout(Duration::from_secs(5), listening)
            .await
            .expect("the cancel ends the wait")
            .expect("the call runs to its end");
        assert_eq!(outcome, None);
        assert!(!daemon.recording.is_busy());
        speech.abort();
    }

    /// The model's `speak` lets the session's own speech finish first, so
    /// two in a row are both heard, in order.
    #[tokio::test]
    async fn a_models_speak_waits_for_its_own_speech() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let speaking = tokio::spawn({
            let daemon = Arc::clone(&daemon);
            async move {
                run(
                    &daemon,
                    Tool::Speak {
                        text: "And then this.".to_string(),
                        asked: false,
                    },
                    &call(),
                    &CancellationToken::new(),
                )
                .await
            }
        });
        tokio::time::sleep(TICK * 3).await;
        assert!(!speaking.is_finished(), "it waits while the speech plays");

        speech.abort();
        let outcome = tokio::time::timeout(Duration::from_secs(5), speaking)
            .await
            .expect("it goes on once the speech ends")
            .expect("the call runs to its end");
        // There is no model to speak with: it tried.
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
    }

    /// What the user asked to hear, like a reply read again, speaks at once.
    #[tokio::test]
    async fn a_speak_the_user_asked_for_does_not_wait() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            run(
                &daemon,
                Tool::Speak {
                    text: "Read again.".to_string(),
                    asked: true,
                },
                &mine,
                &CancellationToken::new(),
            ),
        )
        .await
        .expect("it does not wait for the speech");
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
        speech.abort();
    }

    /// A `speak` waiting its turn when the user stops the session's speech is
    /// not said: the user asked for quiet.
    #[tokio::test]
    async fn a_waiting_speak_is_not_said_once_the_user_stops() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let speaking = tokio::spawn({
            let daemon = Arc::clone(&daemon);
            async move {
                run(
                    &daemon,
                    Tool::Speak {
                        text: "And then this.".to_string(),
                        asked: false,
                    },
                    &call(),
                    &CancellationToken::new(),
                )
                .await
            }
        });
        tokio::time::sleep(TICK * 3).await;
        assert_eq!(stop(&daemon, &mine.who).await, "Stopped its speech.");
        let outcome = tokio::time::timeout(Duration::from_secs(5), speaking)
            .await
            .expect("the stop ends the wait")
            .expect("the call runs to its end");
        // Ok, not the missing model's error: it never tried to speak.
        assert_eq!(outcome, Some(Ok(NOT_SAID_STOPPED.to_string())));
    }

    /// The reply to a turn waits for the session's own speech, like the
    /// reply to the turn before, which a quick next turn can end while it is
    /// still read. Stopped meanwhile, it is not read.
    #[tokio::test]
    async fn a_reply_waits_for_its_own_speech() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        daemon.assistants.sessions.set_spoken(&mine.who, true);
        let reply = || {
            let daemon = Arc::clone(&daemon);
            // Each reply answers a prompt of its own.
            daemon
                .assistants
                .sessions
                .prompted(&call().who, "Go on.", false);
            tokio::spawn(async move {
                let reply = Tool::Turn(TurnEvent::Reply {
                    text: "Done.".to_string(),
                    listen_after: false,
                });
                run(&daemon, reply, &call(), &CancellationToken::new()).await
            })
        };

        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let reading = reply();
        tokio::time::sleep(TICK * 3).await;
        assert!(!reading.is_finished(), "it waits while the speech plays");
        speech.abort();
        let outcome = tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .expect("it goes on once the speech ends")
            .expect("the call runs to its end");
        // There is no model to speak with: it tried.
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");

        let speech = tokio::spawn(std::future::pending::<SpeechResponse>());
        daemon
            .assistants
            .sessions
            .asked_to_speak(&mine.who, speech.abort_handle());
        let reading = reply();
        tokio::time::sleep(TICK * 3).await;
        assert_eq!(stop(&daemon, &mine.who).await, "Stopped its speech.");
        let outcome = tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .expect("the stop ends the wait")
            .expect("the call runs to its end");
        assert_eq!(outcome, Some(Ok(r#"{"read":false}"#.to_string())));
    }

    /// A reply read aloud that asks the user something is followed by their
    /// answer: the session's next reply, come before the microphone opened,
    /// waits for the take that records the answer to start and end. It waits
    /// unseen by `status`, so the plugin opens the microphone meanwhile.
    #[tokio::test]
    async fn the_next_reply_waits_for_the_answer_to_the_last() {
        let daemon = Arc::new(test_daemon().await);
        let mine = call();
        daemon.assistants.sessions.set_spoken(&mine.who, true);
        daemon
            .assistants
            .sessions
            .prompted(&mine.who, "Go on.", false);
        // The last reply played, and asked something.
        let playing = daemon.tts.speech.claim_for_test("utt_question");
        daemon
            .tts
            .expect_answer("utt_question", &session_speaker(&mine.who));
        drop(playing);

        let reading = tokio::spawn({
            let daemon = Arc::clone(&daemon);
            async move {
                let reply = Tool::Turn(TurnEvent::Reply {
                    text: "The next reply.".to_string(),
                    listen_after: false,
                });
                run(&daemon, reply, &call(), &CancellationToken::new()).await
            }
        });
        tokio::time::sleep(TICK * 3).await;
        assert!(!reading.is_finished(), "it waits for the answer");
        assert!(!is_speaking(&daemon, &mine.who), "unseen by `status`");

        // The answer's take starts, is transcribed, and ends.
        let (answer, _cancelled) = daemon.recording.reserve().expect("free");
        let _stop = answer.start().expect("not cancelled");
        answer.capture_ended();
        tokio::time::sleep(TICK * 3).await;
        assert!(!reading.is_finished(), "nor while it is transcribed");
        drop(answer);

        let outcome = tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .expect("it goes on once the answer is recorded")
            .expect("the call runs to its end");
        // There is no model to speak with: it tried.
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
    }

    /// Only a reply to a prompt the user sent is read aloud. A turn the
    /// assistant starts itself, as for a background task's end, comes with
    /// no prompt: its reply is not read, though the turn before was spoken.
    /// A prompt said again before each model call, as agy's hook says it,
    /// is still its spoken turn's.
    #[tokio::test]
    async fn a_reply_with_no_prompt_before_it_is_not_read() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let prompt = |again| {
            Tool::Turn(TurnEvent::Prompt {
                text: "Run the tests.".to_string(),
                spoken: Some(true),
                heard: None,
                again,
            })
        };
        let reply = |text: &str| {
            Tool::Turn(TurnEvent::Reply {
                text: text.to_string(),
                listen_after: false,
            })
        };
        // The test daemon has no model to read with: a reply it tries to read
        // fails, and one it does not read answers so.
        let not_read = Some(Ok(r#"{"read":false}"#.to_string()));

        run(&daemon, prompt(false), &call(), &cancel).await;
        let read = run(&daemon, reply("The tests pass."), &call(), &cancel).await;
        assert!(matches!(read, Some(Err(_))), "{read:?}");
        let unprompted = run(&daemon, reply("No response requested."), &call(), &cancel).await;
        assert_eq!(unprompted, not_read);
        assert_eq!(
            daemon.assistants.sessions.reply(&call().who, 0).as_deref(),
            Ok("No response requested."),
            "it is kept to read again"
        );

        run(&daemon, prompt(false), &call(), &cancel).await;
        run(&daemon, prompt(true), &call(), &cancel).await;
        let read = run(&daemon, reply("They pass again."), &call(), &cancel).await;
        assert!(matches!(read, Some(Err(_))), "{read:?}");
        let unprompted = run(&daemon, reply("No response requested."), &call(), &cancel).await;
        assert_eq!(unprompted, not_read);
    }

    /// A question whose `listen` was cancelled while it waited for the model
    /// is called off then, not left to play once the model is in.
    #[tokio::test]
    async fn a_cancelled_question_is_called_off_before_it_plays() {
        let daemon = test_daemon().await;
        let asking = tokio::spawn(std::future::pending::<SpeechResponse>());
        let task = asking.abort_handle();
        call_off(&daemon, asking).await;
        assert!(task.is_finished(), "the question's task is called off");
    }

    /// With announcing off, `announce` says nothing and says why.
    #[tokio::test]
    async fn announce_says_nothing_when_announcing_is_off() {
        let daemon = Arc::new(test_daemon().await);
        let quiet = CallContext {
            announces: false,
            ..call()
        };
        let outcome = run(
            &daemon,
            Tool::Announce {
                text: "Claude needs your permission.".to_string(),
            },
            &quiet,
            &CancellationToken::new(),
        )
        .await;
        let Some(Ok(text)) = outcome else {
            panic!("expected an answer, got {outcome:?}");
        };
        assert!(text.contains("turned announcing off"), "{text}");
        assert!(daemon.tts.speech.current().is_none());
    }

    /// Muted, the model's own speech says nothing and asks for writing, a
    /// question is refused, the reply is not read, and announcing is quiet;
    /// what the user asked for still plays, and status says so.
    #[tokio::test]
    async fn a_muted_session_says_nothing_of_its_own() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let muted = CallContext {
            muted: true,
            ..call()
        };
        let speak = run(
            &daemon,
            Tool::Speak {
                text: "Done.".to_string(),
                asked: false,
            },
            &muted,
            &cancel,
        )
        .await;
        assert_eq!(speak, Some(Ok(NOT_SAID_MUTED.to_string())));
        let ask = run(
            &daemon,
            Tool::Listen {
                question: Some("Which one?".to_string()),
                context: None,
                asked: false,
            },
            &muted,
            &cancel,
        )
        .await;
        assert_eq!(ask, Some(Err(NOT_ASKED_MUTED.to_string())));
        let announce = run(
            &daemon,
            Tool::Announce {
                text: "Claude needs your permission.".to_string(),
            },
            &muted,
            &cancel,
        )
        .await;
        assert_eq!(announce, Some(Ok(NOT_SAID_MUTED.to_string())));
        assert!(daemon.tts.speech.current().is_none());

        let prompt = Tool::Turn(TurnEvent::Prompt {
            text: "Read me the plan.".to_string(),
            spoken: Some(true),
            heard: None,
            again: false,
        });
        let Some(Ok(told)) = run(&daemon, prompt, &muted, &cancel).await else {
            panic!("an answer");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&told).expect("JSON"),
            serde_json::json!({ "spoken": true, "muted": true })
        );
        let reply = Tool::Turn(TurnEvent::Reply {
            text: "Here it is.".to_string(),
            listen_after: false,
        });
        let Some(Ok(read)) = run(&daemon, reply, &muted, &cancel).await else {
            panic!("an answer");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&read).expect("JSON"),
            serde_json::json!({ "read": false, "muted": true })
        );
        let Some(Ok(status)) = run(&daemon, Tool::Status, &muted, &cancel).await else {
            panic!("an answer");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&status).expect("JSON")["muted"],
            true
        );
    }

    /// A plugin takes its session's messages once, and says how each went;
    /// a folder's plugin takes those of every session of its key there.
    #[tokio::test]
    async fn a_plugin_takes_its_messages_and_says_how_they_went() {
        use crate::assistants::outbox::Asking;
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let mut events = daemon.events.subscribe(Topic::Assistants);
        let to = Who {
            named: Named {
                id: Some("s1".into()),
                folder: Some("/p".into()),
                ..Named::default()
            },
            ..call().who
        };
        let id = daemon
            .assistants
            .outbox
            .queue(
                &to,
                AssistantId::ClaudeCode,
                Some("/p".into()),
                "Run it.".into(),
                true,
            )
            .expect("queued");
        let own = CallContext {
            who: to.clone(),
            ..call()
        };
        let inbox = Tool::Session(SessionEvent::Inbox {
            all_in_folder: false,
            wait: false,
            dictations: false,
        });
        let Some(Ok(taken)) = run(&daemon, inbox, &own, &cancel).await else {
            panic!("an answer");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&taken).expect("JSON"),
            serde_json::json!({ "messages": [
                { "id": id, "session": "s1", "text": "Run it.", "spoken": true }
            ] })
        );
        assert!(
            daemon
                .assistants
                .outbox
                .take(&Asking::Session(to.clone()), false)
                .is_empty(),
            "handed out once"
        );
        let delivered = Tool::Session(SessionEvent::Delivered {
            message: id.clone(),
            sent: true,
        });
        assert_eq!(
            run(&daemon, delivered, &own, &cancel).await,
            Some(Ok("Noted.".to_string()))
        );
        let (_, said) = events.recv_json_str().await.expect("an event");
        let said: serde_json::Value = serde_json::from_str(&said).expect("JSON");
        assert_eq!(said["event"], "message_state");
        assert_eq!(said["id"], id.as_str());
        assert_eq!(said["state"], "delivered");

        // Another session in the folder, taken by the folder's plugin, which
        // names no session.
        let other = Who {
            named: Named {
                id: Some("s2".into()),
                ..Named::default()
            },
            ..to.clone()
        };
        daemon
            .assistants
            .outbox
            .queue(
                &other,
                AssistantId::OpenCode,
                Some("/p".into()),
                "Lint.".into(),
                false,
            )
            .expect("queued");
        let folder = CallContext {
            who: Who {
                named: Named {
                    folder: Some("/p".into()),
                    ..Named::default()
                },
                ..call().who
            },
            ..call()
        };
        let inbox = Tool::Session(SessionEvent::Inbox {
            all_in_folder: true,
            wait: false,
            dictations: false,
        });
        let Some(Ok(taken)) = run(&daemon, inbox, &folder, &cancel).await else {
            panic!("an answer");
        };
        let taken: serde_json::Value = serde_json::from_str(&taken).expect("JSON");
        assert_eq!(taken["messages"][0]["session"], "s2");
        assert!(
            daemon
                .assistants
                .outbox
                .accepts(&other, Some("/p"), std::time::Instant::now())
        );
    }

    /// A plugin that waits for its messages is answered as soon as a
    /// dictation its session claimed is queued, which it is handed with
    /// whether to send it by itself; a plugin that asks for no dictations is
    /// not handed it. Its `delivered` goes to whoever queued it, and no
    /// `message_state` goes out.
    #[tokio::test(start_paused = true)]
    async fn a_waiting_plugin_is_handed_its_sessions_dictation_at_once() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let mut events = daemon.events.subscribe(Topic::Assistants);
        let to = Who {
            named: Named {
                id: Some("s1".into()),
                ..Named::default()
            },
            ..call().who
        };
        let own = CallContext {
            who: to.clone(),
            autosends: false,
            ..call()
        };
        let old = Tool::Session(SessionEvent::Inbox {
            all_in_folder: false,
            wait: false,
            dictations: false,
        });
        let outbox = &daemon.assistants.outbox;
        let (id, _) = outbox
            .queue_dictation(&to, AssistantId::ClaudeCode, None, "Fix the tests.".into())
            .expect("queued");
        assert_eq!(
            run(&daemon, old, &own, &cancel).await,
            Some(Ok(r#"{"messages":[]}"#.to_string())),
            "an older plugin is not handed it"
        );
        assert!(outbox.withdraw(&id).is_some());

        let waiting = || {
            Tool::Session(SessionEvent::Inbox {
                all_in_folder: false,
                wait: true,
                dictations: true,
            })
        };
        let started = tokio::time::Instant::now();
        let (answer, (id, told)) = tokio::join!(run(&daemon, waiting(), &own, &cancel), async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            outbox
                .queue_dictation(&to, AssistantId::ClaudeCode, None, "Fix the tests.".into())
                .expect("queued")
        });
        assert_eq!(started.elapsed(), Duration::from_millis(5), "at once");
        let Some(Ok(taken)) = answer else {
            panic!("an answer");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&taken).expect("JSON"),
            serde_json::json!({
                "messages": [{
                    "id": id, "session": "s1", "text": "Fix the tests.", "spoken": true,
                    "dictation": true, "autosend": false,
                }],
                "waited": true,
            })
        );
        let delivered = Tool::Session(SessionEvent::Delivered {
            message: id,
            sent: true,
        });
        assert_eq!(
            run(&daemon, delivered, &own, &cancel).await,
            Some(Ok("Noted.".to_string()))
        );
        assert_eq!(told.await, Ok(crate::assistants::outbox::Outcome::Sent));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), events.recv_json_str())
                .await
                .is_err(),
            "no message_state"
        );

        // With none, the wait ends with none, and a cancelled one answers
        // nothing.
        let Some(Ok(none)) = run(&daemon, waiting(), &own, &cancel).await else {
            panic!("an answer");
        };
        assert_eq!(none, r#"{"messages":[],"waited":true}"#);
        cancel.cancel();
        assert_eq!(run(&daemon, waiting(), &own, &cancel).await, None);
    }

    /// A session opens and closes on its plugin's word.
    #[tokio::test]
    async fn a_session_opens_and_closes() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        run(
            &daemon,
            Tool::Session(SessionEvent::Start),
            &call(),
            &cancel,
        )
        .await;
        assert_eq!(daemon.assistants.sessions.list().len(), 1);
        run(&daemon, Tool::Session(SessionEvent::End), &call(), &cancel).await;
        assert!(daemon.assistants.sessions.list().is_empty());
        run(&daemon, Tool::Session(SessionEvent::Seen), &call(), &cancel).await;
        assert_eq!(daemon.assistants.sessions.list().len(), 1);
    }

    /// A turn keeps where the text to speech model stood when its reply's
    /// speech was asked for, and none when the reply was not read.
    #[test]
    fn a_turn_keeps_the_speech_models_state_when_its_reply_is_read() {
        let turn = || Turn {
            at: "2026-12-07T09:42:10.000Z".into(),
            session: Some("s1".into()),
            spoken: true,
            answer_ms: Some(1_000),
        };
        let times = SpeechTimes {
            first_audio_ms: Some(3_900),
            played_ms: Some(2_000),
        };
        let Exchange::Turn {
            read_aloud,
            reply_first_audio_ms,
            reply_model,
            ..
        } = turn().exchange(Some((times, Some(ModelState::Idle))))
        else {
            panic!("a turn");
        };
        assert!(read_aloud);
        assert_eq!(reply_first_audio_ms, Some(3_900));
        assert_eq!(reply_model, Some(ModelState::Idle));
        let Exchange::Turn {
            read_aloud,
            reply_model,
            ..
        } = turn().exchange(None)
        else {
            panic!("a turn");
        };
        assert!(!read_aloud);
        assert_eq!(reply_model, None);
    }

    /// An assistant's turn is timed from its prompt to its reply, once: the
    /// prompt said again before each model call keeps its time, and a reply
    /// with nothing before it is not a turn. A typed turn's reply is not
    /// read. Its words are not kept, and a call no assistant made is not
    /// timed.
    #[tokio::test]
    async fn a_turn_is_timed_from_its_prompt_to_its_reply() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let codex = CallContext {
            assistant: Some(AssistantId::Codex),
            who: Who {
                named: Named {
                    id: Some("s1".into()),
                    ..Named::default()
                },
                ..call().who
            },
            ..call()
        };
        let prompt = |again| {
            Tool::Turn(TurnEvent::Prompt {
                text: "Rename the secret files.".to_string(),
                spoken: Some(false),
                heard: None,
                again,
            })
        };
        let reply = || {
            Tool::Turn(TurnEvent::Reply {
                text: "Renamed the secret files.".to_string(),
                listen_after: false,
            })
        };
        run(&daemon, prompt(false), &codex, &cancel).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        run(&daemon, prompt(true), &codex, &cancel).await;
        run(&daemon, reply(), &codex, &cancel).await;
        // Said again, as a turn that ended before the model ran says it.
        run(&daemon, reply(), &codex, &cancel).await;
        // The user's own client.
        run(&daemon, prompt(false), &call(), &cancel).await;
        run(&daemon, reply(), &call(), &cancel).await;

        let kept = daemon.assistants.timings.kept(AssistantId::Codex).await;
        assert_eq!(kept.len(), 1, "{kept:?}");
        let Exchange::Turn {
            session,
            spoken,
            answer_ms,
            read_aloud,
            reply_first_audio_ms,
            ..
        } = &kept[0]
        else {
            panic!("a turn: {kept:?}");
        };
        assert_eq!(session.as_deref(), Some("s1"));
        assert!(!spoken);
        assert!(answer_ms.is_some_and(|ms| ms >= 30), "{answer_ms:?}");
        assert!(!read_aloud);
        assert_eq!(*reply_first_audio_ms, None);
        assert!(!format!("{kept:?}").contains("secret"));
        for other in [AssistantId::ClaudeCode, AssistantId::OpenCode] {
            assert!(daemon.assistants.timings.kept(other).await.is_empty());
        }
    }

    /// A typed turn refuses speaking and listening; a spoken one, or one no
    /// plugin has said anything of, does not. A prompt holding the user's
    /// dictation is spoken.
    #[tokio::test]
    async fn a_typed_turn_is_answered_in_writing() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let prompt = |text: &str, spoken| {
            Tool::Turn(TurnEvent::Prompt {
                text: text.to_string(),
                spoken,
                heard: None,
                again: false,
            })
        };
        let typed = run(&daemon, prompt("Hi.", Some(false)), &call(), &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&typed).unwrap(),
            serde_json::json!({ "spoken": false, "note": null })
        );
        let refused = run(
            &daemon,
            Tool::Speak {
                text: "Hello.".to_string(),
                asked: false,
            },
            &call(),
            &cancel,
        )
        .await;
        assert_eq!(refused, Some(Err(NOT_SPOKEN_TO.to_string())));

        daemon.assistants.dictation.remember("Open the notes", None);
        let spoken = run(&daemon, prompt("open the notes.", None), &call(), &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&spoken).unwrap(),
            serde_json::json!({ "spoken": true, "note": SPOKEN_NOTE })
        );
        assert_eq!(daemon.assistants.sessions.spoken(&call().who), Some(true));
        // Said again before each model call, it stays spoken, and the note
        // is added once.
        let said_again = Tool::Turn(TurnEvent::Prompt {
            text: "open the notes.".to_string(),
            spoken: None,
            heard: None,
            again: true,
        });
        let again = run(&daemon, said_again, &call(), &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&again).unwrap(),
            serde_json::json!({ "spoken": true, "note": null })
        );
        // The same words in a new turn are a new turn: typed, they are
        // answered in writing.
        let retyped = run(&daemon, prompt("open the notes.", None), &call(), &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&retyped).unwrap(),
            serde_json::json!({ "spoken": false, "note": null })
        );

        // What Talk put in the box is spoken, touched up by hand too; a
        // prompt typed in its place is not.
        let with_talk = |text: &str| {
            Tool::Turn(TurnEvent::Prompt {
                text: text.to_string(),
                spoken: None,
                heard: Some("Rename the super boys folder".to_string()),
                again: false,
            })
        };
        for (text, spoken) in [
            ("Rename the super voice folder", true),
            ("What does this function do?", false),
        ] {
            let answer = run(&daemon, with_talk(text), &call(), &cancel)
                .await
                .unwrap()
                .unwrap();
            let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(answer["spoken"], spoken, "{text}");
        }
    }

    /// A draft that holds what the user just dictated is said to, once: the
    /// match uses the dictation up. A draft changes no turn.
    #[tokio::test]
    async fn a_draft_holding_the_dictation_is_said_to_once() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let draft = async |text: &str| -> serde_json::Value {
            let tool = Tool::Turn(TurnEvent::Draft {
                text: text.to_string(),
            });
            let answer = run(&daemon, tool, &call(), &cancel).await.unwrap().unwrap();
            serde_json::from_str(&answer).unwrap()
        };
        assert_eq!(
            draft("Please open the notes.").await,
            serde_json::json!({ "dictated": false })
        );
        daemon.assistants.dictation.remember("Open the notes", None);
        assert_eq!(draft("Please open the notes.").await["dictated"], true);
        assert_eq!(draft("Please open the notes.").await["dictated"], false);
        assert_eq!(daemon.assistants.sessions.spoken(&call().who), None);
    }

    /// A `listen` answer that is only a repeat phrase asks the question
    /// again and listens again, up to three times; the model sees only the
    /// answer.
    #[tokio::test]
    async fn listen_asks_again_when_the_user_says_repeat() {
        let repeats = ["repeat", "say that again"].map(String::from);
        let run = async |question: Option<&str>, heard: &[&str]| {
            let mut asked = 0;
            let mut takes = heard.iter();
            let answer = answer_to(
                question,
                &repeats,
                |_| {
                    asked += 1;
                    std::future::ready(Some(Ok(())))
                },
                || std::future::ready(takes.next().map(|text| Ok((*text).to_string()))),
            )
            .await;
            (answer, asked)
        };

        let (answer, asked) = run(Some("Ship it?"), &["Say that again?", "Yes."]).await;
        assert_eq!(answer, Some(Ok("Yes.".to_string())));
        assert_eq!(asked, 2);

        // A sentence that only holds the word is an answer.
        let (answer, asked) = run(Some("Which test?"), &["Repeat the test."]).await;
        assert_eq!(answer, Some(Ok("Repeat the test.".to_string())));
        assert_eq!(asked, 1);

        // Three times at most: the fourth goes to the model.
        let (answer, asked) = run(Some("Ship it?"), &["repeat"; 5]).await;
        assert_eq!(answer, Some(Ok("repeat".to_string())));
        assert_eq!(asked, 4);

        // With no question there is nothing to say again.
        let (answer, asked) = run(None, &["repeat", "Yes."]).await;
        assert_eq!(answer, Some(Ok("repeat".to_string())));
        assert_eq!(asked, 0);

        // Cancelled while it listens again: nothing.
        let (answer, _) = run(Some("Ship it?"), &["repeat"]).await;
        assert_eq!(answer, None);
    }

    /// A prompt said aloud that is only a repeat phrase reads the last reply
    /// again, as `/read` does, and never reaches the assistant; typed, or
    /// with more words, it is a prompt. A plugin that cannot drop the prompt
    /// gets it as one.
    #[tokio::test]
    async fn a_spoken_repeat_reads_the_last_reply_again() {
        let daemon = Arc::new(test_daemon().await);
        daemon.config.write().await.primary_language = Some("en".into());
        let cancel = CancellationToken::new();
        let ask = async |text: &str, spoken: bool, call: &CallContext| {
            let prompt = Tool::Turn(TurnEvent::Prompt {
                text: text.to_string(),
                spoken: Some(spoken),
                heard: None,
                again: false,
            });
            let answer = run(&daemon, prompt, call, &cancel).await.unwrap().unwrap();
            serde_json::from_str::<serde_json::Value>(&answer).unwrap()
        };

        assert_eq!(
            ask("Say that again.", true, &call()).await,
            serde_json::json!({
                "spoken": false,
                "answered": "There is no reply to read yet.",
                "failed": true,
            })
        );
        assert_eq!(daemon.assistants.sessions.spoken(&call().who), Some(false));
        assert_eq!(
            ask("Repeat", false, &call()).await,
            serde_json::json!({ "spoken": false, "note": null })
        );
        assert_eq!(ask("Repeat the test.", true, &call()).await["spoken"], true);
        let keeps_it = CallContext {
            drops_answered: false,
            ..call()
        };
        assert_eq!(ask("Come again?", true, &keeps_it).await["spoken"], true);

        let codex = CallContext {
            hook: Some(Hook::Codex),
            ..call()
        };
        assert_eq!(ask("repeat", true, &codex).await["decision"], "block");
    }

    /// A dictation of only a repeat phrase in the prompt box reads the last
    /// reply again, and says so, for the plugin to clear the box.
    #[tokio::test]
    async fn a_dictated_repeat_in_the_box_reads_the_last_reply_again() {
        let daemon = Arc::new(test_daemon().await);
        daemon.config.write().await.primary_language = Some("en".into());
        let cancel = CancellationToken::new();
        let draft = async |text: &str| -> serde_json::Value {
            let tool = Tool::Turn(TurnEvent::Draft {
                text: text.to_string(),
            });
            let answer = run(&daemon, tool, &call(), &cancel).await.unwrap().unwrap();
            serde_json::from_str(&answer).unwrap()
        };
        daemon.assistants.dictation.remember("Repeat.", None);
        assert_eq!(
            draft("Repeat.").await,
            serde_json::json!({
                "dictated": true,
                "answered": "There is no reply to read yet.",
                "failed": true,
            })
        );
        // Not dictated: the user typed it, and it waits for their Enter.
        assert_eq!(
            draft("Repeat.").await,
            serde_json::json!({ "dictated": false })
        );
        daemon
            .assistants
            .dictation
            .remember("Repeat the test", None);
        assert_eq!(
            draft("Repeat the test").await,
            serde_json::json!({ "dictated": true })
        );
        assert_eq!(daemon.assistants.sessions.spoken(&call().who), None);
    }

    /// A dictation started while the user was in a session is meant for it:
    /// another session's draft holding its words is not told it was
    /// dictated, so it does not send them by itself.
    #[tokio::test]
    async fn a_draft_in_another_session_is_not_the_dictations() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let other = CallContext {
            who: Who {
                named: Named {
                    id: Some("other".into()),
                    ..Named::default()
                },
                ..call().who
            },
            ..call()
        };
        let draft = async |call: &CallContext| -> serde_json::Value {
            let tool = Tool::Turn(TurnEvent::Draft {
                text: "Please open the notes.".to_string(),
            });
            let answer = run(&daemon, tool, call, &cancel).await.unwrap().unwrap();
            serde_json::from_str(&answer).unwrap()
        };
        daemon
            .assistants
            .dictation
            .remember("Open the notes", Some(call().who));
        assert_eq!(draft(&other).await["dictated"], false);
        assert_eq!(draft(&call()).await["dictated"], true);
    }

    /// A dictation is the session's that sends it. The user typed in a
    /// Claude Code session, then went on to Codex and dictated there: the
    /// take was meant for Claude Code's session, and Codex's prompt holding
    /// it is spoken all the same. The Claude Code session's own draft still
    /// sends a dictation meant for it by itself.
    #[tokio::test]
    async fn a_dictation_is_the_sessions_that_sends_it() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let claude = CallContext {
            who: Who {
                caller: Caller::Key("cc".to_string()),
                named: Named {
                    id: Some("cc-1".into()),
                    ..Named::default()
                },
                connection: None,
            },
            assistant: Some(AssistantId::ClaudeCode),
            ..call()
        };
        let codex = CallContext {
            who: Who {
                caller: Caller::Key("codex".to_string()),
                named: Named {
                    id: Some("codex-1".into()),
                    ..Named::default()
                },
                connection: None,
            },
            assistant: Some(AssistantId::Codex),
            hook: Some(Hook::Codex),
            ..call()
        };
        let focus = Tool::Session(SessionEvent::Focus { terms: Vec::new() });
        run(&daemon, focus, &claude, &cancel).await;
        // As a take started now is meant for the session that holds the
        // focus.
        let meant_for = daemon
            .assistants
            .focus
            .current(std::time::Instant::now())
            .map(|claim| claim.who);
        assert!(
            meant_for
                .as_ref()
                .is_some_and(|who| who.is_same_session(&claude.who))
        );
        let dictate = || {
            daemon
                .assistants
                .dictation
                .remember("Open the release notes", meant_for.clone());
        };

        dictate();
        let sent = Tool::Turn(TurnEvent::Prompt {
            text: "Open the release notes.".to_string(),
            spoken: None,
            heard: None,
            again: false,
        });
        let answer = run(&daemon, sent, &codex, &cancel).await.unwrap().unwrap();
        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            answer["hookSpecificOutput"]["additionalContext"], CODEX_SPOKEN_NOTE,
            "{answer}"
        );
        assert_eq!(daemon.assistants.sessions.spoken(&codex.who), Some(true));

        // Dictated into Claude Code's box, its draft sends it by itself.
        dictate();
        let draft = Tool::Turn(TurnEvent::Draft {
            text: "Open the release notes.".to_string(),
        });
        let answer = run(&daemon, draft, &claude, &cancel)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&answer).unwrap(),
            serde_json::json!({ "dictated": true })
        );
    }

    /// In a turn the user did not speak, `context` answers not to repeat a
    /// reply already written. In a spoken one it does not: only what the
    /// model writes after the call is read aloud.
    #[tokio::test]
    async fn context_says_to_write_a_typed_turns_reply_once() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let claude = CallContext {
            assistant: Some(AssistantId::ClaudeCode),
            ..call()
        };
        let keep = || Tool::Context {
            context: None,
            no_answer_needed: false,
        };
        let sessions = &daemon.assistants.sessions;
        sessions.set_spoken(&claude.who, false);
        assert_eq!(
            run(&daemon, keep(), &claude, &cancel).await,
            Some(Ok(format!("Kept.{WRITE_ONCE}")))
        );
        sessions.set_spoken(&claude.who, true);
        assert_eq!(
            run(&daemon, keep(), &claude, &cancel).await,
            Some(Ok("Kept.".to_string()))
        );
    }

    /// The model's `context` is kept for its session, and Talk's take there
    /// is heard with it, the session's name and the assistant's, and Talk's
    /// own terms. With the conversation's context off, nothing is kept.
    #[tokio::test]
    async fn talk_is_heard_with_all_the_session_brings() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let claude = CallContext {
            who: Who {
                named: Named {
                    id: Some("s1".into()),
                    name: Some("Fix the GPUI sidebar".into()),
                    ..Named::default()
                },
                ..call().who
            },
            assistant: Some(AssistantId::ClaudeCode),
            ..call()
        };
        let kept = Tool::Context {
            context: Some(ExtraContext {
                prompt: "The sidebar's headings.".to_string(),
                vocabulary: vec!["gpui-kit".to_string()],
            }),
            no_answer_needed: false,
        };
        assert_eq!(
            run(&daemon, kept, &claude, &cancel).await,
            Some(Ok(format!("Kept.{WRITE_ONCE}")))
        );
        let talk = Some(ExtraContext {
            prompt: String::new(),
            vocabulary: vec!["Sidebar".to_string(), "gpui".to_string()],
        });
        let heard = talk_context(&daemon, &claude, talk).expect("a context");
        assert_eq!(heard.prompt, "The sidebar's headings.");
        assert_eq!(
            heard.vocabulary,
            ["gpui-kit", "GPUI", "Claude Code", "Sidebar"]
        );

        let off = CallContext {
            uses_context: false,
            who: claude.who.clone(),
            ..claude
        };
        let kept = Tool::Context {
            context: Some(ExtraContext {
                prompt: "Anything.".to_string(),
                vocabulary: Vec::new(),
            }),
            no_answer_needed: false,
        };
        let answer = run(&daemon, kept, &off, &cancel).await;
        assert!(
            matches!(&answer, Some(Ok(text)) if text.starts_with("Not kept")),
            "{answer:?}"
        );
        assert_eq!(daemon.assistants.sessions.context(&off.who), None);

        // OpenCode's Talk is heard with all its session brings too.
        let opencode = CallContext {
            assistant: Some(AssistantId::OpenCode),
            who: Who {
                caller: Caller::Key("oc".to_string()),
                ..off.who.clone()
            },
            ..call()
        };
        let kept = Tool::Context {
            context: Some(ExtraContext {
                prompt: String::new(),
                vocabulary: vec!["gpui-kit".to_string()],
            }),
            no_answer_needed: false,
        };
        run(&daemon, kept, &opencode, &cancel).await;
        let heard = talk_context(&daemon, &opencode, None).expect("a context");
        assert_eq!(heard.vocabulary, ["gpui-kit", "GPUI", "OpenCode"]);
    }

    /// A key made by hand has no session: its model's `context` is the
    /// key's, and its `listen` is heard with what the call brings, then
    /// with it. Another key's is not.
    #[tokio::test]
    async fn a_key_made_by_hand_listens_with_its_context() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let kept = Tool::Context {
            context: Some(ExtraContext {
                prompt: "The release.".to_string(),
                vocabulary: vec!["GPUI".to_string(), "Deepgram".to_string()],
            }),
            no_answer_needed: false,
        };
        assert_eq!(
            run(&daemon, kept, &call(), &cancel).await,
            Some(Ok(format!("Kept.{WRITE_ONCE}")))
        );
        assert_eq!(daemon.assistants.sessions.context(&call().who), None);

        let own = Some(ExtraContext {
            prompt: "Which branch?".to_string(),
            vocabulary: vec!["gpui".to_string(), "main".to_string()],
        });
        let heard = heard_with(&daemon, &call(), own.clone(), false).expect("a context");
        assert_eq!(heard.prompt, "Which branch?\nThe release.");
        assert_eq!(heard.vocabulary, ["gpui", "main", "Deepgram"]);

        let other = CallContext {
            who: Who {
                caller: Caller::Key("other".to_string()),
                ..call().who
            },
            ..call()
        };
        assert_eq!(heard_with(&daemon, &other, own.clone(), false), own);
    }

    /// The model says, with `context`, that its reply needs no answer: the
    /// reply's answer says so, for the plugin to leave the microphone
    /// closed after it. That turn only: the next prompt clears it.
    #[tokio::test]
    async fn a_reply_that_needs_no_answer_says_so_for_its_turn() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let claude = CallContext {
            assistant: Some(AssistantId::ClaudeCode),
            ..call()
        };
        let prompt = |text: &str| {
            Tool::Turn(TurnEvent::Prompt {
                text: text.to_string(),
                spoken: Some(false),
                heard: None,
                again: false,
            })
        };
        let reply = async || -> serde_json::Value {
            let tool = Tool::Turn(TurnEvent::Reply {
                text: "Done.".to_string(),
                listen_after: false,
            });
            let answer = run(&daemon, tool, &claude, &cancel).await.unwrap().unwrap();
            serde_json::from_str(&answer).unwrap()
        };
        let context = |no_answer_needed| Tool::Context {
            context: None,
            no_answer_needed,
        };

        run(&daemon, prompt("Fix the build."), &claude, &cancel).await;
        assert_eq!(reply().await, serde_json::json!({ "read": false }));
        run(&daemon, prompt("Fix the docs."), &claude, &cancel).await;
        run(&daemon, context(true), &claude, &cancel).await;
        assert_eq!(
            reply().await,
            serde_json::json!({ "read": false, "no_answer_needed": true })
        );
        // The next turn's reply may need an answer again.
        run(&daemon, prompt("And the tests?"), &claude, &cancel).await;
        assert_eq!(reply().await, serde_json::json!({ "read": false }));
        // With the conversation's context off, it still counts.
        let off = CallContext {
            uses_context: false,
            ..claude
        };
        run(&daemon, context(true), &off, &cancel).await;
        assert!(daemon.assistants.sessions.no_answer_needed(&off.who));
    }

    /// A focus claim makes the session the one the user is in, until its
    /// session ends.
    #[tokio::test]
    async fn a_focus_claim_names_the_session_the_user_is_in() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let focus = Tool::Session(SessionEvent::Focus {
            terms: vec!["agyCli".to_string()],
        });
        assert_eq!(
            run(&daemon, focus, &call(), &cancel).await,
            Some(Ok("Focused.".to_string()))
        );
        let claim = daemon
            .assistants
            .focus
            .current(std::time::Instant::now())
            .expect("a claim");
        assert!(claim.who.is_same_session(&call().who));
        assert_eq!(claim.terms, ["agyCli"]);
        run(&daemon, Tool::Session(SessionEvent::End), &call(), &cancel).await;
        assert_eq!(
            daemon.assistants.focus.current(std::time::Instant::now()),
            None
        );
    }

    /// A Codex hook reads the answer as its own output: the context beside a
    /// spoken prompt, and nothing else.
    #[tokio::test]
    async fn a_hook_gets_its_own_output() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let hook = CallContext {
            hook: Some(Hook::Codex),
            ..call()
        };
        let prompt = |spoken| {
            Tool::Turn(TurnEvent::Prompt {
                text: "Hi.".to_string(),
                spoken: Some(spoken),
                heard: None,
                again: false,
            })
        };
        let spoken = run(&daemon, prompt(true), &hook, &cancel)
            .await
            .unwrap()
            .unwrap();
        let output: serde_json::Value = serde_json::from_str(&spoken).unwrap();
        assert_eq!(
            output["hookSpecificOutput"]["hookEventName"],
            "UserPromptSubmit"
        );
        assert_eq!(
            output["hookSpecificOutput"]["additionalContext"],
            SPOKEN_NOTE
        );
        assert_eq!(
            run(&daemon, prompt(false), &hook, &cancel).await,
            Some(Ok(String::new()))
        );
        // A typed turn's reply is not read, and the hook hears nothing.
        let reply = Tool::Turn(TurnEvent::Reply {
            text: "Done.".to_string(),
            listen_after: false,
        });
        assert_eq!(
            run(&daemon, reply, &hook, &cancel).await,
            Some(Ok(String::new()))
        );
        let seen = Tool::Session(SessionEvent::Seen);
        assert_eq!(
            run(&daemon, seen, &hook, &cancel).await,
            Some(Ok(String::new()))
        );
    }

    /// `/read`, or `$read`, alone or with one digit; anything else after it
    /// is unclear, and a prompt that only starts with the word is not one.
    #[test]
    fn read_asks_for_a_reply_by_how_far_back_it_is() {
        assert_eq!(read_request(" /read "), Some(ReadRequest::Last));
        assert_eq!(read_request("$read"), Some(ReadRequest::Last));
        assert_eq!(read_request("/read 0"), Some(ReadRequest::Back(0)));
        assert_eq!(read_request("$read  9\n"), Some(ReadRequest::Back(9)));
        assert_eq!(
            read_request("$super-voice:read 2"),
            Some(ReadRequest::Back(2))
        );
        assert_eq!(read_request("/super-voice:read"), Some(ReadRequest::Last));
        assert_eq!(read_request("/read 10"), Some(ReadRequest::Unclear));
        assert_eq!(read_request("/read +1"), Some(ReadRequest::Unclear));
        assert_eq!(read_request("/read the notes"), Some(ReadRequest::Unclear));
        assert_eq!(read_request("/readme"), None);
        assert_eq!(read_request("read 1"), None);
        assert_eq!(read_request("Please /read 1"), None);
    }

    /// A `/read` prompt is answered by Super Voice, as a typed turn the
    /// assistant never sees: Codex's hook blocks it with the answer.
    #[tokio::test]
    async fn a_read_prompt_is_answered_without_the_assistant() {
        let daemon = Arc::new(test_daemon().await);
        let cancel = CancellationToken::new();
        let codex = CallContext {
            hook: Some(Hook::Codex),
            ..call()
        };
        let ask = async |text: &str, call: &CallContext| {
            let prompt = Tool::Turn(TurnEvent::Prompt {
                text: text.to_string(),
                spoken: None,
                heard: None,
                again: false,
            });
            let answer = run(&daemon, prompt, call, &cancel).await.unwrap().unwrap();
            serde_json::from_str::<serde_json::Value>(&answer).unwrap()
        };
        let answered =
            |said: &str| serde_json::json!({ "spoken": false, "answered": said, "failed": true });

        assert_eq!(
            ask("/read", &call()).await,
            answered("There is no reply to read yet.")
        );
        for text in ["First.", "Second."] {
            let reply = Tool::Turn(TurnEvent::Reply {
                text: text.to_string(),
                listen_after: false,
            });
            run(&daemon, reply, &call(), &cancel).await;
        }
        assert_eq!(
            ask("/read 5", &call()).await,
            answered("There are 2 replies to read: 0 to 1.")
        );
        assert_eq!(ask("/read x", &call()).await, answered(READ_USAGE));
        // The test daemon has no model to read it with.
        let unread = ask("/read 1", &call()).await;
        assert!(
            unread["answered"]
                .as_str()
                .is_some_and(|said| said.contains("no text to speech model")),
            "{unread}"
        );
        assert_eq!(unread["failed"], true);
        assert_eq!(daemon.assistants.sessions.spoken(&call().who), Some(false));

        assert_eq!(
            ask("$read 9", &codex).await,
            serde_json::json!({
                "decision": "block",
                "reason": "There are 2 replies to read: 0 to 1.",
            })
        );
        // A prompt that only starts like it goes to the assistant.
        assert_eq!(
            ask("/readme is out of date", &call()).await,
            serde_json::json!({ "spoken": false, "note": null })
        );
    }

    /// A plugin learns whether `/read` did what was asked, or what kept it
    /// from it; Codex, which shows the reason either way, is not told.
    #[test]
    fn a_read_answer_says_whether_it_failed() {
        let answer = |hook, outcome| {
            serde_json::from_str::<serde_json::Value>(&read_answer(hook, outcome)).unwrap()
        };
        assert_eq!(
            answer(None, Ok("Stopped reading.".to_string())),
            serde_json::json!({ "spoken": false, "answered": "Stopped reading.", "failed": false })
        );
        assert_eq!(answer(None, Err(READ_USAGE.to_string()))["failed"], true);
        assert_eq!(
            answer(Some(Hook::Codex), Ok("Reading reply 2 aloud.".to_string())),
            serde_json::json!({ "decision": "block", "reason": "Reading reply 2 aloud." })
        );
    }

    #[test]
    fn what_was_heard_is_the_text_or_none() {
        let said = DaemonResponse::success()
            .with_transcription("Yes.".to_string())
            .with_no_speech(false);
        assert_eq!(heard(said), Ok("Yes.".to_string()));
        let silence = DaemonResponse::success()
            .with_transcription(String::new())
            .with_no_speech(true);
        assert_eq!(heard(silence), Ok(String::new()));
        let busy = DaemonResponse::error_with_code(ErrorCode::RecordingInProgress, "busy");
        assert!(heard(busy).is_err_and(|e| e.contains("already recording")));
    }
}
