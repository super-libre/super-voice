// SPDX-License-Identifier: GPL-3.0-only
//! The inspector: a page about one backend. Its tile, name, version and
//! state; what can be done with it (Install, or Update, Configure… and a menu
//! with Show in Models and Uninstall…), or its install under way; why it
//! can't run or what went wrong; what it is (its description and tags); the
//! stages that run it; the frameworks it runs on, with the builds it can
//! download; its models by kind; and the facts a person agrees to by
//! installing it (how it runs, what it needs and reaches, its license and
//! repository, and the folder it was installed from, when it was).
//!
//! The same parts beside the table, in a sheet, and on a page of their own.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::link::Link;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};
use super_voice_app_core::daemon::client::ModelState;
use super_voice_app_core::pages::add_backend::{Facts, RunsAs};
use super_voice_app_core::pages::assistants::shown_folder;
use super_voice_app_core::pages::library::{Builds, Input, Installing, Row, RowState, Use};
use super_voice_app_core::pages::readiness::Feature;
use super_voice_app_core::rules::gpu::accel_long_name;
use super_voice_app_core::rules::load::{Size, size};
use super_voice_app_core::state::registry::UninstallError;

use super::table::{kind_icon, state_cell, tiles};
use super::{LibraryPage, Msg, kind_words, phase_words};
use crate::ui::status::{Dot, StatusPill};
use crate::{t, t_with};

/// The backend's tile, name and version (and that it came from a local
/// folder, or the update ready), and its state when it needs saying. `large`
/// beside the table and on a page; smaller as a sheet's title.
pub fn heading(row: &Row, large: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let version = if row.local_path.is_some() {
        let version = t_with("library-version", &[("version", &row.version)]);
        format!("{version} · {}", t("local-folder")).into()
    } else if row.installed {
        t_with("library-version", &[("version", &row.version)])
    } else {
        t_with(
            "backend-version-source",
            &[
                ("value0", &row.version),
                ("where_from", &t("from-its-latest-release")),
            ],
        )
    };
    let installing = matches!(row.installing, Installing::Running { .. });
    h_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .items_center()
        .child(tiles(
            row,
            px(if large { 40. } else { 32. }),
            cx.theme().background,
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .map(|name| {
                            if large {
                                name.text_base()
                            } else {
                                name.text_sm()
                            }
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(row.name.clone()),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .text_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme.muted_foreground)
                        .child(div().flex_shrink_0().child(version))
                        .when_some(row.update_to.clone(), |line, update| {
                            line.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.foreground)
                                    .child(format!(
                                        " · {}",
                                        t_with("library-version-ready", &[("version", &update)])
                                    )),
                            )
                        }),
                ),
        )
        .when(!installing, |heading| {
            heading.children(match row.state {
                RowState::NeedsKey | RowState::InUse | RowState::Failed(_) => {
                    state_cell(row, true, cx)
                }
                _ => None,
            })
        })
        .into_any_element()
}

/// What can be done with it, at the top: Install; or Update, Configure… and
/// a menu with Show in Models and Uninstall…; or its install under way.
pub fn actions(row: &Row, more_open: bool, this: &WeakEntity<LibraryPage>, cx: &App) -> AnyElement {
    if let Some(progress) = progress(row, cx) {
        return progress;
    }
    let source = row.source.clone();
    let bar = h_flex().w_full().flex_wrap().gap_2().items_center();
    if !row.installed {
        return bar
            .child(
                Button::new("install")
                    .primary()
                    .icon(Lucide::Download)
                    .label(t_with("install-backend", &[("value0", &row.name)]))
                    .disabled(!row.installable())
                    .on_click(LibraryPage::press(
                        this,
                        Msg::Library(Input::Install(source)),
                    )),
            )
            .into_any_element();
    }
    let configure = {
        let this = this.clone();
        let source = source.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, cx: &mut App| {
            let source = source.clone();
            _ = this.update(cx, |page, cx| page.configure(&source, window, cx));
        }
    };
    bar.when_some(row.update_to.clone(), |bar, version| {
        bar.child(
            Button::new("update")
                .primary()
                .icon(Lucide::Download)
                .label(t_with("update-to-version", &[("version", &version)]))
                .on_click(LibraryPage::press(
                    this,
                    Msg::Library(Input::Update(source.clone())),
                )),
        )
    })
    .child(
        Button::new("configure")
            .outline()
            .label(t("library-configure"))
            .on_click(configure),
    )
    .child(more_menu(row, more_open, this))
    .into_any_element()
}

/// The "…" beside Configure: Show in Models, Switch to the published
/// version… for a folder install that has one, and Uninstall….
/// `open`: its menu is open, and the button shows pressed.
fn more_menu(row: &Row, open: bool, this: &WeakEntity<LibraryPage>) -> impl IntoElement + use<> {
    let on_open = this.clone();
    let this = this.clone();
    let source = row.source.clone();
    let published = row.published;
    let feature = models_feature(row);
    Button::new("library-more-actions")
        .outline()
        .icon(IconName::Ellipsis)
        .tooltip(t("more-actions"))
        .selected(open)
        .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu: PopupMenu, _, _| {
            let show = this.clone();
            menu.item(
                PopupMenuItem::new(t("library-show-in-models"))
                    .icon(Lucide::Brain)
                    .on_click(move |_, window, cx| {
                        _ = show.update(cx, |page, cx| page.show_in_models(feature, window, cx));
                    }),
            )
            .when(published, |menu| {
                menu.item(
                    PopupMenuItem::new(t("library-switch-to-published"))
                        .icon(Lucide::Download)
                        .on_click(LibraryPage::press(
                            &this,
                            Msg::Library(Input::AskPublished(source.clone())),
                        )),
                )
            })
            .separator()
            .item(
                PopupMenuItem::new(t("library-uninstall"))
                    .icon(IconName::Close)
                    .on_click(LibraryPage::press(
                        &this,
                        Msg::Library(Input::AskUninstall(source.clone())),
                    )),
            )
        })
        .on_open_change(move |open: &bool, _, cx| {
            let open = *open;
            _ = on_open.update(cx, |page, cx| {
                page.more_open = open;
                cx.notify();
            });
        })
}

/// The feature whose Models page shows `row`: the first stage that runs it,
/// or the first feature it serves.
fn models_feature(row: &Row) -> Feature {
    row.uses
        .first()
        .map(|used| match used.stage {
            super_voice_app_core::state::Stage::Synthesis => Feature::TextToSpeech,
            _ => Feature::SpeechToText,
        })
        .or_else(|| row.features.first().copied())
        .unwrap_or(Feature::SpeechToText)
}

/// What the backend is: why it can't run or what went wrong, its
/// description and tags, the stages that run it, what it runs on, its models
/// and its facts.
pub fn body(row: &Row, this: &WeakEntity<LibraryPage>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .gap_4()
        .children(notice(row, cx))
        .child(
            v_flex()
                .gap_3()
                .when_some(row.description.clone(), |about, description| {
                    about.child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(description),
                    )
                })
                .children(tags(row)),
        )
        .children(in_use(row, this, cx))
        .children(runs_on(row, this, cx))
        .children(models(row, cx))
        .child(section(t("about"), None, facts(row, cx)))
        .into_any_element()
}

/// A section of the inspector: its heading, with a control at its right,
/// then its content.
fn section(title: SharedString, right: Option<AnyElement>, content: AnyElement) -> AnyElement {
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .min_h(px(24.))
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .children(right),
        )
        .child(content)
        .into_any_element()
}

/// Why it can't be installed or used, or what went wrong with it: a
/// neutral notice, its icon in the status's colour, so its words keep their
/// contrast.
fn notice(row: &Row, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let id = SharedString::from(format!("notice-{}", row.source));
    let warning = |icon: Icon| icon.text_color(theme.warning);
    let error = || Icon::new(IconName::CircleX).text_color(theme.danger);
    let alert = match &row.state {
        RowState::CannotRun(reason) => match reason {
            Some(reason) => {
                Alert::new(id, reason.clone()).title(t("this-backend-cannot-run-on-this-computer"))
            }
            None => Alert::new(id, t("this-backend-cannot-run-on-this-computer")),
        }
        .icon(warning(IconName::TriangleAlert.into())),
        RowState::NeedsNewerApp(version) => Alert::new(
            id,
            match version {
                Some(version) => format!("{} ({version})", t("needs-a-newer-super-voice")).into(),
                None => t("needs-a-newer-super-voice"),
            },
        )
        .icon(warning(IconName::TriangleAlert.into())),
        RowState::NeedsKey => {
            Alert::new(id, t_with("library-key-notice", &[("backend", &row.name)]))
                .icon(warning(Lucide::KeyRound.into()))
                .title(t("api-key-required"))
        }
        RowState::Failed(message) => {
            Alert::new(id, t_with("failed-detail", &[("err", message)])).icon(error())
        }
        _ => {
            let failed = row.uninstall_error.as_ref()?;
            Alert::new(id, not_uninstalled(failed, &row.name)).icon(error())
        }
    };
    Some(alert.into_any_element())
}

/// Why `backend` is still installed after Uninstall was pressed.
fn not_uninstalled(error: &UninstallError, backend: &str) -> SharedString {
    match error {
        UninstallError::InUse => t_with("uninstall-backend-busy", &[("backend", backend)]),
        UninstallError::Failed(err) => t_with("uninstall-failed", &[("err", err)]),
    }
}

/// What it is for, and what more it can do: its features, then whether it
/// hears a dictation context or speaks in cloned voices.
fn tags(row: &Row) -> Option<AnyElement> {
    let mut tags: Vec<AnyElement> = row
        .features
        .iter()
        .map(|feature| {
            let icon: Icon = match feature {
                Feature::SpeechToText => IconName::Mic.into(),
                Feature::TextToSpeech => Lucide::Volume2.into(),
            };
            tag(icon, t(feature.key())).into_any_element()
        })
        .collect();
    let caps = &row.capabilities;
    if caps.contexts {
        tags.push(with_tip(
            "contexts",
            tag(Lucide::BookOpenText.into(), t("contexts")),
            t("uses-your-dictation-context"),
        ));
    }
    if caps.voice_cloning {
        tags.push(with_tip(
            "cloning",
            tag(Lucide::UserRoundPen.into(), t("voice-cloning")),
            t("speaks-in-voices-you-clone"),
        ));
    }
    (!tags.is_empty()).then(|| {
        h_flex()
            .flex_wrap()
            .gap_1p5()
            .children(tags)
            .into_any_element()
    })
}

/// A small tag: an icon and its words.
fn tag(icon: Icon, words: SharedString) -> Tag {
    Tag::secondary().small().child(
        h_flex()
            .gap_1()
            .items_center()
            .child(icon.size_3())
            .child(words),
    )
}

/// `tag`, with a tooltip saying more.
fn with_tip(id: &str, tag: Tag, tip: SharedString) -> AnyElement {
    div()
        .id(SharedString::from(format!("tag-{id}")))
        .child(tag)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .into_any_element()
}

/// A model's state, in the Models page's words and colours.
fn model_state(state: ModelState, failed: bool) -> (Dot, SharedString) {
    if failed {
        return (Dot::Red, t("failed"));
    }
    match state {
        ModelState::Loaded => (Dot::Green, t("ready")),
        ModelState::Idle => (Dot::Green, t("idle")),
        ModelState::NotLoaded => (Dot::Yellow, t("not-loaded")),
    }
}

/// The stages that run it: each one's kind, its model and where the model
/// stands, with Show in Models.
fn in_use(row: &Row, this: &WeakEntity<LibraryPage>, cx: &App) -> Option<AnyElement> {
    if row.uses.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let line = |(i, used): (usize, &Use)| {
        let (dot, words) = model_state(used.state, used.failed);
        h_flex()
            .gap_2p5()
            .px_3()
            .py_2()
            .items_center()
            .when(i > 0, |line| line.border_t_1().border_color(theme.border))
            .child(
                kind_icon(used.kind)
                    .size_3p5()
                    .text_color(theme.muted_foreground),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(kind_words(used.kind)))
                    .children(used.model.clone().map(|model| {
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(model)
                    })),
            )
            .child(StatusPill::new(dot, words))
    };
    let feature = models_feature(row);
    let show = this.clone();
    let button = Button::new("show-in-models")
        .ghost()
        .xsmall()
        .accessibility_label(t("library-show-in-models"))
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(t("library-show-in-models"))
                .child(Icon::new(IconName::ChevronRight).size_3()),
        )
        .on_click(move |_, window, cx| {
            _ = show.update(cx, |page, cx| page.show_in_models(feature, window, cx));
        });
    Some(section(
        t("in-use"),
        Some(button.into_any_element()),
        v_flex()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .children(row.uses.iter().enumerate().map(line))
            .into_any_element(),
    ))
}

/// A size in words: "38 MB", "1.6 GB".
pub fn size_words(bytes: u64) -> SharedString {
    match size(bytes) {
        Size::Mb(n) => t_with("size-mb", &[("size", &n)]),
        Size::Gb(n) => t_with("size-gb", &[("size", &n)]),
    }
}

/// What it runs on: the cloud, with the addresses it sends audio to; or each
/// framework this computer can run, its build installed (a check) or one to
/// download (a button with its size, which asks first). A folder install and
/// a preview only name theirs: there is nothing to pick.
fn runs_on(row: &Row, this: &WeakEntity<LibraryPage>, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    if let Some(egress) = &row.capabilities.cloud {
        let mut tip = t("transmits-audio-to").to_string();
        for host in &egress.hosts {
            tip.push_str("\n• ");
            tip.push_str(host);
        }
        if egress.user_url {
            tip.push('\n');
            tip.push_str(&t("another-url-you-set"));
        }
        let cloud = with_tip("cloud", tag(Lucide::Cloud.into(), t("cloud")), tip.into());
        return Some(section(
            t("runs-on"),
            None,
            h_flex().child(cloud).into_any_element(),
        ));
    }
    if row.frameworks.is_empty() {
        return None;
    }
    let mut downloads = false;
    let chips =
        row.frameworks.iter().map(|framework| {
            let name = accel_long_name(&framework.accel);
            if row.builds == Builds::Named {
                return Tag::secondary().small().child(name).into_any_element();
            }
            if framework.installed {
                return tag(IconName::Check.into(), name.into()).into_any_element();
            }
            let size = framework.download.map(size_words);
            if !row.can_download(framework) {
                // Not to be had from here: what its build would take.
                return Tag::secondary()
                    .small()
                    .child(h_flex().gap_1().child(name).children(
                        size.map(|size| div().text_color(theme.muted_foreground).child(size)),
                    ))
                    .into_any_element();
            }
            downloads = true;
            Button::new(SharedString::from(format!("build-{}", framework.accel)))
                .outline()
                .xsmall()
                .icon(Lucide::Download)
                .child(h_flex().gap_1().child(name).children(
                    size.map(|size| div().text_color(theme.muted_foreground).child(size)),
                ))
                .on_click(LibraryPage::press(
                    this,
                    Msg::Library(Input::AskBuild {
                        source: row.source.clone(),
                        framework: framework.accel.clone(),
                    }),
                ))
                .into_any_element()
        });
    let chips: Vec<AnyElement> = chips.collect();
    Some(section(
        t("runs-on"),
        None,
        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .items_center()
                    .children(chips),
            )
            .when(downloads, |content| {
                content.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t("library-pick-framework")),
                )
            })
            .into_any_element(),
    ))
}

/// The facts a person agrees to by installing it.
fn facts(row: &Row, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let Facts {
        runs_as,
        needs,
        reaches,
        license,
    } = &row.facts;
    let mono = |text: String| {
        div()
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .child(text)
            .into_any_element()
    };
    let runs_as: SharedString = match runs_as {
        RunsAs::Wasm => t("wasm-component-sandboxed"),
        RunsAs::Subprocess => t("native-subprocess"),
        RunsAs::Other(kind) => kind.clone().into(),
    };
    let mut list = DescriptionList::new()
        .small()
        .bordered(true)
        .columns(1)
        .label_width(px(136.))
        .item(t("runs-as"), runs_as, 1);
    if !needs.is_empty() {
        list = list.item(t("needs"), needs.join(", "), 1);
    }
    // Always, empty too: "nothing, runs offline" is what someone installing
    // a microphone reader looks for.
    list = if reaches.is_empty() {
        list.item(
            t("reaches"),
            div()
                .text_color(theme.success)
                .child(t("nothing-runs-offline"))
                .into_any_element(),
            1,
        )
    } else {
        list.item(t("reaches"), mono(reaches.join(", ")), 1)
    };
    if !license.is_empty() {
        list = list.item(t("license"), license.clone(), 1);
    }
    if let Some(folder) = &row.local_path {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        list = list.item(t("source"), mono(shown_folder(folder, home.as_deref())), 1);
    }
    let address = row.repository.clone();
    list = list.item(
        t("library-repository"),
        Link::new(SharedString::from(format!("source-{}", row.source)))
            .href(address)
            .child(div().truncate().child(row.source.clone()))
            .into_any_element(),
        1,
    );
    div().text_sm().child(list).into_any_element()
}

/// Its models, by kind: each kind's name and count, then its models, the one
/// a stage runs marked with where it stands.
fn models(row: &Row, cx: &App) -> Option<AnyElement> {
    if row.models.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let groups = row.models.iter().map(|group| {
        let used = row.uses.iter().find(|used| used.kind == group.kind);
        v_flex()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{} · {}",
                        kind_words(group.kind),
                        group.names.len()
                    )),
            )
            .child(
                v_flex()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .children(group.names.iter().enumerate().map(|(i, name)| {
                        let state = used
                            .filter(|used| used.model.as_deref() == Some(name.as_str()))
                            .map(|used| model_state(used.state, used.failed).1);
                        h_flex()
                            .gap_2()
                            .px_2p5()
                            .py_1p5()
                            .items_center()
                            .when(i > 0, |line| line.border_t_1().border_color(theme.border))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .truncate()
                                    .child(name.clone()),
                            )
                            .children(state.map(|state| {
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(state)
                            }))
                    })),
            )
    });
    Some(section(
        t("models"),
        None,
        v_flex().gap_2p5().children(groups).into_any_element(),
    ))
}

/// An install or update under way, in place of the buttons: its step, and
/// how far.
fn progress(row: &Row, cx: &App) -> Option<AnyElement> {
    let Installing::Running { phase, fraction } = &row.installing else {
        return None;
    };
    let theme = cx.theme();
    // A folder install is replaced, not updated.
    let words = if row.installed && row.local_path.is_none() {
        t_with(
            "update-backend-progress",
            &[("value0", &phase_words(*phase))],
        )
    } else {
        t_with(
            "install-backend-progress",
            &[("value0", &phase_words(*phase))],
        )
    };
    Some(
        v_flex()
            .w_full()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .text_sm()
                    .child(words)
                    .children(fraction.map(|f| {
                        div()
                            .text_color(theme.muted_foreground)
                            .child(format!("{}%", (f * 100.).round()))
                    })),
            )
            .child(
                Progress::new(SharedString::from(format!(
                    "inspector-progress-{}",
                    row.source
                )))
                .small()
                .loading(fraction.is_none())
                .value(fraction.unwrap_or(0.) * 100.),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_state_reads_as_the_models_page_says_it() {
        assert_eq!(model_state(ModelState::Loaded, false).0, Dot::Green);
        assert_eq!(model_state(ModelState::Idle, false).0, Dot::Green);
        assert_eq!(model_state(ModelState::NotLoaded, false).0, Dot::Yellow);
        assert_eq!(model_state(ModelState::Idle, true).0, Dot::Red);
    }

    /// A backend in use is said plainly, by its name: no code, and nothing
    /// that reads as a failure. A failure keeps its reason.
    #[test]
    fn a_backend_in_use_is_said_in_plain_words() {
        assert_eq!(
            not_uninstalled(&UninstallError::InUse, "Kokoro").as_ref(),
            "Kokoro is in use right now. Uninstall it when the recording or speech ends."
        );
        assert_eq!(
            not_uninstalled(&UninstallError::Failed("disk full".into()), "Kokoro").as_ref(),
            "Uninstall failed: disk full"
        );
    }
}
