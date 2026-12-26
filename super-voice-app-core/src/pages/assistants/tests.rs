// SPDX-License-Identifier: GPL-3.0-only

use std::path::Path;

use chrono::{TimeZone, Utc};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantPlugin, AssistantSession, AssistantState,
};

use super::*;
use crate::state::assistants::{AssistantTab, PluginUpdate, SessionFilter, Wait};

/// A plugin at `installed`, this release being `shipped`.
fn plugin(installed: &str, shipped: &str) -> AssistantPlugin {
    AssistantPlugin {
        installed_version: Some(installed.to_string()),
        shipped_version: shipped.to_string(),
        update_available: installed != shipped,
        from_folder: false,
    }
}

/// Claude Code in `state`; connected, with its plugin up to date.
fn list(state: AssistantState) -> AssistantList {
    AssistantList {
        assistants: vec![Assistant {
            id: AssistantId::ClaudeCode,
            state,
            announce_when_needed: false,
            conversation_context: false,
            show_talk: false,
            autosend_dictated_prompts: false,
            speaks_aloud: true,
            sessions: Vec::new(),
            plugin: (state == AssistantState::Connected).then(|| plugin("0.3.1", "0.3.1")),
        }],
        custom_keys: Vec::new(),
        address: "http://127.0.0.1:7300/v1/mcp".to_string(),
        focus: None,
        muted: false,
    }
}

/// Claude Code connected, its plugin at `installed`, this release `0.3.1`.
fn with_plugin(installed: &str) -> AssistantList {
    let mut list = list(AssistantState::Connected);
    list.assistants[0].plugin = Some(plugin(installed, "0.3.1"));
    list
}

/// A session of Claude Code's running plugin `version`.
fn session_on(version: Option<&str>) -> AssistantSession {
    AssistantSession {
        id: Some("s1".into()),
        folder: None,
        name: None,
        agents: 0,
        speaking: false,
        utterance_id: None,
        listening: false,
        dictating: false,
        muted: false,
        accepts_messages: false,
        started_at: "2026-12-07T09:00:00Z".into(),
        last_used_at: None,
        plugin_version: version.map(str::to_string),
    }
}

/// An out-of-date plugin says so for the row, the page and the sidebar;
/// one up to date, one from the user's folder, or one not read yet, doesn't.
#[test]
fn an_out_of_date_plugin_says_so() {
    let old = with_plugin("0.3.0");
    assert!(plugin_out_of_date(&old.assistants[0]));
    assert!(any_plugin_out_of_date(&old));
    assert!(!any_plugin_out_of_date(&with_plugin("0.3.1")));
    let mut folder = with_plugin("4a27a77f56bc");
    if let Some(plugin) = folder.assistants[0].plugin.as_mut() {
        plugin.update_available = false;
        plugin.from_folder = true;
    }
    assert!(!any_plugin_out_of_date(&folder));
    let mut unread = with_plugin("0.3.0");
    unread.assistants[0].plugin = None;
    assert!(!any_plugin_out_of_date(&unread));
    let mut gone = with_plugin("0.3.0");
    gone.assistants[0].state = AssistantState::Found;
    assert!(!any_plugin_out_of_date(&gone), "only a connected one's");
}

/// The line under the name says the version it has and the one ready, or
/// that it updates, or comes from a folder; a commit is not said.
#[test]
fn the_page_says_which_plugin_it_has() {
    let line = |list: &AssistantList, updating| plugin_line(&list.assistants[0], updating);
    assert_eq!(
        line(&with_plugin("0.3.1"), false),
        Some(PluginLine::Version("0.3.1".into()))
    );
    assert_eq!(
        line(&with_plugin("0.3.0"), false),
        Some(PluginLine::Ready {
            installed: Some("0.3.0".into()),
            shipped: "0.3.1".into()
        })
    );
    assert_eq!(
        line(&with_plugin("4a27a77f56bc"), false),
        Some(PluginLine::Ready {
            installed: None,
            shipped: "0.3.1".into()
        }),
        "a copy from GitHub has a commit, not a version"
    );
    assert_eq!(
        line(&with_plugin("0.3.0"), true),
        Some(PluginLine::Updating {
            installed: Some("0.3.0".into()),
            shipped: "0.3.1".into()
        })
    );
    let mut folder = with_plugin("4a27a77f56bc");
    if let Some(plugin) = folder.assistants[0].plugin.as_mut() {
        plugin.update_available = false;
        plugin.from_folder = true;
    }
    assert_eq!(line(&folder, false), Some(PluginLine::FromFolder));
    let mut unread = with_plugin("0.3.0");
    unread.assistants[0].plugin = None;
    assert_eq!(line(&unread, false), None);

    for release in ["0.3.1", "0.3.0-beta.7", "1.10.0"] {
        assert!(is_release(release), "{release}");
    }
    for other in ["4a27a77f56bc", "unknown", "", "1", "a.b"] {
        assert!(!is_release(other), "{other}");
    }
}

/// Update is sent once; done, the page says the version it has now and the
/// one it had; the update shown goes when the page is left.
#[test]
fn a_plugin_is_updated_once_and_says_what_it_came_to() {
    let id = AssistantId::ClaudeCode;
    let mut state = AssistantsState {
        list: Some(with_plugin("0.3.0")),
        ..AssistantsState::default()
    };
    update(&mut state, Input::Open(id));
    assert_eq!(
        update(&mut state, Input::UpdatePlugin(id)).effects,
        [Effect::UpdatePlugin(id)]
    );
    assert!(state.updating.contains(&id));
    assert!(
        update(&mut state, Input::UpdatePlugin(id))
            .effects
            .is_empty(),
        "once at a time"
    );
    let done = update(
        &mut state,
        Input::PluginUpdated(id, Ok(with_plugin("0.3.1"))),
    );
    assert_eq!(done.notice, None);
    assert!(state.updating.is_empty());
    assert_eq!(
        state.plugin_updates.get(&id),
        Some(&PluginUpdate::Updated {
            version: "0.3.1".into(),
            from: Some("0.3.0".into())
        })
    );
    assert!(!any_plugin_out_of_date(state.list.as_ref().expect("list")));
    update(&mut state, Input::Close);
    assert!(state.plugin_updates.is_empty(), "the page left forgets it");
}

/// An update that failed says why on the page, not in a toast, with the
/// details behind a toggle, reads the list again, and Update stays.
#[test]
fn a_failed_update_says_why_and_stays_offered() {
    let id = AssistantId::ClaudeCode;
    let mut state = AssistantsState {
        list: Some(with_plugin("0.3.0")),
        open: Some(id),
        ..AssistantsState::default()
    };
    update(&mut state, Input::UpdatePlugin(id));
    let failed = update(
        &mut state,
        Input::PluginUpdated(id, Err("claude plugin install failed".into())),
    );
    assert_eq!(failed.effects, [Effect::List]);
    assert_eq!(failed.notice, None, "said on the page");
    assert_eq!(
        state.plugin_updates.get(&id),
        Some(&PluginUpdate::Failed {
            error: "claude plugin install failed".into(),
            details: false
        })
    );
    update(&mut state, Input::TogglePluginDetails(id));
    assert!(matches!(
        state.plugin_updates.get(&id),
        Some(PluginUpdate::Failed { details: true, .. })
    ));
    assert!(any_plugin_out_of_date(state.list.as_ref().expect("list")));
    // Trying again takes the failure down.
    update(&mut state, Input::UpdatePlugin(id));
    assert!(!state.plugin_updates.contains_key(&id));
}

/// A session that says an older version than the one installed runs an
/// older copy; one that says none, or the installed one, doesn't.
#[test]
fn a_session_on_an_older_copy_is_marked() {
    let list = with_plugin("0.3.1");
    let claude = &list.assistants[0];
    assert_eq!(
        on_old_copy(&session_on(Some("0.3.0")), claude),
        Some("0.3.0")
    );
    assert_eq!(on_old_copy(&session_on(Some("0.3.1")), claude), None);
    assert_eq!(on_old_copy(&session_on(None), claude), None);
    assert_eq!(follow_up(AssistantId::ClaudeCode), FollowUp::ReloadPlugins);
    assert_eq!(follow_up(AssistantId::Codex), FollowUp::Restart);
    assert_eq!(follow_up(AssistantId::Antigravity), FollowUp::Restart);
    assert_eq!(follow_up(AssistantId::OpenCode), FollowUp::Nothing);
}

/// While the daemon still reads a connected assistant's plugin, the list is
/// read again soon, once at a time, and not forever.
#[test]
fn the_list_is_read_again_while_a_plugin_is_read() {
    let mut reading = with_plugin("0.3.1");
    reading.assistants[0].plugin = None;
    let mut state = AssistantsState::default();
    let soon = |outcome: &Outcome| outcome.effects.contains(&Effect::ListSoon);
    assert!(soon(&update(
        &mut state,
        Input::Loaded(Ok(reading.clone()))
    )));
    assert!(
        !soon(&update(&mut state, Input::Loaded(Ok(reading.clone())))),
        "one on its way already"
    );
    for _ in 0..4 {
        assert!(soon(&update(
            &mut state,
            Input::Reread(Ok(reading.clone()))
        )));
    }
    assert!(
        !soon(&update(&mut state, Input::Reread(Ok(reading.clone())))),
        "a daemon that never says stops being asked"
    );
    assert!(!soon(&update(
        &mut state,
        Input::Reread(Ok(with_plugin("0.3.1")))
    )));
    assert_eq!(state.plugin_rereads, 0, "said: counted again from nothing");
    assert!(soon(&update(&mut state, Input::Loaded(Ok(reading)))));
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
        flags(AssistantId::OpenCode),
        [
            Flag::ShowTalk,
            Flag::AutosendDictatedPrompts,
            Flag::AnnounceWhenNeeded,
            Flag::ConversationContext
        ]
    );
    assert_eq!(
        flags(AssistantId::Codex),
        [
            Flag::ShowTalk,
            Flag::AnnounceWhenNeeded,
            Flag::ConversationContext
        ]
    );
    assert_eq!(
        flags(AssistantId::Antigravity),
        [Flag::ShowTalk, Flag::ConversationContext]
    );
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
        utterance_id: None,
        listening: false,
        dictating: false,
        muted: false,
        accepts_messages: false,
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
        waits: None,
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
        utterance_id: None,
        listening: false,
        dictating: false,
        muted: false,
        accepts_messages: false,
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

/// Claude Code and Codex connected, listed the other way round, with
/// `OpenCode` found and Antigravity not.
fn four_assistants() -> AssistantList {
    let mut four = list(AssistantState::Connected);
    let claude = four.assistants[0].clone();
    four.assistants = [
        (AssistantId::OpenCode, AssistantState::Found),
        (AssistantId::Codex, AssistantState::Connected),
        (AssistantId::Antigravity, AssistantState::NotFound),
        (AssistantId::ClaudeCode, AssistantState::Connected),
    ]
    .into_iter()
    .map(|(id, state)| Assistant {
        id,
        state,
        ..claude.clone()
    })
    .collect();
    four
}

/// The sidebar has the connected assistants to list under Assistants, in the
/// page's order: none before the list is read, nor with none connected.
#[test]
fn the_connected_assistants_are_listed_under_the_page() {
    let mut state = AssistantsState::default();
    let ids = |state: &AssistantsState| -> Vec<AssistantId> {
        listed(state).iter().map(|listed| listed.id).collect()
    };
    assert_eq!(ids(&state), [], "not read yet");
    update(&mut state, Input::Loaded(Ok(list(AssistantState::Found))));
    assert_eq!(ids(&state), [], "none connected");
    update(&mut state, Input::Loaded(Ok(four_assistants())));
    assert_eq!(ids(&state), [AssistantId::ClaudeCode, AssistantId::Codex]);
}

/// The assistant whose page is open is the one selected, and none is on the
/// general page.
#[test]
fn the_open_assistant_is_the_one_selected() {
    let mut state = AssistantsState {
        list: Some(four_assistants()),
        ..AssistantsState::default()
    };
    let open = |state: &AssistantsState| -> Vec<AssistantId> {
        listed(state)
            .iter()
            .filter(|listed| listed.open)
            .map(|listed| listed.id)
            .collect()
    };
    assert_eq!(open(&state), []);
    update(&mut state, Input::Open(AssistantId::Codex));
    assert_eq!(open(&state), [AssistantId::Codex]);
    update(&mut state, Input::Close);
    assert_eq!(open(&state), []);
}

/// The update dot is on the assistant whose plugin is out of date, not on
/// the others.
#[test]
fn the_assistant_with_an_update_says_so_in_the_sidebar() {
    let mut four = four_assistants();
    for assistant in &mut four.assistants {
        let old = matches!(assistant.id, AssistantId::Codex | AssistantId::OpenCode);
        assistant.plugin = Some(plugin(if old { "0.3.0" } else { "0.3.1" }, "0.3.1"));
    }
    let state = AssistantsState {
        list: Some(four),
        ..AssistantsState::default()
    };
    let updates: Vec<(AssistantId, bool)> = listed(&state)
        .iter()
        .map(|listed| (listed.id, listed.update))
        .collect();
    assert_eq!(
        updates,
        [(AssistantId::ClaudeCode, false), (AssistantId::Codex, true)]
    );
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
        utterance_id: None,
        listening: false,
        dictating: false,
        muted: false,
        accepts_messages: false,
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
        waits: None,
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

/// Claude Code connected with two quiet sessions, `s1` and `s2`.
fn two_sessions() -> AssistantList {
    let mut list = list(AssistantState::Connected);
    let mut second = session_on(None);
    second.id = Some("s2".into());
    list.assistants[0].sessions = vec![session_on(None), second];
    list
}

/// The user talks to a session while a dictation records for it or its own
/// `listen` records them, and only then: a focus by typing or a pick is not
/// talking. The assistant's row names that session.
#[test]
fn the_user_talks_to_a_session_only_while_it_records_them() {
    let mut list = two_sessions();
    list.focus = Some(super_voice_shared::models::assistants::AssistantFocus {
        assistant: AssistantId::ClaudeCode,
        session: Some("s1".into()),
        by: super_voice_shared::models::assistants::FocusBy::Pin,
        until: None,
    });
    let assistant = &list.assistants[0];
    assert_eq!(
        session_chip(&list, Some(assistant), &assistant.sessions[0]),
        None
    );
    assert!(assistant_talking_to(assistant).is_none());

    for (dictating, listening) in [(true, false), (false, true)] {
        let mut list = list.clone();
        list.assistants[0].sessions[1].dictating = dictating;
        list.assistants[0].sessions[1].listening = listening;
        let assistant = &list.assistants[0];
        assert_eq!(
            session_chip(&list, Some(assistant), &assistant.sessions[1]),
            Some(SessionChip::TalkingTo)
        );
        assert_eq!(
            session_chip(&list, Some(assistant), &assistant.sessions[0]),
            None
        );
        let talked = assistant_talking_to(assistant).expect("talked to");
        assert_eq!(talked.id.as_deref(), Some("s2"));
        // A key's session the user answers is talked to as well.
        assert_eq!(
            session_chip(&list, None, &assistant.sessions[1]),
            Some(SessionChip::TalkingTo)
        );
    }
}

/// A session shows one chip at a time: Talking to before Speaking, and
/// either before Muted, which is its own mute, its assistant's, or every
/// assistant's.
#[test]
fn a_session_shows_one_chip_at_a_time() {
    let mut list = two_sessions();
    {
        let session = &mut list.assistants[0].sessions[0];
        session.speaking = true;
        session.listening = true;
        session.muted = true;
    }
    let chip = |list: &AssistantList| {
        session_chip(
            list,
            Some(&list.assistants[0]),
            &list.assistants[0].sessions[0],
        )
    };
    assert_eq!(chip(&list), Some(SessionChip::TalkingTo));
    list.assistants[0].sessions[0].listening = false;
    assert_eq!(
        chip(&list),
        Some(SessionChip::Speaking),
        "what the user asked to hear"
    );
    list.assistants[0].sessions[0].speaking = false;
    assert_eq!(chip(&list), Some(SessionChip::Muted));

    let assistant = &list.assistants[0];
    let quiet = &assistant.sessions[1];
    assert!(!assistant_muted(&list, assistant));
    assert_eq!(session_chip(&list, Some(assistant), quiet), None);
    let mut assistant_off = list.clone();
    assistant_off.assistants[0].speaks_aloud = false;
    assert!(assistant_muted(
        &assistant_off,
        &assistant_off.assistants[0]
    ));
    assert_eq!(
        session_chip(&assistant_off, Some(&assistant_off.assistants[0]), quiet),
        Some(SessionChip::Muted)
    );
    // A key's session has no assistant to mute.
    assert_eq!(session_chip(&assistant_off, None, quiet), None);
    let mut all = list.clone();
    all.muted = true;
    assert!(assistant_muted(&all, &all.assistants[0]));
    assert_eq!(
        session_chip(&all, None, quiet),
        Some(SessionChip::Muted),
        "a key's sessions too"
    );
}

/// The `assistants` topic, and every assistant muted or unmuted, read the
/// list again; anything else does not.
#[test]
fn the_list_is_read_again_when_the_sessions_move_on() {
    use crate::events::{Event, parse};
    use super_voice_shared::daemon::http_client::WidgetEvent;
    let event = |name: &str, payload: serde_json::Value| {
        parse(&WidgetEvent {
            name: name.to_string(),
            payload,
        })
    };
    let moved = event(
        "assistants",
        serde_json::json!({ "event": "focus_changed" }),
    )
    .expect("heard");
    assert!(matches!(moved, Event::Assistants));
    assert_eq!(heard(&moved), Some(Input::Refresh));
    let muted = event(
        "daemon_status_changed",
        serde_json::json!({
            "status": "settings_changed", "setting": "assistants_muted",
            "timestamp": "2026-12-09T09:42:00Z",
        }),
    )
    .expect("heard");
    assert_eq!(heard(&muted), Some(Input::Refresh));
    let other = event(
        "daemon_status_changed",
        serde_json::json!({
            "status": "settings_changed", "setting": "language",
            "timestamp": "2026-12-09T09:42:00Z",
        }),
    )
    .expect("heard");
    assert_eq!(heard(&other), None);
}
