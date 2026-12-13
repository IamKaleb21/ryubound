// The game half of the page: read frames from the backend, draw them on one WebGL2 canvas, send
// keys and the touch point back, and report the numbers the backend prints.
//
// Two transports, both unchanged from the spike: `ipc` (one `next_frame` per frame) and `ws` (a
// binary WebSocket on loopback). The socket carries the room's text messages too — a JSON string
// arrives on the same `onmessage` and is handed to `onMessage` untouched.

import { api } from './api.js';

const VERTEX = `#version 300 es
in vec2 p;
out vec2 uv;
void main() {
  uv = vec2((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
  gl_Position = vec4(p, 0.0, 1.0);
}`;

// The core's XRGB8888 reaches here as B, G, R, X per pixel; uploading it as RGBA and taking .bgr
// costs the backend no per-frame conversion at all.
const FRAGMENT = `#version 300 es
precision mediump float;
in vec2 uv;
uniform sampler2D t;
out vec4 o;
void main() {
  vec4 x = texture(t, uv);
  o = vec4(x.bgr, 1.0);
}`;

/**
 * @param {object} options
 * @param {HTMLCanvasElement} options.canvas
 * @param {HTMLElement} options.stage    the column the canvas is scaled into
 * @param {(message: object) => void} options.onMessage  text messages from the backend
 * @param {(text: string) => void} [options.onError]
 */
export function createGame({ canvas, stage, onMessage, onError }) {
  const gl = canvas.getContext('webgl2', {
    preserveDrawingBuffer: true,
    antialias: false,
    alpha: false,
  });
  if (!gl) {
    onError?.('WebGL2 is unavailable in this webview.');
    throw new Error('no webgl2');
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
  let pending = null;
  let socket = null;
  let running = false;
  let holdTouch = null;

  const stats = {
    // The measuring window opens with the first frame, not with the page: the core needs a moment
    // to load, and counting that second would only push every rate down.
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

  function compile(type, source) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      throw new Error(gl.getShaderInfoLog(shader) || 'shader compile failed');
    }
    return shader;
  }

  // ---- drawing ---------------------------------------------------------------------------------
  function draw(frame) {
    const size = frame.w * 65536 + frame.h;
    if (canvas.width !== frame.w || canvas.height !== frame.h) {
      canvas.width = frame.w;
      canvas.height = frame.h;
      gl.viewport(0, 0, frame.w, frame.h);
      fit();
    }
    if (!texture || textureSize !== size) {
      texture = texture || gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, frame.w, frame.h);
      gl.activeTexture(gl.TEXTURE0);
      textureSize = size;
    }
    gl.texSubImage2D(
      gl.TEXTURE_2D, 0, 0, 0, frame.w, frame.h, gl.RGBA, gl.UNSIGNED_BYTE, frame.bytes,
    );
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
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

  /** Scale the canvas to the biggest whole multiple of the core's pixels that fits. */
  function fit() {
    const style = getComputedStyle(stage);
    const padX = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const padY = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    const availableW = Math.max(1, stage.clientWidth - padX);
    const availableH = Math.max(1, stage.clientHeight - padY);
    const scale = Math.min(availableW / canvas.width, availableH / canvas.height);
    // Whole pixels when there is room for them, a plain fit when the window is tiny.
    const whole = Math.floor(scale);
    const used = whole >= 1 ? whole : scale;
    canvas.style.width = `${Math.round(canvas.width * used)}px`;
    canvas.style.height = `${Math.round(canvas.height * used)}px`;
  }

  // ---- frames ----------------------------------------------------------------------------------
  function onFrame(buffer) {
    if (!buffer || buffer.byteLength < 24) return;
    const head = new DataView(buffer);
    const index = Number(head.getBigUint64(0, true));
    const unixNs = Number(head.getBigUint64(8, true));
    const width = head.getUint16(16, true);
    const height = head.getUint16(18, true);
    const format = head.getUint32(20, true);
    if (!width || !height || buffer.byteLength < 24 + width * height * 4) return;
    if (!stats.started) {
      stats.started = performance.now();
      fit();
    }
    stats.received += 1;
    if (pending) stats.dropped += 1; // arrived before the previous one was drawn
    pending = {
      index,
      unixNs,
      w: width,
      h: height,
      format,
      bytes: new Uint8Array(buffer, 24, width * height * 4),
    };
  }

  async function pumpIpc() {
    while (running) {
      let body = null;
      try {
        body = await api.nextFrame();
      } catch (err) {
        console.error('next_frame', err);
        await new Promise((done) => setTimeout(done, 250));
        continue;
      }
      if (body && body.byteLength >= 24) onFrame(body);
    }
  }

  function pumpWs(port, token) {
    const url = `ws://127.0.0.1:${port}/?token=${token}`;
    return new Promise((resolve) => {
      const ws = new WebSocket(url);
      socket = ws;
      ws.binaryType = 'arraybuffer';
      ws.onopen = () => resolve(true);
      ws.onmessage = (event) => {
        if (typeof event.data === 'string') {
          try {
            onMessage?.(JSON.parse(event.data));
          } catch (err) {
            console.error('message', err);
          }
          return;
        }
        onFrame(event.data);
      };
      ws.onclose = () => {
        socket = null;
        if (!running) return;
        // The socket is the session: if it goes, the page says so instead of reconnecting blind.
        onError?.('The game socket closed.');
        resolve(false);
      };
      ws.onerror = () => ws.close();
    });
  }

  // ---- input -----------------------------------------------------------------------------------
  const held = new Set();

  function onKeyDown(event) {
    if (!running) return;
    if (event.code.startsWith('Arrow')) event.preventDefault();
    if (event.repeat) return;
    held.add(event.code);
    api.setKey(event.code, true);
  }

  function onKeyUp(event) {
    if (!running) return;
    held.delete(event.code);
    api.setKey(event.code, false);
  }

  function releaseKeys() {
    for (const code of held) api.setKey(code, false);
    held.clear();
  }

  function where(event) {
    const box = canvas.getBoundingClientRect();
    // The core's pixels, not the page's: the backend splits the two screens and scales to ±0x7FFF.
    return [
      ((event.clientX - box.left) / box.width) * canvas.width,
      ((event.clientY - box.top) / box.height) * canvas.height,
    ];
  }

  function onPointerDown(event) {
    canvas.setPointerCapture(event.pointerId);
    holdTouch = where(event);
    api.setTouch(holdTouch[0], holdTouch[1]);
  }

  function onPointerMove(event) {
    if (!holdTouch) return;
    const point = where(event);
    // A mouse moves far more often than the core reads it: only send whole-pixel changes.
    if (Math.abs(point[0] - holdTouch[0]) < 0.5 && Math.abs(point[1] - holdTouch[1]) < 0.5) return;
    holdTouch = point;
    api.setTouch(point[0], point[1]);
  }

  function onPointerUp() {
    if (!holdTouch) return;
    holdTouch = null;
    api.setTouch(null, null);
  }

  /** What the room panel shows right now, for the bench line. */
  function panelSummary() {
    const count = (selector) => document.querySelectorAll(selector).length;
    const me = document.getElementById('me-name')?.textContent.trim() ? 1 : 0;
    const friends = count('#friends > *');
    return `players=${me + friends} friends=${friends} rows=${count('#party > *')} ` +
      `fight=${count('#duel > *') > 0 ? 1 : 0} moves=${count('#moves > *')} errors=${globalThis.__ryuErrors || 0}`;
  }

  // ---- the numbers the backend prints ----------------------------------------------------------
  function report() {
    api.reportStats({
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
      panel: panelSummary(),
    });
  }

  let reportTimer = 0;
  const resize = new ResizeObserver(() => fit());
  resize.observe(stage);
  requestAnimationFrame(tick);

  return {
    /** Start reading frames: the socket the backend handed back, or the IPC pull. */
    async start({ transport = 'ws', wsPort, wsToken } = {}) {
      running = true;
      stats.started = 0;
      stats.received = 0;
      stats.drawn = 0;
      stats.dropped = 0;
      stats.ageSum = 0;
      stats.ageMax = 0;
      addEventListener('keydown', onKeyDown);
      addEventListener('keyup', onKeyUp);
      addEventListener('blur', releaseKeys);
      canvas.addEventListener('pointerdown', onPointerDown);
      canvas.addEventListener('pointermove', onPointerMove);
      canvas.addEventListener('pointerup', onPointerUp);
      canvas.addEventListener('pointercancel', onPointerUp);
      reportTimer = setInterval(report, 250);
      fit();
      if (transport === 'ws' && wsPort) {
        return pumpWs(wsPort, wsToken || '');
      }
      pumpIpc();
      return true;
    },

    /** Stop reading, drop the socket and forget the canvas: the session is over. */
    stop() {
      running = false;
      clearInterval(reportTimer);
      reportTimer = 0;
      removeEventListener('keydown', onKeyDown);
      removeEventListener('keyup', onKeyUp);
      removeEventListener('blur', releaseKeys);
      canvas.removeEventListener('pointerdown', onPointerDown);
      canvas.removeEventListener('pointermove', onPointerMove);
      canvas.removeEventListener('pointerup', onPointerUp);
      canvas.removeEventListener('pointercancel', onPointerUp);
      releaseKeys();
      onPointerUp();
      if (socket) {
        socket.onclose = null;
        socket.onmessage = null;
        socket.close();
        socket = null;
      }
      pending = null;
      gl.clearColor(0, 0, 0, 1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    },

    fit,

    /** The canvas as a PNG data URL, for the one picture a run keeps. */
    snapshot() {
      return canvas.toDataURL('image/png');
    },

    stats,
  };
}
