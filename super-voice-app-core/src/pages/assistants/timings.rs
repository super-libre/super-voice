// SPDX-License-Identifier: GPL-3.0-only
//! What an assistant's page shows of how long its exchanges take, from the
//! daemon's `GET /v1/assistants/{id}/timings`.
//!
//! The Timings tab answers one question: is Super Voice slow, or the
//! assistant? So each wait is listed under whose time it is, with its
//! typical time (the median) and its slow one (the 90th percentile). A chart
//! shows one wait's last times, the newest on the right, from every exchange
//! the daemon keeps; the last exchanges follow, filtered by session, a value
//! past the slow mark marked.
//!
//! A wait that began with its model out of memory includes the model's
//! load, so it is told apart: the daemon says where the model stood as each
//! wait began, and splits each wait's times the same way. Where a wait has
//! both, the page gives the times with the model loaded, and those with it
//! idle on a line of their own ([`Shown`]); an exchange's time and the
//! chart's bar say when the model was idle ([`Start`]).
//!
//! The list's rows say each connected assistant's sessions in a few words
//! ([`SessionsSummary`]).

use super_voice_shared::models::assistant_timings::{
    AssistantTimings, Exchange, ModelState, RECENT_EXCHANGES, TimingSplit, TimingStat,
    TimingSummary,
};
use super_voice_shared::models::assistants::{AssistantId, AssistantSession};

use crate::state::assistants::{AssistantsState, SessionFilter, Wait};

/// Whose time a wait is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// Super Voice's: its models set it.
    SuperVoice,
    /// The assistant's own.
    Assistant,
}

/// The waits a narrow window's chart offers: the three that come with most
/// exchanges.
pub const NARROW_WAITS: [Wait; 3] = [Wait::ReplyStarts, Wait::Transcript, Wait::Answer];

impl Owner {
    /// Whose time `wait` is.
    #[must_use]
    pub const fn of(wait: Wait) -> Self {
        match wait {
            Wait::Answer => Self::Assistant,
            _ => Self::SuperVoice,
        }
    }
}

/// Where a wait's model stood as the wait began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Loaded: the wait is the model's work alone.
    Loaded,
    /// Idle: it had to load first.
    Idle,
    /// Not loaded yet: it had to load first.
    NotLoaded,
    /// Not known, as for a wait timed before the daemon said.
    Unknown,
}

impl Start {
    /// How a wait began with its model at `model`, when that is known.
    #[must_use]
    pub const fn of(model: Option<ModelState>) -> Self {
        match model {
            Some(ModelState::Idle) => Self::Idle,
            Some(ModelState::NotLoaded) => Self::NotLoaded,
            Some(ModelState::Loaded) => Self::Loaded,
            None => Self::Unknown,
        }
    }

    /// How `wait` began in `exchange`.
    #[must_use]
    pub const fn in_exchange(wait: Wait, exchange: &Exchange) -> Self {
        Self::of(wait.model(exchange))
    }

    /// Whether the model had to load first, which the page marks.
    #[must_use]
    pub const fn had_to_load(self) -> bool {
        matches!(self, Self::Idle | Self::NotLoaded)
    }
}

/// A wait's times as the page gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// The typical and slow times: those with the model loaded when some
    /// waits began idle and some loaded, else all of them.
    pub typical_ms: u64,
    pub slow_ms: u64,
    /// The times of the waits that began with the model idle, given apart.
    pub idle: Option<TimingSplit>,
    /// How many waits began with the model idle.
    pub idle_count: usize,
    pub count: usize,
}

/// How the page gives `stat`.
#[must_use]
pub fn shown(stat: TimingStat) -> Shown {
    let apart = stat.loaded.zip(stat.idle).filter(|_| stat.idle_count > 0);
    let (main, idle) = match apart {
        Some((loaded, idle)) => (loaded, Some(idle)),
        None => (
            TimingSplit {
                median_ms: stat.median_ms,
                p90_ms: stat.p90_ms,
            },
            None,
        ),
    };
    Shown {
        typical_ms: main.median_ms,
        slow_ms: main.p90_ms,
        idle,
        idle_count: stat.idle_count,
        count: stat.count,
    }
}

/// The waits the chart's segmented control offers: every one in a wide
/// window; in a narrow one the three that come most, and `chosen` in its
/// place among them when it is another, so the pick always shows.
#[must_use]
pub fn chart_waits(narrow: bool, chosen: Wait) -> Vec<Wait> {
    if !narrow {
        return Wait::ALL.to_vec();
    }
    Wait::ALL
        .into_iter()
        .filter(|wait| NARROW_WAITS.contains(wait) || *wait == chosen)
        .collect()
}

/// One bar of the chart: one exchange's time for the wait shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    /// When the exchange was, in RFC 3339.
    pub at: String,
    /// The session's id, when it said one.
    pub session: Option<String>,
    pub ms: u64,
    /// Where the model stood as the wait began.
    pub start: Start,
}

/// The chart of `wait` over its last times, the oldest first, so the newest
/// is on the right: those the daemon gives for the wait, from every exchange
/// it keeps. A daemon older than that gives none, so they are found among
/// the last exchanges, the few that have the wait.
#[must_use]
pub fn bars(timings: &AssistantTimings, wait: Wait) -> Vec<Bar> {
    let Some(waits) = &timings.waits else {
        return timings
            .exchanges
            .iter()
            .rev()
            .filter_map(|exchange| {
                wait.of(exchange).map(|ms| Bar {
                    at: at(exchange).to_string(),
                    session: session(exchange).map(str::to_string),
                    ms,
                    start: Start::in_exchange(wait, exchange),
                })
            })
            .collect();
    };
    wait.recent(waits)
        .iter()
        .rev()
        .map(|time| Bar {
            at: time.at.clone(),
            session: time.session.clone(),
            ms: time.ms,
            start: Start::of(time.model),
        })
        .collect()
}

/// The chart's slots, one for each of the wait's last times the daemon
/// gives ([`RECENT_EXCHANGES`]): the bars at the right end, the newest last,
/// and empty slots on the left for the times still to come. Each bar keeps
/// its width and place as the times fill the chart.
#[must_use]
pub fn chart_slots(timings: &AssistantTimings, wait: Wait) -> Vec<Option<Bar>> {
    let bars = bars(timings, wait);
    let empty = RECENT_EXCHANGES.saturating_sub(bars.len());
    let older = bars.len().saturating_sub(RECENT_EXCHANGES);
    std::iter::repeat_n(None, empty)
        .chain(bars.into_iter().skip(older).map(Some))
        .collect()
}

/// How many exchanges the summary is of.
#[must_use]
pub const fn exchanges_counted(summary: &TimingSummary) -> usize {
    summary.turns + summary.listens + summary.speaks
}

/// What an exchange was, as the last exchanges name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeKind {
    /// A prompt the user said aloud, and the reply.
    SpokenPrompt,
    /// A prompt the user typed, and the reply.
    TypedPrompt,
    /// A reply with no prompt before it, like a task working on its own.
    ReplyAlone,
    /// A `listen` after a question, that heard the user.
    AskedYou,
    /// A `listen` with no question, that heard the user.
    Listened,
    /// A `listen` that heard no speech.
    HeardNothing,
    /// A `speak`: a status update, neither a reply nor a question.
    Status,
}

impl ExchangeKind {
    /// What `exchange` was.
    #[must_use]
    pub const fn of(exchange: &Exchange) -> Self {
        match exchange {
            Exchange::Turn {
                answer_ms: None, ..
            } => Self::ReplyAlone,
            Exchange::Turn { spoken: true, .. } => Self::SpokenPrompt,
            Exchange::Turn { .. } => Self::TypedPrompt,
            Exchange::Listen { heard: false, .. } => Self::HeardNothing,
            Exchange::Listen { asked: true, .. } => Self::AskedYou,
            Exchange::Listen { .. } => Self::Listened,
            Exchange::Speak { .. } => Self::Status,
        }
    }
}

/// A time in the last exchanges, whether it is slow, which the page marks
/// (never by colour alone), and where its model stood as it began.
///
/// Slow is longer than nine in ten of its wait begun the same way: a wait
/// that began with the model idle is weighed against the others that did,
/// so the load it includes does not make it slow on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Figure {
    pub ms: u64,
    pub slow: bool,
    pub start: Start,
}

/// One of the last exchanges, as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeRow {
    pub kind: ExchangeKind,
    /// When it was, in RFC 3339.
    pub at: String,
    /// Which session it was in.
    pub session: SessionLabel,
    /// How soon its speech started: the reply's, the question's, or the
    /// `speak`'s.
    pub speech_starts: Option<Figure>,
    pub transcript: Option<Figure>,
    pub answer: Option<Figure>,
}

/// The wait an exchange's speech starts in: the reply's, the question's or
/// the `speak`'s.
const fn speech_wait(exchange: &Exchange) -> Wait {
    match exchange {
        Exchange::Turn { .. } => Wait::ReplyStarts,
        Exchange::Listen { .. } => Wait::QuestionStarts,
        Exchange::Speak { .. } => Wait::StatusStarts,
    }
}

/// The last exchanges of `timings` that `filter` keeps, the newest first, as
/// their rows show them. `sessions` are the assistant's open ones.
#[must_use]
pub fn exchange_rows(
    timings: &AssistantTimings,
    filter: &SessionFilter,
    sessions: &[AssistantSession],
) -> Vec<ExchangeRow> {
    let figure = |wait: Wait, exchange: &Exchange| {
        let start = Start::in_exchange(wait, exchange);
        wait.of(exchange).map(|ms| Figure {
            ms,
            slow: wait
                .stat(&timings.summary)
                .is_some_and(|stat| ms > slow_mark(stat, start)),
            start,
        })
    };
    timings
        .exchanges
        .iter()
        .filter(|exchange| keeps(filter, session(exchange), sessions))
        .map(|exchange| ExchangeRow {
            kind: ExchangeKind::of(exchange),
            at: at(exchange).to_string(),
            session: session_label(session(exchange), sessions),
            speech_starts: figure(speech_wait(exchange), exchange),
            transcript: figure(Wait::Transcript, exchange),
            answer: figure(Wait::Answer, exchange),
        })
        .collect()
}

/// The time past which a wait that began as `start` is slow: the 90th
/// percentile of the waits begun the same way, or of all of them.
fn slow_mark(times: TimingStat, start: Start) -> u64 {
    let side = match start {
        Start::Loaded => times.loaded,
        Start::Idle | Start::NotLoaded => times.idle,
        Start::Unknown => None,
    };
    side.map_or(times.p90_ms, |side| side.p90_ms)
}

/// Whether `filter` keeps an exchange of `session`.
fn keeps(filter: &SessionFilter, session: Option<&str>, sessions: &[AssistantSession]) -> bool {
    match filter {
        SessionFilter::All => true,
        SessionFilter::Session(id) => session == Some(id.as_str()),
        SessionFilter::Ended => open_session(session, sessions).is_none(),
    }
}

/// The open session with the id `session`.
fn open_session<'a>(
    session: Option<&str>,
    sessions: &'a [AssistantSession],
) -> Option<&'a AssistantSession> {
    let session = session?;
    sessions.iter().find(|s| s.id.as_deref() == Some(session))
}

/// How an exchange's session is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionLabel {
    /// An open session, by its own name or its folder's.
    Named(String),
    /// An open session with neither: "Session".
    Unnamed,
    /// A session that has ended, or one that had no id.
    Ended,
}

/// How the session with the id `session` is named, among the assistant's
/// open `sessions`.
#[must_use]
pub fn session_label(session: Option<&str>, sessions: &[AssistantSession]) -> SessionLabel {
    match open_session(session, sessions) {
        None => SessionLabel::Ended,
        Some(open) => super::session_name(open).map_or(SessionLabel::Unnamed, SessionLabel::Named),
    }
}

/// What the last exchanges can be filtered by: all sessions, each open
/// session with exchanges among them, in the order the assistant lists
/// them, then the ended ones when there are any.
#[must_use]
pub fn session_choices(state: &AssistantsState, id: AssistantId) -> Vec<SessionFilter> {
    let mut choices = vec![SessionFilter::All];
    let Some(timings) = state.timings.get(&id) else {
        return choices;
    };
    let sessions = state
        .list
        .as_ref()
        .and_then(|list| list.assistants.iter().find(|a| a.id == id))
        .map_or(&[][..], |assistant| assistant.sessions.as_slice());
    for open in sessions {
        let Some(open_id) = open.id.as_deref() else {
            continue;
        };
        if timings
            .exchanges
            .iter()
            .any(|exchange| session(exchange) == Some(open_id))
        {
            choices.push(SessionFilter::Session(open_id.to_string()));
        }
    }
    if timings
        .exchanges
        .iter()
        .any(|exchange| open_session(session(exchange), sessions).is_none())
    {
        choices.push(SessionFilter::Ended);
    }
    choices
}

/// When an exchange was.
const fn at(exchange: &Exchange) -> &str {
    match exchange {
        Exchange::Turn { at, .. } | Exchange::Listen { at, .. } | Exchange::Speak { at, .. } => {
            at.as_str()
        }
    }
}

/// The id of an exchange's session, when it said one.
fn session(exchange: &Exchange) -> Option<&str> {
    match exchange {
        Exchange::Turn { session, .. }
        | Exchange::Listen { session, .. }
        | Exchange::Speak { session, .. } => session.as_deref(),
    }
}

/// What a connected assistant's row in the list says of its sessions: how
/// many are open, and how many of them speak right now. The session the
/// user talks to has a line of its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionsSummary {
    pub open: usize,
    pub speaking: usize,
}

/// The summary of an assistant's open `sessions`.
#[must_use]
pub fn sessions_summary(sessions: &[AssistantSession]) -> SessionsSummary {
    SessionsSummary {
        open: sessions.len(),
        // One state at a time: a session the user talks to is not speaking.
        speaking: sessions
            .iter()
            .filter(|s| s.speaking && !super::talked_to(s))
            .count(),
    }
}

#[cfg(test)]
mod tests;
