// The spike's whole client: read frames (raw IPC or a binary WebSocket), draw them on a WebGL2
// canvas, send keys and the touch point back, and report the numbers the backend prints.
//
// No bundler and no framework: this file and style.css are the app. A full ryu window would restyle
// exactly this page, which is the point of the spike (a canvas the front owns, not a native window).

const q = new URLSearchParams(location.search);
const TRANSPORT = q.get('transport') || 'ipc';
const BENCH = q.get('bench') === '1';
const WANT_PNG = q.get('png') === '1';

const { invoke } = window.__TAURI__.core;

const canvas = document.getElementById('screen');
const hud = document.getElementById('numbers');
const gl = canvas.getContext('webgl2', { preserveDrawingBuffer: true, antialias: false, alpha: false });
if (!gl) {
  document.body.textContent = 'WebGL2 is unavailable in this webview.';
  throw new Error('no webgl2');
}

// ---- WebGL2: one texture, one full-screen quad, R and B swapped in the shader -------------------
// The core's XRGB8888 reaches here as B, G, R, X per pixel; uploading it as RGBA and taking .bgr
// costs the backend no per-frame conversion at all.
const VERTEX = `#version 300 es
in vec2 p;
out vec2 uv;
void main() {
  uv = vec2((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
  gl_Position = vec4(p, 0.0, 1.0);
}`;
const FRAGMENT = `#version 300 es
precision mediump float;
in vec2 uv;
uniform sampler2D t;
out vec4 o;
void main() {
  vec4 x = texture(t, uv);
  o = vec4(x.bgr, 1.0);
}`;

function compile(type, source) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    throw new Error(gl.getShaderInfoLog(shader) || 'shader compile failed');
  }
  return shader;
}

const program = gl.createProgram();
gl.attachShader(program, compile(gl.VERTEX_SHADER, VERTEX));
gl.attachShader(program, compile(gl.FRAGMENT_SHADER, FRAGMENT));
gl.linkProgram(program);
gl.useProgram(program);
const quad = gl.createBuffer();
gl.bindBuffer(gl.ARRAY_BUFFER, quad);
gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
const corner = gl.getAttribLocation(program, 'p');
gl.enableVertexAttribArray(corner);
gl.vertexAttribPointer(corner, 2, gl.FLOAT, false, 0, 0);
gl.uniform1i(gl.getUniformLocation(program, 't'), 0);
gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

let texture = null;
let textureSize = 0;

function draw(f) {
  const size = f.w * 65536 + f.h;
  if (canvas.width !== f.w || canvas.height !== f.h) {
    canvas.width = f.w;
    canvas.height = f.h;
    gl.viewport(0, 0, f.w, f.h);
  }
  if (!texture || textureSize !== size) {
    texture = texture || gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, f.w, f.h);
    gl.activeTexture(gl.TEXTURE0);
    textureSize = size;
  }
  gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, f.w, f.h, gl.RGBA, gl.UNSIGNED_BYTE, f.bytes);
  gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
}

// ---- the numbers the backend prints ------------------------------------------------------------
const stats = {
  // The measuring window opens with the first frame, not with the page: the core needs a moment to
  // load, and counting that second would only push every rate down.
  started: 0,
  raf: 0,
  received: 0,
  drawn: 0,
  dropped: 0,
  ageSum: 0,
  ageMax: 0,
  renderer: gl.getParameter(gl.RENDERER),
  vendor: gl.getParameter(gl.VENDOR),
  version: gl.getParameter(gl.VERSION),
};
const debug = gl.getExtension('WEBGL_debug_renderer_info');
if (debug) {
  stats.renderer = gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) || stats.renderer;
  stats.vendor = gl.getParameter(debug.UNMASKED_VENDOR_WEBGL) || stats.vendor;
}

// ---- frames: header (24 bytes) + pixels --------------------------------------------------------
let pending = null;

function onFrame(buffer) {
  if (!buffer || buffer.byteLength < 24) return;
  const head = new DataView(buffer);
  const index = Number(head.getBigUint64(0, true));
  const unixNs = Number(head.getBigUint64(8, true));
  const width = head.getUint16(16, true);
  const height = head.getUint16(18, true);
  const format = head.getUint32(20, true);
  if (!width || !height || buffer.byteLength < 24 + width * height * 4) return;
  if (!stats.started) stats.started = performance.now();
  stats.received += 1;
  if (pending) stats.dropped += 1; // arrived before the previous one was drawn
  pending = { index, unixNs, w: width, h: height, format, bytes: new Uint8Array(buffer, 24, width * height * 4) };
}

// One rAF loop: count the refresh, draw whatever the newest frame is, measure its age.
function tick() {
  requestAnimationFrame(tick);
  stats.raf += 1;
  if (!pending) return;
  const frame = pending;
  pending = null;
  draw(frame);
  stats.drawn += 1;
  const nowMs = performance.timeOrigin + performance.now();
  const age = nowMs - frame.unixNs / 1e6;
  if (Number.isFinite(age) && age >= 0) {
    stats.ageSum += age;
    if (age > stats.ageMax) stats.ageMax = age;
  }
}
requestAnimationFrame(tick);

// ---- transports --------------------------------------------------------------------------------
let alive = true;

async function pumpIpc() {
  while (alive) {
    let body = null;
    try {
      body = await invoke('next_frame');
    } catch (err) {
      console.error('next_frame', err);
      await new Promise((done) => setTimeout(done, 250));
      continue;
    }
    if (body && body.byteLength >= 24) onFrame(body);
  }
}

function pumpWs() {
  const port = q.get('ws_port');
  const token = q.get('ws_token') || '';
  const socket = new WebSocket(`ws://127.0.0.1:${port}/?token=${token}`);
  socket.binaryType = 'arraybuffer';
  socket.onmessage = (event) => onFrame(event.data);
  socket.onclose = () => {
    if (alive) setTimeout(pumpWs, 500);
  };
  socket.onerror = () => socket.close();
}

if (TRANSPORT === 'ws') pumpWs();
else pumpIpc();

// ---- input: keyboard → the core's buttons, pointer on the bottom screen → touch ------------------
const held = new Set();

addEventListener('keydown', (event) => {
  if (event.code.startsWith('Arrow')) event.preventDefault();
  if (event.repeat) return;
  held.add(event.code);
  invoke('set_key', { key: event.code, down: true });
});
addEventListener('keyup', (event) => {
  held.delete(event.code);
  invoke('set_key', { key: event.code, down: false });
});
addEventListener('blur', () => {
  for (const code of held) invoke('set_key', { key: code, down: false });
  held.clear();
});

let touching = false;
let lastTouch = null;

function where(event) {
  const box = canvas.getBoundingClientRect();
  // The core's pixels, not the page's: the backend splits the two screens and scales to ±0x7FFF.
  return [
    ((event.clientX - box.left) / box.width) * canvas.width,
    ((event.clientY - box.top) / box.height) * canvas.height,
  ];
}

canvas.addEventListener('pointerdown', (event) => {
  touching = true;
  canvas.setPointerCapture(event.pointerId);
  lastTouch = where(event);
  invoke('set_touch', { x: lastTouch[0], y: lastTouch[1] });
});
canvas.addEventListener('pointermove', (event) => {
  if (!touching) return;
  const point = where(event);
  // A mouse moves far more often than the core reads it: only send whole-pixel changes.
  if (lastTouch && Math.abs(point[0] - lastTouch[0]) < 0.5 && Math.abs(point[1] - lastTouch[1]) < 0.5) return;
  lastTouch = point;
  invoke('set_touch', { x: point[0], y: point[1] });
});
function release(event) {
  if (!touching) return;
  touching = false;
  lastTouch = null;
  invoke('set_touch', { x: null, y: null });
}
canvas.addEventListener('pointerup', release);
canvas.addEventListener('pointercancel', release);

// ---- what the backend prints, four times a second ----------------------------------------------
function fps(count, seconds) {
  return seconds > 0 ? count / seconds : 0;
}

function secondsSinceFirstFrame() {
  return stats.started ? (performance.now() - stats.started) / 1000 : 0;
}

function rows() {
  const seconds = secondsSinceFirstFrame();
  return [
    ['raf', `${fps(stats.raf, seconds).toFixed(1)} fps`],
    ['received', `${fps(stats.received, seconds).toFixed(1)}/s`],
    ['drawn', `${fps(stats.drawn, seconds).toFixed(1)}/s`],
    ['dropped', String(stats.dropped)],
    ['age avg', `${(stats.drawn ? stats.ageSum / stats.drawn : 0).toFixed(1)} ms`],
    ['age max', `${stats.ageMax.toFixed(1)} ms`],
    ['renderer', stats.renderer],
  ];
}

function show() {
  hud.replaceChildren(
    ...rows().flatMap(([name, value]) => {
      const dt = document.createElement('dt');
      dt.textContent = name;
      const dd = document.createElement('dd');
      dd.textContent = value;
      return [dt, dd];
    }),
  );
}

function report() {
  invoke('report_stats', {
    report: {
      elapsed_ms: stats.started ? performance.now() - stats.started : 0,
      raf: stats.raf,
      received: stats.received,
      drawn: stats.drawn,
      dropped: stats.dropped,
      age_sum_ms: stats.ageSum,
      age_max_ms: stats.ageMax,
      renderer: stats.renderer,
      vendor: stats.vendor,
      gl_version: stats.version,
    },
  }).catch((err) => console.error('report_stats', err));
}

setInterval(() => {
  report();
  if (!BENCH) show();
}, 250);
if (BENCH) document.body.classList.add('bench');

// A bench run presses one key from the page itself, so the whole page → backend → core input path
// shows up in the backend's `keys 0x…` column without anyone at the keyboard.
if (BENCH) {
  setTimeout(() => {
    dispatchEvent(new KeyboardEvent('keydown', { code: 'KeyX' }));
    setTimeout(() => dispatchEvent(new KeyboardEvent('keyup', { code: 'KeyX' })), 1500);
  }, 8000);
}

// The one picture this run keeps (never a desktop screenshot): the game canvas, once, ~10 s in.
if (WANT_PNG) {
  setTimeout(async () => {
    try {
      const data = canvas.toDataURL('image/png');
      const path = await invoke('save_png', { data });
      console.log('png saved to', path);
    } catch (err) {
      console.error('save_png', err);
    }
  }, 10000);
}

addEventListener('beforeunload', () => {
  alive = false;
});
