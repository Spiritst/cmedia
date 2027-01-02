# cmedia

A native, general-purpose media library for [Candle](https://github.com/Spiritst/Candle). Extract audio from MP4 or MKV, convert formats, trim clips and inspect PCM samples without installing FFmpeg.

For the [Web version](SKILL.md#web), place [browser_files](https://github.com/Spiritst/pkgs/tree/main/browser_files) alongside `cmedia` and load the input into a page-local snapshot. The bundled WebAssembly codecs work offline with WAV, MP3, Ogg Vorbis, FLAC, AAC, M4A, MP4 and MKV audio. [Codec notices](web/NOTICES.md) · [Browser regression](tests/browser.candle).

```candle
import cmedia;

int main() {
    AudioResult track = Audio.toWav("clip.mp4", "track.wav");
    if (!track.ok) { print(track.error); return 1; }
    print(track.output);
    return 0;
}
```

Use a Candle SDK with `scripts/build-native-package.ps1`. Run `.\build.ps1` in the package directory on Windows x64 with Rust, LLVM and MSVC. Set `CANDLE_ROOT` when installing outside the SDK. The script builds static archives for native programs and DLLs for the interpreter under `bin/`. Use `-NativeOnly` to skip interpreter support.

[Setup](SKILL.md) · [API](lib/cmedia.candle) · [Usage guide](docs/usage.zh-CN.md) · [BSD-3-Clause](LICENSE)
