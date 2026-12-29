# Candle Media (`cmedia`)

A native, general-purpose media library for Candle.

`import cmedia;` 在进程内读取和转换音频，支持裁剪、拼接、重采样、响度、波形以及裸 PCM。无需安装或随程序分发 FFmpeg、ffprobe，也不查找外部转码程序。Windows 版 Grandeur 的 `AudioWave` 也使用这个后端。视频画面由系统视频解码器单独提取。

```candle
import cmedia;

int main() {
    AudioProbeResult probe = Audio.tryProbe("music.mp3");
    if (!probe.valid()) { print(probe.error); return 1; }
    print(probe.info!.durationSeconds().toString());
    AudioResult result = Audio.trim("music.mp3", "clip.m4a", 10000,
        endMs: 25000, bitrateKbps: 128);
    if (!result.ok) { print(result.error); return 1; }
    print(result.output);
    return 0;
}
```

Candle 入口为 [`cmedia`](../lib/cmedia.candle)，Rust 后端为 `candle-media`（`candle_media`）。旧项目将包导入改为 `import cmedia;` 即可，`Audio` 等公开类名保持不变。

## 发布时选择后端

普通原生程序在**构建时**通过 `CANDLE_AUDIO_BACKEND` 选择运行时，不要求最终用户配置环境变量。源码 SDK 自动编译所选运行时；分发预编译 SDK 时，非默认运行时需单独放置在 `bin/audio-system/` 或 `bin/audio-portable/`。解释器使用编译 `candlec` 时链接的默认后端。此选项不切换带 DevTools 探针或内嵌 Wasm 引擎的专用运行时。

| 模式 | 适合场景 | 能力与依赖 |
|---|---|---|
| `auto`（默认） | Windows 完整桌面版 | Windows Media Foundation 处理常见音轨及 MP3、AAC 编码；Symphonia 补充读取，额外编码器支持 OGG 和 FLAC。非 Windows 使用可移植实现。 |
| `system` | Windows 小体积分发 | 使用 Windows 媒体服务和轻量 WAV 写入，不带 Symphonia、Vorbis、FLAC、LAME 或便携 AAC 编码器。输出 WAV、MP3、AAC、M4A、MP4、MKV；输入以系统支持为准。 |
| `portable` | 跨桌面平台或不希望依赖 Windows 媒体组件 | Symphonia 读取、SoundKit AAC-LC、MP4 封装、LAME、Vorbis、FLAC、WAV；支持八种目标。Windows 也能选择此模式。 |

```powershell
$env:CANDLE_LIB = (Resolve-Path pkgs).Path
$env:CANDLE_AUDIO_BACKEND = 'system'  # 或 auto、portable
candlec build main.candle --release -o main.exe
```

Windows 系统路径要求系统具备 Media Foundation 及相应编解码器。Windows N、精简系统或部分服务器可能缺少媒体组件，可改用 `portable` 构建。跨平台指原生桌面目标，不含浏览器 WebAssembly。构建原生依赖需要 Rust 工具链和目标平台 C 编译器；可移植模式的 LAME 与 Vorbis 通过 Rust 绑定编译原生代码，并非纯 Rust。发布前请核查相关许可证，特别是静态链接 LAME 及其 LGPL 绑定所涉及的许可声明、源码和重新链接要求。

## Grandeur 集成

在 Windows 上直接使用 `AudioWave(path)`，或把 `Audio.waveform(path).peaks` 传给 `wave.setPeaks(...)`。同一段音频在原生控件和包 API 中使用相同的峰值算法。默认模式下，没有可达音频接口的普通 Windows 程序会选择精简运行库。SDK 安装脚本的 `-AudioVariants` 参数会一并安装可移植运行库。

控件用法见 [Grandeur](https://github.com/Spiritst/grandeur)。视频画面与音轨分开解码，容器有音轨不代表视频流也能播放。

## 格式和限制

| 目标与别名 | 方法 | 编码 |
|---|---|---|
| `wav`、`wave` | `Audio.toWav` | 16 位 PCM（hound） |
| `ogg`、`oga` | `Audio.toOgg` | Ogg Vorbis（vorbis_rs） |
| `mp3` | `Audio.toMp3` | 系统 MP3 或 mp3lame-encoder |
| `flac` | `Audio.toFlac` | 16 位 FLAC（flacenc） |
| `aac`、`adts` | `Audio.toAac` | ADTS AAC-LC |
| `m4a` | `Audio.toM4a` | AAC-LC 音频容器 |
| `mp4` | `Audio.toMp4` | MP4，仅 AAC-LC |
| `mkv`、`matroska` | `Audio.toMkv` | Matroska，仅 AAC-LC |

- `Audio.formats()` 列出当前构建的编码目标，`Audio.formatsJson()` 还包含后端和别名。系统组件是否可用以实际操作结果为准。
- MP4、MKV 是容器，不保证解码任意内部编码。`Audio.toWav("movie.mkv", "track.wav")` 提取音轨，不保留画面、字幕、封面或其他音轨。没有可读音轨时返回错误。转码不承诺保留标签。
- 转码和音频编辑使用交错 `f32` PCM，整段解码到内存，适合离线音乐处理。长录音、拼接和高倍重采样需留足内存。转成 FLAC 不能恢复有损音源；高位深源写成 16 位也会量化。有损编码的帧填充可能造成少量时长差异。

## API

`Audio.probe(path)` 返回 `AudioInfo`，失败抛出 `AudioError`；`Audio.tryProbe(path)` 返回含 `valid()`、可空 `info` 和 `error` 的对象。元数据包括 `path`、`format`、`formatLong`、`codec`、`codecLong`、`sampleRate`、`channels`、`channelLayout`、`sampleFormat`、`bitRate`（bit/s）、`durationMs`、`sizeBytes`、`bitsPerSample`、`bitsPerRawSample`、`startTimeMs`、`tags`、`streamCount`，还可调用 `durationSeconds()` 和 `isLossless()`。时间、封面流计数与标签取决于后端；缺失值用空串、空映射或 0 表示。可移植探测为准确计时可能需要扫描整个音轨。

```candle
AudioResult a = Audio.convert("a.flac", "a.mp3", sampleRate: 44100, channels: 2, bitrateKbps: 192);
AudioResult b = Audio.merge(["a.wav", "b.mp3"], "joined.ogg");
AudioResult c = Audio.normalize("input.wav", "normalized.wav", targetLufs: -16.0);
AudioWaveform w = Audio.waveform("input.wav", buckets: 128);
AudioResult p = Audio.extractPcm("input.wav", "samples.pcm", pcmFormat: "s16le", sampleRate: 22050, channels: 1);
AudioResult q = Audio.encodePcm("samples.pcm", "back.wav", inputFormat: "s16le", sampleRate: 22050, channels: 1);
```

- `convert(input, output)`、`trim(input, output, startMs)`、`merge(inputs, output)`、`normalize(input, output)` 共享可选参数 `format`（优先于后缀）、`sampleRate`、`channels`、`bitrateKbps`、`overwrite`。快捷方法指定格式，WAV/FLAC 不需要码率。
- 采样率和声道数默认沿用源值，拼接以第一个输入为准；若编码器不支持则可能自动调整。PCM 允许 1000–768000 Hz、1–8 声道。MP3/AAC 输出单声道或双声道，Windows AAC 使用 44100 或 48000 Hz。码率默认 192 kbps，实际受编码器约束，系统 AAC 选择最接近的 96/128/160/192。`AudioResult.bitrateKbps` 是目标值，可重新 `probe` 查看实际平均码率。
- `trim` 截取 `[startMs,endMs)`，`endMs` 默认 -1 表示到结尾。`merge` 是顺序拼接，不是叠加混音。`rubato` 执行窗化 sinc 重采样。
- `normalize` 用 `ebur128` 测量综合响度，`targetLufs` 默认 -16，范围 -70 到 0；以 -1.5 dBTP 为增益上限，峰值受限时不一定达到目标。`waveform` 返回 `ok/error`、`sampleRate`（4000）、`sampleCount`、`buckets` 和 `peaks`（0–1），默认 256 桶，范围 1–1048576。波形按包解码，先取各声道绝对峰值再按时间合并，保留反相立体声和窄脉冲。4000 Hz 为包络时间网格，长音频会合并相邻峰值以限制内存。波形不保存全长 PCM。对于常规 WAV 文件，波形接口直接按每批 2048 帧读取 8、16、24、32 位整数 PCM 和 32 位浮点 PCM，其他编码交由所选后端处理。
- 裸 PCM 为 `u8`、`s16le`、`s24le`、`s32le`、`f32le` 或 `f64le`。编码时请匹配源数据的实际格式、采样率和声道数，默认 `s16le`、44100 Hz、双声道；非完整帧被拒绝。
- 文件写入返回 `AudioResult`，检查 `ok` 和 `error`。输出先写到同目录临时文件，成功后发布；`overwrite: false`（默认）使用硬链接避免覆盖并发创建的目标，需要文件系统支持；`true` 使用重命名替换。

## 验证

```powershell
cargo test -p candle-media --release
cargo test -p candle-media --release --features portable
# Windows 精简版
cargo test -p candle-media --release --no-default-features
```

[Rust 回归测试](../tests/engine.rs) 自行生成 WAV，验证编解码与信号，不需要外部工具。可设置 `CANDLE_AUDIO_TEST_MP4` 和 `CANDLE_AUDIO_TEST_MKV` 为带视频与 AAC 音轨的短片绝对路径。另见[公开 API](../lib/cmedia.candle) 和[后端选择](../src/backend.rs)。
