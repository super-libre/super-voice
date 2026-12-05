#!/bin/bash

# Super Voice Installation Bootstrap
#
# Documented entry point:
#
#   curl -sSL https://raw.githubusercontent.com/super-libre/super-voice/main/install.sh | bash
#   curl -sSL https://raw.githubusercontent.com/super-libre/super-voice/main/install.sh | bash -s -- --beta
#
# On Linux this script is deliberately tiny: it detects the architecture,
# resolves the requested release, downloads the `super-voice-install` binary
# attached to that release, and execs it. All installer logic lives in that
# binary (rustup-style), so the bootstrap can never disagree with the release
# layout it installs. On a Mac it installs the release's signed disk image
# itself; see the macOS section.
#
# Every Linux install goes through that binary, so a release must ship one to be
# installable this way — v0.2.2-beta.3 is the earliest that does. Pinning an
# older tag with --version= is reported as an error rather than installed by
# some other means.
#
# A release from before Super Voice ships Super STT's installer instead, and
# until Super Voice has a release on a channel, the newest one there is such a
# release. This script then hands over to that release's own copy of itself,
# which installs Super STT; see [`is_former_bootstrap`]. Remove that hand-over
# once Super Voice has a stable release.
#
# Flags consumed here:
#   --beta / --stable / --channel=<name>   Pick the release channel
#   --version=<tag>                        Pin a release tag
# Everything else is passed through to the installer.
#
# The pure logic below (arch detection, channel validation, tag resolution
# from a JSON string) is factored into functions so `scripts/test-install.sh`
# can source this file and exercise them directly against fixture JSON,
# without making a network call or running a real install. See the guard at
# the bottom of the file for how that source-only mode is triggered.

GITHUB_REPO="super-libre/super-voice"

GREEN='\033[0;32m'
RED='\033[0;31m'
NC='\033[0m'
print_info() { echo -e "${GREEN}[INFO]${NC} $1"; }
print_error() { echo -e "${RED}[ERROR]${NC} $1"; }

# ---- Pure helpers (network-free, fixture-testable) -----------------------

# $1: `uname -s` output. $2: `uname -m` output. Echoes the matching Rust
# target triple on stdout; returns non-zero with nothing printed for a
# platform this installer publishes no assets for (the caller decides how to
# report that).
#
# The OS half is not optional. `uname -m` on Apple Silicon is `arm64`, which
# this function used to map to `aarch64-unknown-linux-gnu` — so a Mac running
# the install script downloaded the Linux installer, verified it against the
# release's real SHA256SUMS, installed it, and only then failed to execute.
# Every check between download and exec passes, because the asset is a
# genuine asset; it is simply the wrong one.
detect_triple() {
    case "$1" in
        Linux)
            case "$2" in
                x86_64) echo "x86_64-unknown-linux-gnu" ;;
                aarch64 | arm64) echo "aarch64-unknown-linux-gnu" ;;
                *) return 1 ;;
            esac
            ;;
        Darwin)
            case "$2" in
                arm64 | aarch64) echo "aarch64-apple-darwin" ;;
                x86_64) echo "x86_64-apple-darwin" ;;
                *) return 1 ;;
            esac
            ;;
        *) return 1 ;;
    esac
}

# $@: this script's arguments. Echoes the channel they name, the last of
# --beta, --stable and --channel=<name>, or nothing when they name none. The
# installer saves it as whether updates include betas: a named channel is a
# choice, and no flag leaves the setting as it is. Only --beta reaches the
# installer's own command line, so it learns a named --stable from
# SUPER_VOICE_INSTALL_CHANNEL, which a release's installer from before it
# ignores.
named_channel() {
    local arg named=""
    for arg in "$@"; do
        case "$arg" in
            --beta) named="beta" ;;
            --stable) named="stable" ;;
            --channel=*) named="${arg#--channel=}" ;;
        esac
    done
    echo "$named"
}

# $1: candidate channel name. Succeeds only for the two supported channels.
validate_channel() {
    case "$1" in
        stable | beta) return 0 ;;
        *) return 1 ;;
    esac
}

# $1: JSON body of `GET /repos/<repo>/releases/latest` (a single release
# object). Echoes its `tag_name`, or empty if the field is missing/blank.
# The `grep`+`sed` scrape a single object has no ordering hazard (unlike the
# beta list below), so this is a plain string scrape either way — split out
# only so `scripts/test-install.sh` can exercise the exact fallback path
# directly, independent of whether `jq` happens to be installed on the test
# host.
_resolve_stable_tag_grep() {
    local json="$1"
    printf '%s' "$json" | grep '"tag_name"' | head -1 \
        | sed -E 's/.*"tag_name": *"([^"]+)".*/\1/'
}

# Prefers `jq`; falls back to [`_resolve_stable_tag_grep`] when `jq` isn't
# installed.
resolve_stable_tag() {
    local json="$1"
    if command -v jq >/dev/null 2>&1; then
        printf '%s' "$json" | jq -r '.tag_name // empty'
    else
        _resolve_stable_tag_grep "$json"
    fi
}

# $1: JSON body of `GET /repos/<repo>/releases` (an array). Echoes each
# release's `tag_name`, one per line. Fallback for when `jq` isn't installed:
# it reads only the `"tag_name": "..."` pairs, so field order and a body
# that mentions `prerelease` don't matter. It can't tell a draft, which only
# an authenticated request lists; a body quoting a whole `"tag_name": "..."`
# pair would still fool it.
_release_tags_grep() {
    printf '%s' "$1" \
        | grep -oE '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' \
        | sed -E 's/.*"([^"]*)"$/\1/'
}

# Reads tags on stdin, one per line, and echoes the highest by semver: the
# numbers compared as numbers, a release above its own prereleases
# (v0.3.0 > v0.3.0-beta.9), and prerelease parts compared one by one
# (beta.10 > beta.9). A tag that isn't a version is left out.
highest_tag() {
    awk '
        {
            tag = $0
            v = tag; sub(/^v/, "", v)
            pre = ""
            dash = index(v, "-")
            if (dash > 0) { pre = substr(v, dash + 1); v = substr(v, 1, dash - 1) }
            if (split(v, core, ".") != 3) next
            if (core[1] !~ /^[0-9]+$/ || core[2] !~ /^[0-9]+$/ || core[3] !~ /^[0-9]+$/) next
            key = sprintf("%010d.%010d.%010d.%d", core[1], core[2], core[3], pre == "" ? 1 : 0)
            n = split(pre, ids, ".")
            for (i = 1; i <= n; i++) {
                if (ids[i] ~ /^[0-9]+$/) key = key sprintf(".0%010d", ids[i])
                else key = key ".1" ids[i]
            }
            print key "\t" tag
        }
    ' | LC_ALL=C sort | tail -n 1 | cut -f2
}

# $1: JSON body of `GET /repos/<repo>/releases`. Echoes the tag the beta
# channel installs: the highest version of every published release, stable
# or prerelease, as the installer and the daemon pick it. Once a stable is
# out it is newer than the betas before it. Empty when there is no release.
resolve_beta_tag() {
    local json="$1"
    if command -v jq >/dev/null 2>&1; then
        printf '%s' "$json" | jq -r '.[] | select(.draft != true) | .tag_name' | highest_tag
    else
        _release_tags_grep "$json" | highest_tag
    fi
}

# `curl -fsSL "$1"` against the GitHub REST API, authenticated when a
# `GITHUB_TOKEN` is present in the environment. Unauthenticated API access is
# capped at 60 requests/hour per source IP, which a shared NAT or a CI runner
# can exhaust; a token lifts that. A token is never required for a normal
# install, and this is deliberately scoped to the API host only — the release
# asset download below redirects to a different host, which rejects requests
# that carry an Authorization header curl would forward across the redirect.
gh_api_curl() {
    if [ -n "${GITHUB_TOKEN:-}" ]; then
        curl -fsSL -H "Authorization: Bearer $GITHUB_TOKEN" "$1"
    else
        curl -fsSL "$1"
    fi
}

# Where release `$1` keeps its own copy of this script.
former_bootstrap_url() {
    echo "https://raw.githubusercontent.com/$GITHUB_REPO/$1/install.sh"
}

# Whether the script text `$1` is a Super STT release's bootstrap that installs
# through Super STT's installer binary: one this script can hand a release
# from before Super Voice to. Releases older than v0.2.2-beta.3 have no
# installer binary, so their scripts don't name it, and pinning one stays an
# error.
#
# A Super Voice bootstrap never qualifies, this one included, so a Super Voice
# release that ships no installer for a platform is reported, not handed back
# to itself. The marker is built in two halves for the same reason: this
# file's own text must not contain it.
is_former_bootstrap() {
    local marker='INSTALLER_ASSET="super-stt'
    marker+='-install-$TRIPLE"'
    case "$1" in
        *super-voice-install*) return 1 ;;
        *"$marker"*) return 0 ;;
        *) return 1 ;;
    esac
}

# ---- macOS -----------------------------------------------------------------

# On a Mac, Super Voice is one app bundle: the app, the daemon and the CLI,
# with the LaunchAgents that run the daemon and the shortcut. A release ships
# it signed and notarized in a disk image, which the release's installer
# installs, as on Linux. What is here installs a bundle without it: one
# built from source (`just install-macos`), or a release from before the Mac
# installer (see `main`).

MACOS_APP="/Applications/Super Voice.app"
MACOS_LABEL="org.superlibre.super-voice"
MACOS_BIN_DIR="/usr/local/bin"

# The disk image release `$1` ships for triple `$2`: a release whose tag has
# a prerelease part, like v0.3.0-beta.9, ships the `-beta` one.
macos_dmg_asset() {
    case "$1" in
        *-*) echo "super-voice-$2-beta.dmg" ;;
        *) echo "super-voice-$2.dmg" ;;
    esac
}

# Whether launchd still has job `$1` (a `gui/<uid>/<label>` target) loaded.
macos_job_loaded() {
    launchctl print "$1" >/dev/null 2>&1
}

# Wait up to five seconds for launchd to let go of every job in `$@`: it
# will not load a label it is still tearing down.
macos_wait_unloaded() {
    local job still
    for _ in $(seq 1 50); do
        still=""
        for job in "$@"; do
            macos_job_loaded "$job" && still=1
        done
        [ -z "$still" ] && return 0
        sleep 0.1
    done
}

# Install the bundle at `$1` as /Applications/Super Voice.app, retire what
# earlier installs left, register its agents and put `voice` on the PATH.
# Needs sudo for /usr/local/bin only: /Applications is writable by an
# administrator, and the agents are per-user.
install_macos_app() {
    local src="$1"
    local domain="gui/$(id -u)"
    local agents="$HOME/Library/LaunchAgents"
    local daemon="$domain/$MACOS_LABEL" hotkey="$domain/$MACOS_LABEL.hotkey"
    local menu_bar="$domain/$MACOS_LABEL.menu-bar"
    local cli="$MACOS_APP/Contents/MacOS/super-voice-cli"
    local target label

    # An install from before the bundle: loose plists in ~/Library/LaunchAgents
    # pointing at /usr/local/bin, under the bundle's own labels. launchd will
    # not load two jobs under one label.
    for target in "$hotkey" "$daemon"; do
        if [ -f "$agents/${target##*/}.plist" ]; then
            print_info "Removing the old LaunchAgent ${target##*/}"
            launchctl bootout "$target" 2>/dev/null || true
            rm -f "$agents/${target##*/}.plist"
        fi
    done
    sudo rm -f "$MACOS_BIN_DIR/super-voice-daemon" "$MACOS_BIN_DIR/super-voice-cli"

    # Super STT's install, which Super Voice replaces: its bundle, its two
    # agents and its `stt` wrapper. Unregistered with its own CLI, so launchd
    # lets go of the jobs it loaded.
    local old_bundle="/Applications/Super STT.app"
    if [ -x "$old_bundle/Contents/MacOS/super-stt-cli" ]; then
        "$old_bundle/Contents/MacOS/super-stt-cli" service unregister || true
    fi
    for label in ai.menjivar.super-stt.hotkey ai.menjivar.super-stt; do
        launchctl bootout "$domain/$label" 2>/dev/null || true
        rm -f "$agents/$label.plist"
    done
    if [ -d "$old_bundle" ]; then
        print_info "Removing Super STT.app, which Super Voice replaces"
        rm -rf "$old_bundle"
    fi
    sudo rm -f "$MACOS_BIN_DIR/stt" "$MACOS_BIN_DIR/super-stt-daemon" "$MACOS_BIN_DIR/super-stt-cli"

    # What an earlier install registered, unregistered with that install's
    # own CLI. launchd keeps the job definition it loaded, so restarting the
    # agents would go on running the old ones, whatever the new bundle says.
    #
    # The menu bar item is the app's to register, per its "Show in the menu
    # bar" setting, so `service register` below leaves it alone. Whether this
    # install had it is noted first, to register it again after: an update
    # neither hides an item the user kept nor shows one they hid.
    local had_menu_bar=""
    macos_job_loaded "$menu_bar" && had_menu_bar=1
    if [ -x "$cli" ]; then
        "$cli" service unregister || true
        macos_wait_unloaded "$daemon" "$hotkey" "$menu_bar"
    fi

    # Replaced whole rather than copied over: files a newer build dropped must
    # not linger inside a signed bundle, where they break its seal.
    print_info "Installing $MACOS_APP"
    rm -rf "$MACOS_APP"
    ditto "$src" "$MACOS_APP"

    # launchd finds the agents' programs in whichever copy of the app
    # LaunchServices has on record for its bundle ID. That can be the copy
    # installed from, a mounted disk image or a build folder, and the agents
    # then fail to start once it is gone, with launchd's "Could not find
    # and/or execute program". So forget that copy, and record this one.
    local lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
    "$lsregister" -u "$src" >/dev/null 2>&1 || true
    "$lsregister" -f "$MACOS_APP" >/dev/null 2>&1 || true

    print_info "Creating $MACOS_BIN_DIR/voice"
    local wrapper
    wrapper=$(mktemp)
    printf '#!/bin/bash\n# Super Voice: runs the CLI inside the app bundle.\nexec "%s" "$@"\n' "$cli" >"$wrapper"
    sudo install -d -m0755 "$MACOS_BIN_DIR"
    sudo install -m755 "$wrapper" "$MACOS_BIN_DIR/voice"
    rm -f "$wrapper"

    # Agents of an install from before the IDs moved to superlibre.org. Under
    # their old labels they would run a second daemon beside the new one,
    # which then could not bind the socket.
    for label in ai.menjivar.super-voice.hotkey ai.menjivar.super-voice; do
        launchctl bootout "$domain/$label" 2>/dev/null || true
        rm -f "$agents/$label.plist"
    done
    macos_wait_unloaded "$domain/ai.menjivar.super-voice.hotkey" "$domain/ai.menjivar.super-voice"

    # Loads the daemon's and the shortcut's agents from the new bundle and
    # starts them, and the menu bar item's when the earlier install had it.
    "$cli" service register
    if [ -n "$had_menu_bar" ]; then
        "$cli" service register menu-bar || true
    fi

    # Registration reports success from what macOS records about an agent,
    # and that record has been seen to say "enabled" with nothing loaded. So
    # ask launchd itself, rather than announce a daemon that is not there.
    for target in "$daemon" "$hotkey"; do
        if ! macos_job_loaded "$target"; then
            print_error "launchd has not loaded $target."
            print_error "\"$cli\" service status says what macOS has recorded for it."
            return 1
        fi
    done

    echo ""
    print_info "Super Voice installed: $MACOS_APP"
    echo "The daemon and the shortcut run in the background, and at every login."
    echo "They are listed under System Settings › General › Login Items."
    echo "Shortcut: ⌃⌥Space starts and stops a recording, unless you changed it."
    echo "Change it on the app's Shortcuts page."
    echo ""
    echo "Open Super Voice once, and allow its notifications when asked. Two more"
    echo "macOS permissions are needed, and neither can be granted from here:"
    echo ""
    echo "  • Device Control (called Accessibility before macOS 27): macOS asks"
    echo "    when Super Voice opens. Switch on Super Voice under System Settings ›"
    echo "    Privacy & Security › Device Control. If it isn't in the list, press +"
    echo "    and choose Super Voice in Applications."
    echo "    Without it the daemon's keystrokes are discarded silently: a"
    echo "    recording will transcribe and then type nothing."
    echo ""
    echo "  • Microphone: macOS asks on the first recording."
    echo ""
    echo "Logs: $HOME/Library/Logs/super-voice/daemon.log"
    echo "      shortcut listener: $HOME/Library/Logs/super-voice/hotkey.log"
}

# Download release `$1`'s disk image for triple `$2` on channel `$3`, check
# it against the release's SHA256SUMS, and install the app inside it.
install_macos_release() {
    local version="$1" triple="$2" channel="$3"
    local asset base sums code mount
    asset=$(macos_dmg_asset "$version" "$triple")
    base="https://github.com/$GITHUB_REPO/releases/download/$version"

    code=$(curl -sSL -o "$TEMP_DIR/$asset" -w '%{http_code}' "$base/$asset" 2>"$TEMP_DIR/curl-stderr") || true
    if [ "$code" = "404" ]; then
        print_error "Release $version ships no macOS build. Drop --version= to take the latest $channel release,"
        print_error "or build from source: git clone https://github.com/$GITHUB_REPO.git && cd super-voice && just install"
        return 1
    fi
    if [ "$code" != "200" ]; then
        print_error "Download failed (HTTP ${code:-unknown}): $(cat "$TEMP_DIR/curl-stderr" 2>/dev/null)"
        print_error "Check your connection and retry; $base/$asset is the file being fetched."
        return 1
    fi

    if ! sums=$(curl -fsSL "$base/SHA256SUMS"); then
        print_error "Could not download $base/SHA256SUMS to check the download against."
        return 1
    fi
    local want got
    want=$(printf '%s\n' "$sums" | awk -v f="$asset" '$2 == f { print $1 }')
    got=$(shasum -a 256 "$TEMP_DIR/$asset" | awk '{ print $1 }')
    if [ -z "$want" ] || [ "$want" != "$got" ]; then
        print_error "$asset does not match the release's SHA256SUMS. Not installing it."
        return 1
    fi

    # Asked for once, up front, rather than in the middle of the install.
    print_info "Installing Super Voice $version needs your password for $MACOS_BIN_DIR."
    sudo -v

    mount="$TEMP_DIR/mount"
    mkdir -p "$mount"
    hdiutil attach -nobrowse -readonly -quiet -mountpoint "$mount" "$TEMP_DIR/$asset"
    local status=0
    install_macos_app "$mount/Super Voice.app" || status=$?
    hdiutil detach -quiet "$mount" || true
    return "$status"
}

# ---- Main install flow -----------------------------------------------------

main() {
    set -e

    CHANNEL="stable"
    VERSION=""
    PASSTHROUGH=()

    for arg in "$@"; do
        case "$arg" in
            --beta) CHANNEL="beta" ;;
            --stable) CHANNEL="stable" ;;
            --channel=*) CHANNEL="${arg#--channel=}" ;;
            --version=*) VERSION="${arg#--version=}" ;;
            *) PASSTHROUGH+=("$arg") ;;
        esac
    done

    NAMED_CHANNEL=$(named_channel "$@")

    if ! validate_channel "$CHANNEL"; then
        print_error "Unknown channel '$CHANNEL' — expected 'stable' or 'beta'."
        exit 1
    fi

    if ! TRIPLE=$(detect_triple "$(uname -s)" "$(uname -m)"); then
        print_error "Unsupported platform: $(uname -s) $(uname -m)"
        exit 1
    fi

    # Resolve the target release tag for the channel (unless pinned). A
    # failed fetch (network down, rate-limited, etc.) is swallowed here on
    # purpose: `RELEASE_JSON` ends up empty, `resolve_*_tag` echoes nothing
    # for it, and the blanket "Could not resolve a $CHANNEL release" check
    # below reports it — same as before this script grew a resolver
    # function. The installer-asset download further down draws that same
    # distinction more precisely (see the `HTTP_CODE` handling there), since
    # that step is where a wrongly-generic message previously misled users.
    if [ -z "$VERSION" ]; then
        if [ "$CHANNEL" = "stable" ]; then
            RELEASE_JSON=$(gh_api_curl "https://api.github.com/repos/$GITHUB_REPO/releases/latest") || true
            VERSION=$(resolve_stable_tag "$RELEASE_JSON")
        else
            RELEASE_JSON=$(gh_api_curl "https://api.github.com/repos/$GITHUB_REPO/releases") || true
            VERSION=$(resolve_beta_tag "$RELEASE_JSON")
        fi
    fi
    if [ -z "$VERSION" ]; then
        print_error "Could not resolve a $CHANNEL release for $GITHUB_REPO"
        exit 1
    fi

    TEMP_DIR=$(mktemp -d)
    trap 'rm -rf "$TEMP_DIR"' EXIT

    # A Mac's installer installs the release's disk image, as Linux's
    # installs its tarball. Apple silicon only: the release builds no Intel
    # app.
    case "$TRIPLE" in
        *-apple-darwin)
            if [ "$TRIPLE" != aarch64-apple-darwin ]; then
                print_error "Super Voice's Mac release is for Apple silicon only."
                exit 1
            fi
            ;;
    esac

    INSTALLER_ASSET="super-voice-install-$TRIPLE"
    INSTALLER_URL="https://github.com/$GITHUB_REPO/releases/download/$VERSION/$INSTALLER_ASSET"

    # Download the installer binary, capturing the HTTP status and curl's
    # stderr instead of discarding them — a DNS failure, timeout, TLS error,
    # 5xx, or rate-limit must never be reported as "no installer binary",
    # since that's only true for a genuine 404.
    CURL_ERR_FILE="$TEMP_DIR/curl-stderr"
    HTTP_CODE=$(curl -sSL -o "$TEMP_DIR/$INSTALLER_ASSET" -w '%{http_code}' "$INSTALLER_URL" 2>"$CURL_ERR_FILE") || true

    if [ "$HTTP_CODE" = "200" ]; then
        chmod +x "$TEMP_DIR/$INSTALLER_ASSET"
        print_info "Launching installer for $VERSION ($TRIPLE)"
        EXTRA_ARGS=(--version="$VERSION")
        [ "$CHANNEL" = "beta" ] && EXTRA_ARGS+=(--beta)
        SUPER_VOICE_INSTALL_CHANNEL="$NAMED_CHANNEL" \
            exec "$TEMP_DIR/$INSTALLER_ASSET" "${EXTRA_ARGS[@]}" "${PASSTHROUGH[@]}"
    fi

    # A 404 is the one failure with a specific, actionable cause: the release
    # exists but ships no installer for this host. Every other status is a
    # transport-or-server problem, and the two are reported distinctly so the
    # message names the cause the user can act on.
    if [ "$HTTP_CODE" = "404" ]; then
        # A Mac release from before it shipped an installer: install its disk
        # image here. Remove once no release a Mac installs is that old.
        if [ "$TRIPLE" = aarch64-apple-darwin ]; then
            print_info "Installing Super Voice $VERSION ($TRIPLE)"
            STATUS=0
            install_macos_release "$VERSION" "$TRIPLE" "$CHANNEL" || STATUS=$?
            exit "$STATUS"
        fi
        # A release from before Super Voice: its own copy of this script knows
        # its asset names. Remove with the note at the top of this file.
        FORMER_SCRIPT=$(curl -fsSL "$(former_bootstrap_url "$VERSION")" 2>/dev/null) || FORMER_SCRIPT=""
        if is_former_bootstrap "$FORMER_SCRIPT"; then
            print_info "$VERSION is from before Super Voice: installing Super STT $VERSION with that release's own installer"
            printf '%s\n' "$FORMER_SCRIPT" >"$TEMP_DIR/install.sh"
            EXTRA_ARGS=(--version="$VERSION")
            [ "$CHANNEL" = "beta" ] && EXTRA_ARGS+=(--beta)
            # A child rather than exec, so the trap above still removes the
            # temporary directory the script runs from once it is done.
            STATUS=0
            bash "$TEMP_DIR/install.sh" "${EXTRA_ARGS[@]}" "${PASSTHROUGH[@]}" || STATUS=$?
            exit "$STATUS"
        fi
        print_error "Release $VERSION ships no installer binary for $TRIPLE."
        print_error "Installing requires v0.2.2-beta.3 or newer — drop --version= to take the latest $CHANNEL release."
        exit 1
    fi

    CURL_ERR="$(cat "$CURL_ERR_FILE" 2>/dev/null)" || true
    print_error "Installer download failed (HTTP ${HTTP_CODE:-unknown}): ${CURL_ERR:-curl reported no output}"
    print_error "Check your connection and retry; $INSTALLER_URL is the file being fetched."
    exit 1
}

# Run the real install flow only outside of test sourcing.
#
# The usual "was I sourced?" check (`[ "${BASH_SOURCE[0]}" = "$0" ]`) does
# NOT work here: the documented entry point pipes this file into `bash` over
# stdin (`curl ... | bash`), and in that mode bash sets `BASH_SOURCE[0]` to
# empty and `$0` to the literal string `bash` — they'd never match, so that
# guard would skip `main` for every real user, not just the test harness.
# A sentinel env var sidesteps that: it's unset (and so falsy here) for
# every real invocation, piped or not, and is only ever set by
# `scripts/test-install.sh` before it sources this file.
if [ -z "${INSTALL_SH_SOURCE_ONLY:-}" ]; then
    main "$@"
fi
