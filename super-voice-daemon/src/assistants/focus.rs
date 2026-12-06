// SPDX-License-Identifier: GPL-3.0-only
//! Which assistant session the user is in: the one whose prompt box they
//! typed in last. Its plugin says so on a key, at most once a second, with
//! the `session` tool's `focus` event. There is one for the whole daemon: the
//! newest claim wins.
//!
//! A dictation started with Super Voice's shortcut while a claim holds is
//! that session's: it is heard with the session's context, and only that
//! session's plugin may send its words as spoken
//! ([`super::dictation::Dictation`]).

use super::sessions::Who;
use parking_lot::Mutex;
use std::time::{Duration, Instant};
use super_voice_shared::models::assistants::AssistantId;

/// How long a claim holds from when it arrives. A plugin claims again on a
/// key once a second has gone by, so it holds for 9 to 10 seconds after the
/// user's last key.
pub const FOCUS_HOLDS: Duration = Duration::from_secs(10);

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

/// The last claim, and when it arrived.
#[derive(Default)]
pub struct Focus {
    last: Mutex<Option<(Claim, Instant)>>,
}

impl Focus {
    /// The user is in `claim`'s session now. It takes the place of any
    /// claim before it, another session's too.
    pub fn claim(&self, claim: Claim) {
        self.claim_at(claim, Instant::now());
    }

    fn claim_at(&self, claim: Claim, at: Instant) {
        *self.last.lock() = Some((claim, at));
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
        focus.claim_at(claim("a"), now);
        assert_eq!(
            focus.current(now + Duration::from_secs(9)),
            Some(claim("a"))
        );
        assert_eq!(focus.current(now + FOCUS_HOLDS), None);
        assert_eq!(focus.current(now), None, "dropped once it ran out");
    }

    /// The newest claim wins: typing in another session moves the focus.
    #[test]
    fn the_newest_claim_wins() {
        let focus = Focus::default();
        let now = Instant::now();
        focus.claim_at(claim("a"), now);
        focus.claim_at(claim("b"), now + Duration::from_secs(1));
        assert_eq!(
            focus.current(now + Duration::from_secs(2)),
            Some(claim("b"))
        );
    }

    /// A session that ends takes its claim with it; another's stays.
    #[test]
    fn a_session_that_ends_takes_its_claim() {
        let focus = Focus::default();
        let now = Instant::now();
        focus.claim_at(claim("a"), now);
        focus.forget(&claim("b").who);
        assert_eq!(focus.current(now), Some(claim("a")));
        focus.forget(&claim("a").who);
        assert_eq!(focus.current(now), None);
    }
}
