// SPDX-License-Identifier: GPL-3.0-only
//! Per-word confidence, from a transcription backend to a post-processor.
//!
//! A backend whose model declares `reports_word_confidence` may send `words`
//! beside its transcript: each word's text, the model's own number for how sure
//! it is of it as a `confidence` from 0 to 1, and maybe the model's other
//! guesses. The number means something else from each model, so the daemon puts
//! it on one scale for every model before a post-processor sees it:
//!
//! 1. [`read_words`] checks what the backend sent, and refuses the whole list
//!    when it is malformed or does not line up with the transcript (the words,
//!    in order, are the transcript split at whitespace). Words are advisory: a
//!    bad list never fails a transcription.
//! 2. [`Words::realign`] carries the words through the daemon's own edits to the
//!    text (the user's corrections, a keep-listening phrase cut off).
//! 3. [`Words::scaled`] puts each number on the model's [`Scale`], for the
//!    post-processor.
//!
//! See `docs/protocol/backend/contract.md`, "Word confidence".

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// The model that heard a transcript's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeardBy {
    /// The backend's `[backend].id`.
    #[serde(rename = "transcription_backend")]
    pub backend: String,
    /// The model's name in that backend.
    #[serde(rename = "transcription_model")]
    pub model: String,
}

/// How the daemon puts one model's numbers on the scale every model shares.
///
/// A word's number, clipped to [`Scale::CLIP`] and `1 - CLIP`, is turned into
/// log-odds, and the model's usual log-odds are taken away: `centre` and
/// `spread` are their mean and standard deviation over every word of the speech
/// the model was measured on. On the result, 0 is the model's usual sureness,
/// and minus 1 is one spread less sure than usual, whichever model heard the
/// word.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    /// The mean of the model's log-odds.
    pub centre: f64,
    /// Their standard deviation.
    pub spread: f64,
}

impl Scale {
    /// How close to 0 and to 1 a number may come before it is clipped: nearer
    /// than this, a model's numbers say nothing more, and the log-odds of 0
    /// and 1 are infinite.
    pub const CLIP: f64 = 1e-4;

    /// The scale on which a number is its own clipped log-odds: what the
    /// daemon asks a model's words on while it measures the model.
    pub const LOG_ODDS: Self = Self::new(0.0, 1.0);

    /// The scale of a model whose log-odds have this `centre` and `spread`.
    #[must_use]
    pub const fn new(centre: f64, spread: f64) -> Self {
        Self { centre, spread }
    }

    /// `confidence`, the model's own number, on the shared scale.
    #[must_use]
    pub fn scaled(self, confidence: f64) -> f64 {
        (log_odds(confidence) - self.centre) / self.spread
    }
}

/// The log-odds of `confidence`, clipped to [`Scale::CLIP`] and `1 - CLIP`.
fn log_odds(confidence: f64) -> f64 {
    let p = confidence.clamp(Scale::CLIP, 1.0 - Scale::CLIP);
    (p / (1.0 - p)).ln()
}

/// Running sums of the clipped log-odds of a model's numbers: all that
/// measuring a model keeps. Never the words.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LogOddsSums {
    /// How many numbers were added.
    pub count: u64,
    /// The sum of their log-odds.
    pub sum: f64,
    /// The sum of the squares of their log-odds.
    pub sum_of_squares: f64,
}

impl LogOddsSums {
    /// Add `confidence`, a model's own number for one word.
    pub fn add(&mut self, confidence: f64) {
        let z = log_odds(confidence);
        self.count += 1;
        self.sum += z;
        self.sum_of_squares += z * z;
    }

    /// The model's scale: the mean of the log-odds as its `centre`, and their
    /// standard deviation as its `spread`. `None` with fewer than two numbers,
    /// or numbers that are all alike, which have no spread to divide by.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "a count of words is far below 2^52"
    )]
    pub fn scale(&self) -> Option<Scale> {
        if self.count < 2 {
            return None;
        }
        let n = self.count as f64;
        let centre = self.sum / n;
        let variance = (self.sum_of_squares / n - centre * centre).max(0.0);
        let spread = variance.sqrt();
        (spread.is_finite() && spread > 1e-9).then_some(Scale::new(centre, spread))
    }
}

/// The words of one transcript, the model that heard them and the scale its
/// numbers go on.
#[derive(Debug, Clone, PartialEq)]
pub struct Words {
    /// The model that transcribed them.
    pub heard_by: HeardBy,
    /// The scale that model's numbers go on.
    pub scale: Scale,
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
            scale: self.scale,
        })
    }

    /// The words as a post-processor gets them: each number on the model's
    /// scale.
    #[must_use]
    pub fn scaled(&self) -> ScaledWords {
        let words = self
            .words
            .iter()
            .map(|word| ScaledWord {
                text: word.text.clone(),
                scaled_confidence: self.scale.scaled(word.confidence),
                alternatives: word.alternatives.clone(),
            })
            .collect();
        ScaledWords {
            heard_by: self.heard_by.clone(),
            words,
        }
    }
}

/// One word of a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    /// The word as it appears in the transcript, punctuation attached.
    pub text: String,
    /// The model's own number for how sure it is of it, from 0 to 1.
    pub confidence: f64,
    /// The model's other guesses, likeliest first, without the punctuation the
    /// word carries.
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

/// The words of one transcript as a post-processor gets them, with the model
/// that heard them: what a `POST /v1/process` request carries beside the text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScaledWords {
    /// The model that transcribed them.
    #[serde(flatten)]
    pub heard_by: HeardBy,
    /// One per whitespace-separated word of the transcript, in order.
    pub words: Vec<ScaledWord>,
}

/// One word of a transcript, its number on the shared [`Scale`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScaledWord {
    /// The word as it appears in the transcript, punctuation attached.
    pub text: String,
    /// How sure the model is of it, on the shared scale: 0 is the model's
    /// usual sureness, minus 1 one spread less sure than usual.
    pub scaled_confidence: f64,
    /// The model's other guesses, likeliest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
}

/// Whether a model reports word confidence, how far the daemon is with its
/// scale, and whether the user lets it be used:
/// `GET /stt/pipeline/{stage}/model/{model}/word_confidence`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelWordConfidence {
    /// Whether the model reports word confidence: its manifest declares
    /// `reports_word_confidence`.
    pub reported: bool,
    /// How far the daemon is with measuring the model's scale. Only a
    /// measured model gives a post-processor words. Present only for a model
    /// that reports word confidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<ScaleState>,
    /// While the model is measured: how many clips of the reference it has
    /// heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clips_done: Option<usize>,
    /// While the model is measured: how many clips the reference has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_clips: Option<usize>,
    /// Whether the model's word confidence is used. Present only for a model
    /// that reports it: another has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// How far the daemon is with a model's scale: the two numbers it measures
/// the model's word confidence for, once, on public speech it ships.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaleState {
    /// Not measured yet. The model gives a post-processor no words.
    NotMeasured,
    /// Being measured. The model gives a post-processor no words until it is
    /// done.
    Measuring,
    /// Measured: the model's words reach a post-processor on its scale.
    Measured,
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
/// is `transcription`, from the model `heard_by`, whose numbers go on `scale`:
/// `Ok(None)` when it carries no `words`, and [`Rejected`] when they must be
/// dropped.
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
    scale: Scale,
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
    Ok(Some(Words {
        heard_by,
        scale,
        words,
    }))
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
