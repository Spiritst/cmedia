//! Offline edits on interleaved PCM. No temporary decoded files.
use crate::{
    Pcm, backend,
    convert::{self, Destination},
    dsp, io,
};
use serde_json::json;
use std::io::{BufWriter, Write};

/// Trim the requested millisecond interval and encode the retained samples.
#[allow(clippy::too_many_arguments)]
pub(crate) fn trim_json(
    input: &str,
    output: &str,
    format: &str,
    start: i64,
    end: i64,
    rate: i64,
    channels: i64,
    bitrate: i64,
    overwrite: bool,
) -> String {
    io::response(|| {
        if start < 0 || (end >= 0 && end <= start) {
            return Err("invalid trim interval".into());
        }
        let dest = Destination::new(output, format, rate, channels, bitrate, overwrite)?;
        let mut pcm = backend::decode(input)?;
        let frames = pcm.samples.len() / pcm.channels;
        let offset = |ms: i64| {
            ((ms as u128 * pcm.rate as u128 / 1000).min(frames as u128) as usize) * pcm.channels
        };
        let lo = offset(start);
        let hi = if end < 0 {
            pcm.samples.len()
        } else {
            offset(end)
        };
        if hi <= lo {
            return Err("trim interval contains no audio frames".into());
        }
        pcm.samples.copy_within(lo..hi, 0);
        pcm.samples.truncate(hi - lo);
        dest.save(
            &dest.prepare(pcm)?,
            json!({"input":input,"startMs":start,"endMs":end}),
        )
    })
}

/// Concatenate the supplied files in order using a common sample layout.
pub(crate) fn merge_json(
    inputs: &str,
    output: &str,
    format: &str,
    rate: i64,
    channels: i64,
    bitrate: i64,
    overwrite: bool,
) -> String {
    io::response(|| {
        let paths: Vec<String> =
            serde_json::from_str(inputs).map_err(|e| format!("invalid input list: {e}"))?;
        let (first, rest) = paths
            .split_first()
            .ok_or("at least one input is required")?;
        let dest = Destination::new(output, format, rate, channels, bitrate, overwrite)?;
        let mut pcm = dest.prepare(backend::decode(first)?)?;
        for path in rest {
            let other =
                convert::adapt(backend::decode(path)?, pcm.rate.into(), pcm.channels as i64)?;
            pcm.samples
                .try_reserve(other.samples.len())
                .map_err(|e| e.to_string())?;
            pcm.samples.extend(other.samples);
        }
        dest.save(&pcm, json!({"inputCount":paths.len()}))
    })
}

/// Adjust integrated loudness and encode the normalized audio.
#[allow(clippy::too_many_arguments)]
pub(crate) fn normalize_json(
    input: &str,
    output: &str,
    format: &str,
    target: f64,
    rate: i64,
    channels: i64,
    bitrate: i64,
    overwrite: bool,
) -> String {
    io::response(|| {
        if !(-70.0..=0.0).contains(&target) {
            return Err("expected -70..0 LUFS".into());
        }
        let dest = Destination::new(output, format, rate, channels, bitrate, overwrite)?;
        let mut pcm = dest.prepare(backend::decode(input)?)?;
        dsp::normalize(&mut pcm, target)?;
        dest.save(&pcm, json!({"input":input,"targetLufs":target}))
    })
}

/// Return peak buckets and envelope timing in the Candle waveform response.
pub(crate) fn waveform_json(path: &str, buckets: i64) -> String {
    io::response(|| {
        let wave = crate::waveform(path, usize::try_from(buckets).unwrap_or(0))?;
        Ok(
            json!({"path":path,"buckets":buckets,"sampleRate":crate::waveform::RATE,
                  "sampleCount":wave.sample_count,"peaks":wave.peaks}),
        )
    })
}

/// Look up the number of bytes occupied by one raw PCM sample.
fn width(fmt: &str) -> Result<usize, String> {
    match fmt {
        "u8" => Ok(1),
        "s16le" => Ok(2),
        "s24le" => Ok(3),
        "s32le" | "f32le" => Ok(4),
        "f64le" => Ok(8),
        _ => Err(format!("unsupported PCM format: {fmt}")),
    }
}

/// Serialize normalized samples in the requested raw PCM representation.
fn write_samples(pcm: &Pcm, fmt: &str, out: &mut impl Write) -> std::io::Result<()> {
    for &x in &pcm.samples {
        match fmt {
            "u8" => out.write_all(&[(x * 128.0 + 128.0).round() as u8])?,
            "s16le" => out.write_all(&((x * 32768.0).round() as i16).to_le_bytes())?,
            "s24le" => out.write_all(
                &((x * 8388608.0).round().clamp(-8388608.0, 8388607.0) as i32).to_le_bytes()[..3],
            )?,
            "s32le" => out.write_all(&((x * 2147483648.0).round() as i32).to_le_bytes())?,
            "f32le" => out.write_all(&x.to_le_bytes())?,
            "f64le" => out.write_all(&f64::from(x).to_le_bytes())?,
            _ => unreachable!(),
        }
    }
    out.flush()
}

/// Decode an audio file and publish interleaved raw samples.
pub(crate) fn extract_pcm_json(
    input: &str,
    output: &str,
    fmt: &str,
    rate: i64,
    channels: i64,
    overwrite: bool,
) -> String {
    io::response(|| {
        width(fmt)?;
        let pcm = convert::adapt(backend::decode(input)?, rate, channels)?;
        let temp = io::TempOutput::new(output, overwrite)?;
        let file = crate::fs::File::create(temp.path()).map_err(|e| e.to_string())?;
        write_samples(&pcm, fmt, &mut BufWriter::new(file)).map_err(|e| e.to_string())?;
        let path = temp.commit()?;
        Ok(
            json!({"input":input,"output":output,"pcmFormat":fmt,"sampleRate":pcm.rate,"channels":pcm.channels,"sizeBytes":io::output_size(&path)}),
        )
    })
}

/// Validate frame boundaries and unpack raw PCM bytes into floating-point samples.
fn read_samples(bytes: &[u8], fmt: &str, channels: usize) -> Result<Vec<f32>, String> {
    let size = width(fmt)?;
    if bytes.is_empty() || bytes.len() % (size * channels) != 0 {
        return Err("expected whole non-empty PCM frames".into());
    }
    // chunks_exact and width guarantee the lengths of the fixed-size arrays below.
    bytes
        .chunks_exact(size)
        .map(|b| {
            let x = match fmt {
                "u8" => (b[0] as f32 - 128.0) / 128.0,
                "s16le" => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
                "s24le" => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0,
                "s32le" => i32::from_le_bytes(b.try_into().unwrap()) as f32 / 2147483648.0,
                "f32le" => f32::from_le_bytes(b.try_into().unwrap()),
                "f64le" => f64::from_le_bytes(b.try_into().unwrap()) as f32,
                _ => unreachable!(),
            };
            if x.is_finite() {
                Ok(x)
            } else {
                Err("non-finite PCM sample".into())
            }
        })
        .collect()
}

/// Interpret raw input using the supplied layout and encode it to a media file.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_pcm_json(
    input: &str,
    output: &str,
    fmt: &str,
    rate: i64,
    channels: i64,
    format: &str,
    bitrate: i64,
    overwrite: bool,
) -> String {
    io::response(|| {
        io::validate_input(input)?;
        let (rate, channels) = convert::layout(rate, channels)?;
        let dest = Destination::new(output, format, 0, 0, bitrate, overwrite)?;
        let samples = read_samples(
            &crate::fs::read(input).map_err(|e| e.to_string())?,
            fmt,
            channels,
        )?;
        let pcm = dest.prepare(Pcm {
            rate,
            channels,
            samples,
        })?;
        dest.save(&pcm, json!({"input":input,"inputFormat":fmt}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Check sample conversion through the supported raw PCM formats.
    #[test]
    fn pcm_roundtrip() {
        let pcm = Pcm {
            rate: 44100,
            channels: 2,
            samples: vec![-1.0, -0.5, 0.0, 0.75],
        };
        for fmt in ["u8", "s16le", "s24le", "s32le", "f32le", "f64le"] {
            let mut bytes = Vec::new();
            write_samples(&pcm, fmt, &mut bytes).unwrap();
            assert_eq!(read_samples(&bytes, fmt, 2).unwrap(), pcm.samples);
            bytes.pop();
            assert!(read_samples(&bytes, fmt, 2).is_err());
        }
    }
}
