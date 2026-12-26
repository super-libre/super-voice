// SPDX-License-Identifier: GPL-3.0-only
//! The Assistants page's made-up state, for `just app-shot`: Claude Code and
//! Codex connected, `OpenCode` found, Antigravity not found, a key made by
//! hand, and Claude Code's timings over the 236 exchanges the daemon keeps.
//!
//! Scenes: `all-connected` has `OpenCode` and Antigravity connected too, and
//! `none-connected` has none; `claude-code` opens Claude Code's page, on
//! `sessions`, `timings` or `behavior`; `no-timings` leaves it with none yet,
//! and `few-exchanges` with only its newest 12 exchanges (8 reply starts);
//! `connect` and `key-made` open the dialogs over the list. The chart shows
//! reply starts, or `wait-question`, `wait-status`, `wait-transcript` or
//! `wait-answer`; `older-daemon` answers as a daemon older than each wait's
//! times, whose chart has only the last 50 exchanges'.
//! `past-midnight` has the newest exchange at 00:21 today, so the older ones
//! were yesterday; `day-before` has it at 00:21 yesterday, so the older ones
//! show their date.
//!
//! Claude Code's plugin: `plugin-update` has it out of date, `updating`
//! while Update runs, `updated` just after, its two sessions still on the
//! old copy and a third started since, `update-failed` after Update failed
//! (with `details` shown), and `from-folder` installed from a checkout.
//! `codex-updated` opens Codex's page just after its update, and
//! `antigravity` Antigravity's, connected with `all-connected`.
//!
//! What the sessions are doing, one at a time: `talking-to` has the user
//! dictating to Claude Code's "Super Voice macOS" while a third session is
//! muted; `speaking` has its second session speaking instead, with the third
//! muted; `all-muted` has every assistant muted.

use chrono::{Duration, Local, NaiveTime, TimeZone as _, Utc};
use gpui_kit::{Context, Window};
use super_voice_app_core::pages::assistants::{self as page, Input};
use super_voice_app_core::state::assistants::{AssistantTab, KeyDialog, PluginUpdate, Wait};
use super_voice_shared::models::assistant_timings::{
    AssistantTimings, Exchange, ModelState, RecentWaits, TimingSplit, TimingStat, TimingSummary,
};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantPlugin, AssistantSession, AssistantState,
    CustomKey, NewKey,
};

use super::AssistantsPage;
use crate::effects::CorePage as _;

pub(super) fn fill(
    assistants: &mut AssistantsPage,
    scenes: &[&str],
    window: &mut Window,
    cx: &mut Context<AssistantsPage>,
) {
    // A shot is one frame: the chart is drawn whole, not drawing in.
    assistants.chart_appears = false;
    assistants.state.list = Some(list());
    connected_scene(assistants, scenes);
    plugin_scene(assistants, scenes);
    talking_scene(assistants, scenes);
    if !scenes.contains(&"no-timings") {
        assistants.state.timings.insert(AssistantId::ClaudeCode, {
            let day_before = scenes.contains(&"day-before");
            let newest = if day_before || scenes.contains(&"past-midnight") {
                (0, 21)
            } else {
                (9, 42)
            };
            let mut timings = claude_code_timings(newest, i64::from(day_before));
            if scenes.contains(&"few-exchanges") {
                timings.exchanges.truncate(FEW_EXCHANGES);
                let kept: Vec<Exchange> = timings.exchanges.iter().rev().cloned().collect();
                timings.waits = Some(RecentWaits::of(&kept));
            }
            if scenes.contains(&"older-daemon") {
                timings.waits = None;
            }
            timings
        });
        assistants
            .state
            .timings
            .insert(AssistantId::Codex, codex_timings());
    }
    if scenes.contains(&"codex-updated") {
        page::update(&mut assistants.state, Input::Open(AssistantId::Codex));
        assistants.state.plugin_updates.insert(
            AssistantId::Codex,
            PluginUpdate::Updated {
                version: SHIPPED.into(),
                from: Some(OLD.into()),
            },
        );
    } else if scenes.contains(&"antigravity") {
        page::update(&mut assistants.state, Input::Open(AssistantId::Antigravity));
    } else if scenes.contains(&"claude-code") {
        page::update(&mut assistants.state, Input::Open(AssistantId::ClaudeCode));
        let tab = if scenes.contains(&"timings") {
            AssistantTab::Timings
        } else if scenes.contains(&"behavior") {
            AssistantTab::Behavior
        } else {
            AssistantTab::Sessions
        };
        // Not through the page: the shot reads no timings.
        assistants.state.tab = tab;
        for (scene, wait) in [
            ("wait-question", Wait::QuestionStarts),
            ("wait-status", Wait::StatusStarts),
            ("wait-transcript", Wait::Transcript),
            ("wait-answer", Wait::Answer),
        ] {
            if scenes.contains(&scene) {
                assistants.state.wait = wait;
            }
        }
        if scenes.contains(&"updated") {
            assistants.state.plugin_updates.insert(
                AssistantId::ClaudeCode,
                PluginUpdate::Updated {
                    version: SHIPPED.into(),
                    from: Some(OLD.into()),
                },
            );
        } else if scenes.contains(&"update-failed") {
            assistants.state.plugin_updates.insert(
                AssistantId::ClaudeCode,
                PluginUpdate::Failed {
                    error: "claude plugin install super-voice@super-voice --scope user failed \
                            (exit status: 1): Marketplace \"super-voice\" not found"
                        .into(),
                    details: scenes.contains(&"details"),
                },
            );
        }
    } else if scenes.contains(&"connect") {
        assistants.send(Input::AskConnect(AssistantId::OpenCode), window, cx);
    } else if scenes.contains(&"key-made") {
        // The key as the daemon makes it, without the list read that
        // follows, which a shot can't answer.
        assistants.send(Input::AskKey, window, cx);
        assistants.state.key = Some(KeyDialog::Made(NewKey {
            id: "k2".into(),
            name: "Zed".into(),
            key: "sv_live_7f3a9c2e81b44d0f9a6c5e1b2d3f4a5b".into(),
            address: "http://127.0.0.1:7300/v1/mcp".into(),
        }));
    }
    if scenes.contains(&"assistants-keys") {
        assistants.rows.focus(window, cx);
    }
    assistants.match_session_filter(window, cx);
    cx.notify();
}

/// The release the made-up daemon ships, and the one an older plugin has.
const SHIPPED: &str = "0.3.1";
const OLD: &str = "0.3.0";

/// A plugin at `installed`, as this made-up daemon says it.
fn plugin(installed: &str) -> AssistantPlugin {
    AssistantPlugin {
        installed_version: Some(installed.into()),
        shipped_version: SHIPPED.into(),
        update_available: installed != SHIPPED,
        from_folder: false,
    }
}

/// Every assistant connected, or none, as the scenes have it.
fn connected_scene(assistants: &mut AssistantsPage, scenes: &[&str]) {
    let state = if scenes.contains(&"all-connected") {
        AssistantState::Connected
    } else if scenes.contains(&"none-connected") {
        AssistantState::Found
    } else {
        return;
    };
    for assistant in assistants
        .state
        .list
        .iter_mut()
        .flat_map(|list| &mut list.assistants)
    {
        assistant.state = state;
    }
}

/// Claude Code's and Codex's plugins as the plugin scenes have them.
fn plugin_scene(assistants: &mut AssistantsPage, scenes: &[&str]) {
    let Some(list) = assistants.state.list.as_mut() else {
        return;
    };
    let out_of_date = ["plugin-update", "updating", "update-failed"]
        .iter()
        .any(|scene| scenes.contains(scene));
    for assistant in &mut list.assistants {
        if assistant.state != AssistantState::Connected {
            continue;
        }
        assistant.plugin = Some(plugin(SHIPPED));
        for session in &mut assistant.sessions {
            session.plugin_version = Some(SHIPPED.into());
        }
    }
    let claude = &mut list.assistants[0];
    if out_of_date {
        claude.plugin = Some(plugin(OLD));
        for session in &mut claude.sessions {
            session.plugin_version = Some(OLD.into());
        }
    }
    if scenes.contains(&"updated") {
        // Open before the update, and one started since.
        for session in &mut claude.sessions {
            session.plugin_version = Some(OLD.into());
        }
        let mut since = session("s3", None, "code/voice-notes", 0, (false, false), Some(0));
        since.plugin_version = Some(SHIPPED.into());
        claude.sessions.push(since);
    }
    if scenes.contains(&"from-folder") {
        claude.plugin = Some(AssistantPlugin {
            installed_version: Some("4a27a77f56bc".into()),
            shipped_version: SHIPPED.into(),
            update_available: false,
            from_folder: true,
        });
    }
    if scenes.contains(&"codex-updated") {
        let codex = &mut list.assistants[1];
        for session in &mut codex.sessions {
            session.plugin_version = Some(OLD.into());
        }
    }
    if scenes.contains(&"updating") {
        assistants.state.updating.insert(AssistantId::ClaudeCode);
    }
}

/// What the sessions are doing, as the `talking-to`, `speaking` and
/// `all-muted` scenes have it. The user talks or listens, never both: one
/// session talked to, or one speaking.
fn talking_scene(assistants: &mut AssistantsPage, scenes: &[&str]) {
    let Some(list) = assistants.state.list.as_mut() else {
        return;
    };
    let talking = scenes.contains(&"talking-to");
    let speaking = scenes.contains(&"speaking");
    if talking || speaking {
        let claude = &mut list.assistants[0];
        // A dictation started with the shortcut, rather than Talk.
        claude.sessions[0].listening = false;
        claude.sessions[0].dictating = talking;
        claude.sessions[1].speaking = speaking;
        claude.sessions[1].agents = 1;
        let mut muted = session(
            "s3",
            Some("Release notes"),
            "code/release-notes",
            0,
            (false, false),
            Some(25),
        );
        muted.muted = true;
        muted
            .plugin_version
            .clone_from(&claude.sessions[0].plugin_version);
        claude.sessions.push(muted);
    }
    if scenes.contains(&"all-muted") {
        list.muted = true;
    }
}

/// RFC 3339 for `minutes` ago.
fn ago(minutes: i64) -> String {
    (Utc::now() - Duration::minutes(minutes)).to_rfc3339()
}

fn session(
    id: &str,
    name: Option<&str>,
    folder: &str,
    agents: usize,
    state: (bool, bool),
    used: Option<i64>,
) -> AssistantSession {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/me".into());
    let (speaking, listening) = state;
    AssistantSession {
        id: Some(id.into()),
        folder: Some(format!("{home}/{folder}")),
        name: name.map(Into::into),
        agents,
        speaking,
        utterance_id: None,
        listening,
        dictating: false,
        muted: false,
        accepts_messages: false,
        started_at: ago(90),
        last_used_at: used.map(ago),
        plugin_version: None,
    }
}

/// The made-up list. Claude Code has two sessions, one named, which the
/// user is talking to (its Talk records them), one named by its folder (an
/// older plugin's); Codex has one, quiet.
fn list() -> AssistantList {
    let assistant = |id, state| Assistant {
        id,
        state,
        announce_when_needed: true,
        conversation_context: true,
        show_talk: true,
        autosend_dictated_prompts: false,
        speaks_aloud: true,
        sessions: Vec::new(),
        plugin: None,
    };
    let mut claude = assistant(AssistantId::ClaudeCode, AssistantState::Connected);
    claude.sessions = vec![
        session(
            "s1",
            Some("Super Voice macOS"),
            "super-libre/super-voice",
            1,
            (false, true),
            Some(0),
        ),
        session(
            "s2",
            None,
            "super-libre/super-engine",
            0,
            (false, false),
            Some(6),
        ),
    ];
    let mut codex = assistant(AssistantId::Codex, AssistantState::Connected);
    codex.conversation_context = false;
    codex.sessions = vec![session(
        "c1",
        None,
        "code/voice-notes",
        0,
        (false, false),
        Some(4),
    )];
    AssistantList {
        assistants: vec![
            claude,
            codex,
            assistant(AssistantId::OpenCode, AssistantState::Found),
            assistant(AssistantId::Antigravity, AssistantState::NotFound),
        ],
        custom_keys: vec![CustomKey {
            id: "k1".into(),
            name: "My editor".into(),
            created_at: "2026-11-16T11:03:00Z".into(),
            sessions: Vec::new(),
        }],
        address: "http://127.0.0.1:7300/v1/mcp".into(),
        focus: None,
        muted: false,
    }
}

/// Codex's: only the summary, which its row in the list says.
fn codex_timings() -> AssistantTimings {
    let stat = |median_ms, p90_ms| {
        Some(TimingStat {
            count: 18,
            median_ms,
            p90_ms,
            idle_count: 0,
            loaded: None,
            idle: None,
        })
    };
    AssistantTimings {
        exchanges: Vec::new(),
        summary: TimingSummary {
            turns: 18,
            spoken_turns: 12,
            answer: stat(26_000, 64_000),
            reply_first_audio: stat(910, 1_700),
            ..TimingSummary::default()
        },
        waits: None,
    }
}

/// The exchanges the `few-exchanges` scene keeps, the newest: 8 of them
/// reply starts.
const FEW_EXCHANGES: usize = 12;

/// A reply start this long found its model idle.
const COLD: u64 = 2_500;

/// Fifty reply starts, the newest last, with three cold starts among them.
const REPLY_STARTS: [u64; 50] = [
    910, 840, 770, 3610, 880, 820, 790, 760, 950, 830, 800, 870, 1640, 790, 810, 760, 820, 840,
    780, 900, 860, 2980, 820, 790, 760, 810, 830, 770, 880, 1510, 820, 790, 760, 840, 800, 820,
    790, 3840, 830, 790, 860, 810, 770, 800, 820, 910, 790, 860, 770, 820,
];

/// Claude Code's last 50 exchanges, the newest first, as the daemon answers
/// them, the summary of the 236 it keeps, and each wait's last times among
/// them. The newest is at `newest` (hour, minute), `days_back` days ago, in
/// the viewer's time zone.
fn claude_code_timings(newest: (u32, u32), days_back: i64) -> AssistantTimings {
    let newest = Local
        .from_local_datetime(
            &(Local::now().date_naive() - Duration::days(days_back))
                .and_time(NaiveTime::from_hms_opt(newest.0, newest.1, 0).unwrap_or_default()),
        )
        .earliest()
        .map_or_else(Utc::now, |at| at.with_timezone(&Utc));
    let at = |minutes: i64| (newest - Duration::minutes(minutes)).to_rfc3339();
    // Every exchange but the few listens and speaks is a turn; the newest
    // is the last reply start.
    let mut exchanges = Vec::new();
    let mut replies = REPLY_STARTS.iter().rev();
    for ix in 0..50_i64 {
        let minutes = ix * 3 + ix / 7;
        let session = match ix {
            0..=1 | 4..=6 | 8..=20 => Some("s1"),
            2 | 3 => Some("s2"),
            _ => None,
        };
        let session = session.map(str::to_string);
        exchanges.push(match ix {
            1 => Exchange::Listen {
                at: at(minutes),
                session,
                asked: true,
                question_first_audio_ms: Some(640),
                recording_ms: Some(4_200),
                transcript_ms: Some(410),
                heard: true,
                question_model: Some(ModelState::Loaded),
                transcript_model: Some(ModelState::Loaded),
            },
            5 => Exchange::Listen {
                at: at(minutes),
                session,
                asked: false,
                question_first_audio_ms: None,
                recording_ms: Some(2_000),
                transcript_ms: Some(380),
                heard: false,
                question_model: None,
                transcript_model: Some(ModelState::Loaded),
            },
            2 | 7 | 41 => Exchange::Speak {
                at: at(minutes),
                session,
                first_audio_ms: Some(if ix == 7 { 4_100 } else { 700 }),
                played_ms: Some(3_100),
                speech_model: Some(if ix == 7 {
                    ModelState::Idle
                } else {
                    ModelState::Loaded
                }),
            },
            _ => {
                // The seventh is the newest cold start.
                let first = replies
                    .next()
                    .copied()
                    .map(|ms| if ix == 6 { 3_840 } else { ms });
                Exchange::Turn {
                    at: at(minutes),
                    session,
                    spoken: ix % 4 != 3,
                    answer_ms: Some(match ix {
                        3 => 48_200,
                        6 => 21_600,
                        _ => 6_000 + u64::try_from(ix % 9).unwrap_or(0) * 1_300,
                    }),
                    read_aloud: true,
                    reply_first_audio_ms: first,
                    reply_played_ms: Some(6_300),
                    // The cold starts: the speech model slept between them.
                    reply_model: first.map(|ms| {
                        if ms > COLD {
                            ModelState::Idle
                        } else {
                            ModelState::Loaded
                        }
                    }),
                }
            }
        });
    }
    // The oldest first, as the daemon keeps them.
    let mut kept = older_exchanges(&at);
    kept.extend(exchanges.iter().rev().cloned());
    AssistantTimings {
        exchanges,
        summary: claude_code_summary(),
        waits: Some(RecentWaits::of(&kept)),
    }
}

/// The 186 exchanges kept before the last 50, the oldest first, in ended
/// sessions: 97 turns, 59 listens and 30 `speak`s, which with the last 50
/// come to the summary's counts. Two of the `speak`s found their model idle.
fn older_exchanges(at: &dyn Fn(i64) -> String) -> Vec<Exchange> {
    let loaded = Some(ModelState::Loaded);
    let mut turns = 0_u64;
    let mut exchanges = Vec::new();
    for ix in 0..186_i64 {
        let at = at(160 + (185 - ix) * 5);
        // A spread that repeats only every 11.
        let spread = u64::try_from((ix * 37) % 11).unwrap_or(0);
        exchanges.push(if ix % 3 == 0 && ix < 177 {
            // 59 listens, 23 of them after a question.
            let asked = (ix / 3) % 5 < 2 && ix > 0;
            Exchange::Listen {
                at,
                session: None,
                asked,
                question_first_audio_ms: asked.then_some(600 + spread * 30),
                recording_ms: Some(3_000 + spread * 400),
                transcript_ms: Some(380 + spread * 25),
                heard: true,
                question_model: asked.then_some(ModelState::Loaded),
                transcript_model: loaded,
            }
        } else if ix % 6 == 1 && ix < 180 {
            let idle = ix == 37 || ix == 133;
            Exchange::Speak {
                at,
                session: None,
                first_audio_ms: Some(if idle { 3_900 } else { 680 + spread * 20 }),
                played_ms: Some(3_100),
                speech_model: Some(if idle {
                    ModelState::Idle
                } else {
                    ModelState::Loaded
                }),
            }
        } else {
            // 97 turns: 47 read aloud, and 4 replies with no prompt.
            let turn = turns;
            turns += 1;
            let read_aloud = turn.is_multiple_of(2) && turn < 94;
            let first = read_aloud.then_some(780 + spread * 15);
            Exchange::Turn {
                at,
                session: None,
                spoken: read_aloud,
                answer_ms: (turn % 24 != 23).then_some(5_000 + spread * 2_100),
                read_aloud,
                reply_first_audio_ms: first,
                reply_played_ms: first.map(|_| 6_300),
                reply_model: first.and(loaded),
            }
        });
    }
    exchanges
}

/// The summary of the 236 exchanges the daemon keeps of Claude Code's.
fn claude_code_summary() -> TimingSummary {
    let stat = |count, median_ms, p90_ms| {
        Some(TimingStat {
            count,
            median_ms,
            p90_ms,
            idle_count: 0,
            loaded: None,
            idle: None,
        })
    };
    // A wait some of whose starts found the model idle: the loaded ones'
    // times, and the idle ones' apart.
    let split = |count, all: (u64, u64), idle_count, loaded: (u64, u64), idle: (u64, u64)| {
        Some(TimingStat {
            count,
            median_ms: all.0,
            p90_ms: all.1,
            idle_count,
            loaded: Some(TimingSplit {
                median_ms: loaded.0,
                p90_ms: loaded.1,
            }),
            idle: Some(TimingSplit {
                median_ms: idle.0,
                p90_ms: idle.1,
            }),
        })
    };
    TimingSummary {
        turns: 142,
        spoken_turns: 96,
        listens: 61,
        listens_heard: 57,
        speaks: 33,
        answer: stat(138, 12_400, 41_000),
        reply_first_audio: split(92, (820, 1_640), 5, (810, 1_150), (3_400, 3_840)),
        reply_played: stat(92, 6_300, 18_900),
        question_first_audio: stat(24, 640, 1_210),
        recording: stat(61, 4_200, 11_800),
        transcript: stat(61, 410, 930),
        speak_first_audio: split(33, (700, 3_900), 3, (690, 900), (3_800, 4_100)),
    }
}
