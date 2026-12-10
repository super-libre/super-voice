// SPDX-License-Identifier: GPL-3.0-only
//! Speech from a file and into one: `voice transcribe <file.wav>` sends a
//! recording the user already has to the active model, and `voice speak
//! --output <file.wav>` writes speech to a file instead of playing it. Each
//! says how long the model took.

use std::io::Cursor;
use std::path::Path;
use std::time::Instant;

use super_voice_shared::daemon::http_client::{HttpError, HttpResult, transport};

/// Read `file` as mono samples in `-1.0..=1.0`, and its sample rate.
/// Several channels are mixed down to one.
#[allow(
    clippy::cast_possible_truncation,
    reason = "a sample in -1.0..=1.0, which an f32 holds to well past what a speech model hears"
)]
fn read_wav(file: &Path) -> HttpResult<(Vec<f32>, u32)> {
    let cannot_read =
        |e: hound::Error| HttpError::Other(format!("cannot read {}: {e}", file.display()));
    let mut reader = hound::WavReader::open(file).map_err(cannot_read)?;
    let spec = reader.spec();
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<_, _>>()
            .map_err(cannot_read)?,
        hound::SampleFormat::Int => {
            // Full scale for the file's sample width: 2^(bits - 1).
            let full_scale = f64::from(1u32 << (spec.bits_per_sample.clamp(1, 32) - 1));
            reader
                .samples::<i32>()
                .map(|s| s.map(|s| (f64::from(s) / full_scale) as f32))
                .collect::<Result<_, _>>()
                .map_err(cannot_read)?
        }
    };
    let channels = usize::from(spec.channels.max(1));
    let mono = interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / f32::from(u16::try_from(frame.len()).unwrap_or(1)))
        .collect();
    Ok((mono, spec.sample_rate))
}

/// The JSON number each sample is sent as: rounded to four decimals, as an
/// `f64`, which is what a JSON number holds.
///
/// The samples travel as JSON numbers, so each one's length is what fills
/// the daemon's body limit for `POST /stt/transcribe`. Four decimals (-80
/// dB, far below what a speech model hears) keep each number short. Rounded
/// as `f64`: an `f32` widened to `f64` would print every binary digit it has
/// (0.0123 as 0.012299999594688416).
fn json_sample(sample: f32) -> f64 {
    (f64::from(sample) * 10_000.0).round() / 10_000.0
}

/// Transcribe `file` with the active model: print the text, then how long
/// the model took for how much audio.
///
/// # Errors
/// When the file cannot be read, or the daemon refuses or fails.
pub async fn transcribe(
    socket_path: std::path::PathBuf,
    token: String,
    file: &Path,
) -> HttpResult<()> {
    let (samples, rate) = read_wav(file)?;
    #[allow(
        clippy::cast_precision_loss,
        reason = "a sample count, for the message"
    )]
    let seconds = samples.len() as f64 / f64::from(rate.max(1));
    let samples: Vec<f64> = samples.into_iter().map(json_sample).collect();
    let body = serde_json::json!({ "audio_data": samples, "sample_rate": rate });
    let started = Instant::now();
    let answer: serde_json::Value =
        transport::post_json_no_timeout(socket_path, &token, "/stt/transcribe", &body).await?;
    let took = started.elapsed().as_secs_f64();
    let text = answer
        .get("transcription")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| HttpError::Other(format!("the answer has no transcription: {answer}")))?;
    println!("{text}");
    eprintln!("Transcribed {seconds:.1} s of audio in {took:.2} s.");
    Ok(())
}

/// Speak `text` with the active model into the WAV file `out`, through
/// `POST /tts/synthesize`, which plays nothing. Prints the file's path, then
/// how long the model took for how much audio.
///
/// # Errors
/// When the daemon refuses or fails, or the file cannot be written.
pub async fn synthesize(
    socket_path: std::path::PathBuf,
    token: String,
    text: String,
    out: &Path,
) -> HttpResult<()> {
    let started = Instant::now();
    let wav = transport::post_json_for_bytes(
        socket_path,
        &token,
        "/tts/synthesize",
        &serde_json::json!({ "text": text }),
    )
    .await?;
    let took = started.elapsed().as_secs_f64();
    std::fs::write(out, &wav)
        .map_err(|e| HttpError::Other(format!("cannot write {}: {e}", out.display())))?;
    println!("{}", out.display());
    match hound::WavReader::new(Cursor::new(&wav)) {
        Ok(reader) => {
            let rate = reader.spec().sample_rate;
            let seconds = f64::from(reader.duration()) / f64::from(rate.max(1));
            eprintln!("Spoke {seconds:.1} s of audio at {rate} Hz in {took:.2} s.");
        }
        Err(e) => eprintln!("Spoke in {took:.2} s, but the daemon's WAV does not read: {e}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{json_sample, read_wav};

    /// A WAV of `spec` holding `samples`, in a temporary folder.
    fn wav<S: hound::Sample + Copy>(spec: hound::WavSpec, samples: &[S]) -> tempfile::TempPath {
        let path = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile()
            .unwrap()
            .into_temp_path();
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for &s in samples {
            writer.write_sample(s).unwrap();
        }
        writer.finalize().unwrap();
        path
    }

    #[test]
    fn a_16_bit_stereo_file_is_read_as_mono_at_full_scale() {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let path = wav(spec, &[i16::MIN, i16::MIN, 16_384_i16, 0]);
        let (samples, rate) = read_wav(&path).unwrap();
        assert_eq!(rate, 44_100);
        assert_eq!(samples, vec![-1.0, 0.25]);
    }

    #[test]
    fn a_24_bit_file_is_read_at_its_own_full_scale() {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let path = wav(spec, &[-8_388_608_i32, 4_194_304]);
        assert_eq!(read_wav(&path).unwrap().0, vec![-1.0, 0.5]);
    }

    #[test]
    fn a_float_file_is_read_as_it_is() {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let path = wav(spec, &[0.5_f32, -0.125]);
        assert_eq!(read_wav(&path).unwrap().0, vec![0.5, -0.125]);
    }

    #[test]
    fn a_sample_is_sent_short() {
        assert_eq!(json_sample(0.0123).to_string(), "0.0123");
        assert_eq!(json_sample(-0.987_654).to_string(), "-0.9877");
    }
}
