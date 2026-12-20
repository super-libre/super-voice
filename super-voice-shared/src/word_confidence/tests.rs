// SPDX-License-Identifier: GPL-3.0-only
//! Reading a backend's words and carrying them through an edit of the text.

use serde_json::{Value, json};

use super::{HeardBy, MAX_WORDS, Rejected, Word, WordConfidence, Words, aligns, realign};

fn heard_by(kind: WordConfidence) -> HeardBy {
    HeardBy {
        kind,
        backend: "app.x.asr".to_string(),
        model: "asr".to_string(),
    }
}

/// [`super::read_words`] from a model whose confidence is raw.
fn read_words(response: &Value, transcription: &str) -> Result<Option<Words>, Rejected> {
    super::read_words(response, transcription, heard_by(WordConfidence::Raw))
}

fn sure(text: &str, confidence: f64) -> Word {
    Word {
        confidence,
        ..Word::certain(text)
    }
}

fn texts(words: &[Word]) -> Vec<&str> {
    words.iter().map(|w| w.text.as_str()).collect()
}

fn confidences(words: &[Word]) -> Vec<f64> {
    words.iter().map(|w| w.confidence).collect()
}

/// The contract's example goes to a post-processor as the backend sent it,
/// with what its numbers are.
#[test]
fn words_go_on_as_they_came() {
    let words = json!([
        { "text": "Ship", "confidence": 0.998_765 },
        { "text": "the", "confidence": 0.999 },
        { "text": "Kokoro", "confidence": 0.31, "alternatives": ["cocoa", "Corolla"] },
        { "text": "build.", "confidence": 1 }
    ]);
    let response = json!({
        "status": "success", "transcription": "Ship the Kokoro build.", "words": words
    });
    for (kind, spelled) in [
        (WordConfidence::Calibrated, "calibrated"),
        (WordConfidence::Raw, "raw"),
    ] {
        let read = super::read_words(&response, "Ship the Kokoro build.", heard_by(kind))
            .expect("valid")
            .expect("present");
        assert!(read.aligns_with("Ship the Kokoro build."));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            json!({
                "word_confidence": spelled,
                "transcription_backend": "app.x.asr",
                "transcription_model": "asr",
                "words": [
                    { "text": "Ship", "confidence": 0.998_765 },
                    { "text": "the", "confidence": 0.999 },
                    { "text": "Kokoro", "confidence": 0.31, "alternatives": ["cocoa", "Corolla"] },
                    { "text": "build.", "confidence": 1.0 }
                ]
            })
        );
    }
}

/// An old backend sends no words, and nothing changes.
#[test]
fn no_words_is_no_words() {
    assert_eq!(
        read_words(&json!({ "transcription": "hi" }), "hi"),
        Ok(None)
    );
    assert_eq!(
        read_words(&json!({ "transcription": "hi", "words": null }), "hi"),
        Ok(None)
    );
    // An empty list is valid only for a transcript with no words.
    let empty = json!({ "transcription": "", "words": [] });
    assert!(read_words(&empty, "  ").unwrap().unwrap().words.is_empty());
    assert_eq!(read_words(&empty, "hi"), Err(Rejected::Misaligned));
}

/// Words that are not the transcript split at whitespace are dropped: a
/// missing word, an extra one, punctuation split off, a changed word.
#[test]
fn misaligned_words_are_dropped() {
    let with = |words: &[&str]| {
        let words: Vec<_> = words
            .iter()
            .map(|w| json!({ "text": w, "confidence": 0.9 }))
            .collect();
        json!({ "words": words })
    };
    for words in [
        &["Ship", "it,"][..],
        &["Ship", "it,", "now.", "please"],
        &["Ship", "it", ",", "now."],
        &["ship", "it,", "now."],
        &["Ship it,", "now."],
    ] {
        assert_eq!(
            read_words(&with(words), "Ship it, now."),
            Err(Rejected::Misaligned),
            "{words:?}"
        );
    }
    let aligned = with(&["Ship", "it,", "now."]);
    assert!(
        read_words(&aligned, "  Ship  it,\nnow. ")
            .unwrap()
            .is_some()
    );
}

/// `words` is a list of words with a text and a confidence that is a number,
/// or it is dropped whole: one bad word points to a broken backend.
#[test]
fn malformed_lists_are_dropped() {
    assert_eq!(
        read_words(&json!({ "words": "hi" }), "hi"),
        Err(Rejected::NotAList)
    );
    for bad in [
        json!({ "text": "hi" }),
        json!({ "confidence": 0.5 }),
        json!({ "text": "hi", "confidence": "0.5" }),
        json!({ "text": "hi", "score": 0.5 }),
        // What a NaN is read as: JSON cannot write one.
        json!({ "text": "hi", "confidence": null }),
        json!("hi"),
    ] {
        assert_eq!(
            read_words(&json!({ "words": [bad] }), "hi"),
            Err(Rejected::Malformed(0)),
            "{bad}"
        );
    }
}

/// Confidence out of range is clamped, not refused.
#[test]
fn confidence_is_clamped() {
    let response = json!({ "words": [
        { "text": "a", "confidence": -0.2 }, { "text": "b", "confidence": 1.7 },
        { "text": "c", "confidence": 0.5 }
    ] });
    let words = read_words(&response, "a b c").unwrap().unwrap();
    assert_eq!(confidences(&words.words), [0.0, 1.0, 0.5]);
}

/// At most three alternatives, none empty, none a repeat, none the word
/// itself whatever its case or punctuation; the order is kept. One that is not
/// a string is passed over.
#[test]
fn alternatives_are_trimmed() {
    let response = json!({ "words": [
        { "text": "Kokoro,", "confidence": 0.4, "alternatives": [
            "cocoa", "", "KOKORO", "kokoro,", "Cocoa", 7, { "text": "cacao" }, " Corolla ",
            "koto", "cocoon"
        ] }
    ] });
    let words = read_words(&response, "Kokoro,").unwrap().unwrap();
    assert_eq!(words.words[0].alternatives, ["cocoa", "Corolla", "koto"]);
}

/// More words than a response may carry drops the list.
#[test]
fn too_many_words_are_dropped() {
    let words = vec![json!({ "text": "a", "confidence": 0.5 }); MAX_WORDS + 1];
    let text = vec!["a"; MAX_WORDS + 1].join(" ");
    assert_eq!(
        read_words(&json!({ "words": words }), &text),
        Err(Rejected::TooMany(MAX_WORDS + 1))
    );
}

/// A user correction rewrites a word: the words around it keep their
/// confidence, and there is no doubt about the word the user wrote, be it only
/// in another case.
#[test]
fn realign_through_a_correction() {
    let old = vec![
        sure("ask", 0.9),
        sure("clawed", 0.3),
        sure("code", 0.4),
        sure("about", 0.95),
        sure("it.", 0.8),
    ];
    let new = realign(&old, "ask Claude Code about it.").unwrap();
    assert_eq!(texts(&new), ["ask", "Claude", "Code", "about", "it."]);
    assert_eq!(confidences(&new), [0.9, 1.0, 1.0, 0.95, 0.8]);

    // A correction that merges two words into one term.
    let old = vec![sure("use", 0.9), sure("cube", 0.5), sure("CL", 0.6)];
    let new = realign(&old, "use CubeCL").unwrap();
    assert_eq!(texts(&new), ["use", "CubeCL"]);
    assert_eq!(confidences(&new), [0.9, 1.0]);

    // One that splits a word.
    let old = vec![sure("superstt", 0.5), sure("rocks", 0.9)];
    let new = realign(&old, "super stt rocks").unwrap();
    assert_eq!(confidences(&new), [1.0, 1.0, 0.9]);
}

/// Cutting a phrase off the end, and its punctuation with it, keeps the
/// confidence of what is left.
#[test]
fn realign_through_a_cut() {
    let old = vec![
        sure("Rename", 0.9),
        sure("the", 0.95),
        sure("module,", 0.7),
        sure("hang", 0.8),
        sure("on.", 0.8),
    ];
    let new = realign(&old, "Rename the module").unwrap();
    assert_eq!(texts(&new), ["Rename", "the", "module"]);
    assert_eq!(confidences(&new), [0.9, 0.95, 0.7]);
    assert!(aligns(&new, "Rename the module"));
}

/// Unchanged text keeps everything, guesses included, and an empty text keeps
/// nothing.
#[test]
fn realign_unchanged_and_empty() {
    let mut w = sure("hi", 0.5);
    w.alternatives = vec!["high".to_string()];
    let old = vec![w, sure("there", 0.6)];
    assert_eq!(realign(&old, "hi there").unwrap(), old);
    assert!(realign(&old, "  ").unwrap().is_empty());
}

/// Repeated words align to the right occurrence.
#[test]
fn realign_with_repeats() {
    let old = vec![
        sure("the", 0.1),
        sure("cat", 0.2),
        sure("the", 0.3),
        sure("hat", 0.4),
    ];
    let new = realign(&old, "the cat sat the hat").unwrap();
    assert_eq!(confidences(&new), [0.1, 0.2, 1.0, 0.3, 0.4]);
}

/// An edit too large to follow gives the words up: calling every word of it
/// certain would be a guess.
#[test]
fn realign_gives_up_on_a_huge_edit() {
    let old: Vec<Word> = (0..1100).map(|i| sure(&format!("a{i}"), 0.5)).collect();
    let text: Vec<String> = (0..1100).map(|i| format!("b{i}")).collect();
    assert_eq!(realign(&old, &text.join(" ")), None);
}
