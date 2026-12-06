# Changelog

All notable changes to this project are documented here. Each release's section is written
in its release PR from the `feat`, `fix` and `perf`
[Conventional Commits](https://www.conventionalcommits.org/) since the previous release, and
becomes that GitHub release's notes.

## [0.1.0](https://github.com/kramerc/milkdrop-rs/releases/tag/v0.1.0) (2026-12-05)

Initial release.

### Features

* **eel:** NS-EEL2 preset expression language (preprocessor, parser and interpreter) matching the original's semantics
* **preset:** `.milk` parser/writer and MilkDrop 1 preset → shader generation
* **audio-analysis:** FFT and bass/mid/treb analysis ported from `DoCustomSoundAnalysis`
* **shader-xlat:** preset HLSL → WGSL translator (about 99.8% of a 1,500-preset corpus)
* **milkdrop:** wgpu engine with per-frame/per-vertex equations, warp mesh, blur, custom shapes and waves, all main wave modes, borders, motion vectors and preset blending
* **app:** `milkdrop` binary with WASAPI loopback capture on Windows, a preset playlist, auto-advance, hard cuts and keyboard controls
