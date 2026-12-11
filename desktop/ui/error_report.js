// 思わぬエラーの知らせ（Qt 版の __main__._show_unhandled_exception）。
//
// 画面（JavaScript）の思わぬエラーは Rust（error_log.rs）に crash.log へ書かせてから、
// Rust の panic は app-error の知らせを受けて、Qt 版と同じ文で知らせる。前に開いたとき
// 知らせないまま落ちたエラーは、起動のときに知らせる。
import { message } from "./dialogs.js";
import { tr } from "./i18n.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// 知らせは 1 つずつ順に出す（窓を重ねない）。同じエラーは 2 度出さない。
const queue = [];
let showing = false;
const shown = new Set();

function show(path, detail) {
  if (shown.has(detail)) return;
  shown.add(detail);
  queue.push([path, detail]);
  if (!showing) next();
}

async function next() {
  const item = queue.shift();
  if (!item) {
    showing = false;
    return;
  }
  showing = true;
  const [path, detail] = item;
  let text = tr("起動中または実行中にエラーが発生しました。");
  if (path) text += tr("\n\n詳細を保存しました：\n{path}", { path });
  if (detail) text += `\n\n${detail}`;
  try {
    await message(tr("{NAME} エラー", { NAME: "PaintMaskAnimator" }), text);
  } catch (e) {
    console.error(e);
  }
  next();
}

async function report(detail, stack) {
  const path = await invoke("report_ui_error", { message: detail, stack }).catch(() => null);
  show(path, detail);
}

// ResizeObserver が「1 回の描画で知らせきれなかった」と出す警告。例外ではなく（e.error が
// 無い）、残りは次の描画で知らせられるので害はない。WebKit・Chromium とも error の事件で
// 出すので、拾うと crash.log に残り、エラーの知らせまで出ていた。
function isBenign(e) {
  return !e.error && /^ResizeObserver loop/.test(String(e.message ?? ""));
}

/// 起動のいちばん初めに 1 度呼ぶ。
export function installErrorReporting() {
  window.addEventListener("error", (e) => {
    if (isBenign(e)) return;
    const detail = e.error?.message ?? String(e.message ?? e);
    report(detail, e.error?.stack ?? `${e.filename}:${e.lineno}:${e.colno}`);
  });
  // 約束（Promise）の取りこぼし。Rust の窓口が返した文（Err の文字）は、ふつうの失敗
  // （作品を開いていないなど）なので知らせない。JavaScript の例外（Error）だけを知らせる。
  window.addEventListener("unhandledrejection", (e) => {
    const reason = e.reason;
    if (reason instanceof Error) report(reason.message, reason.stack ?? "");
  });
  listen("app-error", (e) => {
    invoke("error_log_seen").catch(() => {});
    show(e.payload.path, e.payload.message);
  }).catch(() => {});
  invoke("error_log_pending")
    .then((p) => {
      if (p) show(p.path, `${tr("前回、エラーで終わりました。")}\n${p.message}`);
    })
    .catch(() => {});
}
