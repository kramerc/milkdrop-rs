# Changelog

All notable changes to this project are documented here. Entries are generated from
[Conventional Commits](https://www.conventionalcommits.org/) by
[release-please](https://github.com/googleapis/release-please).

## [0.2.0](https://github.com/kramerc/milkdrop-rs/compare/v0.1.0...v0.2.0) (2026-12-06)


### Features

* **app:** MilkDrop-style text overlays: help (F1), song title (F2), song time (F3), preset name (F4), FPS (F5) and fading notifications ([f5257dc](https://github.com/kramerc/milkdrop-rs/commit/f5257dcd03adadc20138f1ad8c52b5695244ac63))
* **app:** show [locked] in the window title while the preset is locked ([f5257dc](https://github.com/kramerc/milkdrop-rs/commit/f5257dcd03adadc20138f1ad8c52b5695244ac63))
* **app:** song info and Z/X/C/V/B playback control from the Windows media session ([f5257dc](https://github.com/kramerc/milkdrop-rs/commit/f5257dcd03adadc20138f1ad8c52b5695244ac63))

## [0.1.0](https://github.com/kramerc/milkdrop-rs/releases/tag/v0.1.0) (2026-12-05)

Initial release.

### Features

* **eel:** NS-EEL2 preset expression language (preprocessor, parser and interpreter) matching the original's semantics
* **preset:** `.milk` parser/writer and MilkDrop 1 preset → shader generation
* **audio-analysis:** FFT and bass/mid/treb analysis ported from `DoCustomSoundAnalysis`
* **shader-xlat:** preset HLSL → WGSL translator (about 99.8% of a 1,500-preset corpus)
* **milkdrop:** wgpu engine with per-frame/per-vertex equations, warp mesh, blur, custom shapes and waves, all main wave modes, borders, motion vectors and preset blending
* **app:** `milkdrop` binary with WASAPI loopback capture on Windows, a preset playlist, auto-advance, hard cuts and keyboard controls
