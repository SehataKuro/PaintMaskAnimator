// 【アプリの外枠】窓（Qt の QMessageBox・QInputDialog・新規作成・メモ・バージョン情報）。
// ふだんは画面の中に重ねて出す（大きい窓は OS の別の窓にもできる：separateWindow）。
// Esc で閉じる、Enter で既定のボタン。

import { tr } from "./i18n.js";
import { nextPopoutLabel } from "./popout.js";
import { watchNumberFields } from "./number_field.js";

export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key.startsWith("on") && typeof value === "function") node.addEventListener(key.slice(2), value);
    else if (key === "style" && typeof value === "object") Object.assign(node.style, value);
    else if (value === true) node.setAttribute(key, "");
    else node.setAttribute(key, value);
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

// 開いている窓の数（キーの受け付けを止めるのに使う）。
let openCount = 0;
export function dialogOpen() {
  return openCount > 0;
}

/// 窓を開く。buttons は [{label, value, primary, escape}]。閉じたら押したボタンの value で解決する。
/// onKey は窓の中で押したキー（true を返せばそこで止める）。modal が false なら後ろも触れる。
/// separateWindow なら OS の別の窓に出す（主の窓の外へも動かせる。主の窓は閉じるまで触れない）。
/// 別の窓が開いている間に開いた窓は、その別の窓の中に出す（主の窓に出すと後ろに隠れる）。
export function openDialog({ title, body, buttons = [], modal = true, onClose, className = "", initialFocus, separateWindow = false }) {
  return new Promise((resolve) => {
    if (modal) openCount += 1;
    // 別の窓に出すときも、中身は主の窓の document で作り、窓が開いたら移す
    // （呼んだ側が開いてすぐ buttons[i].element を使えるように）。
    let doc = separateWindow ? null : hostDocument();
    let host = null;
    let blocker = null;
    const overlay = el("div", { class: "sh-overlay" });
    if (!modal) {
      overlay.style.background = "transparent";
      overlay.style.pointerEvents = "none";
    }
    const box = el("div", { class: `sh-dialog ${className}`, role: "dialog", "aria-label": title });
    box.style.pointerEvents = "auto";
    const head = el("div", { class: "sh-dialog-title" }, title);
    const content = el("div", { class: "sh-dialog-body" }, body);
    box.append(head, content);
    let finished = false;
    const close = (value) => {
      if (finished) return;
      finished = true;
      if (modal) openCount -= 1;
      overlay.remove();
      doc?.removeEventListener("keydown", onKeydown, true);
      if (separateWindow) {
        blocker?.remove();
        if (host) {
          const index = hosts.indexOf(host);
          if (index >= 0) hosts.splice(index, 1);
          host.closing = true;
          invoke("close_window", { label: host.label }).catch(() => {});
        }
      }
      onClose?.(value);
      resolve(value);
    };
    if (buttons.length) {
      const row = el("div", { class: "sh-dialog-buttons" });
      for (const b of buttons) {
        const button = el("button", { type: "button", class: b.primary ? "primary" : "" }, b.label);
        button.addEventListener("click", async () => {
          if (b.validate && !(await b.validate())) return;
          close(b.value);
        });
        row.append(button);
        b.element = button;
      }
      box.append(row);
    }
    const escapeValue = buttons.find((b) => b.escape)?.value ?? null;
    const primary = buttons.find((b) => b.primary);
    function onKeydown(e) {
      if (!box.isConnected) return;
      // キーを覚えている欄（ショートカット設定）は Esc・Enter も覚える。
      if (e.target?.classList?.contains("sh-key-edit")) return;
      // 上に別の窓が重なっていれば、そちらが受ける。
      const top = [...doc.querySelectorAll(".sh-overlay")].pop();
      if (top !== overlay && top?.style.pointerEvents !== "none") return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close(escapeValue);
      } else if (e.key === "Enter" && primary && !(e.target instanceof HTMLTextAreaElement) && !e.isComposing) {
        if (e.target instanceof HTMLButtonElement) return;
        e.preventDefault();
        e.stopPropagation();
        primary.element.click();
      }
    }
    overlay.append(box);
    const focusFirst = () => {
      const focus = initialFocus?.() ?? primary?.element ?? box.querySelector("input, select, textarea, button");
      focus?.focus();
      if (focus instanceof HTMLInputElement) focus.select();
    };
    box.close = close;
    if (!separateWindow) {
      doc.addEventListener("keydown", onKeydown, true);
      doc.body.append(overlay);
      moveInside(head, box);
      focusFirst();
      return;
    }
    // 主の窓は、別の窓を閉じるまで触れないようにする（Qt のモーダルな窓と同じ）。
    if (modal) {
      blocker = el("div", { class: "sh-overlay sh-blocker" });
      // 主の窓を押したら、別の窓を前に出す。
      blocker.addEventListener("pointerdown", () => {
        if (host) TauriWindow.Window.getByLabel(host.label).then((win) => win?.setFocus()).catch(() => {});
      });
      document.body.append(blocker);
    }
    openHost(title)
      .then(async (opened) => {
        if (finished) {
          invoke("close_window", { label: opened.label }).catch(() => {});
          return;
        }
        host = opened;
        hosts.push(host);
        doc = host.doc;
        doc.addEventListener("keydown", onKeydown, true);
        // OS の操作（Alt+F4 など）で閉じたら、やめたのと同じ。
        host.window.addEventListener("pagehide", () => {
          if (!host.closing) close(escapeValue);
        });
        doc.body.append(overlay);
        moveWindow(head, host);
        // 大きさ・場所を決められなくても、窓はそのまま使える。
        await fitHost(host, box, title).catch((error) => console.warn("openDialog: fit", error));
        focusFirst();
      })
      .catch((error) => {
        // 別の窓を開けなければ、これまでどおり主の窓の中に出す。
        console.warn("openDialog: separate window", error);
        if (finished) return;
        separateWindow = false;
        blocker?.remove();
        doc = document;
        doc.addEventListener("keydown", onKeydown, true);
        doc.body.append(overlay);
        moveInside(head, box);
        focusFirst();
      });
  });
}

/// 題名をドラッグして、窓の中で動かす。
function moveInside(head, box) {
  let drag = null;
  head.addEventListener("pointerdown", (e) => {
    const r = box.getBoundingClientRect();
    drag = { x: e.clientX - r.left, y: e.clientY - r.top };
    head.setPointerCapture(e.pointerId);
  });
  head.addEventListener("pointermove", (e) => {
    if (!drag) return;
    box.style.position = "fixed";
    box.style.left = `${Math.max(0, e.clientX - drag.x)}px`;
    box.style.top = `${Math.max(0, e.clientY - drag.y)}px`;
  });
  head.addEventListener("pointerup", () => (drag = null));
}

// ---- OS の別の窓に出すダイアログ ----

const { invoke } = window.__TAURI__.core;
const TauriWindow = window.__TAURI__.window;
const PhysicalPosition = window.__TAURI__.dpi?.PhysicalPosition ?? TauriWindow.PhysicalPosition;

// 開いている別の窓（開いた順）。{label, window, doc, closing}
const hosts = [];

/// 窓を出す document：別の窓が開いていれば、いちばん後に開いた別の窓。
function hostDocument() {
  return hosts[hosts.length - 1]?.doc ?? document;
}

/// 別の窓を開き、中身を入れられるようになるまで待つ。窓は Rust の on_new_window が
/// popout.html で開く（パネルの別の窓と同じ。枠は無く、題名の帯は窓の題名の部分）。
async function openHost(title) {
  const label = nextPopoutLabel();
  const child = window.open("/popout.html", label, "width=640,height=480");
  if (!child) throw new Error("window.open");
  for (let i = 0; i < 200; i++) {
    const doc = child.document;
    if (doc?.readyState === "complete" && doc.body?.classList.contains("popout")) break;
    await new Promise((r) => setTimeout(r, 25));
  }
  const doc = child.document;
  if (!doc?.body?.classList.contains("popout")) throw new Error("popout.html did not load");
  doc.title = title;
  doc.body.classList.add("sh-window");
  // 主の窓と同じテーマ。画面が head に足した <style>（書き出しの窓の見た目など）も写す。
  const from = document.documentElement;
  doc.documentElement.dataset.theme = from.dataset.theme ?? "";
  doc.documentElement.dataset.platform = from.dataset.platform ?? "";
  doc.documentElement.style.cssText = from.style.cssText;
  for (const style of document.head.querySelectorAll("style")) doc.head.append(style.cloneNode(true));
  // WebView の既定の右クリックのメニューは出さない（layout.js の blockBrowserMenu と同じ）。
  doc.addEventListener("contextmenu", (e) => e.preventDefault());
  watchNumberFields(doc);
  return { label, window: child, doc, closing: false };
}

/// 別の窓を中身の大きさにし、主の窓の中央（画面からはみ出すなら画面の中）へ置く。
/// 中身が画面より大きければ画面の大きさまでにし、中身の欄をスクロールにする。
async function fitHost(host, box, title) {
  const win = await TauriWindow.Window.getByLabel(host.label);
  const main = TauriWindow.getCurrentWindow();
  const [origin, size, scale, monitor] = await Promise.all([
    main.outerPosition(), main.outerSize(), main.scaleFactor(), TauriWindow.currentMonitor(),
  ]);
  const area = monitor ? (monitor.workArea ?? { position: monitor.position, size: monitor.size }) : null;
  const r = box.getBoundingClientRect();
  let width = Math.ceil(r.width);
  let height = Math.ceil(r.height);
  if (area) {
    width = Math.min(width, Math.floor(area.size.width / scale));
    height = Math.min(height, Math.floor(area.size.height / scale));
  }
  box.classList.add("sh-fitted");
  await invoke("shape_window", { label: host.label, width, height, title: `${title} — PaintMaskAnimator` });
  if (!win) return;
  const w = width * scale;
  const h = height * scale;
  let x = origin.x + (size.width - w) / 2;
  let y = origin.y + (size.height - h) / 2;
  if (area) {
    x = Math.min(Math.max(x, area.position.x), area.position.x + area.size.width - w);
    y = Math.min(Math.max(y, area.position.y), area.position.y + area.size.height - h);
  }
  await win.setPosition(new PhysicalPosition(Math.round(x), Math.round(y)));
  await win.setFocus().catch(() => {});
}

/// 題名をドラッグして、別の窓そのものを動かす（窓に枠が無いので、題名が題名の帯）。
function moveWindow(head, host) {
  head.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    head.setPointerCapture(e.pointerId);
    const start = { x: e.screenX, y: e.screenY };
    let info = null;
    let last = null;
    let frame = 0;
    const apply = () => {
      frame = 0;
      if (!info || !last) return;
      const dx = (last.screenX - start.x) * info.scale;
      const dy = (last.screenY - start.y) * info.scale;
      info.win.setPosition(new PhysicalPosition(Math.round(info.pos.x + dx), Math.round(info.pos.y + dy))).catch(() => {});
    };
    (async () => {
      const win = await TauriWindow.Window.getByLabel(host.label);
      if (!win) return;
      const [scale, pos] = await Promise.all([win.scaleFactor(), win.outerPosition()]);
      info = { win, scale, pos };
      if (last) apply();
    })();
    const move = (ev) => {
      last = ev;
      if (!frame) frame = requestAnimationFrame(apply);
    };
    const up = () => {
      head.removeEventListener("pointermove", move);
      head.removeEventListener("pointerup", up);
      head.removeEventListener("pointercancel", up);
      if (frame) cancelAnimationFrame(frame);
      apply();
    };
    head.addEventListener("pointermove", move);
    head.addEventListener("pointerup", up);
    head.addEventListener("pointercancel", up);
  });
}

/// 知らせ・確かめ（QMessageBox）。buttons は [[label, value, primary?]]。最後のボタンが Esc。
export function message(title, text, buttons = [[tr("OK"), true, true]], escapeValue) {
  const list = buttons.map(([label, value, primary]) => ({ label, value, primary }));
  const esc = list.find((b) => b.value === escapeValue) ?? list[list.length - 1];
  esc.escape = true;
  return openDialog({ title, body: el("div", { class: "sh-message" }, text), buttons: list });
}

/// はい／いいえ（QMessageBox.question）。
export function ask(title, text) {
  return message(title, text, [[tr("はい"), true, true], [tr("いいえ"), false]], false);
}

/// 文字を1つ尋ねる（QInputDialog.getText）。キャンセルなら null。
export async function prompt(title, label, text = "") {
  const input = el("input", { type: "text", value: text, style: { width: "260px" } });
  const body = el("div", { class: "sh-form" }, el("span", { class: "sh-label" }, label), input);
  const ok = await openDialog({
    title,
    body,
    buttons: [
      { label: tr("OK"), value: true, primary: true },
      { label: tr("キャンセル"), value: false, escape: true },
    ],
    initialFocus: () => input,
  });
  return ok ? input.value : null;
}

/// 新規作成（Qt の NewDocumentDialog）。決めたら {width, height, paper}、やめたら null。
export async function newDocumentDialog({ width, height, papers, lastPaper }) {
  const MAX = 16384;
  const sizes = new Map(papers.filter((p) => p.size).map((p) => [p.id, p.size]));
  const paper = el("select", {
    title: tr("選んだ画像を、一番下の下書きレイヤーとして入れます。用紙は 環境設定 › 新規キャンバス で登録します。"),
  });
  paper.append(el("option", { value: "" }, tr("なし")));
  for (const p of papers) {
    if (!p.size) continue;
    paper.append(el("option", { value: p.id }, `${p.name}（${p.size[0]}×${p.size[1]}）`));
  }
  paper.value = sizes.has(lastPaper) ? lastPaper : "";
  const fitBox = el("input", { type: "checkbox", checked: true });
  const fit = el("label", { class: "sh-check" }, fitBox, tr("キャンバスサイズを用紙に合わせる"));
  const spin = (value) => el("input", { type: "number", min: "64", max: String(MAX), step: "1", value: String(value), style: { width: "110px" } });
  const w = spin(width);
  const h = spin(height);
  let manual = [width, height];
  const sync = () => {
    const size = sizes.get(paper.value);
    fitBox.disabled = !size;
    const fitted = Boolean(size) && fitBox.checked;
    if (fitted) {
      if (!w.disabled) manual = [Number(w.value), Number(h.value)];
      w.value = String(size[0]);
      h.value = String(size[1]);
    } else if (w.disabled) {
      w.value = String(manual[0]);
      h.value = String(manual[1]);
    }
    w.disabled = fitted;
    h.disabled = fitted;
  };
  paper.addEventListener("change", sync);
  fitBox.addEventListener("change", sync);
  sync();
  const body = el("div", { class: "sh-form" },
    el("span", { class: "sh-label" }, tr("レイアウト用紙")), paper,
    el("span"), fit,
    el("span", { class: "sh-label" }, tr("幅")), w,
    el("span", { class: "sh-label" }, tr("高さ")), h,
  );
  const ok = await openDialog({
    title: tr("新規作成"),
    body,
    buttons: [
      { label: tr("OK"), value: true, primary: true },
      { label: tr("キャンセル"), value: false, escape: true },
    ],
    initialFocus: () => (w.disabled ? paper : w),
  });
  if (!ok) return null;
  const clamp = (v) => Math.max(64, Math.min(MAX, Math.round(Number(v) || 64)));
  return { width: clamp(w.value), height: clamp(h.value), paper: paper.value || null };
}

/// メモ（Qt の MemoWindow）。後ろを触れる窓。書くたびに onChange。
let memoBox = null;
export function memoWindow({ text, onChange }) {
  if (memoBox?.isConnected) {
    memoBox.querySelector("textarea").focus();
    return;
  }
  const editor = el("textarea", { placeholder: tr("例：3コマ目のタイミング要確認"), spellcheck: "false" });
  editor.value = text;
  editor.addEventListener("input", () => onChange(editor.value));
  const note = el("div", { class: "sh-hint", style: { marginBottom: "8px", gridColumn: "auto" } },
    tr("カット袋やシートのメモ欄として使えます。プロジェクトに保存され、カットフォルダー書き出しではタイムシートの隣へ {name} として出ます。", { name: "_memo.txt" }));
  const body = el("div", { class: "sh-memo" }, note, editor);
  openDialog({
    title: tr("メモ"),
    body,
    modal: false,
    buttons: [{ label: tr("閉じる"), value: null, escape: true }],
    initialFocus: () => editor,
  });
  memoBox = editor.closest(".sh-dialog");
}

/// メモの窓を、開いた作品のメモに合わせる（開いていれば）。
export function updateMemoWindow(text) {
  const editor = memoBox?.isConnected ? memoBox.querySelector("textarea") : null;
  if (editor && editor.value !== text) editor.value = text;
}

/// バージョン情報（Qt の show_about_dialog）。リンクは shell の open_url で開く。
export function aboutDialog({ appName, displayName, repo, openUrl }) {
  const link = (href, text) => {
    const a = el("a", { href: "#" }, text ?? href);
    a.addEventListener("click", (e) => {
      e.preventDefault();
      openUrl(href);
    });
    return a;
  };
  const p = (...children) => el("p", {}, ...children);
  const body = el("div", { class: "sh-message", style: { whiteSpace: "normal", maxWidth: "520px" } },
    el("h3", {}, displayName),
    p("Copyright © 2026 PaintMaskAnimator contributors"),
    p(tr("本ソフトウェアは Apache License 2.0 のもとで配布されています。商用・非商用を問わず、自由に利用・改変・再配布できます。")),
    p(tr("本ソフトウェアは「現状有姿」で提供され、明示黙示を問わずいかなる保証もありません。詳細はライセンス全文を参照してください。")),
    p(tr("ライセンス全文: "), link("https://www.apache.org/licenses/LICENSE-2.0", "Apache License 2.0"), el("br"),
      tr("ソースコード: "), link(repo)),
    p(el("b", {}, tr("サードパーティコンポーネント")), el("br"),
      "Tauri — Apache-2.0 / MIT", el("br"),
      "dockview-core — MIT", el("br"),
      "tauri-plugin-dialog — Apache-2.0 / MIT（rfd — MIT）", el("br"),
      tr("ほか Rust の crate（MIT・Apache-2.0・MPL-2.0 など）。一覧とライセンス全文は、配布物に同梱の THIRD_PARTY_LICENSES.md（macOS はアプリの Contents/Resources、Windows はインストール先のフォルダー）を参照してください。")),
  );
  return openDialog({
    title: tr("{app} について", { app: appName }),
    body,
    buttons: [{ label: tr("OK"), value: true, primary: true, escape: true }],
  });
}

/// 短い知らせ（数秒で消える）。
let toastTimer = 0;
export function toast(text) {
  let node = document.querySelector(".sh-toast");
  if (!node) {
    node = el("div", { class: "sh-toast" });
    document.body.append(node);
  }
  node.textContent = text;
  node.style.opacity = "1";
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (node.style.opacity = "0"), 2600);
}
