<p align="center">
  <img src="docs/assets/logo.png" alt="PaintMaskAnimator (PMA)" width="180">
</p>

# PaintMaskAnimator

English | [日本語](README.md)

**[Website](https://sehatakuro.github.io/PaintMaskAnimator/)** (Japanese) — downloads, release notes, past versions and help

[![CI](https://github.com/SehataKuro/PaintMaskAnimator/actions/workflows/ci.yml/badge.svg)](https://github.com/SehataKuro/PaintMaskAnimator/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v0.8.0-blue)](https://github.com/SehataKuro/PaintMaskAnimator/releases)
[![Python](https://img.shields.io/badge/python-3.10%20%7C%203.11%20%7C%203.12-3776AB?logo=python&logoColor=white)](https://www.python.org/)
[![PySide6](https://img.shields.io/badge/PySide6-6.5%2B-41CD52?logo=qt&logoColor=white)](https://doc.qt.io/qtforpython/)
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
- Import: images and sequences, PSD, CLIP STUDIO animations (`.clip`), time
  sheets (XDTS / TDTS), pasted time remaps
- Export: PNG / TGA sequences + CSV, PSD, MP4, XDTS, cut folders (cell images
  and the time sheet in one folder structure)
- Autosave with crash recovery, customisable panel layout, light / dark themes
- Japanese and English UI (**Edit › Preferences… › General**, or the app menu on macOS; follows the OS by default)
- Custom actions written in Python (see below; up to 0.8.x)

The project file format (`.pman`) is documented in [`FORMAT.md`](FORMAT.md)
(Japanese).

To add original line art to a painted project, use **Auto Paint › Import line art
from CLIP as initial state…**. Animation folder names and cel numbers determine
the matches, including archived cels. Current drawings and timing are preserved;
line art must have the same image dimensions. The import is one Undo step.

## Running from source

Requires Python 3.10 or later.

```bash
pip install -r requirements.txt
python PaintMaskAnimator.py        # or: python -m paintmaskanimator
```

PySide6, PySide6-QtAds and numpy are required. Installing Pillow and psd-tools
enables PSD import/export and other optional features.

Running from source requires the Rust extension: install a Rust toolchain and
run `pip install ./native`. Packaged releases include it. See
[CLIP import](docs/clip-import.md) for supported formats and limitations.

## Python actions

> This is how it works up to 0.8.x (the Qt version). From 0.9.0 Python is no longer
> shipped, so custom actions can't be used; the action panel shows only the two
> built-in actions.

The action panel can be extended with Python scripts. Open the in-app editor from
**☰ › Edit the script** at the left end of the panel's tab.

```python
def register_actions(panel, window):
    panel.add_action(
        "my.unique.action",
        "My Action",
        lambda: window.status_bar.showMessage("Done", 3000),
        tooltip="Optional help text",
    )
```

See [`docs/actions.md`](docs/actions.md) for the API reference and the built-in
actions, and [`examples/actions/hello_status.py`](examples/actions/hello_status.py)
for a sample. Actions run as regular Python code, so only install them from
sources you trust.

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

```bash
pip install -e ".[dev,full]"
python scripts/preflight.py
```

The application is the Python package under [`paintmaskanimator/`](paintmaskanimator/);
`PaintMaskAnimator.py` at the repository root is a thin launcher.

| Module | Role |
| --- | --- |
| `document.py` | Project state model (frames / layers / cursor) |
| `imaging.py`, `geometry.py`, `colors.py`, `color_ops.py` | Qt-independent algorithms |
| `project_io.py` | Saving and loading project files |
| `canvas.py`, `timeline.py`, `toolpanel.py`, `main_window.py`, … | UI (PySide6 widgets) |
| `main_window_<topic>.py` | Per-feature controllers (`window.export`, …) |
| `i18n.py` | Translation loading and `tr()` |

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
- PySide6 (LGPLv3), Qt Advanced Docking System (LGPL-2.1) and others are bundled.
  Before changing how the application is packaged, read the "LGPL compliance"
  section of [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md).
- Contributions are taken to be offered under the Apache License 2.0
  (section 5); no separate CLA is required.
