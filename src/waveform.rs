//! Streaming, peak-preserving envelope for the public API and GUI.
//! A sinc-resampled mono track loses short transients and cancels opposite
//! stereo channels. Reduce the original samples before discarding a packet.
/// Time grid in hertz used to report the equivalent envelope length.
pub const RATE: u32 = 4000;

/// Display peaks and their duration on the envelope time grid.
#[derive(Debug)]
pub struct Waveform {
    /// Equivalent length at RATE, independent of the display resolution.
    pub sample_count: usize,
    /// Maximum absolute amplitude across all channels, in [0, 1].
    pub peaks: Vec<f32>,
}

/// Streaming reducer that bounds storage by combining adjacent peak bins.
pub(crate) struct Envelope {
    buckets: usize,
    limit: usize,
    frames: u64,
    rate: u32,
    // A bin covers max(source rate / RATE, 1) source frames initially.
    // Merge neighbours as needed to bound memory on hour-long recordings.
    stride: u64,
    phase: u64,
    bins: Vec<f32>,
}

impl Envelope {
    /// Choose an intermediate bin budget for the requested display width.
    pub(crate) fn new(buckets: usize) -> Self {
        Self {
            buckets,
            limit: (buckets * 32).clamp(65536, 2_097_152),
            frames: 0,
            rate: 0,
            stride: 0,
            phase: 0,
            bins: Vec::new(),
        }
    }

    /// Accumulate absolute peaks across channels without cancelling opposite phases.
    pub(crate) fn push(&mut self, rate: u32, channels: usize, data: &[f32]) -> Result<(), String> {
        if rate == 0 || channels == 0 || data.len() % channels != 0 {
            return Err("incomplete audio frame".into());
        }
        if self.rate == 0 {
            self.rate = rate;
            self.stride = rate.max(RATE) as u64;
        }
        if self.rate != rate {
            return Err("audio rate changed while sampling waveform".into());
        }
        self.frames += (data.len() / channels) as u64;
        let mut peak = self.bins.last().copied().unwrap_or_default();
        for frame in data.chunks_exact(channels) {
            if self.phase >= self.stride || self.bins.is_empty() {
                if let Some(last) = self.bins.last_mut() {
                    *last = peak;
                    self.phase -= self.stride;
                }
                if self.bins.len() == self.limit {
                    for i in 0..self.limit / 2 {
                        self.bins[i] = self.bins[2 * i].max(self.bins[2 * i + 1]);
                    }
                    self.bins.truncate(self.limit / 2);
                    self.stride *= 2;
                }
                self.bins.push(0.0);
                peak = 0.0;
            }
            for &x in frame {
                if x.is_finite() {
                    peak = peak.max(x.abs().min(1.0));
                }
            }
            self.phase += RATE as u64;
        }
        if let Some(last) = self.bins.last_mut() {
            *last = peak;
        }
        Ok(())
    }

    /// Reduce the collected peaks into display buckets and compute their time span.
    pub(crate) fn finish(self) -> Result<Waveform, String> {
        if self.frames == 0 {
            return Err("empty audio stream".into());
        }
        let sample_count =
            ((self.frames as f64 * RATE as f64 / self.rate as f64).round() as usize).max(1);
        let n = self.bins.len();
        let boundary = |k: usize| (k as u64 * n as u64 / self.buckets as u64) as usize;
        let peaks = (0..self.buckets)
            .map(|i| {
                let start = boundary(i);
                let end = boundary(i + 1).max(start + 1);
                self.bins[start..end].iter().copied().fold(0.0f32, f32::max)
            })
            .collect();
        Ok(Waveform {
            sample_count,
            peaks,
        })
    }
}

/// Read uncompressed WAV in bounded, channel-aligned packets. Using the same
/// envelope as the platform decoders preserves short peaks across chunk edges.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pcm_wav<R: std::io::Read>(
    mut reader: hound::WavReader<R>,
    buckets: usize,
) -> Result<Waveform, String> {
    let spec = reader.spec();
    if !(1..=8).contains(&spec.channels) || spec.sample_rate == 0 {
        return Err("unsupported WAV layout".into());
    }
    let channels = spec.channels as usize;
    let mut envelope = Envelope::new(buckets);
    let mut packet = Vec::with_capacity(2048 * channels);
    let mut accept = |value| {
        packet.push(value);
        if packet.len() == 2048 * channels {
            envelope.push(spec.sample_rate, channels, &packet)?;
            packet.clear();
        }
        Ok::<(), String>(())
    };
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, bits @ (8 | 16 | 24 | 32)) => {
            let scale = 1.0 / (1u64 << (bits - 1)) as f32;
            for sample in reader.samples::<i32>() {
                accept(sample.map_err(|e| e.to_string())? as f32 * scale)?;
            }
        }
        (hound::SampleFormat::Float, 32) => {
            for sample in reader.samples::<f32>() {
                accept(sample.map_err(|e| e.to_string())?)?;
            }
        }
        _ => return Err("unsupported WAV encoding".into()),
    }
    if !packet.is_empty() {
        envelope.push(spec.sample_rate, channels, &packet)?;
    }
    envelope.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare the WAV fast path with standard reduction for varied bit depths and packet sizes.
    #[test]
    fn wav_matches_envelope_across_depths_and_partial_packets() {
        use hound::SampleFormat::{Float, Int};
        for (format, bits) in [(Int, 8), (Int, 16), (Int, 24), (Int, 32), (Float, 32)] {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: bits,
                sample_format: format,
            };
            let mut bytes = std::io::Cursor::new(Vec::new());
            let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
            let mut samples = vec![0.0f32; 2 * 4097];
            samples[0] = -0.25;
            samples[4095] = -0.5;
            samples[4096] = 0.5;
            samples[8192] = -0.75;
            samples[8193] = 0.75;
            for &x in &samples {
                if format == Int {
                    writer
                        .write_sample((x * (1u64 << (bits - 1)) as f32) as i32)
                        .unwrap();
                } else {
                    writer.write_sample(x).unwrap();
                }
            }
            writer.finalize().unwrap();
            bytes.set_position(0);
            let wave = pcm_wav(hound::WavReader::new(bytes).unwrap(), 31).unwrap();
            let mut reference = Envelope::new(31);
            reference.push(spec.sample_rate, 2, &samples).unwrap();
            let expected = reference.finish().unwrap();
            assert_eq!(wave.peaks, expected.peaks);
            assert_eq!(wave.sample_count, expected.sample_count);
            assert_eq!(wave.peaks[30], 0.75);
        }
    }

    /// Verify that peak reduction retains isolated transients and antiphase signals.
    #[test]
    fn short_antiphase_and_transient_survive() {
        let mut e = Envelope::new(8);
        e.push(48000, 2, &[0.75, -0.75]).unwrap();
        assert_eq!(e.finish().unwrap().peaks, [0.75; 8]);
        let mut e = Envelope::new(2);
        e.push(8000, 1, &[0.0, -0.8, 0.0, 0.0]).unwrap();
        assert_eq!(e.finish().unwrap().peaks, [0.8, 0.0]);
    }

    /// Confirm that changing decoder chunk boundaries leaves long envelopes unchanged.
    #[test]
    fn packet_boundaries_do_not_change_long_envelopes() {
        let mut samples = vec![0.0; 1_750_001];
        samples[0] = -0.5;
        samples[1_750_000] = 0.75;
        let mut whole = Envelope::new(64);
        whole.push(44100, 1, &samples).unwrap();
        let mut split = Envelope::new(64);
        for chunk in samples.chunks(517) {
            split.push(44100, 1, chunk).unwrap();
            assert!(split.bins.len() <= split.limit);
        }
        let actual = split.finish().unwrap();
        assert_eq!(actual.peaks, whole.finish().unwrap().peaks);
        assert_eq!((actual.peaks[0], actual.peaks[63]), (0.5, 0.75));
        assert_eq!(actual.sample_count, 158730);
    }
}
