use crate::Pcm;
use mp3lame_encoder::{
    Bitrate, Builder, FlushGap, InterleavedPcm, MonoPcm, max_required_buffer_size,
};
use std::fs::File;
use std::io::{BufWriter, Seek, Write};
use std::num::NonZeroU32;
use std::path::Path;

/// Validate mono or stereo frames and encode an MP3 stream.
pub(crate) fn encode(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    if format != "mp3" {
        return Err(format!("unsupported audio format '{format}'"));
    }
    if !(1..=2).contains(&pcm.channels)
        || pcm.samples.is_empty()
        || pcm.samples.len() % pcm.channels != 0
    {
        return Err("MP3 requires complete mono or stereo PCM frames".into());
    }
    let bitrate = bitrate(pcm.rate, kbps)?;
    write_mp3(pcm, path, bitrate)
        .map_err(|e| format!("cannot encode MP3 to {}: {e}", path.display()))
}

/// Find the closest legal constant bit rate at the requested sample rate.
fn bitrate(rate: u32, kbps: u32) -> Result<Bitrate, String> {
    use Bitrate::*;
    let range = match rate {
        8_000 | 11_025 | 12_000 => 8..=64,
        16_000 | 22_050 | 24_000 => 8..=160,
        32_000 | 44_100 | 48_000 => 32..=320,
        _ => return Err(format!("unsupported MP3 sample rate {rate} Hz")),
    };
    // Select the closest supported CBR without changing the sample rate.
    [
        Kbps8, Kbps16, Kbps24, Kbps32, Kbps40, Kbps48, Kbps64, Kbps80, Kbps96, Kbps112, Kbps128,
        Kbps160, Kbps192, Kbps224, Kbps256, Kbps320,
    ]
    .into_iter()
    .filter(|b| range.contains(&(*b as u32)))
    .min_by_key(|b| (*b as u32).abs_diff(kbps))
    .ok_or_else(|| format!("unsupported MP3 bitrate {kbps} kbps"))
}

/// Feed PCM to LAME and flush the remaining compressed data.
fn write_mp3(pcm: &Pcm, path: &Path, bitrate: Bitrate) -> Result<(), Box<dyn std::error::Error>> {
    let mut encoder = Builder::new()
        .ok_or("cannot allocate LAME encoder")?
        .with_num_channels(pcm.channels as u8)?
        .with_sample_rate(pcm.rate)?
        .with_output_sample_rate(NonZeroU32::new(pcm.rate))?
        .with_brate(bitrate)?
        .with_to_write_vbr_tag(true)?
        .build()?;
    let mut file = BufWriter::new(File::create(path)?);
    let mut bytes = Vec::with_capacity(max_required_buffer_size(4096));
    for block in pcm.samples.chunks(4096 * pcm.channels) {
        bytes.clear();
        if pcm.channels == 1 {
            encoder.encode_to_vec(MonoPcm(block), &mut bytes)?;
        } else {
            encoder.encode_to_vec(InterleavedPcm(block), &mut bytes)?;
        }
        file.write_all(&bytes)?;
    }
    bytes.clear();
    encoder.flush_to_vec::<FlushGap>(&mut bytes)?;
    file.write_all(&bytes)?;
    // Replace the reserved Info frame with final duration and gapless metadata.
    bytes.clear();
    if encoder.lame_tag_encode_to_vec(&mut bytes).is_some() {
        file.rewind()?;
        file.write_all(&bytes)?;
    }
    file.flush()?;
    Ok(())
}
