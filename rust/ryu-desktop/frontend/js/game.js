// The game half of the page: read frames from the backend, draw the two DS screens on one canvas,
// send keys and the touch point back, and report the numbers the backend prints.
//
// Two transports, both unchanged from the spike: `ipc` (one `next_frame` per frame) and `ws` (a
// binary WebSocket on loopback). The socket carries the room's text messages too — a JSON string
// arrives on the same `onmessage` and is handed to `onMessage` untouched.
//
// The layout is not baked in: `layout.js` answers where each screen goes, and this file draws one
// textured quad per screen (a sub-rect of the 256x384 frame texture) wherever that rect says. A
// webview without WebGL2 — and the sample pages `?fixture=…` — get a 2D placeholder instead, so the
// arrangement is visible (and screenshot-able) with no GPU and no session.

import { api } from './api.js';
import { compute, hitTest, normalize, DEFAULTS } from './layout.js';

const VERTEX = `#version 300 es
in vec2 p;
uniform vec2 uCentre;
uniform vec2 uHalf;
uniform vec2 uCanvas;
uniform float uC;
uniform float uS;
out vec2 vTex;
void main() {
  // p is the screen's own corner: the texture reads straight from it, and the quad's position is
  // that same corner turned. Rotating the quad is what turns the picture.
  vec2 turned = vec2(p.x * uC - p.y * uS, p.x * uS + p.y * uC);
  vec2 pixel = uCentre + turned * uHalf;
  vTex = p;
  gl_Position = vec4(
    pixel.x / uCanvas.x * 2.0 - 1.0,
    1.0 - pixel.y / uCanvas.y * 2.0,
    0.0, 1.0);
}`;

// The core's XRGB8888 reaches here as B, G, R, X per pixel; uploading it as RGBA and taking .bgr
// costs the backend no per-frame conversion at all.
const FRAGMENT = `#version 300 es
precision mediump float;
in vec2 vTex;
uniform sampler2D t;
uniform vec4 uUv;
out vec4 o;
void main() {
  vec4 x = texture(t, uUv.xy + vTex * uUv.zw);
  o = vec4(x.bgr, 1.0);
}`;

const SCREENS = ['top', 'bottom'];

/**
 * @param {object} options
 * @param {HTMLCanvasElement} options.canvas
 * @param {HTMLElement} options.stage       the column the canvas fills
 * @param {(message: object) => void} options.onMessage  text messages from the backend
 * @param {(text: string) => void} [options.onError]
 * @param {object} [options.layout]         the layout to start with
 * @param {boolean} [options.placeholder]   draw the labelled stand-in screens, never the core's
 */
export function createGame({ canvas, stage, onMessage, onError, layout, placeholder = false }) {
  const ring = stage.querySelector('.screen-frame');
  const dpr = () => Math.min(3, Math.max(1, globalThis.devicePixelRatio || 1));

  let options = normalize({ ...DEFAULTS, ...layout });
  let outcome = compute({ w: 1, h: 1 }, options);
  let stageSize = { w: 1, h: 1 };
  let filterNow = '';
  let lastFrame = null;
  let uniforms = null;

  // WebGL2 is the real renderer. A fixture page asks for the labelled stand-in; a webview without
  // WebGL2 still plays through a 2D canvas, so the screens are never blank for want of a GPU.
  const fixture = Boolean(placeholder);
  let gl = null;
  let ctx = null;
  let twoD = fixture;
  if (!twoD) {
    gl = canvas.getContext('webgl2', {
      preserveDrawingBuffer: true,
      antialias: false,
      alpha: true,
      premultipliedAlpha: true,
    });
    if (gl) initGl();
  }
  if (!gl) {
    twoD = true;
    ctx = canvas.getContext('2d');
    if (!ctx) {
      onError?.('Neither WebGL2 nor a 2D canvas is available in this webview.');
      throw new Error('no canvas');
    }
    if (!fixture) onError?.('WebGL2 is unavailable here — the screens are drawn in 2D.');
  }

  let texture = null;
  let textureSize = 0;
  let pending = null;
  let socket = null;
  let running = false;
  let pressed = false;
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
    renderer: gl ? gl.getParameter(gl.RENDERER) : 'canvas2d',
    vendor: gl ? gl.getParameter(gl.VENDOR) : 'Ryubound',
    version: gl ? gl.getParameter(gl.VERSION) : '2d',
  };
  const debug = gl?.getExtension('WEBGL_debug_renderer_info');
  if (debug) {
    stats.renderer = gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) || stats.renderer;
    stats.vendor = gl.getParameter(debug.UNMASKED_VENDOR_WEBGL) || stats.vendor;
  }

  function initGl() {
    const program = gl.createProgram();
    gl.attachShader(program, compile(gl.VERTEX_SHADER, VERTEX));
    gl.attachShader(program, compile(gl.FRAGMENT_SHADER, FRAGMENT));
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      throw new Error(gl.getProgramInfoLog(program) || 'shader link failed');
    }
    gl.useProgram(program);
    const quad = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, quad);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const corner = gl.getAttribLocation(program, 'p');
    gl.enableVertexAttribArray(corner);
    gl.vertexAttribPointer(corner, 2, gl.FLOAT, false, 0, 0);
    gl.uniform1i(gl.getUniformLocation(program, 't'), 0);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    const at = (name) => gl.getUniformLocation(program, name);
    uniforms = {
      centre: at('uCentre'),
      half: at('uHalf'),
      canvas: at('uCanvas'),
      cos: at('uC'),
      sin: at('uS'),
      uv: at('uUv'),
    };
    gl.clearColor(0, 0, 0, 0);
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

  // ---- the layout -----------------------------------------------------------------------------
  function ringAt(block) {
    if (!ring) return;
    if (!block) {
      ring.hidden = true;
      return;
    }
    ring.hidden = false;
    const style = getComputedStyle(stage);
    const left = parseFloat(style.paddingLeft) + parseFloat(style.borderLeftWidth || '0');
    const top = parseFloat(style.paddingTop) + parseFloat(style.borderTopWidth || '0');
    ring.style.left = `${left + block.x}px`;
    ring.style.top = `${top + block.y}px`;
    ring.style.width = `${block.w}px`;
    ring.style.height = `${block.h}px`;
  }

  /** Size the canvas to the stage's content box and recompute where the screens go. */
  function fit() {
    const style = getComputedStyle(stage);
    const padX = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const padY = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    stageSize = {
      w: Math.max(1, Math.round(stage.clientWidth - padX)),
      h: Math.max(1, Math.round(stage.clientHeight - padY)),
    };
    canvas.style.left = `${style.paddingLeft}`;
    canvas.style.top = `${style.paddingTop}`;
    canvas.style.width = `${stageSize.w}px`;
    canvas.style.height = `${stageSize.h}px`;
    const ratio = dpr();
    const deviceW = Math.max(1, Math.round(stageSize.w * ratio));
    const deviceH = Math.max(1, Math.round(stageSize.h * ratio));
    if (canvas.width !== deviceW || canvas.height !== deviceH) {
      canvas.width = deviceW;
      canvas.height = deviceH;
    }
    if (gl) gl.viewport(0, 0, canvas.width, canvas.height);
    outcome = compute(stageSize, options);
    ringAt(outcome.block);
    render();
  }

  function render() {
    if (gl) drawScreens();
    else drawPlaceholder(lastFrame);
  }

  // ---- drawing ---------------------------------------------------------------------------------
  function upload(frame) {
    const size = frame.w * 65536 + frame.h;
    if (!texture || textureSize !== size) {
      texture = texture || gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, frame.w, frame.h);
      gl.activeTexture(gl.TEXTURE0);
      textureSize = size;
      filterNow = '';
    }
    setFilter();
    gl.texSubImage2D(
      gl.TEXTURE_2D, 0, 0, 0, frame.w, frame.h, gl.RGBA, gl.UNSIGNED_BYTE, frame.bytes,
    );
  }

  function setFilter() {
    if (filterNow === options.filter) return;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER,
      options.filter === 'linear' ? gl.LINEAR : gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER,
      options.filter === 'linear' ? gl.LINEAR : gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    filterNow = options.filter;
  }

  /** One quad per screen, cut from the frame texture and turned by the layout. */
  function drawScreens() {
    if (!gl) return;
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (!texture) return;
    const k = canvas.width / Math.max(1, stageSize.w);
    for (const which of SCREENS) {
      const rect = outcome.screens[which];
      if (!rect) continue;
      const w = rect.w * k;
      const h = rect.h * k;
      const rad = rect.orientation * Math.PI / 180;
      gl.uniform2f(uniforms.centre, rect.x * k + w / 2, rect.y * k + h / 2);
      gl.uniform2f(uniforms.half, w / 2, h / 2);
      gl.uniform2f(uniforms.canvas, canvas.width, canvas.height);
      gl.uniform1f(uniforms.cos, Math.cos(rad));
      gl.uniform1f(uniforms.sin, Math.sin(rad));
      // The frame is 256x384: the top screen is the upper half, the bottom screen the lower one.
      gl.uniform4f(uniforms.uv, 0.5, which === 'top' ? 0.25 : 0.75, 0.5, 0.25);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
  }

  function drawFrame(frame) {
    lastFrame = frame;
    if (twoD) return drawPlaceholder(frame);
    upload(frame);
    drawScreens();
  }

  // ---- the 2D stand-in (no WebGL2, and every fixture page) --------------------------------------
  let palette = null;
  let sheet = null;

  function tokens() {
    if (palette) return palette;
    const style = getComputedStyle(document.documentElement);
    const value = (name, fallback) => style.getPropertyValue(name).trim() || fallback;
    palette = {
      fill: value('--stage-mid', '#120c1e'),
      line: value('--line-strong', '#3a2b52'),
      ink: value('--ink', '#f4ede1'),
      faint: value('--faint', '#7d6f8c'),
      gold: value('--gold', '#d9b26a'),
      mono: value('--mono', 'ui-monospace, monospace'),
    };
    return palette;
  }

  function drawPlaceholder(frame = null) {
    if (!ctx) return;
    const showFrame = Boolean(frame) && !fixture;
    const p = tokens();
    const k = canvas.width / Math.max(1, stageSize.w);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (showFrame) {
      // A session without WebGL2 still plays: the frame is unpacked once into a bitmap.
      if (!sheet) {
        sheet = document.createElement('canvas');
        sheet.width = 256;
        sheet.height = 384;
      }
      const flat = sheet.getContext('2d');
      const image = flat.createImageData(256, 384);
      for (let i = 0, j = 0; i < image.data.length; i += 4, j += 4) {
        const b = frame.bytes[j];
        const g = frame.bytes[j + 1];
        const r = frame.bytes[j + 2];
        image.data[i] = r;
        image.data[i + 1] = g;
        image.data[i + 2] = b;
        image.data[i + 3] = 255;
      }
      flat.putImageData(image, 0, 0);
    }
    for (const which of SCREENS) {
      const rect = outcome.screens[which];
      if (!rect) continue;
      const x = rect.x * k;
      const y = rect.y * k;
      const w = rect.w * k;
      const h = rect.h * k;
      const quarter = rect.orientation % 180 !== 0;
      const localW = quarter ? h : w;
      const localH = quarter ? w : h;
      ctx.save();
      ctx.translate(x + w / 2, y + h / 2);
      ctx.rotate(rect.orientation * Math.PI / 180);
      if (showFrame && sheet) {
        ctx.imageSmoothingEnabled = options.filter === 'linear';
        ctx.drawImage(sheet, 0, which === 'top' ? 0 : 192, 256, 192,
          -localW / 2, -localH / 2, localW, localH);
      } else {
        ctx.fillStyle = p.fill;
        ctx.fillRect(-localW / 2, -localH / 2, localW, localH);
        ctx.strokeStyle = p.line;
        ctx.lineWidth = Math.max(1, k);
        ctx.strokeRect(-localW / 2, -localH / 2, localW, localH);
        // The grid is the point: it makes one screen legible as a screen, whatever its size.
        ctx.strokeStyle = p.faint;
        ctx.globalAlpha = 0.18;
        ctx.beginPath();
        for (let i = 1; i < 4; i += 1) {
          const gx = -localW / 2 + (localW * i) / 4;
          ctx.moveTo(gx, -localH / 2);
          ctx.lineTo(gx, localH / 2);
        }
        for (let i = 1; i < 3; i += 1) {
          const gy = -localH / 2 + (localH * i) / 3;
          ctx.moveTo(-localW / 2, gy);
          ctx.lineTo(localW / 2, gy);
        }
        ctx.stroke();
        ctx.globalAlpha = 1;
        ctx.fillStyle = p.ink;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        const big = Math.max(10 * k, Math.min(localW * 0.07, 30 * k));
        ctx.font = `600 ${big}px ${p.mono}`;
        ctx.fillText(which === 'top' ? 'TOP' : 'BOTTOM', 0, -big * 0.5);
        ctx.fillStyle = p.faint;
        ctx.font = `${big * 0.55}px ${p.mono}`;
        ctx.fillText('256 × 192', 0, big * 0.9);
        ctx.strokeStyle = p.gold;
        ctx.globalAlpha = 0.6;
        ctx.beginPath();
        ctx.moveTo(-localW * 0.08, big * 0.1);
        ctx.lineTo(localW * 0.08, big * 0.1);
        ctx.stroke();
        ctx.globalAlpha = 1;
      }
      ctx.restore();
    }
  }

  // One rAF loop: count the refresh, draw whatever the newest frame is, measure its age.
  function tick() {
    requestAnimationFrame(tick);
    stats.raf += 1;
    if (!pending) return;
    const frame = pending;
    pending = null;
    drawFrame(frame);
    stats.drawn += 1;
    const nowMs = performance.timeOrigin + performance.now();
    const age = nowMs - frame.unixNs / 1e6;
    if (Number.isFinite(age) && age >= 0) {
      stats.ageSum += age;
      if (age > stats.ageMax) stats.ageMax = age;
    }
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
  let inputAllowed = true;

  function onKeyDown(event) {
    if (!running || !inputAllowed) return;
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
    // Stage pixels, not the canvas's: the layout module owns the mapping to the DS screen.
    return [
      ((event.clientX - box.left) / Math.max(1, box.width)) * stageSize.w,
      ((event.clientY - box.top) / Math.max(1, box.height)) * stageSize.h,
    ];
  }

  /** The pointer as a DS bottom-screen point, or null when it is anywhere else. */
  function touchOf(event) {
    const [x, y] = where(event);
    return hitTest(outcome, x, y);
  }

  function sendTouch(point) {
    if (!point) {
      api.setTouch(null, null);
      return;
    }
    // The core's frame is 256x384 and its bottom screen starts at y=192; +0.5 is the pixel centre.
    api.setTouch(point.x + 0.5, 192 + point.y + 0.5);
  }

  /** Report the pointer while it is held down; a pointer that leaves the bottom screen lets go. */
  function track(event) {
    const point = touchOf(event);
    if (!point) {
      if (holdTouch) {
        holdTouch = null;
        sendTouch(null);
      }
      return;
    }
    // A mouse moves far more often than the core reads it: only send whole-pixel changes.
    if (holdTouch && point.x === holdTouch.x && point.y === holdTouch.y) return;
    holdTouch = point;
    sendTouch(point);
  }

  function onPointerDown(event) {
    pressed = true;
    canvas.setPointerCapture(event.pointerId);
    track(event);
  }

  function onPointerMove(event) {
    if (pressed) track(event);
  }

  function onPointerUp() {
    if (!pressed && !holdTouch) return;
    pressed = false;
    holdTouch = null;
    sendTouch(null);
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
  addEventListener('resize', fit);
  requestAnimationFrame(tick);
  fit();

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
      lastFrame = null;
      if (gl) {
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT);
      }
      if (ctx) drawPlaceholder();
    },

    fit,

    /** A new arrangement: recompute, redraw what is already on screen, and keep the choice. */
    setLayout(next) {
      options = normalize({ ...options, ...next });
      filterNow = '';
      fit();
      return options;
    },

    layout() {
      return { ...options };
    },

    /** The settings popover takes the keyboard: the game must not read the arrows it uses. */
    setInputEnabled(allowed) {
      inputAllowed = Boolean(allowed);
      if (!inputAllowed) releaseKeys();
    },

    outcome() {
      return outcome;
    },

    /** The canvas as a PNG data URL, for the one picture a run keeps. */
    snapshot() {
      return canvas.toDataURL('image/png');
    },

    stats,
  };
}
