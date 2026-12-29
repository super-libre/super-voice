// SPDX-License-Identifier: GPL-3.0-only

mod enigo_backend;
mod grant;
mod held_keys;
#[cfg(windows)]
mod send_input;
pub use grant::watch as watch_for_grant;
#[cfg(windows)]
pub use held_keys::{any_down as user_holds_keys, wait as wait_for_the_user};
#[cfg(windows)]
pub use send_input::press_copy;
#[cfg(target_os = "linux")]
mod xdg_portal_backend;
#[cfg(target_os = "linux")]
mod ydotool_backend;

use anyhow::Result;
use log::debug;
#[cfg(target_os = "linux")]
use log::warn;
use super_voice_shared::models::write_method::WriteMethod;

use enigo_backend::EnigoBackend;
#[cfg(target_os = "linux")]
use xdg_portal_backend::XdgPortalBackend;
#[cfg(target_os = "linux")]
use ydotool_backend::YdotoolBackend;

/// Keyboard simulation backend.
///
/// # Safety
///
/// `Simulator` is `Send + Sync` because it is only ever accessed by one
/// recording session at a time (guarded by `busy`). The `!Send`
/// inner type (`Enigo` with raw xkbcommon pointers) is never used
/// concurrently.
pub enum Simulator {
    /// [`WriteMethod::BuiltIn`] — enigo, which drives
    /// `zwp_virtual_keyboard_manager_v1` on Linux and CoreGraphics on macOS.
    /// The only backend that exists on both.
    BuiltIn(Box<EnigoBackend>),
    #[cfg(target_os = "linux")]
    Ydotool(YdotoolBackend),
    #[cfg(target_os = "linux")]
    XdgPortal(XdgPortalBackend),
    /// Test-only backend that records what *would* have been typed. Every
    /// real backend needs something a test host does not have — a live
    /// compositor, a portal, or the macOS Accessibility grant — so without
    /// this the typing path cannot be asserted on at all.
    #[cfg(test)]
    Capture {
        typed: std::sync::Arc<std::sync::Mutex<String>>,
        user: HeldByUser,
        /// How long a key waits for them to let go.
        limit: std::time::Duration,
    },
}

/// A test's user: whether they hold a shortcut's keys now, asked before each
/// key the capture backend types, as the Windows backend asks the keyboard.
#[cfg(test)]
pub(crate) type HeldByUser = Box<dyn Fn() -> bool + Send + Sync>;

// SAFETY: see Simulator doc comment — single-writer access enforced by daemon.
unsafe impl Send for Simulator {}
unsafe impl Sync for Simulator {}

impl Simulator {
    /// Create a simulator for the requested write method.
    ///
    /// # Errors
    /// Returns an error when a *specific* method is requested and fails, or —
    /// for `Auto` — when every backend in the chain is unavailable.
    pub async fn new(method: WriteMethod) -> Result<Self> {
        let sim = match method {
            WriteMethod::Auto => Self::auto().await?,
            #[cfg(target_os = "linux")]
            WriteMethod::XdgDesktopPortal => {
                let backend = XdgPortalBackend::new().await?;
                Self::XdgPortal(backend)
            }
            #[cfg(target_os = "linux")]
            WriteMethod::Ydotool => {
                anyhow::ensure!(YdotoolBackend::is_available(), "ydotool is not available");
                Self::Ydotool(YdotoolBackend::new())
            }
            WriteMethod::BuiltIn => Self::BuiltIn(Box::new(EnigoBackend::new()?)),
            // Asking for a Linux session technology on macOS is not a runtime
            // failure to retry but a request that can never be satisfied, so
            // it is named as such rather than reported as "unavailable".
            #[cfg(not(target_os = "linux"))]
            other => anyhow::bail!(
                "write method `{other}` is Linux-only and cannot be used on this platform"
            ),
        };
        Ok(sim)
    }

    /// Auto-detect: built-in → XDG Portal → ydotool.
    ///
    /// The built-in backend leads because it needs nothing installed beyond a
    /// compositor exposing `zwp_virtual_keyboard_manager_v1`, types the user's
    /// actual layout, and costs no D-Bus round-trips or authorization prompt.
    /// The portal follows for sessions that withhold the virtual-keyboard
    /// global, and ydotool last since it needs a running `ydotoold` and types a
    /// hardcoded US-QWERTY map.
    ///
    /// # Errors
    /// Only when every backend is unavailable. The message carries each rung's
    /// reason: a failed recording is the daemon's sole chance to explain why
    /// nothing can type.
    #[cfg(target_os = "linux")]
    async fn auto() -> Result<Self> {
        debug!("Auto-detecting write method...");
        let mut unavailable = Vec::new();

        match EnigoBackend::new() {
            Ok(backend) => return Ok(Self::BuiltIn(Box::new(backend))),
            Err(e) => {
                debug!("Built-in write method unavailable: {e}");
                unavailable.push(format!("built-in ({e})"));
            }
        }

        let portal_available = XdgPortalBackend::is_available().await;
        debug!("XDG Desktop Portal available: {portal_available}");
        if portal_available {
            match XdgPortalBackend::new().await {
                Ok(backend) => return Ok(Self::XdgPortal(backend)),
                Err(e) => {
                    warn!("XDG Portal available but session failed: {e}");
                    unavailable.push(format!("XDG Desktop Portal ({e})"));
                }
            }
        } else {
            unavailable
                .push("XDG Desktop Portal (RemoteDesktop interface not on the session bus)".into());
        }

        let ydotool_available = YdotoolBackend::is_available();
        debug!("ydotool available: {ydotool_available}");
        if ydotool_available {
            return Ok(Self::Ydotool(YdotoolBackend::new()));
        }
        unavailable.push("ydotool (not installed or ydotoold not running)".into());

        anyhow::bail!(
            "no write method available — tried {}",
            unavailable.join(", ")
        )
    }

    /// Auto-detect on macOS and Windows, where the chain has one rung.
    ///
    /// Not a degenerate case of the Linux chain. The two fallbacks there
    /// exist because a Wayland compositor may withhold the virtual-keyboard
    /// global, leaving a working session with no way to type; CoreGraphics
    /// event posting has no such variation between machines. What gates it
    /// instead is a permission — the daemon must hold Accessibility — and a
    /// second backend would not help, because every way of synthesizing a
    /// key event on macOS is behind the same grant.
    ///
    /// So there is nothing to fall back *to*, and the failure is reported
    /// rather than walked around. enigo checks the grant itself
    /// (`AXIsProcessTrusted`) and reports it distinctly, so the message a
    /// user sees already names the checkbox — see
    /// `enigo_backend::describe_connection_failure`.
    ///
    /// # Errors
    /// When enigo cannot open a keyboard connection: no Accessibility grant,
    /// or no window server to talk to at all (an ssh session, or a
    /// `LaunchDaemon` in the system context rather than a `LaunchAgent` in the
    /// user's).
    ///
    /// Windows has the same one rung: enigo, through `SendInput`, which needs
    /// no permission.
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg(not(target_os = "linux"))]
    #[allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "shares a signature with the Linux arm, which awaits the portal probe"
    )]
    async fn auto() -> Result<Self> {
        debug!("Auto-detecting write method...");
        match EnigoBackend::new() {
            Ok(backend) => Ok(Self::BuiltIn(Box::new(backend))),
            // Not prefixed with "no write method available — tried …" the way
            // the Linux arm is: there is one method here, and its own error
            // already says what to do about it.
            Err(e) => Err(e),
        }
    }

    /// Whether this backend may be held across recordings.
    ///
    /// Everything except the built-in backend is cached. Rebuilding the
    /// portal session costs
    /// three D-Bus round-trips before capture can start and may prompt the
    /// user for authorization each time, so paying it per recording is not an
    /// option. enigo is the exception: Wayland compositors recycle idle
    /// connections, leaving a stale `Con` that fails silently on the next
    /// recording, and recreating it is cheap.
    #[must_use]
    pub fn is_cacheable(&self) -> bool {
        !matches!(self, Self::BuiltIn(_))
    }

    /// The concrete method this simulator drives.
    ///
    /// Never `Auto` in a shipped build: `auto()` resolves the chain at
    /// construction, and this is the only way a client can learn which rung it
    /// landed on (`POST /write_method/test`). The test-only capture backend
    /// types through no real method and so reports the unresolved `Auto`.
    #[must_use]
    pub fn resolved_method(&self) -> WriteMethod {
        match self {
            #[cfg(target_os = "linux")]
            Self::XdgPortal(_) => WriteMethod::XdgDesktopPortal,
            #[cfg(target_os = "linux")]
            Self::Ydotool(_) => WriteMethod::Ydotool,
            Self::BuiltIn(_) => WriteMethod::BuiltIn,
            #[cfg(test)]
            Self::Capture { .. } => WriteMethod::Auto,
        }
    }

    /// Human-readable name for logging.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::XdgPortal(_) => "XDG Desktop Portal",
            #[cfg(target_os = "linux")]
            Self::Ydotool(_) => "ydotool",
            Self::BuiltIn(_) => "built-in",
            #[cfg(test)]
            Self::Capture { .. } => "capture (test)",
        }
    }

    /// Type text using the active backend. Async so the portal backend awaits
    /// its D-Bus calls directly and the blocking backends yield the worker
    /// (audit Tier 3 #35).
    ///
    /// # Errors
    /// Returns an error if the backend fails to simulate key input.
    ///
    /// # Panics
    /// The test-only capture backend panics if its buffer mutex is poisoned.
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "the awaiting arm is the XDG portal backend, which is Linux-only"
        )
    )]
    pub async fn type_text(&mut self, text: &str) -> Result<()> {
        match self {
            // The enigo/ydotool backends are synchronous and `!Send`; run them
            // under `block_in_place` so their handle never crosses an await and
            // the runtime spins up a replacement worker rather than stalling. The
            // portal backend is genuinely async — await it directly.
            Self::BuiltIn(b) => tokio::task::block_in_place(|| b.type_text(text)),
            #[cfg(target_os = "linux")]
            Self::Ydotool(_) => tokio::task::block_in_place(|| YdotoolBackend::type_text(text)),
            #[cfg(target_os = "linux")]
            Self::XdgPortal(b) => b.type_text(text).await,
            #[cfg(test)]
            Self::Capture { typed, user, limit } => {
                for c in text.chars() {
                    held_keys::wait_while(&*user, *limit)?;
                    typed.lock().expect("capture buffer poisoned").push(c);
                }
                Ok(())
            }
        }
    }

    /// Press the Space key once using the active backend, as the key itself
    /// rather than a typed character, so no backend swaps a keymap for it.
    ///
    /// # Errors
    /// Returns an error if the backend fails to simulate the key.
    ///
    /// # Panics
    /// The test-only capture backend panics if its buffer mutex is poisoned.
    // `allow`, not `expect`: see `backspace_n`.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "the awaiting arm is the XDG portal backend, which is Linux-only"
        )
    )]
    pub async fn tap_space(&mut self) -> Result<()> {
        match self {
            Self::BuiltIn(b) => tokio::task::block_in_place(|| b.tap_space()),
            #[cfg(target_os = "linux")]
            Self::Ydotool(_) => tokio::task::block_in_place(YdotoolBackend::tap_space),
            #[cfg(target_os = "linux")]
            Self::XdgPortal(b) => b.tap_space().await,
            #[cfg(test)]
            Self::Capture { typed, user, limit } => {
                held_keys::wait_while(&*user, *limit)?;
                typed.lock().expect("capture buffer poisoned").push(' ');
                Ok(())
            }
        }
    }

    /// Backspace N characters using the active backend.
    ///
    /// # Errors
    /// Returns an error if the backend fails to simulate key input.
    ///
    /// # Panics
    /// The test-only capture backend panics if its buffer mutex is poisoned.
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "the awaiting arm is the XDG portal backend, which is Linux-only"
        )
    )]
    pub async fn backspace_n(&mut self, n: usize) -> Result<()> {
        match self {
            Self::BuiltIn(b) => tokio::task::block_in_place(|| b.backspace_n(n)),
            #[cfg(target_os = "linux")]
            Self::Ydotool(_) => tokio::task::block_in_place(|| YdotoolBackend::backspace_n(n)),
            #[cfg(target_os = "linux")]
            Self::XdgPortal(b) => b.backspace_n(n).await,
            #[cfg(test)]
            Self::Capture { typed, user, limit } => {
                for _ in 0..n {
                    held_keys::wait_while(&*user, *limit)?;
                    // By char, not byte: a real backspace removes one
                    // grapheme, and truncating mid-UTF-8 would panic.
                    typed.lock().expect("capture buffer poisoned").pop();
                }
                Ok(())
            }
        }
    }
}

impl Simulator {
    /// Whether another app holds secure keyboard entry, which drops every
    /// key this simulator would send. The test backend types into a buffer,
    /// so it never asks the machine it runs on.
    #[must_use]
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    pub fn secure_input_on(&self) -> bool {
        #[cfg(test)]
        if matches!(self, Self::Capture { .. }) {
            return false;
        }
        secure_input_on()
    }

    /// Whether the user holds a key that would change what is typed, as the
    /// shortcut's keys do. The next key waits for them then
    /// ([`held_keys`]). Never on Linux or macOS, which don't wait.
    #[must_use]
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    pub fn waits_for_the_user(&self) -> bool {
        #[cfg(test)]
        if let Self::Capture { user, .. } = self {
            return user();
        }
        held_keys::any_down()
    }
}

#[cfg(test)]
impl Simulator {
    /// A simulator that accumulates typed text instead of driving a keyboard.
    /// Returns the simulator and a handle to the accumulated text.
    pub(crate) fn capture() -> (Self, std::sync::Arc<std::sync::Mutex<String>>) {
        let typed = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let sim = Self::Capture {
            typed: std::sync::Arc::clone(&typed),
            user: Box::new(|| false),
            limit: std::time::Duration::ZERO,
        };
        (sim, typed)
    }

    /// [`Self::capture`] with a user who holds the shortcut's keys whenever
    /// `user` says so, given what is typed so far. A key waits up to `limit`
    /// for them.
    pub(crate) fn capture_while(
        user: impl Fn(&str) -> bool + Send + Sync + 'static,
        limit: std::time::Duration,
    ) -> (Self, std::sync::Arc<std::sync::Mutex<String>>) {
        let (_, typed) = Self::capture();
        let so_far = std::sync::Arc::clone(&typed);
        let sim = Self::Capture {
            typed: std::sync::Arc::clone(&typed),
            user: Box::new(move || user(&so_far.lock().expect("capture buffer poisoned"))),
            limit,
        };
        (sim, typed)
    }
}

#[cfg(test)]
mod tests {
    use super::Simulator;

    /// The capture backend has to behave like a real one — text accumulates and
    /// backspace removes trailing *characters* (not bytes) — or tests written
    /// against it will not reflect what lands in a user's window.
    #[tokio::test]
    async fn capture_backend_accumulates_text_and_honors_backspace() {
        let (mut sim, buf) = Simulator::capture();

        sim.type_text("hello").await.expect("type");
        sim.type_text(" wörld").await.expect("type");
        assert_eq!(*buf.lock().unwrap(), "hello wörld");

        // Multi-byte char must be removed whole.
        sim.backspace_n(4).await.expect("backspace");
        assert_eq!(*buf.lock().unwrap(), "hello w");

        assert_eq!(sim.name(), "capture (test)");
    }

    /// Caching is the default; only enigo opts out. A regression that inverts
    /// this rebuilds the portal session before every recording, costing three
    /// D-Bus round-trips and possibly an authorization prompt. enigo itself
    /// needs a live compositor to construct, so this pins the side of the rule
    /// that is reachable in a test.
    #[test]
    fn backends_are_cached_by_default() {
        let (sim, _buf) = Simulator::capture();
        assert!(sim.is_cacheable());
    }
}

/// Say in the log at daemon startup whether macOS lets the daemon type.
///
/// Without Device Control (Accessibility before macOS 27) the daemon
/// transcribes perfectly and types nothing; its words go to the clipboard
/// instead. The daemon can't ask for it: it runs as a background agent, and
/// macOS lets no background agent put up the prompt. macOS decides for the
/// daemon by the app it runs inside, so the app asks, and the switch to turn
/// on is Super Voice's.
///
/// Also removes the mark an earlier daemon left when it tried to prompt
/// itself, which nothing reads any more.
///
/// Advisory only: a `false` here does not stop the daemon. Transcription over
/// the HTTP protocol works without ever typing anything, and a client that
/// only reads transcripts has no use for the grant.
#[cfg(target_os = "macos")]
pub fn probe_accessibility_permission() {
    forget_prompted_mark(&super_voice_shared::paths::state_dir());
    if macos::is_trusted() {
        debug!("Accessibility permission granted; write mode can type");
    } else {
        log::warn!(
            "Write mode will not be able to type until Super Voice is switched on in System \
             Settings › Privacy & Security › Device Control (Accessibility before macOS 27); \
             the app asks macOS to list it there (dictations go to the clipboard meanwhile)"
        );
    }
}

/// Remove the `accessibility-prompted` mark from the state folder `dir`: an
/// earlier daemon left it there to prompt only once. Not there is fine.
#[cfg(any(target_os = "macos", test))]
fn forget_prompted_mark(dir: &std::path::Path) {
    match std::fs::remove_file(dir.join("accessibility-prompted")) {
        Ok(()) => debug!("Removed the old accessibility-prompted mark"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => debug!("Could not remove the old accessibility-prompted mark: {e}"),
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::forget_prompted_mark;

    /// The mark an earlier daemon left is removed, and its absence is fine.
    #[test]
    fn the_old_prompted_mark_is_removed() {
        let dir = tempfile::tempdir().expect("a folder");
        let mark = dir.path().join("accessibility-prompted");
        std::fs::write(&mark, "/Applications/Super Voice.app").expect("a mark");
        forget_prompted_mark(dir.path());
        assert!(!mark.exists());
        forget_prompted_mark(dir.path());
    }
}

/// The argument that makes the daemon answer whether it may type, in its
/// exit code, and exit: see [`answer_check`].
pub const CHECK_ARG: &str = "--typing-allowed";

/// In a daemon started with [`CHECK_ARG`], the exit code that answers: 0
/// while macOS lets it type, 1 while it doesn't. `None` in a daemon started
/// to serve, which goes on.
#[must_use]
pub fn answer_check() -> Option<i32> {
    #[cfg(target_os = "macos")]
    let allowed = macos::is_trusted;
    #[cfg(not(target_os = "macos"))]
    let allowed = || false;
    crate::self_check::answer(CHECK_ARG, allowed)
}

/// Whether the daemon may type into other apps, as far as it can tell
/// without trying: on macOS, whether it holds Device Control (Accessibility
/// before macOS 27). `None` elsewhere: a Linux keyboard is a compositor's
/// global, a portal session or ydotool, and finding out means building one,
/// which with the portal puts a dialog in front of the user.
///
/// Asked in a process of its own ([`crate::self_check`]): the daemon's own
/// process keeps the answer it got first. It is what `GET /status` reports
/// as `stt.can_type`, which the app reads every 2 s while it shows how to
/// switch it on, so a switch flipped in System Settings shows at once.
#[cfg(target_os = "macos")]
pub async fn typing_allowed() -> Option<bool> {
    static ASKED: crate::self_check::Question = crate::self_check::Question::new(CHECK_ARG);
    Some(ASKED.ask(macos::is_trusted).await)
}

/// See the macOS one: elsewhere the daemon can't tell without trying.
#[cfg(not(target_os = "macos"))]
#[allow(
    clippy::unused_async,
    reason = "the same signature as the macOS one, which waits"
)]
pub async fn typing_allowed() -> Option<bool> {
    None
}

/// Whether the daemon's own process may type: what enigo goes by. Unlike
/// [`typing_allowed`] it keeps the answer the process got first, so it can
/// say no after the user switched it on, until the daemon restarts
/// ([`watch_for_grant`]). For a caller that can't wait on a process.
#[cfg(target_os = "macos")]
#[must_use]
pub fn typing_allowed_here() -> Option<bool> {
    Some(macos::is_trusted())
}

/// Whether another app holds secure keyboard entry (a password field, a
/// terminal with Secure Keyboard Entry on): macOS then hands no synthetic key
/// to anyone, and typing would drop every key without an error. Never on
/// other platforms.
#[cfg(target_os = "macos")]
#[must_use]
pub fn secure_input_on() -> bool {
    macos::secure_input_on()
}

/// See the macOS one: no other platform has secure keyboard entry.
#[cfg(not(target_os = "macos"))]
#[must_use]
pub const fn secure_input_on() -> bool {
    false
}

/// The two questions only macOS can answer, each one call.
#[cfg(target_os = "macos")]
mod macos {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        /// `Boolean AXIsProcessTrusted(void)`: never prompts.
        fn AXIsProcessTrusted() -> u8;
    }

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        /// `Boolean IsSecureEventInputEnabled(void)`.
        fn IsSecureEventInputEnabled() -> u8;
    }

    pub fn is_trusted() -> bool {
        // SAFETY: no arguments and no preconditions; it reads the TCC entry
        // of the calling process.
        unsafe { AXIsProcessTrusted() != 0 }
    }

    pub fn secure_input_on() -> bool {
        // SAFETY: no arguments and no preconditions.
        unsafe { IsSecureEventInputEnabled() != 0 }
    }
}
