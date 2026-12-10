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
    let rules = corrections(&[("", "x"), ("  ", "z"), ("", "")]);
    assert!(rules.is_empty());
    assert!(matches!(rules.apply("x y z"), Cow::Borrowed("x y z")));
    // Saying a word as nothing is not a pronunciation.
    let rules = pronunciations(&[("y", ""), ("z", "  ")]);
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

#[test]
fn a_correction_with_nothing_written_takes_the_word_out() {
    let rules = corrections(&[("um", "")]);
    // At the start, in the middle and at the end.
    assert_eq!(rules.apply("um I think so"), "I think so");
    assert_eq!(rules.apply("I um think so"), "I think so");
    assert_eq!(rules.apply("I think so um"), "I think so");
    assert_eq!(rules.apply("um"), "");
    // Whole words only, as any rule.
    assert_eq!(rules.apply("umbrella and drum"), "umbrella and drum");
    assert!(matches!(rules.apply("I think so"), Cow::Borrowed(_)));
}

#[test]
fn a_word_taken_out_leaves_no_space_before_a_mark() {
    let rules = corrections(&[("um", "")]);
    assert_eq!(rules.apply("I think um."), "I think.");
    assert_eq!(rules.apply("Is it um?"), "Is it?");
    assert_eq!(rules.apply("I said um, okay"), "I said, okay");
    assert_eq!(rules.apply("(as I said um) yes"), "(as I said) yes");
}

#[test]
fn a_word_taken_out_takes_the_comma_that_set_it_off() {
    let rules = corrections(&[("um", ""), ("uh", "")]);
    assert_eq!(rules.apply("Um, I think so."), "I think so.");
    assert_eq!(rules.apply("So, um, I think so."), "So, I think so.");
    assert_eq!(rules.apply("So, um, uh, I think so."), "So, I think so.");
    assert_eq!(rules.apply("I think so, um."), "I think so.");
    assert_eq!(rules.apply("I think so, um"), "I think so");
    assert_eq!(rules.apply("I think so, um,"), "I think so");
    assert_eq!(rules.apply("Right. Um, next."), "Right. Next.");
    // A sentence of nothing but the word goes.
    assert_eq!(rules.apply("Right. Um. Next."), "Right. Next.");
    assert_eq!(rules.apply("Um. Next."), "Next.");
    assert_eq!(rules.apply("Right. Um."), "Right.");
    assert_eq!(rules.apply("So,um, I think"), "So, I think");
}

#[test]
fn a_word_taken_out_matches_any_case_and_leaves_the_rest_as_it_is() {
    let rules = corrections(&[("um", ""), ("you know", "")]);
    assert_eq!(rules.apply("UM I Um think um"), "I think");
    // Mid-sentence, the word after keeps its case, as it does beside any
    // rule's replacement.
    assert_eq!(rules.apply("We Um, so we go."), "We, so we go.");
    assert_eq!(
        rules.apply("It is, You  Know, fine. you\nknow It works"),
        "It is, fine. It works"
    );
}

#[test]
fn a_word_taken_out_keeps_the_text_around_it() {
    let rules = corrections(&[("um", ""), ("clawed code", "Claude Code")]);
    // One rule taking a word out beside another replacing one.
    assert_eq!(
        rules.apply("ask um clawed code um about it"),
        "ask Claude Code about it"
    );
    // A line break after the word: the space before it stays.
    assert_eq!(rules.apply("I um\nthink"), "I think");
    // Repeated.
    assert_eq!(rules.apply("I um um think"), "I think");
    // A script written without spaces closes up.
    let rules = corrections(&[("嗯", "")]);
    assert_eq!(rules.apply("我嗯想，嗯，好。"), "我想，好。");
}

#[test]
fn the_word_that_now_starts_a_sentence_is_capitalized() {
    let rules = corrections(&[("um", ""), ("you know", "")]);
    // At the start of the text, after each sentence's end, after a line
    // break.
    assert_eq!(rules.apply("Um, so we go."), "So we go.");
    assert_eq!(rules.apply("Um so we go."), "So we go.");
    assert_eq!(rules.apply("Right. Um, next."), "Right. Next.");
    assert_eq!(rules.apply("Right? Um, next."), "Right? Next.");
    assert_eq!(rules.apply("Right! Um next."), "Right! Next.");
    assert_eq!(rules.apply("Right\nUm, next."), "Right\nNext.");
    // Words taken out one after another hand the capital on.
    assert_eq!(rules.apply("Um, um, you know, so."), "So.");
    // The words a correction puts in go in as written.
    let replaced = corrections(&[("um", ""), ("clawed code", "Claude code")]);
    assert_eq!(
        replaced.apply("Um, clawed code works."),
        "Claude code works."
    );
}

#[test]
fn a_capital_is_given_only_where_one_was_taken() {
    let rules = corrections(&[("um", "")]);
    // The model had not capitalized the word: no sentence start to keep.
    assert_eq!(rules.apply("um, so we go."), "so we go.");
    assert_eq!(rules.apply("Right. um, next."), "Right. next.");
    // Mid-sentence, nothing is re-cased.
    assert_eq!(rules.apply("I said Um, okay"), "I said, okay");
    assert_eq!(rules.apply("So, Um, we go"), "So, we go");
    assert_eq!(rules.apply("so um we go"), "so we go");
}

#[test]
fn a_word_with_a_capital_or_a_digit_keeps_its_case() {
    let rules = corrections(&[("um", "")]);
    assert_eq!(rules.apply("Um, iPhone sales rose."), "iPhone sales rose.");
    assert_eq!(rules.apply("Um, macOS works."), "macOS works.");
    assert_eq!(rules.apply("Um, NASA called."), "NASA called.");
    assert_eq!(rules.apply("Um, v2 ships."), "v2 ships.");
    assert_eq!(rules.apply("Um, snake_case wins."), "snake_case wins.");
}

#[test]
fn a_capital_is_given_in_any_script_that_has_one() {
    let rules = corrections(&[("euh", ""), ("嗯", "")]);
    assert_eq!(rules.apply("Euh, élise arrive."), "Élise arrive.");
    assert_eq!(rules.apply("Bon. Euh, ça va."), "Bon. Ça va.");
    // A script without case is left as it is.
    assert_eq!(rules.apply("嗯，我想。"), "我想。");
    let rules = corrections(&[("Ну", "")]);
    assert_eq!(rules.apply("Ну, давай."), "Давай.");
}
