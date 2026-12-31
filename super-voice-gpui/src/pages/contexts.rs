// SPDX-License-Identifier: GPL-3.0-only
//! Speech to text › Contexts: what a model is told about what is dictated.
//!
//! The list of contexts, each with a radio that puts it in use (and No
//! context, which sends nothing), and the editor of the one picked beside it:
//! its name, its words to listen for (one field each, Enter for the next),
//! and its prompt. Below 640 px the editor is shown alone, with a back
//! button. Delete asks first, naming the context.
//!
//! What a press does is the core's (`pages::contexts`); the daemon owns the
//! list, and this keeps the editor's fields in step with the core's draft.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{
    Input as TextInput, InputEvent, InputState, Textarea, TextareaState,
};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use super_voice_app_core::events::{Event, setting_changed};
use super_voice_app_core::pages::contexts::{self as page, Effect, Input, Notice, Reach};
use super_voice_app_core::state::contexts::{ContextsState, RowId};
use super_voice_shared::models::contexts::DictationContext;

use crate::effects::{self, CorePage, Runner, runner};
use crate::pages::{Page, PageView, PaletteCommand};
use crate::shared::Shared;
use crate::ui::empty_state::EmptyState;
use crate::ui::key_list::{self, KeyList, KeyListState};
use crate::ui::list_detail::ListDetail;
use crate::ui::main_button::MainButton;
use crate::ui::page_header::PageHeader;
use crate::ui::status::{Dot, StatusPill};
use crate::ui::toast::{self, Toast};
use crate::ui::width;
use crate::ui::word_list::{self, WordField};
use crate::{t, t_with};

/// The list's width beside the editor: 300 px, 248 in a compact window.
const LIST_WIDE: Pixels = px(300.);
const LIST_COMPACT: Pixels = px(248.);
const LIST_NARROWS: Pixels = px(900.);
/// The editor's widest.
const EDITOR_MAX: Pixels = px(640.);

/// The No context row's id in the keyboard's list: no context's id is
/// empty.
const NONE_ROW: &str = "";

/// The Contexts page.
pub struct ContextsPage {
    state: ContextsState<String>,
    /// How far a context reaches among the installed backends.
    reach: Option<Reach>,
    name: Entity<InputState>,
    prompt: Entity<TextareaState>,
    /// One field per vocabulary row of the draft, in its order.
    terms: Vec<WordField>,
    /// The key of the draft the editor's fields were filled from.
    filled: Option<RowId>,
    /// The list, as the keyboard reaches it.
    keys: KeyListState,
    shared: Shared,
    _subscriptions: Vec<Subscription>,
}

impl PageView for ContextsPage {
    fn new(_: Page, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("context-name-placeholder")));
        let prompt = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10));
        let subscriptions = vec![
            cx.subscribe_in(
                &name,
                window,
                |this, name, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = name.read(cx).value().to_string();
                        this.send(Input::NameChanged(value), window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &prompt,
                window,
                |this, prompt, event: &InputEvent, window, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let value = prompt.read(cx).value().to_string();
                    if let Some(draft) = this.state.draft.as_mut()
                        && draft.prompt != value
                    {
                        draft.prompt = value;
                        this.send(Input::PromptEdited, window, cx);
                    }
                },
            ),
        ];
        Self {
            state: ContextsState::default(),
            reach: None,
            name,
            prompt,
            terms: Vec::new(),
            filled: None,
            keys: KeyListState::new(cx),
            shared: shared.clone(),
            _subscriptions: subscriptions,
        }
    }

    fn reached(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Input::Reload, window, cx);
        Self::read_reach(cx);
    }

    fn heard(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        // Another client changed a context, or this one did and it comes
        // back: read the list again. The open editor stays as typed.
        if setting_changed(event) == Some("contexts") {
            self.send(Input::Reload, window, cx);
        }
        // A backend installed changes how far a context reaches. Only once
        // it is in: an install's progress comes many times a second.
        if page::changes_reach(event) {
            Self::read_reach(cx);
        }
    }

    /// A backend removed sends no event: read how far a context reaches
    /// each time the page is shown.
    fn shown(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.shared.connection.read(cx).is_down() {
            Self::read_reach(cx);
        }
    }

    /// From the editor shown alone, back to the list. Not while it holds
    /// what was typed and not saved: Back cannot ask first, so the editor
    /// stays, and the press does nothing. Cancel and the editor's own back
    /// button still close it.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if width::content(window) >= width::TWO_PANES {
            return false;
        }
        let Some(draft) = self.state.draft.as_ref() else {
            return false;
        };
        if !draft.unsaved() {
            self.send(Input::CancelEdit, window, cx);
        }
        true
    }

    fn commands(&self, _: &App) -> Vec<PaletteCommand> {
        let contexts = t("contexts");
        std::iter::once(PaletteCommand::new(
            "new-context",
            t("new-context"),
            IconName::Plus,
        ))
        .chain(
            self.state
                .items
                .iter()
                .filter(|c| self.state.active.as_deref() != Some(c.id.as_str()))
                .map(|context| {
                    PaletteCommand::new(
                        format!("use:{}", context.id),
                        t_with("use-context", &[("name", &context.display_name())]),
                        Lucide::BookOpenText,
                    )
                    .group(contexts.clone())
                }),
        )
        .collect()
    }

    fn run(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == "new-context" {
            self.send(Input::Create, window, cx);
        } else if let Some(context) = id.strip_prefix("use:") {
            self.send(Input::Activate(Some(context.to_string())), window, cx);
        }
    }

    #[cfg(feature = "screenshot")]
    fn pretend(&mut self, scenes: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        pretend::fill(self, scenes, window, cx);
    }
}

impl KeyList for ContextsPage {
    fn key_list(&self) -> &KeyListState {
        &self.keys
    }

    fn key_list_mut(&mut self) -> &mut KeyListState {
        &mut self.keys
    }

    /// The contexts, then No context.
    fn rows(&self, _: &App) -> Vec<String> {
        self.state
            .items
            .iter()
            .map(|context| context.id.clone())
            .chain(std::iter::once(NONE_ROW.to_string()))
            .collect()
    }

    fn picked(&self) -> Option<String> {
        self.state.draft.as_ref().map(|draft| draft.id.clone())
    }

    /// Enter opens a context's editor, as a click does; on No context, it
    /// puts no context in use, as a click does.
    fn open_row(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = if id == NONE_ROW {
            Input::Activate(None)
        } else {
            Input::Edit(id.to_string())
        };
        self.send(input, window, cx);
    }
}

impl CorePage for ContextsPage {
    type Input = Input;
    type Effect = Effect;

    fn send(&mut self, input: Input, window: &mut Window, cx: &mut Context<Self>) {
        let outcome = page::update(&mut self.state, input);
        self.sync_editor(window, cx);
        effects::run_effects(self, outcome.effects, window, cx);
        toast::notice::<Self>(
            window,
            cx,
            outcome.clear_notice,
            outcome.notice.map(|notice| {
                Toast::error(match notice {
                    Notice::CouldNotLoad(e) => t_with("contexts-could-not-load", &[("error", &e)]),
                    Notice::CouldNotSave(e) => t_with("context-could-not-save", &[("error", &e)]),
                })
            }),
        );
        cx.notify();
    }

    fn effect(
        &mut self,
        effect: Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Runner<Input>> {
        match effect {
            Effect::List => Some(runner(page::run_list())),
            Effect::Activate(id) => Some(runner(page::run_activate(id))),
            Effect::Delete(id) => Some(runner(page::run_delete(id))),
            Effect::Save(context) => Some(runner(page::run_save(context))),
            Effect::FocusTerm(row) => {
                if let Some(term) = self.terms.iter().find(|term| term.row() == row) {
                    term.focus(window, cx);
                }
                None
            }
            Effect::OpenEditor => {
                if self.state.draft.as_ref().is_some_and(|d| d.is_new) {
                    self.name.update(cx, |name, cx| name.focus(window, cx));
                }
                None
            }
            Effect::CloseEditor => None,
        }
    }
}

impl ContextsPage {
    /// Read how far a context reaches among the installed backends.
    fn read_reach(cx: &mut Context<Self>) {
        effects::spawn(page::run_read_reach(), cx, |this, read, cx| {
            match read {
                Ok(reach) => this.reach = reach,
                Err(e) => log::warn!("Could not read the backends for the contexts: {e}"),
            }
            cx.notify();
        })
        .detach();
    }

    /// Keep the editor's fields in step with the core's draft: another draft,
    /// also one of the same context, or rows the core added, split or removed.
    fn sync_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.state.draft.as_ref() else {
            self.filled = None;
            self.terms.clear();
            return;
        };
        if self.filled != Some(draft.key) {
            self.filled = Some(draft.key);
            // A field that shows its text already keeps its cursor.
            let (name, prompt) = (draft.name.clone(), draft.prompt.clone());
            if self.name.read(cx).value() != name {
                self.name
                    .update(cx, |input, cx| input.set_value(name, window, cx));
            }
            if self.prompt.read(cx).value() != prompt {
                self.prompt
                    .update(cx, |input, cx| input.set_value(prompt, window, cx));
            }
        }
        let rows: Vec<(RowId, String)> = draft.terms.clone();
        word_list::sync(
            &mut self.terms,
            &rows,
            &t("contexts-add-a-word"),
            window,
            cx,
            Self::term_event,
        );
    }

    /// What a key in the vocabulary row `row`'s field does.
    fn term_event(
        &mut self,
        row: RowId,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.terms.iter().position(|term| term.row() == row) else {
            return;
        };
        match event {
            InputEvent::Change => {
                let value = input.read(cx).value().to_string();
                self.send(Input::TermChanged { index, value }, window, cx);
            }
            InputEvent::PressEnter { .. } => {
                self.send(Input::TermSubmitted(index), window, cx);
            }
            _ => {}
        }
    }

    /// A press that sends `input`.
    fn press(
        input: Input,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| this.send(input.clone(), window, cx))
    }

    /// Ask before deleting the context being edited, naming it.
    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(context) = self
            .state
            .draft
            .as_ref()
            .and_then(|draft| self.state.get(&draft.id))
        else {
            return;
        };
        let (id, name) = (context.id.clone(), context.display_name());
        self.send(Input::DeleteRequested(id.clone()), window, cx);
        let this = cx.entity().downgrade();
        let title = t_with("delete-context-title", &[("name", &name)]);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (ok, cancel, id) = (this.clone(), this.clone(), id.clone());
            alert
                .title(title.clone())
                .description(t("delete-context-body"))
                .confirm()
                .ok_text(t("delete"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t("cancel"))
                .on_ok(move |_, window, cx| {
                    let id = id.clone();
                    _ = ok.update(cx, |page, cx| {
                        page.send(Input::DeleteConfirmed(id), window, cx);
                    });
                    true
                })
                .on_cancel(move |_, window, cx| {
                    _ = cancel.update(cx, |page, cx| page.send(Input::DeleteCancelled, window, cx));
                    true
                })
        });
    }
}

impl Render for ContextsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = width::content(window);
        let two_panes = content >= width::TWO_PANES;
        let list_width = if content >= LIST_NARROWS {
            LIST_WIDE
        } else {
            LIST_COMPACT
        };
        let new = Button::new("new-context")
            .icon(IconName::Plus)
            .label(t("new-context"))
            .on_click(Self::press(Input::Create, cx));
        let list = self.list(window, cx);
        let editor = self.editor(two_panes, window, cx);
        let placeholder = self.placeholder(cx);
        let mut panes = ListDetail::new("contexts", list)
            .list_width(list_width)
            .detail(editor)
            .placeholder(placeholder);
        if let Some(draft) = self.state.draft.as_ref() {
            panes = panes.back(t("contexts"), Self::press(Input::CancelEdit, cx));
            // Alone, the editor's Save sits on the back button's row too, in
            // reach without scrolling.
            panes = panes.back_actions(
                MainButton::new("save-context-top")
                    .small()
                    .label(t("save"))
                    .loading(draft.saving)
                    .disabled(draft.saving)
                    .on_click(Self::press(Input::Save, cx)),
            );
        }
        // Alone, the editor takes the whole page: the header's New context
        // waits until it is closed.
        let header = (two_panes || self.state.draft.is_none()).then(|| {
            PageHeader::new(Page::Contexts)
                .description(t("a-context-tells-a-model-what-you"))
                .action(new)
        });
        v_flex().size_full().children(header).child(
            div()
                .flex_1()
                .min_h_0()
                .when(two_panes, |panes| {
                    panes.border_t_1().border_color(cx.theme().border)
                })
                .child(panes),
        )
    }
}

// The list.
impl ContextsPage {
    fn list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let editing = self.state.draft.as_ref().map(|d| d.id.clone());
        let active = self.state.active.clone();
        let ringed = key_list::ringed(self, window, cx);
        let ring = |id: &str| ringed.as_deref() == Some(id);
        let reach = self.reach.map(|reach| {
            div()
                .px_2()
                .pt_3()
                .text_xs()
                .text_color(muted)
                .child(page::reach_text(reach))
        });
        // The rows are the list's own children, for the keyboard to scroll
        // to.
        let list = key_list::wire(div().id("contexts-list"), self, cx)
            .size_full()
            .overflow_y_scroll()
            .p_2();
        if !self.state.loaded {
            return list
                .child(
                    div()
                        .px_2()
                        .py_2()
                        .text_sm()
                        .text_color(muted)
                        .child(t("loading-progress")),
                )
                .into_any_element();
        }
        let mut rows: Vec<AnyElement> = self
            .state
            .items
            .iter()
            .map(|context| {
                let in_use = active.as_deref() == Some(context.id.as_str());
                let picked = editing.as_deref() == Some(context.id.as_str());
                let row = Self::context_row(context, in_use, picked, cx);
                key_list::row(row, ring(&context.id), window, cx).into_any_element()
            })
            .collect();
        let none = Self::none_row(active.is_none(), cx);
        rows.push(key_list::row(none, ring(NONE_ROW), window, cx).into_any_element());
        list.flex()
            .flex_col()
            .gap_0p5()
            .children(rows)
            .children(reach)
            .into_any_element()
    }

    /// A context in the list: the radio that puts it in use, its name and
    /// first words, and whether it is in use. The row opens its editor.
    fn context_row(
        context: &DictationContext,
        in_use: bool,
        picked: bool,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let muted = cx.theme().muted_foreground;
        let name = context.display_name();
        let activate = cx.listener({
            let id = context.id.clone();
            move |this, _: &bool, window, cx| {
                cx.stop_propagation();
                this.send(Input::Activate(Some(id.clone())), window, cx);
            }
        });
        ListItem::new(SharedString::from(format!("context-{}", context.id)))
            .selected(picked)
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .py_0p5()
                    .child(
                        Radio::new(SharedString::from(format!("use-{}", context.id)))
                            .checked(in_use)
                            .accessibility_label(t_with("use-context", &[("name", &name)]))
                            .on_click(activate),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(page::row_summary(context)),
                            ),
                    )
                    .when(in_use, |row| {
                        row.child(StatusPill::new(Dot::Green, t("in-use")))
                    }),
            )
            .on_click(Self::press(Input::Edit(context.id.clone()), cx))
    }

    /// No context: nothing is sent. Not a context, so nothing to edit.
    fn none_row(in_use: bool, cx: &mut Context<Self>) -> ListItem {
        let muted = cx.theme().muted_foreground;
        ListItem::new("context-none")
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .py_0p5()
                    .child(
                        Radio::new("use-none")
                            .checked(in_use)
                            .accessibility_label(t("use-none"))
                            .on_click(cx.listener(|this, _: &bool, window, cx| {
                                this.send(Input::Activate(None), window, cx);
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(t("no-context")))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t("no-context-sends-nothing")),
                            ),
                    )
                    .when(in_use, |row| {
                        row.child(StatusPill::new(Dot::Green, t("in-use")))
                    }),
            )
            .on_click(Self::press(Input::Activate(None), cx))
    }

    /// Beside the list while nothing is being edited.
    fn placeholder(&self, cx: &mut Context<Self>) -> AnyElement {
        let empty = if self.state.loaded && self.state.items.is_empty() {
            EmptyState::new(Lucide::BookOpenText, t("no-contexts-yet"))
                .description(t("contexts-add-one"))
                .action(
                    MainButton::new("new-context-empty")
                        .small()
                        .icon(IconName::Plus)
                        .label(t("new-context"))
                        .on_click(Self::press(Input::Create, cx)),
                )
        } else {
            EmptyState::new(Lucide::BookOpenText, t("context-pick-one"))
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(empty)
            .into_any_element()
    }
}

// The editor.
impl ContextsPage {
    fn editor(
        &self,
        two_panes: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let draft = self.state.draft.as_ref()?;
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let padding = if two_panes {
            px(24.)
        } else {
            width::page_padding(window)
        };
        let section = |title: SharedString, description: Option<SharedString>| {
            v_flex()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                .when_some(description, |block, description| {
                    block.child(div().text_xs().text_color(muted).child(description))
                })
        };
        let terms = self.term_rows(cx);
        let actions = Self::editor_actions(draft.is_new, draft.saving, cx);
        let form = v_flex()
            .w_full()
            .max_w(EDITOR_MAX)
            .gap_5()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if draft.is_new {
                        t("new-context")
                    } else {
                        t_with("context-edit", &[("name", &draft.name)])
                    }),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section(t("name"), None))
                    .child(TextInput::new(&self.name)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section(
                        t("words-to-listen-for"),
                        Some(t("names-jargon-anything-the-model-keeps-mishearing")),
                    ))
                    .children(terms),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(section(t("prompt"), Some(t("context-prompt-description"))))
                    .child(Textarea::new(&self.prompt)),
            )
            .when_some(draft.error.clone(), |form, error| {
                form.child(div().text_sm().text_color(danger).child(error))
            })
            .child(div().border_t_1().border_color(border).child(actions));
        Some(
            div()
                .id("context-editor")
                .size_full()
                .overflow_y_scroll()
                .px(padding)
                .py_5()
                .child(form)
                .into_any_element(),
        )
    }

    /// One field per word, with a button that removes it; the last, empty
    /// one is where the next word goes.
    fn term_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let removes = word_list::removes(
            self.terms.len(),
            cx,
            |this: &mut Self, index, window, cx| {
                this.send(Input::TermRemoved(index), window, cx);
            },
        );
        word_list::rows(&self.terms, "remove", &t("remove-word"), removes)
    }

    /// Delete (an existing context's), Cancel and Save.
    fn editor_actions(is_new: bool, saving: bool, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .pt_2()
            .when(!is_new, |row| {
                row.child(
                    Button::new("delete-context")
                        .ghost()
                        .label(t("delete-ellipsis"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_delete(window, cx)),
                        ),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("cancel-context")
                    .label(t("cancel"))
                    .on_click(Self::press(Input::CancelEdit, cx)),
            )
            .child(
                MainButton::new("save-context")
                    .label(if saving {
                        t("saving-progress")
                    } else {
                        t("save")
                    })
                    .loading(saving)
                    .disabled(saving)
                    .on_click(Self::press(Input::Save, cx)),
            )
    }
}

#[cfg(feature = "screenshot")]
mod pretend;

#[cfg(all(test, target_os = "linux"))]
mod field_tests {
    use gpui_kit::{TestAppContext, VisualTestContext, WeakEntity};
    use super_voice_app_core::daemon::client::v1::contexts::ContextCatalog;
    use super_voice_app_core::pages::setup::{Pane, SetupState};
    use super_voice_app_core::state::connection::DaemonStatus;

    use super::*;
    use crate::connection::Connection;
    use crate::readiness::Readiness;
    use crate::setup::Setup;
    use crate::shared::Navigator;

    fn context(id: &str, name: &str, prompt: &str) -> DictationContext {
        DictationContext {
            id: id.into(),
            name: name.into(),
            prompt: prompt.into(),
            vocabulary: vec!["kubectl".into()],
        }
    }

    /// The page, with the contexts Coding and Email.
    fn open(cx: &mut TestAppContext) -> (Entity<ContextsPage>, VisualTestContext) {
        cx.update(gpui_kit::init);
        let opened = cx.update(|cx| {
            let down = DaemonStatus::Error("down".into());
            let shared = Shared {
                connection: cx.new(|_| Connection::fixed(down)),
                readiness: cx.new(|_| Readiness::new()),
                setup: cx.new(|_| Setup::fixed(SetupState::new(Pane::DeviceControl))),
                nav: Navigator(WeakEntity::new_invalid()),
            };
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| ContextsPage::new(Page::Contexts, &shared, window, cx))
            })
        });
        let (window, page) = cx
            .foreground_executor
            .block_test(opened)
            .expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        listed(
            &page,
            vec![
                context("coding", "Coding", "About Rust."),
                context("email", "Email", ""),
            ],
            &mut cx,
        );
        (page, cx)
    }

    /// Take in `input` without doing its effects: nothing here may ask a
    /// daemon for anything, least of all to store a context.
    fn take(page: &Entity<ContextsPage>, input: Input, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page::update(&mut page.state, input);
                page.sync_editor(window, cx);
            });
        });
    }

    fn listed(
        page: &Entity<ContextsPage>,
        contexts: Vec<DictationContext>,
        cx: &mut VisualTestContext,
    ) {
        let catalog = ContextCatalog {
            active: None,
            contexts,
        };
        take(page, Input::Loaded(Ok(catalog)), cx);
    }

    /// Type a name and a prompt in the fields themselves, and a word.
    fn type_in(page: &Entity<ContextsPage>, name: &str, prompt: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let (names, prompts) = {
                let page = page.read(cx);
                (page.name.clone(), page.prompt.clone())
            };
            names.update(cx, |field, cx| {
                field.replace_all(name.to_string(), window, cx)
            });
            // Inserted, as typing is, which leaves the cursor after it.
            prompts.update(cx, |field, cx| {
                field.replace_all("", window, cx);
                field.insert(prompt.to_string(), window, cx);
            });
        });
        let (index, value) = (0, "rebase".to_string());
        take(page, Input::TermChanged { index, value }, cx);
    }

    /// What the fields show, once it is checked that Save would store it: the
    /// name, the prompt and the words.
    fn shown(
        page: &Entity<ContextsPage>,
        cx: &mut VisualTestContext,
    ) -> (String, String, Vec<String>) {
        page.update(cx, |page, cx| {
            let words = page.terms.iter().map(|term| {
                let field = term.input().read(cx);
                field.value().to_string()
            });
            let shown = (
                page.name.read(cx).value().to_string(),
                page.prompt.read(cx).value().to_string(),
                words.filter(|word| !word.is_empty()).collect::<Vec<_>>(),
            );
            let draft = page.state.draft.as_ref().expect("the editor is open");
            let saved = draft.to_context();
            assert_eq!(shown, (saved.name, saved.prompt, saved.vocabulary));
            shown
        })
    }

    fn texts(name: &str, prompt: &str, word: &str) -> (String, String, Vec<String>) {
        (name.into(), prompt.into(), vec![word.into()])
    }

    #[gpui_kit::test]
    fn the_open_contexts_row_leaves_the_fields_as_typed(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Half typed", "About Go.", &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        let typed = texts("Half typed", "About Go.", "rebase");
        assert_eq!(shown(&page, &mut cx), typed);
    }

    #[gpui_kit::test]
    fn new_context_again_leaves_the_fields_as_typed(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Create, &mut cx);
        type_in(&page, "Half typed", "About Go.", &mut cx);
        take(&page, Input::Create, &mut cx);
        let typed = texts("Half typed", "About Go.", "rebase");
        assert_eq!(shown(&page, &mut cx), typed);
    }

    #[gpui_kit::test]
    fn another_context_fills_the_fields(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Half typed", "About Go.", &mut cx);
        take(&page, Input::Edit("email".into()), &mut cx);
        assert_eq!(shown(&page, &mut cx), texts("Email", "", "kubectl"));
    }

    /// The draft can be another one of the same context: the fields follow it.
    #[gpui_kit::test]
    fn the_fields_show_a_context_another_client_changed(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        let changed = context("coding", "Renamed", "About Zig.");
        listed(&page, vec![changed], &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        let now = texts("Renamed", "About Zig.", "kubectl");
        assert_eq!(shown(&page, &mut cx), now);
    }

    /// Save leaves the cursor in the prompt, so more of it can be typed.
    #[gpui_kit::test]
    fn a_save_leaves_the_cursor_where_it_was(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        // A space the daemon doesn't store: the name is filled again.
        type_in(&page, "Coding ", "About Go.", &mut cx);
        take(&page, Input::Save, &mut cx);
        let mut stored = context("coding", "Coding", "About Go.");
        stored.vocabulary = vec!["rebase".into()];
        take(&page, Input::Saved(Ok(stored)), &mut cx);
        let prompt = page.update(&mut cx, |page, _| page.prompt.clone());
        cx.update(|window, cx| {
            prompt.update(cx, |field, cx| field.insert(" And Zig.", window, cx));
        });
        let now = texts("Coding", "About Go. And Zig.", "rebase");
        assert_eq!(shown(&page, &mut cx), now);
    }

    /// And in a word: it keeps its field, and so the cursor there.
    #[gpui_kit::test]
    fn a_save_leaves_the_cursor_in_its_word(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Coding", "About Go.", &mut cx);
        let word = page.update(&mut cx, |page, _| page.terms[0].input().clone());
        take(&page, Input::Save, &mut cx);
        let mut stored = context("coding", "Coding", "About Go.");
        stored.vocabulary = vec!["rebase".into()];
        take(&page, Input::Saved(Ok(stored)), &mut cx);
        cx.update(|window, cx| {
            word.update(cx, |field, cx| field.insert("d", window, cx));
        });
        let now = texts("Coding", "About Go.", "rebased");
        assert_eq!(shown(&page, &mut cx), now);
    }

    #[gpui_kit::test]
    fn the_fields_show_what_the_daemon_stored(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "  Spaced  ", "About Go.", &mut cx);
        take(&page, Input::Save, &mut cx);
        let mut stored = context("coding", "Spaced", "About Go.");
        stored.vocabulary = vec!["rebase".into()];
        take(&page, Input::Saved(Ok(stored)), &mut cx);
        let now = texts("Spaced", "About Go.", "rebase");
        assert_eq!(shown(&page, &mut cx), now);
    }

    /// Make the window too narrow for the list beside the editor: the
    /// editor shows alone, in the list's place.
    fn narrow(page: &Entity<ContextsPage>, cx: &mut VisualTestContext) {
        cx.simulate_resize(gpui_kit::size(px(480.), px(700.)));
        draw(page, cx);
    }

    fn draw(page: &Entity<ContextsPage>, cx: &mut VisualTestContext) {
        use gpui_kit::test::TestWindowExt as _;

        page.update(cx, |_, cx| cx.notify());
        cx.update(|window, cx| window.render_frame(cx));
    }

    /// Back, as the window asks the page for it: whether the press was used
    /// up.
    fn back(page: &Entity<ContextsPage>, cx: &mut VisualTestContext) -> bool {
        let used = cx.update(|window, cx| page.update(cx, |page, cx| page.back(window, cx)));
        draw(page, cx);
        used
    }

    fn editor_is_open(page: &Entity<ContextsPage>, cx: &mut VisualTestContext) -> bool {
        page.update(cx, |page, _| page.state.draft.is_some())
    }

    #[gpui_kit::test]
    fn back_keeps_an_editor_with_unsaved_text(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        narrow(&page, &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Half typed", "About Go.", &mut cx);
        assert!(back(&page, &mut cx), "used up: the window stays here");
        let typed = texts("Half typed", "About Go.", "rebase");
        assert_eq!(shown(&page, &mut cx), typed);
    }

    #[gpui_kit::test]
    fn back_closes_a_clean_editor(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        narrow(&page, &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        assert!(back(&page, &mut cx));
        assert!(!editor_is_open(&page, &mut cx));
        // With the list showing, the press is the window's.
        assert!(!back(&page, &mut cx));
    }

    /// A new context with nothing typed in it yet is clean too.
    #[gpui_kit::test]
    fn back_closes_a_new_context_with_nothing_typed(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        narrow(&page, &mut cx);
        take(&page, Input::Create, &mut cx);
        assert!(back(&page, &mut cx));
        assert!(!editor_is_open(&page, &mut cx));
    }

    /// A save can still fail, and the editor is where it says so and keeps
    /// the text: it stays until the daemon has stored it.
    #[gpui_kit::test]
    fn back_keeps_an_editor_while_its_save_is_in_flight(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        narrow(&page, &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Coding", "About Go.", &mut cx);
        take(&page, Input::Save, &mut cx);
        assert!(back(&page, &mut cx));
        assert!(editor_is_open(&page, &mut cx), "saving");

        let mut stored = context("coding", "Coding", "About Go.");
        stored.vocabulary = vec!["rebase".into()];
        take(&page, Input::Saved(Ok(stored)), &mut cx);
        assert!(back(&page, &mut cx));
        assert!(!editor_is_open(&page, &mut cx), "saved");
    }

    /// The page's own back button is pressed on purpose, as Cancel is: it
    /// closes the editor whatever it holds.
    #[gpui_kit::test]
    fn the_back_button_closes_an_editor_with_unsaved_text(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let (page, mut cx) = open(cx);
        narrow(&page, &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Half typed", "About Go.", &mut cx);
        draw(&page, &mut cx);
        cx.update(|window, cx| window.click("back", cx));
        assert!(!editor_is_open(&page, &mut cx));
    }

    /// Beside its list the editor is no detail shown alone: the press is the
    /// window's, and the editor stays as it is.
    #[gpui_kit::test]
    fn back_leaves_an_editor_beside_its_list(cx: &mut TestAppContext) {
        let (page, mut cx) = open(cx);
        cx.simulate_resize(gpui_kit::size(px(1200.), px(760.)));
        draw(&page, &mut cx);
        take(&page, Input::Edit("coding".into()), &mut cx);
        type_in(&page, "Half typed", "About Go.", &mut cx);
        assert!(!back(&page, &mut cx));
        let typed = texts("Half typed", "About Go.", "rebase");
        assert_eq!(shown(&page, &mut cx), typed);
    }
}

#[cfg(test)]
mod tests {
    /// Every word the page shows is in the English catalog.
    #[test]
    fn every_word_is_in_the_catalog() {
        for key in [
            "a-context-tells-a-model-what-you",
            "cancel",
            "context-could-not-save",
            "context-edit",
            "context-name-placeholder",
            "context-pick-one",
            "context-prompt-description",
            "contexts",
            "contexts-add-a-word",
            "contexts-add-one",
            "contexts-could-not-load",
            "delete",
            "delete-context-body",
            "delete-context-title",
            "delete-ellipsis",
            "in-use",
            "loading-progress",
            "name",
            "names-jargon-anything-the-model-keeps-mishearing",
            "new-context",
            "no-context",
            "no-context-sends-nothing",
            "no-contexts-yet",
            "prompt",
            "remove-word",
            "save",
            "saving-progress",
            "use-context",
            "use-none",
            "words-to-listen-for",
        ] {
            assert!(
                super_voice_app_core::i18n::LANGUAGE_LOADER.has(key),
                "no message {key}"
            );
        }
    }
}
