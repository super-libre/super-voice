// SPDX-License-Identifier: GPL-3.0-only
//! `/shortcuts`' work: adding and removing a shortcut by the method the
//! desktop has, and binding the portal's again at every start. What the
//! methods are is [`crate::shortcuts`].

use crate::daemon::types::SuperSTTDaemon;
use crate::shortcuts::{self, Error};
use log::{info, warn};
use std::sync::Arc;
use super_voice_shared::models::protocol::DaemonStatusEvent;
use super_voice_shared::models::shortcuts::{
    ShortcutId, ShortcutList, ShortcutMethod, ShortcutPause,
};

impl SuperSTTDaemon {
    /// Every shortcut and where it stands. On Windows the ones added whose
    /// keys another program held are registered first, if it let go.
    pub async fn list_shortcuts(&self) -> ShortcutList {
        #[cfg(windows)]
        if self.shortcuts.method().await == ShortcutMethod::Windows {
            self.register_saved_shortcuts().await;
        }
        self.shortcuts.list().await
    }

    /// Add shortcut `id`, then answer the list. Adding one that is set up
    /// already changes nothing and succeeds.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn add_shortcut(&self, id: ShortcutId) -> Result<ShortcutList, Error> {
        self.change_shortcut(id, true).await
    }

    /// Remove shortcut `id`, then answer the list. Removing one that is not
    /// set up changes nothing and succeeds.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn remove_shortcut(&self, id: ShortcutId) -> Result<ShortcutList, Error> {
        self.change_shortcut(id, false).await
    }

    async fn change_shortcut(&self, id: ShortcutId, add: bool) -> Result<ShortcutList, Error> {
        let _changing = self.shortcuts.changing().await;
        match self.shortcuts.method().await {
            ShortcutMethod::Cosmic => {
                let change = if add {
                    shortcuts::add_cosmic
                } else {
                    shortcuts::remove_cosmic
                };
                tokio::task::spawn_blocking(move || change(id))
                    .await
                    .unwrap_or_else(|e| Err(Error::Write(e.to_string())))?;
            }
            ShortcutMethod::Portal => self.change_portal_shortcut(id, add).await?,
            ShortcutMethod::Windows => self.change_windows_shortcut(id, add).await?,
            ShortcutMethod::Manual if add => return Err(Error::Unsupported),
            ShortcutMethod::Manual => {}
        }
        Ok(self.shortcuts.list().await)
    }

    /// Bind the portal's shortcuts again with `id` added or taken out, and
    /// keep what the desktop bound in the config. On KDE Plasma, one taken
    /// out leaves KDE's settings too. On Hyprland, whose portal binds no
    /// keys, one added gets its keys in Hyprland's config, as on COSMIC: not
    /// on keys another bind holds, and one taken out loses them.
    ///
    /// A bind replaces every shortcut, so one that fails would leave none:
    /// the ones held before are bound again then.
    async fn change_portal_shortcut(&self, id: ShortcutId, add: bool) -> Result<(), Error> {
        if add && self.shortcuts.keys_taken_on_hyprland(id).await {
            return Err(Error::KeysTaken);
        }
        let desktop = shortcuts::desktop_name();
        let before = self.config.read().await.shortcuts.portal_on(&desktop);
        let wanted = shortcuts::with(&before, id, add);
        if add {
            self.take_desktop_keys(&[id]).await;
        }
        let changed = if add {
            self.shortcuts.bind_added(&wanted, id).await
        } else {
            self.shortcuts.bind_removed(&wanted, id).await
        };
        let bound = match changed {
            Ok(bound) => bound,
            Err(e) => {
                if let Err(again) = self.shortcuts.bind(&before).await {
                    warn!("Could not bind the shortcuts held before: {again:?}");
                }
                self.give_back_desktop_keys(&before).await;
                return Err(e);
            }
        };
        let kept: Vec<ShortcutId> = wanted
            .into_iter()
            .filter(|s| bound.iter().any(|b| b.id == *s))
            .collect();
        let refused = add && !kept.contains(&id);
        let added = add && !refused;
        self.give_back_desktop_keys(&kept).await;
        if let Err(e) = self
            .set_config_field(|c| c.shortcuts.set_portal_on(&desktop, kept))
            .await
        {
            warn!("Shortcuts changed but config save failed: {e}");
        }
        if refused {
            return Err(Error::Refused);
        }
        if added {
            self.shortcuts.bind_keys_on_hyprland(id).await;
        } else if !add {
            self.shortcuts.unbind_keys_on_hyprland(id).await?;
        }
        Ok(())
    }

    /// On Windows, register shortcut `id`'s keys or let go of them, and keep
    /// the ones added in the config, to register again at the next start.
    /// Elsewhere there is no such method.
    // `allow`, not `expect`: see `Shortcuts::method`.
    #[cfg_attr(
        not(windows),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "registering keys is Windows': elsewhere there is nothing to await"
        )
    )]
    async fn change_windows_shortcut(&self, id: ShortcutId, add: bool) -> Result<(), Error> {
        #[cfg(windows)]
        {
            if add {
                self.shortcuts.register(id).await?;
            } else {
                self.shortcuts.unregister(id).await;
            }
            if let Err(e) = self
                .set_config_field(|c| {
                    c.shortcuts.windows = shortcuts::with(&c.shortcuts.windows, id, add);
                })
                .await
            {
                warn!("Shortcuts changed but config save failed: {e}");
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (id, add);
            Err(Error::Unsupported)
        }
    }

    /// On Windows, register the keys of the shortcuts the user added and not
    /// registered yet: as the daemon starts, and whenever the list is read.
    /// One whose keys another program holds stays added, and the list says
    /// its keys are taken, until that program lets go.
    #[cfg(windows)]
    async fn register_saved_shortcuts(&self) {
        let saved = self.config.read().await.shortcuts.windows.clone();
        if saved.is_empty() {
            return;
        }
        let _changing = self.shortcuts.changing().await;
        for id in saved {
            if self.shortcuts.is_registered(id) {
                continue;
            }
            match self.shortcuts.register(id).await {
                Ok(()) => info!("Registered saved shortcut {id}"),
                Err(Error::KeysTaken) => {
                    log::debug!("Saved shortcut {id}: another program holds its keys");
                }
                Err(e) => warn!("Could not register saved shortcut {id}: {e:?}"),
            }
        }
    }

    /// Bind the shortcuts the user added through the portal on this desktop,
    /// as the daemon starts. Nothing is asked of the desktop when there are
    /// none, and ones added on another desktop are left for that one. One
    /// the desktop no longer has, removed in its settings, is forgotten. The
    /// config is left as it is when the bind fails: the portal may just not
    /// be up yet, and the next start tries again.
    pub(crate) async fn bind_saved_shortcuts(&self) {
        #[cfg(windows)]
        if self.shortcuts.method().await == ShortcutMethod::Windows {
            self.register_saved_shortcuts().await;
            return;
        }
        let desktop = shortcuts::desktop_name();
        let saved = self.config.read().await.shortcuts.portal_on(&desktop);
        if saved.is_empty() {
            return;
        }
        let _changing = self.shortcuts.changing().await;
        if self.shortcuts.method().await != ShortcutMethod::Portal {
            info!("Shortcuts saved for the portal, but this desktop has none: not bound");
            return;
        }
        // GNOME may hold the keys again, as it did before any were taken.
        self.take_desktop_keys(&saved).await;
        let bound = self.shortcuts.bind_saved(&saved).await;
        if let Ok(kept) = &bound {
            // On Hyprland, binds written under another app id point at
            // this one.
            self.shortcuts.retarget_on_hyprland(kept).await;
        }
        match bound {
            Ok(kept) if kept == saved => info!("Bound {} saved shortcuts", kept.len()),
            Ok(kept) => {
                self.give_back_desktop_keys(&kept).await;
                // Removed in the desktop's settings: forgotten here too, so
                // the page offers to add them again.
                info!(
                    "Bound {} saved shortcuts; the desktop no longer has the rest",
                    kept.len()
                );
                if let Err(e) = self
                    .set_config_field(|c| c.shortcuts.set_portal_on(&desktop, kept))
                    .await
                {
                    warn!("Shortcuts forgotten but config save failed: {e}");
                }
            }
            Err(e) => warn!("Could not bind the saved shortcuts: {e:?}"),
        }
    }

    /// GNOME holds Super Voice's keys for its own input-source switching.
    /// Take the ones of `ids` from it before they are bound, which is when
    /// GNOME grabs an app's keys, and keep which were taken, so only those
    /// are given back. Elsewhere nothing.
    async fn take_desktop_keys(&self, ids: &[ShortcutId]) {
        let taken = shortcuts::take_desktop_keys(ids).await;
        if taken.is_empty() {
            return;
        }
        let saved = self
            .set_config_field(|c| {
                let record = &mut c.shortcuts.gnome_keys_taken;
                for id in taken {
                    if !record.contains(&id) {
                        record.push(id);
                    }
                }
            })
            .await;
        if let Err(e) = saved {
            warn!("Shortcut keys taken from GNOME but config save failed: {e}");
        }
    }

    /// Give back the keys taken from GNOME for every shortcut not in
    /// `bound`, the ones the daemon binds now. Ones that could not be given
    /// back are kept, for the next change.
    async fn give_back_desktop_keys(&self, bound: &[ShortcutId]) {
        let unbound: Vec<ShortcutId> = self
            .config
            .read()
            .await
            .shortcuts
            .gnome_keys_taken
            .iter()
            .copied()
            .filter(|id| !bound.contains(id))
            .collect();
        if unbound.is_empty() {
            return;
        }
        let given = shortcuts::give_back_desktop_keys(&unbound).await;
        if given.is_empty() {
            return;
        }
        let saved = self
            .set_config_field(|c| {
                c.shortcuts
                    .gnome_keys_taken
                    .retain(|id| !given.contains(id));
            })
            .await;
        if let Err(e) = saved {
            warn!("Shortcut keys given back to GNOME but config save failed: {e}");
        }
    }
}

/// The pause, as `/shortcuts/pause` answers it.
fn pause_state(pause: &shortcuts::pause::Pause) -> ShortcutPause {
    let left = pause.left(tokio::time::Instant::now());
    ShortcutPause {
        status: "success".to_string(),
        paused: left.is_some(),
        // Rounded up: a pause with half a second left is still on.
        seconds_left: left.map_or(0, |left| {
            left.as_secs() + u64::from(left.subsec_nanos() > 0)
        }),
    }
}

impl SuperSTTDaemon {
    /// Whether the macOS shortcut listener is paused. See
    /// [`shortcuts::pause`].
    #[must_use]
    pub fn shortcut_pause(&self) -> ShortcutPause {
        pause_state(&self.shortcuts.pause)
    }

    /// Pause the macOS shortcut listener, or renew the pause, for
    /// [`LEASE`](shortcuts::pause::LEASE). A pause that begins is announced,
    /// `shortcuts_paused`, and so is its end when it is not renewed in time,
    /// `shortcuts_resumed`.
    pub fn pause_shortcuts(&self) {
        let hold = self.shortcuts.pause.hold(tokio::time::Instant::now());
        if hold.began {
            info!("The shortcut listener is paused while keys are recorded");
            self.events
                .publish_shared_status(DaemonStatusEvent::ShortcutsPaused);
        }
        let (shortcuts, events) = (Arc::clone(&self.shortcuts), Arc::clone(&self.events));
        tokio::spawn(async move {
            tokio::time::sleep_until(hold.until).await;
            if shortcuts.pause.expire(hold.turn) {
                info!("The shortcut listener's pause was not renewed; it takes its keys again");
                events.publish_shared_status(DaemonStatusEvent::ShortcutsResumed);
            }
        });
    }

    /// End the pause: the listener takes its keys again. Ending one that is
    /// not on changes nothing.
    pub fn resume_shortcuts(&self) {
        if self.shortcuts.pause.release() {
            info!("The shortcut listener takes its keys again");
            self.events
                .publish_shared_status(DaemonStatusEvent::ShortcutsResumed);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::daemon::events::{AnyReceiver, Topic};
    use crate::daemon::types::test_daemon;
    use crate::shortcuts::pause::LEASE;
    use std::time::Duration;

    /// The `daemon_status_changed` statuses published so far.
    async fn statuses(rx: &mut AnyReceiver) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(Ok((_, event))) =
            tokio::time::timeout(Duration::from_millis(1), rx.recv_json()).await
        {
            out.push(event["status"].as_str().unwrap_or_default().to_string());
        }
        out
    }

    /// A pause is announced once, however often it is renewed, and its end
    /// once, when it is released.
    #[tokio::test(start_paused = true)]
    async fn a_pause_is_announced_once_and_its_release_once() {
        let daemon = test_daemon().await;
        let mut rx = daemon.events.subscribe(Topic::DaemonStatusChanged);
        assert!(!daemon.shortcut_pause().paused);

        daemon.pause_shortcuts();
        let paused = daemon.shortcut_pause();
        assert!(paused.paused);
        assert_eq!(paused.seconds_left, LEASE.as_secs());
        tokio::time::advance(Duration::from_secs(10)).await;
        daemon.pause_shortcuts();
        assert_eq!(daemon.shortcut_pause().seconds_left, LEASE.as_secs());
        assert_eq!(statuses(&mut rx).await, ["shortcuts_paused"]);

        daemon.resume_shortcuts();
        let resumed = daemon.shortcut_pause();
        assert!(!resumed.paused);
        assert_eq!(resumed.seconds_left, 0);
        daemon.resume_shortcuts();
        assert_eq!(statuses(&mut rx).await, ["shortcuts_resumed"]);

        // The leases end nothing once the pause was released.
        tokio::time::sleep(LEASE * 2).await;
        assert_eq!(statuses(&mut rx).await, Vec::<String>::new());
    }

    /// A client that stops renewing, as one that crashed, leaves the
    /// shortcuts off for no longer than the lease: then the end is announced.
    #[tokio::test(start_paused = true)]
    async fn a_pause_not_renewed_ends_on_its_own() {
        let daemon = test_daemon().await;
        let mut rx = daemon.events.subscribe(Topic::DaemonStatusChanged);
        daemon.pause_shortcuts();
        tokio::time::sleep(Duration::from_secs(20)).await;
        daemon.pause_shortcuts();
        // The first lease ran out, but the renewal holds the pause.
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert!(daemon.shortcut_pause().paused);
        assert_eq!(statuses(&mut rx).await, ["shortcuts_paused"]);

        tokio::time::sleep(Duration::from_secs(16)).await;
        assert!(!daemon.shortcut_pause().paused);
        assert_eq!(statuses(&mut rx).await, ["shortcuts_resumed"]);
    }

    /// The pause names no feature: both features' clients hear it.
    #[tokio::test(start_paused = true)]
    async fn the_pause_names_no_feature() {
        let daemon = test_daemon().await;
        let mut rx = daemon.events.subscribe(Topic::DaemonStatusChanged);
        daemon.pause_shortcuts();
        let (_, event) = rx.recv_json().await.expect("shortcuts_paused");
        assert_eq!(event["status"], "shortcuts_paused");
        assert!(event.get("feature").is_none(), "{event}");
    }
}
