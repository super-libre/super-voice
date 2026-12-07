// SPDX-License-Identifier: GPL-3.0-only
//! The Assistants page: asking the daemon where each assistant stands,
//! connecting and disconnecting one, its switches, how long its exchanges
//! take, and the keys made by hand for other MCP clients.
//!
//! The page is a list of the assistants. A connected one opens a page of its
//! own in the list's place, with three tabs: its sessions, its timings and
//! its switches. What the Timings tab shows is worked out in [`timings`].
//!
//! The daemon answers every change with the whole list, so the page shows
//! what the configs now say. A switch moves at once, and the daemon's answer,
//! or the list read again after a failure, puts it where the daemon has it.

use chrono::{DateTime, Utc};
use super_voice_shared::models::assistant_timings::{AssistantTimings, TimingSummary};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantState, NewKey,
};

use crate::daemon::client::v1::assistants as client;
use crate::state::assistants::{
    AssistantTab, AssistantsState, ConnectDialog, KeyDialog, SessionFilter, Wait,
};

pub mod timings;

/// One of a connected assistant's switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    /// Show Talk above the prompt.
    ShowTalk,
    /// Send a dictated prompt on its own.
    AutosendDictatedPrompts,
    /// Say so when it needs the user.
    AnnounceWhenNeeded,
    /// Use the conversation as dictation's context.
    ConversationContext,
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The page was opened: read the list, and each assistant's timings.
    Reached,
    /// Read the list again.
    Refresh,
    /// The daemon's list, or why not.
    Loaded(Result<AssistantList, String>),
    /// How long an assistant's exchanges take, or why not. Boxed: it is
    /// many times the size of every other input.
    TimingsLoaded(AssistantId, Result<Box<AssistantTimings>, String>),
    /// Connect was pressed on an assistant's row: ask first.
    AskConnect(AssistantId),
    /// The question was called off.
    CancelConnect,
    /// The user said Connect.
    Connect,
    /// The daemon connected it, or why not.
    Connected(AssistantId, Result<AssistantList, String>),
    /// Disconnect was pressed.
    Disconnect(AssistantId),
    /// The daemon disconnected it, or why not.
    Disconnected(AssistantId, Result<AssistantList, String>),
    /// A switch was flipped.
    SetFlag(AssistantId, Flag, bool),
    /// The daemon stored it, or why not.
    FlagSaved(AssistantId, Result<AssistantList, String>),
    /// A connected assistant's page was opened, in the list's place.
    Open(AssistantId),
    /// Back to the list.
    Close,
    /// A tab of the assistant's page was picked.
    ShowTab(AssistantTab),
    /// A wait was picked for the Timings tab's chart, or its row in the table.
    ChooseWait(Wait),
    /// The last exchanges were filtered by session.
    FilterSessions(SessionFilter),
    /// Create key was pressed: ask for its name.
    AskKey,
    /// The key's name field changed.
    KeyNameChanged(String),
    /// The user said Create.
    CreateKey,
    /// The daemon made the key, or why not.
    KeyCreated(Result<NewKey, String>),
    /// The key dialog was closed.
    CloseKey,
    /// Remove was pressed on a key.
    RemoveKey(String),
    /// The daemon removed it, or why not.
    KeyRemoved(Result<AssistantList, String>),
}

/// What the app should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Read the list: [`run_list`].
    List,
    /// Read how long an assistant's exchanges take: [`run_timings`].
    Timings(AssistantId),
    Connect(AssistantId),
    Disconnect(AssistantId),
    SetFlag(AssistantId, Flag, bool),
    CreateKey(String),
    RemoveKey(String),
    /// Put the cursor in the key's name field.
    FocusKeyName,
}

/// Something to tell the user. The app says it in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    CouldNotLoad(String),
    CouldNotConnect(AssistantId, String),
    CouldNotDisconnect(AssistantId, String),
    CouldNotChange(AssistantId, String),
    CouldNotCreateKey(String),
    CouldNotRemoveKey(String),
}

impl Notice {
    /// Whether the notice is about what a dialog over the page is doing, and
    /// so is said in it: Connect, or making a key. Anything else, such as the
    /// list read every two seconds failing, is said in a toast and leaves the
    /// dialog as it is.
    #[must_use]
    pub const fn belongs_in_dialog(&self) -> bool {
        matches!(self, Self::CouldNotConnect(..) | Self::CouldNotCreateKey(_))
    }
}

/// What an input came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    /// Take the page's notice down.
    pub clear_notice: bool,
    pub notice: Option<Notice>,
}

impl Outcome {
    fn effect(effect: Effect) -> Self {
        Self {
            effects: vec![effect],
            ..Self::default()
        }
    }

    /// Start `effect` with the notice down.
    fn fresh(effect: Effect) -> Self {
        Self {
            effects: vec![effect],
            clear_notice: true,
            notice: None,
        }
    }

    fn cleared() -> Self {
        Self {
            clear_notice: true,
            ..Self::default()
        }
    }

    /// Say `notice`, and read the list again: what failed may have changed
    /// something.
    fn failed(notice: Notice) -> Self {
        Self {
            effects: vec![Effect::List],
            clear_notice: false,
            notice: Some(notice),
        }
    }
}

/// Take in `input`, and say what to do.
pub fn update(state: &mut AssistantsState, input: Input) -> Outcome {
    match input {
        Input::Reached => {
            state.timings_asked.clear();
            Outcome::effect(Effect::List)
        }
        Input::Refresh => Outcome::effect(Effect::List),
        Input::Loaded(Ok(list)) | Input::FlagSaved(_, Ok(list)) | Input::KeyRemoved(Ok(list)) => {
            if state.list.as_ref() != Some(&list) {
                let connected = list
                    .assistants
                    .iter()
                    .filter(|a| a.state == AssistantState::Connected)
                    .count();
                log::debug!(
                    "assistants: {connected} of {} connected, {} keys made by hand",
                    list.assistants.len(),
                    list.custom_keys.len()
                );
            }
            let effects = timings_to_read(state, &list);
            close_if_gone(state, &list);
            state.list = Some(list);
            Outcome {
                effects,
                ..Outcome::default()
            }
        }
        Input::TimingsLoaded(id, Ok(timings)) => {
            state.timings.insert(id, *timings);
            keep_filter_in_reach(state);
            Outcome::default()
        }
        // Not said: the page shows the timings only when it has them. Asked
        // again once the assistant is used.
        Input::TimingsLoaded(id, Err(e)) => {
            log::debug!("assistants: could not read {id}'s timings: {e}");
            Outcome::default()
        }
        Input::Loaded(Err(e)) => Outcome {
            notice: Some(Notice::CouldNotLoad(e)),
            ..Outcome::default()
        },
        Input::AskConnect(_)
        | Input::CancelConnect
        | Input::Connect
        | Input::Connected(..)
        | Input::Disconnect(_)
        | Input::Disconnected(..) => connection(state, input),
        Input::AskKey
        | Input::KeyNameChanged(_)
        | Input::CreateKey
        | Input::KeyCreated(_)
        | Input::CloseKey
        | Input::RemoveKey(_)
        | Input::KeyRemoved(Err(_)) => keys(state, input),
        Input::SetFlag(id, flag, on) => {
            if let Some(assistant) = state
                .list
                .as_mut()
                .and_then(|list| list.assistants.iter_mut().find(|a| a.id == id))
            {
                *match flag {
                    Flag::ShowTalk => &mut assistant.show_talk,
                    Flag::AutosendDictatedPrompts => &mut assistant.autosend_dictated_prompts,
                    Flag::AnnounceWhenNeeded => &mut assistant.announce_when_needed,
                    Flag::ConversationContext => &mut assistant.conversation_context,
                } = on;
            }
            Outcome::fresh(Effect::SetFlag(id, flag, on))
        }
        Input::FlagSaved(id, Err(e)) => Outcome::failed(Notice::CouldNotChange(id, e)),
        Input::Open(_)
        | Input::Close
        | Input::ShowTab(_)
        | Input::ChooseWait(_)
        | Input::FilterSessions(_) => navigation(state, input),
    }
}

/// Moving about the page: an assistant's page, its tabs, its chart's wait
/// and its exchanges' session.
fn navigation(state: &mut AssistantsState, input: Input) -> Outcome {
    match input {
        Input::Open(id) => {
            // Another assistant's page opens on its sessions, with all of
            // them; the wait picked stays, as it is the user's interest.
            if state.open != Some(id) {
                state.tab = AssistantTab::Sessions;
                state.session_filter = SessionFilter::All;
            }
            state.open = Some(id);
            Outcome::default()
        }
        Input::Close => {
            state.open = None;
            Outcome::default()
        }
        Input::ShowTab(tab) => {
            state.tab = tab;
            // The timings as they are now: read again as the tab opens.
            match state.open.filter(|_| tab == AssistantTab::Timings) {
                Some(id) => {
                    state.timings_asked.insert(id);
                    Outcome::effect(Effect::Timings(id))
                }
                None => Outcome::default(),
            }
        }
        Input::ChooseWait(wait) => {
            state.wait = wait;
            Outcome::default()
        }
        Input::FilterSessions(filter) => {
            state.session_filter = filter;
            keep_filter_in_reach(state);
            Outcome::default()
        }
        _ => Outcome::default(),
    }
}

/// Back to the list when the assistant whose page is open is no longer
/// connected, as when it was disconnected from elsewhere: its page has
/// nothing left to show.
fn close_if_gone(state: &mut AssistantsState, list: &AssistantList) {
    let Some(id) = state.open else {
        return;
    };
    let connected = list
        .assistants
        .iter()
        .any(|a| a.id == id && a.state == AssistantState::Connected);
    if !connected {
        state.open = None;
    }
}

/// All sessions again when the session the last exchanges are filtered by
/// has none left among them.
fn keep_filter_in_reach(state: &mut AssistantsState) {
    if state.session_filter == SessionFilter::All {
        return;
    }
    let choices = state.open.map(|id| timings::session_choices(state, id));
    if !choices.is_some_and(|choices| choices.contains(&state.session_filter)) {
        state.session_filter = SessionFilter::All;
    }
}

/// The timings to read now that the daemon says `list`: each connected
/// assistant's, unless they were asked for already and none of its sessions
/// has spoken or listened since. A disconnected assistant's are let go.
fn timings_to_read(state: &mut AssistantsState, list: &AssistantList) -> Vec<Effect> {
    /// When each of its sessions last spoke or listened.
    fn uses(assistant: &Assistant) -> Vec<Option<&str>> {
        assistant
            .sessions
            .iter()
            .map(|session| session.last_used_at.as_deref())
            .collect()
    }
    let mut effects = Vec::new();
    for assistant in &list.assistants {
        let id = assistant.id;
        if assistant.state != AssistantState::Connected {
            state.timings.remove(&id);
            state.timings_asked.remove(&id);
            continue;
        }
        let before = state
            .list
            .as_ref()
            .and_then(|list| list.assistants.iter().find(|a| a.id == id))
            .map(uses);
        if before.as_ref() != Some(&uses(assistant)) {
            state.timings_asked.remove(&id);
        }
        if state.timings_asked.insert(id) {
            effects.push(Effect::Timings(id));
        }
    }
    effects
}

/// Connecting and disconnecting.
fn connection(state: &mut AssistantsState, input: Input) -> Outcome {
    match input {
        Input::AskConnect(id) => {
            state.connect = Some(ConnectDialog {
                id,
                connecting: false,
            });
            Outcome::cleared()
        }
        // Not while it connects: the answer has to land in the dialog.
        Input::CancelConnect => {
            if state.connect.is_some_and(|d| !d.connecting) {
                state.connect = None;
                return Outcome::cleared();
            }
            Outcome::default()
        }
        Input::Connect => match state.connect.as_mut().filter(|d| !d.connecting) {
            Some(dialog) => {
                dialog.connecting = true;
                Outcome::fresh(Effect::Connect(dialog.id))
            }
            None => Outcome::default(),
        },
        Input::Connected(id, Ok(list)) => {
            state.list = Some(list);
            state.connect = None;
            state.connected_here.insert(id);
            Outcome::default()
        }
        // The dialog stays open and says why, so the user can try again.
        Input::Connected(id, Err(e)) => {
            if let Some(dialog) = state.connect.as_mut() {
                dialog.connecting = false;
            }
            Outcome::failed(Notice::CouldNotConnect(id, e))
        }
        // Once at a time per assistant: its button waits.
        Input::Disconnect(id) => {
            if state.disconnecting.insert(id) {
                Outcome::fresh(Effect::Disconnect(id))
            } else {
                Outcome::default()
            }
        }
        Input::Disconnected(id, result) => {
            state.disconnecting.remove(&id);
            state.connected_here.remove(&id);
            match result {
                Ok(list) => {
                    // Its timings go with it.
                    let effects = timings_to_read(state, &list);
                    state.list = Some(list);
                    // Its page has nothing left to show: back to the list.
                    if state.open == Some(id) {
                        state.open = None;
                    }
                    Outcome {
                        effects,
                        ..Outcome::default()
                    }
                }
                Err(e) => Outcome::failed(Notice::CouldNotDisconnect(id, e)),
            }
        }
        _ => Outcome::default(),
    }
}

/// The keys made by hand.
fn keys(state: &mut AssistantsState, input: Input) -> Outcome {
    match input {
        Input::AskKey => {
            state.key = Some(KeyDialog::new());
            Outcome::fresh(Effect::FocusKeyName)
        }
        Input::KeyNameChanged(name) => {
            if let Some(KeyDialog::Naming {
                name: field,
                creating: false,
            }) = state.key.as_mut()
            {
                *field = name;
            }
            Outcome::default()
        }
        Input::CreateKey => {
            let Some(name) = state
                .key
                .as_ref()
                .and_then(KeyDialog::name_to_create)
                .map(str::to_string)
            else {
                return Outcome::default();
            };
            if let Some(KeyDialog::Naming { creating, .. }) = state.key.as_mut() {
                *creating = true;
            }
            Outcome::fresh(Effect::CreateKey(name))
        }
        // The key, shown in the dialog this once, with the list read again
        // for its row; or why not, with the name kept.
        Input::KeyCreated(Ok(key)) => {
            state.key = Some(KeyDialog::Made(key));
            Outcome::effect(Effect::List)
        }
        Input::KeyCreated(Err(e)) => {
            if let Some(KeyDialog::Naming { creating, .. }) = state.key.as_mut() {
                *creating = false;
            }
            Outcome {
                notice: Some(Notice::CouldNotCreateKey(e)),
                ..Outcome::default()
            }
        }
        // Not while the key is being made: its answer has to land in the
        // dialog, or the key is lost.
        Input::CloseKey => {
            if matches!(state.key, Some(KeyDialog::Naming { creating: true, .. })) {
                return Outcome::default();
            }
            state.key = None;
            Outcome::cleared()
        }
        Input::RemoveKey(id) => Outcome::fresh(Effect::RemoveKey(id)),
        Input::KeyRemoved(Err(e)) => Outcome::failed(Notice::CouldNotRemoveKey(e)),
        _ => Outcome::default(),
    }
}

/// The switches an assistant has, in the order its page lists them: Talk is
/// only Claude Code's and `OpenCode`'s plugins'; only Claude Code's can send its
/// prompt box; the Antigravity CLI has no hook for when it needs the user.
#[must_use]
pub fn flags(id: AssistantId) -> Vec<Flag> {
    let mut flags = Vec::new();
    if matches!(id, AssistantId::ClaudeCode | AssistantId::OpenCode) {
        flags.push(Flag::ShowTalk);
    }
    if id == AssistantId::ClaudeCode {
        flags.push(Flag::AutosendDictatedPrompts);
    }
    if id != AssistantId::Antigravity {
        flags.push(Flag::AnnounceWhenNeeded);
    }
    flags.push(Flag::ConversationContext);
    flags
}

/// The two numbers an assistant's row in the list gives, each the typical
/// time: the median.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimingFact {
    /// How soon a reply read aloud starts: "Replies start in 0.8 s".
    RepliesStart(String),
    /// How long the assistant takes to answer: "Answers in 12 s".
    Answers(String),
}

/// What the list says of `summary`: how soon replies start, then how long
/// the assistant takes to answer. Only the ones there are times for; none
/// when nothing was timed.
#[must_use]
pub fn timing_facts(summary: &TimingSummary) -> Vec<TimingFact> {
    let mut facts = Vec::new();
    if let Some(stat) = summary.reply_first_audio {
        facts.push(TimingFact::RepliesStart(seconds_figure(stat.median_ms)));
    }
    if let Some(stat) = summary.answer {
        facts.push(TimingFact::Answers(seconds_figure(stat.median_ms)));
    }
    facts
}

/// `ms` in seconds as the page says it: to a tenth under ten seconds
/// (`0.8`, `2`), in whole seconds from ten (`12`).
#[must_use]
pub fn seconds_figure(ms: u64) -> String {
    let tenths = ms.saturating_add(50) / 100;
    if tenths >= 100 {
        (ms.saturating_add(500) / 1000).to_string()
    } else if tenths.is_multiple_of(10) {
        (tenths / 10).to_string()
    } else {
        format!("{}.{}", tenths / 10, tenths % 10)
    }
}

/// Whether an assistant reads every reply aloud, or only replies to what was
/// dictated to it.
#[must_use]
pub const fn reads_every_reply(id: AssistantId) -> bool {
    matches!(id, AssistantId::ClaudeCode | AssistantId::OpenCode)
}

/// Whether connecting installs a plugin, rather than writing Codex's config.
#[must_use]
pub const fn connects_with_a_plugin(id: AssistantId) -> bool {
    !matches!(id, AssistantId::Codex)
}

/// Whether `flag` is on for `assistant`.
#[must_use]
pub const fn flag_on(
    assistant: &super_voice_shared::models::assistants::Assistant,
    flag: Flag,
) -> bool {
    match flag {
        Flag::ShowTalk => assistant.show_talk,
        Flag::AutosendDictatedPrompts => assistant.autosend_dictated_prompts,
        Flag::AnnounceWhenNeeded => assistant.announce_when_needed,
        Flag::ConversationContext => assistant.conversation_context,
    }
}

/// What names a session: the name its assistant shows it by, like a Claude
/// Code session's title, else the last part of its folder. `None` when the
/// assistant says neither.
#[must_use]
pub fn session_name(
    session: &super_voice_shared::models::assistants::AssistantSession,
) -> Option<String> {
    session
        .name
        .clone()
        .or_else(|| session.folder.as_deref().map(folder_name))
}

/// The last part of a session's folder, which names it when it has no name
/// of its own.
#[must_use]
pub fn folder_name(folder: &str) -> String {
    std::path::Path::new(folder).file_name().map_or_else(
        || folder.to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// A folder as a terminal shows it: under the home folder, from `~`.
#[must_use]
pub fn shown_folder(folder: &str, home: Option<&std::path::Path>) -> String {
    home.and_then(|home| std::path::Path::new(folder).strip_prefix(home).ok())
        .map_or_else(
            || folder.to_string(),
            |rest| {
                if rest.as_os_str().is_empty() {
                    "~".to_string()
                } else {
                    format!("~/{}", rest.display())
                }
            },
        )
}

/// How long ago a session last spoke or listened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ago {
    /// Within the minute.
    Now,
    Minutes(i64),
    Hours(i64),
}

/// When a session last spoke or listened, as of `now`. Nothing before it
/// has, or for what is not a time. A clock a little ahead of the app's is
/// still now.
#[must_use]
pub fn used_ago(last_used_at: Option<&str>, now: DateTime<Utc>) -> Option<Ago> {
    let at = DateTime::parse_from_rfc3339(last_used_at?).ok()?;
    let minutes = (now - at.with_timezone(&Utc)).num_minutes().max(0);
    Some(match minutes {
        0 => Ago::Now,
        1..=59 => Ago::Minutes(minutes),
        _ => Ago::Hours(minutes / 60),
    })
}

/// [`used_ago`], as of now.
#[must_use]
pub fn used_ago_now(last_used_at: Option<&str>) -> Option<Ago> {
    used_ago(last_used_at, Utc::now())
}

/// When a key was made, as the page says it: today or yesterday at a time,
/// or the date and time for anything older, in the viewer's time zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MadeOn {
    /// Today, at this time (`09:42`).
    Today(String),
    /// Yesterday, at this time.
    Yesterday(String),
    /// Before then: `2026-11-16 11:03`.
    Earlier(String),
    /// Not a time the page can read: the daemon's words, as they came.
    Unread(String),
}

/// When a key made at `created_at` (RFC 3339) was made, as of `now`.
#[must_use]
pub fn made_on<Tz: chrono::TimeZone>(created_at: &str, now: &DateTime<Tz>) -> MadeOn {
    let Ok(at) = DateTime::parse_from_rfc3339(created_at) else {
        return MadeOn::Unread(created_at.to_string());
    };
    let at = at.with_timezone(&now.timezone()).naive_local();
    let today = now.naive_local().date();
    let time = at.format("%H:%M").to_string();
    if at.date() == today {
        MadeOn::Today(time)
    } else if today.pred_opt() == Some(at.date()) {
        MadeOn::Yesterday(time)
    } else {
        MadeOn::Earlier(at.format("%Y-%m-%d %H:%M").to_string())
    }
}

/// [`made_on`], as of now in the viewer's time zone.
#[must_use]
pub fn made_on_now(created_at: &str) -> MadeOn {
    made_on(created_at, &chrono::Local::now())
}

///
/// Said at trace, as the page reads it every 2 s while shown; a list that
/// changed is said at debug when it is taken in.
pub async fn run_list() -> Input {
    Input::Loaded(
        crate::daemon::client::quietly(client::list_assistants())
            .await
            .map_err(|e| e.to_string()),
    )
}

/// Read `id`'s timings. Said at trace, as the list is: the page reads them
/// again each time the assistant is used.
pub async fn run_timings(id: AssistantId) -> Input {
    Input::TimingsLoaded(
        id,
        crate::daemon::client::quietly(client::assistant_timings(id))
            .await
            .map(Box::new)
            .map_err(|e| e.to_string()),
    )
}

pub async fn run_connect(id: AssistantId) -> Input {
    Input::Connected(
        id,
        client::connect_assistant(id)
            .await
            .map_err(|e| e.to_string()),
    )
}

pub async fn run_disconnect(id: AssistantId) -> Input {
    Input::Disconnected(
        id,
        client::disconnect_assistant(id)
            .await
            .map_err(|e| e.to_string()),
    )
}

pub async fn run_set_flag(id: AssistantId, flag: Flag, on: bool) -> Input {
    let result = match flag {
        Flag::ShowTalk => client::set_show_talk(id, on).await,
        Flag::AutosendDictatedPrompts => client::set_autosend_dictated_prompts(id, on).await,
        Flag::AnnounceWhenNeeded => client::set_announce_when_needed(id, on).await,
        Flag::ConversationContext => client::set_conversation_context(id, on).await,
    };
    Input::FlagSaved(id, result.map_err(|e| e.to_string()))
}

pub async fn run_create_key(name: String) -> Input {
    Input::KeyCreated(client::create_key(name).await.map_err(|e| e.to_string()))
}

pub async fn run_remove_key(id: String) -> Input {
    Input::KeyRemoved(client::remove_key(id).await.map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests;
