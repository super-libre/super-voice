// SPDX-License-Identifier: GPL-3.0-only
//! `/assistants` — the AI assistants Super Voice connects to: list, connect,
//! disconnect, update each one's plugin, each one's switches, how long its
//! exchanges take, and the keys made by hand for other MCP clients. What they are and how Super Voice gets into
//! their configs is [`crate::assistants`]; the work is
//! `daemon::assistant_handlers`.
//!
//! The routes that make a key or show one are for Super Voice's own clients
//! alone: an assistant must not be able to make itself another key, and
//! neither must any other program the user once let in. They are
//! [`official_routes`], which the router puts behind
//! `require_official_client` as well as the `settings` scope.
//!
//! Contract: `docs/protocol/endpoints/v1/assistants.md`.

use crate::assistants::Error;
use crate::daemon::assistant_handlers::AssistantSwitches;
use crate::daemon::http::api_router::{ApiRouter, routes};
use crate::daemon::http::internal::helpers::dispatch::json_response;
use crate::daemon::http::state::AppState;
use crate::daemon::http::wire::{ErrorEnvelope, ReasonEnvelope};
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use super_voice_shared::models::assistant_timings::AssistantTimings;
use super_voice_shared::models::assistants::{
    AssistantId, AssistantList, NewKey, QueuedMessage, SessionRef,
};
use super_voice_shared::models::protocol::{DaemonResponse, ErrorCode};
use utoipa::ToSchema;

/// The body of `PATCH /assistants/{id}`: any of the switches.
#[derive(Deserialize, ToSchema)]
pub(crate) struct AssistantChange {
    /// Whether Super Voice says aloud when the assistant needs the user.
    #[serde(default)]
    pub(crate) announce_when_needed: Option<bool>,
    /// Whether the assistant's `listen` calls are heard with the context they
    /// bring from the conversation.
    #[serde(default)]
    pub(crate) conversation_context: Option<bool>,
    /// Whether the assistant's plugin shows Talk above its prompt: Claude
    /// Code's and `OpenCode`'s. Codex's and agy's hear the user's answer to a
    /// spoken reply only with it on.
    #[serde(default)]
    pub(crate) show_talk: Option<bool>,
    /// Whether the assistant's plugin sends a prompt the user dictated into
    /// it by itself, after a countdown: Claude Code's and `OpenCode`'s.
    #[serde(default)]
    pub(crate) autosend_dictated_prompts: Option<bool>,
    /// Whether the assistant's sessions speak aloud. Off mutes them all, and
    /// stops their speech at once.
    #[serde(default)]
    pub(crate) speaks_aloud: Option<bool>,
}

/// The body of `PATCH /assistants/sessions`.
#[derive(Deserialize, ToSchema)]
pub(crate) struct SessionChange {
    /// The session's assistant.
    pub(crate) assistant: AssistantId,
    /// The session's id, as the list gives it. Absent for an assistant's one
    /// session that names none.
    #[serde(default)]
    #[schema(example = "4f1c2b")]
    pub(crate) session: Option<String>,
    /// Whether its speech is muted.
    pub(crate) muted: bool,
}

/// The body of `POST /assistants/messages`.
#[derive(Deserialize, ToSchema)]
pub(crate) struct MessageRequest {
    /// The session's assistant.
    pub(crate) assistant: AssistantId,
    /// The session's id, as the list gives it. Absent for an assistant's one
    /// session that names none.
    #[serde(default)]
    #[schema(example = "4f1c2b")]
    pub(crate) session: Option<String>,
    /// The prompt. Not blank.
    #[schema(example = "Run the tests again.")]
    pub(crate) text: String,
    /// Whether it counts as said aloud, as a prompt the user dictated: the
    /// assistant's reply is read aloud. False when absent.
    #[serde(default)]
    pub(crate) spoken: bool,
}

/// The body of `POST /assistants/keys`.
#[derive(Deserialize, ToSchema)]
pub(crate) struct KeyRequest {
    /// What the user calls the MCP client the key is for. Not blank, and not
    /// an assistant's id.
    #[schema(example = "My editor")]
    pub(crate) name: String,
}

/// `GET /assistants/{id}/key` — the key an assistant sends.
#[derive(Serialize, ToSchema)]
pub(crate) struct AssistantKeyValue {
    /// The key. The assistant sends it as `Authorization: Bearer <key>`.
    #[schema(example = "sva_0f3c9a1e")]
    pub(crate) key: String,
    /// Where the assistant reaches Super Voice's MCP server with it, as
    /// `GET /assistants` gives it.
    #[schema(example = "http://127.0.0.1:7300/v1/mcp")]
    pub(crate) address: String,
}

/// A coded refusal.
fn refusal(code: ErrorCode, message: &str) -> Response {
    json_response(&DaemonResponse::error_with_code(code, message)).into_response()
}

/// What failed, as its coded refusal.
fn error(e: Error) -> Response {
    match e {
        Error::NotFound => refusal(ErrorCode::AssistantNotFound, "assistant_not_found"),
        Error::NotConnected => refusal(ErrorCode::NotFound, "not_connected"),
        Error::UnknownKey => refusal(ErrorCode::NotFound, "unknown_key"),
        Error::NameRequired => refusal(ErrorCode::InvalidValue, "name_required"),
        Error::NameReserved => refusal(ErrorCode::InvalidValue, "name_reserved"),
        Error::Config(detail) => refusal(
            ErrorCode::Internal,
            &format!("could_not_write_assistant_config: {detail}"),
        ),
        Error::Plugin(detail) => refusal(
            ErrorCode::Internal,
            &format!("could_not_change_plugin: {detail}"),
        ),
        Error::Key(detail) => refusal(
            ErrorCode::Internal,
            &format!("could_not_save_key: {detail}"),
        ),
        Error::UnknownSession => refusal(ErrorCode::NotFound, "unknown_session"),
        Error::CannotTakeMessages => refusal(
            ErrorCode::SessionCannotTakeMessages,
            "session_cannot_take_messages",
        ),
        Error::OutboxFull => refusal(ErrorCode::OutboxFull, "outbox_full"),
        Error::TextRequired => refusal(ErrorCode::InvalidValue, "text_required"),
    }
}

/// The list, or the coded refusal.
fn answer(result: Result<AssistantList, Error>) -> Response {
    match result {
        Ok(list) => axum::Json(list).into_response(),
        Err(e) => error(e),
    }
}

/// The `404` for a path that names no assistant.
fn unknown_assistant() -> Response {
    refusal(ErrorCode::NotFound, "unknown_assistant")
}

#[utoipa::path(
    get,
    path = "/assistants",
    tag = "assistants",
    summary = "List the AI assistants",
    description = "\
The AI assistants Super Voice can connect to, `claude-code`, `codex`, `opencode` and \
`antigravity`, and where each stands on this computer: `not_found` when the daemon finds \
neither its program nor its config, `found` when it is here and Super Voice is not in \
its config, and `connected` when Super Voice is in its config with a key of its own. \
`announce_when_needed` says whether Super Voice says aloud when the assistant needs the \
user. Claude Code, Codex and OpenCode announce, through their plugins. `conversation_context` says whether \
its `listen` calls are heard with the context they bring from the conversation, on top of \
the user's own. `show_talk` says whether its plugin shows Talk above the prompt, for Claude \
Code and OpenCode, which have one, and for Codex and the Antigravity CLI, whether the \
microphone opens after a reply is read. `autosend_dictated_prompts` says whether its plugin sends \
a prompt the user dictated into it by itself, after a countdown, for Claude Code and OpenCode. \
`sessions` are its open sessions on the MCP server, oldest first: one conversation each, with its \
folder when the assistant says, whether speech it started is playing or it is recording, and \
`plugin_version`, the version of Super Voice's plugin it runs, once its plugin says.

Each session also says what it is doing. `speaking` is true while speech it started plays, \
and `utterance_id` names that speech, as `speaking_state` does. `listening` is true while one \
of its own `listen` calls records the user. `dictating` is true while a dictation the user \
started with Super Voice's shortcut records for it. `muted` is true while the user muted its \
speech. `accepts_messages` is true while its plugin takes messages: only those sessions may \
be sent one, or picked as the target. Today that is Claude Code's and OpenCode's. \
`speaks_aloud` on an assistant is false while the user muted all its sessions. A top-level \
`muted` is true while the user muted every assistant (`/settings/assistants_muted`): then \
every session is quiet, whatever its own `muted` and its assistant's `speaks_aloud` say. \
Absent is false.

`focus` is the session a dictation started with the shortcut goes to now, absent when none: \
`by` is `claim` when the user typed in it, with `until`, when the claim stops holding, or \
`pin` when they picked it as the target, with `until` null.

`plugin` is Super Voice's plugin in a connected assistant: `installed_version`, the one it \
has, `shipped_version`, this daemon's own, which every plugin it writes carries, \
`update_available` when they differ, and `from_folder` when the assistant reads the plugin \
from a folder of the user's own, like a checkout, which is never out of date. Absent \
booleans are false. Claude Code, Codex and the Antigravity CLI say which plugin they have \
only through their own programs, so what they said is kept, and asked again in the \
background when the files they keep their plugins in change: `plugin` is absent until the \
first answer, which a later request has.

Also the keys made by hand for other MCP clients, without the keys themselves, each with \
its sessions, and `address`, where an MCP client reaches Super Voice.

Read from the assistants' configs on every request, so an entry changed by hand shows \
here at once.",
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Every assistant, every key made by hand, and the address.", body = AssistantList),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn list_assistants(State(state): State<AppState>) -> Response {
    answer(Ok(state.daemon.list_assistants(&state.auth).await))
}

#[utoipa::path(
    post,
    path = "/assistants/{id}/connect",
    tag = "assistants",
    summary = "Connect an AI assistant",
    description = "\
Makes the assistant a key of its own, or uses the one it has, and writes Super Voice \
into its config, and installs Super Voice's plugin in the assistant: for Claude Code \
with `claude plugin install`, whose plugin is its entry. Claude Code's plugin gets the \
key as a secret option, which Claude Code keeps with its credentials; Codex, `OpenCode` \
and the Antigravity CLI have it written into their configs, which only the user can \
read. Connecting one that is connected already writes its entry \
and plugin again. Answers the whole list, as `GET \
/assistants` does.

The assistant reads its config when it starts, so one already running is connected \
from its next start.

An assistant the daemon finds no sign of is `409 assistant_not_found`. When its config \
cannot be changed, or the plugin cannot be installed, it is `500`, and a key made for \
this request is revoked again.

For Super Voice's own clients alone, since it makes a key: any other caller is `403` \
with reason `not_official_client`.",
    params(("id" = AssistantId, Path, description = "`claude-code`, `codex`, `opencode` or `antigravity`.")),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Connected. Every assistant.", body = AssistantList),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 404, description = "No assistant has that id (`unknown_assistant`).", body = ErrorEnvelope),
        (status = 409, description = "The daemon finds no sign of the assistant on this computer (`assistant_not_found`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
        (status = 500, description = "The config could not be changed, the plugin could not be installed, or the key could not be saved.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn connect_assistant(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<AssistantId>() else {
        return unknown_assistant();
    };
    answer(state.daemon.connect_assistant(&state.auth, id).await)
}

#[utoipa::path(
    post,
    path = "/assistants/{id}/plugin",
    tag = "assistants",
    summary = "Update an assistant's plugin",
    description = "\
Writes and installs this daemon's own version of Super Voice's plugin in a connected \
assistant again, as connecting does, with the key it has: its key, its entry in its config \
and its switches stay. Claude Code's plugin comes from the daemon's own marketplace; one \
installed before from GitHub, as earlier releases did, moves to it. Answers the whole list, \
as `GET /assistants` does, with the plugin read again.

A session open as the plugin is updated keeps the one it started with until it reloads it: \
`/reload-plugins` in Claude Code, a restart in Codex and the Antigravity CLI. OpenCode \
loads the new one by itself. Each command may run for up to two minutes.

For Super Voice's own clients alone, as connecting is: any other caller is `403` with \
reason `not_official_client`.",
    params(("id" = AssistantId, Path, description = "`claude-code`, `codex`, `opencode` or `antigravity`.")),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Updated. Every assistant.", body = AssistantList),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 404, description = "No assistant has that id (`unknown_assistant`), or it is not connected (`not_connected`).", body = ErrorEnvelope),
        (status = 409, description = "The daemon no longer finds Claude Code's program (`assistant_not_found`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
        (status = 500, description = "The plugin could not be written or installed (`could_not_change_plugin`, with the reason).", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn update_plugin(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<AssistantId>() else {
        return unknown_assistant();
    };
    answer(state.daemon.update_assistant_plugin(&state.auth, id).await)
}

#[utoipa::path(
    delete,
    path = "/assistants/{id}",
    tag = "assistants",
    summary = "Disconnect an AI assistant",
    description = "\
Takes Super Voice out of the assistant's config, revokes its key, and cancels its \
calls in flight, and uninstalls Super Voice's plugin from the assistant. Disconnecting \
one that is not connected changes nothing. \
Answers the whole list, as `GET /assistants` does.

The key is revoked even when the config cannot be changed, which is `500`: the entry \
left behind does nothing without it.",
    params(("id" = AssistantId, Path, description = "`claude-code`, `codex`, `opencode` or `antigravity`.")),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Disconnected, or not connected. Every assistant.", body = AssistantList),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No assistant has that id (`unknown_assistant`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
        (status = 500, description = "The config could not be changed, or the plugin could not be uninstalled, and the key is revoked; or the key could not be revoked, and still works (`could_not_save_key`).", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn disconnect_assistant(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<AssistantId>() else {
        return unknown_assistant();
    };
    answer(state.daemon.disconnect_assistant(&state.auth, id).await)
}

#[utoipa::path(
    patch,
    path = "/assistants/{id}",
    tag = "assistants",
    summary = "Change an assistant's switches",
    description = "\
Sets any of the assistant's switches. `announce_when_needed`: whether Super Voice says \
aloud when the assistant needs the user, like Claude Code's own notices that it needs a \
permission or an answer. `conversation_context`: whether its `listen` calls are heard \
with the context they bring from the conversation. `show_talk`: whether its plugin shows \
Talk above the prompt, for Claude Code and OpenCode; off, the plugin shows nothing there, \
and the microphone does not open after a reply, for any assistant. `autosend_dictated_prompts`: whether its \
plugin sends a prompt the user dictated into it with Super Voice's shortcut by itself, as \
spoken, after a 5 second countdown the user can stop by editing it, for Claude Code and \
OpenCode; off, it waits for Enter, and still counts as spoken. `speaks_aloud`: whether its sessions speak aloud; \
off mutes them all, and stops their speech at once. Each is on until the user turns it off, \
and the next call reads it, in every session. Answers the whole list, as \
`GET /assistants` does.",
    params(("id" = AssistantId, Path, description = "`claude-code`, `codex`, `opencode` or `antigravity`.")),
    request_body = AssistantChange,
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Changed. Every assistant.", body = AssistantList),
        (status = 400, description = "The body names no switch, or one is not a boolean (`invalid_value`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No assistant has that id (`unknown_assistant`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn change_assistant(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<AssistantChange>,
) -> Response {
    let Ok(id) = id.parse::<AssistantId>() else {
        return unknown_assistant();
    };
    let change = AssistantSwitches {
        announce_when_needed: body.announce_when_needed,
        conversation_context: body.conversation_context,
        show_talk: body.show_talk,
        autosend_dictated_prompts: body.autosend_dictated_prompts,
        speaks_aloud: body.speaks_aloud,
    };
    if change.is_empty() {
        return refusal(
            ErrorCode::InvalidValue,
            "name `announce_when_needed`, `conversation_context`, `show_talk`, \
             `autosend_dictated_prompts` or `speaks_aloud`",
        );
    }
    answer(Ok(state
        .daemon
        .change_assistant(&state.auth, id, change)
        .await))
}

#[utoipa::path(
    post,
    path = "/assistants/keys",
    tag = "assistants",
    summary = "Make a key for another MCP client",
    description = "\
Makes a key, under the name given, for an MCP client that is not one of the assistants \
the daemon connects itself. The key may speak and hear the user, as an assistant's \
does. The answer carries the key itself, and this is the only time it is shown: the \
list names the key by its `id` and `name` alone.

The name is trimmed. A blank one is `400 name_required`, and an assistant's id is \
`400 name_reserved`, since the daemon names an assistant's key itself.

For Super Voice's own clients alone, since it makes a key: any other caller is `403` \
with reason `not_official_client`.",
    request_body = KeyRequest,
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "The key, with the address.", body = NewKey),
        (status = 400, description = "The name is blank (`name_required`) or an assistant's id (`name_reserved`), or the body is not `{\"name\": <string>}` (`invalid_value`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
        (status = 500, description = "The key could not be saved.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn create_key(
    State(state): State<AppState>,
    axum::Json(body): axum::Json<KeyRequest>,
) -> Response {
    match state
        .daemon
        .create_assistant_key(&state.auth, &body.name)
        .await
    {
        Ok(key) => axum::Json(key).into_response(),
        Err(e) => error(e),
    }
}

#[utoipa::path(
    delete,
    path = "/assistants/keys/{id}",
    tag = "assistants",
    summary = "Revoke a key made by hand",
    description = "\
Revokes a key made with `POST /assistants/keys`, and cancels its calls in flight. It \
stops working at once. An assistant's own key is not one of these: disconnecting the \
assistant revokes it. Answers the whole list, as `GET /assistants` does.",
    params(("id" = String, Path, description = "The key's `id`, from the list.", example = "0f3c9a1e")),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Revoked. Every assistant, and the keys left.", body = AssistantList),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No key made by hand has that id (`unknown_key`).", body = ErrorEnvelope),
        (status = 500, description = "The key could not be revoked, and still works (`could_not_save_key`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn revoke_key(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    answer(state.daemon.revoke_custom_key(&state.auth, &id).await)
}

#[utoipa::path(
    get,
    path = "/assistants/{id}/key",
    tag = "assistants",
    summary = "Show an assistant's key",
    description = "\
The key the daemon made for the assistant when it was connected. The Antigravity CLI's \
hooks ask for it, through `voice assistant-hook antigravity`, to call Super Voice's \
tools with it. An assistant that is not connected has none: `404 not_connected`.

For Super Voice's own clients alone, since it shows a key: any other caller is `403` \
with reason `not_official_client`.",
    params(("id" = AssistantId, Path, description = "`claude-code`, `codex`, `opencode` or `antigravity`.")),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "The key.", body = AssistantKeyValue),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 404, description = "No assistant has that id (`unknown_assistant`), or it is not connected (`not_connected`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn assistant_key(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<AssistantId>() else {
        return unknown_assistant();
    };
    match state.daemon.assistant_key(&state.auth, id) {
        Some(key) => axum::Json(AssistantKeyValue {
            key,
            address: state.daemon.mcp_address().await,
        })
        .into_response(),
        None => refusal(ErrorCode::NotFound, "not_connected"),
    }
}

#[utoipa::path(
    get,
    path = "/assistants/{id}/timings",
    tag = "assistants",
    summary = "Show how long an assistant's exchanges take",
    description = "\
How long the assistant's exchanges with the user took, as the daemon timed them: its last \
50 `exchanges`, the newest first, the `summary` of the last 500 it keeps, with the \
median and 90th percentile of each number, and each wait's last 50 times in `waits`. \
Every time is in milliseconds.

An exchange is one of three `kind`s. A `turn` is a prompt and the reply to it: whether \
the user spoke the prompt, how long the assistant took to answer (`answer_ms`, from the \
prompt to the reply), and for a reply read aloud, how soon the first of it was heard \
(`reply_first_audio_ms`, from the reply) and how long it played. A `listen` is one call \
that recorded the user: how soon its question was first heard, how long the microphone \
recorded, how long the words took from the end of the recording \
(`transcript_ms`), and whether speech was heard. A `speak` is one call: how soon it was \
first heard, and how long it played. A time that could not be taken, like the first audio \
of speech stopped before it played, is absent.

Each wait also says where the model serving it stood as it began, as the app's model states \
say it: `loaded`, `idle` or `not_loaded`. That is `reply_model` for a turn's reply, \
`question_model` and `transcript_model` for a `listen`, and `speech_model` for a `speak`. \
Each is absent when it is unknown. The summary's numbers are split the same way: \
`idle_count` is how many began with the model `idle` or `not_loaded`, and `loaded` and \
`idle` hold the median and 90th percentile of each side, absent when it has none.

`waits` gives each wait's last 50 times, the newest first, taken from every exchange kept, \
not only the last 50 listed: so a wait few exchanges have, like a `speak`'s first audio, \
still has its last 50 when the daemon keeps that many. Its lists are named as the \
summary's numbers are: `reply_first_audio`, `question_first_audio`, `speak_first_audio`, \
`transcript` and `answer`. Each time has the exchange's `at` and `session`, its `ms`, and \
the `model`'s state as the wait began, absent when it is unknown and always for `answer`.

Only times, durations, yes or no and the models' states are kept: never what the user or \
the assistant said. \
The daemon keeps them in its state directory, `assistant-timings/<id>.jsonl`, one \
exchange a line. An assistant with none yet answers empty `exchanges`, a `summary` \
of zeros, and empty `waits`.",
    params(("id" = AssistantId, Path, description = "`claude-code`, `codex`, `opencode` or `antigravity`.")),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "The last exchanges, the summary, and each wait's last times.", body = AssistantTimings),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No assistant has that id (`unknown_assistant`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn assistant_timings(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<AssistantId>() else {
        return unknown_assistant();
    };
    let kept = state.daemon.assistants.timings.kept(id).await;
    axum::Json(AssistantTimings::of(&kept)).into_response()
}

#[utoipa::path(
    patch,
    path = "/assistants/sessions",
    tag = "assistants",
    summary = "Mute or unmute a session",
    description = "\
Mutes or unmutes one session's speech. Muting stops its speech at once. While it is muted, \
the assistant's own `speak` calls say nothing and tell it to answer in writing, a `listen` \
with a question is refused, its replies are not read aloud, and Super Voice does not say \
aloud when it needs the user. What the user asks to hear still plays: Talk, a reply they \
ask to hear again, a speech they asked for. In memory: a session is unmuted when the daemon \
restarts. Answers the whole list, as `GET /assistants` does.",
    request_body = SessionChange,
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Muted or unmuted. Every assistant.", body = AssistantList),
        (status = 400, description = "The body is not a session and `muted` (`invalid_value`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "The assistant is not connected (`not_connected`), or has no such session listed (`unknown_session`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn change_session(
    State(state): State<AppState>,
    axum::Json(body): axum::Json<SessionChange>,
) -> Response {
    let which = SessionRef {
        assistant: body.assistant,
        session: body.session,
    };
    answer(
        state
            .daemon
            .mute_session(&state.auth, &which, body.muted)
            .await,
    )
}

#[utoipa::path(
    put,
    path = "/assistants/target",
    tag = "assistants",
    summary = "Pick the session dictations go to",
    description = "\
Picks a session as the target: a dictation the user starts with Super Voice's shortcut goes \
to it, and is not typed. Super Voice types nothing, not even the space that finds the \
session the user is in, and the sessions' claims are set aside. The words go to the \
session as a spoken prompt, through its plugin, as `POST /assistants/messages` sends one, \
and its reply is read aloud. `focus` in the list says `by: \"pin\"` while it holds.

Only a session that `accepts_messages` may be picked: any other is \
`409 session_cannot_take_messages`. The target holds until it is cleared, until its \
session ends or leaves the list, or until the daemon restarts. Picking another replaces \
it. Answers the whole list, as `GET /assistants` does.

For Super Voice's own clients alone, since it sends what the user says to an assistant: \
any other caller is `403` with reason `not_official_client`.",
    request_body = SessionRef,
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Picked. Every assistant.", body = AssistantList),
        (status = 400, description = "The body is not a session (`invalid_value`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 404, description = "The assistant is not connected (`not_connected`), or has no such session listed (`unknown_session`).", body = ErrorEnvelope),
        (status = 409, description = "The session does not take messages (`session_cannot_take_messages`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn pick_target(
    State(state): State<AppState>,
    axum::Json(body): axum::Json<SessionRef>,
) -> Response {
    answer(state.daemon.pick_target(&state.auth, &body).await)
}

#[utoipa::path(
    delete,
    path = "/assistants/target",
    tag = "assistants",
    summary = "Clear the session dictations go to",
    description = "\
Clears the target: a dictation started with the shortcut goes to the session the user is \
in again, into its prompt box through its plugin, or else typed. Clearing none changes nothing. Answers the whole list, as \
`GET /assistants` does.

For Super Voice's own clients alone, as picking is: any other caller is `403` with reason \
`not_official_client`.",
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Cleared. Every assistant.", body = AssistantList),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn clear_target(State(state): State<AppState>) -> Response {
    answer(Ok(state.daemon.clear_target(&state.auth).await))
}

#[utoipa::path(
    post,
    path = "/assistants/messages",
    tag = "assistants",
    summary = "Send a session a message",
    description = "\
Queues a prompt for a session. Super Voice cannot reach into the assistant: its plugin takes \
the message as soon as it asks, which it does all the time, and sends it as a prompt, as if \
the user had typed it. When the assistant is busy, the plugin waits for its turn to end. \
`spoken` makes it count as said aloud, so the reply is read aloud.

Answers `202` with the message's `id` and `state: \"queued\"`. The `assistants` event \
topic then says where it went, by that id, in `message_state` events: `delivered` once \
the assistant took the prompt, `refused` when it would not, as after the user stopped it, \
and `expired` when no plugin took it within 10 minutes, or its session ended first.

Only a session that `accepts_messages` takes one: any other is \
`409 session_cannot_take_messages`. A session has at most 10 messages waiting: one more is \
`409 outbox_full`. Blank text is `400 text_required`. Messages are kept in memory: a \
restart drops those waiting.

For Super Voice's own clients alone, since it prompts an assistant as the user: any other \
caller is `403` with reason `not_official_client`.",
    request_body = MessageRequest,
    security(("session_token" = ["settings"])),
    responses(
        (status = 202, description = "Queued.", body = QueuedMessage),
        (status = 400, description = "The text is blank (`text_required`), or the body is not a message (`invalid_value`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope (`scope_denied`), or the caller is not one of Super Voice's own clients (`auth_denied`, reason `not_official_client`).", body = ReasonEnvelope),
        (status = 404, description = "The assistant is not connected (`not_connected`), or has no such session listed (`unknown_session`).", body = ErrorEnvelope),
        (status = 409, description = "The session does not take messages (`session_cannot_take_messages`), or has as many waiting as it may (`outbox_full`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn send_message(
    State(state): State<AppState>,
    axum::Json(body): axum::Json<MessageRequest>,
) -> Response {
    let which = SessionRef {
        assistant: body.assistant,
        session: body.session,
    };
    match state
        .daemon
        .send_message(&state.auth, &which, &body.text, body.spoken)
    {
        Ok(queued) => (axum::http::StatusCode::ACCEPTED, axum::Json(queued)).into_response(),
        Err(e) => error(e),
    }
}

/// The routes any `settings` token reaches.
pub(crate) fn routes<R: ApiRouter<AppState>>() -> R {
    R::new()
        .routes(routes!(list_assistants))
        .routes(routes!(disconnect_assistant, change_assistant))
        .routes(routes!(assistant_timings))
        .routes(routes!(revoke_key))
        .routes(routes!(change_session))
}

/// The routes that make a key or show one, for Super Voice's own clients
/// alone.
pub(crate) fn official_routes<R: ApiRouter<AppState>>() -> R {
    R::new()
        .routes(routes!(connect_assistant))
        .routes(routes!(update_plugin))
        .routes(routes!(create_key))
        .routes(routes!(assistant_key))
        .routes(routes!(pick_target, clear_target))
        .routes(routes!(send_message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistants::timings::{KEPT, Timings};
    use super_voice_shared::models::assistant_timings::{Exchange, RECENT_EXCHANGES, Wait};

    fn speak(first_audio_ms: u64) -> Exchange {
        Exchange::Speak {
            at: "2026-12-07T09:40:03Z".into(),
            session: None,
            first_audio_ms: Some(first_audio_ms),
            played_ms: None,
            speech_model: None,
        }
    }

    /// A typed prompt's turn, not read aloud.
    fn typed(answer_ms: u64) -> Exchange {
        Exchange::Turn {
            at: "2026-12-07T09:42:10Z".into(),
            session: None,
            spoken: false,
            answer_ms: Some(answer_ms),
            read_aloud: false,
            reply_first_audio_ms: None,
            reply_played_ms: None,
            reply_model: None,
        }
    }

    /// The answer lists the last exchanges, the newest first, and sums up
    /// every one kept.
    #[test]
    fn timings_list_the_last_and_sum_up_all() {
        let kept: Vec<Exchange> = (1..=60).map(speak).collect();
        let timings = AssistantTimings::of(&kept);
        assert_eq!(timings.exchanges.len(), RECENT_EXCHANGES);
        assert_eq!(timings.exchanges[0], speak(60));
        assert_eq!(timings.exchanges[RECENT_EXCHANGES - 1], speak(11));
        assert_eq!(timings.summary.speaks, 60);
        let stat = timings.summary.speak_first_audio.expect("a stat");
        assert_eq!((stat.median_ms, stat.p90_ms), (30, 54));
        let empty = AssistantTimings::of(&[]);
        assert!(empty.exchanges.is_empty() && empty.summary.is_empty());
        assert_eq!(empty.waits, Some(Default::default()));
    }

    /// Each wait's last times are taken from every exchange the daemon
    /// keeps: `speak`s older than the last 50 exchanges still fill their
    /// wait's 50, and those older than what is kept are gone.
    #[tokio::test]
    async fn each_waits_times_come_from_all_kept() {
        let timings = Timings::in_memory();
        for ms in 1..=120 {
            timings.record(AssistantId::Codex, speak(ms));
        }
        for ms in 1..=(KEPT as u64 - 100) {
            timings.record(AssistantId::Codex, typed(ms));
        }
        let kept = timings.kept(AssistantId::Codex).await;
        assert_eq!(kept.len(), KEPT);
        let answer = AssistantTimings::of(&kept);
        assert!(
            answer
                .exchanges
                .iter()
                .all(|exchange| matches!(exchange, Exchange::Turn { .. })),
            "the last 50 exchanges have no speak"
        );
        let waits = answer.waits.expect("each wait's times");
        let speaks: Vec<u64> = Wait::StatusStarts
            .recent(&waits)
            .iter()
            .map(|time| time.ms)
            .collect();
        assert_eq!(speaks, (71..=120).rev().collect::<Vec<_>>());
        assert_eq!(Wait::Answer.recent(&waits).len(), RECENT_EXCHANGES);
        assert!(Wait::ReplyStarts.recent(&waits).is_empty());
        // Only the 100 speaks still kept are summed up.
        assert_eq!(answer.summary.speaks, 100);
    }
}
