// SPDX-License-Identifier: GPL-3.0-only
//! Super Voice's Hyprland keyboard shortcuts: the binds in a file of Super
//! Voice's own beside Hyprland's config, and the line in that config that
//! loads it.
//!
//! Hyprland's portal registers each shortcut as a global shortcut, and binds
//! no keys to it. The daemon binds them, as it writes COSMIC's shortcuts
//! ([`crate::cosmic_shortcuts`]): `super-voice.lua`, beside `hyprland.lua`,
//! holds one bind per shortcut, to its global shortcut, and `hyprland.lua`
//! loads it, with a line the daemon adds once.
//!
//! Hyprland 0.55 and later read `hyprland.lua`, and 0.57 reads nothing else:
//! with no `hyprland.lua` it writes a default one and loads that. 0.55 and
//! 0.56 read `hyprland.conf` when there is no `hyprland.lua`, and older ones
//! only it. There the file is `super-voice.conf`, loaded with `source`.
//!
//! Hyprland's own config is only ever added to, never rewritten, and is left
//! alone when it is a link (to a dotfiles repository or the Nix store),
//! cannot be written, or does not read as whole, so a line added at its end
//! might land inside a comment or after a `return`. Super Voice's own file
//! is rewritten line by line: a bind whose keys the user changed there keeps
//! them.

use crate::models::shortcuts::ShortcutId;
use std::fmt;
use std::path::{Path, PathBuf};

/// Which of Hyprland's config languages a file is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `hyprland.lua`: Hyprland 0.55 and later.
    Lua,
    /// `hyprland.conf`, in hyprlang: Hyprland before 0.57.
    Conf,
}

impl Format {
    /// The language of the config at `path`, by its extension: Lua for
    /// `.lua`, hyprlang for anything else, as Hyprland 0.55 and 0.56 read a
    /// config given with `-c`.
    #[must_use]
    pub fn of(path: &Path) -> Self {
        if path.extension().is_some_and(|ext| ext == "lua") {
            Self::Lua
        } else {
            Self::Conf
        }
    }

    /// Super Voice's own file, beside the config.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Lua => "super-voice.lua",
            Self::Conf => "super-voice.conf",
        }
    }
}

/// Why the daemon leaves Hyprland's config alone, and the user binds the
/// keys there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfit {
    /// Hyprland has no config the daemon can find.
    Missing,
    /// The config, its folder, or Super Voice's file is a link: to a
    /// dotfiles repository or the Nix store, which own it.
    Link(PathBuf),
    /// It cannot be written.
    ReadOnly(PathBuf),
    /// It does not read as whole, so a line added at its end might not run.
    Unsafe(&'static str),
    /// Reading or writing it failed.
    Io(String),
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "Hyprland has no config Super Voice can find"),
            Self::Link(path) => write!(f, "{} is a link", path.display()),
            Self::ReadOnly(path) => write!(f, "{} cannot be written", path.display()),
            Self::Unsafe(why) => write!(f, "the config {why}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<std::io::Error> for Unfit {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// What a change wrote, so it can be put back: each file as it was before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Undo {
    main: Before,
    ours: Before,
}

/// One file before a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Before {
    /// The change left it alone.
    #[default]
    Unchanged,
    /// It did not exist.
    Absent,
    /// Its text.
    Was(String),
}

/// Hyprland's config: the file it loads, and its language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    main: PathBuf,
    format: Format,
}

impl Config {
    /// The config at `main`, its language by its extension.
    #[must_use]
    pub fn at(main: PathBuf) -> Self {
        let format = Format::of(&main);
        Self { main, format }
    }

    /// The config Hyprland loads from `config_dir` (`$XDG_CONFIG_HOME`):
    /// `hypr/hyprland.lua`, or when there is none `hypr/hyprland.conf`.
    /// `None` when there is neither.
    #[must_use]
    pub fn find(config_dir: &Path) -> Option<Self> {
        let dir = config_dir.join("hypr");
        ["hyprland.lua", "hyprland.conf"]
            .into_iter()
            .map(|name| dir.join(name))
            .find(|path| path.symlink_metadata().is_ok())
            .map(Self::at)
    }

    /// The file Hyprland loads.
    #[must_use]
    pub fn main(&self) -> &Path {
        &self.main
    }

    #[must_use]
    pub fn format(&self) -> Format {
        self.format
    }

    /// Super Voice's own file, beside it.
    #[must_use]
    pub fn ours(&self) -> PathBuf {
        self.main.with_file_name(self.format.file_name())
    }

    /// Where the config is copied the first time Super Voice changes it.
    #[must_use]
    pub fn backup(&self) -> PathBuf {
        let mut name = self.main.file_name().unwrap_or_default().to_os_string();
        name.push(".before-super-voice");
        self.main.with_file_name(name)
    }

    /// The text of Super Voice's file, empty when there is none.
    #[must_use]
    pub fn read_ours(&self) -> String {
        std::fs::read_to_string(self.ours()).unwrap_or_default()
    }

    /// Whether the daemon can bind the shortcuts here. Once the config loads
    /// Super Voice's file, only that file is written; before, the config
    /// gets one line too.
    ///
    /// # Errors
    ///
    /// Why it cannot: see [`Unfit`].
    pub fn check(&self) -> Result<(), Unfit> {
        let main_text = self.read_main()?;
        let ours = self.ours();
        if let Some(dir) = self.main.parent()
            && is_link(dir)
        {
            return Err(Unfit::Link(dir.to_path_buf()));
        }
        if is_link(&ours) {
            return Err(Unfit::Link(ours));
        }
        if ours.exists() {
            if !writable(&ours) {
                return Err(Unfit::ReadOnly(ours));
            }
        } else if let Some(dir) = self.main.parent()
            && !writable(dir)
        {
            return Err(Unfit::ReadOnly(dir.to_path_buf()));
        }
        if includes(&main_text, self.format) {
            return Ok(());
        }
        if !writable(&self.main) {
            return Err(Unfit::ReadOnly(self.main.clone()));
        }
        whole(&main_text, self.format).map_err(Unfit::Unsafe)
    }

    /// The config's text, refused when it is a link or missing.
    fn read_main(&self) -> Result<String, Unfit> {
        match self.main.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Unfit::Missing),
            Err(e) => return Err(e.into()),
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(Unfit::Link(self.main.clone()));
            }
            Ok(_) => {}
        }
        Ok(std::fs::read_to_string(&self.main)?)
    }

    /// Bind shortcut `id`, on `keys`, to the global shortcut `global` in
    /// Super Voice's file, and have the config load that file. A bind for
    /// `id` there already keeps its keys and is pointed at `global`. Answers
    /// how to put back what was written, or `None` when nothing changed.
    ///
    /// # Errors
    ///
    /// Why it could not: see [`Unfit`]. Nothing is written then.
    pub fn add(&self, id: ShortcutId, keys: &Keys, global: &str) -> Result<Option<Undo>, Unfit> {
        self.check()?;
        let main_text = self.read_main()?;
        let ours_before = std::fs::read_to_string(self.ours()).ok();
        let ours_text = with_bind(
            ours_before.as_deref().unwrap_or_default(),
            self.format,
            id,
            &bind_line(self.format, keys, global),
            global,
        );
        let main_after = with_include(&main_text, self.format, &self.ours());
        if ours_text.is_none() && main_after.is_none() {
            return Ok(None);
        }
        let mut undo = Undo::default();
        if let Some(text) = ours_text {
            write_file(&self.ours(), &text)?;
            undo.ours = ours_before.map_or(Before::Absent, Before::Was);
        }
        if let Some(text) = main_after {
            let backup = self.backup();
            if backup.symlink_metadata().is_err()
                && let Err(e) = std::fs::copy(&self.main, &backup)
            {
                let _ = self.undo(&undo);
                return Err(e.into());
            }
            if let Err(e) = write_file(&self.main, &text) {
                let _ = self.undo(&undo);
                return Err(e);
            }
            undo.main = Before::Was(main_text);
        }
        Ok(Some(undo))
    }

    /// Point shortcut `id`'s bind in Super Voice's file at `global`, keeping
    /// its keys. Answers how to put it back, or `None` when there is no bind
    /// for `id`, or it points there already.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn retarget(&self, id: ShortcutId, global: &str) -> Result<Option<Undo>, Unfit> {
        let before = self.read_ours();
        if !binds(&before, self.format).iter().any(|(i, _)| *i == id) {
            return Ok(None);
        }
        let Some(text) = with_bind(&before, self.format, id, "", global) else {
            return Ok(None);
        };
        self.check()?;
        write_file(&self.ours(), &text)?;
        Ok(Some(Undo {
            main: Before::Unchanged,
            ours: Before::Was(before),
        }))
    }

    /// Take shortcut `id`'s bind out of Super Voice's file. The config keeps
    /// loading the file, which may be left with no bind. Answers whether
    /// there was one.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn remove(&self, id: ShortcutId) -> Result<bool, Unfit> {
        let ours = self.ours();
        if is_link(&ours) {
            return Err(Unfit::Link(ours));
        }
        let Some(text) = without_bind(&self.read_ours(), self.format, id) else {
            return Ok(false);
        };
        write_file(&ours, &text)?;
        Ok(true)
    }

    /// Put back what a change wrote.
    ///
    /// # Errors
    ///
    /// When a file cannot be written back.
    pub fn undo(&self, undo: &Undo) -> Result<(), Unfit> {
        for (path, before) in [(self.main.clone(), &undo.main), (self.ours(), &undo.ours)] {
            match before {
                Before::Was(text) => write_file(&path, text)?,
                Before::Absent => std::fs::remove_file(&path)?,
                Before::Unchanged => {}
            }
        }
        Ok(())
    }
}

/// Whether `path` is a symbolic link.
fn is_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Whether the daemon may write `path`, asked without opening it: Hyprland
/// reloads its config each time a file of it that was opened for writing is
/// closed.
#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a NUL-terminated string that lives across the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| !meta.permissions().readonly())
}

/// Write `text` to `path` whole: to a file beside it, renamed over it, so
/// Hyprland never reads it half written. An existing file keeps its
/// permissions.
fn write_file(path: &Path, text: &str) -> Result<(), Unfit> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".super-voice-new");
    let new = path.with_file_name(name);
    std::fs::write(&new, text)?;
    if let Ok(meta) = path.metadata() {
        std::fs::set_permissions(&new, meta.permissions())?;
    }
    std::fs::rename(&new, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })?;
    Ok(())
}

/// A shortcut's keys: its modifiers, as Hyprland names them, and the key, as
/// an XKB keysym name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    pub modifiers: Vec<String>,
    pub key: String,
}

impl Keys {
    /// The keys of COSMIC's `shortcut`, which are each shortcut's own.
    #[must_use]
    pub fn of(shortcut: &crate::cosmic_shortcuts::Shortcut) -> Self {
        Self {
            modifiers: shortcut
                .modifiers
                .iter()
                .map(|m| m.to_ascii_uppercase())
                .collect(),
            key: shortcut.key.to_string(),
        }
    }
}

/// The line that binds `keys` to the global shortcut `global` in `format`.
/// A Lua bind is described by the global shortcut's name: Hyprland lists a
/// Lua bind's description, but not which global shortcut it runs.
#[must_use]
pub fn bind_line(format: Format, keys: &Keys, global: &str) -> String {
    match format {
        Format::Lua => {
            let keys = keys
                .modifiers
                .iter()
                .map(String::as_str)
                .chain([keys.key.as_str()])
                .collect::<Vec<_>>()
                .join(" + ");
            format!(
                "hl.bind(\"{keys}\", hl.dsp.global(\"{global}\"), {{ description = \"{global}\" }})"
            )
        }
        Format::Conf => format!(
            "bind = {}, {}, global, {global}",
            keys.modifiers.join(" "),
            keys.key
        ),
    }
}

/// The global shortcut a line of Super Voice's file binds, if it binds one.
fn global_in(line: &str, format: Format) -> Option<&str> {
    match format {
        Format::Lua => {
            let code = line.split("--").next().unwrap_or_default();
            let rest = code.split_once("hl.dsp.global(")?.1.trim_start();
            let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            rest[1..].split(quote).next()
        }
        Format::Conf => {
            let code = line.split('#').next().unwrap_or_default();
            let (keyword, value) = code.split_once('=')?;
            if !keyword.trim().starts_with("bind") {
                return None;
            }
            let fields: Vec<&str> = value.split(',').map(str::trim).collect();
            let at = fields.iter().position(|f| *f == "global")?;
            fields.get(at + 1).copied().filter(|g| !g.is_empty())
        }
    }
}

/// The shortcut a global shortcut's name is, under any app id:
/// `super-voice-app:dictate` is Dictate.
fn shortcut_named(global: &str) -> Option<ShortcutId> {
    let (_, id) = global.rsplit_once(':')?;
    id.parse().ok()
}

/// Each bind in Super Voice's file `text`: its shortcut, and the global
/// shortcut it runs.
#[must_use]
pub fn binds(text: &str, format: Format) -> Vec<(ShortcutId, String)> {
    text.lines()
        .filter_map(|line| {
            let global = global_in(line, format)?;
            Some((shortcut_named(global)?, global.to_string()))
        })
        .collect()
}

/// What starts Super Voice's file, in `format`.
fn header(format: Format) -> &'static str {
    match format {
        Format::Lua => {
            "-- Super Voice's keyboard shortcuts. Hyprland loads this file from\n\
             -- hyprland.lua. Super Voice adds and removes the binds here, from its\n\
             -- Shortcuts page; a bind whose keys you change here keeps them.\n"
        }
        Format::Conf => {
            "# Super Voice's keyboard shortcuts. Hyprland loads this file from\n\
             # hyprland.conf. Super Voice adds and removes the binds here, from its\n\
             # Shortcuts page; a bind whose keys you change here keeps them.\n"
        }
    }
}

/// Super Voice's file `text` with shortcut `id` bound to `global`: `line`
/// added, or a bind for `id` there pointed at `global`, keeping its keys.
/// `None` when it binds `id` to `global` already.
#[must_use]
pub fn with_bind(
    text: &str,
    format: Format,
    id: ShortcutId,
    line: &str,
    global: &str,
) -> Option<String> {
    let mut found = false;
    let mut changed = false;
    let mut out = String::new();
    for l in text.lines() {
        match global_in(l, format) {
            Some(old) if shortcut_named(old) == Some(id) => {
                found = true;
                if old == global {
                    out.push_str(l);
                } else {
                    changed = true;
                    out.push_str(&l.replace(old, global));
                }
            }
            _ => out.push_str(l),
        }
        out.push('\n');
    }
    if found {
        return changed.then_some(out);
    }
    if text.trim().is_empty() {
        out = header(format).to_string();
    }
    out.push_str(line);
    out.push('\n');
    Some(out)
}

/// Super Voice's file `text` with shortcut `id`'s binds taken out, or `None`
/// when it has none.
#[must_use]
pub fn without_bind(text: &str, format: Format, id: ShortcutId) -> Option<String> {
    let mut found = false;
    let mut out = String::new();
    for line in text.lines() {
        if global_in(line, format).and_then(shortcut_named) == Some(id) {
            found = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    found.then_some(out)
}

/// The lines that load Super Voice's file `ours` from the config. In Lua
/// through `pcall`, so a config whose `super-voice.lua` was deleted still
/// loads; `require` finds it beside `hyprland.lua`.
#[must_use]
pub fn include_lines(format: Format, ours: &Path) -> String {
    match format {
        Format::Lua => "-- Added by Super Voice: its keyboard shortcuts, in super-voice.lua.\n\
                        pcall(require, \"super-voice\")\n"
            .to_string(),
        Format::Conf => format!(
            "# Added by Super Voice: its keyboard shortcuts.\nsource = {}\n",
            ours.display()
        ),
    }
}

/// Whether the config `text` loads Super Voice's file already.
#[must_use]
pub fn includes(text: &str, format: Format) -> bool {
    text.lines().any(|line| match format {
        Format::Lua => {
            let code = line.split("--").next().unwrap_or_default();
            code.contains("require")
                && (code.contains("\"super-voice\"") || code.contains("'super-voice'"))
        }
        Format::Conf => {
            let code = line.split('#').next().unwrap_or_default();
            code.split_once('=').is_some_and(|(keyword, path)| {
                keyword.trim() == "source"
                    && Path::new(path.trim()).file_name()
                        == Some(std::ffi::OsStr::new(Format::Conf.file_name()))
            })
        }
    })
}

/// The config `text` with the lines that load `ours` added at its end, or
/// `None` when it loads it already.
#[must_use]
pub fn with_include(text: &str, format: Format, ours: &Path) -> Option<String> {
    if includes(text, format) {
        return None;
    }
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&include_lines(format, ours));
    Some(out)
}

/// Whether a line added at the end of the config `text` runs: it does not
/// end inside a string, a comment, a bracket or a block, and in Lua it has
/// no `return` outside a function, after which nothing may follow.
///
/// # Errors
///
/// What is wrong, to say why the config is left alone.
pub fn whole(text: &str, format: Format) -> Result<(), &'static str> {
    match format {
        Format::Lua => whole_lua(text),
        Format::Conf => whole_conf(text),
    }
}

/// [`whole`] for hyprlang: its `{ }` blocks close, outside `#` comments.
fn whole_conf(text: &str) -> Result<(), &'static str> {
    let mut depth = 0i64;
    for line in text.lines() {
        // `##` is a `#` that does not start a comment.
        let code = line.replace("##", "");
        let code = code.split('#').next().unwrap_or_default();
        for c in code.chars() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth < 0 {
                return Err("closes a block it never opened");
            }
        }
    }
    if depth == 0 {
        Ok(())
    } else {
        Err("ends inside a block")
    }
}

/// The level of the long bracket that starts at `rest`, `[[` (0), `[=[`
/// (1) and so on, or `None` when `rest` starts none.
fn long_bracket(rest: &str) -> Option<usize> {
    let after = rest.strip_prefix('[')?;
    let level = after.chars().take_while(|c| *c == '=').count();
    after[level..].starts_with('[').then_some(level)
}

/// [`whole`] for Lua: a small reader of its strings, comments, brackets and
/// blocks. A block opens with `function`, `do`, `if` or `repeat` and closes
/// with `end` or `until`: `while` and `for` open theirs with `do`, and
/// `then`, `elseif` and `else` open none.
fn whole_lua(text: &str) -> Result<(), &'static str> {
    let mut brackets = 0i64;
    let mut blocks = 0i64;
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let c = rest.chars().next().unwrap_or_default();
        if let Some(comment) = rest.strip_prefix("--") {
            if let Some(level) = long_bracket(comment) {
                let close = format!("]{}]", "=".repeat(level));
                let open = level + 2;
                let end = comment[open..]
                    .find(&close)
                    .ok_or("ends inside a comment")?;
                at += 2 + open + end + close.len();
            } else {
                at += rest.find('\n').unwrap_or(rest.len());
            }
            continue;
        }
        if let Some(level) = long_bracket(rest) {
            let close = format!("]{}]", "=".repeat(level));
            let body = level + 2;
            let end = rest[body..].find(&close).ok_or("ends inside a string")?;
            at += body + end + close.len();
            continue;
        }
        if c == '"' || c == '\'' {
            let mut escaped = false;
            let mut end = None;
            for (i, ch) in rest.char_indices().skip(1) {
                match ch {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '\n' => return Err("has a string that does not close"),
                    _ if ch == c => {
                        end = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            at += end.ok_or("ends inside a string")? + 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let len = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .unwrap_or(rest.len());
            match &rest[..len] {
                "function" | "do" | "if" | "repeat" => blocks += 1,
                "end" | "until" => blocks -= 1,
                "return" if blocks == 0 && brackets == 0 => {
                    return Err("returns, so nothing after it runs");
                }
                _ => {}
            }
            if blocks < 0 {
                return Err("closes a block it never opened");
            }
            at += len;
            continue;
        }
        match c {
            '(' | '[' | '{' => brackets += 1,
            ')' | ']' | '}' => brackets -= 1,
            _ => {}
        }
        if brackets < 0 {
            return Err("closes a bracket it never opened");
        }
        at += c.len_utf8();
    }
    if brackets != 0 {
        Err("ends inside a bracket")
    } else if blocks != 0 {
        Err("ends inside a block")
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cosmic_shortcuts::{DICTATE, READ_ALOUD};

    const DICTATE_GLOBAL: &str = "super-voice-app:dictate";
    const READ_GLOBAL: &str = "super-voice-app:read_aloud";

    /// A config as a user keeps one: settings, binds, a function, comments.
    const LUA_CONFIG: &str = r#"-- My config
local mainMod = "SUPER"
hl.config({ general = { gaps_in = 5 } })
hl.bind(mainMod .. " + Q", hl.dsp.exec_cmd("kitty"))
--[[ an old bind:
hl.bind("SUPER + space", hl.dsp.exec_cmd("rofi")) ]]
local function toggle()
  if hl then
    return true
  end
end
for i = 1, 9 do
  hl.bind(mainMod .. " + " .. i, hl.dsp.focus({ workspace = i }))
end
local s = [==[ a "long" string ]] with brackets ]==]
"#;

    const CONF_CONFIG: &str = "$mainMod = SUPER\n\
         general {\n    gaps_in = 5 # inner gaps { not a block\n}\n\
         bind = $mainMod, Q, exec, kitty\n\
         col.active_border = rgba(33ccffee) ## not a comment\n";

    fn config(dir: &Path, name: &str, text: &str) -> Config {
        let hypr = dir.join("hypr");
        std::fs::create_dir_all(&hypr).unwrap();
        std::fs::write(hypr.join(name), text).unwrap();
        Config::find(dir).expect("a config")
    }

    #[test]
    fn a_lua_bind_names_its_global_shortcut_twice() {
        assert_eq!(
            bind_line(Format::Lua, &Keys::of(&READ_ALOUD), READ_GLOBAL),
            r#"hl.bind("SUPER + SHIFT + space", hl.dsp.global("super-voice-app:read_aloud"), { description = "super-voice-app:read_aloud" })"#
        );
        assert_eq!(
            bind_line(Format::Conf, &Keys::of(&READ_ALOUD), READ_GLOBAL),
            "bind = SUPER SHIFT, space, global, super-voice-app:read_aloud"
        );
    }

    #[test]
    fn hyprland_lua_wins_over_hyprland_conf() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(Config::find(home.path()), None);
        let conf = config(home.path(), "hyprland.conf", CONF_CONFIG);
        assert_eq!(conf.format(), Format::Conf);
        assert_eq!(conf.ours().file_name().unwrap(), "super-voice.conf");
        let lua = config(home.path(), "hyprland.lua", LUA_CONFIG);
        assert_eq!(lua.format(), Format::Lua);
        assert_eq!(lua.ours(), home.path().join("hypr/super-voice.lua"));
    }

    #[test]
    fn a_users_config_reads_as_whole() {
        assert_eq!(whole(LUA_CONFIG, Format::Lua), Ok(()));
        assert_eq!(whole(CONF_CONFIG, Format::Conf), Ok(()));
        assert_eq!(whole("", Format::Lua), Ok(()));
        let shipped = Path::new("/usr/share/hypr/hyprland.lua");
        if let Ok(text) = std::fs::read_to_string(shipped) {
            assert_eq!(whole(&text, Format::Lua), Ok(()), "Hyprland's default");
        }
    }

    #[test]
    fn a_config_a_line_at_its_end_might_not_run_in_is_unsafe() {
        for (text, why) in [
            ("hl.config({\n", "ends inside a bracket"),
            ("--[[ open\n", "ends inside a comment"),
            ("local s = [[ open\n", "ends inside a string"),
            ("local s = \"open\n", "has a string that does not close"),
            ("if x then\n", "ends inside a block"),
            (
                "return { binds = {} }\n",
                "returns, so nothing after it runs",
            ),
            ("end\n", "closes a block it never opened"),
        ] {
            assert_eq!(whole(text, Format::Lua), Err(why), "{text:?}");
        }
        assert_eq!(
            whole("general {\n", Format::Conf),
            Err("ends inside a block")
        );
        assert_eq!(
            whole("}\n", Format::Conf),
            Err("closes a block it never opened")
        );
    }

    #[test]
    fn adding_binds_and_loads_the_file_once() {
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path(), "hyprland.lua", LUA_CONFIG);
        assert_eq!(config.check(), Ok(()));

        let undo = config
            .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
            .unwrap();
        assert!(undo.is_some());
        let main = std::fs::read_to_string(config.main()).unwrap();
        assert!(main.starts_with(LUA_CONFIG), "{main}");
        assert!(main.ends_with(
            "\n-- Added by Super Voice: its keyboard shortcuts, in super-voice.lua.\npcall(require, \"super-voice\")\n"
        ));
        assert_eq!(whole(&main, Format::Lua), Ok(()));
        assert_eq!(
            std::fs::read_to_string(config.backup()).unwrap(),
            LUA_CONFIG,
            "the config as it was"
        );
        assert_eq!(
            binds(&config.read_ours(), Format::Lua),
            [(ShortcutId::Dictate, DICTATE_GLOBAL.to_string())]
        );

        // The same again changes nothing.
        assert_eq!(
            config
                .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
                .unwrap(),
            None
        );
        // The other is added to the file; the config loads it once.
        config
            .add(ShortcutId::ReadAloud, &Keys::of(&READ_ALOUD), READ_GLOBAL)
            .unwrap();
        let main = std::fs::read_to_string(config.main()).unwrap();
        assert_eq!(main.matches("super-voice").count(), 2, "{main}");
        assert_eq!(
            binds(&config.read_ours(), Format::Lua).len(),
            2,
            "{}",
            config.read_ours()
        );
        assert_eq!(whole(&config.read_ours(), Format::Lua), Ok(()));
    }

    #[test]
    fn a_conf_config_sources_the_file() {
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path(), "hyprland.conf", CONF_CONFIG);
        config
            .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
            .unwrap();
        let main = std::fs::read_to_string(config.main()).unwrap();
        let source = format!("source = {}\n", config.ours().display());
        assert!(main.ends_with(&source), "{main}");
        assert!(includes(&main, Format::Conf));
        assert!(
            config
                .read_ours()
                .ends_with("bind = SUPER, space, global, super-voice-app:dictate\n")
        );
        assert_eq!(
            config
                .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
                .unwrap(),
            None
        );
        assert_eq!(std::fs::read_to_string(config.main()).unwrap(), main);
    }

    #[test]
    fn removing_takes_only_that_bind_out() {
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path(), "hyprland.lua", LUA_CONFIG);
        config
            .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
            .unwrap();
        config
            .add(ShortcutId::ReadAloud, &Keys::of(&READ_ALOUD), READ_GLOBAL)
            .unwrap();
        let main = std::fs::read_to_string(config.main()).unwrap();

        assert_eq!(config.remove(ShortcutId::Dictate), Ok(true));
        assert_eq!(config.remove(ShortcutId::Dictate), Ok(false));
        assert_eq!(
            binds(&config.read_ours(), Format::Lua),
            [(ShortcutId::ReadAloud, READ_GLOBAL.to_string())]
        );
        assert_eq!(
            std::fs::read_to_string(config.main()).unwrap(),
            main,
            "the config still loads the file"
        );
    }

    #[test]
    fn keys_changed_in_the_file_are_kept() {
        let ours = "-- header\nhl.bind(\"SUPER + D\", hl.dsp.global(\"rio:dictate\"), { description = \"rio:dictate\" })\n";
        let line = bind_line(Format::Lua, &Keys::of(&DICTATE), DICTATE_GLOBAL);
        let after = with_bind(
            ours,
            Format::Lua,
            ShortcutId::Dictate,
            &line,
            DICTATE_GLOBAL,
        )
        .expect("pointed at the new app id");
        assert_eq!(
            after,
            "-- header\nhl.bind(\"SUPER + D\", hl.dsp.global(\"super-voice-app:dictate\"), { description = \"super-voice-app:dictate\" })\n"
        );
        assert_eq!(
            with_bind(
                &after,
                Format::Lua,
                ShortcutId::Dictate,
                &line,
                DICTATE_GLOBAL
            ),
            None
        );
    }

    // Unix only: Hyprland is Linux's, and this needs a Unix link or mode.
    #[cfg(unix)]
    #[test]
    fn a_linked_config_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let dotfiles = home.path().join("dotfiles.lua");
        std::fs::write(&dotfiles, LUA_CONFIG).unwrap();
        std::fs::create_dir_all(home.path().join("hypr")).unwrap();
        let main = home.path().join("hypr/hyprland.lua");
        std::os::unix::fs::symlink(&dotfiles, &main).unwrap();
        let config = Config::find(home.path()).unwrap();
        assert_eq!(config.check(), Err(Unfit::Link(main.clone())));
        assert_eq!(
            config.add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL),
            Err(Unfit::Link(main.clone()))
        );
        assert!(main.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&dotfiles).unwrap(), LUA_CONFIG);
        assert!(!config.ours().exists());
    }

    // Unix only: Hyprland is Linux's, and this needs a Unix link or mode.
    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let dotfiles = home.path().join("dotfiles");
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::write(dotfiles.join("hyprland.lua"), LUA_CONFIG).unwrap();
        std::os::unix::fs::symlink(&dotfiles, home.path().join("hypr")).unwrap();
        let config = Config::find(home.path()).unwrap();
        assert_eq!(config.check(), Err(Unfit::Link(home.path().join("hypr"))));
    }

    // Unix only: Hyprland is Linux's, and this needs a Unix link or mode.
    #[cfg(unix)]
    #[test]
    fn a_read_only_config_is_left_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path(), "hyprland.lua", LUA_CONFIG);
        std::fs::set_permissions(config.main(), std::fs::Permissions::from_mode(0o444)).unwrap();
        // Root writes anything: the check only means something for a user.
        if writable(config.main()) {
            return;
        }
        assert_eq!(
            config.add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL),
            Err(Unfit::ReadOnly(config.main().to_path_buf()))
        );
        assert!(!config.ours().exists());
        assert!(!config.backup().exists());
    }

    #[test]
    fn an_unsafe_config_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let text = "hl.config({ general = {} })\nreturn {}\n";
        let config = config(home.path(), "hyprland.lua", text);
        assert_eq!(
            config.add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL),
            Err(Unfit::Unsafe("returns, so nothing after it runs"))
        );
        assert_eq!(std::fs::read_to_string(config.main()).unwrap(), text);
        assert!(!config.ours().exists());
    }

    // Unix only: Hyprland is Linux's, and this needs a Unix link or mode.
    #[cfg(unix)]
    #[test]
    fn a_config_that_loads_the_file_needs_only_the_file_written() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().unwrap();
        let text = format!(
            "return_value = 1\n{}",
            include_lines(Format::Lua, Path::new(""))
        );
        let config = config(home.path(), "hyprland.lua", &text);
        std::fs::set_permissions(config.main(), std::fs::Permissions::from_mode(0o444)).unwrap();
        assert_eq!(config.check(), Ok(()));
        config
            .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
            .unwrap();
        assert_eq!(std::fs::read_to_string(config.main()).unwrap(), text);
        assert!(!config.backup().exists(), "the config was not changed");
    }

    #[test]
    fn undo_puts_both_files_back() {
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path(), "hyprland.lua", LUA_CONFIG);
        let undo = config
            .add(ShortcutId::Dictate, &Keys::of(&DICTATE), DICTATE_GLOBAL)
            .unwrap()
            .unwrap();
        config.undo(&undo).unwrap();
        assert_eq!(std::fs::read_to_string(config.main()).unwrap(), LUA_CONFIG);
        assert!(!config.ours().exists());
    }

    #[test]
    fn retargeting_changes_only_a_bind_there_is() {
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path(), "hyprland.lua", LUA_CONFIG);
        assert_eq!(
            config.retarget(ShortcutId::Dictate, DICTATE_GLOBAL),
            Ok(None)
        );
        config
            .add(ShortcutId::Dictate, &Keys::of(&DICTATE), "rio:dictate")
            .unwrap();
        assert!(
            config
                .retarget(ShortcutId::Dictate, DICTATE_GLOBAL)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            binds(&config.read_ours(), Format::Lua),
            [(ShortcutId::Dictate, DICTATE_GLOBAL.to_string())]
        );
    }
}
