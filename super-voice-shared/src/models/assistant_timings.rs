// SPDX-License-Identifier: GPL-3.0-only
//! How long an AI assistant's exchanges with the user take, as the daemon
//! times them: how soon a reply read aloud starts, how long the assistant
//! takes to answer, how long the user spoke and how soon their words were
//! written down. The numbers behind latency work, per assistant.
//!
//! An [`Exchange`] holds only times, durations, counts, yes or no, and where
//! the model serving each wait stood as it began ([`ModelState`]): never what
//! the user or the assistant said. The daemon keeps each assistant's
//! last few hundred, and `GET /v1/assistants/{id}/timings` answers the
//! recent ones with a [`TimingSummary`] of all it keeps.

use serde::{Deserialize, Serialize};

pub use crate::models::protocol::ModelState;

/// One exchange of an assistant's with the user, as the daemon timed it.
/// Every time is in milliseconds. One that could not be taken, like the first
/// audio of speech stopped before it played, is absent.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Exchange {
    /// A turn of the conversation: the user's prompt, and the assistant's
    /// reply to it, read aloud when the prompt was spoken.
    Turn {
        /// When the reply came, in RFC 3339.
        #[cfg_attr(feature = "openapi", schema(example = "2026-12-07T09:42:10Z"))]
        at: String,
        /// The session's id, as the assistant names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// Whether the user said the prompt aloud.
        spoken: bool,
        /// How long the assistant took to answer: from the prompt to the
        /// reply. Absent for a reply with no prompt before it, like one a
        /// task working on its own ends with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 12400))]
        answer_ms: Option<u64>,
        /// Whether the reply was read aloud.
        read_aloud: bool,
        /// From the reply to the first of it heard.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 820))]
        reply_first_audio_ms: Option<u64>,
        /// How long the reply played, to its end or until it was stopped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 6300))]
        reply_played_ms: Option<u64>,
        /// Where the text to speech model stood when the reply's speech was
        /// asked for. Absent when the reply was not read, or it is unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_model: Option<ModelState>,
    },
    /// A `listen`: the user recorded, after a question spoken first when the
    /// assistant asked one.
    Listen {
        /// When the user's words came back, in RFC 3339.
        #[cfg_attr(feature = "openapi", schema(example = "2026-12-07T09:41:52Z"))]
        at: String,
        /// The session's id, as the assistant names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// Whether a question was spoken first.
        asked: bool,
        /// From the question being asked to the first of it heard.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 640))]
        question_first_audio_ms: Option<u64>,
        /// How long the microphone recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 4200))]
        recording_ms: Option<u64>,
        /// From the end of the recording to the user's words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 410))]
        transcript_ms: Option<u64>,
        /// Whether speech was heard in the recording.
        heard: bool,
        /// Where the text to speech model stood when the question was
        /// asked. Absent with no question, or when it is unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question_model: Option<ModelState>,
        /// Where the speech to text model stood when the take began. Absent
        /// when it is unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript_model: Option<ModelState>,
    },
    /// A `speak`.
    Speak {
        /// When the speech ended, in RFC 3339.
        #[cfg_attr(feature = "openapi", schema(example = "2026-12-07T09:40:03Z"))]
        at: String,
        /// The session's id, as the assistant names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// From the call to the first of it heard.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 700))]
        first_audio_ms: Option<u64>,
        /// How long it played, to its end or until it was stopped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(example = 3100))]
        played_ms: Option<u64>,
        /// Where the text to speech model stood when the call came. Absent
        /// when it is unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speech_model: Option<ModelState>,
    },
}

/// One timed number of one exchange, with where the model serving its wait
/// stood as the wait began, when that is known.
pub type Sample = (u64, Option<ModelState>);

/// One number over many exchanges: how many had it, its median, and its
/// 90th percentile, both by nearest rank (a value that was measured); and the
/// same split by where the model serving the wait stood as it began.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimingStat {
    /// How many exchanges had the number.
    pub count: usize,
    /// Half took this long or less.
    #[cfg_attr(feature = "openapi", schema(example = 820))]
    pub median_ms: u64,
    /// Nine in ten took this long or less.
    #[cfg_attr(feature = "openapi", schema(example = 1450))]
    pub p90_ms: u64,
    /// How many began with the model `idle` or `not_loaded`.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(example = 2))]
    pub idle_count: usize,
    /// Those that began with the model `loaded`. Absent when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<TimingSplit>,
    /// Those that began with the model `idle` or `not_loaded`. Absent when
    /// none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<TimingSplit>,
}

/// The median and 90th percentile of some of a [`TimingStat`]'s values.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimingSplit {
    /// Half took this long or less.
    #[cfg_attr(feature = "openapi", schema(example = 3900))]
    pub median_ms: u64,
    /// Nine in ten took this long or less.
    #[cfg_attr(feature = "openapi", schema(example = 5200))]
    pub p90_ms: u64,
}

impl TimingSplit {
    /// The split of `values`, or `None` when there are none.
    fn of(mut values: Vec<u64>) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        values.sort_unstable();
        Some(Self {
            median_ms: nearest_rank(&values, 50),
            p90_ms: nearest_rank(&values, 90),
        })
    }
}

/// Whether a wait that began with the model `state` waited for it to load.
const fn began_idle(state: ModelState) -> bool {
    matches!(state, ModelState::Idle | ModelState::NotLoaded)
}

impl TimingStat {
    /// The stat of `samples`, or `None` when there are none. A sample whose
    /// model's state is unknown counts only in the whole.
    #[must_use]
    pub fn of(samples: &[Sample]) -> Option<Self> {
        let all = TimingSplit::of(samples.iter().map(|(ms, _)| *ms).collect())?;
        let split = |idle: bool| {
            TimingSplit::of(
                samples
                    .iter()
                    .filter(|(_, state)| state.is_some_and(|state| began_idle(state) == idle))
                    .map(|(ms, _)| *ms)
                    .collect(),
            )
        };
        Some(Self {
            count: samples.len(),
            median_ms: all.median_ms,
            p90_ms: all.p90_ms,
            idle_count: samples
                .iter()
                .filter(|(_, state)| state.is_some_and(began_idle))
                .count(),
            loaded: split(false),
            idle: split(true),
        })
    }
}

/// The value at `percent` of `sorted`, by nearest rank: the smallest value
/// that at least `percent` of them are no greater than.
fn nearest_rank(sorted: &[u64], percent: usize) -> u64 {
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted[rank - 1]
}

/// What an assistant's exchanges come to: how many of each, and the main
/// numbers' medians and 90th percentiles. A number no exchange had is
/// absent.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimingSummary {
    /// How many turns.
    pub turns: usize,
    /// How many of them the user spoke.
    pub spoken_turns: usize,
    /// How many `listen` calls recorded the user.
    pub listens: usize,
    /// How many of them heard speech.
    pub listens_heard: usize,
    /// How many `speak` calls were heard.
    pub speaks: usize,
    /// How long the assistant took to answer a prompt. No model of Super
    /// Voice's serves it, so it is never split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<TimingStat>,
    /// From a reply to the first of it heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_first_audio: Option<TimingStat>,
    /// How long a reply read aloud played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_played: Option<TimingStat>,
    /// From a `listen`'s question to the first of it heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_first_audio: Option<TimingStat>,
    /// How long a `listen` recorded. Never split: the recording does not
    /// wait for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<TimingStat>,
    /// From the end of a recording to the user's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<TimingStat>,
    /// From a `speak` to the first of it heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speak_first_audio: Option<TimingStat>,
}

impl TimingSummary {
    /// The summary of `exchanges`, in any order.
    #[must_use]
    pub fn of(exchanges: &[Exchange]) -> Self {
        let mut summary = Self::default();
        let mut answer: Vec<Sample> = Vec::new();
        let mut reply_first_audio: Vec<Sample> = Vec::new();
        let mut reply_played: Vec<Sample> = Vec::new();
        let mut question_first_audio: Vec<Sample> = Vec::new();
        let mut recording: Vec<Sample> = Vec::new();
        let mut transcript: Vec<Sample> = Vec::new();
        let mut speak_first_audio: Vec<Sample> = Vec::new();
        for exchange in exchanges {
            match exchange {
                Exchange::Turn {
                    spoken,
                    answer_ms,
                    reply_first_audio_ms,
                    reply_played_ms,
                    reply_model,
                    ..
                } => {
                    summary.turns += 1;
                    summary.spoken_turns += usize::from(*spoken);
                    answer.extend(answer_ms.map(|ms| (ms, None)));
                    reply_first_audio.extend(reply_first_audio_ms.map(|ms| (ms, *reply_model)));
                    reply_played.extend(reply_played_ms.map(|ms| (ms, *reply_model)));
                }
                Exchange::Listen {
                    question_first_audio_ms,
                    recording_ms,
                    transcript_ms,
                    heard,
                    question_model,
                    transcript_model,
                    ..
                } => {
                    summary.listens += 1;
                    summary.listens_heard += usize::from(*heard);
                    question_first_audio
                        .extend(question_first_audio_ms.map(|ms| (ms, *question_model)));
                    recording.extend(recording_ms.map(|ms| (ms, None)));
                    transcript.extend(transcript_ms.map(|ms| (ms, *transcript_model)));
                }
                Exchange::Speak {
                    first_audio_ms,
                    speech_model,
                    ..
                } => {
                    summary.speaks += 1;
                    speak_first_audio.extend(first_audio_ms.map(|ms| (ms, *speech_model)));
                }
            }
        }
        summary.answer = TimingStat::of(&answer);
        summary.reply_first_audio = TimingStat::of(&reply_first_audio);
        summary.reply_played = TimingStat::of(&reply_played);
        summary.question_first_audio = TimingStat::of(&question_first_audio);
        summary.recording = TimingStat::of(&recording);
        summary.transcript = TimingStat::of(&transcript);
        summary.speak_first_audio = TimingStat::of(&speak_first_audio);
        summary
    }

    /// Whether there is anything to show: no exchange was timed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.turns == 0 && self.listens == 0 && self.speaks == 0
    }
}

/// How many of an assistant's last exchanges `GET /assistants/{id}/timings`
/// lists.
pub const RECENT_EXCHANGES: usize = 50;

/// `GET /assistants/{id}/timings`: an assistant's recent exchanges, and the
/// summary of every one the daemon keeps.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AssistantTimings {
    /// The last exchanges, the newest first.
    pub exchanges: Vec<Exchange>,
    /// What every exchange kept comes to.
    pub summary: TimingSummary,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(spoken: bool, answer_ms: Option<u64>, first: Option<u64>) -> Exchange {
        Exchange::Turn {
            at: "2026-12-07T09:42:10Z".into(),
            session: Some("s1".into()),
            spoken,
            answer_ms,
            read_aloud: first.is_some(),
            reply_first_audio_ms: first,
            reply_played_ms: first.map(|_| 3000),
            reply_model: first.map(|_| ModelState::Loaded),
        }
    }

    /// Samples whose model's state is unknown.
    fn unknown(values: impl IntoIterator<Item = u64>) -> Vec<Sample> {
        values.into_iter().map(|ms| (ms, None)).collect()
    }

    /// The median and the 90th percentile are values that were measured,
    /// by nearest rank.
    #[test]
    fn a_stat_is_by_nearest_rank() {
        assert_eq!(TimingStat::of(&[]), None);
        assert_eq!(
            TimingStat::of(&unknown([700])),
            Some(TimingStat {
                count: 1,
                median_ms: 700,
                p90_ms: 700,
                idle_count: 0,
                loaded: None,
                idle: None,
            })
        );
        // 1 to 10, in any order.
        let stat = TimingStat::of(&unknown([5, 1, 9, 2, 10, 3, 8, 4, 7, 6])).expect("a stat");
        assert_eq!((stat.count, stat.median_ms, stat.p90_ms), (10, 5, 9));
        let stat = TimingStat::of(&unknown([400, 100, 300, 200])).expect("a stat");
        assert_eq!((stat.median_ms, stat.p90_ms), (200, 400));
        let stat = TimingStat::of(&unknown(1..=20)).expect("a stat");
        assert_eq!((stat.median_ms, stat.p90_ms), (10, 18));
    }

    /// A stat is split by where the model stood as each wait began: `idle`
    /// and `not_loaded` are idle starts, an unknown state counts only in the
    /// whole, and a side with no samples is absent.
    #[test]
    fn a_stat_is_split_by_the_models_state() {
        let samples = [
            (700, Some(ModelState::Loaded)),
            (900, Some(ModelState::Loaded)),
            (800, Some(ModelState::Loaded)),
            (4_000, Some(ModelState::Idle)),
            (6_000, Some(ModelState::NotLoaded)),
            (500, None),
        ];
        let stat = TimingStat::of(&samples).expect("a stat");
        assert_eq!((stat.count, stat.median_ms, stat.p90_ms), (6, 800, 6_000));
        assert_eq!(stat.idle_count, 2);
        assert_eq!(
            stat.loaded,
            Some(TimingSplit {
                median_ms: 800,
                p90_ms: 900
            })
        );
        assert_eq!(
            stat.idle,
            Some(TimingSplit {
                median_ms: 4_000,
                p90_ms: 6_000
            })
        );
        let warm = TimingStat::of(&[(700, Some(ModelState::Loaded))]).expect("a stat");
        assert_eq!((warm.idle_count, warm.idle), (0, None));
        let json = serde_json::to_value(warm).expect("serializes");
        assert_eq!(
            json,
            serde_json::json!({
                "count": 1, "median_ms": 700, "p90_ms": 700, "idle_count": 0,
                "loaded": { "median_ms": 700, "p90_ms": 700 },
            })
        );
    }

    /// Each number is summed up over the exchanges that have it, split by
    /// the state of the model serving its wait.
    #[test]
    fn a_summary_counts_each_kind_and_each_number() {
        let exchanges = [
            turn(true, Some(12_000), Some(800)),
            turn(true, None, Some(1_000)),
            turn(false, Some(4_000), None),
            Exchange::Listen {
                at: "2026-12-07T09:41:52Z".into(),
                session: None,
                asked: true,
                question_first_audio_ms: Some(600),
                recording_ms: Some(4_200),
                transcript_ms: Some(400),
                heard: true,
                question_model: Some(ModelState::Loaded),
                transcript_model: Some(ModelState::Idle),
            },
            Exchange::Listen {
                at: "2026-12-07T09:41:52Z".into(),
                session: None,
                asked: false,
                question_first_audio_ms: None,
                recording_ms: Some(2_000),
                transcript_ms: Some(50),
                heard: false,
                question_model: None,
                transcript_model: Some(ModelState::Loaded),
            },
            Exchange::Speak {
                at: "2026-12-07T09:40:03Z".into(),
                session: None,
                first_audio_ms: Some(700),
                played_ms: Some(3_100),
                speech_model: Some(ModelState::NotLoaded),
            },
        ];
        let summary = TimingSummary::of(&exchanges);
        assert_eq!(
            (
                summary.turns,
                summary.spoken_turns,
                summary.listens,
                summary.listens_heard,
                summary.speaks
            ),
            (3, 2, 2, 1, 1)
        );
        let answer = summary.answer.expect("answer");
        assert_eq!(
            (answer.count, answer.median_ms, answer.idle_count),
            (2, 4_000, 0)
        );
        assert_eq!((answer.loaded, answer.idle), (None, None));
        let reply = summary.reply_first_audio.expect("reply");
        assert_eq!(
            (reply.count, reply.median_ms, reply.p90_ms),
            (2, 800, 1_000)
        );
        assert_eq!(reply.loaded.map(|split| split.median_ms), Some(800));
        assert_eq!(reply.idle, None);
        assert_eq!(summary.question_first_audio.map(|s| s.count), Some(1));
        let transcript = summary.transcript.expect("transcript");
        assert_eq!((transcript.median_ms, transcript.idle_count), (50, 1));
        assert_eq!(transcript.idle.map(|split| split.median_ms), Some(400));
        assert_eq!(transcript.loaded.map(|split| split.median_ms), Some(50));
        assert_eq!(summary.recording.map(|s| s.idle_count), Some(0));
        let speak = summary.speak_first_audio.expect("speak");
        assert_eq!((speak.median_ms, speak.idle_count), (700, 1));
        assert!(!summary.is_empty());
        assert!(TimingSummary::of(&[]).is_empty());
        assert_eq!(TimingSummary::of(&[]).answer, None);
    }

    /// An exchange crosses the wire by its kind, without the times it has
    /// not got, and the model's state as the app shows it.
    #[test]
    fn an_exchange_crosses_the_wire_by_its_kind() {
        let speak = Exchange::Speak {
            at: "2026-12-07T09:40:03Z".into(),
            session: None,
            first_audio_ms: Some(700),
            played_ms: None,
            speech_model: Some(ModelState::NotLoaded),
        };
        let json = serde_json::to_value(&speak).expect("serializes");
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "speak",
                "at": "2026-12-07T09:40:03Z",
                "first_audio_ms": 700,
                "speech_model": "not_loaded",
            })
        );
        let back: Exchange = serde_json::from_value(json).expect("deserializes");
        assert_eq!(back, speak);
    }

    /// A line kept before the models' states were, reads with them unknown.
    #[test]
    fn an_older_line_reads_with_no_models_state() {
        let line = r#"{"kind":"listen","at":"2026-12-07T09:41:52.004Z","session":"s1","asked":true,"question_first_audio_ms":640,"recording_ms":4200,"transcript_ms":410,"heard":true}"#;
        let Exchange::Listen {
            question_model,
            transcript_model,
            transcript_ms,
            ..
        } = serde_json::from_str(line).expect("reads")
        else {
            panic!("a listen");
        };
        assert_eq!((question_model, transcript_model), (None, None));
        assert_eq!(transcript_ms, Some(410));
        let turn: Exchange = serde_json::from_str(
            r#"{"kind":"turn","at":"2026-12-07T09:42:10Z","spoken":true,"read_aloud":true,"reply_first_audio_ms":820}"#,
        )
        .expect("reads");
        assert!(matches!(
            turn,
            Exchange::Turn {
                reply_model: None,
                ..
            }
        ));
        let stat: TimingStat =
            serde_json::from_str(r#"{"count":1,"median_ms":820,"p90_ms":820}"#).expect("reads");
        assert_eq!((stat.idle_count, stat.loaded, stat.idle), (0, None, None));
    }
}
