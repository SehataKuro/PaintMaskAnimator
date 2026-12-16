// 線のアイコン（Qt 版の paintmaskanimator/icons.py の _PATHS と同じ SVG）。
// icons.py から書き出した。currentColor は文字の色、ACCENT はアクセントの色に置き換える。
// color_chart だけは Tauri で足した（Qt 版の色のパネルにはカラーチャートのボタンが無い）。

const STROKE = "fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"";

export const PATHS = {
  "brush": "<path d=\"M19.5 4.5 10 14\"/><path d=\"M9.5 14.5c-2.4-.4-4.3 1.1-4.5 3.4-.1 1.2-.6 1.9-1.5 2.4 3.2.9 7.2-.2 7.5-3.6\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "line": "<path d=\"M6 18 18 6\"/><circle cx=\"5\" cy=\"19\" r=\"1.8\" fill=\"ACCENT\" stroke=\"ACCENT\"/><circle cx=\"19\" cy=\"5\" r=\"1.8\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "shape": "<rect x=\"3.5\" y=\"7.5\" width=\"11\" height=\"11\" rx=\"1.2\"/><circle cx=\"15.5\" cy=\"8.5\" r=\"5\" fill=\"ACCENT\" fill-opacity=\"0.45\" stroke=\"ACCENT\"/>",
  "bucket": "<path d=\"m4.5 11 7-7 7.5 7.5-7 7a2 2 0 0 1-2.8 0L4.5 13.8a2 2 0 0 1 0-2.8Z\"/><path d=\"M4.6 12.4h14\"/><path d=\"M20.5 15.5s1.5 2 1.5 3a1.5 1.5 0 0 1-3 0c0-1 1.5-3 1.5-3Z\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "replace_color": "<path d=\"m4.5 11 7-7 7.5 7.5-7 7a2 2 0 0 1-2.8 0L4.5 13.8a2 2 0 0 1 0-2.8Z\"/><path d=\"M15 2.5h4.5V7\"/><path d=\"m19.5 2.5-3 3\"/><circle cx=\"20\" cy=\"17.5\" r=\"2.5\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "skewer_fill": "<rect x=\"7\" y=\"3\" width=\"13\" height=\"13\" rx=\"1.5\" stroke-opacity=\"0.5\"/><rect x=\"4\" y=\"6\" width=\"13\" height=\"13\" rx=\"1.5\" stroke-opacity=\"0.75\"/><path d=\"m7 13.5 4-4 4 4-4 4Z\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "closed_fill": "<path d=\"M12 3.5 20.5 12 12 20.5 3.5 12Z\" fill=\"ACCENT\" fill-opacity=\"0.45\" stroke-dasharray=\"5 3\"/><path d=\"M12 8.5 15.5 12 12 15.5 8.5 12Z\"/>",
  "lasso": "<path d=\"M7 17.5C4.3 16.2 3 14.4 3 12c0-4.4 4-7.5 9-7.5s9 3.1 9 7.5-4 7.5-9 7.5\"/><path d=\"M8.5 15.5a2 2 0 1 0 0 4c1.4 0 1.5 2 .5 3\"/>",
  "lasso_fill": "<path d=\"M7 17.5C4.3 16.2 3 14.4 3 12c0-4.4 4-7.5 9-7.5s9 3.1 9 7.5-4 7.5-9 7.5\" fill=\"ACCENT\" fill-opacity=\"0.45\"/><path d=\"M8.5 15.5a2 2 0 1 0 0 4c1.4 0 1.5 2 .5 3\"/><path d=\"M14.5 8c1.6 1.9 2.5 3.2 2.5 4.1a2.5 2.5 0 0 1-5 0c0-.9.9-2.2 2.5-4.1Z\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "rect_select": "<path d=\"M4 7V5a1 1 0 0 1 1-1h2M11 4h2M17 4h2a1 1 0 0 1 1 1v2M20 11v2M20 17v2a1 1 0 0 1-1 1h-2M13 20h-2M7 20H5a1 1 0 0 1-1-1v-2M4 13v-2\"/>",
  "auto_select": "<path d=\"m4 20 10-10\"/><path d=\"m12.5 11.5 2 2\"/><path d=\"M17 3v3M20.5 4.5l-2 2M21 9h-3M15 5.5l-1-1\" stroke=\"ACCENT\"/>",
  "eyedropper": "<path d=\"m14.5 6.5 3 3\"/><path d=\"m16 8-9.5 9.5-2.5.5.5-2.5L14 6\"/><path d=\"M14.5 4.5a2.1 2.1 0 0 1 3 0l2 2a2.1 2.1 0 0 1 0 3l-1.5 1.5-5-5Z\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "dust": "<path d=\"M4 20.5h7\"/><path d=\"M13.5 4.5 19.5 10.5l-6.4 6.4a1.5 1.5 0 0 1-2.1 0l-3.9-3.9a1.5 1.5 0 0 1 0-2.1Z\"/><path d=\"m10 8 6 6\"/><circle cx=\"5.5\" cy=\"6\" r=\"1.5\" fill=\"ACCENT\" stroke=\"ACCENT\"/><circle cx=\"9\" cy=\"3.5\" r=\"1\" fill=\"ACCENT\" stroke=\"ACCENT\"/>",
  "play": "<path d=\"M7.5 5.2v13.6a.8.8 0 0 0 1.2.7l11-6.8a.8.8 0 0 0 0-1.4l-11-6.8a.8.8 0 0 0-1.2.7Z\" fill=\"currentColor\"/>",
  "pause": "<rect x=\"6.5\" y=\"5\" width=\"3.5\" height=\"14\" rx=\"1\" fill=\"currentColor\"/><rect x=\"14\" y=\"5\" width=\"3.5\" height=\"14\" rx=\"1\" fill=\"currentColor\"/>",
  "prev_frame": "<path d=\"m14.5 6-6 6 6 6\"/>",
  "next_frame": "<path d=\"m9.5 6 6 6-6 6\"/>",
  "first_frame": "<path d=\"M5 5.5v13M17 6l-6 6 6 6\"/>",
  "flip_horizontal": "<path d=\"M12 3v18\" stroke-dasharray=\"2 2\"/><path d=\"M3 18h5V6Z\"/><path d=\"M21 18h-5V6Z\" fill=\"currentColor\"/>",
  "flip_vertical": "<path d=\"M3 12h18\" stroke-dasharray=\"2 2\"/><path d=\"M6 3v5h12Z\"/><path d=\"M6 21v-5h12Z\" fill=\"currentColor\"/>",
  "last_frame": "<path d=\"M19 5.5v13M7 6l6 6-6 6\"/>",
  "prev_key": "<path d=\"M6 5.5v13\"/><path d=\"m17 6-6.5 6 6.5 6Z\" fill=\"currentColor\"/>",
  "next_key": "<path d=\"M18 5.5v13\"/><path d=\"m7 6 6.5 6L7 18Z\" fill=\"currentColor\"/>",
  "frame_blank": "<rect x=\"4\" y=\"4\" width=\"16\" height=\"16\" rx=\"3\" stroke-dasharray=\"3 2.6\"/><path d=\"M12 9v6M9 12h6\"/>",
  "frame_inbetween": "<rect x=\"2.5\" y=\"6\" width=\"6\" height=\"12\" rx=\"1.5\"/><rect x=\"15.5\" y=\"6\" width=\"6\" height=\"12\" rx=\"1.5\"/><circle cx=\"12\" cy=\"12\" r=\"2.2\"/>",
  "trash": "<path d=\"M4.5 6.5h15\"/><path d=\"M9.5 6.5V5a1.5 1.5 0 0 1 1.5-1.5h2A1.5 1.5 0 0 1 14.5 5v1.5\"/><path d=\"M6.5 6.5 7.3 19a1.6 1.6 0 0 0 1.6 1.5h6.2a1.6 1.6 0 0 0 1.6-1.5l.8-12.5\"/>",
  "sort_numbers": "<path d=\"M7 5v14\"/><path d=\"m4 16 3 3 3-3\"/><path d=\"M12.5 6.5h7.5M12.5 12h5.5M12.5 17.5h3.5\"/>",
  "remap": "<rect x=\"5\" y=\"4.5\" width=\"14\" height=\"16\" rx=\"2\"/><path d=\"M9 3.5h6v2.5H9Z\"/><path d=\"M8.5 11h7M8.5 14.5h4.5\"/>",
  "onion": "<rect x=\"8\" y=\"8\" width=\"12\" height=\"12\" rx=\"2.5\"/><path d=\"M5 15.5A2.5 2.5 0 0 1 4 13.5v-7A2.5 2.5 0 0 1 6.5 4h7a2.5 2.5 0 0 1 2 1\" stroke-opacity=\"0.5\"/>",
  "settings": "<path d=\"M4 7h9M17 7h3M4 17h3M11 17h9\"/><circle cx=\"15\" cy=\"7\" r=\"2\"/><circle cx=\"9\" cy=\"17\" r=\"2\"/>",
  "menu": "<path d=\"M4.5 7h15M4.5 12h15M4.5 17h15\"/>",
  "close": "<path d=\"m6.5 6.5 11 11M17.5 6.5l-11 11\"/>",
  "plus": "<path d=\"M12 5.5v13M5.5 12h13\"/>",
  "minus": "<path d=\"M5.5 12h13\"/>",
  "chevron_down": "<path d=\"m6.5 9.5 5.5 5.5 5.5-5.5\"/>",
  "chevron_right": "<path d=\"m9.5 6.5 5.5 5.5-5.5 5.5\"/>",
  "chevron_left": "<path d=\"m14.5 6.5-5.5 5.5 5.5 5.5\"/>",
  "eye": "<path d=\"M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z\"/><circle cx=\"12\" cy=\"12\" r=\"2.8\"/>",
  "eye_off": "<path d=\"M10 5.7a8.8 8.8 0 0 1 2-.2c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-2.3 3.1M6.6 6.7C3.9 8.4 2.5 12 2.5 12S6 18.5 12 18.5a8.7 8.7 0 0 0 5.4-1.8\"/><path d=\"m3.5 3.5 17 17\"/>",
  "lock": "<rect x=\"5.5\" y=\"10.5\" width=\"13\" height=\"9.5\" rx=\"2\"/><path d=\"M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5\"/>",
  "lock_open": "<rect x=\"5.5\" y=\"10.5\" width=\"13\" height=\"9.5\" rx=\"2\"/><path d=\"M8.5 10.5V8a3.5 3.5 0 0 1 6.8-1.2\"/>",
  "merge": "<path d=\"M6.5 4.5v3a5.5 5.5 0 0 0 5.5 5.5 5.5 5.5 0 0 0 5.5-5.5v-3\"/><path d=\"M12 13v6.5\"/>",
  "color_wheel": "<circle cx=\"12\" cy=\"12\" r=\"8\"/><circle cx=\"12\" cy=\"7.8\" r=\"1.6\" fill=\"currentColor\"/><circle cx=\"15.8\" cy=\"13.6\" r=\"1.6\" fill=\"currentColor\"/><circle cx=\"8.2\" cy=\"13.6\" r=\"1.6\" fill=\"currentColor\"/>",
  "draft": "<path d=\"M15.5 4.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4Z\"/><path d=\"M13.5 6.5l3 3\"/>",
  "folder_plus": "<path d=\"M3.5 7.5v10a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-8a2 2 0 0 0-2-2h-6.5l-2-2.5h-4.5a2 2 0 0 0-2 2Z\"/><path d=\"M12 11v5M9.5 13.5h5\"/>",
  "fit": "<path d=\"M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15\"/>",
  "zoom_actual": "<circle cx=\"10.5\" cy=\"10.5\" r=\"6.5\"/><path d=\"m15.5 15.5 5 5\"/><path d=\"M9 8.5 10.5 7.5v6\"/>",
  "compare": "<rect x=\"3.5\" y=\"5\" width=\"17\" height=\"14\" rx=\"1.5\"/><path d=\"M12 3v18\"/><path d=\"M12 5h7a1.5 1.5 0 0 1 1.5 1.5v11A1.5 1.5 0 0 1 19 19h-7Z\" fill=\"ACCENT\" stroke=\"none\" opacity=\".45\"/>",
  "black_check": "<circle cx=\"12\" cy=\"7.5\" r=\"3.2\" fill=\"currentColor\"/><path d=\"M5.5 20.5c.4-4.4 3-7 6.5-7s6.1 2.6 6.5 7Z\" fill=\"currentColor\"/>",
  "map_colors": "<path d=\"M3.5 6.5 9 4.5l6 2 5.5-2v13l-5.5 2-6-2-5.5 2Z\"/><path d=\"M9 4.5v13M15 6.5v13\"/><path d=\"M9 4.5l6 2v13l-6-2Z\" fill=\"ACCENT\" stroke=\"none\" opacity=\".55\"/>",
  "smooth": "<path d=\"M3.5 17.5c3-.2 4.4-2.6 5.6-5.2S11.8 6.6 15 6.5s4.6 2 5.5 4\"/><path d=\"M3.5 17.5h2v-2h2v-2\" stroke=\"ACCENT\" opacity=\".7\"/>",
  "exposure": "<circle cx=\"12\" cy=\"12\" r=\"8\"/><path d=\"M12 4a8 8 0 0 1 0 16Z\" fill=\"currentColor\"/>",
  "clipboard": "<path d=\"M8.5 5.5H6.5a1.5 1.5 0 0 0-1.5 1.5v11.5A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5V7a1.5 1.5 0 0 0-1.5-1.5h-2\"/><rect x=\"8.5\" y=\"3\" width=\"7\" height=\"3.5\" rx=\"1\" fill=\"ACCENT\" stroke=\"ACCENT\"/><path d=\"M8.5 11h7M8.5 14.5h4.5\"/>",
  "camera": "<path d=\"M3.5 8.5h3.2l1.6-2.2h7.4l1.6 2.2h3.2a1 1 0 0 1 1 1v8.5a1 1 0 0 1-1 1h-17a1 1 0 0 1-1-1V9.5a1 1 0 0 1 1-1Z\"/><circle cx=\"12\" cy=\"13.5\" r=\"3.4\" fill=\"ACCENT\" stroke=\"ACCENT\" opacity=\".55\"/><circle cx=\"12\" cy=\"13.5\" r=\"3.4\"/>",
  "rotate_reset": "<path d=\"M4.5 12a7.5 7.5 0 1 0 2.2-5.3\"/><path d=\"M4.5 4.5v4h4\"/>",
  "swap": "<path d=\"M7 4.5 4 7.5l3 3\"/><path d=\"M4 7.5h11a4 4 0 0 1 4 4v1\"/><path d=\"m17 19.5 3-3-3-3\"/><path d=\"M20 16.5H9a4 4 0 0 1-4-4v-1\"/>",
  "info": "<circle cx=\"12\" cy=\"12\" r=\"8.5\"/><path d=\"M12 11v5.5M12 7.8v.01\"/>",
  "success": "<circle cx=\"12\" cy=\"12\" r=\"8.5\"/><path d=\"m8.2 12.2 2.6 2.6 5-5.2\"/>",
  "warning": "<path d=\"M10.3 4.3 2.9 17.2A2 2 0 0 0 4.6 20h14.8a2 2 0 0 0 1.7-2.8L13.7 4.3a2 2 0 0 0-3.4 0Z\"/><path d=\"M12 9.5v4M12 16.8v.01\"/>",
  "color_chart": "<rect x=\"4\" y=\"4\" width=\"7\" height=\"7\" rx=\"1.5\" fill=\"ACCENT\" stroke=\"ACCENT\"/><rect x=\"13\" y=\"4\" width=\"7\" height=\"7\" rx=\"1.5\"/><rect x=\"4\" y=\"13\" width=\"7\" height=\"7\" rx=\"1.5\"/><rect x=\"13\" y=\"13\" width=\"7\" height=\"7\" rx=\"1.5\"/>",
  "error": "<circle cx=\"12\" cy=\"12\" r=\"8.5\"/><path d=\"m9 9 6 6M15 9l-6 6\"/>",
};

/// 今のアクセントカラー（shell.js が <html> に付ける --accent）。Qt の icons.py も
/// テーマのアクセントで差し色を塗る。
function currentAccent() {
  const value = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim();
  return /^#[0-9a-f]{6}$/i.test(value) ? value : "#4d8bff";
}

/// アイコンの SVG の文字列。color は線の色、accent は差し色（省くと今のアクセントカラー）。
export function iconSvg(name, color = "currentColor", accent = currentAccent()) {
  const body = (PATHS[name] ?? "").replaceAll("currentColor", color).replaceAll("ACCENT", accent);
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" ${STROKE.replaceAll("currentColor", color)}>${body}</svg>`;
}

// setIcon で付けたアイコンは、テーマ・アクセントが変わったら塗り直す。
const tracked = new Map();
window.addEventListener("pma-theme", () => {
  for (const [node, name] of tracked) node.innerHTML = iconSvg(name);
});

/// node にアイコンを入れ、テーマが変わったら塗り直す（ずっと残るボタン用）。
export function setIcon(node, name) {
  node.innerHTML = iconSvg(name);
  tracked.set(node, name);
}

/// アイコンだけの <span>（ボタンの中で文字と並べる用）。テーマが変わったら塗り直す。
export function iconNode(name) {
  const span = document.createElement("span");
  span.className = "pma-icon";
  setIcon(span, name);
  return span;
}
