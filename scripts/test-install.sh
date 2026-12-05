#!/bin/bash
# Unit tests for install.sh's pure, network-free logic: arch detection,
# channel validation, and release-tag resolution from a JSON string.
#
# install.sh is sourced with INSTALL_SH_SOURCE_ONLY set so its guard skips
# `main` and only defines the functions under test — see the comment on
# that guard in install.sh for why a plain `[ "${BASH_SOURCE[0]}" = "$0" ]`
# check doesn't work for a script whose documented entry point is
# `curl ... | bash`.
#
# Usage: bash scripts/test-install.sh   (or `just test-install`)

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

INSTALL_SH_SOURCE_ONLY=1
# shellcheck source=/dev/null
source "$REPO_ROOT/install.sh"

PASS=0
FAIL=0
SKIPPED=0

pass() {
    PASS=$((PASS + 1))
    echo "  ok   - $1"
}

fail() {
    FAIL=$((FAIL + 1))
    echo "  FAIL - $1"
    echo "         expected: [$2]"
    echo "         actual:   [$3]"
}

skip() {
    SKIPPED=$((SKIPPED + 1))
    echo "  skip - $1"
}

assert_eq() {
    local desc="$1" expected="$2" actual="$3"
    if [ "$expected" = "$actual" ]; then
        pass "$desc"
    else
        fail "$desc" "$expected" "$actual"
    fi
}

HAVE_JQ=0
if command -v jq >/dev/null 2>&1; then
    HAVE_JQ=1
fi

echo "== macOS disk image names (macos_dmg_asset) =="
# These must match what the release workflows upload.
# The suffix follows the tag, not the channel: a beta pinned with --version=
# and no --beta is still a beta.
assert_eq "a beta release's disk image has the -beta suffix" \
    "super-voice-aarch64-apple-darwin-beta.dmg" \
    "$(macos_dmg_asset v0.3.0-beta.8 aarch64-apple-darwin)"
assert_eq "a stable release's disk image has no suffix" \
    "super-voice-aarch64-apple-darwin.dmg" \
    "$(macos_dmg_asset v0.3.0 aarch64-apple-darwin)"

echo "== platform detection (detect_triple) =="
assert_eq "linux x86_64 maps to the gnu triple" \
    "x86_64-unknown-linux-gnu" "$(detect_triple Linux x86_64)"
assert_eq "linux aarch64 maps to the gnu triple" \
    "aarch64-unknown-linux-gnu" "$(detect_triple Linux aarch64)"
assert_eq "linux arm64 maps to the same triple as aarch64" \
    "aarch64-unknown-linux-gnu" "$(detect_triple Linux arm64)"
assert_eq "apple silicon maps to the darwin triple" \
    "aarch64-apple-darwin" "$(detect_triple Darwin arm64)"
assert_eq "intel mac maps to the darwin triple" \
    "x86_64-apple-darwin" "$(detect_triple Darwin x86_64)"
# The regression this signature exists to prevent: `uname -m` on Apple
# Silicon is `arm64`, so matching on the machine alone handed a Mac the
# Linux installer — a real asset with a real checksum, so nothing downstream
# noticed.
if [ "$(detect_triple Darwin arm64)" = "$(detect_triple Linux arm64)" ]; then
    fail "a Mac and a Linux arm64 host must not resolve to the same triple" \
        "different triples" "both $(detect_triple Darwin arm64)"
else
    pass "a Mac and a Linux arm64 host resolve to different triples"
fi
if detect_triple Linux riscv64 >/dev/null 2>&1; then
    fail "an unsupported machine value errors" "non-zero exit" "0"
else
    assert_eq "an unsupported machine value prints nothing" \
        "" "$(detect_triple Linux riscv64 2>/dev/null)"
fi
if detect_triple FreeBSD x86_64 >/dev/null 2>&1; then
    fail "an unsupported OS errors" "non-zero exit" "0"
else
    assert_eq "an unsupported OS prints nothing" \
        "" "$(detect_triple FreeBSD x86_64 2>/dev/null)"
fi

echo "== channel validation (validate_channel) =="
if validate_channel stable; then
    pass "'stable' is a valid channel"
else
    fail "'stable' is a valid channel" "exit 0" "exit $?"
fi
if validate_channel beta; then
    pass "'beta' is a valid channel"
else
    fail "'beta' is a valid channel" "exit 0" "exit $?"
fi
if validate_channel nightly; then
    fail "a bogus channel is rejected" "non-zero exit" "exit 0"
else
    pass "a bogus channel is rejected"
fi

echo "== the channel the user named (named_channel) =="
# The installer saves a named channel as whether updates include betas, and
# leaves the setting alone when none is named. So no flag must stay apart
# from --stable, though both install the stable channel.
assert_eq "no flag names no channel" "" "$(named_channel)"
assert_eq "other flags name no channel" "" \
    "$(named_channel --version=v0.3.0-beta.9 --components=all)"
assert_eq "--beta names beta" "beta" "$(named_channel --beta)"
assert_eq "--stable names stable" "stable" "$(named_channel --stable)"
assert_eq "--channel= names its channel" "beta" "$(named_channel --channel=beta)"
assert_eq "--channel=stable names stable" "stable" "$(named_channel --channel=stable)"
assert_eq "the last channel named wins, as it does for the install" "stable" \
    "$(named_channel --beta --version=v0.3.0 --stable)"

echo "== stable tag resolution (resolve_stable_tag) =="
FIXTURE_STABLE_LATEST='{
  "url": "https://api.github.com/repos/super-libre/super-voice/releases/1",
  "tag_name": "v0.2.3",
  "target_commitish": "main",
  "name": "v0.2.3",
  "draft": false,
  "prerelease": false,
  "body": "Stable release notes."
}'
assert_eq "extracts tag_name from a /releases/latest-shaped object" \
    "v0.2.3" "$(resolve_stable_tag "$FIXTURE_STABLE_LATEST")"

echo "== beta tag resolution (resolve_beta_tag) =="
# The beta channel takes the highest version of every published release,
# stable or prerelease, as the installer and the daemon do: once a stable is
# out, it is newer than the betas before it.
FIXTURE_BETA_LIST='[
  {
    "tag_name": "v0.3.0-beta.9",
    "prerelease": true,
    "body": "Newest beta."
  },
  {
    "tag_name": "v0.3.0-beta.10",
    "prerelease": true,
    "body": "Listed out of order."
  },
  {
    "tag_name": "v0.2.9",
    "prerelease": false,
    "body": "Stable."
  }
]'
assert_eq "picks the highest prerelease, comparing numbers as numbers" \
    "v0.3.0-beta.10" "$(resolve_beta_tag "$FIXTURE_BETA_LIST")"

FIXTURE_BETA_THEN_STABLE='[
  {
    "tag_name": "v0.3.0-beta.9",
    "prerelease": true,
    "body": "The last beta."
  },
  {
    "tag_name": "v0.3.0",
    "prerelease": false,
    "body": "The stable after it."
  }
]'
assert_eq "a stable is newer than the betas of its version" \
    "v0.3.0" "$(resolve_beta_tag "$FIXTURE_BETA_THEN_STABLE")"

FIXTURE_BETA_NONE='[
  {
    "tag_name": "v0.2.9",
    "prerelease": false,
    "body": "Stable."
  },
  {
    "tag_name": "v0.2.8",
    "prerelease": false,
    "body": "Older stable."
  }
]'
assert_eq "with no prerelease, takes the newest stable" \
    "v0.2.9" "$(resolve_beta_tag "$FIXTURE_BETA_NONE")"

FIXTURE_BETA_EMPTY='[]'
assert_eq "resolves empty when there is no release" \
    "" "$(resolve_beta_tag "$FIXTURE_BETA_EMPTY")"

# The `main` flow treats an empty resolved VERSION as a hard error (see the
# `[ -z "$VERSION" ]` check right after tag resolution) — confirm that
# happens cleanly (a clear message, exit 1) rather than main() carrying on
# with an empty VERSION. curl is shadowed with a shell function so this
# never touches the network.
MAIN_NO_PRERELEASE_OUT=$(
    curl() { printf '%s' "$FIXTURE_BETA_EMPTY"; }
    main --beta 2>&1
)
MAIN_NO_PRERELEASE_STATUS=$?
if [ "$MAIN_NO_PRERELEASE_STATUS" -eq 1 ] \
    && printf '%s' "$MAIN_NO_PRERELEASE_OUT" | grep -q "Could not resolve a beta release"; then
    pass "beta resolution with no release makes main() fail cleanly"
else
    fail "beta resolution with no release makes main() fail cleanly" \
        "exit 1, 'Could not resolve a beta release'" \
        "exit $MAIN_NO_PRERELEASE_STATUS, output: $MAIN_NO_PRERELEASE_OUT"
fi

# A release object with `prerelease` written before `tag_name`: only the tag
# is read, so field order doesn't matter.
FIXTURE_BETA_SWAPPED='[
  {
    "prerelease": true,
    "tag_name": "v0.4.0-beta.1",
    "body": "Field order swapped."
  }
]'

# A release whose body is the word `prerelease`, which a pairing of fields
# by position would trip on.
FIXTURE_BETA_BODY_LITERAL='[
  {
    "tag_name": "v0.4.9-beta.3",
    "prerelease": true,
    "body": "prerelease"
  },
  {
    "tag_name": "v0.4.8",
    "prerelease": false,
    "body": "Older stable."
  }
]'

# A draft, which only an authenticated request lists: never installed.
FIXTURE_BETA_DRAFT='[
  {
    "tag_name": "v0.9.0",
    "draft": true,
    "prerelease": false,
    "body": "Unpublished."
  },
  {
    "tag_name": "v0.3.0",
    "draft": false,
    "prerelease": false,
    "body": "Published."
  }
]'

echo "== grep fallback, exercised directly regardless of jq availability =="
# `_resolve_stable_tag_grep`/`_release_tags_grep` are what the resolvers fall
# back to when `jq` isn't installed. On a host that HAS jq (the normal case,
# e.g. this CI runner), the public resolvers never take this path at all, so
# it is asserted against directly.
assert_eq "grep fallback extracts tag_name from a /releases/latest-shaped object" \
    "v0.2.3" "$(_resolve_stable_tag_grep "$FIXTURE_STABLE_LATEST")"
assert_eq "grep fallback picks the highest release" \
    "v0.3.0-beta.10" "$(_release_tags_grep "$FIXTURE_BETA_LIST" | highest_tag)"
assert_eq "grep fallback reads field-order-swapped JSON" \
    "v0.4.0-beta.1" "$(_release_tags_grep "$FIXTURE_BETA_SWAPPED" | highest_tag)"
assert_eq "grep fallback isn't thrown by a body that says prerelease" \
    "v0.4.9-beta.3" "$(_release_tags_grep "$FIXTURE_BETA_BODY_LITERAL" | highest_tag)"

echo "== beta resolution robustness =="
assert_eq "field-order-swapped JSON still resolves the tag" \
    "v0.4.0-beta.1" "$(resolve_beta_tag "$FIXTURE_BETA_SWAPPED")"
assert_eq "a release body saying prerelease desyncs nothing" \
    "v0.4.9-beta.3" "$(resolve_beta_tag "$FIXTURE_BETA_BODY_LITERAL")"
if [ "$HAVE_JQ" -eq 1 ]; then
    assert_eq "a draft is never taken" \
        "v0.3.0" "$(resolve_beta_tag "$FIXTURE_BETA_DRAFT")"
else
    skip "a draft is never taken (needs jq)"
fi

echo "== hand-over to a release from before Super Voice (is_former_bootstrap) =="
# What Super STT's bootstraps from v0.2.2-beta.3 on name the installer as.
FORMER_BOOTSTRAP='GITHUB_REPO="jorge-menjivar/super-stt"
    INSTALLER_ASSET="super-stt-install-$TRIPLE"
    INSTALLER_URL="https://github.com/$GITHUB_REPO/releases/download/$VERSION/$INSTALLER_ASSET"'
# Before v0.2.2-beta.3 the bootstrap installed by itself, with no installer
# binary to hand over to.
OLDER_BOOTSTRAP='GITHUB_REPO="jorge-menjivar/super-stt"
    TARBALL="super-stt-$TRIPLE.tar.gz"'
assert_eq "a Super STT bootstrap with an installer binary is handed over to" \
    "yes" "$(is_former_bootstrap "$FORMER_BOOTSTRAP" && echo yes || echo no)"
assert_eq "an older Super STT bootstrap is not, so pinning one stays an error" \
    "no" "$(is_former_bootstrap "$OLDER_BOOTSTRAP" && echo yes || echo no)"
assert_eq "this bootstrap is never handed back to itself" \
    "no" "$(is_former_bootstrap "$(cat "$REPO_ROOT/install.sh")" && echo yes || echo no)"
assert_eq "a script that failed to download is not handed over to" \
    "no" "$(is_former_bootstrap "" && echo yes || echo no)"
assert_eq "a release's own copy of the bootstrap is read from its tag" \
    "https://raw.githubusercontent.com/super-libre/super-voice/v0.2.4/install.sh" \
    "$(former_bootstrap_url v0.2.4)"

echo
echo "passed=$PASS failed=$FAIL skipped=$SKIPPED"
if [ "$FAIL" -ne 0 ]; then
    exit 1
fi
