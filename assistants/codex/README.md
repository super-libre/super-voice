# Super Voice for Codex

Hear Codex answer what you say to it, with [Super Voice](https://github.com/super-libre/super-voice) on your own machine.

Connect Codex on the Assistants page of the Super Voice app. Super Voice adds its MCP server to `~/.codex/config.toml`, writes this folder as a marketplace to `~/.local/share/super-voice/assistants/codex`, and installs the plugin from it with `codex plugin add super-voice@super-voice`. The plugin's manifest carries the version of the Super Voice that wrote it, and its hooks say it with each session (the `{plugin_version}` placeholder here). Disconnecting uninstalls it.

When Super Voice is updated, the Assistants page says the plugin has an update, and **Update** writes and installs the new one. Restart Codex to use it: Codex reads its plugins when it starts.

Codex runs a plugin's hooks only once you trust them: open `/hooks` in Codex and review Super Voice's.

What the hooks do, each by calling Super Voice through Codex's own connection to it:

1. **SessionStart:** Super Voice lists the conversation, with its folder. It's listed by its name once Codex gives it one after its first answer, or you give it one with `/rename`: Super Voice reads it from Codex's `session_index.jsonl`, since a hook can't say it.
2. **UserPromptSubmit:** a prompt that holds what you just dictated with Super Voice's shortcut counts as spoken. Codex is told to answer it briefly, to be heard. A prompt you typed is answered in writing: Super Voice refuses to speak or listen in it. A prompt of **$read** (or `$super-voice:read`, as picking it from Codex's `$` list writes it) reads Codex's last reply aloud again, and **$read 1** the one before it, up to **$read 9**; **$read** while Super Voice reads stops it. Super Voice answers it, and blocks it from Codex.
3. **Stop:** Super Voice keeps the answer, the last 10 of each conversation, for `$read`. The answer to a spoken prompt is read aloud. Once it has been read, the microphone opens for your answer, and what you say goes back to the same conversation as your next prompt, under "Blocked by hook" in Codex. Codex answers it in the same turn, and that answer is read aloud too. Say nothing and the turn ends; say "say that again" and the answer is read again. Stop the reading, or press Esc in Codex, and nothing records.
4. **PermissionRequest:** "Codex needs your permission" is said aloud, unless you turned off **Announce when it needs you** for Codex.

Codex has no way for a plugin to add a key, so there's no Talk button here: dictate your first prompt with Super Voice's shortcut, and answer each spoken reply aloud after it. Codex is told, beside each spoken prompt, to call Super Voice's `context` tool before it writes its reply, with the names you may say and whether its reply needs an answer at all. When it says none is needed, the microphone stays closed. It refuses a slash command it doesn't know, so reading a reply again is the `read` skill, `$read`, which the hook answers: the skill itself only tells Codex to ask you to trust the hooks, if they don't run.
