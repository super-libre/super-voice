// SPDX-License-Identifier: GPL-3.0-only
//! How long an AI assistant's exchanges with the user take, as the daemon
//! times them: how soon a reply read aloud starts, how long the assistant
//! takes to answer, how long the user spoke and how soon their words were
//! written down. The numbers behind latency work, per assistant.
//!
//! An [`Exchange`] holds only times, durations, counts and yes or no: never
//! what the user or the assistant said. The daemon keeps each assistant's
//! last few hundred, and `GET /v1/assistants/{id}/timings` answers the
//! recent ones with a [`TimingSummary`] of all it keeps.

use serde::{Deserialize, Serialize};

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
    },
}

/// One number over many exchanges: how many had it, its median, and its
/// 90th percentile, both by nearest rank (a value that was measured).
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
}

impl TimingStat {
    /// The stat of `values`, or `None` when there are none.
    #[must_use]
    pub fn of(mut values: Vec<u64>) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        values.sort_unstable();
        Some(Self {
            count: values.len(),
            median_ms: nearest_rank(&values, 50),
            p90_ms: nearest_rank(&values, 90),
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
    /// How long the assistant took to answer a prompt.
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
    /// How long a `listen` recorded.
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
        let mut answer = Vec::new();
        let mut reply_first_audio = Vec::new();
        let mut reply_played = Vec::new();
        let mut question_first_audio = Vec::new();
        let mut recording = Vec::new();
        let mut transcript = Vec::new();
        let mut speak_first_audio = Vec::new();
        for exchange in exchanges {
            match exchange {
                Exchange::Turn {
                    spoken,
                    answer_ms,
                    reply_first_audio_ms,
                    reply_played_ms,
                    ..
                } => {
                    summary.turns += 1;
                    summary.spoken_turns += usize::from(*spoken);
                    answer.extend(*answer_ms);
                    reply_first_audio.extend(*reply_first_audio_ms);
                    reply_played.extend(*reply_played_ms);
                }
                Exchange::Listen {
                    question_first_audio_ms,
                    recording_ms,
                    transcript_ms,
                    heard,
                    ..
                } => {
                    summary.listens += 1;
                    summary.listens_heard += usize::from(*heard);
                    question_first_audio.extend(*question_first_audio_ms);
                    recording.extend(*recording_ms);
                    transcript.extend(*transcript_ms);
                }
                Exchange::Speak { first_audio_ms, .. } => {
                    summary.speaks += 1;
                    speak_first_audio.extend(*first_audio_ms);
                }
            }
        }
        summary.answer = TimingStat::of(answer);
        summary.reply_first_audio = TimingStat::of(reply_first_audio);
        summary.reply_played = TimingStat::of(reply_played);
        summary.question_first_audio = TimingStat::of(question_first_audio);
        summary.recording = TimingStat::of(recording);
        summary.transcript = TimingStat::of(transcript);
        summary.speak_first_audio = TimingStat::of(speak_first_audio);
        summary
    }

    /// Whether there is anything to show: no exchange was timed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.turns == 0 && self.listens == 0 && self.speaks == 0
    }
}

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
        }
    }

    /// The median and the 90th percentile are values that were measured,
    /// by nearest rank.
    #[test]
    fn a_stat_is_by_nearest_rank() {
        assert_eq!(TimingStat::of(Vec::new()), None);
        assert_eq!(
            TimingStat::of(vec![700]),
            Some(TimingStat {
                count: 1,
                median_ms: 700,
                p90_ms: 700
            })
        );
        // 1 to 10, in any order.
        let stat = TimingStat::of(vec![5, 1, 9, 2, 10, 3, 8, 4, 7, 6]).expect("a stat");
        assert_eq!((stat.count, stat.median_ms, stat.p90_ms), (10, 5, 9));
        let stat = TimingStat::of(vec![400, 100, 300, 200]).expect("a stat");
        assert_eq!((stat.median_ms, stat.p90_ms), (200, 400));
        let stat = TimingStat::of((1..=20).collect()).expect("a stat");
        assert_eq!((stat.median_ms, stat.p90_ms), (10, 18));
    }

    /// Each number is summed up over the exchanges that have it.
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
            },
            Exchange::Listen {
                at: "2026-12-07T09:41:52Z".into(),
                session: None,
                asked: false,
                question_first_audio_ms: None,
                recording_ms: Some(2_000),
                transcript_ms: Some(50),
                heard: false,
            },
            Exchange::Speak {
                at: "2026-12-07T09:40:03Z".into(),
                session: None,
                first_audio_ms: Some(700),
                played_ms: Some(3_100),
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
        assert_eq!(
            summary.answer.map(|s| (s.count, s.median_ms)),
            Some((2, 4_000))
        );
        assert_eq!(
            summary
                .reply_first_audio
                .map(|s| (s.count, s.median_ms, s.p90_ms)),
            Some((2, 800, 1_000))
        );
        assert_eq!(summary.question_first_audio.map(|s| s.count), Some(1));
        assert_eq!(summary.transcript.map(|s| s.median_ms), Some(50));
        assert_eq!(summary.speak_first_audio.map(|s| s.median_ms), Some(700));
        assert!(!summary.is_empty());
        assert!(TimingSummary::of(&[]).is_empty());
        assert_eq!(TimingSummary::of(&[]).answer, None);
    }

    /// An exchange crosses the wire by its kind, without the times it has
    /// not got.
    #[test]
    fn an_exchange_crosses_the_wire_by_its_kind() {
        let speak = Exchange::Speak {
            at: "2026-12-07T09:40:03Z".into(),
            session: None,
            first_audio_ms: Some(700),
            played_ms: None,
        };
        let json = serde_json::to_value(&speak).expect("serializes");
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "speak",
                "at": "2026-12-07T09:40:03Z",
                "first_audio_ms": 700,
            })
        );
        let back: Exchange = serde_json::from_value(json).expect("deserializes");
        assert_eq!(back, speak);
    }
}
