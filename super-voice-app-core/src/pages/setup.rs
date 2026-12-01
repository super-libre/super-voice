// SPDX-License-Identifier: GPL-3.0-only
//! What macOS has to allow before Super Voice works in full, and how the app
//! leads the user there.
//!
//! Three permissions matter. The microphone is required: without it the
//! daemon hears nothing. Typing into other apps is required: the daemon
//! needs Device Control (called Accessibility before macOS 27), and without
//! it a dictation goes to the clipboard instead. Notifications are optional:
//! without them a failure shows only in the app.
//!
//! The app says so in four places, all from this module:
//!
//! 1. The Microphone and Typed steps on Speech to text › Models turn into
//!    cards that say what is wrong and how to fix it ([`microphone_card`],
//!    [`typed_card`]), and fold back by themselves once allowed.
//! 2. A Finish setup page, first in the sidebar while the microphone or
//!    typing is not allowed, or macOS shows none of the notifications the
//!    user asked for ([`setup_row_shown`]). The app opens on it at
//!    first launch if either is not allowed ([`opens_on_setup`]).
//! 3. Settings › Notifications says whether macOS shows Super Voice's
//!    notifications.
//! 4. A dictation that could not be typed shows a toast ([`toast`]).
//!
//! Whether the daemon may type is the daemon's to say (`GET /status`'s
//! `stt.can_type`), read into the window's readiness
//! ([`crate::pages::readiness::typing_blocked`]); while the card or the page
//! is on screen, the app asks again every [`CHECK_EVERY`].
//! Asking macOS is the app's ([`Effect::AskToType`]): macOS decides for the
//! daemon by the app it runs inside, and lets no background agent prompt.
//! The microphone is the same: the daemon says whether it may record
//! (`stt.can_record`), and the app asks macOS ([`Effect::AskToRecord`]) once
//! per launch while macOS hasn't asked yet, and when Allow microphone is
//! pressed. Once the user has said no, only System Settings can change it,
//! so the button opens it there instead.
//! Whether notifications are on is the app's own bundle's to say, since the
//! daemon's banners are posted as the app.

use std::path::Path;
use std::time::Duration;

use super_voice_shared::models::notification_method::NotificationMethod;

use crate::events::{TypingFailed, TypingFailure};

/// How often the app asks the daemon whether it may type, while it shows how
/// to let it.
pub const CHECK_EVERY: Duration = Duration::from_secs(2);

/// How long the Typed card shows Ready before it folds back into the plain
/// step.
pub const READY_FOR: Duration = Duration::from_secs(5);

/// System Settings at the pane that holds the switch. The same link opens
/// Device Control on macOS 27 and Accessibility before it.
pub const TYPING_PANE_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

/// System Settings at Privacy & Security › Microphone.
pub const MICROPHONE_PANE_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// The app bundle's identifier, whose notifications System Settings shows.
pub const BUNDLE_ID: &str = "org.superlibre.super-voice-app";

/// System Settings at Notifications, on Super Voice's own entry.
#[must_use]
pub fn notifications_url() -> String {
    format!("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={BUNDLE_ID}")
}

/// The pane in Privacy & Security that holds the switch, by what macOS calls
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pane {
    /// macOS 27 and later.
    #[default]
    DeviceControl,
    /// Before macOS 27.
    Accessibility,
}

impl Pane {
    /// The pane on macOS `major`. Not knowing is the newest.
    #[must_use]
    pub const fn for_macos(major: Option<u64>) -> Self {
        match major {
            Some(major) if major < 27 => Self::Accessibility,
            _ => Self::DeviceControl,
        }
    }

    /// The pane on the Mac whose kernel is Darwin `release` ("26.0.0").
    ///
    /// The kernel's version, not the one macOS reports to apps: macOS hands
    /// an app built against an older SDK a made-up version ("16.0" on macOS
    /// 26), and the kernel's is never made up. Darwin 20 to 24 are macOS 11
    /// to 15; from Darwin 25, macOS 26, the two are one apart.
    #[must_use]
    pub fn for_darwin(release: &str) -> Self {
        let darwin = release
            .split('.')
            .next()
            .and_then(|major| major.parse::<u64>().ok());
        Self::for_macos(darwin.map(|darwin| match darwin {
            ..=24 => darwin.saturating_sub(9),
            _ => darwin + 1,
        }))
    }

    /// The pane on this Mac; elsewhere, the newest name.
    #[must_use]
    pub fn here() -> Self {
        #[cfg(target_os = "macos")]
        {
            darwin_release().map_or_else(Self::default, |release| Self::for_darwin(&release))
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::default()
        }
    }

    /// Its name, as a message key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::DeviceControl => "typing-pane-device-control",
            Self::Accessibility => "typing-pane-accessibility",
        }
    }
}

/// The kernel's release, from `uname`: "26.0.0".
#[cfg(target_os = "macos")]
fn darwin_release() -> Option<String> {
    // SAFETY: `utsname` is plain bytes, and `uname` fills it or fails.
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: `name` is a valid, writable `utsname`.
    if unsafe { libc::uname(&raw mut name) } != 0 {
        return None;
    }
    // SAFETY: `uname` NUL-terminates `release`.
    let release = unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) };
    Some(release.to_string_lossy().into_owned())
}

/// What the Microphone or the Typed step on Speech to text › Models shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedCard {
    /// The plain step: it is allowed, or the daemon can't tell.
    Plain,
    /// A Needs setup card with how to allow it.
    NeedsSetup,
    /// The same, after its button was pressed: the app is checking.
    Checking,
    /// It was just allowed: Ready, for [`READY_FOR`], then [`Self::Plain`].
    Ready,
}

/// Where a permission stands, for its card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Permission {
    /// Allowed, or the daemon can't tell.
    #[default]
    Allowed,
    /// Not allowed.
    Blocked,
    /// Not allowed, and its button was pressed: checking.
    Checking,
    /// Just allowed: the card says Ready.
    JustAllowed,
}

impl Permission {
    const fn blocked(self) -> bool {
        matches!(self, Self::Blocked | Self::Checking)
    }

    /// The card it shows.
    const fn card(self) -> TypedCard {
        match self {
            Self::Allowed => TypedCard::Plain,
            Self::Blocked => TypedCard::NeedsSetup,
            Self::Checking => TypedCard::Checking,
            Self::JustAllowed => TypedCard::Ready,
        }
    }

    /// The daemon said whether it is allowed now (`None`: it can't tell,
    /// which changes nothing). Returns whether it was just allowed, and
    /// whether it was just found blocked.
    fn heard(&mut self, allowed: Option<bool>) -> (bool, bool) {
        match (self.blocked(), allowed) {
            (true, Some(true)) => {
                *self = Self::JustAllowed;
                (true, false)
            }
            (false, Some(false)) => {
                *self = Self::Blocked;
                (false, true)
            }
            _ => (false, false),
        }
    }
}

/// What the app did about the microphone since it opened.
#[derive(Debug, Clone, Copy, Default)]
struct MicrophoneAsks {
    /// It read whether macOS has asked the user, to ask if not.
    read: bool,
    /// Allow microphone was pressed, and macOS's answer is being read: if
    /// macOS has asked the user already, System Settings opens.
    pressed: bool,
}

/// Whether macOS lets this app use the microphone, as `AVCaptureDevice`
/// answers for audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneAccess {
    /// macOS hasn't asked the user yet: asking puts up its prompt.
    NotDetermined,
    /// Something other than the user (a profile, parental controls) said no.
    Restricted,
    /// The user said no.
    Denied,
    /// The user said yes.
    Authorized,
}

impl MicrophoneAccess {
    /// From `AVAuthorizationStatus`: 0 not determined, 1 restricted, 2
    /// denied, 3 authorized. `None` for a value macOS may add later.
    #[must_use]
    pub const fn from_status(status: isize) -> Option<Self> {
        match status {
            0 => Some(Self::NotDetermined),
            1 => Some(Self::Restricted),
            2 => Some(Self::Denied),
            3 => Some(Self::Authorized),
            _ => None,
        }
    }
}

/// What the app keeps about the setup.
#[derive(Debug, Clone, Default)]
pub struct SetupState {
    /// The pane's name on this Mac.
    pub pane: Pane,
    /// Whether macOS shows Super Voice's notifications: `None` where the app
    /// can't tell (not macOS, or not run from its bundle).
    pub notifications: Option<bool>,
    /// How failures are reported, as the daemon last said: `None` until read.
    pub notification_method: Option<NotificationMethod>,
    /// Where typing stands, as last heard: what a change is measured
    /// against.
    typing: Permission,
    /// Where the microphone stands, as last heard.
    recording: Permission,
    /// The app asked macOS for the permission to type since it opened.
    asked: bool,
    /// What the app did about the microphone since it opened.
    microphone: MicrophoneAsks,
    /// The Finish setup page was opened on by itself.
    opened_on_setup: bool,
}

impl SetupState {
    /// The setup of a Mac whose pane is `pane`; nothing else known yet.
    #[must_use]
    pub fn new(pane: Pane) -> Self {
        Self {
            pane,
            ..Self::default()
        }
    }
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The daemon answers: read what the app shows of the setup.
    Reached,
    /// Whether the daemon may type, as the readiness says now: `None` while
    /// it isn't known (the daemon can't tell, can't be reached, or hasn't
    /// said yet), which changes nothing.
    Typing { can_type: Option<bool> },
    /// Whether the daemon may record from the microphone, as the readiness
    /// says now: `None` while it isn't known, which changes nothing.
    Recording { can_record: Option<bool> },
    /// Open Device Control (Accessibility) was pressed.
    OpenPane,
    /// Allow microphone was pressed.
    AllowMicrophone,
    /// Whether macOS lets the app use the microphone: `None` where the app
    /// can't tell (not macOS, or not run from its bundle).
    MicrophoneRead(Option<MicrophoneAccess>),
    /// Open Notifications was pressed.
    OpenNotifications,
    /// The app's window came to the front: the user may be back from System
    /// Settings, so read again whether macOS shows notifications.
    WindowActive,
    /// The Ready card has shown long enough.
    Folded,
    /// Whether macOS shows Super Voice's notifications.
    NotificationsRead(Option<bool>),
    /// How failures are reported.
    MethodRead(NotificationMethod),
    /// Another client changed a setting, by the name the daemon gives it.
    SettingChanged(String),
}

/// What the app should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Ask macOS whether the app may control the computer, letting it show
    /// its own prompt if not. That puts Super Voice in the pane's list,
    /// switched off, and the app's switch is the one that counts for the
    /// daemon: macOS decides for the daemon by the app it is in. The daemon
    /// can't ask itself, since macOS lets no background agent prompt.
    /// An [`Effect::Open`] that follows opens the pane once macOS was asked.
    AskToType,
    /// Read whether macOS lets the app use the microphone, and send
    /// [`Input::MicrophoneRead`].
    ReadMicrophone,
    /// Ask macOS to let the app use the microphone, which puts up its
    /// prompt while it hasn't asked the user yet. macOS decides for the
    /// daemon by the app it runs inside, as for typing.
    AskToRecord,
    /// Open this link: a System Settings pane.
    Open(String),
    /// Send [`Input::Folded`] after [`READY_FOR`].
    FoldLater,
    /// Ask macOS whether it shows Super Voice's notifications, and send
    /// [`Input::NotificationsRead`].
    ReadNotifications,
    /// Read how failures are reported ([`run_read_method`]).
    ReadMethod,
}

/// Take in `input`, and say what to do.
pub fn update(state: &mut SetupState, input: Input) -> Vec<Effect> {
    match input {
        Input::Reached => vec![Effect::ReadMethod, Effect::ReadNotifications],
        Input::Typing { can_type } => match state.typing.heard(can_type) {
            (true, _) => vec![Effect::FoldLater],
            (_, true) if !state.asked => {
                state.asked = true;
                vec![Effect::AskToType]
            }
            _ => Vec::new(),
        },
        // Once per launch, macOS is asked only if it hasn't asked the user:
        // its prompt is the way in then, and nothing else comes up.
        Input::Recording { can_record } => match state.recording.heard(can_record) {
            (true, _) => vec![Effect::FoldLater],
            (_, true) if !state.microphone.read => {
                state.microphone.read = true;
                vec![Effect::ReadMicrophone]
            }
            _ => Vec::new(),
        },
        Input::OpenPane => {
            if state.typing.blocked() {
                state.typing = Permission::Checking;
            }
            vec![Effect::AskToType, Effect::Open(TYPING_PANE_URL.to_string())]
        }
        Input::AllowMicrophone => {
            if state.recording.blocked() {
                state.recording = Permission::Checking;
            }
            state.microphone.pressed = true;
            vec![Effect::ReadMicrophone]
        }
        // Not asked yet: macOS's prompt. Asked already, after a press: only
        // System Settings can change the answer.
        Input::MicrophoneRead(access) => {
            let pressed = std::mem::take(&mut state.microphone.pressed);
            match access {
                Some(MicrophoneAccess::NotDetermined) => vec![Effect::AskToRecord],
                _ if pressed => vec![Effect::Open(MICROPHONE_PANE_URL.to_string())],
                _ => Vec::new(),
            }
        }
        // Read again when the user is back ([`Input::WindowActive`]).
        Input::OpenNotifications => vec![Effect::Open(notifications_url())],
        Input::WindowActive => vec![Effect::ReadNotifications],
        Input::Folded => {
            for permission in [&mut state.typing, &mut state.recording] {
                if *permission == Permission::JustAllowed {
                    *permission = Permission::Allowed;
                }
            }
            Vec::new()
        }
        Input::NotificationsRead(on) => {
            state.notifications = on;
            Vec::new()
        }
        Input::MethodRead(method) => {
            state.notification_method = Some(method);
            Vec::new()
        }
        Input::SettingChanged(name) if name == "notification_method" => vec![Effect::ReadMethod],
        Input::SettingChanged(_) => Vec::new(),
    }
}

/// What the Typed step shows.
#[must_use]
pub const fn typed_card(state: &SetupState) -> TypedCard {
    state.typing.card()
}

/// What the Microphone step shows.
#[must_use]
pub const fn microphone_card(state: &SetupState) -> TypedCard {
    state.recording.card()
}

/// Whether the Finish setup row is in the sidebar: while the microphone or
/// typing is not allowed (`blocked`), while macOS shows none of the
/// notifications the user asked for (`notifications_wanted`, see
/// [`notifications_wanted`]), and while its page is shown, so that it
/// doesn't vanish under the user the moment all three are fixed.
#[must_use]
pub const fn setup_row_shown(blocked: bool, notifications_wanted: bool, setup_shown: bool) -> bool {
    blocked || notifications_wanted || setup_shown
}

/// Whether notifications want switching on: macOS shows none of Super
/// Voice's, while Failure notices are set to come as desktop notifications.
/// macOS may have them off without the user ever seeing its prompt. Off with
/// failures typed, or not reported, is the user's own choice, and asks
/// nothing.
#[must_use]
pub const fn notifications_wanted(state: &SetupState) -> bool {
    matches!(state.notifications, Some(false))
        && matches!(
            state.notification_method,
            Some(NotificationMethod::Auto | NotificationMethod::Desktop)
        )
}

/// Whether the app asks the daemon every [`CHECK_EVERY`] whether it may
/// record and type: while either is not allowed (`blocked`) and the fix is
/// on screen (the Models cards, or the Finish setup page).
#[must_use]
pub const fn checks_permissions(blocked: bool, fix_shown: bool) -> bool {
    blocked && fix_shown
}

/// Whether the app goes to Finish setup now: once, at the first launch of
/// the app, as soon as the daemon says it may not record or type
/// (`blocked`).
#[must_use]
pub fn opens_on_setup(state: &mut SetupState, first_launch: bool, blocked: bool) -> bool {
    if first_launch && blocked && !state.opened_on_setup {
        state.opened_on_setup = true;
        return true;
    }
    false
}

/// Whether this is the app's first launch on this account, from a mark it
/// leaves in `dir`: absent the first time, and left then for every launch
/// after. A mark that can't be written makes every launch the first, which
/// costs no more than the page opening while typing is off.
#[must_use]
pub fn first_launch(dir: &Path) -> bool {
    let mark = dir.join("app-opened");
    if mark.exists() {
        return false;
    }
    if let Err(e) = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&mark, b"")) {
        log::warn!(
            "could not leave the first-launch mark in {}: {e}",
            dir.display()
        );
    }
    true
}

/// The toast for a dictation that could not be typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypingToast {
    /// Its words are on the clipboard.
    pub copied: bool,
    /// The toast offers Allow typing, which goes to the Typed card: only when
    /// the permission is what stopped it.
    pub allow_typing: bool,
    /// The words' first line, quoted.
    pub quote: String,
}

/// The toast a dictation that could not be typed shows, if any.
///
/// The app shows it whether or not macOS shows the daemon's banner: it is
/// the one that says how to let the daemon type, and it is the fallback when
/// Failure notices are desktop notifications and macOS has them off. Only
/// Failure notices switched off (log only) leave it out.
#[must_use]
pub fn toast(failed: &TypingFailed, method: Option<NotificationMethod>) -> Option<TypingToast> {
    if method == Some(NotificationMethod::Off) {
        return None;
    }
    Some(TypingToast {
        copied: failed.copied,
        allow_typing: failed.reason == TypingFailure::NotAllowed,
        quote: quote(&failed.text),
    })
}

/// The words' first line, in quotation marks.
fn quote(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    line.map_or_else(String::new, |line| format!("“{line}”"))
}

/// Read how failures are reported.
pub async fn run_read_method() -> Option<Input> {
    crate::daemon::client::get_notification_method()
        .await
        .map_err(|e| log::debug!("couldn't read how failures are reported: {e}"))
        .ok()
        .map(|name| Input::MethodRead(name.parse().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(reason: TypingFailure, copied: bool) -> TypingFailed {
        TypingFailed {
            reason,
            copied,
            text: "Call the landlord about the heater before Friday.\nAnd the gas.".to_string(),
        }
    }

    /// The pane is Device Control on macOS 27 and later, Accessibility before;
    /// not knowing is the newest.
    #[test]
    fn the_pane_is_named_as_this_macos_names_it() {
        assert_eq!(Pane::for_macos(Some(26)), Pane::Accessibility);
        assert_eq!(Pane::for_macos(Some(15)), Pane::Accessibility);
        assert_eq!(Pane::for_macos(Some(27)), Pane::DeviceControl);
        assert_eq!(Pane::for_macos(Some(28)), Pane::DeviceControl);
        assert_eq!(Pane::for_macos(None), Pane::DeviceControl);
        // From the kernel: Darwin 24 is macOS 15, 25 is 26, 26 is 27.
        assert_eq!(Pane::for_darwin("24.6.0"), Pane::Accessibility);
        assert_eq!(Pane::for_darwin("25.1.0"), Pane::Accessibility);
        assert_eq!(Pane::for_darwin("26.0.0"), Pane::DeviceControl);
        assert_eq!(Pane::for_darwin("not a version"), Pane::DeviceControl);
    }

    /// The card's life: needs setup, checking after Open Device Control,
    /// Ready once allowed, then the plain step.
    #[test]
    fn the_typed_card_needs_setup_checks_then_folds_back() {
        let mut state = SetupState::default();
        assert_eq!(typed_card(&state), TypedCard::Plain);

        update(
            &mut state,
            Input::Typing {
                can_type: Some(false),
            },
        );
        assert_eq!(typed_card(&state), TypedCard::NeedsSetup);

        assert_eq!(
            update(&mut state, Input::OpenPane),
            [Effect::AskToType, Effect::Open(TYPING_PANE_URL.to_string())]
        );
        assert_eq!(typed_card(&state), TypedCard::Checking);

        // Still blocked at the next check: nothing changes.
        assert!(
            update(
                &mut state,
                Input::Typing {
                    can_type: Some(false)
                }
            )
            .is_empty()
        );
        assert_eq!(typed_card(&state), TypedCard::Checking);

        assert_eq!(
            update(
                &mut state,
                Input::Typing {
                    can_type: Some(true)
                }
            ),
            [Effect::FoldLater]
        );
        assert_eq!(typed_card(&state), TypedCard::Ready);

        update(&mut state, Input::Folded);
        assert_eq!(typed_card(&state), TypedCard::Plain);
    }

    /// The app asks macOS once after it opens, the first time the daemon
    /// says it may not type, and again at every Open Device Control. Asking
    /// is what puts Super Voice in the pane's list.
    #[test]
    fn the_app_asks_macos_once_it_hears_typing_is_off() {
        let mut state = SetupState::default();
        let blocked = Input::Typing {
            can_type: Some(false),
        };
        assert_eq!(update(&mut state, blocked.clone()), [Effect::AskToType]);
        assert!(update(&mut state, blocked.clone()).is_empty());

        // Allowed, then off again: not asked again until the button.
        update(
            &mut state,
            Input::Typing {
                can_type: Some(true),
            },
        );
        assert!(update(&mut state, blocked).is_empty());
        assert_eq!(
            update(&mut state, Input::OpenPane).first(),
            Some(&Effect::AskToType)
        );
    }

    /// Typing that was never blocked shows no Ready card: an app that opens
    /// while it is allowed has nothing to celebrate.
    #[test]
    fn allowed_from_the_start_is_the_plain_step() {
        let mut state = SetupState::default();
        assert!(
            update(
                &mut state,
                Input::Typing {
                    can_type: Some(true)
                }
            )
            .is_empty()
        );
        assert_eq!(typed_card(&state), TypedCard::Plain);
    }

    /// Not knowing (the daemon down, or not said yet) changes nothing: the
    /// card neither clears nor celebrates.
    #[test]
    fn not_knowing_changes_nothing() {
        let mut state = SetupState::default();
        update(
            &mut state,
            Input::Typing {
                can_type: Some(false),
            },
        );
        assert!(update(&mut state, Input::Typing { can_type: None }).is_empty());
        assert_eq!(typed_card(&state), TypedCard::NeedsSetup);
    }

    /// Switched off again while the Ready card shows: it needs setup again.
    #[test]
    fn blocked_again_needs_setup_again() {
        let mut state = SetupState::default();
        update(
            &mut state,
            Input::Typing {
                can_type: Some(false),
            },
        );
        update(
            &mut state,
            Input::Typing {
                can_type: Some(true),
            },
        );
        update(
            &mut state,
            Input::Typing {
                can_type: Some(false),
            },
        );
        assert_eq!(typed_card(&state), TypedCard::NeedsSetup);
    }

    /// The row appears while typing is blocked or notifications want
    /// switching on, stays while its page is shown after they're fixed, and
    /// leaves once another page is.
    #[test]
    fn the_finish_setup_row_comes_and_goes() {
        assert!(setup_row_shown(true, false, false));
        assert!(setup_row_shown(false, true, false));
        assert!(setup_row_shown(true, false, true));
        assert!(setup_row_shown(false, false, true));
        assert!(!setup_row_shown(false, false, false));
    }

    /// Notifications want switching on only while macOS shows none and
    /// Failure notices are set to come as notifications.
    #[test]
    fn notifications_off_ask_only_when_failures_come_as_notifications() {
        let mut state = SetupState::default();
        update(&mut state, Input::NotificationsRead(Some(false)));
        assert!(!notifications_wanted(&state), "the method not read yet");
        for (method, wanted) in [
            (NotificationMethod::Auto, true),
            (NotificationMethod::Desktop, true),
            (NotificationMethod::Typed, false),
            (NotificationMethod::Off, false),
        ] {
            update(&mut state, Input::MethodRead(method));
            assert_eq!(notifications_wanted(&state), wanted, "{method:?}");
        }
        update(&mut state, Input::MethodRead(NotificationMethod::Auto));
        update(&mut state, Input::NotificationsRead(Some(true)));
        assert!(!notifications_wanted(&state), "switched on");
        update(&mut state, Input::NotificationsRead(None));
        assert!(!notifications_wanted(&state), "where the app can't tell");
    }

    #[test]
    fn typing_is_checked_only_while_the_fix_is_on_screen() {
        assert!(checks_permissions(true, true));
        assert!(!checks_permissions(true, false));
        assert!(!checks_permissions(false, true));
    }

    /// At first launch, once, and only while typing is not allowed.
    #[test]
    fn the_app_opens_on_finish_setup_once_at_first_launch() {
        let mut state = SetupState::default();
        assert!(!opens_on_setup(&mut state, true, false));
        assert!(!opens_on_setup(&mut state, false, true));
        assert!(opens_on_setup(&mut state, true, true));
        assert!(!opens_on_setup(&mut state, true, true));
    }

    #[test]
    fn the_first_launch_leaves_a_mark() {
        let dir = tempfile::tempdir().expect("a folder");
        let state = dir.path().join("super-voice");
        assert!(first_launch(&state));
        assert!(!first_launch(&state));
    }

    /// The toast shows whatever macOS does with banners, with Allow typing
    /// when the permission stopped it, and the words' first line. Failure
    /// notices switched off leave it out.
    #[test]
    fn a_dictation_that_was_not_typed_shows_a_toast() {
        let toast_for = |reason, method| toast(&failed(reason, true), method);
        let shown =
            toast_for(TypingFailure::NotAllowed, Some(NotificationMethod::Auto)).expect("a toast");
        assert_eq!(
            shown,
            TypingToast {
                copied: true,
                allow_typing: true,
                quote: "“Call the landlord about the heater before Friday.”".into(),
            }
        );
        // Secure input, or anything else: no button, nothing to switch on.
        for reason in [TypingFailure::SecureInput, TypingFailure::Failed] {
            let shown = toast_for(reason, Some(NotificationMethod::Auto)).expect("a toast");
            assert!(!shown.allow_typing);
        }
        assert_eq!(
            toast_for(TypingFailure::NotAllowed, Some(NotificationMethod::Off)),
            None
        );
        // Not read yet: shown.
        assert!(toast_for(TypingFailure::NotAllowed, None).is_some());
    }

    /// Failure notices set to desktop notifications with macOS showing none:
    /// the toast is the notice. The same with typed notices, which can't be
    /// typed when typing is what failed.
    #[test]
    fn the_toast_is_the_fallback_when_notifications_are_off() {
        let mut state = SetupState::default();
        update(&mut state, Input::NotificationsRead(Some(false)));
        for method in [NotificationMethod::Desktop, NotificationMethod::Typed] {
            update(&mut state, Input::MethodRead(method));
            assert!(
                toast(
                    &failed(TypingFailure::NotAllowed, true),
                    state.notification_method
                )
                .is_some(),
                "{method:?}"
            );
        }
    }

    /// Back from System Settings: whether notifications are on is read again.
    #[test]
    fn notifications_are_read_again_when_the_window_is_back() {
        let mut state = SetupState::default();
        assert_eq!(
            update(&mut state, Input::OpenNotifications),
            [Effect::Open(notifications_url())]
        );
        assert_eq!(
            update(&mut state, Input::WindowActive),
            [Effect::ReadNotifications]
        );
    }

    #[test]
    fn a_changed_method_is_read_again() {
        let mut state = SetupState::default();
        assert_eq!(
            update(
                &mut state,
                Input::SettingChanged("notification_method".into())
            ),
            [Effect::ReadMethod]
        );
        assert!(update(&mut state, Input::SettingChanged("volume".into())).is_empty());
    }

    /// The microphone: found blocked once per launch, the app reads whether
    /// macOS has asked, and asks if not; allowed, the card says Ready, then
    /// folds.
    #[test]
    fn a_blocked_microphone_is_asked_for_once() {
        let mut state = SetupState::default();
        assert_eq!(
            update(
                &mut state,
                Input::Recording {
                    can_record: Some(false)
                }
            ),
            [Effect::ReadMicrophone]
        );
        assert_eq!(microphone_card(&state), TypedCard::NeedsSetup);
        assert_eq!(
            update(
                &mut state,
                Input::MicrophoneRead(Some(MicrophoneAccess::NotDetermined))
            ),
            [Effect::AskToRecord]
        );
        // Asked already: nothing opens by itself.
        assert!(
            update(
                &mut state,
                Input::MicrophoneRead(Some(MicrophoneAccess::Denied))
            )
            .is_empty()
        );
        assert!(update(&mut state, Input::Recording { can_record: None }).is_empty());
        assert_eq!(
            update(
                &mut state,
                Input::Recording {
                    can_record: Some(true)
                }
            ),
            [Effect::FoldLater]
        );
        assert_eq!(microphone_card(&state), TypedCard::Ready);
        update(&mut state, Input::Folded);
        assert_eq!(microphone_card(&state), TypedCard::Plain);
        // Blocked again later in the same launch: macOS isn't read again.
        assert!(
            update(
                &mut state,
                Input::Recording {
                    can_record: Some(false)
                }
            )
            .is_empty()
        );
    }

    /// Allow microphone asks macOS when it hasn't asked the user, and opens
    /// System Settings when the user said no.
    #[test]
    fn allow_microphone_asks_or_opens_settings() {
        let mut state = SetupState::default();
        update(
            &mut state,
            Input::Recording {
                can_record: Some(false),
            },
        );
        assert_eq!(
            update(&mut state, Input::AllowMicrophone),
            [Effect::ReadMicrophone]
        );
        assert_eq!(microphone_card(&state), TypedCard::Checking);
        assert_eq!(
            update(
                &mut state,
                Input::MicrophoneRead(Some(MicrophoneAccess::NotDetermined))
            ),
            [Effect::AskToRecord]
        );
        update(&mut state, Input::AllowMicrophone);
        assert_eq!(
            update(
                &mut state,
                Input::MicrophoneRead(Some(MicrophoneAccess::Denied))
            ),
            [Effect::Open(MICROPHONE_PANE_URL.to_string())]
        );
        assert!(
            update(
                &mut state,
                Input::MicrophoneRead(Some(MicrophoneAccess::Denied))
            )
            .is_empty(),
            "one press, one pane"
        );
    }

    /// macOS's statuses, by their numbers.
    #[test]
    fn microphone_access_reads_macos_numbers() {
        assert_eq!(
            MicrophoneAccess::from_status(0),
            Some(MicrophoneAccess::NotDetermined)
        );
        assert_eq!(
            MicrophoneAccess::from_status(1),
            Some(MicrophoneAccess::Restricted)
        );
        assert_eq!(
            MicrophoneAccess::from_status(2),
            Some(MicrophoneAccess::Denied)
        );
        assert_eq!(
            MicrophoneAccess::from_status(3),
            Some(MicrophoneAccess::Authorized)
        );
        assert_eq!(MicrophoneAccess::from_status(7), None);
    }
}
