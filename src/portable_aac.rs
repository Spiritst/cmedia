//! In-process AAC-LC encoding for platforms without Media Foundation.
use crate::Pcm;
use crate::fs::File;
use mp4::{
    AacConfig, ChannelConfig, Mp4Config, Mp4Sample, Mp4Writer, SampleFreqIndex, TrackConfig,
};
use soundkit_aac::{AacLcEncoder, AacLcEncoderConfig, encode_adts_header};
use std::io::{BufWriter, Cursor, Write};
use std::path::Path;

#[path = "aac/mkv.rs"]
mod mkv;

const FRAME: usize = 1024;

/// Encode AAC-LC packets and package them in ADTS, MP4 or Matroska.
pub(crate) fn encode(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    let channels = u8::try_from(pcm.channels).map_err(|_| "Invalid AAC channel count")?;
    let bitrate = kbps.checked_mul(1000).ok_or("AAC bitrate overflow")?;
    let config = AacLcEncoderConfig::new(pcm.rate, channels, bitrate).map_err(|e| e.to_string())?;
    if pcm.samples.is_empty() || pcm.samples.len() % pcm.channels != 0 {
        return Err("Expected nonempty, interleaved AAC input".into());
    }
    let mut encoder = AacLcEncoder::new(config).map_err(|e| e.to_string())?;
    // The raw access-unit API takes exactly 1024 i16 samples per channel.
    // Zero-pad only the final block, then drain the encoder's overlap delay.
    let mut block = vec![0i16; FRAME * pcm.channels];
    let mut packets = Vec::new();
    for chunk in pcm.samples.chunks(block.len()) {
        for (dst, src) in block.iter_mut().zip(chunk) {
            *dst = (src * 32768.0).round() as i16;
        }
        block[chunk.len()..].fill(0);
        if let Some(packet) = encoder
            .push_frame_i16_raw(&block)
            .map_err(|e| e.to_string())?
        {
            packets.push(packet);
        }
    }
    packets.extend(encoder.flush_raw().map_err(|e| e.to_string())?);

    match format {
        "aac" => {
            let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
            for packet in packets {
                let header = encode_adts_header(pcm.rate, channels, packet.len())
                    .map_err(|e| e.to_string())?;
                out.write_all(&header)
                    .and_then(|_| out.write_all(&packet))
                    .map_err(|e| e.to_string())?;
            }
            out.flush().map_err(|e| e.to_string())
        }
        "m4a" | "mp4" => write_mp4(path, config, packets).map_err(|e| e.to_string()),
        "mkv" => mkv::write(path, pcm.rate, pcm.channels, &packets).map_err(|e| e.to_string()),
        _ => Err(format!("Unsupported AAC container: {format}")),
    }
}

/// Write an MP4 audio track with decoder configuration and per-packet timing.
fn write_mp4(path: &Path, config: AacLcEncoderConfig, packets: Vec<Vec<u8>>) -> mp4::Result<()> {
    // Use the sample clock for both track and movie to avoid rounding durations.
    let movie = Mp4Config {
        major_brand: (*b"isom").into(),
        minor_version: 512,
        compatible_brands: vec![(*b"isom").into(), (*b"mp42").into()],
        timescale: config.sample_rate,
    };
    let asc = u16::from_be_bytes(config.audio_specific_config());
    let mut track = TrackConfig::from(AacConfig {
        bitrate: config.bitrate_bps,
        freq_index: SampleFreqIndex::try_from(((asc >> 7) & 0xf) as u8)?,
        chan_conf: ChannelConfig::try_from(config.channels)?,
        ..Default::default()
    });
    track.timescale = config.sample_rate;
    let mut writer = Mp4Writer::write_start(Cursor::new(Vec::new()), &movie)?;
    writer.add_track(&track)?;
    for (index, packet) in packets.into_iter().enumerate() {
        let sample = Mp4Sample {
            start_time: index as u64 * FRAME as u64,
            duration: FRAME as u32,
            rendering_offset: 0,
            is_sync: true,
            bytes: packet.into(),
        };
        writer.write_sample(1, &sample)?;
    }
    writer.write_end()?;
    let mut bytes = writer.into_writer().into_inner();
    // mp4 0.14 writes a zero length and predefined value for the SL descriptor.
    // ISO/IEC 14496-14 requires length 1, predefined 2. Match only the last
    // esds box (moov follows mdat), never a pattern inside encoded audio.
    let start = bytes
        .windows(8)
        .rposition(|w| w == b"\0\0\0\x27esds")
        .ok_or(mp4::Error::InvalidData("Missing AAC esds"))?;
    let sl = bytes
        .get_mut(start + 36..start + 39)
        .ok_or(mp4::Error::InvalidData("Truncated AAC esds"))?;
    if sl == [6, 0, 0] {
        sl.copy_from_slice(&[6, 1, 2]);
    }
    crate::fs::write(path, bytes)?;
    Ok(())
}
