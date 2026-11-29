// SPDX-License-Identifier: GPL-3.0-only
//! `/shortcuts/pause`: the macOS shortcut listener lets go of its keys while
//! a client records a shortcut's new ones.
//!
//! The listener (`voice hotkey`) is a process of its own, and its keys are
//! registered with macOS, so it hears them before any app does. While the app
//! records new keys, a press of keys the listener holds would run Dictate or
//! Read aloud instead of reaching the app. So the app pauses the listener
//! through the daemon, which tells the listener in a `daemon_status_changed`
//! event, `shortcuts_paused`, and again when it ends, `shortcuts_resumed`.
//!
//! A pause is a lease: it lasts [`PAUSE_SECONDS`] unless the client renews
//! it. A client that crashes or quits mid-recording stops renewing, and the
//! shortcuts come back on their own. Linux has no listener: there the desktop
//! holds the shortcuts, and a pause changes nothing but this state.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use super_voice_shared::models::shortcuts::PAUSE_SECONDS;
use tokio::time::Instant;

/// How long a pause lasts unless it is renewed.
pub const LEASE: Duration = Duration::from_secs(PAUSE_SECONDS);

/// Whether the listener is paused, and until when.
#[derive(Debug, Default)]
pub struct Pause {
    held: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    /// When the pause ends unless it is renewed. `None` when not paused.
    until: Option<Instant>,
    /// Counts every pause and renewal, so the end of an earlier lease does not
    /// end a later one.
    turn: u64,
}

/// What a [`Pause::hold`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    /// Whether the listener was not paused before: the pause began here, and
    /// is announced.
    pub began: bool,
    /// This lease's turn, for [`Pause::expire`].
    pub turn: u64,
    /// When this lease ends unless it is renewed.
    pub until: Instant,
}

impl Pause {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pause, or renew the pause, from `now` for [`LEASE`].
    pub fn hold(&self, now: Instant) -> Hold {
        let mut held = self.held();
        let began = held.until.is_none_or(|until| until <= now);
        held.turn += 1;
        let until = now + LEASE;
        held.until = Some(until);
        Hold {
            began,
            turn: held.turn,
            until,
        }
    }

    /// End the pause. Whether there was one to end, which is then announced.
    pub fn release(&self) -> bool {
        self.held().until.take().is_some()
    }

    /// End the pause if lease `turn` is still the last one, as its time ran
    /// out. Whether it did, which is then announced: a renewal after `turn`,
    /// or a release, leaves this lease nothing to end.
    pub fn expire(&self, turn: u64) -> bool {
        let mut held = self.held();
        if held.turn != turn || held.until.is_none() {
            return false;
        }
        held.until = None;
        true
    }

    /// How long the pause lasts from `now` unless it is renewed. `None` when
    /// not paused.
    pub fn left(&self, now: Instant) -> Option<Duration> {
        self.held()
            .until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pause begins once, and a renewal moves its end.
    #[test]
    fn a_renewal_moves_the_end_and_does_not_begin_again() {
        let pause = Pause::default();
        let start = Instant::now();
        assert_eq!(pause.left(start), None);
        let first = pause.hold(start);
        assert!(first.began);
        assert_eq!(pause.left(start), Some(LEASE));
        let later = start + Duration::from_secs(10);
        let second = pause.hold(later);
        assert!(!second.began);
        assert_eq!(second.until, later + LEASE);
        assert_eq!(pause.left(later), Some(LEASE));
    }

    /// The first lease running out does not end the pause its renewal made.
    #[test]
    fn an_old_lease_does_not_end_a_renewed_pause() {
        let pause = Pause::default();
        let start = Instant::now();
        let first = pause.hold(start);
        let second = pause.hold(start + Duration::from_secs(10));
        assert!(!pause.expire(first.turn));
        assert!(pause.left(start + LEASE).is_some());
        assert!(pause.expire(second.turn));
        assert_eq!(pause.left(start), None);
    }

    /// A release ends the pause at once, and its lease then ends nothing.
    #[test]
    fn a_release_ends_it_and_its_lease_ends_nothing() {
        let pause = Pause::default();
        let start = Instant::now();
        let hold = pause.hold(start);
        assert!(pause.release());
        assert!(!pause.release(), "nothing left to release");
        assert!(!pause.expire(hold.turn));
        assert_eq!(pause.left(start), None);
    }

    /// A pause whose lease ran out, unannounced yet, begins again on a hold.
    #[test]
    fn a_hold_after_the_lease_ran_out_begins_again() {
        let pause = Pause::default();
        let start = Instant::now();
        pause.hold(start);
        assert!(pause.hold(start + LEASE).began);
    }
}
