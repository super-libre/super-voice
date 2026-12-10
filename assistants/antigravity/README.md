# Super Voice for the Antigravity CLI

Hear the Antigravity CLI (`agy`) answer what you dictate to it, with [Super Voice](https://github.com/super-libre/super-voice) on your own machine.

Connect the Antigravity CLI on the Assistants page of the Super Voice app. Super Voice adds its MCP server to `~/.gemini/config/mcp_config.json`, and installs this plugin with `agy plugin install`, after writing the path of its `voice` command and the plugin's version into `hooks.json` (the `{voice}` and `{plugin_version}` placeholders here). The plugin's manifest carries the version of the Super Voice that wrote it too. Disconnecting uninstalls it.

When Super Voice is updated, the Assistants page says the plugin has an update, and **Update** writes and installs the new one. Restart the Antigravity CLI to use it: it reads its plugins when it starts.

Besides its hooks, the plugin has one skill, `read` (`skills/read/SKILL.md`), only so `/read` is a command agy knows. Its hook answers it; the skill itself only tells agy to ask you to reconnect, if the hooks don't run.

agy's hooks can only run a command, so each one runs `voice assistant-hook antigravity <event>`, which tells Super Voice and answers for it:

1. **SessionStart:** Super Voice lists the conversation, with its folder. It's listed by its title once agy gives it one after its first answer, or you give it one with `/rename`: agy's hooks don't pass it, so the command reads it from agy's `conversation_summaries.db` at each hook.
2. **PreInvocation:** a prompt that holds what you just dictated with Super Voice's shortcut counts as spoken, and agy is told to answer it briefly, to be heard. A prompt you typed is answered in writing. A prompt of **/read** reads agy's last reply aloud again, and **/read 1** the one before it, up to **/read 9**; **/read** while Super Voice reads stops it. Super Voice answers it, and the turn ends before the model runs. The command is the plugin's `read` skill, which agy names `/super-voice:read`: typing `/read` offers it. When it works you hear it, and nothing is shown. When it can't, like with no reply to read yet, it says why with a ⚠: agy shows a hook's text to you alone only as an error.
3. **PreToolUse:** the model's `speak`, `listen` and `context` calls are named as this conversation's, so Super Voice refuses `speak` and `listen` in a typed turn, and keeps `context` as this conversation's. `context` runs without a permission prompt.
4. **PostInvocation:** after the model call that ends the turn, the one that calls no tool, Super Voice keeps the answer, the last 10 of each conversation, for `/read`. The answer to a spoken prompt is read aloud. Then the microphone opens, and what you say is sent to agy as your next prompt, so you can talk back without typing. It shows in agy as a prompt of yours. You can answer as many times as you like. The microphone stays closed when the model says its answer needs none, as when it only reports work it finished: agy's model is told so beside each spoken prompt, and tells Super Voice with its `context` tool. It stays closed too when you stop the answer while it's read. If you say nothing, agy says "No speech heard." with a ⚠, and the turn ends. Say "say that again" to hear the answer again. Press Esc to interrupt agy while it listens: the recording stops, and nothing is sent.

A plugin from before PostInvocation read the answer at **Stop**: `voice assistant-hook antigravity stop` still does, until you update it.

agy has no hook for a permission request, and no way for a plugin to add a key, so it doesn't announce, and has no Talk button: dictate your first prompt with Super Voice's shortcut, then answer aloud.
