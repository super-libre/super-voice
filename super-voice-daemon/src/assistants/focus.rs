// SPDX-License-Identifier: GPL-3.0-only
//! Which assistant session the user is in: the one whose prompt box they
//! typed in last. Its plugin says so on a key, at most once a second but on
//! every space, with the `session` tool's `focus` event. There is one for the whole daemon: the
//! newest claim wins.
//!
//! A dictation started with Super Voice's shortcut while a claim holds is
//! meant for that session: it is heard with the session's context, and only
//! that session's plugin sends its words by itself. Whichever session the
//! user sends them from counts them as spoken
//! ([`super::dictation::Dictation`]).
//!
//! A terminal learns it has the focus only from a key, so a session the user
//! clicked into without typing claims nothing, and one typed in a few seconds
//! before still holds. With
//! [`type_space_to_find_session`](crate::config::AssistantsConfig::type_space_to_find_session)
//! on, a shortcut dictation types a space into the focused window as it
//! starts, and only a claim that arrives after it counts
//! ([`Focus::claimed_since`], [`Focus::just_before`]). The space is erased
//! as soon as a session answers it, or when [`NUDGE_ANSWER_WAIT`] ends with
//! no answer.

use super::sessions::Who;
use parking_lot::Mutex;
use std::time::{Duration, Instant};
use super_voice_shared::models::assistants::AssistantId;

/// How long a claim holds from when it arrives. A plugin claims again on a
/// key once a second has gone by, so it holds for 9 to 10 seconds after the
/// user's last key.
pub const FOCUS_HOLDS: Duration = Duration::from_secs(10);

/// How long a dictation that typed a space to find its session waits for
/// one to claim the focus. The key reaches the prompt box and its plugin's
/// claim reaches the daemon in tens of milliseconds on the same machine, so
/// this leaves room for a busy one. A whole second for now, while the log of
/// each claim measures how long one really takes. It is all a window that is
/// no assistant's costs: the take records meanwhile, only its context waits
/// for it, and the space is erased when it ends.
pub const NUDGE_ANSWER_WAIT: Duration = Duration::from_secs(1);

/// How long a dictation waits, from its start, before it types the space
/// that finds its session: until the keys of the shortcut that started it
/// are up. A desktop's shortcut starts the dictation as its last key goes
/// down, and the daemon hears of it some 50 ms later. A space typed while the
/// user still holds the shortcut's keys is lost or does harm: with Space
/// still down, the compositor drops the typed press, and with only Super
/// down, Super and the typed Space are the shortcut again, which stops the
/// take ([`OWN_SPACE_STOPS_NOTHING`]). A normal press lets Space go 100 to
/// 250 ms after it went down, and Super soon after. On a nested COSMIC
/// compositor, where the daemon heard of the shortcut 50 to 140 ms after
/// Space went down, a press that held Space for 150 ms and Super 50 ms more
/// was clear of the space from 200 ms, and one that held Space for 250 ms
/// and Super 50 ms more from 250 ms; 200 ms lost that press's space. On a
/// desktop that hears of it sooner, some 40 ms after, 300 ms still clears the
/// longer press. A keyboard made for the take a moment before can also drop
/// its first key, which this leaves more than enough time for. The take
/// records meanwhile; only the space waits.
///
/// This is the wait for a take whose shortcut's release the daemon is not
/// told, as with COSMIC's, which runs `voice`. A take a `GlobalShortcuts`
/// portal shortcut started waits for its release instead
/// ([`SHORTCUT_RELEASE_WAIT`]).
pub const SHORTCUT_KEYS_UP: Duration = Duration::from_millis(300);

/// How long from its press a take the `GlobalShortcuts` portal's shortcut
/// started waits for the portal to say the shortcut came up
/// (`Deactivated`), before it types the space that finds its session. A
/// normal press is up within 100 to 300 ms, and a slow one, or one that
/// holds Super a while, within about a second. A shortcut still held after
/// two seconds is not a press: the user may be holding it for another
/// reason, or the release was lost, and by then a space could land in a
/// window the user has gone on to. So the take types no space then, and is
/// for the session that holds the focus, as one with the setting off.
/// Meanwhile the take records; its context waits for the space's answer.
pub const SHORTCUT_RELEASE_WAIT: Duration = Duration::from_secs(2);

/// How long after the portal said the shortcut came up the space is typed:
/// until Super is up too. GNOME says so as Space comes up, with Super still
/// held, and a space typed then is Super and Space, the shortcut again. In a
/// normal press Super comes up some 50 to 100 ms after Space. A user who holds
/// it longer still makes the shortcut again, whose stop does nothing
/// ([`OWN_SPACE_STOPS_NOTHING`]).
pub const RELEASE_SETTLE: Duration = Duration::from_millis(150);

/// How long after the space a dictation typed to find its session a stop
/// does nothing. A user who holds Super a moment longer than the space
/// waits for ([`SHORTCUT_KEYS_UP`]) makes Super and the typed Space the
/// shortcut again. The compositor then runs the shortcut's
/// `voice record --write`, which stops the take that just started and loses
/// the dictation. That stop arrives within tens of milliseconds of the
/// space. A user's own stop this soon after they started would end a take
/// with nothing in it.
pub const OWN_SPACE_STOPS_NOTHING: Duration = Duration::from_millis(500);

/// How often a plugin claims at most: Claude Code's sends no claim on a key
/// within a second of its last (`FOCUS_EVERY_MS` in its `register.tsx`),
/// unless the key is a space, which it claims on at once, to answer the space
/// typed to find it. A plugin that lets the space go by has its claim from
/// before the space still tell.
pub const PLUGIN_CLAIMS_EVERY: Duration = Duration::from_secs(1);

/// A session's claim that the user is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    /// The session.
    pub who: Who,
    /// Its assistant, when its key is one the daemon made for it.
    pub assistant: Option<AssistantId>,
    /// The terms its plugin picked from the last prompt and reply.
    pub terms: Vec<String>,
}

/// What a claim did: whether it moved the focus, and how long after a space
/// still waiting for its answer it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claimed {
    /// No claim held, or another session's did.
    pub moved: bool,
    /// How long after the space typed to find the session it arrived, when
    /// a dictation is waiting for that space's answer.
    pub after_space: Option<Duration>,
}

/// The last claim, and when it arrived.
#[derive(Default)]
pub struct Focus {
    last: Mutex<Option<(Claim, Instant)>>,
    /// When the space a dictation is waiting on an answer to was typed.
    space: Mutex<Option<Instant>>,
    /// When the space the take under way typed was, after its wait for an
    /// answer too, for [`Self::own_space_typed_within`].
    own_space: Mutex<Option<Instant>>,
    /// Woken by each claim, for [`Self::claimed_since`].
    claimed: tokio::sync::Notify,
}

/// A space typed to find the session, waiting for its answer, until it is
/// dropped ([`Focus::space_typed`]).
pub struct SpaceWait<'a>(&'a Focus);

impl Drop for SpaceWait<'_> {
    fn drop(&mut self) {
        *self.0.space.lock() = None;
    }
}

impl Focus {
    /// The user is in `claim`'s session now. It takes the place of any
    /// claim before it, another session's too.
    pub fn claim(&self, claim: Claim) -> Claimed {
        self.claim_at(claim, Instant::now())
    }

    fn claim_at(&self, claim: Claim, at: Instant) -> Claimed {
        let mut last = self.last.lock();
        let held = last.as_ref().is_some_and(|(held, since)| {
            held.who.is_same_session(&claim.who)
                && at.saturating_duration_since(*since) < FOCUS_HOLDS
        });
        *last = Some((claim, at));
        drop(last);
        let typed = *self.space.lock();
        let after_space = typed.map(|typed| at.saturating_duration_since(typed));
        self.claimed.notify_waiters();
        Claimed {
            moved: !held,
            after_space,
        }
    }

    /// A space typed at `at` to find the session waits for its answer, until
    /// the guard is dropped: each claim meanwhile says how long after it the
    /// claim arrived ([`Claimed::after_space`]).
    pub fn space_typed(&self, at: Instant) -> SpaceWait<'_> {
        *self.space.lock() = Some(at);
        *self.own_space.lock() = Some(at);
        SpaceWait(self)
    }

    /// A take starts that may type a space: the space an earlier take typed
    /// is not this one's.
    pub fn take_starts(&self) {
        *self.own_space.lock() = None;
    }

    /// How long ago the take under way typed its space, when that was
    /// within `window` of `now`.
    #[must_use]
    pub fn own_space_typed_within(&self, window: Duration, now: Instant) -> Option<Duration> {
        let typed = (*self.own_space.lock())?;
        let ago = now.saturating_duration_since(typed);
        (ago < window).then_some(ago)
    }

    /// The last claim, when it arrived at `since` or after and still holds
    /// at `now`.
    #[must_use]
    pub fn since(&self, since: Instant, now: Instant) -> Option<Claim> {
        let last = self.last.lock();
        last.as_ref()
            .filter(|(_, at)| *at >= since && now.saturating_duration_since(*at) < FOCUS_HOLDS)
            .map(|(claim, _)| claim.clone())
    }

    /// The claim that arrives at `since` or after, waiting for one up to
    /// `limit`. Returns as soon as there is one; `None` when none arrived.
    pub async fn claimed_since(&self, since: Instant, limit: Duration) -> Option<Claim> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            // Listening before looking, so a claim between the two wakes it.
            let claimed = self.claimed.notified();
            tokio::pin!(claimed);
            claimed.as_mut().enable();
            if let Some(claim) = self.since(since, Instant::now()) {
                return Some(claim);
            }
            if tokio::time::timeout_at(deadline, claimed).await.is_err() {
                return None;
            }
        }
    }

    /// The claim that tells, when none answered a key typed at `nudged`: one
    /// from within [`PLUGIN_CLAIMS_EVERY`] before it, whose plugin let the
    /// key go by because it had just claimed. An older one does not count:
    /// the user may have left its session since.
    #[must_use]
    pub fn just_before(&self, nudged: Instant, now: Instant) -> Option<Claim> {
        let since = nudged.checked_sub(PLUGIN_CLAIMS_EVERY).unwrap_or(nudged);
        self.since(since, now)
    }

    /// The session the user is in at `now`: the last claim, when it arrived
    /// within [`FOCUS_HOLDS`] of `now`. An older one is dropped.
    #[must_use]
    pub fn current(&self, now: Instant) -> Option<Claim> {
        let mut last = self.last.lock();
        if last
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= FOCUS_HOLDS)
        {
            *last = None;
        }
        last.as_ref().map(|(claim, _)| claim.clone())
    }

    /// The session the user is in at `now`, as [`Self::current`] says, and
    /// when its claim arrived, which says when it stops holding.
    #[must_use]
    pub fn current_since(&self, now: Instant) -> Option<(Claim, Instant)> {
        let last = self.last.lock();
        last.as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) < FOCUS_HOLDS)
            .cloned()
    }

    /// `who`'s session ended: its claim, if it holds the last one, goes with
    /// it.
    pub fn forget(&self, who: &Who) {
        let mut last = self.last.lock();
        if last
            .as_ref()
            .is_some_and(|(claim, _)| claim.who.is_same_session(who))
        {
            *last = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistants::calls::Caller;
    use crate::assistants::sessions::Named;

    fn claim(id: &str) -> Claim {
        Claim {
            who: Who {
                caller: Caller::Key("k".to_string()),
                named: Named {
                    id: Some(id.to_string()),
                    ..Named::default()
                },
                connection: None,
            },
            assistant: Some(AssistantId::ClaudeCode),
            terms: vec!["agyCli".to_string()],
        }
    }

    /// A claim holds for ten seconds from when it arrived, and is dropped
    /// after.
    #[test]
    fn a_claim_holds_for_ten_seconds() {
        let focus = Focus::default();
        let now = Instant::now();
        assert_eq!(focus.current(now), None);
        assert!(focus.claim_at(claim("a"), now).moved);
        assert_eq!(
            focus.current(now + Duration::from_secs(9)),
            Some(claim("a"))
        );
        assert_eq!(
            focus.current_since(now + Duration::from_secs(9)),
            Some((claim("a"), now)),
            "it says when it came"
        );
        assert_eq!(focus.current_since(now + FOCUS_HOLDS), None);
        assert_eq!(focus.current(now + FOCUS_HOLDS), None);
        assert_eq!(focus.current(now), None, "dropped once it ran out");
    }

    /// The newest claim wins: typing in another session moves the focus.
    #[test]
    fn the_newest_claim_wins() {
        let focus = Focus::default();
        let now = Instant::now();
        assert!(focus.claim_at(claim("a"), now).moved);
        assert!(
            focus
                .claim_at(claim("b"), now + Duration::from_secs(1))
                .moved
        );
        assert_eq!(
            focus.current(now + Duration::from_secs(2)),
            Some(claim("b"))
        );
    }

    /// A claim moves the focus when none holds or another session's does,
    /// and not when the session claims again while its own holds.
    #[test]
    fn a_claim_says_whether_the_focus_moved() {
        let focus = Focus::default();
        let now = Instant::now();
        assert!(focus.claim_at(claim("a"), now).moved, "none held");
        assert!(
            !focus
                .claim_at(claim("a"), now + Duration::from_secs(1))
                .moved,
            "its own held"
        );
        assert!(
            focus
                .claim_at(claim("b"), now + Duration::from_secs(2))
                .moved
        );
        assert!(
            focus
                .claim_at(claim("b"), now + Duration::from_secs(2) + FOCUS_HOLDS)
                .moved,
            "its own had run out"
        );
    }

    /// A claim says how long after the space it arrived while a dictation
    /// waits for that space's answer, and nothing once it stopped waiting.
    #[test]
    fn a_claim_says_how_long_after_the_space_it_came() {
        let focus = Focus::default();
        let typed = Instant::now();
        assert_eq!(focus.claim_at(claim("a"), typed).after_space, None);
        let wait = focus.space_typed(typed);
        assert_eq!(
            focus
                .claim_at(claim("a"), typed + Duration::from_millis(40))
                .after_space,
            Some(Duration::from_millis(40))
        );
        drop(wait);
        assert_eq!(
            focus
                .claim_at(claim("a"), typed + Duration::from_millis(80))
                .after_space,
            None
        );
    }

    /// The take's space is known for a while after it was typed, after its
    /// wait for an answer too, and is no longer once the next take starts.
    #[test]
    fn the_takes_own_space_is_known_until_the_next_take() {
        let focus = Focus::default();
        let typed = Instant::now();
        let window = Duration::from_millis(500);
        assert_eq!(focus.own_space_typed_within(window, typed), None);
        drop(focus.space_typed(typed));
        assert_eq!(
            focus.own_space_typed_within(window, typed + Duration::from_millis(80)),
            Some(Duration::from_millis(80))
        );
        assert_eq!(
            focus.own_space_typed_within(window, typed + window),
            None,
            "too long ago"
        );
        focus.take_starts();
        assert_eq!(
            focus.own_space_typed_within(window, typed + Duration::from_millis(80)),
            None
        );
    }

    /// Only a claim that arrived at the nudge or after counts: one from
    /// before, a session typed in a few seconds earlier, does not.
    #[test]
    fn only_a_claim_since_the_nudge_counts() {
        let focus = Focus::default();
        let nudged = Instant::now();
        let _ = focus.claim_at(claim("a"), nudged - Duration::from_secs(3));
        assert_eq!(focus.since(nudged, nudged), None);
        assert_eq!(
            focus.current(nudged),
            Some(claim("a")),
            "it still holds for a take that types no space"
        );
        let _ = focus.claim_at(claim("b"), nudged + Duration::from_millis(40));
        assert_eq!(
            focus.since(nudged, nudged + Duration::from_millis(50)),
            Some(claim("b"))
        );
        assert_eq!(
            focus.since(nudged, nudged + FOCUS_HOLDS + Duration::from_secs(1)),
            None,
            "nor one that ran out"
        );
    }

    /// With no answer to the space, a claim from within a second before it
    /// tells, its plugin having let the key go by; an older one does not.
    #[test]
    fn a_claim_just_before_the_nudge_tells_when_none_answered() {
        let focus = Focus::default();
        let nudged = Instant::now() + Duration::from_secs(5);
        let _ = focus.claim_at(claim("a"), nudged - Duration::from_millis(600));
        assert_eq!(focus.just_before(nudged, nudged), Some(claim("a")));
        let _ = focus.claim_at(claim("a"), nudged - Duration::from_secs(2));
        assert_eq!(focus.just_before(nudged, nudged), None);
    }

    /// The wait ends as soon as a claim arrives after the nudge.
    #[tokio::test]
    async fn the_wait_ends_when_a_claim_arrives() {
        let focus = Focus::default();
        let nudged = Instant::now();
        let started = Instant::now();
        let (found, ()) = tokio::join!(
            focus.claimed_since(nudged, Duration::from_secs(10)),
            async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let _ = focus.claim(claim("b"));
            }
        );
        assert_eq!(found, Some(claim("b")));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "it did not wait out the limit"
        );
    }

    /// A claim that came between the nudge and the wait is found at once.
    #[tokio::test]
    async fn a_claim_before_the_wait_is_found_at_once() {
        let focus = Focus::default();
        let nudged = Instant::now();
        let _ = focus.claim(claim("b"));
        let started = Instant::now();
        assert_eq!(
            focus.claimed_since(nudged, Duration::from_secs(10)).await,
            Some(claim("b"))
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// With only a claim from before the nudge, the wait runs out at its
    /// limit and finds none.
    #[tokio::test]
    async fn the_wait_runs_out_with_only_an_older_claim() {
        let focus = Focus::default();
        let nudged = Instant::now();
        let _ = focus.claim_at(claim("a"), nudged - Duration::from_secs(3));
        let started = Instant::now();
        let limit = Duration::from_millis(50);
        assert_eq!(focus.claimed_since(nudged, limit).await, None);
        assert!(started.elapsed() >= limit);
    }

    /// A session that ends takes its claim with it; another's stays.
    #[test]
    fn a_session_that_ends_takes_its_claim() {
        let focus = Focus::default();
        let now = Instant::now();
        let _ = focus.claim_at(claim("a"), now);
        focus.forget(&claim("b").who);
        assert_eq!(focus.current(now), Some(claim("a")));
        focus.forget(&claim("a").who);
        assert_eq!(focus.current(now), None);
    }
}
