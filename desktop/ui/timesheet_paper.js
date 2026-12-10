// 紙のタイムシートのパネル（timesheet_paper.rs）。
//
// 今のシートを Clip2xdts と同じ紙の形で見せる（Rust が PNG に描く）。
// - 紙を押すと、そのコマ・レイヤーへ移る（タイムラインのセルを押したのと同じ）。
// - CELL（動画）欄に書ける：数字で書き始めて Enter（今ある絵番号だけ）、x で ×、
//   Delete・Backspace でそのコマの絵の区切りを消す。書いたら 1 コマ下へ進む。
// - ↑↓ でコマ、←→ でレイヤーを移る。
// - コピー：見えている紙 1 枚を画像で、またはシート全体を表の文字（タブ区切り）で。
// - 書き出し：PNG（1 枚ずつ）・PDF・表の文字（TSV）。
// 紙の色・レイアウトは環境設定の「タイムシート」。変わったら（paper-settings-changed）描き直す。
// 文書が変わると（document-changed）描き直す。今のコマの行と選んでいる欄に印を付ける。

import { tr } from "./i18n.js";

const el = (tag, props = {}, ...children) => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};

export function createTimesheetPaperPanel({ invoke, listen }) {
  const root = el("div", { className: "tp-panel", tabIndex: 0 });
  const zoomOut = el("button", { type: "button", className: "tp-btn", title: tr("縮小") }, "−");
  const zoomIn = el("button", { type: "button", className: "tp-btn", title: tr("拡大") }, "＋");
  const fit = el("button", { type: "button", className: "tp-btn", title: tr("幅に合わせる") }, tr("幅に合わせる"));
  const copy = el("button", { type: "button", className: "tp-btn", title: tr("クリップボードへコピー") }, tr("コピー") + " ▾");
  const save = el("button", { type: "button", className: "tp-btn", title: tr("タイムシートを書き出す") }, tr("書き出し") + " ▾");
  const status = el("span", { className: "tp-status" });
  const bar = el("div", { className: "tp-bar" }, zoomOut, zoomIn, fit, copy, save, status);
  const scroll = el("div", { className: "tp-scroll" });
  const sheet = el("div", { className: "tp-sheet" });
  const row = el("div", { className: "tp-row" });
  const cell = el("div", { className: "tp-cell" });
  const editor = el("input", { className: "tp-editor", type: "text", spellcheck: false });
  sheet.append(row, cell, editor);
  scroll.append(sheet);
  root.append(bar, scroll);

  let view = null; // { count, width, height }
  let pages = []; // { box, img, url }
  let scale = 0; // 0：幅に合わせる
  let current = { layer: 0, frame: 0 };
  let editing = false;

  const say = (text, error = false) => {
    status.textContent = text ?? "";
    status.classList.toggle("error", error);
  };
  const shownScale = () => scale || Math.max(0.2, (scroll.clientWidth - 16) / (view?.width || 1));

  function layoutPages() {
    if (!view) return;
    const s = shownScale();
    for (const page of pages) {
      page.box.style.width = `${view.width * s}px`;
      page.box.style.height = `${view.height * s}px`;
    }
    placeMarks();
  }

  // ---- 描く ----
  let rendering = false;
  let renderAgain = false;
  async function render() {
    if (rendering) {
      renderAgain = true;
      return;
    }
    rendering = true;
    try {
      do {
        renderAgain = false;
        view = await invoke("paper_render");
        while (pages.length > view.count) {
          const page = pages.pop();
          page.box.remove();
          URL.revokeObjectURL(page.url);
        }
        while (pages.length < view.count) {
          const img = el("img", { className: "tp-page", draggable: false, alt: "" });
          const box = el("div", { className: "tp-page-box" }, img);
          box.dataset.page = String(pages.length);
          sheet.insertBefore(box, row);
          pages.push({ box, img, url: "" });
        }
        for (const [i, page] of pages.entries()) {
          const bytes = await invoke("paper_page", { page: i });
          const url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
          page.img.src = url;
          if (page.url) URL.revokeObjectURL(page.url);
          page.url = url;
        }
        layoutPages();
        say("");
      } while (renderAgain);
    } catch (e) {
      say(String(e), true);
    } finally {
      rendering = false;
    }
  }

  // ---- 今のコマ・選んでいる欄の印 ----
  async function placeMarks() {
    if (!view) return;
    const marks = await invoke("paper_marks", current).catch(() => null);
    const s = shownScale();
    const put = (node, place) => {
      if (!place || !pages[place.page]) {
        node.style.display = "none";
        return;
      }
      const top = pages[place.page].box.offsetTop;
      const left = pages[place.page].box.offsetLeft;
      Object.assign(node.style, {
        display: "",
        left: `${left + place.x * s}px`,
        top: `${top + place.y * s}px`,
        width: `${place.width * s}px`,
        height: `${place.height * s}px`,
      });
    };
    put(row, marks?.[0]);
    put(cell, marks?.[1]);
    put(editor, editing ? marks?.[1] : null);
  }

  function reveal() {
    if (cell.style.display === "none") return;
    const top = cell.offsetTop;
    const bottom = top + cell.offsetHeight;
    if (top < scroll.scrollTop + 8) scroll.scrollTop = top - 40;
    else if (bottom > scroll.scrollTop + scroll.clientHeight - 8) scroll.scrollTop = bottom - scroll.clientHeight + 40;
  }

  async function follow() {
    try {
      const v = await invoke("timeline_view");
      if (!v?.loaded) return;
      current = { layer: v.active_layer, frame: v.current_column ?? 0 };
      await placeMarks();
      reveal();
    } catch {
      // 作品が無いときなど。
    }
  }

  // ---- 押す ----
  sheet.addEventListener("pointerdown", async (e) => {
    if (e.button !== 0 || e.target === editor) return;
    const box = e.target.closest?.(".tp-page-box");
    if (!box) return;
    commitEdit(false);
    const r = box.getBoundingClientRect();
    const s = shownScale();
    const hit = await invoke("paper_hit", {
      page: Number(box.dataset.page),
      x: Math.floor((e.clientX - r.left) / s),
      y: Math.floor((e.clientY - r.top) / s),
    });
    root.focus({ preventScroll: true });
    if (!hit) return;
    await go(hit.layer, hit.frame);
  });

  async function go(layer, frame) {
    current = { layer: Math.max(0, layer), frame: Math.max(0, frame) };
    try {
      await invoke("paper_select", current);
    } catch (e) {
      say(String(e), true);
    }
    await placeMarks();
    reveal();
  }

  // ---- 書く ----
  function startEdit(text) {
    editing = true;
    editor.value = text;
    placeMarks().then(() => {
      editor.focus();
      editor.setSelectionRange(editor.value.length, editor.value.length);
    });
  }
  async function write(text) {
    const { layer, frame } = current;
    try {
      const message = await invoke("paper_write", { layer, frame, text });
      say(message ?? "");
      await go(layer, frame + 1);
    } catch (e) {
      say(String(e), true);
    }
  }
  function commitEdit(apply) {
    if (!editing) return;
    editing = false;
    editor.style.display = "none";
    const text = editor.value.trim();
    root.focus({ preventScroll: true });
    if (apply && text) write(text);
  }
  editor.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") {
      e.preventDefault();
      commitEdit(true);
    } else if (e.key === "Escape") {
      e.preventDefault();
      commitEdit(false);
    }
  });
  editor.addEventListener("blur", () => commitEdit(false));

  root.addEventListener("keydown", (e) => {
    if (e.target === editor || e.ctrlKey || e.metaKey || e.altKey) return;
    const { layer, frame } = current;
    let action = null;
    if (/^[0-9]$/.test(e.key)) action = () => startEdit(e.key);
    else if (e.key === "x" || e.key === "X") action = () => write("×");
    else if (e.key === "Delete" || e.key === "Backspace") action = () => write("");
    else if (e.key === "ArrowDown" || e.key === "Enter") action = () => go(layer, frame + 1);
    else if (e.key === "ArrowUp") action = () => go(layer, frame - 1);
    else if (e.key === "ArrowLeft") action = () => go(layer - 1, frame);
    else if (e.key === "ArrowRight") action = () => go(layer + 1, frame);
    if (action) {
      e.preventDefault();
      e.stopPropagation();
      action();
    }
  });

  // ---- 大きさ ----
  const setScale = (next) => {
    const anchor = scroll.scrollTop / Math.max(1, scroll.scrollHeight);
    scale = next;
    layoutPages();
    scroll.scrollTop = anchor * scroll.scrollHeight;
  };
  zoomIn.addEventListener("click", () => setScale(Math.min(3, shownScale() * 1.2)));
  zoomOut.addEventListener("click", () => setScale(Math.max(0.2, shownScale() / 1.2)));
  fit.addEventListener("click", () => setScale(0));
  scroll.addEventListener("wheel", (e) => {
    if (!(e.ctrlKey || e.metaKey)) return;
    e.preventDefault();
    setScale(Math.min(3, Math.max(0.2, shownScale() * (e.deltaY < 0 ? 1.1 : 1 / 1.1))));
  }, { passive: false });
  new ResizeObserver(() => {
    if (!scale) layoutPages();
  }).observe(scroll);

  // ---- コピー・書き出し ----
  // いちばん広く見えている紙（画像でコピーするのはこの 1 枚）。
  function visiblePage() {
    const top = scroll.scrollTop;
    const bottom = top + scroll.clientHeight;
    let best = 0;
    let most = -1;
    for (const [i, page] of pages.entries()) {
      const shown = Math.min(bottom, page.box.offsetTop + page.box.offsetHeight) - Math.max(top, page.box.offsetTop);
      if (shown > most) {
        most = shown;
        best = i;
      }
    }
    return best;
  }
  function popup(button, items) {
    const doc = root.ownerDocument;
    doc.querySelectorAll(".tp-menu").forEach((m) => m.remove());
    const menu = el("div", { className: "tl-menu tp-menu" });
    for (const [label, run] of items) {
      const item = el("div", { className: "tl-menu-item" }, label);
      item.addEventListener("click", () => {
        close();
        run();
      });
      menu.append(item);
    }
    const r = button.getBoundingClientRect();
    Object.assign(menu.style, { left: `${r.left}px`, top: `${r.bottom + 2}px` });
    doc.body.append(menu);
    const away = (e) => {
      if (!menu.contains(e.target) && e.target !== button) close();
    };
    function close() {
      menu.remove();
      doc.removeEventListener("pointerdown", away, true);
    }
    doc.addEventListener("pointerdown", away, true);
  }
  const run = (command, args) => async () => {
    try {
      const message = await invoke(command, args);
      if (message) say(message);
    } catch (e) {
      say(String(e), true);
    }
  };
  copy.addEventListener("click", () => popup(copy, [
    [tr("見えている紙を画像でコピー"), () => run("paper_copy_image", { page: visiblePage() })()],
    [tr("表の文字でコピー（タブ区切り）"), run("paper_copy_text")],
  ]));
  save.addEventListener("click", () => popup(save, [
    [tr("PNG 画像（1 枚ずつ）…"), run("paper_export", { kind: "png" })],
    [tr("PDF…"), run("paper_export", { kind: "pdf" })],
    [tr("表の文字（TSV）…"), run("paper_export", { kind: "tsv" })],
  ]));

  // ---- 文書の変化 ----
  // 再生の刻みは印だけ動かす。ほかは描き直す（続けて来たら少し待ってまとめる）。
  let timer = 0;
  listen?.("document-changed", ({ payload }) => {
    if (payload.source === "playback" && payload.playhead) {
      if (payload.playhead.column != null) {
        current = { ...current, frame: payload.playhead.column };
        placeMarks();
        reveal();
      }
      return;
    }
    if (!payload.structure && !payload.pixels) {
      follow();
      return;
    }
    // 形が変わったらすぐ、絵だけ（描いた線）は描き終わるのを少し待ってから
    // （何も無いコマに描くと絵番号が付くので、紙も描き直す）。
    clearTimeout(timer);
    timer = setTimeout(async () => {
      await render();
      await follow();
    }, payload.structure ? 120 : 600);
  });

  listen?.("paper-settings-changed", () => render().then(follow));

  render().then(follow);
  return root;
}
