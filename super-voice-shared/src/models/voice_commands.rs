// SPDX-License-Identifier: GPL-3.0-only
//! Voice commands: words said in a take that ask Super Voice for something
//! instead of being typed or sent.
//!
//! 1. **Keep listening** ("hang on"): a take that stops on silence and ends
//!    with one of its phrases goes on recording. The phrase is dropped, and
//!    the parts are joined into one transcript.
//! 2. **Repeat** ("say that again"): a take that is nothing but one of its
//!    phrases asks for the last thing said to the user again, the question a
//!    `listen` asked or an assistant's last reply.
//!
//! Each command's phrases are the user's own once they edit them, and
//! otherwise the defaults for their language ([`default_phrases`]). Phrases
//! are matched by their words: case, punctuation and spacing don't matter,
//! and a phrase matches only whole words ("wait" is not the end of
//! "await").

use serde::{Deserialize, Serialize};
use super_engine_protocol::wire_enum_strings;

/// A voice command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceCommand {
    /// A take that is only one of its phrases asks for the last thing said
    /// again.
    Repeat,
    /// A take that stops on silence and ends with one of its phrases goes
    /// on recording.
    KeepListening,
}

wire_enum_strings!(VoiceCommand {
    Repeat => "repeat",
    KeepListening => "keep_listening",
});

impl VoiceCommand {
    /// Every command, in the order a list shows them.
    pub const ALL: [Self; 2] = [Self::Repeat, Self::KeepListening];
}

/// The language whose defaults are used when the user's has none.
pub const FALLBACK_LANGUAGE: &str = "en";

/// Each language's default phrases: repeat's, then keep listening's. A
/// language not here uses English's.
const DEFAULTS: &[(&str, &[&str], &[&str])] = &[
    (
        "en",
        &["repeat", "say that again", "come again"],
        &["hang on", "wait", "hold on"],
    ),
    (
        "fr",
        &["répète", "répétez", "redis"],
        &["attends", "attendez", "une seconde"],
    ),
    (
        "es",
        &["repite", "repítelo", "otra vez"],
        &["espera", "un momento", "aguarda"],
    ),
];

/// The most phrases a command takes.
pub const MAX_PHRASES: usize = 20;
/// The most words a phrase has.
pub const MAX_PHRASE_WORDS: usize = 8;
/// The most characters a phrase has.
pub const MAX_PHRASE_CHARS: usize = 80;

/// One command's phrases, and whether they are the defaults for the
/// language.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VoiceCommandPhrases {
    /// The phrases in force, as written. Empty turns the command off.
    #[cfg_attr(feature = "openapi", schema(example = json!(["hang on", "wait", "hold on"])))]
    pub phrases: Vec<String>,
    /// Whether these are the defaults for `language`, which change with it,
    /// rather than a list the user set.
    pub default: bool,
}

/// Every voice command's phrases, as `GET /v1/settings/voice_commands`
/// answers them.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VoiceCommandsSettings {
    /// The language whose defaults a command uses until the user sets its
    /// phrases: the primary language when one is set, else the system's.
    /// English when Super Voice has no defaults for either.
    #[cfg_attr(feature = "openapi", schema(example = "en"))]
    pub language: String,
    /// The phrases that ask for the last thing said again.
    pub repeat: VoiceCommandPhrases,
    /// The phrases that keep a take listening.
    pub keep_listening: VoiceCommandPhrases,
}

impl VoiceCommandsSettings {
    /// `command`'s phrases.
    #[must_use]
    pub fn get(&self, command: VoiceCommand) -> &VoiceCommandPhrases {
        match command {
            VoiceCommand::Repeat => &self.repeat,
            VoiceCommand::KeepListening => &self.keep_listening,
        }
    }

    /// `command`'s phrases, to change.
    pub fn get_mut(&mut self, command: VoiceCommand) -> &mut VoiceCommandPhrases {
        match command {
            VoiceCommand::Repeat => &mut self.repeat,
            VoiceCommand::KeepListening => &mut self.keep_listening,
        }
    }
}

/// The language whose defaults the commands use, from the primary language
/// (`primary`, a BCP-47 tag, or `"auto"` for none) and the system's
/// (`system`): the first that is set, as its base language (`fr` for
/// `fr-CA`), and [`FALLBACK_LANGUAGE`] when Super Voice has no defaults for
/// it.
#[must_use]
pub fn defaults_language(primary: Option<&str>, system: Option<&str>) -> &'static str {
    let wanted = primary
        .filter(|tag| !tag.trim().is_empty() && !tag.trim().eq_ignore_ascii_case("auto"))
        .or(system)
        .map_or_else(String::new, base_language);
    DEFAULTS
        .iter()
        .find(|(language, ..)| *language == wanted)
        .map_or(FALLBACK_LANGUAGE, |(language, ..)| language)
}

/// `command`'s default phrases in `language`, a base language such as
/// [`defaults_language`] gives. English's for a language with none.
#[must_use]
pub fn default_phrases(command: VoiceCommand, language: &str) -> &'static [&'static str] {
    let wanted = base_language(language);
    let (_, repeat, keep_listening) = DEFAULTS
        .iter()
        .find(|(language, ..)| *language == wanted)
        .unwrap_or(&DEFAULTS[0]);
    match command {
        VoiceCommand::Repeat => repeat,
        VoiceCommand::KeepListening => keep_listening,
    }
}

/// The base language of a BCP-47 tag or a locale name, lowercase: `fr` for
/// `fr-CA`, `fr_CA.UTF-8` and `FR`.
fn base_language(tag: &str) -> String {
    tag.trim()
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The system's language, from the environment as gettext reads it:
/// `LANGUAGE`'s first entry, then `LC_ALL`, `LC_MESSAGES` and `LANG`. `None`
/// when none names one (unset, or the `C` and `POSIX` locales). A process
/// started without them, as a macOS launch agent may be, has none.
#[must_use]
pub fn system_language() -> Option<String> {
    language_from_env(|name| std::env::var(name).ok())
}

/// [`system_language`], reading each variable through `var`.
fn language_from_env(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(var)
        .find_map(|value| {
            let first = value.split(':').next().unwrap_or_default().to_string();
            let language = base_language(&first);
            (!language.is_empty() && language != "c" && language != "posix").then_some(language)
        })
}

/// A word of a text: where it is, and how it compares.
struct Word {
    start: usize,
    folded: String,
}

/// Whether `c` belongs to a word. An apostrophe does inside one ("that's").
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '\'' || c == '’'
}

/// The words of `text`, in order: runs of letters and digits, with the
/// apostrophes inside them, compared lowercase.
fn words(text: &str) -> Vec<Word> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        match (start, is_word_char(c)) {
            (None, true) => start = Some(at),
            (Some(from), false) => {
                start = None;
                // Apostrophes at a word's edges are quotes, not the word's.
                let word = &text[from..at];
                let trimmed = word.trim_matches(['\'', '’']);
                if trimmed.is_empty() {
                    continue;
                }
                let lead = word.len() - word.trim_start_matches(['\'', '’']).len();
                found.push(Word {
                    start: from + lead,
                    folded: trimmed.replace('’', "'").to_lowercase(),
                });
            }
            _ => {}
        }
    }
    found
}

/// The words of `phrase`, as they compare.
fn phrase_words(phrase: &str) -> Vec<String> {
    words(phrase).into_iter().map(|word| word.folded).collect()
}

/// Whether `text` is nothing but one of `phrases`: "Repeat." is, "Can you
/// repeat the test?" is not.
#[must_use]
pub fn is_only<S: AsRef<str>>(text: &str, phrases: &[S]) -> bool {
    let said: Vec<String> = words(text).into_iter().map(|word| word.folded).collect();
    !said.is_empty()
        && phrases
            .iter()
            .any(|phrase| phrase_words(phrase.as_ref()) == said)
}

/// `text` without the phrase it ends with, when it ends with one of
/// `phrases`: what came before it, without the space and the comma or dash
/// that led into the phrase. A sentence's own end stays ("That's it." from
/// "That's it. Hang on."). `None` when it ends with none; `Some("")` when it
/// is only the phrase. The longest phrase that fits wins.
#[must_use]
pub fn strip_trailing<S: AsRef<str>>(text: &str, phrases: &[S]) -> Option<String> {
    let said = words(text);
    let mut phrases: Vec<Vec<String>> = phrases
        .iter()
        .map(|phrase| phrase_words(phrase.as_ref()))
        .filter(|words| !words.is_empty())
        .collect();
    phrases.sort_by_key(|words| std::cmp::Reverse(words.len()));
    let matched = phrases.iter().find(|phrase| {
        phrase.len() <= said.len()
            && said[said.len() - phrase.len()..]
                .iter()
                .zip(phrase.iter())
                .all(|(word, wanted)| word.folded == *wanted)
    })?;
    let first = &said[said.len() - matched.len()];
    let before = text[..first.start].trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-' | '–' | '—')
    });
    // What follows the phrase is only punctuation: it goes with the phrase.
    Some(before.to_string())
}

/// Why a command's phrases were refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhrasesRefused {
    #[error("A command takes at most {MAX_PHRASES} phrases, not {0}.")]
    TooMany(usize),
    #[error("`{0}` has no words in it.")]
    NoWords(String),
    #[error(
        "`{0}` is too long: a phrase has at most {MAX_PHRASE_WORDS} words and {MAX_PHRASE_CHARS} characters."
    )]
    TooLong(String),
}

/// `phrases` as a command keeps them: each trimmed, blank ones dropped, and
/// a phrase with the same words as one before it dropped too. Refused when
/// one has no words, is too long, or there are too many.
///
/// # Errors
/// Why the list was refused.
pub fn clean_phrases<S: AsRef<str>>(phrases: &[S]) -> Result<Vec<String>, PhrasesRefused> {
    let mut kept: Vec<String> = Vec::new();
    let mut seen: Vec<Vec<String>> = Vec::new();
    for phrase in phrases {
        let phrase = phrase.as_ref().trim();
        if phrase.is_empty() {
            continue;
        }
        let words = phrase_words(phrase);
        if words.is_empty() {
            return Err(PhrasesRefused::NoWords(phrase.to_string()));
        }
        if words.len() > MAX_PHRASE_WORDS || phrase.chars().count() > MAX_PHRASE_CHARS {
            return Err(PhrasesRefused::TooLong(phrase.to_string()));
        }
        if seen.contains(&words) {
            continue;
        }
        seen.push(words);
        kept.push(phrase.to_string());
    }
    if kept.len() > MAX_PHRASES {
        return Err(PhrasesRefused::TooMany(kept.len()));
    }
    Ok(kept)
}

/// The first of `phrases` that has the same words as one of `others`: a
/// phrase can't be two commands'.
#[must_use]
pub fn shared_phrase<'a, S: AsRef<str>, T: AsRef<str>>(
    phrases: &'a [S],
    others: &[T],
) -> Option<&'a str> {
    let others: Vec<Vec<String>> = others
        .iter()
        .map(|other| phrase_words(other.as_ref()))
        .collect();
    phrases
        .iter()
        .map(AsRef::as_ref)
        .find(|phrase| others.contains(&phrase_words(phrase)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: [&str; 3] = ["hang on", "wait", "hold on"];
    const REPEAT: [&str; 3] = ["repeat", "say that again", "come again"];

    #[test]
    fn only_the_phrase_is_a_repeat() {
        assert!(is_only("repeat", &REPEAT));
        assert!(is_only("  Repeat. ", &REPEAT));
        assert!(is_only("Say that again?", &REPEAT));
        assert!(is_only("COME, again!", &REPEAT));
        assert!(!is_only("Can you repeat the test?", &REPEAT));
        assert!(!is_only("repeat the test", &REPEAT));
        assert!(!is_only("say that again please", &REPEAT));
        assert!(!is_only("repeated", &REPEAT));
        assert!(!is_only("", &REPEAT));
        assert!(!is_only("...", &REPEAT));
        assert!(!is_only("what", &REPEAT), "bare `what` is not a default");
    }

    #[test]
    fn a_take_ending_with_the_phrase_keeps_what_came_before() {
        assert_eq!(
            strip_trailing("I want to rename the module, hang on.", &KEEP).as_deref(),
            Some("I want to rename the module")
        );
        assert_eq!(
            strip_trailing("That's the first part. Hold on", &KEEP).as_deref(),
            Some("That's the first part.")
        );
        assert_eq!(
            strip_trailing("Add a test — wait!", &KEEP).as_deref(),
            Some("Add a test")
        );
        assert_eq!(strip_trailing("Hang on.", &KEEP).as_deref(), Some(""));
        assert_eq!(strip_trailing("WAIT", &KEEP).as_deref(), Some(""));
    }

    #[test]
    fn a_phrase_matches_only_whole_words_at_the_end() {
        assert_eq!(strip_trailing("Then we await", &KEEP), None);
        assert_eq!(strip_trailing("wait for the build", &KEEP), None);
        assert_eq!(strip_trailing("hang onto it", &KEEP), None);
        assert_eq!(strip_trailing("", &KEEP), None);
        assert_eq!(strip_trailing("nothing here", &[""; 1]), None);
    }

    #[test]
    fn the_longest_phrase_wins() {
        let phrases = ["on", "hang on"];
        assert_eq!(
            strip_trailing("Write it down, hang on", &phrases).as_deref(),
            Some("Write it down")
        );
    }

    #[test]
    fn phrases_match_across_scripts_and_case() {
        assert!(is_only("Répète !", &["répète"]));
        assert!(is_only("RÉPÈTE", &["répète"]));
        assert!(
            !is_only("repete", &["répète"]),
            "accents are part of a word"
        );
        assert_eq!(
            strip_trailing("Je veux dire… attendez.", &["attendez"]).as_deref(),
            Some("Je veux dire…")
        );
        assert_eq!(
            strip_trailing("Écris ça, une seconde", &["une seconde"]).as_deref(),
            Some("Écris ça")
        );
        assert!(is_only("¿Repítelo?", &["repítelo"]));
        assert!(is_only("Otra vez.", &["otra vez"]));
        assert_eq!(
            strip_trailing("Anota esto, un momento…", &["un momento"]).as_deref(),
            Some("Anota esto")
        );
        assert!(is_only("ちょっと待って", &["ちょっと待って"]));
    }

    #[test]
    fn apostrophes_belong_to_their_word() {
        assert!(is_only("Don’t stop", &["don't stop"]));
        assert!(is_only("'repeat'", &["repeat"]));
    }

    #[test]
    fn defaults_follow_the_language_and_fall_back_to_english() {
        assert_eq!(defaults_language(Some("fr-CA"), Some("en")), "fr");
        assert_eq!(defaults_language(Some("auto"), Some("fr_FR.UTF-8")), "fr");
        assert_eq!(defaults_language(None, Some("fr")), "fr");
        assert_eq!(defaults_language(Some("de"), Some("fr")), "en");
        assert_eq!(defaults_language(Some("es-419"), Some("en")), "es");
        assert_eq!(defaults_language(Some("auto"), Some("es_MX.UTF-8")), "es");
        assert_eq!(defaults_language(None, None), "en");
        assert_eq!(
            default_phrases(VoiceCommand::Repeat, "en"),
            ["repeat", "say that again", "come again"]
        );
        assert_eq!(
            default_phrases(VoiceCommand::KeepListening, "en"),
            ["hang on", "wait", "hold on"]
        );
        assert_eq!(
            default_phrases(VoiceCommand::Repeat, "fr"),
            ["répète", "répétez", "redis"]
        );
        assert_eq!(
            default_phrases(VoiceCommand::KeepListening, "fr"),
            ["attends", "attendez", "une seconde"]
        );
        assert_eq!(
            default_phrases(VoiceCommand::Repeat, "es"),
            ["repite", "repítelo", "otra vez"]
        );
        assert_eq!(
            default_phrases(VoiceCommand::KeepListening, "es-MX"),
            ["espera", "un momento", "aguarda"]
        );
        assert_eq!(
            default_phrases(VoiceCommand::KeepListening, "ja"),
            default_phrases(VoiceCommand::KeepListening, "en")
        );
    }

    /// No default phrase of one command is another's, in any language, and
    /// none is a bare "what".
    #[test]
    fn the_defaults_never_overlap() {
        for (language, ..) in DEFAULTS {
            let repeat = default_phrases(VoiceCommand::Repeat, language);
            let keep = default_phrases(VoiceCommand::KeepListening, language);
            assert_eq!(shared_phrase(repeat, keep), None, "{language}");
            assert!(!repeat.contains(&"what"));
            assert_eq!(clean_phrases(repeat).unwrap(), repeat);
            assert_eq!(clean_phrases(keep).unwrap(), keep);
        }
    }

    #[test]
    fn the_system_language_is_read_as_gettext_does() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_string())
            }
        };
        assert_eq!(
            language_from_env(env(&[("LANG", "fr_CA.UTF-8")])).as_deref(),
            Some("fr")
        );
        assert_eq!(
            language_from_env(env(&[("LANGUAGE", "de:en"), ("LANG", "fr_FR")])).as_deref(),
            Some("de")
        );
        assert_eq!(
            language_from_env(env(&[("LC_ALL", "C"), ("LANG", "fr_FR")])).as_deref(),
            Some("fr")
        );
        assert_eq!(language_from_env(env(&[("LANG", "POSIX")])), None);
        assert_eq!(language_from_env(env(&[])), None);
    }

    #[test]
    fn phrases_are_kept_trimmed_without_blanks_or_repeats() {
        assert_eq!(
            clean_phrases(&[" hang on ", "", "Hang on!", "wait"]).unwrap(),
            ["hang on", "wait"]
        );
        assert_eq!(clean_phrases::<&str>(&[]).unwrap(), Vec::<String>::new());
        assert_eq!(
            clean_phrases(&["!!!"]),
            Err(PhrasesRefused::NoWords("!!!".into()))
        );
        assert!(matches!(
            clean_phrases(&["one two three four five six seven eight nine"]),
            Err(PhrasesRefused::TooLong(_))
        ));
        let many: Vec<String> = (0..=MAX_PHRASES).map(|n| format!("phrase {n}")).collect();
        assert_eq!(
            clean_phrases(&many),
            Err(PhrasesRefused::TooMany(MAX_PHRASES + 1))
        );
    }

    #[test]
    fn a_phrase_shared_with_another_command_is_found() {
        assert_eq!(shared_phrase(&["Wait!", "go"], &KEEP), Some("Wait!"));
        assert_eq!(shared_phrase(&["repeat"], &KEEP), None);
    }

    #[test]
    fn commands_have_wire_names() {
        assert_eq!(VoiceCommand::Repeat.to_string(), "repeat");
        assert_eq!(
            "keep_listening".parse::<VoiceCommand>(),
            Ok(VoiceCommand::KeepListening)
        );
        assert!("hang_on".parse::<VoiceCommand>().is_err());
    }
}
