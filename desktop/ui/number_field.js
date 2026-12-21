// 【Group B】数の欄（どの数の欄も同じ動き）。
//
// 画面に出た <input type="number"> は installNumberFields() が自動で作り替える（一つずつ
// 付けなくてよい）。各欄の min・max・step と、input・change の受け口はそのまま使える。
// - 式：「*2」「/2」「+100」「1920*2」などを書いて確定（Enter・欄を離れる）すると計算する
//   （size_expr.js）。式のときの Enter は窓を閉じずに計算だけ。数字だけなら今までどおり。
// - ↑↓キーと欄の中の上下の矢印ボタン：1 刻み（欄の step）、Shift で 10 刻み。ボタンは
//   押し続けると繰り返す。
// - ドラッグ：欄（や attachDrag を付けた名前）を左右に動かすと 1px で 1 刻み、Shift で 10 刻み、
//   Ctrl（macOS は ⌃ か ⌘）で 1/10（10px 動かして 1 刻み。刻みより細かい値にはしない）。
//   途中でキーを変えたら、そこから数え直す（値が跳ばない）。欄にいないときは、押してすぐ
//   離せば欄に入る。欄にいるときは文字の選択。
// 式を書けるように、欄は文字の欄（type="text"、class "pma-number"）に変える。CSS は
// input[type="number"] と input.pma-number の両方に当てる。

import { evalExpression } from "./size_expr.js";

/// ドラッグ 1px あたりの刻みの数。
export function dragRate(e) {
  return e.shiftKey ? 10 : e.ctrlKey || e.metaKey ? 0.1 : 1;
}

/// target をドラッグして値を変える。
/// - get()：今の値・set(value)：値を入れる（範囲に収めるのは set の側）・step：1 刻みの大きさ
/// - input：押してすぐ離したときに入る欄・always：欄にいるときもドラッグにする（名前など）
/// - end()：動かして離したとき
export function attachDrag(target, { get, set, step = 1, input = null, always = false, end = null }) {
  let start = null;
  target.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || input?.disabled) return;
    if (!always && input && input.ownerDocument.activeElement === input) return;
    e.preventDefault();
    start = { x: e.clientX, value: get(), rate: dragRate(e), moved: false };
    target.setPointerCapture?.(e.pointerId);
  });
  target.addEventListener("pointermove", (e) => {
    if (!start) return;
    if (!start.moved && Math.abs(e.clientX - start.x) < 3) return;
    if (!start.moved) {
      start.moved = true;
      input?.blur();
    }
    const rate = dragRate(e);
    if (rate !== start.rate) Object.assign(start, { x: e.clientX, value: get(), rate });
    const v = start.value + Math.round((e.clientX - start.x) * rate) * (typeof step === "function" ? step() : step);
    if (v !== get()) set(v);
  });
  const finish = () => {
    if (!start) return;
    const moved = start.moved;
    start = null;
    if (moved) end?.();
    else if (input) {
      input.focus();
      input.select?.();
    }
  };
  target.addEventListener("pointerup", finish);
  target.addEventListener("pointercancel", () => (start = null));
  // macOS の ⌃ クリックで出るメニューは出さない。
  target.addEventListener("contextmenu", (e) => e.preventDefault());
}

// ---------------------------------------------------------------------------
// 数の欄
// ---------------------------------------------------------------------------

const PLAIN = /^\s*-?(\d+\.?\d*|\.\d+)\s*$/;
const SVG = "http://www.w3.org/2000/svg";

const stepOf = (input) => (Number(input.getAttribute("step")) > 0 ? Number(input.getAttribute("step")) : 1);
const digitsOf = (input) => (String(stepOf(input)).split(".")[1] ?? "").length;
function bounds(input) {
  const min = input.getAttribute("min");
  const max = input.getAttribute("max");
  return [min === null || min === "" ? -Infinity : Number(min), max === null || max === "" ? Infinity : Number(max)];
}
const valueOf = (input) => {
  const v = Number(input.value);
  return Number.isFinite(v) && input.value.trim() !== "" ? v : Math.max(0, bounds(input)[0]);
};

/// 範囲に収め、刻みの桁にそろえる（0.30000000000000004 のようにしない）。snap なら刻みにも合わせる。
function fit(input, v, snap) {
  const [min, max] = bounds(input);
  const step = stepOf(input);
  let out = v;
  if (snap) {
    const base = Number.isFinite(min) ? min : 0;
    out = base + Math.round((out - base) / step) * step;
  }
  return Number(Math.min(max, Math.max(min, out)).toFixed(digitsOf(input)));
}

/// 欄に値を入れて、input（と change）を送る。変わらなければ何もしない。
export function setNumber(input, v, { snap = true, change = false } = {}) {
  const next = String(fit(input, v, snap));
  if (next === input.value) return false;
  input.value = next;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  if (change) input.dispatchEvent(new Event("change", { bubbles: true }));
  return true;
}

/// 欄の文字が式なら計算して入れる。計算できなければ元の値へ戻す。式だったら true。
function commit(input) {
  const text = input.value;
  if (PLAIN.test(text) || text.trim() === "") return false;
  const v = evalExpression(text, input.dataset.pmaLast === undefined ? NaN : Number(input.dataset.pmaLast));
  input.value = v === null ? input.dataset.pmaLast ?? "" : String(fit(input, v, false));
  if (v !== null) input.dispatchEvent(new Event("input", { bubbles: true }));
  return true;
}

function stepper(input) {
  const box = document.createElement("span");
  box.className = "pma-stepper";
  for (const dir of [1, -1]) {
    const button = document.createElement("button");
    button.type = "button";
    button.tabIndex = -1;
    button.setAttribute("aria-hidden", "true");
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "0 0 10 6");
    svg.setAttribute("width", "8");
    svg.setAttribute("height", "5");
    const chevron = document.createElementNS(SVG, "path");
    chevron.setAttribute("d", dir > 0 ? "M2 4.5L5 1.5L8 4.5" : "M2 1.5L5 4.5L8 1.5");
    svg.append(chevron);
    button.append(svg);
    let timer = 0;
    let stepped = false;
    const stop = () => {
      clearTimeout(timer);
      timer = 0;
      if (stepped) input.dispatchEvent(new Event("change", { bubbles: true }));
      stepped = false;
    };
    button.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || input.disabled || input.readOnly) return;
      e.preventDefault();
      commit(input);
      const step = () => {
        if (setNumber(input, valueOf(input) + dir * stepOf(input) * (e.shiftKey ? 10 : 1))) stepped = true;
        input.dataset.pmaLast = input.value;
      };
      step();
      // 押し続けると、少し待ってから速く繰り返す。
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
    button.addEventListener("lostpointercapture", () => timer && stop());
    box.append(button);
  }
  return box;
}

const enhanced = new WeakSet();

/// 数の欄を作り替える（式・↑↓・矢印ボタン・ドラッグ）。何度呼んでもよい。
export function enhanceNumberInput(input) {
  if (enhanced.has(input)) return;
  enhanced.add(input);
  const focused = input.ownerDocument.activeElement === input;
  input.type = "text";
  input.inputMode = "decimal";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.classList.add("pma-number");
  input.dataset.pmaLast = input.value;
  // 欄の中の右に矢印ボタンを重ねる（欄の幅は変えない）。
  const wrap = document.createElement("span");
  wrap.className = "pma-num";
  if (input.parentNode) input.replaceWith(wrap);
  wrap.append(input, stepper(input));
  if (focused) {
    input.focus();
    input.select();
  }
  // 式を打っている途中は、欄の受け口へ input を渡さない（数字だけなら今までどおり）。
  wrap.addEventListener(
    "input",
    (e) => {
      if (e.target !== input) return;
      if (PLAIN.test(input.value)) input.dataset.pmaLast = input.value;
      else if (input.value.trim() !== "") e.stopImmediatePropagation();
    },
    true,
  );
  // 確定したら、受け口が読む前に式を計算しておく。
  wrap.addEventListener(
    "change",
    (e) => {
      if (e.target !== input) return;
      commit(input);
      input.dataset.pmaLast = input.value;
    },
    true,
  );
  input.addEventListener("focus", () => (input.dataset.pmaLast = input.value));
  input.addEventListener("keydown", (e) => {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    if (input.readOnly) return;
    e.preventDefault();
    commit(input);
    setNumber(input, valueOf(input) + (e.key === "ArrowUp" ? 1 : -1) * stepOf(input) * (e.shiftKey ? 10 : 1), { change: true });
    input.dataset.pmaLast = input.value;
    input.select();
  });
  attachDrag(input, {
    input,
    step: () => stepOf(input),
    get: () => valueOf(input),
    set: (v) => setNumber(input, v),
    end: () => {
      input.dataset.pmaLast = input.value;
      input.dispatchEvent(new Event("change", { bubbles: true }));
    },
  });
}

/// 名前（「幅」など）をつまんで、その欄の値をドラッグで変える。
export function attachLabelDrag(label, input) {
  label.classList.add("pma-scrub");
  attachDrag(label, {
    input,
    always: true,
    step: () => stepOf(input),
    get: () => (commit(input), valueOf(input)),
    set: (v) => setNumber(input, v),
    end: () => {
      input.dataset.pmaLast = input.value;
      input.dispatchEvent(new Event("change", { bubbles: true }));
    },
  });
}

// 数の欄を作り替えている document（主の窓と、別の窓に出したダイアログ）。
const installed = new WeakSet();

/// 画面に出るすべての数の欄を作り替える（後から作った欄にも）。
export function installNumberFields(root = document.body) {
  watchNumberFields(root.ownerDocument ?? document, root);
}

/// `doc` の数の欄を作り替える（後から作った欄にも）。別の窓に出したダイアログの
/// document でも呼ぶ（dialogs.js）。同じ document には一度だけ。
export function watchNumberFields(doc, root = doc.body) {
  if (installed.has(doc)) return;
  installed.add(doc);
  const scan = (node) => {
    if (node instanceof HTMLInputElement) {
      if (node.type === "number") enhanceNumberInput(node);
    } else if (node.querySelectorAll) {
      for (const input of node.querySelectorAll('input[type="number"]')) enhanceNumberInput(input);
    }
  };
  scan(root);
  new MutationObserver((records) => {
    for (const r of records) for (const node of r.addedNodes) scan(node);
  }).observe(root, { childList: true, subtree: true });
  // 式を書いた欄の Enter は計算だけにする（窓の Enter より先に受ける）。
  doc.addEventListener(
    "keydown",
    (e) => {
      const input = e.target;
      if (e.key !== "Enter" || e.isComposing || !(input instanceof HTMLInputElement) || !enhanced.has(input)) return;
      if (!commit(input)) return;
      input.dataset.pmaLast = input.value;
      input.dispatchEvent(new Event("change", { bubbles: true }));
      e.preventDefault();
      e.stopImmediatePropagation();
      input.select();
    },
    true,
  );
}
