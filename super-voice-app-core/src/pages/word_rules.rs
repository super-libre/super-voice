// SPDX-License-Identifier: GPL-3.0-only
//! A word list's editor: the corrections on speech to text's Behavior page,
//! the pronunciations on text to speech's. One row per rule, two fields
//! each, and an empty row at the end for the next.
//!
//! Enter in the first field goes to the second; Enter in the second stores
//! the list and opens a new row below. Leaving a field, or removing a row,
//! stores it too, when it changed. The daemon stores the list cleaned (blank
//! and repeated rules dropped). A row with nothing to replace with yet is one
//! still being typed and is not sent; a correction the daemon already holds
//! with nothing written (one taking a word out) is kept as it is.
//!
//! What the user is typing is theirs: a list read again under the editor
//! (another app changed it, or this one's own save comes back) replaces the
//! rows only when they hold nothing unsaved.

use super_voice_shared::models::word_rules::{CorrectionRule, PronunciationRule};

use crate::daemon::client::{
    get_corrections, get_pronunciations, set_corrections, set_pronunciations,
};
use crate::state::contexts::RowId;
use crate::state::word_rules::{PairRow, Rule, Side, WordList, WordRulesState};

/// What happened in the editor: something the user did, or the answer to
/// work an [`Effect`] started.
#[derive(Debug, Clone)]
pub enum Input {
    /// Read the list: the page was opened, or another app changed it.
    Reload,
    /// The list was read.
    Loaded(Vec<Rule>),
    /// A field now holds this.
    Changed {
        index: usize,
        side: Side,
        value: String,
    },
    /// Enter in a field.
    Submitted { index: usize, side: Side },
    /// A row's remove button.
    Removed(usize),
    /// A field lost the cursor.
    Left,
    /// The daemon stored this list, as it stored it, or why not.
    Saved(Result<Vec<Rule>, String>),
}

/// Work [`update`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Read the list ([`run_load`]); answers [`Input::Loaded`].
    Load(WordList),
    /// Store this list ([`run_save`]); answers [`Input::Saved`].
    Save(WordList, Vec<Rule>),
    /// Put the cursor in this field.
    Focus(RowId, Side),
}

/// Something to tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The list could not be stored.
    CouldNotSave(String),
}

/// What an [`update`] asks of the app.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The work to start, in order.
    pub effects: Vec<Effect>,
    /// Whether the editor's notice is out of date and goes. Applied before
    /// [`notice`](Self::notice).
    pub clear_notice: bool,
    /// What to tell the user.
    pub notice: Option<Notice>,
}

/// What `input` does to the editor.
pub fn update(state: &mut WordRulesState, input: Input) -> Outcome {
    let mut out = Outcome::default();
    match input {
        Input::Reload => out.effects.push(Effect::Load(state.list)),
        Input::Loaded(rules) => {
            let typed = state.typed();
            // Rows already showing the list stay, cursor and all; rows with
            // nothing unsaved show the list; rows being typed into stay as
            // typed.
            if !state.loaded || (typed != rules && typed == state.held()) {
                state.rows = WordRulesState::rows_for(&rules);
            }
            state.stored = rules;
            state.loaded = true;
        }
        Input::Changed { index, side, value } => {
            if let Some(row) = state.rows.get_mut(index) {
                match side {
                    Side::Find => row.find = value,
                    Side::Replace => row.replace = value,
                }
            }
        }
        Input::Submitted {
            index,
            side: Side::Find,
        } => {
            if let Some(row) = state.rows.get(index) {
                out.effects.push(Effect::Focus(row.row, Side::Replace));
            }
        }
        Input::Submitted {
            index,
            side: Side::Replace,
        } => {
            if index < state.rows.len() {
                let row = PairRow::new("", "");
                let id = row.row;
                state.rows.insert(index + 1, row);
                out.effects.push(Effect::Focus(id, Side::Find));
                save_if_changed(state, &mut out);
            }
        }
        // Never the last row left: with none, there is nowhere to type.
        Input::Removed(index) => {
            if state.rows.len() > 1 && index < state.rows.len() {
                state.rows.remove(index);
                let focus = index.min(state.rows.len() - 1);
                out.effects
                    .push(Effect::Focus(state.rows[focus].row, Side::Find));
                save_if_changed(state, &mut out);
            }
        }
        Input::Left => save_if_changed(state, &mut out),
        Input::Saved(Ok(rules)) => {
            state.saving = None;
            state.stored = rules;
        }
        Input::Saved(Err(e)) => {
            log::warn!("{:?}: {e}", state.list);
            // Sent again at the next change: the rows still hold it.
            state.saving = None;
            out.notice = Some(Notice::CouldNotSave(e));
        }
    }
    out
}

/// Store the list the rows hold, when it is not what the daemon has or is
/// about to have.
fn save_if_changed(state: &mut WordRulesState, out: &mut Outcome) {
    if !state.loaded {
        return;
    }
    let typed = state.typed();
    if typed != state.held() {
        state.saving = Some(typed.clone());
        out.clear_notice = true;
        out.effects.push(Effect::Save(state.list, typed));
    }
}

/// The words an editor over `list` shows, as message keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keys {
    /// The row's title.
    pub title: &'static str,
    /// The line under it.
    pub description: &'static str,
    /// The first field's placeholder.
    pub find: &'static str,
    /// The second field's placeholder.
    pub replace: &'static str,
    /// The remove button's label.
    pub remove: &'static str,
    /// The notice when the list could not be stored, with `$error`.
    pub could_not_save: &'static str,
}

/// The words an editor over `list` shows.
#[must_use]
pub const fn keys(list: WordList) -> Keys {
    match list {
        WordList::Corrections => Keys {
            title: "corrections",
            description: "corrections-description",
            find: "correction-heard",
            replace: "correction-written",
            remove: "remove-correction",
            could_not_save: "corrections-could-not-save",
        },
        WordList::Pronunciations => Keys {
            title: "pronunciation-words",
            description: "pronunciation-description",
            find: "pronunciation-written",
            replace: "pronunciation-said",
            remove: "remove-pronunciation",
            could_not_save: "pronunciation-could-not-save",
        },
    }
}

/// The words of a notice, in the app's language.
#[must_use]
pub fn notice_text(list: WordList, notice: &Notice) -> String {
    let Notice::CouldNotSave(error) = notice;
    crate::i18n::text(keys(list).could_not_save, &[("error", error)])
        .replace(['\u{2068}', '\u{2069}'], "")
}

/// Read `list`. One the daemon can't say reads as empty, as a daemon older
/// than the setting has it.
pub async fn run_load(list: WordList) -> Input {
    let rules = match list {
        WordList::Corrections => get_corrections()
            .await
            .map(|rules| rules.into_iter().map(|r| (r.heard, r.written)).collect()),
        WordList::Pronunciations => get_pronunciations()
            .await
            .map(|rules| rules.into_iter().map(|r| (r.written, r.said_as)).collect()),
    };
    Input::Loaded(
        rules
            .inspect_err(|e| log::warn!("Could not read the {list:?}: {e}"))
            .unwrap_or_default(),
    )
}

/// Store `rules` as `list`.
pub async fn run_save(list: WordList, rules: Vec<Rule>) -> Input {
    let stored = match list {
        WordList::Corrections => set_corrections(
            rules
                .into_iter()
                .map(|(heard, written)| CorrectionRule { heard, written })
                .collect(),
        )
        .await
        .map(|rules| rules.into_iter().map(|r| (r.heard, r.written)).collect()),
        WordList::Pronunciations => set_pronunciations(
            rules
                .into_iter()
                .map(|(written, said_as)| PronunciationRule { written, said_as })
                .collect(),
        )
        .await
        .map(|rules| rules.into_iter().map(|r| (r.written, r.said_as)).collect()),
    };
    Input::Saved(stored.map_err(|e| e.to_string()))
}

/// The `settings_changed` name of `list`, which says another app changed it.
#[must_use]
pub const fn setting(list: WordList) -> &'static str {
    match list {
        WordList::Corrections => "corrections",
        WordList::Pronunciations => "pronunciations",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(find: &str, replace: &str) -> Rule {
        (find.to_string(), replace.to_string())
    }

    fn loaded(rules: &[Rule]) -> WordRulesState {
        let mut state = WordRulesState::new(WordList::Corrections);
        update(&mut state, Input::Loaded(rules.to_vec()));
        state
    }

    fn type_in(state: &mut WordRulesState, index: usize, side: Side, value: &str) {
        update(
            state,
            Input::Changed {
                index,
                side,
                value: value.into(),
            },
        );
    }

    #[test]
    fn a_read_list_shows_with_an_empty_row_for_the_next() {
        let state = loaded(&[rule("super boys", "Super Voice")]);
        assert_eq!(state.rows.len(), 2);
        assert_eq!(state.rows[0].find, "super boys");
        assert_eq!(state.rows[1].find, "");
        assert_eq!(
            update(
                &mut WordRulesState::new(WordList::Pronunciations),
                Input::Reload
            )
            .effects,
            [Effect::Load(WordList::Pronunciations)]
        );
    }

    #[test]
    fn enter_goes_to_the_second_field_then_stores_and_opens_a_row() {
        let mut state = loaded(&[]);
        type_in(&mut state, 0, Side::Find, "clawed code");
        let out = update(
            &mut state,
            Input::Submitted {
                index: 0,
                side: Side::Find,
            },
        );
        assert_eq!(
            out.effects,
            [Effect::Focus(state.rows[0].row, Side::Replace)]
        );

        type_in(&mut state, 0, Side::Replace, "Claude Code");
        let out = update(
            &mut state,
            Input::Submitted {
                index: 0,
                side: Side::Replace,
            },
        );
        assert_eq!(state.rows.len(), 2, "a new row below");
        assert_eq!(
            out.effects,
            [
                Effect::Focus(state.rows[1].row, Side::Find),
                Effect::Save(
                    WordList::Corrections,
                    vec![rule("clawed code", "Claude Code")]
                ),
            ]
        );
        // The cursor leaving the field asks for nothing more: it is on its
        // way to the daemon already.
        assert!(update(&mut state, Input::Left).effects.is_empty());
        update(
            &mut state,
            Input::Saved(Ok(vec![rule("clawed code", "Claude Code")])),
        );
        assert!(update(&mut state, Input::Left).effects.is_empty());
    }

    #[test]
    fn a_half_typed_rule_is_not_stored_and_a_removed_one_is_forgotten() {
        let mut state = loaded(&[rule("super boys", "Super Voice")]);
        type_in(&mut state, 1, Side::Find, "clawed code");
        assert!(
            update(&mut state, Input::Left).effects.is_empty(),
            "nothing to store yet"
        );
        let out = update(&mut state, Input::Removed(0));
        assert_eq!(
            out.effects,
            [
                Effect::Focus(state.rows[0].row, Side::Find),
                Effect::Save(WordList::Corrections, Vec::new()),
            ]
        );
        // The last row left stays.
        update(&mut state, Input::Removed(0));
        assert_eq!(state.rows.len(), 1);
        assert!(update(&mut state, Input::Removed(0)).effects.is_empty());
    }

    #[test]
    fn a_stored_correction_with_nothing_written_is_kept_when_the_list_is_saved() {
        let mut state = loaded(&[rule("um", ""), rule("a", "b")]);
        assert_eq!(state.typed(), [rule("um", ""), rule("a", "b")]);
        assert!(
            update(&mut state, Input::Left).effects.is_empty(),
            "nothing changed"
        );
        type_in(&mut state, 2, Side::Find, "c");
        type_in(&mut state, 2, Side::Replace, "d");
        assert_eq!(
            update(&mut state, Input::Left).effects,
            [Effect::Save(
                WordList::Corrections,
                vec![rule("um", ""), rule("a", "b"), rule("c", "d")]
            )]
        );
        // A new row with nothing written yet is still being typed.
        update(
            &mut state,
            Input::Submitted {
                index: 2,
                side: Side::Replace,
            },
        );
        type_in(&mut state, 3, Side::Find, "uh");
        assert_eq!(state.rows[3].find, "uh");
        assert_eq!(
            state.typed(),
            [rule("um", ""), rule("a", "b"), rule("c", "d")]
        );
    }

    #[test]
    fn a_list_read_again_does_not_undo_what_is_being_typed() {
        let mut state = loaded(&[rule("a", "b")]);
        type_in(&mut state, 1, Side::Find, "c");
        type_in(&mut state, 1, Side::Replace, "d");
        // Another app's change arrives mid-typing: the rows stay.
        update(&mut state, Input::Loaded(vec![rule("x", "y")]));
        assert_eq!(state.rows[1].find, "c");
        assert_eq!(state.stored, [rule("x", "y")]);

        // With nothing unsaved, the list read shows.
        let mut state = loaded(&[rule("a", "b")]);
        update(&mut state, Input::Loaded(vec![rule("x", "y")]));
        assert_eq!(state.rows[0].find, "x");

        // A list that is what the rows hold leaves them, ids and all, so the
        // cursor stays where it is.
        let mut state = loaded(&[rule("a", "b")]);
        let ids: Vec<_> = state.rows.iter().map(|row| row.row).collect();
        update(&mut state, Input::Loaded(vec![rule("a", "b")]));
        assert_eq!(
            state.rows.iter().map(|row| row.row).collect::<Vec<_>>(),
            ids
        );
    }

    #[test]
    fn a_refused_save_says_why_and_is_tried_again_at_the_next_change() {
        let mut state = loaded(&[]);
        type_in(&mut state, 0, Side::Find, "a");
        type_in(&mut state, 0, Side::Replace, "b");
        assert_eq!(update(&mut state, Input::Left).effects.len(), 1);
        let out = update(&mut state, Input::Saved(Err("too long".into())));
        assert_eq!(out.notice, Some(Notice::CouldNotSave("too long".into())));
        let words = notice_text(WordList::Corrections, &Notice::CouldNotSave("down".into()));
        assert!(
            words.contains("down") && !words.contains('\u{2068}'),
            "{words}"
        );
        assert_eq!(update(&mut state, Input::Left).effects.len(), 1);
    }

    #[test]
    fn every_word_an_editor_shows_is_in_the_catalog() {
        for list in [WordList::Corrections, WordList::Pronunciations] {
            let keys = keys(list);
            for key in [
                keys.title,
                keys.description,
                keys.find,
                keys.replace,
                keys.remove,
                keys.could_not_save,
            ] {
                assert!(crate::i18n::LANGUAGE_LOADER.has(key), "no message {key}");
            }
        }
    }
}
