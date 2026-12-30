#![allow(non_snake_case)]
include!(concat!(env!("CANDLE_ROOT"), "/include/candle/extension.rs"));
mod api {
    use super::Host;
    pub use super::waveform::*;
    pub fn audio_probe_json(_host: &Host, path: &str) -> String {
        crate::audio_probe_json(path)
    }
    pub fn audio_convert_json(
        _host: &Host,
        input: &str,
        output: &str,
        format: &str,
        sample_rate: i64,
        channels: i64,
        bitrate_kbps: i64,
        overwrite: bool,
    ) -> String {
        crate::audio_convert_json(
            input,
            output,
            format,
            sample_rate,
            channels,
            bitrate_kbps,
            overwrite,
        )
    }
    pub fn audio_trim_json(
        _host: &Host,
        input: &str,
        output: &str,
        format: &str,
        start_ms: i64,
        end_ms: i64,
        sample_rate: i64,
        channels: i64,
        bitrate_kbps: i64,
        overwrite: bool,
    ) -> String {
        crate::audio_trim_json(
            input,
            output,
            format,
            start_ms,
            end_ms,
            sample_rate,
            channels,
            bitrate_kbps,
            overwrite,
        )
    }
    pub fn audio_merge_json(
        _host: &Host,
        inputs_json: &str,
        output: &str,
        format: &str,
        sample_rate: i64,
        channels: i64,
        bitrate_kbps: i64,
        overwrite: bool,
    ) -> String {
        crate::audio_merge_json(
            inputs_json,
            output,
            format,
            sample_rate,
            channels,
            bitrate_kbps,
            overwrite,
        )
    }
    pub fn audio_normalize_json(
        _host: &Host,
        input: &str,
        output: &str,
        format: &str,
        target_lufs: f64,
        sample_rate: i64,
        channels: i64,
        bitrate_kbps: i64,
        overwrite: bool,
    ) -> String {
        crate::audio_normalize_json(
            input,
            output,
            format,
            target_lufs,
            sample_rate,
            channels,
            bitrate_kbps,
            overwrite,
        )
    }
    pub fn audio_waveform_json(_host: &Host, path: &str, buckets: i64) -> String {
        crate::audio_waveform_json(path, buckets)
    }
    pub fn audio_extract_pcm_json(
        _host: &Host,
        input: &str,
        output: &str,
        pcm_format: &str,
        sample_rate: i64,
        channels: i64,
        overwrite: bool,
    ) -> String {
        crate::audio_extract_pcm_json(input, output, pcm_format, sample_rate, channels, overwrite)
    }
    pub fn audio_encode_pcm_json(
        _host: &Host,
        input_pcm: &str,
        output: &str,
        input_format: &str,
        sample_rate: i64,
        channels: i64,
        format: &str,
        bitrate_kbps: i64,
        overwrite: bool,
    ) -> String {
        crate::audio_encode_pcm_json(
            input_pcm,
            output,
            input_format,
            sample_rate,
            channels,
            format,
            bitrate_kbps,
            overwrite,
        )
    }
    pub fn audio_formats_json(_host: &Host) -> String {
        crate::audio_formats_json()
    }
}
macro_rules! media {
    ($package:ident; $($tail:tt)*) => {
        bind!(api; $($tail)*
            grandeur_audio_waveform(path:S,buckets:I)->I;
            grandeur_audio_waveform_at(index:I)->D;
        );
    }
}
audio_abi!(media);

// Keep the existing Grandeur waveform ABI available without linking a decoder
// into applications that never call the file-based waveform widget.
thread_local! {
    static PEAKS: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
}
mod waveform {
    use super::*;
    pub fn grandeur_audio_waveform(_h: &Host, path: &str, buckets: i64) -> i64 {
        let peaks = crate::waveform(path, buckets.clamp(8, 4096) as usize)
            .map(|w| w.peaks)
            .unwrap_or_default();
        let n = peaks.len();
        PEAKS.set(peaks);
        n as i64
    }
    pub fn grandeur_audio_waveform_at(_h: &Host, index: i64) -> f64 {
        PEAKS.with_borrow(|v| v.get(index as usize).copied().unwrap_or_default() as f64)
    }
}
