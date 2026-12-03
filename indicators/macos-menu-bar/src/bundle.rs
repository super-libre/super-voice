// SPDX-License-Identifier: GPL-3.0-only
//! Where the helper sits in Super Voice.app: an app of its own nested in
//! the bundle's `Contents/Helpers`, so macOS names it and shows its icon.

use std::path::{Path, PathBuf};

/// The app bundle `exe` is the helper of:
/// `<bundle>.app/Contents/Helpers/<helper>.app/Contents/MacOS/<exe>`.
/// `None` for a bare binary, as `just run-menu-bar` runs it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[must_use]
pub fn enclosing_app(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let helper = contents.parent()?;
    let helpers = helper.parent()?;
    let outer_contents = helpers.parent()?;
    let bundle = outer_contents.parent()?;
    let nested = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && helper.extension()? == "app"
        && helpers.file_name()? == "Helpers"
        && outer_contents.file_name()? == "Contents"
        && bundle.extension()? == "app";
    nested.then(|| bundle.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::enclosing_app;
    use std::path::Path;

    #[test]
    fn a_helper_finds_its_app() {
        let exe = Path::new(
            "/Applications/Super Voice.app/Contents/Helpers/Super Voice Menu Bar.app/Contents/MacOS/super-voice-menu-bar",
        );
        assert_eq!(
            enclosing_app(exe).as_deref(),
            Some(Path::new("/Applications/Super Voice.app"))
        );
    }

    /// A bare helper right in `Contents/Helpers` is not how the item ships.
    #[test]
    fn a_binary_right_in_helpers_has_no_app() {
        let exe = Path::new("/Applications/Super Voice.app/Contents/Helpers/super-voice-menu-bar");
        assert_eq!(enclosing_app(exe), None);
    }

    #[test]
    fn a_bare_binary_has_no_app() {
        let exe = Path::new("/Users/me/super-voice/target/debug/super-voice-menu-bar");
        assert_eq!(enclosing_app(exe), None);
    }
}
