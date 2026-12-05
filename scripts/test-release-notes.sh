#!/bin/bash
# Tests for scripts/release-notes.sh, with no network: a stub `gh` answers
# for GitHub, and a mock Messages API (a small Python server on localhost)
# answers for Claude. ANTHROPIC_BASE_URL points the script at the mock; the
# first part of its path picks what the mock answers.
#
# 1. Its pure parts, sourced: the previous release for a tag, em dash
#    replacement, trimming a pull request's description.
# 2. Whole runs: notes written, the request it sends, and each failure that
#    must make the workflow fall back to GitHub's notes (refusal, cut-off
#    answer, API error, missing key, empty notes).
#
# Usage: bash scripts/test-release-notes.sh   (or `just test-release-notes`)

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$SCRIPT_DIR/release-notes.sh"

# shellcheck source=/dev/null
source "$SCRIPT"

PASS=0
FAIL=0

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

assert_eq() {
    local desc="$1" expected="$2" actual="$3"
    if [ "$expected" = "$actual" ]; then
        pass "$desc"
    else
        fail "$desc" "$expected" "$actual"
    fi
}

# $1 description, $2 the text expected inside, $3 the text.
assert_contains() {
    if [[ "$3" == *"$2"* ]]; then
        pass "$1"
    else
        fail "$1" "contains $2" "$3"
    fi
}

assert_not_contains() {
    if [[ "$3" != *"$2"* ]]; then
        pass "$1"
    else
        fail "$1" "no $2" "$3"
    fi
}

TAGS="v0.3.0-beta.10
v0.3.0-beta.9
v0.3.0-beta.8
v0.3.0-beta.2
v0.3.0-beta.1
v0.2.4
v0.2.4-beta.2
v0.2.4-beta.1
v0.2.3
nightly
v1.0
v0.10.0-rc.1"

echo "== the previous release (previous_tag) =="
assert_eq "a stable tag's previous release is the newest stable tag below it" \
    "v0.2.4" "$(previous_tag v0.3.0 <<<"$TAGS")"
assert_eq "a beta's previous release is the newest tag of any kind below it" \
    "v0.3.0-beta.8" "$(previous_tag v0.3.0-beta.9 <<<"$TAGS")"
assert_eq "beta.10 comes after beta.9, not after beta.1" \
    "v0.3.0-beta.9" "$(previous_tag v0.3.0-beta.10 <<<"$TAGS")"
assert_eq "a series' first beta comes after the last stable release" \
    "v0.2.4" "$(previous_tag v0.3.0-beta.1 <<<"$TAGS")"
assert_eq "a stable release skips its own betas" \
    "v0.2.3" "$(previous_tag v0.2.4 <<<"$TAGS")"
assert_eq "0.10 is above 0.3, and tags that aren't releases are ignored" \
    "v0.3.0-beta.10" "$(previous_tag v0.10.0-rc.1 <<<"$TAGS")"
assert_eq "the first release has none" \
    "" "$(previous_tag v0.1.0 <<<"$TAGS")"

echo "== em dashes (replace_em_dashes) =="
assert_eq "a spaced em dash becomes a comma" \
    "Speech to text, now faster." "$(replace_em_dashes <<<"Speech to text — now faster.")"
assert_eq "a bare em dash becomes a comma" \
    "One, two" "$(replace_em_dashes <<<"One—two")"

echo "== a pull request's description (trim_body) =="
BODY=$'Fixes the crash.\r\n<!-- a hidden note -->\n<!--\nhidden too\n-->\nKept.\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)\n\nhttps://claude.ai/code/session_123\nCo-Authored-By: Someone <a@b.c>'
TRIMMED=$(trim_body "$BODY" 2000)
assert_eq "comments and attribution lines are dropped" \
    $'Fixes the crash.\nKept.' "$(grep -v '^$' <<<"$TRIMMED")"
LONG=$(for i in $(seq 1 100); do echo "Line $i of a long description."; done)
SHORT=$(trim_body "$LONG" 400)
assert_contains "a long description is marked as shortened" "[Description shortened.]" "$SHORT"
assert_eq "and is cut at a line" \
    "Line 13 of a long description." "$(tail -n 2 <<<"$SHORT" | head -n 1)"

# --- Whole runs, against the stubs -----------------------------------------

WORK=$(mktemp -d)
SERVER_PID=""
cleanup() {
    [ -n "$SERVER_PID" ] && kill "$SERVER_PID" 2>/dev/null
    rm -rf "$WORK"
}
trap cleanup EXIT

mkdir -p "$WORK/bin" "$WORK/requests"
cat >"$WORK/bin/gh" <<'EOF'
#!/bin/bash
# The GitHub answers release-notes.sh asks for.
echo "$*" >>"$GH_LOG"
case "$*" in
    "api --paginate repos/"*"/tags?per_page=100 --jq .[].name")
        printf '%s\n' v0.3.0-beta.9 v0.3.0-beta.8 v0.2.4 v0.2.4-beta.2 ;;
    "api repos/"*"/releases/generate-notes "*)
        printf '%s\n' "## What's Changed" \
            "* Stop the app crashing on a closed microphone by @a in https://github.com/o/r/pull/12" \
            "* Version bump by @a in https://github.com/o/r/pull/13" \
            "* Bump uuid from 1.0 to 1.1 by @dependabot[bot] in https://github.com/o/r/pull/14" \
            "" "## New Contributors" "* @b made their first contribution in https://github.com/o/r/pull/12" ;;
    "api repos/"*"/contents/README.md?ref="*" -H Accept: application/vnd.github.raw")
        if [ -n "${STUB_NO_README:-}" ]; then
            echo "gh: Not Found (HTTP 404)" >&2
            exit 1
        fi
        ref="${2##*ref=}"
        printf '%s\n' "# Super Voice at $ref" "Old feature: dictation." ;;
    "pr view 12 "*)
        jq -n '{number: 12, title: "Stop the app crashing on a closed microphone",
                body: "The app crashed when the microphone closed.\n<!-- secret-note -->\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)"}' ;;
    "pr view 13 "*)
        jq -n '{number: 13, title: "Version bump", body: null}' ;;
    "pr view 14 "*)
        jq -n '{number: 14, title: "Bump uuid from 1.0 to 1.1", body: "upstream-changelog",
                author: {login: "app/dependabot", is_bot: true}}' ;;
    *) echo "gh stub: unexpected: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$WORK/bin/gh"

cat >"$WORK/mock.py" <<'EOF'
# A mock Messages API. The first part of the path picks the answer; each
# request's headers and body are saved under the directory in argv[1].
import json, os, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

OUT = sys.argv[1]
calls = {}

def message(text, stop="end_turn"):
    content = [{"type": "thinking", "thinking": "", "signature": "x"}]
    if text is not None:
        content.append({"type": "text", "text": text})
    return 200, {"type": "message", "model": "claude-opus-5-5", "role": "assistant",
                 "content": content, "stop_reason": stop,
                 "usage": {"input_tokens": 10, "output_tokens": 5}}

NOTES = "A fix for the microphone.\n\n## Fixed\n\n- The app no longer crashes when the microphone closes.\n"

def answer(scenario, n):
    if scenario == "success":
        return message(NOTES)
    if scenario == "emdash":
        return message("Speech to text — faster.\n\n## Fixed\n\n- One—two.\n\n**Full Changelog**: https://github.com/o/r/compare/a...b\n")
    if scenario == "refusal":
        return 200, {"type": "message", "model": "claude-opus-5-5", "content": [],
                     "stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber"}}
    if scenario == "maxtokens":
        return message("A fix for", stop="max_tokens")
    if scenario == "empty":
        return message("  \n\n")
    if scenario == "error":
        return 400, {"type": "error", "error": {"type": "invalid_request_error", "message": "bad request"}}
    if scenario == "overloaded":
        return 529, {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}
    if scenario == "flaky":
        if n == 1:
            return 529, {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}
        return message(NOTES)
    return 404, {"type": "error", "error": {"type": "not_found_error", "message": scenario}}

class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        scenario = self.path.strip("/").split("/")[0]
        calls[scenario] = calls.get(scenario, 0) + 1
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        with open(os.path.join(OUT, scenario + ".json"), "wb") as f:
            f.write(body)
        with open(os.path.join(OUT, scenario + ".headers"), "w") as f:
            f.write("path: " + self.path + "\n")
            for k, v in self.headers.items():
                f.write(k.lower() + ": " + v + "\n")
        status, payload = answer(scenario, calls[scenario])
        data = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass

server = HTTPServer(("127.0.0.1", 0), Handler)
with open(os.path.join(OUT, "port.tmp"), "w") as f:
    f.write(str(server.server_address[1]))
os.rename(os.path.join(OUT, "port.tmp"), os.path.join(OUT, "port"))
server.serve_forever()
EOF

python3 -I "$WORK/mock.py" "$WORK/requests" &
SERVER_PID=$!
for _ in $(seq 1 100); do
    [ -f "$WORK/requests/port" ] && break
    sleep 0.1
done
if [ ! -f "$WORK/requests/port" ]; then
    echo "The mock API did not start." >&2
    exit 1
fi
BASE="http://127.0.0.1:$(cat "$WORK/requests/port")"

# Run the script for scenario $1 with the rest as its arguments. Sets STATUS,
# NOTES (the output file's text, or "<none>") and ERR (its log).
run() {
    local scenario="$1"
    shift
    rm -f "$WORK/notes.md" "$WORK/requests/$scenario.json"
    : >"$WORK/gh.log"
    PATH="$WORK/bin:$PATH" GH_LOG="$WORK/gh.log" \
        ANTHROPIC_BASE_URL="$BASE/$scenario" GITHUB_REPOSITORY="o/r" \
        RELEASE_NOTES_RETRY_DELAY=0 \
        bash "$SCRIPT" "$@" --output "$WORK/notes.md" 2>"$WORK/err.log"
    STATUS=$?
    if [ -f "$WORK/notes.md" ]; then NOTES=$(cat "$WORK/notes.md"); else NOTES="<none>"; fi
    ERR=$(cat "$WORK/err.log")
    [ -n "${DEBUG:-}" ] && echo "$ERR" >&2
}

echo "== a beta's notes =="
ANTHROPIC_API_KEY=test-key run success v0.3.0-beta.9
assert_eq "it succeeds" "0" "$STATUS"
assert_eq "the notes are Claude's text, then the compare link" \
    "$(printf '%s\n\n%s' "A fix for the microphone.

## Fixed

- The app no longer crashes when the microphone closes." \
    "**Full changelog**: https://github.com/o/r/compare/v0.3.0-beta.8...v0.3.0-beta.9")" "$NOTES"
GH=$(cat "$WORK/gh.log")
assert_contains "GitHub lists the pull requests since the previous beta" \
    "previous_tag_name=v0.3.0-beta.8" "$GH"
assert_contains "each pull request's description is read" "pr view 12 --repo o/r" "$GH"
assert_eq "a pull request listed twice is read once" \
    "1" "$(grep -c '^pr view 12 ' <<<"$GH")"

echo "== the request =="
REQ="$WORK/requests/success.json"
HDR=$(cat "$WORK/requests/success.headers")
assert_eq "it posts to /v1/messages" "path: /success/v1/messages" "$(head -n 1 <<<"$HDR")"
assert_contains "the key goes in x-api-key" "x-api-key: test-key" "$HDR"
assert_contains "with the API version" "anthropic-version: 2023-06-01" "$HDR"
assert_contains "and the server-side fallback beta" \
    "anthropic-beta: server-side-fallback-2026-07-01" "$HDR"
assert_eq "model, max_tokens, adaptive thinking and fallbacks" \
    '"claude-opus-5-5" 16000 "adaptive" "default"' \
    "$(jq -c '.model, .max_tokens, .thinking.type, .fallbacks' "$REQ" | tr '\n' ' ' | sed 's/ $//')"
assert_eq "no sampling parameters and no streaming" \
    "false" "$(jq 'has("temperature") or has("top_p") or has("top_k") or has("stream")' "$REQ")"
assert_eq "one user message, so no prefill" \
    '["user"]' "$(jq -c '[.messages[].role]' "$REQ")"
PROMPT=$(jq -r '.messages[0].content' "$REQ")
assert_contains "the prompt has each pull request's title" \
    "Title: Stop the app crashing on a closed microphone" "$PROMPT"
assert_contains "and its description" "The app crashed when the microphone closed." "$PROMPT"
assert_not_contains "but not its HTML comments" "secret-note" "$PROMPT"
assert_not_contains "or its attribution lines" "Generated with" "$PROMPT"
assert_contains "a bot's pull request has its title" "Title: Bump uuid from 1.0 to 1.1" "$PROMPT"
assert_not_contains "but not its description" "upstream-changelog" "$PROMPT"
assert_contains "the prompt has the README" "# Super Voice" "$PROMPT"
assert_contains "a beta compares with the previous release" \
    "since the previous release, v0.3.0-beta.8" "$PROMPT"
SYSTEM=$(jq -r .system "$REQ")
assert_contains "the system prompt has the copy rules" "Never use an em dash" "$SYSTEM"
assert_contains "the prompt has the previous release's README, labelled with its tag" \
    $'<previous_readme release="v0.3.0-beta.8">\nWhat the product already had at v0.3.0-beta.8:\n\n# Super Voice at v0.3.0-beta.8\nOld feature: dictation.' "$PROMPT"
assert_contains "and the previous README is read at the previous tag" \
    "api repos/o/r/contents/README.md?ref=v0.3.0-beta.8" "$GH"
assert_contains "the system prompt says what the previous README already had is not new" \
    "Anything the previous release's README already describes is not new." "$SYSTEM"
assert_contains "and that the READMEs are context only" \
    "Don't copy install instructions, platform caveats or any other README text into the notes." "$SYSTEM"

echo "== a previous README that can't be read =="
STUB_NO_README=1 ANTHROPIC_API_KEY=test-key run success v0.3.0-beta.9
assert_eq "the notes are still written" "0" "$STATUS"
assert_contains "with a warning" "warning: could not read v0.3.0-beta.8's README" "$ERR"
assert_not_contains "and no previous README in the prompt" "<previous_readme" \
    "$(jq -r '.messages[0].content' "$WORK/requests/success.json")"

echo "== a stable release's notes, before its tag is pushed =="
ANTHROPIC_API_KEY=test-key run success v0.3.0 --target main
assert_eq "it succeeds" "0" "$STATUS"
assert_contains "it compares with the previous stable release" \
    "https://github.com/o/r/compare/v0.2.4...v0.3.0" "$NOTES"
GH=$(cat "$WORK/gh.log")
assert_contains "GitHub lists the pull requests since v0.2.4" "previous_tag_name=v0.2.4" "$GH"
assert_contains "up to the given commit" "target_commitish=main" "$GH"
assert_contains "the prompt asks for the changes since v0.2.4 as a whole" \
    "since the previous stable release, v0.2.4, as a whole" \
    "$(jq -r '.messages[0].content' "$WORK/requests/success.json")"

echo "== em dashes in the answer =="
ANTHROPIC_API_KEY=test-key run emdash v0.3.0-beta.9
assert_eq "it succeeds" "0" "$STATUS"
assert_not_contains "no em dash is left" "—" "$NOTES"
assert_contains "a spaced one becomes a comma" "Speech to text, faster." "$NOTES"
assert_contains "a bare one too" "- One, two." "$NOTES"
assert_eq "Claude's own changelog link is replaced by the script's" \
    "1" "$(grep -ci 'full changelog' <<<"$NOTES")"

echo "== failures, which fall back to GitHub's notes =="
ANTHROPIC_API_KEY=test-key run refusal v0.3.0-beta.9
assert_eq "a refusal fails" "1" "$STATUS"
assert_eq "and writes no notes" "<none>" "$NOTES"
assert_contains "and says why" "stopped with refusal (cyber)" "$ERR"

ANTHROPIC_API_KEY=test-key run maxtokens v0.3.0-beta.9
assert_eq "an answer cut off at max_tokens fails" "1" "$STATUS"
assert_eq "and writes no notes" "<none>" "$NOTES"

ANTHROPIC_API_KEY=test-key run error v0.3.0-beta.9
assert_eq "an API error fails" "1" "$STATUS"
assert_eq "and writes no notes" "<none>" "$NOTES"
assert_contains "and says what the API said" "the API answered 400: bad request" "$ERR"

ANTHROPIC_API_KEY=test-key run overloaded v0.3.0-beta.9
assert_eq "an API still overloaded on the second try fails" "1" "$STATUS"
assert_contains "after trying again" "trying again" "$ERR"

ANTHROPIC_API_KEY=test-key run flaky v0.3.0-beta.9
assert_eq "an API overloaded only once succeeds on the second try" "0" "$STATUS"

ANTHROPIC_API_KEY=test-key run empty v0.3.0-beta.9
assert_eq "empty notes fail" "1" "$STATUS"
assert_eq "and write no notes" "<none>" "$NOTES"

rm -f "$WORK/requests/nokey.json"
ANTHROPIC_API_KEY="" ANTHROPIC_AUTH_TOKEN="" run nokey v0.3.0-beta.9
assert_eq "a missing key fails" "1" "$STATUS"
assert_eq "and writes no notes" "<none>" "$NOTES"
assert_contains "and says so" "ANTHROPIC_API_KEY is not set" "$ERR"
assert_eq "without calling the API" "no" "$([ -f "$WORK/requests/nokey.json" ] && echo yes || echo no)"

ANTHROPIC_API_KEY=test-key run success not-a-tag
assert_eq "a name that isn't a release tag is refused" "2" "$STATUS"

echo
echo "passed=$PASS failed=$FAIL"
if [ "$FAIL" -ne 0 ]; then
    exit 1
fi
