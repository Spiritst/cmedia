//! Interleaved PCM conversions and linked-channel loudness adjustment.
use crate::Pcm;
use ebur128::{Channel, EbuR128, Mode};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

// The PCM API carries a channel count, not a speaker mask. Use the same
// mono, stereo, 2.1, 4.0, 5.0, 5.1, 6.1 and 7.1 order for mixing and R128.
/// Map a channel count to the speaker order used by mixing and loudness analysis.
fn layout(channels: usize) -> &'static [Channel] {
    use Channel::{
        Center as C, Left as L, LeftSurround as Sl, Mm135 as Br, Mp135 as Bl, Mp180 as Bc,
        Right as R, RightSurround as Sr, Unused as Lfe,
    };
    match channels {
        1 => &[C],
        2 => &[L, R],
        3 => &[L, R, Lfe],
        4 => &[L, R, C, Bc],
        5 => &[L, R, C, Sl, Sr],
        6 => &[L, R, C, Lfe, Sl, Sr],
        7 => &[L, R, C, Lfe, Bc, Sl, Sr],
        8 => &[L, R, C, Lfe, Bl, Br, Sl, Sr],
        _ => &[],
    }
}

/// Check the sample layout before processing interleaved frames.
fn validate(pcm: &Pcm) -> Result<(), String> {
    if layout(pcm.channels).is_empty()
        || !(1000..=768_000).contains(&pcm.rate)
        || pcm.samples.len() % pcm.channels != 0
    {
        return Err("invalid PCM channel count, rate or frame length".into());
    }
    if pcm.samples.iter().any(|s| !s.is_finite()) {
        return Err("non-finite PCM sample".into());
    }
    Ok(())
}

/// Allocate a checked, zero-filled interleaved sample buffer.
fn buffer(frames: usize, channels: usize) -> Result<Vec<f32>, String> {
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(frames.checked_mul(channels).ok_or("PCM size overflow")?)
        .map_err(|e| format!("cannot allocate PCM: {e}"))?;
    Ok(samples)
}

/// Remix channels using the source and destination speaker layouts.
fn remix(pcm: &mut Pcm, channels: usize) -> Result<(), String> {
    use Channel::*;
    use std::f32::consts::FRAC_1_SQRT_2 as HALF_POWER;
    let output = layout(channels);
    let mut matrix = [[0.0f32; 8]; 8];
    for (i, &speaker) in layout(pcm.channels).iter().enumerate() {
        // Keep matching speakers, fold missing surrounds towards the same
        // side, and never synthesize bass or fold an absent LFE into mains.
        if let Some(j) = output.iter().position(|&s| s == speaker) {
            matrix[j][i] = 1.0;
        } else if speaker == Unused {
            continue;
        } else if channels == 1 {
            matrix[0][i] = match speaker {
                Left | Right => 0.5,
                _ => HALF_POWER * 0.5,
            };
        } else if output.contains(&LeftSurround) {
            let side = channels - 2;
            if speaker != Mm135 {
                matrix[side][i] = HALF_POWER;
            }
            if speaker != Mp135 {
                matrix[side + 1][i] = HALF_POWER;
            }
        } else if channels == 4 {
            matrix[3][i] = HALF_POWER;
        } else {
            let gain = if pcm.channels == 1 { 1.0 } else { HALF_POWER };
            if !matches!(speaker, RightSurround | Mm135) {
                matrix[0][i] = gain;
            }
            if !matches!(speaker, LeftSurround | Mp135) {
                matrix[1][i] = gain;
            }
        }
    }
    // Use a common headroom factor to preserve the relative speaker balance.
    let scale = matrix
        .iter()
        .map(|row| row.iter().sum::<f32>())
        .fold(1.0, f32::max);
    let mut samples = buffer(pcm.samples.len() / pcm.channels, channels)?;
    for frame in pcm.samples.chunks_exact(pcm.channels) {
        for row in &matrix[..channels] {
            samples.push(frame.iter().zip(row).map(|(s, w)| s * w).sum::<f32>() / scale);
        }
    }
    pcm.channels = channels;
    pcm.samples = samples;
    Ok(())
}

/// Change sample rate with a band-limited sinc filter and compensate for delay.
fn resample(pcm: &mut Pcm, rate: u32) -> Result<(), String> {
    let ratio = rate as f64 / pcm.rate as f64;
    let frames = pcm.samples.len() / pcm.channels;
    let wanted = ((frames as f64 * ratio).round() as usize).max(1);
    let mut samples = buffer(wanted, pcm.channels)?;
    // Widen the anti-alias filter with the decimation ratio. Bound the
    // planar scratch space even for extreme upsampling ratios.
    let chunk = (4096.0 / ratio.max(1.0)).ceil() as usize;
    let params = SincInterpolationParameters {
        sinc_len: (192.0 / ratio.min(1.0)).ceil() as usize,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Cubic,
        oversampling_factor: 32,
        window: WindowFunction::BlackmanHarris2,
    };
    let phase_step = 1.0 / params.oversampling_factor as f64;
    let mut sinc = SincFixedIn::<f32>::new(ratio, 1.0, params, chunk, pcm.channels)
        .map_err(|e| e.to_string())?;
    // SincFixedIn buffers its lookahead internally. Its first output is
    // centred on input frame 1/ratio - 1 + one sinc-table phase step.
    // Align the time origin to within half an output frame, including
    // downsampling where the first unpadded sample can miss an impulse.
    let prefix = (1.0 / ratio).ceil() as usize - 1;
    let mut delay =
        ((((prefix + 1) as f64 - phase_step) * ratio).round() as usize).saturating_sub(1);
    let mut input = sinc.input_buffer_allocate(true);
    let mut output = sinc.output_buffer_allocate(true);
    let mut source =
        std::iter::repeat_n(&[0.0; 8][..], prefix).chain(pcm.samples.chunks_exact(pcm.channels));
    // Keep feeding zeroes after EOF to flush the filter, excluding its
    // phase offset and any padding from the final interleaved frame count.
    while samples.len() / pcm.channels < wanted {
        for i in 0..chunk {
            let frame = source.next().unwrap_or(&[0.0; 8]);
            for (channel, &value) in input.iter_mut().zip(frame) {
                channel[i] = value;
            }
        }
        let (_, n) = sinc
            .process_into_buffer(&input, &mut output, None)
            .map_err(|e| e.to_string())?;
        let start = delay.min(n);
        delay -= start;
        let remaining = wanted - samples.len() / pcm.channels;
        for i in start..n.min(start + remaining) {
            samples.extend(output.iter().map(|channel| channel[i]));
        }
    }
    pcm.samples = samples;
    Ok(())
}

/// Adapt both sample rate and channel layout while limiting intermediate work.
pub(crate) fn adapt(mut pcm: Pcm, rate: u32, channels: usize) -> Result<Pcm, String> {
    validate(&pcm)?;
    if layout(channels).is_empty() || !(1000..=768_000).contains(&rate) {
        return Err("invalid target channels or sample rate".into());
    }
    // Resample the smaller number of channels.
    if channels < pcm.channels {
        remix(&mut pcm, channels)?;
    }
    if pcm.rate != rate && !pcm.samples.is_empty() {
        resample(&mut pcm, rate)?;
    }
    pcm.rate = rate;
    if channels > pcm.channels {
        remix(&mut pcm, channels)?;
    }
    Ok(pcm)
}

/// Apply one gain across channels to approach the target loudness within the peak limit.
pub(crate) fn normalize(pcm: &mut Pcm, target: f64) -> Result<(), String> {
    validate(pcm)?;
    if !(-70.0..=0.0).contains(&target) {
        return Err("target LUFS must be between -70 and 0".into());
    }
    if pcm.samples.is_empty() {
        return Ok(());
    }
    // At very low rates the K-weighting shelf can exceed Nyquist and
    // become unstable. Upsample only the analysis copy in that case.
    let analysis;
    let (rate, data) = if pcm.rate < 8000 {
        analysis = adapt(
            Pcm {
                rate: pcm.rate,
                channels: pcm.channels,
                samples: pcm.samples.clone(),
            },
            8000,
            pcm.channels,
        )?;
        (analysis.rate, &analysis.samples)
    } else {
        (pcm.rate, &pcm.samples)
    };
    let mut meter = EbuR128::new(pcm.channels as u32, rate, Mode::I | Mode::TRUE_PEAK)
        .map_err(|e| e.to_string())?;
    meter
        .set_channel_map(layout(pcm.channels))
        .map_err(|e| e.to_string())?;
    meter.add_frames_f32(data).map_err(|e| e.to_string())?;
    // Complete the first 400 ms gating block for short clips, and drain
    // the true-peak interpolator without adding frames to the returned PCM.
    let block = 4 * ((rate as usize + 5) / 10);
    let padding = block.saturating_sub(data.len() / pcm.channels).max(32);
    meter
        .add_frames_f32(&vec![0.0; padding * pcm.channels])
        .map_err(|e| e.to_string())?;
    let loudness = meter.loudness_global().map_err(|e| e.to_string())?;
    let mut peak = pcm
        .samples
        .iter()
        .fold(0.0f64, |max, s| max.max(s.abs() as f64));
    for channel in 0..pcm.channels {
        peak = peak.max(meter.true_peak(channel as u32).map_err(|e| e.to_string())?);
    }
    if peak == 0.0 {
        return Ok(());
    }
    // Silence and material below the absolute gate have no finite LUFS.
    // Never amplify those, but still enforce the -1.5 dBTP ceiling.
    let gain = if loudness.is_finite() {
        10f64.powf((target - loudness) / 20.0)
    } else {
        1.0
    };
    let gain = gain.min(10f64.powf(-1.5 / 20.0) / peak);
    for sample in &mut pcm.samples {
        *sample = (*sample as f64 * gain) as f32;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generate a repeatable sinusoidal test signal at the specified frequency.
    fn tone(hz: f32, frames: usize) -> Pcm {
        Pcm {
            rate: 48000,
            channels: 1,
            samples: (0..frames)
                .map(|i| 0.1 * (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin())
                .collect(),
        }
    }

    /// Check supported input and output channel combinations.
    #[test]
    fn remix_all_layouts() {
        for input in 1..=8 {
            for output in 1..=8 {
                let pcm = Pcm {
                    rate: 48000,
                    channels: input,
                    samples: vec![1.; 2 * input],
                };
                let pcm = adapt(pcm, 48000, output).unwrap();
                assert_eq!(pcm.samples.len(), 2 * output);
                assert!(pcm.samples.contains(&1.0));
                assert!(pcm.samples.iter().all(|s| s.abs() <= 1.0));
            }
        }
        let stereo = Pcm {
            rate: 48000,
            channels: 2,
            samples: vec![1., -1., 1., 0.],
        };
        assert_eq!(adapt(stereo, 48000, 1).unwrap().samples, [0., 0.5]);
    }

    /// Verify output duration and suppression of frequencies above the new Nyquist limit.
    #[test]
    fn resampling_preserves_timing_and_rejects_aliases() {
        for rate in [8000, 44100, 96000] {
            let mut pcm = tone(0., 4800);
            pcm.samples[4320] = 1.;
            let out = adapt(pcm, rate, 1).unwrap();
            assert_eq!(out.samples.len(), rate as usize / 10);
            let peak = out
                .samples
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            assert_eq!(peak.0, rate as usize * 9 / 100);
        }
        let out = adapt(tone(12000., 4800), 16000, 1).unwrap();
        assert!(out.samples[100..1500].iter().all(|s| s.abs() < 0.0001));
    }

    /// Check the measured loudness target and the maximum allowed sample peak.
    #[test]
    fn measured_loudness_and_peak_ceiling() {
        let mut pcm = tone(1000., 48000);
        normalize(&mut pcm, -18.).unwrap();
        let mut meter = EbuR128::new(1, pcm.rate, Mode::I).unwrap();
        meter.add_frames_f32(&pcm.samples).unwrap();
        assert!((meter.loudness_global().unwrap() + 18.).abs() < 0.05);
        normalize(&mut pcm, 0.).unwrap();
        let mut meter = EbuR128::new(1, pcm.rate, Mode::TRUE_PEAK).unwrap();
        meter.add_frames_f32(&pcm.samples).unwrap();
        assert!((meter.true_peak(0).unwrap() - 10f64.powf(-1.5 / 20.)).abs() < 0.001);
    }

    /// Verify that normalization preserves the frame count for silence and short clips.
    #[test]
    fn silence_and_short_clips_keep_their_length() {
        let mut silent = tone(0., 100);
        normalize(&mut silent, -16.).unwrap();
        assert_eq!(silent.samples, vec![0.; 100]);
        for rate in [1000, 48000] {
            let mut pcm = Pcm {
                rate,
                channels: 1,
                samples: vec![1.],
            };
            normalize(&mut pcm, -16.).unwrap();
            assert_eq!(pcm.samples.len(), 1);
            assert!((0.1..0.842).contains(&pcm.samples[0]));
        }
    }
}
