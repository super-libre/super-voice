// SPDX-License-Identifier: GPL-3.0-only
//! Per-word confidence, from a transcription backend to a post-processor.
//!
//! A backend may send `words` beside its transcript: each word's text, how sure
//! the model is of it as a `confidence` from 0 to 1, and maybe the model's
//! other guesses. What the number is, the model's manifest says
//! ([`WordConfidence`]): the measured chance that the word is right, or the
//! model's own number. The daemon passes the words on as they came, with that
//! kind and the model they came from, and converts nothing:
//!
//! 1. [`read_words`] checks what the backend sent, and refuses the whole list
//!    when it is malformed or does not line up with the transcript (the words,
//!    in order, are the transcript split at whitespace). Words are advisory: a
//!    bad list never fails a transcription.
//! 2. [`Words::realign`] carries the words through the daemon's own edits to the
//!    text (the user's corrections, a keep-listening phrase cut off).
//!
//! See `docs/protocol/backend/contract.md`, "Word confidence".

use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use super_voice_registry_types::manifest::WordConfidence;

/// The most words one response may carry. A take is never this long, and the
/// limit bounds what a broken backend can make the daemon hold.
pub const MAX_WORDS: usize = 10_000;

/// The most guesses kept for one word.
pub const MAX_ALTERNATIVES: usize = 3;

/// A transcript, and the words a backend sent for it, already checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    /// What was said.
    pub text: String,
    /// Its words, when the backend sent a list that passed [`read_words`].
    pub words: Option<Words>,
}

impl Transcript {
    /// A transcript with no word information.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            words: None,
        }
    }
}

/// The model that heard a transcript's words, and what it declares their
/// confidence to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeardBy {
    /// What each word's number is.
    #[serde(rename = "word_confidence")]
    pub kind: WordConfidence,
    /// The backend's `[backend].id`.
    #[serde(rename = "transcription_backend")]
    pub backend: String,
    /// The model's name in that backend.
    #[serde(rename = "transcription_model")]
    pub model: String,
}

/// The words of one transcript and the model that heard them: what a
/// `POST /v1/process` request carries beside the text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Words {
    /// The model that transcribed them.
    #[serde(flatten)]
    pub heard_by: HeardBy,
    /// One per whitespace-separated word of the transcript, in order.
    pub words: Vec<Word>,
}

impl Words {
    /// Whether the words line up with `text`: in order, they are `text` split
    /// at whitespace.
    #[must_use]
    pub fn aligns_with(&self, text: &str) -> bool {
        aligns(&self.words, text)
    }

    /// The words carried over to `text`, an edit of the text they came from
    /// (see [`realign`]).
    #[must_use]
    pub fn realign(&self, text: &str) -> Option<Self> {
        let words = realign(&self.words, text)?;
        Some(Self {
            words,
            heard_by: self.heard_by.clone(),
        })
    }
}

/// One word of a transcript.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Word {
    /// The word as it appears in the transcript, punctuation attached.
    pub text: String,
    /// How sure the model is of it, from 0 to 1.
    pub confidence: f64,
    /// The model's other guesses, likeliest first, without the punctuation the
    /// word carries.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
}

impl Word {
    /// A word there is no doubt about: one the user wrote.
    #[must_use]
    pub fn certain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            confidence: 1.0,
            alternatives: Vec::new(),
        }
    }
}

/// One model's word confidence, and whether the user lets a raw one be used:
/// `GET /stt/pipeline/{stage}/model/{model}/word_confidence`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelWordConfidence {
    /// What the confidence the model puts on each word is.
    pub kind: WordConfidence,
    /// Whether the model's raw confidence is used. Present only for a raw
    /// model: a calibrated one has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_raw: Option<bool>,
}

/// Why a backend's word list was dropped. The transcript is kept either way.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Rejected {
    #[error("`words` is not a list")]
    NotAList,
    #[error("word {0} has no text, or no confidence that is a number")]
    Malformed(usize),
    #[error("{0} words, more than the {MAX_WORDS} a response may carry")]
    TooMany(usize),
    #[error("the words do not line up with the transcript")]
    Misaligned,
}

/// Whether `words`, in order, are `text` split at whitespace.
fn aligns(words: &[Word], text: &str) -> bool {
    words
        .iter()
        .map(|w| w.text.as_str())
        .eq(text.split_whitespace())
}

/// The checked words of a transcription result `response`, whose transcript
/// is `transcription`, from the model `heard_by`: `Ok(None)` when it carries
/// no `words`, and [`Rejected`] when they must be dropped.
///
/// Applies the contract's checks: `words` is a list of at most [`MAX_WORDS`],
/// each with a text and a numeric confidence, which is clamped to 0 to 1, and
/// they line up with the transcript. A word's alternatives are trimmed to
/// [`MAX_ALTERNATIVES`], without empty ones, repeats, or the word itself.
///
/// # Errors
/// [`Rejected`] names why the whole list was dropped.
pub fn read_words(
    response: &Value,
    transcription: &str,
    heard_by: HeardBy,
) -> Result<Option<Words>, Rejected> {
    let listed = match response.get("words") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(listed)) => listed,
        Some(_) => return Err(Rejected::NotAList),
    };
    if listed.len() > MAX_WORDS {
        return Err(Rejected::TooMany(listed.len()));
    }
    let mut words = Vec::with_capacity(listed.len());
    for (i, entry) in listed.iter().enumerate() {
        let text = entry.get("text").and_then(Value::as_str);
        let confidence = entry.get("confidence").and_then(Value::as_f64);
        let (Some(text), Some(confidence)) = (text, confidence) else {
            return Err(Rejected::Malformed(i));
        };
        words.push(Word {
            text: text.to_string(),
            confidence: confidence.clamp(0.0, 1.0),
            alternatives: read_alternatives(entry, text),
        });
    }
    if !aligns(&words, transcription) {
        return Err(Rejected::Misaligned);
    }
    Ok(Some(Words { heard_by, words }))
}

/// A word's alternatives, kept in order: at most [`MAX_ALTERNATIVES`], none
/// empty, none a repeat, none the word itself (compared without case, and
/// without the word's punctuation).
fn read_alternatives(entry: &Value, word: &str) -> Vec<String> {
    let Some(listed) = entry.get("alternatives").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = vec![
        String::new(),
        word.to_lowercase(),
        bare(word).to_lowercase(),
    ];
    let mut kept = Vec::new();
    for text in listed.iter().filter_map(Value::as_str).map(str::trim) {
        if kept.len() == MAX_ALTERNATIVES {
            break;
        }
        let lower = text.to_lowercase();
        if !seen.contains(&lower) {
            seen.push(lower);
            kept.push(text.to_string());
        }
    }
    kept
}

/// A word without the punctuation around it. One of punctuation alone is kept
/// as it is.
fn bare(word: &str) -> &str {
    let trimmed = word.trim_matches(|c: char| !c.is_alphanumeric());
    if trimmed.is_empty() { word } else { trimmed }
}

/// The most cells the alignment in [`realign`] fills for the changed middle
/// of a text. Past it, the words are given up rather than the time spent.
const MAX_ALIGN_CELLS: usize = 1 << 20;

/// `words`, carried over to `text`, an edit of the text they came from, or
/// `None` when the edit is too large to follow.
///
/// The words of `text` are aligned to the old ones by edit distance, comparing
/// them without the punctuation around them, which a cut can take with it. A
/// word that lines up with an old word equal to it keeps that word's
/// confidence and guesses. One that does not, in its case alone even, is a word
/// a user correction wrote: the user said how it is spelled, so there is
/// [no doubt](Word::certain) about it. Old words with nothing left of them are
/// dropped. The result always lines up with `text`.
fn realign(words: &[Word], text: &str) -> Option<Vec<Word>> {
    let new: Vec<&str> = text.split_whitespace().collect();
    if aligns(words, text) {
        return Some(words.to_vec());
    }
    let old_bare: Vec<&str> = words.iter().map(|w| bare(&w.text)).collect();
    let new_bare: Vec<&str> = new.iter().map(|w| bare(w)).collect();

    // Most edits touch a few words, so the common ends are matched first and
    // only the changed middle is aligned.
    let prefix = old_bare
        .iter()
        .zip(&new_bare)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old_bare[prefix..]
        .iter()
        .rev()
        .zip(new_bare[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_mid = prefix..old_bare.len() - suffix;
    let new_mid = prefix..new_bare.len() - suffix;

    let carried = |old: usize, new_word: &str| Word {
        text: new_word.to_string(),
        ..words[old].clone()
    };
    let mut out = Vec::with_capacity(new.len());
    for (i, word) in new.iter().enumerate().take(prefix) {
        out.push(carried(i, word));
    }
    let matches = align_middle(&old_bare[old_mid.clone()], &new_bare[new_mid.clone()])?;
    for (j, word) in new[new_mid.clone()].iter().enumerate() {
        out.push(match matches[j] {
            Some(i) => carried(old_mid.start + i, word),
            None => Word::certain(*word),
        });
    }
    for k in 0..suffix {
        let word = new[new_mid.end + k];
        out.push(carried(old_mid.end + k, word));
    }
    Some(out)
}

/// For each word of `new`, the index of the word of `old` it lines up with
/// and equals, by a minimum edit-distance alignment; `None` where it does not.
/// No answer at all past [`MAX_ALIGN_CELLS`].
fn align_middle(old: &[&str], new: &[&str]) -> Option<Vec<Option<usize>>> {
    let (n, m) = (old.len(), new.len());
    let mut matched = vec![None; m];
    if n == 0 || m == 0 {
        return Some(matched);
    }
    if (n + 1).saturating_mul(m + 1) > MAX_ALIGN_CELLS {
        return None;
    }
    // cost[i][j]: the edits that turn old[..i] into new[..j].
    let width = m + 1;
    let mut cost = vec![0usize; (n + 1) * width];
    for i in 0..=n {
        cost[i * width] = i;
    }
    for (j, cell) in cost.iter_mut().enumerate().take(width) {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let keep = cost[(i - 1) * width + j - 1] + usize::from(old[i - 1] != new[j - 1]);
            let drop_old = cost[(i - 1) * width + j] + 1;
            let add_new = cost[i * width + j - 1] + 1;
            cost[i * width + j] = keep.min(drop_old).min(add_new);
        }
    }
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        let same = old[i - 1] == new[j - 1];
        if cost[i * width + j] == cost[(i - 1) * width + j - 1] + usize::from(!same) {
            if same {
                matched[j - 1] = Some(i - 1);
            }
            i -= 1;
            j -= 1;
        } else if cost[i * width + j] == cost[(i - 1) * width + j] + 1 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    Some(matched)
}

#[cfg(test)]
mod tests;
