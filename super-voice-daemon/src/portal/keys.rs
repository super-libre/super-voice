// SPDX-License-Identifier: GPL-3.0-only
//! Pressing keys through the `RemoteDesktop` portal: one call at a time, each
//! after the portal answered the last, and no key left down.
//!
//! The portal frontend (xdg-desktop-portal) handles each `NotifyKeyboard*`
//! call on a worker thread of its own, and passes it on to the desktop's
//! backend from there. Calls sent without waiting for the answer race each
//! other on those threads, and the desktop can get a key's release before its
//! press. GNOME drops a release for a key that is not down, then takes the
//! press, and the key stays down: in a nested GNOME 51, 30 typings sent that
//! way came out wrong 15 times and left Shift or a letter down 13 times, and
//! a Shift left down turns Super+Space into GNOME's Shift+Super+Space. KDE
//! drops such a release the same way.
//!
//! The frontend passes a call on before it answers it, so waiting for each
//! answer keeps the order to the desktop: once call N is answered, it is on
//! its way to the backend, ahead of call N+1. It costs about half a
//! millisecond a key event: 26 characters took 25 ms instead of 10.
//!
//! On top of that, [`Keys`] remembers which keys it pressed and has not
//! released yet. A key press or release that fails, or a sequence cut short
//! (its future dropped), releases them, and so does the session before it
//! closes: GNOME does not release a key when its session ends.

use anyhow::Result;
use log::{debug, warn};
use std::future::Future;
use std::sync::{Arc, Mutex};

/// A key the session presses: by the keysym it types, or by its evdev
/// keycode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Keysym(i32),
    Keycode(i32),
}

/// What tells the desktop that a key went down or up: the portal session, or
/// a test's stand-in.
pub(crate) trait SendKey: Send + Sync + 'static {
    /// Press (`pressed`) or release `key`, and wait for the answer.
    fn send(&self, key: Key, pressed: bool) -> impl Future<Output = Result<()>> + Send;
}

/// Presses and releases keys through `S`, one call at a time, and remembers
/// the keys that are down. Clones share it.
pub(crate) struct Keys<S> {
    inner: Arc<Inner<S>>,
}

impl<S> Clone for Keys<S> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

struct Inner<S> {
    sender: S,
    /// Pressed and not released yet, in the order they went down. A key is
    /// added before its press is sent, so a press whose answer never came is
    /// released too: a release for a key that is not down does nothing.
    held: Mutex<Vec<Key>>,
    /// One sequence at a time: typing and read aloud share the session, and
    /// one's keys must not land between the other's.
    turn: tokio::sync::Mutex<()>,
}

impl<S: SendKey> Keys<S> {
    pub(crate) fn new(sender: S) -> Self {
        Self {
            inner: Arc::new(Inner {
                sender,
                held: Mutex::new(Vec::new()),
                turn: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// Press `key` and release it.
    ///
    /// # Errors
    ///
    /// When a call fails. The key is released even then.
    pub(crate) async fn tap(&self, key: Key) -> Result<()> {
        self.chord(&[key]).await
    }

    /// Press `keys` in order, then release them in the reverse order:
    /// `[Control, Insert]` is Ctrl+Insert.
    ///
    /// # Errors
    ///
    /// When a call fails. Every key pressed is released even then, and when
    /// the future is dropped before it ends.
    pub(crate) async fn chord(&self, keys: &[Key]) -> Result<()> {
        let _turn = self.inner.turn.lock().await;
        // A sequence that failed to release, or was cut short, before.
        self.release_held_in_turn().await;
        let mut cut_short = ReleaseIfCutShort(Some(self.clone()));
        let result = self.press_and_release(keys).await;
        cut_short.0 = None;
        if result.is_err() {
            self.release_held_in_turn().await;
        }
        result
    }

    async fn press_and_release(&self, keys: &[Key]) -> Result<()> {
        for &key in keys {
            self.lock_held().push(key);
            self.inner.sender.send(key, true).await?;
        }
        for &key in keys.iter().rev() {
            self.inner.sender.send(key, false).await?;
            self.forget(key);
        }
        Ok(())
    }

    /// Release every key that is still down, after any sequence under way:
    /// before the session closes.
    pub(crate) async fn release_held(&self) {
        let _turn = self.inner.turn.lock().await;
        self.release_held_in_turn().await;
    }

    /// Release every key that is still down, the last one down first. A key
    /// whose release fails stays on the list, for the next sequence or the
    /// session's close to try again.
    async fn release_held_in_turn(&self) {
        let held: Vec<Key> = self.lock_held().clone();
        for key in held.into_iter().rev() {
            match self.inner.sender.send(key, false).await {
                Ok(()) => {
                    debug!("Released {key:?}, left down by a sequence that did not end");
                    self.forget(key);
                }
                Err(e) => warn!("Could not release {key:?}: {e:#}"),
            }
        }
    }

    /// Keys pressed and not released yet.
    pub(crate) fn held(&self) -> Vec<Key> {
        self.lock_held().clone()
    }

    fn forget(&self, key: Key) {
        let mut held = self.lock_held();
        if let Some(at) = held.iter().rposition(|k| *k == key) {
            held.remove(at);
        }
    }

    fn lock_held(&self) -> std::sync::MutexGuard<'_, Vec<Key>> {
        // A panic while the list was locked left it whole: each change is
        // one push or one remove.
        self.inner
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Releases the keys a sequence left down when the sequence's future is
/// dropped before it ends, on a task of its own: a drop cannot wait.
struct ReleaseIfCutShort<S: SendKey>(Option<Keys<S>>);

impl<S: SendKey> Drop for ReleaseIfCutShort<S> {
    fn drop(&mut self) {
        let Some(keys) = self.0.take() else { return };
        if keys.held().is_empty() {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move { keys.release_held().await });
            }
            Err(_) => warn!(
                "Typing stopped with {:?} down, and there is no runtime to release them",
                keys.held()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const SHIFT: Key = Key::Keysym(0xFFE1);
    const CONTROL: Key = Key::Keysym(0xFFE3);
    const INSERT: Key = Key::Keycode(110);
    const S: Key = Key::Keysym(0x53);
    const U: Key = Key::Keysym(0x75);

    /// A desktop that records each call, counts the calls under way at once,
    /// and fails or stalls the calls a test asks it to.
    #[derive(Default)]
    struct Desktop {
        calls: Mutex<Vec<(Key, bool)>>,
        under_way: AtomicUsize,
        most_under_way: AtomicUsize,
        /// Fail these calls, once each.
        fail: Mutex<Vec<(Key, bool)>>,
        /// Fail every call while set.
        gone: std::sync::atomic::AtomicBool,
        /// Never answer this call, once.
        stall: Mutex<Option<(Key, bool)>>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Desktop>);

    impl SendKey for Fake {
        async fn send(&self, key: Key, pressed: bool) -> Result<()> {
            let desktop = &self.0;
            let now = desktop.under_way.fetch_add(1, Ordering::SeqCst) + 1;
            desktop.most_under_way.fetch_max(now, Ordering::SeqCst);
            desktop.calls.lock().unwrap().push((key, pressed));
            // Long enough for a second call to start, were it sent now.
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            desktop.under_way.fetch_sub(1, Ordering::SeqCst);
            let stalls = {
                let mut stall = desktop.stall.lock().unwrap();
                let stalls = *stall == Some((key, pressed));
                if stalls {
                    *stall = None;
                }
                stalls
            };
            if stalls {
                std::future::pending::<()>().await;
            }
            if desktop.gone.load(Ordering::SeqCst) {
                anyhow::bail!("the session is gone");
            }
            let mut fail = desktop.fail.lock().unwrap();
            if let Some(at) = fail.iter().position(|c| *c == (key, pressed)) {
                fail.remove(at);
                anyhow::bail!("refused");
            }
            Ok(())
        }
    }

    impl Fake {
        fn calls(&self) -> Vec<(Key, bool)> {
            self.0.calls.lock().unwrap().clone()
        }
    }

    fn down(key: Key) -> (Key, bool) {
        (key, true)
    }

    fn up(key: Key) -> (Key, bool) {
        (key, false)
    }

    /// Each key is pressed, then released, and each call waits for the
    /// last one's answer: never two under way.
    #[tokio::test]
    async fn keys_go_one_call_at_a_time() {
        let fake = Fake::default();
        let keys = Keys::new(fake.clone());
        for key in [S, U] {
            keys.tap(key).await.expect("tap");
        }
        assert_eq!(fake.calls(), [down(S), up(S), down(U), up(U)]);
        assert_eq!(fake.0.most_under_way.load(Ordering::SeqCst), 1);
        assert!(keys.held().is_empty());
    }

    /// Two typings at once, as typing and read aloud could be: their keys
    /// don't interleave, and still never two calls under way.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sequences_at_once_take_turns() {
        let fake = Fake::default();
        let keys = Keys::new(fake.clone());
        let typing = {
            let keys = keys.clone();
            tokio::spawn(async move {
                for _ in 0..20 {
                    keys.tap(S).await.expect("tap");
                }
            })
        };
        let copying = {
            let keys = keys.clone();
            tokio::spawn(async move {
                for _ in 0..10 {
                    keys.chord(&[CONTROL, INSERT]).await.expect("chord");
                }
            })
        };
        typing.await.unwrap();
        copying.await.unwrap();
        assert_eq!(fake.0.most_under_way.load(Ordering::SeqCst), 1);
        let calls = fake.calls();
        assert_eq!(calls.len(), 20 * 2 + 10 * 4);
        let mut rest = calls.as_slice();
        while !rest.is_empty() {
            if rest.starts_with(&[down(S), up(S)]) {
                rest = &rest[2..];
            } else {
                assert!(
                    rest.starts_with(&[down(CONTROL), down(INSERT), up(INSERT), up(CONTROL)]),
                    "interleaved: {calls:?}"
                );
                rest = &rest[4..];
            }
        }
    }

    /// A chord is released the other way round: Insert, then Control.
    #[tokio::test]
    async fn a_chord_lets_go_in_reverse() {
        let fake = Fake::default();
        let keys = Keys::new(fake.clone());
        keys.chord(&[CONTROL, INSERT]).await.expect("chord");
        assert_eq!(
            fake.calls(),
            [down(CONTROL), down(INSERT), up(INSERT), up(CONTROL)]
        );
    }

    /// A release that fails is sent again before the tap gives up, so the
    /// key does not stay down.
    #[tokio::test]
    async fn a_failed_release_is_sent_again() {
        let fake = Fake::default();
        fake.0.fail.lock().unwrap().push(up(SHIFT));
        let keys = Keys::new(fake.clone());
        assert!(keys.tap(SHIFT).await.is_err());
        assert_eq!(fake.calls(), [down(SHIFT), up(SHIFT), up(SHIFT)]);
        assert!(keys.held().is_empty());
    }

    /// A press that fails may still have reached the desktop: its key is
    /// released.
    #[tokio::test]
    async fn a_failed_press_is_released() {
        let fake = Fake::default();
        fake.0.fail.lock().unwrap().push(down(S));
        let keys = Keys::new(fake.clone());
        assert!(keys.tap(S).await.is_err());
        assert_eq!(fake.calls(), [down(S), up(S)]);
        assert!(keys.held().is_empty());
    }

    /// A chord whose second key fails lets go of both, the last one down
    /// first, and is not left holding Control.
    #[tokio::test]
    async fn a_failed_chord_lets_go_of_its_modifier() {
        let fake = Fake::default();
        fake.0.fail.lock().unwrap().push(down(INSERT));
        let keys = Keys::new(fake.clone());
        assert!(keys.chord(&[CONTROL, INSERT]).await.is_err());
        assert_eq!(
            fake.calls(),
            [down(CONTROL), down(INSERT), up(INSERT), up(CONTROL)]
        );
        assert!(keys.held().is_empty());
    }

    /// A tap whose future is dropped with its key down, as a stopped
    /// recording's would be, still releases it.
    #[tokio::test]
    async fn a_tap_cut_short_lets_go() {
        let fake = Fake::default();
        *fake.0.stall.lock().unwrap() = Some(up(S));
        let keys = Keys::new(fake.clone());
        let cut = tokio::time::timeout(Duration::from_millis(50), keys.tap(S)).await;
        assert!(cut.is_err(), "the stalled release never answers");
        for _ in 0..100 {
            if keys.held().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(keys.held().is_empty());
        assert_eq!(fake.calls(), [down(S), up(S), up(S)]);
    }

    /// While the desktop refuses every call, the keys stay on the list; once
    /// it answers again, the next sequence, or the session's close
    /// ([`Keys::release_held`]), releases them first.
    #[tokio::test]
    async fn keys_left_down_are_released_later() {
        let fake = Fake::default();
        let keys = Keys::new(fake.clone());
        fake.0.gone.store(true, Ordering::SeqCst);
        assert!(keys.tap(SHIFT).await.is_err());
        assert_eq!(keys.held(), [SHIFT]);

        fake.0.gone.store(false, Ordering::SeqCst);
        keys.release_held().await;
        assert!(keys.held().is_empty());
        assert_eq!(fake.calls().last(), Some(&up(SHIFT)));

        fake.0.gone.store(true, Ordering::SeqCst);
        assert!(keys.tap(SHIFT).await.is_err());
        fake.0.gone.store(false, Ordering::SeqCst);
        keys.tap(U).await.expect("tap");
        let calls = fake.calls();
        assert_eq!(calls[calls.len() - 3..], [up(SHIFT), down(U), up(U)]);
        assert!(keys.held().is_empty());
    }
}
