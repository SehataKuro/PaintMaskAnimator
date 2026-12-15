// アクションのパネル（Qt 版の actionpanel.py）。
//
// Qt 版は actions フォルダーの Python のスクリプトがボタンを足す。0.9.0 は Python を
// 配布しないので、組み込みの「同一画像から色置換」だけを並べ（MainLineRepaint は主線
// プレーン・彩色プレーンに置き換えたので外した）、
// 押したら Rust の窓口（tools.rs の action_run、HOOK）を呼ぶ。
import { el } from "./tools.js";
import { notify } from "./tool_properties.js";
import { message } from "./dialogs.js";
import { tr } from "./i18n.js";

const { invoke } = window.__TAURI__.core;

const BUILTIN = [
  ["same_image_replacement", "同一画像から色置換", "同じタイムライン位置にある上のレイヤーと画素配置を比較し、一致した色対応をそのまま実画像へ適用します。"],
];

export function createActionsPanel() {
  const panel = el("div", { class: "panel pma-actions" });
  for (const [id, label, tip] of BUILTIN) {
    panel.appendChild(el("button", {
      type: "button",
      class: "pma-button",
      text: tr(label),
      tip: tr(tip),
      onclick: () => runBuiltinAction(id),
    }));
  }
  return panel;
}

/// 確かめの窓を出してから Rust の action_run を呼ぶ（Qt の各アクションの最初の QMessageBox）。
/// 知らせはステータスバー、断りは窓で出す（Qt と同じ）。
export async function runBuiltinAction(id) {
  if (id === "same_image_replacement") {
    // Qt の組み込みのアクション：断りは窓（「同一画像を置換色に登録」）、そのあと必ず
    // 「同一画像から色置換を実行しました」をステータスバーへ出す。
    try {
      await invoke("action_run", { id });
    } catch (e) {
      await message(tr("同一画像を置換色に登録"), tr(String(e)));
    }
    notify(tr("同一画像から色置換を実行しました"));
    return;
  }
  try {
    const status = await invoke("action_run", { id });
    if (status) notify(tr(status));
  } catch (e) {
    notify(String(e));
  }
}
