---
name: macos-menu-bar-visualizer
description: Use when designing, building, testing or changing Super Voice's macOS menu bar item (status item, menu bar extra, tray icon, "the panel" or "the applet" on macOS), especially its live visualization of the microphone while dictating, of speech while text to speech talks, or its working animation, and before writing any NSStatusItem, CALayer or CADisplayLink code in super-voice-gpui.
---

# Super Voice's macOS menu bar visualizer

The macOS counterpart of the COSMIC applet (`~/super-libre/super-cosmic-applet`). Its main job is the
live visualization:

1. While speech to text records, it draws the microphone.
2. While text to speech speaks, it draws what's playing.
3. While audio is being transcribed or prepared, it shows a working animation.
4. The rest of the time it shows the template glyph.

It is a helper of its own, `super-voice-menu-bar` (`indicators/macos-menu-bar/`), shipped as an app
nested in the bundle, `Super Voice.app/Contents/Helpers/Super Voice Menu Bar.app` (LSUIElement, display
name "Super Voice", id `org.superlibre.super-voice-menu-bar`). Not in the GPUI app: a status item of an
app with a Dock icon can't show its menu over another app's full-screen Space (Apple DTS, forum thread
826308; reproduced on macOS 27.2). Not a bare binary in `Contents/Helpers`: macOS lists that in System
Settings › Menu Bar by its file name with a blank icon. A third launch agent
(`org.superlibre.super-voice.menu-bar`, `KeepAlive` › `SuccessfulExit` false) runs it from login; only
the app registers it, per `show_menu_bar_item` in its own `app.ron`. The daemon trusts it there
(super-engine `is_helper_app_executables`).

## Read first

1. `~/.cache/super-voice-design/macos-menubar/RESEARCH.md`: every fact below, with sources and
   section numbers (cited here as §n). Read §0 in full, and the section behind any rule you are
   about to bend.
2. The applet's drawing, which is the thing to port:
   - `src/ui/components/visualizations/` (centered bars, equalizer, pulse, waveform; `bar_count`,
     `MAX_VISUALIZATION_BANDS` = 32);
   - `src/ui/components/working_animations/` (droplet, comet, dots, 30 fps from `elapsed_ms`);
   - `src/models/palette.rs`.
3. The `super-voice-icon` skill, for the rest glyph (`brand/icon/macos/menubar/`, template, 16, 18
   and 22 pt) and for the animated Dock tile, which must not compete with the item.
4. The `gpui-app-design` skill, for any page or setting the app gains for this.

## Process rules

1. **Mock first.** Show any new look (item states, menu, settings rows) on a Design canvas. Build
   only after the owner picks one.
2. **Ask before building or running on a Mac.** Everything AppKit is
   `#[cfg(target_os = "macos")]`, so a Linux `just ci` never compiles it: run `just check-macos`
   on a Mac, or wait for CI's macOS jobs.
3. **Run checks through `just`**, never raw cargo.
4. **Write plain short sentences in the UI**, with no em dashes.
5. **Ask the owner these decisions; don't make them yourself:**
   - whether the app stays running after its window closes;
   - whether launch at login is offered;
   - whether colour or monochrome is the default;
   - whether animation can be turned off (it should be offered: §2.6, §4.3);
   - the item's width, and so its bar count. Show candidates in the mock, from square (24 pt,
     about 4 bars) to 48 pt; RESEARCH's 48–72 pt is a guess, and wide items go behind the notch
     first;
   - where the new settings are kept: item on/off, animation, colours and style, login. The app
     has no settings file of its own. Its settings live in the daemon (like
     `/v1/settings/hotkey`), and the applet keeps its own `settings.ron`;
   - whether the Dock tile still animates while the item does (the `super-voice-icon` skill
     animates it while listening or speaking). Two moving things for one state is one too many.

## The recipe

| Part | Do this | Not this |
|---|---|---|
| Item | One `NSStatusItem` from `NSStatusBar::systemStatusBar()`, made on the helper's main thread after `setActivationPolicy(Accessory)`, kept in a `thread_local`. Set `autosaveName` and `setVisible(true)`; no `removalAllowed` (a Command-dragged-out item stays hidden at every login while the Settings switch says it shows). | One from the GPUI app (no menu over full-screen apps), the daemon, or a bare helper binary (listed by file name). |
| Drawing | Keep the real `NSStatusBarButton`. Add a `define_class!` NSView subclass that fills `button.bounds`, with `wantsLayer`, `hitTest:` → nil, and no accessibility element. | `setView` (it loses the native highlight and menu). Swapping `button.image` every frame: 7–8% CPU against 0.1% (§1.4, §3.3). |
| Layers | A `CAGradientLayer` whose `mask` holds N rounded bar `CALayer`s, or one `CAShapeLayer`. Each frame, set geometry inside `CATransaction` with `setDisableActions(true)`. | `drawRect:` with `setNeedsDisplay` per frame, or implicit animations (0.25 s lag). |
| Clock | `NSView::displayLinkWithTarget_selector` (`CADisplayLink`, macOS 14+; the bundle needs 15). Add it to the main run loop in **common modes**. Use `preferredFrameRateRange` min 15, max 30, preferred 30. | `NSTimer` or `CVDisplayLink`, which is deprecated in 15 and has crashed GPUI. A timer also keeps firing when the item isn't on a display; a link suspends itself. |
| Idle | Pause or invalidate the link when the phase is idle, or when no bands have arrived for about 250 ms. Skip the frame when no bar moved by more than half a device pixel. Rest the item at the fold-back's end from the run loop too (`performSelector:afterDelay:inModes:`): a link doesn't tick while its display sleeps. | A link that runs all the time. Anything that only the link's tick does, such as narrowing back to rest. |
| Width | One fixed length for every non-rest state, set when the state changes, never per frame. Use the width the owner picked from the mock (24–48 pt). | Setting `length` or the view's frame per frame. On Tahoe, each layout pass makes WindowServer log "Invalid window" and burn CPU (§3.6). |
| Height | Read `button.bounds` at layout. Draw a band 16–18 pt tall, centred. The bar is 24 pt, or about 37 pt on notched Macs, but `thickness` returns 24 on both. Keep bars at least 2 device px wide, on whole pixels. | Hard-coding 22 or 24, or centring against `thickness`. |
| Colour | Resolve colours against the **button's** `effectiveAppearance`, inside `viewDidChangeEffectiveAppearance` or `performAsCurrentDrawingAppearance`. Offer a monochrome mode (`labelColor` for that appearance). Use it under Increase Contrast and Differentiate Without Color. | The COSMIC palette as is. It was tuned for a dark panel, and Tahoe's bar is transparent over any wallpaper; its tone follows the wallpaper and differs per display (§1.3). CGColors made once are wrong after a flip. |
| Contrast | The applet checks every colour at 3:1 against its known panel (`MIN_CONTRAST`). The macOS bar has no known colour, so check each pair against both a light and a dark bar sample. For any appearance where a pair fails, draw that appearance in monochrome. | Reusing the applet's check against COSMIC's panel colour. |
| Recording colour | Anything but orange. | Orange: the system's mic dot sits right of Control Center, and Tahoe adds an orange mic icon too (§4.4). |
| Motion | Under Reduce Motion: no looping working animation, just a still or slowly fading glyph. Offer a still "listening" glyph. In Low Power Mode (`cx.power_mode()`), drop to 15 fps or go still. | Ignoring `accessibilityDisplayShouldReduceMotion` and `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`. |
| VoiceOver | A stable label ("Super Voice"), with a value that changes only with the activity: Listening, Transcribing, Preparing speech, Speaking (`state_key`). No value at rest. | A label that changes per frame. "Ready" at rest: the item knows what is under way, not whether a model is loaded, so it said "Ready" with none (removed in #721). |
| Click | An `NSMenu` on `statusItem.menu`, built from core: the settings (style, loading animation, colors, size, show visualization), then "Open Super Voice" and "Quit Super Voice". The view keeps animating behind it only because the link is in common modes. | A popover or panel. The HIG says "a menu — not a popover", and on macOS 27 a custom window needs `expandedInterfaceDelegate`, which objc2-app-kit 0.3.2 doesn't bind (§1.8, §1.5). Status rows per feature: the owner removed them (#721), the item shows the activity and the app shows readiness. |
| Lifecycle | The helper runs on its own; the app keeps `QuitMode::LastWindowClosed`. The app registers, starts (`launchctl kickstart`) or unregisters the helper's agent as it opens. "Open Super Voice" opens the enclosing app (`NSWorkspace`); "Quit Super Voice" terminates the app (`NSRunningApplication`), whose quit Apple event handler runs its own Quit so a take is saved, then the helper exits 0. | `LSUIElement` on the main app, or keeping the item in it. |
| Login | The helper's launch agent in the bundle, registered with `SMAppService` like the daemon's. `voice service register` leaves it alone; the installer re-registers it only when it was loaded before. Settings › Menu bar › "Show in the menu bar" turns it off for good. | Registering it from the CLI or installer unconditionally: it brings back an item the user hid. |

## Data

1. **Bands.** The daemon publishes `frequency_bands` (mic) and `playback_frequency_bands` (speech)
   on its event bus. Each carries `bands_b64` (64 f32) and `total_energy`. `DaemonEvents` already
   subscribes to both.
2. **The app drops the bands today.** `super_voice_app_core::events::parse` keeps only the level
   (`Event::MicrophoneLevel`, `Event::PlaybackLevel`). Add the bands to those events, decoded once
   in core.
3. **From 64 bands to the bars drawn.** Cap at the applet's `MAX_VISUALIZATION_BANDS` (32), then
   group down to the bar count the width gives (`bar_count`). Port these functions; don't rewrite
   them.
4. **The phases need three topics the app doesn't subscribe to.** These are `transcribing_started`,
   `transcribing_stopped` and `speech_progress`; append them to the end of `TOPICS` in
   `events.rs`. Use the applet's phase names and rules (`src/app/`):
   - Recording: from `recording_state`.
   - Transcribing: from `transcribing_started` to `transcribing_stopped`; it shows the working
     animation.
   - Synthesizing: from `speaking_state` true until the first `speech_progress` with
     `spoken_ms > 0`; it shows the working animation.
   - Speaking: after that.
   Put this state machine in core, with tests, not in the macOS module.
5. **One feature at a time.** Dictation stops speech, and speech is refused while capturing, so
   only one feature is active. If both ever are, alternate every 3 s, as the applet does.
6. **Measure the band rate before tuning.** The recorder publishes once per analysis chunk, not on
   a fixed clock. The applet draws the newest bands as they are, with no easing, and so does
   the port. Add easing in core only if the bars step visibly at the measured rate.
7. **Threading.** Event handlers write the newest bands into the view's ivars (`RefCell`) on the
   main thread, and the link reads them. Don't call AppKit from the tokio runtime.
8. **Port the geometry once.** Port the applet's geometry (band → bar heights, gradient direction, working-animation shapes per
   `elapsed_ms`) to a UI-free core module that both the applet and the macOS item can use. Only the
   drawing backend differs: iced canvas there, CALayers here.

## Crates

1. objc2-app-kit 0.3 features:
   - for the item: `NSStatusBar`, `NSStatusItem`, `NSStatusBarButton`, `NSButton`, `NSControl`,
     `NSView`, `NSImage`, `NSMenu`, `NSMenuItem`;
   - for appearance and accessibility: `NSAppearance`, `NSColor`, `NSWorkspace`, `NSAccessibility`,
     `NSScreen`;
   - `objc2-quartz-core`, for the layer and the display link.
2. objc2-quartz-core 0.3: `CALayer`, `CAShapeLayer`, `CAGradientLayer`, `CATransaction`,
   `CADisplayLink`, plus objc2-core-graphics `CGPath`, `CGColor`.
3. Keep every objc2 crate at the versions GPUI uses (0.6 / 0.3).
4. There's no GPUI or gpui-kit tray. `gpui-tray` and `tray-icon` only set images; read them for the
   target/action plumbing (§5.3, §5.5), but don't depend on them.

## Testing

1. **Core:** unit tests for the geometry (no bar leaves the strip; the same `elapsed_ms` gives the
   same frame) and for the phase machine.
2. **Offscreen on a Mac:** render the layer tree with `CALayer.render(in:)` into a bitmap at 1x and
   2x, in light and dark, with fixed bands and `elapsed_ms`. Diff the PNGs.
3. **By hand, from `Super Voice.app`** (not the bare `target/` binary: Tahoe treats them
   differently):
   - Dictate, speak, and open the menu mid-take.
   - Sweep these settings: light and dark wallpaper, "show menu bar background", Reduce Motion,
     Increase Contrast, Low Power Mode.
   - Try a notched display plus an external one.
   - Open the menu over other apps in full screen (TextEdit, Safari, Terminal, Preview, Super Voice
     itself). Put them in full screen through AX (`AXFullScreen`), wait ~10 s for the Space to
     settle, then click; a click during the slide can miss. Check the screenshot really is full
     screen (no Dock): a welcome sheet (Notes) or an app without full screen (Activity Monitor)
     silently stays windowed.
   - System Settings › Menu Bar › "Allow in the Menu Bar" should list "Super Voice" with the icon.
     From macOS 26 a Command-drag out of the menu bar switches that off, whatever the item's
     `behavior`; no app can switch it back.
4. **Energy:** watch the app **and WindowServer** in Activity Monitor or `powermetrics` while
   dictating: idle, one display, two displays. Run
   `log stream --predicate 'process == "WindowServer"'` and look for "Invalid window" lines.

## Open risks (§6.3)

1. How CPU-driven layer updates show on a second display is unknown: they may be live, stale or
   blank. Measure it before committing to the subview approach.
2. macOS 27 changes:
   - `button.highlight(true)` does nothing;
   - `isVisible` and `occlusionState` miss items hidden by the notch;
   - Apple's behaviour is still changing in the 27.x betas.
3. No major dictation app animates its menu bar item; they use a floating pill or a coloured dot.
   That's another reason for the on/off setting.
