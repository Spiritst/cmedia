use crate::Pcm;
use crate::fs::File;
use std::io::{BufWriter, Seek, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::num::{NonZeroU8, NonZeroU32};
use std::path::Path;

/// Dispatch extended audio formats to the Vorbis or FLAC writer.
pub(crate) fn encode(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    let _ = kbps;
    if !(1..=8).contains(&pcm.channels)
        || pcm.rate == 0
        || pcm.samples.is_empty()
        || pcm.samples.len() % pcm.channels != 0
    {
        return Err(
            "expected complete PCM frames with 1-8 channels and a positive sample rate".into(),
        );
    }
    match format {
        #[cfg(not(target_arch = "wasm32"))]
        "ogg" => vorbis(pcm, path, kbps),
        "flac" => flac(pcm, path),
        _ => return Err(format!("unsupported audio format '{format}'")),
    }
    .map_err(|e| {
        format!(
            "cannot encode {format} at {} Hz to {}: {e}",
            pcm.rate,
            path.display()
        )
    })
}

/// Propagate filesystem and codec errors through a common result.
type EncodeResult = Result<(), Box<dyn std::error::Error>>;

/// Encode the interleaved input as an Ogg Vorbis stream.
#[cfg(not(target_arch = "wasm32"))]
fn vorbis(pcm: &Pcm, path: &Path, kbps: u32) -> EncodeResult {
    use vorbis_rs::{
        VorbisBitrateManagementStrategy as Strategy, VorbisEncoderBuilder, VorbisError,
        VorbisLibraryErrorKind,
    };

    let target_bitrate = kbps
        .checked_mul(1000)
        .and_then(NonZeroU32::new)
        .ok_or("invalid Vorbis bitrate")?;
    let rate = NonZeroU32::new(pcm.rate).ok_or("invalid rate")?;
    let channels = NonZeroU8::new(pcm.channels as u8).ok_or("invalid channels")?;
    // Each file has just one logical Ogg stream.
    let build = |strategy| {
        VorbisEncoderBuilder::new_with_serial(
            rate,
            channels,
            BufWriter::new(File::create(path)?),
            1,
        )
        .bitrate_management_strategy(strategy)
        .build()
    };
    let mut encoder = match build(Strategy::Vbr { target_bitrate }) {
        // Low sample rates (e.g. 8 kHz mono) cannot use typical music bitrates.
        Err(VorbisError::LibraryError(e)) if e.kind() == VorbisLibraryErrorKind::NotImplemented => {
            build(Strategy::QualityVbr {
                target_quality: 0.6,
            })?
        }
        result => result?,
    };
    // Map WAVE speaker order to the Vorbis I channel layout.
    let order: &[usize] = match pcm.channels {
        3 => &[0, 2, 1],
        5 => &[0, 2, 1, 3, 4],
        6 => &[0, 2, 1, 4, 5, 3],
        7 => &[0, 2, 1, 5, 6, 4, 3],
        8 => &[0, 2, 1, 6, 7, 4, 5, 3],
        n => &[0, 1, 2, 3][..n],
    };
    let mut planes = vec![Vec::new(); pcm.channels];
    for chunk in pcm.samples.chunks(4096 * pcm.channels) {
        for (plane, &channel) in planes.iter_mut().zip(order) {
            plane.clear();
            plane.extend(chunk[channel..].iter().step_by(pcm.channels).copied());
        }
        encoder.encode_audio_block(&planes)?;
    }
    encoder.finish()?.flush()?;
    Ok(())
}

/// Prepare PCM samples for lossless FLAC compression and write the stream.
fn flac(pcm: &Pcm, path: &Path) -> EncodeResult {
    use flacenc::bitsink::ByteSink;
    use flacenc::component::{BitRepr, Stream};
    use flacenc::error::Verify;
    use flacenc::source::{Context, Fill, FrameBuf};

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| e)?;
    let mut stream = Stream::new(pcm.rate as usize, pcm.channels, 16)?;
    let mut frame_buf = FrameBuf::with_size(pcm.channels, config.block_size)?;
    let mut context = Context::new(16, pcm.channels);
    let mut samples = Vec::with_capacity(config.block_size * pcm.channels);
    let mut bits = ByteSink::new();
    let mut file = BufWriter::new(File::create(path)?);
    // Reserve the fixed-length STREAMINFO header. Write each frame immediately
    // instead of retaining a second copy of the entire recording in memory.
    stream.write(&mut bits)?;
    file.write_all(bits.as_slice())?;
    for (index, chunk) in pcm
        .samples
        .chunks(config.block_size * pcm.channels)
        .enumerate()
    {
        samples.clear();
        samples.extend(chunk.iter().map(|s| (s * 32768.0).round() as i16 as i32));
        frame_buf.fill_interleaved(&samples)?;
        context.fill_interleaved(&samples)?;
        let frame =
            flacenc::encode_fixed_size_frame(&config, &frame_buf, index, stream.stream_info())?;
        stream.stream_info_mut().update_frame_info(&frame);
        bits.clear();
        frame.write(&mut bits)?;
        file.write_all(bits.as_slice())?;
    }
    let info = stream.stream_info_mut();
    info.set_md5_digest(&context.md5_digest());
    info.set_block_sizes(config.block_size, config.block_size)?;
    bits.clear();
    stream.write(&mut bits)?;
    file.rewind()?;
    file.write_all(bits.as_slice())?;
    file.flush()?;
    Ok(())
}
