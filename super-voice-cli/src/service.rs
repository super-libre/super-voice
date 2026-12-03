// SPDX-License-Identifier: GPL-3.0-only
//! `voice service`: register, unregister, or report on the app bundle's
//! `LaunchAgent`s: the daemon, the shortcut listener and the menu bar item.
//!
//! `register` leaves the menu bar item's agent alone: only the app registers
//! it, and only while its "Show in the menu bar" setting is on, so an install
//! never brings back an item the user hid. `unregister` stops all three.
//!
//! The app registers them the first time it is opened, which is all
//! someone who drags Super STT into Applications needs. This is for the rest:
//! the justfile's install and uninstall, and anyone stopping the daemon from
//! a terminal. It works only as the CLI inside the bundle — through `stt`, or
//! `Super Voice.app/Contents/MacOS/super-voice-cli` — because `ServiceManagement`
//! finds the agents through the calling executable's bundle.

use anyhow::{Result, bail};
use clap::{Arg, ArgMatches, Command};
use super_voice_shared::launch_agents::{Agent, Status};

pub fn command() -> Command {
    Command::new("service")
        .about("Register or unregister the daemon, shortcut and menu bar agents (macOS)")
        .subcommand_required(true)
        .subcommand(
            Command::new("register")
                .about(
                    "Register the daemon and shortcut agents, which starts them now and at \
                     every login (the app registers the menu bar item's)",
                )
                .arg(
                    Arg::new("agent")
                        .help("Register only these (the installer re-registers menu-bar this way)")
                        .num_args(1..)
                        .value_parser(AGENT_NAMES),
                ),
        )
        .subcommand(Command::new("unregister").about("Unregister every agent, which stops them"))
        .subcommand(Command::new("status").about("Print whether each agent is registered"))
}

/// # Errors
/// When an agent could not be registered or unregistered. The others are
/// still attempted, and each failure is printed.
pub fn run(sub: &ArgMatches) -> Result<()> {
    match sub.subcommand_name() {
        Some("register") => {
            let chosen = sub
                .subcommand_matches("register")
                .and_then(|register| register.get_many::<String>("agent"));
            match chosen {
                Some(names) => each(names.map(|name| by_name(name)), Agent::register),
                None => each(agents_to_register(), Agent::register),
            }
        }
        Some("unregister") => each(Agent::ALL.into_iter(), Agent::unregister),
        _ => {
            for agent in Agent::ALL {
                println!("{}: {}", agent.label(), describe(agent.status()));
            }
            Ok(())
        }
    }
}

/// What `register` calls each agent on the command line.
const AGENT_NAMES: [&str; 3] = ["daemon", "hotkey", "menu-bar"];

/// The agent `name` (one of [`AGENT_NAMES`], which clap checked) names.
fn by_name(name: &str) -> Agent {
    match name {
        "daemon" => Agent::Daemon,
        "hotkey" => Agent::Hotkey,
        _ => Agent::MenuBar,
    }
}

/// The agents `register` registers when it names none: all but the menu bar item's, which the
/// app registers per its own setting.
fn agents_to_register() -> impl Iterator<Item = Agent> {
    Agent::ALL
        .into_iter()
        .filter(|agent| *agent != Agent::MenuBar)
}

fn each(agents: impl Iterator<Item = Agent>, action: fn(Agent) -> Result<()>) -> Result<()> {
    let mut failed = 0;
    let mut tried = 0;
    for agent in agents {
        tried += 1;
        match action(agent) {
            Ok(()) => println!("{}: {}", agent.label(), describe(agent.status())),
            Err(e) => {
                eprintln!("{e:#}");
                failed += 1;
            }
        }
    }
    if failed > 0 {
        bail!("{failed} of {tried} agents failed");
    }
    Ok(())
}

fn describe(status: Status) -> &'static str {
    match status {
        Status::Enabled => "registered",
        Status::NotRegistered => "not registered",
        Status::RequiresApproval => {
            "registered, but switched off in System Settings › General › Login Items"
        }
        Status::NotInBundle => "not in this executable's app bundle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An install runs `register`; it must not bring back an item the user
    /// hid in the app.
    #[test]
    fn register_leaves_the_menu_bar_item_to_the_app() {
        let agents: Vec<_> = agents_to_register().collect();
        assert_eq!(agents, [Agent::Daemon, Agent::Hotkey]);
    }

    /// The installer names `menu-bar` to register it again when an earlier
    /// install had it registered.
    #[test]
    fn register_takes_the_agents_to_register_by_name() {
        let matches = command()
            .try_get_matches_from(["service", "register", "menu-bar"])
            .unwrap();
        let register = matches.subcommand_matches("register").unwrap();
        let names: Vec<Agent> = register
            .get_many::<String>("agent")
            .unwrap()
            .map(|name| by_name(name))
            .collect();
        assert_eq!(names, [Agent::MenuBar]);
        assert!(
            command()
                .try_get_matches_from(["service", "register", "dock"])
                .is_err()
        );
    }

    /// Every agent has a name `register` takes.
    #[test]
    fn every_agent_has_a_name() {
        let named: Vec<Agent> = AGENT_NAMES.iter().map(|name| by_name(name)).collect();
        assert_eq!(named, Agent::ALL);
    }
}
