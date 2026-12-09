// SPDX-License-Identifier: GPL-3.0-only
//! Reading aloud: where the shortcut reads its text from (the selection or the
//! clipboard), and a test that reads it now. Linux only: the daemon reads the
//! Wayland session's selection.
//!
//! The choice shows once the daemon has stored it. The test's progress follows
//! the daemon's speaking events, as everything spoken does, so only a refusal
//! comes back here.

use super_voice_shared::daemon::http_client::{HttpError, error_code};
use super_voice_shared::models::read_method::ReadMethod;
use super_voice_shared::tts::daemon::http_client::is_text_too_long;
use super_voice_shared::tts::models::protocol::ErrorCode;

use crate::daemon::client::v1::speak::speak_read_command;
use crate::daemon::client::{get_read_method, set_read_method};

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Read where the text comes from: the page was opened, or the daemon
    /// said it changed.
    Load,
    /// What the daemon has; its default when it couldn't say.
    Loaded(ReadMethod),
    /// The user picked where the text comes from.
    Pick(ReadMethod),
    /// The daemon stored it, or why not.
    Saved(Result<ReadMethod, String>),
    /// Read the text aloud now.
    Test,
    /// The daemon refused the test.
    TestFailed(TestError),
}

/// Why the daemon read nothing aloud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestError {
    /// No text where the read method looks: the daemon's `nothing_to_read`
    /// code.
    NothingToRead,
    /// More text than the daemon reads at once: the daemon's `text_too_long`
    /// code, or, from a daemon older than it, `text_too_long` as the message
    /// under `invalid_value`.
    TooLong,
    /// Anything else, as the daemon or this client said it.
    Failed(String),
}

impl TestError {
    /// The error a refused test is: read by the daemon's code.
    fn of(error: &HttpError) -> Self {
        match error_code(error) {
            Some(ErrorCode::NothingToRead) => Self::NothingToRead,
            _ if is_text_too_long(error) => Self::TooLong,
            _ => Self::Failed(error.to_string()),
        }
    }
}

/// What the app should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// [`run_load`].
    Load,
    /// [`run_save`].
    Save(ReadMethod),
    /// [`run_test`].
    Test,
}

/// Something to tell the user. The app says it in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    CouldNotSave(String),
    /// Nothing was selected to read.
    NothingSelected,
    /// The clipboard held nothing to read.
    NothingInClipboard,
    /// More text than the daemon reads at once.
    TooLong,
    /// Any other refusal: the daemon's words.
    CouldNotRead(String),
}

/// What an input came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    /// Take the page's notice down.
    pub clear_notice: bool,
    pub notice: Option<Notice>,
}

impl Outcome {
    fn effect(effect: Effect, clear_notice: bool) -> Self {
        Self {
            effects: vec![effect],
            clear_notice,
            notice: None,
        }
    }
}

/// Take in `input`, and say what to do. `method` is where the text comes from,
/// as the daemon last said.
pub fn update(method: &mut ReadMethod, input: Input) -> Outcome {
    match input {
        Input::Load => Outcome::effect(Effect::Load, false),
        Input::Loaded(loaded) => {
            *method = loaded;
            Outcome::default()
        }
        Input::Pick(picked) => Outcome::effect(Effect::Save(picked), false),
        Input::Saved(Ok(saved)) => {
            *method = saved;
            Outcome {
                clear_notice: true,
                ..Outcome::default()
            }
        }
        Input::Saved(Err(e)) => {
            log::warn!("Could not save where reading aloud takes its text from: {e}");
            Outcome {
                notice: Some(Notice::CouldNotSave(e)),
                ..Outcome::default()
            }
        }
        Input::Test => Outcome::effect(Effect::Test, true),
        Input::TestFailed(error) => Outcome {
            notice: Some(refusal(*method, error)),
            ..Outcome::default()
        },
    }
}

/// What a refused test says. The two refusals a user can fix in a moment say
/// how; anything else is the daemon's own words.
#[must_use]
pub fn refusal(method: ReadMethod, error: TestError) -> Notice {
    match error {
        TestError::NothingToRead => match method {
            ReadMethod::Selection => Notice::NothingSelected,
            ReadMethod::Clipboard => Notice::NothingInClipboard,
        },
        TestError::TooLong => Notice::TooLong,
        TestError::Failed(error) => Notice::CouldNotRead(error),
    }
}

/// Read where the text comes from; the default when the daemon can't say.
pub async fn run_load() -> Input {
    let method = match get_read_method().await {
        Ok(method) => method.parse().unwrap_or_default(),
        Err(e) => {
            log::warn!("Could not read where reading aloud takes its text from: {e}");
            ReadMethod::default()
        }
    };
    Input::Loaded(method)
}

pub async fn run_save(method: ReadMethod) -> Input {
    Input::Saved(
        set_read_method(method.to_string())
            .await
            .map(|()| method)
            .map_err(|e| e.to_string()),
    )
}

/// Read the text aloud now. `None` once the daemon took it: its speaking
/// events say how it goes.
pub async fn run_test() -> Option<Input> {
    speak_read_command()
        .await
        .err()
        .map(|e| Input::TestFailed(TestError::of(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_how_to_fix_it_when_it_can() {
        let answer = |status: u16, code: &str, message: &str| HttpError::Daemon {
            status,
            code: Some(code.to_string()),
            message: Some(message.to_string()),
        };
        let nothing = TestError::of(&answer(409, "nothing_to_read", "Nothing is selected."));
        assert_eq!(nothing, TestError::NothingToRead);
        assert_eq!(
            refusal(ReadMethod::Selection, nothing.clone()),
            Notice::NothingSelected
        );
        assert_eq!(
            refusal(ReadMethod::Clipboard, nothing),
            Notice::NothingInClipboard
        );
        let too_long = TestError::of(&answer(400, "text_too_long", "text_too_long"));
        assert_eq!(refusal(ReadMethod::Clipboard, too_long), Notice::TooLong);
        // A daemon older than the code said it only in the message.
        let too_long = TestError::of(&answer(400, "invalid_value", "text_too_long"));
        assert_eq!(refusal(ReadMethod::Clipboard, too_long), Notice::TooLong);
        assert_eq!(
            refusal(ReadMethod::Selection, TestError::Failed("no bus".into())),
            Notice::CouldNotRead("no bus".into())
        );
    }

    /// Words that name a code are not the code.
    #[test]
    fn a_refusal_is_read_by_its_code() {
        let e = HttpError::Daemon {
            status: 409,
            code: Some("not_allowed".to_string()),
            message: Some("nothing_to_read".to_string()),
        };
        assert_eq!(
            TestError::of(&e),
            TestError::Failed("not_allowed: nothing_to_read (HTTP 409)".into())
        );
        let e = HttpError::Daemon {
            status: 400,
            code: Some("invalid_value".to_string()),
            message: Some("text is empty".to_string()),
        };
        assert!(matches!(TestError::of(&e), TestError::Failed(_)));
        let e = HttpError::Other("nothing_to_read (HTTP 409)".to_string());
        assert!(matches!(TestError::of(&e), TestError::Failed(_)));
    }

    /// The choice shows only once the daemon stored it.
    #[test]
    fn a_pick_shows_once_saved() {
        let mut method = ReadMethod::Selection;
        let pick = update(&mut method, Input::Pick(ReadMethod::Clipboard));
        assert_eq!(pick.effects, [Effect::Save(ReadMethod::Clipboard)]);
        assert_eq!(method, ReadMethod::Selection);
        update(&mut method, Input::Saved(Ok(ReadMethod::Clipboard)));
        assert_eq!(method, ReadMethod::Clipboard);
    }
}
