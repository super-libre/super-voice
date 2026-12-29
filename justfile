# Windows runs each recipe with cmd.exe, so `just` needs no POSIX shell
# there. The recipes Windows runs (`check`, `test`, `build`, `run-*`) read the
# same to both, or have a `[windows]` form of their own.
set windows-shell := ["cmd.exe", "/c"]

# Windows: the C runtime is linked into each program (/MT, not /MD), so Super
# Voice runs on a machine without the Visual C++ Redistributable. The cc crate
# reads the same target feature, so the C it builds for a -sys crate links the
# static runtime too. Set for the Windows targets only, as Cargo's own
# variables for them, so it applies to nothing else. CI and the release
# workflows set the same. A RUSTFLAGS variable replaces these, so a recipe
# that sets one names the feature again (see build-subprocess-tests).
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS := "-C target-feature=+crt-static"
export CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_RUSTFLAGS := "-C target-feature=+crt-static"

app_name := 'super-voice-app'
daemon_bin_name := 'super-voice-daemon'
# systemd unit name (matches super-voice-daemon/systemd/super-voice.service)
service_name := 'super-voice'
cli_name := 'super-voice-cli'
# The macOS menu bar item, a helper of its own in the app bundle.
menu_bar_name := 'super-voice-menu-bar'
menu_bar_app_name := 'Super Voice Menu Bar.app'
menu_bar_info_plist := 'indicators' / 'macos-menu-bar' / 'macos' / 'Info.plist'
consent_name := 'super-voice-consent'
wrapper_name := 'voice'

# The COSMIC applet. It lives in its own repo,
# super-libre/super-cosmic-applet, whose releases the installer installs.
# `install-applet` builds it from a checkout of that repo: SHARED_APPLET_DIR,
# else ../super-cosmic-applet. It replaces Super STT's and Super TTS's own
# applets, whose files `install-applet` removes.
shared_applet := 'super-cosmic-applet'
shared_applet_dir := env('SHARED_APPLET_DIR', '..' / 'super-cosmic-applet')
old_applets := 'super-stt-cosmic-applet super-tts-cosmic-applet'
# The apps Super Voice's replaced.
old_apps := 'super-stt-app super-tts-app'

# Installation paths — root-owned under /usr/local, matching the
# release installers, so install/uninstall recipes escalate with sudo
# for the copy/remove steps. `systemctl --user` calls stay unprivileged
# (the daemon runs as the user; only the files are root-owned).
home_dir := env('HOME', home_directory())
install_prefix := '/usr/local'
bin_dir := install_prefix / 'bin'
# systemd *user* unit, but installed root-owned.
systemd_unit_dir := '/usr/lib/systemd/user'
# The user's id, for the paths below. Windows has none to ask `id` for, and
# no POSIX shell to ask it with.
uid := if os_family() == 'windows' { '' } else { shell('id -u') }
# Linux runtime dir. Defaulted rather than required, so evaluating this on a
# platform that sets no XDG_RUNTIME_DIR (macOS) does not abort the recipe that
# happens to mention it. The daemon resolves its own socket path; this is only
# for the install/uninstall recipes.
run_dir := env('XDG_RUNTIME_DIR', '/run/user/' + uid) / 'voice'
log_dir := home_dir / '.local' / 'share' / 'stt' / 'logs'
desktop_dir := install_prefix / 'share' / 'applications'
icons_dir := install_prefix / 'share' / 'icons' / 'hicolor' / 'scalable' / 'apps'
# Theme root, not the leaf dir: gtk-update-icon-cache indexes a whole theme.
icon_theme_dir := install_prefix / 'share' / 'icons' / 'hicolor'

# Binary paths
app_src := 'target' / 'release' / app_name
daemon_src := 'target' / 'release' / daemon_bin_name
cli_src := 'target' / 'release' / cli_name
consent_src := 'target' / 'release' / consent_name
app_dst := bin_dir / app_name
daemon_dst := bin_dir / daemon_bin_name
cli_dst := bin_dir / cli_name
consent_dst := bin_dir / consent_name
wrapper_dst := bin_dir / wrapper_name

# App files
app_desktop_file_name := 'super-voice-app.desktop'
app_resources := 'super-voice-gpui' / 'resources'
app_desktop_file_src := app_resources / app_desktop_file_name
app_icon_src := app_resources / 'icons' / 'hicolor' / 'scalable' / 'apps' / 'super-voice-app.svg'
app_desktop_file_dst := desktop_dir / app_desktop_file_name
app_icon_dst := icons_dir / 'super-voice-app.svg'
# The rest of the app's hicolor icon set, built by brand/icon/linux/build.py:
# a PNG at each of these sizes (`<N>x<N>/apps/super-voice-app.png`) for
# renderers that do not draw the SVG, and the one-colour
# `symbolic/apps/super-voice-app-symbolic.svg` for panels and trays.
app_icon_theme_src := app_resources / 'icons' / 'hicolor'
app_icon_sizes := '16 22 24 32 48 64 128 256 512'

# Service file
service_file := service_name + '.service'
service_dst := systemd_unit_dir / service_file

# Workspace members that build on macOS.
#
# Everything except the COSMIC consent helper and the CI-only indexer. The
# consent helper is Linux-only. The app (super-voice-gpui) is on GPUI, which
# draws with Metal here. See `bundle-macos`.
#
# Named as a list rather than reached with `--workspace --exclude` so the
# macOS gates say what they cover, and so a new portable crate has to be added
# deliberately rather than silently skipped.
macos_members := '-p super-voice-daemon -p super-voice-cli -p super-voice-menu-bar -p super-voice-shared -p super-voice-registry-types -p super-voice-install -p super-voice-app-core -p super-voice-gpui'

# macOS ships as one app bundle, `Super Voice.app`: the app is its
# executable, and the daemon and the CLI sit beside it in Contents/MacOS. The
# daemon and the global shortcut run as the bundle's two LaunchAgents. See
# `bundle-macos`.
macos_bundle_name := 'Super Voice.app'
macos_bundle_src := 'target' / 'release' / macos_bundle_name
macos_bundle_dst := '/Applications' / macos_bundle_name
# The CLI inside the installed bundle. `voice service` has to run as this copy:
# ServiceManagement finds the agents through the caller's bundle.
macos_bundle_cli := macos_bundle_dst / 'Contents' / 'MacOS' / cli_name
# The bundle's Info.plist, and what renders its icon.
macos_resources := 'super-voice-gpui' / 'macos'

# macOS launchd agent (the counterpart to the systemd user unit above).
# A per-user LaunchAgent, not a root-owned LaunchDaemon: the daemon needs the
# user's GUI session to type, notify, and prompt for consent. It ships inside
# the bundle, and launchd loads it from there once it is registered; see
# super-voice-daemon/launchd/.
launchd_label := 'org.superlibre.super-voice'

# Code-signing identifier prefix for local macOS builds. See `codesign-macos`.
macos_sign_prefix := 'org.superlibre.super-voice'
launchd_plist_file := launchd_label + '.plist'
launchd_plist_src := 'super-voice-daemon' / 'launchd' / launchd_plist_file
# launchd has no journal, so the agents write their output to files here.
macos_log_dir := home_dir / 'Library' / 'Logs' / 'super-voice'
# `launchctl` addresses a LaunchAgent by domain target, not by label alone.
launchd_domain := 'gui/' + uid
launchd_target := launchd_domain + '/' + launchd_label

# The global-shortcut listener (`stt hotkey`), a second LaunchAgent beside the
# daemon's. See super-voice-cli/launchd/.
hotkey_label := launchd_label + '.hotkey'
hotkey_plist_file := hotkey_label + '.plist'
hotkey_plist_src := 'super-voice-cli' / 'launchd' / hotkey_plist_file
# The menu bar item's LaunchAgent, a third beside them. Only the app
# registers it; see indicators/macos-menu-bar/launchd/.
menu_bar_plist_src := 'indicators' / 'macos-menu-bar' / 'launchd' / launchd_label + '.menu-bar.plist'

# Default recipe which runs `just build-release`
default: build-release

# Runs `cargo clean`
clean:
    cargo clean

# Removes vendored dependencies
clean-vendor:
    rm -rf .cargo vendor vendor.tar

# `cargo clean` and removes vendored dependencies
clean-dist: clean clean-vendor

# Compiles with debug profile
# Usage: just build-debug
build-debug *args:
    cargo build {{ args }}

# Compiles with release profile
# Usage: just build-release
build-release *args:
    cargo build --release {{ args }}

# Compiles release profile with vendored dependencies
# Usage: just build-vendored
build-vendored *args: vendor-extract
    just build-release --frozen --offline {{ args }}

# Runs a clippy check
check *args:
    cargo clippy --all-features --workspace {{ args }} -- -W clippy::pedantic -D warnings -D unused_must_use

# Runs a clippy check with JSON message format
check-json: (check '--message-format=json')

# Clippy over the members that build on macOS.
#
# The whole-workspace `just check` cannot run here: it lints the libcosmic
# GUI crates, and libcosmic is Linux-only. This is the macOS gate, held to
# the same `-D warnings` standard.
[doc("Clippy over the workspace members that build on macOS")]
check-macos *args:
    cargo clippy --all-features {{ macos_members }} {{ args }} -- -W clippy::pedantic -D warnings -D unused_must_use

# Test the members that build on macOS. See `check-macos`, and `test` for the
# state directory.
[doc("Test the workspace members that build on macOS")]
test-macos *args:
    #!/usr/bin/env bash
    set -euo pipefail
    XDG_STATE_HOME=$(mktemp -d)
    export XDG_STATE_HOME
    trap 'rm -rf "$XDG_STATE_HOME"' EXIT
    cargo test {{ macos_members }} {{ args }}

# Compile (don't run) the subprocess transport integration tests and their
# mock backends, so a refactor breaking SubprocessBackend can't pass CI green.
# Running them needs a systemd --user session (SUPER_VOICE_TEST_SUBPROCESS=1)
# that hosted runners lack — unlike the WASM mocks they can't run hermetically —
# but compiling them keeps them from bit-rotting (audit 2 Tier 2 #13).
[unix]
build-subprocess-tests:
    RUSTFLAGS="-D warnings" cargo test -p super-voice-daemon --features test-fixtures --no-run --test subprocess_mock --test tts_subprocess_mock

# The same on Windows, where cmd.exe sets no variable for one command.
# RUSTFLAGS replaces the static C runtime's flags above, so it names them
# again.
[windows]
build-subprocess-tests:
    powershell -NoProfile -Command "$env:RUSTFLAGS = '-D warnings -C target-feature=+crt-static'; cargo test -p super-voice-daemon --features test-fixtures --no-run --test subprocess_mock --test tts_subprocess_mock; exit $LASTEXITCODE"

# Check formatting without modifying files
fmt-check:
    cargo fmt --all -- --check

# Apply rustfmt to the whole workspace
fmt:
    cargo fmt --all

# Run the test suite. Usage: just test [--verbose]
#
# The run gets a state directory of its own, removed afterwards. Tests that
# drive a client in their own process keep its session token there, under
# `$XDG_STATE_HOME`, and refuse to run without one: the token would otherwise
# replace the developer's own. The daemons they start get homes of their own
# from the test harness either way.
[unix]
test *args:
    #!/usr/bin/env bash
    set -euo pipefail
    XDG_STATE_HOME=$(mktemp -d)
    export XDG_STATE_HOME
    trap 'rm -rf "$XDG_STATE_HOME"' EXIT
    cargo test {{ args }}

# The same on Windows, through PowerShell, which every Windows has.
[windows]
test *args:
    powershell -NoProfile -Command "$state = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid())); $env:XDG_STATE_HOME = $state.FullName; try { cargo test {{ args }}; $code = $LASTEXITCODE } finally { Remove-Item -Recurse -Force $state }; exit $code"

# Run the #[ignore]'d GUI smoke tests. These spawn real libcosmic surfaces
# against the live compositor, so they need a desktop session and can't run in
# CI — but they're the only thing that catches a surface the compositor
# rejects (e.g. a corner radius wider than an autosized layer surface, which
# kills the client mid-handshake and turns every consent prompt into a silent
# denial). Run them after touching any surface setup. Usage: just test-gui
[doc("Run the GUI smoke tests against the live compositor (needs a desktop session)")]
test-gui *args: linux-only-gui
    cargo test -p super-voice-consent --test gui_smoke -- --ignored --nocapture {{ args }}

# Unit-test install.sh's pure logic (arch detection, channel validation, tag
# resolution from a JSON string) against fixture JSON. It's a bash script,
# not a Cargo target, so it isn't covered by `just test` — see
# scripts/test-install.sh for what it checks and why.
test-install:
    bash scripts/test-install.sh

# Test which release install.ps1 picks, against made-up releases, in the
# PowerShell every Windows has.
[windows]
test-install-windows:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\test-install.ps1

# Test scripts/release-notes.sh, which writes a release's notes with Claude,
# against a stub `gh` and a mock Messages API on localhost (needs python3 and
# jq). No network, no API key.
test-release-notes:
    bash scripts/test-release-notes.sh

# Test the Claude Code plugin's hooks module (assistants/claude-code/hooks/
# *.test.ts). The tests import their kit from 'claude-code/testing', which
# only Claude Code itself provides, so `bun test` cannot run them: Claude
# Code runs them, each file in a child of its own binary. No account or
# network needed. CI pins the Claude Code version (ci.yml, `claude-code-plugin`).
# Without `claude` on the PATH it skips, so `just ci` still runs everywhere
# else; CI always installs it.
[doc("Run the Claude Code plugin's tests (skipped without `claude` on the PATH)")]
test-claude-code-plugin:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v claude >/dev/null; then
        echo "Skipping the Claude Code plugin's tests: claude is not on the PATH."
        exit 0
    fi
    claude plugin test assistants/claude-code

# Test OpenCode's plugin (assistants/opencode/*.test.ts) with `bun test`. The
# tests stand in for OpenCode's own modules, which only OpenCode gives a
# plugin, so they need nothing installed but Bun. Without `bun` on the PATH it
# skips, so `just ci` still runs everywhere else; CI always installs it.
[doc("Run OpenCode's plugin's tests (skipped without `bun` on the PATH)")]
test-opencode-plugin:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v bun >/dev/null; then
        echo "Skipping OpenCode's plugin's tests: bun is not on the PATH."
        exit 0
    fi
    cd assistants/opencode
    bun test

# End-to-end install verification: installs a real published release, asserts
# the complete installed tree, then uninstalls and asserts nothing is left.
# DESTRUCTIVE — it writes to (and clears) the real /usr/local and
# /usr/lib/systemd/user, so it is deliberately NOT part of `just ci` and
# refuses to run without SUPER_VOICE_INSTALL_E2E_YES=1. CI runs it on disposable
# runners (.github/workflows/install-e2e.yml); locally, run it in a container.
# The script is super-engine's, fetched at the rev install-e2e.yml pins, so a
# local run tests what CI does. It installs from the repo install.sh names.
# Set SUPER_VOICE_INSTALLER_BIN to a built super-voice-install to run the local
# pass too.
# Usage: just test-install-e2e [stable|beta]
[doc("End-to-end install test (DESTRUCTIVE: real install into /usr/local)")]
test-install-e2e channel="stable":
    #!/usr/bin/env bash
    set -euo pipefail
    rev=$(grep -oP 'super-engine/\.github/actions/install-e2e@\K[0-9a-f]{40}' .github/workflows/install-e2e.yml)
    repo=$(grep -oP '^GITHUB_REPO="\K[^"]+' install.sh)
    script=$(mktemp)
    trap 'rm -f "$script"' EXIT
    curl -fsSL -o "$script" \
      "https://raw.githubusercontent.com/super-libre/super-engine/$rev/.github/actions/install-e2e/test-install-e2e.sh"
    GITHUB_REPOSITORY="$repo" bash "$script" super-stt stt {{ channel }}

# The daemon's config tests: that a config written by an older version
# loads, or drops what it no longer has, rather than resetting. The release
# workflows run it before they publish.
# Each stable release's daemon.ron is in super-voice-daemon/tests/fixtures/configs.
config-compat *args:
    cargo test -p super-voice-daemon --lib config {{ args }}

# Run doctests
doctest *args:
    cargo test --doc {{ args }}

# Doctests over the members that build on macOS. See `check-macos`.
#
# `doctest` is whole-workspace, so on macOS it drags in the libcosmic crates
# and fails before running a single doctest.
[doc("Run doctests for the workspace members that build on macOS")]
doctest-macos *args:
    cargo test --doc {{ macos_members }} {{ args }}

# Verify the generated TOML schemas are current
schema-check:
    cargo test -p super-voice-registry-types --features schema

# Measure code coverage over the whole workspace (requires cargo-llvm-cov).
# --remap-path-prefix keeps report paths relative, and tests/ is excluded so
# only product code is counted. Build the mock WASM backends first
# (just build-mock-wasm-backend{,-realtime}) so the daemon transport tests run
# instead of self-skipping. Like `test`, every recipe that runs the suite gives
# the run a state directory of its own. Usage: just coverage [--html]
coverage *args:
    #!/usr/bin/env bash
    set -euo pipefail
    XDG_STATE_HOME=$(mktemp -d)
    export XDG_STATE_HOME
    trap 'rm -rf "$XDG_STATE_HOME"' EXIT
    cargo llvm-cov --workspace --remap-path-prefix --ignore-filename-regex 'tests/' {{ args }}

# Coverage for CI: write lcov.info and print a summary.
coverage-lcov:
    #!/usr/bin/env bash
    set -euo pipefail
    XDG_STATE_HOME=$(mktemp -d)
    export XDG_STATE_HOME
    trap 'rm -rf "$XDG_STATE_HOME"' EXIT
    cargo llvm-cov --workspace --remap-path-prefix --ignore-filename-regex 'tests/' --lcov --output-path lcov.info
    cargo llvm-cov report --summary-only --ignore-filename-regex 'tests/'

# Render a browsable HTML report to target/llvm-cov/html/. The index is a single
# flat file list (cargo-llvm-cov's default); per-file pages show line-level
# coverage. Usage: just coverage-html
coverage-html *args:
    #!/usr/bin/env bash
    set -euo pipefail
    XDG_STATE_HOME=$(mktemp -d)
    export XDG_STATE_HOME
    trap 'rm -rf "$XDG_STATE_HOME"' EXIT
    cargo llvm-cov --workspace --remap-path-prefix --ignore-filename-regex 'tests/' --html {{ args }}

# --- CI coverage: collect once, render many ---
# The recipes above each run the instrumented suite. CI wants several reports
# from one run, so it collects profile data with --no-report and renders from
# it. Same flags, split in two — a report rendered with a different
# --ignore-filename-regex than the collection would silently count other files.

# Run the instrumented suite and keep the profile data without rendering.
coverage-collect:
    #!/usr/bin/env bash
    set -euo pipefail
    XDG_STATE_HOME=$(mktemp -d)
    export XDG_STATE_HOME
    trap 'rm -rf "$XDG_STATE_HOME"' EXIT
    cargo llvm-cov --workspace --remap-path-prefix --ignore-filename-regex 'tests/' --no-report

# Write lcov.info from collected data and print the summary.
coverage-report-lcov:
    cargo llvm-cov report --lcov --output-path lcov.info --ignore-filename-regex 'tests/'
    cargo llvm-cov report --summary-only --ignore-filename-regex 'tests/'

# Render the HTML report from collected data into ./coverage-html.
coverage-report-html:
    cargo llvm-cov report --html --ignore-filename-regex 'tests/'
    rm -rf coverage-html && cp -r target/llvm-cov/html coverage-html

# Drop a shields.io "endpoint" JSON inside the rendered report so the README
# badge reads the latest line-% straight from Pages — no Gist or PAT. Run after
# coverage-report-html, which creates the directory it writes into.
coverage-badge:
    #!/usr/bin/env bash
    set -euo pipefail
    pct=$(cargo llvm-cov report --json --summary-only --ignore-filename-regex 'tests/' \
      | jq -r '.data[0].totals.lines.percent')
    if   awk "BEGIN{exit !($pct>=90)}"; then color=brightgreen
    elif awk "BEGIN{exit !($pct>=75)}"; then color=green
    elif awk "BEGIN{exit !($pct>=60)}"; then color=yellow
    elif awk "BEGIN{exit !($pct>=40)}"; then color=orange
    else color=red
    fi
    printf '{"schemaVersion":1,"label":"coverage","message":"%.1f%%","color":"%s"}\n' \
      "$pct" "$color" > coverage-html/coverage.json
    cat coverage-html/coverage.json

# Full local CI gate: format, lint, subprocess test build, tests, install.sh,
# release-notes, Claude Code and OpenCode plugin tests, doctests, schemas
ci: fmt-check check build-subprocess-tests test test-install test-release-notes test-claude-code-plugin test-opencode-plugin doctest schema-check

# The macOS counterpart to `ci`, mirroring the macOS jobs in
# .github/workflows/ci.yml.
#
# Same gates, with the three whole-workspace ones swapped for their
# `-macos` variants — the libcosmic crates cannot be linted, tested or
# doctested here. `build-subprocess-tests`, `test-install`,
# `test-release-notes`, `test-claude-code-plugin`, `test-opencode-plugin`,
# `fmt-check` and `schema-check` are platform-independent and run unchanged.
[doc("Full local CI gate for macOS (see `ci` for the Linux one)")]
ci-macos: fmt-check check-macos build-subprocess-tests test-macos test-install test-release-notes test-claude-code-plugin test-opencode-plugin doctest-macos schema-check

# Stop a recipe that builds a Linux-only GUI component before cargo does.
#
# Two components are Linux shell integration by nature, for two different
# reasons (the app itself builds on both; `just bundle-macos` bundles it):
#
#   The panel applet takes libcosmic's `applet` feature, which reaches
#   cosmic-panel-config -> smithay-client-toolkit -> xkbcommon via
#   pkg-config. cosmic-panel-config is the one crate in that chain with no
#   `target_vendor = "apple"` gate, so it has no macOS build at all. Left to
#   cargo it surfaces forty lines of pkg-config panic from a transitive
#   dependency, reading like a missing Homebrew package rather than a recipe
#   that was never going to work here.
#
#   The consent helper takes `wayland`, and is a layer-shell overlay surface
#   holding an exclusive keyboard grab — a Wayland construct with no macOS
#   counterpart. The daemon does not spawn it there; it puts the same
#   question up through osascript itself. Whether it would still compile on
#   macOS is untested and moot.
[private]
linux-only-gui:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        echo "This recipe builds a Linux-only component: the COSMIC panel applet" >&2
        echo "(which needs cosmic-panel-config, a crate with no macOS build) or the" >&2
        echo "consent helper (a Wayland layer-shell overlay)." >&2
        echo "" >&2
        echo "The consent dialog is not a separate binary on macOS; the daemon shows" >&2
        echo "it itself through osascript." >&2
        exit 1
    fi

# Build Super Voice.app into target/release: the app (super-voice-gpui, as
# `super-voice-app`), the daemon, the CLI and the menu bar item
# (`super-voice-menu-bar`); the three LaunchAgents that run the daemon, the
# global shortcut and the menu bar item; and an icon rendered from the app's
# SVG. `just install` puts it in /Applications.
#
# Signed as a whole, inside out. The daemon, the CLI and the menu bar item go
# first, each with an identifier of its own, the daemon's and the CLI's
# those `build-daemon` and `build-cli` give them, so macOS goes on
# recognising them for the grants they hold; then the bundle, which signs the
# app and seals everything else. With SUPER_VOICE_SIGN_IDENTITY unset the
# signature is ad hoc: enough to run on this Mac, and nothing more. See
# `codesign-macos`. `package-macos` notarizes it for other Macs.
#
# The shortcut's keys are not part of the bundle: the listener reads them from
# the daemon, and the app's Shortcuts page changes them (default ⌃⌥Space).
#
# Usage: just bundle-macos
bundle-macos:
    #!/usr/bin/env bash
    set -euo pipefail

    if [ "$(uname -s)" != "Darwin" ]; then
        echo "bundle-macos builds a macOS app bundle; run it on a Mac." >&2
        exit 1
    fi

    # One build per binary; the package selection is explained above `run-app`.
    cargo build --release {{ app_select }}
    cargo build --release {{ daemon_select }}
    cargo build --release {{ cli_select }}
    cargo build --release -p {{ menu_bar_name }} --bin {{ menu_bar_name }}

    bundle="{{ macos_bundle_src }}"
    contents="$bundle/Contents"
    rm -rf "$bundle"
    mkdir -p "$contents/MacOS" "$contents/Helpers" "$contents/Resources" \
        "$contents/Library/LaunchAgents"

    version=$(cargo pkgid -p {{ daemon_bin_name }} | sed 's/.*[#@]//')
    sed -e "s|__VERSION__|$version|g" -e "s|__BUILD__|${version%%-*}|g" \
        {{ macos_resources }}/Info.plist > "$contents/Info.plist"

    # Copies, not links: signing rewrites them, and the originals are cargo's.
    # The app is the bundle's executable (Info.plist's CFBundleExecutable).
    cp target/release/{{ app_name }} target/release/{{ daemon_bin_name }} \
        target/release/{{ cli_name }} "$contents/MacOS/"
    # A second CLI for the shortcut agent, which must not run from
    # Contents/MacOS; see super-voice-cli/launchd/.
    cp target/release/{{ cli_name }} "$contents/Helpers/"
    # The menu bar item, in an app of its own in Contents/Helpers, so macOS
    # names it and shows its icon; see indicators/macos-menu-bar/launchd/.
    menu_bar_app="$contents/Helpers/{{ menu_bar_app_name }}"
    mkdir -p "$menu_bar_app/Contents/MacOS" "$menu_bar_app/Contents/Resources"
    sed -e "s|__VERSION__|$version|g" -e "s|__BUILD__|${version%%-*}|g" \
        {{ menu_bar_info_plist }} > "$menu_bar_app/Contents/Info.plist"
    cp target/release/{{ menu_bar_name }} "$menu_bar_app/Contents/MacOS/"
    just macos-icon "$menu_bar_app/Contents/Resources/AppIcon.icns"

    cp {{ launchd_plist_src }} {{ hotkey_plist_src }} {{ menu_bar_plist_src }} \
        "$contents/Library/LaunchAgents/"
    # launchd rejects a malformed plist with a bare "Input/output error", so
    # lint here, where the message can still say what is wrong.
    plutil -lint -s "$contents/Info.plist" "$menu_bar_app/Contents/Info.plist" \
        "$contents"/Library/LaunchAgents/*.plist

    just macos-icon "$contents/Resources/AppIcon.icns"

    identity="${SUPER_VOICE_SIGN_IDENTITY:-}"
    if [ -z "$identity" ]; then
        echo "codesign: SUPER_VOICE_SIGN_IDENTITY unset, signing the bundle ad hoc." >&2
        echo "          macOS drops its Device Control (Accessibility) and Keychain grants on every rebuild." >&2
        echo "          See CONTRIBUTING.md, \"Sign your local builds\"." >&2
        identity="-"
    fi
    # The hardened runtime, which notarizing needs, on every bundle, so a local
    # bundle meets the same limits as a release. Each binary's entitlements
    # list what it needs past them. A timestamp needs a real certificate.
    sign=(codesign --force --sign "$identity" --options runtime)
    if [ "$identity" = "-" ]; then
        sign+=(--timestamp=none)
    else
        sign+=(--timestamp)
    fi
    "${sign[@]}" --identifier {{ macos_sign_prefix }}-daemon \
        --entitlements {{ macos_resources }}/daemon.entitlements \
        "$contents/MacOS/{{ daemon_bin_name }}"
    for cli in "$contents/MacOS/{{ cli_name }}" "$contents/Helpers/{{ cli_name }}"; do
        "${sign[@]}" --identifier {{ macos_sign_prefix }}-cli "$cli"
    done
    # A nested app is signed as a whole, its identifier its bundle ID.
    "${sign[@]}" "$menu_bar_app"
    "${sign[@]}" --entitlements {{ macos_resources }}/app.entitlements "$bundle"
    codesign --verify --strict "$bundle"

    echo "✓ Built $bundle ($version)"

# Package Super Voice.app for a release, as the disk image `out`: build the
# bundle, notarize it and staple the ticket to it, then put it in a disk image
# beside a link to /Applications, and sign, notarize and staple that too. The
# app carries its own ticket, so it opens offline wherever it is copied.
#
# Needs a Developer ID in SUPER_VOICE_SIGN_IDENTITY, and an App Store Connect
# API key to notarize with: NOTARY_API_KEY_PATH (its .p8 file),
# NOTARY_API_KEY_ID and NOTARY_API_ISSUER.
#
# Usage: just package-macos dist/super-voice-aarch64-apple-darwin.dmg
package-macos out:
    #!/usr/bin/env bash
    set -euo pipefail

    for var in SUPER_VOICE_SIGN_IDENTITY NOTARY_API_KEY_PATH NOTARY_API_KEY_ID NOTARY_API_ISSUER; do
        if [ -z "${!var:-}" ]; then
            echo "package-macos: $var is unset. A release is signed with a Developer ID and notarized." >&2
            exit 1
        fi
    done

    just bundle-macos
    bundle="{{ macos_bundle_src }}"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT

    # Submit `$1` and wait for Apple's verdict, usually minutes. A Developer
    # ID's first submissions can take hours. On anything but Accepted, print
    # Apple's log, which names each binary it refused and why.
    notarize() {
        xcrun notarytool submit "$1" --wait --timeout 1h --output-format json \
            --key "$NOTARY_API_KEY_PATH" --key-id "$NOTARY_API_KEY_ID" \
            --issuer "$NOTARY_API_ISSUER" > "$tmp/notary.json" || true
        local status id
        status=$(plutil -extract status raw "$tmp/notary.json" 2>/dev/null || echo unknown)
        if [ "$status" != "Accepted" ]; then
            echo "package-macos: Apple did not notarize $1 (status: $status)." >&2
            cat "$tmp/notary.json" >&2
            if id=$(plutil -extract id raw "$tmp/notary.json" 2>/dev/null); then
                xcrun notarytool log "$id" --key "$NOTARY_API_KEY_PATH" \
                    --key-id "$NOTARY_API_KEY_ID" --issuer "$NOTARY_API_ISSUER" >&2 || true
            fi
            exit 1
        fi
        echo "✓ Notarized $1"
    }

    ditto -c -k --keepParent "$bundle" "$tmp/app.zip"
    notarize "$tmp/app.zip"
    xcrun stapler staple "$bundle"

    mkdir "$tmp/image"
    ditto "$bundle" "$tmp/image/{{ macos_bundle_name }}"
    ln -s /Applications "$tmp/image/Applications"
    mkdir -p "$(dirname "{{ out }}")"
    hdiutil create -quiet -ov -volname "Super Voice" -srcfolder "$tmp/image" \
        -format UDZO "{{ out }}"
    codesign --force --sign "$SUPER_VOICE_SIGN_IDENTITY" --timestamp "{{ out }}"
    notarize "{{ out }}"
    xcrun stapler staple "{{ out }}"

    # What Gatekeeper will say on someone else's Mac.
    spctl --assess --type open --context context:primary-signature -v "{{ out }}"
    spctl --assess --type execute -v "$bundle"
    echo "✓ Packaged {{ out }}"

# Build the installer that installs and updates Super Voice on a Mac, signed
# with the Developer ID in SUPER_VOICE_SIGN_IDENTITY and notarized: the app's
# Update button and install.sh run it. Both download it without quarantine;
# notarizing is for someone who downloads it in a browser, whose Gatekeeper
# looks the ticket up online (a bare binary can't have one stapled).
#
# Needs the same notary key as `package-macos`: NOTARY_API_KEY_PATH,
# NOTARY_API_KEY_ID and NOTARY_API_ISSUER.
#
# Usage: just package-macos-installer super-voice-install-aarch64-apple-darwin
package-macos-installer out:
    #!/usr/bin/env bash
    set -euo pipefail
    for var in SUPER_VOICE_SIGN_IDENTITY NOTARY_API_KEY_PATH NOTARY_API_KEY_ID NOTARY_API_ISSUER; do
        if [ -z "${!var:-}" ]; then
            echo "package-macos-installer: $var is unset. A release is signed with a Developer ID and notarized." >&2
            exit 1
        fi
    done
    cargo build --release --bin super-voice-install
    mkdir -p "$(dirname "{{ out }}")"
    cp target/release/super-voice-install "{{ out }}"
    codesign --force --sign "$SUPER_VOICE_SIGN_IDENTITY" --options runtime --timestamp \
        --identifier org.superlibre.super-voice-install "{{ out }}"
    codesign --verify --strict "{{ out }}"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    ditto -c -k "{{ out }}" "$tmp/installer.zip"
    xcrun notarytool submit "$tmp/installer.zip" --wait --timeout 1h --output-format json \
        --key "$NOTARY_API_KEY_PATH" --key-id "$NOTARY_API_KEY_ID" \
        --issuer "$NOTARY_API_ISSUER" > "$tmp/notary.json" || true
    status=$(plutil -extract status raw "$tmp/notary.json" 2>/dev/null || echo unknown)
    if [ "$status" != "Accepted" ]; then
        echo "package-macos-installer: Apple did not notarize {{ out }} (status: $status)." >&2
        cat "$tmp/notary.json" >&2
        if id=$(plutil -extract id raw "$tmp/notary.json" 2>/dev/null); then
            xcrun notarytool log "$id" --key "$NOTARY_API_KEY_PATH" \
                --key-id "$NOTARY_API_KEY_ID" --issuer "$NOTARY_API_ISSUER" >&2 || true
        fi
        exit 1
    fi
    echo "✓ Packaged and notarized {{ out }}"

# Build the Windows release's programs and gather them in `dist`: the daemon,
# the app, the consent helper and the CLI, as `voice.exe`, the command's own
# name. The installer goes beside it as
# super-voice-install-x86_64-pc-windows-msvc.exe, which install.ps1 and the
# app's Update button run. The release workflows sign them here (not decided
# yet), then run `package-windows`.
[windows]
stage-windows:
    cargo build --release --target x86_64-pc-windows-msvc --bin super-voice-daemon --bin super-voice-cli --bin super-voice-consent --bin super-voice-app --bin super-voice-install
    powershell -NoProfile -Command "$ErrorActionPreference = 'Stop'; $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }; $built = Join-Path $target 'x86_64-pc-windows-msvc\release'; if (Test-Path dist) { Remove-Item -Recurse -Force dist }; New-Item -ItemType Directory dist | Out-Null; foreach ($name in 'super-voice-daemon', 'super-voice-consent', 'super-voice-app') { Copy-Item (Join-Path $built ($name + '.exe')) dist }; Copy-Item (Join-Path $built 'super-voice-cli.exe') dist\voice.exe; Copy-Item (Join-Path $built 'super-voice-install.exe') super-voice-install-x86_64-pc-windows-msvc.exe"

# Pack `dist` into the Windows release's tarball,
# super-voice-x86_64-pc-windows-msvc<suffix>.tar.gz, with Windows' own tar.
# Usage: just package-windows -beta
[windows]
package-windows suffix='':
    %SystemRoot%\System32\tar.exe -czf super-voice-x86_64-pc-windows-msvc{{ suffix }}.tar.gz -C dist .

# Put the macOS app icon at `out`. The .icns is prebuilt and checked in:
# brand/icon/macos/tools/build.py makes it from the master SVG, already on
# Apple's 1024 grid, with simplified art at 16 and 32 px. AppKit's own SVG
# reader can't draw the icon's filters, so rendering it here would differ.
# See .claude/skills/super-voice-icon/reference/macos.md.
[private]
macos-icon out:
    cp brand/icon/macos/AppIcon.icns "{{ out }}"

# Re-sign a freshly built binary with a stable local code-signing identity.
#
# macOS ties TCC grants (Accessibility, Microphone) and Keychain ACLs to a
# binary's *designated requirement*. For the ad-hoc signature the Rust linker
# applies by default, that requirement is the content hash — so every rebuild
# is, to macOS, a different program than the one you granted. The symptom is
# confusing rather than obvious: the Accessibility pane keeps listing the
# binary with its switch on while the check keeps failing, the Keychain
# re-prompts however many times you click Always Allow, and the daemon's own
# `exe_changed` session revocation fires on every build.
#
# Signing with a stable certificate makes the requirement "this identifier,
# signed by this leaf certificate", which does not move when the bytes do.
#
# Opt in by exporting the name of a code-signing certificate in your keychain:
#
#   export SUPER_VOICE_SIGN_IDENTITY="Super Voice Dev"
#
# Create that certificate once — Keychain Access -> Certificate Assistant ->
# Create a Certificate, any name, type "Code Signing", self-signed is fine.
# `security find-identity -v -p codesigning` lists what you have.
#
# This is a development-loop fix and nothing more: a self-signed certificate
# is meaningless to Gatekeeper and to anyone else's machine. Shipping needs a
# Developer ID and notarization, which this deliberately does not stand in for.
#
# Unset, or off macOS, it is a no-op — Linux and CI never see it.
[private]
codesign-macos bin identifier:
    #!/usr/bin/env bash
    set -euo pipefail

    [ "$(uname -s)" = "Darwin" ] || exit 0

    # Say so rather than doing nothing quietly. An unset identity is a fine
    # choice, but silence here is indistinguishable from signing that worked,
    # and the symptom only shows up later as a permission that stopped
    # applying — by which point nobody suspects the build.
    identity="${SUPER_VOICE_SIGN_IDENTITY:-}"
    if [ -z "$identity" ]; then
        echo "codesign: SUPER_VOICE_SIGN_IDENTITY unset, leaving {{ bin }} ad-hoc." >&2
        echo "          macOS drops its Device Control (Accessibility) and Keychain grants on every rebuild." >&2
        echo "          See CONTRIBUTING.md, \"Sign your local builds\"." >&2
        exit 0
    fi

    if [ ! -f "{{ bin }}" ]; then
        echo "codesign: {{ bin }} is missing; nothing to sign" >&2
        exit 0
    fi

    # --force replaces the linker's ad-hoc signature instead of refusing
    # because one is already there.
    if ! codesign --force --sign "$identity" --identifier "{{ identifier }}" "{{ bin }}"; then
        echo "" >&2
        echo "codesign: could not sign {{ bin }} as '$identity'." >&2
        echo "SUPER_VOICE_SIGN_IDENTITY must name a code-signing certificate you hold:" >&2
        echo "  security find-identity -v -p codesigning" >&2
        exit 1
    fi

# `-p` is load-bearing on macOS, and left off on Linux.
#
# A bare `cargo build --bin X` resolves features across every default member,
# so Cargo builds ONE libcosmic unit carrying the union of every member's
# features. The COSMIC applet asks
# for `applet`, so that union always contains it — and `applet` reaches
# cosmic-panel-config -> smithay-client-toolkit -> xkbcommon via pkg-config,
# which has no macOS build. The daemon and the CLI then fail to build on macOS
# even though their own feature lists are clean. `-p` narrows the selection to
# one package, so only that package's features are resolved.
#
# This is also why `just run-daemon` used to fail here: it built the consent
# helper and the daemon in one invocation, and the app's `applet` came along
# for the ride.
#
# On Linux that union is what ships: the release workflow builds every binary
# in one invocation. Narrowing it there changes the binary, not just the
# build. The daemon built with `-p` gets zbus without its tokio executor and
# a different Wayland client backend. So Linux keeps `--bin` alone, and a
# binary built here is the one that ships.
app_select := if os() == "macos" { "-p super-voice-gpui --bin " + app_name } else { "--bin " + app_name }
daemon_select := if os() == "macos" { "-p " + daemon_bin_name + " --bin " + daemon_bin_name } else { "--bin " + daemon_bin_name }
cli_select := if os() == "macos" { "-p " + cli_name + " --bin " + cli_name } else { "--bin " + cli_name }

# Run the app for testing purposes
run-app *args:
    #!/usr/bin/env bash
    set -euo pipefail

    # The app's own lines down to debug, and none of the toolkit's. A RUST_LOG
    # of your own wins, e.g. `RUST_LOG=super_voice_app=trace just run-app`.
    exec env RUST_BACKTRACE=full \
        RUST_LOG="${RUST_LOG:-super_voice_app=debug,super_voice_app_core=debug,super_voice_shared=debug}" \
        cargo run {{ app_select }} {{ args }}

# Run the macOS menu bar item for testing purposes, as a bare binary. Quit
# the installed one first (`launchctl bootout gui/$(id -u)/{{ launchd_label }}.menu-bar`),
# or two items show.
run-menu-bar *args:
    #!/usr/bin/env bash
    set -euo pipefail
    exec env RUST_BACKTRACE=full \
        RUST_LOG="${RUST_LOG:-super_voice_menu_bar=debug,super_voice_app_core=debug,super_voice_shared=debug}" \
        cargo run -p {{ menu_bar_name }} --bin {{ menu_bar_name }} {{ args }}

# Run the app with hot reload, for working on it. On every save `dx` (the
# Dioxus CLI) compiles what changed and patches it into the running app, which
# draws again: a view's code, its layout, its words. A change it cannot patch
# (a struct's fields, `main`, what runs once at start) is rebuilt and the app
# restarted. Theme edits in super-voice-gpui/themes/ apply at once too.
#
# Needs `dx` 0.7.10, the version of the subsecond crate the app links (see
# super-voice-gpui/Cargo.toml): `cargo binstall dioxus-cli@0.7.10`, or the
# release's prebuilt binary; DX=/path/to/dx to use one off the PATH. It
# builds into its own profile (target/*/desktop-dev, around 10 GB), apart
# from `just run-app`'s.
#
# Usage: just app-watch [dx serve flags]
app-watch *args:
    #!/usr/bin/env bash
    set -euo pipefail
    dx="${DX:-dx}"
    want=0.7.10
    if ! command -v "$dx" >/dev/null 2>&1 || ! "$dx" --version | grep -q "^dioxus $want "; then
        echo "app-watch needs the Dioxus CLI, dx $want (the app links subsecond $want)." >&2
        echo "  cargo binstall dioxus-cli@$want" >&2
        echo "  or https://github.com/DioxusLabs/dioxus/releases/tag/v$want" >&2
        echo "Then run this again, or point DX at it." >&2
        exit 1
    fi
    export SUPER_VOICE_THEMES_DIR="{{ justfile_directory() }}/super-voice-gpui/themes"
    export RUST_LOG="${RUST_LOG:-super_voice_app=debug,super_voice_app_core=debug,super_voice_shared=debug}"
    exec "$dx" serve --hot-patch -p super-voice-gpui --bin {{ app_name }} --features hotpatch {{ args }}

# Draw the app's window off screen into `out`, a PNG: no display, no window
# on the desktop, through GPUI's headless renderer (wgpu on Linux, Metal on
# macOS). `page` is one of the sidebar's pages (stt-models, notes, contexts,
# stt-behavior, tts-models, clips, voices, tts-behavior, library, shortcuts,
# assistants, settings, updates, about); `mode` is light or dark; `width` is
# the window's width in px (1200 by default, 360 at least: 720 shows the rail
# of icons, 420 the drawer), its height 760.
#
# `scenes`, comma-separated, pick a state to draw. The shell's: `palette`
# (Ctrl+K open), `drawer` (the pages' drawer, under 600 px), `short` (a
# window 520 px high), `refused` and
# `stopped` (the Connection page, as access refused or the daemon not
# running). A page adds its own.
#
# The daemon is never asked: what the window shows is made up. The shell's
# (the daemon connected, each feature's readiness, the GPU) is in
# super-voice-gpui/src/shot.rs. A page adds its own in its `PageView::pretend`
# (super-voice-gpui/src/pages/mod.rs), which every shot calls with the scenes:
# it fills the page's core state with made-up values (real backend and model
# names), and draws a scene of its own when it is named, e.g.
#
#     #[cfg(feature = "screenshot")]
#     fn pretend(&mut self, scenes: &[&str], _: &mut Window, _: &mut Context<Self>) {
#         self.state.notes = made_up_notes();
#         self.dictating = scenes.contains(&"dictating");
#     }
#
# Usage: just app-shot <out.png> [page] [light|dark] [width] [scenes]
#   just app-shot /tmp/notes.png notes dark 420 dictating,drawer
app-shot out page="stt-models" mode="light" width="1200" scenes="":
    #!/usr/bin/env bash
    set -euo pipefail
    out="{{ out }}"
    case "$out" in
        /*) ;;
        *) out="{{ invocation_directory() }}/$out" ;;
    esac
    # The app with its `screenshot` feature, which `just run-app` leaves out.
    # Cargo reports where it put it, which follows `CARGO_TARGET_DIR`.
    exe=$(cargo build -p super-voice-gpui --features screenshot --bin {{ app_name }} \
        --message-format=json-render-diagnostics \
        | sed -n 's|.*"executable":"\([^"]*/{{ app_name }}\)".*|\1|p')
    # The shot runs cut off from everything real: a socket where no daemon
    # listens and empty folders of its own. A page's made-up state can still
    # send an input that would reach the daemon (a key press that starts a
    # recording); here it fails instead of reaching yours, and nothing it
    # writes lands among your notes, clips or keys.
    iso=$(mktemp -d)
    trap 'rm -rf "$iso"' EXIT
    SUPER_VOICE_HTTP_SOCKET="$iso/no-daemon.sock" \
        XDG_DATA_HOME="$iso/data" XDG_CONFIG_HOME="$iso/config" \
        XDG_STATE_HOME="$iso/state" XDG_CACHE_HOME="$iso/cache" \
        "$exe" --shot "$out" "{{ page }}" "{{ mode }}" "{{ width }}" "{{ scenes }}"

# Run the daemon for testing purposes.
#
# On Linux this also builds super-voice-consent into the same target dir, since
# the daemon only looks for the consent helper alongside its own binary
# (auth_request popups fail without it).
#
# On macOS there is no helper to build: the daemon puts the consent question
# up itself through osascript. Building it anyway would not merely be wasted
# work — super-voice-consent is a libcosmic application, and libcosmic's
# Wayland stack does not compile on macOS, so the build fails before the
# daemon is reached.
#
# Usage: just run-daemon [cargo flags, e.g. --release]
run-daemon *args:
    #!/usr/bin/env bash
    set -euo pipefail

    # Cargo reports where it put the daemon, which follows `--release`,
    # `--profile` and `CARGO_TARGET_DIR`.
    if [ "$(uname -s)" = "Darwin" ]; then
        exe=$(cargo build -p {{ daemon_bin_name }} --bin {{ daemon_bin_name }} {{ args }} --message-format=json-render-diagnostics \
            | sed -n 's|.*"executable":"\([^"]*/{{ daemon_bin_name }}\)".*|\1|p')
        just codesign-macos "$exe" {{ macos_sign_prefix }}-daemon
    else
        exe=$(cargo build --bin {{ consent_name }} --bin {{ daemon_bin_name }} {{ args }} --message-format=json-render-diagnostics \
            | sed -n 's|.*"executable":"\([^"]*/{{ daemon_bin_name }}\)".*|\1|p')
    fi

    # Run the built binary directly instead of via `cargo run`, because
    # signing has to be the last thing that touches it. Cargo keeps the real
    # artifact in target/debug/deps/ and hardlinks it to target/debug/<bin>;
    # `codesign` replaces the file rather than editing in place, which breaks
    # that link, so the next cargo invocation re-uplifts from deps/ and the
    # signature is gone. `cargo run` would do exactly that, one line after we
    # signed — the binary reverts to ad-hoc, with its mtime rolled back to
    # the deps artifact's, and macOS quietly drops every grant again.

    # Super Voice's and the engine's lines down to debug, everything else as
    # the installed service logs it: info, with zbus's connection steps
    # quiet. A RUST_LOG of your own wins.
    exec env RUST_BACKTRACE=full \
        RUST_LOG="${RUST_LOG:-info,zbus=warn,tracing::span=warn,super_voice_daemon=debug,super_voice_shared=debug,super_engine_daemon=debug}" \
        "$exe"

# Run the CLI for testing purposes (talks to the running daemon over the HTTP socket)
# Usage: just run-cli [ping|status|record|stop|logout] [args]
run-cli *args:
    #!/usr/bin/env bash
    set -euo pipefail

    # Cargo reports where it put the binary, which follows `CARGO_TARGET_DIR`.
    exe=$(cargo build {{ cli_select }} --message-format=json-render-diagnostics \
        | sed -n 's|.*"executable":"\([^"]*/{{ cli_name }}\)".*|\1|p')
    just codesign-macos "$exe" {{ macos_sign_prefix }}-cli

    # Run the built binary directly instead of via `cargo run`, because
    # signing has to be the last thing that touches it. Cargo keeps the real
    # artifact in target/debug/deps/ and hardlinks it to target/debug/<bin>;
    # `codesign` replaces the file rather than editing in place, which breaks
    # that link, so the next cargo invocation re-uplifts from deps/ and the
    # signature is gone. `cargo run` would do exactly that, one line after we
    # signed — the binary reverts to ad-hoc, with its mtime rolled back to
    # the deps artifact's, and macOS quietly drops every grant again.

    exec env RUST_BACKTRACE=full \
        RUST_LOG="${RUST_LOG:-info,zbus=warn,tracing::span=warn,super_voice_cli=debug,super_voice_shared=debug}" \
        "$exe" {{ args }}

# Run the consent dialog on its own, without the daemon. The dialog is
# env-driven rather than argument-driven, so this fills in a plausible request;
# pass scope names to change which permission bullets render. The decision
# (allow / deny / dismissed) goes to stdout, same as the daemon would read.
#
# Heads up: the dialog is an overlay layer surface with an exclusive keyboard
# grab, so it holds the keyboard until you click Allow or Deny — the mouse
# still works. For a hands-free run, set SUPER_VOICE_AUTH_AUTO_APPROVE_AFTER_MS and it
# approves itself after that many milliseconds. That env var is debug-only; a
# release build can never self-approve.
#
# For the automated version of this, see `just test-gui`.
#
# Usage: just run-consent [scope...]
#   just run-consent
#   just run-consent transcribe settings secrets
#   SUPER_VOICE_AUTH_AUTO_APPROVE_AFTER_MS=4000 just run-consent
[doc("Run the consent dialog standalone. Usage: just run-consent [scope...]")]
run-consent *scopes: linux-only-gui
    #!/usr/bin/env bash
    set -euo pipefail

    scopes="{{ scopes }}"
    # A spread of scopes so the dialog renders a representative bullet list.
    [ -n "$scopes" ] || scopes="transcribe status settings"

    echo "Scopes: $scopes"
    # Quiet RUST_LOG: the default pulls in thousands of wgpu/zbus/wayland lines
    # at startup and buries the dialog's own output.
    env RUST_BACKTRACE=full \
        RUST_LOG="${RUST_LOG:-super_voice_consent=debug,super_voice_shared=debug}" \
        SUPER_VOICE_AUTH_APP_NAME="Test App" \
        SUPER_VOICE_AUTH_SCOPES="$scopes" \
        SUPER_VOICE_AUTH_EXE_PATH="/usr/bin/test-app" \
        cargo run --bin {{ consent_name }}

# Run security audit to check for vulnerabilities
audit:
    cargo audit

# Build only the app. The package selection is explained above `run-app`.
build-app *args:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release {{ app_select }} {{ args }}

# Build only the daemon.
#
# The signing step is last on purpose: any later cargo invocation re-uplifts
# the binary from target/*/deps/ and drops the signature. See `run-daemon`.
build-daemon *args:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release {{ daemon_select }} {{ args }}
    just codesign-macos target/release/{{ daemon_bin_name }} {{ macos_sign_prefix }}-daemon

# Build only the CLI
build-cli *args:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release {{ cli_select }} {{ args }}
    just codesign-macos target/release/{{ cli_name }} {{ macos_sign_prefix }}-cli

# Build only the installer/self-updater
build-install:
    cargo build --release --bin super-voice-install

# Build only the consent helper (co-located with the daemon binary)
build-consent: linux-only-gui
    cargo build --release --bin {{ consent_name }}

# Build the generic mock WASM backend fixture (wasm32-wasip2) that
# tests/wasm_mock.rs loads to exercise the daemon's WasmBackend orchestration.
# Requires: rustup target add wasm32-wasip2
build-mock-wasm-backend:
    cargo build --manifest-path super-voice-daemon/tests/fixtures/mock-wasm-backend/Cargo.toml --target wasm32-wasip2 --release
    cargo build --manifest-path super-voice-daemon/tests/fixtures/mock-wasm-tts-backend/Cargo.toml --target wasm32-wasip2 --release

# Build the generic mock REALTIME WASM backend fixture (wasm32-wasip2) that
# tests/wasm_mock_realtime.rs loads to exercise the daemon's realtime
# orchestration (ws-server.handle). Requires: rustup target add wasm32-wasip2
build-mock-wasm-realtime-backend:
    cargo build --manifest-path super-voice-daemon/tests/fixtures/mock-wasm-realtime-backend/Cargo.toml --target wasm32-wasip2 --release
    cargo build --manifest-path super-voice-daemon/tests/fixtures/mock-wasm-realtime-tts-backend/Cargo.toml --target wasm32-wasip2 --release

# Copy the canonical WIT (realtime.wit + deps) into every backend that bundles it.
sync-wit:
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob # no in-tree backend bundles WIT after the relocations
    for dir in backends/*/wit; do
        cp docs/protocol/wit/realtime.wit "$dir/realtime.wit"
        rm -rf "$dir/deps"
        mkdir -p "$dir/deps"
        cp docs/protocol/wit/deps/*.wit "$dir/deps/"
        echo "synced $dir (realtime.wit + deps)"
    done

# CI check: every bundled WIT (realtime.wit + deps) must match the canonical.
check-wit-sync:
    #!/usr/bin/env bash
    set -euo pipefail
    fail=0
    shopt -s nullglob # no in-tree backend bundles WIT after the relocations
    for dir in backends/*/wit; do
        if ! diff -q "$dir/realtime.wit" docs/protocol/wit/realtime.wit >/dev/null; then
            echo "WIT drift: $dir/realtime.wit" >&2; fail=1
        fi
        if ! diff -rq "$dir/deps" docs/protocol/wit/deps >/dev/null 2>&1; then
            echo "WIT deps drift: $dir/deps" >&2; fail=1
        fi
    done
    [ "$fail" -eq 0 ]

# Regenerate the JSON Schemas for backend.toml and registry.toml from the
# canonical Rust types in super-voice-registry-types. CI fails when the
# committed schemas are stale, so run this after changing those types.
gen-schemas:
    cargo run -p super-voice-registry-types --features schema --bin gen_schemas

# Write docs/protocol/openapi.json from the daemon's live /v1 router. The file
# is not committed: CI generates it the same way on every push and publishes
# it, so it cannot fall behind the protocol. Run this to read it locally
# (`just openapi-serve` does so for you). Starts no daemon and reads no
# secrets file — the document is built from the route registrations themselves.
openapi:
    cargo run -q -p super-voice-daemon --bin gen_openapi

# Browse the protocol spec locally. Regenerates it first so what you read is
# what the router currently serves, then serves docs/protocol/ over HTTP —
# the pages fetch openapi.json, which a file:// origin would block.
#
# Two renderings of the same document, so neither taste has to win:
#   --swagger  (default) the familiar Swagger UI, richer per-response examples
#   --scalar   prose beside examples, reads better with long descriptions
# Either page links to the other, so the choice is not final.
#
# The Swagger view offers "Try it out", which reaches a running daemon over its
# TCP listener — a browser cannot dial the Unix socket. Nothing to configure:
# the listener is on by default and admits any origin.
#
# The port is chosen by the OS unless you name one, so this never collides with
# whatever else is already listening. The server binds before announcing, so the
# URL it prints is always the one actually being served. One consequence worth
# knowing: a token is bound to the origin that asked for it, and a new port is a
# new origin, so each run asks for consent again.
#
# Usage: just openapi-serve [--scalar|--swagger] [port]
openapi-serve *args:
    #!/usr/bin/env bash
    set -euo pipefail
    page=openapi.html
    port=0  # 0 asks the OS for any free port
    # Flag and port in either order, both optional.
    argv=({{ args }})
    for arg in ${argv[@]+"${argv[@]}"}; do
        case "$arg" in
            --swagger)   page=openapi.html ;;
            --scalar)    page=scalar.html ;;
            *[!0-9]*|'') echo "openapi-serve: unrecognized argument '$arg'" >&2
                         echo "usage: just openapi-serve [--scalar|--swagger] [port]" >&2
                         exit 2 ;;
            *)           port="$arg" ;;
        esac
    done
    just openapi
    exec python3 - "$port" "$page" <<'PYEOF'
    import functools
    import http.server
    import socketserver
    import sys
    import threading
    import webbrowser

    port, page = int(sys.argv[1]), sys.argv[2]

    class Server(socketserver.TCPServer):
        # Rebind straight after a previous run rather than waiting out TIME_WAIT.
        allow_reuse_address = True

    handler = functools.partial(
        http.server.SimpleHTTPRequestHandler, directory="docs/protocol"
    )
    try:
        httpd = Server(("127.0.0.1", port), handler)
    except OSError as e:
        # Only reachable for a port named on the command line; port 0 cannot
        # collide.
        sys.exit(f"openapi-serve: cannot bind port {port}: {e}\n"
                 f"Omit the port and one will be chosen for you.")

    with httpd:
        url = f"http://localhost:{httpd.server_address[1]}/{page}"
        print(f"Serving the daemon protocol at {url}  (ctrl-c to stop)", flush=True)
        # Open once the socket is listening, so the first request cannot race
        # the bind. Silent when there is no browser to open (headless, SSH).
        threading.Thread(target=webbrowser.open, args=(url,), daemon=True).start()
        try:
            httpd.serve_forever()
        except KeyboardInterrupt:
            print()
    PYEOF

# Install the app (system installation under /usr/local; on macOS, the whole
# app bundle — see `install-macos`)
install-app:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just install-macos
    fi
    # Ask for sudo up front and keep the timestamp alive in the
    # background: the build can outlast sudo's credential cache, and a
    # password prompt buried in build output is easy to miss.
    sudo -v
    ( while sudo -n -v 2>/dev/null; do sleep 60; done ) &
    sudo_keepalive=$!
    trap 'kill "$sudo_keepalive" 2>/dev/null' EXIT

    # Build the app first
    echo "Building app..."
    if ! just build-app; then
        echo "❌ App build failed or was interrupted"
        exit 1
    fi

    # Check if binary exists
    if [ ! -f "{{ app_src }}" ]; then
        echo "❌ App binary not found at {{ app_src }}"
        exit 1
    fi

    echo "Installing {{ app_name }} to {{ app_dst }}"
    sudo mkdir -p {{ bin_dir }}
    sudo install -m755 "{{ app_src }}" "{{ app_dst }}"
    sudo install -Dm0644 "{{ app_desktop_file_src }}" "{{ app_desktop_file_dst }}"
    sudo install -Dm0644 "{{ app_icon_src }}" "{{ app_icon_dst }}"
    for size in {{ app_icon_sizes }}; do
        icon="${size}x${size}/apps/{{ app_name }}.png"
        sudo install -Dm0644 "{{ app_icon_theme_src }}/$icon" "{{ icon_theme_dir }}/$icon"
    done
    symbolic="symbolic/apps/{{ app_name }}-symbolic.svg"
    sudo install -Dm0644 "{{ app_icon_theme_src }}/$symbolic" "{{ icon_theme_dir }}/$symbolic"
    for app in {{ old_apps }}; do
        sudo rm -f "{{ bin_dir }}/$app" "{{ desktop_dir }}/$app.desktop" "{{ icons_dir }}/$app.svg"
    done

    # Update desktop database
    if command -v update-desktop-database &> /dev/null; then
        sudo update-desktop-database {{ desktop_dir }} 2>/dev/null || true
    fi

    # Update icon cache
    if command -v gtk-update-icon-cache &> /dev/null; then
        sudo gtk-update-icon-cache -f -t {{ icon_theme_dir }} 2>/dev/null || true
    fi

    # Nudge COSMIC's launcher caches (app grid + search backend) so the
    # entry appears without a relogin; both respawn on demand and rescan.
    pkill -f '^cosmic-app-library$' 2>/dev/null || true
    pkill -f '^cosmic-launcher$' 2>/dev/null || true
    pkill -f '^pop-launcher( |$)' 2>/dev/null || true

    echo "✓ App installed: {{ app_dst }}"

# Build the shared COSMIC applet from its checkout and install it under
# /usr/local, with that repo's own `just install`, then remove the applets of
# Super STT and Super TTS it replaces. The release installer installs the applet's newest
# release instead.
install-applet: linux-only-gui
    #!/usr/bin/env bash
    set -euo pipefail
    dir='{{ shared_applet_dir }}'
    if [ ! -f "$dir/justfile" ]; then
        echo "No super-cosmic-applet checkout at $dir." >&2
        echo "Clone https://github.com/super-libre/super-cosmic-applet there, or set SHARED_APPLET_DIR to one." >&2
        exit 1
    fi

    # Ask for sudo up front and keep the timestamp alive in the
    # background: the build can outlast sudo's credential cache, and a
    # password prompt buried in build output is easy to miss.
    sudo -v
    ( while sudo -n -v 2>/dev/null; do sleep 60; done ) &
    sudo_keepalive=$!
    trap 'kill "$sudo_keepalive" 2>/dev/null' EXIT

    echo "Building and installing the COSMIC applet from $dir..."
    just --justfile "$dir/justfile" --working-directory "$dir" install

    # The shared applet replaces Super STT's and Super TTS's own.
    for applet in {{ old_applets }}; do
        sudo rm -f "{{ bin_dir }}/$applet" "{{ icons_dir }}/$applet.svg"
        for side in full left right; do
            sudo rm -f "{{ desktop_dir }}/$applet-$side.desktop"
        done
    done

    # Refresh the desktop/icon caches so the panel picks up the new applet
    # entries without a relogin (mirrors install-app).
    if command -v update-desktop-database &> /dev/null; then
        sudo update-desktop-database {{ desktop_dir }} 2>/dev/null || true
    fi

    if command -v gtk-update-icon-cache &> /dev/null; then
        sudo gtk-update-icon-cache -f -t {{ icon_theme_dir }} 2>/dev/null || true
    fi

    # Nudge COSMIC's launcher caches (app grid + search backend) so the
    # entries appear without a relogin; both respawn on demand and rescan.
    pkill -f '^cosmic-app-library$' 2>/dev/null || true
    pkill -f '^cosmic-launcher$' 2>/dev/null || true
    pkill -f '^pop-launcher( |$)' 2>/dev/null || true

    echo "✓ COSMIC applet installed: {{ bin_dir }}/{{ shared_applet }}"
    echo "Add it to a panel in COSMIC Settings > Desktop > Panel > Configure panel applets:"
    echo "  Super Applet (Full), (Left Side) or (Right Side)."


# Install Super Voice on macOS: the app bundle into /Applications, its
# LaunchAgents registered with launchd, and `stt` on the PATH. Called by
# `just install`, `install-daemon` and `install-app` on Darwin, since the
# bundle carries all three.
#
# Usage: just install-macos
install-macos:
    #!/usr/bin/env bash
    set -euo pipefail

    # Ask for sudo up front and keep the timestamp alive in the background:
    # the build can outlast sudo's credential cache, and a password prompt
    # buried in build output is easy to miss. Only {{ bin_dir }} needs it —
    # /Applications is writable by an administrator, and the agents are
    # per-user.
    sudo -v
    ( while sudo -n -v 2>/dev/null; do sleep 60; done ) &
    sudo_keepalive=$!
    trap 'kill "$sudo_keepalive" 2>/dev/null' EXIT

    just bundle-macos

    # The install itself is install.sh's, which installs a released bundle the
    # same way: see its macOS section.
    INSTALL_SH_SOURCE_ONLY=1 source install.sh
    install_macos_app "{{ macos_bundle_src }}"
    echo "      or: just logs-daemon"

# Install the daemon (system installation under /usr/local; runs as a
# systemd --user service on Linux. On macOS it is a LaunchAgent inside the
# app bundle, so this installs the bundle.)
# Usage: just install-daemon
install-daemon:
    #!/usr/bin/env bash
    # The two platforms share the binaries and nothing else: different
    # service manager, different unit format, different set of components
    # (the libcosmic consent helper and the COSMIC shortcut have no macOS
    # equivalent), and on macOS the daemon ships inside the app bundle.
    # Dispatching beats threading `uname` checks through a recipe this long.
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just install-macos
    fi
    # Ask for sudo up front and keep the timestamp alive in the
    # background: the builds (daemon, consent, CLI) can outlast sudo's
    # credential cache, and a password prompt buried in build output is
    # easy to miss.
    sudo -v
    ( while sudo -n -v 2>/dev/null; do sleep 60; done ) &
    sudo_keepalive=$!
    trap 'kill "$sudo_keepalive" 2>/dev/null' EXIT

    # Build the daemon first
    echo "Building daemon..."

    if ! just build-daemon; then
        echo "❌ Daemon build failed or was interrupted"
        exit 1
    fi

    # Check if binary exists
    if [ ! -f "{{ daemon_src }}" ]; then
        echo "❌ Daemon binary not found at {{ daemon_src }}"
        exit 1
    fi

    echo "Installing the Super Voice daemon as a user service..."

    # Retire Super STT's and Super TTS's installs, which Super Voice replaces:
    # their daemons must not run beside this one. Stopped and disabled while
    # their unit files are still there to disable, then removed.
    for unit in super-stt.service super-tts.service; do
        systemctl --user disable --now "$unit" 2>/dev/null || true
        sudo rm -f "{{ systemd_unit_dir }}/$unit"
        rm -f "$HOME/.config/systemd/user/$unit"
    done
    for old in super-stt super-stt-daemon super-stt-cli super-stt-consent super-stt-install stt \
               super-tts-daemon super-tts-cli super-tts-consent super-tts-install tts; do
        sudo rm -f "{{ bin_dir }}/$old"
    done

    # Install binary
    echo "Installing daemon binary to {{ daemon_dst }}"
    sudo mkdir -p {{ bin_dir }}
    sudo install -m755 {{ daemon_src }} {{ daemon_dst }}

    # Build + install the consent helper alongside the daemon. The
    # daemon's `locate_consent_helper` only looks for it next to its
    # own binary (no PATH fallback, for security), so without this
    # step every /auth/request fails with `popup_failed`.
    echo "Building consent helper..."
    if ! just build-consent; then
        echo "❌ Consent helper build failed"
        exit 1
    fi
    if [ ! -f "{{ consent_src }}" ]; then
        echo "❌ Consent helper binary not found at {{ consent_src }}"
        exit 1
    fi
    echo "Installing consent helper to {{ consent_dst }}"
    sudo install -m755 {{ consent_src }} {{ consent_dst }}

    # Install the CLI alongside the daemon. The `voice` wrapper created below
    # execs the CLI (client commands like `record`/`stop` live there, not in
    # the daemon binary), so the wrapper is broken without it.
    if ! just install-cli; then
        echo "❌ CLI installation failed"
        exit 1
    fi

    # Create user directories
    echo "Creating user directories..."
    mkdir -p {{ run_dir }}
    mkdir -p {{ log_dir }}

    # Install the unit root-owned. Its bare ExecStart name resolves via
    # systemd's fixed search path, which covers {{ bin_dir }}.
    #
    # Installed verbatim, and it must stay that way: the daemon takes no
    # configuration on its command line (the model, its device, and the audio
    # theme are all config / `POST /v1` state), so a flag appended to
    # ExecStart is rejected by clap before the listener binds and the unit
    # crash-loops under Restart=always. `every_shipped_execstart_parses`
    # (super-voice-daemon/src/cli_tests.rs) fails if one is reintroduced here.
    echo "Installing systemd user unit..."
    sudo install -Dm0644 super-voice-daemon/systemd/{{ service_file }} {{ service_dst }}

    # A unit left in ~/.config/systemd/user by an older install takes
    # precedence over the packaged one — remove it or systemd keeps
    # launching the stale ~/.local/bin binary.
    rm -f "$HOME/.config/systemd/user/{{ service_file }}"

    # Create the `voice` convenience wrapper (for keyboard shortcuts like
    # `voice record --write`). Note: we deliberately do NOT use `sg stt
    # -c "..."` here. Changing the GID of the daemon (or its CLI
    # peers) breaks `/proc/<pid>/exe` readlinks across the daemon ↔
    # client boundary — the kernel's `__ptrace_may_access` check
    # requires *both* matching UID and matching GID, and clients run
    # with the user's primary GID. The `stt` group is no longer
    # required for socket ACLs in the user-mode systemd unit; the
    # socket file is owned `user:user-primary-group` with 0660, so the
    # owner (same user) can access regardless of group membership.
    echo "Creating wrapper script at {{ wrapper_dst }}"
    wrapper_tmp=$(mktemp)
    echo '#!/bin/bash' > "$wrapper_tmp"
    echo '# Super Voice convenience wrapper — invokes super-voice-cli directly.' >> "$wrapper_tmp"
    echo '# Used by keyboard shortcuts (e.g. Super+Space → "voice record --write").' >> "$wrapper_tmp"
    echo '' >> "$wrapper_tmp"
    echo 'exec {{ cli_dst }} "$@"' >> "$wrapper_tmp"
    sudo install -m755 "$wrapper_tmp" {{ wrapper_dst }}
    rm -f "$wrapper_tmp"

    echo "✓ Super Voice installed to {{ daemon_dst }}"
    echo "✓ Wrapper script created at {{ wrapper_dst }}"
    echo ""
    echo "🚀 Ready to use!"
    echo "-- voice record --write         # Record, transcribe, and type result"
    echo "-- voice speak --read           # Speak the selected or copied text"
    echo ""
    echo "Add keyboard shortcuts from the Shortcuts page in the Super Voice app."

    # Reload user systemd and enable service
    echo "Reloading user systemd..."
    systemctl --user daemon-reload

    echo "✓ Daemon installed successfully as user service!"
    echo ""
    # A daemon run outside systemd (`just run-daemon`, say) holds the socket,
    # and the service refuses to start beside it. Say so, and leave the start
    # until it has exited, rather than leave a failed unit to explain itself.
    service_pid=$(systemctl --user show -p MainPID --value {{ service_name }} 2>/dev/null || echo 0)
    stray=""
    for pid in $(pgrep -f '^([^ ]*/)?{{ daemon_bin_name }}( |$)'); do
        if [ "$pid" != "$service_pid" ]; then
            stray="$stray $pid"
        fi
    done
    if [ -n "$stray" ]; then
        echo "⚠️  A Super Voice daemon is running outside systemd (pid$stray), from 'just run-daemon' perhaps."
        echo "   It holds the socket, so {{ service_name }} cannot start beside it. Stop it, then run:"
        echo "   systemctl --user restart {{ service_name }}"
    else
        # `restart`, not `start`: start is a no-op on an already-running
        # unit, which would leave a freshly installed binary unused (the old
        # process keeps running from the deleted inode).
        systemctl --user restart {{ service_name }}
    fi
    systemctl --user enable {{ service_name }}

# Install the daemon, the app and the CLI
#
# On macOS all three are one app bundle; see `install-macos`.
#
# Usage: just install
install:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just install-macos
    fi

    if ! just install-daemon; then
        echo "❌ Daemon installation failed"
        exit 1
    fi

    if ! just install-app; then
        echo "❌ App installation failed"
        exit 1
    fi

# Install everything (daemon, app, and COSMIC applet)
# Usage: just install-all
install-all:
    #!/usr/bin/env bash
    if ! just install; then
        echo "❌ Core installation failed"
        exit 1
    fi

    if ! just install-applet; then
        echo "❌ COSMIC applet installation failed"
        exit 1
    fi

    echo ""
    echo "🎉 Super Voice installation finished!"
    echo ""
    echo "⚙️  Quick Setup Tips:"
    echo "-- Add keyboard shortcuts from the Shortcuts page in the Super Voice app"

# Uninstall the app
uninstall-app:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just uninstall-macos
    fi
    echo "Uninstalling the apps..."
    for app in {{ app_name }} {{ old_apps }}; do
        sudo rm -f "{{ bin_dir }}/$app" "{{ desktop_dir }}/$app.desktop" "{{ icons_dir }}/$app.svg"
        for size in {{ app_icon_sizes }}; do
            sudo rm -f "{{ icon_theme_dir }}/${size}x${size}/apps/$app.png"
        done
        sudo rm -f "{{ icon_theme_dir }}/symbolic/apps/$app-symbolic.svg"
    done

    # Update desktop database
    if command -v update-desktop-database &> /dev/null; then
        sudo update-desktop-database {{ desktop_dir }} 2>/dev/null || true
    fi

    # Update icon cache
    if command -v gtk-update-icon-cache &> /dev/null; then
        sudo gtk-update-icon-cache -f -t {{ icon_theme_dir }} 2>/dev/null || true
    fi

    # Drop the entry from COSMIC's launcher caches without a relogin.
    pkill -f '^cosmic-app-library$' 2>/dev/null || true
    pkill -f '^cosmic-launcher$' 2>/dev/null || true
    pkill -f '^pop-launcher( |$)' 2>/dev/null || true

    echo "✓ Apps uninstalled, with their desktop entries and icons"

# Uninstall the COSMIC applet, and the applets of Super STT and Super TTS
# it replaced.
uninstall-applet:
    #!/usr/bin/env bash
    echo "Uninstalling the COSMIC applet..."
    for applet in {{ shared_applet }} super-stt-cosmic-applet super-tts-cosmic-applet; do
        sudo rm -f "{{ bin_dir }}/$applet" "{{ icons_dir }}/$applet.svg"
        for side in full left right; do
            sudo rm -f "{{ desktop_dir }}/$applet-$side.desktop"
        done
    done

    # Drop the entries from COSMIC's launcher caches without a relogin.
    pkill -f '^cosmic-app-library$' 2>/dev/null || true
    pkill -f '^cosmic-launcher$' 2>/dev/null || true
    pkill -f '^pop-launcher( |$)' 2>/dev/null || true

    echo "✓ COSMIC applet uninstalled"

# Uninstall the daemon
uninstall-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just uninstall-macos
    fi
    echo "Uninstalling the Super Voice daemon user service..."

    # Stop and disable user service
    systemctl --user stop {{ service_name }} || true
    systemctl --user disable {{ service_name }} || true

    # Remove service file (also any legacy user-local copy)
    sudo rm -f {{ service_dst }}
    rm -f "$HOME/.config/systemd/user/{{ service_file }}"

    # Remove binary
    sudo rm -f {{ daemon_dst }}

    # Remove the co-located consent helper — without it the daemon
    # would deny every auth_request, so it's part of the daemon's
    # install contract.
    sudo rm -f {{ consent_dst }}

    sudo rm -f {{ wrapper_dst }}

    # Remove directories (but preserve logs)
    rm -rf {{ run_dir }}
    echo "Log directory {{ log_dir }} preserved"

    # Reload user systemd
    systemctl --user daemon-reload

    echo "✓ Super Voice daemon user service uninstalled"

# Uninstall Super Voice on macOS: the agents, the app bundle, and `voice`.
# Called by `just uninstall`, `uninstall-daemon` and `uninstall-app` on Darwin.
# Usage: just uninstall-macos
uninstall-macos:
    #!/usr/bin/env bash
    # The same uninstall as a released app's: see uninstall.sh's
    # `uninstall_macos`.
    bash uninstall.sh

# Install just the consent helper (normally bundled with install-daemon)
install-consent: linux-only-gui
    #!/usr/bin/env bash
    # Ask for sudo up front and keep the timestamp alive in the
    # background: the build can outlast sudo's credential cache, and a
    # password prompt buried in build output is easy to miss.
    sudo -v
    ( while sudo -n -v 2>/dev/null; do sleep 60; done ) &
    sudo_keepalive=$!
    trap 'kill "$sudo_keepalive" 2>/dev/null' EXIT

    if ! just build-consent; then
        echo "❌ Consent helper build failed"
        exit 1
    fi
    if [ ! -f "{{ consent_src }}" ]; then
        echo "❌ Consent helper binary not found at {{ consent_src }}"
        exit 1
    fi
    sudo mkdir -p {{ bin_dir }}
    sudo install -m755 {{ consent_src }} {{ consent_dst }}
    echo "✓ Consent helper installed: {{ consent_dst }}"

# Uninstall the consent helper.
uninstall-consent:
    #!/usr/bin/env bash
    echo "Uninstalling the consent helper..."
    sudo rm -f {{ consent_dst }}
    echo "✓ Consent helper uninstalled"

# Install the CLI binary (system installation under /usr/local)
install-cli:
    #!/usr/bin/env bash
    # On macOS the CLI ships inside the app bundle, beside the daemon: that
    # is where `stt service` has to run from, and where the daemon trusts it
    # without asking.
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just install-macos
    fi
    # Ask for sudo up front and keep the timestamp alive in the
    # background: the build can outlast sudo's credential cache, and a
    # password prompt buried in build output is easy to miss.
    sudo -v
    ( while sudo -n -v 2>/dev/null; do sleep 60; done ) &
    sudo_keepalive=$!
    trap 'kill "$sudo_keepalive" 2>/dev/null' EXIT

    echo "Building CLI..."
    if ! just build-cli; then
        echo "❌ CLI build failed or was interrupted"
        exit 1
    fi

    if [ ! -f "{{ cli_src }}" ]; then
        echo "❌ CLI binary not found at {{ cli_src }}"
        exit 1
    fi

    sudo mkdir -p {{ bin_dir }}
    sudo install -m755 {{ cli_src }} {{ cli_dst }}
    echo "✓ Super Voice CLI installed: {{ cli_dst }}"

# Uninstall the CLI binary
uninstall-cli:
    #!/usr/bin/env bash
    echo "Uninstalling the Super Voice CLI..."
    sudo rm -f {{ cli_dst }}

    # The `stt` wrapper is a thin exec of the CLI, so it is dead weight
    # without it — left in place it stays on PATH and fails at exec time
    # instead of reporting as uninstalled.
    sudo rm -f {{ wrapper_dst }}
    echo "✓ Super Voice CLI uninstalled"

# Uninstall daemon, app, applet, CLI, and consent helper
uninstall:
    #!/usr/bin/env bash
    # On macOS they are one app bundle, and the applet and the consent helper
    # were never there.
    if [ "$(uname -s)" = "Darwin" ]; then
        exec just uninstall-macos
    fi
    just uninstall-daemon uninstall-app uninstall-applet uninstall-cli uninstall-consent

# Start the daemon user service
#
# These six recipes each wrap one service-manager verb. They dispatch on the
# platform rather than existing twice because the verb is what the caller
# means — `just start-daemon` should start the daemon, on whichever of the
# two service managers is actually supervising it.
start-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # `stop-daemon` boots the agent out of launchd entirely (a plain stop
        # would be undone by KeepAlive), which leaves nothing to kickstart.
        # Only ServiceManagement can load it back: `launchctl bootstrap`
        # refuses a plist that names its program with `BundleProgram`, as the
        # bundle's do. Registering again is what loads it.
        if ! launchctl print {{ launchd_target }} >/dev/null 2>&1; then
            # The menu bar item's agent is the app's to register; put it back
            # only if it was there.
            had_menu_bar=""
            launchctl print {{ launchd_target }}.menu-bar >/dev/null 2>&1 && had_menu_bar=1
            "{{ macos_bundle_cli }}" service unregister
            "{{ macos_bundle_cli }}" service register || exit
            [ -z "$had_menu_bar" ] || exec "{{ macos_bundle_cli }}" service register menu-bar
            exit
        fi
        # `kickstart` rather than `launchctl start`: it works whether or not
        # the agent is currently running, which is what "start" should mean.
        exec launchctl kickstart {{ launchd_target }}
    fi
    systemctl --user start {{ service_name }}

# Stop the daemon user service
stop-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # `bootout`, not `launchctl stop`: the agent sets `KeepAlive`, so a
        # plain stop is undone by launchd within `ThrottleInterval`. This
        # removes the agent from the domain until the next login or
        # `just start-daemon`, which loads it back. `disable-daemon` is the
        # one that lasts past a login.
        exec launchctl bootout {{ launchd_target }}
    fi
    systemctl --user stop {{ service_name }}

# Enable daemon to start with user session
enable-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # Registering is what runs the bundle's agents at login, and starts
        # them now. The Login Items switch in System Settings does the same.
        exec "{{ macos_bundle_cli }}" service register
    fi
    systemctl --user enable {{ service_name }}

# Disable daemon from starting with user session
disable-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # Stops every agent and keeps them from starting at login, which
        # survives a reboot, unlike `stop-daemon`. Opening the app registers
        # them again.
        exec "{{ macos_bundle_cli }}" service unregister
    fi
    systemctl --user disable {{ service_name }}

# Check daemon status
status-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # Whether the agents are registered, then `print`, the closest thing
        # launchd has to `systemctl status`: the pid, last exit status, and
        # the resolved program path.
        "{{ macos_bundle_cli }}" service status || true
        exec launchctl print {{ launchd_target }}
    fi
    systemctl --user status {{ service_name }}

# Show overall system status and test connectivity
status: status-daemon
    #!/usr/bin/env bash
    echo ""
    echo "🔍 Super Voice System Status"
    echo "=========================="
    echo ""

    # Check if app is installed
    if [ -f "{{ app_dst }}" ]; then
        echo "✅ Super Voice app: Installed"
    else
        echo "❌ Super Voice app: Not installed"
    fi

    # Check if daemon binary exists
    if [ -f "{{ daemon_dst }}" ]; then
        echo "✅ Daemon binary: Installed"
    else
        echo "❌ Daemon binary: Not installed"
    fi

    # Check if CLI binary exists
    if [ -f "{{ cli_dst }}" ]; then
        echo "✅ CLI binary: Installed"
    else
        echo "❌ CLI binary: Not installed"
    fi

    # Check if the shared COSMIC applet is installed
    if [ -f "{{ bin_dir }}/{{ shared_applet }}" ]; then
        echo "✅ COSMIC applet: Installed"
    else
        echo "❌ COSMIC applet: Not installed"
    fi

# View daemon logs
logs-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # launchd has no journal; the agent's stdio is redirected to a file.
        exec tail -f "{{ macos_log_dir }}/daemon.log"
    fi
    journalctl --user -u {{ service_name }} -f

# View recent daemon logs
logs-daemon-recent:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        exec tail -n 50 "{{ macos_log_dir }}/daemon.log"
    fi
    journalctl --user -u {{ service_name }} -n 50

# Restart the daemon user service
restart-daemon:
    #!/usr/bin/env bash
    if [ "$(uname -s)" = "Darwin" ]; then
        # `-k` kills the running instance first, so this is a restart rather
        # than a no-op on an already-running agent.
        exec launchctl kickstart -k {{ launchd_target }}
    fi
    systemctl --user restart {{ service_name }}

# Pin super-engine at one commit: every super-engine crate in Cargo.toml, and
# the shared CI jobs the workflows in .github/workflows run from it, so the
# installer and the script that tests it come from the same engine commit.
# Then updates Cargo.lock. `rev` is anything GitHub resolves to a commit (a
# full or short hash, or `main`). It must be pushed: CI fetches the jobs from
# GitHub.
# Usage: just pin-engine <rev>
[doc("Pin super-engine's crates and shared CI jobs at one commit")]
pin-engine rev:
    #!/usr/bin/env bash
    set -euo pipefail
    sha=$(curl -fsSL -H 'Accept: application/vnd.github.sha' \
      "https://api.github.com/repos/super-libre/super-engine/commits/{{ rev }}") || {
      echo "pin-engine: GitHub has no super-engine commit '{{ rev }}'. Push it first." >&2
      exit 1
    }
    python3 - "$sha" <<'PYEOF'
    import glob
    import re
    import sys

    sha = sys.argv[1]
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        sys.exit(f"pin-engine: GitHub answered {sha!r}, not a commit hash")
    git = r'git\s*=\s*"https://github\.com/super-libre/super-engine"'
    crate = re.compile(rf'({git},\s*rev\s*=\s*")[^"]*')
    job = re.compile(r"(super-libre/super-engine/\.github/[\w./-]+@)[^\s#]+")

    def pinned(path, pattern):
        with open(path) as f:
            return pattern.subn(lambda m: m.group(1) + sha, f.read())

    # Every file is checked before any is written, so a refusal changes nothing.
    manifest, crates = pinned("Cargo.toml", crate)
    engine_deps = len(re.findall(git, manifest))
    if crates == 0 or crates != engine_deps:
        sys.exit(
            f"pin-engine: found a rev on {crates} of the {engine_deps} super-engine "
            "crates in Cargo.toml. Each one needs `git = ...` followed by `rev = ...`."
        )
    workflows = {p: pinned(p, job) for p in sorted(glob.glob(".github/workflows/*.yml"))}

    def write(path, text):
        with open(path, "w") as f:
            f.write(text)

    write("Cargo.toml", manifest)
    for path, (text, _) in workflows.items():
        write(path, text)
    jobs = sum(count for _, count in workflows.values())
    print(f"Pinned {crates} crates and {jobs} CI jobs at {sha}")
    PYEOF
    cargo metadata --format-version 1 > /dev/null

# Vendor dependencies locally
vendor:
    #!/usr/bin/env bash
    mkdir -p .cargo
    cargo vendor --sync Cargo.toml | head -n -1 > .cargo/config.toml
    echo 'directory = "vendor"' >> .cargo/config.toml
    echo >> .cargo/config.toml
    echo '[env]' >> .cargo/config.toml
    if [ -n "${SOURCE_DATE_EPOCH}" ]
    then
        source_date="$(date -d "@${SOURCE_DATE_EPOCH}" "+%Y-%m-%d")"
        echo "VERGEN_GIT_COMMIT_DATE = \"${source_date}\"" >> .cargo/config.toml
    fi
    if [ -n "${SOURCE_GIT_HASH}" ]
    then
        echo "VERGEN_GIT_SHA = \"${SOURCE_GIT_HASH}\"" >> .cargo/config.toml
    fi
    tar pcf vendor.tar .cargo vendor
    rm -rf .cargo vendor

# Extracts vendored dependencies
vendor-extract:
    rm -rf vendor
    tar pxf vendor.tar
