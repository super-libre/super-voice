---
name: gpui-app-design
description: Design (and, when asked, prototype) the Super Voice app in GPUI with the gpui-kit component library (https://gpui-kit.com), on top of the UI-free Rust core `super-voice-app-core`. Unlike the macOS skill, this one is free to rethink the layout, the navigation and the set of pages, and to add components or pages, as long as each change serves a task it names. Use it whenever the request mentions GPUI, gpui-kit, gpui-component, Zed's UI framework, a Rust-native or cross-platform redesign of the Super Voice app, or "redesign the app" in a GPUI context, and before writing any GPUI view for Super Voice.
---

# Designing Super Voice with GPUI and gpui-kit

Super Voice is one product with two features, speech to text and text to
speech, served by one local daemon that runs the models. The app is where people
set it up and use it: which backend and model fills each step of each feature,
notes dictated into the app, clips spoken by it, cloned voices, dictation
contexts, the backend library, shortcuts, AI assistants that talk through it,
settings and updates. The app is built with GPUI (`super-voice-gpui`, binary
`super-voice-app`) on Linux and macOS, over the shared core.

## Read first

1. **gpui-kit's own Design Guides are the rules.** Read them in full before a
   new screen or a redesign:
   `~/.cache/super-voice-design/gpui-kit/kit-skills/gpui-kit-design-guides/references/design-guides.md`
   (or https://gpui-kit.com/docs/design-guides.md). They are normative: desktop
   conventions before web ones, tokens before values (no raw hex, rem helpers),
   every state visible (hover, focus, selected, disabled, loading, invalid,
   danger), Escape closes the topmost overlay and gives focus back, `Button`
   for commands and `Link` only for addresses, copy that names the object and
   the verb (`Delete "Roadmap"?` + `Delete`, never `Are you sure?` + `OK`).
2. **The component catalogue and the facts** (78 components with their real
   APIs checked against the 0.11.0 source, the theme tokens, sizes, the gaps
   for a settings app, how to wire the core, headless screenshots):
   `~/.cache/super-voice-design/gpui-kit/RESEARCH.md`. Trust it and the source
   over the website's prose; it lists ~25 places where the docs are wrong.
3. **The API skill** for writing real GPUI code:
   `~/.cache/super-voice-design/gpui-kit/kit-skills/gpui-kit/` (setup,
   conventions per component family, recipes, the Coding Guides, GPUI
   mechanics). Load it before writing Rust.
4. **What the app does today**, page by page: its views in
   `super-voice-gpui/src/pages/`, and each page's logic in
   `super-voice-app-core/src/pages/`. Its words are in
   `super-voice-app-core/i18n/en/super_voice_app.ftl`.

The kit's source (themes in `repo/themes/`, the default theme JSON, the Lucide
icon set, examples) is a copy in `~/.cache/super-voice-design/gpui-kit/repo/`;
RESEARCH.md's `repo/...` paths are relative to that folder. Screenshots of the
kit's look are in `~/.cache/super-voice-design/gpui-kit/images/` (`gallery/settings.png` is close
to a finished settings page; `gallery/row1.png` the Sidebar and every Tabs
variant). Look at them before choosing a direction.

## What you may change

You may change the layout, the navigation, the grouping of pages and tabs, and
add pages or components. Today's app is a starting point, not a constraint. For
every change:

1. **Name the task it serves** and who is doing it ("someone setting up their
   first model", "someone checking why dictation isn't working", "someone
   dictating a note"). The Design Guides' "Start from the task" section is the
   method: the main task of each screen first, then what supports it, then what
   to leave out.
2. **Say what it replaces or removes**, so nothing the app does today goes
   missing by accident. Keep a list of every capability today's pages offer and
   show where each one lives in the new design (see the inventory below).
3. **Prefer a kit component to a new one.** Build a new component only when no
   composition of the kit's parts does the job, out of the kit's primitives and
   tokens, and say why.

## What stays fixed

These are product decisions, not layout:

- **No graphs.** The owner decided the app has no need for charts (no line,
  area or bar charts, sparklines or dashboards of tiles; the kit's `Chart` and
  `Plot` are off limits). Progress bars, a level meter while recording and the
  kit's `SpeechWaveform` for a live recording are feedback, not graphs, and are
  fine.
- **Words.** Plain short sentences. No em dashes. Labels in sentence case
  ("Sleep when idle", not "Sleep When Idle"); proper names keep capitals.
  A destructive action (delete, remove, disconnect, uninstall) asks first,
  naming the thing. One word means one thing:
  select or deselect a backend, load or unload a model, the daemon, a note, a
  clip, a voice. Every visible string comes from the shared Fluent catalogs
  through the core (`super_voice_app_core::i18n::text` /
  `text_with`), not rust-i18n; new strings get keys in English and French.
- **Status is a dot on a neutral pill**, never a tinted button: green ready or
  idle, yellow no model loaded or needs setup (a key or option unset), red
  failed, grey no backend. An update ready is a bare dot in the theme's info
  colour, not a status colour. (The kit's tinted
  pills read as buttons; don't use them for status.)
- **Icons: Lucide, as gpui-kit ships it (IconName / gpui-kit-assets).** The
  owner tried Phosphor Regular and Bold (2026-11-27) and prefers Lucide's
  thicker lines at small sizes. Use `gpui_kit::component::IconName` for the
  kit's default set and `gpui_kit::assets::IconName` (imported as `Lucide`)
  for the rest of the catalog; each `Lucide::` icon outside the default set
  is listed in `ExtraIcons` (`icon_assets!` in `src/assets.rs`), served
  beside the kit's `Assets`, as the kit recommends. Check the name is in the
  kit's catalog (`gpui-kit-assets/assets/icons/`). No match: pick the
  closest icon the kit ships, never draw or edit one.
- **Logic stays in the core.** A view renders state and sends inputs; what to
  do is `pages::<page>::update(&mut state, input) -> Outcome { effects, ... }`,
  and the async work is the page's `run_*` runners. If a design needs data the
  core doesn't have, the design adds it to the core page, not to the view.
- **What the daemon can report** is the only real data: each stage's backend,
  model, state (loaded, idle, not loaded) and device; a download's or load's
  progress; the microphone's level and speech while recording; what is being
  said and its level; the GPU's name and memory; notes (the app's own files),
  clips, voices, contexts, backends and the registry's catalogue; shortcuts;
  assistants and their sessions; settings; update status. It keeps no history.
- **Platform roles the app doesn't own:** global shortcuts belong to the desktop
  (Linux) or the `voice hotkey` agent (macOS), the tray to the COSMIC applet,
  dictation into other apps to the daemon. GPUI has no tray or global hotkeys;
  that's fine.

## Today's capabilities (keep every one somewhere)

- **Models:** each feature's pipeline (speech to text: transcription, then
  optional post-processing; text to speech: synthesis), each step's backend and
  model and status; per step select or deselect a backend, pick a model, pick
  where it runs, load, unload, reload (synthesis), the download and load
  progress with Cancel, the memory a model needs and whether it fits, a
  model's language and (synthesis) voice, a backend's Configure sheet (API
  keys, options, dictation context), Open Library when nothing fills a step.
- **Library:** installed backends (update, uninstall, configure, capabilities,
  models by kind) and the registry's catalogue (search, filters by feature,
  kind and where it runs, install with progress), and installing one by hand
  from a repository or a folder.
- **Speech to text:** Notes (list, record a new note, dictate more into one,
  edit, delete, export), Contexts (dictation contexts with vocabulary, which is
  in force), Behavior (what stops a recording, how text is typed, sounds and
  volume, a recording test).
- **Text to speech:** Clips (spoken clips, play, delete), Voices (cloned voices
  from a recording), Behavior (speech test, read aloud on Linux).
- **Shortcuts, Assistants** (connect Claude Code and others, sessions, keys for
  other MCP clients), **Settings** (primary language, failure notices, sleep
  when idle), **Updates** (version, check, betas, update run), **Connection**
  (when the daemon can't be reached: status, how to start it, retry
  authorization), the header's status (GPU memory, each feature's readiness),
  **About**.

## The kit's look, and ours

The default theme is shadcn "neutral": white or near-black surfaces, hairline
borders, black primary buttons (white in dark), radius 6 (8 for large
surfaces), no colour accent. Super Voice may define its own theme JSON (the
kit's format, see RESEARCH.md section 3): propose an accent and say where it
goes (`primary.*`, `ring`, `list.active.*`, `sidebar.primary.*`), keep the
status colours above, and keep both light and dark. Don't hard-code colours in
views; add a product token to the theme.

Components that fit this app (see the catalogue for APIs and caveats):
`Sidebar` (sections, groups, collapsible), `Tabs` (segmented or underline for a
page's tabs), `GroupBox` + rows (title, muted description, control on the
right) for settings, `Select`/`Combobox` for backend, model, device, voice,
language, `Switch` for settings that apply at once, `Slider` (volume),
`NumberInput`, `List`/`DataTable` for notes, clips, backends, `Tag` for
capabilities, `Progress` for downloads and loads, `Sheet` for Configure and
other longer side tasks, `Dialog`/`AlertDialog` for short decisions,
`Popover`, `Tooltip`, `Notification` (toasts), `Empty`, `Kbd` for shortcuts,
`Textarea` + `TextView` for notes (no WYSIWYG editor), `Speech`'s waveform for a
live recording, `TitleBar`, `StatusBar`. The `Settings` component is rigid (its
own sidebar and an always-on search, no per-item icon or reset); borrow its row
layout rather than adopting it whole, unless a page is plain settings.

Gaps to design around: no audio player (compose Button + Slider over the core's
player), no tray, no system-native COSMIC look (a theme can come close), the
kit's microphone pins an older cpal (use the daemon's recording, not the kit's
microphone).

## Mock conventions

- Windows at 1200 × 760, the platform's own title bar (traffic lights on macOS,
  the kit's `TitleBar` with client decorations on Linux; say which you drew).
- Real names where they exist: backends Whisper, Voxtral, Qwen ASR, S1-mini
  and Tidy (post-processing), Kokoro and Qwen TTS (synthesis), OpenAI,
  Deepgram and Mistral (online); models like `large-v3-turbo`, `s1-mini-q4_k_m`, `kokoro-82m`. Any
  other value (options, voice names, note text) is made up and can stay so.
- Keep today's words unless a change is part of the proposal; if you change
  case or wording, list the keys that change.
- Setting an accent recolours more than buttons: the underline tab, Switch,
  focus ring, selection, list and sidebar selection and progress bars take it.

## Narrow windows (Direction C, approved by the owner 2026-11-25)

The mock is https://claude.ai/artifact/TFczQGpa59GKkT6vvtAuLH, source in
`~/.cache/super-voice-design/gpui-mock-narrow/`.
- 960 px and wider: the sidebar. Each feature is a soft panel
  (`theme::feature_panel`) holding its name, its status pill and its pages.
  Library, Shortcuts and Assistants follow with no heading. Settings, Updates
  and About stay at the foot, under a line, while the rest scrolls (approved
  by the owner 2026-12-18). While an assistant's page is open, the connected
  assistants are listed under Assistants, and each opens its page
  (`PageView::sub_pages`). Otherwise they are hidden, and Assistants has their
  update dot. There is no fold arrow: pressing Assistants shows the general
  page, which hides them (the owner's rule, 2026-12-26). In a short window,
  the list scrolls to the assistant just opened, once.
- 600–959 px: the sidebar collapses to a 48 px icon rail, with the same
  panels and foot; a feature's status is a bare `Badge` dot on its Models
  icon, its words move to the status bar; tooltips name the feature
  ("Text to speech › Models") since the names hide; the palette's field
  moves into the title bar. The rail never lists the assistants:
  its Assistants icon stands for them.
- Under 600 px: the sidebar is a 280 px left `Sheet` drawer behind a title-bar
  button, with the app's name and version at its top; the title bar names the page; list and detail show one pane at a
  time with a back button (ghost `Button`, Alt+Left).
- A page opened in its page's place, such as an assistant's, has a back arrow
  at the start of its breadcrumb (`PageHeader::sub_page`), and in a narrow
  window the back button.
- Minimum window 360 × 520. Inside a page, rules follow the content width:
  Notes in two panes from 640 px; the Library inspector beside the table from
  760 px, a sheet from 600 px, a pushed page below; a card's fields in one row
  when each gets 170 px; a settings row's control under its text below 480 px.

## How to work

1. **Mock first, then build.** For a new page or a redesign, show two or
   three directions, each named by the task it optimises, with the capability
   list mapped to where each thing lives. An Artifact mock (a web page
   imitating the kit's components with its tokens and Lucide icons) is the
   quick way to choose. Build in `super-voice-gpui` only after the owner picks.
2. **Check it in the real app.** `just app-shot <out.png> <page> <light|dark>
   <width> [scenes]` draws a page from made-up state with no daemon, offscreen,
   never on the owner's desktop. Give it its own `CARGO_TARGET_DIR` while the
   owner's dev app runs: rebuilding `target/debug/super-voice-app` under a
   running app revokes its token.
3. **Check your work against the Design Guides' checklist** before showing it,
   and in light and dark, at a narrow and a wide window.
4. **Report what you changed and why** in the owner's style: numbered lists,
   plain words, what each change serves, what you removed, what you guessed.
