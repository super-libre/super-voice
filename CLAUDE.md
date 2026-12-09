# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Super Voice is a speech-to-text and text-to-speech service built in Rust with a daemon/client architecture. One daemon serves both features: it loads models once in memory so transcription and speech answer at once. Speech to text and text to speech are features of one product, not two products: one socket, one token per client, one config file. Each feature's own routes are under `/v1/stt` and `/v1/tts`; what the daemon has once is at `/v1`.

## Workspace Structure

- **super-voice-daemon**: the one daemon. Speech to text is its top-level modules; text to speech is its `tts` module.
- **super-voice-consent**: the consent dialog the daemon shows when a client asks for a token.
- **super-voice-registry-types**: the one backend manifest spec (`backend.toml`) and the registry index, for both features.
- **super-voice-indexer**: builds the registry index (CI only).
- **super-voice-cli**: the `voice` command. Each feature's commands are under its own subcommand: `voice record` (speech to text), `voice speak` (text to speech).
- **super-voice-gpui**: the Super Voice app, for both features, on Linux and macOS. Drawn with GPUI and gpui-kit; its binary is `super-voice-app`. Each feature's pages are grouped under its own heading in the sidebar: Speech to text, Text to speech.
- **super-voice-app-core**: what the app draws, with no UI library: the daemon client, the app's state and each page's logic, the notes and clips the app keeps, and the audio it records and plays.
- **super-voice-shared**: the client library, for both features. Text to speech's own types are its `tts` module.
- **super-voice-install**: the installer and self-updater.
- **indicators/**: what shows Super Voice in a desktop's panel or menu bar. `macos-menu-bar` is the macOS menu bar item, `super-voice-menu-bar`: an app of its own with no Dock icon, `Super Voice Menu Bar.app` in the app bundle's `Contents/Helpers`, started at login by its own launch agent, which the app registers while its "Show in the menu bar" setting (`app.ron`) is on.
- **assistants/**: the AI assistant plugins, a folder each: `claude-code`, `codex`, `opencode` and `antigravity`. Each reaches the daemon's MCP server at `/v1/mcp` with a key of its own, which the daemon makes when the user connects the assistant on the app's Assistants page. The daemon builds all four in and writes them out on Connect, stamped with its own version. Claude Code's is a marketplace of one in the daemon's data folder, and Claude Code reads it in place from there. Only a dev setup reads it from this repo: `SUPER_VOICE_CLAUDE_MARKETPLACE`, set to a checkout, has the daemon install it through the checkout's `.claude-plugin/marketplace.json`.

The COSMIC applet lives in super-libre/super-cosmic-applet.
