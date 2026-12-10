// SPDX-License-Identifier: GPL-3.0-only
use super::super::wire::CorrectionsState;
use super_voice_shared::models::word_rules::CorrectionRule;

settings_setter!(
    set_corrections,
    SetCorrectionsBody { corrections: Vec<CorrectionRule> },
    "set_corrections",
    "corrections",
    "/settings/corrections",
    CorrectionsState,
    "Set how to write words the model mishears",
    "Replaces the list of corrections: words or phrases the transcription model keeps \
mishearing (`heard`), and how to write them (`written`). Every transcript has them \
applied, its live previews and its final text, before the post-processor and before \
anything is typed or answered. A rule matches whole words or phrases, without regard to \
case, and its `written` goes in exactly as given; where two rules match at the same \
place, the longer wins.

An empty `written` takes the words out, with the space they leave; where they \
started a sentence with a capital, the word now starting it gets one. Each side is \
trimmed, and a rule with no `heard`, or looking for the same words as an earlier rule, \
is dropped; the answer is the list as stored. At most 500 rules, each \
side at most 200 characters; more is a `400`. An empty list clears them.",
    "Every rule, in order. Replaces the stored list.",
);
settings_dispatch!(
    get_corrections,
    "get_corrections",
    get "/settings/corrections",
    CorrectionsState,
    "Read how to write words the model mishears",
    "Answers with the corrections applied to every transcript, in order."
);
