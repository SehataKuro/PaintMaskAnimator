"""大きなバイト列・並びを比べ、違うときは短い報告で失敗させる。

pytest の ``assert a == b`` は、違うと difflib で全体の差分を作る。画像のバイト列だと
それに何分もかかり、faulthandler_timeout（120 秒）で落ちて、どのテストが失敗したかも
残らない。ここでは違う所の数と最初の数か所だけを出す。
"""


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
