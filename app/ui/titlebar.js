// 【アプリの外枠】窓の題名の帯（Windows）。メニューバーを題名の帯に並べ、窓の枠と同じ帯にする。
//
// macOS は OS のメニューバー（画面の一番上）と OS の題名の帯をそのまま使う。Windows の OS の
// メニューは題名の帯の下に別の帯として付くので、Rust（main.rs）は窓の枠を外し、ここで
// 題名の帯・メニュー・最小化／最大化／閉じるを描く。
//
// メニューの中身は Rust（menu.rs）が組む（OS のメニューと同じ並び・言葉・キー）。
// `menu-model` の事件で組み直しが届く。選んだ項目は `menu_select` で Rust へ返し、OS の
// メニューを選んだときと同じ `menu-action` の事件になる。

import { tr } from "./i18n.js";
import { displayKey } from "./shortcuts.js";

const IS_MAC = /Mac/.test(navigator.platform);

/// 画面が題名の帯を描くか（Windows）。
export const OWN_TITLEBAR = !IS_MAC;

const SVG = (body) =>
  `<svg viewBox="0 0 10 10" width="10" height="10" fill="none" stroke="currentColor" stroke-width="1">${body}</svg>`;
const GLYPH = {
  minimize: SVG('<path d="M0 5.5h10"/>'),
  maximize: SVG('<rect x="0.5" y="0.5" width="9" height="9"/>'),
  restore: SVG('<rect x="0.5" y="2.5" width="7" height="7"/><path d="M2.5 2.5V0.5h7v7h-2"/>'),
  close: SVG('<path d="M0 0l10 10M10 0L0 10"/>'),
};

let titleNode = null;

/// 題名の帯の文字（shell.js の refreshTitle が呼ぶ）。
export function setTitleText(text) {
  if (titleNode) titleNode.textContent = text;
}

/// 題名の帯を body の先頭に作る。Windows 以外では何もしない。
export function installTitlebar({ invoke, listen }) {
  if (!OWN_TITLEBAR) return;
  const appWindow = window.__TAURI__.window.getCurrentWindow();
  document.documentElement.classList.add("own-titlebar");

  const bar = document.createElement("header");
  bar.id = "titlebar";
  const icon = document.createElement("img");
  icon.className = "tb-icon";
  icon.src = "app-icon.png";
  icon.alt = "";
  icon.draggable = false;
  const menubar = document.createElement("nav");
  menubar.className = "tb-menubar";
  titleNode = document.createElement("div");
  titleNode.className = "tb-title";
  // 何も無いところは窓を動かす取っ手（ダブルクリックで最大化）。
  for (const node of [bar, titleNode]) node.setAttribute("data-tauri-drag-region", "");
  titleNode.textContent = document.title;
  const buttons = document.createElement("div");
  buttons.className = "tb-buttons";
  const windowButton = (name, title, onclick) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = `tb-button tb-${name}`;
    b.title = title;
    b.tabIndex = -1;
    b.innerHTML = GLYPH[name];
    b.addEventListener("click", onclick);
    buttons.append(b);
    return b;
  };
  windowButton("minimize", tr("最小化"), () => appWindow.minimize());
  const maximize = windowButton("maximize", tr("最大化"), () => appWindow.toggleMaximize());
  // 閉じるは主の窓の CloseRequested を通る（未保存の確かめ。shell.js）。
  windowButton("close", tr("閉じる"), () => appWindow.close());
  bar.append(icon, menubar, titleNode, buttons);
  document.body.prepend(bar);

  const syncMaximized = async () => {
    const on = await appWindow.isMaximized().catch(() => false);
    maximize.innerHTML = on ? GLYPH.restore : GLYPH.maximize;
    maximize.title = on ? tr("元のサイズに戻す") : tr("最大化");
    document.documentElement.classList.toggle("maximized", on);
  };
  appWindow.onResized(syncMaximized);
  syncMaximized();

  // ---- メニュー ----
  let model = [];
  let open = null; // { index, element }

  const closeMenu = () => {
    open?.element.remove();
    menubar.querySelectorAll(".tb-menu-title.open").forEach((n) => n.classList.remove("open"));
    open = null;
  };

  const choose = (id) => {
    closeMenu();
    invoke("menu_select", { id }).catch(() => {});
  };

  /// 小メニュー（items）を left, top に出す。parent は下の階層を開いた行。
  const buildList = (items, left, top) => {
    const list = document.createElement("div");
    list.className = "tb-dropdown";
    for (const node of items) {
      if (node.kind === "separator") {
        list.append(Object.assign(document.createElement("div"), { className: "tb-sep" }));
        continue;
      }
      const row = document.createElement("div");
      const sub = node.kind === "submenu";
      const enabled = sub || node.enabled;
      row.className = `tb-item${enabled ? "" : " disabled"}${sub ? " sub" : ""}`;
      const mark = document.createElement("span");
      mark.className = "tb-check";
      mark.textContent = node.checked ? "✓" : "";
      const label = document.createElement("span");
      label.className = "tb-label";
      label.textContent = node.label;
      const key = document.createElement("span");
      key.className = "tb-key";
      key.textContent = sub ? "›" : displayKey(node.key ?? "");
      row.append(mark, label, key);
      if (sub) {
        row.addEventListener("pointerenter", () => {
          list.querySelectorAll(":scope > .tb-dropdown").forEach((m) => m.remove());
          const r = row.getBoundingClientRect();
          const child = buildList(node.items, r.right - 2, r.top - 4);
          child.classList.add("tb-submenu");
          list.append(child);
          fit(child);
        });
      } else {
        row.addEventListener("pointerenter", () => {
          list.querySelectorAll(":scope > .tb-dropdown").forEach((m) => m.remove());
        });
        if (enabled) row.addEventListener("click", () => choose(node.id));
      }
      list.append(row);
    }
    list.style.left = `${left}px`;
    list.style.top = `${top}px`;
    return list;
  };

  const fit = (list) => {
    const r = list.getBoundingClientRect();
    if (r.right > window.innerWidth) list.style.left = `${Math.max(0, window.innerWidth - r.width - 2)}px`;
    if (r.bottom > window.innerHeight) list.style.top = `${Math.max(0, window.innerHeight - r.height - 2)}px`;
  };

  const openAt = (index) => {
    closeMenu();
    const title = menubar.children[index];
    const node = model[index];
    if (!title || !node) return;
    title.classList.add("open");
    const r = title.getBoundingClientRect();
    const list = buildList(node.items, r.left, r.bottom);
    document.body.append(list);
    fit(list);
    open = { index, element: list };
  };

  const render = () => {
    const wasOpen = open?.index;
    closeMenu();
    menubar.replaceChildren();
    model.forEach((node, index) => {
      const title = document.createElement("button");
      title.type = "button";
      title.className = "tb-menu-title";
      title.tabIndex = -1;
      title.textContent = node.label;
      title.addEventListener("pointerdown", (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        if (open?.index === index) closeMenu();
        else openAt(index);
      });
      // 一つ開いているあいだは、隣の題名に乗るだけで切り替える（OS のメニューと同じ）。
      title.addEventListener("pointerenter", () => {
        if (open && open.index !== index) openAt(index);
      });
      menubar.append(title);
    });
    if (wasOpen != null) openAt(wasOpen);
  };

  // メニューの外を押したら閉じる。Esc でも閉じる。
  window.addEventListener("pointerdown", (e) => {
    if (open && !open.element.contains(e.target) && !menubar.contains(e.target)) closeMenu();
  }, true);
  window.addEventListener("keydown", (e) => {
    if (open && e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeMenu();
    }
  }, true);
  window.addEventListener("blur", closeMenu);

  invoke("menu_model").then((m) => {
    model = m;
    render();
  }).catch(() => {});
  listen("menu-model", ({ payload }) => {
    model = payload;
    render();
  });
}
