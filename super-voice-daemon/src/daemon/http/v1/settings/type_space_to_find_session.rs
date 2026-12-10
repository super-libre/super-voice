// SPDX-License-Identifier: GPL-3.0-only
use super::super::wire::TypeSpaceToFindSessionState;

settings_toggle!(
    set_type_space_to_find_session,
    TypeSpaceToFindSessionBody,
    "set_type_space_to_find_session",
    "/settings/type_space_to_find_session",
    TypeSpaceToFindSessionState,
    "Turn typing a space to find the assistant session on or off",
    "When on, a dictation started with Super Voice's shortcut types a space into the \
focused window as the microphone opens. The assistant session whose prompt box has \
the focus claims the dictation on that key, so it is heard with that session's context \
and sent there, and the space is erased. When no session claims it within a second, \
the space is erased then. Recording does not wait for it. Selected text is replaced by the \
space, and in a window that is not a text field Space may act, such as scrolling a \
page. On by default."
);
settings_dispatch!(
    get_type_space_to_find_session,
    "get_type_space_to_find_session",
    get "/settings/type_space_to_find_session",
    TypeSpaceToFindSessionState,
    "Read whether a dictation types a space to find the assistant session",
    "Answers with the current state, on by default. Off finds the session from the \
user's last key in an assistant's prompt box alone."
);
