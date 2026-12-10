"""Cross-module smoke tests for release metadata and project persistence."""
from __future__ import annotations

from image_edit_helpers import edit_qimage


from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10 has no tomllib
    tomllib = None

import pytest
from PySide6.QtGui import QColor
from PySide6.QtWidgets import QApplication

from paintmaskanimator import constants
from paintmaskanimator.main_window import MainWindow
from paintmaskanimator.project_io import ProjectSnapshot, load_project, write_project_snapshot
from paintmaskanimator.toolpanel import ToolPanel


@pytest.fixture(scope="module")
def qapp():
    return QApplication.instance() or QApplication([])


@pytest.mark.skipif(tomllib is None, reason="tomllib requires Python 3.11+")
def test_runtime_version_matches_project_metadata():
    assert tomllib is not None
    project = tomllib.loads((Path(__file__).resolve().parents[3] / "pyproject.toml").read_text(encoding="utf-8"))
    expected = project["project"]["version"]
    assert constants.APP_VERSION == expected


@pytest.mark.skipif(tomllib is None, reason="tomllib requires Python 3.11+")
def test_runtime_version_prefers_project_file_over_stale_distribution_metadata(
    monkeypatch,
):
    assert tomllib is not None
    project = tomllib.loads((Path(__file__).resolve().parents[3] / "pyproject.toml").read_text(encoding="utf-8"))
    monkeypatch.setattr(constants, "version", lambda _name: "stale-version")
    assert constants._application_version() == project["project"]["version"]


def test_tool_panel_preserves_qwidget_size_api(qapp):
    panel = ToolPanel()
    try:
        assert callable(panel.size)
        assert panel.size().isValid()
        assert panel.brush_size_spinbox.value() == 8.0
    finally:
        panel.deleteLater()


def test_window_document_roundtrips_through_project_archive(
    qapp, tmp_path, monkeypatch
):
    monkeypatch.setenv("APPDATA", str(tmp_path))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    window = MainWindow()
    try:
        assert window.canvas.ensure_editable_key()
        layer = window.canvas.frames[0].layers[0]
        expected = QColor(12, 34, 56, 255)
        with edit_qimage(layer.image) as edited:
            edited.setPixelColor(0, 0, expected)
        layer.has_content = True
        metadata = {
            "format": "PaintMaskAnimatorProject",
            "canvas": {
                "width": constants.CANVAS_WIDTH,
                "height": constants.CANVAS_HEIGHT,
            },
            "frames": [],
        }
        path = tmp_path / "smoke.pmap"

        write_project_snapshot(path, ProjectSnapshot.capture(metadata, window.canvas._document))
        loaded = load_project(path)
        loaded_metadata, frames = loaded.metadata, loaded.document.frames
        width, height = loaded.width, loaded.height
        assert loaded.format_version == 2

        assert loaded_metadata["format"] == "PaintMaskAnimatorProject"
        assert (width, height) == (constants.CANVAS_WIDTH, constants.CANVAS_HEIGHT)
        assert frames[0].layers[0].has_content
        assert frames[0].layers[0].image.to_qimage().pixelColor(0, 0) == expected
    finally:
        window.close()
