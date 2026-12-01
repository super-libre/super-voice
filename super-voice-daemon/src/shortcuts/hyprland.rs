// SPDX-License-Identifier: GPL-3.0-only
//! Hyprland: which keys it binds, reloading its config, and which config it
//! loads.
//!
//! Hyprland's portal binds no keys to the global shortcuts it registers, so
//! the daemon binds them in Hyprland's config, as it writes COSMIC's
//! ([`super_voice_shared::hyprland_shortcuts`]). It asks Hyprland, on its IPC
//! socket, which keys are bound, so it never takes keys another bind holds,
//! and has it reload the config it changed. A bind's keys are read from
//! there too, so the list shows them, changed or not.
//!
//! The socket is the one `hyprctl` talks to:
//! `$XDG_RUNTIME_DIR/hypr/<instance>/.socket.sock`, where a request is one
//! line, `j/binds` for the binds as JSON, and the answer is all Hyprland
//! writes before it closes the connection.

use serde::Deserialize;
use std::path::PathBuf;
use super_voice_shared::hyprland_shortcuts::{Config, Format, Keys};
use super_voice_shared::models::shortcuts::ShortcutId;

/// One of Hyprland's binds, as `j/binds` lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Bind {
    /// The modifiers: Shift 1, Ctrl 4, Alt 8, Super 64.
    pub modmask: u32,
    /// The key's keysym name, such as `space`; empty for a bind by keycode.
    pub key: String,
    pub keycode: u32,
    /// The submap it is in; empty for the one Hyprland starts in.
    pub submap: String,
    pub mouse: bool,
    /// `global` for a bind in `hyprland.conf`. A Lua bind is
    /// `HL.Dispatcher(global)`, its `arg` a number, not the shortcut's name.
    pub dispatcher: String,
    pub arg: String,
    pub description: String,
}

/// Hyprland's modifier bits, and how people write each.
const MODIFIERS: [(u32, &str); 4] = [(64, "Super"), (4, "Ctrl"), (8, "Alt"), (1, "Shift")];

/// The keycode of the space bar, for a bind written `code:65`.
const SPACE_KEYCODE: u32 = 65;

impl Bind {
    /// The global shortcut it runs, when Hyprland says: a Lua bind Super
    /// Voice wrote is described by its name, and a `hyprland.conf` one has it
    /// as its argument.
    fn global(&self) -> Option<&str> {
        if self.description.contains(':') {
            Some(&self.description)
        } else if self.dispatcher == "global" {
            Some(&self.arg)
        } else {
            None
        }
    }

    /// Whether it runs shortcut `id`'s global shortcut, under any app id.
    fn is_for(&self, id: ShortcutId) -> bool {
        self.global()
            .and_then(|global| global.rsplit_once(':'))
            .and_then(|(_, name)| name.parse::<ShortcutId>().ok())
            == Some(id)
    }

    /// Whether it runs a global shortcut and Hyprland does not say which: a
    /// Lua bind with no description, as a user writes one by hand.
    fn runs_unnamed_global(&self) -> bool {
        self.dispatcher.ends_with("(global)") && self.description.is_empty()
    }

    /// Whether it is on `keys`, in the submap Hyprland starts in.
    fn is_on(&self, keys: &Keys) -> bool {
        let modmask = keys
            .modifiers
            .iter()
            .filter_map(|m| {
                MODIFIERS
                    .iter()
                    .find(|(_, name)| name.eq_ignore_ascii_case(m))
            })
            .fold(0, |mask, (bit, _)| mask | bit);
        let key = if self.key.is_empty() {
            keys.key == "space" && self.keycode == SPACE_KEYCODE
        } else {
            self.key.eq_ignore_ascii_case(&keys.key)
        };
        !self.mouse && self.submap.is_empty() && self.modmask == modmask && key
    }

    /// Its keys as people write them: `Super+Shift+Space`.
    #[must_use]
    pub fn keys(&self) -> String {
        let mut key = if self.key.is_empty() {
            format!("code:{}", self.keycode)
        } else {
            self.key.clone()
        };
        if let Some(first) = key.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        MODIFIERS
            .iter()
            .filter(|(bit, _)| self.modmask & bit != 0)
            .map(|(_, name)| (*name).to_string())
            .chain([key])
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// The bind that runs shortcut `id`, whose global shortcut is `global`:
/// one Super Voice wrote, or one the user wrote by hand in Lua, which
/// Hyprland does not name, on the shortcut's own keys. When the daemon does
/// not know `global`, one for `id` under any app id.
#[must_use]
pub fn bind_for<'a>(binds: &'a [Bind], id: ShortcutId, global: Option<&str>) -> Option<&'a Bind> {
    let keys = own_keys(id);
    let named = match global {
        Some(global) => binds.iter().find(|b| b.global() == Some(global)),
        None => binds.iter().find(|b| b.is_for(id)),
    };
    named.or_else(|| {
        binds
            .iter()
            .find(|b| b.runs_unnamed_global() && b.is_on(&keys))
    })
}

/// Whether a bind for something else than shortcut `id` holds its own keys.
/// One for `id` under an app id of before is Super Voice's own, which adding
/// points at the new one.
#[must_use]
pub fn taken(binds: &[Bind], id: ShortcutId) -> bool {
    let keys = own_keys(id);
    binds
        .iter()
        .any(|b| b.is_on(&keys) && !b.is_for(id) && !b.runs_unnamed_global())
}

/// What the list reads from Hyprland.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Its binds, `None` when the daemon cannot reach it.
    pub binds: Option<Vec<Bind>>,
    /// The language of its config, for the line a user pastes.
    pub format: Format,
    /// Whether the daemon binds the keys in its config: it reaches Hyprland,
    /// and the config can be written.
    pub writable: bool,
}

impl View {
    /// The bind for shortcut `id`, whose global shortcut is `global`.
    #[must_use]
    pub fn bind(&self, global: Option<&str>, id: ShortcutId) -> Option<&Bind> {
        bind_for(self.binds.as_deref()?, id, global)
    }

    /// Whether another bind holds shortcut `id`'s own keys, where the daemon
    /// binds them: elsewhere the user picks the keys.
    #[must_use]
    pub fn taken(&self, id: ShortcutId) -> bool {
        self.writable && self.binds.as_deref().is_some_and(|binds| taken(binds, id))
    }
}

/// Shortcut `id`'s own keys.
#[must_use]
pub fn own_keys(id: ShortcutId) -> Keys {
    Keys::of(super::cosmic(id))
}

/// The config a running Hyprland loads, from its command line, its
/// environment, the folder it ran in, and the daemon's own config folder:
/// the one given with `-c`, or in `HYPRLAND_CONFIG`, or the one it finds
/// under `$XDG_CONFIG_HOME`.
#[must_use]
pub fn config_of(
    args: &[String],
    env: &[(String, String)],
    cwd: Option<PathBuf>,
    own_config_dir: Option<PathBuf>,
) -> Option<Config> {
    let var = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    let given = args
        .iter()
        .position(|a| a == "-c" || a == "--config")
        .and_then(|at| args.get(at + 1).cloned())
        .or_else(|| var("HYPRLAND_CONFIG"));
    if let Some(given) = given {
        let path = PathBuf::from(given);
        let path = match cwd {
            Some(cwd) if path.is_relative() => cwd.join(path),
            _ => path,
        };
        return Some(Config::at(path));
    }
    let config_dir = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".config")))
        .or(own_config_dir)?;
    Config::find(&config_dir)
}

#[cfg(target_os = "linux")]
pub use ipc::Hyprland;

#[cfg(target_os = "linux")]
mod ipc {
    use super::{Bind, config_of};
    use anyhow::{Context as _, Result, bail};
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use super_voice_shared::hyprland_shortcuts::Config;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    /// How long Hyprland has to answer.
    const TIMEOUT: Duration = Duration::from_secs(3);

    /// A running Hyprland: its socket, and its process.
    #[derive(Debug, Clone)]
    pub struct Hyprland {
        socket: PathBuf,
        pid: Option<u32>,
    }

    impl Hyprland {
        /// The Hyprland the daemon runs in: the one
        /// `HYPRLAND_INSTANCE_SIGNATURE` names, or the newest one running
        /// under `$XDG_RUNTIME_DIR/hypr`. A daemon started by systemd may not
        /// have the variable. `None` when none runs.
        #[must_use]
        pub fn find() -> Option<Self> {
            let dir = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .or_else(dirs::runtime_dir)?
                .join("hypr");
            if let Some(signature) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")
                && let Some(found) = Self::at(&dir.join(signature))
            {
                return Some(found);
            }
            std::fs::read_dir(&dir)
                .ok()?
                .flatten()
                .filter_map(|entry| {
                    let started = started(&entry.file_name().to_string_lossy())?;
                    Some((started, Self::at(&entry.path())?))
                })
                .filter(|(_, found)| found.pid.is_some())
                .max_by_key(|(started, _)| *started)
                .map(|(_, found)| found)
        }

        /// The instance in `dir`, with its process when it runs: the first
        /// line of its lock file.
        fn at(dir: &Path) -> Option<Self> {
            let socket = dir.join(".socket.sock");
            if !socket.exists() {
                return None;
            }
            let pid = std::fs::read_to_string(dir.join("hyprland.lock"))
                .ok()
                .and_then(|lock| lock.lines().next()?.trim().parse::<u32>().ok())
                .filter(|pid| Path::new(&format!("/proc/{pid}")).exists());
            Some(Self { socket, pid })
        }

        /// Send `request` and answer what Hyprland writes back.
        async fn request(&self, request: &str) -> Result<String> {
            let ask = async {
                let mut stream = tokio::net::UnixStream::connect(&self.socket).await?;
                stream.write_all(request.as_bytes()).await?;
                let mut answer = String::new();
                stream.read_to_string(&mut answer).await?;
                anyhow::Ok(answer)
            };
            tokio::time::timeout(TIMEOUT, ask)
                .await
                .context("Hyprland did not answer")?
                .with_context(|| format!("asking Hyprland at {}", self.socket.display()))
        }

        /// Every bind Hyprland has now.
        ///
        /// # Errors
        ///
        /// When Hyprland cannot be asked, or answers what is not its list.
        pub async fn binds(&self) -> Result<Vec<Bind>> {
            let answer = self.request("j/binds").await?;
            serde_json::from_str(&answer).with_context(|| format!("Hyprland's binds: {answer}"))
        }

        /// Have Hyprland read its config again.
        ///
        /// # Errors
        ///
        /// When Hyprland cannot be asked, or does not answer `ok`.
        pub async fn reload(&self) -> Result<()> {
            let answer = self.request("/reload").await?;
            if answer.trim() != "ok" {
                bail!("Hyprland did not reload: {answer}");
            }
            Ok(())
        }

        /// The config this Hyprland loads ([`config_of`]), read from its
        /// process. `None` when there is none the daemon can find.
        #[must_use]
        pub fn config(&self) -> Option<Config> {
            let proc = self.pid.map(|pid| PathBuf::from(format!("/proc/{pid}")));
            let read = |name: &str| {
                proc.as_ref()
                    .and_then(|proc| std::fs::read(proc.join(name)).ok())
                    .unwrap_or_default()
            };
            let split = |bytes: Vec<u8>| -> Vec<String> {
                bytes
                    .split(|b| *b == 0)
                    .filter(|part| !part.is_empty())
                    .map(|part| String::from_utf8_lossy(part).into_owned())
                    .collect()
            };
            let args = split(read("cmdline"));
            let env: Vec<(String, String)> = split(read("environ"))
                .into_iter()
                .filter_map(|pair| {
                    let (k, v) = pair.split_once('=')?;
                    Some((k.to_string(), v.to_string()))
                })
                .collect();
            let cwd = proc
                .as_ref()
                .and_then(|proc| std::fs::read_link(proc.join("cwd")).ok());
            config_of(&args, &env, cwd, dirs::config_dir())
        }
    }

    /// When an instance started, from its folder's name,
    /// `<commit>_<seconds>_<random>`.
    fn started(name: &str) -> Option<u64> {
        name.split('_').nth(1)?.parse().ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn an_instance_is_dated_by_its_folder() {
            assert_eq!(
                started("11cbc6c577b84ffb1edf4df3fc5b6128c3ae6947_1796111132_1900807177"),
                Some(1_796_111_132)
            );
            assert_eq!(started("notes"), None);
        }

        /// A fake Hyprland on a socket of the test's own answers `j/binds`
        /// and `/reload` as Hyprland does.
        #[tokio::test]
        async fn hyprland_is_asked_on_its_socket() {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join(".socket.sock");
            let listener = tokio::net::UnixListener::bind(&socket).unwrap();
            let asked = tokio::spawn(async move {
                let mut requests = Vec::new();
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut buf = vec![0; 64];
                    let n = stream.read(&mut buf).await.unwrap();
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let answer = if request == "j/binds" {
                        r#"[{"modmask": 64, "key": "space", "keycode": 0, "submap": "", "mouse": false, "dispatcher": "HL.Dispatcher(global)", "arg": "9", "description": "super-voice-app:dictate", "has_description": true}]"#
                    } else {
                        "ok"
                    };
                    stream.write_all(answer.as_bytes()).await.unwrap();
                    requests.push(request);
                }
                requests
            });
            let hyprland = Hyprland { socket, pid: None };
            let binds = hyprland.binds().await.unwrap();
            assert_eq!(binds[0].keys(), "Super+Space");
            assert_eq!(binds[0].description, "super-voice-app:dictate");
            hyprland.reload().await.unwrap();
            assert_eq!(asked.await.unwrap(), ["j/binds", "/reload"]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DICTATE: &str = "super-voice-app:dictate";

    fn bind(modmask: u32, key: &str, dispatcher: &str, arg: &str, description: &str) -> Bind {
        Bind {
            modmask,
            key: key.to_string(),
            dispatcher: dispatcher.to_string(),
            arg: arg.to_string(),
            description: description.to_string(),
            ..Bind::default()
        }
    }

    #[test]
    fn keys_are_written_as_people_write_them() {
        assert_eq!(bind(65, "space", "", "", "").keys(), "Super+Shift+Space");
        assert_eq!(bind(76, "d", "", "", "").keys(), "Super+Ctrl+Alt+D");
        let by_code = Bind {
            modmask: 64,
            keycode: 65,
            ..Bind::default()
        };
        assert_eq!(by_code.keys(), "Super+Code:65");
        assert!(by_code.is_on(&own_keys(ShortcutId::Dictate)));
    }

    #[test]
    fn a_bind_super_voice_wrote_is_found_by_its_description() {
        let binds = [
            bind(64, "Q", "HL.Dispatcher(exec_cmd)", "3", ""),
            bind(64, "space", "HL.Dispatcher(global)", "9", DICTATE),
        ];
        let id = ShortcutId::Dictate;
        assert_eq!(bind_for(&binds, id, Some(DICTATE)), Some(&binds[1]));
        assert_eq!(bind_for(&binds, id, None), Some(&binds[1]));
        assert!(!taken(&binds, id));
        // Under another app id it runs nothing of this daemon's, but its
        // keys are Super Voice's own, which adding points at the new id.
        assert_eq!(bind_for(&binds, id, Some("rio:dictate")), None);
        let others = [bind(
            64,
            "space",
            "HL.Dispatcher(global)",
            "9",
            "app:launcher",
        )];
        assert!(taken(&others, id), "another app's global shortcut");
    }

    #[test]
    fn a_conf_bind_is_found_by_its_argument() {
        let binds = [bind(64, "D", "global", DICTATE, "")];
        assert!(bind_for(&binds, ShortcutId::Dictate, Some(DICTATE)).is_some());
        assert!(bind_for(&binds, ShortcutId::ReadAloud, None).is_none());
    }

    #[test]
    fn another_bind_on_its_keys_takes_them() {
        let binds = [bind(64, "SPACE", "HL.Dispatcher(exec_cmd)", "3", "")];
        assert!(taken(&binds, ShortcutId::Dictate));
        assert!(
            !taken(&binds, ShortcutId::ReadAloud),
            "Super+Shift+Space is free"
        );
        // One in another submap, or of the mouse, does not.
        let elsewhere = [
            Bind {
                submap: "resize".to_string(),
                ..binds[0].clone()
            },
            Bind {
                mouse: true,
                ..binds[0].clone()
            },
        ];
        assert!(!taken(&elsewhere, ShortcutId::Dictate));
    }

    #[test]
    fn a_global_bound_by_hand_on_its_keys_is_taken_as_its_own() {
        let binds = [bind(64, "space", "HL.Dispatcher(global)", "6", "")];
        assert_eq!(
            bind_for(&binds, ShortcutId::Dictate, Some(DICTATE)),
            Some(&binds[0])
        );
        assert!(!taken(&binds, ShortcutId::Dictate));
        assert_eq!(bind_for(&binds, ShortcutId::ReadAloud, Some(DICTATE)), None);
    }

    #[test]
    fn the_config_is_the_one_hyprland_was_given_or_finds() {
        let home = tempfile::tempdir().unwrap();
        let hypr = home.path().join("cfg/hypr");
        std::fs::create_dir_all(&hypr).unwrap();
        std::fs::write(hypr.join("hyprland.lua"), "").unwrap();
        let env = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        let args = |a: &[&str]| -> Vec<String> { a.iter().map(|s| (*s).to_string()).collect() };

        let given = config_of(
            &args(&["Hyprland", "-c", "my.lua"]),
            &[],
            Some(PathBuf::from("/work")),
            None,
        )
        .unwrap();
        assert_eq!(given.main(), Path::new("/work/my.lua"));
        let from_env =
            config_of(&[], &env(&[("HYPRLAND_CONFIG", "/etc/h.conf")]), None, None).unwrap();
        assert_eq!(from_env.main(), Path::new("/etc/h.conf"));
        assert_eq!(from_env.format(), Format::Conf);
        let xdg = home.path().join("cfg");
        let found = config_of(
            &args(&["Hyprland"]),
            &env(&[("XDG_CONFIG_HOME", &xdg.display().to_string())]),
            None,
            None,
        )
        .unwrap();
        assert_eq!(found.main(), hypr.join("hyprland.lua"));
        assert_eq!(config_of(&[], &[], None, Some(xdg)), Some(found));
        assert_eq!(config_of(&[], &[], None, Some(home.path().into())), None);
    }

    use std::path::Path;
}
