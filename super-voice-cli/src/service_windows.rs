// SPDX-License-Identifier: GPL-3.0-only
//! `voice service` on Windows: register, unregister, or report on the
//! daemon's sign-in task ([`sign_in_task`]), which starts it when the user
//! signs in and again if it stops.
//!
//! The installer registers it, and the uninstaller unregisters it. It runs
//! the daemon beside this CLI, so it means something only from an installed
//! CLI, or one in a build's `target` folder beside its daemon.

use anyhow::{Context as _, Result, bail};
use clap::{ArgMatches, Command};
use super_voice_shared::sign_in_task::{self, Status};

pub fn command() -> Command {
    Command::new("service")
        .about("Register or unregister the task that starts the daemon when you sign in (Windows)")
        .subcommand_required(true)
        .subcommand(Command::new("register").about(
            "Register the task for the daemon beside this CLI, which starts it now, \
                 at every sign-in, and again a second after it stops",
        ))
        .subcommand(
            Command::new("restart").about("End the daemon the task started and start it again"),
        )
        .subcommand(Command::new("unregister").about("Remove the task, which stops the daemon"))
        .subcommand(
            Command::new("status").about("Print whether the task is registered and running"),
        )
}

/// # Errors
/// When the task could not be registered or removed, or the daemon is not
/// beside this CLI.
pub fn run(sub: &ArgMatches) -> Result<()> {
    match sub.subcommand_name() {
        Some("register") => {
            let daemon = daemon()?;
            sign_in_task::register(&daemon)?;
            println!(
                "{}: {}",
                sign_in_task::NAME,
                describe(sign_in_task::status())
            );
            Ok(())
        }
        Some("restart") => {
            sign_in_task::restart()?;
            println!(
                "{}: {}",
                sign_in_task::NAME,
                describe(sign_in_task::status())
            );
            Ok(())
        }
        Some("unregister") => {
            sign_in_task::unregister()?;
            println!(
                "{}: {}",
                sign_in_task::NAME,
                describe(sign_in_task::status())
            );
            Ok(())
        }
        _ => {
            println!(
                "{}: {}",
                sign_in_task::NAME,
                describe(sign_in_task::status())
            );
            Ok(())
        }
    }
}

/// The daemon beside this CLI.
fn daemon() -> Result<std::path::PathBuf> {
    let exe = std::env::current_exe().context("find this program")?;
    let daemon = exe
        .parent()
        .context("find this program's folder")?
        .join("super-voice-daemon.exe");
    if !daemon.is_file() {
        bail!("{} is not there", daemon.display());
    }
    Ok(daemon)
}

fn describe(status: Status) -> &'static str {
    match status {
        Status::NotRegistered => "not registered",
        Status::Running => "registered, running",
        Status::Ready => "registered, not running (it starts within a minute)",
        Status::Disabled => "registered, but switched off in Task Scheduler",
    }
}
