// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use super_voice_shared::models::word_rules::{CorrectionRule, PronunciationRule};

fn corrections(rules: &[(&str, &str)]) -> WordReplacer {
    let rules: Vec<CorrectionRule> = rules
        .iter()
        .map(|(heard, written)| CorrectionRule {
            heard: (*heard).into(),
            written: (*written).into(),
        })
        .collect();
    WordReplacer::new(&rules)
}

fn pronunciations(rules: &[(&str, &str)]) -> WordReplacer {
    let rules: Vec<PronunciationRule> = rules
        .iter()
        .map(|(written, said_as)| PronunciationRule {
            written: (*written).into(),
            said_as: (*said_as).into(),
        })
        .collect();
    WordReplacer::new(&rules)
}

#[test]
fn a_phrase_is_replaced_exactly_as_written() {
    let rules = corrections(&[
        ("super boys", "Super Voice"),
        ("clawed code", "Claude Code"),
    ]);
    assert_eq!(
        rules.apply("i asked clawed code about super boys."),
        "i asked Claude Code about Super Voice."
    );
}

#[test]
fn only_whole_words_match() {
    let rules = corrections(&[("claude", "Claude"), ("v2", "version two")]);
    assert_eq!(rules.apply("Claudette and claude"), "Claudette and Claude");
    assert_eq!(rules.apply("v20 not v2"), "v20 not version two");
    assert_eq!(
        rules.apply("myclaude claude_x claude"),
        "myclaude claude_x Claude"
    );
    // Punctuation ends a word.
    assert_eq!(
        rules.apply("(claude), claude's, claude-like"),
        "(Claude), Claude's, Claude-like"
    );
}

#[test]
fn case_does_not_matter_to_the_match_and_is_kept_in_the_replacement() {
    let rules = pronunciations(&[("nginx", "engine x"), ("GPUI", "G P U I")]);
    assert_eq!(
        rules.apply("NGINX, Nginx and nginx run gpui"),
        "engine x, engine x and engine x run G P U I"
    );
}

#[test]
fn the_longest_rule_wins_where_several_match() {
    let rules = corrections(&[("clawed", "Clawed"), ("clawed code", "Claude Code")]);
    assert_eq!(
        rules.apply("clawed code, clawed hands"),
        "Claude Code, Clawed hands"
    );
    // Leftmost first: the earlier match is taken, and the text it covered is
    // not looked at again.
    let rules = corrections(&[("super boys", "Super Voice"), ("boys club", "Boys Club")]);
    assert_eq!(rules.apply("super boys club"), "Super Voice club");
}

#[test]
fn a_replacement_is_not_replaced_again() {
    let rules = corrections(&[("a", "b"), ("b", "c")]);
    assert_eq!(rules.apply("a b"), "b c");
}

#[test]
fn a_space_in_a_rule_matches_any_whitespace() {
    let rules = corrections(&[("super boys", "Super Voice")]);
    assert_eq!(rules.apply("super\n  boys"), "Super Voice");
    assert_eq!(rules.apply("superboys"), "superboys");
}

#[test]
fn unicode_words_have_unicode_boundaries() {
    let rules = pronunciations(&[("Menjivar", "Men-hee-var"), ("école", "ay-coal")]);
    assert_eq!(rules.apply("Jorge Menjivar."), "Jorge Men-hee-var.");
    assert_eq!(rules.apply("ÉCOLE, écoles"), "ay-coal, écoles");
    // A combining mark is part of the word before it.
    let rules = pronunciations(&[("cafe", "coffee place")]);
    assert_eq!(
        rules.apply("cafe\u{0301} cafe"),
        "cafe\u{0301} coffee place"
    );
    // Greek and Cyrillic are cased too.
    let rules = corrections(&[("σοφία", "Sophia"), ("москва", "Moscow")]);
    assert_eq!(rules.apply("ΣΟΦΊΑ МОСКВА"), "Sophia Moscow");
    assert_eq!(rules.apply("Σοφία"), "Sophia");
}

#[test]
fn a_script_without_spaces_matches_inside_a_run() {
    let rules = corrections(&[("东京", "Tokyo")]);
    assert_eq!(rules.apply("我去东京了"), "我去Tokyo了");
}

#[test]
fn a_rule_ending_in_punctuation_needs_no_boundary_there() {
    let rules = pronunciations(&[("C++", "C plus plus"), (".NET", "dot net")]);
    assert_eq!(
        rules.apply("C++ and .NET, not C++x"),
        "C plus plus and dot net, not C plus plusx"
    );
}

#[test]
fn empty_rules_and_empty_text_change_nothing() {
    let rules = corrections(&[("", "x"), ("y", ""), ("  ", "z")]);
    assert!(rules.is_empty());
    assert!(matches!(rules.apply("x y z"), Cow::Borrowed("x y z")));
    let rules = corrections(&[("x", "y")]);
    assert_eq!(rules.apply(""), "");
    assert!(matches!(rules.apply("nothing here"), Cow::Borrowed(_)));
}

#[test]
fn of_two_rules_for_the_same_words_the_first_applies() {
    let rules = corrections(&[("super boys", "Super Voice"), ("Super Boys", "Super Toys")]);
    assert_eq!(rules.apply("super boys"), "Super Voice");
}
