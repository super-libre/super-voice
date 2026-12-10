// SPDX-License-Identifier: GPL-3.0-only
//! The one place the log says what context a take is heard with.
//!
//! A take's context comes from up to two places: the user's own context, the
//! one in force for the model's backend, and what the take brought itself,
//! like an assistant session's terms. They are added together for each model
//! ([`ExtraContext::added_to`]), and the log shows the sum, as the model gets
//! it, once, as the take starts: its previews, its realtime session and its
//! final decode all use the same.

use crate::assistants::sessions::{Sessions, Who};
use crate::daemon::device_management::PipelineStage;
use crate::daemon::types::SuperSTTDaemon;
use crate::stt_models::ModelDefinition;
use std::fmt::Write as _;
use super_voice_shared::models::assistants::AssistantId;
use super_voice_shared::models::contexts::{DictationContext, ExtraContext};

/// Who a take is for, as far as its context goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum TakeFor {
    /// Nothing ties it to an assistant session: a recording a client asked
    /// for without the shortcut's typing, or uploaded audio.
    #[default]
    Nobody,
    /// A dictation from the shortcut while no session claimed the focus.
    NoSession,
    /// A dictation from the shortcut that typed a space to find its session
    /// ([`crate::assistants::focus`]), which no session answered, and none
    /// had claimed the focus just before.
    NoneAnswered,
    /// An assistant session's.
    Session {
        /// How the take came to be the session's.
        how: How,
        /// The session, as [`session_name`] names it.
        session: String,
        /// Whether the session's context was used: the user may turn it off
        /// for the assistant.
        uses_context: bool,
    },
}

/// How a take came to be an assistant session's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    /// A dictation from the shortcut while the session held the focus.
    Dictation,
    /// A dictation from the shortcut whose session claimed the focus when
    /// the space it typed to find it arrived.
    Nudged,
    /// The user's own `listen`, from Talk.
    Talk,
    /// A `listen` the model made.
    Listen,
    /// A dictation from the shortcut while the user picked the session as
    /// the target: its words go to it as a message, and are not typed.
    Pinned,
}

/// What a take is: a recording, or audio a client sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Take {
    Recording,
    Upload,
}

/// What one model gets: the user's context in force for its backend, and the
/// sum it is heard with. `None` when the model takes no context.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelContext {
    user: Option<DictationContext>,
    heard: DictationContext,
}

/// `who`'s session, for the log: its assistant, what names it, as the
/// Assistants page shows it, and its id.
pub(crate) fn session_name(
    sessions: &Sessions,
    who: &Who,
    assistant: Option<AssistantId>,
) -> String {
    let whose = assistant.map_or_else(
        || "an assistant's".to_string(),
        |id| format!("{}'s", id.display_name()),
    );
    match session_label(sessions, who) {
        label if label == ONE_SESSION => format!("{whose} one session"),
        label => format!("{whose} {label}"),
    }
}

/// What [`session_label`] calls a session that names nothing.
const ONE_SESSION: &str = "its one session";

/// `who`'s session by what names it, as the Assistants page shows it, and
/// its id: `session "Fix the build" (s1)`, or `its one session` when it names
/// nothing.
pub(crate) fn session_label(sessions: &Sessions, who: &Who) -> String {
    match (sessions.label(who), who.named.id.as_deref()) {
        (Some(label), Some(id)) => format!("session {label:?} ({id})"),
        (Some(label), None) => format!("session {label:?}"),
        (None, Some(id)) => format!("session {id}"),
        (None, None) => ONE_SESSION.to_string(),
    }
}

impl SuperSTTDaemon {
    /// Log the context a take is heard with, once, as it starts: `extra`,
    /// what it brought, added to the user's own, for each model it runs
    /// through, and where each came from.
    pub(crate) async fn log_take_context(
        &self,
        take: Take,
        extra: Option<&ExtraContext>,
        heard_for: &TakeFor,
    ) {
        let transcription = self
            .model_context(PipelineStage::Transcription, extra)
            .await;
        let post_processing = self
            .model_context(PipelineStage::PostProcessor, extra)
            .await;
        log::info!(
            "{}",
            take_context_log(
                take,
                heard_for,
                extra,
                transcription.as_ref(),
                post_processing.as_ref()
            )
        );
    }

    /// What `stage`'s model gets with `extra`. `None` when the stage runs no
    /// model, or its model takes no context.
    async fn model_context(
        &self,
        stage: PipelineStage,
        extra: Option<&ExtraContext>,
    ) -> Option<ModelContext> {
        let definition = self.stage_definition(stage).await?;
        let takes_context = self
            .backends
            .read()
            .await
            .iter()
            .find(|backend| backend.source == definition.source)
            .is_some_and(|backend| {
                definition
                    .product
                    .takes_context(&backend.capabilities.product)
            });
        if !takes_context {
            return None;
        }
        // As the model was loaded with it: see `user_context` in
        // `instantiate.rs`.
        let user = self
            .config
            .read()
            .await
            .resolve_context(&definition.source)
            .cloned();
        let own = user.clone().unwrap_or_default();
        let heard = match extra {
            Some(extra) => extra.added_to(Some(&own)),
            None => own,
        };
        Some(ModelContext { user, heard })
    }

    /// The model `stage` runs: the loaded one's, or while none is in memory,
    /// the selected one's. `None` when the stage runs none.
    async fn stage_definition(&self, stage: PipelineStage) -> Option<ModelDefinition> {
        let slot = match stage {
            PipelineStage::Transcription => &self.model,
            PipelineStage::PostProcessor => &self.post_processor,
        };
        if let Some(loaded) = slot.read().await.as_ref() {
            return Some(loaded.definition.clone());
        }
        let (model, source) = self.selected_model(stage).await.ok()?;
        self.find_model_definition(&source, &model).await
    }
}

/// The log entry for a take: what it is and who it is for, then what its
/// transcription model is heard with, and what the post-processing model gets
/// when that is something else.
fn take_context_log(
    take: Take,
    heard_for: &TakeFor,
    extra: Option<&ExtraContext>,
    transcription: Option<&ModelContext>,
    post_processing: Option<&ModelContext>,
) -> String {
    let subject = match take {
        Take::Recording => "This take",
        Take::Upload => "This transcription",
    };
    let mut log = match heard_for {
        TakeFor::Nobody => format!("{subject} is heard with "),
        TakeFor::NoSession => {
            "This dictation is for no assistant session. It is heard with ".to_string()
        }
        TakeFor::NoneAnswered => "This dictation is for no assistant session: none answered \
                                  the space typed to find it. It is heard with "
            .to_string(),
        TakeFor::Session {
            how,
            session,
            uses_context,
        } => {
            let what = match how {
                How::Dictation => format!("This dictation is for {session}"),
                How::Nudged => format!(
                    "This dictation is for {session}, which answered the space typed to find it"
                ),
                How::Talk => format!("{subject} is Talk in {session}"),
                How::Listen => format!("{subject} answers a listen from {session}"),
                How::Pinned => format!(
                    "This dictation is for {session}, the target the user picked: its words \
                     go to it as a message, and are not typed"
                ),
            };
            let left_out = if *uses_context {
                ""
            } else {
                ", without the session's context: the user turned the conversation's context off"
            };
            format!("{what}{left_out}. It is heard with ")
        }
    };
    let extra_from = match heard_for {
        TakeFor::Session {
            uses_context: true, ..
        } => "the session's context",
        _ => "the request's context",
    };
    let extra = extra.filter(|extra| !extra.is_empty());
    match transcription {
        None => log.push_str("no context: its transcription model takes none."),
        Some(model) => push_heard(&mut log, model, extra.is_some(), extra_from, "  "),
    }
    if let Some(post) = post_processing.filter(|post| Some(*post) != transcription) {
        log.push_str("\n  The post-processing model gets ");
        push_heard(&mut log, post, extra.is_some(), extra_from, "    ");
    }
    log
}

/// What `model` gets and where it comes from: the user's context by name,
/// and `extra_from` when the take brought some, then the sum, one field a
/// line under `indent`, each as JSON, so a line break in one stays on its
/// line.
fn push_heard(
    log: &mut String,
    model: &ModelContext,
    brought: bool,
    extra_from: &str,
    indent: &str,
) {
    let heard = &model.heard;
    if heard.is_empty() {
        log.push_str("no context.");
        return;
    }
    let mut from = Vec::new();
    if let Some(user) = model.user.as_ref().filter(|user| !user.is_empty()) {
        from.push(format!("the user's context {:?}", user.display_name()));
    }
    if brought {
        from.push(extra_from.to_string());
    }
    let prompt = heard.prompt.trim();
    let prompt = if prompt.is_empty() {
        "none".to_string()
    } else {
        serde_json::Value::from(prompt).to_string()
    };
    let vocabulary = if heard.vocabulary.is_empty() {
        "none".to_string()
    } else {
        serde_json::Value::from(heard.vocabulary.clone()).to_string()
    };
    let _ = write!(
        log,
        "{}:\n{indent}prompt: {prompt}\n{indent}vocabulary: {vocabulary}",
        from.join(" and "),
    );
}

#[cfg(test)]
mod tests {
    use super::{How, ModelContext, Take, TakeFor, take_context_log};
    use super_voice_shared::models::contexts::{DictationContext, ExtraContext};

    fn terms(words: &[&str]) -> Vec<String> {
        words.iter().map(ToString::to_string).collect()
    }

    fn coding() -> DictationContext {
        DictationContext {
            id: "coding".to_string(),
            name: "Coding".to_string(),
            prompt: "Rust code.".to_string(),
            vocabulary: terms(&["GPUI"]),
        }
    }

    fn session_extra() -> ExtraContext {
        ExtraContext {
            prompt: "Topic: the release.".to_string(),
            vocabulary: terms(&["Super Voice", "Claude Code"]),
        }
    }

    fn heard(user: Option<DictationContext>, extra: Option<&ExtraContext>) -> ModelContext {
        let own = user.clone().unwrap_or_default();
        let heard = extra.map_or_else(|| own.clone(), |extra| extra.added_to(Some(&own)));
        ModelContext { user, heard }
    }

    fn session(how: How, uses_context: bool) -> TakeFor {
        TakeFor::Session {
            how,
            session: "Claude Code's session \"Fix the build\" (s1)".to_string(),
            uses_context,
        }
    }

    /// Talk's take says whose session it is in, both places its context came
    /// from, and the sum, whole.
    #[test]
    fn a_talk_take_says_its_session_and_all_it_is_heard_with() {
        let extra = session_extra();
        let model = heard(Some(coding()), Some(&extra));
        assert_eq!(
            take_context_log(
                Take::Recording,
                &session(How::Talk, true),
                Some(&extra),
                Some(&model),
                None,
            ),
            "This take is Talk in Claude Code's session \"Fix the build\" (s1). It is heard \
             with the user's context \"Coding\" and the session's context:\n  \
             prompt: \"Rust code.\\n\\nTopic: the release.\"\n  \
             vocabulary: [\"GPUI\",\"Super Voice\",\"Claude Code\"]"
        );
    }

    /// A shortcut dictation into a focused session, with no context of the
    /// user's.
    #[test]
    fn a_focused_dictation_says_its_session() {
        let extra = session_extra();
        let model = heard(None, Some(&extra));
        assert_eq!(
            take_context_log(
                Take::Recording,
                &session(How::Dictation, true),
                Some(&extra),
                Some(&model),
                Some(&model),
            ),
            "This dictation is for Claude Code's session \"Fix the build\" (s1). It is heard \
             with the session's context:\n  \
             prompt: \"Topic: the release.\"\n  \
             vocabulary: [\"Super Voice\",\"Claude Code\"]"
        );
    }

    /// A session whose context the user turned off says so, and the take is
    /// heard with the user's own alone.
    #[test]
    fn a_session_without_its_context_says_it_was_left_out() {
        let model = heard(Some(coding()), None);
        assert_eq!(
            take_context_log(
                Take::Recording,
                &session(How::Listen, false),
                None,
                Some(&model),
                None,
            ),
            "This take answers a listen from Claude Code's session \"Fix the build\" (s1), \
             without the session's context: the user turned the conversation's context off. \
             It is heard with the user's context \"Coding\":\n  \
             prompt: \"Rust code.\"\n  vocabulary: [\"GPUI\"]"
        );
    }

    /// A shortcut dictation when no session holds the focus says it is for
    /// none, and one with no context at all says that on the same line.
    #[test]
    fn a_dictation_for_no_session_with_no_context_is_one_line() {
        let model = heard(None, None);
        assert_eq!(
            take_context_log(
                Take::Recording,
                &TakeFor::NoSession,
                None,
                Some(&model),
                None
            ),
            "This dictation is for no assistant session. It is heard with no context."
        );
        assert_eq!(
            take_context_log(Take::Upload, &TakeFor::Nobody, None, None, None),
            "This transcription is heard with no context: its transcription model takes none."
        );
    }

    /// A dictation that typed a space to find its session says whether one
    /// answered it.
    #[test]
    fn a_nudged_dictation_says_whether_a_session_answered() {
        let extra = session_extra();
        let model = heard(None, Some(&extra));
        assert_eq!(
            take_context_log(
                Take::Recording,
                &session(How::Nudged, true),
                Some(&extra),
                Some(&model),
                None,
            ),
            "This dictation is for Claude Code's session \"Fix the build\" (s1), which \
             answered the space typed to find it. It is heard with the session's context:\n  \
             prompt: \"Topic: the release.\"\n  \
             vocabulary: [\"Super Voice\",\"Claude Code\"]"
        );
        let model = heard(None, None);
        assert_eq!(
            take_context_log(
                Take::Recording,
                &TakeFor::NoneAnswered,
                None,
                Some(&model),
                None
            ),
            "This dictation is for no assistant session: none answered the space typed to \
             find it. It is heard with no context."
        );
    }

    /// A post-processing model given something other than the transcription
    /// model gets lines of its own; one given the same, none.
    #[test]
    fn a_post_processor_with_another_context_says_so() {
        let email = DictationContext {
            id: "email".to_string(),
            name: "Email".to_string(),
            prompt: String::new(),
            vocabulary: terms(&["Jorge"]),
        };
        let transcription = heard(None, None);
        let post = heard(Some(email), None);
        assert_eq!(
            take_context_log(
                Take::Recording,
                &TakeFor::Nobody,
                None,
                Some(&transcription),
                Some(&post),
            ),
            "This take is heard with no context.\n  The post-processing model gets the user's \
             context \"Email\":\n    prompt: none\n    vocabulary: [\"Jorge\"]"
        );
    }
}
