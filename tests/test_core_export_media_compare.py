"""Compare pma-core's PSD and MP4 frames (pma_core::export::psd・movie) with the Python app.

PSD は Qt 版（psd-tools 1.26.1 で書く）のバイト列には合わせない（docs/design-principles.md の
「Qt 版の計算に無理に合わせない」）。書き出した PSD を psd-tools 1.26.1 と pma-core の読み込み
（``import_read_psd``・``import_composite_psd``）で読み戻し、グループと画素レイヤーの名前・順・
表示・不透明度、画素レイヤーの画素（8 bit でそのまま）、統合画像（表示しているレイヤーを白地に
重ねたもの）を確かめる。

MP4 は符号化（ffmpeg）の前の絵の列を比べる。コマの絵は画素が同じ。頭のカット名は、Qt が
QPainter で絵に直接描くのに対し、Rust は透明な画像に描いた文字（Tauri ではブラウザが描く）を
重ねるので、文字の縁の画素だけ丸めの違い（±2）を許す。文字のない画素は同じ。
"""
import io
import os
import shutil
import subprocess
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

import numpy as np  # noqa: E402
import pytest  # noqa: E402
from PySide6.QtCore import Qt  # noqa: E402
from PySide6.QtGui import QColor, QImage  # noqa: E402
from PySide6.QtWidgets import QApplication, QFileDialog, QMessageBox  # noqa: E402

import pma_native as native  # noqa: E402
from pma_native.pma_native import import_composite_psd, import_read_psd  # noqa: E402
from image_edit_helpers import edit_qimage  # noqa: E402
from compact_compare import qt_neon_only  # noqa: E402
from paintmaskanimator import config, constants, imaging, movie_slate  # noqa: E402
from paintmaskanimator.constants import OUTSIDE_MARGIN  # noqa: E402
from paintmaskanimator.document_live import _live_of  # noqa: E402
from paintmaskanimator.main_window import MainWindow  # noqa: E402

psd_tools = pytest.importorskip("psd_tools")
from psd_tools.constants import BlendMode  # noqa: E402


@pytest.fixture(scope="module")
def qapp():
    return QApplication.instance() or QApplication([])


@pytest.fixture(autouse=True)
def isolated_config(monkeypatch):
    store = {}
    monkeypatch.setattr(config, "get_value", lambda key, default=None: store.get(key, default))
    monkeypatch.setattr(config, "set_value", lambda key, value: store.__setitem__(key, value))
    return store


@pytest.fixture
def messages(monkeypatch):
    shown = []
    for kind in ("information", "warning", "critical"):
        monkeypatch.setattr(
            QMessageBox, kind,
            lambda *a, _kind=kind, **_k: shown.append((_kind, a[2] if len(a) > 2 else "")),
        )
    return shown


@pytest.fixture
def window(qapp, messages):
    window = MainWindow()
    yield window
    window.close()
    window.deleteLater()
    qapp.processEvents()


def _core(window):
    document = window.canvas._document
    assert document._promote()
    return _live_of(document)["state"].core


def _paint(layer, number, seed):
    """番号ごとに違う、半透明を含む絵。"""
    rng = np.random.default_rng(seed)
    with edit_qimage(layer.image) as edited:
        edited.fill(QColor(0, 0, 0, 0))
        width, height = edited.width(), edited.height()
        for _ in range(60):
            x, y = int(rng.integers(0, width - 40)), int(rng.integers(0, height - 30))
            color = QColor(*(int(v) for v in rng.integers(0, 256, 3)), int(rng.integers(1, 256)))
            for dy in range(0, 30, 3):
                for dx in range(0, 40, 2):
                    edited.setPixelColor(x + dx, y + dy, color)
    layer.has_content = True
    layer.is_blank_key = False
    layer._track.cells[number] = layer._cell
    layer.sequence_number = number


def _build(window, names=("A", "B", "C")):
    """3列・4コマ。B は半透明、C は非表示で絵なし。"""
    canvas = window.canvas
    while len(canvas.frames[0].layers) < len(names):
        canvas.add_layer()
    canvas._ensure_frame_count(4)
    for layer_index, numbers in enumerate([(1, 2, 2, 3), (1, None, 2, None)]):
        for frame_index, number in enumerate(numbers):
            if number is not None:
                _paint(canvas.frames[frame_index].layers[layer_index], number, 10 * layer_index + number)
    for index, name in enumerate(names):
        canvas.frames[0].layers[index].name = name
    canvas.frames[0].layers[1].opacity = 0.55
    canvas.frames[0].layers[2].visible = False


def _qt_psd(window, monkeypatch, tmp_path):
    path = tmp_path / "qt.psd"
    monkeypatch.setattr(QFileDialog, "getSaveFileName", lambda *_a, **_k: (str(path), ""))
    window.export.psd_dialog()
    return path


def _expected_keys(window):
    """文書の (グループ名, 表示, 不透明度 0〜255, [(画素レイヤー名, RGBA)]) を下のレイヤーから。

    キーの絵は Qt 版の psd_dialog と同じく ``read_qimage`` で切り出し、ストレートの RGBA8888 に
    したもの（PNG の書き出しと同じ画素）。
    """
    canvas = window.canvas
    w, h = constants.CANVAS_WIDTH, constants.CANVAS_HEIGHT
    groups = []
    for index, first in enumerate(canvas.frames[0].layers):
        name = first.name
        layers = []
        for frame in canvas.frames:
            layer = frame.layers[index]
            if layer.has_content and not layer.sequence_only:
                image = layer.image.read_qimage(OUTSIDE_MARGIN, OUTSIDE_MARGIN, w, h)
                layers.append((f"{name}{len(layers) + 1:04}", _rgba(image)))
        opacity = int(np.clip(np.rint(first.opacity * 255), 0, 255))
        groups.append((name, first.visible, opacity, layers))
    return groups


def _expected_merged(groups, width, height):
    """表示しているグループを白地に重ねた RGB（pma-core の計算と同じ順の float32）。

    グループの中は乗算済みでソースオーバー、グループは不透明度をかけて白地へ重ねる（通常）。
    8 bit へは floor(x * 255 + 0.5)。
    """
    f = np.float32
    canvas = np.ones((height, width, 3), f)
    for _name, visible, opacity, layers in groups:
        if not visible:
            continue
        group = np.zeros((height, width, 4), f)
        for _layer_name, rgba in layers:
            alpha = rgba[..., 3].astype(f) / f(255)
            keep = f(1) - alpha
            group[..., :3] = rgba[..., :3].astype(f) / f(255) * alpha[..., None] + group[..., :3] * keep[..., None]
            group[..., 3] = alpha + group[..., 3] * keep
        o = f(opacity) / f(255)
        keep = f(1) - group[..., 3] * o
        canvas = canvas * keep[..., None] + group[..., :3] * o
    return np.clip(np.floor(canvas * f(255) + f(0.5)), 0, 255).astype(np.uint8)


def _assert_psd_round_trip(window):
    data, keys = native.export_psd_bytes(_core(window))
    groups = _expected_keys(window)
    assert keys == sum(len(layers) for *_g, layers in groups)
    width, height = constants.CANVAS_WIDTH, constants.CANVAS_HEIGHT
    merged = _expected_merged(groups, width, height)

    # psd-tools 1.26.1 で読む。psd-tools の並びは下から（文書の並びと同じ）。
    psd = psd_tools.PSDImage.open(io.BytesIO(data))
    assert (psd.width, psd.height, psd.depth, psd.channels) == (width, height, 8, 3)
    assert psd.version == 1
    assert [g.name for g in psd] == [g[0] for g in groups]
    for group, (name, visible, opacity, layers) in zip(psd, groups):
        assert group.is_group(), name
        assert (group.visible, group.opacity, group.blend_mode) == (visible, opacity, BlendMode.NORMAL), name
        assert [layer.name for layer in group] == [n for n, _ in layers], name
        for layer, (layer_name, rgba) in zip(group, layers):
            assert layer.kind == "pixel" and layer.visible and layer.opacity == 255, layer_name
            assert layer.bbox == (0, 0, width, height), layer_name
            assert not layer.has_mask(), layer_name
            got = np.asarray(layer.topil().convert("RGBA"))
            np.testing.assert_array_equal(got, rgba, err_msg=layer_name)
    # 統合画像（統合画像しか読まない読み手が見るもの）。
    np.testing.assert_array_equal(np.asarray(psd.topil()), merged)
    # psd-tools 自身の合成（統合画像を使わずレイヤーから計算し直す）とも同じ。psd-tools は
    # 地を除いた RGBA を 8 bit で返すので、白地に重ねてから丸める。8 bit を2度通る分の ±1 を許す。
    recomposed = np.asarray(psd.composite(force=True, ignore_preview=True)).astype(float)
    alpha = recomposed[..., 3:] / 255
    recomposed = np.rint(recomposed[..., :3] * alpha + 255 * (1 - alpha)).astype(int)
    assert np.abs(recomposed - merged.astype(int)).max() <= 1

    # pma-core の読み込み（Tauri のサブビュー・列への読み込み）で読む。
    got_width, got_height, tracks, skipped = import_read_psd(data)
    # キーの無いグループ（空のフォルダー）は列にならず、捨てた項目に数える。
    with_keys = [g for g in groups if g[3]]
    assert (got_width, got_height, skipped) == (width, height, len(groups) - len(with_keys))
    assert [(n, v) for n, v, _o, _i in tracks] == [(g[0], g[1]) for g in with_keys]
    for (name, visible, opacity, images), (_n, _v, e_opacity, layers) in zip(tracks, with_keys):
        assert round(opacity * 255) == e_opacity, name
        assert len(images) == len(layers), name
        if not visible:
            continue  # 非表示のグループは描かない
        for got, (layer_name, rgba) in zip(images, layers):
            got = np.frombuffer(got, np.uint8).reshape(height, width, 4)
            # 不透明度と不透明な画素の色はそのまま。透明な画素の色は読み手が決める（pma-core は白）。
            # 半透明の色は、読み込みが psd-tools の合成（float32 で白地から重ねて切り捨て）を
            # なぞるので 1 小さく戻ることがある。書いた値そのものは psd-tools の topil で確かめた。
            np.testing.assert_array_equal(got[..., 3], rgba[..., 3], err_msg=layer_name)
            opaque = rgba[..., 3] == 255
            np.testing.assert_array_equal(got[opaque], rgba[opaque], err_msg=layer_name)
            partial = (rgba[..., 3] > 0) & ~opaque
            diff = rgba[partial][:, :3].astype(int) - got[partial][:, :3].astype(int)
            assert diff.size == 0 or (diff.min() >= 0 and diff.max() <= 1), layer_name
    got_width, got_height, composite = import_composite_psd(data)
    composite = np.frombuffer(composite, np.uint8).reshape(height, width, 4)
    assert (composite[..., 3] == 255).all()
    np.testing.assert_array_equal(composite[..., :3], merged)
    return psd


@qt_neon_only
def test_psd_round_trip(window):
    _build(window)
    psd = _assert_psd_round_trip(window)
    assert [len(g) for g in psd] == [4, 2, 0]


@pytest.mark.parametrize("hidden, opacity", [(0, 0.3), (1, 0.0), (None, 1.0)])
@qt_neon_only
def test_psd_hidden_layer_and_opacity_variants(window, hidden, opacity):
    _build(window)
    layers = window.canvas.frames[0].layers
    layers[2].visible = True
    if hidden is not None:
        layers[hidden].visible = False
    layers[1].opacity = opacity
    _assert_psd_round_trip(window)


def test_psd_without_keys(window, monkeypatch, tmp_path, messages):
    path = _qt_psd(window, monkeypatch, tmp_path)
    assert not path.exists()
    assert messages[-1][0] == "critical"
    assert native.export_psd_bytes(_core(window)) is None


@qt_neon_only
def test_psd_names_qt_cannot_encode(window, monkeypatch, tmp_path, messages):
    """日本語の名前：Qt 版（psd-tools）は書けない。Rust 版は Unicode の名前で書く。"""
    _build(window, names=("線画", "B", "C"))
    _qt_psd(window, monkeypatch, tmp_path)
    assert messages[-1][0] == "critical"
    psd = _assert_psd_round_trip(window)
    assert [layer.name for layer in psd] == ["線画", "B", "C"]
    assert [layer.name for layer in psd[0]] == ["線画0001", "線画0002", "線画0003", "線画0004"]


def _qt_movie_frames(window, monkeypatch, tmp_path):
    """Qt 版の mp4() が ffmpeg に渡す PNG の列を横取りする。"""
    captured = tmp_path / "frames"
    monkeypatch.setattr(shutil, "which", lambda _name: "ffmpeg")
    monkeypatch.setattr(
        QFileDialog, "getSaveFileName", lambda *_a, **_k: (str(tmp_path / "out.mp4"), "")
    )

    def fake_run(args, **_kwargs):
        source = Path(args[args.index("-i") + 1]).parent
        shutil.copytree(source, captured)
        return subprocess.CompletedProcess(args, 0, "", "")

    monkeypatch.setattr(subprocess, "run", fake_run)
    window.export.mp4()
    return sorted(captured.glob("f_*.png"))


def _rgba(image):
    width, height = image.width(), image.height()
    rgba = image.convertToFormat(QImage.Format.Format_RGBA8888)
    rows = np.frombuffer(imaging.qimage_buffer(rgba), np.uint8).reshape(height, rgba.bytesPerLine())
    data = rows[:, : width * 4].reshape(height, width, 4)
    return data.copy()


def _slate_overlay(width, height, name):
    """Qt でカット名だけを透明な画像に描く（Tauri では画面の canvas が描くもの）。"""
    blank = QImage(width, height, QImage.Format.Format_ARGB32_Premultiplied)
    blank.fill(Qt.GlobalColor.transparent)
    drawn = movie_slate.draw_cut_name(blank, name)
    drawn = drawn.convertToFormat(QImage.Format.Format_RGBA8888_Premultiplied)
    rows = np.frombuffer(imaging.qimage_buffer(drawn), np.uint8).reshape(height, drawn.bytesPerLine())
    return rows[:, : width * 4].tobytes()


@pytest.mark.parametrize("project", [None, "c012_v2.pman"])
def test_movie_frames_match(window, monkeypatch, tmp_path, project):
    _build(window)
    window.canvas.frames[1].duration = 3
    window.canvas.frames[3].duration = 2
    window.current_project_path = str(tmp_path / project) if project else None
    paths = _qt_movie_frames(window, monkeypatch, tmp_path)
    core = _core(window)
    order = native.export_movie_frames(core)
    assert len(order) == len(paths) == 1 + 3 + 1 + 2

    first = QImage(str(paths[0]))
    width, height = first.width(), first.height()
    name = movie_slate.cut_name_for(window.current_project_path)
    overlay = _slate_overlay(width, height, name) if name else None
    for index, (frame, path) in enumerate(zip(order, paths)):
        expected = _rgba(QImage(str(path)))
        actual = np.frombuffer(
            native.export_movie_frame(core, frame, index, overlay), np.uint8
        ).reshape(height, width, 4)
        if overlay is None or index >= movie_slate.LEADING_FRAMES:
            np.testing.assert_array_equal(actual, expected, err_msg=f"frame {index}")
            continue
        text = np.frombuffer(overlay, np.uint8).reshape(height, width, 4)[..., 3] > 0
        assert text.any()
        np.testing.assert_array_equal(actual[~text], expected[~text], err_msg=f"frame {index}")
        diff = np.abs(actual.astype(int) - expected.astype(int))[text]
        assert diff.max(initial=0) <= 2, f"frame {index}: {diff.max()}"
