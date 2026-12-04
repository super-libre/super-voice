// SPDX-License-Identifier: GPL-3.0-only
//! Taking up Device Control (Accessibility before macOS 27) once the user
//! switches it on, without them restarting the daemon by hand.
//!
//! A daemon started without it keeps that answer for its life: the status's
//! check runs in a process of its own and sees the switch at once, but enigo
//! asks in the daemon's own process before it types, and refuses. So a
//! daemon that started without it, and that launchd runs, watches for the
//! switch, and once it is on and nothing is being recorded or said, shuts
//! down cleanly. launchd starts it again (`KeepAlive`), with the permission.

/// What a daemon started without Device Control does when it asks again.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterGrant {
    /// Not allowed yet, no answer, or busy: ask again later.
    Wait,
    /// Allowed, and idle: shut down, for launchd to start it again.
    Restart,
}

/// What to do when macOS answers `allowed_now`, while the daemon is `busy`
/// recording or speaking or not.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn after_grant(allowed_now: Option<bool>, busy: bool) -> AfterGrant {
    if allowed_now == Some(true) && !busy {
        AfterGrant::Restart
    } else {
        AfterGrant::Wait
    }
}

/// Whether launchd runs this process, by `XPC_SERVICE_NAME`: launchd puts
/// the job's label there, where a process started from a shell has `0` or
/// nothing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn run_by_launchd(xpc_service_name: Option<&str>) -> bool {
    xpc_service_name.is_some_and(|label| !label.is_empty() && label != "0")
}

/// Watch for Device Control, in a daemon started without it that launchd
/// runs: once it is on and `busy` says nothing is being recorded or said,
/// send `shutdown`. Nothing to watch otherwise, nor off macOS.
#[cfg(target_os = "macos")]
pub fn watch(
    busy: impl Fn() -> bool + Send + 'static,
    shutdown: tokio::sync::broadcast::Sender<()>,
) {
    use std::time::Duration;

    if super::macos::is_trusted() {
        return;
    }
    if !run_by_launchd(std::env::var("XPC_SERVICE_NAME").ok().as_deref()) {
        log::debug!(
            "not run by launchd: once Device Control is switched on, restart the daemon to type"
        );
        return;
    }
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(2));
        loop {
            every.tick().await;
            if after_grant(super::typing_allowed().await, busy()) == AfterGrant::Restart {
                log::info!(
                    "Device Control is switched on; restarting so that write mode can type (launchd starts the daemon again)"
                );
                let _ = shutdown.send(());
                return;
            }
        }
    });
}

/// See the macOS one: only macOS has Device Control.
#[cfg(not(target_os = "macos"))]
pub fn watch(
    _busy: impl Fn() -> bool + Send + 'static,
    _shutdown: tokio::sync::broadcast::Sender<()>,
) {
}

#[cfg(test)]
mod tests {
    use super::{AfterGrant, after_grant, run_by_launchd};

    /// launchd puts the job's label in `XPC_SERVICE_NAME`; a process started
    /// from a shell has `0` there, or nothing.
    #[test]
    fn launchd_names_its_job() {
        assert!(run_by_launchd(Some("org.superlibre.super-voice")));
        assert!(!run_by_launchd(Some("0")));
        assert!(!run_by_launchd(Some("")));
        assert!(!run_by_launchd(None));
    }

    /// Allowed now: restart, but never in the middle of a recording or of
    /// speech. Not allowed, or no answer: keep waiting.
    #[test]
    fn a_grant_restarts_the_daemon_once_it_is_idle() {
        assert_eq!(after_grant(Some(true), false), AfterGrant::Restart);
        assert_eq!(after_grant(Some(true), true), AfterGrant::Wait);
        assert_eq!(after_grant(Some(false), false), AfterGrant::Wait);
        assert_eq!(after_grant(None, false), AfterGrant::Wait);
    }
}
