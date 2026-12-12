// SPDX-License-Identifier: GPL-3.0-only
//! What a take meant for an assistant's session is heard with, besides the
//! user's own context: the prompt its model last kept with `context`, and
//! one list of terms from what the daemon knows of the session, in this
//! order, each once, case ignored, up to [`MAX_TERMS`]:
//!
//! 1. The terms its model last kept with `context`.
//! 2. The keywords of the session's name.
//! 3. The assistant's name, as "Claude Code".
//! 4. The terms its plugin picked from the last prompt and reply.
//!
//! A key made by hand has no session: its model's `context` is kept for the
//! key ([`KeyContexts`]).

use super::sessions::{Sessions, Who};
use parking_lot::Mutex;
use super_voice_shared::models::assistants::AssistantId;
use super_voice_shared::models::contexts::ExtraContext;

/// The most terms a session's context brings to one take.
pub const MAX_TERMS: usize = 50;

/// Whether `assistant` keeps the conversation's context for the user's next
/// dictation: its plugin claims the focus as the user types in a session
/// ([`super::focus`]), and its model is offered `context`. Claude Code's and
/// `OpenCode`'s. Codex and agy fire no event while the user types or focuses
/// their prompt box, so a dictation could never be found to be theirs.
#[must_use]
pub fn keeps_context(assistant: AssistantId) -> bool {
    match assistant {
        AssistantId::ClaudeCode | AssistantId::OpenCode => true,
        AssistantId::Codex | AssistantId::Antigravity => false,
    }
}

/// What `who`'s session brings to a take: its model's context, the keywords
/// of its name, the name of `assistant`, and `picked`, the terms its plugin
/// picked. `None` when that comes to nothing.
#[must_use]
pub fn session_context(
    sessions: &Sessions,
    who: &Who,
    assistant: Option<AssistantId>,
    picked: &[String],
) -> Option<ExtraContext> {
    let kept = sessions.context(who).unwrap_or_default();
    let keywords = sessions
        .name(who)
        .map_or_default(|name| name_keywords(&name));
    let vocabulary = merged(
        kept.vocabulary
            .iter()
            .map(String::as_str)
            .chain(keywords.iter().map(String::as_str))
            .chain(assistant.map(AssistantId::display_name))
            .chain(picked.iter().map(String::as_str)),
    );
    let context = ExtraContext {
        prompt: kept.prompt.trim().to_string(),
        vocabulary,
    };
    (!context.is_empty()).then_some(context)
}

/// `first`, then what `then` adds: the prompts a line apart, and the terms
/// of `then` that `first` does not have yet, case ignored.
#[must_use]
pub fn joined(first: Option<ExtraContext>, then: Option<ExtraContext>) -> Option<ExtraContext> {
    let (mut first, then) = match (first, then) {
        (Some(first), Some(then)) => (first, then),
        (first, then) => return first.or(then),
    };
    let prompt = [first.prompt.trim(), then.prompt.trim()]
        .into_iter()
        .filter(|prompt| !prompt.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    first.prompt = prompt;
    for term in then.vocabulary {
        let known = first
            .vocabulary
            .iter()
            .any(|own| own.to_lowercase() == term.to_lowercase());
        if !known {
            first.vocabulary.push(term);
        }
    }
    Some(first)
}

/// The context each key made by hand last kept with `context`, newest
/// first. A key's `listen` takes are heard with its own, and a dictation no
/// session claims with all of them. In memory: a restart clears it.
#[derive(Default)]
pub struct KeyContexts {
    kept: Mutex<Vec<(String, ExtraContext)>>,
}

impl KeyContexts {
    /// Key `key`'s model keeps `context`. It takes the place of the one
    /// before; `None` clears it.
    pub fn keep(&self, key: &str, context: Option<ExtraContext>) {
        let mut kept = self.kept.lock();
        kept.retain(|(own, _)| own != key);
        if let Some(context) = context {
            kept.insert(0, (key.to_string(), context));
        }
    }

    /// The context key `key`'s model last kept.
    #[must_use]
    pub fn of(&self, key: &str) -> Option<ExtraContext> {
        self.kept
            .lock()
            .iter()
            .find(|(own, _)| own == key)
            .map(|(_, context)| context.clone())
    }

    /// Every key's context, newest first, joined as a session's is to a
    /// request's own ([`joined`]).
    #[must_use]
    pub fn all(&self) -> Option<ExtraContext> {
        self.kept
            .lock()
            .iter()
            .fold(None, |all, (_, context)| joined(all, Some(context.clone())))
    }

    /// Forget key `key`'s context: the key was revoked.
    pub fn forget(&self, key: &str) {
        self.keep(key, None);
    }
}

/// `terms` in order, trimmed, each once, case ignored, up to [`MAX_TERMS`].
fn merged<'a>(terms: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for term in terms {
        let term = term.trim();
        if term.is_empty() {
            continue;
        }
        if kept.len() >= MAX_TERMS {
            break;
        }
        let key = term.to_lowercase();
        if !kept.iter().any(|own| own.to_lowercase() == key) {
            kept.push(term.to_string());
        }
    }
    kept
}

/// All-caps words that are words, not names.
const NOT_ACRONYMS: [&str; 3] = ["OK", "TODO", "NOTE"];

/// The words of a session's name a speech model may not know, as the
/// plugin picks them from a prompt (`assistants/claude-code/hooks/terms.ts`):
/// a run of capitalized words as one name, unless it is one word that starts
/// a sentence; acronyms; and identifiers, files and paths. Common words are
/// left out, in any language: they are written in lower case.
#[must_use]
pub fn name_keywords(name: &str) -> Vec<String> {
    let mut keywords = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let mut run_starts_sentence = false;
    let mut starts_sentence = true;
    for raw in name.split_whitespace() {
        let word = bare(raw);
        if word.is_empty() {
            continue;
        }
        if is_capitalized(word) {
            if run.is_empty() {
                run_starts_sentence = starts_sentence;
            }
            run.push(word);
        } else {
            end_run(&mut run, run_starts_sentence, &mut keywords);
        }
        if is_term(word) {
            keywords.push(word.to_string());
        }
        let end = raw.trim_end_matches(['"', '\'', '*', '_']);
        // A name ends where its sentence or clause does.
        if end.ends_with(['.', '!', '?', ':', ';', ',', ')']) {
            end_run(&mut run, run_starts_sentence, &mut keywords);
        }
        starts_sentence = end.ends_with(['.', '!', '?', ':']);
    }
    end_run(&mut run, run_starts_sentence, &mut keywords);
    keywords
}

/// End a run of capitalized words: it is a name, unless it is one word that
/// starts a sentence.
fn end_run(run: &mut Vec<&str>, starts_sentence: bool, keywords: &mut Vec<String>) {
    if run.len() > 1 || (run.len() == 1 && !starts_sentence) {
        keywords.push(run.join(" "));
    }
    run.clear();
}

/// `raw` without the punctuation and markup around it, or a possessive.
fn bare(raw: &str) -> &str {
    let word = raw
        .trim_start_matches(|c: char| !(c.is_alphanumeric() || "~./_-".contains(c)))
        .trim_end_matches(|c: char| !(c.is_alphanumeric() || "/_-".contains(c)));
    word.strip_suffix("'s")
        .or_else(|| word.strip_suffix("\u{2019}s"))
        .unwrap_or(word)
}

/// A capital, then lower case letters or digits: "Voice", not "GPUI".
fn is_capitalized(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(char::is_uppercase)
        && word.chars().count() > 1
        && chars.all(|c| c.is_lowercase() || c.is_numeric())
}

/// An acronym, an identifier, a file or a path.
fn is_term(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let is_acronym = (2..=10).contains(&chars.len())
        && chars[0].is_ascii_uppercase()
        && chars
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && !NOT_ACRONYMS.contains(&word);
    let is_camel = chars
        .windows(2)
        .any(|pair| pair[0].is_lowercase() && pair[1].is_uppercase());
    let has_letter = chars.iter().any(|c| c.is_alphabetic());
    let is_snake = has_letter && word.contains('_');
    let is_kebab_with_number =
        has_letter && word.contains('-') && chars.iter().any(char::is_ascii_digit);
    let is_path = has_letter && word.contains('/') && !word.contains("://");
    let is_file = word.rsplit_once('.').is_some_and(|(stem, extension)| {
        stem.chars().count() > 1
            && stem.chars().any(char::is_alphabetic)
            && (1..=5).contains(&extension.len())
            && extension.starts_with(|c: char| c.is_ascii_alphabetic())
            && extension.chars().all(|c| c.is_ascii_alphanumeric())
    });
    is_acronym || is_camel || is_snake || is_kebab_with_number || is_path || is_file
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistants::calls::Caller;
    use crate::assistants::sessions::Named;

    /// A session's name gives its names, acronyms and identifiers, not its
    /// common words, in whatever language.
    #[test]
    fn a_names_keywords_are_what_a_speech_model_may_not_know() {
        assert_eq!(name_keywords("Super Voice macOS"), ["Super Voice", "macOS"]);
        assert_eq!(
            name_keywords("Fix GPUI focus in Super Voice's app"),
            ["GPUI", "Super Voice"]
        );
        assert_eq!(
            name_keywords("Rename register.tsx and handle_record_internal"),
            ["register.tsx", "handle_record_internal"]
        );
        assert_eq!(
            name_keywords("Arreglar el dictado, OK?"),
            Vec::<String>::new()
        );
        assert_eq!(
            name_keywords("Probar voxtral-mini-3b con Deepgram"),
            ["voxtral-mini-3b", "Deepgram"]
        );
        assert_eq!(name_keywords(""), Vec::<String>::new());
    }

    /// The list is the model's terms, the session's name, the assistant's
    /// and the plugin's terms, in that order, each once, case ignored, up to
    /// the limit. The prompt is the model's.
    #[test]
    fn a_sessions_terms_come_in_order_each_once() {
        let sessions = Sessions::default();
        let who = Who {
            caller: Caller::Key("k".to_string()),
            named: Named {
                id: Some("s1".to_string()),
                name: Some("Talk to GPUI".to_string()),
                ..Named::default()
            },
            connection: None,
        };
        sessions.touch(&who);
        let picked = ["gpui".to_string(), "agyCli".to_string()];
        let context = session_context(&sessions, &who, Some(AssistantId::ClaudeCode), &picked)
            .expect("a context");
        assert_eq!(context.vocabulary, ["GPUI", "Claude Code", "agyCli"]);
        assert_eq!(context.prompt, "");

        sessions.keep_context(
            &who,
            Some(ExtraContext {
                prompt: "The focus claim.".to_string(),
                vocabulary: vec!["agycli".to_string(), "focus.rs".to_string()],
            }),
        );
        let context = session_context(&sessions, &who, Some(AssistantId::ClaudeCode), &picked)
            .expect("a context");
        assert_eq!(
            context.vocabulary,
            ["agycli", "focus.rs", "GPUI", "Claude Code"]
        );
        assert_eq!(context.prompt, "The focus claim.");
        sessions.keep_context(&who, None);

        let many: Vec<String> = (0..MAX_TERMS + 10).map(|n| format!("term{n}")).collect();
        let context = session_context(&sessions, &who, None, &many).expect("a context");
        assert_eq!(context.vocabulary.len(), MAX_TERMS);
        assert_eq!(context.vocabulary[0], "GPUI");

        let unnamed = Who {
            named: Named {
                id: Some("s2".to_string()),
                ..Named::default()
            },
            ..who
        };
        assert_eq!(session_context(&sessions, &unnamed, None, &[]), None);
    }

    /// A request's own context comes first, and the session's adds to it.
    #[test]
    fn a_requests_own_context_comes_first() {
        let own = ExtraContext {
            prompt: "Release notes.".to_string(),
            vocabulary: vec!["GPUI".to_string()],
        };
        let session = ExtraContext {
            prompt: String::new(),
            vocabulary: vec!["gpui".to_string(), "Claude Code".to_string()],
        };
        assert_eq!(
            joined(Some(own.clone()), Some(session.clone())),
            Some(ExtraContext {
                prompt: "Release notes.".to_string(),
                vocabulary: vec!["GPUI".to_string(), "Claude Code".to_string()],
            })
        );
        assert_eq!(joined(None, Some(session.clone())), Some(session));
        assert_eq!(joined(Some(own.clone()), None), Some(own));
        assert_eq!(joined(None, None), None);
    }

    /// Each key keeps one context, the newest, until it is revoked. All of
    /// them join newest first.
    #[test]
    fn a_key_keeps_its_newest_context() {
        let keys = KeyContexts::default();
        let context = |prompt: &str, terms: &[&str]| ExtraContext {
            prompt: prompt.to_string(),
            vocabulary: terms.iter().map(ToString::to_string).collect(),
        };
        keys.keep("a", Some(context("Old.", &["old"])));
        keys.keep("a", Some(context("The release.", &["GPUI"])));
        keys.keep("b", Some(context("", &["gpui", "Deepgram"])));
        assert_eq!(keys.of("a"), Some(context("The release.", &["GPUI"])));
        assert_eq!(
            keys.all(),
            Some(context("The release.", &["gpui", "Deepgram"]))
        );
        keys.forget("b");
        assert_eq!(keys.all(), Some(context("The release.", &["GPUI"])));
        keys.keep("a", None);
        assert_eq!(keys.of("a"), None);
        assert_eq!(keys.all(), None);
    }
}
