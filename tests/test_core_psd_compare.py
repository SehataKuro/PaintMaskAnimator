"""Compare pma-core's PSD reader with Qt's PSD import (psd-tools ``composite``).

Qt の「PSDを読み込む」（``main_window_import.psd_dialog``）は psd-tools で最上位の
レイヤーごとに（グループは子ごとに）``composite(viewport=文書全体, force=True)`` を
呼んで絵にする。Tauri の画面は pma-core の ``import::psd::read_psd`` で同じ絵を作る。
psd-tools で作った PSD を両方で読み、列の名前・表示・不透明度と各コマの RGBA を比べる。
浮動小数の丸めの違いで 1 ずれることがあるので、色は不透明度が 0 でない画素だけを
差 1 まで、不透明度は差 1 まで許す。
"""

import io

import numpy as np
import pytest

psd_tools = pytest.importorskip("psd_tools")
# 基準は配布した 0.8.0 の psd-tools（pyproject の dev で固定）。Python 3.10 には入らない。
if psd_tools.__version__ != "1.26.1":
    pytest.skip(f"psd-tools {psd_tools.__version__} は 0.8.0 の 1.26.1 と合成が違う", allow_module_level=True)
from PIL import Image  # noqa: E402
from psd_tools import PSDImage  # noqa: E402
from psd_tools.api.layers import Group, PixelLayer  # noqa: E402
from psd_tools.constants import BlendMode, Compression  # noqa: E402

from pma_native.pma_native import import_composite_psd, import_read_psd  # noqa: E402

W, H = 12, 9


def _qt_import(data, apply_icc=True):
    """``psd_dialog`` の読み込み部分（Qt の画像に直す前の RGBA）。"""
    psd = PSDImage.open(io.BytesIO(data))
    viewport = (0, 0, psd.width, psd.height)
    tracks = []
    skipped = 0
    for top in psd:
        frame_layers = list(top) if top.is_group() else [top]
        images = []
        for layer in frame_layers:
            try:
                rendered = layer.composite(viewport=viewport, force=True, apply_icc=apply_icc)
            except (ValueError, KeyError, IndexError, TypeError, OSError, RuntimeError, AttributeError):
                rendered = None
            if rendered is None:
                skipped += 1
                continue
            images.append(np.asarray(rendered.convert("RGBA"), dtype=np.uint8))
        if images:
            tracks.append((
                str(top.name or "Layer"),
                bool(top.is_visible()),
                max(0.0, min(1.0, float(top.opacity) / 255.0)),
                images,
            ))
        else:
            skipped += 1
    return psd.width, psd.height, tracks, skipped


def _gradient(seed, w, h, mode="RGBA"):
    rng = np.random.default_rng(seed)
    channels = {"RGBA": 4, "LA": 2}[mode]
    pixels = rng.integers(0, 256, size=(h, w, channels), dtype=np.uint8)
    # 透明・不透明の画素を混ぜる。
    pixels[0, :, -1] = 0
    pixels[-1, :, -1] = 255
    return Image.fromarray(pixels, mode)


def _assert_same(data, apply_icc=True):
    expected = _qt_import(data, apply_icc)
    width, height, tracks, skipped = import_read_psd(data)
    assert (width, height) == expected[:2]
    assert skipped == expected[3]
    assert [(n, v) for n, v, _o, _i in tracks] == [(n, v) for n, v, _o, _i in expected[2]]
    for (name, _v, opacity, images), (_n, _ev, e_opacity, e_images) in zip(tracks, expected[2]):
        assert opacity == pytest.approx(e_opacity, abs=1e-6), name
        assert len(images) == len(e_images), name
        for index, (got, want) in enumerate(zip(images, e_images)):
            got = np.frombuffer(got, dtype=np.uint8).reshape(height, width, 4).astype(int)
            want = want.astype(int)
            alpha = np.abs(got[..., 3] - want[..., 3])
            assert alpha.max() <= 1, (name, index)
            shown = (got[..., 3] > 0) & (want[..., 3] > 0)
            colour = np.abs(got[..., :3] - want[..., :3])[shown]
            assert colour.size == 0 or colour.max() <= 1, (name, index, colour.max())


def _save(psd):
    buffer = io.BytesIO()
    psd.save(buffer)
    return buffer.getvalue()


@pytest.mark.parametrize("compression", [Compression.RAW, Compression.RLE, Compression.ZIP])
def test_plain_layers(compression):
    psd = PSDImage.new("RGBA", (W, H))
    for i in range(3):
        layer = PixelLayer.frompil(
            _gradient(i, 7, 5), psd, f"L{i}", top=i, left=2 * i, compression=compression
        )
        layer.opacity = [255, 128, 40][i]
        psd.append(layer)
    psd[1].visible = False
    _assert_same(_save(psd))


def test_groups_blend_and_clipping():
    psd = PSDImage.new("RGBA", (W, H))
    psd.append(PixelLayer.frompil(_gradient(10, W, H), psd, "bg"))
    group = Group.new(psd, "douga")
    for i in range(4):
        group.append(PixelLayer.frompil(_gradient(20 + i, 8, 6), group, f"c{i}", top=i, left=i))
    group[1].blend_mode = BlendMode.MULTIPLY
    group[2].opacity = 100
    group[3].visible = False
    clip = PixelLayer.frompil(_gradient(30, 6, 6), psd, "shadow", top=2, left=3)
    psd.append(clip)
    clip.clipping = True
    base = PixelLayer.frompil(_gradient(31, 9, 7), psd, "base", top=1, left=1)
    psd.append(base)
    shade = PixelLayer.frompil(_gradient(32, 5, 5), psd, "shade", top=2, left=2)
    psd.append(shade)
    shade.clipping = True
    shade.blend_mode = BlendMode.MULTIPLY
    _assert_same(_save(psd))


def test_nested_groups_and_masks():
    psd = PSDImage.new("RGBA", (W, H))
    outer = Group.new(psd, "outer")
    inner = Group.new(outer, "inner")
    inner.append(PixelLayer.frompil(_gradient(40, W, H), inner, "a"))
    screen = PixelLayer.frompil(_gradient(41, 6, 4), inner, "b", top=3, left=4)
    inner.append(screen)
    screen.blend_mode = BlendMode.SCREEN
    inner.opacity = 150
    inner.blend_mode = BlendMode.NORMAL
    outer.append(PixelLayer.frompil(_gradient(42, 5, 5), outer, "c", top=1, left=1))
    masked = PixelLayer.frompil(_gradient(43, W, H), psd, "masked")
    psd.append(masked)
    masked.create_mask(Image.fromarray(np.tile(np.arange(0, 256, 22, dtype=np.uint8), (H, 1))[:, :W], "L"))
    _assert_same(_save(psd))


def test_grayscale_document():
    psd = PSDImage.new("LA", (W, H))
    psd.append(PixelLayer.frompil(_gradient(50, 8, 8, "LA"), psd, "gray", top=1, left=2))
    _assert_same(_save(psd))


def test_pass_through_and_fill_opacity():
    psd = PSDImage.new("RGBA", (W, H))
    outer = Group.new(psd, "outer")
    outer.append(PixelLayer.frompil(_gradient(60, W, H), outer, "base"))
    passing = Group.new(outer, "pass")
    passing.blend_mode = BlendMode.PASS_THROUGH
    multiply = PixelLayer.frompil(_gradient(61, 7, 7), passing, "mul", top=1, left=2)
    passing.append(multiply)
    multiply.blend_mode = BlendMode.MULTIPLY
    multiply.fill_opacity = 90
    filled = Group.new(outer, "filled")
    filled.append(PixelLayer.frompil(_gradient(62, 6, 6), filled, "x", top=2, left=2))
    filled.fill_opacity = 120
    overlay = PixelLayer.frompil(_gradient(63, 5, 8), outer, "ov", top=0, left=5)
    outer.append(overlay)
    overlay.blend_mode = BlendMode.OVERLAY
    _assert_same(_save(psd))



def test_layers_without_transparency_channel():
    """色だけの（不透明度チャンネルのない）3チャンネルのレイヤー。psd-tools は形を
    文書全体の 1 とみなす（Qt と同じ絵になるか）。合成モードとグループ・単独の両方。"""
    rng = np.random.default_rng(41)
    psd = PSDImage.new("RGB", (W, H))
    psd.append(PixelLayer.frompil(_gradient(40, W, H), psd, "bg"))
    group = Group.new(psd, "g")
    for i, mode in enumerate([BlendMode.NORMAL, BlendMode.MULTIPLY, BlendMode.OVERLAY, BlendMode.SCREEN]):
        pixels = rng.integers(0, 256, size=(4 + i, 5, 3), dtype=np.uint8)
        layer = PixelLayer.frompil(Image.fromarray(pixels, "RGB"), group, f"rgb{i}", top=i, left=i + 1)
        layer.blend_mode = mode
        group.append(layer)
    psd.append(group)
    solo = PixelLayer.frompil(
        Image.fromarray(rng.integers(0, 256, size=(3, 6, 3), dtype=np.uint8), "RGB"),
        psd, "solo", top=2, left=3,
    )
    psd.append(solo)
    _assert_same(_save(psd))


def _assert_same_composite(data, apply_icc=True):
    """サブビューの表示（``subview._read_image`` の ``PSDImage.composite()``）と比べる。"""
    psd = PSDImage.open(io.BytesIO(data))
    want = np.asarray(psd.composite(apply_icc=apply_icc).convert("RGBA"), dtype=np.uint8).astype(int)
    width, height, got = import_composite_psd(data)
    assert (width, height) == (psd.width, psd.height)
    got = np.frombuffer(got, dtype=np.uint8).reshape(height, width, 4).astype(int)
    assert np.abs(got[..., 3] - want[..., 3]).max() <= 1
    shown = (got[..., 3] > 0) & (want[..., 3] > 0)
    colour = np.abs(got[..., :3] - want[..., :3])[shown]
    assert colour.size == 0 or colour.max() <= 1, colour.max()


def test_subview_composite_of_layers_and_groups():
    psd = PSDImage.new("RGBA", (W, H))
    psd.append(PixelLayer.frompil(_gradient(70, W, H), psd, "bg"))
    group = Group.new(psd, "g")
    group.append(PixelLayer.frompil(_gradient(71, 8, 6), group, "a", top=1, left=1))
    multiply = PixelLayer.frompil(_gradient(72, 6, 6), group, "b", top=2, left=3)
    group.append(multiply)
    multiply.blend_mode = BlendMode.MULTIPLY
    hidden = PixelLayer.frompil(_gradient(73, W, H), psd, "hidden")
    psd.append(hidden)
    hidden.visible = False
    _assert_same_composite(_save(psd))


def test_subview_composite_grayscale():
    psd = PSDImage.new("LA", (W, H))
    psd.append(PixelLayer.frompil(_gradient(74, 8, 8, "LA"), psd, "gray", top=1, left=2))
    _assert_same_composite(_save(psd))


@pytest.mark.parametrize("mode", ["RGBA", "LA"])
def test_subview_composite_merged_transparency(mode):
    """レイヤーのない文書（``has_transparency`` が真）は合成画像の余分の面を透明度にして、
    白地を引く（``_remove_white_background``。LA はグレースケールのとき）。"""
    _assert_same_composite(_save(PSDImage.frompil(_gradient(75, W, H, mode))))


def test_subview_composite_negative_layer_count():
    """レイヤー数が負なら、レイヤーがあっても余分の面が透明度（psd-tools の ``has_transparency``）。"""
    psd = PSDImage.new("RGBA", (W, H))
    image = _gradient(76, W, H)
    psd.append(PixelLayer.frompil(image, psd, "a"))
    psd = PSDImage.open(io.BytesIO(_save(psd)))
    psd._record.image_data.set_data([band.tobytes() for band in image.split()], psd._record.header)
    info = psd._record.layer_and_mask_information.layer_info
    info.layer_count = -abs(info.layer_count)
    buffer = io.BytesIO()
    psd._record.write(buffer)
    assert psd_tools.api.utils.has_transparency(PSDImage.open(io.BytesIO(buffer.getvalue())))
    _assert_same_composite(buffer.getvalue())


# --- ICC プロファイル（画像リソース 1039） -------------------------------------------
#
# Qt 版 0.8.0（psd-tools 1.26.1 の ``apply_icc=True`` の既定）は、レイヤーの合成
# （``composite_pil`` → ``post_process`` → ``_apply_icc``）でもサブビューの合成画像
# （``topil`` → ``convert_image_data_to_pil`` → ``post_process``）でも、埋め込みの
# プロファイルから sRGB へ Pillow（LittleCMS）で変換する。pma-core はわざと変換しない。
# 色分けの塗りでは保存された RGB・グレーの値そのものが色を見分ける印で、変換すると値が
# 動いて別の色になるため（ユーザーの判断。docs の「Qt 版の計算に無理に合わせない」）。
# そこで比べる相手は ``apply_icc=False`` の psd-tools とし、許容は既存と同じ（差 1 まで）。
#
# psd-tools 1.26.1 が壊れた・合わないプロファイルで何をするか（下の表を試験で確かめる）:
# - 読めない（ゴミ・途中で切れた）: ``ImageCmsProfile`` が OSError を投げる。Qt 版は
#   どのレイヤーも飛ばして「読み込める画像レイヤーがありません。」になり、サブビューは
#   何も出さない。pma-core は読み飛ばして読める。
# - 読めるが色空間が合わない（RGB の文書に CMYK・Lab・XYZ のプロファイル、灰色の文書に
#   RGB のプロファイル）: 変換を作れず記録だけして値はそのまま。
# - 空（長さ 0）: ``if icc_profile`` が偽で何もしない。

def _profile(name):
    from PIL import ImageCms
    return ImageCms.ImageCmsProfile(ImageCms.createProfile(name)).tobytes()


def _swapped_srgb():
    """赤と青の原色を入れ替えた RGB のプロファイル（sRGB と違う、読める RGB のもの）。"""
    import struct
    profile = bytearray(_profile("sRGB"))
    count = struct.unpack(">I", profile[128:132])[0]
    entries = {bytes(profile[132 + 12 * i:136 + 12 * i]): 132 + 12 * i for i in range(count)}
    red, blue = entries[b"rXYZ"], entries[b"bXYZ"]
    profile[red + 4:red + 12], profile[blue + 4:blue + 12] = (
        profile[blue + 4:blue + 12], profile[red + 4:red + 12],
    )
    return bytes(profile)


def _cmyk_header_srgb():
    """色空間だけ CMYK と書いた sRGB のプロファイル（RGB の画像には合わない）。"""
    profile = bytearray(_profile("sRGB"))
    profile[16:20] = b"CMYK"
    return bytes(profile)


def _with_icc(mode, profile):
    from psd_tools.constants import Resource
    from psd_tools.psd.image_resources import ImageResource
    psd = PSDImage.new(mode, (W, H))
    psd.append(PixelLayer.frompil(_gradient(80, W, H, mode), psd, "a"))
    group = Group.new(psd, "g")
    group.append(PixelLayer.frompil(_gradient(81, 7, 5, mode), group, "b", top=1, left=2))
    psd.image_resources[Resource.ICC_PROFILE] = ImageResource(key=Resource.ICC_PROFILE, data=profile)
    return _save(psd)


def _qt_icc_behaviour(data):
    """Qt 版（``apply_icc=True``）の結果を ``apply_icc=False`` と比べて分類する。"""
    psd = PSDImage.open(io.BytesIO(data))
    results = []
    for render in (
        lambda icc: psd[0].composite(viewport=(0, 0, W, H), force=True, apply_icc=icc),
        lambda icc: psd.composite(apply_icc=icc),
    ):
        raw = np.asarray(render(False).convert("RGBA"))
        try:
            converted = np.asarray(render(True).convert("RGBA"))
        except OSError:
            results.append("raises")
            continue
        results.append("unchanged" if np.array_equal(converted, raw) else "converts")
    assert len(set(results)) == 1, results
    return results[0]


_PROFILES = {
    "swapped": _swapped_srgb,
    "junk": lambda: b"junk",
    "truncated": lambda: _profile("sRGB")[:100],
    "empty": lambda: b"",
    "cmyk": _cmyk_header_srgb,
    "lab": lambda: _profile("LAB"),
    "xyz": lambda: _profile("XYZ"),
}


@pytest.mark.parametrize(("mode", "profile", "qt"), [
    ("RGBA", "swapped", "converts"),
    ("RGBA", "junk", "raises"),
    ("RGBA", "truncated", "raises"),
    ("RGBA", "empty", "unchanged"),
    ("RGBA", "cmyk", "unchanged"),
    ("RGBA", "lab", "unchanged"),
    ("RGBA", "xyz", "unchanged"),
    ("LA", "swapped", "unchanged"),
    ("LA", "junk", "raises"),
    ("LA", "truncated", "raises"),
])
def test_icc_profile_is_never_applied(mode, profile, qt):
    data = _with_icc(mode, _PROFILES[profile]())
    # Qt 版がどうするかを記録として確かめる（変換する・例外で飛ばす・そのまま）。
    assert _qt_icc_behaviour(data) == qt
    # pma-core はいつも保存された値のまま読み、レイヤーを飛ばさない。
    _assert_same(data, apply_icc=False)
    assert import_read_psd(data)[3] == 0
    _assert_same_composite(data, apply_icc=False)


def test_subview_alpha_identifiers_out_of_range():
    """Alpha Identifiers が無い面を指すと psd-tools の ``topil`` は IndexError を投げ、
    Qt 版のサブビューは何も出さない。pma-core もレイヤーの合成に逃げずに失敗する。"""
    import struct
    from psd_tools.constants import Resource
    from psd_tools.psd.image_resources import ImageResource
    psd = PSDImage.open(io.BytesIO(_save(PSDImage.frompil(_gradient(82, W, H)))))
    # 4 面に 9 個の識別子。0 の位置は 4 - 9 + 0 = -5 で、負の添字でも届かない。
    ids = struct.pack(">9I", 0, 1, 1, 1, 1, 1, 1, 1, 1)
    psd.image_resources[Resource.ALPHA_IDENTIFIERS] = ImageResource(
        key=Resource.ALPHA_IDENTIFIERS, data=ids,
    )
    buffer = io.BytesIO()
    psd._record.write(buffer)
    data = buffer.getvalue()
    with pytest.raises(IndexError):
        PSDImage.open(io.BytesIO(data)).composite()
    with pytest.raises(ValueError):
        import_composite_psd(data)


def test_psb_long_tagged_blocks():
    """PSB では lnk3・lnkE・extn・cinf などの追加情報の長さが 8 バイト（psd-tools の
    ``_BIG_KEYS``）。後ろの luni（レイヤー名）まで同じに読めるか。"""
    from psd_tools.constants import Tag
    from psd_tools.psd.tagged_blocks import TaggedBlock
    psd = PSDImage.new("RGBA", (W, H))
    # PSB の RLE は行の長さが 4 バイトなので、版を変える前に作る画素は無圧縮にする。
    psd.append(PixelLayer.frompil(_gradient(83, W, H), psd, "plain", compression=Compression.RAW))
    psd._record.header.version = 2
    psd = PSDImage.open(io.BytesIO(_save(psd)))
    assert psd.version == 2
    blocks = psd[0]._record.tagged_blocks
    for tag in (Tag.LINKED_LAYER3, Tag.LINKED_LAYER_EXTERNAL, Tag.EXPORT_SETTING2, Tag.COMPOSITOR_INFO):
        blocks[tag] = TaggedBlock(key=tag, data=bytes(range(1, 10)))
    blocks.set_data(Tag.UNICODE_LAYER_NAME, "長い鍵の後")
    buffer = io.BytesIO()
    psd._record.write(buffer)
    data = buffer.getvalue()
    assert PSDImage.open(io.BytesIO(data))[0].name == "長い鍵の後"
    _assert_same(data)
