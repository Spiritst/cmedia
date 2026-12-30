//! Synchronous Media Foundation reader. The caller owns COM and MF startup.
use crate::Pcm;
use serde_json::{Map, Value, json};
use std::path::Path;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        Storage::EnhancedStorage::{
            PKEY_Media_Year, PKEY_Music_AlbumTitle, PKEY_Music_Artist, PKEY_Title,
        },
        System::Com::StructuredStorage::{
            PropVariantClear, PropVariantToString, PropVariantToUInt64,
        },
        UI::Shell::PropertiesSystem::{
            GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName,
        },
    },
    core::{GUID, HSTRING},
};

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/// Open a validated file and return its reader, Windows path and byte count.
fn open(path: &str) -> Result<(IMFSourceReader, HSTRING, u64), String> {
    if path.trim().is_empty() {
        return Err("input path is empty".into());
    }
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    let file = absolute.metadata().map_err(|e| format!("{path}: {e}"))?;
    if !file.is_file() {
        return Err(format!("not a file: {path}"));
    }
    let name = HSTRING::from(absolute.as_os_str());
    let reader = unsafe { MFCreateSourceReaderFromURL(&name, None) }
        .map_err(|e| format!("Media Foundation cannot open {path}: {e}"))?;
    Ok((reader, name, file.len()))
}

/// Extract the sample rate and channel count from an audio media type.
fn dimensions(mt: &IMFMediaType) -> windows::core::Result<(u32, usize)> {
    unsafe {
        Ok((
            mt.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
            mt.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize,
        ))
    }
}

/// Request floating-point PCM and read back the negotiated layout.
fn float_format(reader: &IMFSourceReader) -> windows::core::Result<(u32, usize)> {
    unsafe {
        let mt = reader.GetCurrentMediaType(AUDIO)?;
        let (rate, channels) = dimensions(&mt)?;
        if rate == 0
            || channels == 0
            || mt.GetGUID(&MF_MT_SUBTYPE)? != MFAudioFormat_Float
            || mt.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)? != 32
        {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        Ok((rate, channels))
    }
}

/// Decode the selected audio stream into an owned PCM buffer.
pub(crate) fn decode(path: &str) -> Result<Pcm, String> {
    let (reader, _, _) = open(path)?;
    read_pcm(&reader, None).map_err(|e| format!("Media Foundation cannot decode {path}: {e}"))
}

/// Stream samples to the peak accumulator without retaining a full audio buffer.
pub(crate) fn waveform(path: &str, buckets: usize) -> Result<crate::Waveform, String> {
    let (reader, _, _) = open(path)?;
    let mut wave = crate::waveform::Envelope::new(buckets);
    read_pcm(&reader, Some(&mut wave))
        .map_err(|e| format!("Media Foundation cannot decode {path}: {e}"))?;
    wave.finish()
}

/// Read audio packets into either a waveform reducer or interleaved PCM storage.
fn read_pcm(
    reader: &IMFSourceReader,
    mut wave: Option<&mut crate::waveform::Envelope>,
) -> windows::core::Result<Pcm> {
    unsafe {
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(AUDIO, true)?;
        let target = MFCreateMediaType()?;
        target.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        target.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        reader.SetCurrentMediaType(AUDIO, None, &target)?;
        let (mut rate, mut channels) = float_format(reader)?;
        let mut samples = Vec::new();
        let mut received = false;
        loop {
            let mut flags = 0;
            let mut sample = None;
            reader.ReadSample(AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(MF_E_INVALID_FILE_FORMAT.into());
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                let next = float_format(reader)?;
                if received && next != (rate, channels) {
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
                (rate, channels) = next;
            }
            if let Some(sample) = sample {
                let buf = sample.ConvertToContiguousBuffer()?;
                let mut data = std::ptr::null_mut();
                let mut len = 0;
                buf.Lock(&mut data, None, Some(&mut len))?;
                if len % 4 != 0 || (len as usize / 4) % channels != 0 || (len > 0 && data.is_null())
                {
                    buf.Unlock()?;
                    return Err(MF_E_INVALID_FILE_FORMAT.into());
                }
                if len > 0 {
                    received = true;
                    // Lock guarantees readable bytes until Unlock, not f32 alignment.
                    let bytes = std::slice::from_raw_parts(data, len as usize);
                    samples.extend(
                        bytes
                            .chunks_exact(4)
                            .map(|v| f32::from_le_bytes([v[0], v[1], v[2], v[3]])),
                    );
                }
                buf.Unlock()?;
                if let Some(w) = wave.as_deref_mut() {
                    w.push(rate, channels, &samples)
                        .map_err(|_| MF_E_INVALIDMEDIATYPE)?;
                    samples.clear();
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(Pcm {
            rate,
            channels,
            samples,
        })
    }
}

/// Translate available Windows shell properties into audio metadata tags.
fn tags(name: &HSTRING) -> Map<String, Value> {
    let mut tags = Map::new();
    unsafe {
        let Ok(store): windows::core::Result<IPropertyStore> =
            SHGetPropertyStoreFromParsingName(name, None, GPS_DEFAULT)
        else {
            return tags;
        };
        for (label, key) in [
            ("title", PKEY_Title),
            ("artist", PKEY_Music_Artist),
            ("album", PKEY_Music_AlbumTitle),
            ("date", PKEY_Media_Year),
        ] {
            let Ok(mut prop) = store.GetValue(&key) else {
                continue;
            };
            let mut text = [0u16; 2048];
            let result = PropVariantToString(&prop, &mut text);
            let _ = PropVariantClear(&mut prop);
            if result.is_ok() && text[0] != 0 {
                let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                tags.insert(
                    label.into(),
                    Value::String(String::from_utf16_lossy(&text[..len])),
                );
            }
        }
    }
    tags
}

/// Read presentation duration in milliseconds when the source supplies it.
fn duration_ms(reader: &IMFSourceReader) -> Option<f64> {
    unsafe {
        let mut prop = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()?;
        let ticks = PropVariantToUInt64(&prop);
        let _ = PropVariantClear(&mut prop);
        ticks.ok().map(|n| n as f64 / 10_000.0)
    }
}

// MF estimates raw ADTS duration from bitrate, which is inaccurate for VBR.
// Walk the compressed packets (no decoder or PCM allocation) for their end time.
/// Estimate duration from packet timing when container duration is unavailable.
fn packet_duration_ms(reader: &IMFSourceReader) -> Option<f64> {
    let mut end = 0;
    unsafe {
        loop {
            let (mut flags, mut time, mut packet) = (0, 0, None);
            reader
                .ReadSample(
                    AUDIO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut packet),
                )
                .ok()?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return None;
            }
            if let Some(packet) = packet {
                end = time.checked_add(packet.GetSampleDuration().unwrap_or_default())?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return (end > 0).then_some(end as f64 / 10_000.0);
            }
        }
    }
}

/// Map a Media Foundation subtype and precision to a short codec identifier.
#[allow(non_upper_case_globals)]
fn codec_name(subtype: GUID, bits: u32) -> &'static str {
    match subtype {
        MFAudioFormat_PCM => match bits {
            8 => "pcm_u8",
            16 => "pcm_s16le",
            24 => "pcm_s24le",
            32 => "pcm_s32le",
            _ => "pcm",
        },
        MFAudioFormat_Float if bits == 64 => "pcm_f64le",
        MFAudioFormat_Float => "pcm_f32le",
        MFAudioFormat_MP3 => "mp3",
        MFAudioFormat_AAC | MFAudioFormat_ADTS => "aac",
        MFAudioFormat_FLAC => "flac",
        MFAudioFormat_ALAC => "alac",
        MFAudioFormat_Opus => "opus",
        MFAudioFormat_Vorbis => "vorbis",
        MFAudioFormat_WMAudioV8 => "wmav2",
        MFAudioFormat_WMAudioV9 => "wmapro",
        MFAudioFormat_WMAudio_Lossless => "wmalossless",
        MFAudioFormat_Dolby_AC3 => "ac3",
        MFAudioFormat_Dolby_DDPlus => "eac3",
        _ => "unknown",
    }
}

/// Assemble the normalized probe response from native stream and container metadata.
pub(crate) fn probe_value(path: &str) -> Result<Value, String> {
    let (reader, name, size) = open(path)?;
    let native = unsafe { reader.GetNativeMediaType(AUDIO, 0) }
        .map_err(|e| format!("no audio stream found in {path}: {e}"))?;
    let (rate, channels) = dimensions(&native).map_err(|e| e.to_string())?;
    let attr = |key: &GUID| unsafe { native.GetUINT32(key).unwrap_or_default() };
    let bits = attr(&MF_MT_AUDIO_BITS_PER_SAMPLE);
    let subtype = unsafe { native.GetGUID(&MF_MT_SUBTYPE) }.map_err(|e| e.to_string())?;
    let codec = codec_name(subtype, bits);
    let format = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Stream indices are contiguous; count deselected streams (including video) too.
    let streams = (0..u32::MAX)
        .take_while(|&i| unsafe { reader.GetStreamSelection(i).is_ok() })
        .count();
    let estimate = duration_ms(&reader).unwrap_or_default();
    let duration = if streams == 1 && (estimate <= 0.0 || (codec == "aac" && format == "aac")) {
        packet_duration_ms(&reader).unwrap_or(estimate)
    } else {
        estimate
    };
    let bitrate = if duration > 0.0 {
        (size as f64 * 8000.0 / duration).round() as u64
    } else {
        u64::from(attr(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)) * 8
    };
    let layout = match channels {
        1 => "mono",
        2 => "stereo",
        _ => "",
    };
    let sample_format = match codec {
        "pcm_u8" => "u8",
        "pcm_s16le" => "s16",
        "pcm_s24le" | "pcm_s32le" => "s32",
        "pcm_f32le" => "flt",
        "pcm_f64le" => "dbl",
        _ => "",
    };
    Ok(
        json!({"path": path, "format": format, "formatLong": "", "codec": codec, "codecLong": "",
        "sampleRate": rate, "channels": channels, "channelLayout": layout, "sampleFormat": sample_format,
        "bitRate": bitrate, "durationMs": duration, "sizeBytes": size, "bitsPerSample": bits,
        "bitsPerRawSample": attr(&MF_MT_AUDIO_VALID_BITS_PER_SAMPLE), "startTimeMs": 0.0,
        "tags": tags(&name), "streamCount": streams}),
    )
}
