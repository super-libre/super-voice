// SPDX-License-Identifier: GPL-3.0-only
//! Saying the user's words the way they asked: the third step a text takes
//! on its way to a backend, after [`normalize`](super::normalize) and
//! [`chunk`](super::chunk).
//!
//! # Why per chunk
//!
//! A pronunciation is a whole word or phrase, so it can only be found in text
//! that holds the whole of it. A delta from a streaming producer does not:
//! `kube` may arrive in one and `ctl` in the next, and the normalizer's output
//! is cut wherever its input was. A chunk does. The chunker only cuts where a
//! sentence or a line ends, so a word or phrase without a sentence end inside
//! it is always whole in one chunk, however the text was streamed in, and the
//! streaming and one-shot paths, which chunk alike, pronounce alike too. The
//! one cut that is not at a boundary is a single sentence longer than the
//! model takes, broken between words; a phrase spanning that break is not
//! found. A single word always is.
//!
//! After normalizing, too: the rules match the words as they will be spoken,
//! with markup gone, so `` `kubectl` `` and `**kubectl**` are found as
//! `kubectl` is.
//!
//! A chunk can grow: `kubectl` said as `cube control` is longer. When that
//! takes it past the model's limit, it is split again at its own sentence or
//! word breaks, as the chunker would have.

use std::borrow::Cow;

use super::chunk::{ChunkPolicy, Chunker};
use crate::word_rules::WordReplacer;

/// `chunk` with the pronunciations applied, as the pieces to synthesize: one,
/// or more when the pronunciations took it past the model's limit.
#[must_use]
pub fn said_as(pronunciations: &WordReplacer, policy: ChunkPolicy, chunk: &str) -> Vec<String> {
    let spoken = pronunciations.apply(chunk);
    match policy.max_chars {
        Some(max) if matches!(spoken, Cow::Owned(_)) && spoken.chars().count() > max => {
            let mut chunker = Chunker::new(ChunkPolicy {
                max_chars: Some(max),
                first_chunk_chars: 0,
            });
            let mut pieces = chunker.push(&spoken);
            pieces.extend(chunker.finish());
            pieces
        }
        _ => vec![spoken.into_owned()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super_voice_shared::models::word_rules::PronunciationRule;

    fn rules(pairs: &[(&str, &str)]) -> WordReplacer {
        let rules: Vec<PronunciationRule> = pairs
            .iter()
            .map(|(written, said_as)| PronunciationRule {
                written: (*written).into(),
                said_as: (*said_as).into(),
            })
            .collect();
        WordReplacer::new(&rules)
    }

    /// The whole path a streamed text takes, cut into deltas of `size`
    /// characters.
    fn spoken(text: &str, size: usize, words: &WordReplacer, policy: ChunkPolicy) -> Vec<String> {
        let mut normalizer = super::super::normalize::Normalizer::new();
        let mut chunker = Chunker::new(policy);
        let mut chunks = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        for delta in chars.chunks(size) {
            let delta: String = delta.iter().collect();
            chunks.extend(chunker.push(&normalizer.push(&delta)));
        }
        chunks.extend(chunker.push(&normalizer.finish()));
        chunks.extend(chunker.finish());
        chunks
            .iter()
            .flat_map(|chunk| said_as(words, policy, chunk))
            .collect()
    }

    #[test]
    fn a_word_is_said_however_the_text_was_streamed() {
        let words = rules(&[("kubectl", "cube control"), ("nginx", "engine x")]);
        let text = "Run `kubectl` first. Then restart **nginx** and check kubectl again.";
        let whole = spoken(text, usize::MAX, &words, ChunkPolicy::default());
        let joined = whole.join(" ");
        assert!(joined.contains("Run cube control first."), "{joined}");
        assert!(joined.contains("restart engine x"), "{joined}");
        assert!(!joined.contains("kubectl"), "{joined}");
        for size in [1, 2, 3, 5, 7] {
            assert_eq!(
                spoken(text, size, &words, ChunkPolicy::default()),
                whole,
                "deltas of {size}"
            );
        }
    }

    #[test]
    fn a_chunk_grown_past_the_limit_is_split_again() {
        let words = rules(&[("k8s", "kubernetes, the container orchestrator,")]);
        let policy = ChunkPolicy {
            max_chars: Some(40),
            first_chunk_chars: 0,
        };
        let pieces = said_as(&words, policy, "Deploy to k8s now.");
        assert!(pieces.len() > 1, "{pieces:?}");
        assert!(pieces.iter().all(|p| p.chars().count() <= 40), "{pieces:?}");
        assert_eq!(
            pieces.join(" "),
            "Deploy to kubernetes, the container orchestrator, now."
        );
    }

    #[test]
    fn no_rules_leave_the_chunk_as_it_is() {
        let policy = ChunkPolicy {
            max_chars: Some(5),
            first_chunk_chars: 0,
        };
        // Already the chunker's to keep within the limit: untouched here.
        assert_eq!(
            said_as(&WordReplacer::default(), policy, "Hello there."),
            ["Hello there."]
        );
    }
}
