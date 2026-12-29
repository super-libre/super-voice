// SPDX-License-Identifier: GPL-3.0-only
//! When the desktop says Super Voice's shortcuts went down and came up.
//!
//! The `GlobalShortcuts` portal tells a press with `Activated` and a release
//! with `Deactivated` ([`super::portal`]). A press runs `voice` as COSMIC's
//! entry does, so the take it starts learns of it here: the space a dictation
//! types to find its session waits for the release, since a key typed while
//! the shortcut's keys are down is lost or makes the shortcut again
//! ([`crate::assistants::focus::SHORTCUT_KEYS_UP`]). On Windows, where the
//! daemon registers the keys itself, it sees them come up itself
//! (`windows::tell_release`). A shortcut from anywhere else, such as
//! COSMIC's, tells no release.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use super_voice_shared::models::shortcuts::ShortcutId;

/// How long after a press its take may start and still be that press's.
/// The press runs `voice`, which asks the daemon to start the take: some
/// tens of milliseconds, a few hundred on a busy machine. A take that
/// starts later was started some other way.
pub const PRESS_STARTS_TAKE: Duration = Duration::from_secs(2);

/// The last press of each shortcut the desktop told, and whether it came up.
#[derive(Default)]
pub struct Held {
    presses: Mutex<HashMap<ShortcutId, Press>>,
    /// The desktop has told a release once: it tells them.
    tells_releases: AtomicBool,
    /// Woken by each release, for [`Self::released`].
    changed: tokio::sync::Notify,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    down: Instant,
    up: Option<Instant>,
    taken: bool,
}

/// A press a take started from ([`Held::take`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TakenPress {
    id: ShortcutId,
    down: Instant,
}

impl TakenPress {
    /// When the shortcut went down.
    #[must_use]
    pub const fn down(&self) -> Instant {
        self.down
    }
}

impl Held {
    /// The desktop says shortcut `id` went down now.
    pub fn pressed(&self, id: ShortcutId) {
        self.pressed_at(id, Instant::now());
    }

    pub(crate) fn pressed_at(&self, id: ShortcutId, at: Instant) {
        self.presses.lock().insert(
            id,
            Press {
                down: at,
                up: None,
                taken: false,
            },
        );
        self.changed.notify_waiters();
    }

    /// The desktop says shortcut `id` came up now.
    pub fn released(&self, id: ShortcutId) {
        self.released_at(id, Instant::now());
    }

    pub(crate) fn released_at(&self, id: ShortcutId, at: Instant) {
        self.tells_releases.store(true, Ordering::Relaxed);
        if let Some(press) = self.presses.lock().get_mut(&id)
            && press.up.is_none()
        {
            press.up = Some(at);
        }
        self.changed.notify_waiters();
    }

    /// The press of `id` a take starting at `now` started from: the last
    /// one, when it went down within [`PRESS_STARTS_TAKE`] before `now` and
    /// no take has started from it yet. `None` too when the desktop has
    /// never told a release, since then it may never tell this one.
    pub fn take(&self, id: ShortcutId, now: Instant) -> Option<TakenPress> {
        if !self.tells_releases.load(Ordering::Relaxed) {
            return None;
        }
        let mut presses = self.presses.lock();
        let press = presses.get_mut(&id)?;
        if press.taken || now.saturating_duration_since(press.down) >= PRESS_STARTS_TAKE {
            return None;
        }
        press.taken = true;
        Some(TakenPress {
            id,
            down: press.down,
        })
    }

    /// When `press` came up, waiting for it until `deadline`.
    pub async fn released_by(&self, press: TakenPress, deadline: Instant) -> Release {
        let deadline = tokio::time::Instant::from_std(deadline);
        loop {
            // Listening before looking, so a change between the two wakes it.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let Some(now) = self.presses.lock().get(&press.id).copied() else {
                return Release::PressedAgain;
            };
            if now.down != press.down {
                return Release::PressedAgain;
            }
            if let Some(up) = now.up {
                return Release::Up(up);
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                return Release::StillDown;
            }
        }
    }
}

/// How the wait for a press to come up ended ([`Held::released_by`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// It came up, at this moment.
    Up(Instant),
    /// It was still down at the deadline.
    StillDown,
    /// The desktop said it was pressed again before it said it came up, so
    /// that release was lost. The `Activated` GNOME repeats for keys still
    /// held is not a press, and never ends the wait this way
    /// ([`super::portal`]).
    PressedAgain,
}

#[cfg(test)]
mod tests {
    use super::*;

    const DICTATE: ShortcutId = ShortcutId::Dictate;

    /// A desktop that never told a release may never tell this one: no
    /// press is waited on.
    #[test]
    fn no_press_is_waited_on_before_the_desktop_tells_a_release() {
        let held = Held::default();
        let now = Instant::now();
        held.pressed_at(DICTATE, now);
        assert_eq!(held.take(DICTATE, now), None);
    }

    /// A take starts from the press just before it, once.
    #[test]
    fn a_take_starts_from_the_press_just_before_it_once() {
        let held = Held::default();
        let now = Instant::now();
        held.released_at(DICTATE, now);
        held.pressed_at(DICTATE, now);
        let later = now + Duration::from_millis(100);
        assert_eq!(held.take(DICTATE, later).map(|p| p.down()), Some(now));
        assert_eq!(held.take(DICTATE, later), None, "taken already");
    }

    /// A take long after the press, or of another shortcut, is not its.
    #[test]
    fn an_older_press_or_another_shortcut_starts_no_take() {
        let held = Held::default();
        let now = Instant::now();
        held.released_at(DICTATE, now);
        held.pressed_at(DICTATE, now);
        assert_eq!(held.take(ShortcutId::ReadAloud, now), None);
        assert_eq!(held.take(DICTATE, now + PRESS_STARTS_TAKE), None);
    }

    /// A press that came up before the wait answers at once.
    #[tokio::test]
    async fn a_press_already_up_answers_at_once() {
        let held = Held::default();
        let now = Instant::now();
        held.pressed_at(DICTATE, now);
        held.released_at(DICTATE, now + Duration::from_millis(120));
        let press = held.take(DICTATE, now).expect("the press");
        assert_eq!(
            held.released_by(press, now + Duration::from_secs(10)).await,
            Release::Up(now + Duration::from_millis(120))
        );
    }

    /// The wait ends when the release comes.
    #[tokio::test]
    async fn the_wait_ends_with_the_release() {
        let held = Held::default();
        held.released(ShortcutId::ReadAloud);
        held.pressed(DICTATE);
        let press = held.take(DICTATE, Instant::now()).expect("the press");
        let started = Instant::now();
        let (up, ()) = tokio::join!(
            held.released_by(press, Instant::now() + Duration::from_secs(10)),
            async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                held.released(DICTATE);
            }
        );
        assert!(matches!(up, Release::Up(_)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A press still down at the deadline is given up on, and so is one
    /// pressed again before it came up, each saying so.
    #[tokio::test]
    async fn a_press_still_down_or_pressed_again_is_given_up_on() {
        let held = Held::default();
        held.released(DICTATE);
        let now = Instant::now();
        held.pressed_at(DICTATE, now);
        let press = held.take(DICTATE, now).expect("the press");
        assert_eq!(
            held.released_by(press, Instant::now() + Duration::from_millis(30))
                .await,
            Release::StillDown
        );
        let started = Instant::now();
        let (again, ()) = tokio::join!(
            held.released_by(press, Instant::now() + Duration::from_secs(10)),
            async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                held.pressed(DICTATE);
            }
        );
        assert_eq!(again, Release::PressedAgain);
        assert!(started.elapsed() < Duration::from_secs(5), "at once");
    }
}
