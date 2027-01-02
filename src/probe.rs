//! Cross-platform decoding and normalized audio metadata.

use crate::Pcm;
use crate::io::validate_input;
use serde_json::{Map, Value, json};
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(target_arch = "wasm32")]
type File = std::io::Cursor<std::sync::Arc<[u8]>>;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::ops::Range;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_AAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CODEC_TYPE_VORBIS};
use symphonia::core::errors::Error;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{Metadata, StandardTagKey, Value as TagValue};
use symphonia::core::probe::Hint;
use symphonia::default::{get_codecs, get_probe};

#[cfg(not(target_arch = "wasm32"))]
fn open(path: &str) -> std::io::Result<File> {
    File::open(path)
}
#[cfg(target_arch = "wasm32")]
fn open(path: &str) -> std::io::Result<File> {
    crate::fs::read(path).map(File::new)
}

/// Merge nonbinary metadata across revisions and count attached pictures.
fn merge_tags(tags: &mut Map<String, Value>, mut metadata: Metadata<'_>) -> usize {
    let mut pictures = 0;
    while let Some(revision) = metadata.current() {
        pictures += revision.visuals().len();
        for tag in revision.tags() {
            if matches!(tag.value, TagValue::Binary(_)) {
                continue;
            }
            let key = match tag.std_key {
                Some(StandardTagKey::TrackTitle) => "title".into(),
                Some(StandardTagKey::TrackNumber) => "track".into(),
                Some(StandardTagKey::DiscNumber) => "disc".into(),
                Some(StandardTagKey::AlbumArtist) => "album_artist".into(),
                Some(key) => format!("{key:?}").to_ascii_lowercase(),
                None => tag.key.clone(),
            };
            tags.insert(
                key,
                Value::String(tag.value.to_string().trim_end_matches('\0').to_owned()),
            );
        }
        if metadata.pop().is_none() {
            break;
        }
    }
    pictures
}

// Symphonia 0.5 parses, but does not apply, MP4 edit lists. Walk only the
// requested boxes and never buffer mdat or trust a length outside its parent.
/// Locate a matching child box within a bounded MP4 parent range.
fn mp4_box(
    file: &mut File,
    parent: Range<u64>,
    kind: &[u8; 4],
    mut index: u32,
) -> Option<Range<u64>> {
    let mut pos = parent.start;
    while parent.end.checked_sub(pos)? >= 8 {
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut header = [0; 8];
        file.read_exact(&mut header).ok()?;
        let (size, prefix) = match u32::from_be_bytes(header[..4].try_into().ok()?) {
            0 => (parent.end - pos, 8),
            1 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended).ok()?;
                (u64::from_be_bytes(extended), 16)
            }
            n => (u64::from(n), 8),
        };
        let end = pos.checked_add(size)?;
        if size < prefix || end > parent.end {
            return None;
        }
        if &header[4..] == kind {
            if index == 0 {
                return Some(pos + prefix..end);
            }
            index -= 1;
        }
        pos = end;
    }
    None
}

/// Support the common single, normal-speed edit used to remove AAC priming.
/// Leave complex timelines and files without edits unmodified.
fn mp4_edit(
    path: &str,
    size: u64,
    track: u32,
    rate: u32,
    base: symphonia::core::units::TimeBase,
) -> Option<(u64, u64)> {
    let mut file = open(path).ok()?;
    let moov = mp4_box(&mut file, 0..size, b"moov", 0)?;
    let mvhd = mp4_box(&mut file, moov.clone(), b"mvhd", 0)?;
    let trak = mp4_box(&mut file, moov, b"trak", track)?;
    let edts = mp4_box(&mut file, trak, b"edts", 0)?;
    let elst = mp4_box(&mut file, edts, b"elst", 0)?;
    let mut read = |bounds: Range<u64>| {
        let mut data = vec![0; (bounds.end - bounds.start).min(28) as usize];
        file.seek(SeekFrom::Start(bounds.start)).ok()?;
        file.read_exact(&mut data).ok()?;
        Some(data)
    };
    let movie = read(mvhd)?;
    let offset = match movie.first()? {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    let scale = u32::from_be_bytes(movie.get(offset..offset + 4)?.try_into().ok()?);
    let data = read(elst)?;
    if scale == 0 || data.get(4..8)? != 1u32.to_be_bytes() {
        return None;
    }
    let (duration, start, speed) = match data.first()? {
        0 => (
            u32::from_be_bytes(data.get(8..12)?.try_into().ok()?) as u64,
            i32::from_be_bytes(data.get(12..16)?.try_into().ok()?) as i64,
            16,
        ),
        1 => (
            u64::from_be_bytes(data.get(8..16)?.try_into().ok()?),
            i64::from_be_bytes(data.get(16..24)?.try_into().ok()?),
            24,
        ),
        _ => return None,
    };
    if start < 0 || duration == 0 || data.get(speed..speed + 4)? != 65536u32.to_be_bytes() {
        return None;
    }
    let skip = start as f64 * f64::from(base.numer) * f64::from(rate) / f64::from(base.denom);
    let length = duration as f64 * f64::from(rate) / f64::from(scale);
    Some((skip.round() as u64, length.round() as u64))
}

/// Count actual decoded frames, not container ticks (which may include video).
/// Probing never retains the decoded audio. The MP3 and Vorbis decoders apply packet
/// trims internally when gapless mode is enabled; do not trim a second time.
fn read_audio(
    path: &str,
    collect: bool,
    mut wave: Option<&mut crate::waveform::Envelope>,
) -> Result<(Pcm, Value), String> {
    validate_input(path)?;
    let mut file = open(path).map_err(|e| format!("open {path}: {e}"))?;
    #[cfg(not(target_arch = "wasm32"))]
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    #[cfg(target_arch = "wasm32")]
    let size = file.get_ref().len() as u64;
    let mut header = [0; 12];
    file.read_exact(&mut header)
        .map_err(|e| format!("read {path}: {e}"))?;
    file.rewind().map_err(|e| e.to_string())?;
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    let opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let mut probed = get_probe()
        .format(&Hint::new(), source, &opts, &Default::default())
        .map_err(|e| format!("probe {path}: {e}"))?;
    let mut tags = Map::new();
    let mut streams = probed
        .metadata
        .get()
        .map_or(0, |m| merge_tags(&mut tags, m));
    let mut reader = probed.format;
    streams += reader.tracks().len() + merge_tags(&mut tags, reader.metadata());
    let track = reader
        .tracks()
        .iter()
        .find(|t| get_codecs().get_codec(t.codec_params.codec).is_some())
        .ok_or_else(|| format!("no supported audio stream found in input: {path}"))?;
    if let Some(language) = &track.language {
        tags.insert("language".into(), Value::String(language.clone()));
    }
    let id = track.id;
    let params = &track.codec_params;
    let mut decoder = get_codecs()
        .make(params, &Default::default())
        .map_err(|e| format!("open decoder for {path}: {e}"))?;
    let bits = decoder.codec_params().bits_per_sample.unwrap_or(0);
    let (format, long) = match &header[..4] {
        b"OggS" => ("ogg", "Ogg"),
        b"\x1a\x45\xdf\xa3" => ("matroska,webm", "Matroska / WebM"),
        b"RIFF" => ("wav", "WAV / WAVE (Waveform Audio)"),
        _ if matches!(&header[4..8], b"ftyp" | b"moov" | b"mdat" | b"free") => {
            ("mov,mp4,m4a,3gp,3g2,mj2", "QuickTime / MOV")
        }
        _ if params.codec == CODEC_TYPE_AAC => ("aac", "raw ADTS AAC (Advanced Audio Coding)"),
        _ if params.codec == CODEC_TYPE_FLAC => ("flac", "raw FLAC"),
        _ => ("mp3", "MP2/3 (MPEG audio layer 2/3)"),
    };
    let (codec, codec_long, sample_format) = match params.codec {
        CODEC_TYPE_FLAC => (
            "flac",
            "FLAC (Free Lossless Audio Codec)",
            if bits > 16 { "s32" } else { "s16" },
        ),
        CODEC_TYPE_AAC => ("aac", "AAC (Advanced Audio Coding)", "fltp"),
        CODEC_TYPE_VORBIS => ("vorbis", "Vorbis", "fltp"),
        CODEC_TYPE_MP3 => ("mp3", "MP3 (MPEG audio layer 3)", "fltp"),
        _ => {
            let desc = get_codecs()
                .get_codec(params.codec)
                .ok_or_else(|| format!("unsupported audio codec in {path}"))?;
            let sample = match desc.short_name {
                "pcm_u8" => "u8",
                "pcm_f32le" | "pcm_f32be" => "flt",
                "pcm_f64le" | "pcm_f64be" => "dbl",
                _ if bits > 16 => "s32",
                _ => "s16",
            };
            (desc.short_name, desc.long_name, sample)
        }
    };
    let time_base = params.time_base;
    let mut first_ts = None;
    let mut spec = None;
    let mut frames = 0u64;
    let mut edit = None;
    let mut scratch = None;
    let mut samples = Vec::new();
    loop {
        let packet = match reader.next_packet() {
            Ok(packet) if packet.track_id() == id => packet,
            Ok(_) => continue,
            Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("read audio packet in {path}: {e}")),
        };
        first_ts.get_or_insert(packet.ts());
        let audio = decoder
            .decode(&packet)
            .map_err(|e| format!("decode {path}: {e}"))?;
        if spec.is_none() {
            edit = time_base
                .filter(|_| format.starts_with("mov,"))
                .and_then(|base| mp4_edit(path, size, id, audio.spec().rate, base));
        }
        if spec.get_or_insert(*audio.spec()) != audio.spec() {
            return Err(format!("audio format changed during decoding: {path}"));
        }
        let start = frames;
        frames += audio.frames() as u64;
        if collect || wave.is_some() {
            let rate = audio.spec().rate;
            let channels = audio.spec().channels.count();
            let needed = audio.frames() * audio.spec().channels.count();
            let buffer = scratch.get_or_insert_with(|| {
                SampleBuffer::<f32>::new(audio.capacity() as u64, *audio.spec())
            });
            if buffer.capacity() < needed {
                *buffer = SampleBuffer::new(audio.capacity() as u64, *audio.spec());
            }
            buffer.copy_interleaved_ref(audio);
            if let Some(w) = wave.as_deref_mut() {
                // Apply the MP4 edit window before reducing the interleaved packet.
                let (first, length) = edit.unwrap_or((0, u64::MAX));
                let lo = start.max(first);
                let hi = frames.min(first.saturating_add(length));
                if lo < hi {
                    w.push(
                        rate,
                        channels,
                        &buffer.samples()
                            [(lo - start) as usize * channels..(hi - start) as usize * channels],
                    )?;
                }
                continue;
            }
            #[cfg(target_arch = "wasm32")]
            if samples.len().saturating_add(needed) > 64 * 1024 * 1024 {
                return Err("Decoded PCM exceeds 256 MiB".into());
            }
            samples.extend(buffer.samples().iter().map(|x| {
                if x.is_finite() {
                    x.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }));
        }
    }
    let spec = spec
        .filter(|s| frames > 0 && s.rate > 0 && !s.channels.is_empty())
        .ok_or_else(|| format!("empty audio stream: {path}"))?;
    let channels = spec.channels.count();
    if let Some((skip, length)) = edit.filter(|&(skip, length)| skip < frames && length > 0) {
        frames = (frames - skip).min(length);
        if collect {
            samples.truncate((skip + frames) as usize * channels);
            samples.drain(..skip as usize * channels);
        }
    }
    let pcm = Pcm {
        rate: spec.rate,
        channels,
        samples,
    };
    if collect || wave.is_some() {
        return Ok((pcm, Value::Null));
    }
    let layout = match channels {
        1 => "mono",
        2 => "stereo",
        6 => "5.1",
        8 => "7.1",
        _ => "",
    };
    let duration = frames as f64 / f64::from(spec.rate);
    let start = time_base.zip(first_ts).map_or(0.0, |(base, ts)| {
        let time = base.calc_time(ts);
        (time.seconds as f64 + time.frac) * 1000.0
    });
    Ok((
        pcm,
        json!({
            "path": path, "format": format, "formatLong": long,
            "codec": codec, "codecLong": codec_long, "sampleRate": spec.rate,
            "channels": channels, "channelLayout": layout, "sampleFormat": sample_format,
            "bitRate": (size as f64 * 8.0 / duration).round() as u64,
            "durationMs": duration * 1000.0, "sizeBytes": size,
            "bitsPerSample": if codec.starts_with("pcm_") { bits } else { 0 },
            "bitsPerRawSample": if codec == "flac" || (codec.starts_with("pcm_s") && bits > 16) { bits } else { 0 },
            "startTimeMs": start, "tags": tags, "streamCount": streams,
        }),
    ))
}

/// Stream decoded audio into a bounded peak envelope.
pub(crate) fn waveform(path: &str, buckets: usize) -> Result<crate::Waveform, String> {
    let mut wave = crate::waveform::Envelope::new(buckets);
    read_audio(path, false, Some(&mut wave))?;
    wave.finish()
}

/// Read the selected audio stream as interleaved floating-point PCM.
pub(crate) fn decode(path: &str) -> Result<Pcm, String> {
    read_audio(path, true, None).map(|(pcm, _)| pcm)
}

/// Return normalized stream metadata in the public probe schema.
pub(crate) fn probe_value(path: &str) -> Result<Value, String> {
    read_audio(path, false, None).map(|(_, info)| info)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare probed metadata and decoded stereo channel ordering.
    #[test]
    fn stereo_pcm_matches_probe_and_preserves_interleaving() {
        let file =
            std::env::temp_dir().join(format!("candle-probe-{}-音频.wav", std::process::id()));
        let mut wav = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        wav.extend(8000u32.to_le_bytes());
        wav.extend(32000u32.to_le_bytes());
        wav.extend(b"\x04\0\x10\0data\x08\0\0\0");
        for x in [-32768i16, 16384, 0, -8192] {
            wav.extend(x.to_le_bytes());
        }
        std::fs::write(&file, wav).unwrap();
        let path = file.to_str().unwrap();
        let info = probe_value(path).unwrap();
        let pcm = decode(path).unwrap();
        std::fs::remove_file(file).unwrap();
        assert_eq!(info["codec"], "pcm_s16le");
        assert_eq!(info["durationMs"], 0.25);
        assert_eq!(info["streamCount"], 1);
        assert!(info.get("ok").is_none());
        assert_eq!((pcm.rate, pcm.channels), (8000, 2));
        assert_eq!(pcm.samples, [-1.0, 0.5, 0.0, -0.25]);
    }

    /// Check that probing a blank path fails before opening a decoder.
    #[test]
    fn rejects_blank_paths() {
        assert!(
            probe_value("   ")
                .unwrap_err()
                .contains("input path is empty")
        );
        assert!(decode("").is_err());
    }
}
