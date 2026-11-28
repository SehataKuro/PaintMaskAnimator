"""Pytest bootstrap: force Qt into headless (offscreen) mode for the test run
so the suite never tries to open real windows."""
import os

import pytest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
os.environ.setdefault("PYTHONIOENCODING", "utf-8")

# テスト中に作られた ``MainWindow`` の台帳。後始末の対象はここから引く。
# ``QApplication.topLevelWidgets()`` は歩かない（理由は
# :func:`_live_main_windows` のコメント）。
#
# 弱参照で持つ。台帳は「どれを片付けるか」を知るためのもので、窓を生かして
# おくためのものではないので、寿命は握らない。強参照で持つと、C++ の実体を
# 破棄したあとも Python のラッパーとその属性（canvas → document → フレームの
# 画像、それに親なしで取り残されたウィジェット）が残り、Windows の全件実行の
# ピーク常駐メモリが 818MB から 2190MB に増える（計測済み）。
_known_windows = []


@pytest.fixture(autouse=True)
def retain_windows_dock_hierarchies(monkeypatch):
    """窓を台帳に登録し、テストの最中に破棄が起こらないようにする。

    窓は作られた時点で台帳（弱参照）に入れる。後始末の対象をここから引くこと
    で ``QApplication.topLevelWidgets()`` を歩かずに済む（理由は
    :func:`_live_main_windows`）。

    Windows では ``deleteLater`` を差し替えて、積まれた破棄を取り消す。テスト
    の多くは片付けに ``window.deleteLater()`` を呼ぶが、その破棄が起こるのは
    次にイベントを回したところ――たいていは別のテストの最中――で、そこで
    QtAds のドックが消えると access violation になる。破棄そのものは禁じず、
    :func:`_tidy_up_leftover_main_windows` の決められた時点まで遅らせる。
    pytest-qt はフィクスチャの後始末より先に deleteLater とそのイベント処理を
    行うので、ファイナライザーで取り消すのでは遅い。
    """
    import sys

    from paintmaskanimator.main_window import MainWindow

    original_init = MainWindow.__init__

    def initialize(window, *args, **kwargs):
        import weakref

        original_init(window, *args, **kwargs)
        _known_windows.append(weakref.ref(window))

    def retain(window):
        from PySide6.QtCore import QCoreApplication, QEvent

        QCoreApplication.removePostedEvents(window, QEvent.Type.DeferredDelete)

    monkeypatch.setattr(MainWindow, "__init__", initialize)
    if sys.platform == "win32":
        monkeypatch.setattr(MainWindow, "deleteLater", retain)


def pytest_collection_finish(session):
    """収集で読み込んだものを、ごみ集めの走査の対象から外す。

    後始末（:func:`_delete_new_top_levels`）は、Windows 以外ではテストのたびに
    ``gc.collect()`` を呼ぶ。全世代を歩くので、収集で読み込んだモジュール・
    クラス・関数など約 10 万個を毎回たどり直し、1 回に約 19ms かかっていた（全件で約 1 分）。
    これらはセッションの終わりまで生きるので、``gc.freeze()`` で走査から
    外す。テストの中で作られたものは今までどおり毎回回収される（約 2ms）。
    外したものがあとで循環参照のごみになっても回収されないが、メモリが
    少し残るだけで、テストの結果には関わらない。Windows でも、自動で起きる
    いちばん古い世代の収集が同じ理由で軽くなる。
    """
    import gc

    gc.collect()
    gc.freeze()


@pytest.hookimpl(wrapper=True, tryfirst=True)
def pytest_runtest_teardown(item):
    # pytest-qt はフィクスチャの後始末より先に、登録済みウィジェットを
    # close() する。この時点でテストの assert は終わっているので、イベントを
    # 回される前にサブビューのフィルターを外しておく。
    #
    # ここで窓を「破棄」してはいけない。破棄すると、続く pytest-qt の
    # close() や e2e の app フィクスチャが死んだ C++ オブジェクトに触り、
    # ``libshiboken: Internal C++ object (MainWindow) already deleted`` が
    # 大量に出る（Linux の CI で 225 件以上）。破棄はフィクスチャの
    # ファイナライザー（``quiesce_leftover_main_windows``）に任せる。
    _quiesce_leftover_main_windows()
    yield


@pytest.fixture(autouse=True)
def restore_canvas_size():
    """Put the process-wide canvas size back after every test.

    ``constants.CANVAS_WIDTH`` / ``CANVAS_HEIGHT`` change whenever a project is
    opened or a new document is made, and every later ``PaintCanvas`` sizes its
    layers from them. A test that opens a 32x32 project and leaves it set makes
    unrelated tests further down the run draw onto a canvas too small to hold
    their coordinates -- they pass alone and fail in the full run.
    """
    from paintmaskanimator import constants

    size = constants.CANVAS_WIDTH, constants.CANVAS_HEIGHT
    yield
    constants.CANVAS_WIDTH, constants.CANVAS_HEIGHT = size


@pytest.fixture(autouse=True)
def isolated_config_dir(tmp_path, monkeypatch):
    """Point the per-user config directory at a throwaway folder.

    Without this, tests read and write the developer's real settings. Worse,
    ``MainWindow`` offers crash recovery whenever a real ``autosave.pmap`` is
    left over, and that modal question hangs the run forever -- on the
    developer's machine only, since CI never has one.
    """
    config_dir = tmp_path / "config"
    config_dir.mkdir()
    monkeypatch.setenv("APPDATA", str(config_dir))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(config_dir))
    return config_dir


@pytest.fixture(autouse=True)
def no_unhandled_modal_dialogs(monkeypatch):
    """Fail instead of blocking when a test reaches a modal dialog.

    Offscreen, nobody can click a modal, so an unexpected one stalls the suite
    with no output. Tests that expect a dialog monkeypatch it themselves, which
    overrides this guard.
    """
    from PySide6.QtWidgets import QDialog, QMessageBox

    def _fail_static(level):
        def _fail(_parent, title, text, *_args, **_kwargs):
            raise AssertionError(f"unexpected QMessageBox.{level}: {title!r} / {text!r}")
        return staticmethod(_fail)

    for level in ("information", "warning", "critical", "question"):
        monkeypatch.setattr(QMessageBox, level, _fail_static(level))

    def _fail_exec(self):
        # Existing UI tests close edited documents during teardown. Discard
        # there; save/close regression tests install their own dialog handler.
        if isinstance(self, QMessageBox) and self.objectName() == "unsavedCloseConfirmation":
            for button in self.buttons():
                if self.buttonRole(button) == QMessageBox.ButtonRole.DestructiveRole:
                    button.click()
                    return 0
        raise AssertionError(
            f"unexpected modal dialog: {type(self).__name__} / {self.windowTitle()!r}"
        )

    monkeypatch.setattr(QDialog, "exec", _fail_exec)


@pytest.fixture(autouse=True)
def quiesce_leftover_main_windows():
    """テストが残した ``MainWindow`` を黙らせる。

    テストは窓を ``close()`` するだけで、閉じても窓はセッションの間ずっと生き
    残る。窓はそれぞれタイマーを持ち、サブビューはアプリケーション全体の
    イベントを監視し続ける。閉じ忘れた窓は自分のフィルターも残す。すると
    あらゆるイベントが何十ものフィルターを通るようになり、あとに来る窓の
    テスト（``test_docking.py``）が 1 件に 1 分以上かかって固まったように
    見える。

    Windows では窓を破棄できない（QtAds が壊れる）ので、フィルターとタイマーを
    止めるだけにして窓は隔離したまま残す。それ以外では破棄する
    （``_tidy_up_leftover_main_windows`` のコメントを参照）。
    """
    before = _top_level_widget_pointers()
    _tidy_up_leftover_main_windows()
    yield
    _tidy_up_leftover_main_windows()
    # 別の autouse フィクスチャにすると後始末の順序が逆転しうるので、窓の
    # 破棄と pytest-qt の close() が済むこの場所で、置き去りぶんも片付ける。
    _delete_new_top_levels(before)


def _top_level_widget_pointers():
    """テスト開始時に存在するトップレベルの C++ アドレスを控える。"""
    import sys

    # Windows では QtAds の破棄と topLevelWidgets() の走査で事故の履歴が
    # ある。今回ここでは確かめられないので、一覧の取得も破棄もしない。
    if sys.platform == "win32":
        return None
    from PySide6.QtWidgets import QApplication
    from shiboken6 import getCppPointer, isValid

    app = QApplication.instance()
    # Python ラッパーの作り直しに左右されない C++ アドレスで持つ。アドレスが
    # 再利用されても、新しい物を「前からあった」として残すだけなので無害。
    # 逆に、前からある物を新しい物と取り違えて消すことはない。
    return {
        getCppPointer(widget)[0] for widget in app.topLevelWidgets() if isValid(widget)
    } if app is not None else set()


def _delete_new_top_levels(before):
    """テストが残した、親なしのトップレベルを破棄する。"""
    if before is None:
        return
    import gc

    from PySide6.QtCore import QCoreApplication, QEvent
    from PySide6.QtWidgets import QApplication
    from shiboken6 import delete, getCppPointer, isValid

    app = QApplication.instance()
    if app is None:
        return
    QCoreApplication.sendPostedEvents(None, QEvent.Type.DeferredDelete)
    # _live_main_windows の走査禁止は、積み上がった一覧でセグフォルトが
    # 起きた経緯による。今回は Linux で全150ファイルの合格を確認済みの
    # 手順を使い、走査は1テストにつき開始・終了の2回にとどめる。
    for widget in app.topLevelWidgets():
        if not isValid(widget) or getCppPointer(widget)[0] in before:
            continue
        if widget.parentWidget() is not None:
            continue
        widget.close()
        if isValid(widget):
            delete(widget)
    gc.collect()


def _live_main_windows():
    """テスト中に作られ、まだ生きている ``MainWindow`` を列挙する。

    ``QApplication.topLevelWidgets()`` は歩かない。あの一覧には、誰も所有して
    いないウィジェットが混ざっているうえ、テストのたびに増えていく。
    ``MainWindow`` を 1 つ作って破棄すると、親なしのトップレベルが 6 つ
    （QCheckBox 1・QSpinBox 1・QWidget 4。Qt が QSS 適用のために作る見本
    ウィジェット）取り残され、破棄のたびに単調に積み上がることを確認した。
    さらに QtAds の ``CDockWidget`` は、破棄後に残ったキュー済みコールバック
    から触られて ``already deleted`` を出す。CI の ubuntu 3.12 のログに出て
    いた 30 件の ``QSpinBox already deleted`` はこの置き去りぶんである。
    その一覧を後始末のたびに（= 1300 回以上）歩き、要素ごとに Python ラッパー
    を作り直していたのが ``topLevelWidgets()`` でのセグフォルトの現場だった。

    代わりに、自分で登録した台帳（``_known_windows``）だけを見る。ここに入る
    のは ``MainWindow.__init__`` を通った窓だけなので、shiboken が破棄を把握
    しているオブジェクトしかなく、``isValid`` の判定が信頼できる。
    """
    from shiboken6 import isValid

    windows = []
    dead = []
    for reference in _known_windows:
        window = reference()
        if window is None:
            dead.append(reference)
        elif isValid(window):
            windows.append(window)
    for reference in dead:
        _known_windows.remove(reference)
    return windows


def _quiesce_leftover_main_windows():
    """窓を閉じてフィルターを外す。破棄はしない。

    ここでは破棄しない。破棄は :func:`_tidy_up_leftover_main_windows` が、
    pytest-qt の ``close()`` もフィクスチャの後始末も終わったあとに行う。この
    時点で破棄すると、続く ``close()`` や e2e の ``app`` フィクスチャが死んだ
    C++ オブジェクトに触る。

    ``scripts/run_tests.py`` がどの環境でもプロセスを強制終了しているのは、
    インタープリター終了時に QtAds が破棄済みオブジェクトへ触るためで、こちら
    とは別の話である。
    """
    windows = _live_main_windows()
    if not windows:
        return
    from PySide6.QtCore import QCoreApplication, QEvent

    from paintmaskanimator.utils import remove_app_event_filter

    # close() が Qt のイベントを出す*前*に、積まれた遅延破棄を取り消す。
    # あとからやると close() の途中でドック階層が消えることがある。
    for window in windows:
        QCoreApplication.removePostedEvents(window, QEvent.Type.DeferredDelete)

    for window in windows:
        # close() で止まるのはメインウィンドウ自身のフィルターとタイマーだけ。
        # サブビューのフィルターは残るので、ここで外す（遅くなる原因はこれ）。
        if not getattr(window, "_closing", False):
            window._closing = True
            window.close()
        remove_app_event_filter(window.subview)

    # close() の最中にテスト側が deleteLater() を積み直していることがある。
    for window in windows:
        QCoreApplication.removePostedEvents(window, QEvent.Type.DeferredDelete)


def _tidy_up_leftover_main_windows():
    """窓を黙らせ、そのうえで破棄する。

    窓を残すと 1 件あたり約 16MB が積み上がる（ウィジェット木が約 13MB、
    メニューが約 2.7MB、ドキュメントの画像がテスト次第で数MB）。全件実行では
    274 件が残り、Windows のピーク常駐メモリが 5.9GB になっていた。Linux では
    さらに、その圧迫がウィジェットの生成中のセグフォルトに変わる。

    以前は Windows だけ破棄を避けていた。QtAds の窓を破棄すると access
    violation やヒープ破壊で落ちていたからである。これは
    ``QApplication.topLevelWidgets()`` を歩いていたことが原因で、台帳から引く
    ようにした今は再現しない（Windows で全件実行を4回、破棄あり・クラッシュ
    なし。ピークは 5.9GB から 818MB に下がり、破棄していた当時の 926MB も
    下回る）。破棄するのが安全かどうかは、ここを変えるなら必ず全件実行を
    複数回まわして確かめること。

    pytest-qt の close() とフィクスチャの後始末が済んだあとに呼ぶこと。
    """
    _quiesce_leftover_main_windows()
    windows = _live_main_windows()
    if not windows:
        return
    from PySide6.QtCore import QCoreApplication, QEvent
    from PySide6.QtWidgets import QApplication
    from shiboken6 import isValid

    app = QApplication.instance()
    if app is not None:
        # 破棄する前に、積まれた 0ms タイマー（``QTimer.singleShot``）を消化
        # させる。窓が生きているあいだに流さないと、破棄したあとに発火して
        # ``CDockWidget already deleted`` になる（``main_window_ui_build`` の
        # ``_resize_tool_selector_area`` がこれ）。
        app.processEvents()
    for window in _live_main_windows():
        window.deleteLater()
    QCoreApplication.sendPostedEvents(None, QEvent.Type.DeferredDelete)
    if app is not None:
        app.processEvents()
    _known_windows[:] = [
        reference for reference in _known_windows
        if (window := reference()) is not None and isValid(window)
    ]


_LONG = 512


def _summarise(left, right):
    """長いバイト列・並びの違いを短く言う（difflib の差分を作らせない）。"""
    if len(left) != len(right):
        return [f"長さ {len(left)} != {len(right)}"]
    first = next(i for i, (a, b) in enumerate(zip(left, right)) if a != b)
    count = sum(1 for a, b in zip(left, right) if a != b)
    return [f"長さ {len(left)}、違う所 {count} 個（最初は [{first}] {left[first]!r} != {right[first]!r}）"]


def pytest_assertrepr_compare(config, op, left, right):
    """大きなデータの ``==`` が違うときは、短い報告だけにする。

    pytest は違う並びの差分を difflib で作る。画像の数 MB のバイト列だとそれに何時間も
    かかり、CI がどのテストで落ちたかも残さずに止まって見える（2026-11-29 の x86 の CI）。
    """
    if op != "==":
        return None
    kinds = (bytes, bytearray, list, tuple)
    if not (isinstance(left, kinds) and isinstance(right, kinds)):
        return None
    if max(len(left), len(right)) <= _LONG:
        return None
    try:
        return [f"{type(left).__name__} == {type(right).__name__} が違う"] + _summarise(left, right)
    except Exception:  # 要素どうしの比べ方が特殊なもの（numpy の配列など）は pytest に任せる
        return None
