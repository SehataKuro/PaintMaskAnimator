"""大きなバイト列・並びを比べ、違うときは短い報告で失敗させる。

pytest の ``assert a == b`` は、違うと difflib で全体の差分を作る。画像のバイト列だと
それに何分もかかり、faulthandler_timeout（120 秒）で落ちて、どのテストが失敗したかも
残らない。ここでは違う所の数と最初の数か所だけを出す。

x86 の Qt は、半透明の画素の乗算済みの戻し（unpremultiply）を SSE の道で行い、
aarch64（NEON）の道と丸めが違う。Rust は NEON の道に合わせたので、x86 では半透明の
画素の RGB が、乗算済みの 1 刻み（透明度 a なら 255 / a、少なくとも 2）までずれうる
（docs/design-principles.md「Qt 版の計算に無理に合わせない」）。
不透明の画素・透明度そのものは、どちらでも同じでないといけない。
"""

import platform

import numpy as np
import pytest

QT_NEON = platform.machine().lower() in ("arm64", "aarch64")
# x86 の Qt で、半透明の画素の RGB に許すずれ。
RGBA_TOLERANCE = 0 if QT_NEON else 2


def assert_same(actual, expected, label=""):
    if actual == expected:
        return
    prefix = f"{label}: " if label else ""
    try:
        actual_len, expected_len = len(actual), len(expected)
    except TypeError:
        raise AssertionError(f"{prefix}{actual!r} != {expected!r}") from None
    diffs = [i for i, (a, e) in enumerate(zip(actual, expected)) if a != e]
    samples = ", ".join(f"[{i}] {actual[i]!r} != {expected[i]!r}" for i in diffs[:5])
    raise AssertionError(
        f"{prefix}長さ {actual_len} / {expected_len}、違う所 {len(diffs)} 個"
        + (f"（最初：{samples}）" if samples else "")
    )


def rgba_close(actual, expected):
    """RGBA のバイト列が同じか、x86 の Qt の半透明の丸めの差だけか。"""
    if actual == expected:
        return True
    if RGBA_TOLERANCE == 0 or len(actual) != len(expected) or len(actual) % 4:
        return False
    a = np.frombuffer(actual, np.uint8).reshape(-1, 4).astype(np.int16)
    e = np.frombuffer(expected, np.uint8).reshape(-1, 4).astype(np.int16)
    if not np.array_equal(a[:, 3], e[:, 3]):
        return False
    differs = np.any(a != e, axis=1)
    if np.any(differs & (a[:, 3] == 255)):
        return False
    # 乗算済みで持つと、透明度 a の画素の RGB は 255 / a 刻みでしか表せない。
    # 丸めの向きが 1 刻み違えば、その刻みの分だけずれる（透明度 3 なら 85）。
    alpha = np.maximum(a[differs, 3].astype(np.int32), 1)
    allowed = np.maximum(RGBA_TOLERANCE, -(-255 // alpha) + 1)
    return bool(np.all(np.abs(a[differs, :3] - e[differs, :3]).max(axis=1) <= allowed))


def assert_rgba_close(actual, expected, label=""):
    if not rgba_close(actual, expected):
        assert_same(actual, expected, label)


def assert_tree_close(actual, expected, path="文書"):
    """辞書・並びを順にたどって比べる。バイト列は RGBA として ``assert_rgba_close`` で比べる。"""
    if isinstance(expected, dict) and isinstance(actual, dict):
        assert_same(sorted(actual), sorted(expected), f"{path} の鍵")
        for key in expected:
            assert_tree_close(actual[key], expected[key], f"{path}.{key}")
    elif isinstance(expected, (list, tuple)) and isinstance(actual, (list, tuple)):
        if len(actual) != len(expected):
            raise AssertionError(f"{path}: 長さ {len(actual)} / {len(expected)}")
        for index, (a, e) in enumerate(zip(actual, expected)):
            assert_tree_close(a, e, f"{path}[{index}]")
    elif isinstance(expected, bytes) and isinstance(actual, bytes):
        assert_rgba_close(actual, expected, path)
    elif actual != expected:
        raise AssertionError(f"{path}: {actual!r} != {expected!r}")


# x86 では、ずれが半透明の画素の RGB に収まらない比べ合わせを飛ばす。
qt_neon_only = pytest.mark.skipif(
    not QT_NEON,
    reason="x86 の Qt は FMA の有無・SSE の丸め・標本の位置が aarch64 と違い、"
    "不透明の画素や位置までずれる。Rust は CPU で変わらない aarch64 の結果に合わせた",
)
