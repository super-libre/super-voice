// SPDX-License-Identifier: GPL-3.0-only

use super_voice_shared::models::assistant_timings::{
    AssistantTimings, Exchange, ModelState, RECENT_EXCHANGES, TimingSplit, TimingStat,
    TimingSummary,
};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantSession, AssistantState,
};

use super::*;

fn session(id: &str, name: Option<&str>) -> AssistantSession {
    AssistantSession {
        id: Some(id.into()),
        folder: None,
        name: name.map(Into::into),
        agents: 0,
        speaking: false,
        utterance_id: None,
        listening: false,
        dictating: false,
        muted: false,
        accepts_messages: false,
        started_at: "2026-12-07T08:00:00Z".into(),
        last_used_at: None,
        plugin_version: None,
    }
}

fn turn(at: &str, session: Option<&str>, answer_ms: Option<u64>, first: Option<u64>) -> Exchange {
    Exchange::Turn {
        at: at.into(),
        session: session.map(Into::into),
        spoken: true,
        answer_ms,
        read_aloud: first.is_some(),
        reply_first_audio_ms: first,
        reply_played_ms: first.map(|_| 3_000),
        reply_model: first.map(|_| ModelState::Loaded),
    }
}

fn listen(at: &str, session: Option<&str>, asked: bool, heard: bool) -> Exchange {
    Exchange::Listen {
        at: at.into(),
        session: session.map(Into::into),
        asked,
        question_first_audio_ms: asked.then_some(640),
        recording_ms: Some(4_200),
        transcript_ms: Some(410),
        heard,
        question_model: asked.then_some(ModelState::Loaded),
        transcript_model: Some(ModelState::Idle),
    }
}

fn speak(at: &str, session: Option<&str>, first: u64) -> Exchange {
    Exchange::Speak {
        at: at.into(),
        session: session.map(Into::into),
        first_audio_ms: Some(first),
        played_ms: Some(3_100),
        speech_model: None,
    }
}

/// The newest first, as the daemon answers them when it keeps only these.
fn timings(exchanges: Vec<Exchange>) -> AssistantTimings {
    let kept: Vec<Exchange> = exchanges.into_iter().rev().collect();
    AssistantTimings::of(&kept)
}

/// The newest first, as a daemon older than each wait's times answers.
fn older_timings(exchanges: Vec<Exchange>) -> AssistantTimings {
    AssistantTimings {
        summary: TimingSummary::of(&exchanges),
        exchanges,
        waits: None,
    }
}

/// Each wait is read from the exchanges that have it, and is the
/// assistant's own only for the answer.
#[test]
fn each_wait_is_read_from_its_exchanges() {
    let reply = turn("2026-12-07T09:42:00Z", None, Some(12_400), Some(820));
    let question = listen("2026-12-07T09:41:00Z", None, true, true);
    let other = speak("2026-12-07T09:40:00Z", None, 700);
    assert_eq!(Wait::ReplyStarts.of(&reply), Some(820));
    assert_eq!(Wait::Answer.of(&reply), Some(12_400));
    assert_eq!(Wait::Transcript.of(&reply), None);
    assert_eq!(Wait::QuestionStarts.of(&question), Some(640));
    assert_eq!(Wait::Transcript.of(&question), Some(410));
    assert_eq!(Wait::StatusStarts.of(&other), Some(700));
    assert_eq!(Wait::ReplyStarts.of(&other), None);

    let summary = TimingSummary::of(&[reply, question, other]);
    assert_eq!(
        Wait::ReplyStarts.stat(&summary).map(|s| s.median_ms),
        Some(820)
    );
    assert_eq!(Wait::Answer.stat(&summary).map(|s| s.count), Some(1));
    assert_eq!(exchanges_counted(&summary), 3);

    let owners: Vec<Owner> = Wait::ALL.into_iter().map(Owner::of).collect();
    assert_eq!(
        owners,
        [
            Owner::SuperVoice,
            Owner::SuperVoice,
            Owner::SuperVoice,
            Owner::SuperVoice,
            Owner::Assistant
        ]
    );
}

/// A wide window's chart offers every wait; a narrow one's three, and the
/// one picked in its place among them.
#[test]
fn a_narrow_chart_offers_three_waits_and_the_one_picked() {
    assert_eq!(chart_waits(false, Wait::Answer), Wait::ALL);
    assert_eq!(chart_waits(true, Wait::ReplyStarts), NARROW_WAITS);
    assert_eq!(
        chart_waits(true, Wait::QuestionStarts),
        [
            Wait::ReplyStarts,
            Wait::QuestionStarts,
            Wait::Transcript,
            Wait::Answer
        ]
    );
}

/// The chart has one bar per exchange with the wait, the oldest first, with
/// when it was and its session for the tooltip: from the wait's own times,
/// or from the last exchanges when an older daemon gives none.
#[test]
fn the_chart_has_the_newest_on_the_right() {
    let exchanges = vec![
        turn("2026-12-07T09:42:00Z", Some("s1"), Some(12_400), Some(820)),
        speak("2026-12-07T09:40:00Z", None, 700),
        turn(
            "2026-12-07T09:12:00Z",
            Some("s2"),
            Some(21_600),
            Some(3_840),
        ),
    ];
    for timings in [timings(exchanges.clone()), older_timings(exchanges)] {
        assert_eq!(
            bars(&timings, Wait::ReplyStarts),
            [
                Bar {
                    at: "2026-12-07T09:12:00Z".into(),
                    session: Some("s2".into()),
                    ms: 3_840,
                    start: Start::Loaded,
                },
                Bar {
                    at: "2026-12-07T09:42:00Z".into(),
                    session: Some("s1".into()),
                    ms: 820,
                    start: Start::Loaded,
                },
            ]
        );
        assert!(bars(&timings, Wait::Transcript).is_empty());
    }
}

/// A wait few of the last exchanges have fills its chart from the times
/// the daemon gives for it, from every exchange it keeps; an older daemon's
/// answer leaves it the few among the last exchanges.
#[test]
fn a_rare_wait_fills_its_chart_from_its_own_times() {
    let at = |minute: usize| format!("2026-12-07T{:02}:{:02}:00Z", 8 + minute / 60, minute % 60);
    // The oldest first: 60 `speak`s, the last one idle, then 45 turns with
    // 5 more `speak`s among them.
    let mut kept: Vec<Exchange> = (0..60)
        .map(|minute| speak(&at(minute), Some("s1"), 700))
        .collect();
    if let Some(Exchange::Speak { speech_model, .. }) = kept.last_mut() {
        *speech_model = Some(ModelState::Idle);
    }
    for minute in 60..110 {
        kept.push(if minute % 12 == 0 {
            speak(&at(minute), None, 650)
        } else {
            turn(&at(minute), None, Some(9_000), Some(800))
        });
    }
    let timings = AssistantTimings::of(&kept);
    let status = chart_slots(&timings, Wait::StatusStarts);
    assert_eq!(status.len(), RECENT_EXCHANGES);
    assert!(status.iter().all(Option::is_some), "a full chart");
    let newest = status.last().cloned().flatten().expect("the newest");
    assert_eq!((newest.at, newest.ms), (at(108), 650));
    let idle = status
        .iter()
        .flatten()
        .find(|bar| bar.at == at(59))
        .expect("the idle one");
    assert_eq!(
        (idle.start, idle.session.as_deref()),
        (Start::Idle, Some("s1"))
    );

    // An older daemon's answer has the last 50 exchanges alone: 5 of them
    // `speak`s.
    let older = older_timings(timings.exchanges);
    let status = chart_slots(&older, Wait::StatusStarts);
    assert_eq!(status.len(), RECENT_EXCHANGES);
    assert_eq!(status.iter().flatten().count(), 5);
    assert!(status[..RECENT_EXCHANGES - 5].iter().all(Option::is_none));
}

/// The chart has a slot for each of the last exchanges the daemon lists:
/// a few bars sit at the right, after empty slots, and a full chart has no
/// empty one.
#[test]
fn the_chart_keeps_a_slot_for_each_recent_exchange() {
    let at = |minute: usize| format!("2026-12-07T09:{minute:02}:00Z");
    let few = timings(
        (0..8)
            .rev()
            .map(|minute| turn(&at(minute), None, Some(10_000), Some(800)))
            .collect(),
    );
    let slots = chart_slots(&few, Wait::ReplyStarts);
    assert_eq!(slots.len(), RECENT_EXCHANGES);
    assert!(slots[..RECENT_EXCHANGES - 8].iter().all(Option::is_none));
    assert_eq!(
        slots[RECENT_EXCHANGES - 8..]
            .iter()
            .map(|slot| slot.as_ref().map(|bar| bar.at.clone()))
            .collect::<Vec<_>>(),
        (0..8).map(|minute| Some(at(minute))).collect::<Vec<_>>()
    );

    let full = timings(
        (0..RECENT_EXCHANGES)
            .rev()
            .map(|minute| turn(&at(minute), None, Some(10_000), Some(800)))
            .collect(),
    );
    let slots = chart_slots(&full, Wait::ReplyStarts);
    assert_eq!(slots.len(), RECENT_EXCHANGES);
    assert!(slots.iter().all(Option::is_some));
    assert_eq!(
        slots.last().cloned().flatten().map(|bar| bar.at),
        Some(at(RECENT_EXCHANGES - 1))
    );

    let none = chart_slots(&few, Wait::Transcript);
    assert!(none.iter().all(Option::is_none));
}

/// Each exchange is named by what it was.
#[test]
fn each_exchange_is_named_by_what_it_was() {
    let mut typed = turn("2026-12-07T09:42:00Z", None, Some(4_000), None);
    if let Exchange::Turn { spoken, .. } = &mut typed {
        *spoken = false;
    }
    assert_eq!(ExchangeKind::of(&typed), ExchangeKind::TypedPrompt);
    assert_eq!(
        ExchangeKind::of(&turn("2026-12-07T09:42:00Z", None, Some(4_000), None)),
        ExchangeKind::SpokenPrompt
    );
    assert_eq!(
        ExchangeKind::of(&turn("2026-12-07T09:42:00Z", None, None, Some(800))),
        ExchangeKind::ReplyAlone
    );
    assert_eq!(
        ExchangeKind::of(&listen("2026-12-07T09:42:00Z", None, true, true)),
        ExchangeKind::AskedYou
    );
    assert_eq!(
        ExchangeKind::of(&listen("2026-12-07T09:42:00Z", None, false, true)),
        ExchangeKind::Listened
    );
    assert_eq!(
        ExchangeKind::of(&listen("2026-12-07T09:42:00Z", None, true, false)),
        ExchangeKind::HeardNothing
    );
    assert_eq!(
        ExchangeKind::of(&speak("2026-12-07T09:42:00Z", None, 700)),
        ExchangeKind::Status
    );
}

/// The last exchanges name their session while it is open, and mark a time
/// past nine in ten of its wait as slow; the filter keeps one session's, or
/// the ended ones'.
#[test]
fn the_last_exchanges_are_filtered_and_marked() {
    // Ten reply starts: 800 ms nine times, then 3.8 s. The 90th percentile
    // is 800 ms, so only the 3.8 s is slow.
    let mut exchanges: Vec<Exchange> = (0..9)
        .map(|_| turn("2026-12-07T09:42:00Z", Some("s1"), Some(12_000), Some(800)))
        .collect();
    exchanges.insert(
        0,
        turn(
            "2026-12-07T09:43:00Z",
            Some("s2"),
            Some(12_000),
            Some(3_800),
        ),
    );
    exchanges.push(speak("2026-12-07T08:58:00Z", Some("gone"), 4_100));
    exchanges.push(listen("2026-12-07T08:50:00Z", None, false, false));
    let timings = timings(exchanges);
    let sessions = [
        session("s1", Some("Super Voice macOS")),
        session("s2", None),
    ];

    let all = exchange_rows(&timings, &SessionFilter::All, &sessions);
    assert_eq!(all.len(), 12);
    assert_eq!(all[0].session, SessionLabel::Unnamed);
    assert_eq!(
        all[0].speech_starts,
        Some(Figure {
            ms: 3_800,
            slow: true,
            start: Start::Loaded,
        })
    );
    assert_eq!(
        all[1].speech_starts,
        Some(Figure {
            ms: 800,
            slow: false,
            start: Start::Loaded,
        })
    );
    assert_eq!(
        all[1].session,
        SessionLabel::Named("Super Voice macOS".into())
    );
    assert_eq!(all[1].transcript, None);
    assert_eq!(all[10].kind, ExchangeKind::Status);
    assert_eq!(all[10].session, SessionLabel::Ended);
    // The only speak is its own typical and slow time.
    assert_eq!(all[10].speech_starts.map(|figure| figure.slow), Some(false));
    assert_eq!(all[11].kind, ExchangeKind::HeardNothing);
    assert_eq!(all[11].speech_starts, None);
    assert!(all[11].transcript.is_some());

    let one = exchange_rows(&timings, &SessionFilter::Session("s2".into()), &sessions);
    assert_eq!(one.len(), 1);
    let ended = exchange_rows(&timings, &SessionFilter::Ended, &sessions);
    assert_eq!(ended.len(), 2);
    assert!(ended.iter().all(|row| row.session == SessionLabel::Ended));
}

/// The filter offers all sessions, each open one with exchanges in the
/// assistant's order, then the ended ones when there are any.
#[test]
fn the_filter_offers_the_sessions_with_exchanges() {
    let mut state = AssistantsState {
        list: Some(AssistantList {
            assistants: vec![Assistant {
                id: AssistantId::ClaudeCode,
                state: AssistantState::Connected,
                announce_when_needed: false,
                conversation_context: false,
                show_talk: false,
                autosend_dictated_prompts: false,
                speaks_aloud: true,
                sessions: vec![
                    session("s1", None),
                    session("s2", None),
                    session("s3", None),
                ],
                plugin: None,
            }],
            custom_keys: Vec::new(),
            address: "http://127.0.0.1:7300/v1/mcp".into(),
            focus: None,
            muted: false,
        }),
        ..AssistantsState::default()
    };
    assert_eq!(
        session_choices(&state, AssistantId::ClaudeCode),
        [SessionFilter::All],
        "no timings yet"
    );
    state.timings.insert(
        AssistantId::ClaudeCode,
        timings(vec![
            speak("2026-12-07T09:40:00Z", Some("s3"), 700),
            speak("2026-12-07T09:39:00Z", Some("s1"), 700),
        ]),
    );
    assert_eq!(
        session_choices(&state, AssistantId::ClaudeCode),
        [
            SessionFilter::All,
            SessionFilter::Session("s1".into()),
            SessionFilter::Session("s3".into()),
        ]
    );
    state.timings.insert(
        AssistantId::ClaudeCode,
        timings(vec![speak("2026-12-07T09:40:00Z", None, 700)]),
    );
    assert_eq!(
        session_choices(&state, AssistantId::ClaudeCode),
        [SessionFilter::All, SessionFilter::Ended]
    );
}

/// A row in the list counts the open sessions, and those speaking: not one
/// the user talks to, which shows that instead.
#[test]
fn the_list_sums_up_the_sessions() {
    let mut listening = session("s1", None);
    listening.listening = true;
    let mut speaking = session("s2", None);
    speaking.speaking = true;
    let mut both = session("s3", None);
    both.speaking = true;
    both.dictating = true;
    assert_eq!(
        sessions_summary(&[listening, speaking, both, session("s4", None)]),
        SessionsSummary {
            open: 4,
            speaking: 1
        }
    );
    assert_eq!(sessions_summary(&[]), SessionsSummary::default());
}

/// Where the model stood as a wait began is read per wait: a listen's
/// question and transcript each have their own; the answer has none.
#[test]
fn each_wait_says_where_its_model_stood() {
    let heard = listen("2026-12-07T09:41:00Z", None, true, true);
    let start = Start::in_exchange;
    assert_eq!(start(Wait::QuestionStarts, &heard), Start::Loaded);
    assert_eq!(start(Wait::Transcript, &heard), Start::Idle);
    assert!(start(Wait::Transcript, &heard).had_to_load());
    let reply = turn("2026-12-07T09:42:00Z", None, Some(9_000), Some(800));
    assert_eq!(start(Wait::Answer, &reply), Start::Unknown);
    assert_eq!(
        start(
            Wait::StatusStarts,
            &speak("2026-12-07T09:40:00Z", None, 700)
        ),
        Start::Unknown
    );
    assert_eq!(Start::of(Some(ModelState::NotLoaded)), Start::NotLoaded);
    assert!(!Start::Unknown.had_to_load());
    assert!(Start::NotLoaded.had_to_load());
}

/// With waits begun both idle and loaded, the page gives the loaded ones'
/// times and the idle ones' apart; else every wait's, together.
#[test]
fn idle_starts_are_given_apart() {
    let split = |median_ms, p90_ms| TimingSplit { median_ms, p90_ms };
    let stat = TimingStat {
        count: 10,
        median_ms: 900,
        p90_ms: 3_800,
        idle_count: 2,
        loaded: Some(split(820, 1_100)),
        idle: Some(split(3_400, 3_800)),
    };
    assert_eq!(
        shown(stat),
        Shown {
            typical_ms: 820,
            slow_ms: 1_100,
            idle: Some(split(3_400, 3_800)),
            idle_count: 2,
            count: 10,
        }
    );
    let all_loaded = TimingStat {
        idle_count: 0,
        idle: None,
        ..stat
    };
    assert_eq!(
        (shown(all_loaded).typical_ms, shown(all_loaded).idle),
        (900, None)
    );
    let all_idle = TimingStat {
        loaded: None,
        idle_count: 10,
        ..stat
    };
    assert_eq!(
        (shown(all_idle).typical_ms, shown(all_idle).idle_count),
        (900, 10)
    );
}

/// A time is slow against the waits begun the same way: an idle start is
/// weighed against the other idle ones, not the loaded ones.
#[test]
fn an_idle_start_is_slow_only_among_idle_ones() {
    let reply = |ms, model| Exchange::Turn {
        at: "2026-12-07T09:42:00Z".into(),
        session: None,
        spoken: true,
        answer_ms: Some(9_000),
        read_aloud: true,
        reply_first_audio_ms: Some(ms),
        reply_played_ms: Some(3_000),
        reply_model: Some(model),
    };
    let mut exchanges: Vec<Exchange> = (0..9).map(|_| reply(800, ModelState::Loaded)).collect();
    exchanges.push(reply(3_400, ModelState::Idle));
    exchanges.push(reply(3_500, ModelState::Idle));
    exchanges.push(reply(1_500, ModelState::Loaded));
    let rows = exchange_rows(&timings(exchanges), &SessionFilter::All, &[]);
    let figures: Vec<(u64, bool, Start)> = rows
        .iter()
        .filter_map(|row| row.speech_starts)
        .map(|f| (f.ms, f.slow, f.start))
        .collect();
    assert_eq!(figures[0], (800, false, Start::Loaded));
    assert_eq!(figures[9], (3_400, false, Start::Idle));
    assert_eq!(figures[10], (3_500, false, Start::Idle));
    assert_eq!(figures[11], (1_500, true, Start::Loaded));
}
