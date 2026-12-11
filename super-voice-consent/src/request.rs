// SPDX-License-Identifier: GPL-3.0-only
//! What the daemon asks, and the words the dialog asks it in: the same on
//! Linux and on Windows, which draw them differently.
//!
//! The daemon spawns the dialog with environment variables carrying the
//! request (the names are [`contract`]'s, shared with Super TTS):
//!
//! - `SUPER_VOICE_AUTH_APP_NAME` — declared (untrusted) app name from the
//!   request. Shown for a native caller, never for a web one — see [`Caller`].
//! - `SUPER_VOICE_AUTH_SCOPES`   — space-separated scope set (e.g. `transcribe status`)
//! - `SUPER_VOICE_AUTH_EXE_PATH` — the caller's executable, as the system
//!   names it (trusted: the caller gets no say in it)
//! - `SUPER_VOICE_AUTH_FLATPAK_APP_ID` — set only when the caller is inside a flatpak
//! - `SUPER_VOICE_AUTH_WEB_ORIGIN` — set only when the caller reached the daemon
//!   over its TCP listener, carrying the browser-reported origin. The daemon
//!   sets this *or* `SUPER_VOICE_AUTH_EXE_PATH`, never both, and this one wins.
//!
//! The user picks Allow or Deny. The dialog writes one of `allow`, `deny`,
//! or `dismissed` to stdout (newline-terminated) and exits.

use super_voice_shared::SUPER_VOICE;
use super_voice_shared::consent::contract;

/// The dialog's question. Windows names the program in its own (see
/// `windows::question`).
#[cfg(target_os = "linux")]
pub const TITLE: &str = "Allow access to Super Voice?";

/// The heading over what the grant would allow.
pub const ALLOWS_HEADING: &str = "This will allow it to:";

/// Said under a web caller's request: what names it, and how much that is
/// worth.
pub const WEB_CAVEAT: &str = "Your browser reports which website this is. That is a weaker check \
                              than Super Voice does for installed programs.";

/// The two answers' button labels.
pub const ALLOW_LABEL: &str = "Allow";
/// See [`ALLOW_LABEL`].
pub const DENY_LABEL: &str = "Deny";

/// How long the dialog stays up before dismissing itself.
///
/// Deliberately longer than the daemon's own one-minute wait, so this
/// never truncates a decision the daemon would still have accepted —
/// it is a backstop for a dialog that outlived whoever asked for it,
/// not a second deadline. The daemon reaps the helper itself, but only
/// while the request that spawned it is alive; nothing can kill a
/// dialog whose daemon has since exited. Left to wait forever such a
/// dialog holds the screen and memory for nothing.
pub const DISMISS_AFTER: std::time::Duration = std::time::Duration::from_secs(90);

/// Who the daemon says is asking.
///
/// Mirrors the daemon's own `PeerIdentity`, and for the same reason: the two
/// kinds warrant different sentences. "Allow this program" and "allow this
/// website" are not the same question, and the second comes with a weaker
/// guarantee behind it — so the dialog has to know which one it is asking
/// rather than infer it from an empty field.
pub enum Caller {
    /// A program on this machine, named by the path the system resolved.
    Native {
        exe_path: String,
        /// Set only for a sandboxed caller. Its `exe_path` is resolved inside
        /// its own sandbox, so showing that path would name a file the user
        /// cannot go and look at, and one that every other flatpak could
        /// equally present.
        flatpak_app_id: Option<String>,
    },
    /// A web page, named by the origin its browser reported.
    Web { origin: String },
}

/// One request for a token, as the daemon describes it.
pub struct Request {
    /// The name the app gives itself. Windows does not show it: see
    /// `windows`.
    #[cfg_attr(
        windows,
        allow(dead_code, reason = "the Windows dialog names the file")
    )]
    pub app_name: String,
    pub scopes: Vec<String>,
    pub caller: Caller,
}

impl Request {
    /// The request the daemon put in this process's environment.
    pub fn from_env() -> Self {
        Self {
            app_name: request_var(contract::APP_NAME)
                .unwrap_or_else(|_| "<unknown app>".to_string()),
            scopes: request_var(contract::SCOPES)
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_string)
                .collect(),
            caller: read_caller(),
        }
    }

    /// The sentence naming who asks.
    #[cfg(target_os = "linux")]
    pub fn sentence(&self) -> String {
        sentence(&self.caller, &self.app_name)
    }

    /// What the grant would allow, a line each.
    pub fn allows(&self) -> Vec<&'static str> {
        super_voice_shared::consent::permissions_for_scopes(&self.scopes)
    }
}

/// The value of the request variable `name` (one of [`contract`]'s), under
/// Super Voice's prefix.
pub fn request_var(name: &str) -> Result<String, std::env::VarError> {
    std::env::var(SUPER_VOICE.env(name))
}

/// Which kind of caller the daemon is asking about.
///
/// `SUPER_VOICE_AUTH_WEB_ORIGIN` wins when present because the daemon sets
/// exactly one of the two — see its `ask_user_for_consent`. Reading it first
/// means a stale `SUPER_VOICE_AUTH_EXE_PATH` inherited from the environment can
/// never turn a website into an executable in the sentence the user reads.
fn read_caller() -> Caller {
    if let Ok(origin) = request_var(contract::WEB_ORIGIN)
        && !origin.is_empty()
    {
        return Caller::Web { origin };
    }
    Caller::Native {
        exe_path: request_var(contract::EXE_PATH).unwrap_or_else(|_| "<unknown path>".to_string()),
        flatpak_app_id: request_var(contract::FLATPAK_APP_ID)
            .ok()
            .filter(|id| !id.is_empty()),
    }
}

/// A program that runs other people's code inside its own process: GNOME
/// Shell runs every extension in `gnome-shell`. The daemon knows a caller by
/// its executable, so for one of these it knows the host and nothing more:
/// any of the code it runs may be asking, under any name. The dialog names
/// the host, which it can vouch for, and not the name in the request.
#[cfg(target_os = "linux")]
struct Host {
    /// The executable's file name.
    binary: &'static str,
    /// What the user knows it as.
    name: &'static str,
}

#[cfg(target_os = "linux")]
const HOSTS: &[Host] = &[Host {
    binary: "gnome-shell",
    name: "GNOME Shell",
}];

impl Caller {
    /// The host this caller is, when it is one. A sandboxed caller never is:
    /// its path names a file inside its sandbox.
    #[cfg(target_os = "linux")]
    fn host(&self) -> Option<&'static Host> {
        let Caller::Native {
            exe_path,
            flatpak_app_id: None,
        } = self
        else {
            return None;
        };
        // The kernel marks a binary replaced since it started, as after an
        // upgrade, with ` (deleted)`.
        let path = exe_path.strip_suffix(" (deleted)").unwrap_or(exe_path);
        let name = std::path::Path::new(path).file_name()?.to_str()?;
        HOSTS.iter().find(|host| host.binary == name)
    }

    /// The verified identity, on its own line under the sentence. Only a
    /// native caller has one: for a web caller the sentence already *is* the
    /// verified identity, and repeating the origin underneath would read as
    /// a second, corroborating fact when there is only one.
    pub fn identity_line(&self) -> Option<String> {
        let Caller::Native {
            exe_path,
            flatpak_app_id,
        } = self
        else {
            return None;
        };
        Some(match flatpak_app_id {
            // Name the app the user installed. Its executable path lives
            // inside its sandbox, so it identifies nothing here.
            Some(id) => format!("Flatpak app:  {id}"),
            None => format!("Executable:  {exe_path}"),
        })
    }
}

/// The sentence naming who asks. A host is named for what it is, never by
/// the name in the request, which anything it runs could send.
///
/// A native caller is named by `app_name`, with its verified path on the
/// line below — the name is self-reported, and the path is what the user is
/// really approving.
///
/// A web caller is named by its origin, and `app_name` is not shown at all.
/// The origin is the only thing about a web caller that anything vouches
/// for, and it is also what the user recognises: browsers say "example.com
/// wants to use your microphone" for the same reason. Since a page could
/// otherwise put a string of its own choosing in front of the user, leaving
/// `app_name` out is also what stops a site from labelling itself something
/// it is not.
#[cfg(target_os = "linux")]
pub fn sentence(caller: &Caller, app_name: &str) -> String {
    if let Some(host) = caller.host() {
        return format!("{} wants access to Super Voice.", host.name);
    }
    match caller {
        Caller::Native { .. } => {
            let name = if app_name.is_empty() {
                "An application"
            } else {
                app_name
            };
            format!("{name} wants access to Super Voice.")
        }
        Caller::Web { origin } => format!("{origin} wants access to Super Voice."),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Caller, sentence};

    fn native(exe_path: &str) -> Caller {
        Caller::Native {
            exe_path: exe_path.into(),
            flatpak_app_id: None,
        }
    }

    /// GNOME Shell runs every extension in one process, so the daemon can't
    /// tell which asks, or vouch for the name it gives. The dialog names
    /// GNOME Shell, which it can vouch for.
    #[test]
    fn a_gnome_shell_caller_is_named_gnome_shell() {
        for exe in ["/usr/bin/gnome-shell", "/usr/bin/gnome-shell (deleted)"] {
            assert_eq!(
                sentence(&native(exe), "Super Voice for GNOME"),
                "GNOME Shell wants access to Super Voice."
            );
        }
    }

    /// Every other program is named as before: by the name it gives, with
    /// its executable under it.
    #[test]
    fn other_callers_keep_their_wording() {
        for exe in [
            "/usr/local/bin/super-voice-app",
            "/opt/gnome-shell-tools/helper",
            r"C:\Users\ana\AppData\Local\Programs\Notes\notes.exe",
        ] {
            let caller = native(exe);
            assert_eq!(
                sentence(&caller, "Notes"),
                "Notes wants access to Super Voice."
            );
            assert_eq!(
                caller.identity_line().as_deref(),
                Some(format!("Executable:  {exe}").as_str())
            );
        }
        // A flatpak's path is inside its sandbox, so it names no host.
        let sandboxed = Caller::Native {
            exe_path: "/app/bin/gnome-shell".into(),
            flatpak_app_id: Some("org.example.Shell".into()),
        };
        assert_eq!(
            sentence(&sandboxed, "Shell"),
            "Shell wants access to Super Voice."
        );
        assert_eq!(
            sandboxed.identity_line().as_deref(),
            Some("Flatpak app:  org.example.Shell")
        );
        let web = Caller::Web {
            origin: "https://example.com".into(),
        };
        assert_eq!(
            sentence(&web, "ignored"),
            "https://example.com wants access to Super Voice."
        );
        assert_eq!(web.identity_line(), None);
    }
}
