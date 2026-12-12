// SPDX-License-Identifier: GPL-3.0-only
//! The daemon's sign-in task on Windows: what starts it when the user signs
//! in, and again when it stops, as the systemd user unit does on Linux and
//! the launch agent on macOS.
//!
//! It is a Task Scheduler task of the user's own, registered with no admin
//! rights. Its program is the daemon beside the CLI that registers it. It
//! runs while the user is signed in, at normal priority (a task's default
//! is below normal), and never more than one at a time.
//!
//! It runs the daemon's program as its supervisor (`--supervise`, see
//! `super_voice_daemon::supervise`), which runs the daemon and starts it
//! again a second after it exits, as systemd does on Linux. Task
//! Scheduler's own "restart on failure" restarts a task that failed to
//! start, never one whose program exited or was ended, so besides starting
//! at sign-in the task starts once a minute: while the supervisor runs,
//! those starts do nothing, and a supervisor that was ended is back within
//! a minute.
//!
//! The installer registers it with `voice service register`, and the
//! uninstaller removes it with `voice service unregister`.

use std::path::Path;
use std::process::{Command, Output};

use anyhow::{Context as _, Result, bail};

/// The task's name in Task Scheduler's root folder, which is where a user
/// with no admin rights can register one.
pub const NAME: &str = "Super Voice";

/// What Task Scheduler says about the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// There is no such task.
    NotRegistered,
    /// Registered, and the daemon is running.
    Running,
    /// Registered and not running now: it starts within a minute.
    Ready,
    /// Registered and switched off in Task Scheduler.
    Disabled,
}

/// Register the task for `daemon`, in place of any task of the same name,
/// and start it now. A daemon the task already runs is ended first, so an
/// update's daemon takes its place.
///
/// # Errors
/// When Task Scheduler refuses the task, or does not start it.
pub fn register(daemon: &Path) -> Result<()> {
    if status() == Status::Running {
        end_and_wait();
    }
    let user = user()?;
    let xml = definition(daemon, &user, &start_boundary());
    let file = std::env::temp_dir().join(format!("super-voice-task-{}.xml", std::process::id()));
    std::fs::write(&file, utf16_with_bom(&xml))
        .with_context(|| format!("write {}", file.display()))?;
    let created = schtasks(&[
        "/Create",
        "/TN",
        NAME,
        "/XML",
        &file.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&file);
    must(&created?, "register the sign-in task")?;
    start()
}

/// End the daemon the task started, and remove the task. Nothing to do when
/// it is not registered.
///
/// # Errors
/// When Task Scheduler does not remove it.
pub fn unregister() -> Result<()> {
    if status() == Status::NotRegistered {
        return Ok(());
    }
    let _ = schtasks(&["/End", "/TN", NAME]);
    must(
        &schtasks(&["/Delete", "/TN", NAME, "/F"])?,
        "remove the sign-in task",
    )
}

/// Start the daemon through its task now.
///
/// # Errors
/// When the task is not registered, or Task Scheduler does not start it.
pub fn start() -> Result<()> {
    must(&schtasks(&["/Run", "/TN", NAME])?, "start the sign-in task")
}

/// End the daemon the task started. It starts again within a minute, or
/// with [`start`].
///
/// # Errors
/// When the task is not registered.
pub fn end() -> Result<()> {
    must(&schtasks(&["/End", "/TN", NAME])?, "end the sign-in task")
}

/// End the daemon the task started and start it again, as `systemctl
/// restart` does.
///
/// # Errors
/// When the task is not registered, or Task Scheduler does not start it.
pub fn restart() -> Result<()> {
    end_and_wait();
    start()
}

/// How long [`end_and_wait`] waits for Task Scheduler to see the task's
/// program gone.
const END_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// End the task's program, and wait until Task Scheduler no longer counts
/// it as running: `/End` returns before that, and a `/Run` then is ignored,
/// since the task runs one at a time.
fn end_and_wait() {
    let _ = schtasks(&["/End", "/TN", NAME]);
    let deadline = std::time::Instant::now() + END_WAIT;
    while status() == Status::Running && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// What Task Scheduler says about the task now.
#[must_use]
pub fn status() -> Status {
    match schtasks(&["/Query", "/TN", NAME, "/FO", "CSV", "/NH"]) {
        Ok(out) if out.status.success() => parse_status(&String::from_utf8_lossy(&out.stdout)),
        _ => Status::NotRegistered,
    }
}

/// The status in `schtasks /Query /FO CSV /NH`'s line for the task:
/// `"\Super Voice","<next run>","<status>"`. The status is in the system's
/// language; "Running" and "Disabled" are matched in English, and anything
/// else counts as ready.
fn parse_status(csv: &str) -> Status {
    let Some(line) = csv.lines().find(|line| !line.trim().is_empty()) else {
        return Status::NotRegistered;
    };
    let field = line
        .rsplit(',')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches('"');
    match field {
        "Running" => Status::Running,
        "Disabled" => Status::Disabled,
        _ => Status::Ready,
    }
}

/// The signed-in user, as `DOMAIN\name`, whom the task runs as.
fn user() -> Result<String> {
    let name = std::env::var("USERNAME").context("USERNAME is not set")?;
    Ok(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{name}"),
        _ => name,
    })
}

/// When the once-a-minute trigger begins: midnight yesterday, as Task
/// Scheduler writes a local time (`2026-12-10T00:00:00`). Task Scheduler
/// reads it as local time, and today's date in UTC may still be tomorrow
/// there, which would hold the trigger back until then: a day earlier is in
/// the past in every time zone.
fn start_boundary() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (year, month, day) = civil_from_days((now / 86_400).saturating_sub(1));
    format!("{year:04}-{month:02}-{day:02}T00:00:00")
}

/// The calendar date `days` days after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// The task, in Task Scheduler's XML: for `user`, at sign-in and once a
/// minute from `start_boundary`, running `daemon` in its own folder.
fn definition(daemon: &Path, user: &str, start_boundary: &str) -> String {
    let folder = daemon.parent().unwrap_or(daemon);
    let (daemon, folder, user) = (
        escape(&daemon.to_string_lossy()),
        escape(&folder.to_string_lossy()),
        escape(user),
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts Super Voice's service when you sign in, and again if it stops.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
    <TimeTrigger>
      <Enabled>true</Enabled>
      <StartBoundary>{start_boundary}</StartBoundary>
      <Repetition>
        <Interval>PT1M</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
    </TimeTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{daemon}"</Command>
      <Arguments>--supervise</Arguments>
      <WorkingDirectory>{folder}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// `text` with XML's special characters escaped.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `text` as UTF-16 little-endian with a byte order mark, the encoding the
/// task's XML declares.
fn utf16_with_bom(text: &str) -> Vec<u8> {
    std::iter::once(0xFEFF_u16)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Run `schtasks.exe` with `args`, with no console window.
fn schtasks(args: &[&str]) -> Result<Output> {
    let mut command = Command::new("schtasks.exe");
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// `CREATE_NO_WINDOW`.
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    command.output().context("run schtasks.exe")
}

/// `Ok` when `out` is a success, else what `schtasks` said, for `what`.
fn must(out: &Output, what: &str) -> Result<()> {
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.trim();
    if said.is_empty() {
        bail!("could not {what}");
    }
    bail!("could not {what}: {said}");
}

#[cfg(test)]
mod tests {
    use super::{Status, civil_from_days, definition, parse_status, utf16_with_bom};
    use std::path::Path;

    #[test]
    fn the_task_runs_the_daemon_at_sign_in_and_every_minute() {
        let xml = definition(
            Path::new(r"C:\Users\ana\AppData\Local\Programs\super-voice\super-voice-daemon.exe"),
            r"PC\ana",
            "2026-12-11T00:00:00",
        );
        assert!(xml.contains(
            r#"<Command>"C:\Users\ana\AppData\Local\Programs\super-voice\super-voice-daemon.exe"</Command>"#
        ));
        // Only Windows reads `\` as a separator.
        #[cfg(windows)]
        assert!(xml.contains(
            r"<WorkingDirectory>C:\Users\ana\AppData\Local\Programs\super-voice</WorkingDirectory>"
        ));
        assert!(xml.contains(r"<UserId>PC\ana</UserId>"));
        assert!(xml.contains("<Arguments>--supervise</Arguments>"));
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<Interval>PT1M</Interval>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<Priority>4</Priority>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
    }

    #[test]
    fn a_path_is_escaped_in_the_xml() {
        let xml = definition(Path::new(r"C:\A & B\d.exe"), "ana", "2026-12-11T00:00:00");
        assert!(xml.contains(r#"<Command>"C:\A &amp; B\d.exe"</Command>"#));
    }

    #[test]
    fn the_xml_is_utf16_with_a_byte_order_mark() {
        assert_eq!(utf16_with_bom("<a"), [0xFF, 0xFE, b'<', 0, b'a', 0]);
    }

    #[test]
    fn the_status_is_read_from_the_query_line() {
        assert_eq!(
            parse_status("\r\n\"\\Super Voice\",\"N/A\",\"Running\"\r\n"),
            Status::Running
        );
        assert_eq!(
            parse_status("\"\\Super Voice\",\"12/11/2026 1:40:00 PM\",\"Ready\""),
            Status::Ready
        );
        assert_eq!(
            parse_status("\"\\Super Voice\",\"N/A\",\"Disabled\""),
            Status::Disabled
        );
        assert_eq!(parse_status(""), Status::NotRegistered);
    }

    #[test]
    fn days_since_1970_are_a_calendar_date() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_433), (2025, 12, 11));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }
}
