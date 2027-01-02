//! Native codecs and PCM editing for the Candle Media (`cmedia`) package.

#[cfg(all(windows, not(feature = "portable")))]
mod aac;
#[cfg(not(target_arch = "wasm32"))]
mod backend;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
use web::{backend, fs, io};
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
mod convert;
mod dsp;
#[cfg(feature = "extended")]
mod encode;
#[cfg(not(target_arch = "wasm32"))]
mod io;
mod operations;
mod waveform;
pub use waveform::Waveform;
#[cfg(any(not(windows), feature = "portable"))]
mod portable_aac;
#[cfg(any(not(windows), feature = "portable"))]
#[cfg(not(target_arch = "wasm32"))]
mod portable_mp3;
#[cfg(feature = "extended")]
mod probe;
#[cfg(all(windows, not(feature = "portable")))]
mod winread;

use serde_json::json;

/// Interleaved frame-major samples, nominal range -1..1.
struct Pcm {
    /// Number of complete channel frames per second.
    pub rate: u32,
    /// Number of interleaved samples in a single frame.
    pub channels: usize,
    /// Channel values grouped in frame order.
    pub samples: Vec<f32>,
}

/// Probe an audio file and return normalized metadata JSON.
pub fn audio_probe_json(path: impl AsRef<str>) -> String {
    io::response(|| backend::probe(path.as_ref()))
}

/// Convert an input audio file to WAV/OGG/MP3/FLAC/AAC/M4A.
pub fn audio_convert_json(
    input: impl AsRef<str>,
    output: impl AsRef<str>,
    format: impl AsRef<str>,
    sample_rate: i64,
    channels: i64,
    bitrate_kbps: i64,
    overwrite: bool,
) -> String {
    convert::convert_json(
        input.as_ref(),
        output.as_ref(),
        format.as_ref(),
        sample_rate,
        channels,
        bitrate_kbps,
        overwrite,
    )
}

/// Cut a time range and encode it in the target format.
pub fn audio_trim_json(
    input: impl AsRef<str>,
    output: impl AsRef<str>,
    format: impl AsRef<str>,
    start_ms: i64,
    end_ms: i64,
    sample_rate: i64,
    channels: i64,
    bitrate_kbps: i64,
    overwrite: bool,
) -> String {
    operations::trim_json(
        input.as_ref(),
        output.as_ref(),
        format.as_ref(),
        start_ms,
        end_ms,
        sample_rate,
        channels,
        bitrate_kbps,
        overwrite,
    )
}

/// Concatenate multiple inputs in order into one output.
pub fn audio_merge_json(
    inputs_json: impl AsRef<str>,
    output: impl AsRef<str>,
    format: impl AsRef<str>,
    sample_rate: i64,
    channels: i64,
    bitrate_kbps: i64,
    overwrite: bool,
) -> String {
    operations::merge_json(
        inputs_json.as_ref(),
        output.as_ref(),
        format.as_ref(),
        sample_rate,
        channels,
        bitrate_kbps,
        overwrite,
    )
}

/// Apply measured loudness normalization while encoding.
pub fn audio_normalize_json(
    input: impl AsRef<str>,
    output: impl AsRef<str>,
    format: impl AsRef<str>,
    target_lufs: f64,
    sample_rate: i64,
    channels: i64,
    bitrate_kbps: i64,
    overwrite: bool,
) -> String {
    operations::normalize_json(
        input.as_ref(),
        output.as_ref(),
        format.as_ref(),
        target_lufs,
        sample_rate,
        channels,
        bitrate_kbps,
        overwrite,
    )
}

/// Stream samples through the selected backend without serializing the peaks.
/// The native GUI and the Candle JSON API share exactly this envelope.
pub fn waveform(path: &str, buckets: usize) -> Result<Waveform, String> {
    if !(1..=1_048_576).contains(&buckets) {
        return Err("buckets must be 1..1048576".into());
    }
    std::panic::catch_unwind(|| backend::waveform(path, buckets))
        .unwrap_or_else(|_| Err("audio codec failed while decoding waveform".into()))
}

/// Decode an audio file and compute peak buckets for waveform display.
pub fn audio_waveform_json(path: impl AsRef<str>, buckets: i64) -> String {
    operations::waveform_json(path.as_ref(), buckets)
}

/// Decode any supported input to raw PCM (`s16le`, `s24le`, `s32le`, `f32le`, ...).
pub fn audio_extract_pcm_json(
    input: impl AsRef<str>,
    output: impl AsRef<str>,
    pcm_format: impl AsRef<str>,
    sample_rate: i64,
    channels: i64,
    overwrite: bool,
) -> String {
    operations::extract_pcm_json(
        input.as_ref(),
        output.as_ref(),
        pcm_format.as_ref(),
        sample_rate,
        channels,
        overwrite,
    )
}

/// Encode raw PCM bytes into a regular audio container/codec.
pub fn audio_encode_pcm_json(
    input_pcm: impl AsRef<str>,
    output: impl AsRef<str>,
    input_format: impl AsRef<str>,
    sample_rate: i64,
    channels: i64,
    format: impl AsRef<str>,
    bitrate_kbps: i64,
    overwrite: bool,
) -> String {
    operations::encode_pcm_json(
        input_pcm.as_ref(),
        output.as_ref(),
        input_format.as_ref(),
        sample_rate,
        channels,
        format.as_ref(),
        bitrate_kbps,
        overwrite,
    )
}

/// Return the static conversion matrix consumed by the Candle facade.
pub fn audio_formats_json() -> String {
    let mut result = json!({
        "ok": true,
        "backend": if cfg!(any(not(windows), feature="portable")) { "portable" } else if cfg!(feature="extended") { "auto" } else { "system" },
        "formats": [
            {"name": "wav", "codec": "pcm_s16le", "lossless": true, "extensions": ["wav", "wave"]},
            {"name": "ogg", "codec": "vorbis", "lossless": false, "extensions": ["ogg", "oga"]},
            {"name": "mp3", "codec": "mp3", "lossless": false, "extensions": ["mp3"]},
            {"name": "flac", "codec": "flac", "lossless": true, "extensions": ["flac"]},
            {"name": "aac", "codec": "aac", "lossless": false, "extensions": ["aac", "adts"]},
            {"name": "m4a", "codec": "aac", "lossless": false, "extensions": ["m4a"]},
            {"name": "mp4", "codec": "aac", "lossless": false, "extensions": ["mp4"]},
            {"name": "mkv", "codec": "aac", "lossless": false, "extensions": ["mkv", "matroska"]}
        ]
    });
    if cfg!(target_arch = "wasm32") {
        result["backend"] = json!("web");
    } else if !cfg!(feature = "extended") {
        if let Some(formats) = result["formats"].as_array_mut() {
            formats.retain(|f| f["name"] != "ogg" && f["name"] != "flac");
        }
    }
    result.to_string()
}

/// Declare the package ABI once for the native runtime and interpreter.
#[macro_export]
macro_rules! audio_abi {
    ($bind:ident) => {
        $bind! {
            candle_media;
            audio_probe_json(path:S)->S;
            audio_convert_json(input:S,output:S,format:S,sample_rate:I,channels:I,bitrate_kbps:I,overwrite:B)->S;
            audio_trim_json(input:S,output:S,format:S,start_ms:I,end_ms:I,sample_rate:I,channels:I,bitrate_kbps:I,overwrite:B)->S;
            audio_merge_json(inputs_json:S,output:S,format:S,sample_rate:I,channels:I,bitrate_kbps:I,overwrite:B)->S;
            audio_normalize_json(input:S,output:S,format:S,target_lufs:D,sample_rate:I,channels:I,bitrate_kbps:I,overwrite:B)->S;
            audio_waveform_json(path:S,buckets:I)->S;
            audio_extract_pcm_json(input:S,output:S,pcm_format:S,sample_rate:I,channels:I,overwrite:B)->S;
            audio_encode_pcm_json(input_pcm:S,output:S,input_format:S,sample_rate:I,channels:I,format:S,bitrate_kbps:I,overwrite:B)->S;
            audio_formats_json()->S;
        }
    };
}

#[cfg(any(feature="native",feature="plugin"))]
mod candle;
