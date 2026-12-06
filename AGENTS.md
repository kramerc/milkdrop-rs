# AGENTS.md

Instructions for coding agents (Codex, Claude Code, and others) working in this repository.

## Project

`milkdrop-rs` is a Rust port of the MilkDrop 2 music visualizer, from the MilkDrop 2.25c
source release (Nullsoft, 15 May 2013). It is a standalone, cross-platform app on `wgpu` that
aims to render existing `.milk` presets **faithfully**, warp/composite pixel shaders included.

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
- `.github/workflows/release.yml` runs on a `vX.Y.Z` tag. It builds the binaries and
  publishes the GitHub release, with notes from `CHANGELOG.md`.
- `.github/workflows/pr-title.yml` checks that PR titles are Conventional Commits.
- `.github/dependabot.yml` opens weekly `build(deps)`/`ci(deps)` PRs for crates and actions.
  They are squash-merged like any other PR.
- `.github/workflows/codeql.yml` runs CodeQL (Rust and Actions) on pushes to main, weekly, and
  on demand. It skips PRs because the Rust analysis is slow. To scan a branch, run
  `gh workflow run codeql.yml --ref <branch>`.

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

## Git, PRs and releases

- Work on a branch and open a PR against `main`. `main` is protected: no direct pushes of
  rewritten history, no force pushes.
- **Conventional Commits.** PRs are squash-merged and the **PR title becomes the commit
  subject** (see the merge rules below), so the title must be a Conventional Commit. CI checks it.
  - Format: `type(scope): subject`, with a lowercase subject.
  - Types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `style`, `chore`,
    `revert`.
  - Scope is optional. Use the crate or area: `eel`, `preset`, `audio`, `shader-xlat`,
    `engine`, `app`.
  - Mark breaking changes with `!` (`feat(app)!: …`) or a `BREAKING CHANGE:` footer.
  - Write branch commits the same way.
- **Changelog.** `feat`, `fix` and `perf` commits are what end up in `CHANGELOG.md`, so write
  their PR titles for users.
- **Releases** (only when the maintainer asks):
  1. Branch from `main` and pick the version. Before 1.0, a `feat` or breaking change bumps the
     minor version; fixes only bump the patch version.
  2. Set `version` under `[workspace.package]` in the root `Cargo.toml`, then run
     `cargo update --workspace`, which updates only the workspace crates in `Cargo.lock`.
  3. Add the section at the top of `CHANGELOG.md`:
     - heading: `## [X.Y.Z](https://github.com/kramerc/milkdrop-rs/compare/vPREV...vX.Y.Z) (YYYY-MM-DD)`;
     - `### Features`, `### Bug Fixes` and `### Performance` lists built from
       `git log vPREV..main --format=%s`. Reword entries for users and drop noise.
  4. Open the PR as `chore(release): X.Y.Z` and get it merged.
  5. Tag the merge commit and push the tag:
     `git tag -a vX.Y.Z -m "milkdrop-rs vX.Y.Z" <sha> && git push origin vX.Y.Z`.
     The Release workflow fails if the tag doesn't match the workspace version or the changelog
     has no section for it.
  - Never edit a released version's changelog section or move or delete a pushed tag.
- One focused change per PR. Describe what changed and how you tested it (commands run, presets
  rendered, platforms tried).
- **Don't merge PRs** (including the release PR) unless the maintainer asks.
- **Write the squash commit yourself when you merge.** The repo uses GitHub's default squash
  message:
  - The subject is the PR title if the PR has several commits, otherwise that commit's own
    subject.
  - The body is the list of branch commit messages.
  Keep the default subject, but for every PR except Dependabot's, write the commit body
  yourself and pass it explicitly:

  ```sh
  gh pr merge <N> --squash --body-file <msg.txt> --match-head-commit <sha>
  ```

  - **Subject:** don't pass `--subject`; GitHub's default applies and appends ` (#<N>)`.
    For a single-commit PR that is the commit's own subject, so make sure it is the same
    Conventional Commit as the PR title.
  - **Body:** plain text wrapped at 72 columns. Say what changed and why, in a few sentences
    or `-` bullets, for someone reading `git log` later.
  - Leave out markdown headings and tables, test logs, checklists, links to CI runs and PR
    template boilerplate.
  - End with footers, one per line: `BREAKING CHANGE: …`, `Refs: #…`, and any
    `Co-authored-by:` (or other attribution) trailers.
  - **Dependabot PRs:** merge with GitHub's default squash message, without `--body-file`,
    so its generated title, body and metadata stay as written.
- Keep history clean: no fixup/revert churn on a PR branch, and only force-push your own PR
  branch.
