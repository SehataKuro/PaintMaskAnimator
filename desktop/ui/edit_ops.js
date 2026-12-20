// 【Group B】編集メニューの操作（計算は app/src/tools.rs の edit_clipboard・app/src/edit_ops.rs）。
// 切り取り・コピー・貼り付け（OS のクリップボード）、キャンバスサイズの変更、
// 色塗り前の初期状態の保持・消去（InitialStateController.keep・clear）、
// 線整え（LineOps.tidy_lines_dialog：プレビューを見て確定する）。
const { invoke } = window.__TAURI__.core;
import { el, openDialog, ask } from "./dialogs.js";
import { notify } from "./tool_properties.js";
import { tr } from "./i18n.js";
import { evalExpression } from "./size_expr.js";
import { toolStore } from "./tools.js";

let applyRect = () => {};
// キャンバスの表示（viewer.js）。キャンバスサイズの変更のプレビューに使う。
let viewer = null;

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
  const clamp = (v) => Math.max(64, Math.min(MAX, Math.round(Number(v) || 64)));
  // 幅・高さの欄。式（*2・/2・+100 など）を書いて確定すると計算する。ドラッグ・↑↓で 1px ずつ
  // （Shift で 10px）。縦横比をつなぐと、片方を変えたらもう片方も同じ比で変わる。
  const SVG = "http://www.w3.org/2000/svg";
  let linked = false;
  let ratio = size[0] / size[1];
  const fields = [];
  function sizeField(initial, label) {
    const input = el("input", { type: "text", inputmode: "decimal", value: String(initial), spellcheck: "false", "aria-label": label,
      title: tr("式も書けます（例：*2・/2・+100）。ドラッグか ↑↓ で 1px ずつ、Shift で 10px ずつ。Ctrl を押しながらドラッグすると細かく動きます") });
    const field = { input, value: initial, other: null };
    // 値を決める。other は縦横比をつないでいるときに合わせる欄。
    field.set = (v, follow = true) => {
      field.value = clamp(v);
      input.value = String(field.value);
      if (follow && linked && field.other) {
        const o = field.other;
        o.set(field === fields[0] ? field.value / ratio : field.value * ratio, false);
      }
      drawPreview();
    };
    // 欄の文字を確定する。式なら計算し、だめなら元に戻す。確定したら true。
    field.commit = () => {
      const text = input.value.trim();
      if (text === String(field.value)) return false;
      const v = evalExpression(text, field.value);
      if (v === null) input.value = String(field.value);
      else field.set(v);
      return true;
    };
    input.addEventListener("input", () => {
      // 数字だけなら打つそばから表示に出す（式は確定してから）。
      if (/^\d+$/.test(input.value.trim())) {
        field.value = clamp(input.value);
        if (linked && field.other) field.other.set(field === fields[0] ? field.value / ratio : field.value * ratio, false);
        drawPreview();
      }
    });
    input.addEventListener("change", () => field.commit());
    input.addEventListener("keydown", (e) => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      e.preventDefault();
      field.commit();
      field.set(field.value + (e.key === "ArrowUp" ? 1 : -1) * (e.shiftKey ? 10 : 1));
      input.select();
    });
    // ドラッグで変える。欄にいないときは押してすぐ離せば欄に入る。名前（幅・高さ）もつまめる。
    // 1px 動かすと 1、Shift で 10、Ctrl（macOS は ⌃ か ⌘）で 0.1。値は整数のまま
    // （細かいときは 10px 動かすと 1 変わる）。途中でキーを変えたら、そこから数え直す。
    const scrubRate = (e) => (e.shiftKey ? 10 : e.ctrlKey || e.metaKey ? 0.1 : 1);
    const scrub = (target, always) => {
      let start = null;
      target.addEventListener("pointerdown", (e) => {
        if (e.button !== 0 || (!always && document.activeElement === input)) return;
        e.preventDefault();
        field.commit();
        start = { x: e.clientX, value: field.value, rate: scrubRate(e), moved: false };
        target.setPointerCapture(e.pointerId);
      });
      target.addEventListener("pointermove", (e) => {
        if (!start) return;
        const dx = e.clientX - start.x;
        if (!start.moved && Math.abs(dx) < 3) return;
        start.moved = true;
        input.blur();
        const rate = scrubRate(e);
        if (rate !== start.rate) Object.assign(start, { x: e.clientX, value: field.value, rate });
        const v = start.value + Math.round((e.clientX - start.x) * rate);
        if (v !== field.value) field.set(v);
      });
      // macOS の ⌃ クリックで出るメニューは出さない。
      target.addEventListener("contextmenu", (e) => e.preventDefault());
      const end = () => {
        if (start && !start.moved) {
          input.focus();
          input.select();
        }
        start = null;
      };
      target.addEventListener("pointerup", end);
      target.addEventListener("pointercancel", () => (start = null));
    };
    scrub(input, false);
    const name = el("span", { class: "sh-label pma-scrub" }, label);
    scrub(name, true);
    // 上下の矢印ボタン。押し続けると繰り返す（初めに少し待ってから速く）。
    const stepper = el("div", { class: "pma-stepper" });
    for (const dir of [1, -1]) {
      const button = el("button", { type: "button", tabindex: "-1", "aria-label": dir > 0 ? tr("増やす") : tr("減らす") });
      const svg = document.createElementNS(SVG, "svg");
      svg.setAttribute("viewBox", "0 0 10 6");
      svg.setAttribute("width", "10");
      svg.setAttribute("height", "6");
      svg.setAttribute("aria-hidden", "true");
      const chevron = document.createElementNS(SVG, "path");
      chevron.setAttribute("d", dir > 0 ? "M2 4.5L5 1.5L8 4.5" : "M2 1.5L5 4.5L8 1.5");
      svg.append(chevron);
      button.append(svg);
      let timer = 0;
      const stop = () => {
        clearTimeout(timer);
        timer = 0;
      };
      button.addEventListener("pointerdown", (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        field.commit();
        const step = () => field.set(field.value + dir * (e.shiftKey ? 10 : 1));
        step();
        const again = (delay) => {
          timer = setTimeout(() => {
            step();
            again(40);
          }, delay);
        };
        again(400);
        button.setPointerCapture(e.pointerId);
      });
      button.addEventListener("pointerup", stop);
      button.addEventListener("pointercancel", stop);
      button.addEventListener("lostpointercapture", stop);
      stepper.append(button);
    }
    field.row = [name, el("div", { class: "pma-size-field" }, input, stepper, el("span", { class: "pma-unit" }, "px"))];
    fields.push(field);
    return field;
  }
  const wf = sizeField(size[0], tr("幅"));
  const hf = sizeField(size[1], tr("高さ"));
  wf.other = hf;
  hf.other = wf;
  const w = wf.input;
  // 縦横比のリンク（鎖）。つないだときの比を保つ。
  const link = el("button", { type: "button", class: "pma-link", "aria-pressed": "false" });
  function paintLink() {
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "0 0 20 64");
    svg.setAttribute("width", "20");
    svg.setAttribute("height", "64");
    svg.setAttribute("aria-hidden", "true");
    const path = (d, cls) => {
      const p = document.createElementNS(SVG, "path");
      p.setAttribute("d", d);
      if (cls) p.setAttribute("class", cls);
      svg.append(p);
    };
    // かぎ括弧で幅・高さの 2 つをくくり、真ん中に鎖。外したら鎖を離して描く。
    path("M3 8H11V20M11 44V56H3", "bracket");
    if (linked) {
      path("M6 30V26a4 4 0 0 1 8 0v4M6 34v4a4 4 0 0 0 8 0v-4M10 27v10");
    } else {
      path("M6 27V23a4 4 0 0 1 8 0v4M6 37v4a4 4 0 0 0 8 0v-4");
    }
    link.replaceChildren(svg);
    link.classList.toggle("on", linked);
    link.setAttribute("aria-pressed", String(linked));
    link.title = linked ? tr("縦横比を固定しない") : tr("縦横比を固定");
  }
  link.addEventListener("click", () => {
    for (const f of fields) f.commit();
    linked = !linked;
    ratio = wf.value / hf.value;
    paintLink();
  });
  // 基準（元の絵を置く位置）。9 マスの一つを選ぶ。初めは中央。
  let anchor = [1, 1];
  // 矢印は右向きの形を回して使う（斜めも縦横も同じ長さ・太さ）。点は線の太さに合わせる。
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

  // プレビュー：窓が開いている間、キャンバスの表示を新しい大きさ・基準の位置で描く
  // （文書は変えない）。
  const previewBox = el("input", { type: "checkbox", checked: true });
  const previewCheck = el("label", { class: "sh-check" }, previewBox, tr("プレビュー"));
  function drawPreview() {
    if (!viewer) return;
    if (!previewBox.checked) {
      viewer.setResizePreview(null);
      return;
    }
    const [nw, nh] = [wf.value, hf.value];
    // 中央で割り切れない 1px は右・下の側（pma-core の Anchor::offset と同じ）。
    const offset = (p, from, to) => (p === 0 ? 0 : p === 1 ? Math.trunc((to - from) / 2) : to - from);
    viewer.setResizePreview({ width: nw, height: nh, dx: offset(anchor[0], size[0], nw), dy: offset(anchor[1], size[1], nh) });
  }
  previewBox.addEventListener("change", drawPreview);
  paintLink();
  drawPreview();

  const body = el("div", { class: "pma-resize" },
    ...wf.row, link,
    ...hf.row,
    el("span", { class: "sh-label" }, tr("基準")), grid,
    el("span", {}), previewCheck,
  );
  // 式を書いた欄で Enter を押したら、窓を閉じずに計算だけする（窓の Enter より先に受ける）。
  const onEnter = (e) => {
    if (e.key !== "Enter" || e.isComposing) return;
    const field = fields.find((f) => f.input === e.target);
    if (!field || !field.commit()) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    field.input.select();
  };
  document.addEventListener("keydown", onEnter, true);
  let ok;
  try {
    ok = await openDialog({
    title: tr("キャンバスサイズの変更"),
    body,
    buttons: [
      { label: tr("OK"), value: true, primary: true },
      { label: tr("キャンセル"), value: false, escape: true },
    ],
    initialFocus: () => w,
  });
  } finally {
    document.removeEventListener("keydown", onEnter, true);
    viewer?.setResizePreview(null);
  }
  if (!ok) return;
  for (const f of fields) f.commit();
  // 表示は document-changed（source が edit）で読み直す。
  await invoke("edit_resize_canvas", { width: wf.value, height: hf.value, anchor });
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
export function installEditOps({ applyRect: apply, viewer: canvasViewer }) {
  applyRect = apply;
  viewer = canvasViewer ?? null;
  window.addEventListener("pma-action", (e) => {
    const f = ACTIONS[e.detail?.id];
    if (!f) return;
    e.preventDefault();
    Promise.resolve(f()).catch((err) => notify(String(err)));
  });
}
