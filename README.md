# cmedia

A native, general-purpose media library for [Candle](https://github.com/Spiritst/Candle).

Convert, trim, join and normalize audio, extract waveforms, and read or write raw PCM. Supports WAV, MP3, FLAC, Ogg Vorbis, AAC, M4A, and audio tracks in MP4 and MKV. No FFmpeg installation required.

Place the repository in `$CANDLE_LIB/cmedia` or `<Candle SDK>/pkgs/cmedia`. Use a native Candle SDK with the media backend included.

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
