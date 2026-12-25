// SPDX-License-Identifier: GPL-3.0-only
//! Writing the words the model keeps mishearing the way the user wants them.
//!
//! Every transcript passes through [`apply_corrections`] at the two places
//! every transcript passes, so no path can skip it:
//!
//! - [`emit_preview`](SuperSTTDaemon::emit_preview), where every preview
//!   goes, from the sliding window and from a realtime stream alike, before
//!   it is published, streamed or typed. Each preview is a whole transcript
//!   of what it covers (a window replaces the last, a stream frame holds
//!   everything so far), never a piece of one, so a phrase cannot be split
//!   across two.
//! - [`post_process_transcript`](SuperSTTDaemon::post_process_transcript), the funnel
//!   every final transcript goes through, one-shot, push-to-talk and
//!   realtime alike, before the post-processor: the processor then cleans up
//!   words that are already right, and everything after it (typing, the
//!   clipboard, the `/stt/transcribe` answer, an assistant's `listen`) gets
//!   the corrected text.
//!
//! The list is read from the config each time rather than kept compiled: a
//! change applies from the next preview, and building a replacer for a few
//! hundred rules costs microseconds against a transcription's hundreds of
//! milliseconds.
//!
//! [`apply_corrections`]: SuperSTTDaemon::apply_corrections

use log::info;

use crate::daemon::types::SuperSTTDaemon;
use crate::word_rules::WordReplacer;

impl SuperSTTDaemon {
    /// `text` with the user's corrections applied.
    pub(crate) async fn apply_corrections(&self, text: String) -> String {
        let replacer = {
            let config = self.config.read().await;
            if config.transcription.corrections.is_empty() {
                return text;
            }
            WordReplacer::new(&config.transcription.corrections)
        };
        replacer.apply(&text).into_owned()
    }

    /// [`apply_corrections`](Self::apply_corrections) on a final transcript,
    /// saying in the log what it changed, beside the raw transcript.
    pub(crate) async fn correct_final(&self, text: String) -> String {
        let corrected = self.apply_corrections(text.clone()).await;
        if corrected != text {
            info!("Corrected transcript: '{corrected}'");
        }
        corrected
    }
}
