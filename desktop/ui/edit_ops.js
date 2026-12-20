// 【Group B】編集メニューの操作（計算は app/src/tools.rs の edit_clipboard・app/src/edit_ops.rs）。
// 切り取り・コピー・貼り付け（OS のクリップボード）、キャンバスサイズの変更、
// 色塗り前の初期状態の保持・消去（InitialStateController.keep・clear）、
// 線整え（LineOps.tidy_lines_dialog：プレビューを見て確定する）。
const { invoke } = window.__TAURI__.core;
import { el, openDialog, ask } from "./dialogs.js";
import { notify } from "./tool_properties.js";
import { tr } from "./i18n.js";
import { toolStore } from "./tools.js";

let applyRect = () => {};

// 文字の欄にいるときは、メニューのコピー・貼り付けを欄の中で行う（キャンバスを触らない）。
function editingText() {
  const a = document.activeElement;
  return a instanceof HTMLInputElement || a instanceof HTMLTextAreaElement || a?.isContentEditable;
}

async function clipboard(kind) {
  if (editingText()) {
    document.execCommand(kind);
    return;
  }
  applyRect(await invoke("edit_clipboard", { kind }));
}

/// MainWindow.resize_doc（CanvasSizeDialog）。
async function resizeCanvas() {
  const size = await invoke("edit_canvas_size");
  if (!size) return;
  const MAX = 16384;
  const spin = (value) => el("input", { type: "number", min: "64", max: String(MAX), step: "1", value: String(value), style: { width: "110px" } });
  const w = spin(size[0]);
  const h = spin(size[1]);
  // 基準（元の絵を置く位置）。9 マスの一つを選ぶ。初めは中央。
  let anchor = [1, 1];
  // 矢印は右向きの形を回して使う（斜めも縦横も同じ長さ・太さ）。点は線の太さに合わせる。
  const SVG = "http://www.w3.org/2000/svg";
  function icon(dx, dy) {
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "-8 -8 16 16");
    svg.setAttribute("width", "16");
    svg.setAttribute("height", "16");
    svg.setAttribute("aria-hidden", "true");
    if (dx === 0 && dy === 0) {
      const dot = document.createElementNS(SVG, "circle");
      dot.setAttribute("r", "3");
      svg.append(dot);
    } else {
      const arrow = document.createElementNS(SVG, "path");
      arrow.setAttribute("d", "M-4.5 0H4.5M1 -3.5L4.5 0L1 3.5");
      arrow.setAttribute("transform", `rotate(${(Math.atan2(dy, dx) * 180) / Math.PI})`);
      svg.append(arrow);
    }
    return svg;
  }
  const cells = [];
  const grid = el("div", { class: "pma-anchor", role: "radiogroup", "aria-label": tr("基準") });
  for (let y = 0; y < 3; y++) {
    for (let x = 0; x < 3; x++) {
      const cell = el("button", { type: "button", role: "radio" });
      cell.addEventListener("click", () => { anchor = [x, y]; paint(); drawPreview(); });
      cells.push(cell);
      grid.append(cell);
    }
  }
  // 選んだマスに印、まわりのマスに広がる向きの矢印（狭めるときも同じ向きで示す）。
  function paint() {
    const [ax, ay] = anchor;
    cells.forEach((cell, i) => {
      const x = i % 3;
      const y = Math.floor(i / 3);
      const on = x === ax && y === ay;
      const dx = x - ax;
      const dy = y - ay;
      const near = Math.abs(dx) <= 1 && Math.abs(dy) <= 1;
      cell.replaceChildren(...(on || near ? [icon(dx, dy)] : []));
      cell.classList.toggle("on", on);
      cell.setAttribute("aria-checked", String(on));
      cell.title = [[tr("左上"), tr("上"), tr("右上")], [tr("左"), tr("中央"), tr("右")], [tr("左下"), tr("下"), tr("右下")]][y][x];
    });
  }
  paint();

  // プレビュー：新しいキャンバス（白）に今の表示の絵を基準の位置で置き、元の大きさを点線で示す。
  const PREVIEW = 200;
  const clamp = (v) => Math.max(64, Math.min(MAX, Math.round(Number(v) || 64)));
  const previewBox = el("input", { type: "checkbox", checked: true });
  const previewCheck = el("label", { class: "sh-check" }, previewBox, tr("プレビュー"));
  const picture = el("canvas", { class: "pma-anchor-preview" });
  let thumb = null;
  const buffer = await invoke("edit_canvas_preview", { max: PREVIEW * 2 });
  if (buffer instanceof ArrayBuffer && buffer.byteLength > 8) {
    const head = new DataView(buffer, 0, 8);
    const [tw, th] = [head.getUint32(0, true), head.getUint32(4, true)];
    if (tw && th) {
      thumb = document.createElement("canvas");
      thumb.width = tw;
      thumb.height = th;
      thumb.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(buffer, 8, tw * th * 4), tw, th), 0, 0);
    }
  }
  function drawPreview() {
    picture.style.display = previewBox.checked ? "" : "none";
    if (!previewBox.checked) return;
    const [ow, oh] = size;
    const [nw, nh] = [clamp(w.value), clamp(h.value)];
    // 中央で割り切れない 1px は右・下の側（pma-core の Anchor::offset と同じ）。
    const offset = (p, from, to) => (p === 0 ? 0 : p === 1 ? Math.trunc((to - from) / 2) : to - from);
    const dx = offset(anchor[0], ow, nw);
    const dy = offset(anchor[1], oh, nh);
    // 新旧の両方が入る範囲を窓に合わせて縮める。
    const left = Math.min(0, dx);
    const top = Math.min(0, dy);
    const spanW = Math.max(nw, dx + ow) - left;
    const spanH = Math.max(nh, dy + oh) - top;
    const ratio = window.devicePixelRatio || 1;
    const scale = Math.min(PREVIEW / spanW, PREVIEW / spanH);
    const cw = Math.max(1, Math.round(spanW * scale));
    const ch = Math.max(1, Math.round(spanH * scale));
    picture.style.width = `${cw}px`;
    picture.style.height = `${ch}px`;
    picture.width = Math.round(cw * ratio);
    picture.height = Math.round(ch * ratio);
    const g = picture.getContext("2d");
    g.setTransform(ratio * scale, 0, 0, ratio * scale, -left * scale * ratio, -top * scale * ratio);
    const style = getComputedStyle(picture);
    const px = 1 / scale;
    // 新しいキャンバス。
    g.fillStyle = "#ffffff";
    g.fillRect(0, 0, nw, nh);
    // 残る絵（新しいキャンバスの中だけ）。はみ出して切れる所は薄く。
    if (thumb) {
      g.save();
      g.globalAlpha = 0.3;
      g.drawImage(thumb, dx, dy, ow, oh);
      g.restore();
      g.save();
      g.beginPath();
      g.rect(0, 0, nw, nh);
      g.clip();
      g.drawImage(thumb, dx, dy, ow, oh);
      g.restore();
    }
    // 元の大きさ（点線）と新しい大きさ（線）。
    g.lineWidth = px * 1.5;
    g.setLineDash([px * 4, px * 3]);
    g.strokeStyle = style.getPropertyValue("--text-muted").trim() || "#888";
    g.strokeRect(dx + px, dy + px, ow - 2 * px, oh - 2 * px);
    g.setLineDash([]);
    g.strokeStyle = style.getPropertyValue("--accent").trim() || "#3d7bfd";
    g.strokeRect(px * 0.75, px * 0.75, nw - px * 1.5, nh - px * 1.5);
  }
  for (const input of [w, h]) input.addEventListener("input", drawPreview);
  previewBox.addEventListener("change", drawPreview);
  drawPreview();

  const body = el("div", { class: "sh-form" },
    el("span", { class: "sh-label" }, tr("幅")), w,
    el("span", { class: "sh-label" }, tr("高さ")), h,
    el("span", { class: "sh-label" }, tr("基準")), grid,
    el("span", {}), previewCheck,
    el("span", {}), picture,
  );
  const ok = await openDialog({
    title: tr("キャンバスサイズの変更"),
    body,
    buttons: [
      { label: tr("OK"), value: true, primary: true },
      { label: tr("キャンセル"), value: false, escape: true },
    ],
    initialFocus: () => w,
  });
  if (!ok) return;
  // 表示は document-changed（source が edit）で読み直す。
  await invoke("edit_resize_canvas", { width: clamp(w.value), height: clamp(h.value), anchor });
}

/// 初期状態の保持・消去。尋ねる文が返ったら、はいのときだけもう一度呼ぶ。
async function initialState(kind) {
  let outcome = await invoke("edit_initial_state", { kind, confirmed: false });
  if (outcome.confirm) {
    if (!(await ask(outcome.confirm[0], outcome.confirm[1]))) return;
    outcome = await invoke("edit_initial_state", { kind, confirmed: true });
  }
  if (outcome.message) notify(outcome.message);
  // Qt は消したあと「初期状態と見比べる」を外す。canvas_view.js が document-changed で外す。
}

/// 線整えの窓（tidy_lines_dialog）。
async function tidyLines() {
  const info = await invoke("edit_tidy_dialog");
  if (info.message) {
    notify(info.message);
    return;
  }
  const summary = el("div", {});
  const picture = el("canvas", { style: { maxWidth: "640px", maxHeight: "480px", imageRendering: "pixelated" } });
  const note = el("div", { class: "sh-message", style: { maxWidth: "640px" } }, tr(
    "線の中心線から、線の幅で描いた理想の帯へ近づけます。強さが弱いと大きく外れた所（離れた1画素、ふちの出っぱり・凹み、角の足し忘れ）だけ、強いと帯にほぼそのまま描き直します。線は上下左右でつながったまま保ち、鋭い角・入り抜き・分岐は変えません。",
  ));
  // スライダーと値の表示。値は次回も使えるように、OK でツールの設定へ覚える。
  const slider = (min, max, value, text) => {
    const input = el("input", { type: "range", min, max, step: 1, class: "pma-range", value });
    const shown = el("span", {});
    const show = () => (shown.textContent = text(Number(input.value)));
    input.addEventListener("input", show);
    input.value = value;
    show();
    return [input, shown];
  };
  // スライダーと値を1行に並べる。
  const row = (input, shown) => {
    input.style.flex = "1";
    shown.style.minWidth = "4em";
    return el("span", { style: { display: "flex", alignItems: "center", gap: "8px" } }, input, shown);
  };
  const [width, widthText] = slider(10, 30, info.width, (v) => `${(v / 10).toFixed(1)} px`);
  const [strength, strengthText] = slider(0, 100, info.strength, (v) => String(v));
  width.title = tr("理想の帯の太さ（1.0〜3.0px）。");
  strength.title = tr("今の線を、理想の帯にどこまで近づけるか（0〜100）。");
  const anti = el("input", { type: "checkbox" });
  const antiLabel = el("label", { title: tr("整えた結果に簡易アンチ（ぼかし）をかけた見え方にします。撮影のアンチの目安で、本物の結果とは違います。") }, anti, " ", tr("アンチの見え方"));
  // (すべてのコマか, 選択範囲の中だけか)
  const scopes = [[false, false], [true, false], [false, true], [true, true]];
  const scope = el("select", {});
  [tr("今のコマ"), tr("すべてのコマ"), tr("選択範囲（今のコマ）"), tr("選択範囲（すべてのコマ）")].forEach((label, i) => {
    const option = el("option", { value: String(i) }, label);
    if (!info.has_selection && i >= 2) option.disabled = true;
    scope.append(option);
  });
  if (info.has_selection) scope.value = "2";
  else scope.title = tr("選択範囲を作ると、その中だけを整えられます。");
  const form = () => {
    const [allFrames, inSelection] = scopes[Number(scope.value)];
    return { width: Number(width.value), strength: Number(strength.value), all_frames: allFrames, in_selection: inSelection, anti: anti.checked };
  };
  let request = 0;
  const refresh = async () => {
    const mine = ++request;
    const buffer = await invoke("edit_tidy_preview", { form: form() });
    if (mine !== request) return;
    const head = new DataView(buffer, 0, 16);
    const [added, removed, w, h] = [0, 4, 8, 12].map((o) => head.getUint32(o, true));
    if (w && h) {
      summary.textContent = anti.checked
        ? tr("今のコマ：足す {added}px／消す {removed}px（アンチの見え方）", { added, removed })
        : tr("今のコマ：足す {added}px（赤）／消す {removed}px（青）", { added, removed });
      picture.width = w;
      picture.height = h;
      picture.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(buffer, 16, w * h * 4), w, h), 0, 0);
      picture.style.display = "";
    } else {
      summary.textContent = tr("今のコマには直す所がありません。");
      picture.style.display = "none";
    }
  };
  // スライダーは動かすたびに描き直す（重なった問い合わせは古いほうを捨てる）。
  width.addEventListener("input", refresh);
  strength.addEventListener("input", refresh);
  anti.addEventListener("change", refresh);
  scope.addEventListener("change", refresh);
  const body = el("div", { style: { display: "flex", flexDirection: "column", gap: "8px" } },
    summary,
    picture,
    note,
    el("div", { class: "sh-form" },
      el("span", { class: "sh-label" }, tr("線の幅")), row(width, widthText),
      el("span", { class: "sh-label" }, tr("整えの強さ")), row(strength, strengthText),
      el("span", { class: "sh-label" }, tr("範囲")), scope,
    ),
    antiLabel,
  );
  const result = openDialog({
    title: tr("線整え"),
    body,
    buttons: [
      { label: tr("OK"), value: true, primary: true },
      { label: tr("キャンセル"), value: false, escape: true },
    ],
  });
  refresh().catch((e) => notify(String(e)));
  if (!(await result)) return;
  toolStore.set({ line_tidy_width: Number(width.value), line_tidy_strength: Number(strength.value) });
  notify(await invoke("edit_tidy_apply", { form: { ...form(), anti: false } }));
}

const ACTIONS = {
  a_cut: () => clipboard("cut"),
  a_copy: () => clipboard("copy"),
  a_paste: () => clipboard("paste"),
  a_resize: resizeCanvas,
  a_keep_initial_state: () => initialState("keep"),
  a_clear_initial_state: () => initialState("clear"),
  a_tidy_lines: tidyLines,
};

/// 編集の操作を組み込む。`applyRect` はキャンバスへ変えた範囲を書く関数（app.js）。
export function installEditOps({ applyRect: apply }) {
  applyRect = apply;
  window.addEventListener("pma-action", (e) => {
    const f = ACTIONS[e.detail?.id];
    if (!f) return;
    e.preventDefault();
    Promise.resolve(f()).catch((err) => notify(String(err)));
  });
}
