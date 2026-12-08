/* ============================================================================
 * ET4510 LCR 电桥 Web 控制台
 * 纯原生 ES2020，无框架、无构建步骤、无外部依赖。
 * 后端 API 前缀 /api/v1；file:// 或 ?mock=1 时进入完全离线的模拟模式。
 * ==========================================================================*/
(() => {
  'use strict';

  /* ============================ 常量 ============================ */
  const API = '/api/v1';
  const IS_MOCK = location.protocol === 'file:' || new URLSearchParams(location.search).has('mock');
  const PAGES = ['measure', 'sweep', 'setup', 'comparator', 'list', 'system'];
  const PREFIX_FACTOR = [
    ['G', 1e9], ['M', 1e6], ['k', 1e3], ['', 1],
    ['m', 1e-3], ['u', 1e-6], ['n', 1e-9], ['p', 1e-12],
  ];
  const PREFIX_DISPLAY = { u: 'µ' };
  const COLORS = {
    cyan: '#3fc8c0', amber: '#d9a441', red: '#d9635c', green: '#5cb87a',
    grid: 'rgba(170,185,178,0.13)', gridSoft: 'rgba(170,185,178,0.06)',
    text: '#a7b0aa', dim: '#646e68', axis: '#7a857e',
  };
  const FREQ_PRESETS = [100, 120, 200, 400, 800, 1000, 2000, 4000, 8000, 10000, 20000, 40000, 50000, 80000, 100000];
  const RANGE = { freq: [10, 100000], level: [10, 2000], bias: [0, 1500] };

  /* ============================ 小工具 ============================ */
  const $ = (id) => document.getElementById(id);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const nowMs = () => (typeof performance !== 'undefined' ? performance.now() : Date.now());
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const escapeRegExp = (s) => String(s).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function setText(id, text) {
    const node = $(id);
    if (node && node.textContent !== text) node.textContent = text;
  }

  class ApiError extends Error {
    constructor(message, status) {
      super(message);
      this.name = 'ApiError';
      this.status = status;
    }
  }

  /* ============================ 数值格式 ============================ */
  function prefixDisplay(prefix) {
    return prefix ? (PREFIX_DISPLAY[prefix] || prefix) : '';
  }

  function choosePrefix(base) {
    const abs = Math.abs(base);
    if (!Number.isFinite(abs) || abs === 0) return ['', 1];
    for (const pair of PREFIX_FACTOR) if (abs >= pair[1]) return pair;
    return PREFIX_FACTOR[PREFIX_FACTOR.length - 1];
  }

  function fmtNumber(v, sig = 5) {
    if (v === null || v === undefined || !Number.isFinite(v)) return '—';
    if (v === 0) return '0.0000';
    const abs = Math.abs(v);
    const digitsBefore = Math.floor(Math.log10(abs)) + 1;
    const decimals = clamp(sig - digitsBefore, 0, 9);
    return v.toFixed(decimals);
  }

  /** 归一到带 SI 前缀的短标签，例如 -123.5 m、1.000 k */
  function fmtSI(v, sig = 4) {
    if (v === null || v === undefined || !Number.isFinite(v)) return '—';
    if (v === 0) return '0';
    const [prefix, factor] = choosePrefix(v);
    return fmtNumber(v / factor, sig) + (prefix ? ' ' + prefix : '');
  }

  function fmtHz(v, sig = 4) {
    if (v === null || v === undefined || !Number.isFinite(v)) return '—';
    const [prefix, factor] = choosePrefix(v);
    return fmtNumber(v / factor, sig) + ' ' + prefixDisplay(prefix) + 'Hz';
  }

  function fmtFreqShort(v) {
    if (!Number.isFinite(v)) return '—';
    if (v >= 1e6) return (v / 1e6) + 'M';
    if (v >= 1e3) return (v / 1e3) + 'k';
    return String(v);
  }

  function fmtMv(v) {
    if (!Number.isFinite(v)) return '—';
    if (Math.abs(v) >= 1000) return fmtNumber(v / 1000, 4) + ' V';
    return fmtNumber(v, 4) + ' mV';
  }

  function fmtClock(tsSeconds) {
    if (!Number.isFinite(tsSeconds)) return '—';
    const d = new Date(tsSeconds * 1000);
    const p = (n) => String(n).padStart(2, '0');
    return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  }

  function fmtUptime(seconds) {
    if (!Number.isFinite(seconds)) return '—';
    const s = Math.max(0, Math.floor(seconds));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const sec = s % 60;
    if (h > 0) return `${h} 小时 ${m} 分`;
    if (m > 0) return `${m} 分 ${sec} 秒`;
    return `${sec} 秒`;
  }

  /** 把读数拆成可展示的片段 */
  function readingParts(raw) {
    const o = raw || {};
    const prefix = typeof o.prefix === 'string' ? o.prefix : '';
    return {
      overload: !!o.overload || o.value === null || o.value === undefined,
      value: o.value,
      prefix,
      prefixDisplay: prefixDisplay(prefix),
      unit: o.unit || '',
      label: o.label || '—',
      text: o.text || '',
    };
  }

  function unitTag(parts) {
    return (parts.prefixDisplay || '') + (parts.unit || '');
  }

  /* ============================ 枚举归一 ============================ */
  const ENUM_ALIAS = {
    MEDIUM: 'MED', MED: 'MED', FAST: 'FAST', SLOW: 'SLOW',
    SERIAL: 'SER', SERIES: 'SER', SER: 'SER', PAL: 'PAR', PARALLEL: 'PAR', PALLEL: 'PAR', PAR: 'PAR',
    DEFAULT: 'DEFAULT', LAST: 'LAST',
    SEQ: 'SEQUENCE', SEQUENCE: 'SEQUENCE', STEP: 'STEP',
    MEAS: 'MEASUREMENT', MEASUREMENT: 'MEASUREMENT', COMPSET: 'COMPSET', SYSTEM: 'SYSTEM',
    LON: 'LON', SHO: 'SHO', SHORT: 'SHO', OFF: 'OFF',
    ON: 'ON', INTERNAL: 'INT', MANUAL: 'MAN', EXTERNAL: 'EXT',
  };
  function normEnum(v) {
    if (v === null || v === undefined) return '';
    const up = String(v).toUpperCase();
    return ENUM_ALIAS[up] || up;
  }

  function setSelectValue(select, raw) {
    if (!select || raw === null || raw === undefined) return false;
    const target = String(raw).toLowerCase();
    const options = Array.from(select.options);
    let opt = options.find((o) => o.value.toLowerCase() === target);
    if (!opt) opt = options.find((o) => o.value.toLowerCase().startsWith(target) || target.startsWith(o.value.toLowerCase()));
    if (opt) { select.value = opt.value; return true; }
    return false;
  }

  function setSegActive(root, attr, raw) {
    if (!root) return;
    const target = normEnum(raw);
    $$('button[' + attr + ']', root).forEach((btn) => {
      const active = normEnum(btn.getAttribute(attr)) === target;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
  }

  /* ============================ 通用绘图 ============================ */
  function niceTicks(min, max, count = 5) {
    if (!Number.isFinite(min) || !Number.isFinite(max)) return [];
    if (Math.abs(max - min) < 1e-12) {
      const pad = Math.abs(max) * 0.001 || 1;
      min -= pad; max += pad;
    }
    const raw = (max - min) / Math.max(1, count);
    const mag = Math.pow(10, Math.floor(Math.log10(raw)));
    const norm = raw / mag;
    let step = (norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 5 ? 5 : 10) * mag;
    const out = [];
    for (let v = Math.ceil(min / step) * step; v <= max + step * 1e-6; v += step) {
      out.push(Number(v.toFixed(12)));
    }
    return out;
  }

  function valueRange(values) {
    let min = Infinity, max = -Infinity;
    for (const v of values) {
      if (Number.isFinite(v)) { if (v < min) min = v; if (v > max) max = v; }
    }
    if (!Number.isFinite(min) || !Number.isFinite(max)) return { min: 0, max: 1 };
    if (max - min < 1e-12) {
      const pad = Math.abs(max) * 0.002 || 1;
      return { min: min - pad, max: max + pad };
    }
    const pad = (max - min) * 0.1;
    return { min: min - pad, max: max + pad };
  }

  function logTicks(min, max) {
    if (!(min > 0) || !(max > min)) return [];
    const out = [];
    const d0 = Math.floor(Math.log10(min));
    const d1 = Math.ceil(Math.log10(max));
    for (let d = d0; d <= d1; d++) {
      for (const m of [1, 2, 5]) {
        const v = m * Math.pow(10, d);
        if (v >= min * 0.9999 && v <= max * 1.0001) out.push(v);
      }
    }
    if (out.length > 9) {
      return out.filter((v) => String(v).startsWith('1'));
    }
    return out;
  }

  function makeCanvas(canvas) {
    const ctx = canvas.getContext('2d');
    const state = { canvas, ctx, w: 0, h: 0, dpr: 1, onResize: null };
    const resize = () => {
      const rect = canvas.getBoundingClientRect();
      const w = Math.max(1, Math.round(rect.width));
      const h = Math.max(1, Math.round(rect.height));
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      if (w === state.w && h === state.h && dpr === state.dpr) return;
      state.w = w; state.h = h; state.dpr = dpr;
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      if (state.onResize) state.onResize();
    };
    const parent = canvas.parentElement || canvas;
    if (typeof ResizeObserver !== 'undefined') new ResizeObserver(resize).observe(parent);
    window.addEventListener('resize', resize);
    resize();
    return state;
  }

  function drawCircle(ctx, x, y, r) {
    ctx.beginPath();
    ctx.arc(x, y, r, 0, Math.PI * 2);
  }

  /* ============================ HTTP 后端 ============================ */
  function createHttpBackend() {
    async function request(path, options = {}) {
      const { method = 'GET', body, signal } = options;
      const init = { method, signal, headers: { Accept: 'application/json' } };
      if (body !== undefined) {
        init.headers['Content-Type'] = 'application/json';
        init.body = JSON.stringify(body);
      }
      let res;
      try {
        res = await fetch(API + path, init);
      } catch (err) {
        if (err && err.name === 'AbortError') throw err;
        throw new ApiError('网络错误：无法连接到后端服务');
      }
      const text = await res.text();
      let data = null;
      if (text) {
        try { data = JSON.parse(text); }
        catch (_) { throw new ApiError('后端响应不是合法 JSON（HTTP ' + res.status + '）', res.status); }
      }
      if (!res.ok || (data && data.ok === false)) {
        const msg = data && data.error ? String(data.error) : '请求失败（HTTP ' + res.status + '）';
        throw new ApiError(msg, res.status);
      }
      return data;
    }

    function openStream(handlers) {
      let es = null;
      let closed = false;
      let retryTimer = null;
      let lastMessageAt = Date.now();
      let openedOnce = false;

      function connect() {
        if (closed) return;
        try {
          es = new EventSource(API + '/stream');
        } catch (err) {
          scheduleReconnect(1200);
          return;
        }
        openedOnce = false;
        es.addEventListener('open', () => {
          openedOnce = true;
          lastMessageAt = Date.now();
          if (handlers.onOpen) handlers.onOpen();
        });
        es.addEventListener('reading', (ev) => {
          lastMessageAt = Date.now();
          try {
            const data = JSON.parse(ev.data);
            if (handlers.onReading) handlers.onReading(data);
          } catch (_) { /* 忽略坏事件 */ }
        });
        es.addEventListener('status', (ev) => {
          lastMessageAt = Date.now();
          try {
            const data = JSON.parse(ev.data);
            if (handlers.onStatus) handlers.onStatus(data);
          } catch (_) { /* 忽略坏事件 */ }
        });
        es.addEventListener('error', (ev) => {
          if (ev && ev.data) {
            try {
              const data = JSON.parse(ev.data);
              if (handlers.onServerError) handlers.onServerError(data);
            } catch (_) { /* 忽略 */ }
          }
        });
        es.onerror = () => {
          if (closed) return;
          if (handlers.onError) handlers.onError();
          if (openedOnce) scheduleReconnect(2500);
        };
      }

      function scheduleReconnect(delay) {
        if (closed || retryTimer) return;
        retryTimer = setTimeout(() => {
          retryTimer = null;
          try { if (es) es.close(); } catch (_) { /* ignore */ }
          es = null;
          connect();
        }, delay);
      }

      const watchdog = setInterval(() => {
        if (closed) return;
        const silent = Date.now() - lastMessageAt;
        if (silent > 9000) {
          if (handlers.onError) handlers.onError();
          try { if (es) es.close(); } catch (_) { /* ignore */ }
          es = null;
          scheduleReconnect(600);
        }
      }, 3000);

      connect();

      return function close() {
        closed = true;
        clearInterval(watchdog);
        if (retryTimer) clearTimeout(retryTimer);
        try { if (es) es.close(); } catch (_) { /* ignore */ }
      };
    }

    /** 解析 fetch ReadableStream 中的 SSE 帧 */
    function createSseParser(onEvent) {
      let buffer = '';
      const dispatch = (chunk) => {
        let event = 'message';
        const dataLines = [];
        for (const rawLine of chunk.split('\n')) {
          const line = rawLine.endsWith('\r') ? rawLine.slice(0, -1) : rawLine;
          if (!line || line.startsWith(':')) continue;
          if (line.startsWith('event:')) event = line.slice(6).trim();
          else if (line.startsWith('data:')) dataLines.push(line.slice(5).replace(/^ /, ''));
        }
        if (!dataLines.length) return;
        let data;
        try { data = JSON.parse(dataLines.join('\n')); } catch (_) { return; }
        onEvent(event, data);
      };
      return {
        push(text) {
          buffer += text;
          let idx;
          while ((idx = buffer.indexOf('\n\n')) !== -1) {
            const chunk = buffer.slice(0, idx);
            buffer = buffer.slice(idx + 2);
            dispatch(chunk);
          }
        },
        flush() {
          if (buffer.trim()) dispatch(buffer);
          buffer = '';
        },
      };
    }

    async function streamSweep(params, handlers, signal) {
      let res;
      try {
        res = await fetch(API + '/sweep/stream', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
          body: JSON.stringify(params),
          signal,
        });
      } catch (err) {
        if (err && err.name === 'AbortError') throw err;
        throw new ApiError('网络错误：无法连接到后端服务');
      }
      const contentType = res.headers.get('content-type') || '';
      if (!res.ok) {
        const text = await res.text().catch(() => '');
        let msg = '扫频请求失败（HTTP ' + res.status + '）';
        try { const data = JSON.parse(text); if (data && data.error) msg = String(data.error); } catch (_) { /* ignore */ }
        throw new ApiError(msg, res.status);
      }
      if (!contentType.includes('text/event-stream')) {
        const data = await res.json().catch(() => null);
        if (data && data.sweep) {
          if (handlers.onDone) handlers.onDone(data.sweep);
          return data.sweep;
        }
        throw new ApiError((data && data.error) || '扫频接口返回格式异常', res.status);
      }
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let doneSweep = null;
      const parser = createSseParser((event, data) => {
        if (event === 'sweep') {
          if (handlers.onPoint) handlers.onPoint(data);
        } else if (event === 'sweep_done') {
          doneSweep = data && data.sweep ? data.sweep : data;
          if (handlers.onDone) handlers.onDone(doneSweep);
        } else if (event === 'error') {
          throw new ApiError((data && data.error) || '扫频失败');
        }
      });
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        parser.push(decoder.decode(value, { stream: true }));
      }
      parser.push(decoder.decode());
      parser.flush();
      return doneSweep;
    }

    return {
      kind: 'http',
      getHealth: () => request('/health'),
      getDevice: () => request('/device'),
      getStatus: () => request('/status'),
      getReading: () => request('/reading'),
      getCapabilities: () => request('/capabilities'),
      send: (path, body) => request(path, { method: 'POST', body: body === undefined ? {} : body }),
      sweep: (params) => request('/sweep', { method: 'POST', body: params }),
      openStream,
      streamSweep,
    };
  }

  /* ============================ Mock 后端 ============================ */
  function createMockBackend() {
    const bootAt = Date.now();
    const subscribers = new Set();
    let phase = 0;
    let lastReading = null;
    let deviationRef = null;
    let secondaryNominal = null;

    const state = {
      settings: {
        main_parameter: 'L',
        secondary_parameter: 'Q',
        equivalent: 'SER',
        frequency_hz: 1000.0,
        level_mv: 1000.0,
        bias_mv: 0.0,
        aperture: 'SLOW',
        range_auto: true,
        deviation_mode: false,
        max_min_avg: 'OFF',
        max_min_avg_value: null,
        display_page: 'MEASurement',
        comparator_on: false,
        beeper_on: false,
        beep_pass: 'LON',
        beep_fail: 'LON',
        start_mode: 'Default',
        trigger_source: 'INT',
        list_enabled: false,
        list_mode: 'SEQUENCE',
        remote: false,
      },
      limits: {
        frequency_hz: { min: 10.0, max: 100000.0 },
        level_mv: { min: 10.0, max: 2000.0 },
        bias_mv: { min: 0.0, max: 1500.0 },
      },
      comparator: {
        nominal: -123.45,
        tolerances: { '1L': -1, '1H': 1, '2L': -5, '2H': 5, '3L': -10, '3H': 10, '2NDL': -5, '2NDH': 5 },
        bin: null,
      },
      list: [
        { index: 0, frequency_hz: 100.0, low: null, high: null },
        { index: 1, frequency_hz: 1000.0, low: null, high: null },
        { index: 2, frequency_hz: 2000.0, low: null, high: null },
        { index: 3, frequency_hz: 10000.0, low: null, high: null },
        { index: 4, frequency_hz: 50000.0, low: null, high: null },
        { index: 5, frequency_hz: null, low: null, high: null },
        { index: 6, frequency_hz: null, low: null, high: null },
      ],
    };

    const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    const uptime = () => (Date.now() - bootAt) / 1000;
    const timestamp = () => Date.now() / 1000;

    function paramFromBase(base, unit, label) {
      if (!Number.isFinite(base)) {
        return { value: null, prefix: '', unit, label, text: '--OL--', overload: true };
      }
      const [prefix, factor] = choosePrefix(base);
      const value = base / factor;
      const text = fmtNumber(value, 5) + prefixDisplay(prefix) + unit;
      return { value, prefix, unit, label, text, overload: false };
    }

    function factorOf(prefix) {
      const hit = PREFIX_FACTOR.find((p) => p[0] === prefix);
      return hit ? hit[1] : 1;
    }

    function mains() {
      return state.settings.main_parameter === 'AUTO' ? 'L' : state.settings.main_parameter;
    }
    function equivSuffix() {
      return state.settings.equivalent === 'PAR' ? 'p' : 's';
    }
    function labelFor(main) {
      if (main === 'Z') return 'Z';
      return main + equivSuffix();
    }

    function secondaryValue(sec) {
      const wobble = 0.004 * Math.sin(phase * 0.6) + 0.0015 * Math.sin(phase * 0.17);
      switch (sec) {
        case 'D': return { base: 0.0123 + wobble * 0.01, unit: '', label: 'D' };
        case 'X': return { base: 12.36 + wobble * 10, unit: 'Ω', label: 'X' };
        case 'THR': return { base: 88.6 + wobble * 4, unit: '°', label: 'θ' };
        case 'ESR': return { base: 12.34 + wobble * 8, unit: 'Ω', label: 'ESR' };
        case 'Q':
        default: return { base: 2.34 + wobble, unit: '', label: 'Q' };
      }
    }

    function buildReading() {
      phase += 0.09;
      const s = state.settings;
      const main = mains();
      const freq = Math.max(10, s.frequency_hz);
      const lf = Math.log10(freq / 1000);
      const jitter = () => (Math.random() - 0.5);
      let primary;
      if (main === 'C') {
        const base = 10.52e-9 * (1 - 0.035 * lf) * (1 + 0.0009 * Math.sin(phase * 0.8) + 0.0004 * Math.sin(phase * 0.11) + 0.0002 * jitter());
        primary = paramFromBase(base, 'F', labelFor('C'));
      } else if (main === 'R') {
        const base = 1234.5 * (1 + 0.02 * lf) * (1 + 0.0008 * Math.sin(phase * 0.7) + 0.0003 * Math.sin(phase * 0.09) + 0.0002 * jitter());
        primary = paramFromBase(base, 'Ω', labelFor('R'));
      } else if (main === 'Z') {
        const base = 456.78 * (1 + 0.03 * lf) * (1 + 0.001 * Math.sin(phase * 0.75) + 0.0004 * Math.sin(phase * 0.12) + 0.00025 * jitter());
        primary = paramFromBase(base, 'Ω', 'Z');
      } else {
        const base = -0.12345 * (1 + 0.018 * lf) * (1 + 0.0007 * Math.sin(phase * 0.9) + 0.00028 * Math.sin(phase * 0.13) + 0.00013 * jitter());
        primary = paramFromBase(base, 'H', labelFor('L'));
      }
      const sec = secondaryValue(s.secondary_parameter);
      const secondary = paramFromBase(sec.base, sec.unit, sec.label);
      const rawPrimary = primary.overload ? null : primary.value * factorOf(primary.prefix);
      const rawSecondary = secondary.overload ? null : secondary.value * factorOf(secondary.prefix);
      let mode = 'normal';
      if (s.deviation_mode && primary && Number.isFinite(primary.value) && deviationRef && Number.isFinite(deviationRef.value) && deviationRef.value !== 0) {
        const pct = ((primary.value - deviationRef.value) / Math.abs(deviationRef.value)) * 100;
        primary = {
          value: pct, prefix: '', unit: '%', label: 'Δ' + deviationRef.label,
          text: fmtNumber(pct, 5) + '%', overload: false,
        };
        mode = 'deviation';
      }
      const reading = {
        raw: { primary: rawPrimary, secondary: rawSecondary },
        primary,
        secondary,
        formatted: [primary.label, primary.text, secondary.label, secondary.text].join(','),
        mode,
        timestamp: timestamp(),
      };
      lastReading = reading;
      state.comparator.bin = computeBin(reading);
      return reading;
    }

    function computeBin(reading) {
      if (!state.settings.comparator_on) return null;
      if (!reading || !reading.primary || reading.primary.overload) return null;
      const nom = Number(state.comparator.nominal);
      if (!Number.isFinite(nom) || nom === 0) return null;
      const val = reading.primary.value;
      if (!Number.isFinite(val)) return null;
      const pct = ((val - nom) / Math.abs(nom)) * 100;
      const tol = state.comparator.tolerances;
      let matched = null;
      for (const n of [1, 2, 3]) {
        const lo = tol[n + 'L'];
        const hi = tol[n + 'H'];
        if (lo === null && hi === null) continue;
        if ((lo === null || (Number.isFinite(lo) && pct >= lo)) && (hi === null || (Number.isFinite(hi) && pct <= hi))) {
          matched = n;
          break;
        }
      }
      if (matched === null) return 'OUT';
      const slo = tol['2NDL'];
      const shi = tol['2NDH'];
      if (slo !== null || shi !== null) {
        const sec = reading.secondary;
        if (!sec || sec.overload || !Number.isFinite(sec.value)) return 'AUX';
        if (secondaryNominal === null || secondaryNominal === 0) secondaryNominal = sec.value;
        const pct2 = ((sec.value - secondaryNominal) / Math.abs(secondaryNominal)) * 100;
        const passLow = slo === null || (Number.isFinite(slo) && pct2 >= slo);
        const passHigh = shi === null || (Number.isFinite(shi) && pct2 <= shi);
        if (!passLow || !passHigh) return 'AUX';
      }
      return matched;
    }

    function statusObj() {
      return {
        ok: true,
        timestamp: timestamp(),
        settings: Object.assign({}, state.settings),
        limits: {
          frequency_hz: Object.assign({}, state.limits.frequency_hz),
          level_mv: Object.assign({}, state.limits.level_mv),
          bias_mv: Object.assign({}, state.limits.bias_mv),
        },
        comparator: {
          nominal: state.comparator.nominal,
          tolerances: Object.assign({}, state.comparator.tolerances),
          bin: state.comparator.bin,
        },
        list: state.list.map((p) => Object.assign({}, p)),
      };
    }

    function broadcastStatus() {
      const status = statusObj();
      subscribers.forEach((handlers) => {
        try { if (handlers.onStatus) handlers.onStatus(status); } catch (_) { /* ignore */ }
      });
    }

    function afterMutate() {
      if (lastReading) state.comparator.bin = computeBin(lastReading);
      setTimeout(broadcastStatus, 30);
    }

    function capabilities() {
      const list = [
        ['idn', '*IDN?', '查询设备识别信息（厂商,型号,固件,硬件,序列号）'],
        ['fetch', 'FETC?', '读取最新一次测量结果'],
        ['trigger', '*TRG', '产生一次触发'],
        ['aperture', 'APER?', '查询测量速度档位'],
        ['frequency', 'FREQ?', '查询当前测试频率'],
        ['level', 'VOLT?', '查询当前测试电平'],
        ['bias', 'BIAS?', '查询当前直流偏置'],
        ['main-param', 'FUNC:IMP:A?', '查询主参数'],
        ['secondary-param', 'FUNC:IMP:B?', '查询次参数'],
        ['equivalent', 'FUNC:IMP:EQU?', '查询等效模型'],
        ['comparator', 'COMP:STAT?', '查询比较器开关状态'],
        ['bin', 'COMP:TOL:BIN?', '查询当前分选 BIN'],
        ['list', 'LIST:PARA? 0', '查询列表扫描第 1 行参数'],
        ['disp-page', 'DISP:PAGE?', '查询显示页'],
        ['beep-pass', 'SYST:BEEP:PASS?', '查询 PASS 提示音'],
        ['trig-source', 'SYST:SOUR?', '查询触发源'],
        ['error', 'SYST:ERR?', '查询错误队列'],
      ];
      return {
        ok: true,
        commands: list.map(([name, scpi, description]) => ({ name, scpi, description })),
        features: { sweep: true, list: true, comparator: true, correction: true },
      };
    }

    function mockReply(command) {
      const cmd = String(command || '').trim();
      const upper = cmd.toUpperCase();
      if (!cmd) return '-113,Undefined header';
      if (upper === '*IDN?') return 'ZC,ET4510,V6.00.2522.079,V1.14.2437.010,10772639009';
      if (upper === '*TRG') return null;
      if (upper.startsWith('FETC')) {
        const r = lastReading || buildReading();
        return r.formatted;
      }
      if (upper.startsWith('APER')) return state.settings.aperture;
      if (upper.startsWith('FREQ')) return String(state.settings.frequency_hz);
      if (upper.startsWith('VOLT')) return String(state.settings.level_mv / 1000);
      if (upper.startsWith('BIAS')) return String(state.settings.bias_mv / 1000);
      if (upper.startsWith('FUNC:IMP:A')) return state.settings.main_parameter;
      if (upper.startsWith('FUNC:IMP:B')) return state.settings.secondary_parameter;
      if (upper.startsWith('FUNC:IMP:EQU')) return state.settings.equivalent === 'PAR' ? 'PALlel' : 'SERial';
      if (upper.startsWith('COMP:STAT')) return state.settings.comparator_on ? '1' : '0';
      if (upper.startsWith('COMP:TOL:BIN')) return String(state.comparator.bin === null ? 0 : state.comparator.bin);
      if (upper.startsWith('LIST:PARA')) return '0,1000,--,--';
      if (upper.startsWith('DISP')) return state.settings.display_page;
      if (upper.startsWith('SYST:BEEP:PASS')) return state.settings.beep_pass;
      if (upper.startsWith('SYST:BEEP:FAIL')) return state.settings.beep_fail;
      if (upper.startsWith('SYST:SOUR')) return state.settings.trigger_source;
      if (upper.startsWith('SYST:ERR')) return '0,"No error"';
      if (upper.startsWith('SYST:REM')) { state.settings.remote = true; afterMutate(); return null; }
      if (upper.startsWith('SYST:LOC')) { state.settings.remote = false; afterMutate(); return null; }
      return '-113,Undefined header';
    }

    function normalizeSweepParams(body) {
      const b = body || {};
      const startHz = Number(b.start_hz) > 0 ? Number(b.start_hz) : 10;
      const stopHz = Number(b.stop_hz) > startHz ? Number(b.stop_hz) : Math.max(startHz * 2, 100000);
      const points = clamp(Math.round(Number(b.points) || 41), 2, 501);
      return {
        start_hz: startHz, stop_hz: stopHz, points,
        log: b.log !== false,
        samples: clamp(Math.round(Number(b.samples) || 1), 1, 10),
        settle_ms: clamp(Number(b.settle_ms) || 0, 0, 2000),
      };
    }

    function sweepLabels() {
      const main = mains();
      const map = { L: ['H', 'Ls'], C: ['F', 'Cs'], R: ['Ω', 'Rs'], Z: ['Ω', 'Z'] };
      const primaryUnit = map[main][0];
      const primaryLabel = main === 'Z' ? 'Z' : main + equivSuffix();
      const sec = state.settings.secondary_parameter;
      const secMap = { Q: ['', 'Q'], D: ['', 'D'], X: ['Ω', 'X'], THR: ['°', 'θ'], ESR: ['Ω', 'ESR'] };
      return {
        primary_label: primaryLabel,
        primary_unit: primaryUnit,
        secondary_label: secMap[sec][1],
        secondary_unit: secMap[sec][0],
      };
    }

    function makeSweepPoints(params) {
      const labels = sweepLabels();
      const main = mains();
      const pts = [];
      for (let i = 0; i < params.points; i++) {
        const frac = params.points === 1 ? 0 : i / (params.points - 1);
        const f = params.log
          ? params.start_hz * Math.pow(params.stop_hz / params.start_hz, frac)
          : params.start_hz + (params.stop_hz - params.start_hz) * frac;
        const lf = Math.log10(f);
        let primary;
        let secondary;
        if (main === 'C') {
          primary = 10.52e-9 * (1 - 0.03 * (lf - 3)) * (1 + 0.004 * Math.sin(i * 0.9));
          secondary = 0.012 + 0.02 * Math.exp(-Math.pow((lf - 3.4) / 0.6, 2)) + 0.0006 * Math.sin(i * 1.3);
        } else if (main === 'R') {
          primary = 1234.5 * (1 + 0.02 * (lf - 3)) * (1 + 0.004 * Math.sin(i * 0.7));
          secondary = 12.4 + 0.6 * Math.sin(i * 0.4);
        } else if (main === 'Z') {
          primary = 456.78 * (1 + 0.03 * (lf - 3)) * (1 + 0.005 * Math.sin(i * 0.8));
          secondary = 12.4 + 0.6 * Math.sin(i * 0.4);
        } else {
          primary = -0.12345 * (1 + 0.018 * (lf - 3)) *
            (1 - 0.38 * Math.exp(-Math.pow((lf - 4.5) / 0.33, 2))) *
            (1 + 0.004 * Math.sin(i * 0.9));
          secondary = 2.3 + 3.8 * Math.exp(-Math.pow((lf - 4.35) / 0.55, 2)) + 0.06 * Math.sin(i * 1.7);
        }
        pts.push({
          frequency_hz: Number(f.toFixed(3)),
          primary: Number(primary.toFixed(10)),
          secondary: Number(secondary.toFixed(6)),
          ok: true,
        });
      }
      return { points: pts, labels };
    }

    async function streamSweep(params, handlers, signal) {
      const p = normalizeSweepParams(params);
      const generated = makeSweepPoints(p);
      const points = generated.points;
      const total = points.length;
      const duration = clamp(total * 42, 900, 4200);
      return new Promise((resolve, reject) => {
        let done = 0;
        const started = nowMs();
        let timer = null;
        const finish = () => {
          clearInterval(timer);
          const sweep = {
            points,
            elapsed_s: Number(((nowMs() - started) / 1000).toFixed(2)),
            primary_label: generated.labels.primary_label,
            primary_unit: generated.labels.primary_unit,
            secondary_label: generated.labels.secondary_label,
            secondary_unit: generated.labels.secondary_unit,
          };
          if (handlers.onDone) handlers.onDone(sweep);
          resolve(sweep);
        };
        const tick = () => {
          if (signal && signal.aborted) {
            clearInterval(timer);
            reject(new DOMException('扫频已停止', 'AbortError'));
            return;
          }
          const elapsed = nowMs() - started;
          const target = total > 1 ? clamp(Math.ceil((elapsed / duration) * total), 1, total) : 1;
          while (done < target) {
            if (handlers.onPoint) handlers.onPoint({ done: done + 1, total, point: points[done] });
            done++;
          }
          if (done >= total) finish();
        };
        timer = setInterval(tick, 90);
        const abortHandler = () => { clearInterval(timer); reject(new DOMException('扫频已停止', 'AbortError')); };
        if (signal) signal.addEventListener('abort', abortHandler, { once: true });
        tick();
      });
    }

    async function sweep(params) {
      await delay(500);
      const p = normalizeSweepParams(params);
      const generated = makeSweepPoints(p);
      return {
        ok: true,
        sweep: {
          points: generated.points,
          elapsed_s: Number((p.points * 0.04).toFixed(2)),
          primary_label: generated.labels.primary_label,
          primary_unit: generated.labels.primary_unit,
          secondary_label: generated.labels.secondary_label,
          secondary_unit: generated.labels.secondary_unit,
        },
      };
    }

    async function send(path, body) {
      await delay(40 + Math.random() * 60);
      const b = body || {};
      const s = state.settings;
      switch (path) {
        case '/settings':
          Object.keys(b).forEach((key) => {
            if (!(key in s)) return;
            if (key === 'deviation_mode') applyDeviation(!!b[key]);
            else s[key] = b[key];
          });
          afterMutate();
          return { ok: true, status: statusObj() };
        case '/main-parameter':
          s.main_parameter = String(b.value || 'L').toUpperCase();
          afterMutate();
          return { ok: true };
        case '/secondary-parameter':
          s.secondary_parameter = String(b.value || 'Q').toUpperCase();
          afterMutate();
          return { ok: true };
        case '/equivalent':
          s.equivalent = normEnum(b.value) === 'PAR' ? 'PAR' : 'SER';
          afterMutate();
          return { ok: true };
        case '/frequency':
          s.frequency_hz = Number(b.hz);
          afterMutate();
          return { ok: true };
        case '/level':
          s.level_mv = Number(b.mv);
          afterMutate();
          return { ok: true };
        case '/bias':
          s.bias_mv = Number(b.mv);
          afterMutate();
          return { ok: true };
        case '/aperture':
          s.aperture = normEnum(b.value);
          afterMutate();
          return { ok: true };
        case '/range':
          s.range_auto = !!b.auto;
          afterMutate();
          return { ok: true };
        case '/deviation':
          applyDeviation(!!b.on);
          afterMutate();
          return { ok: true };
        case '/max-min-avg':
          s.max_min_avg = String(b.value || 'OFF').toUpperCase();
          afterMutate();
          return { ok: true };
        case '/display-page':
          s.display_page = b.value || 'MEASurement';
          afterMutate();
          return { ok: true };
        case '/comparator': {
          if (b.on !== undefined) s.comparator_on = !!b.on;
          if (b.nominal !== undefined) state.comparator.nominal = b.nominal === null ? null : Number(b.nominal);
          if (b.tolerances && typeof b.tolerances === 'object') {
            Object.keys(b.tolerances).forEach((key) => {
              const v = b.tolerances[key];
              state.comparator.tolerances[key] = v === null || v === '' || v === undefined ? null : Number(v);
            });
          }
          if (s.comparator_on && lastReading && lastReading.secondary && !lastReading.secondary.overload) {
            secondaryNominal = lastReading.secondary.value;
          }
          afterMutate();
          return { ok: true };
        }
        case '/list': {
          if (b.enabled !== undefined) s.list_enabled = !!b.enabled;
          if (b.mode !== undefined) s.list_mode = normEnum(b.mode);
          if (Array.isArray(b.points)) {
            const byIndex = new Map(b.points.map((p) => [p.index, p]));
            state.list = state.list.map((row, idx) => {
              const incoming = byIndex.get(idx) || byIndex.get(row.index);
              if (!incoming) return row;
              return {
                index: row.index,
                frequency_hz: Number(incoming.frequency_hz),
                low: incoming.low === null || incoming.low === undefined || incoming.low === '' ? null : Number(incoming.low),
                high: incoming.high === null || incoming.high === undefined || incoming.high === '' ? null : Number(incoming.high),
              };
            });
          }
          afterMutate();
          return { ok: true };
        }
        case '/beep': {
          if (b.on !== undefined) s.beeper_on = !!b.on;
          if (b.tone) {
            const tone = normEnum(b.tone);
            if (b.target === 'fail') s.beep_fail = tone;
            else if (b.target === 'pass') s.beep_pass = tone;
          }
          afterMutate();
          return { ok: true };
        }
        case '/trigger':
          return { ok: true };
        case '/remote':
          s.remote = !!b.remote;
          afterMutate();
          return { ok: true };
        case '/correction':
          await delay(1200);
          return { ok: true, message: (b.kind === 'short' ? '短路' : '开路') + '校正完成（模拟数据，未连接真实仪器）' };
        case '/raw':
          await delay(120);
          return { ok: true, reply: mockReply(b.command) };
        default:
          throw new ApiError('模拟后端不支持接口：' + path);
      }
    }

    function applyDeviation(on) {
      state.settings.deviation_mode = !!on;
      if (on) {
        if (lastReading && lastReading.primary && Number.isFinite(lastReading.primary.value)) {
          deviationRef = {
            value: lastReading.primary.value,
            label: String(lastReading.primary.label || '').replace(/^Δ+/, ''),
          };
        } else {
          deviationRef = { value: null, label: state.settings.main_parameter };
        }
      } else {
        deviationRef = null;
      }
    }

    function currentReading() {
      return lastReading || buildReading();
    }

    function openStream(handlers) {
      subscribers.add(handlers);
      let closed = false;
      const openTimer = setTimeout(() => {
        if (closed) return;
        if (handlers.onOpen) handlers.onOpen();
        if (handlers.onStatus) handlers.onStatus(statusObj());
        if (handlers.onReading) handlers.onReading(buildReading());
      }, 40);
      const readingTimer = setInterval(() => {
        if (closed) return;
        const reading = buildReading();
        if (handlers.onReading) handlers.onReading(reading);
      }, 100);
      const statusTimer = setInterval(() => {
        if (closed) return;
        if (handlers.onStatus) handlers.onStatus(statusObj());
      }, 1000);
      return function close() {
        closed = true;
        clearTimeout(openTimer);
        clearInterval(readingTimer);
        clearInterval(statusTimer);
        subscribers.delete(handlers);
      };
    }

    return {
      kind: 'mock',
      getHealth: async () => ({ ok: true, version: '0.1.0', uptime_s: Number(uptime().toFixed(1)) }),
      getDevice: async () => ({
        ok: true,
        device: {
          manufacturer: 'ZC',
          model: 'ET4510',
          firmware: 'V6.00.2522.079',
          hardware: 'V1.14.2437.010',
          serial: '10772639009',
          transport: 'mock://offline-simulator',
          simulated: true,
        },
      }),
      getStatus: async () => statusObj(),
      getReading: async () => currentReading(),
      getCapabilities: async () => capabilities(),
      send,
      sweep,
      openStream,
      streamSweep,
    };
  }

  /* ============================ 运行时状态 ============================ */
  const backend = IS_MOCK ? createMockBackend() : createHttpBackend();

  const store = {
    mock: IS_MOCK,
    page: 'measure',
    conn: 'connecting',
    streamMode: 'sse',
    device: null,
    health: null,
    healthAt: 0,
    status: null,
    reading: null,
    lastReadingAt: 0,
    readingTimes: [],
    trend: [],
    trendKey: '',
    capabilities: null,
    sweep: {
      running: false,
      done: 0,
      total: 0,
      points: [],
      result: null,
      params: null,
      controller: null,
      startedAt: 0,
      log: true,
    },
    scpiHistory: [],
    scpiHistoryIndex: -1,
    listDirty: false,
    tolDirty: false,
    nominalDirty: false,
    modalResolver: null,
    busyDepth: 0,
    lastCorrection: '',
  };
  let statusRefreshTimer = null;

  /* ============================ 连接状态 ============================ */
  function setConn(name, detail) {
    store.conn = name;
    const labels = { online: '在线', offline: '离线', connecting: '连接中…' };
    const pill = $('connPill');
    if (pill) pill.dataset.state = name;
    setText('connText', labels[name] || name);
    const sideDot = $('sideDot');
    if (sideDot) sideDot.dataset.state = name;
    setText('sideLinkText', (IS_MOCK ? '模拟 · ' : '') + (labels[name] || name));
    setText('sideLinkSub', detail || (IS_MOCK ? '离线模拟数据源' : API));
    const sysDot = $('sysConnDot');
    if (sysDot) sysDot.dataset.state = name;
    setText('sysConnState', labels[name] || name);
    const banner = $('offlineBanner');
    if (banner) banner.hidden = name !== 'offline';
    const sysChip = $('sysStateChip');
    if (sysChip) sysChip.textContent = name === 'online' ? '运行中' : name === 'offline' ? '连接中断' : '连接中';
  }

  function setStreamMode(mode) {
    store.streamMode = mode;
    setText('sysStreamState', mode === 'sse' ? 'SSE 已连接' : mode === 'poll' ? '轮询模式（降级）' : '等待连接');
  }

  /* ============================ Toast / 弹窗 / 忙碌 ============================ */
  function toast(message, kind = 'info', timeout = 4200) {
    const wrap = $('toasts');
    if (!wrap) return;
    const node = el('div', 'toast ' + kind);
    node.appendChild(el('span', 'toast-icon', { success: '✓', error: '!', warn: '!', info: 'i' }[kind] || 'i'));
    node.appendChild(el('span', 'toast-body', String(message)));
    wrap.appendChild(node);
    const remove = () => {
      if (!node.isConnected || node.classList.contains('is-hiding')) return;
      node.classList.add('is-hiding');
      setTimeout(() => node.remove(), 230);
    };
    setTimeout(remove, timeout);
    while (wrap.children.length > 5) wrap.firstElementChild.remove();
  }

  function confirmDialog(opts) {
    return new Promise((resolve) => {
      if (store.modalResolver) {
        const prev = store.modalResolver;
        store.modalResolver = null;
        prev(false);
      }
      store.modalResolver = resolve;
      setText('modalTitle', opts.title || '确认操作');
      const body = $('modalBody');
      body.textContent = '';
      body.appendChild(el('p', null, opts.message || ''));
      if (opts.detail) body.appendChild(el('div', 'modal-warn', opts.detail));
      const btn = $('modalConfirm');
      btn.textContent = opts.confirmText || '确认';
      btn.className = 'btn ' + (opts.danger === false ? 'btn-primary' : 'btn-danger');
      const cancel = $('modalCancel');
      cancel.textContent = opts.cancelText || '取消';
      $('modalRoot').hidden = false;
      setTimeout(() => btn.focus(), 30);
    });
  }

  function closeModal(result) {
    const root = $('modalRoot');
    if (!root || root.hidden) return;
    root.hidden = true;
    const resolve = store.modalResolver;
    store.modalResolver = null;
    if (resolve) resolve(!!result);
  }

  function showBusy(text) {
    store.busyDepth += 1;
    setText('busyText', text || '正在执行…');
    $('busyOverlay').hidden = false;
  }

  function hideBusy() {
    store.busyDepth = Math.max(0, store.busyDepth - 1);
    if (store.busyDepth === 0) $('busyOverlay').hidden = true;
  }

  async function withBusy(text, fn) {
    showBusy(text);
    try {
      return await fn();
    } finally {
      hideBusy();
    }
  }

  /* ============================ 变更请求 ============================ */
  function refreshStatusSoon(delay = 120) {
    if (statusRefreshTimer) clearTimeout(statusRefreshTimer);
    statusRefreshTimer = setTimeout(async () => {
      statusRefreshTimer = null;
      try {
        const status = await backend.getStatus();
        applyStatus(status);
      } catch (_) { /* 状态同步失败时等待下次推送 */ }
    }, delay);
  }

  async function mutate(path, body, successMsg, options = {}) {
    try {
      const data = await backend.send(path, body);
      if (data && data.status && data.settings === undefined) applyStatus(data.status);
      else if (data && data.settings) applyStatus(data);
      else refreshStatusSoon();
      if (successMsg && !options.silent) toast(successMsg, 'success', 2000);
      return data;
    } catch (err) {
      if (!options.silent) toast(err && err.message ? err.message : '操作失败', 'error');
      refreshStatusSoon(0);
      return null;
    }
  }

  /* ============================ 格式化辅助（读数） ============================ */
  function modeLabel(mode) {
    return { normal: 'NORMAL', deviation: 'Δ 偏差', dcr: 'DCR', unknown: '未知' }[mode] || String(mode || '—').toUpperCase();
  }

  function equivLabel(v) {
    return normEnum(v) === 'PAR' ? '并联 PAR' : '串联 SER';
  }

  function triggerLabel(v) {
    return { INT: '内部触发', MAN: '手动触发', EXT: '外部触发' }[normEnum(v)] || String(v || '—');
  }

  function normalizeBin(bin) {
    if (bin === null || bin === undefined || bin === '') return { label: '—', verdict: 'idle' };
    const raw = String(bin).trim().toUpperCase();
    if (raw === '1' || raw === '2' || raw === '3') return { label: 'BIN ' + raw, verdict: 'pass' };
    if (raw === 'OUT' || raw === '0') return { label: 'BIN OUT', verdict: 'fail' };
    if (raw === 'AUX') return { label: 'BIN AUX', verdict: 'aux' };
    return { label: raw, verdict: 'idle' };
  }

  /* ============================ 实时读数 ============================ */
  function applyReading(data) {
    if (!data) return;
    const reading = data.reading ? data.reading : data;
    if (!reading || !reading.primary) return;
    store.reading = reading;
    const at = Date.now();
    store.lastReadingAt = at;
    store.readingTimes.push(at);
    if (store.readingTimes.length > 120) store.readingTimes.splice(0, store.readingTimes.length - 120);

    updateReadingUI();
    pushTrend(reading);
    syncComparatorReadout();
    updateRateUI();
  }

  function updateReadingUI() {
    const reading = store.reading;
    if (!reading) return;
    const p = readingParts(reading.primary);
    const s = readingParts(reading.secondary);
    const fields = {
      primaryLabel: p.label,
      primaryPrefix: p.prefixDisplay,
      primaryUnit: p.unit,
      secondaryLabel: s.label,
      secondaryPrefix: s.prefixDisplay,
      secondaryUnit: s.unit,
    };
    Object.keys(fields).forEach((id) => setText(id, fields[id]));
    const pNum = $('primaryNumber');
    const sNum = $('secondaryNumber');
    if (p.overload) {
      pNum.textContent = '--OL--';
      $('bigReading').classList.add('is-overload');
    } else {
      pNum.textContent = fmtNumber(p.value, 5);
      $('bigReading').classList.remove('is-overload');
    }
    const secWrap = document.querySelector('.secondary-reading');
    if (s.overload) {
      sNum.textContent = '--OL--';
      secWrap.classList.add('is-overload');
    } else {
      sNum.textContent = fmtNumber(s.value, 5);
      secWrap.classList.remove('is-overload');
    }

    const settings = (store.status && store.status.settings) || {};
    const modeText = modeLabel(reading.mode);
    setText('readingModeChip', modeText);
    const modeChip = $('readingModeChip');
    if (modeChip) modeChip.className = 'chip' + (reading.mode === 'deviation' ? ' warn' : reading.mode === 'unknown' ? ' ghost' : '');
    const timeText = fmtClock(reading.timestamp);
    setText('readingTimeChip', timeText);
    setText('readingTime', timeText);
    setText('readingFmt', reading.formatted || '—');
    setText('primaryFoot', [modeText, equivLabel(settings.equivalent), fmtHz(settings.frequency_hz), triggerLabel(settings.trigger_source)].filter(Boolean).join(' · '));
    const rawSecondary = reading.raw && Number.isFinite(reading.raw.secondary) ? reading.raw.secondary : null;
    setText('secondaryFoot', rawSecondary === null ? '—' : '原始 ' + fmtSI(rawSecondary, 5));

    const bin = store.status && store.status.comparator ? store.status.comparator.bin : null;
    const binInfo = normalizeBin(bin);
    if (settings.comparator_on) {
      setText('compChip', '比较器 开 · ' + binInfo.label);
      $('compChip').className = 'chip ' + (binInfo.verdict === 'pass' ? '' : binInfo.verdict === 'fail' ? 'danger' : binInfo.verdict === 'aux' ? 'warn' : 'ghost');
    } else {
      setText('compChip', '比较器 关');
      $('compChip').className = 'chip ghost';
    }
    setText('triggerChip', (settings.trigger_source || 'INT') + ' 触发');

    setText('trendPrimaryLegend', `${p.label} ${unitTag(p)}`.trim());
    setText('trendSecondaryLegend', `${s.label} ${unitTag(s)}`.trim());
    setText('qcMainValue', settings.main_parameter || '—');
    updateTrendStats();
  }

  /* ============================ 趋势图 ============================ */
  function pushTrend(reading) {
    const p = reading.primary || {};
    const s = reading.secondary || {};
    if (!Number.isFinite(p.value) || p.overload) return;
    const key = [p.label, p.prefix, p.unit].join('|');
    if (key !== store.trendKey) {
      store.trendKey = key;
      store.trend = [];
    }
    if (IS_MOCK && store.trend.length === 0) seedMockTrend(reading);
    store.trend.push({
      t: Date.now(),
      p: p.value,
      s: Number.isFinite(s.value) && !s.overload ? s.value : null,
    });
    const cutoff = Date.now() - 65000;
    while (store.trend.length && store.trend[0].t < cutoff) store.trend.shift();
    trendChart.schedule();
    const empty = $('trendEmpty');
    if (empty) empty.hidden = store.trend.length >= 2;
  }

  /** 模拟模式：预填最近 60 秒趋势，让离线预览的图表立即完整。 */
  function seedMockTrend(reading) {
    const p = reading.primary;
    const s = reading.secondary;
    if (!p || !Number.isFinite(p.value)) return;
    const base = p.value;
    const amp = Math.max(Math.abs(base) * 0.0012, 1e-9);
    const secBase = s && !s.overload && Number.isFinite(s.value) ? s.value : null;
    const n = 301;
    const now = Date.now();
    const points = [];
    for (let i = 0; i < n; i++) {
      const age = (60000 * (n - 1 - i)) / (n - 1);
      const drift = Math.sin(i * 0.085) * amp * 1.4 + Math.sin(i * 0.021) * amp * 2.6 + (Math.random() - 0.5) * amp;
      points.push({
        t: now - age,
        p: base + drift,
        s: secBase === null ? null : secBase + Math.sin(i * 0.055) * Math.max(Math.abs(secBase) * 0.0025, 1e-6),
      });
    }
    store.trend = points;
  }

  function updateTrendStats() {
    const reading = store.reading;
    if (!reading) return;
    const p = readingParts(reading.primary);
    const values = store.trend.map((d) => d.p).filter(Number.isFinite);
    if (values.length < 2) {
      setText('trendStats', '');
      return;
    }
    const min = Math.min(...values);
    const max = Math.max(...values);
    const avg = values.reduce((a, b) => a + b, 0) / values.length;
    const suffix = p.prefixDisplay + p.unit;
    const fmt = (v) => fmtNumber(v, 4) + suffix;
    $('trendStats').textContent = `MAX ${fmt(max)}\nMIN ${fmt(min)}\nAVG ${fmt(avg)}`;
  }

  const trendChart = (() => {
    const canvas = $('trendCanvas');
    if (!canvas) return { draw() {}, schedule() {} };
    const st = makeCanvas(canvas);
    let queued = false;

    function draw() {
      const { ctx, w, h } = st;
      if (!w || !h || document.hidden) return;
      ctx.clearRect(0, 0, w, h);
      const pad = { l: 52, r: 50, t: 14, b: 21 };
      const plot = { x: pad.l, y: pad.t, w: Math.max(20, w - pad.l - pad.r), h: Math.max(20, h - pad.t - pad.b) };
      const now = Date.now();
      const pts = store.trend.filter((d) => now - d.t <= 60000);
      const pv = pts.map((d) => d.p).filter(Number.isFinite);
      const sv = pts.map((d) => d.s).filter(Number.isFinite);
      const pr = valueRange(pv);
      const sr = valueRange(sv);
      const xAt = (age) => plot.x + plot.w * (1 - age / 60);
      const yp = (v) => plot.y + plot.h - ((v - pr.min) / (pr.max - pr.min)) * plot.h;

      // 网格与刻度
      ctx.font = '10px ui-monospace, SFMono-Regular, Consolas, monospace';
      ctx.textBaseline = 'middle';
      const yTicks = niceTicks(pr.min, pr.max, 4);
      const yStep = yTicks.length > 1 ? Math.abs(yTicks[1] - yTicks[0]) : Math.abs(pr.max - pr.min) / 4 || 1;
      const yDec = clamp(Math.ceil(-Math.log10(yStep)), 0, 6);
      ctx.strokeStyle = COLORS.grid;
      ctx.lineWidth = 1;
      for (const tick of yTicks) {
        const y = Math.round(yp(tick)) + 0.5;
        if (y < plot.y - 1 || y > plot.y + plot.h + 1) continue;
        ctx.beginPath();
        ctx.moveTo(plot.x, y);
        ctx.lineTo(plot.x + plot.w, y);
        ctx.stroke();
        ctx.fillStyle = COLORS.axis;
        ctx.textAlign = 'right';
        ctx.fillText(tick.toFixed(yDec), plot.x - 8, y);
      }
      // 次参数右轴刻度
      const sTicks = niceTicks(sr.min, sr.max, 4);
      const sStep = sTicks.length > 1 ? Math.abs(sTicks[1] - sTicks[0]) : Math.abs(sr.max - sr.min) / 4 || 1;
      const sDec = clamp(Math.ceil(-Math.log10(sStep)), 0, 6);
      ctx.textAlign = 'left';
      for (const tick of sTicks) {
        const y = plot.y + plot.h - ((tick - sr.min) / (sr.max - sr.min)) * plot.h;
        if (y < plot.y - 1 || y > plot.y + plot.h + 1) continue;
        ctx.fillStyle = 'rgba(217,164,65,0.65)';
        ctx.fillText(tick.toFixed(sDec), plot.x + plot.w + 8, y);
      }
      ctx.fillStyle = COLORS.dim;
      ctx.textAlign = 'right';
      ctx.textAlign = 'center';
      for (const age of [60, 45, 30, 15, 0]) {
        const x = Math.round(xAt(age)) + 0.5;
        ctx.strokeStyle = COLORS.gridSoft;
        ctx.beginPath();
        ctx.moveTo(x, plot.y);
        ctx.lineTo(x, plot.y + plot.h);
        ctx.stroke();
        ctx.fillStyle = COLORS.axis;
        ctx.fillText(age === 0 ? '现在' : '-' + age + 's', x, plot.y + plot.h + 11);
      }

      // 数据
      if (pts.length >= 2) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(plot.x, plot.y, plot.w, plot.h);
        ctx.clip();

        // 主参数面积
        const pPts = pts.filter((d) => Number.isFinite(d.p));
        if (pPts.length >= 2) {
          ctx.beginPath();
          pPts.forEach((d, i) => {
            const x = xAt((now - d.t) / 1000);
            const y = yp(d.p);
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          });
          ctx.strokeStyle = COLORS.cyan;
          ctx.lineWidth = 1.6;
          ctx.lineJoin = 'miter';
          ctx.stroke();
        }

        // 次参数
        const sPts = pts.filter((d) => Number.isFinite(d.s));
        if (sPts.length >= 2) {
          ctx.beginPath();
          sPts.forEach((d, i) => {
            const x = xAt((now - d.t) / 1000);
            const y = plot.y + plot.h - ((d.s - sr.min) / (sr.max - sr.min)) * plot.h;
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          });
          ctx.strokeStyle = COLORS.amber;
          ctx.lineWidth = 1.5;
          ctx.setLineDash([4, 3]);
          ctx.stroke();
          ctx.setLineDash([]);
        }
        ctx.restore();

        // 最新点
        const lastP = pPts[pPts.length - 1];
        if (lastP) {
          const x = xAt((now - lastP.t) / 1000);
          const y = yp(lastP.p);
          ctx.fillStyle = COLORS.cyan;
          ctx.fillRect(x - 2.5, y - 2.5, 5, 5);
        }
      }
      ctx.restore();
    }

    function schedule() {
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => {
        queued = false;
        if (store.page === 'measure') draw();
      });
    }

    st.onResize = draw;
    return { draw, schedule };
  })();

  /* ============================ 扫频图 ============================ */
  function defaultSweepLabels() {
    const settings = (store.status && store.status.settings) || {};
    const main = !settings.main_parameter || settings.main_parameter === 'AUTO' ? 'L' : settings.main_parameter;
    const eq = settings.equivalent === 'PAR' ? 'p' : 's';
    const unit = main === 'C' ? 'F' : main === 'L' ? 'H' : 'Ω';
    const label = main === 'Z' ? 'Z' : main + eq;
    const secMap = {
      Q: { label: 'Q', unit: '' },
      D: { label: 'D', unit: '' },
      X: { label: 'X', unit: 'Ω' },
      THR: { label: 'θ', unit: '°' },
      ESR: { label: 'ESR', unit: 'Ω' },
    };
    const sec = secMap[settings.secondary_parameter] || secMap.Q;
    return {
      primary_label: label,
      primary_unit: unit,
      secondary_label: sec.label,
      secondary_unit: sec.unit,
    };
  }

  function sweepChartData() {
    const s = store.sweep;
    const labels = s.result
      ? {
          primary_label: s.result.primary_label,
          primary_unit: s.result.primary_unit,
          secondary_label: s.result.secondary_label,
          secondary_unit: s.result.secondary_unit,
        }
      : defaultSweepLabels();
    return {
      points: s.points,
      log: s.log !== false,
      startHz: s.params ? s.params.start_hz : undefined,
      stopHz: s.params ? s.params.stop_hz : undefined,
      labels,
    };
  }

  const sweepChart = (() => {
    const canvas = $('sweepChart');
    if (!canvas) return { draw() {}, setData() {}, clear() {} };
    const st = makeCanvas(canvas);
    let data = null;
    let hover = -1;
    let geom = null;

    const tip = $('sweepTip');
    const wrap = $('sweepWrap');

    function hideTip() {
      if (tip) tip.hidden = true;
    }

    function showTip(item) {
      if (!tip || !item) return;
      const labels = data.labels || {};
      const lines = [
        '频率 ' + fmtHz(item.point.frequency_hz),
        labels.primary_label + ' ' + (Number.isFinite(item.point.primary) ? fmtSI(item.point.primary, 5) + (labels.primary_unit || '') : '—'),
        labels.secondary_label + ' ' + (Number.isFinite(item.point.secondary) ? fmtNumber(item.point.secondary, 5) + (labels.secondary_unit || '') : '—'),
      ];
      if (item.point.ok === false) lines.push('状态：无效点');
      tip.textContent = lines.join('\n');
      const wrapRect = wrap.getBoundingClientRect();
      const left = clamp(item.x, 74, Math.max(74, wrapRect.width - 74));
      const top = clamp(item.y - 10, 58, wrapRect.height - 8);
      tip.style.left = left + 'px';
      tip.style.top = top + 'px';
      tip.hidden = false;
    }

    function draw() {
      const { ctx, w, h } = st;
      if (!w || !h) return;
      ctx.clearRect(0, 0, w, h);
      geom = null;
      const points = data && Array.isArray(data.points) ? data.points.filter((p) => Number.isFinite(p.frequency_hz)) : [];
      if (!points.length) { hideTip(); return; }
      const labels = data.labels || {};
      const xs = points.map((p) => p.frequency_hz);
      let xmin = Math.min(...xs);
      let xmax = Math.max(...xs);
      if (!(xmax > xmin)) { xmin = Math.max(1e-6, xmin * 0.9); xmax = xmax * 1.1; }
      const log = data.log !== false && xmin > 0;
      const pad = { l: 58, r: 56, t: 16, b: 30 };
      const plot = { x: pad.l, y: pad.t, w: Math.max(20, w - pad.l - pad.r), h: Math.max(20, h - pad.t - pad.b) };
      const sx = (f) => {
        if (log) {
          const denom = Math.log10(xmax) - Math.log10(xmin);
          return plot.x + (denom ? (Math.log10(f) - Math.log10(xmin)) / denom : 0) * plot.w;
        }
        return plot.x + ((f - xmin) / (xmax - xmin)) * plot.w;
      };
      const pvals = points.map((p) => p.primary).filter(Number.isFinite);
      const svals = points.map((p) => p.secondary).filter(Number.isFinite);
      const pr = valueRange(pvals);
      const sr = valueRange(svals);
      const yp = (v) => plot.y + plot.h - ((v - pr.min) / (pr.max - pr.min)) * plot.h;
      const ys = (v) => plot.y + plot.h - ((v - sr.min) / (sr.max - sr.min)) * plot.h;

      ctx.font = '10px ui-monospace, SFMono-Regular, Consolas, monospace';
      ctx.textBaseline = 'middle';
      const yTicks = niceTicks(pr.min, pr.max, 5);
      const yStep = yTicks.length > 1 ? Math.abs(yTicks[1] - yTicks[0]) : Math.abs(pr.max - pr.min) / 5 || 1;
      const pPrefix = choosePrefix(Math.max(Math.abs(pr.min), Math.abs(pr.max)));
      const pFactor = pPrefix[1];
      const pSuffix = pPrefix[0] ? ' ' + pPrefix[0] : '';
      const pDec = clamp(Math.ceil(-Math.log10(yStep / pFactor)), 0, 6);
      ctx.strokeStyle = COLORS.grid;
      ctx.lineWidth = 1;
      ctx.textAlign = 'right';
      for (const tick of yTicks) {
        const y = Math.round(yp(tick)) + 0.5;
        if (y < plot.y - 1 || y > plot.y + plot.h + 1) continue;
        ctx.beginPath();
        ctx.moveTo(plot.x, y);
        ctx.lineTo(plot.x + plot.w, y);
        ctx.stroke();
        ctx.fillStyle = COLORS.axis;
        ctx.fillText((tick / pFactor).toFixed(pDec) + pSuffix, plot.x - 8, y);
      }
      const sTicks = niceTicks(sr.min, sr.max, 5);
      const sStep = sTicks.length > 1 ? Math.abs(sTicks[1] - sTicks[0]) : Math.abs(sr.max - sr.min) / 5 || 1;
      const sPrefix = choosePrefix(Math.max(Math.abs(sr.min), Math.abs(sr.max)));
      const sFactor = sPrefix[1];
      const sSuffix = sPrefix[0] ? ' ' + sPrefix[0] : '';
      const sDec = clamp(Math.ceil(-Math.log10(sStep / sFactor)), 0, 6);
      ctx.textAlign = 'left';
      for (const tick of sTicks) {
        const y = Math.round(ys(tick)) + 0.5;
        if (y < plot.y - 1 || y > plot.y + plot.h + 1) continue;
        ctx.fillStyle = 'rgba(217,164,65,0.72)';
        ctx.fillText((tick / sFactor).toFixed(sDec) + sSuffix, plot.x + plot.w + 8, y);
      }

      // X 轴
      const xTicks = log ? logTicks(xmin, xmax) : niceTicks(xmin, xmax, 5).filter((v) => v >= xmin && v <= xmax);
      ctx.textAlign = 'center';
      for (const tick of xTicks) {
        const x = Math.round(sx(tick)) + 0.5;
        if (x < plot.x - 1 || x > plot.x + plot.w + 1) continue;
        ctx.strokeStyle = COLORS.gridSoft;
        ctx.beginPath();
        ctx.moveTo(x, plot.y);
        ctx.lineTo(x, plot.y + plot.h);
        ctx.stroke();
        ctx.fillStyle = COLORS.axis;
        ctx.fillText(fmtFreqShort(tick), x, plot.y + plot.h + 12);
      }
      ctx.fillStyle = COLORS.dim;
      ctx.textAlign = 'center';
      ctx.fillText('频率 / Hz', plot.x + plot.w / 2, h - 4);

      // 数据线
      ctx.save();
      ctx.beginPath();
      ctx.rect(plot.x, plot.y, plot.w, plot.h);
      ctx.clip();
      const pLine = points.filter((p) => Number.isFinite(p.primary));
      if (pLine.length >= 2) {
        ctx.beginPath();
        pLine.forEach((p, i) => {
          const x = sx(p.frequency_hz);
          const y = yp(p.primary);
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        });
        ctx.strokeStyle = COLORS.cyan;
        ctx.lineWidth = 1.6;
        ctx.lineJoin = 'miter';
        ctx.stroke();
      }
      const sLine = points.filter((p) => Number.isFinite(p.secondary));
      if (sLine.length >= 2) {
        ctx.beginPath();
        sLine.forEach((p, i) => {
          const x = sx(p.frequency_hz);
          const y = ys(p.secondary);
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        });
        ctx.strokeStyle = COLORS.amber;
        ctx.lineWidth = 1.6;
        ctx.setLineDash([5, 3]);
        ctx.stroke();
        ctx.setLineDash([]);
      }
      // 点
      if (points.length <= 90) {
        points.forEach((p) => {
          const x = sx(p.frequency_hz);
          if (Number.isFinite(p.primary)) {
            ctx.fillStyle = COLORS.cyan;
            ctx.fillRect(x - 1.6, yp(p.primary) - 1.6, 3.2, 3.2);
          }
          if (Number.isFinite(p.secondary)) {
            ctx.fillStyle = COLORS.amber;
            ctx.fillRect(x - 1.4, ys(p.secondary) - 1.4, 2.8, 2.8);
          }
        });
      }
      // 无效点
      points.forEach((p) => {
        if (p.ok === false) {
          const x = sx(p.frequency_hz);
          ctx.strokeStyle = COLORS.red;
          ctx.lineWidth = 1.6;
          ctx.beginPath();
          ctx.moveTo(x - 4, plot.y + plot.h - 4 - 4);
          ctx.lineTo(x + 4, plot.y + plot.h - 4 + 4);
          ctx.moveTo(x + 4, plot.y + plot.h - 4 - 4);
          ctx.lineTo(x - 4, plot.y + plot.h - 4 + 4);
          ctx.stroke();
        }
      });
      // 悬停十字线
      const mapped = points.map((p) => ({
        x: sx(p.frequency_hz),
        y: Number.isFinite(p.primary) ? yp(p.primary) : plot.y + plot.h / 2,
        point: p,
      }));
      if (hover >= 0 && hover < mapped.length) {
        const item = mapped[hover];
        ctx.strokeStyle = 'rgba(190,205,198,0.30)';
        ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.moveTo(item.x, plot.y);
        ctx.lineTo(item.x, plot.y + plot.h);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.strokeStyle = COLORS.cyan;
        ctx.lineWidth = 1;
        ctx.strokeRect(item.x - 4, item.y - 4, 8, 8);
      }
      ctx.restore();

      // 轴标题
      ctx.fillStyle = COLORS.cyan;
      ctx.font = '10px ui-monospace, SFMono-Regular, Consolas, monospace';
      ctx.textAlign = 'left';
      ctx.fillText(labels.primary_label + (labels.primary_unit ? ' / ' + labels.primary_unit : ''), plot.x, plot.y - 7);
      ctx.fillStyle = COLORS.amber;
      ctx.textAlign = 'right';
      ctx.fillText(labels.secondary_label + (labels.secondary_unit ? ' / ' + labels.secondary_unit : ''), plot.x + plot.w, plot.y - 7);

      geom = { plot, mapped };
    }

    function onMove(ev) {
      if (!geom) return;
      const rect = canvas.getBoundingClientRect();
      const x = ev.clientX - rect.left;
      if (x < geom.plot.x - 6 || x > geom.plot.x + geom.plot.w + 6) {
        if (hover !== -1) { hover = -1; hideTip(); draw(); }
        return;
      }
      let best = -1;
      let bestDist = Infinity;
      geom.mapped.forEach((item, i) => {
        const d = Math.abs(item.x - x);
        if (d < bestDist) { bestDist = d; best = i; }
      });
      if (best !== hover) {
        hover = best;
        draw();
      }
      if (best >= 0) showTip(geom.mapped[best]);
    }

    canvas.addEventListener('mousemove', onMove);
    canvas.addEventListener('mouseleave', () => {
      if (hover !== -1) { hover = -1; draw(); }
      hideTip();
    });

    function setData(next) {
      data = next;
      draw();
    }

    function clear() {
      data = null;
      hover = -1;
      hideTip();
      draw();
    }

    st.onResize = draw;
    return { draw, setData, clear };
  })();

  /* ============================ 扫频流程 ============================ */
  function readSweepForm() {
    const start = Number($('sweepStart').value);
    const stop = Number($('sweepStop').value);
    const points = Number($('sweepPoints').value);
    const samples = Number($('sweepSamples').value);
    const settle = Number($('sweepSettle').value);
    const errors = {};
    const integer = (v) => Number.isFinite(v) && Number.isInteger(v);
    if (!Number.isFinite(start) || start < RANGE.freq[0] || start > RANGE.freq[1]) errors.sweepStart = `起始频率须在 ${RANGE.freq[0]} – ${RANGE.freq[1]} Hz`;
    if (!Number.isFinite(stop) || stop < RANGE.freq[0] || stop > RANGE.freq[1]) errors.sweepStop = `终止频率须在 ${RANGE.freq[0]} – ${RANGE.freq[1]} Hz`;
    if (!errors.sweepStart && !errors.sweepStop && stop <= start) errors.sweepStop = '终止频率必须大于起始频率';
    if (!integer(points) || points < 2 || points > 501) errors.sweepPoints = '点数须为 2 – 501 的整数';
    if (!integer(samples) || samples < 1 || samples > 10) errors.sweepSamples = '采样次数须为 1 – 10 的整数';
    if (!Number.isFinite(settle) || settle < 0 || settle > 2000) errors.sweepSettle = '稳定时间须在 0 – 2000 ms';
    return {
      ok: Object.keys(errors).length === 0,
      errors,
      params: {
        start_hz: start, stop_hz: stop, points, samples, settle_ms: settle,
        log: $('sweepLogSeg').querySelector('button[data-sweep-log="1"]').classList.contains('is-active'),
      },
    };
  }

  function renderSweepErrors(errors) {
    ['sweepStart', 'sweepStop', 'sweepPoints', 'sweepSamples', 'sweepSettle'].forEach((id) => {
      const err = $('sweep' + id.replace('sweep', '') + 'Err');
      const input = $(id);
      const msg = errors[id];
      if (err) {
        err.textContent = msg || '';
        err.hidden = !msg;
      }
      if (input) input.setAttribute('aria-invalid', msg ? 'true' : 'false');
    });
  }

  function setSweepRunning(running) {
    store.sweep.running = running;
    $('sweepStartBtn').disabled = running || !readSweepForm().ok;
    $('sweepStopBtn').disabled = !running;
    $('sweepModeChip').textContent = running ? '扫描中…' : (store.sweep.result ? '已完成' : '空闲');
    $('sweepModeChip').className = 'chip ghost';
  }

  function setSweepProgress(done, total) {
    store.sweep.done = done;
    store.sweep.total = total;
    const pct = total > 0 ? clamp((done / total) * 100, 0, 100) : 0;
    $('sweepProgressBar').style.width = pct.toFixed(1) + '%';
    setText('sweepProgressText', `${done} / ${total || '—'}`);
    if (store.sweep.running) setText('sweepStatusText', done >= total && total > 0 ? '正在收尾…' : `扫频中 ${pct.toFixed(0)}%`);
  }

  function sweepLabelsNow() {
    return store.sweep.result || defaultSweepLabels();
  }

  function fmtPointValue(value, unit) {
    if (!Number.isFinite(value)) return '—';
    const [prefix, factor] = choosePrefix(value);
    return fmtNumber(value / factor, 5) + prefixDisplay(prefix) + (unit || '');
  }

  function sweepRow(point, index) {
    const labels = sweepLabelsNow();
    const tr = document.createElement('tr');
    const tdIdx = el('td', 'row-idx', String(index + 1));
    const tdFreq = el('td', null, fmtHz(point.frequency_hz));
    const tdP = el('td', null, fmtPointValue(point.primary, labels.primary_unit));
    const tdS = el('td', null, fmtPointValue(point.secondary, labels.secondary_unit));
    const tdOk = el('td', 'row-state ' + (point.ok === false ? 'err' : 'ok'), point.ok === false ? '无效' : 'OK');
    tr.append(tdIdx, tdFreq, tdP, tdS, tdOk);
    return tr;
  }

  function resetSweepResults() {
    const body = $('sweepTableBody');
    if (body) body.textContent = '';
    $('sweepTableEmpty').hidden = false;
    setText('sweepTableCount', '0 点');
    $('sweepCsvBtn').disabled = true;
    setText('sweepSummary', '');
    setSweepProgress(0, 0);
    sweepChart.clear();
    $('sweepChartEmpty').hidden = false;
  }

  function appendSweepPoints(fromIndex, points) {
    const body = $('sweepTableBody');
    if (!body) return;
    for (let i = fromIndex; i < points.length; i++) body.appendChild(sweepRow(points[i], i));
    if (points.length) {
      $('sweepTableEmpty').hidden = true;
      setText('sweepTableCount', `${points.length} 点`);
    }
    const pct = store.sweep.total ? clamp((points.length / store.sweep.total) * 100, 0, 100) : 0;
    $('sweepProgressBar').style.width = pct.toFixed(1) + '%';
    setText('sweepProgressText', `${points.length} / ${store.sweep.total || '—'}`);
  }

  function finishSweep(result) {
    const labels = result || defaultSweepLabels();
    store.sweep.result = result;
    const pts = (result && Array.isArray(result.points) && result.points.length >= store.sweep.points.length)
      ? result.points
      : store.sweep.points;
    store.sweep.points = pts;
    if (store.sweep.tableCount !== pts.length) appendSweepPoints(store.sweep.tableCount || 0, pts);
    store.sweep.tableCount = pts.length;
    store.sweep.done = pts.length;
    store.sweep.total = pts.length;
    setSweepRunning(false);
    setSweepProgress(pts.length, pts.length);
    setText('sweepStatusText', '完成');
    setText('sweepProgressText', `${pts.length} / ${pts.length}`);
    $('sweepModeChip').textContent = '已完成';
    $('sweepCsvBtn').disabled = pts.length === 0;
    $('sweepChartEmpty').hidden = pts.length > 0;
    setText('sweepPrimaryLegend', `${labels.primary_label} ${labels.primary_unit || ''}`.trim());
    setText('sweepSecondaryLegend', `${labels.secondary_label} ${labels.secondary_unit || ''}`.trim());

    const pvals = pts.map((p) => p.primary).filter(Number.isFinite);
    const svals = pts.map((p) => p.secondary).filter(Number.isFinite);
    const summary = [];
    summary.push(['点数', String(pts.length)]);
    if (result && Number.isFinite(result.elapsed_s)) summary.push(['耗时', result.elapsed_s.toFixed(2) + ' s']);
    if (pvals.length) summary.push([labels.primary_label + ' 范围', fmtSI(Math.min(...pvals), 3) + (labels.primary_unit || '') + ' – ' + fmtSI(Math.max(...pvals), 3) + (labels.primary_unit || '')]);
    if (svals.length) summary.push([labels.secondary_label + ' 范围', fmtSI(Math.min(...svals), 3) + (labels.secondary_unit || '') + ' – ' + fmtSI(Math.max(...svals), 3) + (labels.secondary_unit || '')]);
    buildSummary($('sweepSummary'), summary);
    sweepChart.setData(sweepChartData());
  }

  function buildSummary(container, pairs) {
    if (!container) return;
    container.textContent = '';
    pairs.forEach(([key, value]) => {
      const chip = el('span', 'chip ghost');
      chip.appendChild(el('span', null, key + ' '));
      const strong = el('strong', null, value);
      chip.appendChild(strong);
      container.appendChild(chip);
    });
  }

  function stopSweep() {
    if (!store.sweep.running) return;
    if (store.sweep.controller) store.sweep.controller.abort();
  }

  async function startSweep() {
    if (store.sweep.running) return;
    const form = readSweepForm();
    renderSweepErrors(form.errors);
    if (!form.ok) {
      const first = Object.values(form.errors)[0];
      toast('扫频参数无效：' + first, 'error');
      const badId = Object.keys(form.errors)[0];
      if ($(badId)) $(badId).focus();
      return;
    }
    store.sweep.params = form.params;
    store.sweep.log = form.params.log;
    store.sweep.points = [];
    store.sweep.tableCount = 0;
    store.sweep.result = null;
    store.sweep.controller = new AbortController();
    store.sweep.startedAt = nowMs();
    resetSweepResults();
    setSweepRunning(true);
    setText('sweepStatusText', '正在建立数据流…');
    setSweepProgress(0, form.params.points);
    $('sweepChartEmpty').hidden = true;
    setText('sweepProgressText', `0 / ${form.params.points}`);
    setText('sweepPrimaryLegend', defaultSweepLabels().primary_label);
    setText('sweepSecondaryLegend', defaultSweepLabels().secondary_label);

    const handlers = {
      onPoint: (payload) => {
        if (!payload || !payload.point) return;
        const point = payload.point;
        const prevLen = store.sweep.points.length;
        store.sweep.points.push(point);
        store.sweep.tableCount = store.sweep.points.length;
        store.sweep.total = payload.total || store.sweep.points.length;
        appendSweepPoints(prevLen, store.sweep.points);
        sweepChart.setData(sweepChartData());
      },
      onDone: (result) => {
        if (!store.sweep.running) return;
        finishSweep(result);
        toast(`扫频完成：${store.sweep.points.length} 点`, 'success', 2600);
      },
    };

    try {
      await backend.streamSweep(form.params, handlers, store.sweep.controller.signal);
    } catch (err) {
      if (err && err.name === 'AbortError') {
        if (store.sweep.result) return;
        setSweepRunning(false);
        setText('sweepStatusText', '已停止');
        $('sweepModeChip').textContent = '已停止';
        toast('扫频已停止', 'warn', 2400);
        return;
      }
      // 流式接口失败时降级为阻塞模式
      if (!store.sweep.running) return;
      setText('sweepStatusText', '流式接口不可用，改用阻塞模式…');
      toast('流式扫频失败，尝试普通扫频：' + (err && err.message ? err.message : ''), 'warn', 3600);
      try {
        const data = await backend.sweep(form.params);
        const result = data && data.sweep ? data.sweep : data;
        if (result) {
          finishSweep(result);
          toast(`扫频完成：${store.sweep.points.length} 点`, 'success', 2600);
        } else {
          throw new ApiError('扫频接口未返回结果');
        }
      } catch (fallbackErr) {
        setSweepRunning(false);
        setText('sweepStatusText', '失败');
        $('sweepModeChip').textContent = '失败';
        toast('扫频失败：' + (fallbackErr && fallbackErr.message ? fallbackErr.message : '未知错误'), 'error', 5000);
      }
    }
  }

  function exportSweepCsv() {
    const result = store.sweep.result;
    const points = result && Array.isArray(result.points) ? result.points : store.sweep.points;
    if (!points || !points.length) {
      toast('没有可导出的扫频数据', 'warn');
      return;
    }
    const labels = sweepLabelsNow();
    const header = ['frequency_hz', `primary_${labels.primary_label}`, `secondary_${labels.secondary_label}`, 'ok'];
    const rows = [header.join(',')];
    for (const p of points) {
      rows.push([
        String(p.frequency_hz),
        Number.isFinite(p.primary) ? String(p.primary) : '',
        Number.isFinite(p.secondary) ? String(p.secondary) : '',
        p.ok === false ? '0' : '1',
      ].join(','));
    }
    const stamp = new Date().toISOString().replace(/[:T]/g, '-').slice(0, 19);
    downloadText('\uFEFF' + rows.join('\r\n'), `et4510-sweep-${stamp}.csv`, 'text/csv;charset=utf-8');
  }

  function downloadText(text, filename, type) {
    try {
      const blob = new Blob([text], { type: type || 'text/plain;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = filename;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1500);
    } catch (err) {
      toast('导出失败：' + (err && err.message ? err.message : '浏览器不支持'), 'error');
    }
  }

  /* ============================ 状态应用 ============================ */
  function applyStatus(payload) {
    if (!payload) return;
    const status = payload.status && payload.settings === undefined ? payload.status : payload;
    if (!status || !status.settings) return;
    store.status = status;
    const settings = status.settings;

    // 顶栏与全局
    setText('remotePill', settings.remote ? '远程' : '本地');
    $('remotePill').dataset.remote = settings.remote ? '1' : '0';
    setText('setupSyncChip', '已同步');
    updateLimits(status.limits);

    syncQuickControls(settings);
    syncSetupUI(status);
    syncComparatorUI();
    syncListUI();
    syncSystemUI();
    if (store.reading) updateReadingUI();
    updateSweepEmptyState();
  }

  function updateSweepEmptyState() {
    if ($('sweepChartEmpty') && !store.sweep.points.length) {
      $('sweepChartEmpty').textContent = '设置参数后点击「开始扫频」';
    }
  }

  function updateLimits(limits) {
    if (!limits) return;
    const freq = limits.frequency_hz || {};
    const level = limits.level_mv || {};
    const bias = limits.bias_mv || {};
    if (Number.isFinite(freq.min) && Number.isFinite(freq.max)) {
      setText('limitFreq', fmtHz(freq.min) + ' – ' + fmtHz(freq.max));
      $('setupFreq').min = freq.min;
      $('setupFreq').max = freq.max;
      $('qFreqInput').min = freq.min;
      $('qFreqInput').max = freq.max;
    }
    if (Number.isFinite(level.min) && Number.isFinite(level.max)) {
      setText('limitLevel', level.min + ' mV – ' + level.max + ' mV');
      $('setupLevel').min = level.min;
      $('setupLevel').max = level.max;
      $('qLevelInput').min = level.min;
      $('qLevelInput').max = level.max;
    }
    if (Number.isFinite(bias.min) && Number.isFinite(bias.max)) {
      setText('limitBias', bias.min + ' mV – ' + bias.max + ' mV');
      $('setupBias').min = bias.min;
      $('setupBias').max = bias.max;
    }
  }

  function syncQuickControls(settings) {
    if (!settings) return;
    setSegActive($('qcMainParams'), 'data-main-param', settings.main_parameter);
    setSegActive($('qcSecondary'), 'data-secondary', settings.secondary_parameter);
    setSegActive($('qcEquivalent'), 'data-equivalent', settings.equivalent);
    setSegActive($('qcAperture'), 'data-aperture', settings.aperture);
    setText('qcMainValue', settings.main_parameter || '—');
    setText('qcSecondaryValue', settings.secondary_parameter || '—');
    setText('qcFreq', fmtHz(settings.frequency_hz));
    setText('qcLevel', fmtMv(settings.level_mv));
    $$('#qcFreqPresets [data-freq-preset]').forEach((btn) => {
      btn.classList.toggle('is-active', Number(btn.dataset.freqPreset) === Number(settings.frequency_hz));
    });
    $$('#qcLevelPresets [data-level-preset]').forEach((btn) => {
      btn.classList.toggle('is-active', Number(btn.dataset.levelPreset) === Number(settings.level_mv));
    });
    const auto = $('qRangeAuto');
    if (auto && document.activeElement !== auto) auto.checked = !!settings.range_auto;
    const dev = $('qDeviation');
    if (dev && document.activeElement !== dev) dev.checked = !!settings.deviation_mode;
  }

  function syncSetupUI(status) {
    const settings = status.settings || {};
    setSelectValue($('setupMainParam'), settings.main_parameter);
    setSelectValue($('setupSecondary'), settings.secondary_parameter);
    setSelectValue($('setupEquivalent'), settings.equivalent);
    setSelectValue($('setupDisplayPage'), settings.display_page);
    setSelectValue($('setupStartMode'), settings.start_mode);
    setSegActive($('setupAperture'), 'data-setup-aperture', settings.aperture);
    setSegActive($('setupTrigger'), 'data-trigger-source', settings.trigger_source);
    const auto = $('setupRangeAuto');
    if (auto && document.activeElement !== auto) auto.checked = !!settings.range_auto;
    const numeric = [
      ['setupFreq', settings.frequency_hz],
      ['setupLevel', settings.level_mv],
      ['setupBias', settings.bias_mv],
    ];
    numeric.forEach(([id, value]) => {
      const input = $(id);
      if (!input || document.activeElement === input) return;
      const next = Number.isFinite(value) ? String(Math.round(value * 1000) / 1000) : '';
      if (input.value !== next) {
        input.value = next;
        input.dispatchEvent(new Event('input'));
      }
    });
    setText('excitationHint', `${fmtHz(settings.frequency_hz)} · ${fmtMv(settings.level_mv)} · 偏置 ${settings.bias_mv || 0} mV`);
  }

  function syncComparatorUI() {
    const status = store.status;
    if (!status) return;
    const settings = status.settings || {};
    const comparator = status.comparator || {};
    const switchEl = $('compSwitch');
    if (switchEl && document.activeElement !== switchEl) switchEl.checked = !!settings.comparator_on;
    setText('compOnChip', settings.comparator_on ? '比较器 开' : '比较器 关');
    $('compOnChip').className = 'chip ' + (settings.comparator_on ? '' : 'ghost');
    setText('compModeChip', settings.comparator_on ? '已启用' : '已关闭');

    const nominalInput = $('compNominal');
    if (nominalInput && document.activeElement !== nominalInput && !store.nominalDirty) {
      nominalInput.value = comparator.nominal === null || comparator.nominal === undefined ? '' : String(comparator.nominal);
    }
    const reading = store.reading;
    const p = reading ? readingParts(reading.primary) : null;
    if ($('compNominalUnit')) {
      let unit = '';
      if (p && p.unit) unit = p.unit;
      else {
        const main = settings.main_parameter;
        unit = main === 'L' ? 'H' : main === 'C' ? 'F' : main === 'R' || main === 'Z' ? 'Ω' : '';
      }
      $('compNominalUnit').textContent = unit;
    }

    const tolerances = comparator.tolerances || {};
    if (!store.tolDirty) {
      $$('[data-tol]').forEach((input) => {
        if (document.activeElement === input) return;
        const value = tolerances[input.dataset.tol];
        input.value = value === null || value === undefined ? '' : String(value);
      });
    }
    setText('tolEditHint', store.tolDirty ? '有未提交修改' : '已同步');

    const bin = normalizeBin(comparator.bin);
    const enabled = !!settings.comparator_on;
    const binResult = $('binResult');
    if (!enabled) {
      $('compBinValue').textContent = '—';
      $('compBinVerdict').textContent = '比较器未开启';
      binResult.dataset.verdict = 'idle';
    } else if (bin.verdict === 'idle') {
      $('compBinValue').textContent = '—';
      $('compBinVerdict').textContent = bin.label === '—' ? '等待判定…' : bin.label;
      binResult.dataset.verdict = 'idle';
    } else {
      $('compBinValue').textContent = bin.label;
      $('compBinVerdict').textContent = bin.verdict === 'pass' ? 'PASS · 合格' : bin.verdict === 'fail' ? 'FAIL · 不合格' : 'AUX · 次参数超差';
      binResult.dataset.verdict = bin.verdict;
    }

    const sec = reading ? readingParts(reading.secondary) : null;
    setText('compMeasurePrimary', reading && p ? `${p.label}  ${p.overload ? '--OL--' : fmtNumber(p.value, 5) + p.prefixDisplay + p.unit}` : '—');
    setText('compMeasureSecondary', reading && sec ? `${sec.label}  ${sec.overload ? '--OL--' : fmtNumber(sec.value, 5) + sec.prefixDisplay + sec.unit}` : '—');
    const nom = Number(comparator.nominal);
    setText('compNominalDisplay', Number.isFinite(nom) ? fmtNumber(nom, 5) + (p ? p.unit : '') : '—');
    if (reading && p && !p.overload && Number.isFinite(nom) && nom !== 0) {
      const delta = ((p.value - nom) / Math.abs(nom)) * 100;
      setText('compDelta', (delta >= 0 ? '+' : '') + delta.toFixed(2) + ' %');
    } else {
      setText('compDelta', '—');
    }
  }

  function syncComparatorReadout() {
    if (store.page === 'comparator') syncComparatorUI();
    else if (store.status) {
      const settings = store.status.settings || {};
      const bin = normalizeBin(store.status.comparator ? store.status.comparator.bin : null);
      setText('compChip', settings.comparator_on ? '比较器 开 · ' + bin.label : '比较器 关');
    }
  }

  function syncListUI() {
    const status = store.status;
    if (!status) return;
    const settings = status.settings || {};
    const list = Array.isArray(status.list) ? status.list : [];
    const enabled = $('listSwitch');
    if (enabled && document.activeElement !== enabled) enabled.checked = !!settings.list_enabled;
    if (!store.listDirty) {
      setSelectValue($('listMode'), settings.list_mode);
      const body = $('listTableBody');
      if (body) {
        const rows = $$('tr', body);
        rows.forEach((tr, index) => {
          const data = list.find((p) => Number(p.index) === index) || list[index];
          if (!data) return;
          const freq = tr.querySelector('[data-field="frequency_hz"]');
          const low = tr.querySelector('[data-field="low"]');
          const high = tr.querySelector('[data-field="high"]');
          if (freq && document.activeElement !== freq) {
            freq.value = data.frequency_hz === null || data.frequency_hz === undefined ? '' : String(data.frequency_hz);
          }
          if (low && document.activeElement !== low) low.value = data.low === null || data.low === undefined ? '' : String(data.low);
          if (high && document.activeElement !== high) high.value = data.high === null || data.high === undefined ? '' : String(data.high);
        });
      }
      refreshListRows();
    }
    setText('listStateChip', settings.list_enabled ? '已启用 · ' + (normEnum(settings.list_mode) === 'STEP' ? '步进' : '顺序') : '未启用');
    $('listStateChip').className = 'chip ' + (settings.list_enabled ? '' : 'ghost');
    updateListMeta();
    setText('listDirtyHint', store.listDirty ? '有未提交修改' : '已同步');
  }

  function updateListMeta() {
    const body = $('listTableBody');
    if (!body) return;
    let count = 0;
    $$('tr', body).forEach((tr) => {
      const freq = tr.querySelector('[data-field="frequency_hz"]');
      const enabled = freq && freq.value.trim() !== '' && Number(freq.value) > 0;
      tr.classList.toggle('is-disabled', !enabled);
      if (enabled) count += 1;
    });
    setText('listEnabledCount', `${count} / 7`);
  }

  function syncSystemUI() {
    const status = store.status;
    if (!status) return;
    const settings = status.settings || {};
    const beep = $('beepSwitch');
    if (beep && document.activeElement !== beep) beep.checked = !!settings.beeper_on;
    setSelectValue($('beepPass'), settings.beep_pass);
    setSelectValue($('beepFail'), settings.beep_fail);
    const remote = $('remoteSwitch');
    if (remote && document.activeElement !== remote) remote.checked = !!settings.remote;
    setText('remoteStateChip', settings.remote ? '远程' : '本地');
    $('remoteStateChip').className = 'chip ' + (settings.remote ? 'warn' : 'ghost');
    $('remoteWarn').hidden = !settings.remote;
    setText('sysStateChip', store.conn === 'online' ? (IS_MOCK ? '模拟运行中' : '运行中') : store.conn === 'offline' ? '连接中断' : '连接中');
    const pageNames = { MEASUREMENT: '测量页 MEAS', COMPSET: '比较器页 COMPset', SYSTEM: '系统页 SYSTem' };
    setText('sysDisplayPage', pageNames[normEnum(settings.display_page)] || (settings.display_page || '—'));
    setText('sysStartMode', normEnum(settings.start_mode) === 'LAST' ? '上次设置 LAST' : '默认设置 DEFAULT');
    setText('sysTriggerSource', triggerLabel(settings.trigger_source));
    const comparator = status.comparator || {};
    const binInfo = normalizeBin(comparator.bin);
    setText('sysListState', settings.list_enabled ? '已启用 · ' + (normEnum(settings.list_mode) === 'STEP' ? '步进' : '顺序') : '已关闭');
    setText('sysComparatorState', settings.comparator_on ? '开 · ' + binInfo.label : '关');
    setText('sysRemoteState', settings.remote ? '远程' : '本地');
  }

  function applyDevice(payload) {
    if (!payload) return;
    const device = payload.device ? payload.device : payload;
    if (!device || typeof device !== 'object') return;
    store.device = device;
    setText('deviceId', device.model || 'ET4510');
    setText('fwMeta', device.firmware || '—');
    setText('snMeta', device.serial || '—');
    setText('transportMeta', device.transport || '—');
    setText('devManufacturer', device.manufacturer || '—');
    setText('devModel', device.model || '—');
    setText('devFirmware', device.firmware || '—');
    setText('devHardware', device.hardware || '—');
    setText('devSerial', device.serial || '—');
    setText('devTransport', device.transport || '—');
    const sim = $('devSimulated');
    if (sim) {
      sim.textContent = device.simulated ? '模拟设备' : '真实设备';
      sim.className = 'chip ' + (device.simulated ? 'warn' : 'ghost');
    }
  }

  function applyHealth(payload) {
    if (!payload) return;
    store.health = payload;
    store.healthAt = Date.now();
    setText('devVersion', payload.version || '—');
    setText('devUptime', fmtUptime(payload.uptime_s));
  }

  function applyCapabilities(payload) {
    if (!payload) return;
    store.capabilities = payload;
    const quick = $('scpiQuick');
    if (!quick) return;
    quick.textContent = '';
    const fallback = ['*IDN?', 'FETC?', 'APER?', 'FREQ?', 'COMP:STAT?', 'SYST:ERR?'];
    let commands = Array.isArray(payload.commands) && payload.commands.length
      ? payload.commands
      : fallback.map((scpi) => ({ scpi, name: scpi, description: scpi }));
    commands = commands.slice(0, 18);
    commands.forEach((command) => {
      const btn = el('button', null, command.scpi);
      btn.type = 'button';
      btn.title = command.description || command.name || command.scpi;
      btn.addEventListener('click', () => {
        const input = $('scpiInput');
        input.value = command.scpi;
        input.focus();
      });
      quick.appendChild(btn);
    });
  }

  function updateRateUI() {
    const now = Date.now();
    store.readingTimes = store.readingTimes.filter((t) => now - t <= 2000);
    const rate = store.readingTimes.length / 2;
    const rateText = store.conn === 'online' && store.reading ? rate.toFixed(1) : '—';
    setText('ratePill', rateText === '—' ? '— Hz' : rateText + ' Hz');
    setText('sysReadingRate', rateText === '—' ? '—' : rateText + ' 次/秒');
  }

  function updateUptime() {
    if (!store.health || !store.healthAt) return;
    const elapsed = (Date.now() - store.healthAt) / 1000;
    setText('devUptime', fmtUptime((Number(store.health.uptime_s) || 0) + elapsed));
  }

  /* ============================ 数据加载 / 连接管理 ============================ */
  async function refreshAll(silent = false) {
    const results = await Promise.allSettled([
      backend.getHealth(),
      backend.getDevice(),
      backend.getStatus(),
      backend.getReading(),
      backend.getCapabilities(),
    ]);
    results.forEach((result) => {
      if (result.status !== 'fulfilled') return;
      const value = result.value;
      if (value && 'uptime_s' in value) applyHealth(value);
      else if (value && value.device) applyDevice(value);
      else if (value && value.settings) applyStatus(value);
      else if (value && value.reading) applyReading(value);
      else if (value && value.commands) applyCapabilities(value);
    });
    const failed = results.filter((r) => r.status === 'rejected').length;
    if (failed === results.length) {
      setConn('offline', IS_MOCK ? '模拟数据源' : '无法连接后端');
      if (!silent) toast('无法连接到后端服务', 'error');
    }
    return failed < results.length;
  }

  const live = {
    closeStream: null,
    pollTimer: null,
    fallbackTimer: null,
    openedEver: false,
    pollFails: 0,

    start() {
      this.stopAll();
      this.openedEver = false;
      this.pollFails = 0;
      setStreamMode('sse');
      try {
        this.closeStream = backend.openStream({
          onOpen: () => {
            this.openedEver = true;
            this.stopPolling();
            if (this.fallbackTimer) { clearTimeout(this.fallbackTimer); this.fallbackTimer = null; }
            setConn('online', IS_MOCK ? '模拟数据源' : 'SSE 数据流已连接');
            setStreamMode('sse');
          },
          onError: () => {
            if (store.conn !== 'offline') setConn('offline', '连接中断，正在重试…');
            if (!this.openedEver) this.fallback();
          },
          onReading: (data) => applyReading(data),
          onStatus: (data) => applyStatus(data),
          onServerError: (data) => {
            if (data && data.error) toast('数据流错误：' + data.error, 'error');
          },
        });
      } catch (err) {
        setConn('offline', '无法建立数据流');
        this.fallback();
      }
      this.fallbackTimer = setTimeout(() => {
        if (!this.openedEver) this.fallback();
      }, 6000);
    },

    fallback() {
      if (this.pollTimer) return;
      setStreamMode('poll');
      this.pollTimer = setInterval(async () => {
        try {
          const [reading, status] = await Promise.all([backend.getReading(), backend.getStatus()]);
          this.pollFails = 0;
          if (reading) applyReading(reading);
          if (status) applyStatus(status);
          setConn('online', IS_MOCK ? '模拟数据源' : '轮询模式（SSE 不可用）');
          setStreamMode('poll');
        } catch (_) {
          this.pollFails += 1;
          if (this.pollFails >= 2) setConn('offline', '轮询失败，正在重试…');
        }
      }, 1000);
    },

    stopPolling() {
      if (this.pollTimer) {
        clearInterval(this.pollTimer);
        this.pollTimer = null;
      }
    },

    stopAll() {
      if (this.fallbackTimer) { clearTimeout(this.fallbackTimer); this.fallbackTimer = null; }
      this.stopPolling();
      if (this.closeStream) {
        try { this.closeStream(); } catch (_) { /* ignore */ }
        this.closeStream = null;
      }
    },

    async reconnect() {
      toast('正在重新连接后端…', 'info', 2000);
      setConn('connecting', '正在重新连接…');
      await refreshAll(true);
      this.start();
    },
  };

  /* ============================ 页面导航 ============================ */
  const PAGE_TITLES = {
    measure: '测量', sweep: '扫频', setup: '设置', comparator: '比较器', list: '列表扫描', system: '系统',
  };

  function currentPage() {
    const raw = (location.hash || '')
      .replace(/^#/, '')
      .replace(/^\/+/, '')
      .replace(/\/+$/, '')
      .toLowerCase();
    return PAGES.includes(raw) ? raw : 'measure';
  }

  /** 把 #/sweep、#sweep/ 之类的写法规范为 #sweep，保证深链和 tab 同步。 */
  function canonicalizeHash(page) {
    try {
      if (location.hash !== '#' + page) history.replaceState(null, '', '#' + page);
    } catch (_) { /* file:// 下个别环境禁止 replaceState，忽略 */ }
  }

  function showPage(page) {
    if (!PAGES.includes(page)) page = 'measure';
    store.page = page;
    canonicalizeHash(page);
    PAGES.forEach((p) => {
      const section = $('page-' + p);
      if (section) section.hidden = p !== page;
    });
    $$('[data-nav]').forEach((link) => {
      const active = link.dataset.nav === page;
      link.classList.toggle('is-active', active);
      if (active) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    });
    document.title = `${PAGE_TITLES[page]} · ET4510 LCR 控制台`;
    requestAnimationFrame(() => {
      if (page === 'measure') trendChart.draw();
      if (page === 'sweep') sweepChart.draw();
      if (page === 'setup') syncSetupUI(store.status || { settings: {} });
      if (page === 'comparator') syncComparatorUI();
      if (page === 'list') syncListUI();
      if (page === 'system') syncSystemUI();
    });
    window.scrollTo({ top: 0, behavior: 'auto' });
  }

  function navigate(page) {
    if (!PAGES.includes(page)) page = 'measure';
    if (('#' + page) !== location.hash) location.hash = page;
    else showPage(page);
  }

  /* ============================ 定时刷新 ============================ */
  function startTicker() {
    setInterval(() => {
      updateRateUI();
      updateUptime();
      if (store.conn === 'online' && store.lastReadingAt && Date.now() - store.lastReadingAt > 9000) {
        setConn('offline', '读数超时，正在重试…');
        live.fallback();
      }
      if (store.page === 'measure') trendChart.schedule();
    }, 1000);
  }

  /* ============================ 启动 ============================ */
  async function boot() {
    setConn('connecting', IS_MOCK ? '离线模拟数据源' : API);
    if ($('mockPill')) $('mockPill').hidden = !IS_MOCK;
    bindGlobal();
    bindNavigation();
    bindMeasureControls();
    bindSweepControls();
    bindSetupControls();
    bindComparatorControls();
    bindListControls();
    bindSystemControls();
    bindScpiConsole();
    buildListRows();
    appendScpiLine('meta', 'SCPI 控制台就绪，等待命令…');
    window.__ET4510__ = { isMock: IS_MOCK, store, backend, navigate, refreshAll };

    await refreshAll(true);
    live.start();
    showPage(currentPage());
    startTicker();
    installManifestLink();
    registerServiceWorker();

    // 离线预览用：?mock=1&autorun=sweep 自动跑一遍模拟扫频，方便截图/演示。
    if (IS_MOCK && new URLSearchParams(location.search).get('autorun') === 'sweep') {
      setTimeout(async () => {
        navigate('sweep');
        try { await startSweep(); } catch (err) { console.warn('autorun sweep failed', err); }
      }, 400);
    }

    if (IS_MOCK) {
      showMockBanner();
    } else {
      setTimeout(() => toast('已连接 ET4510 控制后端', 'success', 2600), 600);
    }
  }

  let mockBannerTimer = null;

  function showMockBanner() {
    const banner = $('mockBanner');
    if (!banner) return;
    banner.hidden = false;
    if (mockBannerTimer) clearTimeout(mockBannerTimer);
    mockBannerTimer = setTimeout(() => { banner.hidden = true; }, 15000);
  }

  function hideMockBanner() {
    const banner = $('mockBanner');
    if (banner) banner.hidden = true;
    if (mockBannerTimer) { clearTimeout(mockBannerTimer); mockBannerTimer = null; }
  }

  function registerServiceWorker() {
    if (IS_MOCK || !('serviceWorker' in navigator)) return;
    if (!/^https?:$/.test(location.protocol)) return;
    window.addEventListener('load', () => {
      navigator.serviceWorker.register('sw.js').catch(() => { /* PWA 缓存失败不影响使用 */ });
    });
  }

  /** 仅在 HTTP(S) 下挂载 PWA manifest；file:// 下浏览器会因跨域策略报错。 */
  function installManifestLink() {
    if (IS_MOCK || !/^https?:$/.test(location.protocol)) return;
    if (document.querySelector('link[rel="manifest"]')) return;
    const link = document.createElement('link');
    link.rel = 'manifest';
    link.href = 'manifest.webmanifest';
    document.head.appendChild(link);
  }

  /* ============================ 通用绑定工具 ============================ */
  function on(id, event, handler) {
    const node = $(id);
    if (node) node.addEventListener(event, handler);
    return node;
  }

  function bindSegGroup(rootId, attr, handler) {
    const root = $(rootId);
    if (!root) return;
    $$('button[' + attr + ']', root).forEach((btn) => {
      btn.addEventListener('click', () => {
        if (btn.classList.contains('is-active') && attr !== 'data-freq-preset' && attr !== 'data-level-preset') return;
        handler(btn.getAttribute(attr), btn);
      });
    });
  }

  function bindTone(target, selectId) {
    on(selectId, 'change', () => {
      const tone = $(selectId).value;
      mutate('/beep', { tone, target, on: $('beepSwitch').checked }, (target === 'pass' ? 'PASS' : 'FAIL') + ' 提示音已设置');
    });
  }

  /* ============================ 全局绑定 ============================ */
  function bindGlobal() {
    on('modalConfirm', 'click', () => closeModal(true));
    $$('[data-modal-cancel]').forEach((node) => node.addEventListener('click', () => closeModal(false)));
    document.addEventListener('keydown', (ev) => {
      if (ev.key !== 'Escape') return;
      if (!$('modalRoot').hidden) {
        ev.preventDefault();
        closeModal(false);
      }
    });
    on('reconnectBtn', 'click', () => live.reconnect());
    on('sysReconnectBtn', 'click', () => live.reconnect());
    on('mockBannerClose', 'click', hideMockBanner);
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden && store.page === 'measure') trendChart.schedule();
    });
  }

  function bindNavigation() {
    window.addEventListener('hashchange', () => showPage(currentPage()));
    $$('[data-nav]').forEach((link) => {
      link.addEventListener('click', () => {
        const page = link.dataset.nav;
        if (currentPage() === page) showPage(page);
      });
    });
  }

  /* ============================ 测量页 ============================ */
  function bindQuickNumber(inputId, errId, buttonId, path, bodyKey, label, successText) {
    const input = $(inputId);
    const err = $(errId);
    const btn = $(buttonId);
    if (!input || !btn) return;
    const validate = () => {
      const raw = input.value.trim();
      if (!raw) return { ok: false, empty: true, msg: '请输入数值' };
      const value = Number(raw);
      const min = Number(input.min) || 0;
      const max = Number(input.max) || 0;
      if (!Number.isFinite(value)) return { ok: false, msg: '请输入合法数字' };
      if (value < min || value > max) return { ok: false, msg: `范围 ${min} – ${max}` };
      return { ok: true, value };
    };
    const refresh = () => {
      const res = validate();
      if (res.empty) {
        btn.disabled = false;
        input.removeAttribute('aria-invalid');
        if (err) err.hidden = true;
        return res;
      }
      btn.disabled = !res.ok;
      input.setAttribute('aria-invalid', res.ok ? 'false' : 'true');
      if (err) {
        err.textContent = res.msg || '';
        err.hidden = res.ok;
      }
      return res;
    };
    const apply = async () => {
      const res = refresh();
      if (!res.ok) {
        toast(`${label}无效：${res.msg}`, 'error');
        input.focus();
        return;
      }
      const data = await mutate(path, { [bodyKey]: res.value }, successText(res.value));
      if (data) input.value = '';
      refresh();
    };
    input.addEventListener('input', refresh);
    input.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') { ev.preventDefault(); apply(); }
    });
    btn.addEventListener('click', apply);
    refresh();
  }

  function bindMeasureControls() {
    bindSegGroup('qcMainParams', 'data-main-param', (value) => {
      mutate('/main-parameter', { value }, '主参数 → ' + value);
    });
    bindSegGroup('qcSecondary', 'data-secondary', (value) => {
      mutate('/secondary-parameter', { value }, '次参数 → ' + value);
    });
    bindSegGroup('qcEquivalent', 'data-equivalent', (value) => {
      mutate('/equivalent', { value }, '等效模型 → ' + (value === 'PAR' ? '并联' : '串联'));
    });
    bindSegGroup('qcAperture', 'data-aperture', (value) => {
      mutate('/aperture', { value }, '测量速度 → ' + ({ FAST: '快速', MED: '中速', SLOW: '慢速' }[value] || value));
    });
    $$('#qcFreqPresets [data-freq-preset]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const hz = Number(btn.dataset.freqPreset);
        mutate('/frequency', { hz }, '频率 → ' + fmtHz(hz));
      });
    });
    $$('#qcLevelPresets [data-level-preset]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const mv = Number(btn.dataset.levelPreset);
        mutate('/level', { mv }, '电平 → ' + fmtMv(mv));
      });
    });
    bindQuickNumber('qFreqInput', 'qFreqErr', 'qFreqApply', '/frequency', 'hz', '频率', (v) => '频率 → ' + fmtHz(v));
    bindQuickNumber('qLevelInput', 'qLevelErr', 'qLevelApply', '/level', 'mv', '电平', (v) => '电平 → ' + fmtMv(v));

    on('qRangeAuto', 'change', async (ev) => {
      const auto = ev.target.checked;
      const data = await mutate('/range', { auto }, auto ? '自动量程已开启' : '自动量程已关闭');
      if (!data) ev.target.checked = !auto;
    });
    on('qDeviation', 'change', async (ev) => {
      const enabled = ev.target.checked;
      const data = await mutate('/deviation', { on: enabled }, enabled ? '偏差模式已开启' : '偏差模式已关闭');
      if (!data) ev.target.checked = !enabled;
    });
    on('qTrigger', 'click', () => {
      mutate('/trigger', {}, '已发送手动触发', { silent: false });
    });
  }

  /* ============================ 扫频页 ============================ */
  function refreshSweepValidation() {
    const form = readSweepForm();
    renderSweepErrors(form.errors);
    const startBtn = $('sweepStartBtn');
    const stopBtn = $('sweepStopBtn');
    if (startBtn) startBtn.disabled = store.sweep.running || !form.ok;
    if (stopBtn) stopBtn.disabled = !store.sweep.running;
    return form;
  }

  function bindSweepControls() {
    on('sweepStartBtn', 'click', () => {
      const form = refreshSweepValidation();
      if (!form.ok) {
        toast('扫频参数无效：' + Object.values(form.errors)[0], 'error');
        return;
      }
      startSweep();
    });
    on('sweepStopBtn', 'click', stopSweep);
    on('sweepCsvBtn', 'click', exportSweepCsv);

    ['sweepStart', 'sweepStop', 'sweepPoints', 'sweepSamples', 'sweepSettle'].forEach((id) => {
      on(id, 'input', () => refreshSweepValidation());
    });
    bindSegGroup('sweepLogSeg', 'data-sweep-log', (value, btn) => {
      $$('button[data-sweep-log]', $('sweepLogSeg')).forEach((b) => b.classList.toggle('is-active', b === btn));
    });
    $$('#sweepRangePresets [data-sweep-range]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const presets = {
          audio: [20, 20000, 41, 3, 80, true],
          full: [10, 100000, 41, 3, 80, true],
          resonance: [1000, 100000, 61, 3, 60, true],
        };
        const [start, stop, points, samples, settle, log] = presets[btn.dataset.sweepRange] || presets.full;
        $('sweepStart').value = String(start);
        $('sweepStop').value = String(stop);
        $('sweepPoints').value = String(points);
        $('sweepSamples').value = String(samples);
        $('sweepSettle').value = String(settle);
        const logBtn = $('sweepLogSeg').querySelector(`button[data-sweep-log="${log ? 1 : 0}"]`);
        $$('button[data-sweep-log]', $('sweepLogSeg')).forEach((b) => b.classList.toggle('is-active', b === logBtn));
        refreshSweepValidation();
      });
    });
    refreshSweepValidation();
  }

  /* ============================ 设置页 ============================ */
  function bindSetupNumber(inputId, errId, buttonId, path, bodyKey, label) {
    const input = $(inputId);
    const err = $(errId);
    const btn = $(buttonId);
    if (!input || !btn) return;
    const validate = () => {
      const raw = input.value.trim();
      if (!raw) return { ok: false, msg: '请输入数值' };
      const value = Number(raw);
      if (!Number.isFinite(value)) return { ok: false, msg: '请输入合法数字' };
      const min = Number(input.min);
      const max = Number(input.max);
      if (Number.isFinite(min) && value < min) return { ok: false, msg: `不能小于 ${min}` };
      if (Number.isFinite(max) && value > max) return { ok: false, msg: `不能大于 ${max}` };
      return { ok: true, value };
    };
    const refresh = (showError) => {
      const res = validate();
      btn.disabled = !res.ok;
      input.setAttribute('aria-invalid', res.ok ? 'false' : 'true');
      if (err) {
        err.textContent = res.msg || '';
        err.hidden = res.ok || !showError;
      }
      return res;
    };
    const apply = async () => {
      const res = validate();
      if (!res.ok) {
        refresh(true);
        toast(`${label}无效：${res.msg}`, 'error');
        input.focus();
        return;
      }
      btn.disabled = true;
      try {
        await mutate(path, { [bodyKey]: res.value }, `${label} → ${res.value}`);
      } finally {
        refresh(false);
      }
    };
    input.addEventListener('input', () => refresh(true));
    input.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') { ev.preventDefault(); apply(); }
    });
    btn.addEventListener('click', apply);
    refresh(false);
  }

  function bindSetupControls() {
    on('setupMainParam', 'change', () => {
      mutate('/main-parameter', { value: $('setupMainParam').value }, '主参数已更新');
    });
    on('setupSecondary', 'change', () => {
      mutate('/secondary-parameter', { value: $('setupSecondary').value }, '次参数已更新');
    });
    on('setupEquivalent', 'change', () => {
      mutate('/equivalent', { value: $('setupEquivalent').value }, '等效模型已更新');
    });
    on('setupDisplayPage', 'change', () => {
      mutate('/display-page', { value: $('setupDisplayPage').value }, '显示页已切换');
    });
    on('setupStartMode', 'change', () => {
      mutate('/settings', { start_mode: $('setupStartMode').value }, '启动模式已更新');
    });
    bindSegGroup('setupAperture', 'data-setup-aperture', (value) => {
      mutate('/aperture', { value }, '测量速度已更新');
    });
    bindSegGroup('setupTrigger', 'data-trigger-source', (value) => {
      mutate('/settings', { trigger_source: value }, '触发源 → ' + value);
    });
    on('setupRangeAuto', 'change', async (ev) => {
      const auto = ev.target.checked;
      const data = await mutate('/range', { auto }, auto ? '自动量程已开启' : '自动量程已关闭');
      if (!data) ev.target.checked = !auto;
    });
    bindSetupNumber('setupFreq', 'setupFreqErr', 'applyFreq', '/frequency', 'hz', '频率');
    bindSetupNumber('setupLevel', 'setupLevelErr', 'applyLevel', '/level', 'mv', '电平');
    bindSetupNumber('setupBias', 'setupBiasErr', 'applyBias', '/bias', 'mv', '偏置');
  }

  /* ============================ 比较器页 ============================ */
  function collectTolerances() {
    const map = {};
    $$('[data-tol]').forEach((input) => {
      const raw = input.value.trim();
      map[input.dataset.tol] = raw === '' ? null : Number(raw);
    });
    return map;
  }

  function validateTolerances() {
    const map = collectTolerances();
    let firstError = '';
    const invalidKeys = new Set();
    for (const key of Object.keys(map)) {
      const v = map[key];
      if (v !== null && (!Number.isFinite(v) || v < -99.99 || v > 99.99)) {
        invalidKeys.add(key);
        if (!firstError) firstError = `${key} 超出 -99.99 ~ +99.99`;
      }
    }
    for (const level of ['1', '2', '3', '2ND']) {
      const lo = map[level + 'L'];
      const hi = map[level + 'H'];
      if (lo !== null && hi !== null && Number.isFinite(lo) && Number.isFinite(hi) && lo > hi) {
        invalidKeys.add(level + 'L');
        invalidKeys.add(level + 'H');
        if (!firstError) firstError = `${level === '2ND' ? '2ND' : 'BIN ' + level} 下限不能大于上限`;
      }
    }
    $$('[data-tol]').forEach((input) => {
      input.setAttribute('aria-invalid', invalidKeys.has(input.dataset.tol) ? 'true' : 'false');
    });
    return { ok: !firstError, firstError, map };
  }

  function refreshComparatorValidation() {
    const check = validateTolerances();
    const btn = $('applyTolerances');
    if (btn) btn.disabled = !check.ok;
    const err = $('tolErr');
    if (err) {
      err.textContent = check.ok ? '' : check.firstError;
      err.hidden = check.ok;
    }
    setText('tolEditHint', store.tolDirty ? (check.ok ? '有未提交修改' : '存在非法数值') : '已同步');
    return check;
  }

  function currentComparatorPayload(overrides = {}) {
    const payload = { on: !!($('compSwitch') && $('compSwitch').checked) };
    const nominal = Number($('compNominal').value);
    if ($('compNominal').value.trim() !== '' && Number.isFinite(nominal)) payload.nominal = nominal;
    const tolCheck = validateTolerances();
    if (tolCheck.ok) payload.tolerances = tolCheck.map;
    return Object.assign(payload, overrides);
  }

  async function sendComparator(overrides, successMsg) {
    const payload = currentComparatorPayload(overrides);
    const data = await mutate('/comparator', payload, successMsg);
    if (data) {
      store.tolDirty = false;
      store.nominalDirty = false;
      refreshComparatorValidation();
      refreshStatusSoon(0);
    }
    return data;
  }

  function bindComparatorControls() {
    on('compSwitch', 'change', async (ev) => {
      const on = ev.target.checked;
      const data = await sendComparator({ on }, on ? '比较器已开启' : '比较器已关闭');
      if (!data) ev.target.checked = !on;
    });
    on('compNominal', 'input', () => {
      store.nominalDirty = true;
      const value = $('compNominal').value.trim();
      const nom = Number(value);
      const ok = value !== '' && Number.isFinite(nom) && Math.abs(nom) > 0;
      $('compNominal').setAttribute('aria-invalid', ok ? 'false' : 'true');
      const err = $('compNominalErr');
      err.textContent = ok ? '' : '标称值须为非零数字';
      err.hidden = ok;
      $('applyNominal').disabled = !ok;
    });
    on('applyNominal', 'click', async () => {
      const value = $('compNominal').value.trim();
      const nominal = Number(value);
      if (value === '' || !Number.isFinite(nominal) || Math.abs(nominal) <= 0) {
        toast('标称值无效：请输入非零数值', 'error');
        $('compNominal').focus();
        return;
      }
      await sendComparator({ nominal }, '标称值已更新');
    });
    on('compUseReading', 'click', () => {
      const reading = store.reading;
      if (!reading || !reading.primary || reading.primary.overload || !Number.isFinite(reading.primary.value)) {
        toast('当前没有有效读数', 'warn');
        return;
      }
      $('compNominal').value = String(Number(reading.primary.value.toPrecision(5)));
      store.nominalDirty = true;
      $('compNominal').dispatchEvent(new Event('input'));
      toast('已填入当前主参数读数', 'info', 2000);
    });
    $$('[data-tol]').forEach((input) => {
      input.addEventListener('input', () => {
        store.tolDirty = true;
        refreshComparatorValidation();
      });
      input.addEventListener('keydown', (ev) => {
        if (ev.key === 'Enter') {
          ev.preventDefault();
          if (validateTolerances().ok) sendComparator({}, '容差已更新');
          else toast('容差无效：' + validateTolerances().firstError, 'error');
        }
      });
    });
    on('applyTolerances', 'click', async () => {
      const check = validateTolerances();
      if (!check.ok) {
        toast('容差无效：' + check.firstError, 'error');
        return;
      }
      await sendComparator({}, '容差已更新');
    });
    refreshComparatorValidation();
  }

  /* ============================ 列表扫描页 ============================ */
  function makeListInput(index, field, placeholder) {
    const input = document.createElement('input');
    input.type = 'number';
    input.step = field === 'frequency_hz' ? '1' : 'any';
    if (field === 'frequency_hz') {
      input.min = String(RANGE.freq[0]);
      input.max = String(RANGE.freq[1]);
    }
    input.placeholder = placeholder;
    input.dataset.index = String(index);
    input.dataset.field = field;
    input.setAttribute('aria-label', `第 ${index + 1} 行 ${field === 'frequency_hz' ? '频率 Hz' : field === 'low' ? '下限' : '上限'}`);
    return input;
  }

  function buildListRows() {
    const body = $('listTableBody');
    if (!body) return;
    body.textContent = '';
    for (let i = 0; i < 7; i++) {
      const tr = document.createElement('tr');
      tr.dataset.index = String(i);
      const tdIdx = el('td', 'list-index', String(i + 1).padStart(2, '0'));
      const tdFreq = document.createElement('td');
      tdFreq.appendChild(makeListInput(i, 'frequency_hz', 'Hz'));
      const tdLow = document.createElement('td');
      tdLow.appendChild(makeListInput(i, 'low', '—'));
      const tdHigh = document.createElement('td');
      tdHigh.appendChild(makeListInput(i, 'high', '—'));
      const tdState = el('td', 'row-state', '待填');
      tr.append(tdIdx, tdFreq, tdLow, tdHigh, tdState);
      body.appendChild(tr);
    }
    body.addEventListener('input', () => {
      store.listDirty = true;
      refreshListRows();
      setText('listDirtyHint', '有未提交修改');
    });
    body.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') {
        ev.preventDefault();
        submitList('列表已提交');
      }
    });
  }

  function refreshListRows() {
    const body = $('listTableBody');
    if (!body) return;
    $$('tr', body).forEach((tr, index) => {
      const freqEl = tr.querySelector('[data-field="frequency_hz"]');
      const lowEl = tr.querySelector('[data-field="low"]');
      const highEl = tr.querySelector('[data-field="high"]');
      const stateEl = tr.querySelector('.row-state');
      const freqRaw = freqEl.value.trim();
      const freq = Number(freqRaw);
      const lowRaw = lowEl.value.trim();
      const highRaw = highEl.value.trim();
      const low = lowRaw === '' ? null : Number(lowRaw);
      const high = highRaw === '' ? null : Number(highRaw);
      const disabled = freqRaw === '';
      lowEl.disabled = disabled;
      highEl.disabled = disabled;
      let state = '';
      let ok = true;
      if (disabled) {
        state = '禁用';
        freqEl.setAttribute('aria-invalid', 'false');
        lowEl.setAttribute('aria-invalid', 'false');
        highEl.setAttribute('aria-invalid', 'false');
      } else {
        if (!Number.isFinite(freq) || freq < RANGE.freq[0] || freq > RANGE.freq[1]) { state = '频率错误'; ok = false; }
        else if (lowRaw !== '' && !Number.isFinite(low)) { state = '下限错误'; ok = false; }
        else if (highRaw !== '' && !Number.isFinite(high)) { state = '上限错误'; ok = false; }
        else if (Number.isFinite(low) && Number.isFinite(high) && low > high) { state = '上下限倒置'; ok = false; }
        else state = '就绪';
        freqEl.setAttribute('aria-invalid', Number.isFinite(freq) && freq >= RANGE.freq[0] && freq <= RANGE.freq[1] ? 'false' : 'true');
        lowEl.setAttribute('aria-invalid', lowRaw !== '' && !Number.isFinite(low) ? 'true' : 'false');
        highEl.setAttribute('aria-invalid', highRaw !== '' && !Number.isFinite(high) ? 'true' : 'false');
      }
      if (stateEl) {
        stateEl.textContent = state;
        stateEl.className = 'row-state ' + (ok ? 'ok' : 'err');
      }
      tr.classList.toggle('is-disabled', disabled || !ok);
    });
    updateListMeta();
  }

  function readListDraft() {
    const draft = { ok: true, points: [], firstError: '' };
    $$('#listTableBody tr').forEach((tr, index) => {
      const freqEl = tr.querySelector('[data-field="frequency_hz"]');
      const lowEl = tr.querySelector('[data-field="low"]');
      const highEl = tr.querySelector('[data-field="high"]');
      const freqRaw = freqEl.value.trim();
      const lowRaw = lowEl.value.trim();
      const highRaw = highEl.value.trim();
      // 频率留空 = 禁用该行：不参与提交（与真机 LIST 的空行语义一致）
      if (freqRaw === '') return;
      const freq = Number(freqRaw);
      const low = lowRaw === '' ? null : Number(lowRaw);
      const high = highRaw === '' ? null : Number(highRaw);
      let msg = '';
      if (!Number.isFinite(freq) || freq < RANGE.freq[0] || freq > RANGE.freq[1]) msg = `频率须在 ${RANGE.freq[0]} – ${RANGE.freq[1]} Hz`;
      else if (lowRaw !== '' && !Number.isFinite(low)) msg = '下限非法';
      else if (highRaw !== '' && !Number.isFinite(high)) msg = '上限非法';
      else if (Number.isFinite(low) && Number.isFinite(high) && low > high) msg = '下限不能大于上限';
      if (msg) {
        draft.ok = false;
        if (!draft.firstError) draft.firstError = `第 ${index + 1} 行：${msg}`;
        return;
      }
      draft.points.push({
        index,
        frequency_hz: freq,
        low: Number.isFinite(low) ? low : null,
        high: Number.isFinite(high) ? high : null,
      });
    });
    return draft;
  }

  async function submitList(successMsg) {
    const draft = readListDraft();
    if (!draft.ok) {
      toast('列表数据无效：' + draft.firstError, 'error', 5000);
      return;
    }
    const payload = {
      enabled: !!$('listSwitch').checked,
      mode: $('listMode').value,
      points: draft.points,
    };
    const data = await mutate('/list', payload, successMsg || '列表已提交');
    if (data) {
      store.listDirty = false;
      setText('listDirtyHint', '已同步');
      refreshStatusSoon(0);
    }
  }

  function bindListControls() {
    on('listSwitch', 'change', async (ev) => {
      const next = ev.target.checked;
      const draft = readListDraft();
      if (!draft.ok) {
        ev.target.checked = !next;
        toast('列表数据无效，无法切换：' + draft.firstError, 'error');
        return;
      }
      const data = await mutate('/list', { enabled: next, mode: $('listMode').value, points: draft.points }, next ? '列表扫描已启用' : '列表扫描已停用');
      if (data) {
        store.listDirty = false;
        refreshStatusSoon(0);
      } else {
        ev.target.checked = !next;
      }
    });
    on('listMode', 'change', async () => {
      const mode = $('listMode').value;
      const draft = readListDraft();
      if (!draft.ok) {
        toast('列表数据无效，无法切换模式：' + draft.firstError, 'error');
        if (store.status) setSelectValue($('listMode'), store.status.settings.list_mode);
        return;
      }
      const data = await mutate('/list', { enabled: !!$('listSwitch').checked, mode, points: draft.points }, '列表模式已更新');
      if (data) {
        store.listDirty = false;
        refreshStatusSoon(0);
      } else if (store.status) {
        setSelectValue($('listMode'), store.status.settings.list_mode);
      }
    });
    on('submitList', 'click', () => submitList('列表已提交'));
    on('resetList', 'click', () => {
      store.listDirty = false;
      syncListUI();
      refreshListRows();
      toast('已恢复为设备当前值', 'info', 2200);
    });
  }

  /* ============================ 系统页 ============================ */
  async function runCorrection(kind) {
    const isOpen = kind === 'open';
    const confirmed = await confirmDialog({
      title: isOpen ? '开路校正' : '短路校正',
      message: isOpen
        ? '即将对仪器执行开路校正。请先移除被测件，并确保测试夹保持可靠的开路状态。'
        : '即将对仪器执行短路校正。请确保测试夹已可靠短接，且接触电阻尽可能小。',
      detail: '该校准会写入仪器内部校正数据，可能影响后续测量精度；执行期间请勿触碰测试夹。校正耗时可达数秒。',
      confirmText: isOpen ? '开始开路校正' : '开始短路校正',
    });
    if (!confirmed) {
      toast('已取消校正操作', 'info', 2000);
      return;
    }
    await withBusy(isOpen ? '正在执行开路校正…' : '正在执行短路校正…', async () => {
      try {
        const data = await backend.send('/correction', { kind });
        const message = (data && data.message) || (isOpen ? '开路校正完成' : '短路校正完成');
        store.lastCorrection = `${fmtClock(Date.now() / 1000)} ${message}`;
        setText('corrLast', '最近校正：' + store.lastCorrection);
        toast(message, 'success', 4200);
        refreshStatusSoon(0);
      } catch (err) {
        toast('校正失败：' + (err && err.message ? err.message : '未知错误'), 'error', 5200);
        setText('corrLast', '校正失败：' + (err && err.message ? err.message : '未知错误'));
      }
    });
  }

  function bindSystemControls() {
    on('beepSwitch', 'change', async (ev) => {
      const enabled = ev.target.checked;
      const data = await mutate('/beep', { on: enabled, tone: $('beepPass').value, target: 'pass' }, enabled ? '按键提示音已开启' : '按键提示音已关闭');
      if (!data) ev.target.checked = !enabled;
    });
    bindTone('pass', 'beepPass');
    bindTone('fail', 'beepFail');
    on('beepTestBtn', 'click', () => {
      mutate('/beep', {
        tone: $('beepPass').value,
        target: 'pass',
        on: $('beepSwitch').checked,
        beep_now: true,
      }, '已发送蜂鸣测试');
    });
    on('remoteSwitch', 'change', async (ev) => {
      const remote = ev.target.checked;
      const data = await mutate('/remote', { remote }, remote ? '已切换到远程模式（面板按键锁定）' : '已切换到本地模式');
      if (!data) ev.target.checked = !remote;
    });
    on('corrOpenBtn', 'click', () => runCorrection('open'));
    on('corrShortBtn', 'click', () => runCorrection('short'));
  }

  /* ============================ SCPI 控制台 ============================ */
  const SCPI_HISTORY_KEY = 'et4510.scpi.history';

  function loadScpiHistory() {
    try {
      const raw = localStorage.getItem(SCPI_HISTORY_KEY);
      const parsed = raw ? JSON.parse(raw) : [];
      return Array.isArray(parsed) ? parsed.filter((s) => typeof s === 'string').slice(0, 50) : [];
    } catch (_) {
      return [];
    }
  }

  function saveScpiHistory() {
    try {
      localStorage.setItem(SCPI_HISTORY_KEY, JSON.stringify(store.scpiHistory.slice(0, 50)));
    } catch (_) { /* 隐私模式下忽略 */ }
  }

  function appendScpiLine(kind, text) {
    const out = $('scpiOutput');
    if (!out) return;
    const line = document.createElement('div');
    line.className = 'scpi-line ' + kind;
    const prefix = el('span', 'scpi-prefix', kind === 'cmd' ? '›' : kind === 'reply' ? '←' : kind === 'error' ? '!' : '·');
    const body = el('span', 'scpi-text', text);
    line.append(prefix, body);
    out.appendChild(line);
    while (out.children.length > 300) out.removeChild(out.firstElementChild);
    out.scrollTop = out.scrollHeight;
  }

  function bindScpiConsole() {
    store.scpiHistory = loadScpiHistory();
    store.scpiHistoryIndex = -1;
    const input = $('scpiInput');
    const form = $('scpiForm');
    if (!form || !input) return;

    form.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      const command = input.value.trim();
      if (!command) {
        toast('请输入 SCPI 命令', 'warn', 2000);
        input.focus();
        return;
      }
      store.scpiHistory = [command].concat(store.scpiHistory.filter((c) => c !== command)).slice(0, 50);
      store.scpiHistoryIndex = -1;
      saveScpiHistory();
      appendScpiLine('cmd', command);
      input.value = '';
      const sendBtn = $('scpiSend');
      sendBtn.disabled = true;
      try {
        const data = await backend.send('/raw', { command });
        const reply = data && data.reply !== undefined && data.reply !== null ? String(data.reply) : '';
        if (reply === '') appendScpiLine('meta', '（无返回数据）');
        else appendScpiLine('reply', reply);
      } catch (err) {
        appendScpiLine('error', err && err.message ? err.message : '命令执行失败');
        toast(err && err.message ? err.message : '命令执行失败', 'error');
      } finally {
        sendBtn.disabled = false;
        input.focus();
      }
    });

    input.addEventListener('keydown', (ev) => {
      if (ev.key !== 'ArrowUp' && ev.key !== 'ArrowDown') return;
      if (!store.scpiHistory.length) return;
      ev.preventDefault();
      if (ev.key === 'ArrowUp') {
        store.scpiHistoryIndex = Math.min(store.scpiHistory.length - 1, store.scpiHistoryIndex + 1);
      } else {
        store.scpiHistoryIndex = Math.max(-1, store.scpiHistoryIndex - 1);
      }
      input.value = store.scpiHistoryIndex >= 0 ? store.scpiHistory[store.scpiHistoryIndex] : '';
      input.setSelectionRange(input.value.length, input.value.length);
    });

    on('scpiClear', 'click', () => {
      const out = $('scpiOutput');
      out.textContent = '';
      appendScpiLine('meta', '输出已清空');
      input.focus();
    });
  }

  /* ============================ 启动入口 ============================ */
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot, { once: true });
  } else {
    boot();
  }
})();
