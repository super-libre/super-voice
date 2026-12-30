// SPDX-License-Identifier: GPL-3.0-only
//! Super Voice's keyboard shortcuts, which the daemon owns: `/v1/shortcuts`.
//!
//! The daemon owns them so every client sees the same answer, and so a client
//! that cannot write desktop settings, like a sandboxed app, can still add
//! one. How a shortcut gets onto the desktop depends on the desktop:
//!
//! 1. COSMIC: an entry in its custom-shortcuts file
//!    ([`super_voice_shared::cosmic_shortcuts`]), which runs `voice`.
//! 2. A desktop with the `GlobalShortcuts` portal, such as KDE Plasma, GNOME
//!    or Hyprland: the daemon binds it in a portal session it holds
//!    ([`portal`]), and runs the same `voice` when it is pressed. The ones
//!    the user added are in the config, and bound again at every start. The
//!    portal cannot unbind one: on KDE Plasma, KDE's shortcut service is told
//!    to forget it, on GNOME it is taken out of GNOME's record of the app's
//!    shortcuts, and elsewhere the user removes it in the desktop's settings.
//!    GNOME holds Super Voice's keys for input-source switching, so there the
//!    daemon takes them over first, as Dictate's entry does on COSMIC
//!    ([`gnome`]). Hyprland's portal binds no keys: the daemon binds them in
//!    Hyprland's config, in a file of its own the config loads
//!    ([`hyprland`]), and where it cannot, the user binds them there, to the
//!    global shortcut the list names.
//! 3. Windows: the daemon registers the keys itself, while it runs
//!    ([`windows`]), and runs the same `voice` when they are pressed. The
//!    ones the user added are in the config, and registered again at every
//!    start.
//! 4. Anything else: the user binds the command in the desktop's settings.
//!
//! Contract: `docs/protocol/endpoints/v1/shortcuts.md`.

#[cfg(target_os = "linux")]
mod gnome;
pub mod held;
pub mod hyprland;
pub mod pause;
#[cfg(target_os = "linux")]
pub mod portal;
#[cfg(windows)]
pub mod windows;

use log::{info, warn};
use super_voice_shared::cosmic_shortcuts::{self, Status};
use super_voice_shared::hyprland_shortcuts::{self, Format};
use super_voice_shared::models::shortcuts::{
    Shortcut, ShortcutId, ShortcutList, ShortcutMethod, ShortcutState,
};

/// Why a shortcut could not be added or removed.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Another shortcut holds its keys.
    KeysTaken,
    /// The user said no in the desktop's dialog.
    Refused,
    /// This desktop has no method the daemon can add it with.
    Unsupported,
    /// The desktop's settings could not be changed.
    Write(String),
}

/// One shortcut the desktop has bound through the portal, and its keys as the
/// desktop describes them.
#[cfg(target_os = "linux")]
pub use portal::Bound;

/// One shortcut the desktop has bound through the portal. Only Linux has the
/// portal, so elsewhere there never is one.
#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bound {
    pub id: ShortcutId,
    pub keys: String,
}

/// The daemon's hold on the desktop's shortcuts: how it puts them there, and
/// on a desktop with the portal, the session that holds them.
#[derive(Default)]
pub struct Shortcuts {
    /// The method, once one is found. `manual` is not kept: the portal may
    /// only have been slow to start, and asking again is cheap.
    method: std::sync::OnceLock<ShortcutMethod>,
    /// Held across a whole change, so two at once cannot each bind the set
    /// the other is replacing.
    changing: tokio::sync::Mutex<()>,
    #[cfg(target_os = "linux")]
    session: tokio::sync::Mutex<Option<portal::Session>>,
    /// The app id the portal knew the last session by, when the daemon could
    /// tell: on Hyprland, what a shortcut's global shortcut is named under,
    /// even once its session is closed.
    #[cfg(target_os = "linux")]
    app_id: std::sync::Mutex<Option<String>>,
    /// Whether the macOS shortcut listener is paused while a client records
    /// new keys. See [`pause`].
    pub pause: pause::Pause,
    /// When each shortcut went down and came up, as the portal said, or on
    /// Windows as the daemon saw. See [`held`].
    pub held: std::sync::Arc<held::Held>,
    /// On Windows, the thread that registers the keys, once started, or why
    /// it could not be.
    #[cfg(windows)]
    keys: std::sync::OnceLock<Result<windows::Keys, String>>,
}

impl Shortcuts {
    /// How the daemon puts shortcuts on the desktop it runs in: on Linux by
    /// the desktop, on Windows `windows`, and anywhere else `manual`.
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "detecting COSMIC and the portal is Linux's: elsewhere there is nothing to await"
        )
    )]
    pub async fn method(&self) -> ShortcutMethod {
        if let Some(method) = self.method.get() {
            return *method;
        }
        #[cfg(target_os = "linux")]
        let method = detect_method().await;
        #[cfg(windows)]
        let method = ShortcutMethod::Windows;
        #[cfg(not(any(target_os = "linux", windows)))]
        let method = ShortcutMethod::Manual;
        if method == ShortcutMethod::Manual {
            log::debug!("Keyboard shortcuts: manual");
        } else if self.method.set(method).is_ok() {
            info!("Keyboard shortcuts: {method}");
        }
        method
    }

    /// Taken across a change to the shortcuts.
    pub async fn changing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing.lock().await
    }

    /// Every shortcut and where it stands.
    pub async fn list(&self) -> ShortcutList {
        let method = self.method().await;
        #[cfg(windows)]
        if method == ShortcutMethod::Windows {
            return self.list_on_windows().await;
        }
        let cosmic_file = if method == ShortcutMethod::Cosmic {
            tokio::task::spawn_blocking(cosmic_file)
                .await
                .unwrap_or_default()
        } else {
            String::new()
        };
        let bound = self.bound().await;
        let app_id = self.app_id();
        let desktop = desktop_name();
        #[cfg(target_os = "linux")]
        let hypr = if method == ShortcutMethod::Portal && is_hyprland(Some(&desktop)) {
            Some(hyprland_view().await)
        } else {
            None
        };
        #[cfg(not(target_os = "linux"))]
        let hypr: Option<hyprland::View> = None;
        list_from(
            method,
            &desktop,
            &cosmic_file,
            &bound,
            app_id.as_deref(),
            hypr.as_ref(),
        )
    }

    /// The app id the portal knew the last session by, when the daemon could
    /// tell. None before a session was opened, and off Linux.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(clippy::unused_self, reason = "the portal session it reads is Linux's")
    )]
    fn app_id(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            self.app_id
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// Open a portal session ([`open_session`]), and keep the app id the
    /// portal knows it by.
    #[cfg(target_os = "linux")]
    async fn open_session(&self) -> Result<portal::Session, Error> {
        let session = open_session(std::sync::Arc::clone(&self.held)).await?;
        *self
            .app_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            session.app_id().map(str::to_string);
        Ok(session)
    }

    /// The shortcuts bound through the portal now: none without a session.
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "the portal session it awaits is Linux's"
        )
    )]
    async fn bound(&self) -> Vec<Bound> {
        #[cfg(target_os = "linux")]
        if let Some(session) = self.session.lock().await.as_ref() {
            let listed = session.list().await.unwrap_or_else(|e| {
                warn!("Could not list the bound shortcuts: {e}");
                Vec::new()
            });
            return held(&desktop_name(), listed, &session.bound_at_bind());
        }
        Vec::new()
    }

    /// Bind exactly `set` through the portal, in a new session that replaces
    /// the one held, or close it when `set` is empty. Answers what the desktop
    /// bound.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when the user turned every one down,
    /// [`Error::Write`] when the portal failed, and [`Error::Unsupported`]
    /// where there is no portal.
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "the portal session it awaits is Linux's"
        )
    )]
    pub async fn bind(&self, set: &[ShortcutId]) -> Result<Vec<Bound>, Error> {
        #[cfg(target_os = "linux")]
        {
            let mut held = self.session.lock().await;
            if let Some(old) = held.take() {
                old.close().await;
            }
            if set.is_empty() {
                return Ok(Vec::new());
            }
            let session = self.open_session().await?;
            let bound = session.bind(set).await.map_err(Error::from)?;
            *held = Some(session);
            Ok(bound)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = set;
            Err(Error::Unsupported)
        }
    }

    /// [`Shortcuts::bind`] `set`, which the user just added `id` to. Answers
    /// what the desktop bound, without `id` when the user turned it down.
    ///
    /// KDE Plasma takes its dialog's Cancel as binding the shortcut with no
    /// keys, where it does nothing. So on KDE one bound with none is turned
    /// down: it is bound no more, and KDE is told to forget it, so adding it
    /// again asks again.
    ///
    /// # Errors
    ///
    /// As [`Shortcuts::bind`], and [`Error::Write`] when KDE could not be
    /// told to forget one turned down.
    pub async fn bind_added(
        &self,
        set: &[ShortcutId],
        id: ShortcutId,
    ) -> Result<Vec<Bound>, Error> {
        let bound = self.bind(set).await?;
        #[cfg(target_os = "linux")]
        if on_kde() && bound.iter().any(|b| b.id == id && b.keys.is_empty()) {
            info!("KDE bound shortcut {id} with no keys: the user turned it down");
            let bound = self.bind(&with(set, id, false)).await?;
            forget_on_kde(id).await?;
            return Ok(bound);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = id;
        Ok(bound)
    }

    /// [`Shortcuts::bind`] `set`, which the user just took `id` out of.
    ///
    /// The desktop is told to forget `id` too, so it leaves the desktop's
    /// settings and frees its keys: on KDE Plasma by KDE's shortcut service,
    /// and on GNOME by taking it out of GNOME's record of the app's
    /// shortcuts. Hyprland keeps its registration until it quits, but its
    /// presses reach Super Voice no more; the daemon takes its bind out of
    /// Hyprland's config after ([`Shortcuts::unbind_keys_on_hyprland`]).
    /// Elsewhere the desktop keeps it in its settings until the user removes
    /// it there.
    ///
    /// # Errors
    ///
    /// As [`Shortcuts::bind`], and [`Error::Write`] when the desktop could
    /// not be told to forget it.
    pub async fn bind_removed(
        &self,
        set: &[ShortcutId],
        id: ShortcutId,
    ) -> Result<Vec<Bound>, Error> {
        let bound = self.bind(set).await?;
        #[cfg(target_os = "linux")]
        if on_kde() {
            forget_on_kde(id).await?;
        } else if on_gnome() {
            forget_on_gnome(id).await?;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = id;
        Ok(bound)
    }

    /// Bind the shortcuts `saved` at a start, and answer the ones kept: one
    /// the user removed in the desktop's settings is not, so the page offers
    /// to add it again.
    ///
    /// 1. KDE Plasma lists, in a new session, the shortcuts it kept, so only
    ///    those are bound.
    /// 2. GNOME and Hyprland list nothing until a bind, so every saved one
    ///    is bound. GNOME asks again, in its dialog, for one removed in its
    ///    settings: one the user turns down there is not kept.
    ///
    /// # Errors
    ///
    /// As [`Shortcuts::bind`].
    // `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
    // and later releases under `unused_async`, so either `expect` goes unfulfilled
    // on some toolchain.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "the portal session it awaits is Linux's"
        )
    )]
    pub async fn bind_saved(&self, saved: &[ShortcutId]) -> Result<Vec<ShortcutId>, Error> {
        #[cfg(target_os = "linux")]
        {
            let mut held = self.session.lock().await;
            if let Some(old) = held.take() {
                old.close().await;
            }
            let session = self.open_session().await?;
            // Only KDE Plasma lists, before a bind, the shortcuts it kept.
            let asked = if on_kde() {
                match session.list().await {
                    Ok(listed) => still_kept(saved, &listed),
                    Err(e) => {
                        warn!("Could not ask which shortcuts the desktop kept: {e:#}");
                        saved.to_vec()
                    }
                }
            } else {
                saved.to_vec()
            };
            if asked.is_empty() {
                session.close().await;
                return Ok(asked);
            }
            match session.bind(&asked).await {
                Ok(bound) => {
                    *held = Some(session);
                    Ok(still_kept(&asked, &bound))
                }
                Err(portal::BindError::Cancelled) => {
                    session.close().await;
                    Ok(Vec::new())
                }
                Err(e) => Err(e.into()),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = saved;
            Err(Error::Unsupported)
        }
    }
}

#[cfg(windows)]
impl Shortcuts {
    /// The thread that registers the shortcuts' keys, started the first time
    /// it is needed. `None` when it could not be.
    fn keys(&self) -> Option<&windows::Keys> {
        let keys = self.keys.get_or_init(|| {
            windows::Keys::start(
                tokio::runtime::Handle::current(),
                std::sync::Arc::clone(&self.held),
            )
            .inspect_err(|e| {
                warn!("Shortcuts: {e}");
            })
        });
        keys.as_ref().ok()
    }

    /// Every shortcut and where it stands on Windows: registered, or not and
    /// whether another program holds its keys.
    async fn list_on_windows(&self) -> ShortcutList {
        let mut registered = Vec::new();
        let mut taken = Vec::new();
        if let Some(keys) = self.keys() {
            for id in ShortcutId::ALL {
                if keys.is_registered(id) {
                    registered.push(id);
                } else if !keys.free(id).await {
                    taken.push(id);
                }
            }
        }
        list_on_windows(&registered, &taken)
    }

    /// Register shortcut `id`'s keys.
    ///
    /// # Errors
    ///
    /// [`Error::KeysTaken`] when another program holds them, and
    /// [`Error::Write`] when Windows refused them otherwise.
    pub async fn register(&self, id: ShortcutId) -> Result<(), Error> {
        let keys = self
            .keys()
            .ok_or_else(|| Error::Write("the shortcut keys could not be registered".into()))?;
        keys.register(id).await.map_err(|refusal| match refusal {
            windows::Refusal::Taken => Error::KeysTaken,
            windows::Refusal::Failed(why) => Error::Write(why),
        })
    }

    /// Whether shortcut `id`'s keys are registered now.
    pub fn is_registered(&self, id: ShortcutId) -> bool {
        self.keys().is_some_and(|keys| keys.is_registered(id))
    }

    /// Let go of shortcut `id`'s keys.
    pub async fn unregister(&self, id: ShortcutId) {
        if let Some(keys) = self.keys() {
            keys.unregister(id).await;
        }
    }
}

/// The keys shortcut `id` has on Windows: as `global-hotkey` reads them, and
/// as people write them.
///
/// Win+Alt+Space dictates and Win+Alt+Shift+Space reads aloud: Linux's
/// Super+Space and Super+Shift+Space with Alt, since Windows keeps those two
/// for switching the input language. Ctrl+Alt+Space, the Mac's, is the
/// Claude app's on Windows, and Alt+Space opens a window's menu.
#[must_use]
pub const fn windows_keys(id: ShortcutId) -> (&'static str, &'static str) {
    match id {
        ShortcutId::Dictate => ("super+alt+Space", "Win+Alt+Space"),
        ShortcutId::ReadAloud => ("super+alt+shift+Space", "Win+Alt+Shift+Space"),
    }
}

/// Every shortcut and where it stands on Windows, given the ones whose keys
/// are `registered` and the ones whose keys another program holds, `taken`.
#[must_use]
pub fn list_on_windows(registered: &[ShortcutId], taken: &[ShortcutId]) -> ShortcutList {
    let shortcuts = ShortcutId::ALL
        .into_iter()
        .map(|id| {
            let state = if registered.contains(&id) {
                ShortcutState::Installed
            } else if taken.contains(&id) {
                ShortcutState::Taken
            } else {
                ShortcutState::Missing
            };
            Shortcut {
                id,
                state,
                keys: windows_keys(id).1.to_string(),
                command: format!("voice {}", cosmic(id).args),
                global_shortcut: None,
                config_line: None,
            }
        })
        .collect();
    ShortcutList {
        status: "success".to_string(),
        method: ShortcutMethod::Windows,
        removable: true,
        user_binds_keys: false,
        desktop: String::new(),
        shortcuts,
    }
}

/// The global shortcut `id` is under `app_id`: `super-voice-app:dictate`.
fn global_name(app_id: &str, id: ShortcutId) -> String {
    format!("{app_id}:{id}")
}

/// Run `work` off the async runtime: it reads and writes files.
#[cfg(target_os = "linux")]
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// What the list reads from Hyprland: its binds, and whether the daemon can
/// bind keys in its config.
#[cfg(target_os = "linux")]
async fn hyprland_view() -> hyprland::View {
    let Some(found) = hyprland::Hyprland::find() else {
        log::debug!("Hyprland: no instance to ask");
        return hyprland::View {
            binds: None,
            format: Format::Lua,
            writable: false,
        };
    };
    let binds = found
        .binds()
        .await
        .inspect_err(|e| log::debug!("Hyprland: could not read its binds: {e:#}"))
        .ok();
    let (format, fit) = blocking(move || match found.config() {
        Some(config) => (config.format(), config.check()),
        None => (Format::Lua, Err(hyprland_shortcuts::Unfit::Missing)),
    })
    .await
    .unwrap_or((Format::Lua, Err(hyprland_shortcuts::Unfit::Missing)));
    if let Err(why) = &fit {
        log::debug!("Hyprland: the user binds the keys, since {why}");
    }
    hyprland::View {
        binds: binds.clone(),
        format,
        writable: binds.is_some() && fit.is_ok(),
    }
}

impl Shortcuts {
    /// On Hyprland, whether another bind holds shortcut `id`'s keys, where
    /// the daemon binds them in its config. Elsewhere false.
    // `allow`, not `expect`: see `Shortcuts::method`.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "Hyprland is Linux's: elsewhere there is nothing to await"
        )
    )]
    pub async fn keys_taken_on_hyprland(&self, id: ShortcutId) -> bool {
        #[cfg(target_os = "linux")]
        if is_hyprland(desktop().as_deref()) {
            return hyprland_view().await.taken(id);
        }
        let _ = id;
        false
    }

    /// On Hyprland, bind shortcut `id`'s keys to its global shortcut in
    /// Hyprland's config, which its portal does not, and have Hyprland
    /// reload it. Nothing is written when a bind runs it already, or the
    /// config cannot be written: the list then says the user binds it. A
    /// bind Hyprland does not take is put back. Elsewhere nothing.
    // `allow`, not `expect`: see `Shortcuts::method`.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "Hyprland is Linux's: elsewhere there is nothing to await"
        )
    )]
    pub async fn bind_keys_on_hyprland(&self, id: ShortcutId) {
        #[cfg(target_os = "linux")]
        if is_hyprland(desktop().as_deref()) {
            let Some(app_id) = self.app_id() else {
                info!("Hyprland: no app id known for shortcut {id}: the user binds it");
                return;
            };
            bind_on_hyprland(id, &global_name(&app_id, id)).await;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = id;
    }

    /// On Hyprland, take shortcut `id`'s bind out of Super Voice's file in
    /// Hyprland's config, and have Hyprland reload it. Elsewhere nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Write`] when the file could not be written.
    // `allow`, not `expect`: see `Shortcuts::method`.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "Hyprland is Linux's: elsewhere there is nothing to await"
        )
    )]
    pub async fn unbind_keys_on_hyprland(&self, id: ShortcutId) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        if is_hyprland(desktop().as_deref()) {
            return unbind_on_hyprland(id).await;
        }
        let _ = id;
        Ok(())
    }

    /// On Hyprland, point the binds of `ids` in Super Voice's file at the
    /// app id the portal knows the daemon by now: a daemon the portal knew
    /// by another one before wrote them under that. Elsewhere nothing.
    // `allow`, not `expect`: see `Shortcuts::method`.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "Hyprland is Linux's: elsewhere there is nothing to await"
        )
    )]
    pub async fn retarget_on_hyprland(&self, ids: &[ShortcutId]) {
        #[cfg(target_os = "linux")]
        if is_hyprland(desktop().as_deref())
            && let Some(app_id) = self.app_id()
        {
            retarget_on_hyprland(ids, &app_id).await;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = ids;
    }
}

/// [`Shortcuts::bind_keys_on_hyprland`], for the global shortcut `global`.
#[cfg(target_os = "linux")]
async fn bind_on_hyprland(id: ShortcutId, global: &str) {
    let Some(found) = hyprland::Hyprland::find() else {
        info!("Hyprland: no instance to bind shortcut {id} in: the user binds it");
        return;
    };
    let bound = |binds: &[hyprland::Bind]| hyprland::bind_for(binds, id, Some(global)).is_some();
    match found.binds().await {
        Ok(binds) if bound(&binds) => {
            info!("Hyprland: {global} is bound already");
            return;
        }
        Ok(_) => {}
        Err(e) => {
            warn!("Hyprland: could not read its binds, so {global} is not bound: {e:#}");
            return;
        }
    }
    let lookup = found.clone();
    let Some(config) = blocking(move || lookup.config()).await.flatten() else {
        info!("Hyprland: no config found to bind {global} in: the user binds it");
        return;
    };
    let keys = hyprland::own_keys(id);
    let writer = config.clone();
    let global_owned = global.to_string();
    let written = blocking(move || writer.add(id, &keys, &global_owned))
        .await
        .unwrap_or_else(|| {
            Err(hyprland_shortcuts::Unfit::Io(
                "the write did not run".into(),
            ))
        });
    let undo = match written {
        Ok(undo) => undo,
        Err(why) => {
            info!("Hyprland: not binding {global} in its config, since {why}: the user binds it");
            return;
        }
    };
    if let Err(e) = found.reload().await {
        warn!("Hyprland: could not have it reload its config: {e:#}");
    }
    let taken = found.binds().await.is_ok_and(|binds| bound(&binds));
    if taken {
        info!(
            "Hyprland: bound {global} to {} in {}",
            cosmic(id).keys(),
            config.ours().display()
        );
        return;
    }
    warn!(
        "Hyprland did not take the bind for {global} from {}: put back, the user binds it",
        config.ours().display()
    );
    if let Some(undo) = undo {
        let writer = config.clone();
        match blocking(move || writer.undo(&undo)).await {
            Some(Ok(())) => {}
            Some(Err(e)) => warn!("Hyprland: could not put its config back: {e}"),
            None => warn!("Hyprland: could not put its config back"),
        }
        if let Err(e) = found.reload().await {
            warn!("Hyprland: could not have it reload its config: {e:#}");
        }
    }
}

/// [`Shortcuts::unbind_keys_on_hyprland`].
#[cfg(target_os = "linux")]
async fn unbind_on_hyprland(id: ShortcutId) -> Result<(), Error> {
    let Some(found) = hyprland::Hyprland::find() else {
        return Ok(());
    };
    let lookup = found.clone();
    let Some(config) = blocking(move || lookup.config()).await.flatten() else {
        return Ok(());
    };
    let writer = config.clone();
    let removed = blocking(move || writer.remove(id))
        .await
        .unwrap_or_else(|| {
            Err(hyprland_shortcuts::Unfit::Io(
                "the write did not run".into(),
            ))
        });
    match removed {
        Ok(false) => Ok(()),
        Ok(true) => {
            info!(
                "Hyprland: took shortcut {id}'s bind out of {}",
                config.ours().display()
            );
            if let Err(e) = found.reload().await {
                warn!("Hyprland: could not have it reload its config: {e:#}");
            }
            Ok(())
        }
        Err(why) => Err(Error::Write(format!(
            "could not take shortcut {id}'s bind out of {}: {why}",
            config.ours().display()
        ))),
    }
}

/// [`Shortcuts::retarget_on_hyprland`].
#[cfg(target_os = "linux")]
async fn retarget_on_hyprland(ids: &[ShortcutId], app_id: &str) {
    let Some(found) = hyprland::Hyprland::find() else {
        return;
    };
    let lookup = found.clone();
    let Some(config) = blocking(move || lookup.config()).await.flatten() else {
        return;
    };
    let mut changed = false;
    for &id in ids {
        let global = global_name(app_id, id);
        let writer = config.clone();
        let target = global.clone();
        match blocking(move || writer.retarget(id, &target)).await {
            Some(Ok(Some(_))) => {
                info!("Hyprland: pointed shortcut {id}'s bind at {global}");
                changed = true;
            }
            Some(Err(e)) => {
                warn!("Hyprland: could not point shortcut {id}'s bind at {global}: {e}");
            }
            Some(Ok(None)) | None => {}
        }
    }
    if changed && let Err(e) = found.reload().await {
        warn!("Hyprland: could not have it reload its config: {e:#}");
    }
}

#[cfg(target_os = "linux")]
impl From<portal::BindError> for Error {
    fn from(e: portal::BindError) -> Self {
        match e {
            portal::BindError::Cancelled => Self::Refused,
            portal::BindError::Failed(e) => Self::Write(format!("{e:#}")),
        }
    }
}

/// A portal session on a connection of its own: the app id registered on it
/// is the portal's first call there. Each press runs the shortcut's command,
/// and `held` hears of it and of each release first, for the take it starts.
#[cfg(target_os = "linux")]
async fn open_session(held: std::sync::Arc<held::Held>) -> Result<portal::Session, Error> {
    let conn = zbus::connection::Builder::session()
        .build()
        .await
        .map_err(|e| Error::Write(e.to_string()))?;
    let up = std::sync::Arc::clone(&held);
    portal::Session::open(
        conn,
        move |id| {
            held.pressed(id);
            run(id);
        },
        move |id| up.released(id),
    )
    .await
    .map_err(|e| Error::Write(format!("{e:#}")))
}

/// On GNOME, take the keys of `ids` from GNOME's input-source switching,
/// which holds them by default, before they are bound ([`gnome`]). Answers
/// the ones whose keys were taken. Elsewhere none, and a failure is logged:
/// the shortcut is bound all the same.
// `allow`, not `expect`: clippy 1.98 files these under `unused_async_trait_impl`
// and later releases under `unused_async`, so either `expect` goes unfulfilled
// on some toolchain.
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "GNOME's settings are Linux's: elsewhere there is nothing to await"
    )
)]
pub async fn take_desktop_keys(ids: &[ShortcutId]) -> Vec<ShortcutId> {
    #[cfg(target_os = "linux")]
    if on_gnome() {
        let mut taken = Vec::new();
        for &id in ids {
            match gnome::take(id).await {
                Ok(true) => {
                    info!("Took shortcut {id}'s keys from GNOME's input-source switching");
                    taken.push(id);
                }
                Ok(false) => {}
                Err(e) => warn!("Could not take shortcut {id}'s keys from GNOME: {e:#}"),
            }
        }
        return taken;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = ids;
    Vec::new()
}

/// On GNOME, give the keys of `ids` back to GNOME's input-source switching.
/// Answers the ones given back. Elsewhere none.
// `allow`, not `expect`: see `take_desktop_keys`.
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "GNOME's settings are Linux's: elsewhere there is nothing to await"
    )
)]
pub async fn give_back_desktop_keys(ids: &[ShortcutId]) -> Vec<ShortcutId> {
    #[cfg(target_os = "linux")]
    if on_gnome() {
        let mut given = Vec::new();
        for &id in ids {
            match gnome::give_back(id).await {
                Ok(()) => {
                    info!("Gave shortcut {id}'s keys back to GNOME's input-source switching");
                    given.push(id);
                }
                Err(e) => warn!("Could not give shortcut {id}'s keys back to GNOME: {e:#}"),
            }
        }
        return given;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = ids;
    Vec::new()
}

/// Have KDE Plasma's shortcut service forget shortcut `id`.
#[cfg(target_os = "linux")]
async fn forget_on_kde(id: ShortcutId) -> Result<(), Error> {
    let forgot = async {
        let conn = zbus::Connection::session().await?;
        portal::forget_on_kde(&conn, id).await
    };
    match forgot.await {
        Ok(had) => {
            info!("KDE forgot shortcut {id} (it had it: {had})");
            Ok(())
        }
        Err(e) => Err(Error::Write(format!(
            "could not have KDE forget shortcut {id}: {e:#}"
        ))),
    }
}

/// Take shortcut `id` out of GNOME's record of the app's shortcuts.
#[cfg(target_os = "linux")]
async fn forget_on_gnome(id: ShortcutId) -> Result<(), Error> {
    match gnome::forget(id).await {
        Ok(had) => {
            info!("GNOME forgot shortcut {id} (it had it: {had})");
            Ok(())
        }
        Err(e) => Err(Error::Write(format!(
            "could not have GNOME forget shortcut {id}: {e:#}"
        ))),
    }
}

/// The shortcuts a session holds, given what its `ListShortcuts` listed and
/// what its last `BindShortcuts` answered, on `desktop`
/// (`XDG_CURRENT_DESKTOP`).
///
/// Hyprland's portal keeps a shortcut registered for the app after the
/// session that bound it closes. Bound again in a new session, it is
/// "already registered": the bind answers it and its presses arrive in the
/// new session, but that session's list leaves it out. So on Hyprland what
/// the bind answered is held too. Elsewhere the list is what the desktop has
/// now, with any keys the user changed in its settings.
#[cfg(target_os = "linux")]
fn held(desktop: &str, listed: Vec<Bound>, at_bind: &[Bound]) -> Vec<Bound> {
    if !is_hyprland(Some(desktop)) {
        return listed;
    }
    let mut held = listed;
    for bound in at_bind {
        if !held.iter().any(|b| b.id == bound.id) {
            held.push(bound.clone());
        }
    }
    held.sort_by_key(|b| ShortcutId::ALL.iter().position(|id| *id == b.id));
    held
}

/// The ones of `saved` the desktop still lists.
#[cfg(target_os = "linux")]
fn still_kept(saved: &[ShortcutId], listed: &[Bound]) -> Vec<ShortcutId> {
    saved
        .iter()
        .copied()
        .filter(|id| listed.iter().any(|b| b.id == *id))
        .collect()
}

/// [`Shortcuts::method`] on Linux: COSMIC by its name in
/// `XDG_CURRENT_DESKTOP`, then the portal when the desktop offers
/// `GlobalShortcuts`.
#[cfg(target_os = "linux")]
async fn detect_method() -> ShortcutMethod {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    if is_cosmic(desktop.as_deref()) {
        ShortcutMethod::Cosmic
    } else {
        method_for(desktop.as_deref(), portal_available().await)
    }
}

#[cfg(target_os = "linux")]
async fn portal_available() -> bool {
    match zbus::Connection::session().await {
        Ok(conn) => portal::available(&conn).await,
        Err(e) => {
            log::debug!("GlobalShortcuts portal: no session bus ({e})");
            false
        }
    }
}

/// The desktop the daemon runs in: `XDG_CURRENT_DESKTOP`.
fn desktop() -> Option<String> {
    std::env::var("XDG_CURRENT_DESKTOP").ok()
}

/// The desktop the daemon runs in, as the config files the shortcuts added
/// on it under: `XDG_CURRENT_DESKTOP`, or nothing when it is unset.
#[must_use]
pub fn desktop_name() -> String {
    desktop().unwrap_or_default()
}

/// Whether `XDG_CURRENT_DESKTOP`, a `:`-separated list, names `name`.
fn names(desktop: Option<&str>, name: &str) -> bool {
    desktop.is_some_and(|desktop| desktop.split(':').any(|d| d.eq_ignore_ascii_case(name)))
}

/// Whether `XDG_CURRENT_DESKTOP` names COSMIC.
#[cfg(target_os = "linux")]
fn is_cosmic(desktop: Option<&str>) -> bool {
    names(desktop, "COSMIC")
}

/// Whether `XDG_CURRENT_DESKTOP` names KDE Plasma, whose portal differs from
/// the others in three ways the daemon minds:
///
/// 1. It lists, in a new session and before anything is bound in it, the
///    shortcuts it kept from the app's sessions before. GNOME and Hyprland
///    list nothing until a bind.
/// 2. KDE's shortcut service forgets a shortcut when asked, which the portal
///    cannot.
/// 3. Its dialog's Cancel binds the shortcut with no keys.
fn is_kde(desktop: Option<&str>) -> bool {
    names(desktop, "KDE")
}

/// Whether `XDG_CURRENT_DESKTOP` names Hyprland, whose portal binds no
/// keys: the user binds them in Hyprland's config, to the global shortcut the
/// portal registers. It keeps that registration for the app after the session
/// closes, until Hyprland quits.
fn is_hyprland(desktop: Option<&str>) -> bool {
    names(desktop, "Hyprland")
}

/// Whether the daemon runs on KDE Plasma.
#[cfg(target_os = "linux")]
fn on_kde() -> bool {
    is_kde(desktop().as_deref())
}

/// Whether the daemon runs on GNOME.
#[cfg(target_os = "linux")]
fn on_gnome() -> bool {
    is_gnome(desktop().as_deref())
}

/// Whether `XDG_CURRENT_DESKTOP` names GNOME.
fn is_gnome(desktop: Option<&str>) -> bool {
    names(desktop, "GNOME")
}

/// Whether `DELETE /shortcuts/{id}` takes a shortcut off the desktop by
/// `method`: COSMIC's file the daemon writes itself, KDE Plasma's shortcut
/// service forgets one when asked, and GNOME's record of the app's shortcuts
/// is a setting the daemon can change. On Hyprland one the daemon binds no
/// more reaches it no more, though Hyprland still lists it. Through the
/// portal elsewhere the desktop keeps it until the user removes it in its
/// own settings.
fn removable(method: ShortcutMethod, desktop: &str) -> bool {
    match method {
        ShortcutMethod::Cosmic | ShortcutMethod::Windows => true,
        ShortcutMethod::Portal => {
            is_kde(Some(desktop)) || is_gnome(Some(desktop)) || is_hyprland(Some(desktop))
        }
        ShortcutMethod::Manual => false,
    }
}

/// The method for an `XDG_CURRENT_DESKTOP`, given whether the desktop offers
/// the `GlobalShortcuts` portal. COSMIC's own file comes first: COSMIC has no
/// such portal, but another desktop's backend for it may be installed.
#[cfg(target_os = "linux")]
fn method_for(desktop: Option<&str>, portal: bool) -> ShortcutMethod {
    if is_cosmic(desktop) {
        ShortcutMethod::Cosmic
    } else if portal {
        ShortcutMethod::Portal
    } else {
        ShortcutMethod::Manual
    }
}

/// The COSMIC shortcut `id` is.
fn cosmic(id: ShortcutId) -> &'static cosmic_shortcuts::Shortcut {
    match id {
        ShortcutId::Dictate => &cosmic_shortcuts::DICTATE,
        ShortcutId::ReadAloud => &cosmic_shortcuts::READ_ALOUD,
    }
}

/// The `voice` a shortcut the daemon adds runs, and agy's hooks: the one
/// beside the daemon, under either name, since a build tree names it as its
/// crate does, or the one on `PATH` when there is none.
pub(crate) fn voice_program() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let dir = exe.parent()?.to_path_buf();
            ["voice", "super-voice-cli"]
                .into_iter()
                .map(|name| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
                .find(|voice| voice.is_file())
        })
        .map_or_else(|| "voice".to_string(), |voice| voice.display().to_string())
}

/// Run what shortcut `id` runs, as COSMIC's entry for it does: `voice` with
/// its arguments, which starts it or, pressed again, stops it. What `voice`
/// says when it fails is logged.
pub fn run(id: ShortcutId) {
    let args = cosmic(id).args;
    info!("Shortcut {id} pressed: voice {args}");
    let mut command = tokio::process::Command::new(voice_program());
    crate::console::no_window(&mut command)
        .args(args.split_whitespace())
        .stdin(std::process::Stdio::null());
    let command = command.output();
    tokio::spawn(async move {
        match command.await {
            Ok(out) if out.status.success() => {}
            Ok(out) => warn!(
                "voice {args} failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Err(e) => warn!("Could not run voice {args}: {e}"),
        }
    });
}

/// Every shortcut and where it stands, given the method, the desktop
/// (`XDG_CURRENT_DESKTOP`), COSMIC's shortcuts file's text for COSMIC, and
/// for the portal what it has bound and the app id it knows the daemon by,
/// when the daemon can tell.
///
/// On Hyprland, `hypr` is what the daemon read from it. A shortcut's
/// keys are those of the bind in its config that runs its global shortcut,
/// `<app id>:<id>`, and none when there is no such bind. Where the daemon
/// cannot write that config, the list says the user binds the keys.
#[must_use]
pub fn list_from(
    method: ShortcutMethod,
    desktop: &str,
    cosmic_file: &str,
    bound: &[Bound],
    app_id: Option<&str>,
    hypr: Option<&hyprland::View>,
) -> ShortcutList {
    let on_hyprland = method == ShortcutMethod::Portal && is_hyprland(Some(desktop));
    let user_binds_keys = on_hyprland && !hypr.is_some_and(|view| view.writable);
    let format = hypr.map_or(Format::Lua, |view| view.format);
    let shortcuts = ShortcutId::ALL
        .into_iter()
        .map(|id| {
            let shortcut = cosmic(id);
            let global = app_id
                .filter(|_| on_hyprland)
                .map(|app_id| global_name(app_id, id));
            let (state, keys) = match method {
                ShortcutMethod::Cosmic => match cosmic_shortcuts::status(cosmic_file, shortcut) {
                    Status::Installed { keys } => (ShortcutState::Installed, keys),
                    Status::Missing => (ShortcutState::Missing, shortcut.keys()),
                    Status::Taken => (ShortcutState::Taken, shortcut.keys()),
                },
                ShortcutMethod::Portal => match (bound.iter().find(|b| b.id == id), hypr) {
                    (Some(_), Some(view)) if on_hyprland => (
                        ShortcutState::Installed,
                        view.bind(global.as_deref(), id)
                            .map_or_else(String::new, hyprland::Bind::keys),
                    ),
                    (Some(bound), _) => (ShortcutState::Installed, bound.keys.clone()),
                    (None, Some(view)) if on_hyprland && view.taken(id) => {
                        (ShortcutState::Taken, shortcut.keys())
                    }
                    (None, _) => (ShortcutState::Missing, shortcut.keys()),
                },
                ShortcutMethod::Windows if bound.iter().any(|b| b.id == id) => {
                    (ShortcutState::Installed, windows_keys(id).1.to_string())
                }
                ShortcutMethod::Windows => (ShortcutState::Missing, windows_keys(id).1.to_string()),
                ShortcutMethod::Manual => (ShortcutState::Manual, shortcut.keys()),
            };
            Shortcut {
                id,
                state,
                keys,
                command: format!("voice {}", shortcut.args),
                config_line: global.as_deref().map(|global| {
                    hyprland_shortcuts::bind_line(format, &hyprland::own_keys(id), global)
                }),
                global_shortcut: global,
            }
        })
        .collect();
    ShortcutList {
        status: "success".to_string(),
        method,
        removable: removable(method, desktop),
        user_binds_keys,
        desktop: desktop.to_string(),
        shortcuts,
    }
}

/// COSMIC's shortcuts file's text, or nothing when there is none yet.
fn cosmic_file() -> String {
    cosmic_shortcuts::file()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .unwrap_or_default()
}

/// Add shortcut `id` to COSMIC's shortcuts file. Adding one that is set up
/// already changes nothing and succeeds. Reads and writes the file, so call
/// it off the async runtime.
///
/// # Errors
///
/// [`Error::KeysTaken`] when another shortcut holds its keys, and
/// [`Error::Write`] when the file could not be written.
pub fn add_cosmic(id: ShortcutId) -> Result<(), Error> {
    let shortcut = cosmic(id);
    if cosmic_shortcuts::status(&cosmic_file(), shortcut) == Status::Taken {
        return Err(Error::KeysTaken);
    }
    let command = format!("{} {}", voice_program(), shortcut.args);
    cosmic_shortcuts::add(shortcut, &command)
        .map(|_| ())
        .map_err(|e| Error::Write(e.to_string()))
}

/// Remove shortcut `id` from COSMIC's shortcuts file. Removing one that is
/// not set up changes nothing and succeeds. Call it off the async runtime.
///
/// # Errors
///
/// [`Error::Write`] when the file could not be written.
pub fn remove_cosmic(id: ShortcutId) -> Result<(), Error> {
    cosmic_shortcuts::remove(cosmic(id))
        .map(|_| ())
        .map_err(|e| Error::Write(e.to_string()))
}

/// `set` with `id` added or taken out, in the order a list shows them.
#[must_use]
pub fn with(set: &[ShortcutId], id: ShortcutId, present: bool) -> Vec<ShortcutId> {
    ShortcutId::ALL
        .into_iter()
        .filter(|s| if *s == id { present } else { set.contains(s) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn cosmic_is_found_in_a_desktop_list() {
        assert_eq!(method_for(Some("COSMIC"), false), ShortcutMethod::Cosmic);
        assert_eq!(
            method_for(Some("pop:COSMIC"), false),
            ShortcutMethod::Cosmic
        );
        assert_eq!(method_for(Some("KDE"), false), ShortcutMethod::Manual);
        assert_eq!(method_for(Some(""), false), ShortcutMethod::Manual);
        assert_eq!(method_for(None, false), ShortcutMethod::Manual);
    }

    #[test]
    fn kde_is_found_in_a_desktop_list() {
        assert!(is_kde(Some("KDE")));
        assert!(is_kde(Some("kde:wayland")));
        assert!(!is_kde(Some("GNOME")));
        assert!(!is_kde(Some("Hyprland")));
        assert!(!is_kde(None));
    }

    /// The daemon takes a shortcut off COSMIC, off KDE Plasma through its
    /// shortcut service, and off GNOME through its record of the app's
    /// shortcuts. On Hyprland one it binds no more reaches it no more.
    /// Through the portal elsewhere it cannot.
    #[test]
    fn cosmic_kde_gnome_and_hyprland_shortcuts_are_removable() {
        assert!(removable(ShortcutMethod::Cosmic, "COSMIC"));
        assert!(removable(ShortcutMethod::Portal, "KDE"));
        assert!(removable(ShortcutMethod::Portal, "ubuntu:GNOME"));
        assert!(removable(ShortcutMethod::Portal, "Hyprland"));
        assert!(!removable(ShortcutMethod::Portal, "niri"));
        assert!(!removable(ShortcutMethod::Manual, "KDE"));
    }

    /// A saved shortcut the desktop no longer lists was removed in its
    /// settings, and is not kept.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_shortcut_the_desktop_dropped_is_not_kept() {
        use ShortcutId::{Dictate, ReadAloud};
        let listed = [Bound {
            id: ReadAloud,
            keys: String::new(),
        }];
        assert_eq!(still_kept(&[Dictate, ReadAloud], &listed), [ReadAloud]);
        assert_eq!(still_kept(&[Dictate], &[]), []);
    }

    /// Hyprland leaves a shortcut it registered in an earlier session out of
    /// a new session's list, though the bind answered it and it works: it
    /// is held all the same. Elsewhere the list is what the desktop has.
    #[cfg(target_os = "linux")]
    #[test]
    fn hyprland_holds_what_a_rebind_answered() {
        use ShortcutId::{Dictate, ReadAloud};
        let bound = |id| Bound {
            id,
            keys: String::new(),
        };
        // Read aloud added to Dictate: the new session lists only Read aloud.
        let listed = vec![bound(ReadAloud)];
        let at_bind = [bound(Dictate), bound(ReadAloud)];
        assert_eq!(
            held("Hyprland", listed.clone(), &at_bind),
            [bound(Dictate), bound(ReadAloud)]
        );
        // Bound again after a restart: the new session lists nothing.
        assert_eq!(held("Hyprland", Vec::new(), &at_bind), at_bind);
        let list = list_from(
            ShortcutMethod::Portal,
            "Hyprland",
            "",
            &held("Hyprland", Vec::new(), &at_bind),
            Some(portal::APP_ID),
            None,
        );
        assert!(
            list.shortcuts
                .iter()
                .all(|s| s.state == ShortcutState::Installed),
            "{list:?}"
        );
        // GNOME and KDE list what they have: one removed in their settings
        // is missing.
        assert_eq!(held("GNOME", listed.clone(), &at_bind), listed);
        assert_eq!(held("KDE", listed.clone(), &at_bind), listed);
    }

    /// The portal is used wherever the desktop offers it, except on COSMIC,
    /// whose own file comes first.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_portal_is_used_where_it_is_offered() {
        assert_eq!(method_for(Some("KDE"), true), ShortcutMethod::Portal);
        assert_eq!(method_for(Some("GNOME"), true), ShortcutMethod::Portal);
        assert_eq!(method_for(Some("COSMIC"), true), ShortcutMethod::Cosmic);
    }

    /// On COSMIC each shortcut reads from the file: set up on its keys,
    /// missing, or blocked. Elsewhere both are the user's to bind.
    #[test]
    fn the_list_says_where_each_stands() {
        let file = r#"{ (modifiers: [Super], key: "space", description: Some("Super Voice")): Spawn("/usr/local/bin/voice record --write"), (modifiers: [Super, Shift], key: "space"): Spawn("x"), }"#;
        let list = list_from(ShortcutMethod::Cosmic, "COSMIC", file, &[], None, None);
        assert_eq!(list.method, ShortcutMethod::Cosmic);
        assert!(list.removable);
        assert_eq!(list.desktop, "COSMIC");
        let [dictate, read] = list.shortcuts.as_slice() else {
            panic!("two shortcuts: {list:?}");
        };
        assert_eq!(
            (dictate.id, dictate.state, dictate.keys.as_str()),
            (ShortcutId::Dictate, ShortcutState::Installed, "Super+Space")
        );
        assert_eq!(
            (read.id, read.state, read.keys.as_str()),
            (
                ShortcutId::ReadAloud,
                ShortcutState::Taken,
                "Super+Shift+Space"
            )
        );
        assert_eq!(read.command, "voice speak --read");

        let missing = list_from(ShortcutMethod::Cosmic, "COSMIC", "", &[], None, None);
        assert!(
            missing
                .shortcuts
                .iter()
                .all(|s| s.state == ShortcutState::Missing)
        );

        let manual = list_from(ShortcutMethod::Manual, "Sway", file, &[], None, None);
        assert!(
            manual
                .shortcuts
                .iter()
                .all(|s| s.state == ShortcutState::Manual)
        );
    }

    /// Through the portal, a shortcut is set up when the desktop bound it, on
    /// the keys the desktop says, and missing otherwise.
    #[test]
    fn the_portal_list_is_what_the_desktop_bound() {
        let bound = [Bound {
            id: ShortcutId::ReadAloud,
            keys: "Meta+Shift+Space".to_string(),
        }];
        let list = list_from(
            ShortcutMethod::Portal,
            "KDE",
            "",
            &bound,
            Some("super-voice-app"),
            None,
        );
        assert!(list.removable);
        assert!(!list.user_binds_keys);
        assert_eq!(list.desktop, "KDE");
        let [dictate, read] = list.shortcuts.as_slice() else {
            panic!("two shortcuts: {list:?}");
        };
        assert_eq!(
            (dictate.state, dictate.keys.as_str()),
            (ShortcutState::Missing, "Super+Space")
        );
        assert_eq!(
            (read.state, read.keys.as_str()),
            (ShortcutState::Installed, "Meta+Shift+Space")
        );
        // Only where the user binds the keys is a global shortcut named.
        assert_eq!(read.global_shortcut, None);
    }

    /// On Hyprland the portal binds no keys: the list says the user binds
    /// them, and to which global shortcut, under the app id the portal
    /// knows the daemon by.
    #[test]
    fn on_hyprland_the_user_binds_the_keys() {
        let bound = [Bound {
            id: ShortcutId::Dictate,
            keys: String::new(),
        }];
        let list = list_from(
            ShortcutMethod::Portal,
            "Hyprland",
            "",
            &bound,
            Some("super-voice-app"),
            None,
        );
        assert!(list.user_binds_keys);
        assert!(list.removable);
        let [dictate, read] = list.shortcuts.as_slice() else {
            panic!("two shortcuts: {list:?}");
        };
        assert_eq!(
            (dictate.state, dictate.keys.as_str()),
            (ShortcutState::Installed, "")
        );
        assert_eq!(
            dictate.global_shortcut.as_deref(),
            Some("super-voice-app:dictate")
        );
        assert_eq!(read.state, ShortcutState::Missing);
        assert_eq!(
            read.global_shortcut.as_deref(),
            Some("super-voice-app:read_aloud")
        );

        // The portal fell back to another app id.
        let other = list_from(
            ShortcutMethod::Portal,
            "Hyprland",
            "",
            &bound,
            Some("rio"),
            None,
        );
        assert_eq!(
            other.shortcuts[0].global_shortcut.as_deref(),
            Some("rio:dictate")
        );
        // An app id the daemon cannot tell names none.
        let unknown = list_from(ShortcutMethod::Portal, "Hyprland", "", &bound, None, None);
        assert!(unknown.user_binds_keys);
        assert!(
            unknown
                .shortcuts
                .iter()
                .all(|s| s.global_shortcut.is_none())
        );
    }

    /// Where the daemon binds the keys in Hyprland's config, a shortcut's
    /// keys are those of the bind that runs it, and one another bind holds
    /// the keys of is taken. Each names the line that binds it.
    #[test]
    fn on_hyprland_the_keys_are_those_of_its_bind() {
        let bound = [Bound {
            id: ShortcutId::Dictate,
            keys: String::new(),
        }];
        let bind = |key: &str, dispatcher: &str, description: &str| hyprland::Bind {
            modmask: 64,
            key: key.to_string(),
            dispatcher: dispatcher.to_string(),
            description: description.to_string(),
            ..hyprland::Bind::default()
        };
        let view = hyprland::View {
            binds: Some(vec![
                bind("D", "HL.Dispatcher(global)", "super-voice-app:dictate"),
                hyprland::Bind {
                    modmask: 65,
                    ..bind("space", "HL.Dispatcher(exec_cmd)", "")
                },
            ]),
            format: Format::Lua,
            writable: true,
        };
        let list = list_from(
            ShortcutMethod::Portal,
            "Hyprland",
            "",
            &bound,
            Some("super-voice-app"),
            Some(&view),
        );
        assert!(!list.user_binds_keys);
        let [dictate, read] = list.shortcuts.as_slice() else {
            panic!("two shortcuts: {list:?}");
        };
        assert_eq!(
            (dictate.state, dictate.keys.as_str()),
            (ShortcutState::Installed, "Super+D"),
            "keys the user changed in the file"
        );
        assert_eq!(
            (read.state, read.keys.as_str()),
            (ShortcutState::Taken, "Super+Shift+Space")
        );
        assert_eq!(
            dictate.config_line.as_deref(),
            Some(
                r#"hl.bind("SUPER + space", hl.dsp.global("super-voice-app:dictate"), { description = "super-voice-app:dictate" })"#
            )
        );

        // Where the config cannot be written, the user binds the keys: none
        // are taken, and one with no bind has none.
        let read_only = hyprland::View {
            binds: Some(Vec::new()),
            writable: false,
            ..view
        };
        let list = list_from(
            ShortcutMethod::Portal,
            "Hyprland",
            "",
            &bound,
            Some("super-voice-app"),
            Some(&read_only),
        );
        assert!(list.user_binds_keys);
        assert_eq!(
            (list.shortcuts[0].state, list.shortcuts[0].keys.as_str()),
            (ShortcutState::Installed, "")
        );
        assert_eq!(list.shortcuts[1].state, ShortcutState::Missing);
    }

    /// `GET /shortcuts` answers as it did before the Hyprland fields, which
    /// are added beside the others: a client that does not know them reads
    /// the rest unchanged.
    #[test]
    fn the_answer_keeps_its_fields() {
        let list = list_from(
            ShortcutMethod::Portal,
            "KDE",
            "",
            &[],
            Some("super-voice-app"),
            None,
        );
        let json = serde_json::to_value(&list).expect("writes");
        for field in ["status", "method", "removable", "desktop", "shortcuts"] {
            assert!(json.get(field).is_some(), "no {field}: {json}");
        }
        assert_eq!(
            json["shortcuts"][0],
            serde_json::json!({
                "id": "dictate",
                "state": "missing",
                "keys": "Super+Space",
                "command": "voice record --write",
            })
        );
    }

    #[test]
    fn a_set_keeps_the_list_order() {
        use ShortcutId::{Dictate, ReadAloud};
        assert_eq!(with(&[ReadAloud], Dictate, true), [Dictate, ReadAloud]);
        assert_eq!(with(&[Dictate, ReadAloud], Dictate, false), [ReadAloud]);
        assert_eq!(with(&[], ReadAloud, false), []);
        assert_eq!(with(&[ReadAloud], ReadAloud, true), [ReadAloud]);
    }

    /// On Windows a shortcut registered is set up on its own keys, one whose
    /// keys another program holds is taken, and Remove takes one off.
    #[test]
    fn on_windows_the_list_says_which_keys_are_registered_or_taken() {
        let list = list_on_windows(&[ShortcutId::Dictate], &[ShortcutId::ReadAloud]);
        assert_eq!(list.method, ShortcutMethod::Windows);
        assert!(list.removable);
        let [dictate, read_aloud] = list.shortcuts.as_slice() else {
            panic!("two shortcuts");
        };
        assert_eq!(dictate.state, ShortcutState::Installed);
        assert_eq!(dictate.keys, "Win+Alt+Space");
        assert_eq!(dictate.command, "voice record --write");
        assert_eq!(read_aloud.state, ShortcutState::Taken);
        assert_eq!(read_aloud.keys, "Win+Alt+Shift+Space");
        let none = list_on_windows(&[], &[]);
        assert!(
            none.shortcuts
                .iter()
                .all(|s| s.state == ShortcutState::Missing)
        );
    }
}
