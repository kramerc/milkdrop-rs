# milkdrop-rs

A Rust port of [MilkDrop 2](https://www.geisswerks.com/milkdrop/), the music visualizer by
Ryan Geiss / Nullsoft. This is a standalone, cross-platform app (Windows/Linux/macOS) built on
`wgpu`. It runs the existing `.milk` preset library, warp/composite pixel shaders included.

This is **altered source** derived from the Nullsoft MilkDrop 2.25c source release (15 May 2013,
[geisswerks.com/milkdrop](https://www.geisswerks.com/milkdrop/)), including its NS-EEL2 library. See
[`LICENSE-NULLSOFT`](LICENSE-NULLSOFT) for the original notices. The bundled
Arimo font is under the SIL Open Font License ([`assets/fonts/OFL-Arimo.txt`](assets/fonts/OFL-Arimo.txt)).

## Running

```sh
milkdrop [OPTIONS] [PRESET_DIR | PRESET.milk]
```

Presets are not bundled. Point the app at a directory of `.milk` files, or let it find one:
`presets/` next to the executable, `./presets`, a Winamp/WACUP MilkDrop2 install
(`%APPDATA%\WACUP\Plugins\Milkdrop2\presets`), or `~/.local/share/projectM/presets`.
Textures are looked up in a `textures/` directory next to the preset directory, and in any
`--textures DIR` you give.

**Audio:**
- On Windows the app captures whatever is playing (WASAPI loopback of the default output device).
- On Linux and macOS it uses the default *input* device. To visualize system audio there, pick a
  monitor/loopback source as the default input: a PipeWire/PulseAudio "Monitor of …" source, or
  BlackHole on macOS.
- `--input` forces input capture on Windows too.

| Key | Action |
|---|---|
| F1 | show/hide the help screen |
| `n` / Space | next preset (blend) |
| `p` / Backspace | previous preset |
| `h` | hard cut to the next preset |
| `r` | toggle shuffle / sequential |
| `l` | load a specific preset: browse folders with the arrow keys, PgUp/PgDn, Home/End or a letter; Enter loads (hard cut), Space blends, Esc closes. Entering a folder makes it the playlist, and it is remembered |
| `y` / Scroll Lock | lock the current preset |
| F2 / F3 / F4 / F5 | song title / song time (cycles position, position / length, off) / preset name / FPS |
| `z` `x` `c` `v` `b` | media player: previous, play, pause, stop, next (Windows) |
| `f` / F11 / Alt+Enter / double-click | fullscreen |
| Esc | close help or a menu, leave fullscreen, quit |
| `q` | quit |

**Song info:**
- On Windows, the song title, position and the `z`–`b` media keys come from the system media
  session of whatever is playing (WACUP, Spotify, a browser, …).
- Overlay choices (F2–F5) are saved to `milkdrop-rs/ui.ini` in the user config directory.

**Options:**
- `--duration SECS`: preset time.
- `--blend SECS`: blend time.
- `--hard-cuts`: beat-triggered cuts.
- `--sequential`: play presets in order instead of shuffling.

Set `RUST_LOG=debug` for more logging. Shader translation failures are logged as warnings, and
the preset falls back to the default shader, as MilkDrop does.

## Crates

| Crate | Purpose |
|---|---|
| `eel` | NS-EEL2 expression language (preset equations): preprocessor, parser, interpreter |
| `preset` | `.milk` parser/writer, MilkDrop 1 preset → shader generation |
| `audio-analysis` | FFT + bass/mid/treb analysis, as in `DoCustomSoundAnalysis` |
| `shader-xlat` | Preset HLSL (shader model 2/3 subset) → WGSL translator |
| `milkdrop` | The engine: per-frame/per-vertex equations, warp mesh, blur, shapes, waves, composite, preset blending |
| `milkdrop-app` | The `milkdrop` binary: window, audio capture, playlist, keys |

## Known differences / open questions

- In the 2013 source, the composite and blur passes bind `sampler_main` to `VS[0]` even though the
  newly warped frame is in `VS[1]`. This port samples the freshly warped frame, as projectM does.
  It has not yet been checked frame-by-frame against a reference build.
- Song title/time overlays are Windows-only for now (MPRIS on Linux is not wired up yet).
- Not ported: the D3D fixed-function ("no shaders") paths, sprites and custom messages, the
  in-app menus and preset editor, and ratings.
- D3D9 half-texel offsets are dropped. The render target size follows the window.

## Development

```sh
cargo test --workspace
cargo run -p milkdrop --example render -- out/ 180 path/to/preset.milk   # headless PNG
```

Commits on `main` follow [Conventional Commits](https://www.conventionalcommits.org/). PRs are
squash-merged, and the PR title (checked in CI) becomes the commit subject.

To release:
1. Open a `chore(release): X.Y.Z` PR. It bumps `version` in the root `Cargo.toml`, runs
   `cargo update --workspace`, and adds the `CHANGELOG.md` section.
2. Merge the PR, then push the `vX.Y.Z` tag on the merge commit.
3. The Release workflow checks that the tag matches the version, builds the binaries, and
   publishes the GitHub release with that changelog section as its notes.

Corpus tests (ignored by default) read presets from `MILKDROP_CORPUS`, a directory of `.milk`
files. Presets and textures are not committed to this repo.
