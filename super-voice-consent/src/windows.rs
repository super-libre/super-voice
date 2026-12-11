// SPDX-License-Identifier: GPL-3.0-only
//! Super Voice consent dialog on Windows: a task dialog
//! (`TaskDialogIndirect`), the system's own, which the daemon spawns when an
//! app asks for a token.
//!
//! It asks what the Linux dialog asks, in the same words where it can
//! ([`crate::request`]): the program asking, where it is, what the grant
//! would allow, and Allow or Deny. The answer goes to stdout as on Linux.
//!
//! The program is named by its file name, which Windows vouches for, and
//! never by the name it gives in its request or keeps in its version
//! resource, which any program can set to anything: "Super Voice CLI" from
//! a stranger's copy would read as Super Voice's own.
//!
//! Deny is the default button, so an Enter meant for another window never
//! grants access. Closing the dialog, or Escape, is `dismissed`: the user
//! walked away, which the daemon does not remember as a refusal. The dialog
//! stays on top of other windows, since the daemon that starts it has no
//! window for it to come up in front of.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use super_voice_shared::SUPER_VOICE;
use super_voice_shared::consent::contract::{self, ALLOW, DENY, DISMISSED};
use windows_sys::Win32::Foundation::{HWND, LPARAM, S_OK, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDF_ALLOW_DIALOG_CANCELLATION, TDF_USE_HICON_MAIN,
    TDN_CREATED, TaskDialogIndirect,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, LoadIconW, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos,
};

use crate::request::{
    ALLOW_LABEL, ALLOWS_HEADING, Caller, DENY_LABEL, DISMISS_AFTER, Request, WEB_CAVEAT,
};

/// The title bar's text: who is asking the question.
const WINDOW_TITLE: &str = "Super Voice";

/// The id `TaskDialogIndirect` answers when Allow is picked.
const ALLOW_ID: i32 = 100;
/// The id it answers when Deny is picked.
const DENY_ID: i32 = 101;

/// The icon resource `build.rs` embeds: Super Voice's icon.
const ICON_ID: u16 = 1;

/// Set by whichever answer is written first: the user's, the timer's or the
/// test timer's. The daemon reads one line, so only one may be.
static DECIDED: AtomicBool = AtomicBool::new(false);

/// Write `decision` to stdout, unless an answer has been written already.
/// Returns whether this one was.
fn answer(decision: &str) -> bool {
    if DECIDED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return false;
    }
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{decision}");
    let _ = stdout.flush();
    true
}

/// `text` as a NUL-terminated UTF-16 string, as Win32 takes it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Who asks, as the question names it: a program by its file name, a web
/// page by the origin its browser reported.
fn caller_name(caller: &Caller) -> String {
    match caller {
        Caller::Native { exe_path, .. } => std::path::Path::new(exe_path).file_name().map_or_else(
            || exe_path.clone(),
            |name| name.to_string_lossy().into_owned(),
        ),
        Caller::Web { origin } => origin.clone(),
    }
}

/// The dialog's question, naming who asks.
fn question(request: &Request) -> String {
    format!("Allow {} to use Super Voice?", caller_name(&request.caller))
}

/// The dialog's body: where the program is, and what the grant would allow.
fn content(request: &Request) -> String {
    let mut content = String::new();
    if let Some(line) = request.caller.identity_line() {
        content.push_str(&line);
        content.push_str("\n\n");
    }
    content.push_str(ALLOWS_HEADING);
    for line in request.allows() {
        content.push_str("\n• ");
        content.push_str(line);
    }
    content
}

/// Put the dialog on top of other windows once it exists. Windows lets a
/// process without the foreground take it only in some cases, so the
/// dialog is made topmost as well, which needs no permission.
unsafe extern "system" fn on_event(
    hwnd: HWND,
    notification: u32,
    _: WPARAM,
    _: LPARAM,
    _: isize,
) -> i32 {
    if i32::try_from(notification) == Ok(TDN_CREATED) {
        // SAFETY: `hwnd` is the dialog's own window, alive for this call.
        unsafe {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            SetForegroundWindow(hwnd);
        }
    }
    S_OK
}

/// Show the dialog and return the user's answer.
fn ask(request: &Request) -> &'static str {
    let window_title = wide(WINDOW_TITLE);
    let instruction = wide(&question(request));
    let content = wide(&content(request));
    let footer = wide(WEB_CAVEAT);
    let allow = wide(ALLOW_LABEL);
    let deny = wide(DENY_LABEL);
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: ALLOW_ID,
            pszButtonText: allow.as_ptr(),
        },
        TASKDIALOG_BUTTON {
            nButtonID: DENY_ID,
            pszButtonText: deny.as_ptr(),
        },
    ];

    // SAFETY: every pointer the config holds is to a string or array above,
    // which outlive the call; `TaskDialogIndirect` reads them and keeps none.
    let mut config: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
    config.cbSize = u32::try_from(std::mem::size_of::<TASKDIALOGCONFIG>()).unwrap_or(u32::MAX);
    // SAFETY: the module handle of this process's own executable.
    config.hInstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    config.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_HICON_MAIN;
    // SAFETY: loads the icon `build.rs` embedded, by its id; a null handle,
    // when it is missing, shows no icon.
    config.Anonymous1.hMainIcon =
        unsafe { LoadIconW(config.hInstance, usize::from(ICON_ID) as *const u16) };
    config.pszWindowTitle = window_title.as_ptr();
    config.pszMainInstruction = instruction.as_ptr();
    config.pszContent = content.as_ptr();
    config.cButtons = u32::try_from(buttons.len()).unwrap_or(0);
    config.pButtons = buttons.as_ptr();
    config.nDefaultButton = DENY_ID;
    if matches!(request.caller, Caller::Web { .. }) {
        config.pszFooter = footer.as_ptr();
    }
    config.pfCallback = Some(on_event);

    let mut picked = 0;
    // SAFETY: `config` is filled in above, and `picked` is a valid out
    // pointer; the other two out pointers may be null.
    let result = unsafe {
        TaskDialogIndirect(
            &raw const config,
            &raw mut picked,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result != S_OK {
        log::warn!("the consent dialog could not be shown: HRESULT {result:#x}");
        return DISMISSED;
    }
    match picked {
        ALLOW_ID => ALLOW,
        DENY_ID => DENY,
        _ => DISMISSED,
    }
}

/// Dismiss the dialog if nobody has decided within [`DISMISS_AFTER`]. Like
/// Linux's, it only ever denies, so it is in every build.
fn spawn_dismiss_timer() {
    std::thread::spawn(|| {
        std::thread::sleep(DISMISS_AFTER);
        if answer(DISMISSED) {
            std::process::exit(0);
        }
    });
}

/// Allow after `SUPER_VOICE_AUTH_AUTO_APPROVE_AFTER_MS` milliseconds, for a
/// test that wants to see the dialog. Compiled out of release builds, as on
/// Linux: a shipped consent gate must never approve itself.
#[cfg(debug_assertions)]
fn maybe_spawn_auto_approve_timer() {
    let var = SUPER_VOICE.env(contract::AUTO_APPROVE_AFTER_MS);
    let Some(ms) = std::env::var(&var).ok().and_then(|ms| ms.parse().ok()) else {
        return;
    };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        if answer(ALLOW) {
            std::process::exit(0);
        }
    });
}

/// Release builds never auto-approve — the env-var bypass is debug/test only.
#[cfg(not(debug_assertions))]
fn maybe_spawn_auto_approve_timer() {
    let _ = (&SUPER_VOICE, contract::AUTO_APPROVE_AFTER_MS);
}

pub fn main() {
    super_voice_shared::logging::init();
    spawn_dismiss_timer();
    maybe_spawn_auto_approve_timer();
    let decision = ask(&Request::from_env());
    answer(decision);
}

#[cfg(test)]
mod tests {
    use super::{content, question};
    use crate::request::{Caller, Request};

    /// The question names the program by its file name, whatever name it
    /// gives; the body says where it is and what it would be allowed, a
    /// bullet a line.
    #[test]
    fn the_program_is_named_by_its_file_name() {
        let request = Request {
            app_name: "Super Voice CLI".into(),
            scopes: vec!["speak".into()],
            caller: Caller::Native {
                exe_path: r"C:\Users\ana\Notes\notes.exe".into(),
                flatpak_app_id: None,
            },
        };
        assert_eq!(question(&request), "Allow notes.exe to use Super Voice?");
        assert_eq!(
            content(&request),
            "Executable:  C:\\Users\\ana\\Notes\\notes.exe\n\n\
             This will allow it to:\n\
             • Play synthesized speech through your speakers\n\
             • Interrupt or stop speech this or another app started"
        );
    }

    /// A web page is named by its origin.
    #[test]
    fn a_web_page_is_named_by_its_origin() {
        let request = Request {
            app_name: "Notes".into(),
            scopes: vec![],
            caller: Caller::Web {
                origin: "https://example.com".into(),
            },
        };
        assert_eq!(
            question(&request),
            "Allow https://example.com to use Super Voice?"
        );
    }
}
