//! End-to-end engine checks for candle-media.
//!
//! The main workflow synthesizes its own PCM WAV. To also test audio extraction
//! from video, set CANDLE_AUDIO_TEST_MP4 and/or CANDLE_AUDIO_TEST_MKV to paths
//! of short video files with AAC audio.

use candle_media::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Per-test directory for source fixtures and converted outputs.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Create an isolated directory with a descriptive test label.
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "candle-media-{label}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create test directory");
        Self { path }
    }
}

impl Drop for TempDir {
    /// Remove the fixtures and output files when the test ends.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Parse a backend JSON response and include its text in case of a failure.
fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("invalid JSON response {text:?}: {e}"))
}

/// Write 800 milliseconds of a stereo 440 Hz tone as a 16-bit WAV.
fn make_wav(path: &Path) {
    let rate = 44_100u32;
    let frames = rate * 8 / 10;
    let data_size = frames * 4;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data_size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes()); // PCM
    wav.extend(2u16.to_le_bytes()); // stereo
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 4).to_le_bytes());
    wav.extend(4u16.to_le_bytes()); // bytes per frame
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(data_size.to_le_bytes());
    for frame in 0..frames {
        let phase = std::f64::consts::TAU * 440.0 * frame as f64 / rate as f64;
        let sample = (phase.sin() * 8192.0).round() as i16;
        wav.extend(sample.to_le_bytes());
        wav.extend(sample.to_le_bytes());
    }
    std::fs::write(path, wav).unwrap();
}

/// Check the duration and frequency of an extracted test tone.
fn check_tone(pcm: &Path, rate: usize, duration_ms: usize, tolerance_ms: usize) {
    let bytes = std::fs::read(pcm).unwrap();
    assert_eq!(bytes.len() % 2, 0);
    let frames = bytes.len() / 2;
    assert!(
        frames.abs_diff(rate * duration_ms / 1000) <= rate * tolerance_ms / 1000,
        "{pcm:?}: unexpected length {frames} frames at {rate} Hz"
    );
    // Measure the 440 Hz component in the middle 200 ms (88 cycles). Using
    // both quadratures ignores codec delay while rejecting silence and noise.
    let count = rate / 5;
    let start = (frames - count) / 2;
    let mut re = 0.0;
    let mut im = 0.0;
    for (n, pair) in bytes[2 * start..].chunks_exact(2).take(count).enumerate() {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
        let phase = std::f64::consts::TAU * 440.0 * n as f64 / rate as f64;
        re += sample * phase.cos();
        im += sample * phase.sin();
    }
    let amplitude = 2.0 * re.hypot(im) / count as f64;
    assert!(
        (0.05..0.5).contains(&amplitude),
        "{pcm:?}: 440 Hz amplitude {amplitude}"
    );
}

/// Decode a generated file and compare its length with the expected duration.
fn check_decoded(path: &Path, duration_ms: usize, tolerance_ms: usize) {
    let mut name = path.as_os_str().to_owned();
    name.push(".pcm");
    let pcm = PathBuf::from(name);
    let result = parse(&audio_extract_pcm_json(
        path_text(path),
        path_text(&pcm),
        "s16le",
        44100,
        1,
        false,
    ));
    assert_eq!(result["ok"], true, "decode {path:?}: {result}");
    check_tone(&pcm, 44100, duration_ms, tolerance_ms);
}

/// Read a required string field from a response.
fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Read a required integer field from a response.
fn i(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(-1)
}

/// Read a required floating-point field from a response.
fn f(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(-1.0)
}

/// Convert a fixture path to the string accepted by the public API.
fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Exercise probing, conversion, editing and raw PCM operations end to end.
#[test]
#[cfg(feature = "extended")]
fn complete_audio_workflow() {
    // Include spaces and non-ASCII characters in every generated path.
    let root = TempDir::new("音频 workflow");
    let source = root.path.join("源 音频.wav");
    make_wav(&source);
    let source_text = path_text(&source);

    let formats = parse(&audio_formats_json());
    assert_eq!(formats["ok"], true);
    assert_eq!(formats["formats"].as_array().map(Vec::len), Some(8));

    let info = parse(&audio_probe_json(source_text.clone()));
    assert_eq!(info["ok"], true, "probe source: {info}");
    assert_eq!(s(&info, "format"), "wav");
    assert_eq!(s(&info, "codec"), "pcm_s16le");
    assert_eq!(i(&info, "sampleRate"), 44100);
    assert_eq!(i(&info, "channels"), 2);
    assert!((f(&info, "durationMs") - 800.0).abs() < 30.0);
    assert!(i(&info, "sizeBytes") > 1000);
    assert!(info["tags"].is_object());

    // Every format is encoded from the same WAV and decoded back to WAV.
    let matrix = [
        ("wav", "pcm_s16le"),
        ("ogg", "vorbis"),
        ("mp3", "mp3"),
        ("flac", "flac"),
        ("aac", "aac"),
        ("m4a", "aac"),
        ("mp4", "aac"),
        ("mkv", "aac"),
    ];
    for (format, expected_codec) in matrix {
        let output = root.path.join(format!("转换 输出.{format}"));
        let output_text = path_text(&output);
        // Leave format empty for one target to exercise extension inference.
        let explicit_format = if format == "ogg" { "" } else { format };
        let response = parse(&audio_convert_json(
            source_text.clone(),
            output_text.clone(),
            explicit_format,
            0,
            0,
            0,
            false,
        ));
        assert_eq!(response["ok"], true, "convert {format}: {response}");
        assert_eq!(s(&response, "format"), format);
        assert!(output.is_file(), "missing converted file {format}");
        assert_eq!(
            i(&response, "sizeBytes"),
            std::fs::metadata(&output).unwrap().len() as i64
        );

        let probed = parse(&audio_probe_json(output_text.clone()));
        assert_eq!(probed["ok"], true, "probe converted {format}: {probed}");
        assert_eq!(s(&probed, "codec"), expected_codec, "codec for {format}");
        assert_eq!(i(&probed, "streamCount"), 1);
        assert_eq!(i(&probed, "sampleRate"), 44100, "rate for {format}");
        assert_eq!(i(&probed, "channels"), 2, "channels for {format}");
        assert!(
            (f(&probed, "durationMs") - 800.0).abs() < 100.0,
            "duration for {format}: {probed}"
        );

        let back = root.path.join(format!("还原 输出.{format}.wav"));
        let decoded = parse(&audio_convert_json(
            output_text.clone(),
            path_text(&back),
            "wav",
            0,
            0,
            0,
            false,
        ));
        assert_eq!(
            decoded["ok"], true,
            "decode {format} back to WAV: {decoded}"
        );
        let back_info = parse(&audio_probe_json(path_text(&back)));
        assert_eq!(s(&back_info, "codec"), "pcm_s16le");
        assert_eq!(i(&back_info, "sampleRate"), 44100);
        assert_eq!(i(&back_info, "channels"), 2);
        check_decoded(&back, 800, 100);

        let wave = parse(&audio_waveform_json(output_text, 32));
        assert_eq!(wave["ok"], true, "waveform {format}: {wave}");
        assert_eq!(wave["peaks"].as_array().map(Vec::len), Some(32));
        assert!(
            wave["peaks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|peak| peak.as_f64().unwrap_or(0.0) > 0.01),
            "silent waveform for {format}: {wave}"
        );
    }

    // Exercise the remaining pairs, including conversions from both containers.
    for (from, _) in matrix {
        let input = root.path.join(format!("转换 输出.{from}"));
        for (to, codec) in matrix {
            if to == "wav" {
                continue;
            }
            let dest = root.path.join(format!("{from}-to.{to}"));
            let result = parse(&audio_convert_json(
                path_text(&input),
                path_text(&dest),
                "",
                0,
                0,
                0,
                false,
            ));
            assert_eq!(result["ok"], true, "{from}->{to}: {result}");
            let meta = parse(&audio_probe_json(path_text(&dest)));
            assert_eq!(s(&meta, "codec"), codec, "{from}->{to}: {meta}");
            // Allow for two generations of encoder priming and padding.
            assert!(
                (f(&meta, "durationMs") - 800.0).abs() < 150.0,
                "{from}->{to}: {meta}"
            );
            check_decoded(&dest, 800, 150);
        }
    }

    // Trim -> WAV, then merge two copies -> FLAC.
    let trimmed = root.path.join("裁切.wav");
    let trim = parse(&audio_trim_json(
        source_text.clone(),
        path_text(&trimmed),
        "wav",
        200,
        600,
        0,
        0,
        0,
        false,
    ));
    assert_eq!(trim["ok"], true, "trim: {trim}");
    assert_eq!(i(&trim, "startMs"), 200);
    assert_eq!(i(&trim, "endMs"), 600);
    let trim_info = parse(&audio_probe_json(path_text(&trimmed)));
    let trim_duration = f(&trim_info, "durationMs");
    check_decoded(&trimmed, 400, 1);
    assert!(
        (350.0..480.0).contains(&trim_duration),
        "trim duration {trim_duration}"
    );

    let merged = root.path.join("合并.flac");
    let inputs_json =
        serde_json::to_string(&vec![path_text(&trimmed), path_text(&trimmed)]).unwrap();
    let merge = parse(&audio_merge_json(
        inputs_json,
        path_text(&merged),
        "flac",
        0,
        0,
        0,
        false,
    ));
    assert_eq!(merge["ok"], true, "merge: {merge}");
    assert_eq!(i(&merge, "inputCount"), 2);
    assert_eq!(i(&merge, "sampleRate"), 44100);
    assert_eq!(i(&merge, "channels"), 2);
    let merged_info = parse(&audio_probe_json(path_text(&merged)));
    let merged_duration = f(&merged_info, "durationMs");
    check_decoded(&merged, 800, 1);
    assert!(
        (650.0..950.0).contains(&merged_duration),
        "merged duration {merged_duration}"
    );

    // Loudness normalization preserves duration and produces a valid file.
    let normalized = root.path.join("响度.wav");
    let norm = parse(&audio_normalize_json(
        source_text.clone(),
        path_text(&normalized),
        "wav",
        -16.0,
        0,
        0,
        0,
        false,
    ));
    assert_eq!(norm["ok"], true, "normalize: {norm}");
    assert_eq!(f(&norm, "targetLufs"), -16.0);
    let norm_info = parse(&audio_probe_json(path_text(&normalized)));
    assert_eq!(s(&norm_info, "codec"), "pcm_s16le");
    assert!((f(&norm_info, "durationMs") - 800.0).abs() < 5.0);
    check_decoded(&normalized, 800, 5);

    // Decode to raw PCM at a new rate/layout, then encode it to FLAC.
    let pcm = root.path.join("样本 s16le.pcm");
    let extracted = parse(&audio_extract_pcm_json(
        source_text.clone(),
        path_text(&pcm),
        "s16le",
        22050,
        1,
        false,
    ));
    assert_eq!(extracted["ok"], true, "extract PCM: {extracted}");
    assert_eq!(i(&extracted, "sampleRate"), 22050);
    assert_eq!(i(&extracted, "channels"), 1);
    let pcm_size = std::fs::metadata(&pcm).unwrap().len() as i64;
    assert_eq!(i(&extracted, "sizeBytes"), pcm_size);
    check_tone(&pcm, 22050, 800, 5);

    let encoded = root.path.join("从 PCM 编码.flac");
    let encode = parse(&audio_encode_pcm_json(
        path_text(&pcm),
        path_text(&encoded),
        "s16le",
        22050,
        1,
        "flac",
        0,
        false,
    ));
    assert_eq!(encode["ok"], true, "encode PCM: {encode}");
    let encoded_info = parse(&audio_probe_json(path_text(&encoded)));
    assert_eq!(s(&encoded_info, "codec"), "flac");
    assert_eq!(i(&encoded_info, "sampleRate"), 22050);
    assert_eq!(i(&encoded_info, "channels"), 1);
    check_decoded(&encoded, 800, 5);

    // Overwrite protection leaves the first output intact.
    let protected = root.path.join("受保护.mp3");
    let first = parse(&audio_convert_json(
        source_text.clone(),
        path_text(&protected),
        "mp3",
        0,
        0,
        128,
        false,
    ));
    assert_eq!(first["ok"], true, "initial protected conversion: {first}");
    let before = std::fs::read(&protected).unwrap();
    let blocked = parse(&audio_convert_json(
        source_text.clone(),
        path_text(&protected),
        "mp3",
        0,
        0,
        128,
        false,
    ));
    assert_eq!(blocked["ok"], false);
    assert!(s(&blocked, "error").contains("already exists"));
    assert_eq!(
        before,
        std::fs::read(&protected).unwrap(),
        "blocked conversion changed output"
    );

    let replaced = parse(&audio_convert_json(
        source_text.clone(),
        path_text(&protected),
        "mp3",
        0,
        0,
        96,
        true,
    ));
    assert_eq!(replaced["ok"], true, "overwrite conversion: {replaced}");

    // Error paths return structured errors, never panic.
    assert_eq!(
        parse(&audio_probe_json(path_text(&root.path.join("不存在.wav"))))["ok"],
        false
    );
    assert_eq!(
        parse(&audio_convert_json(
            "missing.wav",
            path_text(&root.path.join("x.wav")),
            "wav",
            0,
            0,
            0,
            false
        ))["ok"],
        false
    );
    assert_eq!(
        parse(&audio_convert_json(
            source_text.clone(),
            path_text(&root.path.join("x.bad")),
            "bogus",
            0,
            0,
            0,
            false
        ))["ok"],
        false
    );
    assert_eq!(
        parse(&audio_waveform_json(source_text.clone(), 0))["ok"],
        false
    );
    assert_eq!(
        parse(&audio_trim_json(
            source_text.clone(),
            path_text(&root.path.join("x.wav")),
            "wav",
            -1,
            10,
            0,
            0,
            0,
            false
        ))["ok"],
        false
    );
    assert_eq!(
        parse(&audio_extract_pcm_json(
            source_text,
            path_text(&root.path.join("x.pcm")),
            "float128",
            0,
            0,
            false
        ))["ok"],
        false
    );

    // Failed conversions must not leave temporary files behind.
    let leftovers: Vec<_> = std::fs::read_dir(&root.path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .contains(".candle-media-")
        })
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary outputs left behind: {leftovers:?}"
    );
}

/// Verify audio extraction from a container that also carries video.
#[test]
fn extract_audio_from_video() {
    let root = TempDir::new("video");
    for (ext, variable) in [
        ("mp4", "CANDLE_AUDIO_TEST_MP4"),
        ("mkv", "CANDLE_AUDIO_TEST_MKV"),
    ] {
        let Some(video) = std::env::var_os(variable).map(PathBuf::from) else {
            continue;
        };
        let meta = parse(&audio_probe_json(path_text(&video)));
        assert_eq!(meta["ok"], true, "{variable}: {meta}");
        assert!(i(&meta, "streamCount") >= 2, "{variable}: {meta}");
        assert_eq!(s(&meta, "codec"), "aac");
        let dest = root.path.join(format!("extracted-{ext}.wav"));
        let result = parse(&audio_convert_json(
            path_text(&video),
            path_text(&dest),
            "",
            0,
            0,
            0,
            false,
        ));
        assert_eq!(result["ok"], true, "{variable}: {result}");
        let extracted = parse(&audio_probe_json(path_text(&dest)));
        assert_eq!(i(&extracted, "streamCount"), 1);
        assert_eq!(s(&extracted, "codec"), "pcm_s16le");
        assert!(f(&extracted, "durationMs") > 0.0);
    }
}

/// Check the formats provided by the system audio backend.
#[test]
#[cfg(not(feature = "extended"))]
fn system_formats() {
    let root = TempDir::new("system");
    let input = root.path.join("input.wav");
    make_wav(&input);
    let formats = parse(&audio_formats_json());
    assert_eq!(formats["formats"].as_array().unwrap().len(), 6);
    for ext in ["wav", "mp3", "aac", "m4a", "mp4", "mkv"] {
        let output = root.path.join(format!("system.{ext}"));
        let result = parse(&audio_convert_json(
            path_text(&input),
            path_text(&output),
            "",
            0,
            0,
            128,
            false,
        ));
        assert_eq!(result["ok"], true, "{result}");
        check_decoded(&output, 800, 100);
    }
    for ext in ["flac", "ogg"] {
        let output = root.path.join(format!("unsupported.{ext}"));
        let result = parse(&audio_convert_json(
            path_text(&input),
            path_text(&output),
            "",
            0,
            0,
            0,
            false,
        ));
        assert_eq!(result["ok"], false);
        assert!(!output.exists());
    }
}
