// 言葉の切り替え（Qt 版の i18n.tr）。原文は日本語で、表（Rust の i18n.rs が
// paintmaskanimator_en.ts から作った en.json と、Tauri の版で足した en_extra.json を合わせた
// もの）に訳があれば訳を使う。
//
// 言語は起動のときに決まる（環境設定で変えると次の起動から。Qt と同じ）。この file は読み
// 込まれるときに表を取ってくる（top-level await）。これを import するどの file も表が
// 揃ってから動くので、file の頭で tr() を呼んでもよい。

let table = {};
let language = "ja";

/// 表を入れる。catalogue は「日本語 → 訳」の JSON 文字列。
export function setCatalogue(lang, catalogue) {
  language = lang;
  try {
    table = typeof catalogue === "string" ? JSON.parse(catalogue || "{}") : catalogue || {};
  } catch {
    table = {};
  }
  document.documentElement.lang = lang;
}

try {
  const invoke = window.__TAURI__?.core?.invoke;
  if (invoke) {
    const info = await invoke("i18n_init", { languages: [...(navigator.languages ?? [navigator.language])] });
    setCatalogue(info.language, info.catalogue);
  }
} catch {
  // 読めなければ日本語のまま。
}

export function currentLanguage() {
  return language;
}

/// 訳す。{name} の形の差し込みは values で埋める（Qt の tr(...).format(...)）。
export function tr(text, values) {
  let out = table[text] ?? text;
  if (values) {
    for (const [key, value] of Object.entries(values)) out = out.split(`{${key}}`).join(String(value));
  }
  return out;
}

/// data-i18n の付いた要素の文字と、data-i18n-title の付いた要素の説明を訳す。
export function translateTree(root = document) {
  for (const node of root.querySelectorAll("[data-i18n]")) node.textContent = tr(node.dataset.i18n);
  for (const node of root.querySelectorAll("[data-i18n-title]")) node.title = tr(node.dataset.i18nTitle);
}
