// SPDX-License-Identifier: GPL-3.0-only
//! The Contexts page: the dictation contexts, which one is in force, and the
//! editor open over one.
//!
//! Nothing in the list moves until the daemon has answered: every write is
//! followed by reading the list again. The editor is the exception: what the
//! user is typing is theirs, and a list read again under an open editor never
//! rewrites the sentence they are halfway through.
//!
//! Which context one backend uses is set from its Configure sheet, and lives
//! with that sheet ([`super::configure`]).

use super_voice_shared::models::contexts::DictationContext;

use crate::daemon::client::v1::contexts::{
    ContextCatalog, delete_context, list_contexts, set_active_context, set_context,
};
use crate::state::TextBuffer;
use crate::state::contexts::{ContextDraft, ContextsState, RowId};

/// What happened on the page: something the user did, or the answer to work
/// an [`Effect`] started.
#[derive(Debug, Clone)]
pub enum Input {
    /// Read the list: the page was opened, or another app changed it.
    Reload,
    /// The list was read, or why not.
    Loaded(Result<ContextCatalog, String>),

    /// Put a context in force, or (`None`) none.
    Activate(Option<String>),
    /// It is in force, or why not.
    Activated(Result<(), String>),

    /// Delete was pressed once for a context.
    DeleteRequested(String),
    /// The delete was called off.
    DeleteCancelled,
    /// Delete was pressed again: delete it.
    DeleteConfirmed(String),
    /// It was deleted, or why not.
    Deleted {
        id: String,
        result: Result<(), String>,
    },

    /// Open the editor over a context.
    Edit(String),
    /// Open the editor over a new context.
    Create,
    /// Close the editor, and drop what was typed.
    CancelEdit,
    /// The name field now holds this.
    NameChanged(String),
    /// The app changed the prompt in its own editor.
    PromptEdited,
    /// A vocabulary row now holds this. Several lines pasted at once become
    /// several rows.
    TermChanged { index: usize, value: String },
    /// Enter in a vocabulary row: a new row below it.
    TermSubmitted(usize),
    /// A vocabulary row's clear button.
    TermRemoved(usize),
    /// Save what the editor holds.
    Save,
    /// The daemon stored it, as it stored it (blanks dropped, terms trimmed),
    /// or why not.
    Saved(Result<DictationContext, String>),
}

/// Work [`update`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Read the list ([`run_list`]); answers [`Input::Loaded`].
    List,
    /// Put this in force ([`run_activate`]); answers [`Input::Activated`].
    Activate(Option<String>),
    /// Delete this ([`run_delete`]); answers [`Input::Deleted`].
    Delete(String),
    /// Store this ([`run_save`]); answers [`Input::Saved`].
    Save(DictationContext),
    /// Put the cursor in this vocabulary row.
    FocusTerm(RowId),
    /// Show the editor.
    OpenEditor,
    /// Close the editor.
    CloseEditor,
}

/// Something to tell the user on the page. Each app says it in its own
/// words. The editor's own errors stay in the editor (its draft's `error`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The list could not be read, or changed.
    CouldNotLoad(String),
    /// A save failed after its editor was closed.
    CouldNotSave(String),
}

/// What an [`update`] asks of the app.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The work to start, in order.
    pub effects: Vec<Effect>,
    /// Whether the page's notice is out of date and goes. Applied before
    /// [`notice`](Self::notice).
    pub clear_notice: bool,
    /// What to tell the user.
    pub notice: Option<Notice>,
}

/// What `input` does to the page.
pub fn update<B: TextBuffer>(state: &mut ContextsState<B>, input: Input) -> Outcome {
    let mut out = Outcome::default();
    match input {
        Input::Reload | Input::Activated(Ok(())) => reload(state, &mut out),
        // Its editor goes with it: a Save there would store it again. Not a
        // new context's editor, which can have taken the id that came free.
        Input::Deleted { id, result: Ok(()) } => {
            if state
                .draft
                .as_ref()
                .is_some_and(|d| d.id == id && !d.is_new)
            {
                state.draft = None;
                out.effects.push(Effect::CloseEditor);
            }
            reload(state, &mut out);
        }
        Input::Loaded(Ok(catalog)) => state.replace(catalog.contexts, catalog.active),
        Input::Loaded(Err(e))
        | Input::Activated(Err(e))
        | Input::Deleted { result: Err(e), .. } => {
            log::warn!("contexts: {e}");
            state.loading = false;
            // Read, if only to fail: the page shows the notice rather than a
            // spinner that never stops.
            state.loaded = true;
            out.notice = Some(Notice::CouldNotLoad(e));
        }
        Input::Activate(id) => {
            out.clear_notice = true;
            out.effects.push(Effect::Activate(id));
        }
        Input::DeleteRequested(id) => state.confirming_delete = Some(id),
        Input::DeleteCancelled => state.confirming_delete = None,
        Input::DeleteConfirmed(id) => {
            state.confirming_delete = None;
            out.clear_notice = true;
            out.effects.push(Effect::Delete(id));
        }
        editing => editor(state, editing, &mut out),
    }
    out
}

/// Read the list again. Saying so, so the page says "loading" rather than
/// "no contexts".
fn reload<B>(state: &mut ContextsState<B>, out: &mut Outcome) {
    state.loading = true;
    out.effects.push(Effect::List);
}

/// The editor over one context.
fn editor<B: TextBuffer>(state: &mut ContextsState<B>, input: Input, out: &mut Outcome) {
    match input {
        Input::Edit(id) => {
            state.confirming_delete = None;
            // The open context's own row only shows its editor again, over
            // what was typed there.
            if state
                .draft
                .as_ref()
                .is_some_and(|d| d.is_of(&id) && (d.typed || d.saving))
            {
                out.effects.push(Effect::OpenEditor);
            } else if let Some(context) = state.get(&id) {
                state.draft = Some(ContextDraft::editing(context));
                out.effects.push(Effect::OpenEditor);
            }
        }
        Input::Create => {
            if !state.draft.as_ref().is_some_and(|d| d.is_new) {
                state.draft = Some(ContextDraft::creating(state.next_id()));
            }
            out.effects.push(Effect::OpenEditor);
        }
        Input::CancelEdit => {
            state.draft = None;
            out.effects.push(Effect::CloseEditor);
        }
        Input::Save => save(state, out),
        // The context saved stays open, and selected, over what the daemon
        // stored: a new one is now one to edit. What was typed since Save
        // stays, for the next one, and so does another editor opened since.
        // Its row changes at once, rather than after the list is read again;
        // reading it again picks up anything else the save moved.
        Input::Saved(Ok(stored)) => {
            if let Some(draft) = state.draft.as_mut().filter(|d| d.is_of(&stored.id)) {
                if draft.typed {
                    draft.is_new = false;
                    draft.saving = false;
                } else {
                    draft.store(&stored);
                }
            }
            state.upsert(stored);
            reload(state, out);
        }
        Input::Saved(Err(e)) => match state.draft.as_mut() {
            Some(draft) => {
                draft.saving = false;
                draft.typed = true;
                draft.error = Some(e);
            }
            // The editor was closed under the save: the page is the only
            // place left to say so.
            None => out.notice = Some(Notice::CouldNotSave(e)),
        },
        typing => {
            let Some(draft) = state.draft.as_mut() else {
                return;
            };
            draft.typed = true;
            match typing {
                Input::NameChanged(name) => {
                    draft.name = name;
                    draft.error = None;
                }
                Input::PromptEdited => draft.error = None,
                Input::TermChanged { index, value } => {
                    draft.set_row(index, &value);
                    draft.error = None;
                }
                // Enter opens the next row with the cursor in it, so a list
                // is typed rather than clicked together.
                Input::TermSubmitted(index) => {
                    out.effects
                        .push(Effect::FocusTerm(draft.insert_row_after(index)));
                }
                Input::TermRemoved(index) => {
                    if let Some(focus) = draft.remove_row(index) {
                        out.effects.push(Effect::FocusTerm(focus));
                    }
                }
                _ => {}
            }
        }
    }
}

/// Store what the editor holds, once it has a name.
fn save<B: TextBuffer>(state: &mut ContextsState<B>, out: &mut Outcome) {
    let free = state.next_id();
    let Some(draft) = state.draft.as_mut() else {
        return;
    };
    let mut context = draft.to_context();
    // Another client can have taken a new context's id since it was opened,
    // and saving under it would replace theirs. The same context listed is
    // this one, from a save whose answer was lost.
    if draft.is_new
        && state
            .items
            .iter()
            .any(|c| c.id == context.id && *c != context)
    {
        draft.id.clone_from(&free);
        context.id = free;
    }
    // Checked here as well as by the daemon, so an empty name is answered by
    // the form rather than a round trip.
    if let Err(e) = context.check() {
        draft.error = Some(e);
        return;
    }
    draft.saving = true;
    draft.typed = false;
    draft.error = None;
    out.effects.push(Effect::Save(context));
}

/// How far a context reaches among the installed backends, when the page
/// says so: a context that reaches nothing is the one failure the user cannot
/// see, so the page says it rather than let them wonder why nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// None of the installed backends can use a context.
    Nothing,
    /// `accepting` of the `total` installed backends can.
    Partly { accepting: usize, total: usize },
}

/// How far a context reaches among `backends`, the installed ones; `None`
/// when there is nothing to say (no backend installed, or all of them can use
/// one).
#[must_use]
pub fn reach(backends: &[crate::daemon::backends::BackendInfo]) -> Option<Reach> {
    let accepting = backends
        .iter()
        .filter(|b| {
            super_voice_registry_types::index::supports::has(
                &b.supports,
                super_voice_registry_types::index::supports::DICTATION_CONTEXT,
            )
        })
        .count();
    reach_of(accepting, backends.len())
}

/// [`reach`], from the count of backends that can use a context and the count
/// installed.
#[must_use]
pub const fn reach_of(accepting: usize, total: usize) -> Option<Reach> {
    if total == 0 || accepting == total {
        None
    } else if accepting == 0 {
        Some(Reach::Nothing)
    } else {
        Some(Reach::Partly { accepting, total })
    }
}

/// What a [`Reach`] says, in the app's language.
#[must_use]
pub fn reach_text(reach: Reach) -> String {
    match reach {
        Reach::Nothing => crate::i18n::text("none-of-your-installed-backends-can-use", &[]),
        Reach::Partly { accepting, total } => crate::i18n::text(
            "context-supported-count",
            &[
                ("accepting", &accepting.to_string()),
                ("value0", &total.to_string()),
            ],
        )
        .replace(['\u{2068}', '\u{2069}'], ""),
    }
}

/// How many of a context's words its row in the list shows.
const ROW_TERMS: usize = 3;

/// A context's row in the list, under its name: its first words, or that it
/// has only a prompt, or nothing at all.
#[must_use]
pub fn row_summary(context: &DictationContext) -> String {
    if !context.vocabulary.is_empty() {
        let head = context
            .vocabulary
            .iter()
            .take(ROW_TERMS)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        return match context.vocabulary.len().saturating_sub(ROW_TERMS) {
            0 => head,
            rest => crate::i18n::text(
                "context-more-terms",
                &[("head", &head), ("rest", &rest.to_string())],
            )
            .replace(['\u{2068}', '\u{2069}'], ""),
        };
    }
    if context.prompt.trim().is_empty() {
        crate::i18n::text("context-sends-nothing", &[])
    } else {
        crate::i18n::text("context-prompt-only", &[])
    }
}

/// Whether `event` may change how far a context reaches: a backend install
/// that finished. Not its progress, which comes many times a second while it
/// downloads; and an uninstall sends no event, so the page reads the reach
/// again when it is shown.
#[must_use]
pub fn changes_reach(event: &crate::events::Event) -> bool {
    matches!(
        event,
        crate::events::Event::Install(
            super_voice_shared::registry::events::RegistryEvent::Completed { .. }
        )
    )
}

/// How far a context reaches among the installed backends, read from the
/// daemon: `None` when there is nothing to say.
///
/// # Errors
///
/// When the daemon can't list its backends.
pub async fn run_read_reach() -> Result<Option<Reach>, String> {
    crate::daemon::client::v1::backends::list_backends()
        .await
        .map(|backends| reach(&backends))
        .map_err(|e| e.to_string())
}

/// Read the list.
pub async fn run_list() -> Input {
    Input::Loaded(list_contexts().await.map_err(|e| e.to_string()))
}

/// Put `id` in force, or none.
pub async fn run_activate(id: Option<String>) -> Input {
    Input::Activated(
        set_active_context(id)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
    )
}

/// Delete `id`.
pub async fn run_delete(id: String) -> Input {
    let result = delete_context(id.clone()).await.map_err(|e| e.to_string());
    Input::Deleted { id, result }
}

/// Store `context`.
pub async fn run_save(context: DictationContext) -> Input {
    Input::Saved(set_context(context).await.map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_install_changes_the_reach() {
        use crate::events::Event;
        use super_voice_shared::registry::events::{InstallPhase, RegistryEvent};
        let progress = Event::Install(RegistryEvent::Progress {
            install_id: "1".into(),
            source: "kokoro".into(),
            phase: InstallPhase::Downloading,
            bytes_done: Some(9),
            bytes_total: Some(90),
        });
        let completed = Event::Install(RegistryEvent::Completed {
            install_id: "1".into(),
            source: "kokoro".into(),
            version: "0.2.1".into(),
        });
        assert!(!changes_reach(&progress));
        assert!(changes_reach(&completed));
        assert!(!changes_reach(&Event::MicrophoneLevel {
            level: 0.5,
            is_speech: true,
            bands: Vec::new(),
            total_energy: 0.0,
        }));
    }

    #[test]
    fn the_reach_is_said_only_when_some_backend_misses_out() {
        assert_eq!(reach_of(0, 0), None);
        assert_eq!(reach_of(2, 2), None);
        assert_eq!(reach_of(0, 3), Some(Reach::Nothing));
        assert_eq!(
            reach_of(1, 3),
            Some(Reach::Partly {
                accepting: 1,
                total: 3
            })
        );
    }

    #[test]
    fn a_row_names_its_first_words_or_what_it_holds() {
        let context = |prompt: &str, words: &[&str]| DictationContext {
            id: "coding".into(),
            name: "Coding".into(),
            prompt: prompt.into(),
            vocabulary: words.iter().map(|w| (*w).to_string()).collect(),
        };
        assert_eq!(
            row_summary(&context("", &["Rust", "GPUI", "cargo"])),
            "Rust, GPUI, cargo"
        );
        let more = row_summary(&context("", &["Rust", "GPUI", "cargo", "tokio", "serde"]));
        assert!(
            more.starts_with("Rust, GPUI, cargo") && more.contains('2'),
            "{more}"
        );
        assert!(!more.contains('\u{2068}'), "no isolation marks");
        assert_ne!(
            row_summary(&context("Be terse.", &[])),
            row_summary(&context("  ", &[])),
            "a prompt alone is not nothing"
        );
        assert!(
            !reach_text(Reach::Partly {
                accepting: 1,
                total: 3
            })
            .contains('\u{2068}')
        );
    }

    fn catalog(ids: &[&str], active: Option<&str>) -> ContextCatalog {
        ContextCatalog {
            active: active.map(str::to_string),
            contexts: ids
                .iter()
                .map(|id| DictationContext {
                    id: (*id).to_string(),
                    name: id.to_uppercase(),
                    vocabulary: vec!["kubectl".into()],
                    ..DictationContext::default()
                })
                .collect(),
        }
    }

    #[test]
    fn a_write_reads_the_list_again() {
        let mut state = ContextsState::<String>::default();
        let out = update(&mut state, Input::Activate(Some("a".into())));
        assert_eq!(out.effects, [Effect::Activate(Some("a".into()))]);
        let out = update(&mut state, Input::Activated(Ok(())));
        assert_eq!(out.effects, [Effect::List]);
        assert!(state.loading);
        update(&mut state, Input::Loaded(Ok(catalog(&["a"], Some("a")))));
        assert!(state.loaded && !state.loading);
        assert_eq!(state.active.as_deref(), Some("a"));
    }

    #[test]
    fn a_failed_read_is_said_and_stops_loading() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Reload);
        let out = update(&mut state, Input::Loaded(Err("down".into())));
        assert_eq!(out.notice, Some(Notice::CouldNotLoad("down".into())));
        assert!(state.loaded && !state.loading);
    }

    #[test]
    fn delete_takes_two_presses() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(&["a"], None))));
        assert!(
            update(&mut state, Input::DeleteRequested("a".into()))
                .effects
                .is_empty()
        );
        assert_eq!(state.confirming_delete.as_deref(), Some("a"));
        let out = update(&mut state, Input::DeleteConfirmed("a".into()));
        assert_eq!(out.effects, [Effect::Delete("a".into())]);
        assert!(state.confirming_delete.is_none());
    }

    /// The page with the contexts `a` and `b`, and `a` in the editor with a
    /// name and a word typed and not saved.
    fn typing_in_a() -> ContextsState {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(&["a", "b"], None))));
        update(&mut state, Input::Edit("a".into()));
        update(&mut state, Input::NameChanged("Half typed".into()));
        update(
            &mut state,
            Input::TermChanged {
                index: 1,
                value: "rebase".into(),
            },
        );
        state
    }

    /// Whether the editor still holds what [`typing_in_a`] typed.
    fn still_typing_in_a(state: &ContextsState) -> bool {
        state.draft.as_ref().is_some_and(|draft| {
            let typed = draft.to_context();
            typed.id == "a"
                && typed.name == "Half typed"
                && typed.vocabulary == ["kubectl", "rebase"]
        })
    }

    /// Delete `id`, which the daemon answers with `result`.
    fn delete(state: &mut ContextsState, id: &str, result: Result<(), String>) -> Outcome {
        update(state, Input::DeleteRequested(id.into()));
        let out = update(state, Input::DeleteConfirmed(id.into()));
        assert_eq!(out.effects, [Effect::Delete(id.into())]);
        let id = id.into();
        update(state, Input::Deleted { id, result })
    }

    #[test]
    fn deleting_the_open_context_closes_its_editor() {
        let mut state = typing_in_a();
        let out = delete(&mut state, "a", Ok(()));
        assert!(state.draft.is_none(), "closed");
        assert_eq!(out.effects, [Effect::CloseEditor, Effect::List]);
    }

    /// The daemon stores a context it doesn't have as a new one, so a Save
    /// after the delete would bring the deleted context back.
    #[test]
    fn save_does_not_bring_a_deleted_context_back() {
        let mut state = typing_in_a();
        delete(&mut state, "a", Ok(()));
        update(&mut state, Input::Loaded(Ok(catalog(&["b"], None))));
        assert_eq!(update(&mut state, Input::Save).effects, []);
    }

    #[test]
    fn deleting_another_context_keeps_the_editor_and_what_was_typed() {
        let mut state = typing_in_a();
        let out = delete(&mut state, "b", Ok(()));
        assert_eq!(out.effects, [Effect::List]);
        update(&mut state, Input::Loaded(Ok(catalog(&["a"], None))));
        assert!(still_typing_in_a(&state));
    }

    #[test]
    fn a_failed_delete_keeps_the_editor_and_what_was_typed() {
        let mut state = typing_in_a();
        let out = delete(&mut state, "a", Err("down".into()));
        assert_eq!(out.effects, []);
        assert_eq!(out.notice, Some(Notice::CouldNotLoad("down".into())));
        assert!(still_typing_in_a(&state));
    }

    /// The list can be read again before the delete is answered, and a new
    /// context then takes the id that is free.
    #[test]
    fn a_new_context_with_the_deleted_ones_id_stays_open() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(&["context-1"], None))));
        update(&mut state, Input::Edit("context-1".into()));
        update(&mut state, Input::DeleteConfirmed("context-1".into()));
        update(&mut state, Input::Loaded(Ok(catalog(&[], None))));
        update(&mut state, Input::Create);
        update(&mut state, Input::NameChanged("Another".into()));
        let id = "context-1".to_string();
        update(&mut state, Input::Deleted { id, result: Ok(()) });
        let draft = state.draft.as_ref().expect("still open");
        assert_eq!(
            (draft.id.as_str(), draft.name.as_str()),
            ("context-1", "Another")
        );
    }

    /// What Save sends the daemon.
    fn save(state: &mut ContextsState) -> DictationContext {
        let out = update(state, Input::Save);
        let [Effect::Save(context)] = out.effects.as_slice() else {
            panic!("a save, got {:?}", out.effects);
        };
        context.clone()
    }

    /// A new context in the editor, with a name and a word typed.
    fn typing_a_new_one(contexts: &[&str]) -> ContextsState {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(contexts, None))));
        update(&mut state, Input::Create);
        type_in(&mut state, "Coding", 0, "rebase");
        state
    }

    /// Type a name, and a word in the row at `index`.
    fn type_in(state: &mut ContextsState, name: &str, index: usize, word: &str) {
        update(state, Input::NameChanged(name.into()));
        let value = word.into();
        update(state, Input::TermChanged { index, value });
    }

    #[test]
    fn the_open_contexts_row_keeps_what_was_typed() {
        let mut state = typing_in_a();
        let out = update(&mut state, Input::Edit("a".into()));
        assert_eq!(out.effects, [Effect::OpenEditor], "still shown");
        assert!(still_typing_in_a(&state));
        assert_eq!(save(&mut state).name, "Half typed");
    }

    /// With nothing typed there is nothing to keep, and another client can
    /// have changed the context since it was opened.
    #[test]
    fn the_open_contexts_row_shows_it_as_it_is_now() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(&["a"], None))));
        update(&mut state, Input::Edit("a".into()));
        let mut changed = catalog(&["a"], None);
        changed.contexts[0].name = "Renamed".into();
        update(&mut state, Input::Loaded(Ok(changed)));
        update(&mut state, Input::Edit("a".into()));
        assert!(state.draft.is_some_and(|d| d.name == "Renamed"));
    }

    #[test]
    fn new_context_pressed_again_keeps_what_was_typed() {
        let mut state = typing_a_new_one(&["a"]);
        let out = update(&mut state, Input::Create);
        assert_eq!(out.effects, [Effect::OpenEditor], "still shown");
        let saved = save(&mut state);
        assert_eq!(saved.name, "Coding");
        assert_eq!(saved.vocabulary, ["rebase"]);
    }

    #[test]
    fn another_context_or_a_new_one_opens_as_stored() {
        let mut state = typing_in_a();
        update(&mut state, Input::Edit("b".into()));
        let draft = state.draft.as_ref().expect("open");
        assert_eq!(draft.to_context(), catalog(&["b"], None).contexts[0]);

        let mut state = typing_in_a();
        update(&mut state, Input::Create);
        let draft = state.draft.as_ref().expect("open");
        assert!(draft.is_new && draft.name.is_empty());
        assert!(draft.to_context().vocabulary.is_empty());
    }

    #[test]
    fn what_is_typed_during_a_save_is_kept() {
        let mut state = typing_a_new_one(&[]);
        let sent = save(&mut state);
        update(&mut state, Input::TermSubmitted(0));
        type_in(&mut state, "Coding in Rust", 1, "cargo");
        update(&mut state, Input::Saved(Ok(sent.clone())));
        let draft = state.draft.as_ref().expect("still open");
        assert!(!draft.is_new && !draft.saving, "saved, and can be again");
        let again = save(&mut state);
        assert_eq!(again.id, sent.id);
        assert_eq!(again.name, "Coding in Rust");
        assert_eq!(again.vocabulary, ["rebase", "cargo"]);
    }

    #[test]
    fn the_open_contexts_row_keeps_what_a_save_has_not_stored() {
        let mut state = typing_in_a();
        save(&mut state);
        update(&mut state, Input::Edit("a".into()));
        assert!(still_typing_in_a(&state), "the save is on its way");
        assert!(state.draft.as_ref().is_some_and(|d| d.saving));
        update(&mut state, Input::Saved(Err("down".into())));
        update(&mut state, Input::Edit("a".into()));
        assert!(still_typing_in_a(&state), "the save failed");
    }

    /// What the app asks before it closes the editor without being told to.
    #[test]
    fn a_draft_is_unsaved_from_the_first_thing_typed_until_the_daemon_stored_it() {
        let unsaved = |state: &ContextsState| state.draft.as_ref().is_some_and(|d| d.unsaved());
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(&["a", "b"], None))));
        update(&mut state, Input::Edit("a".into()));
        assert!(!unsaved(&state), "as stored");
        update(&mut state, Input::NameChanged("Half typed".into()));
        assert!(unsaved(&state), "typed");
        let sent = save(&mut state);
        assert!(unsaved(&state), "the save is on its way, and can fail");
        update(&mut state, Input::Saved(Err("down".into())));
        assert!(unsaved(&state), "the save failed");
        save(&mut state);
        update(&mut state, Input::Saved(Ok(sent)));
        assert!(!unsaved(&state), "stored");

        update(&mut state, Input::Create);
        assert!(!unsaved(&state), "a new one, with nothing typed");
    }

    #[test]
    fn a_save_shows_what_the_daemon_stored() {
        let mut state = typing_in_a();
        let mut stored = save(&mut state);
        stored.name = "Tidied".into();
        update(&mut state, Input::Saved(Ok(stored.clone())));
        let draft = state.draft.as_ref().expect("still open");
        assert_eq!(draft.to_context(), stored);
    }

    /// Save leaves the cursor in the field it is in, so the row has to stay for
    /// the user to go on typing. Blank rows go, but for the last.
    #[test]
    fn a_save_keeps_the_rows_of_the_words() {
        let mut state = typing_in_a();
        update(&mut state, Input::TermSubmitted(1));
        update(&mut state, Input::TermSubmitted(0));
        let rows = |state: &ContextsState| state.draft.as_ref().expect("open").terms.clone();
        let before = rows(&state);
        assert!(before[1].1.is_empty(), "a blank one between the words");
        let sent = save(&mut state);
        update(&mut state, Input::Saved(Ok(sent)));
        let kept = [&before[0], &before[2], &before[3]].map(Clone::clone);
        assert_eq!(rows(&state), kept);
    }

    /// The answer to a save is about the context saved, whatever the editor
    /// has turned to since.
    #[test]
    fn a_save_leaves_another_context_in_the_editor_alone() {
        let mut state = typing_in_a();
        let sent = save(&mut state);
        update(&mut state, Input::Edit("b".into()));
        type_in(&mut state, "Also typed", 1, "cargo");
        update(&mut state, Input::Saved(Ok(sent)));
        assert_eq!(state.get("a").expect("listed").name, "Half typed");
        let typed = save(&mut state);
        assert_eq!(
            (typed.id.as_str(), typed.name.as_str()),
            ("b", "Also typed")
        );
    }

    #[test]
    fn an_editor_closed_during_a_save_stays_closed() {
        let mut state = typing_in_a();
        let sent = save(&mut state);
        update(&mut state, Input::CancelEdit);
        update(&mut state, Input::Saved(Ok(sent)));
        assert!(state.draft.is_none());
    }

    /// Another client can create a context while a new one is typed here, and
    /// both take the first free id.
    #[test]
    fn a_new_context_does_not_replace_one_that_took_its_id() {
        let mut state = typing_a_new_one(&[]);
        update(&mut state, Input::Loaded(Ok(catalog(&["context-1"], None))));
        let saved = save(&mut state);
        assert_eq!(saved.id, "context-2");
        assert_eq!(saved.name, "Coding");
        update(&mut state, Input::Saved(Ok(saved)));
        assert_eq!(state.items.len(), 2);
        assert!(state.draft.as_ref().is_some_and(|d| d.id == "context-2"));
    }

    /// Nor does the next new one, opened while the last is being saved and
    /// not listed yet.
    #[test]
    fn a_new_context_opened_during_a_save_stays_new() {
        let mut state = typing_a_new_one(&[]);
        let first = save(&mut state);
        update(&mut state, Input::CancelEdit);
        update(&mut state, Input::Create);
        type_in(&mut state, "Email", 0, "regards");
        update(&mut state, Input::Saved(Ok(first.clone())));
        let second = save(&mut state);
        assert_eq!(second.name, "Email");
        assert_ne!(second.id, first.id);
    }

    /// The row with a new context's id is still another context's.
    #[test]
    fn a_context_that_took_a_new_ones_id_can_be_opened() {
        let mut state = typing_a_new_one(&[]);
        update(&mut state, Input::Loaded(Ok(catalog(&["context-1"], None))));
        update(&mut state, Input::Edit("context-1".into()));
        let draft = state.draft.as_ref().expect("open");
        assert!(!draft.is_new);
        assert_eq!(draft.name, "CONTEXT-1");
    }

    /// A save can be stored and its answer lost: the context listed is then
    /// this one, and saving it again must not make two.
    #[test]
    fn saving_a_new_context_again_makes_no_second_one() {
        let mut state = typing_a_new_one(&[]);
        let sent = save(&mut state);
        update(&mut state, Input::Saved(Err("timed out".into())));
        let stored = ContextCatalog {
            active: None,
            contexts: vec![sent.clone()],
        };
        update(&mut state, Input::Loaded(Ok(stored)));
        assert_eq!(save(&mut state), sent);
    }

    #[test]
    fn the_editor_opens_saves_and_closes() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Loaded(Ok(catalog(&["a"], None))));
        let out = update(&mut state, Input::Create);
        assert_eq!(out.effects, [Effect::OpenEditor]);

        // No name: answered by the form.
        assert!(update(&mut state, Input::Save).effects.is_empty());
        assert!(state.draft.as_ref().is_some_and(|d| d.error.is_some()));

        update(&mut state, Input::NameChanged("Coding".into()));
        update(
            &mut state,
            Input::TermChanged {
                index: 0,
                value: "kubectl\nrebase".into(),
            },
        );
        let out = update(&mut state, Input::Save);
        let [Effect::Save(context)] = out.effects.as_slice() else {
            panic!("a save, got {:?}", out.effects);
        };
        assert_eq!(context.vocabulary, ["kubectl", "rebase"]);

        let out = update(&mut state, Input::Saved(Ok(context.clone())));
        assert_eq!(out.effects, [Effect::List]);
        assert!(state.get(&context.id).is_some());
        let draft = state.draft.as_ref().expect("still open");
        assert_eq!(draft.id, context.id, "the one saved");
        assert!(!draft.is_new, "now one to edit");
        assert!(!draft.saving);
        assert_eq!(draft.name, "Coding");
    }

    #[test]
    fn enter_in_a_row_makes_the_next_and_focuses_it() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Create);
        let out = update(&mut state, Input::TermSubmitted(0));
        let draft = state.draft.as_ref().expect("a draft");
        assert_eq!(draft.terms.len(), 2);
        assert_eq!(out.effects, [Effect::FocusTerm(draft.terms[1].0)]);
    }

    #[test]
    fn a_failed_save_stays_in_the_editor_unless_it_was_closed() {
        let mut state = ContextsState::<String>::default();
        update(&mut state, Input::Create);
        let out = update(&mut state, Input::Saved(Err("taken".into())));
        assert!(out.notice.is_none());
        assert_eq!(
            state.draft.as_ref().and_then(|d| d.error.as_deref()),
            Some("taken")
        );
        update(&mut state, Input::CancelEdit);
        let out = update(&mut state, Input::Saved(Err("taken".into())));
        assert_eq!(out.notice, Some(Notice::CouldNotSave("taken".into())));
    }
}
