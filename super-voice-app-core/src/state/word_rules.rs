// SPDX-License-Identifier: GPL-3.0-only
//! One of the user's word lists, as its editor shows it: the corrections on
//! speech to text's Behavior page, or the pronunciations on text to
//! speech's.

use super::contexts::RowId;

/// Which list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WordList {
    /// How to write the words the model keeps mishearing: heard, written.
    Corrections,
    /// How to say words read as spelled otherwise: written, said as.
    Pronunciations,
}

/// One side of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The words looked for: heard, for a correction; written, for a
    /// pronunciation.
    Find,
    /// What goes in their place: written, for a correction; said as, for a
    /// pronunciation.
    Replace,
}

/// One rule as its row holds it, typed or stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairRow {
    /// The row's id, kept for its life so the row Enter made can be focused.
    pub row: RowId,
    pub find: String,
    pub replace: String,
}

impl PairRow {
    /// A row holding `find` and `replace`.
    #[must_use]
    pub fn new(find: &str, replace: &str) -> Self {
        Self {
            row: RowId::unique(),
            find: find.to_string(),
            replace: replace.to_string(),
        }
    }

    /// The side `side` of it.
    #[must_use]
    pub fn side(&self, side: Side) -> &str {
        match side {
            Side::Find => &self.find,
            Side::Replace => &self.replace,
        }
    }
}

/// A rule as the daemon has it: the words looked for, and what replaces
/// them.
pub type Rule = (String, String);

/// The editor over one list.
#[derive(Debug, Clone)]
pub struct WordRulesState {
    pub list: WordList,
    /// One row per rule, and an empty one at the end for the next.
    pub rows: Vec<PairRow>,
    /// The list the daemon has stored.
    pub stored: Vec<Rule>,
    /// The list last sent to be stored, until the daemon answers.
    pub saving: Option<Vec<Rule>>,
    /// Whether the list has been read.
    pub loaded: bool,
}

impl WordRulesState {
    /// An editor over `list`, before it is read.
    #[must_use]
    pub fn new(list: WordList) -> Self {
        Self {
            list,
            rows: vec![PairRow::new("", "")],
            stored: Vec::new(),
            saving: None,
            loaded: false,
        }
    }

    /// Rows for `rules`, and the empty one the next rule goes in.
    #[must_use]
    pub fn rows_for(rules: &[Rule]) -> Vec<PairRow> {
        rules
            .iter()
            .map(|(find, replace)| PairRow::new(find, replace))
            .chain(std::iter::once(PairRow::new("", "")))
            .collect()
    }

    /// The list the rows hold, as the daemon would store it: blank and
    /// repeated rules dropped, each side trimmed.
    ///
    /// A row with nothing to replace with is one still being typed, so it is
    /// left out, unless the daemon holds it already: a correction with
    /// nothing written, taking a word out, set by another client, stays.
    #[must_use]
    pub fn typed(&self) -> Vec<Rule> {
        let held = self.held();
        let rules: Vec<_> = self
            .rows
            .iter()
            .filter(|row| {
                !row.replace.trim().is_empty() || {
                    let find = row.find.split_whitespace().collect::<Vec<_>>().join(" ");
                    held.iter()
                        .any(|(held_find, replace)| replace.is_empty() && *held_find == find)
                }
            })
            .map(
                |row| super_voice_shared::models::word_rules::CorrectionRule {
                    heard: row.find.clone(),
                    written: row.replace.clone(),
                },
            )
            .collect();
        super_voice_shared::models::word_rules::clean(&rules)
            .into_iter()
            .map(|rule| (rule.heard, rule.written))
            .collect()
    }

    /// The list the daemon has, or will have once the save in flight lands.
    #[must_use]
    pub fn held(&self) -> &[Rule] {
        self.saving.as_deref().unwrap_or(&self.stored)
    }
}
