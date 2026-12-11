// SPDX-License-Identifier: GPL-3.0-only
//! `voice`: Super Voice's command-line client. Talks to the daemon over the
//! HTTP protocol on its Unix socket.
//!
//! Each feature's commands are under its own subcommand — `voice record` for
//! speech to text, `voice speak` for text to speech — and what the daemon has
//! once is at the top: `ping`, `status`, `updates`, `logout`.
//! `assistant-hook` is for an AI assistant's hooks that can only run a
//! command.
//!
//! Auth flow is delegated to `super_voice_shared::daemon::session`, the
//! shared client-side session helper. Each client (CLI, app,
//! applet) keeps its token in a file of its own, named by its `AppId`; the
//! CLI's is `$XDG_STATE_HOME/super-voice/clients/super-voice-cli.json`. One
//! token serves both features.
//!
//! `session::with_token` handles cache-hit, consent-popup-on-miss, and
//! `invalid_session` retry transparently — handlers below just write
//! the network call and propagate the daemon's error string.
//!
//! For tests / CI: set `SUPER_VOICE_AUTO_APPROVE=1` in the daemon's
//! environment so the consent popup is bypassed and `/auth/request`
//! auto-approves.

use anyhow::{Context, Result, anyhow};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use std::io::Read;
use std::path::PathBuf;
use super_voice_shared::daemon::http_client::{self, TranscribeOptions};
use super_voice_shared::daemon::session::{self, AppId};
use super_voice_shared::models::assistants::AssistantId;
use super_voice_shared::models::contexts::ExtraContext;
use super_voice_shared::validation::get_http_socket_path;

mod assistant_hook;
mod audio_file;
#[cfg(target_os = "macos")]
mod hotkey;
#[cfg(target_os = "macos")]
mod service;
#[cfg(windows)]
#[path = "service_windows.rs"]
mod service;

const APP_ID: AppId = super_voice_shared::daemon::session::app_id("super-voice-cli");
const APP_NAME: &str = "Super Voice CLI";
/// Both features' commands run on one token, so it asks for both.
const SCOPES: &[&str] = &["transcribe", "speak", "status"];
/// The commands that read or change a setting take `settings` too:
/// `assistant-hook`, which reads its assistant's key, and `updates`. Only
/// those, so a CLI that is not the one installed beside the daemon asks the
/// user for `settings` only when it needs it. The token it gets covers the
/// other commands as well.
const SETTINGS_SCOPES: &[&str] = &["transcribe", "speak", "status", "settings"];
/// `voice speak --output` takes `synthesize` too, to have the audio back.
/// Only it, so the CLI asks the user for that scope only when it needs it.
const SYNTHESIZE_SCOPES: &[&str] = &["transcribe", "speak", "status", "synthesize"];
/// What the shortcut listener (`voice hotkey`) asks for, under its own
/// identity: to record (`transcribe`) and read aloud (`speak`), `status` to
/// know whether either is running, to read its keys (`settings`), and to
/// hear when they change (`daemon_status`, which [`HOTKEY_TOPICS`] needs). It
/// is an official client in the app bundle, so the daemon grants these
/// without a dialog.
#[cfg(any(target_os = "macos", test))]
const HOTKEY_SCOPES: &[&str] = &["transcribe", "speak", "status", "settings", "daemon_status"];
/// The events the shortcut listener follows: `settings_changed` is one.
#[cfg(any(target_os = "macos", test))]
const HOTKEY_TOPICS: &[&str] = &["daemon_status_changed"];

fn main() -> Result<()> {
    // The CLI previously had no logging at all; initialize it like the other
    // binaries (RUST_LOG wins, else Info) (Tier 2 #6).
    super_voice_shared::logging::init();

    let matches = build_cli().get_matches();

    let socket_path = matches
        .get_one::<PathBuf>("socket")
        .cloned()
        .unwrap_or_else(get_http_socket_path);

    // `hotkey` runs AppKit's event loop, which has to own the main thread, so
    // it is dispatched before any runtime exists and builds its own on worker
    // threads. Every other subcommand is one request and out.
    #[cfg(target_os = "macos")]
    if let Some(("hotkey", sub)) = matches.subcommand() {
        let binding = sub
            .get_one::<String>("key")
            .map_or(hotkey::DEFAULT_BINDING, String::as_str);
        if sub.get_flag("check") {
            return hotkey::check(binding);
        }
        return hotkey::run(socket_path, binding);
    }
    // Talks to launchd, or Task Scheduler, rather than the daemon, and needs
    // no runtime.
    #[cfg(any(target_os = "macos", windows))]
    if let Some(("service", sub)) = matches.subcommand() {
        return service::run(sub);
    }

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?
        .block_on(dispatch(&matches, socket_path))
}

#[allow(clippy::too_many_lines, reason = "one arm per subcommand")]
async fn dispatch(matches: &ArgMatches, socket_path: PathBuf) -> Result<()> {
    match matches.subcommand() {
        Some(("ping", _)) => {
            run_with_token(socket_path.clone(), |t| cmd_ping(socket_path.clone(), t))
                .await
                .context("ping failed")
        }
        Some(("status", _)) => {
            run_with_token(socket_path.clone(), |t| cmd_status(socket_path.clone(), t))
                .await
                .context("status failed")
        }
        Some(("record", sub)) if matches!(sub.subcommand(), Some(("stop", _))) => {
            run_with_token(socket_path.clone(), |t| cmd_stop(socket_path.clone(), t))
                .await
                .context("stop failed")
        }
        Some(("record", sub)) => {
            let write = sub.get_flag("write");
            let wait = sub.get_flag("wait");
            let stop_mode = sub.get_one::<String>("stop-mode").cloned();
            let context = record_context(sub);
            run_with_token(socket_path.clone(), |t| {
                cmd_record(
                    socket_path.clone(),
                    t,
                    write,
                    wait,
                    stop_mode.clone(),
                    context.clone(),
                )
            })
            .await
            .context("record failed")
        }
        // `--output`: into a file, through `POST /tts/synthesize`, which
        // plays nothing. That takes the `synthesize` scope too, since the
        // audio leaves the daemon.
        Some(("speak", sub)) if sub.contains_id("output") => {
            let out = sub
                .get_one::<PathBuf>("output")
                .cloned()
                .context("an output file is required")?;
            let text = read_text(sub)?;
            run_with_token_as(
                APP_ID,
                APP_NAME,
                SYNTHESIZE_SCOPES,
                socket_path.clone(),
                |t| audio_file::synthesize(socket_path.clone(), t, text.clone(), &out),
            )
            .await
            .context("speak failed")
        }
        Some(("speak", sub)) if matches!(sub.subcommand(), Some(("stop", _))) => {
            run_with_token(socket_path.clone(), |t| {
                cmd_speak_stop(socket_path.clone(), t)
            })
            .await
            .context("stop failed")
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Some(("speak", sub)) if sub.get_flag("read") => run_with_token(socket_path.clone(), |t| {
            cmd_speak_read(socket_path.clone(), t)
        })
        .await
        .context("speak failed"),
        Some(("speak", sub)) => {
            let text = read_text(sub)?;
            run_with_token(socket_path.clone(), |t| {
                cmd_speak(socket_path.clone(), t, text.clone())
            })
            .await
            .context("speak failed")
        }
        // `betas` is its one subcommand, and clap requires it.
        Some(("updates", sub)) => {
            let value = sub
                .subcommand_matches("betas")
                .and_then(|betas| betas.get_one::<String>("value").cloned());
            run_with_token_as(
                APP_ID,
                APP_NAME,
                SETTINGS_SCOPES,
                socket_path.clone(),
                |t| cmd_updates_betas(socket_path.clone(), t, value.clone()),
            )
            .await
            .context("updates betas failed")
        }
        Some(("transcribe", sub)) => {
            let file = sub
                .get_one::<PathBuf>("file")
                .cloned()
                .context("a file is required")?;
            run_with_token(socket_path.clone(), |t| {
                audio_file::transcribe(socket_path.clone(), t, &file)
            })
            .await
            .context("transcribe failed")
        }
        Some(("logout", _)) => cmd_logout(),
        Some(("assistant-hook", sub)) => {
            let assistant = assistant_of(sub)?;
            let event = sub
                .get_one::<String>("event")
                .context("an event is required")?;
            let plugin_version = sub.get_one::<String>("plugin-version").map(String::as_str);
            assistant_hook::run(socket_path, assistant, event, plugin_version).await;
            Ok(())
        }
        _ => {
            println!("Run with --help for usage.");
            Ok(())
        }
    }
}

/// The command-line interface. A function rather than inline in `main` so the
/// tests can parse the arguments the hotkey `LaunchAgent` is installed with.
#[allow(clippy::too_many_lines, reason = "one block per subcommand")]
fn build_cli() -> Command {
    platform_subcommands(
        Command::new("voice")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Super Voice: speech to text and text to speech")
        .arg(
            Arg::new("socket")
                .long("socket")
                .help("Path to the daemon HTTP Unix socket")
                .value_parser(value_parser!(PathBuf))
                .global(true),
        )
        .subcommand(Command::new("ping").about("Check that the daemon is reachable"))
        .subcommand(Command::new("status").about("Print each feature's model, device and state"))
        .subcommand(
            Command::new("record")
                .about("Start a recording, or stop the one in progress")
                .args_conflicts_with_subcommands(true)
                .subcommand(Command::new("stop").about("Stop the recording in progress"))
                .arg(
                    Arg::new("write")
                        .short('w')
                        .long("write")
                        .help("Type the transcription into the focused window when done")
                        .action(ArgAction::SetTrue),
                )
                .arg(
                    Arg::new("wait")
                        .long("wait")
                        .help("Hold the connection open and print the final transcription")
                        .action(ArgAction::SetTrue),
                )
                .arg(
                    Arg::new("stop-mode")
                        .long("stop-mode")
                        .help("Override the configured stop mode")
                        // Drive the accepted values from the shared wire-enum
                        // table so they can't drift from the daemon (Tier 2 #8).
                        .value_parser(clap::builder::PossibleValuesParser::new(
                            super_voice_shared::models::recording_stop_mode::RecordingStopMode::WIRE_VARIANTS
                                .iter()
                                .copied(),
                        )),
                )
                .arg(
                    Arg::new("prompt")
                        .long("prompt")
                        .value_name("TEXT")
                        .help(
                            "Context for this recording, added to your selected context: \
                             what you are about to talk about",
                        ),
                )
                .arg(
                    Arg::new("term")
                        .long("term")
                        .value_name("WORD")
                        .help(
                            "A word or name you may say, added to your selected context's \
                             vocabulary for this recording. Repeat it for more",
                        )
                        .action(ArgAction::Append),
                ),
        )
        .subcommand(read_arg(
            Command::new("speak")
                .about("Speak text with the active model")
                .args_conflicts_with_subcommands(true)
                .subcommand(Command::new("stop").about("Stop the speech now playing"))
                .arg(
                    Arg::new("output")
                        .long("output")
                        .short('o')
                        .value_name("FILE")
                        .help("Write the speech to this WAV file instead of playing it, and say how long it took")
                        .value_parser(value_parser!(PathBuf)),
                )
                .arg(
                    Arg::new("text")
                        .help("The text to speak; omit to read it from stdin. To speak the word \"stop\", put `--` before it")
                        .num_args(0..)
                        .trailing_var_arg(true),
                ), // No --voice/--language/--speed/--instructions: how the
                   // machine speaks is the user's configuration, not a flag on the
                   // thing that makes it talk. Set a voice with the app
                   // or `POST /tts/pipeline/{stage}/model/{model}/voice`.
        ))
        .subcommand(
            Command::new("transcribe")
                .about("Transcribe a WAV file with the active model")
                .long_about(
                    "Transcribe a WAV file with the active model, and say how long it took. \
                     The daemon takes about ten minutes of 16 kHz audio at a time, less at \
                     higher rates.",
                )
                .arg(
                    Arg::new("file")
                        .help("A WAV file: any rate, any number of channels, integer or float samples")
                        .required(true)
                        .value_parser(value_parser!(PathBuf)),
                ),
        )
        .subcommand(updates_command())
        .subcommand(
            Command::new("logout")
                .about("Forget the cached session token (forces re-consent next call)"),
        )
        .subcommand(assistant_hook::command()),
    )
}

/// `voice updates`: how Super Voice updates itself. `betas` prints or saves
/// whether updates include betas, the app's "Include betas". The installer
/// runs it to keep a beta install on betas, so with no value it prints the
/// setting alone.
fn updates_command() -> Command {
    use clap::builder::{PossibleValue, PossibleValuesParser};
    use super_voice_shared::models::update_beta_optin::UpdateBetaOptIn;
    let help = |value: UpdateBetaOptIn| match value {
        UpdateBetaOptIn::Auto => "Include betas while a beta is installed",
        UpdateBetaOptIn::Enabled => "Include betas",
        UpdateBetaOptIn::Disabled => "Include stable releases only",
    };
    let values = UpdateBetaOptIn::WIRE_VARIANTS.iter().map(|name| {
        let value = name
            .parse::<UpdateBetaOptIn>()
            .expect("a wire variant parses");
        PossibleValue::new(*name).help(help(value))
    });
    Command::new("updates")
        .about("How Super Voice updates itself")
        .subcommand_required(true)
        .subcommand(
            Command::new("betas")
                .about("Print or set whether updates include betas")
                .arg(
                    Arg::new("value")
                        .help("What to set it to. Omit it to print the setting")
                        .value_parser(PossibleValuesParser::new(values)),
                ),
        )
}

#[cfg(target_os = "macos")]
fn platform_subcommands(cli: Command) -> Command {
    cli.subcommand(hotkey::command())
        .subcommand(service::command())
}

/// On Windows the daemon binds the shortcuts itself, and a sign-in task runs
/// it.
#[cfg(windows)]
fn platform_subcommands(cli: Command) -> Command {
    cli.subcommand(service::command())
}

/// Nothing to add on Linux: the desktop environment binds the shortcuts there
/// and runs `voice record --write` and `voice speak --read` itself, and
/// systemd runs the daemon.
#[cfg(not(any(target_os = "macos", windows)))]
fn platform_subcommands(cli: Command) -> Command {
    cli
}

/// `voice speak --read`, which the desktop environment's shortcut runs: the
/// text to speech counterpart of `voice record --write`. On Linux the daemon
/// reads the selection and the clipboard from the Wayland session; on a Mac
/// it asks Accessibility or copies, and the listener (`voice hotkey`) runs
/// the same function on its Read aloud keys.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn read_arg(speak: Command) -> Command {
    speak.arg(
        Arg::new("read")
            .long("read")
            .help("Speak the selected or copied text, as the read method in the app says. If speech is playing, stop it instead")
            .action(ArgAction::SetTrue)
            .conflicts_with_all(["text", "output"]),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_arg(speak: Command) -> Command {
    speak
}

/// Thin wrapper over `session::with_token` that adapts its
/// `Result<T, String>` return into `anyhow::Result<T>` and supplies
/// the CLI's app identity. All commands route through here.
async fn run_with_token<F, Fut, T>(socket_path: PathBuf, op: F) -> Result<T>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = super_voice_shared::daemon::http_client::HttpResult<T>>,
{
    run_with_token_as(APP_ID, APP_NAME, SCOPES, socket_path, op).await
}

/// [`run_with_token`] under another app identity, asking for `scopes`. See
/// `hotkey::APP_ID`.
async fn run_with_token_as<F, Fut, T>(
    app_id: AppId,
    app_name: &str,
    scopes: &[&str],
    socket_path: PathBuf,
    op: F,
) -> Result<T>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = super_voice_shared::daemon::http_client::HttpResult<T>>,
{
    session::with_token(socket_path, app_id, app_name, scopes, op)
        .await
        .map_err(|e| anyhow!(e))
}

// -----------------------------------------------------------------------------
// Per-subcommand handlers
// -----------------------------------------------------------------------------
//
// Handlers return `Result<(), String>` to match the shape `session::with_token`
// expects. On `invalid_session` from the daemon the shared helper transparently
// re-runs consent and retries the op, so handlers don't need to classify
// auth-vs-non-auth errors themselves.

async fn cmd_ping(
    socket_path: PathBuf,
    token: String,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    let msg = http_client::ping(socket_path, &token).await?;
    println!("{msg}");
    Ok(())
}

async fn cmd_status(
    socket_path: PathBuf,
    token: String,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    let status = http_client::status(socket_path, &token).await?;
    for (feature, part, at_work, not_at_work) in [
        ("Speech to text", &status.stt, "recording", "not recording"),
        ("Text to speech", &status.tts, "speaking", "not speaking"),
    ] {
        println!("{feature}");
        println!("  Model:  {}", model_line(part));
        println!("  Device: {}", part.device);
        // Not "idle": that is a model asleep, which the Model line says.
        println!(
            "  State:  {}",
            if part.busy { at_work } else { not_at_work }
        );
    }
    Ok(())
}

/// What `voice status` says about a feature's model: the one selected, and
/// whether it is in memory.
///
/// With idle unload on, a selected model is out of memory most of the time,
/// and this said "(none loaded)" for it, as if nothing were selected.
fn model_line(part: &super_voice_shared::models::status::FeatureStatus) -> String {
    use super_voice_shared::models::protocol::ModelState;
    match (part.selected_model.as_deref(), part.model_state) {
        (Some(model), Some(ModelState::Loaded)) => model.to_string(),
        (Some(model), Some(ModelState::Idle)) => format!("{model} (asleep; loads when next used)"),
        (Some(model), Some(ModelState::NotLoaded)) => format!("{model} (not loaded)"),
        (None, Some(_)) => "(none selected)".to_string(),
        // A daemon older than `selected_model` and `model_state`.
        _ => part
            .current_model
            .clone()
            .unwrap_or_else(|| "(none loaded)".to_string()),
    }
}

/// The context `voice record --prompt` and `--term` add to the user's for
/// this recording, if they add any.
fn record_context(sub: &clap::ArgMatches) -> Option<ExtraContext> {
    let context = ExtraContext {
        prompt: sub.get_one::<String>("prompt").cloned().unwrap_or_default(),
        vocabulary: sub
            .get_many::<String>("term")
            .map_or_else(Vec::new, |terms| terms.cloned().collect()),
    };
    (!context.is_empty()).then_some(context)
}

async fn cmd_record(
    socket_path: PathBuf,
    token: String,
    write_mode: bool,
    wait: bool,
    stop_mode: Option<String>,
    context: Option<ExtraContext>,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    // Toggle behavior: probe `/v1/status` first. If a daemon-mic
    // capture is already in progress, this invocation acts as a stop
    // signal; otherwise we start a fresh recording. The daemon's
    // `/v1/stt/transcribe` endpoint refuses with `409 recording_in_progress`
    // when something is already running — the protocol places the
    // start-or-stop decision on the client (see
    // `docs/protocol/endpoints/v1/transcribe.md`).
    let status = http_client::status(socket_path.clone(), &token).await?;
    if status.stt.busy {
        return cmd_stop(socket_path, token).await;
    }

    let resp = http_client::transcribe(
        socket_path,
        &token,
        TranscribeOptions {
            write_mode,
            stop_mode,
            wait,
            // The CLI prints the final result (or fire-and-forgets); it does not
            // render incremental preview, so it never asks to stream it.
            stream_realtime: false,
            context,
        },
    )
    .await?;
    if resp.status != "success" {
        return Err(http_client::HttpError::Other(
            resp.message.unwrap_or_else(|| "record failed".to_string()),
        ));
    }
    // The daemon says a take heard no speech by its code; the words for it
    // are the CLI's own.
    if resp.heard_no_speech() {
        println!("(no speech detected)");
    } else if let Some(transcription) = resp.transcription {
        println!("{transcription}");
    } else if let Some(message) = resp.message {
        println!("{message}");
    } else {
        println!("Recording started.");
    }
    Ok(())
}

async fn cmd_stop(
    socket_path: PathBuf,
    token: String,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    let resp = http_client::transcribe_stop(socket_path, &token).await?;
    if resp.status != "success" {
        return Err(http_client::HttpError::Other(
            resp.message.unwrap_or_else(|| "stop failed".to_string()),
        ));
    }
    println!(
        "{}",
        resp.message
            .unwrap_or_else(|| "stop signal sent".to_string())
    );
    Ok(())
}

/// The text to speak: the trailing arguments, or all of stdin when none were
/// given. Reading stdin is what makes `... | voice speak` work, which is how a
/// shell pipeline reaches the daemon without a client of its own.
fn read_text(sub: &ArgMatches) -> Result<String> {
    let words: Vec<&str> = sub
        .get_many::<String>("text")
        .map_or_default(|v| v.map(String::as_str).collect());
    if !words.is_empty() {
        return Ok(words.join(" "));
    }
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .context("reading text from stdin")?;
    if buf.trim().is_empty() {
        return Err(anyhow!("no text given: pass it as arguments or on stdin"));
    }
    Ok(buf)
}

async fn cmd_speak(
    socket_path: PathBuf,
    token: String,
    text: String,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    // Not a toggle: a second `speak` deliberately preempts the first, which is
    // what "say this instead" means. Use `speak stop` to fall silent.
    let resp = super_voice_shared::tts::daemon::http_client::speak(socket_path, &token, &text)
        .await
        .map_err(said_plainly)?;
    report_speaking(resp)
}

/// Say that an utterance started, or why it did not.
fn report_speaking(
    resp: super_voice_shared::tts::models::protocol::DaemonResponse,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    if resp.status != "success" {
        return Err(http_client::HttpError::Other(
            resp.message.unwrap_or_else(|| "speak failed".to_string()),
        ));
    }
    // The daemon answers once the utterance is queued, while the device is
    // still playing it out, so the id is all there is to report.
    if let Some(id) = resp.utterance_id {
        println!("Speaking ({id}).");
    } else {
        println!("Speaking.");
    }
    Ok(())
}

/// `voice speak --read`: speak the selected or copied text, or stop. The
/// daemon reads it, from wherever the user's read method says. Pressed while
/// anything is speaking, the shortcut that runs this stops it rather than
/// reading again, the way `record` stops a recording. Without that, a long
/// passage could only be stopped from another command.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn cmd_speak_read(
    socket_path: PathBuf,
    token: String,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    let status = http_client::status(socket_path.clone(), &token).await?;
    if status.tts.busy {
        return cmd_speak_stop(socket_path, token).await;
    }
    let resp = super_voice_shared::tts::daemon::http_client::speak_read(socket_path, &token)
        .await
        .map_err(said_plainly)?;
    report_speaking(resp)
}

/// The refusals of `POST /tts/speak` and `POST /tts/speak/read` the user
/// fixes themselves, said plainly, without the error's code and status: what
/// to switch on, or what to select, in the daemon's words, and too much text in
/// this command's, since the daemon's message for it is its code. The
/// listener logs what this says too.
fn said_plainly(
    e: super_voice_shared::daemon::http_client::HttpError,
) -> super_voice_shared::daemon::http_client::HttpError {
    use super_voice_shared::daemon::http_client::{HttpError, error_code};
    use super_voice_shared::tts::daemon::http_client::is_text_too_long;
    use super_voice_shared::tts::models::protocol::ErrorCode;
    match error_code(&e) {
        Some(ErrorCode::NotAllowed | ErrorCode::SecureInput | ErrorCode::NothingToRead) => {
            HttpError::Other(e.user_message(&super_voice_shared::SUPER_VOICE))
        }
        _ if is_text_too_long(&e) => {
            HttpError::Other("Too much text to read. Try a shorter passage.".to_string())
        }
        _ => e,
    }
}

async fn cmd_speak_stop(
    socket_path: PathBuf,
    token: String,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    let resp =
        super_voice_shared::tts::daemon::http_client::speak_stop(socket_path, &token).await?;
    if resp.status != "success" {
        return Err(http_client::HttpError::Other(
            resp.message.unwrap_or_else(|| "stop failed".to_string()),
        ));
    }
    // Stopping when nothing is speaking is a success, not an error — so say
    // which of the two happened rather than claiming to have stopped something.
    match resp.utterance_id {
        Some(id) => println!("Stopped ({id})."),
        None => println!("Nothing was speaking."),
    }
    Ok(())
}

/// `voice updates betas [value]`: save `value` when given, then print the
/// setting, `auto`, `enabled` or `disabled`, on a line of its own.
async fn cmd_updates_betas(
    socket_path: PathBuf,
    token: String,
    value: Option<String>,
) -> super_voice_shared::daemon::http_client::HttpResult<()> {
    use super_voice_shared::daemon::http_client::transport;
    const PATH: &str = "/settings/update_beta_optin";
    let resp = match value {
        Some(value) => {
            transport::settings_post(
                socket_path,
                &token,
                PATH,
                &serde_json::json!({ "value": value }),
            )
            .await?
        }
        None => transport::settings_get(socket_path, &token, PATH).await?,
    };
    let setting = resp.update_beta_optin.ok_or_else(|| {
        http_client::HttpError::Other("the daemon answered without the setting".to_string())
    })?;
    println!("{setting}");
    Ok(())
}

/// The key the daemon made `assistant`, and where it reaches Super Voice's
/// MCP server with it. `None` when the daemon gave none, as for an assistant
/// not connected.
pub(crate) async fn assistant_access(
    socket_path: PathBuf,
    assistant: AssistantId,
) -> Option<(String, String)> {
    let body = assistant_key_body(socket_path, assistant).await.ok()?;
    Some((
        body["key"].as_str()?.to_string(),
        body["address"].as_str()?.to_string(),
    ))
}

/// `GET /assistants/{assistant}/key`, as the daemon answers it.
async fn assistant_key_body(
    socket_path: PathBuf,
    assistant: AssistantId,
) -> super_voice_shared::daemon::http_client::HttpResult<serde_json::Value> {
    let path = format!("/assistants/{assistant}/key");
    session::with_token(
        socket_path.clone(),
        APP_ID,
        APP_NAME,
        SETTINGS_SCOPES,
        |token| {
            let socket_path = socket_path.clone();
            let path = path.clone();
            async move {
                http_client::transport::get_json::<serde_json::Value>(socket_path, &token, &path)
                    .await
            }
        },
    )
    .await
}

/// The assistant `assistant-hook` names.
fn assistant_of(sub: &clap::ArgMatches) -> Result<AssistantId> {
    sub.get_one::<String>("assistant")
        .and_then(|id| id.parse::<AssistantId>().ok())
        .context("an assistant is required")
}

fn cmd_logout() -> Result<()> {
    session::forget(APP_ID).map_err(|e| anyhow!(e))?;
    println!("Cached session token removed. Next invocation will trigger re-consent.");
    Ok(())
}

#[cfg(test)]
mod tests {
    /// A refusal of `voice speak --read` the user fixes reads as the daemon's
    /// sentence; anything else keeps its code and status for the log.
    #[test]
    fn a_refusal_the_user_fixes_is_said_plainly() {
        use super::said_plainly;
        use super_voice_shared::daemon::http_client::HttpError;
        let said = |status: u16, code: &str, message: &str| {
            said_plainly(HttpError::Daemon {
                status,
                code: Some(code.to_string()),
                message: Some(message.to_string()),
            })
            .to_string()
        };
        assert_eq!(
            said(
                409,
                "not_allowed",
                "Super Voice is not allowed to read the selected text. \
                 Switch on Super Voice under Device Control."
            ),
            "Super Voice is not allowed to read the selected text. \
             Switch on Super Voice under Device Control."
        );
        assert_eq!(
            said(
                409,
                "secure_input",
                "Another app has secure keyboard entry on."
            ),
            "Another app has secure keyboard entry on."
        );
        assert_eq!(
            said(409, "nothing_to_read", "Nothing is selected."),
            "Nothing is selected."
        );
        // Too much text, by its code, and from a daemon older than the code.
        assert_eq!(
            said(400, "text_too_long", "text_too_long"),
            "Too much text to read. Try a shorter passage."
        );
        assert_eq!(
            said(400, "invalid_value", "text_too_long"),
            "Too much text to read. Try a shorter passage."
        );
        assert_eq!(
            said(400, "invalid_value", "empty_text"),
            "invalid_value: empty_text (HTTP 400)"
        );
        assert_eq!(
            said(500, "internal", "could_not_read"),
            "internal: could_not_read (HTTP 500)"
        );
        // Words that name a code are not the code.
        assert_eq!(
            said(500, "internal", "nothing_to_read"),
            "internal: nothing_to_read (HTTP 500)"
        );
        assert_eq!(
            said_plainly(HttpError::Other(
                "nothing_to_read: Nothing is selected. (HTTP 409)".to_string()
            ))
            .to_string(),
            "nothing_to_read: Nothing is selected. (HTTP 409)"
        );
    }

    /// A feature's status as a daemon reports it, for [`super::model_line`].
    fn part(
        selected_model: Option<&str>,
        model_state: Option<super_voice_shared::models::protocol::ModelState>,
        current_model: Option<&str>,
    ) -> super_voice_shared::models::status::FeatureStatus {
        super_voice_shared::models::status::FeatureStatus {
            device: "unknown".to_string(),
            model_loaded: current_model.is_some(),
            current_model: current_model.map(str::to_string),
            selected_model: selected_model.map(str::to_string),
            model_state,
            busy: false,
            can_type: None,
            can_record: None,
        }
    }

    #[test]
    fn status_names_the_selected_model_and_whether_it_is_in_memory() {
        use super::model_line;
        use super_voice_shared::models::protocol::ModelState;
        assert_eq!(
            model_line(&part(
                Some("whisper-tiny"),
                Some(ModelState::Loaded),
                Some("whisper-tiny")
            )),
            "whisper-tiny"
        );
        // What it said "(none loaded)" for.
        assert_eq!(
            model_line(&part(Some("whisper-tiny"), Some(ModelState::Idle), None)),
            "whisper-tiny (asleep; loads when next used)"
        );
        assert_eq!(
            model_line(&part(
                Some("whisper-tiny"),
                Some(ModelState::NotLoaded),
                None
            )),
            "whisper-tiny (not loaded)"
        );
        assert_eq!(
            model_line(&part(None, Some(ModelState::NotLoaded), None)),
            "(none selected)"
        );
    }

    /// A daemon older than the fields reports only the loaded model.
    #[test]
    fn status_from_an_older_daemon_reads_as_before() {
        use super::model_line;
        assert_eq!(
            model_line(&part(None, None, Some("whisper-tiny"))),
            "whisper-tiny"
        );
        assert_eq!(model_line(&part(None, None, None)), "(none loaded)");
    }

    use super::SCOPES;
    use super_voice_shared::daemon::scopes::is_known_scope;

    /// The CLI's requested scope set must be a subset of the daemon's shared
    /// catalog. Without this, a wire-scope rename in `scopes::known_scopes`
    /// would leave `SCOPES` requesting a token the daemon rejects, and the
    /// break would only surface at runtime as a failed `/auth/request`. Mirrors
    /// the consent binary's `scope_conformance` guard (audit 2 Tier 3 #33).
    #[test]
    fn requested_scopes_are_known() {
        for scope in SCOPES
            .iter()
            .chain(super::SETTINGS_SCOPES)
            .chain(super::HOTKEY_SCOPES)
        {
            assert!(
                is_known_scope(scope),
                "CLI requests scope `{scope}` that is not in scopes::known_scopes"
            );
        }
    }

    /// Reading an assistant's key or a setting asks for what every other
    /// command does, so its token serves them too, and `settings`, which
    /// their routes take.
    #[test]
    fn reading_a_setting_asks_for_settings_as_well() {
        let settings = super::SETTINGS_SCOPES;
        assert!(
            SCOPES.iter().all(|scope| settings.contains(scope)),
            "{settings:?}"
        );
        assert!(settings.contains(&"settings"));
        assert!(
            !SCOPES.contains(&"settings"),
            "only those commands ask for it"
        );
    }

    /// `voice updates betas` takes the setting's own values, or none to
    /// print it.
    #[test]
    fn updates_betas_takes_the_setting_s_values() {
        let value = |args: &[&str]| {
            let matches = super::build_cli()
                .try_get_matches_from(args)
                .expect("parses");
            let (_, updates) = matches.subcommand().expect("updates");
            let (_, betas) = updates.subcommand().expect("betas");
            betas.get_one::<String>("value").cloned()
        };
        assert_eq!(value(&["voice", "updates", "betas"]), None);
        for setting in ["auto", "enabled", "disabled"] {
            assert_eq!(
                value(&["voice", "updates", "betas", setting]).as_deref(),
                Some(setting)
            );
        }
        for args in [
            &["voice", "updates", "betas", "on"][..],
            &["voice", "updates", "betas", "Enabled"][..],
        ] {
            assert!(
                super::build_cli().try_get_matches_from(args).is_err(),
                "{args:?}"
            );
        }
    }

    /// `stop` belongs to a feature: `voice record stop` and `voice speak stop`.
    #[test]
    fn each_feature_has_its_own_stop() {
        for feature in ["record", "speak"] {
            let matches = super::build_cli()
                .try_get_matches_from(["voice", feature, "stop"])
                .expect("parses");
            let (name, sub) = matches.subcommand().expect("a subcommand");
            assert_eq!(name, feature);
            assert!(
                matches!(sub.subcommand(), Some(("stop", _))),
                "{feature} stop"
            );
        }
        assert!(
            super::build_cli()
                .try_get_matches_from(["voice", "stop"])
                .is_err(),
            "a bare `stop` would not say which feature to stop"
        );
    }

    /// Words after `speak` are the text, and `--` lets the text be the word
    /// "stop".
    #[test]
    fn speak_takes_its_text_from_the_rest_of_the_line() {
        let text = |args: &[&str]| {
            let matches = super::build_cli()
                .try_get_matches_from(args)
                .expect("parses");
            let (_, sub) = matches.subcommand().expect("speak");
            assert!(
                sub.subcommand().is_none(),
                "{args:?} is text, not a subcommand"
            );
            sub.get_many::<String>("text")
                .expect("text")
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(text(&["voice", "speak", "hello", "there"]), "hello there");
        assert_eq!(text(&["voice", "speak", "please", "stop"]), "please stop");
        assert_eq!(text(&["voice", "speak", "--", "stop"]), "stop");
    }

    /// The binding the installer writes parses. What is read is all the text
    /// there is, so it goes with neither text nor `stop`.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn speak_read_takes_no_text() {
        let matches = super::build_cli()
            .try_get_matches_from(["voice", "speak", "--read"])
            .expect("the COSMIC binding parses");
        let (_, sub) = matches.subcommand().expect("speak");
        assert!(sub.get_flag("read"));
        for args in [
            &["voice", "speak", "--read", "hello"][..],
            &["voice", "speak", "--read", "stop"][..],
        ] {
            assert!(
                super::build_cli().try_get_matches_from(args).is_err(),
                "{args:?}"
            );
        }
    }

    /// The binding the installer writes parses, and a recording's flags do
    /// not go with `record stop`.
    #[test]
    fn record_takes_its_flags_or_stop() {
        let matches = super::build_cli()
            .try_get_matches_from(["voice", "record", "--write"])
            .expect("the COSMIC binding parses");
        let (_, sub) = matches.subcommand().expect("record");
        assert!(sub.get_flag("write"));
        assert!(
            super::build_cli()
                .try_get_matches_from(["voice", "record", "--write", "stop"])
                .is_err()
        );
    }

    /// `--prompt` and each `--term` make the recording's own context, and
    /// a recording without them has none.
    #[test]
    fn record_takes_a_context_of_its_own() {
        let matches = super::build_cli()
            .try_get_matches_from([
                "voice",
                "record",
                "--wait",
                "--prompt",
                "About the release.",
                "--term",
                "agy",
                "--term",
                "Antigravity",
            ])
            .expect("the context flags parse");
        let (_, sub) = matches.subcommand().expect("record");
        let context = super::record_context(sub).expect("a context");
        assert_eq!(context.prompt, "About the release.");
        assert_eq!(context.vocabulary, ["agy", "Antigravity"]);

        let matches = super::build_cli()
            .try_get_matches_from(["voice", "record"])
            .expect("a bare record parses");
        let (_, sub) = matches.subcommand().expect("record");
        assert_eq!(super::record_context(sub), None);
    }

    /// The hotkey `LaunchAgent`'s arguments must parse. launchd restarts the
    /// listener whenever it exits, so arguments clap rejects would become a
    /// restart every few seconds with nothing listening — and the only symptom
    /// would be a shortcut that silently does nothing. Mirrors the daemon's
    /// `every_shipped_execstart_parses`.
    #[cfg(target_os = "macos")]
    #[test]
    fn hotkey_launch_agent_arguments_parse() {
        let args = hotkey_launch_agent_arguments();
        assert_eq!(args.get(1).map(String::as_str), Some("hotkey"));
        let matches = super::build_cli()
            .try_get_matches_from(&args)
            .expect("the hotkey LaunchAgent's arguments must parse");
        let (_, sub) = matches.subcommand().expect("a subcommand");
        let binding = sub.get_one::<String>("key").expect("--key has a value");
        super::hotkey::check(binding).expect("the default binding must be valid");
    }

    /// The `ProgramArguments` of the hotkey `LaunchAgent`.
    fn hotkey_launch_agent_arguments() -> Vec<String> {
        let plist = include_str!("../launchd/org.superlibre.super-voice.hotkey.plist");
        let array = plist
            .split("<key>ProgramArguments</key>")
            .nth(1)
            .and_then(|rest| rest.split("</array>").next())
            .expect("the plist has a ProgramArguments array");
        array
            .split("<string>")
            .skip(1)
            .filter_map(|s| s.split("</string>").next())
            .map(str::to_string)
            .collect()
    }

    /// The agent names no keys: the listener reads them from the daemon, and
    /// a binding baked in at bundle time could not be changed from the app.
    #[test]
    fn the_hotkey_agent_takes_its_keys_from_the_daemon() {
        assert_eq!(
            hotkey_launch_agent_arguments(),
            ["super-voice-cli", "hotkey"]
        );
    }

    /// The listener's token covers what a press of Read aloud asks: whether
    /// speech is playing, to speak the selection, and to stop.
    #[test]
    fn the_listener_may_read_aloud() {
        for scope in ["speak", "status", "transcribe", "settings"] {
            assert!(super::HOTKEY_SCOPES.contains(&scope), "{scope}");
        }
    }

    /// Both shortcuts' default keys register with `global-hotkey`, and as
    /// different keys, so the listener can hold both from the start.
    #[test]
    fn both_default_bindings_register_apart() {
        use global_hotkey::hotkey::HotKey;
        use super_voice_shared::models::hotkey::{self, Binding};
        use super_voice_shared::models::shortcuts::ShortcutId;

        let keys: Vec<HotKey> = ShortcutId::ALL
            .into_iter()
            .map(|shortcut| {
                let written: HotKey = hotkey::default_binding_for(shortcut)
                    .parse()
                    .expect("the default parses");
                // As the daemon stores it, too.
                let stored: HotKey = Binding::default_for(shortcut)
                    .to_string()
                    .parse()
                    .expect("the stored default parses");
                assert_eq!(written, stored);
                stored
            })
            .collect();
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[0].id(), keys[1].id());
    }

    /// The listener's token covers the events it follows.
    #[test]
    fn the_listener_may_follow_its_events() {
        use super_voice_shared::daemon::widget_subscription::uncovered_topic;
        assert_eq!(
            uncovered_topic(super::HOTKEY_SCOPES, super::HOTKEY_TOPICS),
            None
        );
    }

    /// The shared binding grammar, which the daemon and the apps check a
    /// binding with, reads every binding as `global-hotkey`'s parser does,
    /// which the listener registers it with: the same bindings accepted, with
    /// the same modifiers and key, and the same refused.
    #[test]
    fn the_shared_binding_grammar_is_global_hotkeys() {
        use global_hotkey::hotkey::{HotKey, Modifiers};
        use super_voice_shared::models::hotkey::{self, Binding};

        let mut samples: Vec<String> = [
            "",
            " ",
            "+",
            "ctrl+",
            "+space",
            "ctrl++space",
            "ctrl+alt+space",
            "ctrl+alt+shift+space",
            "Ctrl + Alt + Space",
            " space",
            "space ",
            "shift+ctrl",
            "ctrl",
            "shift+KeyQ+alt",
            "ctrl+a+b",
            "super",
            "super+space",
            "meta+r",
            "command+option+control+shift+F5",
            "OPTION+digit1",
            "ctrl+banana",
            "ctrl+ ",
            "ctrl+Super",
            "alt+Fn",
            "cmd+shift+KeyR",
            "ctrl+f35",
            "ctrl+F36",
            "ctrl+ß",
            "hyper+space",
            "ctrl+\\",
            "cmd+,",
        ]
        .map(str::to_string)
        .to_vec();
        // `cmdorctrl` is `cmd` only on a Mac; `global-hotkey` reads it as
        // `ctrl` elsewhere.
        if cfg!(target_os = "macos") {
            samples.push("CmdOrCtrl+Space".to_string());
        }
        for spelling in Binding::key_spellings() {
            samples.push(spelling.to_string());
            samples.push(spelling.to_lowercase());
            samples.push(format!("ctrl+shift+{spelling}"));
            samples.push(format!("alt + {}", spelling.to_lowercase()));
            samples.push(format!("{spelling}+ctrl"));
        }

        for sample in &samples {
            let ours = Binding::parse(sample);
            let theirs = sample.parse::<HotKey>();
            match (&ours, &theirs) {
                (Ok(ours), Ok(theirs)) => {
                    assert_eq!(ours.key(), theirs.key.to_string(), "key of `{sample}`");
                    let mods = ours.modifiers();
                    for (shared, global) in [
                        (hotkey::Modifiers::CONTROL, Modifiers::CONTROL),
                        (hotkey::Modifiers::OPTION, Modifiers::ALT),
                        (hotkey::Modifiers::SHIFT, Modifiers::SHIFT),
                        (hotkey::Modifiers::COMMAND, Modifiers::META),
                    ] {
                        assert_eq!(
                            mods.contains(shared),
                            theirs.mods.contains(global),
                            "modifiers of `{sample}`"
                        );
                    }
                }
                (Err(_), Err(_)) => {}
                _ => panic!("`{sample}`: ours {ours:?}, global-hotkey's {theirs:?}"),
            }
        }
        assert!(samples.len() > 1000, "every key is tried");
    }
}
