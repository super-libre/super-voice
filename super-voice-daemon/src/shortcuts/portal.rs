// SPDX-License-Identifier: GPL-3.0-only
//! The `GlobalShortcuts` portal: how the daemon puts its shortcuts on a
//! desktop that offers it, such as KDE Plasma, GNOME and Hyprland.
//!
//! The portal binds shortcuts to a session, and a session lasts only as long
//! as the connection that opened it. So the daemon holds one open, binds in it
//! every shortcut the user added, and binds them again at every start. A press
//! arrives as `Activated` on that session. Nothing unbinds a shortcut: the
//! daemon closes the session and binds the ones left in a new one, and the
//! desktop may still list a dropped one in its settings. A release arrives as
//! `Deactivated`.
//!
//! KDE Plasma lists in a new session the shortcuts it kept, before anything
//! is bound in it. A shortcut the daemon saved but KDE no longer has was
//! removed in KDE's settings, and is not bound again. GNOME lists nothing
//! until a bind.
//!
//! Hyprland's portal binds no keys: the user binds them in Hyprland's config
//! to the global shortcut the portal registers, `<app id>:<id>`. It keeps
//! that registration for the app after the session closes, until Hyprland
//! quits. So a shortcut bound again in a new session, after a change or a
//! restart of the daemon, is "already registered": its bind answers it, and
//! its presses arrive in the new session, but the new session's
//! `ListShortcuts` leaves it out ([`Session::bound_at_bind`]).
//!
//! KDE's settings cannot remove a shortcut while a session holds it: they
//! hide it until they reload, and it keeps working. So on KDE the daemon
//! removes one itself, through KDE's shortcut service ([`forget_on_kde`]).
//!
//! The portal asks who is calling by app id, and the daemon, a service the
//! host runs, has none. So it first registers the app's, [`APP_ID`], on the
//! connection, and the desktop names Super Voice in its dialog and in its
//! shortcut settings. A portal older than 1.21 has no registry and finds the
//! id itself, from the systemd unit the daemon runs in, and so does one that
//! cannot find the app's `super-voice-app.desktop`. The daemon warns then,
//! naming the id it expects the desktop to use ([`register_app_id`]).

pub use crate::portal::APP_ID;
use crate::portal::{
    PORTAL_BUS, PORTAL_PATH, RESPONSE_CANCELLED, RESPONSE_ENDED, next_handle_token, portal_request,
    register,
};
use anyhow::{Context, Result, bail};
use futures::StreamExt;
use log::{debug, info, warn};
use std::collections::HashMap;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use super_voice_shared::cosmic_shortcuts;
use super_voice_shared::models::shortcuts::ShortcutId;
use zbus::{OwnedObjectPath, OwnedVariant, Variant};

const GLOBAL_SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";

/// How long a call may take, other than a bind.
const TIMEOUT_SECS: u64 = 10;

/// How long after an `Activated` of a shortcut still down another one is
/// the desktop repeating it, not a new press. Longer than the longest repeat
/// delay GNOME's settings offer, 2 seconds.
const REPEAT_WINDOW: Duration = Duration::from_millis(2500);

/// How long a bind may take. The desktop can ask the user first, in a dialog,
/// and a client's request waits on the answer, up to its own 90 s.
const BIND_TIMEOUT_SECS: u64 = 60;

/// One shortcut the desktop has bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bound {
    pub id: ShortcutId,
    /// Its keys, as the desktop describes them, like `Meta+Space`. Empty when
    /// it does not say, as on Hyprland, where the user binds the keys in its
    /// config.
    pub keys: String,
}

/// Why a bind came to nothing.
#[derive(Debug)]
pub enum BindError {
    /// The user said no in the desktop's dialog.
    Cancelled,
    /// The portal failed, or could not be reached.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for BindError {
    fn from(e: anyhow::Error) -> Self {
        Self::Failed(e)
    }
}

/// Whether the desktop offers `GlobalShortcuts`. Asks the portal, which
/// starts it when it is not running yet.
pub async fn available(conn: &zbus::Connection) -> bool {
    let Ok(proxy) = zbus::Proxy::new(conn, PORTAL_BUS, PORTAL_PATH, GLOBAL_SHORTCUTS_IFACE).await
    else {
        return false;
    };
    match tokio::time::timeout(
        Duration::from_secs(TIMEOUT_SECS),
        proxy.get_property::<u32>("version"),
    )
    .await
    {
        Ok(Ok(version)) => {
            debug!("GlobalShortcuts portal: version {version}");
            true
        }
        Ok(Err(e)) => {
            debug!("GlobalShortcuts portal: not offered ({e})");
            false
        }
        Err(_) => {
            debug!("GlobalShortcuts portal: no answer");
            false
        }
    }
}

/// A session holding Super Voice's shortcuts. Closed when dropped, since the
/// connection that opened it goes with it.
pub struct Session {
    conn: zbus::Connection,
    handle: OwnedObjectPath,
    /// The app id the portal knows the session by ([`register`]), when the
    /// daemon can tell.
    app_id: Option<String>,
    /// What the last `BindShortcuts` in this session answered.
    bound: std::sync::Mutex<Vec<Bound>>,
    /// Hands each press and release on to the caller of [`Session::open`].
    presses: tokio::task::JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.presses.abort();
    }
}

impl Session {
    /// Open a session on `conn`, a connection of its own. Each press of a
    /// shortcut later bound in it is handed to `pressed`, and each release
    /// to `released`. The `Activated` GNOME repeats for keys still held is
    /// not a press ([`Repeats`]).
    ///
    /// # Errors
    ///
    /// When the portal fails.
    pub async fn open(
        conn: zbus::Connection,
        pressed: impl Fn(ShortcutId) + Send + Sync + 'static,
        released: impl Fn(ShortcutId) + Send + Sync + 'static,
    ) -> Result<Self> {
        let app_id = register_app_id(&conn).await;
        let portal = zbus::Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, GLOBAL_SHORTCUTS_IFACE)
            .await
            .context("Failed to create GlobalShortcuts proxy")?;
        // Listening before the session exists, so no press is missed. One
        // stream for every signal, so a release never comes before its press.
        let mut signals = portal
            .receive_all_signals()
            .await
            .context("Failed to listen for shortcut presses")?;
        let handle = create_session(&conn, &portal).await?;

        let ours = handle.clone();
        let listener = tokio::spawn(async move {
            let mut repeats = Repeats::default();
            while let Some(signal) = signals.next().await {
                let down = match signal
                    .header()
                    .member()
                    .map(zbus::names::MemberName::as_str)
                {
                    Some("Activated") => true,
                    Some("Deactivated") => false,
                    _ => continue,
                };
                let body = signal.body();
                let Ok((session, id, _, _)) = body.deserialize::<(
                    OwnedObjectPath,
                    String,
                    u64,
                    HashMap<String, OwnedVariant>,
                )>() else {
                    continue;
                };
                if session != ours {
                    continue;
                }
                match id.parse::<ShortcutId>() {
                    // A repeat is not handed on: to `pressed` it would be a
                    // second press, which runs the command again and tells a
                    // take waiting for the release that the keys went down anew.
                    Ok(id) if down => {
                        if repeats.activated(id, Instant::now()) {
                            pressed(id);
                        }
                    }
                    Ok(id) => {
                        repeats.deactivated(id);
                        released(id);
                    }
                    Err(e) => debug!("GlobalShortcuts portal: press or release of {e}"),
                }
            }
        });
        Ok(Self {
            conn,
            handle,
            app_id,
            bound: std::sync::Mutex::default(),
            presses: listener,
        })
    }

    /// Bind `shortcuts` in this session. Answers what the desktop bound,
    /// which is not every shortcut asked for when the user turned one down.
    ///
    /// # Errors
    ///
    /// [`BindError::Cancelled`] when the user turned down every shortcut,
    /// and [`BindError::Failed`] when the portal failed.
    pub async fn bind(&self, shortcuts: &[ShortcutId]) -> Result<Vec<Bound>, BindError> {
        let portal = zbus::Proxy::new(&self.conn, PORTAL_BUS, PORTAL_PATH, GLOBAL_SHORTCUTS_IFACE)
            .await
            .context("Failed to create GlobalShortcuts proxy")?;
        let bound = self.bind_shortcuts(&portal, shortcuts).await?;
        bound.clone_into(&mut self.bound.lock().unwrap_or_else(PoisonError::into_inner));
        Ok(bound)
    }

    /// The app id the portal knows the session by, when the daemon can tell:
    /// [`APP_ID`] once registered. On Hyprland a shortcut is registered as
    /// `<app id>:<id>`.
    pub fn app_id(&self) -> Option<&str> {
        self.app_id.as_deref()
    }

    /// What the last bind in this session answered the desktop bound. On
    /// Hyprland this is what the session holds: its `ListShortcuts` leaves
    /// out a shortcut registered in an earlier session, though it works.
    pub fn bound_at_bind(&self) -> Vec<Bound> {
        self.bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `BindShortcuts`, answering what the desktop bound.
    ///
    /// GNOME 48 answers a bind that worked as one that failed, so a bind that
    /// fails is checked against `ListShortcuts` before it is believed.
    async fn bind_shortcuts(
        &self,
        portal: &zbus::Proxy<'_>,
        shortcuts: &[ShortcutId],
    ) -> Result<Vec<Bound>, BindError> {
        let token = next_handle_token();
        let mut options = HashMap::<&str, Variant<'_>>::new();
        options.insert("handle_token", Variant::from(token.as_str()));
        let (code, results) = portal_request(
            &self.conn,
            portal,
            "BindShortcuts",
            &token,
            &(self.handle.as_ref(), bind_args(shortcuts), "", options),
            BIND_TIMEOUT_SECS,
        )
        .await?;
        if code == 0 {
            let bound = bound_from(&results);
            info!("Bound {} of {} shortcuts", bound.len(), shortcuts.len());
            return Ok(bound);
        }
        let bound = self.list().await.unwrap_or_default();
        if !bound.is_empty() {
            warn!("BindShortcuts answered {code}, but the shortcuts are bound");
            return Ok(bound);
        }
        // KDE answers its dialog's Cancel as cancelled, and GNOME as ended
        // another way: with nothing bound, either is the user not adding it.
        if code == RESPONSE_CANCELLED || code == RESPONSE_ENDED {
            return Err(BindError::Cancelled);
        }
        Err(BindError::Failed(anyhow::anyhow!(
            "BindShortcuts failed (response code {code})"
        )))
    }

    /// The shortcuts bound in this session, on the keys the desktop has
    /// them on now: the user may have changed them in its settings.
    ///
    /// # Errors
    ///
    /// When the portal fails.
    pub async fn list(&self) -> Result<Vec<Bound>> {
        let portal =
            zbus::Proxy::new(&self.conn, PORTAL_BUS, PORTAL_PATH, GLOBAL_SHORTCUTS_IFACE).await?;
        let token = next_handle_token();
        let mut options = HashMap::<&str, Variant<'_>>::new();
        options.insert("handle_token", Variant::from(token.as_str()));
        let (code, results) = portal_request(
            &self.conn,
            &portal,
            "ListShortcuts",
            &token,
            &(self.handle.as_ref(), options),
            TIMEOUT_SECS,
        )
        .await?;
        if code != 0 {
            bail!("ListShortcuts failed (response code {code})");
        }
        Ok(bound_from(&results))
    }

    /// Close the session, unbinding its shortcuts.
    pub async fn close(self) {
        let closed = async {
            let session =
                zbus::Proxy::new(&self.conn, PORTAL_BUS, self.handle.as_ref(), SESSION_IFACE)
                    .await?;
            session.call::<_, _, ()>("Close", &()).await
        };
        if let Err(e) = closed.await {
            debug!("GlobalShortcuts portal: closing {}: {e}", self.handle);
        }
    }
}

/// Which `Activated` signals are new presses, and which the desktop repeats
/// for keys still held. A press toggles what the shortcut runs, so a repeat
/// taken for a press would stop a dictation the user is holding the keys of.
///
/// GNOME says `Activated` for each key repeat while the keys are held: after
/// the repeat delay, then about every 30 ms. KDE Plasma and Hyprland say it
/// once. Every one of them says `Deactivated` when the keys come up. So an
/// `Activated` of a shortcut with no `Deactivated` since its last one is a
/// repeat, as long as it comes within [`REPEAT_WINDOW`] of that one. Should
/// a `Deactivated` be lost, the repeats stop with the hold, and the next
/// press after the window runs.
#[derive(Default)]
struct Repeats {
    /// Each shortcut that is down: when it last said `Activated`, and
    /// whether it has repeated in this hold.
    down: HashMap<ShortcutId, (Instant, bool)>,
}

impl Repeats {
    /// `Activated` of `id` at `at`. Answers whether it is a new press.
    fn activated(&mut self, id: ShortcutId, at: Instant) -> bool {
        let held = self
            .down
            .get(&id)
            .filter(|(last, _)| at.saturating_duration_since(*last) < REPEAT_WINDOW)
            .map(|&(_, repeated)| repeated);
        if held == Some(false) {
            debug!("GlobalShortcuts portal: {id} is held, and its repeats are not presses");
        }
        self.down.insert(id, (at, held.is_some()));
        held.is_none()
    }

    /// `Deactivated` of `id`: its keys came up.
    fn deactivated(&mut self, id: ShortcutId) {
        self.down.remove(&id);
    }
}

/// KDE Plasma's shortcut service, which keeps every app's global shortcuts.
const KGLOBALACCEL_BUS: &str = "org.kde.kglobalaccel";
const KGLOBALACCEL_PATH: &str = "/kglobalaccel";
const KGLOBALACCEL_IFACE: &str = "org.kde.KGlobalAccel";

/// Have KDE Plasma's shortcut service forget shortcut `id`, so it leaves
/// KDE's settings and frees its keys. Answers whether KDE had it.
///
/// The portal cannot unbind a shortcut, and KDE's own settings cannot remove
/// one a session holds. KDE files the portal's shortcuts under the app id
/// they were bound for, [`APP_ID`].
///
/// # Errors
///
/// When KDE's shortcut service cannot be reached.
pub async fn forget_on_kde(conn: &zbus::Connection, id: ShortcutId) -> Result<bool> {
    let kglobalaccel = zbus::Proxy::new(
        conn,
        KGLOBALACCEL_BUS,
        KGLOBALACCEL_PATH,
        KGLOBALACCEL_IFACE,
    )
    .await
    .context("Failed to create KGlobalAccel proxy")?;
    let had = tokio::time::timeout(
        Duration::from_secs(TIMEOUT_SECS),
        kglobalaccel.call::<_, _, bool>("unregister", &(APP_ID, id.as_wire_str())),
    )
    .await
    .context("KDE's shortcut service did not answer")?
    .context("KDE's shortcut service could not forget the shortcut")?;
    Ok(had)
}

/// Register [`APP_ID`] as who `conn` calls the portal for. Must come before
/// any other portal call on it. Answers the app id the portal knows `conn`
/// by: [`APP_ID`], or when the portal cannot register it, the one it finds
/// itself ([`host_app_id`]), and `None` when the daemon cannot tell which.
///
/// The portal registers [`APP_ID`] only when it finds the app's
/// `super-voice-app.desktop`, and the program that file runs on the portal's
/// own `PATH`. Otherwise the desktop files the shortcuts under another app
/// id, and on Hyprland the user binds that one instead: said once, as a
/// warning.
async fn register_app_id(conn: &zbus::Connection) -> Option<String> {
    static WARNED: AtomicBool = AtomicBool::new(false);
    let Err(e) = register(conn).await else {
        return Some(APP_ID.to_string());
    };
    let found = host_app_id();
    if found.as_deref() == Some(APP_ID) {
        debug!("GlobalShortcuts portal: could not register as {APP_ID} ({e}), but finds it");
        return found;
    }
    let said = fallback_warning(&e.to_string(), found.as_deref());
    if WARNED.swap(true, Ordering::Relaxed) {
        debug!("{said}");
    } else {
        warn!("{said}");
    }
    found
}

/// What the daemon says when the portal files its shortcuts under `found`,
/// an app id other than [`APP_ID`], or under one it cannot tell: what the
/// user binds on Hyprland then.
fn fallback_warning(error: &str, found: Option<&str>) -> String {
    let filed = match found {
        Some(id) => {
            let names: Vec<String> = ShortcutId::ALL
                .iter()
                .map(|shortcut| format!("{id}:{shortcut}"))
                .collect();
            format!(
                "under the app id {id} instead. On Hyprland, bind {} in its config",
                names.join(" and ")
            )
        }
        None => "under another app id. On Hyprland, `hyprctl globalshortcuts` lists the \
                 names to bind in its config"
            .to_string(),
    };
    format!(
        "GlobalShortcuts portal: could not register as {APP_ID} ({error}). The desktop files \
         Super Voice's shortcuts {filed}. The portal registers {APP_ID} once it finds \
         {APP_ID}.desktop, and the program it runs on the portal's PATH"
    )
}

/// The app id the portal finds for the daemon itself when it cannot register
/// [`APP_ID`]: as `xdg-desktop-portal` does for a program on the host, from
/// the systemd unit it runs in ([`app_id_from_unit`]). `None` when the unit
/// names none, as the daemon's own service does not.
fn host_app_id() -> Option<String> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    app_id_from_unit(user_unit(&cgroup)?)
}

/// The systemd user unit in `/proc/self/cgroup`'s text, as
/// `sd_pid_get_user_unit` finds it: the first unit under the user's
/// manager, `user@<uid>.service`, that is not a slice.
fn user_unit(cgroup: &str) -> Option<&str> {
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    let mut parts = path
        .split('/')
        .skip_while(|part| !(part.starts_with("user@") && unit_type(part) == Some("service")));
    parts.next()?;
    parts.find(|part| !part.is_empty() && unit_type(part) != Some("slice"))
}

/// A unit's type, its name's last part, such as `service` or `slice`.
/// systemd writes it in lower case only.
fn unit_type(unit: &str) -> Option<&str> {
    unit.rsplit_once('.').map(|(_, kind)| kind)
}

/// The app id a unit's name gives, by the names systemd sets out for apps
/// (<https://systemd.io/DESKTOP_ENVIRONMENTS/>), read as
/// `xdg-desktop-portal` reads them: `app[-<launcher>]-<id>-<random>.scope`,
/// or `app[-<launcher>]-<id>[@<random>].service`. `None` for any other
/// unit.
fn app_id_from_unit(unit: &str) -> Option<String> {
    let rest = unit.strip_prefix("app-")?;
    let stem = rest
        .strip_suffix(".scope")
        .or_else(|| rest.strip_suffix(".service"))?;
    let alnum = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric());
    // A launcher, when the name starts with one: letters and digits, then a
    // dash. The portal reads the name with it first, then without.
    let launcher = stem
        .find(|c: char| !c.is_ascii_alphanumeric())
        .filter(|&i| i > 0 && stem[i..].starts_with('-'))
        .map(|i| &stem[i + 1..]);
    let readings = [launcher, Some(stem)];
    // `<id>-<random>`, the random part letters and digits.
    let dashed = |s: &str| {
        let i = s.rfind('-')?;
        (i > 0 && alnum(&s[i + 1..])).then(|| s[..i].to_string())
    };
    // `<id>[@<random>]`.
    let at = |s: &str| {
        let id = match s.rfind('@') {
            Some(i) if alnum(&s[i + 1..]) => &s[..i],
            _ => s,
        };
        (!id.is_empty()).then(|| id.to_string())
    };
    let id = readings
        .iter()
        .flatten()
        .find_map(|s| dashed(s))
        .or_else(|| readings.iter().flatten().find_map(|s| at(s)))?;
    let id = unescape_unit(&id);
    (!id.is_empty()).then_some(id)
}

/// A unit name's part with systemd's `\xNN` escapes undone: `\x2d` is `-`.
fn unescape_unit(escaped: &str) -> String {
    let bytes = escaped.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let byte = (bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'x'))
            .then(|| escaped.get(i + 2..i + 4))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = byte {
            out.push(byte);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A `session_handle_token` no other session from this process is using.
fn next_session_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "supervoice_shortcuts{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

async fn create_session(
    conn: &zbus::Connection,
    portal: &zbus::Proxy<'_>,
) -> Result<OwnedObjectPath> {
    let token = next_handle_token();
    let session_token = next_session_token();
    let mut options = HashMap::<&str, Variant<'_>>::new();
    options.insert("handle_token", Variant::from(token.as_str()));
    options.insert(
        "session_handle_token",
        Variant::from(session_token.as_str()),
    );
    let (code, results) = portal_request(
        conn,
        portal,
        "CreateSession",
        &token,
        &(options,),
        TIMEOUT_SECS,
    )
    .await?;
    if code != 0 {
        bail!("CreateSession failed (response code {code})");
    }
    let handle = results
        .get("session_handle")
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        .and_then(|s| OwnedObjectPath::try_from(s).ok())
        .context("No session_handle in CreateSession response")?;
    debug!("GlobalShortcuts session: {handle}");
    Ok(handle)
}

/// The shortcut `id` is, with the keys it binds on COSMIC.
fn shortcut(id: ShortcutId) -> &'static cosmic_shortcuts::Shortcut {
    match id {
        ShortcutId::Dictate => &cosmic_shortcuts::DICTATE,
        ShortcutId::ReadAloud => &cosmic_shortcuts::READ_ALOUD,
    }
}

/// What the desktop calls shortcut `id`, under Super Voice's name.
fn description(id: ShortcutId) -> &'static str {
    match id {
        ShortcutId::Dictate => "Dictate",
        ShortcutId::ReadAloud => "Read aloud",
    }
}

/// The keys `id` asks for, in the portal's shortcut syntax: `LOGO+space` for
/// Super+Space. The desktop may give it other keys.
fn preferred_trigger(id: ShortcutId) -> String {
    let shortcut = shortcut(id);
    shortcut
        .modifiers
        .iter()
        .map(|modifier| match *modifier {
            "Super" => "LOGO".to_string(),
            "Ctrl" => "CTRL".to_string(),
            other => other.to_ascii_uppercase(),
        })
        .chain([shortcut.key.to_string()])
        .collect::<Vec<_>>()
        .join("+")
}

/// `BindShortcuts`' shortcuts: each id, with its description and the keys it
/// asks for.
fn bind_args(
    shortcuts: &[ShortcutId],
) -> Vec<(&'static str, HashMap<&'static str, Variant<'static>>)> {
    shortcuts
        .iter()
        .map(|&id| {
            let mut properties = HashMap::new();
            properties.insert("description", Variant::from(description(id)));
            properties.insert("preferred_trigger", Variant::from(preferred_trigger(id)));
            (id.as_wire_str(), properties)
        })
        .collect()
}

/// The bound shortcuts in a `BindShortcuts` or `ListShortcuts` response.
/// A shortcut that is not Super Voice's is skipped.
fn bound_from(results: &HashMap<String, OwnedVariant>) -> Vec<Bound> {
    let Some(shortcuts) = results.get("shortcuts").and_then(|v| v.try_clone().ok()) else {
        return Vec::new();
    };
    let Ok(shortcuts) = Vec::<(String, HashMap<String, OwnedVariant>)>::try_from(shortcuts) else {
        warn!("GlobalShortcuts portal: shortcuts not in the expected form");
        return Vec::new();
    };
    let mut bound: Vec<Bound> = shortcuts
        .into_iter()
        .filter_map(|(id, properties)| {
            let id = id.parse::<ShortcutId>().ok()?;
            let keys = properties
                .get("trigger_description")
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .unwrap_or_default();
            Some(Bound { id, keys })
        })
        .collect();
    bound.sort_by_key(|b| ShortcutId::ALL.iter().position(|id| *id == b.id));
    bound
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each shortcut asks for the keys it has on COSMIC, in the portal's
    /// syntax.
    #[test]
    fn each_shortcut_asks_for_its_keys() {
        assert_eq!(preferred_trigger(ShortcutId::Dictate), "LOGO+space");
        assert_eq!(preferred_trigger(ShortcutId::ReadAloud), "LOGO+SHIFT+space");
    }

    #[test]
    fn a_bind_names_each_shortcut_by_its_wire_id() {
        let args = bind_args(&ShortcutId::ALL);
        let ids: Vec<_> = args.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["dictate", "read_aloud"]);
        assert_eq!(
            args[1].1.get("description"),
            Some(&Variant::from("Read aloud"))
        );
    }

    /// A unit's app id, read as `xdg-desktop-portal` reads it, from the
    /// names systemd sets out for apps.
    #[test]
    fn a_units_app_id_is_read_as_the_portal_reads_it() {
        for (unit, id) in [
            ("app-rio@XJjj0qYE.service", Some("rio")),
            ("app-rio-12345.scope", Some("rio")),
            (
                "app-gnome-org.gnome.Evolution-2437.scope",
                Some("org.gnome.Evolution"),
            ),
            ("app-org.kde.konsole-1234.scope", Some("org.kde.konsole")),
            (
                r"app-gnome-org.gnome.Evolution\x2dalarm\x2dnotify-2437.scope",
                Some("org.gnome.Evolution-alarm-notify"),
            ),
            (
                r"app-super\x2dvoice\x2dapp.service",
                Some("super-voice-app"),
            ),
            ("super-voice.service", None),
            ("session-2.scope", None),
            ("app-.scope", None),
        ] {
            assert_eq!(app_id_from_unit(unit).as_deref(), id, "{unit}");
        }
    }

    /// The unit is the first under the user's manager that is not a slice.
    #[test]
    fn the_user_unit_is_read_from_the_cgroup() {
        let terminal = "1:net_cls:/\n0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-app\\x2drio.slice/app-rio@XJjj0qYE.service\n";
        assert_eq!(user_unit(terminal), Some("app-rio@XJjj0qYE.service"));
        let service =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/super-voice.service\n";
        assert_eq!(user_unit(service), Some("super-voice.service"));
        assert_eq!(user_unit("0::/system.slice/sshd.service\n"), None);
    }

    /// A fallback says what to bind on Hyprland, when the daemon can tell.
    #[test]
    fn a_fallback_says_what_to_bind() {
        let said = fallback_warning("App info not found", Some("rio"));
        assert!(said.contains("rio:dictate and rio:read_aloud"), "{said}");
        assert!(said.contains("App info not found"), "{said}");
        let unknown = fallback_warning("App info not found", None);
        assert!(unknown.contains("hyprctl globalshortcuts"), "{unknown}");
    }

    /// A shortcut held runs once, though GNOME repeats `Activated` for it.
    /// It runs again once it came up, or once the repeats stop for longer
    /// than a repeat could take, when its `Deactivated` was lost.
    #[test]
    fn a_held_shortcut_is_one_press() {
        const DICTATE: ShortcutId = ShortcutId::Dictate;
        let mut repeats = Repeats::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);

        assert!(repeats.activated(DICTATE, at(0)), "the press");
        // GNOME's repeat delay, then its repeat interval, for 3 seconds.
        let held: Vec<bool> = (500..3000)
            .step_by(30)
            .map(|ms| repeats.activated(DICTATE, at(ms)))
            .collect();
        assert!(held.iter().all(|&press| !press), "repeats: {held:?}");
        assert!(
            repeats.activated(ShortcutId::ReadAloud, at(3000)),
            "another shortcut is its own press"
        );
        repeats.deactivated(DICTATE);
        assert!(repeats.activated(DICTATE, at(3100)), "a tap after the hold");
        repeats.deactivated(DICTATE);

        // The longest repeat delay GNOME's settings offer.
        assert!(repeats.activated(DICTATE, at(4000)));
        assert!(!repeats.activated(DICTATE, at(6000)), "its first repeat");

        // A lost `Deactivated`: the next press after the window runs.
        let lost = 6000 + u64::try_from(REPEAT_WINDOW.as_millis()).unwrap();
        assert!(
            repeats.activated(DICTATE, at(lost)),
            "a press after the window"
        );
    }

    #[test]
    fn session_tokens_are_not_reused() {
        let first = next_session_token();
        assert_ne!(first, next_session_token());
        // The portal accepts only [A-Za-z0-9_] in a token.
        assert!(
            first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "{first}"
        );
    }
}
