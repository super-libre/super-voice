// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/stop_after_silence` — milliseconds the user stays silent, after
//! speaking, before a recording that listens for silence stops by itself.

settings_getter!(
    get_stop_after_silence -> u32, "/settings/stop_after_silence", "get_stop_after_silence",
    |resp| resp.stop_after_silence_ms.unwrap_or(3_000)
);
settings_setter!(
    set_stop_after_silence,
    after_ms: u32,
    "/settings/stop_after_silence",
    "after_ms",
    "set_stop_after_silence"
);
