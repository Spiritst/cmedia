---
name: cmedia
description: "Read, convert and edit audio with Candle, including PCM, waveforms and audio tracks in MP4 and MKV."
metadata:
  format: "1"
  package: "cmedia"
  version: "0.1.0"
  sdk: ">=0.1.2"
  native:
    windows-x64:
      default: "bin/cmedia.lib"
      interpreter: "bin/cmedia.dll"
      system: "bin/cmedia-system.lib"
      portable: "bin/cmedia-portable.lib"
      system-interpreter: "bin/cmedia-system.dll"
      portable-interpreter: "bin/cmedia-portable.dll"
---

# cmedia

A native, general-purpose media library for [Candle](https://github.com/Spiritst/Candle).

Convert, trim, join and normalize audio, extract waveforms, and read or write raw PCM. Supports WAV, MP3, FLAC, Ogg Vorbis, AAC, M4A, and audio tracks in MP4 and MKV. No FFmpeg installation required.

Place the repository in `$CANDLE_LIB/cmedia` or `<Candle SDK>/pkgs/cmedia`. Use a Candle SDK with `scripts/build-native-package.ps1`. Run `.\build.ps1` in the package directory on Windows x64 with Rust, LLVM and MSVC. Set `CANDLE_ROOT` when installing outside the SDK. The script builds static archives for native programs and DLLs for the interpreter under `bin/`. Use `-NativeOnly` to skip interpreter support.

```candle
import cmedia;

int main() {
    AudioResult result = Audio.toWav("video.mp4", "track.wav");
    if (!result.ok) { print(result.error); return 1; }
    print(result.output);
    return 0;
}
```

[API](lib/cmedia.candle) · [中文指南](docs/usage.zh-CN.md) · [BSD-3-Clause](LICENSE)

## Directory index

<!-- candle:tree:start -->
```text
cmedia/
├── docs/
├── lib/
│   ├── cmedia.candle
│   └── native.candle
├── src/
├── tests/
├── Cargo.toml
└── SKILL.md
```
<!-- candle:tree:end -->
