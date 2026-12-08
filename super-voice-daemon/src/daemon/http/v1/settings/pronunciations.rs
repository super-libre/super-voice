// SPDX-License-Identifier: GPL-3.0-only
use super::super::wire::PronunciationsState;
use super_voice_shared::models::word_rules::PronunciationRule;

settings_setter!(
    set_pronunciations,
    SetPronunciationsBody { pronunciations: Vec<PronunciationRule> },
    "set_pronunciations",
    "pronunciations",
    "/settings/pronunciations",
    PronunciationsState,
    "Set how to say words",
    "Replaces the list of pronunciations: words or phrases as they are written \
(`written`), and how to say them (`said_as`). Every text Super Voice speaks has them \
applied before synthesis: `/tts/speak`, its stream, the read-aloud shortcut and \
`/tts/synthesize`. A rule matches whole words or phrases, without regard to case, after \
markup is stripped; where two rules match at the same place, the longer wins. An \
utterance already speaking keeps the list it began with.

Each side is trimmed, and a rule missing either side, or looking for the same words as \
an earlier rule, is dropped; the answer is the list as stored. At most 500 rules, each \
side at most 200 characters; more is a `400`. An empty list clears them.",
    "Every rule, in order. Replaces the stored list.",
);
settings_dispatch!(
    get_pronunciations,
    "get_pronunciations",
    get "/settings/pronunciations",
    PronunciationsState,
    "Read how to say words",
    "Answers with the pronunciations applied to every text spoken, in order."
);
