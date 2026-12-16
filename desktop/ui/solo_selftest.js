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
  const at = (row) => ({
    x: rect.left + 134,
    y: rect.top + 25 + 28 * row + 14 - scroll.scrollTop,
  });
  const send = (type, p, extra = {}) =>
    scroll.dispatchEvent(
      new PointerEvent(type, {
        clientX: p.x, clientY: p.y, button: 0, buttons: type === "pointerup" ? 0 : 1,
        pointerId: 1, pointerType: "mouse", bubbles: true, cancelable: true, ...extra,
      }),
    );
  const click = async (row, extra = {}) => {
    send("pointerdown", at(row), extra);
    send("pointerup", at(row), extra);
    await wait(400);
  };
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

  await invoke("report", {
    line: `ソロの自己確認：${ok ? "成功" : "失敗"}\n${lines.join("\n")}\nSHOT1 ${shot1}\nSHOT2 ${shot2}`,
  });
  await invoke("quit", { code: ok ? 0 : 1 });
}
