# AGENTS.md

Instructions for coding agents (Codex, Claude Code, and others) working in this repository.

## Project

`milkdrop-rs` is a Rust port of the MilkDrop 2 music visualizer (Nullsoft, 2013 source
release). It is a standalone, cross-platform app on `wgpu` that aims to render existing `.milk`
presets **faithfully**, warp/composite pixel shaders included.

The original C++ source is the reference for behavior. It is not part of this repo; in the
maintainer's checkout it lives next to it (`../vis_milk2`, `../ns-eel2`). When porting or
fixing behavior, read the original and match it, and cite the function it comes from in a
comment (for example `// RenderFrame`, `// GetSafeBlurMinMax`, `// state.cpp:1526`).

## Layout

Cargo workspace; every crate is under `crates/`.

| Crate | What it is |
|---|---|
| `eel` | NS-EEL2 expression language (preset equations): text preprocessor, parser, interpreter |
| `preset` | `.milk` parser/writer; MilkDrop 1 preset → shader generation |
| `audio-analysis` | FFT and bass/mid/treb analysis (`DoCustomSoundAnalysis`) |
| `shader-xlat` | Preset HLSL (SM2/SM3 subset) → WGSL translator, uniform layout, built-in shaders |
| `milkdrop` | The engine: per-frame/per-vertex equations, warp mesh, blur, shapes, waves, composite, blending |
| `milkdrop-app` | The `milkdrop` binary: winit window, cpal audio capture, playlist, keys, text overlays, media session |

Inside `milkdrop`:
- `runtime.rs`: runs the preset's equations.
- `mesh.rs`: warp mesh and blend patterns.
- `geom.rs`: CPU geometry for shapes, waves, borders and motion vectors.
- `gpu.rs`: wgpu resources and pipelines.
- `lib.rs`: the `Engine` and the frame order.

Other paths:
- `assets/fonts/` holds the bundled Arimo font (SIL OFL).
- `.github/workflows/ci.yml` runs fmt, clippy and tests on Windows, Linux and macOS.
- `.github/workflows/release.yml` builds release archives when a `v*` tag is pushed.

## Commands

The toolchain is pinned in `rust-toolchain.toml` (Rust 1.100.1, edition 2024).

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p milkdrop-app -- [PRESET_DIR | PRESET.milk]            # the app
cargo run -p milkdrop --example render -- OUT_DIR 180 a.milk b.milk  # headless PNG renders
```

All three (`fmt`, `clippy -D warnings`, `test`) must pass before you commit; CI enforces them on
all three OSes.

Corpus tests are `#[ignore]`d because the preset library is not in the repo. They read
`MILKDROP_CORPUS` (a directory of `.milk` files) and fall back to
`%APPDATA%\WACUP\Plugins\Milkdrop2\presets`:

```sh
MILKDROP_CORPUS=/path/to/presets cargo test -p eel --test corpus -- --ignored --nocapture
MILKDROP_CORPUS=/path/to/presets cargo test -p preset --test corpus -- --ignored --nocapture
MILKDROP_CORPUS=/path/to/presets cargo test -p shader-xlat --test corpus -- --ignored --nocapture
```

Run the relevant corpus test after changing `eel`, `preset` or `shader-xlat`. The shader
translator currently passes about 99.8% of the corpus; don't regress that.

For rendering changes, check the output: render a few presets with the `render` example and
look at the PNGs, or run the app.

## Code rules

- **No `unsafe`.** The workspace sets `unsafe_code = "forbid"`. Use safe wrappers from
  dependencies (for example the `windows` crate for WinRT) instead.
- **Fidelity over tidiness.**
  - Keep the original's constants and quirks, including its bugs, when presets depend on them.
  - Comment each one so it isn't "fixed" later. Example: `_c3.w` reproduces a C comma-operator
    bug.
  - The `milkdrop` crate allows `clippy::approx_constant` for this reason.
- **Dependencies:**
  - wgpu/naga 31, winit 0.30 (avoid the 0.31 betas), cpal 0.18.
  - The wgpu 31 API differs from older examples you may know: check the docs in
    `~/.cargo/registry` rather than guessing.
- **Preset shaders:**
  - Translate failures must not crash. The engine validates WGSL with naga before creating a
    module and falls back to the default shader.
  - Keep that path when you add features.
- **Platform code:**
  - Gate platform code with `cfg`, and make sure the other platforms still build without
    warnings (CI runs clippy `-D warnings` on all three).
  - For an item used only on one OS, use `#[cfg_attr(not(windows), allow(dead_code))]`.
- Keep comments short. Explain *why*, or which original function the code ports.

## Licensing (important)

- The repo is BSD-3-Clause AND Zlib (Nullsoft MilkDrop 2 and NS-EEL2 notices in
  `LICENSE-NULLSOFT`). Code ported from the original is altered source and stays under those terms.
- **Never commit:**
  - `.milk` presets, preset textures, or the WACUP/Winamp `.fx` shader files;
  - user ini files;
  - anything else from a MilkDrop/WACUP install.
  These are third-party works. `/corpus` is ignored for local copies.
- New bundled assets must have a compatible license, with the license file committed next to
  them and added to the release archive (see `release.yml`).

## Git and PRs

- Work on a branch and open a PR against `main`; don't push to `main` directly.
- One focused change per PR. Describe what changed and how you tested it (commands run, presets
  rendered, platforms tried).
- **Don't merge PRs or push release tags** unless the maintainer asks. Releases are cut by
  pushing a `vX.Y.Z` tag, which runs `release.yml`.
- Keep history clean: no fixup/revert churn on a PR branch. Squash or rebase before review if
  needed, and only force-push your own PR branch.
