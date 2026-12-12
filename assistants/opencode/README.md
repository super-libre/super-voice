# Super Voice for OpenCode

Talk to OpenCode and hear its answers, with [Super Voice](https://github.com/super-libre/super-voice) on your own machine. For OpenCode 2.

Connect OpenCode on the Assistants page of the Super Voice app. Super Voice adds its MCP server to OpenCode's config and writes this plugin to `~/.config/opencode/plugins/super-voice`, which OpenCode loads by itself, with a `version.json` beside it that says which Super Voice wrote it. Disconnecting deletes it.

When Super Voice is updated, the Assistants page says the plugin has an update, and **Update** writes the new one. OpenCode loads it by itself. The plugin says its version with each session, so the page can tell a session still on the old copy.

## In OpenCode

1. A row above the prompt, and the key **0** while the prompt is empty, unless you turned off **Show Talk above the prompt** for OpenCode on the Assistants page. Then there is neither, and the microphone never opens by itself:
   - **0: Talk** records you until you stop talking, and sends what you said.
   - **Listening. 0: Stop listening** ends the recording, which is still sent.
   - **0: Stop speaking** stops Super Voice. In a spoken conversation it's **0: Stop and talk**, and the microphone opens.
2. After a spoken prompt, OpenCode is told to answer briefly, and its answer is read aloud. Then the microphone opens by itself, unless you've started typing. When the reply needs no answer, as when it only reports finished work, OpenCode says so. Then the microphone stays closed, and **0** only stops the reading. A prompt is spoken when Talk heard it, or when you dictated it into OpenCode with Super Voice's shortcut and sent it within 90 seconds, even with a word or two fixed by hand.
3. A prompt you typed is answered in writing: the model's calls to `speak` and `listen` are refused in it.
4. **/read** reads the last reply aloud again, and **/read 1** the one before it, up to **/read 9**. **/read** while Super Voice reads stops it. It's also in the command palette, as **Read a reply aloud**, and it's there with Talk turned off too. OpenCode has no place under a reply for a button, as Claude Code has. Saying only "repeat" reads the last reply again in Claude Code, Codex and Antigravity, but not here: OpenCode gives a plugin no way to keep a prompt from the model, so a spoken "repeat" is sent as a prompt. Use **/read**.
5. While you type in a session's prompt, the plugin tells Super Voice you are in that session, and so does coming back to OpenCode's window on a session. A dictation you start with the shortcut within 10 seconds belongs to that session. Super Voice hears it with the session's names and terms. Super Voice doesn't type it: the plugin puts it in that session's prompt at the cursor, even if you clicked another window before you stopped. What you had typed stays. If the plugin can't take it within a second and a half, Super Voice types it where you are instead. Whichever session or assistant you send it in counts it as spoken. At the end of every turn, typed or spoken, OpenCode keeps those names and terms up to date with Super Voice's `context` tool. It runs without asking, unless a permission rule of yours refuses it. Turning off **Use the conversation as context** for OpenCode on the Assistants page leaves the names and terms out.
6. Then the row above the prompt says **Sending in 5 s. Press Enter to send now, or edit to stop.**, and the prompt is sent as spoken, as your Enter sends it: all of it, then it's empty. Any key, a paste, or a click that moves the cursor stops the countdown, and the words wait for your Enter, which still counts them as spoken. So does opening a dialog or another session. A dictation Super Voice typed into the prompt counts down the same way once its keys stop. Turn off **Autosend dictated prompts** for OpenCode on the Assistants page, and there is no countdown: the words wait for your Enter. The countdown shows with Talk turned off too.
7. A Super Voice app can send a session a message, or make it the target of your dictations. The server part waits for the messages for its folder's sessions, so each arrives at once, and sends each as your prompt, queued behind the turn under way. A dictation to the target counts as spoken.
8. When you mute a session, or all of OpenCode, the model doesn't speak. It answers in writing, and its replies aren't read aloud. Talk and **/read** still play.
9. Super Voice lists each session by its title, the one OpenCode gives it after your first prompt or `/rename` gives it, and by its folder until it has one. It says aloud when OpenCode asks for your permission, unless you turned off **Announce when it needs you** for OpenCode.

## Files

- `server.ts`, the server part: OpenCode has no way for a plugin to call an MCP tool through its own connection, so it holds one of its own (`mcp.ts`), with the address and key from OpenCode's entry for Super Voice. It tells Super Voice of each session and prompt, and which session you are in, keeps the plugin's own tools from the model, reads replies, and announces permission requests.
- `tui.tsx`, the TUI part: the row, the key, `/read`, telling which session you type in (`focus.ts`), putting a dictation in its prompt (`dictation.ts`), and sending it after the countdown (`autosend.ts`). It asks the server part of the session's folder over plugin RPC (`rpc.ts`): OpenCode's background service runs one for each folder open in any TUI.
- `terms.ts`: the names and terms Talk listens for, and a dictation you start in a session, picked from the last prompt and reply. It's the Claude Code plugin's, linked.
- `*.test.ts`: the tests, which `just test-opencode-plugin` runs with Bun. They stand in for OpenCode's own modules, the TUI part's in `tui.stand-in.ts`.
