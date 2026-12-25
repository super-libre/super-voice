// SPDX-License-Identifier: GPL-3.0-only
//! The public speech the daemon measures each model's word confidence on.
//!
//! It ships inside the daemon: 67 short clips of the AMI Meeting Corpus
//! (headset audio), 401 s in all, joined end to end in one FLAC, 16 kHz mono
//! 16-bit. `reference.json` says where each clip starts and ends; it holds no
//! transcript. The corpus is under CC BY 4.0, and its notice is beside the
//! files in `assets/word-confidence/`.
//!
//! Each clip is decoded on its own, as `sample / 32768` with no gain change.
//! The daemon then prepares it as it prepares a take's audio for its final
//! pass, before a model hears it (see [`super::measure`]).

use anyhow::{Context as _, ensure};
use serde::Deserialize;
use std::ops::Range;
use std::sync::Arc;

/// The reference the daemon ships.
const SHIPPED_FLAC: &[u8] = include_bytes!("../../../assets/word-confidence/reference.flac");
/// Where each clip is in [`SHIPPED_FLAC`], and where it comes from.
const SHIPPED_JSON: &str = include_str!("../../../assets/word-confidence/reference.json");

/// The rate, channels and sample size the reference is in: what the daemon
/// hands every backend.
const SAMPLE_RATE: u32 = 16_000;
const CHANNELS: u32 = 1;
const BITS_PER_SAMPLE: u32 = 16;

/// The reference: one FLAC of short clips of speech, and where each clip is
/// in it.
pub(crate) struct Reference {
    /// The SHA-256 of its FLAC, as its description gives it.
    pub id: String,
    /// Each clip's first sample, and the one after its last.
    pub clips: Vec<Range<usize>>,
    /// How many samples the audio has.
    samples: usize,
    audio: Audio,
}

/// A reference's audio.
enum Audio {
    /// Still in its FLAC: decoded for each measuring run, so its samples are
    /// in memory only while a model is measured.
    Flac(&'static [u8]),
    /// Already samples, as a test makes it.
    #[cfg(test)]
    Samples(Arc<[i16]>),
}

/// What `reference.json` says. Its other keys say where the clips come from.
#[derive(Deserialize)]
struct Description {
    sample_rate: u32,
    channels: u32,
    bits_per_sample: u32,
    samples: usize,
    sha256: String,
    clips: Vec<Clip>,
}

#[derive(Deserialize)]
struct Clip {
    start_sample: usize,
    end_sample: usize,
}

impl Reference {
    /// The reference the daemon ships.
    ///
    /// # Errors
    /// Its description is not one the daemon can use; a test says it is.
    pub(crate) fn shipped() -> anyhow::Result<Self> {
        Self::parse(SHIPPED_FLAC, SHIPPED_JSON)
    }

    /// A reference of `samples`, for tests.
    #[cfg(test)]
    pub(crate) fn from_samples(id: &str, samples: Vec<i16>, clips: Vec<Range<usize>>) -> Self {
        Self {
            id: id.to_string(),
            clips,
            samples: samples.len(),
            audio: Audio::Samples(samples.into()),
        }
    }

    /// The reference in `flac`, as `json` describes it. The audio is decoded
    /// only when its [samples](Self::samples) are asked for.
    ///
    /// # Errors
    /// The description does not parse, or is not of audio the daemon hands a
    /// backend, or has a clip that is empty or past the end, or none.
    pub(crate) fn parse(flac: &'static [u8], json: &str) -> anyhow::Result<Self> {
        let described: Description =
            serde_json::from_str(json).context("the reference's description")?;
        ensure!(
            (
                described.sample_rate,
                described.channels,
                described.bits_per_sample
            ) == (SAMPLE_RATE, CHANNELS, BITS_PER_SAMPLE),
            "the reference is not 16 kHz mono 16-bit audio"
        );
        ensure!(!described.clips.is_empty(), "the reference has no clips");
        let clips: Vec<Range<usize>> = described
            .clips
            .iter()
            .map(|c| c.start_sample..c.end_sample)
            .collect();
        ensure!(
            clips
                .iter()
                .all(|c| c.start < c.end && c.end <= described.samples),
            "a clip of the reference is empty or past its end"
        );
        Ok(Self {
            id: described.sha256,
            clips,
            samples: described.samples,
            audio: Audio::Flac(flac),
        })
    }

    /// Its samples. Decodes the FLAC, which takes a moment: call it on a
    /// blocking thread.
    ///
    /// # Errors
    /// The FLAC does not decode, or is not the audio its description says.
    pub(crate) fn samples(&self) -> anyhow::Result<Arc<[i16]>> {
        match &self.audio {
            Audio::Flac(flac) => decode(flac, self.samples),
            #[cfg(test)]
            Audio::Samples(samples) => Ok(Arc::clone(samples)),
        }
    }
}

/// The `samples` samples of the 16 kHz mono 16-bit FLAC `flac`.
fn decode(flac: &[u8], samples: usize) -> anyhow::Result<Arc<[i16]>> {
    let mut reader =
        claxon::FlacReader::new(std::io::Cursor::new(flac)).context("the reference's FLAC")?;
    let info = reader.streaminfo();
    ensure!(
        (info.sample_rate, info.channels, info.bits_per_sample)
            == (SAMPLE_RATE, CHANNELS, BITS_PER_SAMPLE),
        "the reference's FLAC is not 16 kHz mono 16-bit audio"
    );
    let mut decoded = Vec::with_capacity(samples);
    for sample in reader.samples() {
        let sample = sample.context("the reference's FLAC")?;
        decoded.push(i16::try_from(sample).context("the reference's FLAC")?);
    }
    ensure!(
        decoded.len() == samples,
        "the reference's FLAC has {} samples, not {samples}",
        decoded.len()
    );
    Ok(decoded.into())
}

/// Clip `clip` of `samples`, decoded: each sample over 32768, with no gain
/// change. Not yet prepared for a model.
pub(crate) fn clip_audio(samples: &[i16], clip: Range<usize>) -> Vec<f32> {
    samples[clip]
        .iter()
        .map(|&s| f32::from(s) / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Reference, clip_audio};

    /// The tiny fixture's 40 samples, as they were encoded.
    fn tiny_samples() -> Vec<i16> {
        let mut samples = vec![-32768, 32767, 0, 16384, -16384, 1, -1];
        samples.extend((-16..=16).map(|i| i * 1000));
        samples
    }

    const TINY: &[u8] = include_bytes!("../../../tests/fixtures/word-confidence/tiny.flac");

    fn tiny_json(clips: &str) -> String {
        format!(
            r#"{{ "sample_rate": 16000, "channels": 1, "bits_per_sample": 16,
                 "samples": 40, "sha256": "tiny", "clips": {clips} }}"#
        )
    }

    /// The FLAC decodes to the samples it was made of, and each clip decodes
    /// to its samples over 32768, with no gain change.
    #[test]
    fn a_reference_decodes_to_its_samples() {
        let json = tiny_json(
            r#"[{ "id": "a", "start_sample": 0, "end_sample": 7 },
                { "id": "b", "start_sample": 7, "end_sample": 40 }]"#,
        );
        let reference = Reference::parse(TINY, &json).expect("parses");
        assert_eq!(reference.id, "tiny");
        assert_eq!(reference.clips, vec![0..7, 7..40]);
        let samples = reference.samples().expect("decodes");
        assert_eq!(&*samples, tiny_samples().as_slice());
        assert_eq!(
            clip_audio(&samples, reference.clips[0].clone()),
            [
                -1.0,
                0.999_969_5,
                0.0,
                0.5,
                -0.5,
                1.0 / 32768.0,
                -1.0 / 32768.0
            ]
        );
    }

    /// A description the audio does not fit is refused: another rate, more
    /// than one channel, another sample size, a clip past the end or empty,
    /// no clips, or more samples than the FLAC has.
    #[test]
    fn a_reference_that_does_not_fit_is_refused() {
        let clip = r#"[{ "start_sample": 0, "end_sample": 40 }]"#;
        for json in [
            tiny_json(clip).replace("16000", "44100"),
            tiny_json(clip).replace(r#""channels": 1"#, r#""channels": 2"#),
            tiny_json(clip).replace(r#""bits_per_sample": 16"#, r#""bits_per_sample": 24"#),
            tiny_json(r#"[{ "start_sample": 0, "end_sample": 41 }]"#),
            tiny_json(r#"[{ "start_sample": 5, "end_sample": 5 }]"#),
            tiny_json("[]"),
            "not json".to_string(),
        ] {
            assert!(Reference::parse(TINY, &json).is_err(), "{json}");
        }
        let longer = tiny_json(clip).replace(r#""samples": 40"#, r#""samples": 41"#);
        let reference = Reference::parse(TINY, &longer).expect("the description alone fits");
        assert!(reference.samples().is_err(), "the FLAC has 40 samples");
    }

    /// The reference the daemon ships: 67 clips of public speech, 401 s, and
    /// its id is the SHA-256 of its FLAC.
    #[test]
    fn the_shipped_reference_is_what_it_says() {
        let reference = Reference::shipped().expect("the shipped reference parses");
        assert_eq!(reference.clips.len(), 67);
        let samples = reference.samples().expect("decodes");
        assert_eq!(samples.len(), 6_421_760);
        let mut at = 0;
        for clip in &reference.clips {
            assert_eq!(clip.start, at, "the clips follow each other");
            let seconds = (clip.end - clip.start) / 16_000;
            assert!((3..=17).contains(&seconds), "{clip:?}");
            at = clip.end;
        }
        assert_eq!(at, samples.len());
        let digest = ring::digest::digest(&ring::digest::SHA256, super::SHIPPED_FLAC);
        assert_eq!(reference.id, hex::encode(digest.as_ref()));
    }
}
