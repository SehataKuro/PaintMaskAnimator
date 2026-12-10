<p align="center">
  <img src="docs/assets/logo.png" alt="PaintMaskAnimator (PMA)" width="180">
</p>

# PaintMaskAnimator

[English](README.en.md) | 日本語

**[公式サイト](https://sehatakuro.github.io/PaintMaskAnimator/)** — ダウンロード・更新履歴・過去のバージョン・ヘルプ

[![CI](https://github.com/SehataKuro/PaintMaskAnimator/actions/workflows/ci.yml/badge.svg)](https://github.com/SehataKuro/PaintMaskAnimator/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v0.9.0-blue)](https://github.com/SehataKuro/PaintMaskAnimator/releases)
[![Rust](https://img.shields.io/badge/Rust-1.92-000000?logo=rust&logoColor=white)](rust-toolchain.toml)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app/)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS-lightgrey)](https://github.com/SehataKuro/PaintMaskAnimator/releases)
[![Coverage](https://img.shields.io/badge/coverage-report-brightgreen)](https://sehatakuro.github.io/PaintMaskAnimator/coverage/)
[![License](https://img.shields.io/badge/license-Apache--2.0-green)](LICENSE)

アニメーションの仕上げ（彩色）のためのペイント / マスクアニメーションツールです。
略称は **PMAn**（ピーマン）。

## ダウンロード

[**Releases**](https://github.com/SehataKuro/PaintMaskAnimator/releases) から最新版を
ダウンロードしてください。

| OS | ファイル | 対応 |
| --- | --- | --- |
| Windows | `PaintMaskAnimator-Setup-<版>.exe` | 64 ビット版 Windows |
| macOS | `PaintMaskAnimator-<版>-macOS.dmg` | Apple Silicon（M1 以降）。Intel Mac は非対応 |

インストール後は、アプリ内の更新確認から新しい版を取得できます。
0.6.4 以前の版は更新の確認先が旧配布サイトのため、アプリ内の更新が届きません。
その版を使っている場合は、一度だけ Releases から入れ直してください。

## 主な機能

- フレームとレイヤーによるペイント・マスクアニメーションの編集、タイムライン、
  オニオンスキン、トゥイーン
- 使用色パネル：色を親子付け・タグ・フォルダーで整理し、置換・統合・減色ができる
- カラーチャート（`.pmag`）で色の親子関係を管理し、現在の画像へ適用
- 読み込み：画像・連番、CLIP STUDIO のアニメーション（`.clip`）、
  タイムシート（XDTS / TDTS）、タイムリマップの貼り付け
- 書き出し：PNG / TGA 連番＋CSV、PSD、MP4、XDTS、カットフォルダー
  （セル画像とタイムシートをまとめて書き出し）。MP4 には別に入れた ffmpeg を使います
  （アプリの隣か PATH にあるもの）
- 自動保存とクラッシュからの復元、パネル配置のカスタマイズ、ライト / ダークテーマ
- 表示言語：日本語・英語（**編集 › 環境設定… › 一般**。macOS ではアプリ名のメニュー。既定は OS の言語）

プロジェクトファイル（`.pman`）の形式は [`FORMAT.md`](FORMAT.md) にまとめています。

塗り済みの絵に元の線画を追加するには、**自動塗り › 線画カットフォルダーを初期状態として読み込む…**
を選びます。`A/A0001.png` のようなPNG／TGAをレイヤー名とセル番号で対応付けるため、
タイムシートは不要です。今の絵とタイムラインは維持し、一致しないセルは変更しません。
線画は現在のセルと同じ画像サイズが必要です。1回のUndoで戻せ、プロジェクトに保存できます。

クリスタのファイルから追加する場合は、**自動塗り › CLIPの線画を初期状態として読み込む…**
を選びます。`.clip`内のアニメーションフォルダー名とセル番号で対応付け、未配置セルの
初期状態も読み込みます。現在の絵とタイムラインは維持します。

## 0.8.x から移るとき

0.9.0 から、画面は Qt（Python）から [Tauri](https://tauri.app/)（Rust と HTML / JavaScript）に
変わりました。配布物に Python は入っていません。

- 設定（ショートカット・ワークスペース・筆圧など）は、初めての起動で 0.8.x のものを写します。
- `.pman` はそのまま開けます。
- PSD の読み込みと Python アクション（下記）は、0.9.0 にはありません。

## ソースから実行する

アプリを動かすのに Python は要りません。[rustup](https://rustup.rs/) で Rust を入れてください。
版は [`rust-toolchain.toml`](rust-toolchain.toml) で決めてあり、rustup が自動でその版を使います。
macOS では Xcode のコマンドラインツール、Windows では Visual Studio の C++ ビルドツールも要ります。

```bash
cd desktop
cargo run --release                 # 作品を開くときは cargo run --release -- 作品.pman
```

画面の作りと、配布物の作り方は [`desktop/README.md`](desktop/README.md) にまとめています。
CLIP の読み込みで扱える範囲は [CLIP読み込み](docs/clip-import.md) を参照してください。

自動塗りの処理と速度の計測方法は、[自動塗りの処理と計測](docs/auto-paint-performance.md)を
参照してください。GPU 支援は 0.8.x の Qt 版だけにあり、0.9.0 にはありません。

## Python アクション

0.8.x まで（Qt 版）の仕組みです。0.9.0 からは Python を配布しないので使えず、
アクションパネルには組み込みの 2 つだけが並びます。

0.8.x では、アクションパネルに Python スクリプトでボタンを足せました。書き方は
[`docs/actions.md`](docs/actions.md) と
[`legacy/qt/examples/actions/hello_status.py`](legacy/qt/examples/actions/hello_status.py) に残してあります。

## 開発に参加する

開発環境の準備、提出前のチェック、翻訳、リリース手順は
[`CONTRIBUTING.md`](CONTRIBUTING.md) にまとめています。

テストカバレッジは [**カバレッジレポート**](https://sehatakuro.github.io/PaintMaskAnimator/coverage/) で行ごとに確認できます。
[**機能検証マップ**](https://sehatakuro.github.io/PaintMaskAnimator/feature-map/) もあわせて公開しています。
どちらも `main` への push 時に CI が更新するので、プルリクエストの内容は
まだ反映されていません。その場合は Actions のラン画面のサマリに出る数値か、
`feature-map-<sha>` アーティファクトを参照してください。
ほかの入口は [公式サイトの開発者向けページ](https://sehatakuro.github.io/PaintMaskAnimator/develop.html) にまとめています。

| フォルダー | 中身 |
| --- | --- |
| [`desktop/`](desktop/) | 0.9.0 からのアプリ（Tauri）。`src/` が Rust、`ui/` が画面の HTML / JavaScript |
| [`crates/`](crates/) | Rust のクレート。計算とデータの `pma-core`、ファイルの読み書きの `pma-io`、CLIP 読み込みの `pma-clip-import`、それらを Python から呼ぶ入口の `pma-native` |
| [`legacy/qt/`](legacy/qt/) | 0.8.x までの Qt（PySide6）版とそのテスト。0.9.0 の振る舞いを比べる基準として残している |
| [`fixtures/`](fixtures/) | Rust と Python のテストが共に使う作品ファイル |
| [`packaging/`](packaging/) | インストーラーと dmg を作るための設定 |
| [`site/`](site/)・[`site-feature-map/`](site-feature-map/) | 公式サイトと、機能検証マップ |

Rust を変えたら、`desktop/` か `crates/` で次を通してください。CI と同じ内容です（`crates/` では clippy と test に `--workspace --all-features` を付けます）。

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

提出前のまとめてのチェック（`scripts/preflight.py`）は、Qt 版との比べ合わせのテストも回すので、
Python の開発環境が要ります。準備のしかたは [`CONTRIBUTING.md`](CONTRIBUTING.md) にあります。

### 構造グラフを更新する

公式サイトの [**構造グラフ**](https://sehatakuro.github.io/PaintMaskAnimator/understand/) は、
[Understand-Anything](https://github.com/Egonex-AI/Understand-Anything) で作った `.ua/` を
表示しています。グラフは CI では作らず、構造が変わったときに手元の Claude Code で
作り直してコミットします。

1. リポジトリの `main` で Claude Code を起動し、次を実行します。言語（日本語）は
   `.ua/config.json` に保存済みなので、指定は不要です。前回からの差分だけを解析します。

   ```
   /understand
   ```

2. `.ua/` をコミットして `main` に push します。作業用のファイルは `.gitignore` で
   除いてあります。push すると公式サイトのグラフも置き換わります。

   ```bash
   git add .ua
   git commit -m "chore(understand): 構造グラフを更新"
   git push
   ```

初めての環境での準備、全部作り直すとき、プラグインを更新したときの手順は
[`docs/knowledge-graph.md`](docs/knowledge-graph.md) を参照してください。

## プロジェクトの由来

PaintMaskAnimator は、[小嶋慶祐](https://x.com/kkeisuke220)が v0.5 まで単独で
開発しました。v0.5 以降は、小嶋慶祐と上甲愛士の 2 名で共同開発しています。

当初から一貫している狙いは次のとおりです。

- アニメーション仕上げソフトの新しい選択肢
- 動画作業にも対応できる描画能力
- CLIP STUDIO PAINT のような操作感を持つタイムライン

## ライセンス

[Apache License 2.0](LICENSE) のもとで配布しています。帰属表示は
[`NOTICE`](NOTICE) を参照してください。

- 商用・非商用を問わず、利用・改変・再配布ができます。改変版をクローズドソースの
  製品として配布することもできます。求められるのは、ライセンス表記と `NOTICE` の
  保持、変更点の明示です（第4条）。
- 本ソフトウェアで作った作品（画像・アニメーション・プロジェクトファイル）は
  あなたのものです。ライセンスは作品には及びません。
- 商標の使用は許諾していません（第6条）。「PaintMaskAnimator」と「PMAn」は、
  派生物の名称には使わないでください。
- 0.9.0 からの配布物に入っている第三者の部品（Rust のクレート、dockview など）のライセンスは
  [`desktop/THIRD_PARTY_LICENSES.md`](desktop/THIRD_PARTY_LICENSES.md) にまとめています（配布物にも
  入っています）。一部のクレートは MPL-2.0 です。0.8.x まで（PySide6 などを同梱）の表記は
  [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md) にあります。
- 貢献は Apache License 2.0 の条件で提供されたものとみなします（第5条）。
  CLA は不要です。
