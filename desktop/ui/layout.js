// パネルの配置（dockview）。今の Qt 版と同じ並びを既定にする
// （paintmaskanimator/main_window_ui_build.py の addDockWidget の順）。
//
// パネルは OS の別の窓にも出せる（dockview の popout）。別の窓は Rust の on_new_window で、
// 同じ設定の WebView の窓として開く。キャンバスは WebGL の文脈を持つので、別の窓には出さない。
//
// 組の見出し（Qt の main_window_docking）：
// - 左のハンバーガー：パネルごとの項目・フロート表示・パネルを閉じる
// - 別の窓は枠を付けない（Rust）。見出しの何も無いところが題名の帯で、ドラッグで窓が動く。
//   主の窓の上で放すと、その場所へ戻る（Qt の浮いたパネルを戻すのと同じ）。右に ×。

import { tr } from "./i18n.js";
import { setIcon } from "./icons.js";
import { showMenu } from "./color_state.js";
import { nextPopoutLabel } from "./popout.js";

const DV = window["dockview-core"];
const { invoke } = window.__TAURI__.core;
const TauriWindow = window.__TAURI__.window;
const PhysicalPosition = window.__TAURI__.dpi?.PhysicalPosition ?? TauriWindow.PhysicalPosition;

/// 既定のパネル。[id, 題名]。中身は app.js が `panels` で渡す。
export const PANELS = [
  ["canvas", "キャンバス"],
  ["tools", "ツール"],
  ["tool-properties", "ツールプロパティ"],
  ["actions", "アクション"],
  ["color-wheel", "カラーサークル"],
  ["color-sliders", "カラースライダー"],
  ["used-colors", "使用色"],
  ["history", "ヒストリー"],
  ["subview", "サブビュー"],
  ["timeline", "タイムライン"],
  // 紙のタイムシート（timesheet_paper.js）。既定の配置には入れない（パネルのメニューで出す）。
  ["timesheet-paper", "タイムシート"],
];

/// 題名は今の言語で出す（保存した配置の中の題名は使わない）。
const title = (id) => tr(PANELS.find(([p]) => p === id)?.[1] ?? id);

function retitle() {
  for (const [id] of PANELS) api.getPanel(id)?.api.setTitle(title(id));
}

// ---- ハンバーガー（Qt の _attach_area_hamburger・_rebuild_dock_menu） ----

/// パネルごとの項目（Qt の _dock_menu_builders）。id → () => showMenu の項目の並び。
const panelMenus = new Map();
export function registerPanelMenu(id, items) {
  panelMenus.set(id, items);
}

function hamburger(group) {
  const holder = document.createElement("div");
  holder.className = "dock-action dock-hamburger";
  const button = document.createElement("button");
  button.type = "button";
  button.tabIndex = -1;
  button.title = tr("パネルのメニュー");
  setIcon(button, "menu");
  holder.appendChild(button);
  button.addEventListener("pointerdown", (e) => e.stopPropagation());
  button.addEventListener("click", (e) => {
    const panel = group.activePanel;
    if (!panel) return;
    const own = panelMenus.get(panel.id)?.() ?? [];
    const popped = group.api.location.type === "popout";
    const canvas = panel.id === "canvas";
    const items = [
      ...own,
      ...(own.length ? ["-"] : []),
      { label: tr("フロート表示"), disabled: popped || canvas, action: () => {
        // 別の窓は、パネルが今ある場所の近くに出す（onDidAddPopoutGroup で置く）。
        popoutFrom = group.element.getBoundingClientRect();
        api.addPopoutGroup(panel);
      } },
      { label: tr("パネルを閉じる"), disabled: canvas, action: () => togglePanel(panel.id, false) },
    ];
    const r = button.getBoundingClientRect();
    showMenu(items, r.left, r.bottom, button.ownerDocument);
    e.stopPropagation();
  });
  return { element: holder, init: () => {}, dispose: () => {} };
}

/// 別の窓の右の ×（Qt の floatingCloseButton：今のパネルを閉じる）。主の窓では出さない。
function closeAction(group) {
  const holder = document.createElement("div");
  holder.className = "dock-action dock-close";
  const button = document.createElement("button");
  button.type = "button";
  button.tabIndex = -1;
  button.title = tr("パネルを閉じる");
  setIcon(button, "close");
  holder.appendChild(button);
  button.addEventListener("pointerdown", (e) => e.stopPropagation());
  button.addEventListener("click", () => {
    const panel = group.activePanel;
    if (panel) togglePanel(panel.id, false);
  });
  const refresh = () => {
    holder.style.display = group.api.location.type === "popout" ? "" : "none";
  };
  return {
    element: holder,
    init: () => {
      refresh();
      group.api.onDidLocationChange?.(refresh);
    },
    dispose: () => {},
  };
}

let api = null;
const popoutLabels = new Map();
// 「フロート表示」を選んだパネルの、主の窓の中での場所（CSS の px）。
let popoutFrom = null;

const POPOUT_WIDTH = 360;
const POPOUT_HEIGHT = 420;
// 元の場所から少しずらして、元のパネルの見出しと重ならないようにする。
const POPOUT_OFFSET = 24;

/// 別の窓を、パネルが元あった場所の近くへ置く。画面からはみ出すなら画面の中へ寄せる。
/// dockview は window.screenX などから場所を決めるが、WebView ではその値が当てにならず、
/// 窓が画面の外に出ていた。
async function placePopout(label, from) {
  try {
    const win = await TauriWindow.Window.getByLabel(label);
    if (!win) return;
    const main = TauriWindow.getCurrentWindow();
    const [origin, scale, monitor] = await Promise.all([
      main.innerPosition(), main.scaleFactor(), TauriWindow.currentMonitor(),
    ]);
    const rect = from ?? { left: 0, top: 0 };
    let x = origin.x + (rect.left + POPOUT_OFFSET) * scale;
    let y = origin.y + (rect.top + POPOUT_OFFSET) * scale;
    if (monitor) {
      const area = monitor.workArea ?? { position: monitor.position, size: monitor.size };
      const w = POPOUT_WIDTH * scale;
      const h = POPOUT_HEIGHT * scale;
      x = Math.min(Math.max(x, area.position.x), area.position.x + area.size.width - w);
      y = Math.min(Math.max(y, area.position.y), area.position.y + area.size.height - h);
    }
    await win.setPosition(new PhysicalPosition(Math.round(x), Math.round(y)));
  } catch (e) {
    console.warn("placePopout", e);
  }
}

/// 配置を作る。panels は id → 中身の要素を作る関数。
export function createLayout(host, panels) {
  blockBrowserMenu(document);
  api = DV.createDockview(host, {
    theme: DV.themeDark,
    popoutUrl: "/popout.html",
    // OS のドラッグ＆ドロップを使わない。使うと、タブを窓の外で放したとき、dockview が
    // 持たせた空の文字を Finder がファイルにして、デスクトップに残していた。
    dndStrategy: "pointer",
    createPrefixHeaderActionComponent: hamburger,
    createRightHeaderActionComponent: closeAction,
    createComponent: (options) => {
      // 【アプリの外枠】パネルを閉じて出し直すとき・配置を戻すときも同じ中身を使う。
      let element = made.get(options.name);
      if (!element) {
        const make = panels[options.name];
        element = make ? make() : placeholder(options.name);
        made.set(options.name, element);
      }
      return { element, init: () => {} };
    },
  });
  // 別の窓の label は、Rust が開いた順に popout-1, popout-2, … と付ける（dockview が開く順と同じ。
  // 別の窓に出すダイアログと数を共有する：popout.js）。
  api.onDidAddPopoutGroup((e) => {
    const label = nextPopoutLabel();
    popoutLabels.set(e.group, label);
    syncPopoutTheme(e.group);
    const names = e.group.panels.map((p) => p.title).join("・");
    const from = popoutFrom;
    popoutFrom = null;
    invoke("shape_window", { label, width: POPOUT_WIDTH, height: POPOUT_HEIGHT, title: `${names} — PaintMaskAnimator` })
      .then(() => placePopout(label, from))
      .catch(() => {});
  });
  api.onDidRemovePopoutGroup((e) => {
    const label = popoutLabels.get(e.group);
    popoutLabels.delete(e.group);
    // dockview は window.close() で別の窓を閉じるが、Tauri が開いた窓はそれでは閉じず、
    // 枠だけが残っていた。Rust から閉じる（もう閉じていればエラーになるので無視する）。
    if (label) invoke("close_window", { label }).catch(() => {});
  });

  addDefaults();
  enableToolsSnap();
  enableTabPopout();
  return api;
}

// ---- 別の窓を見出しで動かす・主の窓へ戻す ----

/// 主の窓の中で、画面の点（物理 px）の下にある組と、落とす向き。
function dropTarget(physX, physY, main) {
  const x = (physX - main.x) / main.scale;
  const y = (physY - main.y) / main.scale;
  if (x < 0 || y < 0 || x > main.width / main.scale || y > main.height / main.scale) return null;
  for (const group of api.groups) {
    if (group.api.location.type !== "grid") continue;
    const r = group.element.getBoundingClientRect();
    if (x < r.left || x > r.right || y < r.top || y > r.bottom) continue;
    const fx = (x - r.left) / r.width;
    const fy = (y - r.top) / r.height;
    // 端の 1/4 は横・上下へ分ける。真ん中はタブとして重ねる。
    const edges = [["left", fx], ["right", 1 - fx], ["top", fy], ["bottom", 1 - fy]].filter(([, d]) => d < 0.25);
    const position = edges.length ? edges.sort((a, b) => a[1] - b[1])[0][0] : "center";
    return { group, position, rect: r };
  }
  return null;
}

let preview = null;
function showDropPreview(target) {
  if (!target) {
    preview?.remove();
    preview = null;
    return;
  }
  if (!preview) {
    preview = document.createElement("div");
    preview.className = "dock-drop-preview";
    document.body.append(preview);
  }
  const { rect: r, position } = target;
  const box = { left: r.left, top: r.top, width: r.width, height: r.height };
  if (position === "left" || position === "right") box.width = r.width / 2;
  if (position === "right") box.left = r.left + r.width / 2;
  if (position === "top" || position === "bottom") box.height = r.height / 2;
  if (position === "bottom") box.top = r.top + r.height / 2;
  Object.assign(preview.style, {
    left: `${box.left}px`, top: `${box.top}px`, width: `${box.width}px`, height: `${box.height}px`,
  });
}

/// 別の窓の見出しをドラッグして窓を動かす。
/// - パネルの名前のタブ：窓ごと動かし、主の窓の上で放すとそのパネルを戻す（ドッキング）。
///   動かさずに放したら、そのタブを選ぶだけ。
/// - 見出しの何も無いところ：窓を動かすだけ（主の窓の上で放しても戻さない）。
function enablePopoutDrag(group, doc) {
  if (doc.pmaDrag) return;
  doc.pmaDrag = true;
  // dockview も同じところでタブ・組のドラッグを始める。別の窓では主の窓の中の位置として
  // 扱われて配置が崩れるので、ここで先に受けて dockview へは渡さない。
  doc.addEventListener("dragstart", (e) => {
    if (e.target.closest?.(".dv-void-container, .dv-tab")) e.preventDefault();
  }, true);
  doc.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const tab = e.target.closest?.(".dv-tab");
    const handle = tab ?? e.target.closest?.(".dv-void-container");
    if (!handle) return;
    // タブの × などのボタンは dockview に任せる。
    if (tab && e.target.closest?.(".dv-default-tab-action, button")) return;
    const label = popoutLabels.get(group);
    if (!label) return;
    const panel = tab ? panelOfTab(group, tab) : null;
    if (tab && !panel) return;
    e.preventDefault();
    e.stopPropagation();
    handle.setPointerCapture(e.pointerId);
    const start = { x: e.screenX, y: e.screenY, clientX: e.clientX, clientY: e.clientY };
    let info = null;
    let last = null;
    let frame = 0;
    let target = null;
    let moved = false;
    let finished = false;
    (async () => {
      const win = await TauriWindow.Window.getByLabel(label);
      const main = TauriWindow.getCurrentWindow();
      if (!win) return;
      const [scale, pos, mainPos, mainSize, mainScale] = await Promise.all([
        win.scaleFactor(), win.outerPosition(), main.innerPosition(), main.innerSize(), main.scaleFactor(),
      ]);
      info = { win, scale, pos, main: { x: mainPos.x, y: mainPos.y, width: mainSize.width, height: mainSize.height, scale: mainScale } };
      if (last && !finished) apply();
    })();
    const apply = () => {
      frame = 0;
      if (!info || !last) return;
      const dx = (last.screenX - start.x) * info.scale;
      const dy = (last.screenY - start.y) * info.scale;
      info.win.setPosition(new PhysicalPosition(Math.round(info.pos.x + dx), Math.round(info.pos.y + dy))).catch(() => {});
      if (!panel) return;
      // 指の下の画面の点：窓の左上（動かす前）＋押した点＋動かした分。
      const px = info.pos.x + start.clientX * info.scale + dx;
      const py = info.pos.y + start.clientY * info.scale + dy;
      target = dropTarget(px, py, info.main);
      showDropPreview(target);
    };
    const move = (ev) => {
      last = ev;
      if (Math.hypot(ev.screenX - start.x, ev.screenY - start.y) >= DRAG_THRESHOLD) moved = true;
      if (moved && !frame) frame = requestAnimationFrame(apply);
    };
    const up = () => {
      finished = true;
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      if (frame) cancelAnimationFrame(frame);
      showDropPreview(null);
      if (panel && !moved) {
        panel.api.setActive();
        return;
      }
      if (panel && target) {
        // dockview がパネルを移し、空になった組を消す（窓は onDidRemovePopoutGroup で閉じる）。
        panel.api.moveTo({ group: target.group, position: target.position });
        target.group.api.setActive?.();
      }
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  }, true);
}

// これだけ動かしたらドラッグとみなす（CSS の px）。
const DRAG_THRESHOLD = 4;

/// タブの要素から、そのパネル（タブは組のパネルと同じ順に並ぶ）。
function panelOfTab(group, tab) {
  const tabs = [...tab.parentElement.querySelectorAll(":scope > .dv-tab")];
  return group.panels[tabs.indexOf(tab)] ?? null;
}

/// 主の窓のタブを窓の外までドラッグして放したら、そのパネルを別の窓に出す
/// （その場所の近くに置く）。キャンバスは出さない。
function enableTabPopout() {
  let drag = null;
  document.addEventListener("pointerdown", (e) => {
    drag = null;
    if (e.button !== 0) return;
    const tab = e.target.closest?.(".dv-tab");
    if (!tab || e.target.closest?.(".dv-default-tab-action, button")) return;
    const group = api.groups.find((g) => g.api.location.type === "grid" && g.element.contains(tab));
    const panel = group && panelOfTab(group, tab);
    if (!panel || panel.id === "canvas") return;
    drag = { panel, x: e.clientX, y: e.clientY };
  }, true);
  window.addEventListener("pointerup", (e) => {
    const d = drag;
    drag = null;
    if (!d) return;
    const outside = e.clientX < 0 || e.clientY < 0 || e.clientX > window.innerWidth || e.clientY > window.innerHeight;
    if (!outside) return;
    // 放した点にタブが来るよう、窓の左上を少し左上へずらす（placePopout が POPOUT_OFFSET を足す）。
    popoutFrom = { left: e.clientX - POPOUT_OFFSET - 40, top: e.clientY - POPOUT_OFFSET - 12 };
    api.addPopoutGroup(d.panel);
  }, true);
  window.addEventListener("pointercancel", () => (drag = null), true);
}

/// 既定の並び（パネルの id → 置く場所）。
const DEFAULT_POSITIONS = [
  ["canvas", undefined],
  ["tools", { referencePanel: "canvas", direction: "left" }],
  ["tool-properties", { referencePanel: "tools", direction: "right" }],
  ["actions", { referencePanel: "tool-properties", direction: "below" }],
  ["color-wheel", { referencePanel: "canvas", direction: "right" }],
  ["color-sliders", { referencePanel: "color-wheel", direction: "below" }],
  ["used-colors", { referencePanel: "color-sliders", direction: "below" }],
  ["history", { referencePanel: "used-colors", direction: "within" }],
  // 【Group C】サブビューは Qt 版と同じく右端の列（RightDockWidgetArea）。
  ["subview", { direction: "right" }],
  // タイムラインは Qt 版と同じく、窓の幅いっぱいに下へ置く。
  ["timeline", { direction: "below" }],
];

/// 既定の配置に無いパネルを出すときの場所。
const OPEN_POSITIONS = {
  "timesheet-paper": { referencePanel: "subview", direction: "within" },
};

const made = new Map();
const titleOf = title;

// パネルの組の一番細い幅。dockview の既定（100px）だと、ツールのパネルが 3 列より細くならない。
// ツールはアイコン 1 列（30px と余白）まで細くできる（Qt の width_for_columns(1)）。
// ツールのパネルの幅：パネルの内側の余白（左右 2px）＋ 1 列 30px × 列数 ＋ 1px（Qt の
// ToolSelectorPanel.width_for_columns と同じ考え）。
const TOOL_CELL = 30;
const TOOL_MARGIN = 2;
const toolsWidth = (columns) => TOOL_MARGIN * 2 + TOOL_CELL * Math.max(1, columns) + 1;

const MINIMUM_WIDTHS = { tools: toolsWidth(1) };

/// ツールの横の仕切りをドラッグして放したら、いちばん近い列数の幅へ吸い付かせる
/// （Qt の _snap_tool_selector_width：人が仕切りを動かしたときだけ。配置を戻すときや
/// 窓の大きさを変えたときは触らない）。
function enableToolsSnap() {
  let before = null;
  document.addEventListener("pointerdown", (e) => {
    if (!e.target.closest?.(".dv-sash")) return;
    const group = api.getPanel("tools")?.group;
    before = group?.api.location.type === "grid" ? group.api.width : null;
  }, true);
  window.addEventListener("pointerup", () => {
    if (before == null) return;
    const start = before;
    before = null;
    requestAnimationFrame(() => {
      if (api.getPanel("tools")?.group.api.width !== start) snapToolsWidth();
    });
  }, true);
}

/// ツールのパネルを、いちばん近い列数の幅にする。
function snapToolsWidth() {
  const group = api.getPanel("tools")?.group;
  if (!group || group.api.location.type !== "grid") return;
  const width = group.api.width;
  const columns = Math.max(1, Math.floor((width - TOOL_MARGIN * 2 - 1 + TOOL_CELL / 2) / TOOL_CELL));
  const target = toolsWidth(columns);
  if (target !== width) group.api.setSize({ width: target });
}

function addPanel(id, position) {
  const panel = api.addPanel({ id, component: id, title: titleOf(id), position, minimumWidth: MINIMUM_WIDTHS[id] });
  applyConstraints();
  return panel;
}

/// 保存した配置から戻したときも、細くできる幅を付け直す。
function applyConstraints() {
  for (const [id, minimumWidth] of Object.entries(MINIMUM_WIDTHS)) {
    api.getPanel(id)?.group.api.setConstraints({ minimumWidth });
  }
}

function addDefaults() {
  for (const [id, position] of DEFAULT_POSITIONS) addPanel(id, position);
  api.getPanel("used-colors").api.setActive();
  api.getPanel("canvas").api.setActive();
  sizeDefaults();
}

// ---- 【アプリの外枠】パネルの表示・配置（shell.js が使う） ----

/// [id, 題名, 表示中か] の並び（メニューの「パネル」）。
export function panelStates() {
  return PANELS.map(([id, name]) => [id, name, Boolean(api?.getPanel(id))]);
}

/// パネルを閉じる・出す（Qt の toggleViewAction）。出すときは既定の場所の近くに置く。
export function togglePanel(id, visible) {
  const panel = api.getPanel(id);
  const show = visible ?? !panel;
  if (!show && panel) {
    api.removePanel(panel);
  } else if (show && !panel) {
    const position = DEFAULT_POSITIONS.find(([p]) => p === id)?.[1] ?? OPEN_POSITIONS[id];
    const reference = position?.referencePanel;
    addPanel(id, !reference || api.getPanel(reference) ? position : { referencePanel: "canvas", direction: "right" });
  }
}

/// 起動したときと同じ配置に戻す（ワークスペース › 初期設定）。
export function resetLayout() {
  api.clear();
  addDefaults();
}

/// 今の配置（ワークスペースに保存する）。
export function saveLayout() {
  return api.toJSON();
}

/// 保存した配置に戻す。戻せなければ false（配置はそのまま）。
export function loadLayout(layout) {
  try {
    api.fromJSON(layout);
    retitle();
    applyConstraints();
    // 保存した幅は窓の大きさに合わせて割り振り直されるので、列の幅に揃え直す。
    snapToolsWidth();
    return true;
  } catch {
    return false;
  }
}

/// 【Group C】Qt 版で保存した配置（workspace.rs の QtWorkspace）を組む（Qt の apply）。
/// 戻せなければ false（配置は元のまま）。
export function loadQtLayout(ws) {
  if (!ws?.root) return false;
  const before = api.toJSON();
  const first = (node) => (node.type === "area" ? node.panels[0] : first(node.children[0]));
  const placed = new Set();
  const put = (id, position) => {
    if (placed.has(id) || !PANELS.some(([p]) => p === id)) return false;
    placed.add(id);
    addPanel(id, position);
    return true;
  };
  // 子の代表（先頭のパネル）を先に向きどおりに並べてから、子の中を組む。こうすると代表の組が
  // この分割の直下に入る（dockview の分割は入れ子ごとに向きが交互）。
  const fill = (node) => {
    if (node.type === "area") {
      const head = node.panels[0];
      for (const id of node.panels.slice(1)) put(id, { referencePanel: head, direction: "within" });
      if (node.current) api.getPanel(node.current)?.api.setActive();
      return;
    }
    const direction = node.horizontal ? "right" : "below";
    const reps = node.children.map(first);
    for (let i = 1; i < reps.length; i++) put(reps[i], { referencePanel: reps[i - 1], direction });
    node.children.forEach(fill);
  };
  const resize = (node, width, height) => {
    if (node.type !== "split") return;
    node.children.forEach((child, i) => {
      const share = node.sizes[i] ?? 1 / node.children.length;
      const w = node.horizontal ? width * share : width;
      const h = node.horizontal ? height : height * share;
      if (i < node.children.length - 1) {
        api.getPanel(first(child))?.group.api.setSize(node.horizontal ? { width: Math.round(w) } : { height: Math.round(h) });
      }
      resize(child, w, h);
    });
  };
  try {
    api.clear();
    put(first(ws.root), undefined);
    fill(ws.root);
    resize(ws.root, api.width, api.height);
    // 浮いたパネルは窓の中の浮いた組にする（一つの組にまとめる）。
    ws.floating?.forEach((f, index) => {
      const ids = [];
      const collect = (node) => (node.type === "area" ? ids.push(...node.panels) : node.children.forEach(collect));
      collect(f.root);
      const head = ids.find((id) => !placed.has(id) && PANELS.some(([p]) => p === id));
      if (!head) return;
      placed.add(head);
      const [, , w, h] = f.geometry ?? [0, 0, 360, 420];
      api.addPanel({
        id: head, component: head, title: titleOf(head),
        floating: { position: { left: 40 + index * 24, top: 40 + index * 24 }, width: Math.min(w, api.width - 60), height: Math.min(h, api.height - 60) },
      });
      for (const id of ids) if (id !== head) put(id, { referencePanel: head, direction: "within" });
    });
    if (!api.getPanel("canvas")) addPanel("canvas", { direction: "right" });
    snapToolsWidth();
    return true;
  } catch (e) {
    console.error(e);
    try {
      api.fromJSON(before);
      retitle();
    } catch {
      resetLayout();
    }
    return false;
  }
}

/// 配置が変わったら呼ぶ。
export function onLayoutChange(callback) {
  api.onDidAddPanel(callback);
  api.onDidRemovePanel(callback);
  api.onDidLayoutFromJSON?.(callback);
}

/// テーマ（"light" / "dark"）。shell.js が <html> に付けたテーマとアクセントの色を、
/// 別の窓のパネルにも写す。
export function setLayoutTheme(name) {
  api.updateOptions({ theme: name === "dark" ? DV.themeDark : DV.themeLight });
  for (const group of popoutLabels.keys()) syncPopoutTheme(group);
}

/// 別の窓の <html> は popout.html のままで、テーマの印も色も付かない。本体と同じにする。
function syncPopoutTheme(group, tries = 20) {
  const doc = group.element?.ownerDocument;
  if (!doc || doc === document) {
    // dockview が窓を開いて中身を移し終えるまで少し待つ。
    if (tries > 0) setTimeout(() => syncPopoutTheme(group, tries - 1), 50);
    return;
  }
  blockBrowserMenu(doc);
  enablePopoutDrag(group, doc);
  const from = document.documentElement;
  const to = doc.documentElement;
  to.dataset.theme = from.dataset.theme ?? "";
  to.dataset.platform = from.dataset.platform ?? "";
  to.style.cssText = from.style.cssText;
}

/// 右クリックで WebView の既定のメニュー（戻る・再読み込み・印刷・検証など）を出さない。
/// パネルが自分のメニューを出すときは、そのパネルが先に受ける（ここは最後に既定を止めるだけ）。
const guarded = new WeakSet();
function blockBrowserMenu(doc) {
  if (guarded.has(doc)) return;
  guarded.add(doc);
  doc.addEventListener("contextmenu", (e) => e.preventDefault());
}

/// 【Group C】既定の幅と高さに戻す（パネルを外すと dockview が列を等分するので、
/// 起動のときにサブビューを閉じたあとに使う）。
export function fitDefaultSizes() {
  sizeDefaults();
}

// 既定の幅と高さ（Qt 版の既定に近づける）。
function sizeDefaults() {
  const set = (id, size) => api.getPanel(id)?.group.api.setSize(size);
  // 既定は 1 列（Qt の ToolSelectorPanel.sizeHint：width_for_columns(1)）。広げると列が増える。
  set("tools", { width: toolsWidth(1) });
  set("tool-properties", { width: 220 });
  // 右の列は、使用色へできるだけ高さを回す（サークルとスライダーは中身の分だけ）。
  set("color-wheel", { width: 260 });
  // 【Group C】サブビューは Qt の DEFAULT_PANEL_WIDTHS の 240。縮めた分は左の色の列へ回るので、
  // その分をキャンバスへ戻す（キャンバスを広げると、すぐ右の色の列が縮む）。
  set("subview", { width: 240 });
  const canvasGroup = api.getPanel("canvas")?.group;
  const colorGroup = api.getPanel("color-wheel")?.group;
  if (canvasGroup && colorGroup && colorGroup.api.width > 260) {
    canvasGroup.api.setSize({ width: canvasGroup.api.width + colorGroup.api.width - 260 });
    set("subview", { width: 240 });
  }
  set("used-colors", { height: 2000 });
  set("color-sliders", { height: 112 });
  set("color-wheel", { height: 290 });
  set("timeline", { height: 220 });
}

function placeholder(id) {
  const el = document.createElement("div");
  el.className = "panel placeholder";
  el.textContent = tr("{title}（これから作る）", { title: title(id) });
  return el;
}
