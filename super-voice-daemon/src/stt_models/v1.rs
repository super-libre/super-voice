// SPDX-License-Identifier: GPL-3.0-only
//! Shared `/v1/transcribe` request/response plumbing for the backend hosts.
//!
//! The wasm and subprocess hosts differ only in transport (an in-process
//! component invocation vs a Unix-socket HTTP dial). The request-body build and
//! the response parsing were byte-identical in both — and had started to drift —
//! so they live here. Feature-agnostic: compiled whenever either backend is on.

use crate::stt_models::transcribe::ModelInfoData;
use anyhow::{Result, anyhow, bail};
use super_voice_shared::word_confidence::{HeardBy, Transcript, WordConfidence, Words, read_words};

/// Serialize a `/v1/transcribe` request body: `audio` samples embedded as-is at
/// `sample_rate` (the caller resamples first if its transport needs a fixed
/// rate), plus an optional `language` override.
///
/// `words` is the kind of confidence to ask for on each word, the one the model
/// reports, or none. Only a request that asks carries `options.words`, so a
/// request that does not is byte for byte what it was before the field existed.
///
/// # Errors
/// Returns an error if JSON serialization fails (not expected for this shape).
pub(crate) fn build_transcribe_body(
    audio: &[f32],
    sample_rate: u32,
    language: Option<&str>,
    words: WordConfidence,
) -> Result<Vec<u8>> {
    let mut body = serde_json::json!({
        "audio_data": audio,
        "sample_rate": sample_rate,
    });
    if let Some(lang) = language {
        body["language"] = serde_json::Value::String(lang.to_string());
    }
    if words != WordConfidence::None {
        body["options"] = serde_json::json!({ "words": true });
    }
    Ok(serde_json::to_vec(&body)?)
}

/// The `start` frame that opens a realtime session, live or over a whole
/// recording. `language` is left out when there is none, and for `auto`: that
/// is the reserved "detect it" value, which the contract spells as an absent
/// field. `words` is the kind of confidence the `done` frame's words should
/// carry, and the field is left out when none is asked for, so a session that
/// does not ask opens with the frame backends have always been sent.
pub(crate) fn build_start_frame(
    sample_rate: u32,
    language: Option<&str>,
    words: WordConfidence,
) -> String {
    let mut start = serde_json::json!({ "type": "start", "sample_rate": sample_rate });
    if let Some(language) = language.filter(|l| *l != "auto") {
        start["language"] = serde_json::Value::String(language.to_string());
    }
    if words != WordConfidence::None {
        start["words"] = true.into();
    }
    start.to_string()
}

/// Serialize a `/v1/process` request body: the transcript to post-process,
/// plus the optional language it was transcribed in (a post-processor needs it
/// to punctuate or capitalize in the right language), plus its words, what
/// their confidence is and the model they came from, for a post-processor that
/// reads them.
///
/// # Errors
/// Returns an error if JSON serialization fails (not expected for this shape).
pub(crate) fn build_process_body(
    text: &str,
    language: Option<&str>,
    words: Option<&Words>,
) -> Result<Vec<u8>> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        text: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<&'a str>,
        #[serde(flatten)]
        words: Option<&'a Words>,
    }
    Ok(serde_json::to_vec(&Body {
        text,
        language,
        words,
    })?)
}

/// The backend's own error text for a non-`200`, preferring `detail` then
/// `message` and falling back to `fallback`.
///
/// Shared by both response parsers: the extraction is identical and the module
/// exists precisely to keep the two from drifting.
fn backend_error(json: &serde_json::Value, fallback: &str) -> String {
    json.get("detail")
        .and_then(|v| v.as_str())
        .or_else(|| json.get("message").and_then(|v| v.as_str()))
        .unwrap_or(fallback)
        .to_string()
}

/// The JSON a backend sent, with a number JSON cannot write read as `null`.
///
/// Python's `json`, for one, writes a confidence that is not a number as a bare
/// `NaN`, and an infinite one as `Infinity`. Refusing those would lose the
/// transcript they came with; as `null`, such a confidence costs only the words.
///
/// # Errors
/// Returns an error if the bytes are not JSON even so.
pub(crate) fn read_json(json: &[u8]) -> serde_json::Result<serde_json::Value> {
    serde_json::from_slice(json).or_else(|error| {
        non_finite_as_null(json)
            .and_then(|json| serde_json::from_slice(&json).ok())
            .ok_or(error)
    })
}

/// `json` with each bare `NaN`, `Infinity` and `-Infinity` outside a string
/// as `null`, or `None` when it has none.
fn non_finite_as_null(json: &[u8]) -> Option<Vec<u8>> {
    const NON_FINITE: [&[u8]; 3] = [b"NaN", b"-Infinity", b"Infinity"];
    let mut out = Vec::with_capacity(json.len());
    let mut rest = json;
    let mut in_string = false;
    let mut escaped = false;
    let mut found = false;
    while let Some((&byte, after)) = rest.split_first() {
        if !in_string && let Some(after) = NON_FINITE.iter().find_map(|t| rest.strip_prefix(*t)) {
            out.extend_from_slice(b"null");
            rest = after;
            found = true;
            continue;
        }
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = in_string,
            b'"' => in_string = !in_string,
            _ => {}
        }
        out.push(byte);
        rest = after;
    }
    found.then_some(out)
}

/// What a transcription was asked of: the model, and the kind of confidence it
/// was asked for on each word.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Asked<'a> {
    /// The model answering.
    pub(crate) model: &'a ModelInfoData,
    /// The kind it reports, when it was asked for words.
    pub(crate) words: WordConfidence,
}

/// [`parse_transcript`]'s text alone, of a request that asked for words.
#[cfg(test)]
pub(crate) fn parse_transcribe_response(status: u16, resp: &[u8]) -> Result<String> {
    parse_transcript(status, resp, &tests::asked(&tests::model())).map(|t| t.text)
}

/// Parse a `/v1/transcribe` response: the transcript on `200`, with the words
/// the backend sent beside it, checked (see [`transcript_of`]); else the
/// backend's own `detail`/`message` surfaced as the error (it's shown to the
/// user, so prefer it over the raw HTTP body).
///
/// # Errors
/// Returns an error if the body isn't JSON, a `200` is missing `transcription`,
/// or a non-`200` carries a backend error message. Words never fail a
/// transcription.
pub(crate) fn parse_transcript(status: u16, resp: &[u8], asked: &Asked<'_>) -> Result<Transcript> {
    let json = read_json(resp).map_err(|e| anyhow!("parsing backend transcribe response: {e}"))?;
    if status == 200 {
        let text = json["transcription"]
            .as_str()
            .ok_or_else(|| anyhow!("backend response missing transcription"))?;
        Ok(transcript_of(&json, text, asked))
    } else {
        bail!("{}", backend_error(&json, "transcription failed"));
    }
}

/// The transcript `text` of a transcription result `result` (a one-shot body
/// or a realtime `done` frame), with its words when they were asked for and
/// the backend sent a list that passes the contract's checks. A list that
/// fails them is dropped, with one warning naming the backend and why, and the
/// transcript is kept: words are advisory. One that was not asked for is not
/// read at all, so a backend with a `words` of its own from before the
/// contract had one is served as it always was.
pub(crate) fn transcript_of(
    result: &serde_json::Value,
    text: &str,
    asked: &Asked<'_>,
) -> Transcript {
    let words = if asked.words == WordConfidence::None {
        None
    } else {
        let model = asked.model;
        let heard_by = HeardBy {
            kind: asked.words,
            // Only a manifest older than the field has no id.
            backend: model.backend_id.as_ref().unwrap_or(&model.source).clone(),
            model: model.name.clone(),
        };
        read_words(result, text, heard_by).unwrap_or_else(|why| {
            log::warn!(
                "{} of {} sent words the daemon cannot use, so they are dropped: {why}",
                model.name,
                model.source
            );
            None
        })
    };
    Transcript {
        text: text.to_string(),
        words,
    }
}

/// Parse a `/v1/process` response: the processed text on `200`, else the
/// backend's own error message.
///
/// # Errors
/// Returns an error if the body isn't JSON, a `200` is missing `text`, or a
/// non-`200` carries a backend error message.
pub(crate) fn parse_process_response(status: u16, resp: &[u8]) -> Result<String> {
    let json: serde_json::Value = serde_json::from_slice(resp)
        .map_err(|e| anyhow!("parsing backend process response: {e}"))?;
    if status == 200 {
        json["text"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!("backend response missing text"))
    } else {
        bail!("{}", backend_error(&json, "post-processing failed"));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Asked, build_process_body, build_start_frame, build_transcribe_body,
        parse_process_response, parse_transcribe_response, parse_transcript,
    };
    use crate::stt_models::transcribe::ModelInfoData;
    use std::time::Duration;
    use super_voice_shared::word_confidence::{HeardBy, Word, WordConfidence, Words};

    pub(super) fn model() -> ModelInfoData {
        let source = "github.com/x/whisper";
        ModelInfoData::new(
            "whisper-large-v3-turbo",
            source,
            true,
            false,
            Duration::from_secs(1),
        )
        .with_backend_id(Some("app.super-voice.whisper".to_string()))
    }

    /// `model`, asked for words.
    pub(super) fn asked(model: &ModelInfoData) -> Asked<'_> {
        Asked {
            model,
            words: WordConfidence::Raw,
        }
    }

    #[test]
    fn body_embeds_audio_rate_and_optional_language() {
        let with_lang =
            build_transcribe_body(&[0.1, -0.2], 16000, Some("en"), WordConfidence::None).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&with_lang).unwrap();
        assert_eq!(v["sample_rate"], 16000);
        assert_eq!(v["audio_data"].as_array().unwrap().len(), 2);
        assert_eq!(v["language"], "en");

        assert!(v.get("options").is_none(), "no words asked, no options");

        let no_lang = build_transcribe_body(&[], 8000, None, WordConfidence::None).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&no_lang).unwrap();
        assert!(v.get("language").is_none());
    }

    /// Words are asked for in `options.words`, whichever kind the model
    /// reports.
    #[test]
    fn body_asks_for_words_when_wanted() {
        for kind in [WordConfidence::Calibrated, WordConfidence::Raw] {
            let body = build_transcribe_body(&[0.0], 16000, None, kind).unwrap();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["options"], serde_json::json!({ "words": true }));
        }
    }

    /// A backend's words come back checked beside the transcript, of the kind
    /// it was asked for; an old backend's response has none; a list that does
    /// not line up is dropped and the transcript kept.
    #[test]
    fn parse_reads_words_beside_the_transcript() {
        let model = model();
        let asked = asked(&model);
        let t = parse_transcript(
            200,
            br#"{"transcription":"Ship it.",
                 "words":[{"text":"Ship","confidence":0.9},{"text":"it.","confidence":0.4}]}"#,
            &asked,
        )
        .unwrap();
        assert_eq!(t.text, "Ship it.");
        let words = t.words.expect("words");
        assert_eq!(words.heard_by, heard_by());
        assert_eq!(words.words.len(), 2);

        let old = parse_transcript(200, br#"{"transcription":"Ship it."}"#, &asked).unwrap();
        assert_eq!(old, super::Transcript::text("Ship it."));

        for bad in [
            r#"[{"text":"Ship","confidence":0.9}]"#,
            r#"[{"text":"Ship"},{"text":"it."}]"#,
            r#""Ship it.""#,
        ] {
            let body = format!(r#"{{"transcription":"Ship it.","words":{bad}}}"#);
            let t = parse_transcript(200, body.as_bytes(), &asked).unwrap();
            assert_eq!(t, super::Transcript::text("Ship it."), "{bad}");
        }
    }

    #[test]
    fn start_frame_carries_rate_and_optional_language() {
        let frame = |language| {
            serde_json::from_str::<serde_json::Value>(&build_start_frame(
                16000,
                language,
                WordConfidence::None,
            ))
            .unwrap()
        };
        assert_eq!(
            frame(Some("es-MX")),
            serde_json::json!({ "type": "start", "sample_rate": 16000, "language": "es-MX" })
        );
        let none = serde_json::json!({ "type": "start", "sample_rate": 16000 });
        assert_eq!(frame(None), none);
        assert_eq!(frame(Some("auto")), none);
    }

    /// A session asks for words in `words`, beside the language.
    #[test]
    fn start_frame_asks_for_words_when_wanted() {
        let frame: serde_json::Value = serde_json::from_str(&build_start_frame(
            16000,
            Some("fr"),
            WordConfidence::Calibrated,
        ))
        .unwrap();
        assert_eq!(
            frame,
            serde_json::json!({
                "type": "start", "sample_rate": 16000, "language": "fr", "words": true
            })
        );
    }

    /// The model [`model`] describes, as its words name it.
    fn heard_by() -> HeardBy {
        HeardBy {
            kind: WordConfidence::Raw,
            backend: "app.super-voice.whisper".to_string(),
            model: "whisper-large-v3-turbo".to_string(),
        }
    }

    /// A manifest from before backends had an `id` still names its backend,
    /// by its `source`.
    #[test]
    fn a_backend_without_an_id_is_named_by_its_source() {
        let model = model().with_backend_id(None);
        let body = br#"{"transcription":"hi","words":[{"text":"hi","confidence":0.9}]}"#;
        let heard = parse_transcript(200, body, &asked(&model)).unwrap();
        assert_eq!(
            heard.words.unwrap().heard_by.backend,
            "github.com/x/whisper"
        );
    }

    /// Words nobody asked for are not read, so a backend's own `words` from
    /// before the contract had any changes nothing.
    #[test]
    fn words_not_asked_for_are_left_unread() {
        let model = model();
        let asked = Asked {
            words: WordConfidence::None,
            ..asked(&model)
        };
        let t = parse_transcript(
            200,
            br#"{"transcription":"hi","words":[{"text":"hi","confidence":0.9}]}"#,
            &asked,
        )
        .unwrap();
        assert_eq!(t, super::Transcript::text("hi"));
    }

    /// Python writes a confidence that is not a number as a bare `NaN`, which
    /// is not JSON. It costs the words, not the transcript.
    #[test]
    fn a_nan_confidence_never_loses_the_transcript() {
        let model = model();
        let asked = asked(&model);
        for bad in ["NaN", "Infinity", "-Infinity"] {
            let body = format!(
                r#"{{"transcription":"Say \"NaN\" now.",
                    "words":[{{"text":"Say","confidence":{bad}}},
                             {{"text":"\"NaN\"","confidence":0.5}},
                             {{"text":"now.","confidence":0.5}}]}}"#
            );
            let t = parse_transcript(200, body.as_bytes(), &asked).expect(bad);
            assert_eq!(t.text, r#"Say "NaN" now."#);
            assert!(t.words.is_none(), "{bad}");
        }
        assert!(parse_transcript(200, b"{\"transcription\":NaNcy}", &asked).is_err());
    }

    #[test]
    fn parse_returns_transcription_on_200() {
        let text = parse_transcribe_response(200, br#"{"transcription":"hello"}"#).unwrap();
        assert_eq!(text, "hello");
    }

    #[test]
    fn parse_surfaces_detail_then_message_on_error() {
        let e = parse_transcribe_response(500, br#"{"detail":"oom","message":"m"}"#).unwrap_err();
        assert_eq!(e.to_string(), "oom");
        let e = parse_transcribe_response(500, br#"{"message":"just message"}"#).unwrap_err();
        assert_eq!(e.to_string(), "just message");
        let e = parse_transcribe_response(500, br"{}").unwrap_err();
        assert_eq!(e.to_string(), "transcription failed");
    }

    #[test]
    fn parse_errors_on_200_without_transcription() {
        assert!(parse_transcribe_response(200, br#"{"other":1}"#).is_err());
    }

    #[test]
    fn process_body_carries_text_and_optional_language() {
        let with_lang = build_process_body("um hello", Some("en"), None).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&with_lang).unwrap();
        assert_eq!(v["text"], "um hello");
        assert_eq!(v["language"], "en");

        assert_eq!(v.as_object().unwrap().len(), 2, "nothing more: {v}");

        let no_lang = build_process_body("hi", None, None).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&no_lang).unwrap();
        assert!(v.get("language").is_none());
    }

    /// A post-processor that reads words gets them beside the text, with what
    /// their confidence is and the model that heard them.
    #[test]
    fn process_body_carries_the_words() {
        let words = Words {
            heard_by: heard_by(),
            words: vec![
                Word {
                    confidence: 0.41,
                    alternatives: vec!["uh".to_string()],
                    ..Word::certain("um")
                },
                Word::certain("hello"),
            ],
        };
        let body = build_process_body("um hello", Some("en"), Some(&words)).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "text": "um hello",
                "language": "en",
                "word_confidence": "raw",
                "transcription_backend": "app.super-voice.whisper",
                "transcription_model": "whisper-large-v3-turbo",
                "words": [
                    { "text": "um", "confidence": 0.41, "alternatives": ["uh"] },
                    { "text": "hello", "confidence": 1.0 }
                ]
            })
        );
    }

    #[test]
    fn process_parse_returns_text_on_200() {
        let out = parse_process_response(200, br#"{"status":"success","text":"Hello."}"#).unwrap();
        assert_eq!(out, "Hello.");
    }

    /// The error extraction is shared with the transcribe parser, so the same
    /// `detail` > `message` > fallback precedence has to hold here — only the
    /// fallback wording differs.
    #[test]
    fn process_parse_surfaces_detail_then_message() {
        let e = parse_process_response(500, br#"{"detail":"oom","message":"m"}"#).unwrap_err();
        assert_eq!(e.to_string(), "oom");
        let e = parse_process_response(500, br#"{"message":"just message"}"#).unwrap_err();
        assert_eq!(e.to_string(), "just message");
        let e = parse_process_response(500, br"{}").unwrap_err();
        assert_eq!(e.to_string(), "post-processing failed");
    }

    #[test]
    fn process_parse_errors_on_200_without_text() {
        assert!(parse_process_response(200, br#"{"other":1}"#).is_err());
    }
}
