// SPDX-License-Identifier: GPL-3.0-only
//! Putting the user's words in: a correction into every transcript, a
//! pronunciation into every text spoken.
//!
//! The lists are the user's
//! ([`word_rules`](super_voice_shared::models::word_rules)); this is how one
//! is applied to a text, the same way for both features:
//!
//! - **Whole words.** A rule matches a word or phrase, never part of a word:
//!   `Claude` is not found in `Claudette`, nor `v2` in `v20`. A word is
//!   letters, digits, `_` and combining marks, in any script. Where a rule
//!   starts or ends on something else (`C++`, `.NET`) that end needs no
//!   boundary. Scripts written without spaces between words (Chinese,
//!   Japanese, Thai and their neighbours) have no boundaries to look for, so
//!   a rule in one matches wherever its characters are.
//! - **Any case.** `NGINX`, `nginx` and `Nginx` all match the rule for
//!   `nginx`, character by character, as Unicode lowercases them.
//! - **Any spacing.** A space in a rule matches any run of whitespace, so
//!   `super boys` is found across a line break too.
//! - **Exactly as written.** The replacement goes in as the user typed it,
//!   case and all, and is not looked at again: one rule's output is never
//!   another's input.
//! - **Leftmost, then longest.** The text is read from the start; where
//!   several rules match at the same place, the longest wins, so a rule for
//!   `clawed code` beats one for `clawed`.
//! - **Nothing takes the words out.** A rule replacing with nothing (a
//!   correction for a filler word) removes the words and tidies the gap they
//!   leave, so the text reads as if they were never there: one space between
//!   the words either side, none before a mark (`I think um.` →
//!   `I think.`), and the comma that set them off where nothing needs it
//!   (`Um, I think` → `I think`, `So, um, I think` → `So, I think`). Where
//!   the words began a sentence with a capital, the word now starting it
//!   gets one (`Um, so we go.` → `So we go.`), when it is all lowercase:
//!   `iPhone`, `macOS` and acronyms stay as they are. Elsewhere the words
//!   around keep their case, as they do for any rule.
//!
//! No regular expressions: what a user types is the words to find.

use std::borrow::Cow;
use std::collections::HashMap;

use super_voice_shared::models::word_rules::{WordRule, clean};

/// One rule, ready to look for.
#[derive(Debug, Clone)]
struct Compiled {
    /// The words looked for, as characters. A space stands for any run of
    /// whitespace.
    find: Vec<char>,
    /// What goes in their place. Empty takes them out.
    replace: String,
}

/// A list of rules, ready to apply to texts.
#[derive(Debug, Clone, Default)]
pub struct WordReplacer {
    rules: Vec<Compiled>,
    /// Which rules can start at a character, by the character lowercased:
    /// indices into `rules`, longest first.
    by_first: HashMap<char, Vec<usize>>,
}

impl WordReplacer {
    /// The replacer for `rules`, [cleaned](clean) first: a blank or repeated
    /// rule does nothing.
    #[must_use]
    pub fn new<R: WordRule>(rules: &[R]) -> Self {
        let rules: Vec<Compiled> = clean(rules)
            .iter()
            .map(|rule| Compiled {
                find: rule.find().chars().collect(),
                replace: rule.replace().to_string(),
            })
            .collect();
        let mut by_first: HashMap<char, Vec<usize>> = HashMap::new();
        for (index, rule) in rules.iter().enumerate() {
            if let Some(first) = rule.find.first() {
                by_first.entry(fold(*first)).or_default().push(index);
            }
        }
        // Longest first, so the first that matches at a place is the
        // longest; the user's order among equals.
        for candidates in by_first.values_mut() {
            candidates.sort_by_key(|index| std::cmp::Reverse(rules[*index].find.len()));
        }
        Self { rules, by_first }
    }

    /// Whether there is no rule to apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// `text` with every rule applied. Borrowed when nothing matched.
    #[must_use]
    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.is_empty() {
            return Cow::Borrowed(text);
        }
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut out: Option<String> = None;
        // Bytes of `text` before here are in `out` already.
        let mut copied = 0;
        // The word, as an index into `chars`, that now starts a sentence
        // whose capitalized first words were taken out: its first letter
        // goes in uppercase.
        let mut capital_at = None;
        let mut at = 0;
        while at < chars.len() {
            let Some((end, replace)) = self.match_at(&chars, at) else {
                at += 1;
                continue;
            };
            let out = out.get_or_insert_with(|| String::with_capacity(text.len()));
            // A word matched where a capital was due: taken out too, it
            // hands the capital on; replaced, it goes in as written.
            let inherited = capital_at == Some(at);
            if inherited {
                capital_at = None;
            }
            push_copied(out, text, &chars, copied..chars[at].0, &mut capital_at);
            let next = if replace.is_empty() {
                let capital = inherited || chars[at].1.is_uppercase();
                let (next, word) = close_gap(out, &chars, end, capital);
                capital_at = word;
                next
            } else {
                out.push_str(replace);
                end
            };
            copied = chars.get(next).map_or(text.len(), |(byte, _)| *byte);
            at = next;
        }
        match out {
            None => Cow::Borrowed(text),
            Some(mut out) => {
                push_copied(&mut out, text, &chars, copied..text.len(), &mut capital_at);
                Cow::Owned(out)
            }
        }
    }

    /// The longest rule matching at `at`: where its match ends, as an index
    /// into `chars`, and what replaces it.
    fn match_at(&self, chars: &[(usize, char)], at: usize) -> Option<(usize, &str)> {
        let candidates = self.by_first.get(&fold(chars[at].1))?;
        candidates.iter().find_map(|index| {
            let rule = &self.rules[*index];
            let end = matches(&rule.find, chars, at)?;
            Some((end, rule.replace.as_str()))
        })
    }
}

/// Tidies the gap words taken out leave, `out` being the text before them
/// and `chars[end..]` the text after: where to go on reading from, and the
/// word to capitalize there, if any.
///
/// - Between two words, one space stays: the one before.
/// - Before a mark (`,`, `.`, `)`), no space: the mark follows the word
///   before. A sentence's end after a comma takes the comma's place.
/// - A comma after the words goes too, with its space, where nothing before
///   needs it: at the start of the text or of a line, after another comma,
///   or after a sentence's end. So does a sentence's end, at the start or
///   after another one: a sentence of nothing but the words goes.
/// - At the end of the text, no space and no comma is left trailing.
/// - Where the words started a sentence (the start of the text or of a
///   line, or after `.`, `?` or `!` and a space) and were `capital`, the
///   word now starting it is capitalized, when it is all lowercase.
fn close_gap(
    out: &mut String,
    chars: &[(usize, char)],
    end: usize,
    capital: bool,
) -> (usize, Option<usize>) {
    let after_space = skip_whitespace(chars, end);
    let kept = out.trim_end().len();
    let before = out[..kept].chars().next_back();
    let spaced_before = kept < out.len();
    let line_start = before.is_none() || out[kept..].contains('\n');
    let Some(next) = chars.get(after_space).map(|(_, c)| *c) else {
        out.truncate(kept);
        drop_pause(out, before);
        return (after_space, None);
    };
    let sentence_start =
        line_start || (spaced_before && before.is_some_and(|b| matches!(b, '.' | '?' | '!')));
    let capital_at = |next: usize| {
        let word = skip_whitespace(chars, next);
        (capital && sentence_start && all_lowercase(chars, word)).then_some(word)
    };
    let mark_goes = if pause(next) {
        line_start || before.is_some_and(|b| pause(b) || stop(b))
    } else {
        stop(next) && (line_start || before.is_some_and(stop))
    };
    if mark_goes {
        let resume = skip_whitespace(chars, after_space + 1);
        if resume == chars.len() {
            out.truncate(kept);
            drop_pause(out, before);
        } else if before.is_some() && !spaced_before {
            // The space after the mark is the only one left between words.
            return (after_space + 1, capital_at(resume));
        }
        return (resume, capital_at(resume));
    }
    if closing(next) {
        out.truncate(kept);
        if stop(next) {
            drop_pause(out, before);
        }
        return (after_space, None);
    }
    if before.is_none() || spaced_before {
        (after_space, capital_at(after_space))
    } else {
        // Nothing between the word before and these (a script written
        // without spaces, or an opening bracket): what came after stays.
        (end, None)
    }
}

/// Whether the word at `at` is one to capitalize: it starts with a
/// lowercase letter and has no capital, digit or `_` in it, so a name like
/// `iPhone` or `macOS`, an acronym or a word of code is left as it is, and
/// so is a word in a script without case.
fn all_lowercase(chars: &[(usize, char)], at: usize) -> bool {
    chars.get(at).is_some_and(|(_, c)| c.is_lowercase())
        && chars[at..]
            .iter()
            .map(|(_, c)| *c)
            .take_while(|c| is_word(*c))
            .all(|c| !c.is_uppercase() && !c.is_numeric() && c != '_')
}

/// `text[bytes]` onto `out`, with the first letter of the word at
/// `capital_at` in uppercase when it is in there. Either way the capital is
/// spent.
fn push_copied(
    out: &mut String,
    text: &str,
    chars: &[(usize, char)],
    bytes: std::ops::Range<usize>,
    capital_at: &mut Option<usize>,
) {
    let capital = capital_at
        .take()
        .map(|at| chars[at])
        .filter(|(byte, _)| bytes.contains(byte));
    match capital {
        Some((byte, letter)) => {
            out.push_str(&text[bytes.start..byte]);
            out.extend(letter.to_uppercase());
            out.push_str(&text[byte + letter.len_utf8()..bytes.end]);
        }
        None => out.push_str(&text[bytes]),
    }
}

/// `out`, ending in `before` with no space after it, without that mark when
/// it pauses: nothing follows it now that the words after it are out.
fn drop_pause(out: &mut String, before: Option<char>) {
    if let Some(b) = before.filter(|b| pause(*b)) {
        out.truncate(out.len() - b.len_utf8());
        let left = out.trim_end().len();
        out.truncate(left);
    }
}

/// The first index from `at` that is not whitespace.
fn skip_whitespace(chars: &[(usize, char)], mut at: usize) -> usize {
    while chars.get(at).is_some_and(|(_, c)| c.is_whitespace()) {
        at += 1;
    }
    at
}

/// Whether `c` is a mark that pauses inside a sentence.
fn pause(c: char) -> bool {
    matches!(c, ',' | ';' | ':' | '，' | '、' | '；' | '：')
}

/// Whether `c` is a mark that ends a sentence.
fn stop(c: char) -> bool {
    matches!(c, '.' | '?' | '!' | '…' | '。' | '？' | '！')
}

/// Whether `c` is a mark written right after the word before it.
fn closing(c: char) -> bool {
    pause(c) || stop(c) || matches!(c, ')' | ']' | '}' | '»' | '”' | '’' | '）' | '」' | '』')
}

/// Where `find` matching `chars` from `at` ends, if it does, whole words
/// only.
fn matches(find: &[char], chars: &[(usize, char)], at: usize) -> Option<usize> {
    let (first, last) = (*find.first()?, *find.last()?);
    if is_word(first) && at > 0 && joined(chars[at - 1].1, chars[at].1) {
        return None;
    }
    let mut here = at;
    for wanted in find {
        if *wanted == ' ' {
            let start = here;
            while chars.get(here).is_some_and(|(_, c)| c.is_whitespace()) {
                here += 1;
            }
            if here == start {
                return None;
            }
        } else {
            let (_, got) = *chars.get(here)?;
            if !same_letter(*wanted, got) {
                return None;
            }
            here += 1;
        }
    }
    if is_word(last) && here < chars.len() && joined(chars[here - 1].1, chars[here].1) {
        return None;
    }
    Some(here)
}

/// A character as compared: its lowercase, the first character of it.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Whether `a` and `b` are the same letter in any case.
fn same_letter(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Whether `a` then `b` are inside one word, so a match may not end between
/// them.
fn joined(a: char, b: char) -> bool {
    is_word(a) && is_word(b) && !unspaced(a) && !unspaced(b)
}

/// Whether `c` is part of a word: a letter or digit of any script, `_`, or a
/// combining mark (the accent of a decomposed `é`).
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || combining(c)
}

/// The combining marks' blocks.
fn combining(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

/// Whether `c` is of a script written without spaces between its words, so
/// its words have no boundary to find.
fn unspaced(c: char) -> bool {
    matches!(
        c,
        // Thai, Lao
        '\u{0E00}'..='\u{0EFF}'
            // Myanmar
            | '\u{1000}'..='\u{109F}'
            // Khmer
            | '\u{1780}'..='\u{17FF}'
            // Hiragana, Katakana
            | '\u{3040}'..='\u{30FF}'
            // CJK ideographs, extension A, compatibility
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            // Halfwidth katakana
            | '\u{FF66}'..='\u{FF9F}'
            // CJK extensions B onwards
            | '\u{20000}'..='\u{3134F}'
    )
}

#[cfg(test)]
#[path = "word_rules_tests.rs"]
mod tests;
