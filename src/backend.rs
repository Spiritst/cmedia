//! Codec selection. Windows uses built-in media services, not an executable.
use crate::Pcm;
use serde_json::Value;
use std::path::Path;

#[cfg(all(windows, not(feature = "portable")))]
mod system {
    use windows::Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFShutdown, MFStartup},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    };
    /// Thread-local COM and Media Foundation lifetime guard.
    pub(super) struct Session(bool);
    impl Session {
        /// Start media services while respecting the host's COM apartment.
        pub(super) fn new() -> Result<Self, String> {
            // Respect the host's existing apartment, including GUI STA threads.
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                    return Err(format!("COM initialization: {hr:?}"));
                }
                if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                    if hr.is_ok() {
                        CoUninitialize();
                    }
                    return Err(format!("Media Foundation initialization: {e}"));
                }
                Ok(Self(hr.is_ok()))
            }
        }
    }
    impl Drop for Session {
        /// Shut down media services and balance only the COM initialization owned here.
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
                if self.0 {
                    CoUninitialize();
                }
            }
        }
    }
}

/// Choose a reader by container and retry through the alternate backend when available.
#[cfg(all(windows, not(feature = "portable")))]
fn read<T>(
    path: &str,
    native: impl Fn(&str) -> Result<T, String>,
    #[cfg(feature = "extended")] fallback: impl Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    crate::io::validate_input(path)?;
    // These handlers may be absent or return zero duration on Windows.
    #[cfg(feature = "extended")]
    if matches!(
        Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "flac" | "ogg" | "oga" | "aac" | "adts"
    ) {
        return fallback(path)
            .or_else(|_| system::Session::new().and_then(|_session| native(path)));
    }
    let result = system::Session::new().and_then(|_session| native(path));
    #[cfg(feature = "extended")]
    let result =
        result.or_else(|e| fallback(path).map_err(|other| format!("{e}; fallback: {other}")));
    result
}

/// Extract display peaks, using a direct PCM path for supported WAV files.
pub(crate) fn waveform(path: &str, buckets: usize) -> Result<crate::Waveform, String> {
    // PCM WAV needs no platform codec startup. Keep the normal backend for
    // compressed WAV, nonstandard headers, or a misleading file extension.
    if Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("wave"))
    {
        crate::io::validate_input(path)?;
        if let Ok(reader) = hound::WavReader::open(path) {
            if let Ok(wave) = crate::waveform::pcm_wav(reader, buckets) {
                return Ok(wave);
            }
        }
    }
    #[cfg(all(windows, not(feature = "portable")))]
    {
        read(
            path,
            |p| crate::winread::waveform(p, buckets),
            #[cfg(feature = "extended")]
            |p| crate::probe::waveform(p, buckets),
        )
    }
    #[cfg(any(not(windows), feature = "portable"))]
    {
        crate::probe::waveform(path, buckets)
    }
}

/// Read normalized metadata through the configured codec backend.
pub(crate) fn probe(path: &str) -> Result<Value, String> {
    #[cfg(all(windows, not(feature = "portable")))]
    {
        read(
            path,
            crate::winread::probe_value,
            #[cfg(feature = "extended")]
            crate::probe::probe_value,
        )
    }
    #[cfg(any(not(windows), feature = "portable"))]
    {
        crate::probe::probe_value(path)
    }
}

/// Decode interleaved samples and require at least one complete audio frame.
pub(crate) fn decode(path: &str) -> Result<Pcm, String> {
    #[cfg(all(windows, not(feature = "portable")))]
    let pcm = read(
        path,
        crate::winread::decode,
        #[cfg(feature = "extended")]
        crate::probe::decode,
    )?;
    #[cfg(any(not(windows), feature = "portable"))]
    let pcm = crate::probe::decode(path)?;
    if pcm.rate == 0
        || pcm.channels == 0
        || pcm.samples.is_empty()
        || pcm.samples.len() % pcm.channels != 0
    {
        return Err(format!("no complete frames in {path}"));
    }
    Ok(pcm)
}

/// Quantize floating-point samples to signed 16-bit PCM and finalize a WAV file.
fn wav(pcm: &Pcm, path: &Path) -> Result<(), hound::Error> {
    let spec = hound::WavSpec {
        channels: pcm.channels as u16,
        sample_rate: pcm.rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut out = hound::WavWriter::create(path, spec)?;
    for &sample in &pcm.samples {
        out.write_sample((sample * 32768.0).round() as i16)?;
    }
    out.finalize()
}

/// Dispatch output to the codec enabled for the selected format.
pub(crate) fn encode(pcm: &Pcm, path: &Path, format: &str, kbps: u32) -> Result<(), String> {
    match format {
        "wav" => wav(pcm, path).map_err(|e| e.to_string()),
        #[cfg(feature = "extended")]
        "ogg" | "flac" => crate::encode::encode(pcm, path, format, kbps),
        #[cfg(not(feature = "extended"))]
        "ogg" | "flac" => Err(format!(
            "{format} encoding requires the extended audio backend"
        )),
        #[cfg(any(not(windows), feature = "portable"))]
        "mp3" => crate::portable_mp3::encode(pcm, path, format, kbps),
        #[cfg(any(not(windows), feature = "portable"))]
        _ => crate::portable_aac::encode(pcm, path, format, kbps),
        #[cfg(all(windows, not(feature = "portable")))]
        _ => {
            if pcm.channels > 2 {
                return Err("Windows compressed output requires mono or stereo".into());
            }
            let _session = system::Session::new()?;
            if format == "mp3" {
                crate::aac::sink(pcm, path, format, kbps)
            } else {
                crate::aac::encode(pcm, path, format, kbps)
            }
        }
    }
}
