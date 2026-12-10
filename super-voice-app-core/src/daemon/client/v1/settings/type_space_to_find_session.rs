// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/type_space_to_find_session` — whether a shortcut dictation types
//! a space to find the assistant session the user is in.

settings_getter!(
    get_type_space_to_find_session -> bool,
    "/settings/type_space_to_find_session",
    "get_type_space_to_find_session",
    |resp| resp.type_space_to_find_session.unwrap_or(true)
);
settings_setter!(
    set_type_space_to_find_session,
    enabled: bool,
    "/settings/type_space_to_find_session",
    "enabled",
    "set_type_space_to_find_session"
);
