// SPDX-License-Identifier: GPL-3.0-only

use std::path::Path;

use chrono::{TimeZone, Utc};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantSession, AssistantState,
};

use super::*;
use crate::state::assistants::{AssistantTab, SessionFilter, Wait};

fn list(state: AssistantState) -> AssistantList {
    AssistantList {
        assistants: vec![Assistant {
            id: AssistantId::ClaudeCode,
            state,
            announce_when_needed: false,
            conversation_context: false,
            show_talk: false,
            autosend_dictated_prompts: false,
            sessions: Vec::new(),
            plugin: None,
        }],
        custom_keys: Vec::new(),
        address: "http://127.0.0.1:7300/v1/mcp".to_string(),
    }
}

/// Connect is asked first, sent once, and a failure leaves the dialog up to
/// try again, with the list read again.
#[test]
fn connecting_asks_then_sends_once_and_survives_a_failure() {
    let mut state = AssistantsState::default();
    update(&mut state, Input::AskConnect(AssistantId::ClaudeCode));
    assert_eq!(
        update(&mut state, Input::Connect).effects,
        [Effect::Connect(AssistantId::ClaudeCode)]
    );
    assert!(
        update(&mut state, Input::Connect).effects.is_empty(),
        "once"
    );
    assert_eq!(
        update(&mut state, Input::CancelConnect),
        Outcome::default(),
        "not while it connects"
    );
    let failed = update(
        &mut state,
        Input::Connected(AssistantId::ClaudeCode, Err("no".into())),
    );
    assert_eq!(failed.effects, [Effect::List]);
    assert_eq!(
        failed.notice,
        Some(Notice::CouldNotConnect(
            AssistantId::ClaudeCode,
            "no".into()
        ))
    );
    assert!(state.connect.is_some_and(|d| !d.connecting));

    update(&mut state, Input::Connect);
    update(
        &mut state,
        Input::Connected(AssistantId::ClaudeCode, Ok(list(AssistantState::Connected))),
    );
    assert!(state.connect.is_none());
    assert!(state.connected_here.contains(&AssistantId::ClaudeCode));
}

/// A switch moves at once; the daemon's answer settles it.
#[test]
fn a_switch_moves_at_once() {
    let mut state = AssistantsState {
        list: Some(list(AssistantState::Connected)),
        ..AssistantsState::default()
    };
    let outcome = update(
        &mut state,
        Input::SetFlag(AssistantId::ClaudeCode, Flag::ShowTalk, true),
    );
    assert_eq!(
        outcome.effects,
        [Effect::SetFlag(
            AssistantId::ClaudeCode,
            Flag::ShowTalk,
            true
        )]
    );
    assert!(
        state
            .list
            .as_ref()
            .is_some_and(|l| l.assistants[0].show_talk)
    );
}

/// Disconnecting its open page goes back to the list.
#[test]
fn a_disconnect_closes_its_page() {
    let mut state = AssistantsState {
        open: Some(AssistantId::ClaudeCode),
        ..AssistantsState::default()
    };
    assert_eq!(
        update(&mut state, Input::Disconnect(AssistantId::ClaudeCode)).effects,
        [Effect::Disconnect(AssistantId::ClaudeCode)]
    );
    assert!(
        update(&mut state, Input::Disconnect(AssistantId::ClaudeCode))
            .effects
            .is_empty(),
        "its button waits"
    );
    update(
        &mut state,
        Input::Disconnected(AssistantId::ClaudeCode, Ok(list(AssistantState::Found))),
    );
    assert_eq!(state.open, None);
    assert!(state.disconnecting.is_empty());
}

/// A key is made once, under a name, and the dialog can't close while it is.
#[test]
fn a_key_is_made_once_and_kept_until_closed() {
    let mut state = AssistantsState::default();
    assert_eq!(
        update(&mut state, Input::AskKey).effects,
        [Effect::FocusKeyName]
    );
    assert!(
        update(&mut state, Input::CreateKey).effects.is_empty(),
        "no name"
    );
    update(&mut state, Input::KeyNameChanged(" Zed ".into()));
    assert_eq!(
        update(&mut state, Input::CreateKey).effects,
        [Effect::CreateKey("Zed".into())]
    );
    update(&mut state, Input::CloseKey);
    assert!(state.key.is_some(), "not while it is being made");
    let made = update(
        &mut state,
        Input::KeyCreated(Ok(NewKey {
            id: "k1".into(),
            name: "Zed".into(),
            key: "secret".into(),
            address: "http://127.0.0.1:7300/v1/mcp".into(),
        })),
    );
    assert_eq!(made.effects, [Effect::List]);
    assert!(matches!(state.key, Some(KeyDialog::Made(_))));
    update(&mut state, Input::CloseKey);
    assert!(state.key.is_none());
}

/// The list read every two seconds leaves an open dialog as it is: the key
/// shown once stays until it is closed, and a failed read is not the
/// dialog's to say.
#[test]
fn reading_the_list_again_leaves_an_open_dialog_alone() {
    let mut state = AssistantsState::default();
    update(&mut state, Input::AskKey);
    let key = NewKey {
        id: "k1".into(),
        name: "Zed".into(),
        key: "secret".into(),
        address: "http://127.0.0.1:7300/v1/mcp".into(),
    };
    update(&mut state, Input::KeyCreated(Ok(key.clone())));
    assert_eq!(update(&mut state, Input::Refresh).effects, [Effect::List]);
    update(
        &mut state,
        Input::Loaded(Ok(list(AssistantState::Connected))),
    );
    assert_eq!(state.key, Some(KeyDialog::Made(key)));
    let failed = update(&mut state, Input::Loaded(Err("rate_limited".into())));
    assert!(state.key.is_some());
    assert!(!failed.notice.expect("said").belongs_in_dialog());
    assert!(Notice::CouldNotCreateKey("no".into()).belongs_in_dialog());
    assert!(Notice::CouldNotConnect(AssistantId::Codex, "no".into()).belongs_in_dialog());
}

#[test]
fn each_assistant_has_its_own_switches() {
    assert_eq!(
        flags(AssistantId::ClaudeCode),
        [
            Flag::ShowTalk,
            Flag::AutosendDictatedPrompts,
            Flag::AnnounceWhenNeeded,
            Flag::ConversationContext
        ]
    );
    assert_eq!(
        flags(AssistantId::Codex),
        [Flag::AnnounceWhenNeeded, Flag::ConversationContext]
    );
    assert_eq!(flags(AssistantId::Antigravity), [Flag::ConversationContext]);
}

/// A session is named by its folder's last part, and shows the folder from
/// `~` when it is under the home folder.
#[test]
fn a_session_shows_its_folder() {
    let home = Some(Path::new("/home/me"));
    assert_eq!(folder_name("/home/me/super-voice"), "super-voice");
    assert_eq!(folder_name("/"), "/");
    assert_eq!(
        shown_folder("/home/me/super-libre/super-voice", home),
        "~/super-libre/super-voice"
    );
    assert_eq!(shown_folder("/home/me", home), "~");
    assert_eq!(shown_folder("/home/meta/x", home), "/home/meta/x");
    assert_eq!(shown_folder("/srv/site", None), "/srv/site");
}

/// A session is named by the name its assistant shows it by, else by its
/// folder's last part, as an older plugin's is.
#[test]
fn a_session_shows_its_name_else_its_folder() {
    let session = |name: Option<&str>, folder: Option<&str>| AssistantSession {
        id: Some("s1".into()),
        folder: folder.map(Into::into),
        name: name.map(Into::into),
        agents: 0,
        speaking: false,
        listening: false,
        started_at: "2026-11-25T09:15:00Z".into(),
        last_used_at: None,
        plugin_version: None,
    };
    assert_eq!(
        session_name(&session(
            Some("Super Voice macOS"),
            Some("/home/me/super-stt")
        ))
        .as_deref(),
        Some("Super Voice macOS")
    );
    assert_eq!(
        session_name(&session(None, Some("/home/me/super-stt"))).as_deref(),
        Some("super-stt")
    );
    assert_eq!(session_name(&session(None, None)), None);
}

/// When a session last spoke or listened reads as now, minutes or hours,
/// and as nothing before it has.
#[test]
fn a_session_shows_when_it_last_spoke_or_listened() {
    let now = Utc.with_ymd_and_hms(2026, 11, 20, 10, 0, 0).unwrap();
    assert_eq!(used_ago(Some("2026-11-20T09:59:30Z"), now), Some(Ago::Now));
    assert_eq!(
        used_ago(Some("2026-11-20T09:57:00Z"), now),
        Some(Ago::Minutes(3))
    );
    assert_eq!(
        used_ago(Some("2026-11-20T07:30:00Z"), now),
        Some(Ago::Hours(2))
    );
    assert_eq!(used_ago(Some("2026-11-20T10:00:05Z"), now), Some(Ago::Now));
    assert_eq!(used_ago(None, now), None);
    assert_eq!(used_ago(Some("soon"), now), None);
}

/// A key says when it was made: today or yesterday at a time, the date
/// before that, and the daemon's own words when they are not a time.
#[test]
fn a_key_says_when_it_was_made() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-11-25T15:00:00Z")
        .expect("a time")
        .with_timezone(&chrono::Utc);
    assert_eq!(
        made_on("2026-11-25T09:42:10Z", &now),
        MadeOn::Today("09:42".into())
    );
    assert_eq!(
        made_on("2026-11-24T22:25:00Z", &now),
        MadeOn::Yesterday("22:25".into())
    );
    assert_eq!(
        made_on("2026-11-16T11:03:00Z", &now),
        MadeOn::Earlier("2026-11-16 11:03".into())
    );
    assert_eq!(
        made_on("last week", &now),
        MadeOn::Unread("last week".into())
    );
}

/// A connected assistant's timings are read when the page is reached, and
/// again only once one of its sessions has spoken or listened; one that is
/// not connected has none, and loses what it had.
#[test]
fn timings_are_read_when_the_assistant_is_used() {
    use super_voice_shared::models::assistant_timings::{AssistantTimings, TimingSummary};
    let mut state = AssistantsState::default();
    assert_eq!(update(&mut state, Input::Reached).effects, [Effect::List]);
    let connected = list(AssistantState::Connected);
    assert_eq!(
        update(&mut state, Input::Loaded(Ok(connected.clone()))).effects,
        [Effect::Timings(AssistantId::ClaudeCode)]
    );
    // The list read again, as every two seconds.
    assert!(
        update(&mut state, Input::Loaded(Ok(connected.clone())))
            .effects
            .is_empty()
    );
    let summary = TimingSummary {
        turns: 1,
        ..TimingSummary::default()
    };
    let timings = AssistantTimings {
        exchanges: Vec::new(),
        summary,
    };
    let outcome = update(
        &mut state,
        Input::TimingsLoaded(AssistantId::ClaudeCode, Ok(Box::new(timings.clone()))),
    );
    assert_eq!(outcome, Outcome::default());
    assert_eq!(state.timings.get(&AssistantId::ClaudeCode), Some(&timings));

    // One of its sessions spoke.
    let mut used = connected.clone();
    used.assistants[0].sessions = vec![AssistantSession {
        id: Some("s1".into()),
        folder: None,
        name: None,
        agents: 0,
        speaking: true,
        listening: false,
        started_at: "2026-11-25T09:15:00Z".into(),
        last_used_at: Some("2026-11-25T09:16:00Z".into()),
        plugin_version: None,
    }];
    assert_eq!(
        update(&mut state, Input::Loaded(Ok(used.clone()))).effects,
        [Effect::Timings(AssistantId::ClaudeCode)]
    );
    // A failure is not said, and not asked again until it is used.
    let failed = update(
        &mut state,
        Input::TimingsLoaded(AssistantId::ClaudeCode, Err("gone".into())),
    );
    assert_eq!(failed, Outcome::default());
    assert!(
        update(&mut state, Input::Loaded(Ok(used)))
            .effects
            .is_empty()
    );
    // Reached again, it is read again.
    update(&mut state, Input::Reached);
    assert_eq!(
        update(&mut state, Input::Loaded(Ok(connected))).effects,
        [Effect::Timings(AssistantId::ClaudeCode)]
    );

    assert!(
        update(&mut state, Input::Loaded(Ok(list(AssistantState::Found))))
            .effects
            .is_empty()
    );
    assert!(state.timings.is_empty());
}

/// The list says how soon replies start and how long the assistant answers
/// in, each by its median, and only those it has times for.
#[test]
fn timings_are_said_by_their_medians() {
    use super_voice_shared::models::assistant_timings::{TimingStat, TimingSummary};
    let stat = |median_ms| {
        Some(TimingStat {
            count: 3,
            median_ms,
            p90_ms: median_ms * 2,
            idle_count: 0,
            loaded: None,
            idle: None,
        })
    };
    let summary = TimingSummary {
        turns: 3,
        answer: stat(12_400),
        reply_first_audio: stat(820),
        transcript: stat(400),
        recording: stat(4_000),
        ..TimingSummary::default()
    };
    assert_eq!(
        timing_facts(&summary),
        [
            TimingFact::RepliesStart("0.8".into()),
            TimingFact::Answers("12".into()),
        ]
    );
    let typed_only = TimingSummary {
        answer: stat(3_000),
        ..TimingSummary::default()
    };
    assert_eq!(timing_facts(&typed_only), [TimingFact::Answers("3".into())]);
    assert!(timing_facts(&TimingSummary::default()).is_empty());

    assert_eq!(seconds_figure(0), "0");
    assert_eq!(seconds_figure(49), "0");
    assert_eq!(seconds_figure(50), "0.1");
    assert_eq!(seconds_figure(2_000), "2");
    assert_eq!(seconds_figure(9_940), "9.9");
    assert_eq!(seconds_figure(9_960), "10");
    assert_eq!(seconds_figure(12_400), "12");
    assert_eq!(seconds_figure(12_600), "13");
}

/// An assistant's page opens on its sessions, in the list's place; Back, or
/// the assistant no longer connected, goes back to the list.
#[test]
fn an_assistant_opens_its_own_page() {
    let mut state = AssistantsState {
        list: Some(list(AssistantState::Connected)),
        ..AssistantsState::default()
    };
    state.tab = AssistantTab::Behavior;
    state.session_filter = SessionFilter::Ended;
    assert_eq!(
        update(&mut state, Input::Open(AssistantId::ClaudeCode)),
        Outcome::default()
    );
    assert_eq!(state.open, Some(AssistantId::ClaudeCode));
    assert_eq!(
        state.tab,
        AssistantTab::Sessions,
        "it opens on its sessions"
    );
    assert_eq!(state.session_filter, SessionFilter::All);

    // Opened again, as from the palette, it stays where it was.
    update(&mut state, Input::ShowTab(AssistantTab::Behavior));
    update(&mut state, Input::Open(AssistantId::ClaudeCode));
    assert_eq!(state.tab, AssistantTab::Behavior);

    update(&mut state, Input::Close);
    assert_eq!(state.open, None);

    // Disconnected from elsewhere: the list read again closes its page.
    update(&mut state, Input::Open(AssistantId::ClaudeCode));
    update(
        &mut state,
        Input::Loaded(Ok(list(AssistantState::Connected))),
    );
    assert_eq!(state.open, Some(AssistantId::ClaudeCode));
    update(&mut state, Input::Loaded(Ok(list(AssistantState::Found))));
    assert_eq!(state.open, None);
}

/// The Timings tab reads the timings again as it opens; the other tabs read
/// nothing, and no tab reads with no assistant open.
#[test]
fn the_timings_tab_reads_the_timings_again() {
    let mut state = AssistantsState::default();
    assert!(
        update(&mut state, Input::ShowTab(AssistantTab::Timings))
            .effects
            .is_empty(),
        "no assistant open"
    );
    update(&mut state, Input::Open(AssistantId::ClaudeCode));
    assert!(
        update(&mut state, Input::ShowTab(AssistantTab::Behavior))
            .effects
            .is_empty()
    );
    assert_eq!(state.tab, AssistantTab::Behavior);
    assert_eq!(
        update(&mut state, Input::ShowTab(AssistantTab::Timings)).effects,
        [Effect::Timings(AssistantId::ClaudeCode)]
    );
    assert_eq!(state.tab, AssistantTab::Timings);
    assert!(state.timings_asked.contains(&AssistantId::ClaudeCode));
}

/// The wait picked stays picked from one assistant's page to the next.
#[test]
fn the_wait_picked_stays() {
    let mut state = AssistantsState::default();
    assert_eq!(state.wait, Wait::ReplyStarts);
    update(&mut state, Input::Open(AssistantId::ClaudeCode));
    update(&mut state, Input::ChooseWait(Wait::Answer));
    update(&mut state, Input::Open(AssistantId::Codex));
    assert_eq!(state.wait, Wait::Answer);
}

/// The last exchanges are filtered by a session that has some, and go back
/// to all sessions when it has none left.
#[test]
fn the_session_filter_stays_in_reach() {
    use super_voice_shared::models::assistant_timings::{
        AssistantTimings, Exchange, TimingSummary,
    };
    let speak = |session: Option<&str>| Exchange::Speak {
        at: "2026-12-07T09:40:03Z".into(),
        session: session.map(Into::into),
        first_audio_ms: Some(700),
        played_ms: Some(3_100),
        speech_model: None,
    };
    let mut connected = list(AssistantState::Connected);
    connected.assistants[0].sessions = vec![AssistantSession {
        id: Some("s1".into()),
        folder: None,
        name: Some("Super Voice macOS".into()),
        agents: 0,
        speaking: false,
        listening: false,
        started_at: "2026-11-25T09:15:00Z".into(),
        last_used_at: None,
        plugin_version: None,
    }];
    let mut state = AssistantsState {
        list: Some(connected),
        ..AssistantsState::default()
    };
    update(&mut state, Input::Open(AssistantId::ClaudeCode));
    let timings = |exchanges: Vec<Exchange>| AssistantTimings {
        summary: TimingSummary::of(&exchanges),
        exchanges,
    };
    update(
        &mut state,
        Input::TimingsLoaded(
            AssistantId::ClaudeCode,
            Ok(Box::new(timings(vec![
                speak(Some("s1")),
                speak(Some("gone")),
            ]))),
        ),
    );
    update(
        &mut state,
        Input::FilterSessions(SessionFilter::Session("s1".into())),
    );
    assert_eq!(state.session_filter, SessionFilter::Session("s1".into()));
    // A session with no exchanges is not a choice.
    update(
        &mut state,
        Input::FilterSessions(SessionFilter::Session("s9".into())),
    );
    assert_eq!(state.session_filter, SessionFilter::All);

    update(&mut state, Input::FilterSessions(SessionFilter::Ended));
    // Read again with only s1's: no ended session is left.
    update(
        &mut state,
        Input::TimingsLoaded(
            AssistantId::ClaudeCode,
            Ok(Box::new(timings(vec![speak(Some("s1"))]))),
        ),
    );
    assert_eq!(state.session_filter, SessionFilter::All);
}
