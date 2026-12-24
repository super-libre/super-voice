// SPDX-License-Identifier: GPL-3.0-only
//! Replies as an assistant writes them, read to their end.
//!
//! A table, a rule or a line of arrows puts lines in a text that hold nothing
//! to say. A backend asked to say one of those may answer with an error, and
//! an error ends the utterance, so everything after the line went unread.
//! These run the shapes such replies take through every path, against a
//! backend that refuses a request with nothing to pronounce.

use super::*;
use crate::tts::daemon::speech::SpeakOptions;
use crate::tts::daemon::types::SharedLoadedModel;
use super_voice_shared::models::word_rules::PronunciationRule;

/// One reply: what it shows, its text, and the words to be heard, in order.
type Reply = (&'static str, &'static str, &'static str);

const REPLIES: &[Reply] = &[
    // Tables.
    (
        "table between sentences",
        "Some sentence.\n\n| Size of the piece | Pieces lost |\n|---|---|\n\
         | Up to 450 tokens | 2% |\n\n- More text.",
        "Some sentence Size of the piece Pieces lost Up to 450 tokens 2 More text",
    ),
    (
        "table without outer pipes",
        "Name | Size\n--- | ---\nAlpha | 12\nBeta | 30",
        "Name Size Alpha 12 Beta 30",
    ),
    (
        "table with alignment colons",
        "| Name | Size | Kind |\n|:---|---:|:-:|\n| Alpha | 12 | Big |",
        "Name Size Kind Alpha 12 Big",
    ),
    (
        "table with spaced dashes",
        "| Name | Size |\n| --- | --- |\n| Alpha | 12 |",
        "Name Size Alpha 12",
    ),
    (
        "table with empty cells",
        "| Name | Size |\n|---|---|\n| Alpha |  |\n|  | 30 |\n|  |  |\n| Beta | 4 |",
        "Name Size Alpha 30 Beta 4",
    ),
    (
        "table with one column",
        "| Name |\n|---|\n| Alpha |\n| Beta |",
        "Name Alpha Beta",
    ),
    (
        "table first",
        "| Name | Size |\n|---|---|\n| Alpha | 12 |\n\nAfter the table.",
        "Name Size Alpha 12 After the table",
    ),
    (
        "table last",
        "Before the table:\n\n| Name | Size |\n|---|---|\n| Alpha | 12 |\n",
        "Before the table Name Size Alpha 12",
    ),
    (
        "table right under a sentence",
        "Before the table:\n| Name | Size |\n|---|---|\n| Alpha | 12 |\nAfter the table.",
        "Before the table Name Size Alpha 12 After the table",
    ),
    (
        "table in a list item",
        "- Sizes:\n\n  | Name | Size |\n  |---|---|\n  | Alpha | 12 |\n\n- Next item.",
        "Sizes Name Size Alpha 12 Next item",
    ),
    (
        "table with Windows line ends",
        "| Name | Size |\r\n|---|---|\r\n| Alpha | 12 |\r\n\r\nAfter the table.",
        "Name Size Alpha 12 After the table",
    ),
    (
        "cells of only a dash or a mark",
        "| System | Works |\n|---|---|\n| Linux | ✓ |\n| Windows | - |\n| macOS | ✗ |",
        "System Works Linux Windows macOS",
    ),
    (
        "rows of only a dash or a mark",
        "| Works |\n|---|\n| ✓ |\n| - |\n| — |\n| ✅ |\n| Partly |",
        "Works Partly",
    ),
    // Rules.
    ("rule of dashes", "Before.\n\n---\n\nAfter.", "Before After"),
    (
        "rule of asterisks",
        "Before.\n\n***\n\nAfter.",
        "Before After",
    ),
    (
        "rule of underscores",
        "Before.\n\n___\n\nAfter.",
        "Before After",
    ),
    (
        "rule of spaced dashes",
        "Before.\n\n- - -\n\nAfter.",
        "Before After",
    ),
    (
        "rule right between lines",
        "Before.\n---\nAfter.",
        "Before After",
    ),
    (
        "heading underlined with equals signs",
        "Title\n=====\n\nBody text.",
        "Title Body text",
    ),
    (
        "heading underlined with dashes",
        "Title\n---\nBody text.",
        "Title Body text",
    ),
    (
        "front matter",
        "---\nTitle: Notes\n---\n\nBody text.",
        "Title Notes Body text",
    ),
    // Lines of symbols.
    (
        "box-drawing table",
        "┌─────┬─────┐\n│ One │ Two │\n├─────┼─────┤\n│ 3   │ 4   │\n└─────┴─────┘",
        "One Two 3 4",
    ),
    (
        "file tree",
        "Files:\n\n│\n├── Source\n│   └── Main\n└── Tests",
        "Files Source Main Tests",
    ),
    (
        "bar of blocks",
        "Progress:\n\n████████░░\n\nAlmost done.",
        "Progress Almost done",
    ),
    (
        "arrows",
        "Build.\n\n→\n\nTest.\n\n⬇️\n\nShip.\n\n-->\n\nDone.",
        "Build Test Ship Done",
    ),
    (
        "emoji",
        "Shipped.\n\n🎉🎉\n\n👨‍👩‍👧\n\n⭐\n\n🇫🇷\n\nThanks.",
        "Shipped Thanks",
    ),
    (
        "emoji that are letters",
        "Read this.\n\nℹ️\n\nThen this.\n\n🅰️\n\nThanks.",
        "Read this Then this Thanks",
    ),
    (
        "dots",
        "Wait for it.\n\n...\n\n…\n\nThere it is.",
        "Wait for it There it is",
    ),
    (
        "lone bullets",
        "Items:\n\n-\n•\n*\n+\n- One\n-\n- Two",
        "Items One Two",
    ),
    (
        "lone quote marks",
        "He said:\n\n>\n> Hello.\n>\n\n\"\n\n“”\n\nThat was all.",
        "He said Hello That was all",
    ),
    (
        "braces on their own lines",
        "The answer:\n\n{\n  \"Size\": 12\n}\n\nThat was all.",
        "The answer Size 12 That was all",
    ),
    (
        "formula marks",
        "The formula:\n\n$$\nX = 1\n$$\n\nThat was all.",
        "The formula X 1 That was all",
    ),
    // Code, links and HTML.
    (
        "empty code fence",
        "Before.\n\n```\n```\n\nAfter.",
        "Before code block After",
    ),
    (
        "empty code fence with a language",
        "Before.\n\n```rust\n\n```\n\nAfter.",
        "Before code block After",
    ),
    (
        "code fence right before a table",
        "```\nlet x = 1;\n```\n| Name | Size |\n|---|---|\n| Alpha | 12 |",
        "code block Name Size Alpha 12",
    ),
    (
        "code fence right after a table",
        "| Name | Size |\n|---|---|\n| Alpha | 12 |\n```\n| --- |\n```\nAfter.",
        "Name Size Alpha 12 code block After",
    ),
    (
        "empty link label",
        "Before.\n\n[](https://example.com/a)\n\nSee [](https://example.com/b) there.",
        "Before See there",
    ),
    (
        "image without a description",
        "Before.\n\n![](shot.png)\n\nAfter.",
        "Before After",
    ),
    // Tags are read as they are written, so their names are words here.
    (
        "HTML comments",
        "Before.\n\n<!-- -->\n\n<!---->\n\n<!-- Note -->\n\nAfter.",
        "Before Note After",
    ),
    (
        "HTML line breaks",
        "Before.<br>\n<br>\nAfter.",
        "Before br br After",
    ),
    // Where the silent lines are.
    (
        "several silent lines in a row",
        "Before.\n\n---\n\n***\n...\n→\n\n|---|---|\n\n===\n\nAfter.",
        "Before After",
    ),
    ("silent line first", "---\n\nAfter.", "After"),
    ("silent line last", "Before.\n\n---", "Before"),
    (
        "silent lines first and last",
        "→\n---\nBetween.\n---\n...\n",
        "Between",
    ),
];

/// Texts with nothing to say anywhere in them.
const SILENT: &[&str] = &[
    "---",
    "***",
    "- - -",
    "===",
    "|---|---|",
    "|:---|---:|",
    "|  |  |",
    "├───┼───┤",
    "...",
    "→",
    "🎉",
    "ℹ️",
    "-",
    "•",
    ">",
    "\"",
    "![](shot.png)",
    "<!-- -->",
    "---\n\n...\n\n|---|\n\n→\n",
];

/// Short things to say, and one in each of many scripts.
const SHORT: &[&str] = &[
    "你好。",
    "これは文です。",
    "안녕하세요.",
    "مرحبا.",
    "שלום.",
    "नमस्ते",
    "สวัสดี",
    "Привет.",
    "Γειά",
    "7",
    "٣",
    "50%",
    "½",
    "A",
    "Y.",
    "é",
];

/// An engine, a [`ToneBackend`] and what it is asked to say.
struct Rig {
    engine: SpeechEngine,
    model: SharedLoadedModel,
    log: Arc<ToneLog>,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn new() -> Self {
        Self::with(ToneLog::default()).await
    }

    async fn with(log: ToneLog) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = Arc::new(log);
        Self {
            engine: engine(dir.path()).0,
            model: tone_model("tone", Arc::clone(&log), false).await,
            log,
            _dir: dir,
        }
    }

    /// The texts the backend was asked for since the last call.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.texts.lock().unwrap())
    }

    /// `text` spoken: the texts the backend was asked for. The audio queued
    /// and the chunks counted are those texts' and no more.
    async fn speak(&self, text: &str) -> Result<Vec<String>, SpeakError> {
        self.asked();
        let utterance = self.engine.speak(&self.model, text, None, None).await?;
        let asked = self.asked();
        assert_eq!(utterance.chunks, asked.len(), "{text:?}");
        let playback = self.engine.playback_handle().await.expect("a pipeline");
        assert_eq!(playback.buffered(), samples(&asked), "{text:?}");
        Ok(asked)
    }

    /// `text` synthesized into a file, as [`speak`](Self::speak).
    async fn synthesize(&self, text: &str) -> Result<Vec<String>, SpeakError> {
        self.asked();
        let wav = self
            .engine
            .synthesize_wav(&self.model, text, None, None)
            .await?;
        let asked = self.asked();
        assert_eq!(wav_of(&wav).1, samples(&asked), "{text:?}");
        Ok(asked)
    }

    /// `deltas` streamed in, as [`speak`](Self::speak).
    async fn stream(&self, deltas: &[&str]) -> Result<Vec<String>, SpeakError> {
        self.asked();
        let mut session = self
            .engine
            .begin(&self.model, SpeakOptions::default())
            .await?;
        for delta in deltas {
            session.push(delta).await?;
        }
        let utterance = session.end().await?;
        let asked = self.asked();
        assert_eq!(utterance.chunks, asked.len(), "{deltas:?}");
        Ok(asked)
    }
}

/// The samples a [`ToneBackend`] answers `texts` with.
fn samples(texts: &[String]) -> usize {
    texts.iter().map(|text| 10 * text.chars().count()).sum()
}

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !pronounced(c))
        .filter(|word| !word.is_empty())
        .collect()
}

/// What is wrong with `asked`, the answer to a text whose words are
/// `expected`: a failure, a piece with nothing to say in it, or words lost,
/// added or out of order.
fn wrong(asked: &Result<Vec<String>, SpeakError>, expected: &[&str]) -> Option<String> {
    let asked = match asked {
        Ok(asked) => asked,
        Err(e) => return Some(format!("stopped: {e}")),
    };
    if let Some(silent) = asked.iter().find(|piece| words(piece).is_empty()) {
        return Some(format!("asked to say {silent:?}"));
    }
    let heard: Vec<&str> = asked.iter().flat_map(|piece| words(piece)).collect();
    (heard != expected).then(|| format!("heard {heard:?}, not {expected:?}"))
}

/// Fails with every one of `failures`, so one run shows them all.
fn none_failed(failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// `text` in single characters.
fn characters(text: &str) -> Vec<&str> {
    text.char_indices()
        .map(|(at, c)| &text[at..at + c.len_utf8()])
        .collect()
}

/// The same numbers every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).unwrap()
    }
}

/// Every shape is spoken to its end, each word once and in order.
#[tokio::test]
async fn every_reply_is_spoken_to_its_end() {
    let rig = Rig::new().await;
    let mut failures = Vec::new();
    for (name, text, expected) in REPLIES {
        if let Some(why) = wrong(&rig.speak(text).await, &words(expected)) {
            failures.push(format!("{name}: {why}"));
        }
    }
    none_failed(&failures);
}

/// And synthesized to its end, into one file.
#[tokio::test]
async fn every_reply_is_synthesized_to_its_end() {
    let rig = Rig::new().await;
    let mut failures = Vec::new();
    for (name, text, expected) in REPLIES {
        if let Some(why) = wrong(&rig.synthesize(text).await, &words(expected)) {
            failures.push(format!("{name}: {why}"));
        }
    }
    none_failed(&failures);
}

/// Whatever shapes follow each other, and however closely, the backend is
/// asked for every word in order and for nothing without one. Streamed in
/// pieces of any size, the same text asks the same.
#[tokio::test]
async fn any_mix_of_replies_is_read_to_its_end() {
    let rig = Rig::new().await;
    let mut numbers = Numbers(0x5EED);
    let mut failures = Vec::new();
    for _ in 0..200 {
        let mut text = String::new();
        let mut expected = Vec::new();
        for _ in 0..2 + numbers.below(5) {
            let part = numbers.below(REPLIES.len() + SILENT.len());
            if let Some((_, reply, said)) = REPLIES.get(part) {
                text.push_str(reply);
                expected.extend(words(said));
            } else {
                text.push_str(SILENT[part - REPLIES.len()]);
            }
            text.push_str(["\n", "\n\n", "\n\n\n"][numbers.below(3)]);
        }
        if expected.is_empty() {
            continue;
        }

        let spoken = rig.speak(&text).await;
        let mut deltas = Vec::new();
        let mut rest = characters(&text).len();
        let mut from = text.as_str();
        while rest > 0 {
            let size = (1 + numbers.below(12)).min(rest);
            let end = from.char_indices().nth(size).map_or(from.len(), |(i, _)| i);
            deltas.push(&from[..end]);
            from = &from[end..];
            rest -= size;
        }
        for (path, asked) in [
            ("synthesized", rig.synthesize(&text).await),
            ("streamed", rig.stream(&deltas).await),
        ] {
            if let (Ok(spoken), Ok(asked)) = (&spoken, &asked)
                && spoken != asked
            {
                failures.push(format!("{path} {text:?}: {asked:?}, not {spoken:?}"));
            }
            if let Some(why) = wrong(&asked, &expected) {
                failures.push(format!("{path} {text:?}: {why}"));
            }
        }
        if let Some(why) = wrong(&spoken, &expected) {
            failures.push(format!("spoken {text:?}: {why}"));
        }
    }
    none_failed(&failures);
}

/// Cut in two anywhere, or sent a character at a time, a reply asks the
/// backend for the same texts as when it is sent whole.
#[tokio::test]
async fn a_streamed_reply_asks_for_the_same_as_a_whole_one() {
    let rig = Rig::new().await;
    let mut failures = Vec::new();
    for (name, text, _) in REPLIES {
        let whole = match rig.speak(text).await {
            Ok(whole) => whole,
            Err(e) => {
                failures.push(format!("{name}, whole: {e}"));
                continue;
            }
        };
        let cuts = text.char_indices().skip(1).map(|(at, _)| at);
        for deltas in cuts
            .map(|at| vec![&text[..at], &text[at..]])
            .chain([characters(text)])
        {
            let first = deltas[0];
            match rig.stream(&deltas).await {
                Ok(asked) if asked == whole => {}
                Ok(asked) => failures.push(format!(
                    "{name}, {} pieces, cut after {first:?}: {asked:?}, not {whole:?}",
                    deltas.len()
                )),
                Err(e) => failures.push(format!("{name}, cut after {first:?}: {e}")),
            }
        }
    }
    none_failed(&failures);
}

/// A short text, or one in any script, is something to say: alone, and
/// between lines that are not.
#[tokio::test]
async fn short_texts_and_every_script_are_said() {
    let rig = Rig::new().await;
    let mut failures = Vec::new();
    for piece in SHORT {
        for text in [(*piece).to_string(), format!("---\n\n{piece}\n\n|---|---|")] {
            for asked in [
                rig.speak(&text).await,
                rig.synthesize(&text).await,
                rig.stream(&characters(&text)).await,
            ] {
                if !matches!(&asked, Ok(asked) if asked == &[*piece]) {
                    failures.push(format!("{text:?}: {asked:?}"));
                }
            }
        }
    }
    none_failed(&failures);
}

/// Text with nothing to say is refused as empty text is: before the backend
/// hears of it, and with the output never opened, unless it came as a stream,
/// which is only known to hold nothing once it ends.
#[tokio::test]
async fn text_with_nothing_to_say_is_empty() {
    let rig = Rig::new().await;
    let mut failures = Vec::new();
    for text in SILENT {
        for asked in [rig.speak(text).await, rig.synthesize(text).await] {
            if !matches!(asked, Err(SpeakError::EmptyText)) {
                failures.push(format!("{text:?}: {asked:?}"));
            }
        }
    }
    let opened = rig.engine.playback_handle().await.is_some();
    for text in SILENT {
        for deltas in [vec![*text], characters(text)] {
            let asked = rig.stream(&deltas).await;
            if !matches!(asked, Err(SpeakError::EmptyText)) {
                failures.push(format!("streamed {text:?}: {asked:?}"));
            }
        }
        let asked = rig.asked();
        if !asked.is_empty() {
            failures.push(format!("{text:?} asked for {asked:?}"));
        }
    }
    none_failed(&failures);
    assert!(!opened, "the output was opened for nothing");
}

/// A stream with nothing to say frees the output as it ends, and says it
/// stopped. One that was sent no text at all has nothing refused.
#[tokio::test]
async fn a_stream_with_nothing_to_say_frees_the_output() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, mut rx) = announcing_engine(dir.path());
    let model = tone_model("tone", Arc::new(ToneLog::default()), false).await;

    for text in ["---", ""] {
        let mut session = engine
            .begin(&model, SpeakOptions::default())
            .await
            .expect("begins");
        let id = Some(session.id().to_string());
        session.push(text).await.expect("nothing to fail");
        let ended = session.end().await;
        if text.is_empty() {
            assert_eq!(ended.expect("ends").chunks, 0);
        } else {
            assert!(matches!(ended, Err(SpeakError::EmptyText)), "{ended:?}");
        }
        assert_eq!(
            speaking_states(&mut rx).await,
            [(true, id.clone()), (false, id)],
            "{text:?}"
        );
        assert!(engine.current().is_none(), "{text:?}");
    }
}

/// A symbol the user gave words to is something to say, on a line of its own
/// and as the whole text.
#[tokio::test]
async fn a_symbol_with_a_pronunciation_is_said() {
    let rig = Rig::new().await;
    rig.engine.set_pronunciations(&[
        PronunciationRule {
            written: "→".into(),
            said_as: "leads to".into(),
        },
        PronunciationRule {
            written: "---".into(),
            said_as: "next part".into(),
        },
    ]);
    for (text, said) in [
        ("One.\n\n→\n\nTwo.", vec!["One.", "leads to", "Two."]),
        (
            "One.\n\n---\n\n===\n\nTwo.",
            vec!["One.", "next part", "Two."],
        ),
        ("→", vec!["leads to"]),
        ("---", vec!["next part"]),
    ] {
        for asked in [
            rig.speak(text).await,
            rig.synthesize(text).await,
            rig.stream(&characters(text)).await,
        ] {
            assert_eq!(asked.expect("said"), said, "{text:?}");
        }
    }
}

/// A backend that fails ends the text there, silent lines around it or not,
/// on every path.
#[tokio::test]
async fn a_backend_that_fails_stops_the_text() {
    let rig = Rig::with(ToneLog {
        fails_on: Some("This one breaks."),
        ..ToneLog::default()
    })
    .await;
    let text = "One.\n\n---\n\nThis one breaks.\n\n---\n\nNever said.";
    let said = ["One.", "This one breaks."];

    let failed = rig.speak(text).await;
    assert!(
        matches!(failed, Err(SpeakError::Synthesis(_))),
        "{failed:?}"
    );
    assert_eq!(rig.asked(), said);
    let playback = rig.engine.playback_handle().await.expect("a pipeline");
    assert_eq!(playback.buffered(), 0, "what was queued is dropped");

    let failed = rig.synthesize(text).await;
    assert!(
        matches!(failed, Err(SpeakError::Synthesis(_))),
        "{failed:?}"
    );
    assert_eq!(rig.asked(), said);

    let failed = rig.stream(&characters(text)).await;
    assert!(
        matches!(failed, Err(SpeakError::Synthesis(_))),
        "{failed:?}"
    );
    assert_eq!(rig.asked(), said);
}

/// What the user is told: nothing about a table, nothing about text with
/// nothing to say, and of a backend that failed, that it did.
#[tokio::test]
async fn only_a_backend_that_fails_is_noticed() {
    use super_voice_shared::tts::models::protocol::ErrorCode;

    let dir = tempfile::tempdir().unwrap();
    let mut daemon = crate::tts::daemon::types::test_daemon().await;
    daemon.speech = Arc::new(engine(dir.path()).0);
    let log = Arc::new(ToneLog {
        fails_on: Some("This one breaks."),
        ..ToneLog::default()
    });
    let loaded = tone_loaded("tone", log, false);
    crate::tts::daemon::types::put_model(&daemon.model, loaded).await;
    let (notifier, sent) = crate::tts::output::notification::Notifier::fake(false);
    *daemon.notifier.lock().await = notifier;

    let table = daemon.handle_speak(REPLIES[0].1.to_string()).await;
    assert_eq!(table.status, "success", "{table:?}");
    let rule = daemon.handle_speak("---".to_string()).await;
    assert_eq!(rule.error_code, Some(ErrorCode::InvalidValue), "{rule:?}");
    assert_eq!(rule.message.as_deref(), Some("empty_text"));
    assert!(sent.lock().unwrap().is_empty(), "{sent:?}");

    let failed = daemon
        .handle_speak("One.\n\n---\n\nThis one breaks.\n\nNever said.".to_string())
        .await;
    assert_eq!(failed.status, "error", "{failed:?}");
    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "Synthesis failed");
    assert!(sent[0].1.contains("out of memory"), "{sent:?}");
}
