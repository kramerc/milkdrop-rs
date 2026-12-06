# milkdrop-rs

A Rust port of [MilkDrop 2](https://en.wikipedia.org/wiki/MilkDrop), the music visualizer by
Ryan Geiss / Nullsoft. This is a standalone, cross-platform app (Windows/Linux/macOS) built on
`wgpu`. It aims to run the existing `.milk` preset library accurately, warp/composite pixel
shaders included.

This is **altered source** derived from the Nullsoft MilkDrop 2 and NS-EEL2 releases. See
[`LICENSE-NULLSOFT`](LICENSE-NULLSOFT) for the original notices.

## Status

| Crate | Purpose | State |
|---|---|---|
| `eel` | NS-EEL2 expression language (preset equations): preprocessor, parser, interpreter | in progress |
| `preset` | `.milk` parser/writer | planned |
| `audio-analysis` | FFT + bass/mid/treb analysis | planned |
| `shader-xlat` | Preset HLSL → WGSL | planned |
| `renderer` | wgpu frame pipeline | planned |
| `milkdrop`, `milkdrop-app` | Engine facade and the app | planned |

## Development

```sh
cargo test --workspace
```

Corpus tests read presets from `MILKDROP_CORPUS` (a directory of `.milk` files). Presets are
not committed to this repo.
