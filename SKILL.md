---
name: cmedia
description: "Read, convert and edit audio with Candle on desktop and Web, including PCM, waveforms and audio tracks in MP4 and MKV."
license: "BSD-3-Clause"
metadata:
  format: "1"
  package: "cmedia"
  version: "0.1.1"
  sdk: ">=0.1.2"
  target: [windows, web]
  dependencies:
    browser_files: "../browser_files"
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

## Web

Place `browser_files` alongside this package. The same synchronous `Audio` methods run in a page with the packaged WebAssembly codecs. All eight output formats are supported. MP4 and MKV output contain an audio track only. Supported input streams depend on the decoder and container, including AAC in MP4 and MKV. Unsupported codecs return an error.

```candle
import cmedia;
import browser_files;

Future<int> main() async {
    await BrowserFiles.fetch("clip.mp4", "in.mp4");
    AudioResult track = Audio.toWav("in.mp4", "out.wav");
    if (!track.ok) { print(track.error); return 1; }
    print(Audio.probe("out.wav").durationMs);
    return 0;
}
```

Serve the compiled Web directory and the input clip by HTTP. For a local file selected by the user, use `await BrowserFiles.select(input, "in.mp4")`. Paths refer to snapshots in this page. Call `BrowserFiles.download("out.wav")` from a click handler to export, or use `await BrowserFiles.save("out.wav")` for origin-private persistence.

Use short clips. All codec calls are synchronous on the page thread. Uploaded input snapshots together must fit within 256 MiB including filenames, with separate 256 MiB limits for decoded PCM and encoded output. Conversions temporarily retain multiple copies. Files are published only after a successful operation. Test with [tests/browser.candle](tests/browser.candle) using `--target web --release`.

The package includes the generated modules. To rebuild them, run `build-web.ps1` with the Rust `wasm32-unknown-unknown` target and `build-encoders.ps1` with Emscripten and the dependencies in Cargo.lock. The MP3 and Vorbis encoder module is separate and only enters builds with reachable encoding operations. See [Web codec notices](web/NOTICES.md).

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
