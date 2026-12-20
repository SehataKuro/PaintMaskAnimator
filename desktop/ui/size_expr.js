// 【Group B】数の欄に書いた式を計算する（キャンバスサイズの変更の幅・高さ）。
//
// - 「1920*2」「(100+20)/2」のような四則演算と括弧。小数も可。
// - 演算子で始めると今の値に掛ける・足す（「*2」で倍、「/2」で半分、「+100」「-100」）。
// - x・×・÷ と全角の数字・記号も受ける。
// 計算できなければ null（欄は元に戻す）。eval は使わない。

const WIDE = { "＊": "*", "×": "*", x: "*", X: "*", "／": "/", "÷": "/", "＋": "+", "－": "-", "ー": "-", "（": "(", "）": ")", "．": "." };

function normalize(text) {
  return String(text)
    .replace(/[０-９]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
    .replace(/[＊×xX／÷＋－ー（）．]/g, (c) => WIDE[c])
    .replace(/[\s,_]/g, "");
}

/// 式を計算する。current は演算子で始めたときの左の値。
export function evalExpression(text, current) {
  let src = normalize(text);
  if (!src) return null;
  if (/^[*/+-]/.test(src)) {
    if (!Number.isFinite(current)) return null;
    src = `${current}${src}`;
  }
  let at = 0;
  const peek = () => src[at];
  function number() {
    const m = /^\d+(\.\d*)?|^\.\d+/.exec(src.slice(at));
    if (!m) throw new Error("number");
    at += m[0].length;
    return Number(m[0]);
  }
  function factor() {
    if (peek() === "-") {
      at += 1;
      return -factor();
    }
    if (peek() === "(") {
      at += 1;
      const v = sum();
      if (peek() !== ")") throw new Error(")");
      at += 1;
      return v;
    }
    return number();
  }
  function product() {
    let v = factor();
    while (peek() === "*" || peek() === "/") {
      const op = src[at++];
      const r = factor();
      v = op === "*" ? v * r : v / r;
    }
    return v;
  }
  function sum() {
    let v = product();
    while (peek() === "+" || peek() === "-") {
      const op = src[at++];
      const r = product();
      v = op === "+" ? v + r : v - r;
    }
    return v;
  }
  try {
    const v = sum();
    return at === src.length && Number.isFinite(v) ? v : null;
  } catch {
    return null;
  }
}
