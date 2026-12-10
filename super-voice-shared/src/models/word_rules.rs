// SPDX-License-Identifier: GPL-3.0-only

//! The user's two word lists: how to say a word, and how to write one the
//! model keeps mishearing.
//!
//! - A [`PronunciationRule`] is for text to speech: every text Super Voice
//!   speaks has each `written` word or phrase said as `said_as`
//!   (`kubectl` → `cube control`).
//! - A [`CorrectionRule`] is for speech to text: every transcript has each
//!   `heard` word or phrase written as `written` (`super boys` →
//!   `Super Voice`). An empty `written` takes the words out: a rule for `um`
//!   with nothing written removes the filler.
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
    /// What is written in its place, exactly as given. Empty takes the words
    /// out of the transcript, with the space they leave. Where they started a
    /// sentence with a capital, the word now starting it gets one.
    #[cfg_attr(feature = "openapi", schema(example = "Super Voice"))]
    #[serde(default)]
    pub written: String,
}

/// One rule of either list: a word or phrase to find, and what replaces it.
pub trait WordRule: Clone {
    /// Whether an empty [`replace`](Self::replace) is a rule of its own,
    /// taking the words out, rather than one with a side missing.
    const MAY_REPLACE_WITH_NOTHING: bool;
    /// The word or phrase looked for.
    fn find(&self) -> &str;
    /// What replaces it.
    fn replace(&self) -> &str;
    /// A rule finding `find` and replacing it with `replace`.
    fn new_rule(find: String, replace: String) -> Self;
}

impl WordRule for PronunciationRule {
    const MAY_REPLACE_WITH_NOTHING: bool = false;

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
    // A correction may take words out: a filler the model writes down.
    const MAY_REPLACE_WITH_NOTHING: bool = true;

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
/// word or phrase looked for collapsed to single spaces, a rule missing a
/// side dropped, and of two rules looking for the same words, without regard
/// to case, the first kept.
///
/// A rule with nothing to look for is always dropped: the app edits a list
/// as one row per rule and keeps an empty row for the next one, so blanks
/// arrive by design. A rule with nothing to replace with is kept where the
/// list [may replace with nothing](WordRule::MAY_REPLACE_WITH_NOTHING) (a
/// correction taking a word out) and dropped otherwise.
#[must_use]
pub fn clean<R: WordRule>(rules: &[R]) -> Vec<R> {
    let mut seen = std::collections::HashSet::new();
    rules
        .iter()
        .filter_map(|rule| {
            let find = rule.find().split_whitespace().collect::<Vec<_>>().join(" ");
            let replace = rule.replace().trim();
            if find.is_empty() || (replace.is_empty() && !R::MAY_REPLACE_WITH_NOTHING) {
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

    fn pronunciation(written: &str, said_as: &str) -> PronunciationRule {
        PronunciationRule {
            written: written.into(),
            said_as: said_as.into(),
        }
    }

    #[test]
    fn cleaning_drops_blanks_and_repeats_and_trims() {
        let cleaned = clean(&[
            correction("  super   boys ", " Super Voice "),
            correction("", "Claude Code"),
            correction("", ""),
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
    fn a_correction_with_nothing_written_is_kept_to_take_the_words_out() {
        let cleaned = clean(&[
            correction(" um ", ""),
            correction("you  know", "   "),
            correction("UM", "uh"),
        ]);
        assert_eq!(cleaned, [correction("um", ""), correction("you know", "")]);
        assert!(check(&cleaned).is_ok());
    }

    #[test]
    fn a_pronunciation_with_nothing_to_say_is_still_dropped() {
        let cleaned = clean(&[
            pronunciation("nginx", " "),
            pronunciation("kubectl", ""),
            pronunciation("nginx", "engine x"),
        ]);
        assert_eq!(cleaned, [pronunciation("nginx", "engine x")]);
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
