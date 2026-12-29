<div align="center">

<img src="brand/icon/master/super-voice-icon.svg" width="128" height="128" alt="Super Voice">

# Super Voice

Dictate into any app and hear text read aloud, on Linux and macOS.

</div>

Super Voice is speech to text and text to speech for Linux and macOS. Press a shortcut and speak to type into any app. Select text in any app and press another shortcut to hear it read aloud.

You choose the models. Local ones run on your computer, on the CPU or a GPU (Metal on macOS; CUDA, ROCm or Vulkan on Linux). Cloud ones use your API key for that service. A background service, the daemon, keeps your models loaded for the app, the `voice` command and the AI assistant plugins.

<img src=".github/assets/screenshots/speech-to-text.png" width="800" alt="The Speech to text Models page, with Deepgram for transcription and S1-mini for post-processing, both ready">

<details>
<summary>More screenshots</summary>

<img src=".github/assets/screenshots/text-to-speech.png" width="800" alt="The Text to speech Models page, with Kokoro ready and a voice picked">

<img src=".github/assets/screenshots/assistants.png" width="800" alt="The Assistants page, with Claude Code connected and one session listed">

<img src=".github/assets/screenshots/library.png" width="800" alt="The Library, listing ten backends with Whisper's details open">

</details>

## Install

You need macOS 15 or later on Apple silicon, or Linux (x86_64 or ARM64) with systemd.

```bash
curl -sSL https://raw.githubusercontent.com/super-libre/super-voice/main/install.sh | bash
```

This installs the app, the daemon and the `voice` command, in Applications on macOS or `/usr/local/bin` on Linux, and starts the daemon. For the latest beta, add `-s -- --beta`.

To uninstall:

```bash
curl -sSL https://raw.githubusercontent.com/super-libre/super-voice/main/uninstall.sh | bash
```

To build from source, see [CONTRIBUTING.md](./CONTRIBUTING.md).

### Windows (beta)

You need Windows 11 on x86_64. In PowerShell:

```powershell
irm https://raw.githubusercontent.com/super-libre/super-voice/main/install.ps1 | iex
```

This installs the app, the daemon and the `voice` command for your user only, with no admin rights. Until there is a stable release for Windows, you get the latest beta.

Not every local backend has a Windows version yet. The Library shows the ones that do.

To uninstall, open **Settings › Apps › Installed apps**.

## Get started

1. Open **Super Voice**.
2. On **Library**, install a backend for speech to text and one for text to speech. Local backends run on your computer; cloud backends ask for your API key.
3. On **Speech to text → Models** and **Text to speech → Models**, select the backend, pick a model, and press **Load model**. The first load downloads the model.
4. On **Shortcuts**, set the keys to dictate and to read aloud. [By desktop](#by-desktop) shows the default keys and how each desktop sets them.

Then, in any app:

- **To dictate**, press the dictate shortcut and speak. Your words are typed when you stop talking, or when you press the shortcut again.
- **To hear text**, select it and press the read-aloud shortcut. Press it again to stop.

Allow the microphone and typing when your system asks.

## What you can do

- **Pick a model for each step**: transcription, an optional post-processing step that cleans up the text, and synthesis.
- **Use local or cloud backends.** Whisper, Voxtral, Qwen ASR, S1-mini, Tidy, Kokoro and Qwen TTS run on your computer. Deepgram, OpenAI and Mistral send your audio or text to their service.
- **Read what you copy** instead of the selection: set **Read from** on **Text to speech → Behavior**.
- **Clone a voice** from a short recording on **Text to speech → Voices**, with Qwen TTS or Mistral.
- **Teach it your words**: list names and terms in a context on **Speech to text → Contexts**.
- **Dictate notes** on **Speech to text → Notes**. Each note is a Markdown file.
- **Keep spoken audio** to play again or export, on **Text to speech → Clips**.
- **Free memory when idle**: turn on **Settings → Memory → Sleep when idle**.
- **See it at work** in your panel on COSMIC and GNOME: your microphone while you dictate, and the speech while it plays.
- **Use the command line**:

  ```bash
  voice record --write   # Record, then type the words. Run it again to stop.
  voice speak "Hello"    # Speak text. Stop with: voice speak stop
  voice speak --read     # Speak the selected or copied text.
  ```

### AI assistants (preview)

On **Assistants**, connect Claude Code, Codex, OpenCode or the Antigravity CLI. In Codex, also trust the plugin's hooks with `/hooks`. A prompt you speak gets a short reply, read aloud. To hear you right, Super Voice uses the names and terms from your conversation (**Use the conversation as context**).

| | Speak a prompt | Hands-free conversation | Stop the reading | Hear a reply again | Says when it needs your permission |
|---|---|---|---|---|---|
| **Antigravity CLI** | Your dictate shortcut, then Enter | No: answer with your dictate shortcut, then Enter | `/read` | `/read` | — |
| **Claude Code** | Press **0** in an empty prompt, or your dictate shortcut. It's sent after 5 seconds. | Yes: the microphone opens again after each spoken reply | **0**, or 🔇 under the reply | 🔊 under the reply | Yes |
| **Codex** | Your dictate shortcut, then Enter | No: answer with your dictate shortcut, then Enter | `$read` | `$read` | Yes |
| **OpenCode** | Press **0** in an empty prompt; it's sent when you stop talking. Or your dictate shortcut, then Enter. | Yes: the microphone opens again after each spoken reply | **0**, or `/read` | `/read` | Yes |

Your read-aloud shortcut also stops any reading.

Share feedback in [issues](https://github.com/super-libre/super-voice/issues).

## By desktop

| | Dictate | Read aloud | To turn them on | Panel |
|---|---|---|---|---|
| **COSMIC** | **Super+Space** | **Super+Shift+Space** | Press **Add shortcut** on **Shortcuts** | [Super Applet](https://github.com/super-libre/super-cosmic-applet), installed with Super Voice. Add it to a panel in COSMIC Settings. |
| **GNOME** | **Super+Space** | **Super+Shift+Space** | Press **Add shortcut** on **Shortcuts**, then confirm GNOME's dialog | [Super Voice extension](https://github.com/super-libre/super-gnome-shell-extension), installed with Super Voice, for GNOME 50 and 51. It appears after you log out and back in. |
| **Hyprland** | **Super+Space** | **Super+Shift+Space** | Press **Add shortcut** on **Shortcuts** | — |
| **KDE Plasma** | **Super+Space** | **Super+Shift+Space** | Press **Add shortcut** on **Shortcuts**, then confirm KDE's dialog | — |
| **macOS** | **Control+Option+Space** | **Control+Option+Shift+Space** | On from the start; change them on **Shortcuts** | Super Voice's menu bar item. It shows your microphone while you dictate and the speech while it plays, and its menu opens over full-screen apps too. It runs from login, with the app closed too. Turn it off with **Show in the menu bar** on **Settings**. |
| **Sway and others** | Your choice | Your choice | Bind `voice record --write` and `voice speak --read` in your config | — |

- On Linux, your desktop may ask once to let Super Voice type.
- On macOS, Super Voice asks for the **Microphone**, **Device Control** (Accessibility before macOS 27) to type and read the selection, and optionally **Notifications**. **Finish setup**, at the top of the sidebar, shows what's left to allow.

## Troubleshooting

- **The daemon doesn't start**: read its log, with `journalctl --user -u super-voice` on Linux, or in `~/Library/Logs/super-voice/daemon.log` on macOS.
- **The menu bar item is missing** (macOS): turn on **Show in the menu bar** on **Settings**. If it says **Off** there, turn Super Voice back on in System Settings › General › Login Items. If it's on and still missing, turn Super Voice on under **Allow in the Menu Bar** in System Settings › Menu Bar. Its log is in `~/Library/Logs/super-voice/menu-bar.log`.
- **Nothing is typed**: allow typing. On macOS, open **Finish setup**. On Linux, accept your desktop's prompt.
- **Words come out wrong**: check your microphone's input volume in your system's sound settings.
- **An app doesn't take typed text on Linux**: install [`ydotool`](https://github.com/ReimuNotMoe/ydotool), start `ydotoold` as its README describes, and set **Write method** to ydotool on **Speech to text → Behavior**.

## What's in this repo

The app, the `voice` command, the plugins and the panel applets all talk to the daemon on your computer.

- [`super-voice-daemon/`](./super-voice-daemon/): the daemon. It installs backends, loads models, records, types and speaks.
- [`super-voice-gpui/`](./super-voice-gpui/): the app. [`super-voice-app-core/`](./super-voice-app-core/) holds what it shows, without the UI toolkit.
- [`super-voice-cli/`](./super-voice-cli/): the `voice` command.
- [`super-voice-consent/`](./super-voice-consent/): the dialog that asks you before another app may use Super Voice.
- [`super-voice-shared/`](./super-voice-shared/): the client library the app and the command use.
- [`super-voice-install/`](./super-voice-install/): the installer and updater.
- [`registry/`](./registry/), [`super-voice-registry-types/`](./super-voice-registry-types/) and [`super-voice-indexer/`](./super-voice-indexer/): the list of backends, their manifest format, and the tool that builds the catalog.
- [`assistants/`](./assistants/): the AI assistant plugins, for Claude Code, Codex, OpenCode and the Antigravity CLI.
- [`docs/`](./docs/): the protocol, the security model and design notes.

Elsewhere:

- [super-libre/super-cosmic-applet](https://github.com/super-libre/super-cosmic-applet): the COSMIC panel applet.
- [super-libre/super-gnome-shell-extension](https://github.com/super-libre/super-gnome-shell-extension): the GNOME Shell extension.
- [super-libre/super-engine](https://github.com/super-libre/super-engine): the engine the daemon is built on.
- Each backend has its own repository, listed in [`registry/registry.toml`](./registry/registry.toml).

## Build on it

- **Write a client**: any program can use the daemon's HTTP protocol for transcriptions, speech and events, once you allow it. See [docs/protocol/](./docs/protocol/) and the [API reference](https://super-libre.github.io/super-voice/protocol/).
- **Add a model**: package it as a backend and publish it to the catalog. See [docs/protocol/](./docs/protocol/README.md#add-your-own-model) and [registry/README.md](./registry/README.md).

## Contributing

Pull requests are welcome. [CONTRIBUTING.md](./CONTRIBUTING.md) covers building and the pull request workflow. Ask questions and report bugs in [issues](https://github.com/super-libre/super-voice/issues).

## License

[GPL-3.0-only](./LICENSE). Copyright Jorge Menjivar.
