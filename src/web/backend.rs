//! Reuse the package's portable decoders and Rust encoders with memory-backed I/O.
pub(crate) use crate::probe::{decode, probe_value as probe, waveform};
use crate::{Pcm, fs};
use std::path::Path;

#[link(wasm_import_module = "cmedia")]
unsafe extern "C" {
    fn compress(
        mode: i32,
        source: *const f32,
        len: usize,
        rate: u32,
        channels: usize,
        kbps: u32,
    ) -> i32;
    fn transfer(destination: *mut u8, size: usize) -> i32;
}

pub(crate) fn encode(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    match format {
        "wav" => wav(pcm, path).map_err(|e| e.to_string()),
        "flac" => crate::encode::encode(pcm, path, format, kbps),
        "mp3" | "ogg" => {
            // Both imports are synchronous and copy between isolated Wasm memories.
            // No pointers survive a call, and each destination is independently sized.
            let size = unsafe {
                compress(
                    if format == "mp3" { 1 } else { 2 },
                    pcm.samples.as_ptr(),
                    pcm.samples.len(),
                    pcm.rate,
                    pcm.channels,
                    kbps,
                )
            };
            if !(1..=268435456).contains(&size) {
                return Err(format!("Cannot encode {format} at {} Hz", pcm.rate));
            }
            let mut result = vec![0; size as usize];
            if unsafe { transfer(result.as_mut_ptr(), result.len()) } != size {
                return Err("Incomplete compressed output".into());
            }
            fs::write(path, result).map_err(|e| e.to_string())
        }
        "aac" | "m4a" | "mp4" | "mkv" => crate::portable_aac::encode(pcm, path, format, kbps),
        _ => Err(format!("No {format} encoder in the Web build")),
    }
}

fn wav(pcm: &Pcm, path: &Path) -> Result<(), hound::Error> {
    let mut writer = hound::WavWriter::new(
        fs::File::create(path)?,
        hound::WavSpec {
            channels: pcm.channels as u16,
            sample_rate: pcm.rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for value in &pcm.samples {
        writer.write_sample((value * 32768.0).round() as i16)?;
    }
    writer.finalize()
}
