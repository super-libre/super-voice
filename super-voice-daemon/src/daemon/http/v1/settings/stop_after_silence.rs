// SPDX-License-Identifier: GPL-3.0-only
use super::super::wire::StopAfterSilenceState;

settings_setter!(
    set_stop_after_silence,
    SetStopAfterSilenceBody { after_ms: u32 },
    "set_stop_after_silence",
    "after_ms",
    "/settings/stop_after_silence",
    StopAfterSilenceState,
    "Set how long a silence stops a recording",
    "Sets how long the user stays silent, after speaking, before a recording stops by \
itself. It applies when the recording stop mode listens for silence (`silence_only` or \
`silence_and_manual`), and from the next recording on.",
    "Milliseconds, from `500` to `60000`. Anything outside that range is a `400`.",
);
settings_dispatch!(
    get_stop_after_silence,
    "get_stop_after_silence",
    get "/settings/stop_after_silence",
    StopAfterSilenceState,
    "Read how long a silence stops a recording",
    "Answers with the silence, in milliseconds, after which a recording that listens \
for silence stops by itself."
);
