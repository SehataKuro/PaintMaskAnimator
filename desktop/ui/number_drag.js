// 【Group B】数の欄をドラッグで変える（どの数の欄も同じ動き）。
//
// - 欄（またはその名前）を左右にドラッグすると、1px で 1 刻み（欄の step）変わる。
//   Shift で 10 刻み、Ctrl（macOS は ⌃ か ⌘）で 1/10（10px 動かして 1 刻み。刻みより細かい
//   値にはしない）。途中でキーを変えたら、そこから数え直す（値が跳ばない）。
// - 欄にいないときは、押してすぐ離せば欄に入る（文字を打てる）。欄にいるときは文字の選択。
// - <input type="number"> は installNumberDrag() で全部に効く（一つずつ付けなくてよい）。
//   値を変えたら input、離したら change を送るので、欄の今までの受け口がそのまま動く。
// - 数の欄でないもの（キャンバスサイズの式の欄など）は attachDrag で付ける。

/// ドラッグ 1px あたりの刻みの数。
export function dragRate(e) {
  return e.shiftKey ? 10 : e.ctrlKey || e.metaKey ? 0.1 : 1;
}

/// target をドラッグして値を変える。
/// - get()：今の値（刻みの数ではなく値）
/// - set(value)：値を入れる（範囲に収めるのは set の側）
/// - step：1 刻みの大きさ
/// - input：押してすぐ離したときに入る欄（無ければ何もしない）
/// - always：欄にいるときもドラッグにする（名前など、文字を選ばない所）
/// - end()：離したとき（動かしたときだけ）
export function attachDrag(target, { get, set, step = 1, input = null, always = false, end = null }) {
  let start = null;
  target.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || input?.disabled) return;
    if (!always && input && document.activeElement === input) return;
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
    const v = start.value + Math.round((e.clientX - start.x) * rate) * step;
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

/// 刻みに合わせ、範囲に収める（小数の刻みでも 0.30000000000000004 のようにしない）。
function fit(input, v) {
  const step = Number(input.step) > 0 ? Number(input.step) : 1;
  const min = input.min === "" ? -Infinity : Number(input.min);
  const max = input.max === "" ? Infinity : Number(input.max);
  const digits = (String(step).split(".")[1] ?? "").length;
  const base = Number.isFinite(min) ? min : 0;
  const snapped = base + Math.round((v - base) / step) * step;
  return Number(Math.min(max, Math.max(min, snapped)).toFixed(digits));
}

const attached = new WeakSet();

/// 数の欄（<input type="number">）を押したときに、その欄へドラッグを付ける。
function claim(input) {
  if (attached.has(input)) return;
  attached.add(input);
  attachDrag(input, {
    input,
    step: Number(input.step) > 0 ? Number(input.step) : 1,
    get: () => Number(input.value) || 0,
    set: (v) => {
      const next = fit(input, v);
      if (String(next) === input.value) return;
      input.value = String(next);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    },
    end: () => input.dispatchEvent(new Event("change", { bubbles: true })),
  });
}

let installed = false;

/// 画面のすべての数の欄でドラッグを効かせる（後から作った欄にも）。
export function installNumberDrag(root = document) {
  if (installed) return;
  installed = true;
  // 押した瞬間に付けて、その押下をそのまま渡す。
  root.addEventListener(
    "pointerdown",
    (e) => {
      const input = e.target;
      if (!(input instanceof HTMLInputElement) || input.type !== "number" || attached.has(input)) return;
      claim(input);
      input.dispatchEvent(new PointerEvent("pointerdown", e));
      e.stopImmediatePropagation();
      e.preventDefault();
    },
    true,
  );
}
