// キャンバスの表示（WebGL2）。
//
// 画像は GPU のテクスチャとして1枚持ち、Rust から届いた「変わった範囲」の画素だけを
// texSubImage2D で書き戻す（画像全体を毎回送らない）。ズーム・移動・回転・左右／上下反転は
// 頂点の変換だけで行う（Qt と同じく、反転は入力の座標にも掛かる）。
//
// Qt と同じ見え方にするため：
// - 画素はニアレストで描く（Qt の縮小表示「速さ優先」は FastTransformation で間引く）。
// - スムージング表示（smooth）のときは、環境設定の補間方式（smoothMethod）で補間して描く。
//   - bilinear：拡大はバイリニア、縮小はトライリニア（ミップマップ）。
//   - bicubic・lanczos：シェーダーで畳み込む（回転が無ければ横と縦の2回に分ける）。縮小では核を縮小率に合わせて広げる。2分の1より
//     小さい縮小はミップマップの段を使い、核を元の2倍までに抑える。核の中央の画素の範囲を
//     超えた値は切り詰め、線のまわりのリンギングを出さない。
//   - olm・fxaa：先に元の大きさの画像で境目の段差をならし（prepare）、それを Lanczos で描く。
//     olm は OLM Smoother と同じ狙いの自前の処理（同じ色の並びの長さから線の傾きを求める）。
//   透明な所があるときは、乗算済みアルファの写しを補間する（透明な画素の色が縁に混ざらない）。
//   ミップマップと写しは、画素が変わったら次に描くときに作り直す。合成の画素は変えない。
// - 縮小表示「線を残す」のときは、Rust が線を残して縮めた画像（setShrunk）を別のテクスチャに
//   持ち、その大きさが今の表示の大きさと同じあいだだけ使う。
// - 市松模様（環境設定の背景の表示）は、画像の下に 8px の升目を敷く（paint_view_background）。
//
// 座標の呼び方：
// - 画面の座標：キャンバス要素の左上を原点にした CSS の px
// - 画像の座標：画像の左上を原点にした画素
"use strict";

import { tr } from "./i18n.js";

const VERTEX = `#version 300 es
in vec2 corner;            // 0〜1 の四隅
uniform vec2 imageSize;    // 画像の画素数
uniform mat3 toClip;       // 画像の座標 → クリップ座標
uniform vec2 checkerOrigin; // 市松模様：画像の中心の、回転前の画面の座標（CSS の px）
uniform vec2 checkerScale;  // 市松模様：画像の 1 画素の、回転前の画面の大きさ（反転で負）
out vec2 uv;
out vec2 pixel;
out vec2 checkerPos;
void main() {
  uv = corner;
  pixel = corner * imageSize;
  checkerPos = checkerOrigin + (corner - 0.5) * imageSize * checkerScale;
  vec3 p = toClip * vec3(corner * imageSize, 1.0);
  gl_Position = vec4(p.xy, 0.0, 1.0);
}`;

// 補間の核。method と footprint は、どちらのシェーダーも同じ値を使う。
const KERNEL = `uniform int method;        // 0：テクスチャのフィルター、1：バイキュービック、2：Lanczos3
uniform float footprint;   // 画面の1画素に入る画像の画素数（縮小で1より大きい）

float weight(float x) {
  x = abs(x);
  if (method == 1) { // Catmull-Rom
    if (x < 1.0) return (1.5 * x - 2.5) * x * x + 1.0;
    if (x < 2.0) return ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0;
    return 0.0;
  }
  if (x < 1e-4) return 1.0;
  if (x >= 3.0) return 0.0;
  float a = 3.14159265 * x;
  return 3.0 * sin(a) * sin(a / 3.0) / (a * a);
}

float reach() { return method == 1 ? 2.0 : 3.0; }`;

const FRAGMENT = `#version 300 es
precision highp float;
precision highp int;
in vec2 uv;
in vec2 pixel;
in vec2 checkerPos;
uniform sampler2D image;
uniform bool checker;
uniform int level;         // 畳み込むミップマップの段
uniform bool separated;    // 横の畳み込みを済ませた画像（across）を使うか
uniform sampler2D across;
uniform int firstRow;      // across の先頭の行が、段の画像の何行目か
uniform bool premultiplied; // 画像が乗算済みアルファの写しか
// キャンバスサイズの変更のプレビュー：描く大きさ（imageSize）の中で、画像を置く左上と画像の大きさ。
uniform bool resizing;
uniform vec2 sourceOffset;
uniform vec2 sourceSize;
out vec4 color;

${KERNEL}
// 画像の位置 at（0〜1）の色を、核で畳み込んで求める。
vec4 convolve(vec2 at) {
  ivec2 size = textureSize(image, level);
  float stretch = max(1.0, footprint / float(1 << level));
  float radius = reach() * stretch;
  vec2 center = at * vec2(size) - 0.5;
  ivec2 first = ivec2(ceil(center - radius));
  int count = min(int(ceil(2.0 * radius)), 13);
  float wx[13];
  for (int i = 0; i < count; i++) wx[i] = weight((float(first.x + i) - center.x) / stretch);
  vec4 sum = vec4(0.0);
  vec4 low = vec4(1.0);
  vec4 high = vec4(0.0);
  float total = 0.0;
  for (int j = 0; j < count; j++) {
    float dy = abs(float(first.y + j) - center.y);
    float wy = weight(dy / stretch);
    for (int i = 0; i < count; i++) {
      vec4 c = texelFetch(image, clamp(first + ivec2(i, j), ivec2(0), size - 1), level);
      float w = wx[i] * wy;
      sum += c * w;
      total += w;
      if (dy < stretch && abs(float(first.x + i) - center.x) < stretch) {
        low = min(low, c);
        high = max(high, c);
      }
    }
  }
  return clamp(sum / total, low, high);
}

// 横の畳み込みを済ませた画像を、縦に畳み込む。
vec4 convolveDown(float at) {
  int rows = textureSize(image, level).y;
  float stretch = max(1.0, footprint / float(1 << level));
  float radius = reach() * stretch;
  float center = at * float(rows) - 0.5;
  int first = int(ceil(center - radius));
  int count = min(int(ceil(2.0 * radius)), 13);
  vec4 sum = vec4(0.0);
  vec4 low = vec4(1.0);
  vec4 high = vec4(0.0);
  float total = 0.0;
  for (int j = 0; j < count; j++) {
    float d = abs(float(first + j) - center);
    vec4 c = texelFetch(across, ivec2(int(gl_FragCoord.x), clamp(first + j, 0, rows - 1) - firstRow), 0);
    float w = weight(d / stretch);
    sum += c * w;
    total += w;
    if (d < stretch) {
      low = min(low, c);
      high = max(high, c);
    }
  }
  return clamp(sum / total, low, high);
}

vec4 pick(vec2 at) {
  vec4 c = method == 0 ? texture(image, at) : separated ? convolveDown(at.y) : convolve(at);
  if (premultiplied) c.rgb = c.a > 0.0 ? min(c.rgb / c.a, 1.0) : vec3(0.0);
  return c;
}

void main() {
  // 画像はストレートアルファ。背景（窓の色）の上に普通に重ねる。
  vec4 c;
  if (resizing) {
    vec2 at = (pixel - sourceOffset) / sourceSize;
    // 足される所は何も無い紙（市松模様のときは透明、ほかは白）。
    c = all(greaterThanEqual(at, vec2(0.0))) && all(lessThan(at, vec2(1.0)))
      ? pick(at)
      : (checker ? vec4(0.0) : vec4(1.0));
  } else {
    c = pick(uv);
  }
  if (checker) {
    // Qt の 16px の升目（240 の地に、左上と右下の 8px が 192）の上に重ねる。
    vec2 tile = floor(checkerPos / 8.0);
    float dark = mod(tile.x + tile.y, 2.0) < 0.5 ? 192.0 : 240.0;
    color = vec4(mix(vec3(dark / 255.0), c.rgb, c.a), 1.0);
  } else {
    color = c;
  }
}`;

// 補間の前に、元の大きさの画像から乗算済みアルファの写しを作る（境目の処理もここで行う）。
const COPY_VERTEX = `#version 300 es
in vec2 corner;
void main() { gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0); }`;
const PREPARE_HEAD = `#version 300 es
precision highp float;
precision highp int;
uniform sampler2D image;
out vec4 color;
ivec2 size;
vec4 at(ivec2 p) {
  vec4 c = texelFetch(image, clamp(p, ivec2(0), size - 1), 0);
  return vec4(c.rgb * c.a, c.a);
}
// 明るさ（透明な所は白い紙とみなす）。
float luma(vec4 c) { return dot(c.rgb, vec3(0.299, 0.587, 0.114)) + 1.0 - c.a; }
`;
const COPY_FRAGMENT = `${PREPARE_HEAD}
void main() {
  size = textureSize(image, 0);
  color = at(ivec2(gl_FragCoord.xy));
}`;

/// 境目の1つの並びをたどる長さの上限（画素）。
const RUN_LIMIT = 32;

// OLM Smoother 風：隣と色が違う辺ごとに、同じ2色が並ぶ長さと端の段の向きを調べ、段の中点を
// 結ぶ線が画素を横切る面積だけ隣の色を混ぜる。段が続かない所（角・線の先）は変えない。
const OLM_FRAGMENT = `${PREPARE_HEAD}
const int LIMIT = ${RUN_LIMIT};
bool same(vec4 a, vec4 b) { return all(lessThan(abs(a - b), vec4(0.006))); }

// 端（edge の1つ先）で、境目が自分の側へ1段か2段ずれて続くなら段の数、そうでなければ 0。
int stepAt(ivec2 edge, ivec2 t, ivec2 n, vec4 me, vec4 other) {
  if (!same(at(edge + t), other)) return 0;
  // 斜めにだけつながる細い線は、暗い方を残す。
  if (same(at(edge + t + n), me) && luma(me) < luma(other)) return 0;
  for (int k = 1; k <= 2; k++) {
    if (!same(at(edge - n * k), me)) return 0;
    vec4 c = at(edge + t - n * k);
    if (same(c, me)) return k;
    if (!same(c, other)) return 0;
  }
  return 0;
}

// 端から distance 画素目の画素に、隣の色が入る面積。
float area(int distance, float run, int rise) {
  if (rise == 0 || run < float(rise)) return 0.0;
  float half_ = min(run, float(LIMIT)) * 0.5;
  float a = float(distance);
  float b = min(a + 1.0, half_);
  if (b <= a) return 0.0;
  float v = 0.5 * ((b - a) - (b * b - a * a) / (2.0 * half_));
  return run < 1.5 ? v * 0.5 : v; // 45° の段は縦と横の両方で数えるので半分ずつ
}

void main() {
  size = textureSize(image, 0);
  ivec2 p = ivec2(gl_FragCoord.xy);
  vec4 me = at(p);
  vec4 mixed = vec4(0.0);
  float total = 0.0;
  for (int side = 0; side < 4; side++) {
    ivec2 n = side == 0 ? ivec2(0, -1) : side == 1 ? ivec2(0, 1) : side == 2 ? ivec2(-1, 0) : ivec2(1, 0);
    vec4 other = at(p + n);
    if (same(me, other)) continue;
    ivec2 t = n.yx;
    int back = 0;
    int ahead = 0;
    while (back < LIMIT && same(at(p - t * (back + 1)), me) && same(at(p + n - t * (back + 1)), other)) back++;
    while (ahead < LIMIT && same(at(p + t * (ahead + 1)), me) && same(at(p + n + t * (ahead + 1)), other)) ahead++;
    float run = float(back + ahead + 1);
    float v = 0.0;
    if (back < LIMIT / 2) v += area(back, run, stepAt(p - t * back, -t, n, me, other));
    if (ahead < LIMIT / 2) v += area(ahead, run, stepAt(p + t * ahead, t, n, me, other));
    mixed += other * v;
    total += v;
  }
  color = total > 1.0 ? mixed / total : me * (1.0 - total) + mixed;
}`;

// FXAA：明るさの差で境目を見つけ、境目の端までの距離から隣の画素を混ぜる量を決める。
const FXAA_FRAGMENT = `${PREPARE_HEAD}
const int LIMIT = 24;
float l(ivec2 p) { return luma(at(p)); }
void main() {
  size = textureSize(image, 0);
  ivec2 p = ivec2(gl_FragCoord.xy);
  vec4 me = at(p);
  float m = luma(me);
  float n = l(p + ivec2(0, -1)), s = l(p + ivec2(0, 1)), w = l(p + ivec2(-1, 0)), e = l(p + ivec2(1, 0));
  float high = max(m, max(max(n, s), max(w, e)));
  float low = min(m, min(min(n, s), min(w, e)));
  float range = high - low;
  color = me;
  if (range < max(0.0312, high * 0.125)) return;
  float nw = l(p + ivec2(-1, -1)), ne = l(p + ivec2(1, -1)), sw = l(p + ivec2(-1, 1)), se = l(p + ivec2(1, 1));
  float across = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
  float down = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
  bool horizontal = across >= down;
  float before = horizontal ? n : w;
  float after = horizontal ? s : e;
  bool first = abs(before - m) >= abs(after - m);
  ivec2 normal = (horizontal ? ivec2(0, 1) : ivec2(1, 0)) * (first ? -1 : 1);
  ivec2 t = horizontal ? ivec2(1, 0) : ivec2(0, 1);
  float gradient = max(abs(before - m), abs(after - m)) * 0.25;
  float middle = 0.5 * (m + (first ? before : after));
  int back = 1;
  int ahead = 1;
  float endBack = 0.0;
  float endAhead = 0.0;
  for (; back <= LIMIT; back++) {
    endBack = 0.5 * (l(p - t * back) + l(p - t * back + normal)) - middle;
    if (abs(endBack) >= gradient) break;
  }
  for (; ahead <= LIMIT; ahead++) {
    endAhead = 0.5 * (l(p + t * ahead) + l(p + t * ahead + normal)) - middle;
    if (abs(endAhead) >= gradient) break;
  }
  float nearest = float(min(back, ahead)) - 0.5;
  float span = float(back + ahead) - 1.0;
  float end = back < ahead ? endBack : endAhead;
  float offset = (end < 0.0) != (m < middle) ? max(0.0, 0.5 - nearest / span) : 0.0;
  // 1画素だけの突起をならす分。
  float average = (2.0 * (n + s + w + e) + nw + ne + sw + se) / 12.0;
  float sub = smoothstep(0.0, 1.0, clamp(abs(average - m) / range, 0.0, 1.0));
  offset = max(offset, sub * sub * 0.75);
  color = mix(me, at(p + normal), offset);
}`;

// 横の畳み込み。画面の列ごと・段の画像の行ごとに1画素を出す。
const ACROSS_FRAGMENT = `#version 300 es
precision highp float;
precision highp int;
uniform sampler2D image;
uniform int level;
uniform int firstRow;
uniform vec2 column;       // 画面の列 → 画像の横の位置（0〜1）：x * column.x + column.y
out vec4 color;
${KERNEL}
void main() {
  int columns = textureSize(image, level).x;
  int row = firstRow + int(gl_FragCoord.y);
  float stretch = max(1.0, footprint / float(1 << level));
  float radius = reach() * stretch;
  float center = (gl_FragCoord.x * column.x + column.y) * float(columns) - 0.5;
  int first = int(ceil(center - radius));
  int count = min(int(ceil(2.0 * radius)), 13);
  vec4 sum = vec4(0.0);
  vec4 low = vec4(1.0);
  vec4 high = vec4(0.0);
  float total = 0.0;
  for (int i = 0; i < count; i++) {
    float d = abs(float(first + i) - center);
    vec4 c = texelFetch(image, ivec2(clamp(first + i, 0, columns - 1), row), level);
    float w = weight(d / stretch);
    sum += c * w;
    total += w;
    if (d < stretch) {
      low = min(low, c);
      high = max(high, c);
    }
  }
  color = clamp(sum / total, low, high);
}`;

/// スムージングの方式。kernel はシェーダーの method、prepare は先に掛ける処理、reach はその処理が
/// 見る範囲（描いた所からこの画素数まで結果が変わる）。
const METHODS = {
  olm: { kernel: 2, prepare: "olm", reach: RUN_LIMIT + 4 },
  fxaa: { kernel: 2, prepare: "fxaa", reach: 26 },
  lanczos: { kernel: 2, prepare: "copy", reach: 0 },
  bicubic: { kernel: 1, prepare: "copy", reach: 0 },
  bilinear: { kernel: 0, prepare: "copy", reach: 0 },
};
const DEFAULT_METHOD = "olm";

function link(gl, vertex, fragment) {
  const program = gl.createProgram();
  gl.attachShader(program, compile(gl, gl.VERTEX_SHADER, vertex));
  gl.attachShader(program, compile(gl, gl.FRAGMENT_SHADER, fragment));
  gl.bindAttribLocation(program, 0, "corner");
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    throw new Error(gl.getProgramInfoLog(program) ?? tr("シェーダーをつなげなかった"));
  }
  return program;
}

function compile(gl, type, source) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    throw new Error(gl.getShaderInfoLog(shader) ?? tr("シェーダーを組めなかった"));
  }
  return shader;
}

export class Viewer {
  constructor(canvas) {
    this.canvas = canvas;
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, premultipliedAlpha: false });
    if (!gl) throw new Error(tr("WebGL2 が使えない"));
    this.gl = gl;
    const program = link(gl, VERTEX, FRAGMENT);
    this.program = program;
    this.preparePrograms = {
      copy: link(gl, COPY_VERTEX, COPY_FRAGMENT),
      olm: link(gl, COPY_VERTEX, OLM_FRAGMENT),
      fxaa: link(gl, COPY_VERTEX, FXAA_FRAGMENT),
    };
    this.acrossProgram = link(gl, COPY_VERTEX, ACROSS_FRAGMENT);
    this.acrossUniforms = Object.fromEntries(["method", "footprint", "level", "firstRow", "column"]
      .map((name) => [name, gl.getUniformLocation(this.acrossProgram, name)]));
    gl.useProgram(program);
    gl.uniform1i(gl.getUniformLocation(program, "across"), 1);
    this.uniforms = {
      imageSize: gl.getUniformLocation(program, "imageSize"),
      toClip: gl.getUniformLocation(program, "toClip"),
      checkerOrigin: gl.getUniformLocation(program, "checkerOrigin"),
      checkerScale: gl.getUniformLocation(program, "checkerScale"),
      checker: gl.getUniformLocation(program, "checker"),
      method: gl.getUniformLocation(program, "method"),
      footprint: gl.getUniformLocation(program, "footprint"),
      premultiplied: gl.getUniformLocation(program, "premultiplied"),
      level: gl.getUniformLocation(program, "level"),
      separated: gl.getUniformLocation(program, "separated"),
      firstRow: gl.getUniformLocation(program, "firstRow"),
      resizing: gl.getUniformLocation(program, "resizing"),
      sourceOffset: gl.getUniformLocation(program, "sourceOffset"),
      sourceSize: gl.getUniformLocation(program, "sourceSize"),
    };
    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]), gl.STATIC_DRAW);
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    this.vao = vao;
    this.texture = gl.createTexture();
    // 線を残して縮めた画像（縮小表示「線を残す」）。{width, height} は中身の大きさ。
    this.shrunkTexture = gl.createTexture();
    this.shrunk = null;
    // スムージング表示で補間する、先に処理した画像 {texture, buffer, mipmapStale}（要るときだけ作る）。
    this.prepared = null;
    this._dirty = null; // 処理し直す範囲 [左, 上, 右, 下]
    // 横の畳み込みの結果。{texture, buffer, width, height}
    this.across = null;
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    this.width = 0;
    this.height = 0;
    // 表示の状態。pan は画面の座標で、画像の中心が来る位置。
    this.zoom = 1;
    this.rotation = 0; // 度
    this.flipped = false;
    this.flippedV = false; // 上下反転
    this.checker = false; // 市松模様を敷く
    this.useShrunk = false; // 縮小表示「線を残す」
    this.smooth = false; // スムージング表示
    this.smoothMethod = DEFAULT_METHOD; // スムージングの方式（METHODS の鍵）
    this._mipmapStale = true;
    this.pan = { x: 0, y: 0 };
    // キャンバスサイズの変更のプレビュー {width, height, dx, dy}（null で普段どおり）。
    this.resizePreview = null;
    this.background = [0.17, 0.17, 0.17];
    this.onchange = null;
    this._frame = 0;
  }

  /// 画像の大きさを決め、テクスチャを作り直す（中身は白）。
  setImageSize(width, height) {
    const gl = this.gl;
    this.width = width;
    this.height = height;
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    this._mipmapStale = true;
    this._dropPrepared();
    this.shrunk = null;
    this.requestDraw();
  }

  /// 画像の (x, y) から幅 w・高さ h の範囲を、ストレート RGBA の画素で書き換える。
  writeRect(x, y, w, h, pixels) {
    if (w <= 0 || h <= 0) return;
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    this._mipmapStale = true;
    const old = this._dirty ?? [x, y, x + w, y + h];
    this._dirty = [Math.min(old[0], x), Math.min(old[1], y), Math.max(old[2], x + w), Math.max(old[3], y + h)];
    // 縮めた画像は古くなった（描いている途中は Qt と同じく元の画像を描く）。
    this.shrunk = null;
    this.requestDraw();
  }

  /// 「線を残す」で縮めた画像を置く（大きさは shrinkSize() の値）。
  setShrunk(width, height, pixels) {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.shrunkTexture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    for (const [k, v] of [[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE],
      [gl.TEXTURE_MIN_FILTER, gl.NEAREST], [gl.TEXTURE_MAG_FILTER, gl.NEAREST]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    this.shrunk = { width, height };
    this.requestDraw();
  }

  /// 今の表示で画像を描く画素の大きさ（Qt の _display_image_for_rect：装置の画素で、
  /// 元の大きさを超えない。round は偶数丸め）。縮めないなら null。
  shrinkSize() {
    if (!this.width || !this.height) return null;
    const ratio = Math.max(1, window.devicePixelRatio || 1);
    const even = (v) => {
      const r = Math.round(v);
      return Math.abs(v - Math.trunc(v)) === 0.5 && r % 2 !== 0 ? r - 1 : r;
    };
    const size = (n) => Math.min(n, Math.max(1, even(n * this.zoom * ratio)));
    const w = size(this.width);
    const h = size(this.height);
    return w === this.width && h === this.height ? null : { width: w, height: h };
  }

  /// スムージング表示と、その方式を決める。
  setSmooth(on, method = this.smoothMethod) {
    const name = method in METHODS ? method : DEFAULT_METHOD;
    if (this.smooth === Boolean(on) && this.smoothMethod === name) return;
    this.smooth = Boolean(on);
    this.smoothMethod = name;
    this._dropPrepared();
    if (!this.smooth || METHODS[name].kernel === 0) this._dropAcross();
    this.requestDraw();
  }

  setChecker(on) {
    this.checker = Boolean(on);
    this.requestDraw();
  }

  /// 画像の全体が見えるように、ズームと位置を合わせる（回転はそのまま）。
  fit(margin = 20) {
    const rect = this.canvas.getBoundingClientRect();
    if (!this.width || !this.height) return;
    // Qt の fit_canvas と同じく、余白を引いた大きさは 100px より小さくしない。
    const z = Math.min(Math.max(100, rect.width - margin * 2) / this.width, Math.max(100, rect.height - margin * 2) / this.height);
    this.zoom = Math.max(0.01, z);
    this.pan = { x: rect.width / 2, y: rect.height / 2 };
    this._changed();
  }

  /// 画面の点 (sx, sy) を動かさずに、ズームを factor 倍にする。
  zoomAt(factor, sx, sy) {
    const before = this.screenToImage(sx, sy);
    // Qt の set_zoom_around_canvas_center と同じ 5%〜1600%。
    this.zoom = Math.min(16, Math.max(0.05, this.zoom * factor));
    const after = this.imageToScreen(before.x, before.y);
    this.pan.x += sx - after.x;
    this.pan.y += sy - after.y;
    this._changed();
  }

  panBy(dx, dy) {
    this.pan.x += dx;
    this.pan.y += dy;
    this._changed();
  }

  /// 画像の中心を動かさずにズームを zoom にする（Qt の set_zoom_around_canvas_center）。
  setZoom(zoom) {
    this.zoom = Math.min(16, Math.max(0.05, zoom));
    this._changed();
  }

  /// 100% にして、画像の中心を表示の真ん中へ置く（show_canvas_at_100_percent）。
  showActual() {
    const rect = this.canvas.getBoundingClientRect();
    this.zoom = 1;
    this.pan = { x: rect.width / 2, y: rect.height / 2 };
    this._changed();
  }

  setFlippedVertical(flipped) {
    this.flippedV = flipped;
    this._changed();
  }

  setRotation(degrees) {
    this.rotation = ((degrees + 180) % 360 + 360) % 360 - 180;
    this._changed();
  }

  setFlipped(flipped) {
    this.flipped = flipped;
    this._changed();
  }

  /// キャンバスサイズの変更を、文書を変えずに表示だけで見せる。新しい大きさ width×height の
  /// キャンバスに、今の画像の左上を (dx, dy) に置いて描く。null で戻す。
  setResizePreview(preview) {
    this.resizePreview = preview ?? null;
    this.requestDraw();
  }

  /// 描く大きさ（プレビュー中は新しいキャンバスの大きさ）。
  _drawSize() {
    const p = this.resizePreview;
    return p ? { width: p.width, height: p.height } : { width: this.width, height: this.height };
  }

  /// 画像の座標 → 画面の座標の変換（2×3 の行列 [a, b, c, d, e, f]：x' = a x + c y + e）。
  _imageToScreenMatrix() {
    const r = (this.rotation * Math.PI) / 180;
    const cos = Math.cos(r) * this.zoom;
    const sin = Math.sin(r) * this.zoom;
    const fx = this.flipped ? -1 : 1;
    const fy = this.flippedV ? -1 : 1;
    // 画像の中心を原点にし、反転・拡大・回転のあと pan へ動かす。
    const size = this._drawSize();
    const cx = size.width / 2;
    const cy = size.height / 2;
    const a = cos * fx;
    const b = sin * fx;
    const c = -sin * fy;
    const d = cos * fy;
    const e = this.pan.x - (a * cx + c * cy);
    const f = this.pan.y - (b * cx + d * cy);
    return [a, b, c, d, e, f];
  }

  imageToScreen(x, y) {
    const [a, b, c, d, e, f] = this._imageToScreenMatrix();
    return { x: a * x + c * y + e, y: b * x + d * y + f };
  }

  screenToImage(sx, sy) {
    const [a, b, c, d, e, f] = this._imageToScreenMatrix();
    const det = a * d - b * c;
    const x = sx - e;
    const y = sy - f;
    return { x: (d * x - c * y) / det, y: (-b * x + a * y) / det };
  }

  /// 今つないであるテクスチャのフィルターを決める。mipmap のときはミップマップを作ってあること。
  /// 補間しないときは Qt と同じく、拡大も縮小も画素を間引くだけ（FastTransformation）。
  _filter(linear, mipmap = false) {
    const gl = this.gl;
    const min = mipmap ? gl.LINEAR_MIPMAP_LINEAR : linear ? gl.LINEAR : gl.NEAREST;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, min);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, linear ? gl.LINEAR : gl.NEAREST);
  }

  _dropPrepared() {
    if (this.prepared) {
      this.gl.deleteTexture(this.prepared.texture);
      this.gl.deleteFramebuffer(this.prepared.buffer);
    }
    this.prepared = null;
    this._dirty = null;
  }

  /// 先に処理した画像をつなぐ。変わった範囲だけを処理し直す。
  _bindPrepared() {
    const gl = this.gl;
    const { prepare, reach } = METHODS[this.smoothMethod];
    const { width, height } = this;
    if (!this.prepared) {
      const texture = gl.createTexture();
      const buffer = gl.createFramebuffer();
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      for (const k of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, k, gl.CLAMP_TO_EDGE);
      gl.bindFramebuffer(gl.FRAMEBUFFER, buffer);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
      this.prepared = { texture, buffer, mipmapStale: true };
      this._dirty = [0, 0, width, height];
    }
    if (this._dirty) {
      const left = Math.max(0, this._dirty[0] - reach);
      const top = Math.max(0, this._dirty[1] - reach);
      const right = Math.min(width, this._dirty[2] + reach);
      const bottom = Math.min(height, this._dirty[3] + reach);
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.prepared.buffer);
      gl.viewport(0, 0, width, height);
      gl.enable(gl.SCISSOR_TEST);
      gl.scissor(left, top, right - left, bottom - top);
      gl.disable(gl.BLEND);
      gl.useProgram(this.preparePrograms[prepare]);
      gl.bindTexture(gl.TEXTURE_2D, this.texture);
      this._filter(false);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      gl.enable(gl.BLEND);
      gl.disable(gl.SCISSOR_TEST);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, this.canvas.width, this.canvas.height);
      gl.useProgram(this.program);
      this._dirty = null;
      this.prepared.mipmapStale = true;
    }
    gl.bindTexture(gl.TEXTURE_2D, this.prepared.texture);
  }

  _dropAcross() {
    if (!this.across) return;
    this.gl.deleteTexture(this.across.texture);
    this.gl.deleteFramebuffer(this.across.buffer);
    this.across = null;
  }

  /// 今つないであるテクスチャを横に畳み込む（画面に出る行だけ）。縦は本番のシェーダーで行う。
  /// 縦横に分けると、1画素で読む画素が最大 144 から 24 に減る。
  _convolveAcross(level, footprint, [a, , , d, e, f], rect) {
    const gl = this.gl;
    const { width: w, height: h } = this.canvas;
    const rows = Math.max(1, this.height >> level);
    // 画面の上端・下端に当たる、段の画像の行。
    const ends = [(0 - f) / d, (rect.height - f) / d].map((y) => (y / this.height) * rows);
    const margin = 8;
    const first = Math.min(rows - 1, Math.max(0, Math.floor(Math.min(...ends)) - margin));
    const last = Math.min(rows, Math.max(first + 1, Math.ceil(Math.max(...ends)) + margin));
    const count = last - first;
    if (!this.across || this.across.width !== w || this.across.height < count) {
      this._dropAcross();
      const texture = gl.createTexture();
      const buffer = gl.createFramebuffer();
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, count, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      for (const k of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, k, gl.CLAMP_TO_EDGE);
      this._filter(false);
      gl.bindFramebuffer(gl.FRAMEBUFFER, buffer);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
      this.across = { texture, buffer, width: w, height: count };
    }
    // 書き込み先を読み取り側につないだままにしない。
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.across.buffer);
    gl.viewport(0, 0, w, this.across.height);
    gl.enable(gl.SCISSOR_TEST);
    gl.scissor(0, 0, w, count);
    gl.disable(gl.BLEND);
    gl.useProgram(this.acrossProgram);
    const u = this.acrossUniforms;
    gl.uniform1i(u.method, METHODS[this.smoothMethod].kernel);
    gl.uniform1f(u.footprint, footprint);
    gl.uniform1i(u.level, level);
    gl.uniform1i(u.firstRow, first);
    gl.uniform2f(u.column, rect.width / w / a / this.width, -e / a / this.width);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.enable(gl.BLEND);
    gl.disable(gl.SCISSOR_TEST);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.useProgram(this.program);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.across.texture);
    gl.activeTexture(gl.TEXTURE0);
    gl.uniform1i(this.uniforms.firstRow, first);
  }

  /// 画像の1画素が画面の1画素にちょうど当たるか（等倍で、回転が 90° の倍数）。
  /// このときは補間するとぼけるだけなので、画素をそのまま描く。
  _pixelExact() {
    const scale = this.zoom * (window.devicePixelRatio || 1);
    return Math.abs(scale - 1) < 1e-6 && this.rotation % 90 === 0;
  }

  _changed() {
    this.requestDraw();
    this.onchange?.();
  }

  requestDraw() {
    if (this._frame) return;
    this._frame = requestAnimationFrame(() => {
      this._frame = 0;
      this.draw();
    });
  }

  draw() {
    const gl = this.gl;
    const rect = this.canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, Math.round(rect.width * dpr));
    const h = Math.max(1, Math.round(rect.height * dpr));
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    gl.viewport(0, 0, w, h);
    gl.clearColor(...this.background, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (!this.width) return;
    // 画面の座標（CSS の px、y は下向き）→ クリップ座標（-1〜1、y は上向き）。
    const [a, b, c, d, e, f] = this._imageToScreenMatrix();
    const sx = 2 / rect.width;
    const sy = -2 / rect.height;
    // 列優先の 3×3。
    const m = new Float32Array([
      a * sx, b * sy, 0,
      c * sx, d * sy, 0,
      e * sx - 1, f * sy + 1, 1,
    ]);
    gl.useProgram(this.program);
    gl.bindVertexArray(this.vao);
    const size = this._drawSize();
    const preview = this.resizePreview;
    gl.uniform2f(this.uniforms.imageSize, size.width, size.height);
    gl.uniform1i(this.uniforms.resizing, preview ? 1 : 0);
    gl.uniform2f(this.uniforms.sourceOffset, preview?.dx ?? 0, preview?.dy ?? 0);
    gl.uniform2f(this.uniforms.sourceSize, this.width, this.height);
    gl.uniformMatrix3fv(this.uniforms.toClip, false, m);
    gl.uniform2f(this.uniforms.checkerOrigin, this.pan.x, this.pan.y);
    gl.uniform2f(this.uniforms.checkerScale, this.zoom * (this.flipped ? -1 : 1), this.zoom * (this.flippedV ? -1 : 1));
    gl.uniform1i(this.uniforms.checker, this.checker ? 1 : 0);
    gl.activeTexture(gl.TEXTURE0);
    // スムージング表示のときは「線を残す」の画像を使わず、元の画像を補間して描く。
    const want = this.useShrunk && !this.smooth && !preview ? this.shrinkSize() : null;
    const shrunk = want && this.shrunk && this.shrunk.width === want.width && this.shrunk.height === want.height;
    const smoothing = this.smooth && !shrunk;
    const smooth = smoothing && !this._pixelExact();
    // 境目の処理は等倍でも要る。写しだけなら、透明な所を補間するときだけ要る。
    const prepared = smoothing && (METHODS[this.smoothMethod].prepare !== "copy" || (smooth && this.checker));
    const method = smooth ? METHODS[this.smoothMethod].kernel : 0;
    const footprint = 1 / (this.zoom * dpr);
    // 縮小率が2の何乗かに当たる段。そこから残りの1〜2倍を核で縮める。
    const deepest = Math.floor(Math.log2(Math.max(this.width, this.height)));
    const level = Math.min(deepest, Math.floor(Math.log2(Math.max(footprint, 1)) + 1e-4));
    // 縦横に分けられるのは、画像の縦横が画面の縦横に重なるときだけ。
    const separated = method !== 0 && !preview && this.rotation % 180 === 0;
    gl.uniform1i(this.uniforms.method, method);
    gl.uniform1f(this.uniforms.footprint, footprint);
    gl.uniform1i(this.uniforms.level, level);
    gl.uniform1i(this.uniforms.separated, separated ? 1 : 0);
    gl.uniform1i(this.uniforms.premultiplied, prepared ? 1 : 0);
    if (prepared) this._bindPrepared();
    else gl.bindTexture(gl.TEXTURE_2D, shrunk ? this.shrunkTexture : this.texture);
    const mipmap = smooth && (method === 0 ? footprint > 1 : level > 0);
    this._filter(smooth, mipmap);
    if (mipmap && (prepared ? this.prepared.mipmapStale : this._mipmapStale)) {
      gl.generateMipmap(gl.TEXTURE_2D);
      if (prepared) this.prepared.mipmapStale = false;
      else this._mipmapStale = false;
    }
    if (separated) this._convolveAcross(level, footprint, [a, b, c, d, e, f], rect);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }
}
