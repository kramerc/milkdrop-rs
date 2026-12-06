# Changelog

All notable changes to this project are documented here. Each release's section is written
in its release PR from the `feat`, `fix` and `perf`
[Conventional Commits](https://www.conventionalcommits.org/) since the previous release, and
becomes that GitHub release's notes.

## [0.3.2](https://github.com/kramerc/milkdrop-rs/compare/v0.3.1...v0.3.2) (2026-12-06)

### Bug Fixes

* **engine:** draw custom shapes, waves and motion vectors the right way up; they were vertically flipped against the rest of the frame (fixes Geiss - Game of Life 3, among others)
* **engine:** blur the previous frame before the warp, as the original does, which restores presets that sharpen against the blur such as Aderrasi - Storm of the Eye (Thunder) and Goody - Sonic Infection
* **shader-xlat:** make `pow`, `sqrt`, `rsqrt` and `log` use the absolute value of their input like D3D9 instead of producing NaN (fixes martin - foggy notion)

## [0.3.1](https://github.com/kramerc/milkdrop-rs/compare/v0.3.0...v0.3.1) (2026-12-06)

### Bug Fixes

* **engine:** generate the built-in noise textures like the original, which fixes noise-driven presets such as Geiss - Artifact 6d rendering a solid white screen
* **shader-xlat:** support arithmetic between a matrix and a number in preset shaders (fixes ORB - Planetary Alignment falling back to the default warp shader)
* **shader-xlat:** support `modf` and assignments used as values in preset shaders (fixes the mandelbox explorer presets and Cope - The Neverending Explosion of Red Liquid Fire); every shader in the test corpus now translates

## [0.3.0](https://github.com/kramerc/milkdrop-rs/compare/v0.2.0...v0.3.0) (2026-12-06)

### Features

* **app:** double-click the window to toggle fullscreen
* **app:** press L to browse the preset folder and load a specific preset (Enter cuts, Space blends); entering a subfolder makes it the playlist and saves it to `ui.ini`. The extra lock key moves from L to Y; Scroll Lock still locks

## [0.2.0](https://github.com/kramerc/milkdrop-rs/compare/v0.1.0...v0.2.0) (2026-12-06)

### Features

* **app:** MilkDrop-style text overlays: help (F1), song title (F2), song time (F3), preset name (F4), FPS (F5) and notifications, with the choices saved in `ui.ini`
* **app:** on Windows, show the song title, position and length from the system media session, and control playback with Z/X/C/V/B
* **app:** show `[locked]` in the window title while the preset is locked (Scroll Lock)
* **app:** choose which audio device drives the visuals: press D for a device menu, or use `--list-devices` and `--device`; the choice is saved and capture falls back to the default device if it disappears

## [0.1.0](https://github.com/kramerc/milkdrop-rs/releases/tag/v0.1.0) (2026-12-05)

Initial release.

### Features

* **eel:** NS-EEL2 preset expression language (preprocessor, parser and interpreter) matching the original's semantics
* **preset:** `.milk` parser/writer and MilkDrop 1 preset → shader generation
* **audio-analysis:** FFT and bass/mid/treb analysis ported from `DoCustomSoundAnalysis`
* **shader-xlat:** preset HLSL → WGSL translator (about 99.8% of a 1,500-preset corpus)
* **milkdrop:** wgpu engine with per-frame/per-vertex equations, warp mesh, blur, custom shapes and waves, all main wave modes, borders, motion vectors and preset blending
* **app:** `milkdrop` binary with WASAPI loopback capture on Windows, a preset playlist, auto-advance, hard cuts and keyboard controls
