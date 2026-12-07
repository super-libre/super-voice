// SPDX-License-Identifier: GPL-3.0-only

//! The user's two word lists: how to say a word, and how to write one the
//! model keeps mishearing.
//!
//! - A [`PronunciationRule`] is for text to speech: every text Super Voice
//!   speaks has each `written` word or phrase said as `said_as`
//!   (`kubectl` → `cube control`).
//! - A [`CorrectionRule`] is for speech to text: every transcript has each
//!   `heard` word or phrase written as `written` (`super boys` →
//!   `Super Voice`).
//!
//! In both, `written` is how the word is spelled. A rule matches whole words
//! or phrases, without regard to case; the daemon applies them.
//!
//! The wire shape and the cleaning live here, so the daemon that stores the
//! lists and the app that edits them agree on what a list holds.

use serde::{Deserialize, Serialize};

/// Most rules one list may hold. Far more than anyone types by hand; the
/// bound is what keeps a runaway list from being stored at all.
pub const MAX_RULES: usize = 500;

/// Longest one side of a rule may be, in characters. A word or a phrase, not
/// a paragraph.
pub const MAX_RULE_CHARS: usize = 200;

/// How to say a word or phrase that text to speech would otherwise read as
/// it is spelled.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct PronunciationRule {
    /// The word or phrase as it is written in the text.
    #[cfg_attr(feature = "openapi", schema(example = "kubectl"))]
    #[serde(default)]
    pub written: String,
    /// What is said in its place, spelled the way it sounds.
    #[cfg_attr(feature = "openapi", schema(example = "cube control"))]
    #[serde(default)]
    pub said_as: String,
}

/// How to write a word or phrase the model keeps mishearing.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct CorrectionRule {
    /// The word or phrase as the model writes it.
    #[cfg_attr(feature = "openapi", schema(example = "super boys"))]
    #[serde(default)]
    pub heard: String,
    /// What is written in its place, exactly as given.
    #[cfg_attr(feature = "openapi", schema(example = "Super Voice"))]
    #[serde(default)]
    pub written: String,
}

/// One rule of either list: a word or phrase to find, and what replaces it.
pub trait WordRule: Clone {
    /// The word or phrase looked for.
    fn find(&self) -> &str;
    /// What replaces it.
    fn replace(&self) -> &str;
    /// A rule finding `find` and replacing it with `replace`.
    fn new_rule(find: String, replace: String) -> Self;
}

impl WordRule for PronunciationRule {
    fn find(&self) -> &str {
        &self.written
    }
    fn replace(&self) -> &str {
        &self.said_as
    }
    fn new_rule(find: String, replace: String) -> Self {
        Self {
            written: find,
            said_as: replace,
        }
    }
}

impl WordRule for CorrectionRule {
    fn find(&self) -> &str {
        &self.heard
    }
    fn replace(&self) -> &str {
        &self.written
    }
    fn new_rule(find: String, replace: String) -> Self {
        Self {
            heard: find,
            written: replace,
        }
    }
}

/// `rules` as they are stored: each side trimmed, the whitespace inside the
/// word or phrase looked for collapsed to single spaces, a rule missing
/// either side dropped, and of two rules looking for the same words, without
/// regard to case, the first kept.
///
/// The app edits a list as one row per rule and keeps an empty row for the
/// next one, so blanks arrive by design. A rule with nothing to replace with
/// is one still being typed, not a request to delete the words.
#[must_use]
pub fn clean<R: WordRule>(rules: &[R]) -> Vec<R> {
    let mut seen = std::collections::HashSet::new();
    rules
        .iter()
        .filter_map(|rule| {
            let find = rule.find().split_whitespace().collect::<Vec<_>>().join(" ");
            let replace = rule.replace().trim();
            if find.is_empty() || replace.is_empty() {
                return None;
            }
            seen.insert(find.to_lowercase())
                .then(|| R::new_rule(find, replace.to_string()))
        })
        .collect()
}

/// Whether `rules`, once [cleaned](clean), fit what the daemon stores.
///
/// # Errors
/// The sentence that says what is too long.
pub fn check<R: WordRule>(rules: &[R]) -> Result<(), String> {
    let rules = clean(rules);
    if rules.len() > MAX_RULES {
        return Err(format!(
            "That is {} rules; a list holds at most {MAX_RULES}.",
            rules.len()
        ));
    }
    for rule in &rules {
        for side in [rule.find(), rule.replace()] {
            let chars = side.chars().count();
            if chars > MAX_RULE_CHARS {
                return Err(format!(
                    "`{}…` is {chars} characters; a word or phrase is at most \
                     {MAX_RULE_CHARS}.",
                    side.chars().take(20).collect::<String>()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn correction(heard: &str, written: &str) -> CorrectionRule {
        CorrectionRule {
            heard: heard.into(),
            written: written.into(),
        }
    }

    #[test]
    fn cleaning_drops_blanks_and_repeats_and_trims() {
        let cleaned = clean(&[
            correction("  super   boys ", " Super Voice "),
            correction("", "Claude Code"),
            correction("clawed code", "  "),
            correction("SUPER BOYS", "Super Toys"),
            correction("clawed code", "Claude Code"),
        ]);
        assert_eq!(
            cleaned,
            [
                correction("super boys", "Super Voice"),
                correction("clawed code", "Claude Code"),
            ]
        );
    }

    #[test]
    fn a_list_too_long_or_a_rule_too_long_is_refused() {
        let many: Vec<_> = (0..=MAX_RULES)
            .map(|n| correction(&format!("word{n}"), "x"))
            .collect();
        assert!(check(&many).is_err());
        assert!(check(&many[..MAX_RULES]).is_ok());
        let long = "a".repeat(MAX_RULE_CHARS + 1);
        assert!(check(&[correction(&long, "x")]).is_err());
        assert!(check(&[correction("x", &long)]).is_err());
        // Blanks are not counted: they are dropped.
        let mut blanks = many[..MAX_RULES].to_vec();
        blanks.push(correction("", ""));
        assert!(check(&blanks).is_ok());
    }

    #[test]
    fn the_wire_names_say_what_each_side_is() {
        let json = serde_json::to_value(PronunciationRule {
            written: "nginx".into(),
            said_as: "engine x".into(),
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "written": "nginx", "said_as": "engine x" })
        );
        let json = serde_json::to_value(correction("clawed code", "Claude Code")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "heard": "clawed code", "written": "Claude Code" })
        );
    }
}
