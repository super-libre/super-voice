// SPDX-License-Identifier: GPL-3.0-only
//! Contexts page state: the list the daemon owns, and the editor open over it.
//!
//! The list is a mirror, never a source of truth — every field here is replaced
//! wholesale by what a daemon write answered with, per the confirm-then-apply
//! rule in `ui/messages.rs`. The [`ContextDraft`] is the one exception, and is
//! the reason this module exists: an open editor is local, unsaved work, and a
//! refetch landing under it must not overwrite what the user is typing.

use crate::state::TextBuffer;
use crate::state::word_rows;
pub use crate::state::word_rows::RowId;
use super_voice_shared::models::contexts::DictationContext;

/// Everything the Contexts page holds. `B` is the open editor's prompt buffer,
/// the app's toolkit's own (see [`TextBuffer`]).
#[derive(Debug, Default)]
pub struct ContextsState<B = String> {
    /// The contexts the daemon has, in the order the user arranged them.
    pub items: Vec<DictationContext>,
    /// The id in force by default, or `None`.
    pub active: Option<String>,
    /// The editor open over the list, if any.
    pub draft: Option<ContextDraft<B>>,
    /// The id of a context whose delete is awaiting a second press, so a
    /// mis-click does not throw away a vocabulary someone spent time on.
    pub confirming_delete: Option<String>,
    /// Whether a list fetch is in flight, so the page can say "loading" rather
    /// than "you have no contexts".
    pub loading: bool,
    /// Whether the first fetch has landed. Until it has, an empty `items` means
    /// "not asked yet" and not "none exist" — the difference between a spinner
    /// and an empty state.
    pub loaded: bool,
}

impl<B> ContextsState<B> {
    /// Replace the list with what the daemon reported.
    ///
    /// Deliberately does not touch [`draft`](Self::draft): a refetch triggered
    /// by another app's edit must not reach into an editor this user has open
    /// and rewrite the sentence they are halfway through.
    pub fn replace(&mut self, items: Vec<DictationContext>, active: Option<String>) {
        self.items = items;
        self.active = active;
        self.loading = false;
        self.loaded = true;
        // A pending delete naming a row no longer in the list is pointing at
        // nothing.
        if let Some(id) = &self.confirming_delete
            && !self.items.iter().any(|c| &c.id == id)
        {
            self.confirming_delete = None;
        }
    }

    /// One context by id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&DictationContext> {
        self.items.iter().find(|c| c.id == id)
    }

    /// Fold one stored context into the list, replacing the row with its id or
    /// appending it.
    ///
    /// So a save updates the row in the frame the editor closes, rather than
    /// after the refetch that follows. Not a substitute for that refetch: this
    /// knows about one context, and a save can move the active selection too.
    pub fn upsert(&mut self, context: DictationContext) {
        match self.items.iter_mut().find(|c| c.id == context.id) {
            Some(existing) => *existing = context,
            None => self.items.push(context),
        }
    }

    /// An id no existing context has, for a context the user is creating.
    ///
    /// The id is a slug the user never sees — they name the context, and the
    /// name is free text. Minting it here rather than asking for one is what
    /// keeps "New context" a single click; the daemon's rules (lowercase,
    /// digits, `-`, `_`, and not `active` or `list`) are satisfied by
    /// construction.
    #[must_use]
    pub fn next_id(&self) -> String {
        // Bounded rather than an open range: one more than the list can hold is
        // enough to guarantee a free slot, and an unbounded search here would
        // be a loop with no reason to stop if `get` ever went wrong.
        (1..=self.items.len() + 1)
            .map(|n| format!("context-{n}"))
            .find(|id| self.get(id).is_none())
            .unwrap_or_else(|| "context-1".to_string())
    }

    /// The contexts as `(id, name)` pairs, for a picker.
    #[must_use]
    pub fn choices(&self) -> Vec<(String, String)> {
        self.items
            .iter()
            .map(|c| (c.id.clone(), c.display_name()))
            .collect()
    }
}

/// An open editor over one context: what the user has typed, not what is
/// stored.
///
/// Held apart from the list because it outlives a refetch. Saving is what
/// reconciles the two, and until then the daemon's copy and this one are
/// allowed to differ.
#[derive(Debug, Clone)]
pub struct ContextDraft<B = String> {
    /// An id no other draft has had, not even one of the same context. The app
    /// fills its fields again when this changes, so that they always show the
    /// draft that Save stores.
    pub key: RowId,
    /// The id being edited. A rename edits [`name`](Self::name), never this,
    /// because the id is what the active selection and every per-backend pin
    /// point at. Only a new context's can change, until it is stored: when
    /// another client took it first.
    pub id: String,
    /// Whether this id is new, so the editor can say "New context" and the
    /// cancel path knows there is nothing to go back to.
    pub is_new: bool,
    pub name: String,
    /// The prompt, in the multi-line editor's own buffer.
    ///
    /// The editor's buffer rather than a `String` because the editor owns the
    /// cursor and the selection; re-seeding it on every refetch is what makes
    /// a cursor jump to the start mid-sentence.
    pub prompt: B,
    /// One row per vocabulary term, each with a stable id so the row created
    /// by pressing Enter can be focused.
    ///
    /// A `Vec<(RowId, String)>` rather than a `Vec<String>` for exactly that:
    /// focusing a row needs an id that already belongs to a rendered row.
    pub terms: Vec<(RowId, String)>,
    /// A validation message from the daemon's last refused save, shown in the
    /// editor rather than as a page-level banner — it is about this form.
    pub error: Option<String>,
    /// Whether a save is in flight, so the button can say so and not be pressed
    /// twice.
    pub saving: bool,
    /// Whether something was typed that no save has taken: it is then kept,
    /// rather than replaced by what the daemon has.
    pub typed: bool,
}

impl<B: TextBuffer> ContextDraft<B> {
    /// An editor over an existing context.
    #[must_use]
    pub fn editing(context: &DictationContext) -> Self {
        Self {
            key: RowId::unique(),
            id: context.id.clone(),
            is_new: false,
            name: context.name.clone(),
            prompt: B::from_text(&context.prompt),
            terms: Self::rows(&context.vocabulary),
            error: None,
            saving: false,
            typed: false,
        }
    }

    /// An editor over a context that does not exist yet.
    #[must_use]
    pub fn creating(id: String) -> Self {
        Self {
            key: RowId::unique(),
            id,
            is_new: true,
            name: String::new(),
            prompt: B::from_text(""),
            terms: Self::rows(&[]),
            error: None,
            saving: false,
            typed: false,
        }
    }

    /// Whether this is the editor of the listed context `id`. A new one's is
    /// not until it is saved: a context listed with its id is another
    /// client's.
    #[must_use]
    pub fn is_of(&self, id: &str) -> bool {
        self.id == id && (self.saving || !self.is_new)
    }

    /// Whether closing the editor now could lose what was typed: something
    /// was typed that no save has taken, or the save that took it has yet to
    /// be answered, and can still fail.
    #[must_use]
    pub const fn unsaved(&self) -> bool {
        self.typed || self.saving
    }

    /// Show what the daemon stored of this. Each word keeps its row, and the
    /// last, empty one its own, so that a cursor there stays.
    pub fn store(&mut self, stored: &DictationContext) {
        let old = std::mem::replace(self, Self::editing(stored));
        let last = old.terms.len().saturating_sub(1);
        let kept = old
            .terms
            .into_iter()
            .enumerate()
            .filter(|(index, (_, term))| *index == last || !term.trim().is_empty());
        for (row, (_, (id, _))) in self.terms.iter_mut().zip(kept) {
            row.0 = id;
        }
    }

    /// Term rows for `vocabulary`, plus the trailing empty row the next term
    /// goes in.
    fn rows(vocabulary: &[String]) -> Vec<(RowId, String)> {
        word_rows::rows(vocabulary)
    }

    /// Insert an empty row after `index` and return its id, so the caller can
    /// focus it.
    pub fn insert_row_after(&mut self, index: usize) -> RowId {
        word_rows::insert_row_after(&mut self.terms, index)
    }

    /// Remove row `index`, returning the id of the row to focus instead.
    /// Never removes the last remaining row.
    pub fn remove_row(&mut self, index: usize) -> Option<RowId> {
        word_rows::remove_row(&mut self.terms, index)
    }

    /// Replace row `index` with `value`, splitting a pasted multi-line blob
    /// across rows.
    pub fn set_row(&mut self, index: usize, value: &str) {
        word_rows::set_row(&mut self.terms, index, value);
    }

    /// The context this draft would save, with blank rows dropped.
    #[must_use]
    pub fn to_context(&self) -> DictationContext {
        DictationContext {
            id: self.id.clone(),
            name: self.name.trim().to_string(),
            prompt: self.prompt.text(),
            vocabulary: DictationContext::clean_vocabulary(
                &self
                    .terms
                    .iter()
                    .map(|(_, term)| term.clone())
                    .collect::<Vec<_>>(),
            ),
        }
    }
}
