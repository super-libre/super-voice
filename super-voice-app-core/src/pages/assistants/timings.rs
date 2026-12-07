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
//! The list's rows say each connected assistant's sessions in a few words
//! ([`SessionsSummary`]).

use super_voice_shared::models::assistant_timings::{
    AssistantTimings, Exchange, TimingStat, TimingSummary,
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
        Self::OtherSpeechStarts,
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
            Self::OtherSpeechStarts => summary.speak_first_audio,
            Self::Transcript => summary.transcript,
            Self::Answer => summary.answer,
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
            (Self::OtherSpeechStarts, Exchange::Speak { first_audio_ms, .. }) => *first_audio_ms,
            (Self::Transcript, Exchange::Listen { transcript_ms, .. }) => *transcript_ms,
            (Self::Answer, Exchange::Turn { answer_ms, .. }) => *answer_ms,
            _ => None,
        }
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
            })
        })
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
    /// A `speak`.
    Spoke,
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
            Exchange::Speak { .. } => Self::Spoke,
        }
    }
}

/// A time in the last exchanges, and whether it is slow: longer than nine in
/// ten of its wait, which the page marks (never by colour alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Figure {
    pub ms: u64,
    pub slow: bool,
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
        Exchange::Speak { .. } => Wait::OtherSpeechStarts,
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
        wait.of(exchange).map(|ms| Figure {
            ms,
            slow: wait
                .stat(&timings.summary)
                .is_some_and(|stat| ms > stat.p90_ms),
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
