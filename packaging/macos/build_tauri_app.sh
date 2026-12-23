#!/bin/sh
# Tauri の画面（desktop/）の配布物を macOS で作る。0.8.0（PyInstaller）と同じ形にする：
#   - PaintMaskAnimator.app（Apple Silicon。.pman の関連付けは desktop/Info.plist）
#   - Quick Look のサムネイル拡張を入れ、アドホック署名（公証なし。0.8.0 と同じ）
#   - PaintMaskAnimator-<版>-macOS.dmg（dmgbuild。窓の配置と「開けないときは.txt」は
#     dmg_settings.py。アプリの更新はこの名前の .dmg を探す）
#
# リポジトリの一番上で：
#   packaging/macos/build_tauri_app.sh
# 必要なもの：Rust、Node（npx で tauri-cli を使う）、Xcode のコマンドラインツール、
# dmgbuild（pip install dmgbuild）。CARGO_TARGET_DIR を決めていればそこに組む。
#
# PMAN_CLIP_VECTOR に .clip のセルを描く部品（pman-clip-vector）の実装のフォルダーを渡すと、
# 公開のソースの窓口（crates/pman-clip-vector。何も描かない）の代わりにそれを入れて組む。
# そのときは第三者のライセンス表記もその依存で作り直し、組み終えたら desktop/Cargo.lock と
# desktop/THIRD_PARTY_LICENSES.md を元に戻す。
set -eu

# .github/workflows/release.yml の tauri-windows と同じ版にする。
TAURI_CLI_VERSION=${TAURI_CLI_VERSION:-2.12.6}

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' desktop/Cargo.toml | head -n 1)
[ -n "$version" ] || { echo "desktop/Cargo.toml に version が無い" >&2; exit 1; }

# 第三者のライセンス表記（desktop/THIRD_PARTY_LICENSES.md。tauri.conf.json の resources で
# Contents/Resources に入る）が依存の今と合っているか。古ければ作り直してから組む。
if [ -n "${PMAN_CLIP_VECTOR:-}" ]; then
  clip_vector=$(cd "$PMAN_CLIP_VECTOR" && pwd)
  [ -f "$clip_vector/Cargo.toml" ] || { echo "$clip_vector に Cargo.toml が無い" >&2; exit 1; }
  saved=$(mktemp -d)
  cp desktop/Cargo.lock desktop/THIRD_PARTY_LICENSES.md "$saved/"
  trap 'cp "$saved/Cargo.lock" "$saved/THIRD_PARTY_LICENSES.md" desktop/; rm -rf "$saved"' EXIT
  python3 scripts/generate_third_party_licenses.py --clip-vector "$clip_vector"
  # 非公開の部品の関数名と組んだ場所のパスを、配布物に残さない。
  export CARGO_PROFILE_RELEASE_STRIP=symbols
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$(dirname "$clip_vector")=clip-vector"
  (cd desktop && npx --yes "@tauri-apps/cli@$TAURI_CLI_VERSION" build --bundles app -- \
    --config "patch.crates-io.pman-clip-vector.path=\"$clip_vector\"")
else
  python3 scripts/generate_third_party_licenses.py --check
  (cd desktop && npx --yes "@tauri-apps/cli@$TAURI_CLI_VERSION" build --bundles app)
fi

target_dir=${CARGO_TARGET_DIR:-desktop/target}
app="$target_dir/release/bundle/macos/PaintMaskAnimator.app"
[ -d "$app" ] || { echo "$app ができていない" >&2; exit 1; }

# 0.8.0 と同じ拡張（中で外側の .app もアドホックで署名し直す）。
python3 packaging/macos/build_thumbnail_extension.py "$app" "$version"

dmg="PaintMaskAnimator-$version-macOS.dmg"
rm -f "$dmg"
dmgbuild -s packaging/macos/dmg_settings.py -D app="$app" "PaintMaskAnimator" "$dmg"
echo "built $app"
echo "built $dmg"
