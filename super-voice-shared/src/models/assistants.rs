// SPDX-License-Identifier: GPL-3.0-only
//! What the daemon and its clients say about AI assistants: which ones Super
//! Voice can connect to, where each one stands, and the keys made by hand for
//! other MCP clients.
//!
//! The daemon serves Super Voice's MCP server at [`AssistantList::address`].
//! Connecting an assistant makes a key for it alone and writes Super Voice
//! into that assistant's own config. Disconnecting takes the entry out and
//! revokes the key. The daemon does both, so a client shows where each
//! assistant stands and never writes an assistant's config itself.

use serde::{Deserialize, Serialize};
use super_engine_protocol::wire_enum_strings;

/// An AI assistant Super Voice can connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssistantId {
    /// Claude Code. Super Voice reaches it through its plugin.
    ClaudeCode,
    /// The Codex CLI.
    Codex,
    /// `OpenCode`.
    OpenCode,
    /// The Antigravity CLI, `agy`: Google's terminal agent, which took the
    /// Gemini CLI's place.
    Antigravity,
}

wire_enum_strings!(AssistantId {
    ClaudeCode => "claude-code",
    Codex => "codex",
    OpenCode => "opencode",
    Antigravity => "antigravity",
});

impl AssistantId {
    /// Every assistant, in the order a list shows them.
    pub const ALL: [Self; 4] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::OpenCode,
        Self::Antigravity,
    ];

    /// The assistant's name, as people know it.
    #[must_use]
    pub fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity CLI",
        }
    }
}

/// Where one assistant stands on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistantState {
    /// The daemon found no sign of it.
    NotFound,
    /// It is here, and Super Voice is not in its config.
    Found,
    /// Super Voice is in its config, with a key of its own.
    Connected,
}

wire_enum_strings!(AssistantState {
    NotFound => "not_found",
    Found => "found",
    Connected => "connected",
});

/// One assistant in an [`AssistantList`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a wire shape: each flag is one switch the user sets for the assistant"
)]
pub struct Assistant {
    pub id: AssistantId,
    pub state: AssistantState,
    /// Whether Super Voice says aloud when the assistant needs the user, like
    /// Claude Code's own notices that it needs a permission or an answer.
    /// Claude Code, Codex and `OpenCode` announce, through their plugins.
    pub announce_when_needed: bool,
    /// Whether its `listen` calls are heard with the context they bring from
    /// the conversation, on top of the user's own.
    pub conversation_context: bool,
    /// Whether its plugin shows Talk above the prompt: Claude Code's and
    /// `OpenCode`'s, the assistants with a Talk of their own. Codex's and the
    /// Antigravity CLI's hear the user's answer to a spoken reply only with
    /// it on.
    pub show_talk: bool,
    /// Whether its plugin sends a prompt the user dictated into it with
    /// Super Voice's shortcut by itself, after a countdown: Claude Code's
    /// and `OpenCode`'s.
    pub autosend_dictated_prompts: bool,
    /// Whether its sessions speak aloud: off mutes them all. What the user
    /// asks to hear, like Talk or a reply read again, still plays. On when
    /// absent, as from a daemon before the switch, which had no mute.
    #[serde(default = "on")]
    pub speaks_aloud: bool,
    /// Its open sessions, oldest first.
    #[serde(default)]
    pub sessions: Vec<AssistantSession>,
    /// Super Voice's plugin in it, while it is connected and the daemon has
    /// read which one it has. Absent otherwise: until the daemon has read it,
    /// it is still reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<AssistantPlugin>,
}

/// Super Voice's plugin in a connected assistant: the version it has, the
/// version this daemon ships, and whether it is out of date. A plugin's
/// version is the version of the daemon that wrote it, so it is out of date
/// whenever it is not this daemon's own.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AssistantPlugin {
    /// The version the assistant has, as it says. Absent when it has none
    /// installed, or says none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "0.3.0"))]
    pub installed_version: Option<String>,
    /// The version this daemon installs: its own.
    #[cfg_attr(feature = "openapi", schema(example = "0.3.1"))]
    pub shipped_version: String,
    /// Whether the installed version is not the shipped one, and updating
    /// installs it. Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub update_available: bool,
    /// Whether the assistant reads the plugin from a folder of the user's
    /// own, like a checkout, rather than the daemon's copy: it is never out
    /// of date. Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_folder: bool,
}

/// For `skip_serializing_if`: a flag left out of the wire when it is false.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
const fn is_false(value: &bool) -> bool {
    !*value
}

/// For `default`: a switch that is on until the user turns it off.
const fn on() -> bool {
    true
}

/// An open session of an assistant: one conversation, like one Claude Code
/// session or one Codex thread. Listed from its first request, or from when
/// its plugin says it started, until it ends or goes quiet.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a wire shape: each flag is one thing the session is doing"
)]
pub struct AssistantSession {
    /// The session's id, as the assistant names it. Absent when it names
    /// none: then all its requests are one session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The folder it works in, when the assistant says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "/home/me/super-voice"))]
    pub folder: Option<String>,
    /// Its name, as the assistant shows it, like the title of a Claude Code
    /// session, when its plugin says. A list names the session by it, and by
    /// its folder's last part when it is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "Super Voice macOS"))]
    pub name: Option<String>,
    /// How many agents besides the session's own, like subagents, have made
    /// requests.
    pub agents: usize,
    /// Speech it started is playing.
    pub speaking: bool,
    /// The utterance it is speaking, while `speaking`, as `speaking_state`
    /// and `speech_progress` name it. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "utt_7f3a"))]
    pub utterance_id: Option<String>,
    /// One of its `listen` calls is recording the user.
    pub listening: bool,
    /// A dictation the user started with Super Voice's shortcut is
    /// recording for it: it held the focus as the take began, or is the
    /// target. Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dictating: bool,
    /// The user muted its speech: it does not speak aloud until they unmute
    /// it. Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
    /// Its plugin takes messages now: a client may send it one, and pick it
    /// as the target of the user's dictations. Absent is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub accepts_messages: bool,
    /// When it was first seen, in RFC 3339.
    #[cfg_attr(feature = "openapi", schema(example = "2026-11-20T09:15:00Z"))]
    pub started_at: String,
    /// When it last spoke or listened, in RFC 3339. Absent until it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "2026-11-20T09:42:10Z"))]
    pub last_used_at: Option<String>,
    /// The version of Super Voice's plugin the session runs, as its plugin
    /// last said. Absent when it has not said, as an older plugin doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "0.3.0"))]
    pub plugin_version: Option<String>,
}

/// A key made by hand for another MCP client. The key itself is shown only
/// once, in the [`NewKey`] that made it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CustomKey {
    /// What names the key, to revoke it.
    pub id: String,
    /// The name the user gave the key.
    #[cfg_attr(feature = "openapi", schema(example = "My editor"))]
    pub name: String,
    /// When the key was made, in RFC 3339.
    #[cfg_attr(feature = "openapi", schema(example = "2026-11-19T20:15:00Z"))]
    pub created_at: String,
    /// The open sessions of the client it was made for, oldest first.
    #[serde(default)]
    pub sessions: Vec<AssistantSession>,
}

/// Every assistant, every key made by hand, and where the MCP server is.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AssistantList {
    /// Every assistant, in [`AssistantId::ALL`]'s order.
    pub assistants: Vec<Assistant>,
    /// The keys made by hand, in the order they were made.
    pub custom_keys: Vec<CustomKey>,
    /// Where an MCP client reaches Super Voice.
    #[cfg_attr(feature = "openapi", schema(example = "http://127.0.0.1:7300/v1/mcp"))]
    pub address: String,
    /// The session a dictation the user starts with Super Voice's shortcut
    /// goes to now. Absent when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<AssistantFocus>,
    /// The user muted every assistant: each session of each one, and of
    /// each key made by hand, stays quiet as a muted session does, whatever
    /// its own `muted` and its assistant's `speaks_aloud` say. Absent is
    /// false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
}

/// How a session came to hold the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusBy {
    /// The user typed in its prompt box, and its plugin said so.
    Claim,
    /// The user picked it as the target.
    Pin,
}

wire_enum_strings!(FocusBy {
    Claim => "claim",
    Pin => "pin",
});

/// The session a dictation started with Super Voice's shortcut goes to.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AssistantFocus {
    /// The session's assistant.
    pub assistant: AssistantId,
    /// The session's id. Absent for an assistant's one session that names
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "4f1c2b"))]
    pub session: Option<String>,
    /// `claim` when the user typed in it, `pin` when they picked it.
    pub by: FocusBy,
    /// When a claim stops holding, in RFC 3339: 10 seconds after it came.
    /// A new claim moves it. `null` for a pin, which holds until it is
    /// cleared.
    #[cfg_attr(feature = "openapi", schema(example = "2026-11-20T09:42:20Z"))]
    pub until: Option<String>,
}

/// One session of an assistant, as a request names it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionRef {
    /// The session's assistant.
    pub assistant: AssistantId,
    /// The session's id, as the list gives it. Absent for an assistant's one
    /// session that names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "4f1c2b"))]
    pub session: Option<String>,
}

/// Where a message to a session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageState {
    /// It waits for the session's plugin to take it.
    Queued,
    /// The plugin sent it to the assistant, as a prompt.
    Delivered,
    /// The assistant would not take it, as after the user stopped it.
    Refused,
    /// No plugin took it in time, or its session ended first.
    Expired,
}

wire_enum_strings!(MessageState {
    Queued => "queued",
    Delivered => "delivered",
    Refused => "refused",
    Expired => "expired",
});

/// A message just queued for a session.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct QueuedMessage {
    /// What names the message in `message_state` events.
    #[cfg_attr(feature = "openapi", schema(example = "msg_5d1e9a0c"))]
    pub id: String,
    /// `queued`.
    pub state: MessageState,
}

/// A key just made by hand, with the key itself. This is the only time the
/// key is shown.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewKey {
    /// What names the key, to revoke it.
    pub id: String,
    /// The name the user gave the key.
    #[cfg_attr(feature = "openapi", schema(example = "My editor"))]
    pub name: String,
    /// The key. An MCP client sends it as `Authorization: Bearer <key>`.
    pub key: String,
    /// Where an MCP client reaches Super Voice.
    #[cfg_attr(feature = "openapi", schema(example = "http://127.0.0.1:7300/v1/mcp"))]
    pub address: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list shows the assistants in the same order the wire names them.
    #[test]
    fn all_lists_every_assistant_once() {
        let wire: Vec<&str> = AssistantId::ALL.iter().map(|id| id.as_wire_str()).collect();
        assert_eq!(wire, AssistantId::WIRE_VARIANTS);
    }

    #[test]
    fn an_assistant_crosses_the_wire_by_its_token() {
        let assistant = Assistant {
            id: AssistantId::ClaudeCode,
            state: AssistantState::NotFound,
            announce_when_needed: true,
            conversation_context: false,
            show_talk: true,
            autosend_dictated_prompts: true,
            speaks_aloud: true,
            sessions: Vec::new(),
            plugin: None,
        };
        let json = serde_json::to_value(&assistant).expect("serializes");
        assert_eq!(
            json,
            serde_json::json!({
                "id": "claude-code",
                "state": "not_found",
                "announce_when_needed": true,
                "conversation_context": false,
                "show_talk": true,
                "autosend_dictated_prompts": true,
                "speaks_aloud": true,
                "sessions": [],
            })
        );
        let back: Assistant = serde_json::from_value(json).expect("deserializes");
        assert_eq!(back, assistant);
    }

    /// A daemon from before the mute had none: its assistants speak.
    #[test]
    fn an_assistant_from_before_the_mute_speaks_aloud() {
        let assistant: Assistant = serde_json::from_value(serde_json::json!({
            "id": "codex", "state": "found", "announce_when_needed": true,
            "conversation_context": true, "show_talk": true,
            "autosend_dictated_prompts": true, "sessions": [],
        }))
        .expect("deserializes");
        assert!(assistant.speaks_aloud);
    }

    /// A session's new flags are left out while false, and its utterance
    /// while it speaks none. A list's focus is absent while nothing holds,
    /// and a pin's has no end.
    #[test]
    fn a_sessions_flags_are_absent_while_false() {
        let session: AssistantSession = serde_json::from_value(serde_json::json!({
            "id": "s1", "agents": 0, "speaking": false, "listening": false,
            "started_at": "2026-11-20T09:15:00Z",
        }))
        .expect("deserializes");
        assert!(!session.dictating && !session.muted && !session.accepts_messages);
        assert_eq!(session.utterance_id, None);
        let json = serde_json::to_value(&session).expect("serializes");
        for flag in ["dictating", "muted", "accepts_messages", "utterance_id"] {
            assert!(json.get(flag).is_none(), "{flag} in {json}");
        }
        let focus = AssistantFocus {
            assistant: AssistantId::ClaudeCode,
            session: Some("s1".into()),
            by: FocusBy::Pin,
            until: None,
        };
        assert_eq!(
            serde_json::to_value(&focus).expect("serializes"),
            serde_json::json!({ "assistant": "claude-code", "session": "s1", "by": "pin", "until": null })
        );
        assert_eq!(
            serde_json::to_value(MessageState::Expired).expect("serializes"),
            "expired"
        );
    }

    /// A list says every assistant is muted only while they are: absent is
    /// false.
    #[test]
    fn a_list_is_muted_only_while_the_user_mutes_every_assistant() {
        let mut list = AssistantList {
            assistants: Vec::new(),
            custom_keys: Vec::new(),
            address: "http://127.0.0.1:7300/v1/mcp".into(),
            focus: None,
            muted: false,
        };
        let json = serde_json::to_value(&list).expect("serializes");
        assert!(json.get("muted").is_none(), "{json}");
        let back: AssistantList = serde_json::from_value(json).expect("deserializes");
        assert!(!back.muted);
        list.muted = true;
        assert_eq!(
            serde_json::to_value(&list).expect("serializes")["muted"],
            true
        );
    }

    /// A plugin's flags are left out while they are false, and read as false
    /// when they are absent.
    #[test]
    fn a_plugin_s_flags_are_absent_while_false() {
        let plugin = AssistantPlugin {
            installed_version: Some("0.3.0".into()),
            shipped_version: "0.3.1".into(),
            update_available: false,
            from_folder: false,
        };
        let json = serde_json::to_value(&plugin).expect("serializes");
        assert_eq!(
            json,
            serde_json::json!({ "installed_version": "0.3.0", "shipped_version": "0.3.1" })
        );
        let out_of_date = AssistantPlugin {
            update_available: true,
            ..plugin.clone()
        };
        assert_eq!(
            serde_json::to_value(&out_of_date).expect("serializes")["update_available"],
            true
        );
        let back: AssistantPlugin = serde_json::from_value(json).expect("deserializes");
        assert_eq!(back, plugin);
    }
}
