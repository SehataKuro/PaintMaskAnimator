// ソロのボタンの自己確認（PMA_SOLO_SELFTEST=1。見本の文書で動かす）。
//
// タイムラインの表（canvas の上の tl-scroll）に、マウスと同じ pointer の事件を送って押す。
// 押す・なぞる・Alt で押すをして、行のソロの印・画面に出したレイヤー・キャンバスの表示・
// ボタンの見た目（丸が塗られたか）を確かめる。普段は読み込まない。

const { invoke } = window.__TAURI__.core;

export async function runSoloSelftest() {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  await wait(800);
  const scroll = document.querySelector(".tl-scroll");
  const canvas = document.querySelector(".tl-canvas");
  const lines = [];
  let ok = true;
  const check = (name, pass, detail = "") => {
    ok &&= pass;
    lines.push(`  ${name}：${pass ? "成功" : "失敗"}${detail ? `（${detail}）` : ""}`);
  };
  if (!scroll || !canvas) {
    await invoke("report", { line: "ソロの自己確認：失敗（タイムラインが無い）" });
    return;
  }
  // 行 i のソロのボタンの真ん中（画面の座標）。行は畳んだまま、表の拡大は 1。
  const rect = scroll.getBoundingClientRect();
  const rowMid = (row) => rect.top + 25 + 28 * row + 14 - scroll.scrollTop;
  const atColumn = (id, row) => ({ x: rect.left + scroll._columnCenter(id), y: rowMid(row) });
  const at = (row) => atColumn("solo", row);
  const send = (type, p, extra = {}) =>
    scroll.dispatchEvent(
      new PointerEvent(type, {
        clientX: p.x, clientY: p.y, button: 0, buttons: type === "pointerup" ? 0 : 1,
        pointerId: 1, pointerType: "mouse", bubbles: true, cancelable: true, ...extra,
      }),
    );
  const press = async (p, extra = {}) => {
    send("pointerdown", p, extra);
    send("pointerup", p, extra);
    await wait(400);
  };
  const click = (row, extra = {}) => press(at(row), extra);
  const rows = async () => (await invoke("timeline_view")).rows;
  const soloOf = (list) => list.filter((r) => r.solo).map((r) => r.layer).join(",");
  const outOf = (list) => list.filter((r) => r.soloed_out).map((r) => r.layer).join(",");
  const display = async () => new Uint8Array(await invoke("read_canvas"));
  const same = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
  // ボタンの丸の真ん中の色（塗っていれば強調色、輪だけなら行の地の色）。
  const dot = (row) => {
    const p = at(row);
    const c = canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const d = canvas.getContext("2d").getImageData(Math.round((p.x - c.left) * dpr), Math.round((p.y - c.top) * dpr), 1, 1).data;
    return [d[0], d[1], d[2]];
  };
  const rowsBefore = await rows();
  const count = rowsBefore.length;
  check("見本のレイヤー", count >= 3, `${count} 枚`);
  const plain = await display();
  const dotOff = dot(0);

  // 1. 押すと、そのレイヤーだけがソロ。ほかは出さない。キャンバスの表示も変わる。
  try {
    await click(0);
  } catch (e) {
    check("押す", false, String(e));
  }
  let now = await rows();
  const first = now[0].layer;
  const others = now.slice(1).map((r) => r.layer).join(",");
  check("押す", soloOf(now) === String(first) && outOf(now) === others, `ソロ ${soloOf(now)}、出さない ${outOf(now)}`);
  const topChanged = !same(plain, await display());
  const dotOn = dot(0);
  const shot1 = canvas.toDataURL("image/png");
  // いちばん下のレイヤーだけをソロにすると、上のレイヤーが消えて表示が変わる。
  await click(0, { altKey: true });
  await click(count - 1, { altKey: true });
  now = await rows();
  const bottomChanged = !same(plain, await display());
  check("キャンバスが変わる", topChanged || bottomChanged, `上だけ ${topChanged}、下だけ ${bottomChanged}（ソロ ${soloOf(now)}）`);
  await click(count - 1, { altKey: true });
  await click(0);
  check("丸が塗られる", dotOn.join() !== dotOff.join(), `${dotOff.join(",")} → ${dotOn.join(",")}`);

  // 2. もう1回押すと外れ、表示も元に戻る。
  await click(0);
  now = await rows();
  check("もう1回で外れる", soloOf(now) === "" && outOf(now) === "");
  check("表示が元に戻る", same(plain, await display()));

  // 3. 行1から行2へなぞると、2枚ともソロ。
  send("pointerdown", at(1));
  send("pointermove", at(2));
  send("pointerup", at(2));
  await wait(500);
  now = await rows();
  const swept = [now[1].layer, now[2].layer].sort().join(",");
  check("なぞると一括", soloOf(now).split(",").sort().join(",") === swept, `ソロ ${soloOf(now)}`);
  const shot2 = canvas.toDataURL("image/png");

  // 4. Alt を押しながら行0：行0だけがソロ（ほかのソロは外れる）。
  await click(0, { altKey: true });
  now = await rows();
  check("Alt でそれだけ", soloOf(now) === String(first), `ソロ ${soloOf(now)}`);

  // 5. それだけがソロの行を Alt で押すと外れる。
  await click(0, { altKey: true });
  now = await rows();
  check("Alt でもう1回は外す", soloOf(now) === "");
  check("表示が元に戻る（最後）", same(plain, await display()));

  // 6. ラベル：ラベルの列を押すと色のメニュー。3番目（水色）を選ぶ。保存していない変更になる。
  const dirtyBefore = (await invoke("project_state")).dirty;
  await press(atColumn("label", 1));
  const items = [...document.querySelectorAll(".tl-menu .tl-menu-item")];
  const swatches = document.querySelectorAll(".tl-menu .tl-menu-swatch").length;
  items[3]?.click();
  await wait(400);
  now = await rows();
  check("ラベルの色を付ける", swatches === 8 && now[1].label === 3, `色 ${swatches}、ラベル ${now[1].label}`);
  const dirtyAfter = (await invoke("project_state")).dirty;
  check("保存していない変更になる", dirtyAfter, `前 ${dirtyBefore}、後 ${dirtyAfter}`);
  const pixelAt = (p) => {
    const c = canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    return [...canvas.getContext("2d").getImageData(Math.round((p.x - c.left) * dpr), Math.round((p.y - c.top) * dpr), 1, 1).data].slice(0, 3);
  };
  const labelPixel = pixelAt(atColumn("label", 1));
  check("ラベルの色が出る", labelPixel.join() === "95,179,201", labelPixel.join());

  // 7. 開いた行の主線プレーンのスイッチ：三角で開き、スイッチを押すと切れる。
  await press({ x: rect.left + scroll._columnCenter("name"), y: rowMid(0) });
  const box = scroll._planeBox(0, "line");
  const boxAt = { x: rect.left + box.x, y: rect.top + box.y };
  await press(boxAt);
  now = await rows();
  check("開いた行で主線を切る", now[0].line_plane === false && now[0].paint_plane !== false, `主線 ${now[0].line_plane}、彩色 ${now[0].paint_plane}`);
  const shot3 = canvas.toDataURL("image/png");
  await press(boxAt);
  now = await rows();
  check("主線を戻す", now[0].line_plane !== false);
  await press({ x: rect.left + scroll._columnCenter("name"), y: rowMid(0) });

  // 8. 列の並べ替え（ラベルを先頭へ）と出し入れ（ソロを隠す）。
  scroll._moveColumn("label", 0);
  const moved = scroll._columns().join(",");
  check("列を並べ替える", moved === "label,visible,solo,name", moved);
  scroll._setColumns([{ id: "label", shown: true }, { id: "visible", shown: true }, { id: "solo", shown: false }, { id: "name", shown: true }]);
  const hidden = scroll._columns().join(",");
  check("列を隠す", hidden === "label,visible,name", hidden);
  await wait(200);
  const shot4 = canvas.toDataURL("image/png");
  const heads = [...document.querySelectorAll(".tl-col-head")].map((h) => h.dataset.column).join(",");
  check("見出しも合う", heads === hidden, heads);
  scroll._setColumns([{ id: "visible", shown: true }, { id: "solo", shown: true }, { id: "label", shown: true }, { id: "name", shown: true }]);
  await invoke("view_set_label", { layers: [now[1].layer], label: 0 });

  await invoke("report", {
    line: `ソロの自己確認：${ok ? "成功" : "失敗"}\n${lines.join("\n")}\nSHOT1 ${shot1}\nSHOT2 ${shot2}\nSHOT3 ${shot3}\nSHOT4 ${shot4}`,
  });
  await invoke("quit", { code: ok ? 0 : 1 });
}
