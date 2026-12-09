// SPDX-License-Identifier: GPL-3.0-only
//! The Assistants page: what the daemon says about each AI assistant, and the
//! two dialogs the page opens.

use std::collections::{HashMap, HashSet};

use super_voice_shared::models::assistant_timings::AssistantTimings;
use super_voice_shared::models::assistants::{AssistantId, AssistantList, NewKey};

/// What the Assistants page shows.
#[derive(Debug, Clone, Default)]
pub struct AssistantsState {
    /// The daemon's last answer. `None` until the page is first shown.
    pub list: Option<AssistantList>,
    /// The Connect dialog, while it is open.
    pub connect: Option<ConnectDialog>,
    /// The dialog that makes a key for another assistant, while it is open.
    pub key: Option<KeyDialog>,
    /// The assistants with a Disconnect running, whose button waits for it.
    pub disconnecting: HashSet<AssistantId>,
    /// The assistants whose plugin is being updated, whose Update waits.
    pub updating: HashSet<AssistantId>,
    /// How each assistant's last plugin update went, while its page shows
    /// it: until the page is left, or it is updated again or disconnected.
    pub plugin_updates: HashMap<AssistantId, PluginUpdate>,
    /// How many times in a row the list was read again soon, for a connected
    /// assistant whose plugin the daemon was still reading.
    pub plugin_rereads: u8,
    /// A read soon is on its way.
    pub rereading: bool,
    /// The assistants connected since the app started. An assistant reads its
    /// config when it starts, so each row says to restart it.
    pub connected_here: HashSet<AssistantId>,
    /// The connected assistant whose own page is open, in the list's place.
    pub open: Option<AssistantId>,
    /// The tab its page shows.
    pub tab: AssistantTab,
    /// The wait the Timings tab's chart shows, and its table's selected row.
    pub wait: Wait,
    /// Whose exchanges the Timings tab's last exchanges are.
    pub session_filter: SessionFilter,
    /// How long each connected assistant's exchanges take, once read: the
    /// last ones, and the summary of all the daemon keeps.
    pub timings: HashMap<AssistantId, AssistantTimings>,
    /// The assistants whose timings have been asked for since they were last
    /// used: asked again once one of their sessions speaks or listens.
    pub timings_asked: HashSet<AssistantId>,
}

impl AssistantsState {
    /// Whether a dialog is over the page, which then shows the page's error.
    #[must_use]
    pub fn dialog_open(&self) -> bool {
        self.connect.is_some() || self.key.is_some()
    }
}

/// How an assistant's plugin update went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginUpdate {
    /// It has `version` now, the daemon's own. `from` is the version it had,
    /// when the daemon knew it.
    Updated {
        version: String,
        from: Option<String>,
    },
    /// It could not be updated: `error`, the daemon's words, which the page
    /// shows once `details` is on. The update is still offered.
    Failed { error: String, details: bool },
}

/// A tab of an assistant's page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AssistantTab {
    /// The sessions it has open. The page opens on it.
    #[default]
    Sessions,
    /// How long its exchanges take.
    Timings,
    /// Its switches.
    Behavior,
}

impl AssistantTab {
    /// The tabs, in the order the page shows them.
    pub const ALL: [Self; 3] = [Self::Sessions, Self::Timings, Self::Behavior];
}

/// One of the waits an exchange has, in the order the page lists them:
/// Super Voice's first, then the assistant's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Wait {
    /// From a reply to the first of it heard.
    #[default]
    ReplyStarts,
    /// From a `listen`'s question to the first of it heard.
    QuestionStarts,
    /// From a status update said aloud with `speak`, which is neither a
    /// reply nor a question, to the first of it heard.
    StatusStarts,
    /// From the end of a recording to the user's words.
    Transcript,
    /// From a prompt to the assistant's reply.
    Answer,
}

/// Whose exchanges the last exchanges show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SessionFilter {
    /// Every session's.
    #[default]
    All,
    /// The open session with this id's.
    Session(String),
    /// Those of sessions that have ended, or that had no id.
    Ended,
}

/// The Connect dialog: the assistant it asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectDialog {
    pub id: AssistantId,
    /// Whether the user said Connect and the daemon has not answered yet.
    pub connecting: bool,
}

/// The dialog that makes a key for another assistant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyDialog {
    /// Asking for the key's name.
    Naming {
        name: String,
        /// Whether the user said Create and the daemon has not answered yet.
        creating: bool,
    },
    /// The key the daemon made. It is shown only now.
    Made(NewKey),
}

impl KeyDialog {
    /// The dialog as it opens: an empty name.
    #[must_use]
    pub fn new() -> Self {
        Self::Naming {
            name: String::new(),
            creating: false,
        }
    }

    /// The name to make the key under, once there is one to send: not blank,
    /// and not already sent.
    #[must_use]
    pub fn name_to_create(&self) -> Option<&str> {
        match self {
            Self::Naming {
                name,
                creating: false,
            } if !name.trim().is_empty() => Some(name.trim()),
            _ => None,
        }
    }
}

impl Default for KeyDialog {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::KeyDialog;

    /// Create waits for a name, and is sent once.
    #[test]
    fn a_key_is_made_once_and_only_with_a_name() {
        assert_eq!(KeyDialog::new().name_to_create(), None);
        let blank = KeyDialog::Naming {
            name: "   ".to_string(),
            creating: false,
        };
        assert_eq!(blank.name_to_create(), None);
        let named = KeyDialog::Naming {
            name: " Zed ".to_string(),
            creating: false,
        };
        assert_eq!(named.name_to_create(), Some("Zed"));
        let sent = KeyDialog::Naming {
            name: "Zed".to_string(),
            creating: true,
        };
        assert_eq!(sent.name_to_create(), None);
    }
}
