// SPDX-License-Identifier: GPL-3.0-only
use super::super::wire::AssistantsMutedState;

settings_toggle!(
    set_assistants_muted,
    AssistantsMutedBody,
    "set_assistants_muted",
    "/settings/assistants_muted",
    AssistantsMutedState,
    "Mute or unmute every assistant",
    "When on, every session of every assistant, and of every key made by hand, stays \
quiet as a muted session does: `speak` says nothing, a `listen` with a question is \
refused, a reply is not read aloud, and nothing is announced. What the user asks to \
hear, like Talk or a reply read again, still plays. Turning it on stops the speech the \
sessions are making now. `GET /assistants` says it as a top-level `muted`, and the \
`assistants` topic says `assistants_changed`. Off by default."
);
settings_dispatch!(
    get_assistants_muted,
    "get_assistants_muted",
    get "/settings/assistants_muted",
    AssistantsMutedState,
    "Read whether every assistant is muted",
    "Answers with the current state, off by default."
);
