// 使用色のパネル（Qt の color_panel.py と color_panel_widgets.py）。
//
// 行の並び・親子・フォルダー・表示・鍵・選択・置換色は Rust（src/colors.rs と
// pma-core の used_colors）が持ち、`palette-changed` で全体を送ってくる。ここは描くことと、
// 操作を palette_op へ渡すことだけをする。
//
// 行の形：［見本・コード（置き換えでは → 置換色）］［表示］［鍵］［選択］
// - 行の高さは固定（#105。置き換えに切り替えても行の位置が動かない）
// - 一番下の枠は1つ：通常では［統合］、置き換えでは［全コマを置き換え］（#105）
// - 通常と置き換えを切り替えても、スクロールの位置は保つ
// - 置換色が未設定の色は、見本に赤い斜線を引く
import { hex, parseHex } from "./color_math.js";
import { tr } from "./i18n.js";
import { iconNode, iconSvg } from "./icons.js";
import {
  adjustHsv,
  alertBox,
  drawingOp,
  el,
  eyedrop,
  paletteOp,
  pickColor,
  promptText,
  replacementLoad,
  replacementSave,
  showMenu,
  startColors,
  state,
  subscribe,
} from "./color_state.js";
import { openColorChart } from "./color_chart.js";
import { adjustLineThickness } from "./line_thickness.js"; // 【Group C】
import { pendingTween } from "./tween.js"; // 【Group C】

const ROW_HEIGHT = 24;
const IS_MAC = /Mac/.test(navigator.platform);
const CTRL = IS_MAC ? "⌘" : "Ctrl";

/// 中身を作り直すボタン用のアイコン（塗り直しの登録をしない）。
function icon(name) {
  const span = document.createElement("span");
  span.className = "pma-icon";
  span.innerHTML = iconSvg(name);
  return span;
}
const ALT = IS_MAC ? "⌥" : "Alt";

const HELP = tr(
  "使用色：クリックで選択（Shift＝範囲／Ctrl＝追加）。" +
  "行の右の目で表示／非表示、鍵で保護（その色の上に描かない）を切り替えます。" +
  "フォルダーを作り、色をドラッグして格納。" +
  "ドラッグで並べ替え、色の中央へドロップ＝その色の「子」として整理。" +
  "色を2色以上選んで［統合］を押すと、最後に選んだ色（枠で囲んだ行）へ実画像を塗り替えます。" +
  "左上を「置き換え」にすると、色ごとに置き換え後の色を決めて、" +
  "［全コマを置き換え］でまとめて置き換えます。",
);

const rgbOf = (row) => row.rgb;
const keyOf = (rgb) => rgb.join(",");

function uniqueName(base, existing) {
  const names = new Set(existing.map((n) => n.toLowerCase()));
  let name = base;
  let n = 2;
  while (names.has(name.toLowerCase())) name = `${base} ${n++}`;
  return name;
}

export function createUsedColorsPanel() {
  startColors();
  const root = el("div", { class: "cu-panel" });

  // ---- 1行目 ----
  const normalBtn = el("button", { class: "cu-mode-btn", title: tr("使用色の表示・保護・選択を扱います。") }, tr("通常"));
  const replaceBtn = el("button", { class: "cu-mode-btn replace", title: tr("色ごとに置き換え後の色を決め、全コマをまとめて置き換えます。") }, tr("置き換え"));
  const modeSwitch = el("div", { class: "cu-mode" }, normalBtn, replaceBtn);
  const count = el("span", { class: "cu-count" }, tr("0色"));
  const previewBtn = el("button", {
    class: "cu-icon-btn cu-preview",
    title: tr("キャンバスでプレビュー：ON のあいだ、置き換えた見た目を表示します（画像は変えません）。"),
  }, iconNode("eye"));
  const chartBtn = el("button", { class: "cu-icon-btn cu-chart", title: tr("カラーチャート（親子色とタグ）を開きます。") }, iconNode("color_chart"));
  const folderBtn = el("button", { class: "cu-icon-btn", title: tr("使用色をまとめるフォルダーを作成します。") }, iconNode("folder_plus"));
  const menuBtn = el("button", { class: "cu-icon-btn", title: tr("まとめて行う操作") }, iconNode("menu"));
  root.append(el("div", { class: "cu-top" }, modeSwitch, count, el("span", { class: "cu-stretch" }), previewBtn, chartBtn, folderBtn, menuBtn));

  // ---- 置き換えの道具 ----
  // Qt の _make_tool_button と同じく、アイコン＋文字。
  const tool = (icon, label, title, action, cls = "") =>
    el("button", { class: `cu-tool ${cls}`, title, onclick: action }, iconNode(icon), label);
  const replaceTools = el("div", { class: "cu-replace-tools" },
    tool("draft", tr("描画色"), tr("選んだ色の置き換え後の色を、今の描画色にします。"), () => paletteOp({ op: "replace_with_drawing_color" })),
    tool("eyedropper", tr("スポイト"), tr("画面の色をクリックして、選んだ色の置き換え後の色にします。Escで中止。"), async () => {
      const c = await eyedrop.begin(tr("置き換え後の色：画面の色をクリックしてください（Esc でやめる）"));
      if (c) await paletteOp({ op: "set_replacement", targets: [], color: c });
    }),
    tool("color_wheel", tr("色を選ぶ"), tr("カラーピッカーで、選んだ色の置き換え後の色を決めます。"), () => editReplacementForSelection()),
    tool("close", tr("解除"), tr("選んだ色の置き換えをやめます。"), () => paletteOp({ op: "clear_replacements", targets: [] }), "clear"),
  );
  // 置き換えの道具は色の並びの下（一番下の枠の上）に置く。上に置くと、通常と置き換えを
  // 切り替えるたびに色の並びが上下にずれる。

  // ---- 行 ----
  const scroll = el("div", { class: "cu-scroll" });
  const list = el("div", { class: "cu-list" });
  scroll.append(list);
  root.append(scroll);
  const empty = el("div", { class: "cu-empty" }, tr("作品を開くと、使われている色が並びます。"));
  scroll.append(empty);

  // ---- 一番下の枠（#105） ----
  const mergeBtn = el("button", {
    class: "cu-bottom-btn merge",
    title: tr("選択した使用色（2色以上）を、最後に選んだ色（枠で囲んだ行）へ統合します。実際の画像を塗り替えます。Undoで元に戻せます。"),
  });
  const applyBtn = el("button", {
    class: "cu-bottom-btn apply",
    title: tr("置き換え後の色を決めた色を、選択レイヤーのすべてのコマで置き換えます。一部だけ変えたいときはバケツの色置換を使います。"),
  }, tr("全コマを置き換え"));
  const bottom = el("div", { class: "cu-bottom" }, mergeBtn, applyBtn);
  const selectionStatus = el("div", { class: "cu-selection-status" }, tr("選択なし"));
  root.append(replaceTools, bottom, selectionStatus);

  let view = null;

  normalBtn.addEventListener("click", () => setMode(false));
  replaceBtn.addEventListener("click", () => setMode(true));
  function setMode(on) {
    if (view?.replace_mode === on) return;
    // 置き換えへ切り替えてもスクロールの位置は保つ（行の高さは同じ）。
    keepScroll = scroll.scrollTop;
    paletteOp({ op: "replace_mode", on });
  }
  let keepScroll = null;
  previewBtn.addEventListener("click", () => paletteOp({ op: "replacement_preview", on: !view?.replacement_preview }));
  chartBtn.addEventListener("click", () => openColorChart());
  folderBtn.addEventListener("click", () => createFolder());
  menuBtn.addEventListener("click", () => {
    const r = menuBtn.getBoundingClientRect();
    showMenu(panelMenu(), r.left, r.bottom + 2, root.ownerDocument);
  });
  mergeBtn.addEventListener("click", () => paletteOp({ op: "merge" }));
  applyBtn.addEventListener("click", () => paletteOp({ op: "apply_replacements" }));

  function panelMenu() {
    const has = (view?.replacement_count ?? 0) > 0;
    const picked = (view?.rows ?? []).find((r) => r.kind === "color" && r.selected && !r.background);
    return [
      { label: tr("色の選択をすべて解除"), disabled: !view?.selected_count, action: () => paletteOp({ op: "clear_selection" }) },
      { label: tr("すべての色を表示"), action: () => paletteOp({ op: "show_all" }) },
      { label: tr("すべての色の保護を外す"), action: () => paletteOp({ op: "unlock_all" }) },
      "-",
      // 実線の登録（#114）。選択した色すべてに。
      { label: tr("選択した色を実線として登録"), disabled: !picked, action: () => paletteOp({ op: "set_solid", rgb: picked.rgb, on: true }) },
      { label: tr("選択した色の実線の登録を解除"), disabled: !picked, action: () => paletteOp({ op: "set_solid", rgb: picked.rgb, on: false }) },
      "-",
      { label: tr("置換色を保存…"), disabled: !has, action: () => replacementSave() },
      { label: tr("置換色を読み込む…"), action: () => replacementLoad() },
      { label: tr("置換色をすべて外す"), disabled: !has, action: () => paletteOp({ op: "clear_all_replacements" }) },
      "-",
      { label: tr("カラーチャート…"), action: () => openColorChart() },
      "-",
      { label: tr("使用色パネルの使い方"), action: () => alertBox(tr("使用色パネルの使い方"), HELP) },
    ];
  }

  const folderNames = () => (view?.rows ?? []).filter((r) => r.kind === "folder").map((r) => r.name);

  async function createFolder() {
    const name = await promptText(tr("使用色フォルダー"), tr("フォルダー名："), uniqueName(tr("新規フォルダー"), folderNames()));
    if (name && name.trim()) await paletteOp({ op: "create_category", name: name.trim() });
  }

  // ---- 置換色の編集（Qt の ReplacementColorPopup） ----
  let editing = false;
  async function editReplacement(rgb, initial) {
    if (editing) return;
    editing = true;
    try {
      await paletteOp({ op: "replacement_edit_begin" });
      const code = hex(rgb).slice(1);
      let cleared = false;
      const picked = await pickColor(initial, {
        title: tr("置換色　元色 #{hex}", { hex: code }),
        preview: (c) => paletteOp({ op: "replacement_edit_preview", rgb, color: c }),
        extra: { label: tr("外す"), title: tr("この色の置換色を未設定に戻します。"), action: () => (cleared = true) },
      });
      if (cleared) await paletteOp({ op: "replacement_edit_end", commit: false, clear: rgb });
      else if (picked) {
        await paletteOp({ op: "replacement_edit_preview", rgb, color: picked });
        await paletteOp({ op: "replacement_edit_end", commit: true });
      } else await paletteOp({ op: "replacement_edit_end", commit: false });
    } finally {
      editing = false;
    }
  }

  async function editReplacementForSelection() {
    const p = view;
    if (!p) return;
    const targets = p.rows.filter((r) => r.kind === "color" && !r.background && r.selected);
    const focus = p.rows.find((r) => r.kind === "color" && r.focus && !r.background);
    const list = targets.length ? targets : focus ? [focus] : [];
    if (!list.length) {
      await paletteOp({ op: "set_replacement", targets: [], color: [0, 0, 0] });
      return;
    }
    if (list.length === 1) {
      const r = list[0];
      editReplacement(r.rgb, parseHex(r.replacement ?? r.hex));
      return;
    }
    const first = list[0];
    const c = await pickColor(parseHex(first.replacement ?? first.hex), { title: tr("置換色（{count}色）", { count: list.length }) });
    if (c) await paletteOp({ op: "set_replacement", targets: list.map(rgbOf), color: c });
  }

  // ---- 行を作る ----
  function folderRow(row) {
    const chevron = el("span", { class: "cu-chevron" }, row.collapsed ? "▸" : "▾");
    const vis = el("span", {
      class: `cu-eye${row.visible === false ? " off" : row.visible == null ? " mixed" : ""}`,
      title: tr("フォルダーの中の色の表示を切り替えます。"),
    });
    const name = el("span", { class: "cu-folder-name" }, `${row.name}　${row.count}`);
    const node = el("div", { class: "cu-row cu-folder", "data-folder": row.name, title: tr("フォルダーへ色をドラッグして格納できます。ダブルクリックで名前を変更します。") },
      chevron, el("span", { class: "cu-folder-icon" }, "▭"), name, el("span", { class: "cu-stretch" }), vis);
    chevron.addEventListener("click", (e) => {
      e.stopPropagation();
      paletteOp({ op: "collapse", name: row.name, collapsed: !row.collapsed });
    });
    vis.addEventListener("click", (e) => {
      e.stopPropagation();
      paletteOp({ op: "category_visible", name: row.name, visible: row.visible === false });
    });
    const rename = async () => {
      const next = await promptText(tr("使用色フォルダー"), tr("フォルダー名："), row.name);
      if (next && next.trim() && next.trim() !== row.name) await paletteOp({ op: "rename_category", old: row.name, new: next.trim() });
    };
    name.addEventListener("dblclick", rename);
    node.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      showMenu([
        { label: tr("名前を変更…"), action: rename },
        { label: tr("フォルダーを削除"), action: () => paletteOp({ op: "delete_category", name: row.name }) },
      ], e.clientX, e.clientY, root.ownerDocument);
    });
    return node;
  }

  // 表示は目、保護は鍵、選択はチェックボックス（見ただけで何の列か分かるように）。
  const CHECK_ICONS = { visibility: ["eye", "eye_off"], lock: ["lock", "lock_open"] };
  function checkCell(kind, row, on, title) {
    const cell = el("span", { class: `cu-check cu-${kind}${on ? " on" : ""}`, "data-column": kind, title });
    const icons = CHECK_ICONS[kind];
    cell.append(icons ? iconNode(on ? icons[0] : icons[1]) : el("span", { class: "cu-check-mark" }));
    return cell;
  }

  function colorRow(row, replaceMode) {
    const code = row.background ? tr("背景 {code}", { code: row.code }) : row.children ? tr("{code}（親・{count}）", { code: row.code, count: row.children }) : row.code;
    const swatchEl = el("span", { class: "cu-swatch" });
    swatchEl.style.background = row.hex;
    // 実線として登録した色（#114）は、色見本と色の番号のあいだに小さな印を出す。
    const solidMark = row.solid
      ? el("span", { class: "cu-solid", title: tr("実線として登録した色です。消しても、線の下の塗りで埋まります。") }, tr("実"))
      : null;
    const source = el("span", { class: "cu-source" }, swatchEl, solidMark, el("span", { class: "cu-code" }, code));
    if (replaceMode && !row.background) {
      const rep = el("span", {
        class: `cu-swatch cu-replacement${row.replacement ? "" : " unset"}`,
        title: row.replacement
          ? tr("置き換え後の色 {hex}。クリックで色を変えます。右クリックでスポイト。", { hex: row.replacement })
          : tr("置き換え後の色：未設定。クリックで色を選びます。"),
      });
      if (row.replacement) rep.style.background = row.replacement;
      rep.addEventListener("pointerdown", (e) => e.stopPropagation());
      rep.addEventListener("click", (e) => {
        e.stopPropagation();
        editReplacement(row.rgb, parseHex(row.replacement ?? row.hex));
      });
      rep.addEventListener("contextmenu", async (e) => {
        e.preventDefault();
        e.stopPropagation();
        const c = await eyedrop.begin(tr("置換色　元色 #{hex}：画面の色をクリックしてください（Esc でやめる）", { hex: row.code }));
        if (c) await paletteOp({ op: "set_replacement", targets: [row.rgb], color: c });
      });
      source.append(el("span", { class: "cu-arrow" }, "→"), rep, el("span", { class: "cu-code rep" }, row.replacement ? row.replacement.slice(1) : tr("未設定")));
    }
    const vis = checkCell("visibility", row, row.enabled, row.background
      ? tr("表示：クリックでON/OFF／上下になぞる：一括ON/OFF／{alt}＋クリック：背景だけ表示／右クリック：表示メニュー", { alt: ALT })
      : tr("表示：クリックでON/OFF／上下になぞる：一括ON/OFF／{alt}＋クリック：この色だけ表示／右クリック：表示メニュー", { alt: ALT }));
    const lock = checkCell("lock", row, row.locked, row.background
      ? tr("保護：鍵をかけると背景の上には描けません。クリック：ON/OFF／上下になぞる：一括ON/OFF／右クリック：保護メニュー")
      : tr("保護：鍵をかけた色の上には描けません。クリック：ON/OFF／上下になぞる：一括ON/OFF／右クリック：保護メニュー"));
    const sel = checkCell("selection", row, row.selected, row.background
      ? tr("背景色は選択できません。")
      : tr("クリック：この色だけ選択／Shift＋クリック：範囲選択／{ctrl}＋クリック：追加・解除／上下になぞる：一括選択／{alt}＋クリック：この色だけ選択", { ctrl: CTRL, alt: ALT }));
    if (row.background) sel.classList.add("disabled");
    const node = el("div", {
      class: `cu-row cu-color${row.selected ? " selected" : ""}${row.focus ? " focus" : ""}${row.enabled ? "" : " hidden"}${row.in_category ? " in-folder" : ""}${row.parent ? " child" : ""}`,
      "data-rgb": keyOf(row.rgb),
      title: row.background
        ? tr("背景色 {hex}。並べ替えや親子付けの対象にはできません。", { hex: state.drawing?.background ?? "" })
        : tr("クリック：この色だけ選択／Shift＋クリック：範囲選択／{ctrl}＋クリック：追加・解除。ドラッグで並べ替え、色の中央へドロップで子にします。", { ctrl: CTRL }) +
          (row.parent ? tr("　現在 {hex} の子です。", { hex: row.parent }) : ""),
    });
    if (row.line) {
      const line = el("span", { class: "cu-line" });
      line.style.background = row.line;
      node.append(line);
    }
    node.append(source, vis, lock, sel);
    return node;
  }

  const rowsByKey = new Map();
  function render(p) {
    view = p;
    const scrollTop = keepScroll ?? scroll.scrollTop;
    keepScroll = null;
    normalBtn.classList.toggle("checked", !p.replace_mode);
    replaceBtn.classList.toggle("checked", p.replace_mode);
    count.textContent = p.count_text;
    previewBtn.style.display = p.replace_mode ? "" : "none";
    previewBtn.classList.toggle("checked", p.replacement_preview);
    replaceTools.style.display = p.replace_mode ? "" : "none";
    root.classList.toggle("replace", p.replace_mode);
    // 一番下の枠：同じ場所に、通常は統合、置き換えでは全コマを置き換え（#105）。
    mergeBtn.style.display = p.replace_mode ? "none" : "";
    applyBtn.style.display = p.replace_mode ? "" : "none";
    mergeBtn.disabled = !p.can_merge;
    // 中身を毎回作り直すので、アイコンは塗り直しの対象にしない（線は文字の色だけで描く）。
    mergeBtn.replaceChildren(icon("merge"), tr("統合"));
    if (p.focus && p.selected_count) {
      const s = el("span", { class: "cu-swatch small" });
      s.style.background = p.focus;
      mergeBtn.append(el("span", { class: "cu-merge-arrow" }, "  →"), s, el("span", { class: "cu-code" }, p.focus.slice(1)));
    }
    applyBtn.disabled = !p.replacement_count;
    applyBtn.replaceChildren(icon("success"), p.replacement_count ? tr("全コマを置き換え（{count}色）", { count: p.replacement_count }) : tr("全コマを置き換え"));
    selectionStatus.textContent = p.selected_count ? tr("{count}色を選択中", { count: p.selected_count }) : tr("選択なし");
    if (p.restricted) selectionStatus.textContent += tr("　描ける範囲を絞っています");

    rowsByKey.clear();
    const nodes = [];
    for (const row of p.rows) {
      if (row.kind === "folder") nodes.push(folderRow(row));
      else {
        const n = colorRow(row, p.replace_mode);
        rowsByKey.set(keyOf(row.rgb), row);
        nodes.push(n);
      }
    }
    list.replaceChildren(...nodes);
    empty.style.display = p.loaded ? "none" : "";
    scroll.scrollTop = scrollTop;
  }

  // ---- マウス：選択・なぞり・ドラッグ ----
  const rowAt = (x, y) => {
    const doc = root.ownerDocument;
    const hit = doc.elementFromPoint(x, y)?.closest?.(".cu-row");
    return hit && list.contains(hit) ? hit : null;
  };
  const rowData = (node) => (node?.dataset.rgb ? rowsByKey.get(node.dataset.rgb) : null);

  // なぞり・ドラッグのあいだ、行の外でも事件を受ける（作った事件では掴めないので、そのときは掴まない）。
  const capture = (e) => {
    try {
      list.setPointerCapture(e.pointerId);
    } catch {
      // 自己確認の作った事件。
    }
  };
  // なぞり（#197）：1 行ごとに palette_op を送ると、そのたびに合成し直し・一覧の作り直し・
  // キャンバスの読み直しが走って重い。なぞった行の見た目はここですぐ変え、Rust へは前の
  // 1 回が返ってから、溜まった行をまとめて送る。一覧の作り直しはなぞり終わるまで待つ。
  let sweep = null;
  let drag = null;
  const SWEEP_ICONS = { visibility: ["eye", "eye_off"], lock: ["lock", "lock_open"] };
  function sweepMark(node) {
    const row = rowData(node);
    if (!row || (sweep.column === "selection" && row.background)) return false;
    const cell = node.querySelector(`.cu-check[data-column="${sweep.column}"]`);
    if (!cell) return false;
    const on = sweep.checked;
    cell.classList.toggle("on", on);
    const icons = SWEEP_ICONS[sweep.column];
    if (icons) cell.replaceChildren(iconNode(on ? icons[0] : icons[1]));
    if (sweep.column === "visibility") node.classList.toggle("hidden", !on);
    if (sweep.column === "selection") node.classList.toggle("selected", on);
    return true;
  }
  /// 前に入った行から今の行までを（速く動かして飛ばした行も）なぞったことにする。
  function sweepTo(node) {
    if (!node || node === sweep.last || !node.dataset.rgb) return;
    const rows = [...list.children];
    let from = rows.indexOf(sweep.last);
    const to = rows.indexOf(node);
    if (to < 0) return;
    if (from < 0) from = to;
    const step = to >= from ? 1 : -1;
    for (let i = from === to ? to : from + step; ; i += step) {
      const n = rows[i];
      if (n.dataset.rgb && !sweep.touched.has(n.dataset.rgb)) {
        sweep.touched.add(n.dataset.rgb);
        if (sweepMark(n)) sweep.pending.push(rowData(n).rgb);
      }
      if (i === to) break;
    }
    sweep.last = node;
    sweepFlush();
  }
  async function sweepFlush() {
    const s = sweep;
    if (!s || s.busy) return;
    s.busy = true;
    try {
      while (s.pending.length) {
        const rgbs = s.pending;
        s.pending = [];
        await paletteOp({ op: "sweep_move", rgbs });
      }
      if (s.ending) {
        await paletteOp({ op: "sweep_end" });
        if (sweep === s) sweep = null;
        if (s.held) render(s.held);
      }
    } finally {
      s.busy = false;
    }
  }
  function sweepBegin(node, row, column, checked) {
    const s = { column, checked, last: node, touched: new Set([node.dataset.rgb]), pending: [], busy: true, ending: false, held: null };
    sweep = s;
    sweepMark(node);
    paletteOp({ op: "sweep_begin", column, rgb: row.rgb, checked }).finally(() => {
      s.busy = false;
      sweepFlush();
    });
  }
  list.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const node = e.target.closest(".cu-row");
    const row = rowData(node);
    if (!row) return;
    const cell = e.target.closest(".cu-check");
    if (cell) {
      const column = cell.dataset.column;
      if (column === "selection" && row.background) return;
      e.preventDefault();
      if (e.altKey) {
        if (column === "visibility") paletteOp({ op: "isolate", rgb: row.rgb });
        else if (column === "selection") paletteOp({ op: "select_only", rgb: row.rgb });
        return;
      }
      // 前のなぞりをまだ Rust へ送り終えていなければ、新しいなぞりは始めない（順が入れ替わる）。
      if (sweep) return;
      const checked = !(column === "visibility" ? row.enabled : column === "lock" ? row.locked : row.selected);
      capture(e);
      sweepBegin(node, row, column, checked);
      return;
    }
    e.preventDefault();
    capture(e);
    drag = { row, x: e.clientX, y: e.clientY, moved: false, shift: e.shiftKey, ctrl: e.metaKey || e.ctrlKey, ghost: null };
  });
  list.addEventListener("pointermove", (e) => {
    if (sweep) {
      if (!sweep.ending) sweepTo(rowAt(e.clientX, e.clientY));
      return;
    }
    if (!drag) return;
    if (!drag.moved && Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 5) return;
    if (drag.row.background) return;
    drag.moved = true;
    if (!drag.ghost) {
      drag.ghost = el("div", { class: "cu-ghost" }, el("span", { class: "cu-swatch" }), drag.row.code);
      drag.ghost.firstChild.style.background = drag.row.hex;
      root.ownerDocument.body.append(drag.ghost);
    }
    drag.ghost.style.left = `${e.clientX + 10}px`;
    drag.ghost.style.top = `${e.clientY + 6}px`;
    list.querySelectorAll(".drop-before,.drop-child,.drop-after,.drop-folder").forEach((n) => n.classList.remove("drop-before", "drop-child", "drop-after", "drop-folder"));
    const target = rowAt(e.clientX, e.clientY);
    if (!target) return;
    if (target.dataset.folder) {
      target.classList.add("drop-folder");
      return;
    }
    const r = target.getBoundingClientRect();
    const ratio = (e.clientY - r.top) / r.height;
    target.classList.add(ratio < 0.25 ? "drop-before" : ratio > 0.75 ? "drop-after" : "drop-child");
  });
  const finish = (e) => {
    if (sweep) {
      if (!sweep.ending) {
        sweep.ending = true;
        sweepFlush();
      }
      return;
    }
    if (!drag) return;
    const d = drag;
    drag = null;
    d.ghost?.remove();
    list.querySelectorAll(".drop-before,.drop-child,.drop-after,.drop-folder").forEach((n) => n.classList.remove("drop-before", "drop-child", "drop-after", "drop-folder"));
    if (!d.moved) {
      paletteOp({ op: "click", rgb: d.row.rgb, shift: d.shift, ctrl: d.ctrl });
      return;
    }
    if (e.type === "pointercancel") return;
    const target = rowAt(e.clientX, e.clientY);
    if (!target) return;
    if (target.dataset.folder) {
      paletteOp({ op: "drop_to_category", dragged: d.row.rgb, name: target.dataset.folder });
      return;
    }
    const t = rowData(target);
    if (!t || keyOf(t.rgb) === keyOf(d.row.rgb)) return;
    const r = target.getBoundingClientRect();
    paletteOp({ op: "drop", dragged: d.row.rgb, target: t.rgb, ratio: Math.min(1, Math.max(0, (e.clientY - r.top) / r.height)) });
  };
  list.addEventListener("pointerup", finish);
  list.addEventListener("pointercancel", finish);

  // ---- 右クリック ----
  list.addEventListener("contextmenu", (e) => {
    const node = e.target.closest(".cu-row");
    const row = rowData(node);
    if (!row) return;
    e.preventDefault();
    const cell = e.target.closest(".cu-check");
    const at = [e.clientX, e.clientY, root.ownerDocument];
    if (cell?.dataset.column === "visibility") {
      showMenu([
        { label: tr("すべての色を表示"), action: () => paletteOp({ op: "show_all" }) },
        { label: row.background ? tr("背景だけ表示") : tr("この色だけ表示"), action: () => paletteOp({ op: "show_only", rgb: row.rgb }) },
      ], ...at);
      return;
    }
    if (cell?.dataset.column === "lock") {
      // 【Group C】Qt の _show_mask_context_menu。Qt のマスク ON は「描ける」＝鍵を外す（#104 で鍵は守る色の一覧）。
      showMenu([
        { label: "ON", title: tr("この色に描けるようにします（鍵を外す）。"), action: () => paletteOp({ op: "set_locked", rgb: row.rgb, locked: false }) },
        { label: "OFF", title: tr("この色を守ります（鍵をかける）。"), action: () => paletteOp({ op: "set_locked", rgb: row.rgb, locked: true }) },
        "-",
        { label: tr("対象以外をOFF"), title: tr("この色だけ描けるようにし、ほかの色すべてに鍵をかけます。"), action: () => paletteOp({ op: "lock_others", rgb: row.rgb }) },
        { label: tr("全表示"), title: tr("すべての色の保護を外す"), action: () => paletteOp({ op: "unlock_all" }) },
      ], ...at);
      return;
    }
    showMenu(colorMenu(row), ...at);
  });

  // 右クリックのメニュー。見出しに対象（この色／選択した色）を出し、描く・選ぶ・整理・変える・
  // 消すの順にまとめる（消すは最後）。
  function colorMenu(row) {
    const mainColor = { label: tr("メインカラーにする"), title: tr("この色で描けるようにします。"), action: () => drawingOp({ op: "set", which: "main", color: row.rgb }).then(() => drawingOp({ op: "mode", mode: "main" })) };
    const swatch = (r) => {
      const node = el("span", { class: "cu-swatch" });
      node.style.background = r.hex;
      return node;
    };
    if (row.background) return [{ header: [swatch(row), tr("背景 {code}", { code: row.code })] }, "-", mainColor];
    const rows = view.rows.filter((r) => r.kind === "color");
    const selected = rows.filter((r) => r.selected && !r.background);
    const inSelection = row.selected;
    const sources = inSelection ? selected : [row];
    const many = sources.length > 1;
    const header = many
      ? [...sources.slice(0, 6).map(swatch), tr("選択した{count}色", { count: sources.length })]
      : [swatch(row), row.code, row.solid ? tr("（実線）") : ""];
    const items = [{ header }, "-", mainColor];
    items.push({ label: tr("この色を選択範囲にする"), title: tr("キャンバスでこの色の画素を選択範囲にします。"), action: () => paletteOp({ op: "select_pixels", rgb: row.rgb }) });
    items.push("-");
    // 実線の登録（#114）。選択の中で右クリックしたら選択した色すべて。
    const solidOn = !sources.every((r) => r.solid);
    items.push({
      label: solidOn
        ? (many ? tr("選択した{count}色を実線として登録", { count: sources.length }) : tr("実線として登録"))
        : (many ? tr("選択した{count}色の実線の登録を解除", { count: sources.length }) : tr("実線の登録を解除")),
      title: tr("実線の色は主線プレーンになり、消しても白抜けにならず線の下の塗りで埋まります。変形のときも線として守ります。"),
      action: () => paletteOp({ op: "set_solid", rgb: row.rgb, on: solidOn }),
    });
    const moveSources = inSelection ? selected : [row];
    items.push({
      label: tr("フォルダーへ移動"),
      items: [
        { label: tr("未分類"), action: () => Promise.all(moveSources.map((r) => paletteOp({ op: "to_uncategorized", rgb: r.rgb }))) },
        "-",
        ...folderNames().map((name) => ({ label: name, action: () => paletteOp({ op: "drop_to_category", dragged: row.rgb, name }) })),
        "-",
        {
          label: tr("新規フォルダー…"),
          action: async () => {
            const name = await promptText(tr("使用色フォルダー"), tr("フォルダー名："), uniqueName(tr("新規フォルダー"), folderNames()));
            if (name && name.trim()) await paletteOp({ op: "to_new_category", rgb: row.rgb, name: name.trim() });
          },
        },
      ],
    });
    const inGroup = row.parent || row.children;
    if (inGroup) items.push({ label: tr("親子を解除"), title: tr("この色に関わる親子関係を解除します。"), action: () => paletteOp({ op: "ungroup", rgb: row.rgb }) });
    if (rows.some((r) => r.parent)) items.push({ label: tr("親子をすべて解除"), action: () => paletteOp({ op: "clear_groups" }) });
    items.push("-");
    if (inSelection && selected.length >= 2) {
      items.push({
        label: tr("選択した{count}色をこの色へ統合", { count: selected.length }),
        action: async () => {
          await paletteOp({ op: "focus", rgb: row.rgb });
          await paletteOp({ op: "merge" });
        },
      });
    }
    items.push({
      label: many ? tr("選択した{count}色の色相・彩度・明度を調整", { count: sources.length }) : tr("色相・彩度・明度を調整"),
      title: tr("プレビューを見ながら調整し、OKで全コマへ適用します。"),
      action: () => adjustHsv(sources.map(rgbOf)),
    });
    // 【Group C】線の太さを調整（Qt の can_adjust_thickness：トゥイーン中でなく、選択中の親色を右クリック）。
    if (!pendingTween() && row.focus && inSelection) {
      items.push({
        label: tr("線の太さを調整"),
        title: tr("選択中の親色・子色をまとめて調整します。"),
        action: () => adjustLineThickness(selected.map(rgbOf)),
      });
    }
    if (row.replacement || view.replacement_count) items.push("-");
    if (row.replacement) items.push({ label: tr("置換色を外す"), action: () => paletteOp({ op: "clear_replacements", targets: [row.rgb] }) });
    if (view.replacement_count) items.push({ label: tr("置換色をすべて外す"), action: () => paletteOp({ op: "clear_all_replacements" }) });
    items.push("-");
    items.push({
      label: many ? tr("選択した{count}色を消す", { count: sources.length }) : tr("この色を消す"),
      title: sources.some((r) => r.solid)
        ? tr("選択した使用色を消します。実線の色は、線の下の塗りで埋めます。")
        : tr("選択した使用色を #FFFFFF へ統合します。"),
      action: () => paletteOp({ op: "delete", rgb: row.rgb }),
    });
    if (view.selected_count) items.push("-", { label: tr("色の選択をすべて解除"), action: () => paletteOp({ op: "clear_selection" }) });
    return items;
  }

  // なぞっているあいだは一覧を作り直さない（なぞった行の見た目はその場で変えている）。
  // 最後に届いたものを、なぞり終えてから出す。
  subscribe("palette", (p) => {
    if (sweep) sweep.held = p;
    else render(p);
  });
  root.style.setProperty("--cu-row", `${ROW_HEIGHT}px`);
  return root;
}
