// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/assistants_muted` — whether the user muted every assistant.

settings_getter!(
    get_assistants_muted -> bool,
    "/settings/assistants_muted",
    "get_assistants_muted",
    |resp| resp.assistants_muted.unwrap_or(false)
);
settings_setter!(
    set_assistants_muted,
    enabled: bool,
    "/settings/assistants_muted",
    "enabled",
    "set_assistants_muted"
);
