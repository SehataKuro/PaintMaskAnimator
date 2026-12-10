"""一括処理ランナーへ移行した操作の結合テスト（Issue #9）。

ゴミ取り（``remove_dust_fill_surrounding``）と色置換（``apply_palette_replacements``）
は、各自で全コマ走査・進捗・Undo を組み立てていたものを ``frame_scope`` の
ランナー経由に置き換えた。移行前と同じ結果になること、そして全コマ適用が
Undo 1回で戻ることをここで固定する。
"""
from __future__ import annotations

from image_edit_helpers import edit_qimage


import pytest
from PySide6.QtGui import QColor
from PySide6.QtWidgets import QApplication

from paintmaskanimator.document import create_drawing
from paintmaskanimator.main_window import MainWindow
from paintmaskanimator.undo_entries import ScopedBatchUndo
from paintmaskanimator.pma_image import as_qimage


@pytest.fixture(scope="module")
def qapp():
    return QApplication.instance() or QApplication([])


@pytest.fixture
def window(qapp, tmp_path, monkeypatch):
    monkeypatch.setenv("APPDATA", str(tmp_path))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    window = MainWindow()
    try:
        yield window
    finally:
        window.deleteLater()


def paint_cell(window, frame_index, color, *, size=3, origin=(10, 10)):
    """コマの左上付近を白地の上から塗り、キーフレーム化する。"""
    layer = window.canvas.frames[frame_index].layers[0]
    with edit_qimage(layer.image) as edited:
        edited.fill(QColor("white"))
    x0, y0 = origin
    for y in range(y0, y0 + size):
        for x in range(x0, x0 + size):
            with edit_qimage(layer.image) as edited:
                edited.setPixelColor(x, y, QColor(color))
    create_drawing(layer, layer.image, number=layer.sequence_number)
    return layer


def add_frames(window, count):
    window.canvas._ensure_frame_count(count)


@pytest.mark.parametrize("dense_hold", [False, True])
def test_color_replacement_applies_to_every_frame_and_undoes_once(window, dense_hold):
    add_frames(window, 3)
    for frame_index in range(3):
        paint_cell(window, frame_index, "#ff0000")
    if dense_hold:
        from dense_fixtures import hold
        hold(window.canvas, len(window.canvas.frames) - 1, 2)

    before = [
        frame.layers[0].image.to_qimage().copy() for frame in window.canvas.frames
    ]

    assert window.used_color.apply_palette_replacements({(255, 0, 0): (0, 0, 255)})

    for frame in window.canvas.frames:
        assert frame.layers[0].image.to_qimage().pixelColor(10, 10) == QColor("#0000ff")

    entry = window.canvas.undo_stack[-1]
    assert isinstance(entry, ScopedBatchUndo)
    assert len(entry.cells) == 3

    window.canvas.undo()
    for frame, original in zip(window.canvas.frames, before):
        assert as_qimage(frame.layers[0].image) == original


def test_color_replacement_reports_no_match_without_touching_the_stack(window):
    paint_cell(window, 0, "#ff0000")
    depth = len(window.canvas.undo_stack)
    assert not window.used_color.apply_palette_replacements({(1, 2, 3): (4, 5, 6)})
    assert len(window.canvas.undo_stack) == depth


@pytest.mark.parametrize("dense_hold", [False, True])
def test_dust_removal_over_all_frames_is_one_undo_entry(window, dense_hold):
    add_frames(window, 3)
    for frame_index in range(3):
        # 白地に浮いた 2x2 の孤立塊。ゴミ取りの対象サイズ内に収める。
        paint_cell(window, frame_index, "#000000", size=2, origin=(20, 20))
    if dense_hold:
        from dense_fixtures import hold
        hold(window.canvas, len(window.canvas.frames) - 1, 2)

    before = [
        frame.layers[0].image.to_qimage().copy() for frame in window.canvas.frames
    ]

    window.tools.dust_mode.setCurrentIndex(
        window.tools.dust_mode.findData("despeckle")
    )
    window.tools.dust_size.setValue(16)
    window.tools.dust_selected_only.setChecked(False)
    window.tools.dust_all_frames.setChecked(True)

    window.line_ops.remove_dust_fill_surrounding()

    for frame in window.canvas.frames:
        assert frame.layers[0].image.to_qimage().pixelColor(20, 20) == QColor("white")

    entry = window.canvas.undo_stack[-1]
    assert isinstance(entry, ScopedBatchUndo)
    assert len(entry.cells) == 3
    assert entry.history_label == "ゴミ取り"

    window.canvas.undo()
    for frame, original in zip(window.canvas.frames, before):
        assert as_qimage(frame.layers[0].image) == original


def test_dust_removal_without_all_frames_touches_only_the_current_cell(window):
    add_frames(window, 2)
    for frame_index in range(2):
        paint_cell(window, frame_index, "#000000", size=2, origin=(20, 20))

    window.tools.dust_mode.setCurrentIndex(
        window.tools.dust_mode.findData("despeckle")
    )
    window.tools.dust_size.setValue(16)
    window.tools.dust_selected_only.setChecked(False)
    window.tools.dust_all_frames.setChecked(False)
    window.canvas.current_frame = 0

    window.line_ops.remove_dust_fill_surrounding()

    assert window.canvas.frames[0].layers[0].image.to_qimage().pixelColor(20, 20) == QColor(
        "white"
    )
    assert window.canvas.frames[1].layers[0].image.to_qimage().pixelColor(20, 20) == QColor(
        "#000000"
    )


def test_every_palette_operation_has_a_label(qapp):
    """Each caller's `operation=` must be a key of OPERATION_LABELS.

    The label lookup is unconditional, so an unknown key raises KeyError before
    anything else runs -- and the parent/child merge path had exactly that gap
    when the labels were split from the identifiers.
    """
    import ast
    import pathlib

    from paintmaskanimator.main_window_used_color import UsedColorController

    used = set()
    for path in (pathlib.Path(__file__).resolve().parents[1] / "paintmaskanimator").rglob("*.py"):
        for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
            if not isinstance(node, ast.Call):
                continue
            if getattr(node.func, "attr", "") != "apply_palette_replacements":
                continue
            for keyword in node.keywords:
                if keyword.arg == "operation" and isinstance(keyword.value, ast.Constant):
                    used.add(keyword.value.value)

    assert used, "no apply_palette_replacements(operation=...) call sites found"
    assert used <= set(UsedColorController.OPERATION_LABELS)


def test_deleting_a_used_color_erases_it_instead_of_painting_white(window):
    """「この色を消す」は不透明な白ではなく alpha=0 にする（Issue #47）。

    背景色を変えていると、不透明な白で塗られた部分だけが背景から浮いて見える。
    #FFFFFF は消しゴムなので、置換先が白なら alpha も落とす。
    """
    paint_cell(window, 0, "#ff0000")

    window.used_color.apply_palette_delete({(255, 0, 0)})

    pixel = window.canvas.frames[0].layers[0].image.to_qimage().pixelColor(10, 10)
    assert pixel.alpha() == 0


def test_range_starting_inside_dense_hold_updates_shared_art_and_undo(window):
    from dense_fixtures import hold
    from paintmaskanimator.frame_scope import FrameScope, apply_over_scope, resolve_cells

    canvas = window.canvas
    add_frames(window, 4)
    paint_cell(window, 0, "red")
    hold(canvas, 0, 3)
    paint_cell(window, 3, "green")
    before = [frame.layers[0].image.to_qimage().copy() for frame in canvas.frames]
    scope = FrameScope.cells((1, 2), (0,))
    assert resolve_cells(canvas, scope) == [(0, 0)]
    visited = []

    def recolor(context):
        visited.append((context.frame, context.layer_index))
        result = context.layer.image.to_qimage().copy()
        result.setPixelColor(10, 10, QColor("blue"))
        return result

    assert apply_over_scope(canvas, scope, recolor, label="範囲色置換")
    assert visited == [(0, 0)]
    assert all(frame.layers[0].image.to_qimage().pixelColor(10, 10) == QColor("blue")
               for frame in canvas.frames[:3])
    assert as_qimage(canvas.frames[3].layers[0].image) == before[3]
    assert len(canvas.undo_stack[-1].cells) == 1
    canvas.undo()
    assert [frame.layers[0].image.to_qimage() for frame in canvas.frames] == before
    canvas.redo()
    assert all(frame.layers[0].image.to_qimage().pixelColor(10, 10) == QColor("blue")
               for frame in canvas.frames[:3])
