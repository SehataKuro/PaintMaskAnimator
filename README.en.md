<p align="center">
  <img src="docs/assets/logo.png" alt="PaintMaskAnimator (PMA)" width="180">
</p>

# PaintMaskAnimator

English | [日本語](README.md)

**[Website](https://sehatakuro.github.io/PaintMaskAnimator/)** (Japanese) — downloads, release notes, past versions and help

[![CI](https://github.com/SehataKuro/PaintMaskAnimator/actions/workflows/ci.yml/badge.svg)](https://github.com/SehataKuro/PaintMaskAnimator/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v0.9.1-blue)](https://github.com/SehataKuro/PaintMaskAnimator/releases)
[![Rust](https://img.shields.io/badge/Rust-1.92-000000?logo=rust&logoColor=white)](rust-toolchain.toml)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app/)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS-lightgrey)](https://github.com/SehataKuro/PaintMaskAnimator/releases)
[![Coverage](https://img.shields.io/badge/coverage-report-brightgreen)](https://sehatakuro.github.io/PaintMaskAnimator/coverage/)
[![License](https://img.shields.io/badge/license-Apache--2.0-green)](LICENSE)

A paint and mask animation tool for animation finishing (colouring).
Short name: **PMAn** (pronounced "piman").

## Download

Get the latest version from
[**Releases**](https://github.com/SehataKuro/PaintMaskAnimator/releases).

| OS | File | Supported |
| --- | --- | --- |
| Windows | `PaintMaskAnimator-Setup-<version>.exe` | 64-bit Windows |
| macOS | `PaintMaskAnimator-<version>-macOS.dmg` | Apple Silicon (M1 or later). Intel Macs are not supported |

Once installed, the app's update check fetches new versions.
Version 0.6.4 and earlier check the old download site and cannot receive in-app
updates; if you use one of these versions, reinstall once from Releases.

## Features

- Paint and mask animation with frames and layers, a timeline, onion skin and
  tweening
- Used-colour panel: organise colours with parent/child links, tags and folders;
  replace, merge and reduce colours
- Colour charts (`.pmag`) that record parent/child colour relationships and
  apply them to the current image
- Import: images and sequences, CLIP STUDIO animations (`.clip`), time
  sheets (XDTS / TDTS), pasted time remaps
- Export: PNG / TGA sequences + CSV, PSD, MP4, XDTS, cut folders (cell images
  and the time sheet in one folder structure). MP4 uses an ffmpeg you install
  yourself (next to the app or on the PATH)
- Autosave with crash recovery, customisable panel layout, light / dark themes
- Japanese and English UI (**Edit › Preferences… › General**, or the app menu on macOS; follows the OS by default)

The project file format (`.pman`) is documented in [`FORMAT.md`](FORMAT.md)
(Japanese).

To add original line art to a painted project, use **Auto Paint › Import line art
from CLIP as initial state…**. Animation folder names and cel numbers determine
the matches, including archived cels. Current drawings and timing are preserved;
line art must have the same image dimensions. The import is one Undo step.

## Moving from 0.8.x

From 0.9.0 the application is built with [Tauri](https://tauri.app/) (Rust and
HTML / JavaScript) instead of Qt (Python). Python is no longer shipped.

- On first launch, your 0.8.x settings (shortcuts, workspaces, pressure, …) are
  copied over.
- `.pman` files open as they are.
- PSD import and Python actions (below) are not available in 0.9.0.

## Running from source

Python is not needed to run the application. Install Rust with
[rustup](https://rustup.rs/); the version is pinned in
[`rust-toolchain.toml`](rust-toolchain.toml) and rustup picks it up
automatically. On macOS you also need the Xcode command line tools, and on
Windows the Visual Studio C++ build tools.

```bash
cd desktop
cargo run --release                 # to open a project: cargo run --release -- project.pman
```

How the application is put together and how the installers are built is
described in [`desktop/README.md`](desktop/README.md) (Japanese). See
[CLIP import](docs/clip-import.md) for supported formats and limitations.

## Python actions

This is how it works up to 0.8.x (the Qt version). From 0.9.0 Python is no longer
shipped, so custom actions can't be used; the action panel shows only the two
built-in actions.

In 0.8.x, buttons could be added to the action panel with Python scripts. The
reference is kept in [`docs/actions.md`](docs/actions.md), with a sample in
[`legacy/qt/examples/actions/hello_status.py`](legacy/qt/examples/actions/hello_status.py).

## Contributing

Setting up, the pre-submit checks, translations and the release procedure are
described in [`CONTRIBUTING.md`](CONTRIBUTING.md) (Japanese).

Test coverage is browsable line by line in the
[**coverage report**](https://sehatakuro.github.io/PaintMaskAnimator/coverage/), and the
[**feature verification map**](https://sehatakuro.github.io/PaintMaskAnimator/feature-map/) is published as well. CI
refreshes both on pushes to `main` only, so they do not yet reflect an open
pull request -- for that, read the totals in the run's job summary or download
the `feature-map-<sha>` artifact. Developer links are collected on the
website's [developer page](https://sehatakuro.github.io/PaintMaskAnimator/develop.html) (Japanese).

| Folder | Contents |
| --- | --- |
| [`desktop/`](desktop/) | The application from 0.9.0 (Tauri): Rust in `src/`, the HTML / JavaScript UI in `ui/` |
| [`crates/`](crates/) | Rust crates: `pma-core` (computation and data), `pma-io` (file reading and writing), `pma-clip-import` (CLIP import) and `pma-native`, the Python entry point to them |
| [`legacy/qt/`](legacy/qt/) | The Qt (PySide6) version up to 0.8.x and its tests, kept as the reference that 0.9.0's behaviour is compared against |
| [`fixtures/`](fixtures/) | Project files shared by the Rust and Python tests |
| [`packaging/`](packaging/) | Settings for building the installer and the dmg |
| [`site/`](site/), [`site-feature-map/`](site-feature-map/) | The website and the feature verification map |

After changing Rust code, run the following in `desktop/` or `crates/`; CI runs
the same (in `crates/`, add `--workspace --all-features` to clippy and test).

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The full pre-submit check (`scripts/preflight.py`) also runs the comparisons
with the Qt version, so it needs a Python development environment. See
[`CONTRIBUTING.md`](CONTRIBUTING.md) (Japanese) for the setup.

### Updating the structure graph

The website's [**structure graph**](https://sehatakuro.github.io/PaintMaskAnimator/understand/)
shows the `.ua/` knowledge graph built with
[Understand-Anything](https://github.com/Egonex-AI/Understand-Anything). CI does not
build it: when the structure changes, rebuild it in Claude Code on `main` and commit it.

1. Run `/understand` in Claude Code at the repository root. The output language
   (Japanese) is stored in `.ua/config.json`, and only the changes since the last
   run are analysed.
2. Commit `.ua/` and push to `main`; the website's graph is replaced on push.
   Scratch files are already in `.gitignore`.

First-time setup, full rebuilds and plugin upgrades are covered in
[`docs/knowledge-graph.md`](docs/knowledge-graph.md) (Japanese).

## Background

PaintMaskAnimator was written by [Keisuke Kojima](https://x.com/kkeisuke220), who
developed it alone through v0.5. From v0.5 onward it has been developed jointly by
Keisuke Kojima and Manato Joko.

The goals have stayed the same throughout:

- A new option among animation finishing applications
- Drawing capabilities suitable for in-between animation work
- A timeline with controls similar to CLIP STUDIO PAINT

## License

Licensed under the [Apache License 2.0](LICENSE). See [`NOTICE`](NOTICE) for
attribution.

- You may use, modify and redistribute it freely, commercially or otherwise,
  including as part of a closed-source product. All that is required is that you
  retain the license and `NOTICE`, and state your changes (section 4).
- Artwork you create with this software (images, animations, project files) is
  yours; the license does not extend to your output.
- No trademark rights are granted (section 6). Please do not use the names
  "PaintMaskAnimator" or "PMAn" for derivative works.
- The third-party components shipped from 0.9.0 (Rust crates, dockview, …) and
  their licences are listed in [`desktop/THIRD_PARTY_LICENSES.md`](desktop/THIRD_PARTY_LICENSES.md),
  which is also included in the installers. A few crates are under MPL-2.0. The
  notices for 0.8.x and earlier (which bundled PySide6 and others) are in
  [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md).
- Contributions are taken to be offered under the Apache License 2.0
  (section 5); no separate CLA is required.
