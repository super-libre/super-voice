// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/read_aloud_hotkey` — the keys the macOS shortcut listener reads
//! aloud with.
//!
//! The listener holds two shortcuts: Dictate, whose keys are
//! [`/settings/hotkey`](super::hotkey), and Read aloud, whose keys are this.
//! It reads both at start, and this one again whenever `settings_changed`
//! names `read_aloud_hotkey`. Linux has no listener: there the desktop binds
//! `voice speak --read`, through `/shortcuts`.

use super::super::wire::ReadAloudHotkeyState;

settings_dispatch!(
    get_read_aloud_hotkey,
    "get_read_aloud_hotkey",
    get "/settings/read_aloud_hotkey",
    ReadAloudHotkeyState,
    "Read the macOS read-aloud shortcut's keys",
    "Answers with the binding the macOS shortcut listener reads aloud with: the one set, \
or `ctrl+alt+shift+space` (⌃⌥⇧Space) when none is."
);
settings_setter!(
    set_read_aloud_hotkey,
    SetReadAloudHotkeyBody {
        read_aloud_hotkey: String
    },
    "set_read_aloud_hotkey",
    "read_aloud_hotkey",
    "/settings/read_aloud_hotkey",
    ReadAloudHotkeyState,
    "Set the macOS read-aloud shortcut's keys",
    "Sets the binding the macOS shortcut listener reads aloud with: a press speaks the text \
`POST /tts/speak/read` reads, or stops the speech playing. The listener follows the change \
at once.\n\nA binding is written as for `/settings/hotkey`, and refused with \
`400 invalid_value` and the reason for the same keys, and for the keys Dictate has: the \
listener could not tell the two apart. The answer is the binding as stored, written the one \
way the daemon writes it (`ctrl+alt+shift+Space`).",
    "The binding, such as `ctrl+alt+shift+space` or `cmd+shift+KeyE`.",
);
settings_dispatch!(
    clear_read_aloud_hotkey,
    "clear_read_aloud_hotkey",
    delete "/settings/read_aloud_hotkey",
    ReadAloudHotkeyState,
    "Reset the macOS read-aloud shortcut's keys",
    "Goes back to the default binding, `ctrl+alt+shift+space` (⌃⌥⇧Space). Refused with \
`400 invalid_value` while Dictate has those keys.",
    refused = "`invalid_value`: Dictate has the default keys, so they cannot be Read aloud's too.",
);
