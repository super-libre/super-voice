// SPDX-License-Identifier: GPL-3.0-only
//! Starting a console program from the daemon without a window.
//!
//! On Windows the daemon has no console of its own, so each console program
//! it starts (`voice`, `clip.exe`, an assistant's command, which npm installs
//! as a `.cmd`) would open a console window for as long as it runs. Every
//! command the daemon starts goes through [`no_window`].

/// `CREATE_NO_WINDOW`: a console program started with no console window.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Start `command` with no console window. Nothing to do off Windows.
pub(crate) fn no_window(command: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}
