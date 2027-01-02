# Web codecs

The browser package contains two independently built WebAssembly modules. They are stored in JavaScript fragments so a Candle application can build and run offline. Each fragment is selected by reachable imports.

## Encoders

[build-encoders.ps1](../build-encoders.ps1) builds [encode.c](encode.c) against unmodified encoder sources from the exact packages recorded in [Cargo.lock](../Cargo.lock).

| Component | Source | License text |
| --- | --- | --- |
| [LAME](https://lame.sourceforge.io/) | [mp3lame-sys 0.2.1](https://crates.io/crates/mp3lame-sys/0.2.1) under `lame/` | [GNU Library General Public License 2 or later](LAME-COPYING.txt) |
| aoTuV Vorbis | [aotuv_lancer_vorbis_sys 0.1.6](https://crates.io/crates/aotuv_lancer_vorbis_sys/0.1.6) under `vorbis_vendor/` | [Aoyumi and Xiph.org](Vorbis-COPYING.txt) |
| Ogg | [ogg_next_sys 0.1.5](https://crates.io/crates/ogg_next_sys/0.1.5) under `ogg_vendor/` | [Xiph.org](Ogg-COPYING.txt) |

To inspect, replace or relink an encoder, resolve the dependencies with `cargo fetch --locked`, make a local copy of the chosen source tree and set the corresponding source directory in the build script. Run the script with Emscripten on PATH and rebuild the Candle Web application to embed the replacement. Keep these notices with distributions that contain the encoders.

## Decoder and processing

[build-web.ps1](../build-web.ps1) compiles the package's Rust source, including the in-memory backend under [src/web](../src/web), for `wasm32-unknown-unknown`. Decoding uses Symphonia. Signal processing and the other encoders also use rubato, ebur128, hound, flacenc, soundkit-aac and mp4. Use `cargo tree --target wasm32-unknown-unknown --locked` in the package directory for the resolved dependency list.
