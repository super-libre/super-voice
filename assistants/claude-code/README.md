# Super Voice for Claude Code

A Claude Code plugin that talks to Claude Code through Super Voice, on your own
machine. Nothing leaves it.

Claude speaks only after being spoken to. You start talking with the `0` key,
or by dictating a prompt into Claude Code with Super Voice's shortcut, and from
then on:

1. Claude's reply to what you said is read aloud. Code blocks are said as "code
   block". The microphone opens after it, so you can answer. When the reply
   needs no answer, as when it only reports finished work, Claude says so and
   the microphone stays closed.
2. Claude can use Super Voice's two tools, `speak`, and `listen` (asks you
   something aloud and hears your answer).

A prompt you type gets a silent, written reply, and Claude can't use those
tools, even if the prompt asks it to. So does a turn Claude Code starts without
you, as when a background task ends.

Whether you talk or type:

1. Claude says when it needs your permission. You can turn this off.
2. Sending your next prompt stops whatever is being read.
3. A row above the prompt, on the key `0` in an empty prompt. Turning off
   **Show Talk above the prompt** for Claude Code on Super Voice's Assistants
   page takes the row and the key away, and the microphone no longer opens by
   itself after a reply:
   1. `Talk` records you and puts your words in the prompt box. They are sent
      after 5 seconds unless you edit them, and Enter sends them at once.
   2. While something is being read, `0` stops it. In a spoken conversation,
      `Stop and talk` also opens the microphone.
   3. What Claude's `listen` hears goes through the prompt box the same way.
      Stopping it without saying anything ends Claude's turn.
4. A 🔊 under each reply reads it again. While it reads, it is a 🔇: press it to stop. In a terminal
   it takes a mouse click, in fullscreen mode (`/tui fullscreen`).
5. Saying only "repeat", "say that again" or "come again", with Talk or with
   Super Voice's shortcut, reads the last reply again. Claude never sees it,
   and the prompt box is cleared. The words are Super Voice's voice commands:
   change them in the Super Voice app, under Settings.

Super Voice's own shortcut (`voice record --write`) types into the focused
terminal like any other window. Once it stops typing into Claude Code's prompt
box, the plugin asks Super Voice whether the box holds what you just
dictated. When it does, the box is sent as spoken after 5 seconds, as Talk's
words are: editing it stops that, and Enter sends it at once. The countdown
shows above the prompt even with Talk hidden. After you stop Claude with Esc,
Claude Code takes no prompt from a plugin until you send one yourself, so
dictated words and Talk's words wait in the box for your Enter. They still
count as spoken. Turning off **Autosend dictated
prompts** for Claude Code on Super Voice's Assistants page leaves it for your
Enter. A prompt you send yourself within 90 seconds that holds what it typed
counts as spoken too, even with a word or two you fixed by hand.

While you type in a session's prompt box, the plugin tells Super Voice you
are in that session. A dictation you start with the shortcut within 10
seconds of your last key is meant for that session. Super Voice hears it with
the session's names and terms, and only that session sends it by itself.
Super Voice doesn't type it. The plugin puts it in that session's prompt box,
at the cursor, so it lands there even if you clicked another window before
you stopped. What you had typed in the box stays. With **Autosend dictated
prompts** on, it counts down and sends, as above. Off, it waits for your
Enter, with no countdown. If the plugin can't take it within a second and a
half, Super Voice types it where you are instead. If you dictated into
another session or assistant instead, sending it there still counts it as
spoken. In
every turn, typed or spoken, before it writes its reply, Claude keeps those names and terms up
to date with Super Voice's `context` tool. It runs without asking, unless a
permission rule of yours refuses it. Turning off **Use the conversation as
context** for Claude Code on the Assistants page leaves the names and terms
out.

A Super Voice app can send a session a message, or make it the target of your
dictations. The plugin waits for them, so each arrives at once, and
sends each as your prompt once Claude is free. A dictation to the target counts
as spoken, so its reply is read aloud. After you stop Claude with Esc, Claude
Code takes no prompt from a plugin, so a message then is refused.

When you mute a session, or all of Claude Code, Claude doesn't speak. It
answers in writing, and its replies aren't read aloud. Talk, 🔊 and `/read`
still play.

## Requirements

Super Voice installed, with the daemon running and a model selected for each
feature.

Claude Code reaches Super Voice at the plugin's `address` option, which
connecting sets to Super Voice's own (`http://127.0.0.1:7300/v1/mcp` unless
you changed its port), with a key only Claude Code has: the plugin's secret
`key` option, which connecting sets too, and Claude Code keeps with its own
credentials. The plugin talks through that same connection, and names
the session on its own calls, which ties the connection to it. So Super Voice
knows the session of Claude's own calls too, lists each open Claude Code
session on the Assistants page, and `0` in one session never stops another's
speech. A session is listed by its title, the name `/rename` gives it or the
one Claude Code made, or by its folder when it has none. Claude Code's plugin
API can't read a session's title, so the plugin reads it from Claude Code's
own files, beside the session's transcript, at each prompt and once a
minute.
Disconnecting Claude Code on the Assistants page takes the key away.

## Settings

"Announce when it needs you" is a switch on Claude Code's row on the Assistants
page, on by default. It says whether Claude Code's notices, like "Claude needs
your permission", are said aloud, in every session.

## Install

In the Super Voice app, open Assistants and press Connect next to Claude Code.
Super Voice writes this plugin as a marketplace of its own, to
`~/.local/share/super-voice/assistants/claude-code`, installs it from there,
and gives Claude Code its key. Restart Claude Code to start using it.

The plugin's manifest carries the version of the Super Voice that wrote it, and
the plugin says it with each session. When Super Voice is updated, the
Assistants page says the plugin has an update, and **Update** writes the new
one. Claude Code reads the plugin in place from that folder, so a session open
then takes it at `/reload-plugins`, and a new one at once. A plugin installed
from GitHub by an earlier Super Voice moves to the folder the first time you
press Update or Connect, keeping its key.

This repository's own marketplace, `.claude-plugin/marketplace.json` at its
root, still works for adding the plugin by hand
(`claude plugin marketplace add super-libre/super-voice`), but the copy Super
Voice writes is the supported way: its version matches Super Voice's, and
Update keeps it so.

To try it from a checkout instead, have the daemon install it from there: set
`SUPER_VOICE_CLAUDE_MARKETPLACE` to the checkout's directory in the daemon's
environment, restart the daemon, and press Connect. `set-environment` lasts
until you log out.

```
systemctl --user set-environment SUPER_VOICE_CLAUDE_MARKETPLACE=/path/to/super-voice
systemctl --user restart super-voice
```

The plugin then loads from the checkout, so edits reach Claude Code at its next
start or `/reload-plugins`. The Assistants page says it is installed from a
folder, and offers no update. Connecting again without the variable goes back to
Super Voice's own copy.

The hooks module's tests (`hooks/*.test.ts`) run under Claude Code, which gives
them their kit, `claude-code/testing`: run `just test-claude-code-plugin` from
the repository's root, or `claude plugin test assistants/claude-code`. `bun test`
cannot find that kit.
