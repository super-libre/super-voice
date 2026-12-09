// SPDX-License-Identifier: GPL-3.0-only
//! What an assistant's page shows of how long its exchanges take, from the
//! daemon's `GET /v1/assistants/{id}/timings`.
//!
//! The Timings tab answers one question: is Super Voice slow, or the
//! assistant? So each wait is listed under whose time it is, with its
//! typical time (the median) and its slow one (the 90th percentile). A chart
//! shows one wait exchange by exchange, the newest on the right; the last
//! exchanges follow, filtered by session, a value past the slow mark marked.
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

impl Wait {
    /// Every wait, in the order the page lists them.
    pub const ALL: [Self; 5] = [
        Self::ReplyStarts,
        Self::QuestionStarts,
        Self::StatusStarts,
        Self::Transcript,
        Self::Answer,
    ];

    /// The waits a narrow window's chart offers: the three that come with
    /// most exchanges.
    pub const NARROW: [Self; 3] = [Self::ReplyStarts, Self::Transcript, Self::Answer];

    /// Whose time it is.
    #[must_use]
    pub const fn owner(self) -> Owner {
        match self {
            Self::Answer => Owner::Assistant,
            _ => Owner::SuperVoice,
        }
    }

    /// Its typical and slow times over every exchange the daemon keeps.
    #[must_use]
    pub const fn stat(self, summary: &TimingSummary) -> Option<TimingStat> {
        match self {
            Self::ReplyStarts => summary.reply_first_audio,
            Self::QuestionStarts => summary.question_first_audio,
            Self::StatusStarts => summary.speak_first_audio,
            Self::Transcript => summary.transcript,
            Self::Answer => summary.answer,
        }
    }

    /// Where the model serving it stood as it began in `exchange`, when the
    /// daemon knows. The answer is the assistant's, with no model of ours.
    #[must_use]
    pub const fn model(self, exchange: &Exchange) -> Option<ModelState> {
        match (self, exchange) {
            (Self::ReplyStarts, Exchange::Turn { reply_model, .. }) => *reply_model,
            (Self::QuestionStarts, Exchange::Listen { question_model, .. }) => *question_model,
            (Self::StatusStarts, Exchange::Speak { speech_model, .. }) => *speech_model,
            (
                Self::Transcript,
                Exchange::Listen {
                    transcript_model, ..
                },
            ) => *transcript_model,
            _ => None,
        }
    }

    /// How it began in `exchange`.
    #[must_use]
    pub const fn start(self, exchange: &Exchange) -> Start {
        match self.model(exchange) {
            Some(ModelState::Idle) => Start::Idle,
            Some(ModelState::NotLoaded) => Start::NotLoaded,
            Some(ModelState::Loaded) => Start::Loaded,
            None => Start::Unknown,
        }
    }

    /// How long it took in `exchange`, when the exchange has it.
    #[must_use]
    pub const fn of(self, exchange: &Exchange) -> Option<u64> {
        match (self, exchange) {
            (
                Self::ReplyStarts,
                Exchange::Turn {
                    reply_first_audio_ms,
                    ..
                },
            ) => *reply_first_audio_ms,
            (
                Self::QuestionStarts,
                Exchange::Listen {
                    question_first_audio_ms,
                    ..
                },
            ) => *question_first_audio_ms,
            (Self::StatusStarts, Exchange::Speak { first_audio_ms, .. }) => *first_audio_ms,
            (Self::Transcript, Exchange::Listen { transcript_ms, .. }) => *transcript_ms,
            (Self::Answer, Exchange::Turn { answer_ms, .. }) => *answer_ms,
            _ => None,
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
        .filter(|wait| Wait::NARROW.contains(wait) || *wait == chosen)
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

/// The chart of `wait` over the last exchanges: each that has it, the oldest
/// first, so the newest is on the right.
#[must_use]
pub fn bars(timings: &AssistantTimings, wait: Wait) -> Vec<Bar> {
    timings
        .exchanges
        .iter()
        .rev()
        .filter_map(|exchange| {
            wait.of(exchange).map(|ms| Bar {
                at: at(exchange).to_string(),
                session: session(exchange).map(str::to_string),
                ms,
                start: wait.start(exchange),
            })
        })
        .collect()
}

/// The chart's slots, one for each of the last exchanges the daemon lists
/// ([`RECENT_EXCHANGES`]): the bars at the right end, the newest last, and
/// empty slots on the left for the exchanges still to come. Each bar keeps
/// its width and place as the exchanges fill the chart.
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
        let start = wait.start(exchange);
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
/// many are open, and how many of them listen or speak right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionsSummary {
    pub open: usize,
    pub listening: usize,
    pub speaking: usize,
}

/// The summary of an assistant's open `sessions`.
#[must_use]
pub fn sessions_summary(sessions: &[AssistantSession]) -> SessionsSummary {
    SessionsSummary {
        open: sessions.len(),
        listening: sessions.iter().filter(|s| s.listening).count(),
        speaking: sessions.iter().filter(|s| s.speaking).count(),
    }
}

#[cfg(test)]
mod tests;
