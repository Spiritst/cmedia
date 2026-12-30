//! Windows Media Foundation export. The caller owns COM and MF startup.
mod mkv;

use crate::Pcm;
use std::{mem::ManuallyDrop, os::windows::ffi::OsStrExt, path::Path};
use windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
};
use windows::core::{GUID, Interface, PCWSTR, Result as WinResult};

/// Choose the Media Foundation encoding path for the requested audio container.
pub(crate) fn encode(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    if format != "mkv" {
        return sink(pcm, path, format, kbps);
    }
    let packets = raw_aac(pcm, kbps).map_err(|e| format!("AAC encoder: {e}"))?;
    mkv::write(path, pcm.rate, pcm.channels, &packets).map_err(|e| e.to_string())
}

/// Describe the sample rate, channel layout and codec parameters to Media Foundation.
fn media_type(pcm: &Pcm, subtype: &GUID, kbps: u32) -> WinResult<IMFMediaType> {
    let align = pcm.channels as u32 * 2;
    let bytes = if *subtype == MFAudioFormat_PCM {
        pcm.rate * align
    } else if *subtype == MFAudioFormat_AAC {
        // Microsoft's LC encoder supports four target bitrates.
        [96u32, 128, 160, 192]
            .into_iter()
            .min_by_key(|v| v.abs_diff(kbps))
            .unwrap()
            * 125
    } else {
        // Use the encoder's exact MP3 format including its codec-specific fields.
        unsafe {
            let types =
                MFTranscodeGetAudioOutputAvailableTypes(subtype, MFT_ENUM_FLAG_ALL.0 as u32, None)?;
            let mut best = None;
            let mut distance = u32::MAX;
            for i in 0..types.GetElementCount()? {
                let ty: IMFMediaType = types.GetElement(i)?.cast()?;
                if ty.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? != pcm.channels as u32
                    || ty.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? != pcm.rate
                {
                    continue;
                }
                let diff = (ty.GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)? / 125).abs_diff(kbps);
                if diff < distance {
                    best = Some(ty);
                    distance = diff;
                }
            }
            return best.ok_or_else(|| MF_E_INVALIDMEDIATYPE.into());
        }
    };
    unsafe {
        let ty = MFCreateMediaType()?;
        ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        ty.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        ty.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, pcm.channels as u32)?;
        ty.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.rate)?;
        ty.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        ty.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
        if *subtype == MFAudioFormat_PCM {
            ty.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, align)?;
            ty.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        } else if *subtype == MFAudioFormat_AAC {
            ty.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        }
        Ok(ty)
    }
}

/// Convert interleaved PCM to timestamped input samples for the selected encoder.
fn feed(pcm: &Pcm, mp3: bool, mut send: impl FnMut(&IMFSample) -> WinResult<()>) -> WinResult<()> {
    // Preserve the first AAC half-frame through the encoder's overlap window.
    // Windows emits the last AAC block once the next one starts, and MP3 can
    // retain several frames even on drain. Pad so short clips also survive.
    let prefix = if mp3 { 0 } else { 512 };
    let lead = vec![0.0; prefix * pcm.channels];
    let frames = pcm.samples.len() / pcm.channels + prefix;
    let padded = if mp3 {
        // Three lookahead frames suffice for ordinary clips. Keep a fourth
        // for sub-frame input to ensure even the shortest sound survives.
        (frames.div_ceil(1152) + if frames < 1152 { 4 } else { 3 }) * 1152
    } else {
        frames.div_ceil(1024) * 1024 + 1
    };
    let silence = vec![0.0; (padded - frames) * pcm.channels];
    let ticks = |frames: usize| frames as i64 * 10_000_000 / pcm.rate as i64;
    let mut start = 0;
    for chunk in lead
        .chunks(1024 * pcm.channels)
        .chain(pcm.samples.chunks(1024 * pcm.channels))
        .chain(silence.chunks(1024 * pcm.channels))
    {
        let end = start + chunk.len() / pcm.channels;
        let len = (chunk.len() * 2) as u32;
        unsafe {
            let buf = MFCreateMemoryBuffer(len)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            // MF allocated len writable bytes; do not retain a slice after Unlock.
            for (i, &x) in chunk.iter().enumerate() {
                ptr.cast::<i16>()
                    .add(i)
                    .write_unaligned((x * 32768.0).round() as i16);
            }
            buf.Unlock()?;
            buf.SetCurrentLength(len)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(ticks(start))?;
            sample.SetSampleDuration(ticks(end) - ticks(start))?;
            send(&sample)?;
        }
        start = end;
    }
    Ok(())
}

/// Stream audio samples to a Media Foundation sink writer and finalize the output.
pub(crate) fn sink(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    let (container, subtype) = match format {
        "mp3" => (MFTranscodeContainerType_MP3, MFAudioFormat_MP3),
        "aac" => (MFTranscodeContainerType_ADTS, MFAudioFormat_AAC),
        "m4a" | "mp4" => (MFTranscodeContainerType_MPEG4, MFAudioFormat_AAC),
        _ => return Err(format!("Unsupported Media Foundation format: {format}")),
    };
    let url: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let write = || -> WinResult<()> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.unwrap();
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &container)?;
            let writer = MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, &attrs)?;
            let stream = writer.AddStream(&media_type(pcm, &subtype, kbps)?)?;
            writer.SetInputMediaType(stream, &media_type(pcm, &MFAudioFormat_PCM, 0)?, None)?;
            writer.BeginWriting()?;
            feed(pcm, format == "mp3", |sample| {
                writer.WriteSample(stream, sample)
            })?;
            writer.Finalize()
        }
    };
    write().map_err(|e| format!("Media Foundation {format}: {e}"))
}

/// Collect raw AAC access units for containers that supply their own framing.
fn raw_aac(pcm: &Pcm, kbps: u32) -> WinResult<Vec<Vec<u8>>> {
    unsafe {
        let encoder: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
        encoder.SetInputType(0, &media_type(pcm, &MFAudioFormat_PCM, 0)?, 0)?;
        encoder.SetOutputType(0, &media_type(pcm, &MFAudioFormat_AAC, kbps)?, 0)?;
        let size = encoder.GetOutputStreamInfo(0)?.cbSize;
        let mut packets = Vec::new();
        let mut pull = || -> WinResult<()> {
            loop {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
                let mut output = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(sample)),
                    ..Default::default()
                }];
                let result = encoder.ProcessOutput(0, &mut output, &mut 0);
                // windows-rs models these COM references as ManuallyDrop, even on failure.
                ManuallyDrop::drop(&mut output[0].pEvents);
                let sample = ManuallyDrop::take(&mut output[0].pSample);
                if let Err(e) = result {
                    if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                        return Ok(());
                    }
                    return Err(e);
                }
                let buf = sample.unwrap().ConvertToContiguousBuffer()?;
                let mut ptr = std::ptr::null_mut();
                let mut len = 0;
                buf.Lock(&mut ptr, None, Some(&mut len))?;
                if len != 0 {
                    packets.push(std::slice::from_raw_parts(ptr, len as usize).to_vec());
                }
                buf.Unlock()?;
            }
        };
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        feed(pcm, false, |sample| {
            encoder.ProcessInput(0, sample, 0)?;
            pull()
        })?;
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
        encoder.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        pull()?;
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0)?;
        Ok(packets)
    }
}
