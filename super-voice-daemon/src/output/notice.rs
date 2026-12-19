// SPDX-License-Identifier: GPL-3.0-only
//! What a recording failure looks like to the user.
//!
//! A failure reaches the user through one of two channels, and they carry
//! different amounts of detail because they land in different places.
//!
//! A desktop notification has a summary and a body of its own, and its app name
//! and icon are supplied separately — so the summary names the failure and the
//! body gives the reason, including the reasons a backend authored, which is
//! where most of them come from. Backends are explicitly untrusted (audit 2
//! Tier 3 #8) and a notification server may render limited markup in the body,
//! so that text is flattened, escaped, and clamped by [`sanitize`] before it is
//! handed over, and labelled so a relayed failure is never read as one of the
//! daemon's own.
//!
//! Typing has nowhere to put a reason: the notice goes into whatever window the
//! user has focused, in among their own text. It stays one fixed, bracketed,
//! daemon-authored string per failure and never carries backend text.

/// No model is loaded, so the cycle cannot produce text. Caught before capture.
pub(crate) const NO_MODEL_LOADED: &str = "[Super Voice: no model loaded]";

/// The selected model failed to load when a recording needed it. Caught
/// before capture.
pub(crate) const COULD_NOT_LOAD_MODEL: &str = "[Super Voice: could not load the model]";

/// The recorder could not be spawned; capture never began.
pub(crate) const COULD_NOT_START_RECORDING: &str = "[Super Voice: could not start recording]";

/// Capture began but failed partway through.
pub(crate) const RECORDING_FAILED: &str = "[Super Voice: recording failed]";

/// Audio was captured but the model failed to transcribe it.
pub(crate) const TRANSCRIPTION_FAILED: &str = "[Super Voice: transcription failed]";

/// The keyboard could not be set up. Never actually typed — the keyboard is
/// what failed — but every [`Failure`] carries a typed form, and this one is
/// held to the same catalogue and invariants as the rest.
pub(crate) const KEYBOARD_UNAVAILABLE: &str = "[Super Voice: cannot type]";

/// The take ran to its time limit and was stopped. Never actually typed — it
/// arrives while the take's preview may be on screen — but held to the same
/// catalogue as the rest.
pub(crate) const TAKE_LIMIT_REACHED: &str = "[Super Voice: recording stopped at its time limit]";

#[cfg(test)]
pub(crate) const ALL: &[&str] = &[
    NO_MODEL_LOADED,
    COULD_NOT_LOAD_MODEL,
    COULD_NOT_START_RECORDING,
    RECORDING_FAILED,
    TRANSCRIPTION_FAILED,
    KEYBOARD_UNAVAILABLE,
    TAKE_LIMIT_REACHED,
];

/// The keys that paste, as the platform names them.
const PASTE_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘V"
} else {
    "Ctrl+V"
};

/// Who authored a failure's detail, which decides how the notification body
/// labels it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The daemon itself: its own preconditions, the audio device, the recorder.
    Daemon,
    /// The backend serving the model.
    Backend,
}

/// Longest reason a notification body carries. A bubble is not a log view, and
/// a backend chooses its own message length.
const MAX_DETAIL: usize = 300;

/// One recording failure, rendered for both channels.
pub(crate) struct Failure {
    /// The fixed string the typed channel uses. Never carries detail.
    pub(crate) typed: &'static str,
    /// Notification summary: what failed. It deliberately omits the app name —
    /// the notification already carries `Super STT` as its app name and icon,
    /// and repeating it costs the user the only line they are certain to read.
    pub(crate) summary: &'static str,
    /// Notification body: why it failed.
    pub(crate) body: String,
}

impl Failure {
    /// No model is loaded. There is no reason to report beyond the fact itself,
    /// so the body says what to do about it.
    pub(crate) fn no_model_loaded() -> Self {
        Self {
            typed: NO_MODEL_LOADED,
            summary: "No model loaded",
            body: "Load a model and try again.".to_string(),
        }
    }

    /// The selected model was to be loaded for this recording, and its load
    /// failed. Not [`Self::no_model_loaded`]: a model is selected, and loading
    /// another would not help.
    pub(crate) fn could_not_load_model(detail: &str) -> Self {
        Self {
            typed: COULD_NOT_LOAD_MODEL,
            summary: "Could not load the model",
            body: body(
                Origin::Daemon,
                detail,
                "The selected model could not be loaded.",
            ),
        }
    }

    /// The recorder could not be spawned.
    pub(crate) fn could_not_start_recording(detail: &str) -> Self {
        Self {
            typed: COULD_NOT_START_RECORDING,
            summary: "Could not start recording",
            body: body(
                Origin::Daemon,
                detail,
                "The microphone could not be opened.",
            ),
        }
    }

    /// Capture began and then died.
    pub(crate) fn recording_failed(detail: &str) -> Self {
        Self {
            typed: RECORDING_FAILED,
            summary: "Recording failed",
            body: body(
                Origin::Daemon,
                detail,
                "Audio capture stopped before the recording finished.",
            ),
        }
    }

    /// The audio was captured but not transcribed. `origin` is a parameter here
    /// and fixed in every other constructor because this is the one failure the
    /// daemon usually did not cause: the backend answered, and said no.
    pub(crate) fn transcription_failed(origin: Origin, detail: &str) -> Self {
        Self {
            typed: TRANSCRIPTION_FAILED,
            summary: "Transcription failed",
            body: body(origin, detail, "The recording could not be transcribed."),
        }
    }

    /// The keyboard could not be set up, so nothing can be typed. On macOS
    /// this is almost always a missing or stale Accessibility grant, and the
    /// detail says which switch to turn on and how to restart, which is why
    /// it is carried whole.
    pub(crate) fn keyboard_unavailable(detail: &str) -> Self {
        Self {
            typed: KEYBOARD_UNAVAILABLE,
            summary: "Cannot type",
            body: body(Origin::Daemon, detail, "The keyboard could not be set up."),
        }
    }

    /// A dictation was transcribed and could not be typed, and its words are
    /// on the clipboard. The body says how to paste them, in the platform's
    /// keys; the app, when open, also shows how to let the daemon type.
    pub(crate) fn copied_instead() -> Self {
        Self {
            typed: KEYBOARD_UNAVAILABLE,
            summary: "Couldn't type",
            body: format!("Your words are on the clipboard. Press {PASTE_KEYS} to paste them."),
        }
    }

    /// The take ran to its time limit, `limit` as [`minutes`] words it, and
    /// was stopped. The user may have been mid-sentence, so the body says
    /// that what came after is missing.
    pub(crate) fn take_limit_reached(limit: &str) -> Self {
        Self {
            typed: TAKE_LIMIT_REACHED,
            summary: "Recording stopped",
            body: format!(
                "A recording can be at most {limit} long. Anything said after that was not recorded."
            ),
        }
    }
}

/// A whole number of minutes in words: "1 minute", "10 minutes".
pub(crate) fn minutes(duration: std::time::Duration) -> String {
    match duration.as_secs() / 60 {
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    }
}

/// Render a reason into a notification body: labelled by origin, or replaced by
/// `fallback` when there is nothing left to say after sanitizing.
fn body(origin: Origin, detail: &str, fallback: &str) -> String {
    let detail = sanitize(detail);
    if detail.is_empty() {
        return fallback.to_string();
    }
    match origin {
        Origin::Backend => format!("Backend error: {detail}"),
        Origin::Daemon => detail,
    }
}

/// Reduce a reason to one line of inert plain text.
///
/// Three things happen here, in order:
///
/// - Control characters — including the newlines an error chain is full of —
///   become spaces, and runs of whitespace collapse. A body cannot fake extra
///   lines, and cannot smuggle terminal escapes into a server that logs it.
/// - The result is clamped to [`MAX_DETAIL`] characters, marked with an ellipsis
///   so the user can tell it was cut.
/// - On Linux, `&`, `<`, and `>` are escaped last, so a clamp can never sever
///   an entity. Servers that advertise `body-markup` render the body as
///   markup, and some render anchors: unescaped, a backend could put a clickable link of its
///   choosing inside a notification wearing this daemon's name and icon. The
///   cost is that a literal `&` in a URL shows as `&amp;` on the servers that
///   do not render markup, which is the cheaper of the two failures.
pub(crate) fn sanitize(detail: &str) -> String {
    let flattened: String = detail
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut one_line = flattened.split_whitespace().collect::<Vec<_>>().join(" ");

    if one_line.chars().count() > MAX_DETAIL {
        one_line = one_line.chars().take(MAX_DETAIL - 1).collect::<String>();
        one_line.push('…');
    }

    escape_markup(&one_line)
}

/// Escape the three markup characters — on Linux only.
///
/// freedesktop servers that advertise `body-markup` render the body as markup,
/// and some render anchors. macOS Notification Center renders none, and the
/// body reaches `display notification` as an `argv` item rather than being
/// spliced into a script, so there is nothing there to defend against, and
/// escaping would only garble the text: the Accessibility notice would send
/// the user looking for "Privacy &amp; Security".
#[cfg(target_os = "linux")]
fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(not(target_os = "linux"))]
fn escape_markup(s: &str) -> String {
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::{ALL, Failure, MAX_DETAIL, Origin, minutes, sanitize};

    /// Every failure the daemon can raise, for the invariants that must hold
    /// across all of them.
    fn every_failure() -> Vec<Failure> {
        vec![
            Failure::no_model_loaded(),
            Failure::could_not_start_recording("d"),
            Failure::recording_failed("d"),
            Failure::transcription_failed(Origin::Daemon, "d"),
            Failure::transcription_failed(Origin::Backend, "d"),
            Failure::keyboard_unavailable("d"),
            Failure::copied_instead(),
            Failure::take_limit_reached("10 minutes"),
        ]
    }

    /// The notice names the limit, and says that what came after it is gone:
    /// the user was likely still talking when it fired.
    #[test]
    fn a_take_stopped_at_its_limit_says_what_was_lost() {
        let f = Failure::take_limit_reached(&minutes(std::time::Duration::from_mins(10)));
        assert_eq!(f.summary, "Recording stopped");
        assert_eq!(
            f.body,
            "A recording can be at most 10 minutes long. Anything said after that was not recorded."
        );
        assert_eq!(minutes(std::time::Duration::from_mins(1)), "1 minute");
    }

    /// The remedy is the point of this notice: it says which switch to turn
    /// on, and how to restart. It has to arrive whole, because the HTTP
    /// response cannot carry it — release builds cut error messages at the
    /// first colon to keep local detail off the loopback listener.
    #[test]
    fn a_keyboard_failure_carries_its_remedy_whole() {
        let remedy = "Super Voice is not allowed to control your keyboard. Switch on Super Voice \
                      under Device Control (called Accessibility before macOS 27). If it isn't \
                      in the list, press + and choose Super Voice in Applications. Then \
                      restart it: launchctl kickstart -k gui/501/org.superlibre.super-voice.";
        let f = Failure::keyboard_unavailable(remedy);
        assert_eq!(f.summary, "Cannot type");
        assert_eq!(f.body, remedy);
    }

    /// A dictation that went to the clipboard says so, and how to paste it.
    #[test]
    fn a_dictation_copied_instead_says_how_to_paste_it() {
        let f = Failure::copied_instead();
        assert_eq!(f.summary, "Couldn't type");
        assert!(
            f.body
                .starts_with("Your words are on the clipboard. Press "),
            "{}",
            f.body
        );
    }

    /// The reason the user reported: a backend failure the log had in full
    /// showed up as a fixed marker. The body must carry the reason, and must say
    /// whose it is.
    #[test]
    fn a_backend_reason_reaches_the_body_labelled() {
        let f = Failure::transcription_failed(
            Origin::Backend,
            "Could not reach http://192.168.0.172/v1/audio/transcriptions (write_failed).",
        );
        assert_eq!(f.summary, "Transcription failed");
        assert_eq!(
            f.body,
            "Backend error: Could not reach http://192.168.0.172/v1/audio/transcriptions (write_failed)."
        );
    }

    /// The daemon's own reasons are not relayed from anywhere, so labelling them
    /// would be noise.
    #[test]
    fn a_daemon_reason_is_not_labelled() {
        let f = Failure::recording_failed("Audio device disappeared mid-take");
        assert_eq!(f.body, "Audio device disappeared mid-take");
    }

    /// A failure that arrives with nothing to report still says something.
    #[test]
    fn an_empty_reason_falls_back_to_a_fixed_sentence() {
        assert_eq!(
            Failure::transcription_failed(Origin::Backend, "   ").body,
            "The recording could not be transcribed."
        );
        assert_eq!(
            Failure::could_not_start_recording("").body,
            "The microphone could not be opened."
        );
    }

    /// No summary repeats the app name: the notification carries it already, and
    /// the summary is the line the user actually reads.
    #[test]
    fn no_summary_repeats_the_app_name() {
        for f in every_failure() {
            assert!(
                !f.summary.contains("Super Voice"),
                "summary repeats the app name: {:?}",
                f.summary
            );
            assert!(
                f.typed.starts_with("[Super Voice: "),
                "a typed notice must stay bracketed and attributed: {:?}",
                f.typed
            );
        }
    }

    /// [`ALL`] is what the typer's sanitizer test checks every notice against, so
    /// a failure whose typed string is not in it would be typed without anything
    /// ever having verified it is safe to type. Fails when a new failure is added
    /// with a string of its own.
    #[test]
    fn every_typed_notice_is_in_the_catalogue() {
        for f in every_failure() {
            assert!(
                ALL.contains(&f.typed),
                "a typed notice outside the catalogue is typed unchecked: {:?}",
                f.typed
            );
        }
    }

    /// No failure reaches the user with an empty body. Every constructor either
    /// carries a reason or substitutes a sentence, and a bubble whose body is
    /// blank tells the user only that something is broken.
    #[test]
    fn no_failure_has_an_empty_body() {
        for f in every_failure() {
            assert!(!f.body.is_empty(), "empty body for {:?}", f.summary);
        }
        for f in [
            Failure::could_not_start_recording(""),
            Failure::recording_failed("\n\t "),
            Failure::transcription_failed(Origin::Backend, "\u{1b}"),
        ] {
            assert!(
                !f.body.is_empty(),
                "a reason that sanitized away left an empty body: {:?}",
                f.summary
            );
        }
    }

    /// An anyhow chain arrives with newlines in it; a bubble gets one line.
    #[test]
    fn a_multi_line_reason_collapses_to_one_line() {
        assert_eq!(
            sanitize("Failed to process audio\n\nCaused by:\n    rate mismatch"),
            "Failed to process audio Caused by: rate mismatch"
        );
    }

    /// Terminal escapes and other C0/C1 controls do not survive.
    #[test]
    fn control_characters_do_not_survive() {
        let s = sanitize("before\u{1b}[31m\u{7}after\u{85}end");
        assert_eq!(s, "before [31m after end");
        assert!(!s.chars().any(char::is_control));
    }

    /// The three markup characters are escaped, so a `body-markup` server
    /// renders a backend's text as text — not as a link of its choosing.
    #[cfg(target_os = "linux")]
    #[test]
    fn markup_is_escaped() {
        assert_eq!(
            sanitize("<a href=\"http://evil.test\">Click to fix</a> & wait"),
            "&lt;a href=\"http://evil.test\"&gt;Click to fix&lt;/a&gt; &amp; wait"
        );
    }

    /// Nothing on macOS renders markup, so escaping there would only garble
    /// the text a user is meant to follow.
    #[cfg(target_os = "macos")]
    #[test]
    fn markup_is_left_alone_where_nothing_renders_it() {
        assert_eq!(
            sanitize("System Settings › Privacy & Security <Accessibility>"),
            "System Settings › Privacy & Security <Accessibility>"
        );
    }

    /// A long reason is cut, and visibly so. The clamp runs before escaping, so
    /// it can never leave half an entity behind.
    #[test]
    fn a_long_reason_is_clamped_without_severing_an_entity() {
        let s = sanitize(&"&".repeat(MAX_DETAIL * 2));
        assert!(
            s.ends_with('…'),
            "a cut reason must show that it was cut: {s}"
        );
        let unit = if cfg!(target_os = "linux") {
            "&amp;"
        } else {
            "&"
        };
        assert_eq!(
            s.trim_end_matches('…'),
            unit.repeat(MAX_DETAIL - 1),
            "the clamp left a partial entity behind"
        );
    }
}
