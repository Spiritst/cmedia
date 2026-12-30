//! Shared format selection, rate/layout negotiation and transactional encoding.
use crate::{Pcm, backend, dsp, io};
use serde_json::{Value, json};
use std::path::Path;

/// Resolve the canonical format from an explicit name or the output extension.
pub(crate) fn resolve_format(format: &str, output: &str) -> Result<&'static str, String> {
    let requested = if format.trim().is_empty() {
        Path::new(output)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
    } else {
        format
    };
    match requested.trim().to_ascii_lowercase().as_str() {
        "wav" | "wave" => Ok("wav"),
        "ogg" | "oga" => Ok("ogg"),
        "mp3" => Ok("mp3"),
        "flac" => Ok("flac"),
        "aac" | "adts" => Ok("aac"),
        "m4a" => Ok("m4a"),
        "mp4" => Ok("mp4"),
        "mkv" | "matroska" => Ok("mkv"),
        _ => Err(format!(
            "unsupported audio format '{requested}'; expected wav, ogg, mp3, flac, aac, m4a, mp4 or mkv"
        )),
    }
}

/// Validate sample rate and channel count before converting them to native sizes.
pub(crate) fn layout(rate: i64, channels: i64) -> Result<(u32, usize), String> {
    if !(1000..=768000).contains(&rate) || !(1..=8).contains(&channels) {
        return Err(format!(
            "invalid PCM layout: {rate} Hz, {channels} channels"
        ));
    }
    Ok((rate as u32, channels as usize))
}

/// Apply requested layout changes while preserving unspecified source parameters.
pub(crate) fn adapt(pcm: Pcm, rate: i64, channels: i64) -> Result<Pcm, String> {
    let (r, c) = layout(
        if rate == 0 { pcm.rate.into() } else { rate },
        if channels == 0 {
            pcm.channels as i64
        } else {
            channels
        },
    )?;
    if pcm.rate == r && pcm.channels == c {
        return Ok(pcm);
    }
    dsp::adapt(pcm, r, c)
}

/// Output file settings shared by conversion and editing operations.
pub(crate) struct Destination<'a> {
    /// File to publish once encoding has succeeded.
    pub path: &'a str,
    /// Canonical format after extension inference and alias resolution.
    pub format: &'static str,
    /// Requested sample rate in hertz, or zero for automatic selection.
    pub rate: i64,
    /// Requested channel count, or zero to let the converter choose.
    pub channels: i64,
    /// Target bit rate in kilobits per second for lossy codecs.
    pub kbps: u32,
    /// Whether a completed file may replace an existing destination.
    pub overwrite: bool,
}

impl<'a> Destination<'a> {
    /// Resolve the container and choose 192 kbps when no bit rate is supplied.
    pub fn new(
        path: &'a str,
        format: &str,
        rate: i64,
        channels: i64,
        bitrate: i64,
        overwrite: bool,
    ) -> Result<Self, String> {
        let format = resolve_format(format, path)?;
        if bitrate != 0 && !(8..=1024).contains(&bitrate) {
            return Err("bitrate must be 0 or 8..1024 kbps".into());
        }
        let kbps = if bitrate == 0 { 192 } else { bitrate as u32 };
        Ok(Self {
            path,
            format,
            rate,
            channels,
            kbps,
            overwrite,
        })
    }

    /// Adapt source samples to the requested layout and codec constraints.
    pub fn prepare(&self, pcm: Pcm) -> Result<Pcm, String> {
        // With no explicit rate, choose a legal clock for compressed audio.
        let mut rate = self.rate;
        let mut channels = self.channels;
        if matches!(self.format, "mp3" | "aac" | "mp4" | "m4a" | "mkv") {
            let rates: &[u32] = if self.format == "mp3" {
                &[8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000]
            } else {
                &[
                    8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200,
                    96000,
                ]
            };
            if rate == 0 && !rates.contains(&pcm.rate) {
                rate = 44100;
            }
            #[cfg(all(windows, not(feature = "portable")))]
            if self.format != "mp3" {
                if rate == 0 && !matches!(pcm.rate, 44100 | 48000) {
                    rate = 44100;
                }
                if !matches!(rate, 0 | 44100 | 48000) {
                    return Err("Windows AAC requires 44100 or 48000 Hz".into());
                }
            }
            if channels == 0 && pcm.channels > 2 {
                channels = 2;
            }
        }
        adapt(pcm, rate, channels)
    }

    /// Encode through a temporary file and attach the published output metadata.
    pub fn save(&self, pcm: &Pcm, mut fields: Value) -> Result<Value, String> {
        if pcm.samples.is_empty() || pcm.channels == 0 || pcm.samples.len() % pcm.channels != 0 {
            return Err("no complete audio frames to encode".into());
        }
        let temp = io::TempOutput::new(self.path, self.overwrite)?;
        backend::encode(pcm, temp.path(), self.format, self.kbps)?;
        let path = temp.commit()?;
        fields["format"] = json!(self.format);
        fields["output"] = json!(self.path);
        fields["sizeBytes"] = json!(io::output_size(&path));
        fields["sampleRate"] = json!(pcm.rate);
        fields["channels"] = json!(pcm.channels);
        fields["bitrateKbps"] = json!(if matches!(self.format, "wav" | "flac") {
            0
        } else {
            self.kbps
        });
        Ok(fields)
    }
}

/// Decode, adapt and write a file, returning the standard Candle JSON response.
pub(crate) fn convert_json(
    input: &str,
    output: &str,
    format: &str,
    rate: i64,
    channels: i64,
    bitrate: i64,
    overwrite: bool,
) -> String {
    io::response(|| {
        let dest = Destination::new(output, format, rate, channels, bitrate, overwrite)?;
        let pcm = dest.prepare(backend::decode(input)?)?;
        dest.save(&pcm, json!({"input":input}))
    })
}
