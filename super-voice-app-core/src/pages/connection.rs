// SPDX-License-Identifier: GPL-3.0-only
//! The Connection page: whether the daemon answers, trying again while it
//! doesn't, and what the user can do about it.
//!
//! An app shows the page in place of its window's content while the daemon
//! cannot be reached, and from its View menu at any time.

use std::time::Duration;

use super_voice_shared::daemon::http_client::{HttpError, RefusalReason};
use super_voice_shared::daemon::widget_subscription::is_user_denied;

use crate::state::connection::{AgentStatus, ConnectionState, DaemonStatus};

/// What happened.
#[derive(Debug, Clone)]
pub enum Input {
    /// The daemon answered a ping, or the event stream connected.
    Reached,
    /// A ping failed.
    Failed(HttpError),
    /// The keep-alive timer: ping again while connected.
    Tick,
    /// The event stream dropped: the daemon may have stopped. Ping now,
    /// while connected, rather than at the next keep-alive.
    StreamDropped,
    /// The wait after a failure is over: try again.
    Retry,
    /// The status was asked for again (the Settings page's refresh), and this
    /// is the answer. It only says what the status is: nothing is tried again.
    Checked(Result<(), HttpError>),
    /// The event stream was refused by the user, for good. The reason is
    /// only logged: the page says the refusal in the app's own words.
    Refused(String),
    /// Retry authorization was pressed.
    RetryAuthorization,
    /// The daemon's agent was read.
    AgentRead(AgentStatus),
    /// Register was pressed.
    Register,
    /// Open Login Items was pressed.
    OpenLoginItems,
    /// Start the service was pressed (Windows).
    StartDaemon,
    /// The daemon said which commit it was built from: `None` when it
    /// doesn't know, or is older than the field.
    DaemonBuild(Option<String>),
}

/// What the app should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Ping the daemon ([`run_ping`]).
    Ping,
    /// Wait this long, then send [`Input::Retry`].
    RetryAfter(Duration),
    /// Forget this app's token ([`forget_session`]), so the next call asks the
    /// user again.
    ForgetSession,
    /// Start the event stream again: it ended when the user refused the app.
    Resubscribe,
    /// Register the daemon's agents with macOS. The next read of the agent
    /// says how it went.
    RegisterAgents,
    /// Open System Settings at Login Items.
    OpenLoginItems,
    /// Ask the daemon which commit it was built from ([`run_read_build`]).
    /// Only the macOS app, from its bundle, has anything to do with the
    /// answer.
    ReadDaemonBuild,
    /// Restart the bundle's agents, the daemon's, the shortcut's and
    /// the menu bar item's ([`restart_agents`]): they run a build other than
    /// the app's.
    RestartAgents,
    /// Start the daemon beside the app ([`start_daemon`]). Windows only: the
    /// other platforms' service managers start it.
    StartDaemon,
}

/// What an input came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    /// The daemon answers again after it didn't: whatever was shown from it
    /// is read again.
    pub reconnected: bool,
}

impl Outcome {
    fn effects(effects: Vec<Effect>) -> Self {
        Self {
            effects,
            reconnected: false,
        }
    }
}

/// Take in `input`, and say what to do. A change in whether the daemon
/// answers, or in why it doesn't, is said at info.
pub fn update(state: &mut ConnectionState, input: Input) -> Outcome {
    let was_connected = state.is_connected();
    let was_failure = state.failure.clone();
    let outcome = decide(state, input);
    if state.is_connected() != was_connected || state.failure != was_failure {
        say_status(state, was_connected);
    }
    outcome
}

/// Say what the connection now is, at info.
fn say_status(state: &ConnectionState, was_connected: bool) {
    match (&state.failure, state.is_connected()) {
        (None, true) if was_connected => {}
        (None, true) => log::info!("The daemon answers"),
        (Some(DaemonStatus::Error(why)), _) if was_connected => {
            log::info!("The daemon stopped answering: {why}");
        }
        (Some(DaemonStatus::Error(why)), _) => log::info!("The daemon can't be reached: {why}"),
        (Some(DaemonStatus::Blocked(why)), _) => log::info!("The daemon refused the app: {why}"),
        (_, _) => log::info!("The daemon's connection is {:?}", state.status),
    }
}

fn decide(state: &mut ConnectionState, input: Input) -> Outcome {
    match input {
        Input::Reached => {
            let reconnected = !state.is_connected();
            state.status = DaemonStatus::Connected;
            state.failure = None;
            // The next drop starts again from the short first wait.
            state.retry.reset();
            // Once per launch, the first time it answers: is it this build?
            let mut effects = Vec::new();
            if !state.build_compared && !state.app_commit.is_empty() {
                state.build_compared = true;
                effects.push(Effect::ReadDaemonBuild);
            }
            Outcome {
                effects,
                reconnected,
            }
        }
        Input::DaemonBuild(daemon) => {
            if builds_differ(&state.app_commit, daemon.as_deref()) {
                match daemon.as_deref() {
                    Some(build) => log::info!(
                        "The daemon runs build {build}, the app {}: restarting the daemon and the shortcut",
                        state.app_commit
                    ),
                    None => log::info!(
                        "The daemon doesn't say its build, so it's older than the app ({}): restarting the daemon and the shortcut",
                        state.app_commit
                    ),
                }
                Outcome::effects(vec![Effect::RestartAgents])
            } else {
                log::debug!("The daemon runs the app's build");
                Outcome::default()
            }
        }
        Input::Failed(error) => {
            state.status = classify(&error);
            state.failure = Some(state.status.clone());
            if matches!(state.status, DaemonStatus::Blocked(_)) {
                log::warn!(
                    "Daemon access blocked by user denial; auto-retry suppressed: {:?}",
                    state.status
                );
                return Outcome::default();
            }
            let delay = state.retry.next_delay();
            state.retry.should_retry();
            Outcome::effects(vec![Effect::RetryAfter(delay)])
        }
        Input::Tick | Input::StreamDropped if state.is_connected() => {
            Outcome::effects(vec![Effect::Ping])
        }
        Input::Tick | Input::StreamDropped => Outcome::default(),
        Input::Retry => {
            state.status = DaemonStatus::Connecting;
            Outcome::effects(vec![Effect::Ping])
        }
        Input::Checked(Ok(())) => {
            state.status = DaemonStatus::Connected;
            state.failure = None;
            Outcome::default()
        }
        Input::Checked(Err(error)) => {
            state.status = classify(&error);
            state.failure = Some(state.status.clone());
            Outcome::default()
        }
        Input::Refused(reason) => {
            log::warn!("Event stream blocked ({reason}); halting auto-retry");
            // The stream ends only when the user refused the app.
            state.status = DaemonStatus::Blocked(crate::refusal::words(RefusalReason::UserDenied));
            state.failure = Some(state.status.clone());
            Outcome::default()
        }
        Input::RetryAuthorization => {
            log::info!("Retrying authorization after user denial");
            state.status = DaemonStatus::Connecting;
            Outcome::effects(vec![
                Effect::ForgetSession,
                Effect::Resubscribe,
                Effect::Ping,
            ])
        }
        Input::AgentRead(agent) => {
            state.agent = Some(agent);
            Outcome::default()
        }
        Input::Register => Outcome::effects(vec![Effect::RegisterAgents]),
        Input::OpenLoginItems => Outcome::effects(vec![Effect::OpenLoginItems]),
        // Ping once it has had a moment to open its pipe. The tries after a
        // failure carry on as before if it takes longer.
        Input::StartDaemon => {
            state.status = DaemonStatus::Connecting;
            Outcome::effects(vec![
                Effect::StartDaemon,
                Effect::RetryAfter(DAEMON_START_WAIT),
            ])
        }
    }
}

/// The status a failed call leaves the connection in.
///
/// The user refusing the app ([`is_user_denied`]) is [`DaemonStatus::Blocked`],
/// which stops the app trying again: every try would only have the daemon
/// remember the refusal longer. Every other failure is passing (the daemon
/// restarting, its socket missing, a token expired) and is
/// [`DaemonStatus::Error`], which the app tries again after. The decision is on
/// the error's kind; its words are kept only to show. A refusal is kept in the
/// app's own words for its reason ([`crate::refusal`]), never the daemon's.
#[must_use]
pub fn classify(error: &HttpError) -> DaemonStatus {
    if let Some(reason) = error.refusal() {
        log::debug!("The daemon refused the app: {reason}");
    }
    let words = crate::refusal::error_words(error);
    if is_user_denied(error) {
        DaemonStatus::Blocked(words)
    } else {
        DaemonStatus::Error(words)
    }
}

/// Whether `text`, a failure's words, says the daemon could not be reached:
/// its socket missing or refusing, or the connection dropped mid-call. While
/// the Connection page says so, an app needn't say it again for each call.
#[must_use]
pub fn says_unreachable(text: &str) -> bool {
    // The client's own words for each (super-engine-client's transport).
    const UNREACHABLE: [&str; 4] = [
        "Daemon HTTP listener not running",
        "Connection failed: ",
        "HTTP handshake failed: ",
        "Request failed: ",
    ];
    UNREACHABLE.iter().any(|words| text.contains(words))
}

/// The catalog key for the Connection page's Status line when `text`, a
/// failure's words, says the service could not be reached: that it isn't
/// running, or that it does not answer. `None` for any other failure, whose
/// words are shown as they are. The client's own words name the daemon and
/// its listener, which the app never does.
#[must_use]
pub fn unreachable_status_key(text: &str) -> Option<&'static str> {
    if text.contains("Daemon HTTP listener not running") {
        Some("connection-status-not-running")
    } else if says_unreachable(text) {
        Some("connection-status-no-answer")
    } else {
        None
    }
}

/// How long after starting the daemon the app first tries to reach it.
const DAEMON_START_WAIT: Duration = Duration::from_secs(1);

/// What the page offers to fix the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// The daemon isn't running: the command that starts it, to copy.
    Start { command: String },
    /// The daemon isn't running, and the app starts it: Start the service.
    /// Windows, where nothing else starts it yet.
    Launch,
    /// The daemon's agent is switched off in Login Items: Open Login Items.
    TurnOn,
    /// The daemon's agent is not registered: Register.
    Register,
    /// The user refused the app: restart the daemon with `restart`, which
    /// forgets the refusal, then Retry authorization.
    Reauthorize { restart: String },
}

/// What the page offers for the connection as `state` has it, or `None` when
/// there is nothing to fix.
///
/// The app and the daemon install together, so a daemon that doesn't answer
/// is one that isn't running. On macOS launchd runs it only while its agent
/// is registered and switched on, which a command fixes neither of. On
/// Windows the app starts it itself.
#[must_use]
pub fn fix(state: &ConnectionState) -> Option<Fix> {
    // While it tries again, the fix is still the failure's.
    let status = match (&state.status, &state.failure) {
        (DaemonStatus::Connecting, Some(failure)) => failure,
        (status, _) => status,
    };
    match status {
        DaemonStatus::Disconnected | DaemonStatus::Error(_) => Some(match state.agent {
            Some(AgentStatus::RequiresApproval) => Fix::TurnOn,
            Some(AgentStatus::NotRegistered) => Fix::Register,
            _ if cfg!(windows) => Fix::Launch,
            _ => Fix::Start {
                command: start_command(),
            },
        }),
        DaemonStatus::Blocked(_) => Some(Fix::Reauthorize {
            restart: restart_command(),
        }),
        DaemonStatus::Connecting | DaemonStatus::Connected => None,
    }
}

/// The command that starts the daemon.
///
/// Built when asked rather than kept in a `const`, because the launchd form
/// needs the user's id: `launchctl` addresses a user agent by its domain
/// target (`gui/<uid>/<label>`), never by its label alone.
#[must_use]
pub fn start_command() -> String {
    #[cfg(target_os = "macos")]
    {
        format!("launchctl kickstart {}", launchd_target())
    }
    #[cfg(windows)]
    {
        format!("Start-Process \"{}\"", daemon_exe().display())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "systemctl --user start super-voice".to_string()
    }
}

/// The command that restarts a running daemon. `-k` stops the running one
/// first: a plain `kickstart` of a running agent does nothing, which would
/// leave the remembered refusal in place.
#[must_use]
pub fn restart_command() -> String {
    #[cfg(target_os = "macos")]
    {
        format!("launchctl kickstart -k {}", launchd_target())
    }
    // PowerShell, the shell Windows Terminal opens.
    #[cfg(windows)]
    {
        format!(
            "Stop-Process -Name {DAEMON_NAME}; Start-Process \"{}\"",
            daemon_exe().display()
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "systemctl --user restart super-voice".to_string()
    }
}

/// The daemon's executable's name, without `.exe`.
#[cfg(windows)]
const DAEMON_NAME: &str = "super-voice-daemon";

/// The daemon's executable: beside the app's, where the two are installed
/// together. Just its name when the app's own folder can't be read.
#[cfg(windows)]
fn daemon_exe() -> std::path::PathBuf {
    let name = format!("{DAEMON_NAME}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(&name)))
        .unwrap_or_else(|| name.into())
}

/// Start the daemon beside the app, with no console window, outside the
/// app's job if it is in one, so it keeps running after the app is closed.
///
/// # Errors
/// When it cannot be started: it is missing, say.
#[cfg(windows)]
pub fn start_daemon() -> std::io::Result<()> {
    use std::os::windows::process::CommandExt as _;
    /// `CREATE_NO_WINDOW`.
    const NO_WINDOW: u32 = 0x0800_0000;
    /// `DETACHED_PROCESS`: not attached to the app's console, if it has one.
    const DETACHED: u32 = 0x0000_0008;
    /// `CREATE_BREAKAWAY_FROM_JOB`. A job that does not allow it refuses the
    /// start, which is tried again without it.
    const BREAKAWAY: u32 = 0x0100_0000;
    let exe = daemon_exe();
    let start = |flags: u32| {
        std::process::Command::new(&exe)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    let child = start(NO_WINDOW | DETACHED | BREAKAWAY).or_else(|_| start(NO_WINDOW | DETACHED))?;
    log::info!("Started the daemon {} (pid {})", exe.display(), child.id());
    Ok(())
}

/// The daemon agent's domain target. Matches the label in
/// `super-voice-daemon/launchd/` and the `launchd_target` the justfile builds.
#[cfg(target_os = "macos")]
fn launchd_target() -> String {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    format!(
        "gui/{uid}/{}",
        super_voice_shared::launch_agents::Agent::Daemon.label()
    )
}

/// Whether the daemon runs a build other than the app's: its commit differs
/// from `app`, or it doesn't say one (it is older than the field). Never when
/// the app doesn't know its own.
#[must_use]
pub fn builds_differ(app: &str, daemon: Option<&str>) -> bool {
    !app.is_empty() && daemon != Some(app)
}

/// The socket the app reaches the daemon on, as the page shows it.
#[must_use]
pub fn socket_path() -> String {
    super_voice_shared::validation::get_http_socket_path()
        .to_string_lossy()
        .into_owned()
}

/// Register each of the bundle's agents that has never been registered,
/// which starts it and runs it at every login.
///
/// This is what installs the daemon for someone who drags Super Voice into
/// Applications and opens it, so an app runs it on every launch rather than
/// once. An agent switched off in Login Items is left alone: that was the
/// user's choice, and only they can undo it. Outside the bundle there is no
/// agent to register, and nothing is done.
///
/// First it stops the agents an older Super Voice.app left running under the
/// old labels (see [`retire_old_agents`]), which a drag-install over that app
/// never stops. An agent launchd refuses to start, whether it was enabled
/// already or just registered, is registered again
/// ([`register_again_if_refused`]): macOS keeps an agent's record after its
/// app is unregistered and deleted, so a first registration after a
/// differently signed Super Voice is refused too.
///
/// The menu bar item's agent goes as the app's "Show in the menu bar"
/// setting says ([`menu_bar_plan`]): registered or started while it is on,
/// unregistered while it is off.
///
/// Blocking (`ServiceManagement` answers over XPC), so it runs off the UI
/// thread.
#[cfg(target_os = "macos")]
pub fn register_agents() {
    use super_voice_shared::launch_agents::{Agent, Status};
    retire_old_agents();
    for agent in [Agent::Daemon, Agent::Hotkey] {
        match agent.status() {
            Status::NotRegistered => match agent.register() {
                Ok(()) => {
                    log::info!("registered {}", agent.label());
                    register_again_if_refused(agent);
                }
                Err(e) => log::warn!("{e:#}"),
            },
            Status::Enabled => register_again_if_refused(agent),
            _ => {}
        }
    }
    let _changing = menu_bar_item_lock();
    apply_menu_bar_item(crate::app_settings::load().show_menu_bar_item);
}

/// What to do with the menu bar item's agent, as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarStep {
    /// Register it, which starts it now and at every login.
    Register,
    /// Start it if it isn't running, as after the user quit it.
    Start,
    /// Unregister it, which stops it and keeps it from starting at login.
    Unregister,
    /// Leave it as it is.
    Nothing,
}

/// What to do with the menu bar item's agent, in `status`, when the app's
/// setting says to `show` it or not. An agent switched off in Login Items
/// stays off while the item is to show: only the user can turn it back on.
#[must_use]
pub fn menu_bar_plan(show: bool, status: AgentStatus) -> MenuBarStep {
    match (show, status) {
        (_, AgentStatus::NotInBundle) => MenuBarStep::Nothing,
        (true, AgentStatus::NotRegistered) => MenuBarStep::Register,
        (true, AgentStatus::Enabled) => MenuBarStep::Start,
        (true, AgentStatus::RequiresApproval) | (false, AgentStatus::NotRegistered) => {
            MenuBarStep::Nothing
        }
        (false, AgentStatus::Enabled | AgentStatus::RequiresApproval) => MenuBarStep::Unregister,
    }
}

/// Held while the menu bar setting is kept or read and the item shown or
/// hidden to match, so two changes, or a change and the app's launch, can't
/// cross and leave the switch and the item disagreeing.
static MENU_BAR_ITEM: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn menu_bar_item_lock() -> std::sync::MutexGuard<'static, ()> {
    MENU_BAR_ITEM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keep `show` with `keep`, then show or hide the item with `apply`, with no
/// other change in between. A choice that can't be kept leaves the item as
/// it is, so the switch, read back from the file, still matches it.
///
/// # Errors
///
/// What `keep` returned, when it failed.
pub fn keep_and_apply<E>(
    show: bool,
    keep: impl FnOnce(bool) -> Result<(), E>,
    apply: impl FnOnce(bool),
) -> Result<(), E> {
    let _changing = menu_bar_item_lock();
    keep(show)?;
    apply(show);
    Ok(())
}

/// Keep `show` as the app's "Show in the menu bar" setting, and show or hide
/// the item to match. Blocking, as [`register_agents`].
#[cfg(target_os = "macos")]
pub fn set_menu_bar_item(show: bool) {
    let keep = |show| {
        let mut settings = crate::app_settings::load();
        settings.show_menu_bar_item = show;
        crate::app_settings::save(&settings)
    };
    if let Err(e) = keep_and_apply(show, keep, apply_menu_bar_item) {
        log::warn!(
            "could not keep the menu bar setting in {}, so the item is left as it is: {e}",
            crate::app_settings::path().display()
        );
    }
}

/// Register, start or unregister the menu bar item's agent, as
/// [`menu_bar_plan`] says for `show`.
#[cfg(target_os = "macos")]
fn apply_menu_bar_item(show: bool) {
    use std::process::Command;
    use super_voice_shared::launch_agents::Agent;

    let agent = Agent::MenuBar;
    match menu_bar_plan(show, agent.status().into()) {
        MenuBarStep::Register => match agent.register() {
            Ok(()) => {
                log::info!("registered {}", agent.label());
                // A first registration can be refused as well, after a
                // differently signed Super Voice registered the item.
                register_again_if_refused(agent);
            }
            Err(e) => log::warn!("{e:#}"),
        },
        MenuBarStep::Unregister => match agent.unregister() {
            Ok(()) => log::info!("unregistered {}", agent.label()),
            Err(e) => log::warn!("{e:#}"),
        },
        MenuBarStep::Start => {
            // SAFETY: getuid has no preconditions and cannot fail.
            let uid = unsafe { libc::getuid() };
            let job = format!("gui/{uid}/{}", agent.label());
            // Without `-k`: a running item is left as it is.
            match Command::new("/bin/launchctl")
                .args(["kickstart", job.as_str()])
                .output()
            {
                Ok(out) if out.status.success() => {}
                Ok(out) => log::warn!(
                    "launchctl kickstart {job}: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
                Err(e) => log::warn!("could not run launchctl kickstart {job}: {e}"),
            }
            // After a switch between differently signed builds launchd won't
            // start it until it is registered again.
            register_again_if_refused(agent);
        }
        MenuBarStep::Nothing => {}
    }
}

/// Register `agent` again when launchd holds it and won't start it.
///
/// After a switch between differently signed builds (ad hoc to team signed),
/// `ServiceManagement` says the agent is registered and enabled, and launchd
/// kills the job each time it starts with "Launch Constraint Violation"
/// (exit 78, "needs LWCR update"). Registering it again changes nothing; only
/// unregistering it first does. So an agent launchd reports not running, and
/// still not running a few seconds later, with that exit or that state, is
/// unregistered and registered once.
///
/// One `launchctl print` on a normal launch, which says the job is running.
#[cfg(target_os = "macos")]
fn register_again_if_refused(agent: super_voice_shared::launch_agents::Agent) {
    use std::process::Command;
    use std::time::Instant;

    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let job = format!("gui/{uid}/{}", agent.label());
    let print = || {
        Command::new("/bin/launchctl")
            .args(["print", job.as_str()])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let Some(mut shown) = print() else {
        return;
    };
    // launchd may be starting it, or waiting out its throttle: a few seconds.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !job_running(&shown) {
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        match print() {
            Some(again) => shown = again,
            None => return,
        }
    }
    if job_running(&shown) || !refused_at_launch(&shown) {
        return;
    }
    log::warn!("launchd won't start {job} (a launch constraint, exit 78); registering it again");
    if let Err(e) = agent.unregister() {
        log::warn!("{e:#}");
        return;
    }
    match agent.register() {
        Ok(()) => log::info!("registered {} again", agent.label()),
        Err(e) => log::warn!("{e:#}"),
    }
}

/// Whether `launchctl print` says the job is running.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn job_running(print: &str) -> bool {
    print
        .lines()
        .any(|line| line.trim().replace(' ', "") == "state=running")
}

/// Whether `launchctl print` says launchd refused to run the job for its
/// launch constraints: exit 78 (`EX_CONFIG`, what a constraint violation
/// leaves), or the "needs LWCR update" state.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn refused_at_launch(print: &str) -> bool {
    let print = print.to_ascii_lowercase();
    print.contains("lwcr")
        || print.contains("launch constraint")
        || print.lines().any(|line| {
            line.trim()
                .strip_prefix("last exit code")
                .and_then(|rest| rest.trim_start().strip_prefix('='))
                .is_some_and(|code| {
                    code.trim_start()
                        .split(|c: char| !c.is_ascii_digit())
                        .next()
                        == Some("78")
                })
        })
}

/// Boot out each agent launchd still holds under an old label, and wait up to
/// 5 s for launchd to let go of them: until then the old daemon still holds
/// the socket. Labels launchd doesn't have are skipped, so this costs one
/// `launchctl print` per label on a Mac with no old install. Files in
/// `~/Library/LaunchAgents` are left alone; the old plists lived inside the
/// old bundle.
#[cfg(target_os = "macos")]
fn retire_old_agents() {
    use std::process::{Command, Stdio};
    use std::time::Instant;
    use super_voice_shared::launch_agents::OLD_LABELS;

    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let loaded = |job: &str| {
        Command::new("/bin/launchctl")
            .args(["print", job])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };

    let old: Vec<String> = OLD_LABELS
        .into_iter()
        .map(|label| format!("gui/{uid}/{label}"))
        .filter(|job| loaded(job))
        .collect();
    if old.is_empty() {
        return;
    }
    for job in &old {
        log::info!("stopping {job}, an agent an older Super Voice or Super STT left running");
        match Command::new("/bin/launchctl")
            .args(["bootout", job.as_str()])
            .output()
        {
            Ok(out) if !out.status.success() => log::warn!(
                "launchctl bootout {job}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Ok(_) => {}
            Err(e) => log::warn!("could not run launchctl bootout {job}: {e}"),
        }
    }
    // The new daemon can't serve while the old one holds the socket, so wait
    // until launchd lets go of it, as `just install-macos` does.
    let deadline = Instant::now() + Duration::from_secs(5);
    while old.iter().any(|job| loaded(job)) {
        if Instant::now() >= deadline {
            log::warn!("launchd still runs an older Super Voice's agents after 5 s");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    log::info!("stopped the agents an older Super Voice left running");
}

/// Restart each of the bundle's agents launchd runs, with `launchctl
/// kickstart -k`, which stops the running job and starts it again from its
/// plist's program. After the user drags a new Super Voice.app over the old
/// one, launchd keeps running the old daemon and shortcut binaries until
/// then: they keep what they knew, such as the answer that they may not
/// type. An agent switched off or never registered is left alone.
///
/// A new app signed differently from the old one (ad hoc to team signed, or
/// a development build over a release) gets its agents refused by launchd
/// once they restart: the old daemon was still running when
/// [`register_agents`] looked, so only now does the refusal show. Each
/// restarted agent is registered again if so
/// ([`register_again_if_refused`]).
///
/// Blocking (`ServiceManagement` answers over XPC, and launchctl stops the
/// old job before it returns), so it runs off the UI thread.
#[cfg(target_os = "macos")]
pub fn restart_agents() {
    use std::process::Command;
    use super_voice_shared::launch_agents::{Agent, Status};

    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut restarted = Vec::new();
    for agent in Agent::ALL {
        if agent.status() != Status::Enabled {
            continue;
        }
        let job = format!("gui/{uid}/{}", agent.label());
        match Command::new("/bin/launchctl")
            .args(["kickstart", "-k", job.as_str()])
            .output()
        {
            Ok(out) if out.status.success() => {
                log::info!("restarted {job}");
                restarted.push(agent);
            }
            Ok(out) => log::warn!(
                "launchctl kickstart -k {job}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Err(e) => log::warn!("could not run launchctl kickstart -k {job}: {e}"),
        }
    }
    if restarted.is_empty() {
        return;
    }
    // Give launchd a moment to try the new program, so a refused job no
    // longer reads as the old one still running.
    std::thread::sleep(Duration::from_secs(1));
    for agent in restarted {
        register_again_if_refused(agent);
    }
}

/// Where the daemon's agent stands now. Blocking, as [`register_agents`].
#[cfg(target_os = "macos")]
#[must_use]
pub fn read_agent() -> AgentStatus {
    super_voice_shared::launch_agents::Agent::Daemon
        .status()
        .into()
}

/// Open System Settings at General › Login Items, the one place an agent the
/// user switched off goes back on.
#[cfg(target_os = "macos")]
pub fn open_login_items() {
    super_voice_shared::launch_agents::open_login_items_settings();
}

/// Ping the daemon.
///
/// Its request is said at trace: the app pings every few seconds, and a
/// change of status is said at info.
pub async fn run_ping() -> Input {
    match crate::daemon::client::quietly(crate::daemon::client::ping_daemon()).await {
        Ok(_) => Input::Reached,
        Err(error) => Input::Failed(error),
    }
}

/// Ask the daemon which commit it was built from. `None` when it can't be
/// asked: the next launch asks again.
pub async fn run_read_build() -> Option<Input> {
    match crate::daemon::client::quietly(crate::daemon::client::get_status()).await {
        Ok(status) => Some(Input::DaemonBuild(status.commit)),
        Err(e) => {
            log::debug!("could not read the daemon's build: {e}");
            None
        }
    }
}

/// Ask whether the daemon answers, only to show it.
pub async fn run_check() -> Input {
    Input::Checked(crate::daemon::client::test_daemon_connection().await)
}

/// Forget this app's token, so the next call asks the user again; after a
/// daemon restart, that brings up a new consent dialog.
pub fn forget_session() {
    if let Err(e) = super_voice_shared::daemon::session::forget(crate::daemon::client::app_id()) {
        log::warn!("Failed to forget the session before retrying: {e}");
    }
}

#[cfg(test)]
mod tests {
    /// The Status line says the service isn't running, or doesn't answer,
    /// in the app's words, never the client's.
    #[test]
    fn an_unreachable_service_is_said_in_the_apps_words() {
        use super::unreachable_status_key as key;
        assert_eq!(
            key("Daemon HTTP listener not running. Start the daemon first."),
            Some("connection-status-not-running")
        );
        assert_eq!(
            key("Request failed: connection closed before message completed"),
            Some("connection-status-no-answer")
        );
        assert_eq!(
            key("HTTP handshake failed: x"),
            Some("connection-status-no-answer")
        );
        assert_eq!(key("The service refused this app."), None);
    }

    /// A switch that can't be kept leaves the item as it is, so the switch
    /// (read back from the file) and the item still agree.
    #[test]
    fn a_choice_that_cannot_be_kept_leaves_the_item_alone() {
        let mut applied = None;
        let kept = super::keep_and_apply(false, |_| Err("disk full"), |show| applied = Some(show));
        assert_eq!(kept, Err("disk full"));
        assert_eq!(applied, None);
    }

    #[test]
    fn a_kept_choice_shows_or_hides_the_item() {
        let mut applied = None;
        let kept = super::keep_and_apply(true, |_| Ok::<(), ()>(()), |show| applied = Some(show));
        assert_eq!(kept, Ok(()));
        assert_eq!(applied, Some(true));
    }

    /// Off then on in quick succession: the item ends as the last choice
    /// kept, never the other way round.
    #[test]
    fn two_quick_changes_do_not_cross() {
        use std::sync::{Arc, Mutex, mpsc};
        use std::time::Duration;

        let kept = Arc::new(Mutex::new(Vec::new()));
        let applied = Arc::new(Mutex::new(Vec::new()));
        let (first_kept, wait_first) = mpsc::channel();
        let off = {
            let (kept, applied) = (kept.clone(), applied.clone());
            std::thread::spawn(move || {
                super::keep_and_apply(
                    false,
                    |show| {
                        kept.lock().unwrap().push(show);
                        first_kept.send(()).unwrap();
                        Ok::<(), ()>(())
                    },
                    |show| {
                        // Slow to hide, as unregistering an agent can be.
                        std::thread::sleep(Duration::from_millis(150));
                        applied.lock().unwrap().push(show);
                    },
                )
            })
        };
        wait_first.recv().unwrap();
        super::keep_and_apply(
            true,
            |show| {
                kept.lock().unwrap().push(show);
                Ok::<(), ()>(())
            },
            |show| applied.lock().unwrap().push(show),
        )
        .unwrap();
        off.join().unwrap().unwrap();
        assert_eq!(kept.lock().unwrap().last(), applied.lock().unwrap().last());
    }

    use super::*;

    mod menu_bar_plan_tests {
        use super::super::{AgentStatus, MenuBarStep, menu_bar_plan};

        #[test]
        fn shown_and_never_registered_is_registered() {
            assert_eq!(
                menu_bar_plan(true, AgentStatus::NotRegistered),
                MenuBarStep::Register
            );
        }

        /// After the user quit the item, opening the app starts it again.
        #[test]
        fn shown_and_registered_is_started() {
            assert_eq!(
                menu_bar_plan(true, AgentStatus::Enabled),
                MenuBarStep::Start
            );
        }

        /// Only the user can turn an agent back on in Login Items.
        #[test]
        fn shown_but_off_in_login_items_is_left_alone() {
            assert_eq!(
                menu_bar_plan(true, AgentStatus::RequiresApproval),
                MenuBarStep::Nothing
            );
        }

        #[test]
        fn hidden_and_registered_is_unregistered() {
            assert_eq!(
                menu_bar_plan(false, AgentStatus::Enabled),
                MenuBarStep::Unregister
            );
            assert_eq!(
                menu_bar_plan(false, AgentStatus::RequiresApproval),
                MenuBarStep::Unregister
            );
        }

        #[test]
        fn hidden_and_unregistered_is_left_alone() {
            assert_eq!(
                menu_bar_plan(false, AgentStatus::NotRegistered),
                MenuBarStep::Nothing
            );
        }

        /// A bare binary in `target/` has no agents to touch.
        #[test]
        fn outside_the_bundle_nothing_is_done() {
            assert_eq!(
                menu_bar_plan(true, AgentStatus::NotInBundle),
                MenuBarStep::Nothing
            );
            assert_eq!(
                menu_bar_plan(false, AgentStatus::NotInBundle),
                MenuBarStep::Nothing
            );
        }
    }

    fn auth_denied(reason: &str) -> HttpError {
        HttpError::AuthDenied {
            reason: reason.to_string(),
        }
    }

    fn refused() -> HttpError {
        auth_denied("user_denied")
    }

    /// What `launchctl print` shows of an agent killed for its launch
    /// constraints, and of one running.
    const REFUSED: &str = "gui/501/org.superlibre.super-voice = {
\tactive count = 0
\tpath = /Applications/Super Voice.app/Contents/Library/LaunchAgents/org.superlibre.super-voice.plist
\tstate = not running
\tlast exit code = 78: EX_CONFIG
\tjob state = exited
\tproperties = needs LWCR update | inferred program
}";
    const RUNNING: &str = "gui/501/org.superlibre.super-voice = {
\tactive count = 1
\tstate = running
\tpid = 4242
\tlast exit code = (never exited)
}";

    #[test]
    fn an_agent_refused_for_its_launch_constraints_is_told_apart() {
        assert!(!job_running(REFUSED));
        assert!(refused_at_launch(REFUSED));
        assert!(job_running(RUNNING));
        assert!(!refused_at_launch(RUNNING));
        // Exit 78 alone is enough; another exit is not.
        assert!(refused_at_launch(
            "\tstate = not running\n\tlast exit code = 78: EX_CONFIG\n"
        ));
        assert!(!refused_at_launch(
            "\tstate = not running\n\tlast exit code = 1\n"
        ));
        assert!(!refused_at_launch("\tlast exit code = 780\n"));
    }

    #[test]
    fn user_denied_cached_routes_to_blocked() {
        let next = classify(&auth_denied("user_denied_cached"));
        match next {
            DaemonStatus::Blocked(reason) => {
                // Blocked keeps the app's words for display.
                assert_eq!(reason, crate::refusal::words(RefusalReason::UserDenied));
            }
            other => panic!("user_denied_cached must route to Blocked, got {other:?}"),
        }
    }

    #[test]
    fn fresh_user_denied_routes_to_blocked() {
        assert!(matches!(classify(&refused()), DaemonStatus::Blocked(_)));
    }

    #[test]
    fn dismissed_popup_routes_to_error_so_retry_can_recover() {
        // user_dismissed is recoverable (the next attempt brings the dialog
        // up again), so the app must keep trying.
        let next = classify(&auth_denied("user_dismissed"));
        assert!(matches!(next, DaemonStatus::Error(_)));
    }

    /// An app rebuilt while it runs is told so, in its own words. The
    /// daemon's reason code is not shown.
    #[test]
    fn a_rebuilt_app_is_told_why_it_was_refused() {
        for error in [
            auth_denied("not_official_client"),
            HttpError::InvalidSession {
                reason: "exe_changed".to_string(),
            },
        ] {
            let DaemonStatus::Error(words) = classify(&error) else {
                panic!("a rebuilt app tries again");
            };
            assert_eq!(words, crate::refusal::words(RefusalReason::ExeChanged));
            assert!(!words.contains("exe_changed") && !words.contains("not_official"));
        }
    }

    #[test]
    fn invalid_session_routes_to_error() {
        // Token expiry and exe_changed pass: the next attempt asks again.
        let next = classify(&HttpError::InvalidSession {
            reason: "expired".to_string(),
        });
        assert!(matches!(next, DaemonStatus::Error(_)));
    }

    #[test]
    fn socket_unreachable_routes_to_error() {
        // The daemon restarting, or its socket missing.
        let next = classify(&HttpError::Other(
            "Daemon HTTP listener not running. Start the daemon first.".to_string(),
        ));
        assert!(matches!(next, DaemonStatus::Error(_)));
    }

    #[test]
    fn a_dropped_stream_pings_at_once_while_connected() {
        let mut state = ConnectionState::default();
        update(&mut state, Input::Reached);
        assert_eq!(
            update(&mut state, Input::StreamDropped).effects,
            [Effect::Ping]
        );
        state.status = DaemonStatus::Error("gone".into());
        assert!(update(&mut state, Input::StreamDropped).effects.is_empty());
    }

    #[test]
    fn a_failure_that_says_the_daemon_is_gone_is_told_apart() {
        assert!(says_unreachable(
            "The clip could not be made: Daemon HTTP listener not running. Start the daemon first."
        ));
        assert!(says_unreachable(
            "Connection failed: connection reset by peer"
        ));
        assert!(says_unreachable("Request failed: connection closed"));
        assert!(!says_unreachable("The note could not be saved: disk full"));
        assert!(!says_unreachable("Unknown voice"));
    }

    #[test]
    fn a_passing_failure_is_tried_again_and_a_refusal_is_not() {
        let mut state = ConnectionState::default();
        let failed = update(
            &mut state,
            Input::Failed(HttpError::Other("no socket".to_string())),
        );
        assert!(matches!(state.status, DaemonStatus::Error(_)));
        assert!(matches!(failed.effects[..], [Effect::RetryAfter(_)]));

        let blocked = update(&mut state, Input::Failed(refused()));
        assert!(matches!(state.status, DaemonStatus::Blocked(_)));
        assert_eq!(blocked, Outcome::default());
    }

    #[test]
    fn reaching_the_daemon_after_a_drop_is_a_reconnection() {
        let mut state = ConnectionState::default();
        assert!(update(&mut state, Input::Reached).reconnected);
        assert!(state.is_connected());
        // A keep-alive ping that answers is not.
        assert!(!update(&mut state, Input::Reached).reconnected);
        assert_eq!(update(&mut state, Input::Tick).effects, [Effect::Ping]);
        state.status = DaemonStatus::Error("gone".into());
        assert!(update(&mut state, Input::Tick).effects.is_empty());
        let retry = update(&mut state, Input::Retry);
        assert_eq!(state.status, DaemonStatus::Connecting);
        assert_eq!(retry.effects, [Effect::Ping]);
    }

    /// The window shows the Connection page from the first failure until the
    /// daemon answers, and not while it tries again in between.
    #[test]
    fn the_daemon_is_down_from_a_failure_until_it_answers() {
        let mut state = ConnectionState::default();
        assert!(!state.is_down(), "not before the first answer");
        update(&mut state, Input::Retry);
        assert!(!state.is_down());
        update(
            &mut state,
            Input::Failed(HttpError::Other("no socket".into())),
        );
        assert!(state.is_down());
        update(&mut state, Input::Retry);
        assert_eq!(state.status, DaemonStatus::Connecting);
        assert!(state.is_down(), "trying again doesn't bring the pages back");
        update(&mut state, Input::Reached);
        assert!(!state.is_down());
        update(&mut state, Input::Refused("user_denied".into()));
        assert!(state.is_down());
        update(&mut state, Input::RetryAuthorization);
        assert!(state.is_down());
        update(&mut state, Input::Checked(Ok(())));
        assert!(!state.is_down());
        update(
            &mut state,
            Input::Checked(Err(HttpError::Other("gone".into()))),
        );
        assert!(state.is_down());
    }

    #[test]
    fn retrying_authorization_asks_again_from_scratch() {
        let mut state = ConnectionState::default();
        update(
            &mut state,
            Input::Refused("auth_denied (user_denied)".into()),
        );
        assert_eq!(
            state.status,
            DaemonStatus::Blocked(crate::refusal::words(RefusalReason::UserDenied))
        );
        let retry = update(&mut state, Input::RetryAuthorization);
        assert_eq!(state.status, DaemonStatus::Connecting);
        assert_eq!(
            retry.effects,
            [Effect::ForgetSession, Effect::Resubscribe, Effect::Ping]
        );
    }

    #[test]
    fn a_status_check_only_shows_the_status() {
        let mut state = ConnectionState::default();
        assert_eq!(
            update(&mut state, Input::Checked(Ok(()))),
            Outcome::default()
        );
        assert!(state.is_connected());
        let failed = update(
            &mut state,
            Input::Checked(Err(HttpError::Other("gone".into()))),
        );
        assert_eq!(failed, Outcome::default());
        assert!(matches!(state.status, DaemonStatus::Error(_)));
    }

    /// On Windows the app starts the daemon itself, then tries it a moment
    /// later.
    #[test]
    fn start_the_service_starts_it_then_tries_it() {
        let mut state = ConnectionState::default();
        assert_eq!(
            update(&mut state, Input::StartDaemon).effects,
            vec![Effect::StartDaemon, Effect::RetryAfter(DAEMON_START_WAIT)]
        );
        assert_eq!(state.status, DaemonStatus::Connecting);
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_the_fix_is_to_start_it_here() {
        let state = ConnectionState::default();
        assert_eq!(fix(&state), Some(Fix::Launch));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_fix_follows_the_status_and_the_agent() {
        let mut state = ConnectionState::default();
        assert!(matches!(fix(&state), Some(Fix::Start { .. })));
        state.agent = Some(AgentStatus::RequiresApproval);
        assert_eq!(fix(&state), Some(Fix::TurnOn));
        state.agent = Some(AgentStatus::NotRegistered);
        assert_eq!(fix(&state), Some(Fix::Register));
        state.agent = Some(AgentStatus::Enabled);
        assert_eq!(
            fix(&state),
            Some(Fix::Start {
                command: start_command()
            })
        );
        state.status = DaemonStatus::Blocked("user_denied".into());
        assert_eq!(
            fix(&state),
            Some(Fix::Reauthorize {
                restart: restart_command()
            })
        );
        state.status = DaemonStatus::Connecting;
        assert_eq!(fix(&state), None);
        state.status = DaemonStatus::Connected;
        assert_eq!(fix(&state), None);

        // While it tries again after a refusal, the fix is the refusal's.
        let mut state = ConnectionState::default();
        update(&mut state, Input::Refused("user_denied".into()));
        update(&mut state, Input::RetryAuthorization);
        assert_eq!(state.status, DaemonStatus::Connecting);
        assert!(matches!(fix(&state), Some(Fix::Reauthorize { .. })));
    }

    /// The first answer asks for the daemon's build, once per launch, and a
    /// build other than the app's restarts the agents.
    #[test]
    fn a_daemon_of_another_build_is_restarted_once() {
        let mut state = ConnectionState {
            app_commit: "aaa".into(),
            ..ConnectionState::default()
        };
        assert_eq!(
            update(&mut state, Input::Reached).effects,
            [Effect::ReadDaemonBuild]
        );
        assert!(update(&mut state, Input::Reached).effects.is_empty());
        update(&mut state, Input::Failed(refused()));
        assert!(
            update(&mut state, Input::Reached).effects.is_empty(),
            "once per launch, not per reconnection"
        );
        assert_eq!(
            update(&mut state, Input::DaemonBuild(Some("bbb".into()))).effects,
            [Effect::RestartAgents]
        );
        assert_eq!(
            update(&mut state, Input::DaemonBuild(None)).effects,
            [Effect::RestartAgents],
            "older than the field"
        );
        assert!(
            update(&mut state, Input::DaemonBuild(Some("aaa".into())))
                .effects
                .is_empty()
        );
    }

    /// An app that doesn't know its own build asks nothing.
    #[test]
    fn an_app_of_unknown_build_compares_nothing() {
        let mut state = ConnectionState::default();
        assert!(update(&mut state, Input::Reached).effects.is_empty());
        assert!(!builds_differ("", Some("bbb")));
        assert!(!builds_differ("", None));
    }

    #[test]
    fn the_buttons_ask_for_their_work() {
        let mut state = ConnectionState::default();
        assert_eq!(
            update(&mut state, Input::Register).effects,
            [Effect::RegisterAgents]
        );
        assert_eq!(
            update(&mut state, Input::OpenLoginItems).effects,
            [Effect::OpenLoginItems]
        );
        update(&mut state, Input::AgentRead(AgentStatus::Enabled));
        assert_eq!(state.agent, Some(AgentStatus::Enabled));
    }
}
