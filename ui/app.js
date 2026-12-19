/* Ai-WB2 MusicBox 控制台 —— 无框架前端逻辑
 * 与 Rust 后端通过 Tauri invoke/events 通信；正常 Tauri 环境下不加载模拟桥。
 */
(() => {
  'use strict';

  const tauri = window.__TAURI__ || {};
  const invoke = tauri.core?.invoke;
  const listen = tauri.event?.listen;
  if (typeof invoke !== 'function') {
    document.body.innerHTML = '<div style="padding:40px;font-family:sans-serif">Tauri 运行时未加载，无法启动控制台。</div>';
    return;
  }

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const clamp = (n, lo, hi) => Math.min(hi, Math.max(lo, n));
  const pad2 = (n) => String(n).padStart(2, '0');
  const pad3 = (n) => String(n).padStart(3, '0');
  const clone = (value) => JSON.parse(JSON.stringify(value));
  const enc = new TextEncoder();
  const esc = (value) => String(value ?? '')
    .replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;').replaceAll("'", '&#39;');
  const icon = (name, cls = 'ico') => `<svg class="${cls}"><use href="#i-${name}"/></svg>`;

  const store = {
    get(key, fallback) {
      try {
        const raw = localStorage.getItem(`aiwb2.${key}`);
        return raw === null ? fallback : JSON.parse(raw);
      } catch { return fallback; }
    },
    set(key, value) {
      try { localStorage.setItem(`aiwb2.${key}`, JSON.stringify(value)); } catch { /* 本地存储不可用时忽略 */ }
    },
  };

  // ---------------------------------------------------------------------------
  // 常量
  // ---------------------------------------------------------------------------
  const TAB_META = {
    dashboard: ['概览', '音乐、灯光与温湿度，一块屏幕掌握。'],
    songs: ['歌曲库', '10 个 Flash 槽位，可编辑、试听、导入与覆盖上传。'],
    alarms: ['闹钟', '16 组本地定时，支持单次、每天、每周与每年。'],
    env: ['温湿度', 'FHT30-TR 实时读数、上报周期与本地历史曲线。'],
    led: ['灯效', '九种灯效，两路 40 颗 WS2812 同步呈现。'],
    logs: ['通信日志', '查看 TX / RX 原始十六进制帧，便于联调排查。'],
  };
  const MAX_NOTES = 240;
  const MAX_NAME_BYTES = 12;
  const SONG_SLOTS = 10;
  const ALARM_SLOTS = 16;
  const MAX_ENV_HISTORY = 1800;
  const ENV_PRESETS = [500, 1000, 2000, 5000, 10000, 30000, 60000];
  const WEEKDAYS = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'];
  const HEATMAP_LEDS = 40;
  // 温度热力条色标：深蓝(冷) → 青 → 绿 → 黄 → 橙 → 红(热)。
  // 湿度热力条沿用同一 0→1 热力渐变（干 → 湿）。
  const HEAT_STOPS = [
    [0.00, [10, 35, 120]],
    [0.20, [0, 170, 220]],
    [0.40, [48, 190, 90]],
    [0.60, [245, 220, 50]],
    [0.80, [255, 140, 30]],
    [1.00, [225, 35, 30]],
  ];
  const LED_MODES = [
    { id: 0, name: '熄灭', glyph: '○', desc: '所有灯珠关闭' },
    { id: 1, name: '彩虹流动', glyph: '∞', desc: '七色沿灯带流动' },
    { id: 2, name: '单色呼吸', glyph: '◐', desc: '设定颜色明暗起伏' },
    { id: 3, name: '单色常亮', glyph: '●', desc: '固定颜色与亮度' },
    { id: 4, name: '音乐律动', glyph: '♫', desc: '随音符脉冲变色' },
    { id: 5, name: '追光跑马', glyph: '➤', desc: '8 颗拖尾追逐' },
    { id: 6, name: '彩虹呼吸', glyph: '◎', desc: '整条彩虹同步呼吸' },
    { id: 7, name: '温度热力条', glyph: '℃', desc: '0–40℃ · 每℃一颗' },
    { id: 8, name: '湿度热力条', glyph: 'RH', desc: '0–100%RH · 每颗 2.5%' },
  ];

  // ---------------------------------------------------------------------------
  // 全局状态
  // ---------------------------------------------------------------------------
  const defaultAlarm = () => ({
    enabled: false, repeat: 0, year: 0, month: 0, day: 0, weekday: 0,
    hour: 0, minute: 0, second: 0, songId: 0,
  });
  const newAlarmDraft = () => ({
    enabled: true, repeat: 1, year: 0, month: 0, day: 0, weekday: 1,
    hour: 7, minute: 30, second: 0, songId: 0,
  });
  const defaultLed = () => ({ mode: 1, speed: 128, brightness: 30, r: 255, g: 180, b: 80 });
  const emptySongInfo = (slot) => ({ slot, valid: false, noteCount: 0, name: '' });

  const savedIntervalRaw = store.get('envInterval', 2000);
  const savedInterval = Number.isInteger(savedIntervalRaw) && (savedIntervalRaw === 0 || (savedIntervalRaw >= 500 && savedIntervalRaw <= 86400000))
    ? savedIntervalRaw : 2000;
  const savedHistory = store.get('envHistory', []);
  const initialHistory = Array.isArray(savedHistory)
    ? savedHistory.filter((s) => s && Number.isFinite(s.timestampMs) && typeof s.temperature === 'number' && typeof s.humidity === 'number')
      .slice(-MAX_ENV_HISTORY).map((s) => ({ timestampMs: s.timestampMs, temperature: s.temperature, humidity: s.humidity, valid: true, error: 0 }))
    : [];

  const state = {
    tab: 'dashboard',
    pendingOps: 0,
    activityLabel: '',
    // 连接
    connected: false,
    connecting: false,
    connectingQuiet: false,
    reconnectAttempts: 0,
    reconnectTimer: null,
    reconnectDueAt: 0,
    autoReconnect: store.get('autoReconnect', true) !== false,
    lastDevice: store.get('lastDevice', null),
    session: null,
    initialized: false,
    initializing: false,
    initError: null,
    // 设备时间
    deviceTime: null,
    timeSyncedAt: 0,
    driftSyncBusy: false,
    // 扫描
    scanDevices: [],
    scanning: false,
    scanCompleted: false,
    scanError: null,
    // 日志
    logs: [],
    logFilter: 'all',
    logSearch: '',
    logUnread: 0,
    logRenderScheduled: false,
    logScrollPending: false,
    // 温湿度
    env: null,
    envUpdatedAt: 0,
    envHistory: initialHistory,
    envInterval: savedInterval,
    envRange: Number(store.get('envRange', 60)),
    envHistorySaveTimer: null,
    // 歌曲
    songInfos: Array.from({ length: SONG_SLOTS }, (_, slot) => slot === 0
      ? { slot: 0, valid: true, noteCount: 31, name: 'WeWishXmas', placeholder: true }
      : emptySongInfo(slot)),
    songCache: Array.from({ length: SONG_SLOTS }, () => null),
    selectedSlot: 0,
    songDraft: null,
    songDraftSlot: null,
    songDraftDirty: false,
    songDraftSource: null,
    songLoading: false,
    uploading: false,
    uploadingSlot: null,
    songProgress: null,
    songProgressClearTimer: null,
    previewLoop: false,
    localPreview: { playing: false, generation: 0 },
    // 闹钟
    alarms: Array.from({ length: ALARM_SLOTS }, defaultAlarm),
    selectedAlarm: null,
    alarmDraft: null,
    alarmDraftDirty: false,
    alarmBusy: false,
    // 灯效
    led: defaultLed(),
    ledDraft: defaultLed(),
    ledLoaded: false,
    ledDirty: false,
    ledApplying: false,
    ledPending: false,
    ledApplyTimer: null,
    ledLastSentAt: 0,
    ledLastError: null,
    // 播放
    playStatus: null,
    playPollTimer: null,
    playPollBusy: false,
    // 备份与文件
    appInfo: null,
    autosave: null,
    backup: null,
    backupSource: '',
    backupExportPath: '',
    // 弹窗
    confirmResolver: null,
    blockActive: false,
    autosaveTimer: null,
  };

  // ---------------------------------------------------------------------------
  // 基础工具
  // ---------------------------------------------------------------------------
  function fmtHex2(n) { return pad2(clamp(Math.round(n), 0, 255).toString(16)); }
  function rgbToHex(r, g, b) { return `#${fmtHex2(r)}${fmtHex2(g)}${fmtHex2(b)}`.toUpperCase(); }
  function hexToRgb(hex) {
    const m = /^#?([0-9a-f]{6})$/i.exec(hex || '');
    if (!m) return { r: 255, g: 180, b: 80 };
    const n = parseInt(m[1], 16);
    return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
  }
  function hslToRgb(h, s, l) {
    h = ((h % 360) + 360) % 360 / 360;
    if (s === 0) { const v = Math.round(l * 255); return [v, v, v]; }
    const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    const p = 2 * l - q;
    const hue = (t) => {
      if (t < 0) t += 1;
      if (t > 1) t -= 1;
      if (t < 1 / 6) return p + (q - p) * 6 * t;
      if (t < 1 / 2) return q;
      if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
      return p;
    };
    return [Math.round(hue(h + 1 / 3) * 255), Math.round(hue(h) * 255), Math.round(hue(h - 1 / 3) * 255)];
  }
  function fmtDuration(ms) {
    const n = Number(ms);
    if (n === 0) return '关闭周期上报（仅手动读取）';
    if (n < 1000) return `${n} ms`;
    if (n % 60000 === 0) return `${n / 60000} 分钟`;
    if (n % 1000 === 0) return `${n / 1000} 秒`;
    return `${n} ms`;
  }
  function fmtDurationShort(ms) {
    if (ms === 0) return '手动';
    if (ms % 1000 === 0) return `${ms / 1000} 秒`;
    return `${ms} ms`;
  }
  function fmtClockHMS(ts, seconds = true) {
    const d = new Date(ts);
    return seconds ? `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}` : `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  }
  function fmtDateTime(ts) {
    const d = new Date(ts);
    return `${d.getMonth() + 1}/${d.getDate()} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  }
  function fmtFullDateTime(ts) {
    const d = new Date(ts);
    return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  }
  function errorText(err) {
    if (err == null) return '未知错误';
    if (typeof err === 'string') return err;
    if (err.message) return String(err.message);
    try { return JSON.stringify(err); } catch { return String(err); }
  }
  function daysInMonth(year, month) {
    if (month === 2) return ((year % 4 === 0 && year % 100 !== 0) || year % 400 === 0) ? 29 : 28;
    return [4, 6, 9, 11].includes(month) ? 30 : (month >= 1 && month <= 12 ? 31 : 0);
  }
  function fitNameBytes(value, maxBytes = MAX_NAME_BYTES) {
    let out = '';
    for (const ch of String(value ?? '')) {
      if (enc.encode(out + ch).length > maxBytes) break;
      out += ch;
    }
    return out;
  }
  function byteLength(value) { return enc.encode(String(value ?? '')).length; }
  function songInfoFor(slot) {
    return state.songInfos[slot] || emptySongInfo(slot);
  }
  function songDisplayName(slot) {
    const info = songInfoFor(slot);
    if (info.valid) return info.name || `槽 ${slot}`;
    return `槽 ${slot}（空）`;
  }
  function isBuiltinCandidate(info) {
    return !!info && info.slot === 0 && info.valid && info.noteCount === 31 && info.name === 'WeWishXmas';
  }
  function connectionUsable() { return state.connected && !state.connecting; }

  // ---------------------------------------------------------------------------
  // 调用封装、提示与阻塞流程
  // ---------------------------------------------------------------------------
  async function cmd(name, args = {}) {
    state.pendingOps += 1;
    renderActivity();
    try {
      return await invoke(name, args);
    } finally {
      state.pendingOps = Math.max(0, state.pendingOps - 1);
      renderActivity();
    }
  }

  const toastState = { lastKey: '', lastAt: 0 };
  function showToast(message, type = 'success', duration = 4200) {
    const text = String(message ?? '');
    if (!text) return;
    const now = Date.now();
    const key = `${type}:${text}`;
    if (key === toastState.lastKey && now - toastState.lastAt < 1800) return;
    toastState.lastKey = key;
    toastState.lastAt = now;
    const container = $('#toastContainer');
    const el = document.createElement('div');
    el.className = `toast ${type}`;
    const ico = type === 'error' ? 'warn' : type === 'warn' ? 'warn' : type === 'info' ? 'radio' : 'check';
    el.innerHTML = `${icon(ico)}<div class="toast-copy"></div><button class="toast-close" type="button" aria-label="关闭">${icon('x')}</button>`;
    $('.toast-copy', el).textContent = text;
    const close = () => {
      if (!el.isConnected) return;
      el.classList.add('leaving');
      setTimeout(() => el.remove(), 230);
    };
    $('.toast-close', el).addEventListener('click', close);
    container.appendChild(el);
    while (container.children.length > 5) container.firstElementChild.remove();
    setTimeout(close, duration);
  }

  function renderActivity() {
    const el = $('#activity');
    const busy = state.pendingOps > 0;
    el.classList.toggle('hidden', !busy);
    if (busy) {
      const label = state.activityLabel
        || (state.uploading ? '正在上传歌曲…' : state.initializing ? '正在初始化…' : state.connecting ? '正在连接…' : '正在与设备通信…');
      $('#activityText').textContent = label;
    }
  }

  function showBlock(title, text = '', progress = 0, progressText = '') {
    state.blockActive = true;
    $('#blockTitle').textContent = title;
    $('#blockText').textContent = text;
    $('#blockProgressFill').style.width = `${clamp(progress, 0, 1) * 100}%`;
    $('#blockProgressText').textContent = progressText;
    $('#blockOverlay').classList.remove('hidden');
  }
  function updateBlock(text, progress = null, progressText = null) {
    if (!state.blockActive) return;
    if (text !== null && text !== undefined) $('#blockText').textContent = text;
    if (progress !== null && progress !== undefined) $('#blockProgressFill').style.width = `${clamp(progress, 0, 1) * 100}%`;
    if (progressText !== null && progressText !== undefined) $('#blockProgressText').textContent = progressText;
  }
  function hideBlock() {
    state.blockActive = false;
    $('#blockOverlay').classList.add('hidden');
  }

  function askConfirm(title, body, { okText = '确认', cancelText = '取消', danger = false } = {}) {
    return new Promise((resolve) => {
      state.confirmResolver = resolve;
      $('#confirmTitle').textContent = title;
      $('#confirmBody').textContent = body;
      const ok = $('#btnConfirmOk');
      ok.textContent = okText;
      ok.classList.toggle('danger', danger);
      ok.classList.toggle('btn-primary', !danger);
      $('#btnConfirmCancel').textContent = cancelText;
      $('#confirmModal').classList.remove('hidden');
      setTimeout(() => ok.focus(), 30);
    });
  }
  function closeConfirm(result) {
    $('#confirmModal').classList.add('hidden');
    const resolve = state.confirmResolver;
    state.confirmResolver = null;
    if (resolve) resolve(result);
  }

  // ---------------------------------------------------------------------------
  // 日志
  // ---------------------------------------------------------------------------
  function pushLog(entry) {
    if (!entry || typeof entry !== 'object') return;
    if (!state.logIds) state.logIds = new Set();
    if (state.logIds.has(entry.id)) return;
    state.logIds.add(entry.id);
    state.logs.push(entry);
    while (state.logs.length > 1200) {
      const removed = state.logs.shift();
      state.logIds.delete(removed.id);
    }
  }
  function onLogEvent(entry) {
    pushLog(entry);
    if (state.tab === 'logs') {
      scheduleLogRender();
    } else {
      state.logUnread += 1;
      $('.nav-badge#navLogBadge')?.classList.remove('hidden');
      const badge = $('#navLogBadge');
      if (badge) badge.textContent = state.logUnread > 99 ? '99+' : String(state.logUnread);
      if (state.tab === 'dashboard') renderRecentLogs();
    }
  }
  function scheduleLogRender() {
    if (state.logRenderScheduled) return;
    state.logRenderScheduled = true;
    requestAnimationFrame(() => {
      state.logRenderScheduled = false;
      if (state.tab === 'logs') renderLogs();
    });
  }
  function filteredLogs() {
    const filter = state.logFilter;
    const query = state.logSearch.trim().toLowerCase();
    return state.logs.filter((entry) => {
      if (filter !== 'all' && entry.kind !== filter) return false;
      if (!query) return true;
      return `${entry.text || ''} ${entry.hex || ''} ${entry.kind || ''} ${entry.time || ''}`.toLowerCase().includes(query);
    });
  }
  function logKindLabel(kind) {
    return { tx: 'TX', rx: 'RX', info: 'INFO', warn: 'WARN', error: 'ERR', sys: 'SYS' }[kind] || String(kind || '').toUpperCase();
  }
  function renderLogs() {
    const list = $('#logList');
    const filtered = filteredLogs();
    const shown = filtered.slice(-800);
    if (!shown.length) {
      list.innerHTML = `<div class="log-empty">${icon('logs')}<span>${state.logs.length ? '没有符合筛选条件的日志' : '还没有日志。连接设备或发送命令后，原始帧会显示在这里。'}</span></div>`;
    } else {
      list.innerHTML = shown.map((entry) => `
        <div class="log-row ${esc(entry.kind)}">
          <span class="log-time">${esc(entry.time || '')}</span>
          <span class="log-kind ${esc(entry.kind)}">${esc(logKindLabel(entry.kind))}</span>
          <div class="log-content">
            <span class="log-text">${esc(entry.text || '')}</span>
            ${entry.hex ? `<code class="log-hex">${esc(entry.hex)}</code>` : ''}
          </div>
        </div>`).join('');
    }
    $('#logCount').textContent = `显示 ${shown.length} / 筛选 ${filtered.length} / 共 ${state.logs.length} 条`;
    if ($('#logAutoScroll')?.checked) {
      list.scrollTop = list.scrollHeight;
    }
  }
  function renderRecentLogs() {
    const el = $('#dashRecentLogs');
    if (!el) return;
    const recent = state.logs.slice(-5).reverse();
    if (!recent.length) {
      el.innerHTML = '<div class="mini-log-empty">连接设备后，这里会显示最近的操作与通信事件。</div>';
      return;
    }
    el.innerHTML = recent.map((entry) => `
      <div class="mini-log-row">
        <time>${esc((entry.time || '').slice(0, 8))}</time>
        <i class="log-type-dot ${esc(entry.kind)}"></i>
        <span class="mini-log-text">${esc(entry.text || entry.hex || '')}</span>
      </div>`).join('');
  }
  function updateLogUnreadBadge() {
    const badge = $('#navLogBadge');
    if (!badge) return;
    const unread = state.tab === 'logs' ? 0 : state.logUnread;
    badge.classList.toggle('hidden', unread <= 0);
    if (unread > 0) badge.textContent = unread > 99 ? '99+' : String(unread);
  }

  // ---------------------------------------------------------------------------
  // 导航
  // ---------------------------------------------------------------------------
  function switchTab(tab) {
    if (!TAB_META[tab] || tab === state.tab) {
      if (tab === state.tab && tab === 'logs') {
        state.logUnread = 0; updateLogUnreadBadge(); renderLogs();
      }
      return;
    }
    if (state.tab === 'songs') stopLocalPreview();
    state.tab = tab;
    $$('.nav-item').forEach((btn) => btn.classList.toggle('active', btn.dataset.tab === tab));
    $$('.page').forEach((page) => page.classList.toggle('active', page.dataset.page === tab));
    const [title, subtitle] = TAB_META[tab];
    $('#pageTitle').textContent = title;
    $('#pageSubtitle').textContent = subtitle;
    $('#contentScroller').scrollTop = 0;
    if (tab === 'logs') {
      state.logUnread = 0;
      renderLogs();
    } else if (tab === 'dashboard') {
      renderDashboard();
    } else if (tab === 'songs') {
      renderSongs();
    } else if (tab === 'alarms') {
      renderAlarms();
    } else if (tab === 'env') {
      renderEnv();
    } else if (tab === 'led') {
      renderLedAll();
    }
    updateLogUnreadBadge();
  }

  // ---------------------------------------------------------------------------
  // 连接指示、扫描、对时与初始化
  // ---------------------------------------------------------------------------
  function updateConnectionIndicators() {
    const connected = state.connected;
    const connecting = state.connecting;
    const reconnectMode = connecting && state.connectingQuiet && !connected;
    const session = state.session;
    const last = state.lastDevice;
    const name = session?.name || last?.name || 'Ai-WB2-MusicBox';
    const address = session?.address || last?.address || '';

    const topBtn = $('#btnConnect');
    topBtn.disabled = connecting;
    if (connected) {
      topBtn.className = 'btn secondary';
      topBtn.innerHTML = `${icon('x')}<span>断开连接</span>`;
    } else if (connecting) {
      topBtn.className = 'btn btn-primary';
      topBtn.innerHTML = `<span class="spinner small"></span><span>连接中…</span>`;
    } else {
      topBtn.className = 'btn btn-primary';
      topBtn.innerHTML = `${icon('bt')}<span>连接设备</span>`;
    }

    const dot = $('#sideDeviceDot');
    dot.className = `status-dot ${connected ? 'connected' : connecting ? 'connecting' : ''}`;
    $('#sideDeviceText').textContent = connected ? name : connecting ? (reconnectMode ? '自动重连中…' : '正在连接…') : '设备未连接';
    $('#sideDeviceSub').textContent = connected
      ? `${address} · ${state.initialized ? '已对时并同步' : state.initializing ? '正在初始化…' : '待初始化'}`
      : connecting
        ? (reconnectMode ? `第 ${state.reconnectAttempts} 次尝试 · ${address || '上次设备'}` : '正在建立 GATT 连接并订阅 Notify…')
        : (last ? `上次设备 ${last.name || name} · 点击连接重新扫描` : '打开蓝牙并扫描 Ai-WB2-MusicBox');

    const sideBtn = $('#btnSideConnect');
    sideBtn.disabled = connecting;
    sideBtn.innerHTML = connected ? `${icon('x')}<span>断开连接</span>` : connecting ? `<span class="spinner small"></span><span>连接中…</span>` : `${icon('bt')}<span>连接设备</span>`;
    sideBtn.classList.toggle('side-btn-primary', !connected && !connecting);

    const hero = $('.hero');
    hero.classList.toggle('online', connected);
    $('#heroStateText').textContent = connected
      ? (state.initialized ? '设备在线 · 已对时并同步' : state.initializing ? '设备在线 · 正在同步状态…' : '设备已连接 · 尚未初始化')
      : connecting
        ? (reconnectMode ? `自动重连中 · 第 ${state.reconnectAttempts} 次尝试` : '正在连接设备…')
        : '等待连接设备';
    $('#heroDeviceName').textContent = name;
    $('#dashConnectBtn').classList.toggle('hidden', connected || connecting);
    $('#dashInitBtn').classList.toggle('hidden', !connected);
    $('#dashInitBtn').disabled = state.initializing || connecting;
    $('#dashStopBtn').classList.toggle('hidden', !connected);
    $('#dashStopBtn').disabled = !state.playStatus?.playing;
    $('#autoReconnect').checked = state.autoReconnect;
    updateLogUnreadBadge();
    updateNavBadges();
  }

  function updateNavBadges() {
    const songBadge = $('#navSongBadge');
    const alarmBadge = $('#navAlarmBadge');
    if (songBadge) {
      songBadge.textContent = state.initialized || state.songInfos.some((s) => s.valid && !s.placeholder)
        ? String(state.songInfos.filter((s) => s.valid).length) : '—';
    }
    if (alarmBadge) {
      alarmBadge.textContent = state.initialized
        ? String(state.alarms.filter((a) => a.enabled).length) : '—';
    }
  }

  function openScanModal() {
    if (state.connected) { manualDisconnect(); return; }
    $('#scanModal').classList.remove('hidden');
    state.scanCompleted = false;
    state.scanError = null;
    state.scanDevices = [];
    runScan();
  }
  function closeScanModal() {
    if (state.connecting) return;
    $('#scanModal').classList.add('hidden');
  }
  async function runScan() {
    if (state.scanning || state.connecting) return;
    state.scanning = true;
    state.scanCompleted = false;
    state.scanError = null;
    state.scanDevices = [];
    renderScanModal();
    try {
      const devices = await cmd('scan_devices');
      state.scanDevices = Array.isArray(devices) ? devices : [];
    } catch (err) {
      state.scanError = errorText(err);
      state.scanDevices = [];
      showToast(`扫描失败：${state.scanError}`, 'error', 7000);
    } finally {
      state.scanning = false;
      state.scanCompleted = true;
      renderScanModal();
    }
  }
  function signalClass(rssi) {
    if (!Number.isFinite(rssi)) return 's0';
    if (rssi >= -60) return 's4';
    if (rssi >= -72) return 's3';
    if (rssi >= -84) return 's2';
    return 's1';
  }
  function renderScanModal() {
    $('#btnScanAgain').disabled = state.scanning || state.connecting;
    $('#btnCloseScan').disabled = state.connecting;
    const status = $('#scanStatus');
    const list = $('#scanList');
    const empty = $('#scanEmpty');
    if (state.scanning) {
      status.textContent = '正在扫描附近设备…';
      list.innerHTML = '';
      list.classList.add('hidden');
      empty.classList.remove('hidden', 'no-result');
      empty.innerHTML = '<div class="spinner"></div><span>正在监听 BLE 广播，请稍候…</span>';
      $('#scanHint').textContent = '广播名 Ai-WB2-MusicBox · 服务 UUID 6e400001…';
      return;
    }
    if (state.connecting) {
      status.textContent = '正在连接设备…';
      list.classList.remove('hidden');
      empty.classList.add('hidden');
      $('#btnScanAgain').textContent = '连接中…';
      $('#scanHint').textContent = '正在建立 GATT 连接、发现特征并订阅 Notify…';
      $$('[data-scan-connect]').forEach((btn) => {
        btn.disabled = true;
        btn.textContent = btn.dataset.scanConnect === state._connectingAddress ? '连接中…' : '等待';
      });
      return;
    }
    $('#btnScanAgain').innerHTML = `${icon('refresh')}重新扫描`;
    list.classList.toggle('hidden', !state.scanDevices.length);
    empty.classList.toggle('hidden', state.scanDevices.length > 0);
    if (state.scanError) {
      status.textContent = '扫描失败，请检查蓝牙状态';
      empty.classList.remove('hidden', 'no-result');
      empty.innerHTML = `${icon('warn')}<strong>无法开始扫描</strong><span>${esc(state.scanError)}</span>`;
      $('#scanHint').textContent = '请确认 Windows 蓝牙已打开，且适配器支持 BLE 4.0 及以上。';
      return;
    }
    if (!state.scanDevices.length) {
      status.textContent = '扫描完成，没有发现目标设备';
      empty.classList.remove('hidden', 'no-result');
      empty.innerHTML = `${icon('radio')}<strong>没有发现 Ai-WB2-MusicBox</strong><span>请确认设备已上电并正在广播，且没有被手机或其他电脑占用；<br>然后点击“重新扫描”。</span>`;
      $('#scanHint').textContent = '广播名 Ai-WB2-MusicBox · 扫描约 4 秒';
      return;
    }
    status.textContent = `发现 ${state.scanDevices.length} 台 Ai-WB2-MusicBox`;
    list.innerHTML = state.scanDevices.map((device) => {
      const rssi = Number.isFinite(device.rssi) ? device.rssi : null;
      const cls = signalClass(rssi);
      return `
        <div class="scan-device">
          <div class="scan-device-icon">${icon('bt')}</div>
          <div class="scan-device-copy"><strong>${esc(device.name || 'Ai-WB2-MusicBox')}</strong><span>${esc(device.address)}</span></div>
          <span class="signal ${cls}"><i></i><i></i><i></i><i></i></span>
          <span class="scan-rssi">${rssi === null ? '—' : `${rssi} dBm`}</span>
          <button class="btn small btn-primary" type="button" data-scan-connect="${esc(device.address)}">连接</button>
        </div>`;
    }).join('');
    $('#scanHint').textContent = '广播名 Ai-WB2-MusicBox · 选择设备后等待 Notify 订阅与初始化';
  }

  async function connectFromModal(address) {
    if (state.scanning || state.connecting) return;
    clearReconnectTimer();
    state.connecting = true;
    state.connectingQuiet = false;
    state._connectingAddress = address;
    updateConnectionIndicators();
    renderScanModal();
    try {
      const session = await cmd('connect_device', { address });
      state.connecting = false;
      state._connectingAddress = null;
      $('#scanModal').classList.add('hidden');
      await onConnected(session, false);
    } catch (err) {
      state.connecting = false;
      state._connectingAddress = null;
      showToast(`连接失败：${errorText(err)}`, 'error', 8000);
      updateConnectionIndicators();
      renderScanModal();
    }
  }

  async function onConnected(session, isReconnect) {
    state.connected = true;
    state.connecting = false;
    state.connectingQuiet = false;
    state.session = session;
    state.lastDevice = { address: session.address, name: session.name };
    store.set('lastDevice', state.lastDevice);
    state.reconnectAttempts = 0;
    clearReconnectTimer();
    stopPlaybackPolling();
    state.playStatus = null;
    state.songCache = Array.from({ length: SONG_SLOTS }, () => null);
    if (state.songDraftDirty) {
      // 保留尚未上传的草稿；仅提示用户它尚不在设备上。
    } else {
      state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null;
      state.songProgress = null;
    }
    state.initialized = false;
    state.initError = null;
    renderAll();
    if (isReconnect) showToast('已自动重连设备，正在同步时间与配置…', 'info');
    await initializeDevice();
  }

  function clearReconnectTimer() {
    if (state.reconnectTimer) { clearTimeout(state.reconnectTimer); state.reconnectTimer = null; }
    state.reconnectDueAt = 0;
  }
  function scheduleReconnect() {
    if (!state.autoReconnect || !state.lastDevice || state.connected || state.connecting || state.reconnectTimer) return;
    const delay = 3000;
    state.reconnectDueAt = Date.now() + delay;
    state.reconnectTimer = setTimeout(reconnectNow, delay);
  }
  async function reconnectNow() {
    state.reconnectTimer = null;
    state.reconnectDueAt = 0;
    if (!state.autoReconnect || state.connected || state.connecting || !state.lastDevice) {
      updateConnectionIndicators();
      return;
    }
    state.connecting = true;
    state.connectingQuiet = true;
    state.reconnectAttempts += 1;
    updateConnectionIndicators();
    try {
      const session = await cmd('connect_device', { address: state.lastDevice.address });
      state.connecting = false;
      state.connectingQuiet = false;
      await onConnected(session, true);
    } catch {
      state.connecting = false;
      state.connectingQuiet = false;
      updateConnectionIndicators();
      scheduleReconnect();
    }
  }

  async function handleBackendDisconnected(payload = {}) {
    stopPlaybackPolling();
    stopLocalPreview();
    if (payload.manual) {
      clearReconnectTimer();
      state.connected = false;
      state.connecting = false;
      state.session = null;
      state.initialized = false;
      state.initializing = false;
      state.playStatus = null;
      state.initError = null;
      if (state.uploading) { state.uploading = false; state.uploadingSlot = null; state.activityLabel = ''; }
      hideBlock();
      if (state.tab === 'songs') { /* 保留已下载的离线草稿与列表缓存 */ }
      renderAll();
      return;
    }
    if (!state.connected && !state.connecting && !state.session) return;
    const wasConnected = state.connected;
    state.connected = false;
    state.connecting = false;
    state.connectingQuiet = false;
    state.session = null;
    state.initialized = false;
    state.initializing = false;
    state.playStatus = null;
    state.initError = null;
    if (state.uploading) { state.uploading = false; state.uploadingSlot = null; state.activityLabel = ''; }
    hideBlock();
    renderAll();
    if (wasConnected) showToast('BLE 连接已断开。闹钟与灯效仍在本机运行，正在尝试自动重连…', 'warn', 6500);
    scheduleReconnect();
  }

  async function manualDisconnect() {
    clearReconnectTimer();
    state.activityLabel = '正在断开连接…';
    try {
      await cmd('disconnect_device');
    } catch (err) {
      showToast(`断开连接时出错：${errorText(err)}`, 'error');
    } finally {
      state.activityLabel = '';
      state.connected = false;
      state.connecting = false;
      state.connectingQuiet = false;
      state.session = null;
      state.initialized = false;
      state.initializing = false;
      state.playStatus = null;
      stopPlaybackPolling();
      stopLocalPreview();
      hideBlock();
      renderAll();
    }
  }

  function onTopConnectClick() {
    if (state.connected) manualDisconnect();
    else if (!state.connecting) openScanModal();
  }

  async function initializeDevice() {
    if (state.initializing || !state.connected) return;
    state.initializing = true;
    state.initError = null;
    $('#initBanner').classList.add('hidden');
    showBlock('正在初始化设备', '正在同步本机时间并对时…', 0.03, '步骤 1 / 8 · SET_TIME / GET_TIME');
    updateConnectionIndicators();
    state.activityLabel = '正在初始化设备…';
    renderActivity();
    try {
      updateBlock('正在同步本机时间并对时…', 0.06, '步骤 1 / 8 · SET_TIME / GET_TIME');
      const time = await cmd('sync_time');
      applyDeviceTime(time);

      updateBlock('正在读取灯效设置…', 0.17, '步骤 2 / 8 · GET_LED');
      const led = await cmd('get_led');
      applyLedFromDevice(led);

      updateBlock('正在读取 FHT30-TR 温湿度…', 0.28, '步骤 3 / 8 · GET_ENV');
      const env = await cmd('get_env');
      ingestEnv(env);

      for (let i = 0; i < ALARM_SLOTS; i += 1) {
        updateBlock(`正在读取闹钟 ${i + 1} / ${ALARM_SLOTS}…`, 0.32 + 0.25 * ((i + 1) / ALARM_SLOTS), `步骤 4 / 8 · GET_ALARM ${i} / ${ALARM_SLOTS}`);
        state.alarms[i] = normalizeAlarm(await cmd('get_alarm', { index: i }));
      }

      for (let slot = 0; slot < SONG_SLOTS; slot += 1) {
        updateBlock(`正在读取歌曲槽 ${slot + 1} / ${SONG_SLOTS}…`, 0.58 + 0.22 * ((slot + 1) / SONG_SLOTS), `步骤 5 / 8 · GET_SONG_INFO ${slot} / ${SONG_SLOTS}`);
        const info = await cmd('get_song_info', { slot });
        state.songInfos[slot] = normalizeSongInfo(info);
      }

      updateBlock('正在查询设备播放状态…', 0.84, '步骤 6 / 8 · GET_PLAY_STATUS');
      applyPlayStatus(await cmd('get_play_status'));

      updateBlock('正在下发温湿度上报周期…', 0.92, '步骤 7 / 8 · SET_ENV_INTERVAL');
      await cmd('set_env_interval', { intervalMs: state.envInterval });
      state.ledLoaded = true;
      state.ledDirty = false;

      updateBlock('设备状态已同步', 1, '步骤 8 / 8 · 初始化完成');
      state.initialized = true;
      state.initError = null;
      state.songProgress = null;
      if (state.selectedAlarm !== null && !state.alarmDraftDirty) {
        state.alarmDraft = alarmDraftFromState(state.selectedAlarm);
      }
      if (state.selectedSlot !== null && state.songCache[state.selectedSlot] && !state.songDraftDirty) {
        state.songDraft = clone(state.songCache[state.selectedSlot]);
        state.songDraftSlot = state.selectedSlot;
        state.songDraftSource = 'device';
      }
      hideBlock();
      state.initializing = false;
      state.activityLabel = '';
      renderAll();
      await syncSongSelectionAfterInit();
      renderAll();
      if (state.playStatus?.playing) schedulePlaybackPolling(1300);
      scheduleAutosave(900);
      showToast('设备已初始化：对时完成，配置与歌曲列表已同步', 'success');
    } catch (err) {
      const message = errorText(err);
      state.initError = message;
      state.initializing = false;
      state.initialized = false;
      state.songLoading = false;
      state.uploading = false;
      state.uploadingSlot = null;
      state.activityLabel = '';
      hideBlock();
      $('#initBanner').classList.remove('hidden');
      $('#initBanner').classList.add('error');
      $('#initBannerTitle').textContent = '设备初始化未完成';
      $('#initBannerText').textContent = `${message} · 请检查设备后重试`;
      renderAll();
      $('#initBanner').classList.remove('hidden');
      $('#initBanner').classList.add('error');
      showToast(`初始化失败：${message}`, 'error', 8000);
    }
  }

  function applyDeviceTime(time) {
    state.deviceTime = time;
    state.timeSyncedAt = Date.now();
    updateClockDoms();
    renderDeviceSummary();
  }
  function projectedDeviceDate() {
    const dt = state.deviceTime;
    if (!dt || !dt.valid || !state.timeSyncedAt) return null;
    const elapsed = Math.floor((Date.now() - state.timeSyncedAt) / 1000);
    const date = new Date(dt.year, dt.month - 1, dt.day, dt.hour, dt.minute, dt.second + elapsed);
    if (Number.isNaN(date.getTime())) return null;
    return date;
  }
  function updateClockDoms() {
    const now = new Date();
    const heroClock = $('#heroClockNow');
    if (heroClock) heroClock.textContent = `${pad2(now.getHours())}:${pad2(now.getMinutes())}`;
    const date = projectedDeviceDate();
    const clock = $('#dashClock');
    const meta = $('#dashClockMeta');
    if (!clock) return;
    if (date && state.connected) {
      clock.textContent = `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
      meta.textContent = `${date.getFullYear()}年${date.getMonth() + 1}月${date.getDate()}日 ${WEEKDAYS[date.getDay()]} · 已对时`;
    } else if (date) {
      clock.textContent = `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
      meta.textContent = `离线 · 上次对时 ${fmtClockHMS(state.timeSyncedAt)}`;
    } else {
      clock.textContent = '--:--:--';
      meta.textContent = '未对时 · 连接后自动同步本机时间';
    }
  }
  async function syncDeviceTime({ silent = false } = {}) {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return null; }
    try {
      const time = await cmd('sync_time');
      applyDeviceTime(time);
      if (!silent) showToast('设备时钟已与本机本地时间同步，并已核对 valid=1', 'success');
      return time;
    } catch (err) {
      showToast(`对时失败：${errorText(err)}`, 'error', 7000);
      return null;
    }
  }
  async function tickClock() {
    updateClockDoms();
    updateEnvFreshness();
    // 长期运行：距上次对时超过 10 分钟且有连接时，静默重发一次 SET_TIME。
    if (state.connected && state.initialized && state.timeSyncedAt
      && Date.now() - state.timeSyncedAt > 10 * 60 * 1000 && !state.driftSyncBusy) {
      state.driftSyncBusy = true;
      try {
        const t = await cmd('sync_time');
        applyDeviceTime(t);
      } catch { /* 错误已由后端日志记录并提示 */ }
      finally { state.driftSyncBusy = false; }
    }
  }

  // ---------------------------------------------------------------------------
  // 播放状态
  // ---------------------------------------------------------------------------
  function stopPlaybackPolling() {
    if (state.playPollTimer) { clearTimeout(state.playPollTimer); state.playPollTimer = null; }
  }
  function schedulePlaybackPolling(delay = 1300) {
    stopPlaybackPolling();
    if (!state.connected) return;
    state.playPollTimer = setTimeout(async () => {
      state.playPollTimer = null;
      if (!state.connected || state.playPollBusy) return;
      state.playPollBusy = true;
      try {
        const status = await cmd('get_play_status');
        applyPlayStatus(status);
        if (status.playing) schedulePlaybackPolling(1400);
      } catch {
        // 掉线由 disconnected 事件处理；短暂失败时指数式退避一轮。
        if (state.connected && state.playStatus?.playing) schedulePlaybackPolling(3200);
      } finally {
        state.playPollBusy = false;
      }
    }, delay);
  }
  async function refreshPlayback({ silent = true } = {}) {
    if (!state.connected) return null;
    try {
      const status = await cmd('get_play_status');
      applyPlayStatus(status);
      if (status.playing) schedulePlaybackPolling(1300);
      else stopPlaybackPolling();
      return status;
    } catch (err) {
      if (!silent) showToast(`查询播放状态失败：${errorText(err)}`, 'error');
      return null;
    }
  }
  function applyPlayStatus(status) {
    state.playStatus = status ? { ...status } : null;
    renderPlaybackDoms();
    renderDeviceSummary();
    updateConnectionIndicators();
  }
  function renderPlaybackDoms() {
    const ps = state.playStatus;
    const playing = !!ps?.playing;
    const slot = ps?.slot ?? 0;
    const songName = playing ? (songInfoFor(slot).valid ? songInfoFor(slot).name : `槽 ${slot}`) : '';
    const total = ps?.totalNotes || 0;
    const current = ps?.currentIndex ?? 0;
    const step = Math.min(total, current + 1);
    const progress = total > 0 ? clamp(step / total, 0, 1) * 100 : 0;

    if (playing) {
      $('#dashPlaying').textContent = songName || `槽 ${slot}`;
      $('#dashPlayingMeta').textContent = `槽 ${slot} · ${ps.loopEnabled ? '循环' : '单次'} · ${ps.currentFreqHz > 0 ? `${ps.currentFreqHz} Hz` : '休止'}`;
      $('#dashNowPlayTitle').textContent = songName || `槽 ${slot}`;
      $('#dashNowPlayMeta').textContent = `槽 ${slot} · ${ps.loopEnabled ? '循环播放' : '播放一次'} · ${ps.currentFreqHz > 0 ? `${ps.currentFreqHz} Hz` : '休止'}`;
      $('#dashPlayStatePill').textContent = '播放中';
      $('#dashPlayStatePill').className = 'status-pill success';
      $('#dashPlayProgress').style.width = `${progress}%`;
      $('#dashPlayProgressText').textContent = `${step} / ${total} 步`;
      $('#dashNowArt').classList.add('playing');
      const btn = $('#dashPlayPauseBtn');
      btn.disabled = false;
      btn.title = '停止播放';
      btn.innerHTML = icon('stop');
    } else {
      $('#dashPlaying').textContent = '静默';
      $('#dashPlayingMeta').textContent = state.connected ? '播放已停止或尚未开始' : '上电默认播放 slot 0 一次';
      $('#dashNowPlayTitle').textContent = '尚未播放歌曲';
      $('#dashNowPlayMeta').textContent = state.connected ? '点击歌曲库中的“设备播放”开始试听' : '连接后显示设备播放状态';
      $('#dashPlayStatePill').textContent = '待机';
      $('#dashPlayStatePill').className = 'status-pill neutral';
      $('#dashPlayProgress').style.width = '0%';
      $('#dashPlayProgressText').textContent = '0 / 0 步';
      $('#dashNowArt').classList.remove('playing');
      const btn = $('#dashPlayPauseBtn');
      btn.disabled = true;
      btn.title = '当前没有播放';
      btn.innerHTML = icon('stop');
    }
  }
  async function stopDevicePlayback({ silent = false } = {}) {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return false; }
    try {
      await cmd('stop_music');
      applyPlayStatus({ playing: false, slot: null, loopEnabled: false, currentIndex: 0, totalNotes: 0, currentFreqHz: 0 });
      stopPlaybackPolling();
      if (!silent) showToast('已停止播放，蜂鸣器静音', 'success');
      return true;
    } catch (err) {
      showToast(`停止播放失败：${errorText(err)}`, 'error', 7000);
      return false;
    }
  }

  // ---------------------------------------------------------------------------
  // 图表绘制（纯 SVG，无外部依赖）
  // ---------------------------------------------------------------------------
  function niceDomain(values) {
    let min = Math.min(...values);
    let max = Math.max(...values);
    if (!Number.isFinite(min) || !Number.isFinite(max)) return { min: 0, max: 1 };
    if (max - min < 0.01) { const pad = Math.max(0.5, Math.abs(max) * 0.03); min -= pad; max += pad; }
    const span = max - min;
    min -= span * 0.14;
    max += span * 0.14;
    return { min, max };
  }
  function chartPath(points) {
    return points.map((p, i) => `${i === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ');
  }
  function renderLineChart(container, history, { large = false, maxPoints = 60, emptyText = '还没有温湿度数据' } = {}) {
    if (!container) return;
    const data = (maxPoints > 0 ? history.slice(-maxPoints) : history).filter((s) => s && s.valid !== false);
    container.onpointermove = null;
    container.onpointerleave = null;
    if (!data.length) {
      container.innerHTML = `<div class="chart-empty">${icon('temp')}<span>${esc(emptyText)}</span></div>`;
      return;
    }
    const W = 820, H = large ? 270 : 180;
    const pad = large ? { l: 45, r: 48, t: 16, b: 30 } : { l: 38, r: 40, t: 12, b: 23 };
    const plotW = W - pad.l - pad.r;
    const plotH = H - pad.t - pad.b;
    const temps = data.map((s) => s.temperature / 100);
    const hums = data.map((s) => s.humidity / 100);
    const tDomain = niceDomain(temps);
    const hDomain = niceDomain(hums);
    const xAt = (i) => data.length === 1 ? pad.l + plotW / 2 : pad.l + (i / (data.length - 1)) * plotW;
    const yT = (v) => pad.t + (1 - (v - tDomain.min) / (tDomain.max - tDomain.min)) * plotH;
    const yH = (v) => pad.t + (1 - (v - hDomain.min) / (hDomain.max - hDomain.min)) * plotH;
    const tPts = temps.map((v, i) => ({ x: xAt(i), y: yT(v) }));
    const hPts = hums.map((v, i) => ({ x: xAt(i), y: yH(v) }));
    const tPath = chartPath(tPts);
    const hPath = chartPath(hPts);
    const areaPath = `${tPath} L${tPts[tPts.length - 1].x.toFixed(1)},${(pad.t + plotH).toFixed(1)} L${tPts[0].x.toFixed(1)},${(pad.t + plotH).toFixed(1)} Z`;
    const ticks = large ? 4 : 3;
    const gradId = `grad-temp-${container.id || 'chart'}`;
    const gradHumId = `grad-hum-${container.id || 'chart'}`;
    let grid = '';
    const leftLabels = [], rightLabels = [];
    for (let i = 0; i < ticks; i += 1) {
      const frac = i / (ticks - 1);
      const y = pad.t + frac * plotH;
      const tv = tDomain.max - frac * (tDomain.max - tDomain.min);
      const hv = hDomain.max - frac * (hDomain.max - hDomain.min);
      grid += `<line x1="${pad.l}" y1="${y.toFixed(1)}" x2="${W - pad.r}" y2="${y.toFixed(1)}" stroke="#e9e4da" stroke-width="1" stroke-dasharray="${i === ticks - 1 ? '0' : '3 5'}"/>`;
      leftLabels.push(`<text x="${pad.l - 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" font-size="9.5" fill="#b07635" font-family="Segoe UI, sans-serif">${tv.toFixed(1)}</text>`);
      rightLabels.push(`<text x="${W - pad.r + 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="start" font-size="9.5" fill="#4b89b5" font-family="Segoe UI, sans-serif">${hv.toFixed(0)}</text>`);
    }
    const xTickCount = data.length === 1 ? 1 : (large ? 4 : 3);
    let xLabels = '';
    for (let i = 0; i < xTickCount; i += 1) {
      const idx = xTickCount === 1 ? 0 : Math.round((i / (xTickCount - 1)) * (data.length - 1));
      const x = xAt(idx);
      const anchor = i === 0 ? 'start' : i === xTickCount - 1 ? 'end' : 'middle';
      xLabels += `<text x="${x.toFixed(1)}" y="${H - 8}" text-anchor="${anchor}" font-size="9.5" fill="#9aa59f" font-family="Consolas, monospace">${fmtClockHMS(data[idx].timestampMs)}</text>`;
    }
    const points = data.length <= 28
      ? `${tPts.map((p) => `<circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="${large ? 2.6 : 2.1}" fill="#fffdf8" stroke="#e79843" stroke-width="1.7"/>`).join('')}${hPts.map((p) => `<circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="${large ? 2.6 : 2.1}" fill="#fffdf8" stroke="#4b91bf" stroke-width="1.7"/>`).join('')}`
      : '';
    const svg = `
      <svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="none" role="img" aria-label="温湿度趋势图，共 ${data.length} 个样本">
        <defs>
          <linearGradient id="${gradId}" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="#eda457" stop-opacity=".22"/><stop offset="100%" stop-color="#eda457" stop-opacity="0"/>
          </linearGradient>
          <linearGradient id="${gradHumId}" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="#4b91bf" stop-opacity=".12"/><stop offset="100%" stop-color="#4b91bf" stop-opacity="0"/>
          </linearGradient>
        </defs>
        ${grid}
        <path d="${areaPath}" fill="url(#${gradId})"/>
        <path d="${tPath}" fill="none" stroke="#e79843" stroke-width="${large ? 2.3 : 2}" stroke-linejoin="round" stroke-linecap="round"/>
        <path d="${hPath}" fill="none" stroke="#4b91bf" stroke-width="${large ? 2.3 : 2}" stroke-linejoin="round" stroke-linecap="round" stroke-dasharray="${large ? '0' : '5 4'}"/>
        ${points}
        ${leftLabels.join('')}${rightLabels.join('')}${xLabels}
        <g class="chart-hover" visibility="hidden">
          <line class="hover-line" x1="0" y1="${pad.t}" x2="0" y2="${pad.t + plotH}" stroke="#9bac9f" stroke-width="1" stroke-dasharray="3 3"/>
          <circle class="hover-t" r="4" fill="#e79843" stroke="#fffdf8" stroke-width="2"/>
          <circle class="hover-h" r="4" fill="#4b91bf" stroke="#fffdf8" stroke-width="2"/>
        </g>
      </svg>
      <div class="chart-tooltip" style="position:absolute;left:0;top:0;opacity:0;pointer-events:none;z-index:3;padding:7px 9px;border-radius:9px;background:#143633;color:#f5f1e7;font-size:10px;line-height:1.55;box-shadow:0 8px 20px -8px rgba(0,0,0,.45);white-space:nowrap;transition:opacity .12s ease;"></div>`;
    container.innerHTML = svg;
    const svgEl = container.querySelector('svg');
    const hover = container.querySelector('.chart-hover');
    const tooltip = container.querySelector('.chart-tooltip');
    const line = container.querySelector('.hover-line');
    const ht = container.querySelector('.hover-t');
    const hh = container.querySelector('.hover-h');
    container.onpointermove = (event) => {
      const rect = container.getBoundingClientRect();
      const relX = (event.clientX - rect.left) / rect.width;
      const xv = relX * W;
      const idx = data.length === 1 ? 0 : clamp(Math.round(((xv - pad.l) / plotW) * (data.length - 1)), 0, data.length - 1);
      const px = xAt(idx), ty = yT(temps[idx]), hy = yH(hums[idx]);
      hover.setAttribute('visibility', 'visible');
      line.setAttribute('x1', px); line.setAttribute('x2', px);
      ht.setAttribute('cx', px); ht.setAttribute('cy', ty);
      hh.setAttribute('cx', px); hh.setAttribute('cy', hy);
      const sample = data[idx];
      tooltip.innerHTML = `<div style="color:#9ed8c9;margin-bottom:2px;">${esc(fmtDateTime(sample.timestampMs))}</div><div><span style="color:#ffc071;">●</span> 温度 ${temps[idx].toFixed(2)} ℃ &nbsp; <span style="color:#90c9ee;">●</span> 湿度 ${hums[idx].toFixed(2)} %RH</div>`;
      tooltip.style.opacity = '1';
      const ttW = tooltip.offsetWidth || 150;
      const ttH = tooltip.offsetHeight || 42;
      const pxLeft = clamp(relX * rect.width + 12, 4, Math.max(4, rect.width - ttW - 4));
      const pxTop = clamp((Math.min(ty, hy) / H) * rect.height - ttH - 8, 2, Math.max(2, rect.height - ttH - 2));
      tooltip.style.left = `${pxLeft}px`;
      tooltip.style.top = `${pxTop}px`;
    };
    container.onpointerleave = () => {
      hover.setAttribute('visibility', 'hidden');
      tooltip.style.opacity = '0';
    };
    void svgEl;
  }
  function renderDashChart() {
    renderLineChart($('#dashChart'), state.envHistory, { large: false, maxPoints: 30, emptyText: '连接设备后，温湿度曲线会在这里生长' });
    const updated = $('#dashEnvUpdated');
    if (updated) {
      updated.textContent = state.envHistory.length
        ? `历史 ${state.envHistory.length} 条${state.envUpdatedAt ? ` · 更新于 ${fmtClockHMS(state.envUpdatedAt)}` : ''}`
        : '尚无数据';
    }
  }

  // ---------------------------------------------------------------------------
  // 概览页
  // ---------------------------------------------------------------------------
  function ledModeInfo(mode) { return LED_MODES.find((m) => m.id === mode) || LED_MODES[1]; }
  function renderDashLed() {
    const cfg = state.ledLoaded ? state.led : state.ledDraft;
    const mode = ledModeInfo(cfg.mode);
    $('#dashNowLedName').textContent = mode.name;
    $('#dashNowLedDesc').textContent = ledStatusSummary(cfg);
    const swatch = $('#dashLedSwatch');
    if (cfg.mode === 0) {
      swatch.style.background = '#2b3837';
      swatch.style.opacity = '1';
    } else if (isHeatmapMode(cfg.mode)) {
      swatch.style.background = heatGradientCss();
      swatch.style.opacity = cfg.brightness === 0 ? '.3' : '1';
    } else if ((cfg.mode === 2 || cfg.mode === 3) || (cfg.mode === 5 && (cfg.r || cfg.g || cfg.b))) {
      swatch.style.background = rgbToHex(cfg.r, cfg.g, cfg.b);
      swatch.style.opacity = cfg.brightness === 0 ? '.3' : '1';
    } else {
      swatch.style.background = 'conic-gradient(#ffb95f, #ff7d79, #ad85ee, #64cfc0, #ffb95f)';
      swatch.style.opacity = cfg.brightness === 0 ? '.3' : '1';
    }
  }
  function renderDeviceSummary() {
    const el = $('#dashDeviceSummary');
    if (!el) return;
    const validSongs = state.songInfos.filter((s) => s.valid).length;
    const enabledAlarms = state.alarms.filter((a) => a.enabled).length;
    const ledCfg = state.ledLoaded ? state.led : state.ledDraft;
    const items = [
      { icon: 'music', title: state.initialized ? `${validSongs} 首有效歌曲` : '歌曲列表未同步', sub: state.initialized ? `槽 0 内置兜底 · 共 ${SONG_SLOTS} 槽` : '连接后读取 10 个槽位信息' },
      { icon: 'clock', title: state.initialized ? `${enabledAlarms} 个闹钟已启用` : '闹钟列表未同步', sub: state.initialized ? '单次 / 每天 / 每周 / 每年' : '共 16 个闹钟槽位' },
      { icon: 'light', title: state.ledLoaded ? `灯效 · ${ledModeInfo(ledCfg.mode).name}` : '灯效尚未同步', sub: state.ledLoaded ? ledStatusSummary(ledCfg) : '默认彩虹流动 · 亮度 30%' },
      { icon: 'temp', title: `温湿度周期 · ${fmtDurationShort(state.envInterval)}`, sub: `FHT30-TR · 本机时间 ${fmtClockHMS(Date.now(), false)} 更新` },
    ];
    el.innerHTML = items.map((it) => `
      <div class="summary-item">
        <span class="summary-icon">${icon(it.icon)}</span>
        <div class="summary-copy"><strong>${esc(it.title)}</strong><span>${esc(it.sub)}</span></div>
      </div>`).join('');
  }
  function renderDashboard() {
    updateClockDoms();
    updateEnvDoms();
    renderPlaybackDoms();
    renderDashLed();
    renderDeviceSummary();
    renderRecentLogs();
    renderDashChart();
    updateConnectionIndicators();
  }

  // ---------------------------------------------------------------------------
  // 歌曲库
  // ---------------------------------------------------------------------------
  function normalizeSongInfo(info) {
    const slot = Number(info?.slot ?? 0);
    return {
      slot,
      valid: !!info?.valid,
      noteCount: Number(info?.noteCount ?? 0) || 0,
      name: String(info?.name ?? ''),
      placeholder: false,
    };
  }
  function normalizeNote(note) {
    return { freqHz: Number(note?.freqHz) || 0, durationMs: Number(note?.durationMs) || 0 };
  }
  function normalizeSong(song) {
    return {
      name: String(song?.name ?? ''),
      notes: Array.isArray(song?.notes) ? song.notes.map(normalizeNote) : [],
    };
  }
  function validateDraftSong(song) {
    if (!song) return '没有正在编辑的歌曲';
    if (byteLength(song.name) > MAX_NAME_BYTES) return `歌曲名占 ${byteLength(song.name)} 字节，超过 ${MAX_NAME_BYTES} 字节上限`;
    if (song.name.includes('\0')) return '歌曲名不能包含 NUL 字符';
    if (!Array.isArray(song.notes) || song.notes.length === 0) return '歌曲至少需要 1 个音符';
    if (song.notes.length > MAX_NOTES) return `歌曲有 ${song.notes.length} 步，超过上限 ${MAX_NOTES}`;
    for (let i = 0; i < song.notes.length; i += 1) {
      const n = song.notes[i];
      if (!Number.isInteger(n.freqHz) || n.freqHz < 0 || n.freqHz > 20000) return `第 ${i + 1} 步频率无效：必须是 0–20000 的整数 Hz`;
      if (!Number.isInteger(n.durationMs) || n.durationMs < 1 || n.durationMs > 30000) return `第 ${i + 1} 步时长无效：必须是 1–30000 的整数 ms`;
    }
    return null;
  }
  function setSongEmpty({ title, desc, button = true, buttonLabel = '新建歌曲', art = 'music' }) {
    const empty = $('#songEmpty');
    empty.innerHTML = `
      <div class="empty-art ${art === 'warn' ? 'amber-art' : ''}">${icon(art === 'warn' ? 'warn' : 'music')}</div>
      <h3>${esc(title)}</h3>
      <p>${esc(desc).replaceAll('\n', '<br>')}</p>
      ${button ? `<button class="btn btn-primary" id="btnCreateSong" type="button">${icon('plus')}${esc(buttonLabel)}</button>` : ''}`;
    empty.classList.remove('hidden');
    $('#songEditor').classList.add('hidden');
  }

  function renderSongs() {
    renderSongSlots();
    renderSongEditor();
    updateNavBadges();
  }

  function renderSongSlots() {
    const list = $('#songSlots');
    if (!list) return;
    list.innerHTML = Array.from({ length: SONG_SLOTS }, (_, slot) => {
      const info = songInfoFor(slot);
      const valid = !!info.valid;
      const active = slot === state.selectedSlot;
      const builtin = isBuiltinCandidate(info) || (slot === 0 && valid && !!info.placeholder);
      const cached = !!state.songCache[slot];
      const title = valid ? (info.name || `歌曲 ${slot}`) : '空槽位';
      const sub = valid
        ? info.placeholder ? '出厂内置 · 31 步 · 连接后读取'
          : `${info.noteCount} 步 · ${Math.ceil(info.noteCount / 4)} 个数据块${cached ? ' · 已下载' : ''}`
        : '点击新建一首歌';
      return `
        <button class="slot-row ${active ? 'active' : ''} ${valid ? '' : 'empty'}" type="button" data-slot="${slot}">
          <span class="slot-index">${pad2(slot)}</span>
          <span class="slot-copy">
            <span class="slot-name">${esc(title)}</span>
            <span class="slot-sub">${esc(sub)}</span>
          </span>
          ${builtin ? '<span class="slot-tag">内置</span>' : ''}
          <span class="slot-chevron">${icon('chevron')}</span>
        </button>`;
    }).join('');
  }

  function updateSongNameMeta() {
    const input = $('#songName');
    const bytes = byteLength(input?.value || '');
    const meta = $('#songNameBytes');
    meta.textContent = `${bytes} / ${MAX_NAME_BYTES} 字节`;
    meta.classList.toggle('over', bytes > MAX_NAME_BYTES);
  }

  function updateSongMeta() {
    const d = state.songDraft;
    if (!d) return;
    const slot = state.songDraftSlot ?? state.selectedSlot;
    const sourceLabels = { device: '设备歌曲', cache: '离线缓存', new: '新草稿', import: '导入草稿' };
    const info = songInfoFor(slot);
    const dirty = state.songDraftDirty;
    $('#songEyebrow').textContent = `SLOT ${pad2(slot)}${state.songDraftSource ? ` · ${sourceLabels[state.songDraftSource] || ''}` : ''}${dirty ? ' · 未上传' : ''}`;
    const count = $('#songCountBadge');
    count.textContent = `${d.notes.length} / ${MAX_NOTES} 步`;
    count.className = `status-pill ${d.notes.length > MAX_NOTES ? 'danger' : 'soft'}`;
    const dirtyBadge = $('#songDirtyBadge');
    if (dirty) { dirtyBadge.textContent = '有未上传修改'; dirtyBadge.className = 'status-pill warn'; }
    else if (state.songDraftSource === 'cache') { dirtyBadge.textContent = '离线缓存 · 未上传'; dirtyBadge.className = 'status-pill neutral'; }
    else { dirtyBadge.textContent = '已与设备同步'; dirtyBadge.className = 'status-pill soft'; }
    const builtin = isBuiltinCandidate(info) && !dirty && state.songDraftSource === 'device';
    $('#songBuiltinBadge').classList.toggle('hidden', !builtin);

    const connected = state.connected;
    const busy = state.uploading || state.songLoading;
    const valid = !validateDraftSong(d) && !$('#songNotesBody .note-input.invalid');
    $('#btnUploadSong').disabled = !connected || busy || !valid;
    $('#btnDiscardSong').disabled = !dirty || busy;
    $('#btnReadSong').disabled = !connected || busy || state.songDraftSlot === null;
    $('#btnExportSongJson').disabled = busy || !valid;
    $('#btnExportSongCsv').disabled = busy || !valid;
    $('#btnDeleteSong').disabled = !connected || busy;
    $('#btnAddNote').disabled = busy || d.notes.length >= MAX_NOTES;
    $('#btnAddRest').disabled = busy || d.notes.length >= MAX_NOTES;
    $('#btnDevicePlay').disabled = !connected || busy || !info.valid;
    $('#btnDeviceStop').disabled = !connected;
    $('#btnLocalPreview').disabled = busy || !d.notes.length;
    const hint = $('#songFooterHint');
    if (!connected) hint.textContent = '设备未连接：当前编辑只在本机草稿中生效；连接后可上传。';
    else if (state.uploading && state.uploadingSlot === slot) hint.textContent = '正在上传，请保持设备在连接范围内；其他设备命令会自动排队等待本次上传结束。';
    else if (dirty) hint.textContent = '有未上传的修改。点击“上传到设备”将先擦除该槽再分块写入；若该槽正在播放，会自动先停止播放。';
    else hint.textContent = '内容与设备一致。修改后点击“上传到设备”，将先擦除槽位再分块写入。';
    updateLocalPreviewButton();
    updateSongProgressDom();
  }

  function updateLocalPreviewButton() {
    const btn = $('#btnLocalPreview');
    if (!btn) return;
    const playing = state.localPreview.playing;
    btn.innerHTML = playing ? `${icon('stop')}<span>停止本机</span>` : `${icon('play')}<span>本机试听</span>`;
    btn.classList.toggle('secondary', !playing);
    btn.classList.toggle('danger-soft', playing);
  }

  function renderNotesTable() {
    const body = $('#songNotesBody');
    const wrap = $('.notes-table-wrap');
    const scrollTop = wrap ? wrap.scrollTop : 0;
    const d = state.songDraft;
    if (!body || !d) return;
    if (!d.notes.length) {
      body.innerHTML = '';
      $('#songNotesEmpty')?.classList.remove('hidden');
      return;
    }
    $('#songNotesEmpty')?.classList.add('hidden');
    body.innerHTML = d.notes.map((note, i) => `
      <tr data-note-index="${i}">
        <td class="note-idx">${pad3(i + 1)}</td>
        <td>
          <input class="note-input note-freq ${note.freqHz === 0 ? 'rest' : ''}" type="number" inputmode="numeric" min="0" max="20000" step="1" value="${note.freqHz}" data-field="freq" aria-label="第 ${i + 1} 步频率（Hz）">
          ${note.freqHz === 0 ? '<span class="note-rest-tag">休止</span>' : ''}
        </td>
        <td style="text-align:center">
          <button class="row-mini-btn play" type="button" data-note-action="preview" title="本机试听这一步">${icon('play')}</button>
        </td>
        <td>
          <input class="note-input note-dur" type="number" inputmode="numeric" min="1" max="30000" step="1" value="${note.durationMs}" data-field="duration" aria-label="第 ${i + 1} 步时长（ms）">
        </td>
        <td class="col-row-actions">
          <button class="row-mini-btn" type="button" data-note-action="up" title="上移" ${i === 0 ? 'disabled' : ''}>${icon('arrow-up')}</button>
          <button class="row-mini-btn" type="button" data-note-action="down" title="下移" ${i === d.notes.length - 1 ? 'disabled' : ''}>${icon('arrow-down')}</button>
          <button class="row-mini-btn remove" type="button" data-note-action="remove" title="删除音符">${icon('trash')}</button>
        </td>
      </tr>`).join('');
    if (wrap) wrap.scrollTop = scrollTop;
  }

  function renderSongEditor() {
    const empty = $('#songEmpty');
    const editor = $('#songEditor');
    if (!empty || !editor) return;
    const d = state.songDraft;
    if (!d || state.songDraftSlot !== state.selectedSlot) {
      empty.classList.remove('hidden');
      editor.classList.add('hidden');
      return;
    }
    empty.classList.add('hidden');
    editor.classList.remove('hidden');
    const nameInput = $('#songName');
    if (document.activeElement !== nameInput) nameInput.value = d.name;
    $('#previewLoop').checked = state.previewLoop;
    updateSongNameMeta();
    renderNotesTable();
    updateSongMeta();
  }

  async function selectSongSlot(slot, { force = false } = {}) {
    if (state.songLoading || state.uploading) {
      if (state.uploading) showToast('歌曲正在上传，请等待上传结束后再切换槽位', 'warn');
      return;
    }
    if (slot === state.selectedSlot && state.songDraft && state.songDraftSlot === slot) return;
    if (state.songDraftDirty && state.songDraftSlot !== null && !force) {
      const ok = await askConfirm(
        '放弃未上传的修改？',
        `槽 ${state.selectedSlot} 的当前草稿尚未上传，切换后将丢失这些修改。`,
        { okText: '放弃并切换', danger: true },
      );
      if (!ok) return;
    }
    stopLocalPreview();
    state.selectedSlot = slot;
    state.songProgress = null;
    clearSongProgressTimer();
    state.songDraftDirty = false;
    if (state.songCache[slot]) {
      state.songDraft = clone(state.songCache[slot]);
      state.songDraftSlot = slot;
      state.songDraftSource = state.connected ? 'device' : 'cache';
      renderSongSlots();
      renderSongEditor();
      return;
    }
    state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null;
    renderSongSlots();
    const info = songInfoFor(slot);
    if (!state.connected) {
      if (slot === 0) {
        setSongEmpty({
          title: `槽 0 · 出厂内置 ${info.name || 'WeWishXmas'}`,
          desc: '槽 0 始终有效：Flash 为空时使用内置《We Wish You a Merry Christmas》，共 31 步。\n连接设备后可读取音符并编辑，或现在新建草稿。',
          button: true, buttonLabel: '在槽 0 新建草稿',
        });
      } else {
        setSongEmpty({
          title: `槽 ${slot} 尚未下载`,
          desc: '连接 Ai-WB2-MusicBox 并初始化后，可读取槽位信息与全部音符。\n也可以先新建本地草稿，或导入 MIDI / WAV / MP3 / JSON / CSV。',
          button: true, buttonLabel: '新建歌曲草稿',
        });
      }
      renderSongEditor();
      return;
    }
    if (!info.valid) {
      setSongEmpty({
        title: `槽 ${slot} 是空槽位`,
        desc: '这个 Flash 槽位里还没有有效歌曲。\n点击下方按钮新建草稿，编辑完成后上传即可保存到该槽。',
        button: true, buttonLabel: '新建歌曲草稿',
      });
      renderSongEditor();
      return;
    }
    await loadSongFromDevice(slot);
  }

  async function loadSongFromDevice(slot) {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return false; }
    if (state.songLoading || state.uploading) return false;
    stopLocalPreview();
    state.songLoading = true;
    state.songDraft = null; state.songDraftSlot = null; state.songDraftDirty = false; state.songDraftSource = null;
    showBlock('正在读取歌曲', `正在读取槽 ${slot} 的元数据…`, 0.18, `GET_SONG_INFO · slot ${slot}`);
    renderSongEditor();
    updateConnectionIndicators();
    try {
      const info = normalizeSongInfo(await cmd('get_song_info', { slot }));
      state.songInfos[slot] = info;
      if (!info.valid) throw new Error(`槽 ${slot} 当前为空（SLOT_EMPTY）`);
      updateBlock(`正在分块读取“${info.name}”的 ${info.noteCount} 个音符…`, 0.36, `SONG_READ · 0 / ${info.noteCount} 步`);
      const raw = await cmd('read_song', { slot });
      const song = normalizeSong(raw);
      const err = validateDraftSong(song);
      if (err) throw new Error(`设备返回的歌曲数据异常：${err}`);
      state.songCache[slot] = clone(song);
      if (state.selectedSlot === slot) {
        state.songDraft = clone(song);
        state.songDraftSlot = slot;
        state.songDraftSource = 'device';
        state.songDraftDirty = false;
        state.songProgress = null;
      }
      hideBlock();
      state.songLoading = false;
      renderSongSlots();
      renderSongEditor();
      updateNavBadges();
      renderDeviceSummary();
      return true;
    } catch (err) {
      hideBlock();
      state.songLoading = false;
      showToast(`读取槽 ${slot} 失败：${errorText(err)}`, 'error', 7500);
      if (state.selectedSlot === slot) {
        state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null;
        setSongEmpty({
          title: `读取槽 ${slot} 失败`,
          desc: `${errorText(err)}\n请检查设备连接后重试，或重新选择该槽。`,
          button: !!songInfoFor(slot).valid, buttonLabel: '新建歌曲草稿', art: 'warn',
        });
      }
      renderSongSlots();
      renderSongEditor();
      return false;
    }
  }

  function clearSongProgressTimer() {
    if (state.songProgressClearTimer) { clearTimeout(state.songProgressClearTimer); state.songProgressClearTimer = null; }
  }
  function clearSongProgress() {
    clearSongProgressTimer();
    state.songProgress = null;
    updateSongProgressDom();
  }
  function markSongDirty() {
    state.songDraftDirty = true;
    clearSongProgress();
    updateSongMeta();
  }
  function updateSongProgressDom() {
    const wrap = $('#songProgressWrap');
    if (!wrap) return;
    const p = state.songProgress;
    const show = !!p && p.slot === state.selectedSlot && !!state.songDraft;
    wrap.classList.toggle('hidden', !show);
    if (!show) return;
    const pct = p.total > 0 ? clamp(p.sent / p.total, 0, 1) * 100 : 0;
    $('#songProgressFill').style.width = `${pct}%`;
    $('#songProgressText').textContent = `${p.sent} / ${p.total} 步`;
    const attemptPrefix = p.attempt > 1 ? `第 ${p.attempt} 次 · ` : '';
    $('#songProgressStage').textContent = `${attemptPrefix}${p.message || p.stage || '准备上传…'}`;
  }
  function onSongProgress(payload) {
    if (!state.uploading || !payload || state.uploadingSlot !== payload.slot) return;
    state.songProgress = payload;
    updateSongProgressDom();
    if (payload.stage === 'done' || payload.stage === 'error') state.activityLabel = '';
    else state.activityLabel = `上传槽 ${payload.slot}：${payload.sent}/${payload.total} 步`;
    renderActivity();
  }

  async function createSongDraft(slot = state.selectedSlot) {
    if (state.uploading || state.songLoading) return;
    if (state.songDraftDirty) {
      const ok = await askConfirm('放弃未上传的修改？', '当前草稿会被新建的空草稿替换，尚未上传的修改将丢失。', { okText: '新建草稿', danger: true });
      if (!ok) return;
    }
    stopLocalPreview();
    state.selectedSlot = slot;
    const info = songInfoFor(slot);
    const hasExisting = (info.valid && !info.placeholder) || !!state.songCache[slot];
    if (hasExisting) {
      const ok = await askConfirm(
        `在槽 ${slot} 新建草稿？`,
        '新草稿上传后会覆盖设备中该槽的歌曲。在你点击“上传到设备”之前，设备内容不会改变。',
        { okText: '新建草稿' },
      );
      if (!ok) return;
    }
    clearSongProgressTimer();
    state.songProgress = null;
    state.songDraft = { name: `Song ${slot + 1}`, notes: [{ freqHz: 440, durationMs: 500 }] };
    state.songDraftSlot = slot;
    state.songDraftDirty = true;
    state.songDraftSource = 'new';
    renderSongSlots();
    renderSongEditor();
    showToast(`已在槽 ${slot} 新建草稿；上传前不会修改设备`, 'info', 3200);
  }

  // ---- 本机试听（Web Audio，仅用于编辑预览） ----
  const audioState = { ctx: null, generation: 0, active: new Set() };
  function ensureAudioContext() {
    if (!audioState.ctx) {
      const AudioCtor = window.AudioContext || window.webkitAudioContext;
      if (!AudioCtor) throw new Error('当前环境不支持 Web Audio 本机试听，请使用“设备播放”');
      audioState.ctx = new AudioCtor();
    }
    return audioState.ctx;
  }
  function stopActiveTones() {
    for (const osc of audioState.active) {
      try { osc.stop(); } catch { /* already stopped */ }
    }
    audioState.active.clear();
  }
  function stopLocalPreview() {
    audioState.generation += 1;
    if (state.localPreview.playing) {
      state.localPreview.playing = false;
      stopActiveTones();
    }
    updateLocalPreviewButton();
  }
  function playTone(freqHz, durationMs, generation = -2) {
    const ctx = ensureAudioContext();
    const duration = clamp(durationMs, 30, 30000) / 1000;
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = 'sine';
    osc.frequency.setValueAtTime(freqHz, ctx.currentTime);
    const now = ctx.currentTime;
    const end = now + duration;
    gain.gain.setValueAtTime(0.0001, now);
    gain.gain.exponentialRampToValueAtTime(0.14, now + 0.018);
    gain.gain.setValueAtTime(0.14, Math.max(now + 0.019, end - 0.035));
    gain.gain.exponentialRampToValueAtTime(0.0001, Math.max(now + 0.02, end));
    osc.connect(gain);
    gain.connect(ctx.destination);
    osc.start(now);
    osc.stop(end + 0.06);
    audioState.active.add(osc);
    osc.onended = () => {
      audioState.active.delete(osc);
      try { gain.disconnect(); } catch { /* ignore */ }
    };
    if (generation !== -2) void generation;
  }
  async function toggleLocalPreview() {
    if (state.localPreview.playing) { stopLocalPreview(); return; }
    const d = state.songDraft;
    const error = validateDraftSong(d);
    if (error) { showToast(error, 'warn'); return; }
    if ($('#songNotesBody .note-input.invalid')) { showToast('请先修正标红的音符输入框', 'warn'); return; }
    let ctx;
    try {
      ctx = ensureAudioContext();
      if (ctx.state === 'suspended') await ctx.resume();
    } catch (err) {
      showToast(`本机试听不可用：${errorText(err)}`, 'error');
      return;
    }
    const generation = ++audioState.generation;
    const notes = d.notes.map((n) => ({ ...n }));
    const loop = state.previewLoop;
    state.localPreview.playing = true;
    updateLocalPreviewButton();
    showToast(loop ? '本机循环试听中 · 点击“停止本机”结束' : '本机试听中 · 点击“停止本机”可随时结束', 'info', 2600);
    (async () => {
      try {
        do {
          for (const note of notes) {
            if (generation !== audioState.generation) return;
            if (note.freqHz > 0) playTone(note.freqHz, note.durationMs, generation);
            await sleep(Math.max(10, note.durationMs));
          }
        } while (loop && generation === audioState.generation);
      } catch (err) {
        if (generation === audioState.generation) showToast(`本机试听中断：${errorText(err)}`, 'error');
      } finally {
        if (generation === audioState.generation) {
          state.localPreview.playing = false;
          updateLocalPreviewButton();
        }
      }
    })();
  }
  async function previewSingleNote(index, button) {
    const d = state.songDraft;
    const note = d?.notes[index];
    if (!note) return;
    if (state.localPreview.playing) stopLocalPreview();
    if (note.freqHz === 0) { showToast('休止符（0 Hz）没有声音', 'info', 1600); return; }
    try {
      const ctx = ensureAudioContext();
      if (ctx.state === 'suspended') await ctx.resume();
      playTone(note.freqHz, Math.min(note.durationMs, 1200), -2);
      if (button) {
        button.classList.add('playing');
        setTimeout(() => button.classList.remove('playing'), Math.max(160, Math.min(note.durationMs, 1200)));
      }
    } catch (err) {
      showToast(`本机发声失败：${errorText(err)}`, 'error');
    }
  }

  // ---- 歌曲编辑事件 ----
  function handleNoteInput(target) {
    const tr = target.closest('tr[data-note-index]');
    const d = state.songDraft;
    if (!tr || !d) return;
    const index = Number(tr.dataset.noteIndex);
    const note = d.notes[index];
    if (!note) return;
    const field = target.dataset.field;
    const raw = target.value.trim();
    const num = Number(raw);
    let valid = false;
    if (raw !== '' && Number.isInteger(num)) {
      if (field === 'freq') valid = num >= 0 && num <= 20000;
      else if (field === 'duration') valid = num >= 1 && num <= 30000;
    }
    target.classList.toggle('invalid', !valid);
    if (!valid) { updateSongMeta(); return; }
    if (field === 'freq') {
      if (note.freqHz === num) return;
      stopLocalPreview();
      note.freqHz = num;
      target.classList.toggle('rest', num === 0);
      const cell = target.parentElement;
      const existingTag = cell.querySelector('.note-rest-tag');
      if (num === 0 && !existingTag) {
        const tag = document.createElement('span');
        tag.className = 'note-rest-tag'; tag.textContent = '休止';
        cell.appendChild(tag);
      } else if (num !== 0 && existingTag) existingTag.remove();
    } else {
      if (note.durationMs === num) return;
      note.durationMs = num;
    }
    markSongDirty();
  }
  function handleNoteBlur(target) {
    const tr = target.closest('tr[data-note-index]');
    const d = state.songDraft;
    if (!tr || !d) return;
    if (!target.classList.contains('invalid')) return;
    const index = Number(tr.dataset.noteIndex);
    const note = d.notes[index];
    if (!note) return;
    const field = target.dataset.field;
    target.value = field === 'freq' ? note.freqHz : note.durationMs;
    target.classList.remove('invalid');
    showToast(field === 'freq' ? '频率必须为 0–20000 的整数 Hz，已恢复原值' : '时长必须为 1–30000 的整数 ms，已恢复原值', 'warn', 3500);
    updateSongMeta();
  }
  function handleNotesClick(target) {
    const btn = target.closest('[data-note-action]');
    if (!btn || btn.disabled) return;
    const tr = btn.closest('tr[data-note-index]');
    const d = state.songDraft;
    if (!tr || !d) return;
    const index = Number(tr.dataset.noteIndex);
    const action = btn.dataset.noteAction;
    if (action === 'preview') { previewSingleNote(index, btn); return; }
    if (state.uploading) { showToast('上传过程中不能修改音符', 'warn'); return; }
    stopLocalPreview();
    if (action === 'up' && index > 0) {
      [d.notes[index - 1], d.notes[index]] = [d.notes[index], d.notes[index - 1]];
    } else if (action === 'down' && index < d.notes.length - 1) {
      [d.notes[index + 1], d.notes[index]] = [d.notes[index], d.notes[index + 1]];
    } else if (action === 'remove') {
      d.notes.splice(index, 1);
    } else return;
    markSongDirty();
    renderNotesTable();
    if (action === 'up' || action === 'down') {
      const newRow = $(`#songNotesBody tr[data-note-index="${action === 'up' ? index - 1 : index + 1}"]`);
      newRow?.scrollIntoView({ block: 'nearest' });
    }
  }
  function addNoteToDraft(rest = false) {
    const d = state.songDraft;
    if (!d) return;
    if (state.uploading) { showToast('上传过程中不能修改音符', 'warn'); return; }
    if (d.notes.length >= MAX_NOTES) { showToast(`已达到每首 ${MAX_NOTES} 步上限`, 'warn'); return; }
    stopLocalPreview();
    d.notes.push(rest ? { freqHz: 0, durationMs: 500 } : { freqHz: 440, durationMs: 250 });
    markSongDirty();
    renderNotesTable();
    const wrap = $('.notes-table-wrap');
    if (wrap) wrap.scrollTop = wrap.scrollHeight;
    const lastInput = $(`#songNotesBody tr[data-note-index="${d.notes.length - 1}"] .note-freq`);
    lastInput?.focus();
    lastInput?.select?.();
  }
  function handleSongNameInput(target) {
    const d = state.songDraft;
    if (!d) return;
    const fitted = fitNameBytes(target.value, MAX_NAME_BYTES);
    if (fitted !== target.value) target.value = fitted;
    if (d.name === fitted) { updateSongNameMeta(); return; }
    stopLocalPreview();
    d.name = fitted;
    updateSongNameMeta();
    markSongDirty();
  }

  async function readSongAgain() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    if (state.uploading || state.songLoading) return;
    const slot = state.selectedSlot;
    if (state.songDraftDirty) {
      const ok = await askConfirm('重新从设备读取？', '当前槽尚未上传的修改会被丢弃，并恢复为设备中的版本。', { okText: '重新读取', danger: true });
      if (!ok) return;
    }
    await loadSongFromDevice(slot);
  }

  async function discardSongChanges() {
    const slot = state.selectedSlot;
    if (!state.songDraftDirty) return;
    if (!state.songCache[slot]) {
      // 新草稿 / 导入草稿没有设备缓存可恢复：恢复为槽位的当前状态。
      const info = songInfoFor(slot);
      state.songDraftDirty = false;
      state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null; state.songProgress = null;
      if (info.valid && state.connected) await loadSongFromDevice(slot);
      else {
        if (!info.valid) setSongEmpty({ title: `槽 ${slot} 是空槽位`, desc: '草稿已放弃。这个槽位里还没有有效歌曲。', button: true, buttonLabel: '新建歌曲草稿' });
        else if (slot === 0) setSongEmpty({ title: '槽 0 · 出厂内置 WeWishXmas', desc: '草稿已放弃。连接设备后重新读取槽 0 的 31 步内置旋律。', button: true, buttonLabel: '在槽 0 新建草稿' });
        renderSongSlots(); renderSongEditor();
      }
      return;
    }
    stopLocalPreview();
    state.songDraft = clone(state.songCache[slot]);
    state.songDraftSlot = slot;
    state.songDraftSource = state.connected ? 'device' : 'cache';
    state.songDraftDirty = false;
    state.songProgress = null;
    renderSongEditor();
  }

  async function uploadCurrentSong() {
    if (state.uploading) { showToast('已有歌曲正在上传，请稍候', 'warn'); return; }
    if (!state.connected) { showToast('请先连接设备再上传歌曲', 'warn'); return; }
    const d = state.songDraft;
    const slot = state.selectedSlot;
    if (!d || state.songDraftSlot !== slot) return;
    if ($('#songNotesBody .note-input.invalid')) { showToast('请先修正标红的音符输入框，再上传', 'warn'); return; }
    const validationError = validateDraftSong(d);
    if (validationError) { showToast(validationError, 'error', 6000); return; }
    stopLocalPreview();
    clearSongProgressTimer();
    state.uploading = true;
    state.uploadingSlot = slot;
    const songPayload = { name: d.name, notes: d.notes.map((n) => ({ freqHz: n.freqHz, durationMs: n.durationMs })) };
    state.songProgress = { slot, sent: 0, total: songPayload.notes.length, attempt: 1, stage: 'begin', message: '准备上传…' };
    state.activityLabel = `正在上传槽 ${slot}…`;
    updateSongMeta();
    renderActivity();
    try {
      const info = normalizeSongInfo(await cmd('upload_song', { slot, song: songPayload }));
      state.songInfos[slot] = info;
      state.songCache[slot] = clone(songPayload);
      if (state.songDraftSlot === slot) {
        state.songDraft = clone(songPayload);
        state.songDraftDirty = false;
        state.songDraftSource = 'device';
      }
      const doneProgress = {
        slot, sent: songPayload.notes.length, total: songPayload.notes.length,
        attempt: state.songProgress?.attempt || 1, stage: 'done', message: '上传并校验成功',
      };
      state.songProgress = doneProgress;
      state.uploading = false;
      state.uploadingSlot = null;
      state.activityLabel = '';
      showToast(`槽 ${slot} 上传成功：“${info.name}” ${info.noteCount} 步，已读回校验`, 'success', 5200);
      renderSongSlots();
      renderSongEditor();
      updateNavBadges();
      renderDeviceSummary();
      refreshPlayback({ silent: true });
      scheduleAutosave(1000);
      state.songProgressClearTimer = setTimeout(() => {
        if (state.songProgress?.stage === 'done') {
          state.songProgress = null;
          updateSongProgressDom();
        }
      }, 5200);
    } catch (err) {
      const message = errorText(err);
      state.uploading = false;
      state.uploadingSlot = null;
      state.activityLabel = '';
      state.songProgress = { slot, sent: state.songProgress?.sent || 0, total: songPayload.notes.length, attempt: state.songProgress?.attempt || 1, stage: 'error', message: '上传失败，请查看错误提示后重试' };
      showToast(`上传槽 ${slot} 失败：${message}`, 'error', 8500);
      renderSongSlots();
      renderSongEditor();
      updateNavBadges();
    }
  }

  async function deleteCurrentSong() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    if (state.uploading || state.songLoading) return;
    const slot = state.selectedSlot;
    const info = songInfoFor(slot);
    const name = info.name || `槽 ${slot}`;
    const body = slot === 0
      ? '将发送 SONG_DELETE 擦除槽 0 的 Flash 数据。\n删除后槽 0 不会变空，而是恢复出厂内置《We Wish You a Merry Christmas》（31 步）。'
      : `将发送 SONG_DELETE 擦除槽 ${slot} 的 Flash 数据（“${name}”）。\n此操作不可撤销；如该槽正在播放，会先停止播放。`;
    const ok = await askConfirm(slot === 0 ? '删除槽 0 并恢复内置歌曲？' : `删除歌曲“${name}”？`, body, { okText: '删除歌曲', danger: true });
    if (!ok) return;
    stopLocalPreview();
    showBlock('正在删除歌曲', `正在擦除槽 ${slot} 的 Flash 数据…`, 0.25, `SONG_DELETE · slot ${slot}`);
    try {
      await cmd('delete_song', { slot });
      state.songCache[slot] = null;
      state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null; state.songDraftDirty = false;
      clearSongProgressTimer(); state.songProgress = null;
      const fresh = normalizeSongInfo(await cmd('get_song_info', { slot }));
      state.songInfos[slot] = fresh;
      hideBlock();
      if (slot === 0 && fresh.valid) {
        await loadSongFromDevice(0);
        showToast('槽 0 已恢复出厂内置歌曲 WeWishXmas（31 步）', 'success', 6000);
      } else {
        renderSongSlots();
        setSongEmpty({
          title: `槽 ${slot} 已删除`,
          desc: '该槽现在是空槽位。可新建草稿，或导入 MIDI / WAV / MP3 / JSON / CSV，再次上传到此处。',
          button: true, buttonLabel: '新建歌曲草稿',
        });
        renderSongEditor();
        showToast(`槽 ${slot} 已删除`, 'success');
      }
      updateNavBadges();
      renderDeviceSummary();
      refreshPlayback({ silent: true });
      scheduleAutosave(900);
    } catch (err) {
      hideBlock();
      showToast(`删除槽 ${slot} 失败：${errorText(err)}`, 'error', 8000);
    }
  }

  async function exportCurrentSong(asCsv) {
    const d = state.songDraft;
    const err = validateDraftSong(d);
    if (err) { showToast(err, 'warn'); return; }
    try {
      const path = await cmd('export_song', {
        slot: state.selectedSlot,
        song: { name: d.name, notes: d.notes.map((n) => ({ freqHz: n.freqHz, durationMs: n.durationMs })) },
        asCsv: !!asCsv,
      });
      showToast(`已导出 ${asCsv ? 'CSV' : 'JSON'}：${path}`, 'success', 6500);
    } catch (e) {
      showToast(`导出歌曲失败：${errorText(e)}`, 'error', 7000);
    }
  }

  const IMPORT_BINARY_EXTENSIONS = new Set(['mid', 'midi', 'wav', 'mp3', 'flac', 'ogg', 'm4a', 'aac']);
  const MAX_MUSIC_FILE_BYTES = 32 * 1024 * 1024;

  function fileExtension(name) {
    const base = String(name || '').split(/[\\/]/).pop();
    const dot = base.lastIndexOf('.');
    return dot >= 0 ? base.slice(dot + 1).toLowerCase() : '';
  }
  function readFileAsDataURL(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result || ''));
      reader.onerror = () => reject(new Error('读取本地文件失败'));
      reader.readAsDataURL(file);
    });
  }
  async function applyImportedSong(parsed, { successMessage = null } = {}) {
    const song = normalizeSong(parsed);
    const err = validateDraftSong(song);
    if (err) throw new Error(err);
    if (state.songDraftDirty) {
      const ok = await askConfirm('替换当前草稿？', '导入的歌曲会替换当前尚未上传的草稿。设备中的歌曲在你上传前不会改变。', { okText: '导入并替换' });
      if (!ok) return false;
    }
    stopLocalPreview();
    state.songDraft = song;
    state.songDraftSlot = state.selectedSlot;
    state.songDraftSource = 'import';
    state.songDraftDirty = true;
    clearSongProgressTimer();
    state.songProgress = null;
    renderSongSlots();
    renderSongEditor();
    showToast(successMessage || `已导入“${song.name}” ${song.notes.length} 步到槽 ${state.selectedSlot} 的草稿，请检查后上传`, 'success', 6200);
    return true;
  }

  async function onSongFileSelected(event) {
    const input = event.target;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    if (file.size === 0) { showToast('选择的文件是空的', 'error'); return; }
    const ext = fileExtension(file.name);
    if (IMPORT_BINARY_EXTENSIONS.has(ext)) {
      if (file.size > MAX_MUSIC_FILE_BYTES) {
        showToast(`音乐文件为 ${(file.size / 1024 / 1024).toFixed(1)} MB，超过 32 MB 上限；请先裁剪或压缩`, 'error', 6000);
        return;
      }
      const isMidi = ext === 'mid' || ext === 'midi';
      const sizeLabel = file.size < 1024 * 1024
        ? `${Math.max(1, Math.round(file.size / 1024))} KB`
        : `${(file.size / 1024 / 1024).toFixed(1)} MB`;
      showBlock(
        '正在解析音乐文件',
        `正在读取“${file.name}”…`,
        0.06,
        `${ext.toUpperCase()} · ${sizeLabel}`,
      );
      try {
        const dataUrl = await readFileAsDataURL(file);
        const comma = dataUrl.indexOf(',');
        const dataBase64 = comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl;
        if (isMidi) {
          updateBlock('正在解析 MIDI 音符并提取最高声部主旋律…', 0.34, 'MIDI → 单音旋律 → 自动适配蜂鸣器音域');
        } else {
          updateBlock('正在解码音频并整理蜂鸣器长音旋律…', 0.34, '最长分析前 240 秒；自动压缩为 ≤240 步长音，大型 MP3 可能需要数秒');
        }
        const result = await cmd('import_music_file', { fileName: file.name, dataBase64 });
        hideBlock();
        if (!result || !result.song) throw new Error('解析结果为空');
        const imported = await applyImportedSong(result.song, {
          successMessage: `${result.summary || `已从 ${result.source || '音乐文件'} 提取 ${result.stepCount || 0} 步`}。已放入槽 ${state.selectedSlot} 草稿，试听后上传。`,
        });
        if (imported && result.simplified) {
          showToast('已按蜂鸣器长音简化：尽量保留整首歌的时长，音符会比原曲慢一些；请先本机试听再上传', 'info', 7200);
        } else if (imported && result.truncated) {
          showToast('自动提取的旋律超过 240 步或已精简，请在本机试听后删改不理想的音符', 'info', 6200);
        }
      } catch (e) {
        hideBlock();
        showToast(`导入失败：${errorText(e)}`, 'error', 9000);
      }
      return;
    }

    if (file.size > 512 * 1024) {
      showToast('JSON / CSV 歌曲文件超过 512 KB；如果是音频或 MIDI，请确认扩展名正确', 'error', 6000);
      return;
    }
    try {
      const content = await file.text();
      const parsed = normalizeSong(await cmd('import_song_file', { fileName: file.name, content }));
      await applyImportedSong(parsed);
    } catch (e) {
      showToast(`导入失败：${errorText(e)}`, 'error', 7500);
    }
  }

  async function devicePlayCurrentSong() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    if (state.uploading || state.songLoading) return;
    const slot = state.selectedSlot;
    if (!songInfoFor(slot).valid) { showToast('这个槽位当前为空，请先上传歌曲', 'warn'); return; }
    if (state.songDraftDirty) showToast('设备播放的是槽内已保存的版本，不包含当前未上传的修改', 'info', 3800);
    stopLocalPreview();
    try {
      const count = await cmd('play_song', { slot, loopEnabled: !!state.previewLoop });
      showToast(`槽 ${slot} 开始${state.previewLoop ? '循环' : '单次'}播放（${count} 步）`, 'success');
      await refreshPlayback({ silent: false });
      if (state.playStatus?.playing) schedulePlaybackPolling(1300);
    } catch (e) {
      showToast(`设备播放失败：${errorText(e)}`, 'error', 7500);
      refreshPlayback({ silent: true });
    }
  }

  // ---------------------------------------------------------------------------
  // 闹钟
  // ---------------------------------------------------------------------------
  function normalizeAlarm(a) {
    return {
      enabled: !!a?.enabled,
      repeat: Number(a?.repeat) || 0,
      year: Number(a?.year) || 0,
      month: Number(a?.month) || 0,
      day: Number(a?.day) || 0,
      weekday: Number(a?.weekday) || 0,
      hour: Number(a?.hour) || 0,
      minute: Number(a?.minute) || 0,
      second: Number(a?.second) || 0,
      songId: Number(a?.songId) || 0,
    };
  }
  function isAlarmUnset(a) {
    return !!a && !a.enabled && a.repeat === 0 && a.year === 0 && a.month === 0 && a.day === 0
      && a.hour === 0 && a.minute === 0 && a.second === 0 && a.songId === 0;
  }
  function alarmDraftFromState(index) {
    const a = state.alarms[index];
    if (!a || isAlarmUnset(a)) return newAlarmDraft();
    return clone(a);
  }
  function normalizeAlarmForSave(draft) {
    const a = normalizeAlarm(draft);
    if (a.repeat === 0) {
      a.weekday = 0;
    } else if (a.repeat === 1) {
      a.year = 0; a.month = 0; a.day = 0; a.weekday = 0;
    } else if (a.repeat === 2) {
      a.year = 0; a.month = 0; a.day = 0;
    } else if (a.repeat === 3) {
      a.year = 0; a.weekday = 0;
    }
    return a;
  }
  function validateAlarmDraft(a) {
    if (!Number.isInteger(a.repeat) || a.repeat < 0 || a.repeat > 3) return '重复类型无效';
    if (!Number.isInteger(a.songId) || a.songId < 0 || a.songId > 9) return '歌曲槽必须在 0–9 之间';
    if (!Number.isInteger(a.hour) || a.hour < 0 || a.hour > 23 || !Number.isInteger(a.minute) || a.minute < 0 || a.minute > 59 || !Number.isInteger(a.second) || a.second < 0 || a.second > 59) return '响铃时刻无效';
    if (a.weekday < 0 || a.weekday > 6) return '星期必须在 0–6 之间';
    if (a.month < 0 || a.month > 12 || a.day < 0 || a.day > 31) return '日期字段无效';
    if (!a.enabled) return null;
    if (a.repeat === 0) {
      if (a.year < 2000 || a.year > 2099) return '单次闹钟的年份必须在 2000–2099 之间，请选择完整日期';
      if (a.month < 1 || a.month > 12) return '单次闹钟必须选择有效月份';
      const max = daysInMonth(a.year, a.month);
      if (a.day < 1 || a.day > max) return `${a.year} 年 ${a.month} 月只有 ${max} 天，请重新选择日期`;
    } else if (a.repeat === 3) {
      if (a.month < 1 || a.month > 12) return '每年闹钟必须选择月份';
      const max = daysInMonth(2024, a.month);
      if (a.day < 1 || a.day > max) return `${a.month} 月最多 ${max} 天（2 月按闰年允许 29 日）`;
    }
    return null;
  }
  function alarmTimeText(a) {
    return `${pad2(a.hour)}:${pad2(a.minute)}:${pad2(a.second)}`;
  }
  function alarmWhenShort(a) {
    if (a.repeat === 0) return `${a.year}-${pad2(a.month)}-${pad2(a.day)} ${alarmTimeText(a)}`;
    if (a.repeat === 1) return `每天 ${alarmTimeText(a)}`;
    if (a.repeat === 2) return `每${WEEKDAYS[a.weekday] || '周'} ${alarmTimeText(a)}`;
    return `每年 ${pad2(a.month)}-${pad2(a.day)} ${alarmTimeText(a)}`;
  }
  function alarmPreviewText(a) {
    const time = alarmTimeText(a);
    let when;
    if (a.repeat === 0) when = (a.month >= 1 && a.month <= 12 && a.day >= 1) ? `${a.year || '____'}年${a.month}月${a.day}日` : '日期未设置';
    else if (a.repeat === 1) when = '每天';
    else if (a.repeat === 2) when = `每${WEEKDAYS[a.weekday] || '周'}`;
    else when = (a.month >= 1 && a.day >= 1) ? `每年 ${a.month} 月 ${a.day} 日` : '日期未设置';
    const info = songInfoFor(a.songId);
    const name = info.valid ? (info.name || `槽 ${a.songId}`) : '空槽位';
    let text = `${a.enabled ? '' : '已停用 · '}${when} ${time} 播放槽 ${a.songId}“${name}”`;
    if (a.repeat === 0) text += ' · 仅一次';
    if (a.enabled && !info.valid) text += ' · 槽位为空，到点不会发声';
    return text;
  }
  function initAlarmSelects() {
    const month = $('#alarmMonth');
    const day = $('#alarmDay');
    const hour = $('#alarmHour');
    const minute = $('#alarmMinute');
    const second = $('#alarmSecond');
    if (!month || !day || !hour) return;
    month.innerHTML = Array.from({ length: 12 }, (_, i) => `<option value="${i + 1}">${i + 1} 月</option>`).join('');
    day.innerHTML = Array.from({ length: 31 }, (_, i) => `<option value="${i + 1}">${i + 1} 日</option>`).join('');
    hour.innerHTML = Array.from({ length: 24 }, (_, i) => `<option value="${i}">${pad2(i)}</option>`).join('');
    minute.innerHTML = Array.from({ length: 60 }, (_, i) => `<option value="${i}">${pad2(i)}</option>`).join('');
    second.innerHTML = Array.from({ length: 60 }, (_, i) => `<option value="${i}">${pad2(i)}</option>`).join('');
  }
  function alarmSongOptionsHtml(selectedId) {
    return Array.from({ length: SONG_SLOTS }, (_, slot) => {
      const info = songInfoFor(slot);
      let label;
      if (info.valid) {
        const suffix = isBuiltinCandidate(info) ? '（内置兜底）' : (state.songCache[slot] ? '' : '（未下载）');
        label = `槽 ${slot} · ${info.name || '未命名'} · ${info.noteCount} 步${suffix}`;
      } else label = `槽 ${slot} · 空槽位`;
      return `<option value="${slot}" ${slot === selectedId ? 'selected' : ''}>${esc(label)}</option>`;
    }).join('');
  }
  function ensureAlarmDraftDefaults(a) {
    if (a.repeat === 0) {
      const max = daysInMonth(a.year || 2026, a.month || 1);
      if (!(a.year >= 2000 && a.year <= 2099 && a.month >= 1 && a.month <= 12 && a.day >= 1 && a.day <= max)) {
        const tomorrow = new Date(Date.now() + 60 * 1000);
        a.year = tomorrow.getFullYear(); a.month = tomorrow.getMonth() + 1; a.day = tomorrow.getDate();
      }
    } else if (a.repeat === 3) {
      if (!(a.month >= 1 && a.month <= 12)) { a.month = 12; a.day = 25; }
      const max = daysInMonth(2024, a.month);
      if (!(a.day >= 1 && a.day <= max)) a.day = Math.min(a.day || 1, max);
    } else if (a.repeat === 2) {
      if (a.weekday < 0 || a.weekday > 6) a.weekday = 1;
    }
  }
  function updateAlarmDayOptions(selectedDay) {
    const day = $('#alarmDay');
    const month = Number($('#alarmMonth').value) || 12;
    const repeat = Number($('#alarmRepeat').value);
    const max = repeat === 3 ? daysInMonth(2024, month) : 31;
    const current = clamp(Number(selectedDay) || 1, 1, max);
    day.innerHTML = Array.from({ length: max }, (_, i) => `<option value="${i + 1}">${i + 1} 日</option>`).join('');
    day.value = String(current);
    return current;
  }
  function updateAlarmVisibilityAndPreview() {
    const a = state.alarmDraft;
    if (!a) return;
    $('#alarmOnceDateWrap').classList.toggle('hidden', a.repeat !== 0);
    $('#alarmYearlyWrap').classList.toggle('hidden', a.repeat !== 3);
    $('#alarmWeeklyWrap').classList.toggle('hidden', a.repeat !== 2);
    $('#alarmPreview').textContent = alarmPreviewText(a);
  }
  function syncAlarmControlsFromDraft() {
    const a = state.alarmDraft;
    if (!a) return;
    ensureAlarmDraftDefaults(a);
    $('#alarmEnabled').checked = !!a.enabled;
    $('#alarmRepeat').value = String(a.repeat);
    $('#alarmHour').value = String(a.hour);
    $('#alarmMinute').value = String(a.minute);
    $('#alarmSecond').value = String(a.second);
    $('#alarmSong').innerHTML = alarmSongOptionsHtml(a.songId);
    $('#alarmSong').value = String(a.songId);
    $('#alarmWeekday').value = String(a.weekday);
    $('#alarmMonth').value = String(clamp(a.month || 1, 1, 12));
    const day = updateAlarmDayOptions(a.day);
    if (a.repeat === 3) a.day = day;
    if (a.repeat === 0 && a.year >= 2000 && a.month >= 1 && a.day >= 1) {
      $('#alarmDate').value = `${String(a.year).padStart(4, '0')}-${pad2(a.month)}-${pad2(a.day)}`;
    } else if (a.repeat === 0) {
      $('#alarmDate').value = '';
    }
    updateAlarmVisibilityAndPreview();
  }
  function updateAlarmEditorMeta() {
    const idx = state.selectedAlarm;
    const dirty = state.alarmDraftDirty;
    const busy = state.alarmBusy;
    $('#alarmEyebrow').textContent = `ALARM ${pad2(idx ?? 0)} · ${dirty ? '未保存' : '与设备一致'}`;
    $('#alarmEditorTitle').textContent = `编辑闹钟 #${idx ?? 0}`;
    const badge = $('#alarmDirtyBadge');
    badge.textContent = dirty ? '有未保存修改' : '已与设备同步';
    badge.className = `status-pill ${dirty ? 'warn' : 'soft'}`;
    const disabled = !state.connected || busy;
    $('#btnSaveAlarm').disabled = disabled;
    $('#btnClearAlarm').disabled = disabled;
    $('#btnSaveAlarm').title = !state.connected ? '请先连接设备' : busy ? '正在保存…' : '保存并读回核对';
    $('#btnRefreshAlarms').disabled = busy || !state.connected;
  }
  function renderAlarmSlots() {
    const list = $('#alarmSlots');
    if (!list) return;
    list.innerHTML = Array.from({ length: ALARM_SLOTS }, (_, index) => {
      const a = state.alarms[index];
      const unset = isAlarmUnset(a);
      const active = state.selectedAlarm === index;
      const desc = unset ? '未设置' : `${alarmWhenShort(a)} → 槽 ${a.songId}${a.enabled ? '' : ' · 已停用'}`;
      const time = unset ? '点击设置' : alarmTimeText(a);
      return `
        <div class="alarm-row ${active ? 'active' : ''} ${a.enabled ? 'enabled' : ''} ${unset ? 'unset' : ''}" data-alarm-index="${index}">
          <button class="alarm-main" type="button" data-alarm-select="${index}" aria-label="编辑闹钟 ${index}">
            <span class="alarm-num">${pad2(index)}</span>
            <span class="alarm-copy"><span class="alarm-time">${esc(time)}</span><span class="alarm-desc">${esc(desc)}</span></span>
          </button>
          <label class="switch-label" title="${unset ? '该槽位尚未设置' : a.enabled ? '点击停用该闹钟' : '点击启用该闹钟'}">
            <input type="checkbox" data-alarm-toggle="${index}" ${a.enabled ? 'checked' : ''} ${state.alarmBusy ? 'disabled' : ''}>
            <span class="switch"></span>
          </label>
        </div>`;
    }).join('');
  }
  function renderAlarmEditor() {
    const empty = $('#alarmEmpty');
    const form = $('#alarmForm');
    if (!empty || !form) return;
    if (state.selectedAlarm === null || !state.alarmDraft) {
      empty.classList.remove('hidden');
      form.classList.add('hidden');
      return;
    }
    empty.classList.add('hidden');
    form.classList.remove('hidden');
    syncAlarmControlsFromDraft();
    updateAlarmEditorMeta();
  }
  function renderAlarms() {
    renderAlarmSlots();
    renderAlarmEditor();
    updateNavBadges();
  }

  async function selectAlarmSlot(index, { force = false } = {}) {
    if (state.alarmBusy) return;
    if (index === state.selectedAlarm) return;
    if (state.alarmDraftDirty && state.selectedAlarm !== null && !force) {
      const ok = await askConfirm('放弃未保存的闹钟修改？', `闹钟 #${state.selectedAlarm} 有尚未保存的修改，切换后这些修改会丢失。`, { okText: '放弃并切换', danger: true });
      if (!ok) return;
    }
    state.selectedAlarm = index;
    const a = state.alarms[index];
    if (isAlarmUnset(a)) {
      state.alarmDraft = newAlarmDraft();
      state.alarmDraftDirty = true;
    } else {
      state.alarmDraft = clone(a);
      state.alarmDraftDirty = false;
    }
    renderAlarmSlots();
    renderAlarmEditor();
  }

  function onAlarmControlChanged({ rebuildDays = false } = {}) {
    const d = state.alarmDraft;
    if (!d) return;
    d.enabled = $('#alarmEnabled').checked;
    d.repeat = Number($('#alarmRepeat').value);
    d.hour = Number($('#alarmHour').value);
    d.minute = Number($('#alarmMinute').value);
    d.second = Number($('#alarmSecond').value);
    d.songId = Number($('#alarmSong').value);
    if (d.repeat === 0) {
      const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec($('#alarmDate').value);
      if (m) { d.year = Number(m[1]); d.month = Number(m[2]); d.day = Number(m[3]); }
      else { d.year = 0; d.month = 0; d.day = 0; }
      d.weekday = 0;
    } else if (d.repeat === 1) {
      d.year = 0; d.month = 0; d.day = 0; d.weekday = 0;
    } else if (d.repeat === 2) {
      d.year = 0; d.month = 0; d.day = 0;
      d.weekday = Number($('#alarmWeekday').value);
    } else if (d.repeat === 3) {
      d.year = 0; d.weekday = 0;
      d.month = Number($('#alarmMonth').value);
      if (rebuildDays) d.day = updateAlarmDayOptions(d.day);
      else d.day = Number($('#alarmDay').value);
    }
    state.alarmDraftDirty = true;
    updateAlarmVisibilityAndPreview();
    updateAlarmEditorMeta();
  }

  function onAlarmRepeatChanged() {
    const d = state.alarmDraft;
    if (!d) return;
    d.repeat = Number($('#alarmRepeat').value);
    if (d.repeat === 0) {
      const base = new Date(Date.now() + 60 * 1000);
      d.year = base.getFullYear(); d.month = base.getMonth() + 1; d.day = base.getDate(); d.weekday = 0;
      $('#alarmDate').value = `${d.year}-${pad2(d.month)}-${pad2(d.day)}`;
    } else if (d.repeat === 1) {
      d.year = 0; d.month = 0; d.day = 0; d.weekday = 0;
    } else if (d.repeat === 2) {
      d.year = 0; d.month = 0; d.day = 0;
      d.weekday = Number($('#alarmWeekday').value);
      if (!(d.weekday >= 0 && d.weekday <= 6)) { d.weekday = 1; $('#alarmWeekday').value = '1'; }
    } else if (d.repeat === 3) {
      d.year = 0; d.weekday = 0;
      if (!(d.month >= 1 && d.month <= 12)) d.month = 12;
      if (!(d.day >= 1 && d.day <= daysInMonth(2024, d.month))) d.day = 25;
      $('#alarmMonth').value = String(d.month);
      d.day = updateAlarmDayOptions(d.day);
    }
    state.alarmDraftDirty = true;
    updateAlarmVisibilityAndPreview();
    updateAlarmEditorMeta();
  }
  function applyChristmasPreset() {
    const d = state.alarmDraft;
    if (!d) return;
    d.repeat = 3; d.month = 12; d.day = 25; d.year = 0; d.weekday = 0;
    $('#alarmRepeat').value = '3';
    $('#alarmMonth').value = '12';
    d.day = updateAlarmDayOptions(25);
    state.alarmDraftDirty = true;
    updateAlarmVisibilityAndPreview();
    updateAlarmEditorMeta();
  }

  async function newAlarmFromButton() {
    if (state.alarmBusy) return;
    if (state.alarmDraftDirty && state.selectedAlarm !== null) {
      const ok = await askConfirm('放弃未保存的闹钟修改？', `闹钟 #${state.selectedAlarm} 的修改尚未保存。`, { okText: '放弃并新建', danger: true });
      if (!ok) return;
    }
    let index = state.alarms.findIndex((a) => isAlarmUnset(a));
    if (index < 0) index = state.alarms.findIndex((a) => !a.enabled);
    if (index < 0) index = state.selectedAlarm ?? 0;
    if (!isAlarmUnset(state.alarms[index])) {
      const ok = await askConfirm(`在槽 ${index} 新建闹钟？`, '槽内已有闹钟配置。保存新闹钟时会覆盖该槽原来的设置；在点击“保存到设备”前，设备内容不变。', { okText: '在槽位新建' });
      if (!ok) return;
    }
    state.selectedAlarm = index;
    state.alarmDraft = newAlarmDraft();
    state.alarmDraftDirty = true;
    renderAlarmSlots();
    renderAlarmEditor();
  }

  async function saveAlarmDraft() {
    if (state.alarmBusy) return;
    if (!state.connected) { showToast('请先连接设备再保存闹钟', 'warn'); return; }
    const index = state.selectedAlarm;
    if (index === null || !state.alarmDraft) return;
    // 读取所有可见/隐藏控件的当前值（日期控件单独处理）。
    const d = state.alarmDraft;
    d.enabled = $('#alarmEnabled').checked;
    d.repeat = Number($('#alarmRepeat').value);
    d.hour = Number($('#alarmHour').value);
    d.minute = Number($('#alarmMinute').value);
    d.second = Number($('#alarmSecond').value);
    d.songId = Number($('#alarmSong').value);
    if (d.repeat === 0) {
      const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec($('#alarmDate').value);
      if (m) { d.year = Number(m[1]); d.month = Number(m[2]); d.day = Number(m[3]); }
      else { d.year = 0; d.month = 0; d.day = 0; }
      d.weekday = 0;
    } else if (d.repeat === 2) {
      d.weekday = Number($('#alarmWeekday').value);
    } else if (d.repeat === 3) {
      d.month = Number($('#alarmMonth').value); d.day = Number($('#alarmDay').value);
    }
    const payload = normalizeAlarmForSave(d);
    const err = validateAlarmDraft(payload);
    if (err) { showToast(`闹钟参数无效：${err}`, 'error', 6200); return; }
    state.alarmBusy = true;
    updateAlarmEditorMeta();
    renderAlarmSlots();
    try {
      await cmd('set_alarm', { index, alarm: payload });
      const saved = normalizeAlarm(await cmd('get_alarm', { index }));
      state.alarms[index] = saved;
      state.alarmDraft = clone(saved);
      state.alarmDraftDirty = false;
      state.alarmBusy = false;
      renderAlarmSlots();
      syncAlarmControlsFromDraft();
      updateAlarmEditorMeta();
      updateNavBadges();
      scheduleAutosave(900);
      showToast(`闹钟 #${index} 已保存，并已读回核对`, 'success');
    } catch (e) {
      state.alarmBusy = false;
      updateAlarmEditorMeta();
      renderAlarmSlots();
      showToast(`保存闹钟 #${index} 失败：${errorText(e)}`, 'error', 8000);
    }
  }

  async function clearSelectedAlarm() {
    if (state.alarmBusy) return;
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    const index = state.selectedAlarm;
    if (index === null) return;
    const ok = await askConfirm(`清空闹钟 #${index}？`, '将向该槽写入全 0 配置，禁用并清除时间、重复类型与歌曲选择。', { okText: '清空此槽', danger: true });
    if (!ok) return;
    state.alarmBusy = true;
    updateAlarmEditorMeta();
    try {
      await cmd('set_alarm', { index, alarm: defaultAlarm() });
      const saved = normalizeAlarm(await cmd('get_alarm', { index }));
      state.alarms[index] = saved;
      state.selectedAlarm = null;
      state.alarmDraft = null;
      state.alarmDraftDirty = false;
      state.alarmBusy = false;
      renderAlarmSlots();
      renderAlarmEditor();
      updateNavBadges();
      scheduleAutosave(900);
      showToast(`闹钟 #${index} 已清空并停用`, 'success');
    } catch (e) {
      state.alarmBusy = false;
      updateAlarmEditorMeta();
      showToast(`清空闹钟 #${index} 失败：${errorText(e)}`, 'error', 8000);
    }
  }

  async function toggleAlarmFromList(index, checkbox) {
    if (state.alarmBusy) { checkbox.checked = !!state.alarms[index]?.enabled; return; }
    const current = state.alarms[index];
    if (!current || isAlarmUnset(current)) {
      checkbox.checked = false;
      await selectAlarmSlot(index);
      showToast('该槽位尚未设置。请先选择时间与歌曲，再点击“保存到设备”启用。', 'info', 4800);
      return;
    }
    if (!state.connected) { checkbox.checked = !!current.enabled; showToast('请先连接设备', 'warn'); return; }
    const payload = normalizeAlarmForSave({ ...clone(current), enabled: !!checkbox.checked });
    const err = validateAlarmDraft(payload);
    if (err) { checkbox.checked = !!current.enabled; showToast(`无法切换启用状态：${err}`, 'error'); return; }
    state.alarmBusy = true;
    renderAlarmSlots();
    try {
      await cmd('set_alarm', { index, alarm: payload });
      const saved = normalizeAlarm(await cmd('get_alarm', { index }));
      state.alarms[index] = saved;
      if (state.selectedAlarm === index && !state.alarmDraftDirty) {
        state.alarmDraft = clone(saved);
      }
      showToast(`闹钟 #${index} 已${saved.enabled ? '启用' : '停用'}`, 'success');
      scheduleAutosave(900);
    } catch (e) {
      showToast(`切换闹钟 #${index} 状态失败：${errorText(e)}`, 'error', 8000);
    } finally {
      state.alarmBusy = false;
      renderAlarmSlots();
      if (state.selectedAlarm === index && !state.alarmDraftDirty) syncAlarmControlsFromDraft();
      updateAlarmEditorMeta();
      updateNavBadges();
    }
  }

  async function reloadAllAlarms() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    if (state.alarmBusy) return;
    if (state.alarmDraftDirty) {
      const ok = await askConfirm('放弃未保存的闹钟修改并重新读取？', '将从设备逐个读取 16 个闹钟槽，覆盖本机缓存与当前编辑内容。', { okText: '全部读取', danger: true });
      if (!ok) return;
    }
    state.alarmBusy = true;
    renderAlarmSlots();
    updateAlarmEditorMeta();
    showBlock('正在读取全部闹钟', '正在从设备读取 16 个闹钟槽…', 0.04, 'GET_ALARM 0 / 16');
    try {
      for (let i = 0; i < ALARM_SLOTS; i += 1) {
        updateBlock(`正在读取闹钟 ${i + 1} / ${ALARM_SLOTS}…`, (i + 1) / ALARM_SLOTS, `GET_ALARM ${i} / ${ALARM_SLOTS - 1}`);
        state.alarms[i] = normalizeAlarm(await cmd('get_alarm', { index: i }));
      }
      state.alarmDraftDirty = false;
      if (state.selectedAlarm !== null) state.alarmDraft = alarmDraftFromState(state.selectedAlarm);
      hideBlock();
      state.alarmBusy = false;
      renderAlarms();
      updateNavBadges();
      scheduleAutosave(900);
      showToast('已读取并更新全部 16 个闹钟槽', 'success');
    } catch (e) {
      hideBlock();
      state.alarmBusy = false;
      renderAlarmSlots();
      updateAlarmEditorMeta();
      showToast(`读取闹钟列表失败：${errorText(e)}`, 'error', 8000);
    }
  }

  // ---------------------------------------------------------------------------
  // 温湿度
  // ---------------------------------------------------------------------------
  function envErrorLabel(code) {
    return { 1: '参数或驱动异常', 2: 'I2C 写命令失败', 3: 'I2C 读取失败', 4: 'CRC 校验失败' }[code] || '未知传感器错误';
  }
  function envPresentation(reading) {
    if (!reading) return { ok: false, has: false, temp: '--', hum: '--', pill: '等待数据', pillClass: 'status-pill neutral', error: '' };
    if (reading.error !== 0) {
      return {
        ok: false, has: true, temp: '--', hum: '--', pill: `传感器错误 ${reading.error}`, pillClass: 'status-pill danger',
        error: `${envErrorLabel(reading.error)}（error=${reading.error}）。本次读数无效，温度与湿度字段已忽略。`,
      };
    }
    if (!reading.valid) {
      return { ok: false, has: true, temp: '--', hum: '--', pill: '读数无效', pillClass: 'status-pill warn', error: '本次读数为无效（valid=0），设备未提供有效测量值。' };
    }
    return {
      ok: true, has: true, temp: (reading.temperature / 100).toFixed(2), hum: (reading.humidity / 100).toFixed(2),
      pill: '实时有效', pillClass: 'status-pill success', error: '',
    };
  }
  function ingestEnv(reading, { fromEvent = false } = {}) {
    if (!reading || typeof reading !== 'object') return;
    const norm = {
      temperature: Number(reading.temperature) || 0,
      humidity: Number(reading.humidity) || 0,
      valid: !!reading.valid,
      error: Number(reading.error) || 0,
    };
    const ok = norm.valid && norm.error === 0;
    const now = Date.now();
    if (ok) {
      const last = state.envHistory[state.envHistory.length - 1];
      const duplicate = last && (now - last.timestampMs < 650)
        && last.temperature === norm.temperature && last.humidity === norm.humidity;
      if (!duplicate) {
        state.envHistory.push({ timestampMs: now, temperature: norm.temperature, humidity: norm.humidity, valid: true, error: 0 });
        while (state.envHistory.length > MAX_ENV_HISTORY) state.envHistory.shift();
        schedulePersistEnvHistory();
        if (state.initialized) scheduleAutosave(30000, false);
      }
    }
    state.env = norm;
    state.envUpdatedAt = now;
    updateEnvDoms();
    renderDashChart();
    updateEnvFreshness();
    void fromEvent;
  }
  function schedulePersistEnvHistory() {
    if (state.envHistorySaveTimer) clearTimeout(state.envHistorySaveTimer);
    state.envHistorySaveTimer = setTimeout(() => {
      state.envHistorySaveTimer = null;
      store.set('envHistory', state.envHistory.slice(-MAX_ENV_HISTORY));
    }, 1000);
  }
  function updateEnvDoms() {
    renderEnvLive();
    renderEnvStats();
    renderEnvHistoryTable();
    renderEnvChart();
    renderDeviceSummary();
    renderDashLed();
    const previewMeta = $('#ledPreviewMeta');
    if (previewMeta && isHeatmapMode(state.ledDraft.mode)) {
      previewMeta.textContent = ledStatusSummary(state.ledDraft);
    }
  }
  function renderEnvLive() {
    const p = envPresentation(state.env);
    const tEl = $('#dashTemp'), hEl = $('#dashHumidity');
    if (tEl) tEl.innerHTML = `${esc(p.temp)}<small>℃</small>`;
    if (hEl) hEl.innerHTML = `${esc(p.hum)}<small>%RH</small>`;
    const age = state.envUpdatedAt ? Math.max(0, Math.round((Date.now() - state.envUpdatedAt) / 1000)) : null;
    let dashMeta;
    if (!p.has) dashMeta = '等待温湿度上报';
    else if (!p.ok) dashMeta = `读数异常 · ${p.error ? envErrorLabel(state.env.error) : 'valid=0'}`;
    else if (!state.connected) dashMeta = `离线 · 最后更新 ${fmtClockHMS(state.envUpdatedAt)}`;
    else dashMeta = `更新于 ${fmtClockHMS(state.envUpdatedAt)} · ${age !== null && age <= 3 ? '刚刚更新' : `${age ?? 0} 秒前`}`;
    const dm = $('#dashTempMeta'), hm = $('#dashHumidityMeta');
    if (dm) dm.textContent = dashMeta;
    if (hm) hm.textContent = dashMeta;

    const tempEl = $('#envTempValue'), humEl = $('#envHumidityValue');
    if (tempEl) tempEl.textContent = p.temp;
    if (humEl) humEl.textContent = p.hum;
    const pill = $('#envStatusPill');
    if (pill) { pill.textContent = p.pill; pill.className = p.pillClass; }
    const errBox = $('#envErrorBox');
    if (errBox) {
      errBox.classList.toggle('hidden', !p.error);
      const errText = $('#envErrorText');
      if (errText) errText.textContent = p.error;
    }
    updateEnvFreshness();
    const dot = $('#navEnvDot');
    if (dot) dot.classList.toggle('live', state.connected && p.ok && state.envUpdatedAt > 0 && Date.now() - state.envUpdatedAt < 8000);
  }
  function updateEnvFreshness() {
    const footer = $('#envUpdatedAt');
    if (footer) {
      if (!state.envUpdatedAt) footer.textContent = '连接并读取后显示最新数据';
      else {
        const age = Math.max(0, Math.round((Date.now() - state.envUpdatedAt) / 1000));
        const suffix = !state.connected ? ' · 设备已断开' : age <= 1 ? ' · 刚刚' : ` · ${age} 秒前`;
        footer.textContent = `最近更新 ${fmtClockHMS(state.envUpdatedAt)}${suffix}`;
      }
    }
    const dot = $('#navEnvDot');
    if (dot) {
      const ok = state.env?.valid && state.env?.error === 0;
      dot.classList.toggle('live', state.connected && !!ok && state.envUpdatedAt > 0 && Date.now() - state.envUpdatedAt < 8000);
    }
    const dashMetaT = $('#dashTempMeta');
    if (dashMetaT && state.env && state.env.valid && state.env.error === 0) {
      const age = Math.max(0, Math.round((Date.now() - state.envUpdatedAt) / 1000));
      const meta = state.connected ? `更新于 ${fmtClockHMS(state.envUpdatedAt)} · ${age <= 3 ? '刚刚更新' : `${age} 秒前`}` : `离线 · 最后更新 ${fmtClockHMS(state.envUpdatedAt)}`;
      dashMetaT.textContent = meta;
      const dashMetaH = $('#dashHumidityMeta');
      if (dashMetaH) dashMetaH.textContent = meta;
    }
  }
  function renderEnvStats() {
    const countEl = $('#envStatCount');
    if (!countEl) return;
    const temps = state.envHistory.map((s) => s.temperature / 100);
    if (!temps.length) {
      $('#envStatMin').textContent = '--';
      $('#envStatMax').textContent = '--';
      $('#envStatAvg').textContent = '--';
      countEl.textContent = '0';
      return;
    }
    const min = Math.min(...temps), max = Math.max(...temps), avg = temps.reduce((a, b) => a + b, 0) / temps.length;
    $('#envStatMin').textContent = `${min.toFixed(2)} ℃`;
    $('#envStatMax').textContent = `${max.toFixed(2)} ℃`;
    $('#envStatAvg').textContent = `${avg.toFixed(2)} ℃`;
    countEl.textContent = String(temps.length);
  }
  function renderEnvHistoryTable() {
    const body = $('#envHistoryBody');
    const empty = $('#envEmptyHistory');
    if (!body) return;
    const rows = state.envHistory.slice(-12).reverse();
    empty.classList.toggle('hidden', rows.length > 0);
    body.innerHTML = rows.map((s) => `
      <tr>
        <td>${esc(fmtFullDateTime(s.timestampMs))}</td>
        <td>${(s.temperature / 100).toFixed(2)} ℃</td>
        <td>${(s.humidity / 100).toFixed(2)} %RH</td>
        <td><span class="status-pill soft">有效</span></td>
      </tr>`).join('');
  }
  function renderEnvChart() {
    const chart = $('#envChart');
    if (!chart) return;
    const range = Number(state.envRange) || 0;
    renderLineChart(chart, state.envHistory, {
      large: true, maxPoints: range,
      emptyText: '连接设备并收到有效温湿度读数后，历史曲线会显示在这里',
    });
    const legend = $('#envLegend');
    if (legend) {
      legend.textContent = state.envHistory.length
        ? `共 ${state.envHistory.length} 个有效样本 · 显示${range > 0 ? `最近 ${Math.min(range, state.envHistory.length)} 个点` : '全部点'}`
        : '连接后自动记录有效读数';
    }
  }
  function renderEnvSettings() {
    const preset = $('#envIntervalPreset');
    const input = $('#envIntervalInput');
    if (!preset || !input) return;
    const v = state.envInterval;
    if (ENV_PRESETS.includes(v)) preset.value = String(v);
    else preset.value = 'custom';
    input.value = String(v);
    $('#btnApplyInterval').disabled = !state.connected;
    $('#btnApplyInterval').title = state.connected ? '写入设备设置扇区' : '请先连接设备';
    updateEnvIntervalHint(v, false);
  }
  function updateEnvIntervalHint(v, pending = false) {
    const hint = $('#envIntervalHint');
    if (!hint) return;
    if (!Number.isInteger(v) || (v !== 0 && (v < 500 || v > 86400000))) {
      hint.innerHTML = '周期无效：应为 <code>0</code>（关闭周期上报），或 <code>500</code>–<code>86,400,000</code> ms 之间的整数。';
    } else if (pending) {
      hint.innerHTML = `待下发：<strong>${esc(fmtDuration(v))}</strong>。点击“下发周期”才会写入设备；连接初始化时会自动按此值下发。`;
    } else {
      hint.innerHTML = `当前设定：<strong>${esc(fmtDuration(v))}</strong>。每次连接初始化时自动下发；<code>0</code> 关闭周期上报，<code>GET_ENV</code> 仍可手动读取。`;
    }
  }
  function renderEnv() {
    renderEnvLive();
    renderEnvStats();
    renderEnvHistoryTable();
    renderEnvChart();
    renderEnvSettings();
  }
  function onEnvPresetChange() {
    const value = $('#envIntervalPreset').value;
    if (value === 'custom') {
      $('#envIntervalInput').focus();
      $('#envIntervalInput').select?.();
      updateEnvIntervalHint(Number($('#envIntervalInput').value), true);
      return;
    }
    $('#envIntervalInput').value = value;
    updateEnvIntervalHint(Number(value), true);
  }
  function onEnvIntervalInput() {
    updateEnvIntervalHint(Number($('#envIntervalInput').value), true);
    if ($('#envIntervalPreset').value !== 'custom' && Number($('#envIntervalPreset').value) !== Number($('#envIntervalInput').value)) {
      $('#envIntervalPreset').value = 'custom';
    }
  }
  async function applyEnvInterval() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    const raw = $('#envIntervalInput').value.trim();
    if (!/^\d+$/.test(raw)) { showToast('上报周期必须是整数毫秒', 'warn'); return; }
    const v = Number(raw);
    if (!Number.isSafeInteger(v) || !(v === 0 || (v >= 500 && v <= 86400000))) {
      showToast('上报周期无效：应为 0（关闭），或 500–86,400,000 ms', 'warn', 5200);
      return;
    }
    try {
      await cmd('set_env_interval', { intervalMs: v });
      state.envInterval = v;
      store.set('envInterval', v);
      renderEnvSettings();
      renderDeviceSummary();
      scheduleAutosave(900);
      showToast(`温湿度上报周期已设为 ${fmtDuration(v)}`, 'success');
    } catch (e) {
      showToast(`下发温湿度周期失败：${errorText(e)}`, 'error', 7500);
    }
  }
  async function getEnvNow() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    try {
      const reading = await cmd('get_env');
      ingestEnv(reading);
      const p = envPresentation(reading);
      if (p.ok) showToast(`已读取：${p.temp} ℃ / ${p.hum} %RH`, 'success');
      else showToast(`已读取，但读数无效：${p.error}`, 'warn', 5200);
    } catch (e) {
      showToast(`立即读取温湿度失败：${errorText(e)}`, 'error', 7500);
    }
  }
  async function exportEnvHistory() {
    if (!state.envHistory.length) { showToast('还没有可导出的温湿度历史', 'info'); return; }
    try {
      const history = state.envHistory.map((s) => ({ timestampMs: s.timestampMs, temperature: s.temperature, humidity: s.humidity, valid: true, error: 0 }));
      const path = await cmd('export_env_history_csv', { history });
      showToast(`已导出 ${history.length} 条环境历史：${path}`, 'success', 6500);
    } catch (e) {
      showToast(`导出环境历史失败：${errorText(e)}`, 'error', 7000);
    }
  }
  async function clearEnvHistory() {
    if (!state.envHistory.length) { showToast('历史记录已经是空的', 'info'); return; }
    const ok = await askConfirm('清空温湿度历史？', `将清除本机保存的 ${state.envHistory.length} 个有效样本与曲线数据；不会修改设备设置。`, { okText: '清空历史', danger: true });
    if (!ok) return;
    state.envHistory = [];
    store.set('envHistory', []);
    updateEnvDoms();
    renderDashChart();
    if (state.initialized) scheduleAutosave(900);
    showToast('温湿度历史已清空', 'success');
  }

  // ---------------------------------------------------------------------------
  // 灯效
  // ---------------------------------------------------------------------------
  function isHeatmapMode(mode) {
    return mode === 7 || mode === 8;
  }
  function envReadingOk() {
    return !!(state.env && state.env.valid && state.env.error === 0);
  }
  function tempHeatLitCount(tempC) {
    return clamp(Math.ceil(tempC), 1, HEATMAP_LEDS);
  }
  function humidityHeatLitCount(rh) {
    return clamp(Math.ceil(rh / 2.5), 1, HEATMAP_LEDS);
  }
  function heatColor(t) {
    const x = clamp(t, 0, 1);
    for (let i = 1; i < HEAT_STOPS.length; i += 1) {
      const [aT, aRgb] = HEAT_STOPS[i - 1];
      const [bT, bRgb] = HEAT_STOPS[i];
      if (x <= bT) {
        const k = (x - aT) / (bT - aT);
        return [
          Math.round(aRgb[0] + (bRgb[0] - aRgb[0]) * k),
          Math.round(aRgb[1] + (bRgb[1] - aRgb[1]) * k),
          Math.round(aRgb[2] + (bRgb[2] - aRgb[2]) * k),
        ];
      }
    }
    return HEAT_STOPS[HEAT_STOPS.length - 1][1].slice();
  }
  function heatGradientCss() {
    const stops = HEAT_STOPS.map(([t, rgb]) => `rgb(${rgb[0]}, ${rgb[1]}, ${rgb[2]}) ${Math.round(t * 100)}%`).join(', ');
    return `linear-gradient(90deg, ${stops})`;
  }
  function ledStatusSummary(cfg) {
    if (cfg.mode === 7) {
      if (!envReadingOk()) return '等待有效温度读数';
      const tempC = state.env.temperature / 100;
      return `当前 ${tempC.toFixed(2)}℃ · ${tempHeatLitCount(tempC)} / 40 颗`;
    }
    if (cfg.mode === 8) {
      if (!envReadingOk()) return '等待有效湿度读数';
      const rh = state.env.humidity / 100;
      return `当前 ${rh.toFixed(2)}%RH · ${humidityHeatLitCount(rh)} / 40 颗`;
    }
    return `亮度 ${cfg.brightness}% · 速度 ${cfg.speed}`;
  }
  function normalizeLed(cfg) {
    return {
      mode: clamp(Number(cfg?.mode) || 0, 0, 8),
      speed: clamp(Number(cfg?.speed) || 1, 1, 255),
      brightness: clamp(Number(cfg?.brightness ?? 0), 0, 100),
      r: clamp(Number(cfg?.r) || 0, 0, 255),
      g: clamp(Number(cfg?.g) || 0, 0, 255),
      b: clamp(Number(cfg?.b) || 0, 0, 255),
    };
  }
  function sameLed(a, b) {
    return !!a && !!b && a.mode === b.mode && a.speed === b.speed && a.brightness === b.brightness
      && a.r === b.r && a.g === b.g && a.b === b.b;
  }
  function initLedModes() {
    const grid = $('#ledModes');
    if (!grid || grid.children.length) return;
    grid.innerHTML = LED_MODES.map((mode) => `
      <button class="mode-card" type="button" data-led-mode="${mode.id}">
        <span class="mode-glyph">${mode.glyph}</span>
        <strong>${esc(mode.name)}</strong>
        <small>${esc(mode.desc)}</small>
      </button>`).join('');
  }
  function updateLedModeCards() {
    $$('.mode-card').forEach((card) => card.classList.toggle('active', Number(card.dataset.ledMode) === state.ledDraft.mode));
  }
  function initLedRing() {
    const ring = $('#ledRing');
    if (!ring || ring.children.length) return;
    const count = HEATMAP_LEDS;
    ring.innerHTML = Array.from({ length: count }, (_, i) => {
      const angle = (i / count) * Math.PI * 2 - Math.PI / 2;
      const left = 50 + 50 * Math.cos(angle);
      const top = 50 + 50 * Math.sin(angle);
      return `<span class="led-dot" style="left:${left.toFixed(2)}%;top:${top.toFixed(2)}%"></span>`;
    }).join('');
  }
  function updateLedSliderFill(input) {
    if (!input) return;
    const min = Number(input.min), max = Number(input.max), v = Number(input.value);
    input.style.setProperty('--fill', `${((v - min) / (max - min)) * 100}%`);
  }
  function updateLedSyncUI() {
    const pill = $('#ledSyncStatus');
    if (!pill) return;
    let text, cls;
    if (state.ledApplying) { text = '正在写入 Flash…'; cls = 'status-pill amber-soft'; }
    else if (state.ledPending || state.ledApplyTimer) { text = '等待下发 · 限频 1 秒'; cls = 'status-pill amber-soft'; }
    else if (state.ledDirty && state.connected) { text = '有未下发修改'; cls = 'status-pill warn'; }
    else if (state.ledDirty && !state.connected) { text = '本机预览 · 未连接'; cls = 'status-pill neutral'; }
    else if (state.ledLoaded && !state.ledDirty) { text = '已与设备同步'; cls = 'status-pill soft'; }
    else { text = '尚未同步'; cls = 'status-pill neutral'; }
    pill.textContent = text;
    pill.className = cls;
    const apply = $('#btnApplyLed');
    if (apply) {
      apply.disabled = !state.connected || state.ledApplying;
      apply.querySelector('span:last-child').textContent = state.ledApplying ? '正在应用…' : '应用灯效';
    }
    const reload = $('#btnReloadLed');
    if (reload) reload.disabled = !state.connected || state.ledApplying;
    const note = $('#ledDeviceNote');
    if (note) {
      note.textContent = state.connected
        ? (state.ledDirty ? '当前有尚未写入设备的修改。模式点击或滑条松手后会按 ≥1 秒间隔自动下发；也可点击“应用灯效”。' : '已连接设备。SET_LED 会立即生效并写入设置扇区；请保持写入间隔 ≥1 秒。')
        : '未连接设备时仅在本机预览，不会修改设备设置。';
    }
  }
  function updateLedPreviewDom() {
    const d = state.ledDraft;
    const mode = ledModeInfo(d.mode);
    const heatmap = isHeatmapMode(d.mode);
    $('#ledPreviewMode').textContent = mode.name;
    $('#ledPreviewMeta').textContent = ledStatusSummary(d);
    const speed = $('#ledSpeed'), bright = $('#ledBrightness'), color = $('#ledColor');
    if (speed) { speed.value = String(d.speed); updateLedSliderFill(speed); }
    if (bright) { bright.value = String(d.brightness); updateLedSliderFill(bright); }
    $('#ledSpeedValue').textContent = String(d.speed);
    $('#ledBrightnessValue').textContent = String(d.brightness);
    if (color) color.value = rgbToHex(d.r, d.g, d.b).toLowerCase();
    $('#ledColorValue').textContent = rgbToHex(d.r, d.g, d.b);
    // 热力条模式：速度与 RGB 不参与；亮度保留为全局缩放系数。
    if (speed) speed.disabled = heatmap;
    const speedRow = $('#ledSpeedRow');
    if (speedRow) {
      speedRow.classList.toggle('disabled', heatmap);
      speedRow.title = heatmap ? '热力条模式由传感器读数与灯位决定，速度不生效' : '';
    }
    if (color) color.disabled = heatmap;
    const colorRow = $('#ledColorRow');
    if (colorRow) {
      colorRow.classList.toggle('disabled', heatmap);
      colorRow.title = heatmap ? '热力条颜色由读数与灯位自动决定，RGB 设置不生效' : '';
    }
    const colorHint = $('#ledColorHint');
    if (colorHint) {
      colorHint.textContent = heatmap
        ? '热力条颜色由读数与灯位自动决定，RGB 设置不生效。'
        : '呼吸 / 常亮 / 追光使用；彩虹模式忽略颜色。';
    }
    const legend = $('#ledHeatLegend');
    if (legend) {
      legend.classList.toggle('hidden', !heatmap);
      if (heatmap) {
        $('#ledHeatLow').textContent = d.mode === 7 ? '0℃ · 冷' : '0%RH · 干';
        $('#ledHeatHigh').textContent = d.mode === 7 ? '40℃ · 热' : '100%RH · 湿';
      }
    }
    const applyHint = $('#ledApplyHint');
    if (applyHint) {
      applyHint.textContent = heatmap
        ? '热力条由温度 / 湿度读数实时驱动，速度与 RGB 不生效；切换模式或调整亮度按 ≥1 秒限频下发。'
        : '选择模式或拖动滑条后，松手会自动下发；写入 Flash 频率不超过每秒一次。';
    }
    updateLedModeCards();
    updateLedSyncUI();
    renderDashLed();
  }
  function applyLedFromDevice(cfg) {
    const norm = normalizeLed(cfg);
    state.led = clone(norm);
    state.ledDraft = clone(norm);
    state.ledLoaded = true;
    state.ledDirty = false;
    state.ledLastError = null;
    if (state.ledApplyTimer) { clearTimeout(state.ledApplyTimer); state.ledApplyTimer = null; }
    state.ledPending = false;
    updateLedPreviewDom();
    renderDeviceSummary();
  }
  function renderLedAll() {
    initLedModes();
    initLedRing();
    updateLedPreviewDom();
  }
  function markLedDraftChanged() {
    state.ledDirty = !sameLed(state.ledDraft, state.led);
    state.ledLastError = null;
    updateLedSyncUI();
    renderDashLed();
  }
  function selectLedMode(mode) {
    if (!LED_MODES.some((m) => m.id === mode)) return;
    if (state.ledDraft.mode === mode) return;
    state.ledDraft.mode = mode;
    updateLedPreviewDom();
    markLedDraftChanged();
    queueLedApply(false);
    if (isHeatmapMode(mode) && state.connected && !envReadingOk()) {
      getEnvNow();
    }
  }
  function onLedSliderInput(which) {
    if (which === 'speed') {
      state.ledDraft.speed = clamp(Number($('#ledSpeed').value) || 1, 1, 255);
      $('#ledSpeedValue').textContent = String(state.ledDraft.speed);
      updateLedSliderFill($('#ledSpeed'));
    } else {
      state.ledDraft.brightness = clamp(Number($('#ledBrightness').value) || 0, 0, 100);
      $('#ledBrightnessValue').textContent = String(state.ledDraft.brightness);
      updateLedSliderFill($('#ledBrightness'));
    }
    markLedDraftChanged();
    updateLedPreviewTextOnly();
  }
  function updateLedPreviewTextOnly() {
    const d = state.ledDraft;
    $('#ledPreviewMeta').textContent = ledStatusSummary(d);
  }
  function onLedColorInput() {
    const rgb = hexToRgb($('#ledColor').value);
    state.ledDraft.r = rgb.r; state.ledDraft.g = rgb.g; state.ledDraft.b = rgb.b;
    $('#ledColorValue').textContent = rgbToHex(rgb.r, rgb.g, rgb.b);
    markLedDraftChanged();
  }
  function onLedControlRelease() {
    queueLedApply(false);
  }
  function queueLedApply({ immediate = false } = {}) {
    if (!state.connected) {
      state.ledDirty = !sameLed(state.ledDraft, state.led);
      updateLedSyncUI();
      return;
    }
    if (state.initializing) return;
    if (state.ledApplying) {
      state.ledPending = true;
      updateLedSyncUI();
      return;
    }
    if (state.ledApplyTimer) { clearTimeout(state.ledApplyTimer); state.ledApplyTimer = null; }
    const minGap = immediate ? 0 : 330;
    const wait = Math.max(minGap, 1080 - (Date.now() - state.ledLastSentAt));
    state.ledPending = true;
    updateLedSyncUI();
    state.ledApplyTimer = setTimeout(() => {
      state.ledApplyTimer = null;
      sendLedDraft();
    }, wait);
  }
  async function sendLedDraft() {
    if (state.ledApplying) { state.ledPending = true; updateLedSyncUI(); return; }
    if (!state.connected) { state.ledPending = false; updateLedSyncUI(); return; }
    state.ledApplying = true;
    state.ledPending = false;
    state.ledLastSentAt = Date.now();
    const snapshot = clone(state.ledDraft);
    updateLedSyncUI();
    let success = false;
    try {
      await cmd('set_led', { config: snapshot });
      state.led = clone(snapshot);
      state.ledLoaded = true;
      state.ledLastError = null;
      state.ledDirty = !sameLed(snapshot, state.ledDraft);
      success = true;
      scheduleAutosave(1100);
    } catch (e) {
      state.ledLastError = errorText(e);
      state.ledDirty = !sameLed(state.ledDraft, state.led);
      state.ledLastSentAt = Date.now();
      showToast(`灯效设置失败：${state.ledLastError}`, 'error', 7500);
    } finally {
      state.ledApplying = false;
      if (success && !sameLed(state.ledDraft, state.led)) {
        state.ledPending = true;
        const wait = Math.max(80, 1100 - (Date.now() - state.ledLastSentAt));
        if (state.ledApplyTimer) clearTimeout(state.ledApplyTimer);
        state.ledApplyTimer = setTimeout(() => { state.ledApplyTimer = null; sendLedDraft(); }, wait);
      } else if (!success) {
        state.ledPending = false;
      }
      updateLedSyncUI();
      renderDashLed();
      renderDeviceSummary();
      renderActivity();
    }
  }
  async function reloadLedFromDevice() {
    if (!state.connected) { showToast('请先连接设备', 'warn'); return; }
    if (state.ledApplying) { showToast('灯效正在写入 Flash，请稍候', 'info'); return; }
    if (state.ledDirty) {
      const ok = await askConfirm('读取设备灯效？', '尚未下发到设备的灯效修改将被丢弃，并恢复为设备中的设置。', { okText: '读取设备', danger: true });
      if (!ok) return;
    }
    if (state.ledApplyTimer) { clearTimeout(state.ledApplyTimer); state.ledApplyTimer = null; }
    state.ledPending = false;
    try {
      const led = await cmd('get_led');
      applyLedFromDevice(led);
      showToast('已读取并同步设备灯效设置', 'success');
    } catch (e) {
      showToast(`读取灯效失败：${errorText(e)}`, 'error', 7500);
    }
  }

  let ledRaf = 0;
  function ledPreviewLoop() {
    if (state.tab === 'led' && !document.hidden) {
      const ring = $('#ledRing');
      const dots = ring?.children;
      if (dots?.length) {
        const d = state.ledDraft;
        const now = performance.now();
        const speed = (d.speed - 1) / 254;
        const brightness = d.brightness / 100;
        const playing = !!state.playStatus?.playing;
        const freq = state.playStatus?.currentFreqHz || 440;
        const count = dots.length;
        let heatLitCount = 0;
        if (d.mode === 7 && envReadingOk()) {
          heatLitCount = tempHeatLitCount(state.env.temperature / 100);
        } else if (d.mode === 8 && envReadingOk()) {
          heatLitCount = humidityHeatLitCount(state.env.humidity / 100);
        }
        for (let i = 0; i < count; i += 1) {
          let rgb = [d.r, d.g, d.b];
          let intensity = brightness;
          if (d.mode === 0) {
            intensity = 0;
          } else if (d.mode === 1) {
            const hue = ((i / count) * 300 + now * 0.018 * (0.35 + speed * 2.8)) % 360;
            rgb = hslToRgb(hue, 0.9, 0.62);
            intensity = brightness * (0.78 + 0.22 * Math.sin((i / count) * Math.PI * 4 + now * 0.003));
          } else if (d.mode === 2) {
            const phase = now * 0.0009 * (0.7 + speed * 4.2);
            intensity = brightness * (0.12 + 0.88 * (0.5 + 0.5 * Math.sin(phase)));
          } else if (d.mode === 3) {
            intensity = brightness;
          } else if (d.mode === 4) {
            const pulse = Math.pow(Math.abs(Math.sin(now * 0.001 * (1.1 + speed * 3.8) + i * 0.16)), 6);
            const hue = ((i / count) * 280 + now * 0.02 * (0.3 + speed * 2) + (freq / 14)) % 360;
            rgb = hslToRgb(hue, 0.84, 0.62);
            intensity = brightness * (playing ? (0.22 + 0.78 * pulse) : 0.14 + 0.12 * pulse);
          } else if (d.mode === 5) {
            const tail = 8;
            const position = ((now * 0.001 * (7 + speed * 78)) % (count + tail)) - tail;
            const distance = ((i - position) % count + count) % count;
            if (distance < tail) {
              const k = 1 - distance / tail;
              intensity = brightness * Math.pow(k, 1.35);
              if (d.r || d.g || d.b) rgb = [d.r, d.g, d.b];
              else rgb = hslToRgb(((i / count) * 320 + now * 0.02) % 360, 0.9, 0.62);
            } else intensity = 0;
          } else if (d.mode === 6) {
            const hue = (now * 0.001 * (10 + speed * 95)) % 360;
            rgb = hslToRgb(hue, 0.88, 0.62);
            const breath = 0.5 + 0.5 * Math.sin(now * 0.0009 * (0.75 + speed * 4.2));
            intensity = brightness * (0.12 + 0.88 * breath);
          } else if (d.mode === 7 || d.mode === 8) {
            // 热力条：第 i 颗按灯位 i/(40-1) 取热力图颜色；前 N 颗亮，其余熄灭。
            if (i < heatLitCount) {
              rgb = heatColor(i / Math.max(1, count - 1));
              intensity = brightness;
            } else {
              intensity = 0;
            }
          }
          const dot = dots[i];
          const alpha = clamp(intensity, 0, 1);
          dot.style.backgroundColor = `rgb(${rgb[0]}, ${rgb[1]}, ${rgb[2]})`;
          dot.style.opacity = String(alpha === 0 ? 0.12 : 0.28 + alpha * 0.72);
          dot.style.boxShadow = alpha > 0.02 ? `0 0 ${6 + alpha * 13}px ${1 + alpha * 3}px rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${0.2 + alpha * 0.55})` : 'none';
          dot.style.transform = `scale(${(0.65 + alpha * 0.55).toFixed(2)})`;
        }
      }
    }
    ledRaf = requestAnimationFrame(ledPreviewLoop);
  }

  // ---------------------------------------------------------------------------
  // 备份、自动备份与恢复
  // ---------------------------------------------------------------------------
  function constructBackupJson() {
    const songs = [];
    for (let slot = 0; slot < SONG_SLOTS; slot += 1) {
      const info = songInfoFor(slot);
      const cached = state.songCache[slot];
      if (info.valid && cached) {
        songs.push({
          slot,
          name: cached.name,
          notes: cached.notes.map((n) => ({ freqHz: n.freqHz, durationMs: n.durationMs })),
        });
      }
    }
    return {
      formatVersion: 1,
      exportedAt: new Date().toISOString(),
      songs,
      alarms: state.alarms.map((a) => normalizeAlarm(a)),
      led: normalizeLed(state.ledLoaded ? state.led : state.ledDraft),
      envIntervalMs: state.envInterval,
      envHistory: state.envHistory.map((s) => ({
        timestampMs: s.timestampMs, temperature: s.temperature, humidity: s.humidity, valid: true, error: 0,
      })),
    };
  }
  async function ensureAllSongsLoaded(progressStart = 0.08, progressEnd = 0.66) {
    const needed = [];
    for (let slot = 0; slot < SONG_SLOTS; slot += 1) {
      if (songInfoFor(slot).valid && !state.songCache[slot]) needed.push(slot);
    }
    for (let i = 0; i < needed.length; i += 1) {
      const slot = needed[i];
      updateBlock(`正在读取歌曲槽 ${slot}（${i + 1} / ${needed.length}）…`, progressStart + (progressEnd - progressStart) * (i / Math.max(1, needed.length)), `SONG_READ · slot ${slot}`);
      const raw = await cmd('read_song', { slot });
      const song = normalizeSong(raw);
      const err = validateDraftSong(song);
      if (err) throw new Error(`槽 ${slot} 歌曲数据异常：${err}`);
      state.songCache[slot] = clone(song);
    }
    return needed.length;
  }
  function scheduleAutosave(delay = 1200, reset = true) {
    if (!state.initialized) return;
    if (reset) {
      if (state.autosaveTimer) clearTimeout(state.autosaveTimer);
      state.autosaveTimer = setTimeout(saveAutosaveNow, delay);
    } else if (!state.autosaveTimer) {
      state.autosaveTimer = setTimeout(saveAutosaveNow, delay);
    }
  }
  async function saveAutosaveNow() {
    state.autosaveTimer = null;
    if (!state.initialized) return;
    try {
      const backup = constructBackupJson();
      await invoke('save_autosave_json', { backup });
      state.autosave = backup;
    } catch (err) {
      // 自动备份失败不打断操作；完整导出时会给出明确错误。
      console.warn('autosave failed', err);
    }
  }
  function backupSourceLabel() {
    if (state.backupSource === 'export') return '刚从设备导出';
    if (state.backupSource === 'autosave') return '本机自动备份';
    if (String(state.backupSource).startsWith('file:')) return `文件：${String(state.backupSource).slice(5)}`;
    return '已载入';
  }
  function renderBackupPreview() {
    const preview = $('#backupPreview');
    if (!preview) return;
    const b = state.backup;
    const restoreBtn = $('#btnRestoreBackupToDevice');
    const exportBtn = $('#btnExportBackup');
    const reloadBtn = $('#btnReloadAutosave');
    if (exportBtn) {
      exportBtn.disabled = !(state.connected && state.initialized);
      exportBtn.title = state.connected && state.initialized ? '读取全部有效歌曲并导出完整备份' : '请先连接并完成设备初始化';
    }
    if (reloadBtn) reloadBtn.disabled = !state.autosave;
    if (!b) {
      preview.innerHTML = '<div class="backup-empty">尚未选择或生成备份文件。已连接设备时可“导出完整备份”，也可以从 JSON 文件载入。</div>';
      if (restoreBtn) restoreBtn.disabled = true;
      const note = $('#backupRestoreNote');
      if (note) note.textContent = '准备好备份并连接设备后，可一键恢复到设备。恢复会覆盖备份中出现的歌曲槽、全部 16 个闹钟、灯效与温湿度周期。';
      return;
    }
    const totalNotes = b.songs.reduce((sum, s) => sum + (s.notes?.length || 0), 0);
    const enabled = b.alarms.filter((a) => a.enabled).length;
    const exportedDate = b.exportedAt ? new Date(b.exportedAt) : null;
    const exported = exportedDate && !Number.isNaN(exportedDate.getTime())
      ? fmtFullDateTime(exportedDate.getTime())
      : (b.exportedAt ? String(b.exportedAt) : '未记录');
    const songNames = b.songs.length
      ? b.songs.map((s) => `槽 ${pad2(s.slot)} ${esc(s.name)}（${s.notes.length} 步）`).join(' · ')
      : '此备份未包含歌曲音符（只恢复闹钟、灯效与温湿度设置）。';
    preview.innerHTML = `
      <div class="backup-card-head">
        <strong>${esc(backupSourceLabel())}</strong>
        <span>格式 v${b.formatVersion} · 导出时间 ${esc(exported)}</span>
      </div>
      <div class="backup-stats">
        <span class="backup-stat">歌曲 <b>${b.songs.length}</b> 首 / <b>${totalNotes}</b> 步</span>
        <span class="backup-stat">闹钟 <b>${enabled}</b> 启用 / <b>${b.alarms.length}</b> 槽</span>
        <span class="backup-stat">灯效 <b>${esc(ledModeInfo(b.led.mode).name)}</b> · 亮度 <b>${b.led.brightness}%</b></span>
        <span class="backup-stat">周期 <b>${esc(fmtDurationShort(b.envIntervalMs))}</b></span>
        <span class="backup-stat">环境历史 <b>${(b.envHistory || []).length}</b> 条</span>
      </div>
      <div class="backup-songs">${songNames}</div>`;
    const ready = state.connected && state.initialized;
    if (restoreBtn) {
      restoreBtn.disabled = !ready;
      restoreBtn.title = ready ? '将备份写入设备并读回核对' : '请先连接并完成初始化';
    }
    const note = $('#backupRestoreNote');
    if (note) {
      note.textContent = ready
        ? `设备已就绪：将写入 ${b.songs.length} 首歌曲、全部 16 个闹钟，以及灯效和温湿度周期。`
        : (state.connected ? '设备已连接，请先完成初始化再恢复备份。' : '设备未连接。连接并初始化后，才能将备份恢复到设备。');
    }
  }
  function openDataModal() {
    if (state.appInfo) {
      $('#dataExportDir').textContent = state.appInfo.exportDir || '—';
      $('#dataBackupPath').textContent = state.appInfo.backupPath || '—';
    }
    renderBackupPreview();
    $('#dataModal').classList.remove('hidden');
  }
  function closeDataModal() {
    $('#dataModal').classList.add('hidden');
  }
  async function exportFullBackup() {
    if (!state.connected || !state.initialized) {
      showToast(state.connected ? '请先等待设备初始化完成，再导出完整备份' : '请先连接并初始化设备，再导出完整备份', 'warn');
      return;
    }
    if (state.uploading) { showToast('歌曲正在上传，请等待结束后再导出备份', 'warn'); return; }
    showBlock('正在生成完整备份', '正在确认歌曲缓存…', 0.04, '准备读取有效歌曲');
    try {
      const missing = await ensureAllSongsLoaded(0.08, 0.68);
      updateBlock('正在汇总闹钟、灯效与温湿度历史…', 0.78, `本次补充下载 ${missing} 首歌曲`);
      const backup = constructBackupJson();
      updateBlock('正在写入 JSON 备份文件…', 0.9, '写入导出目录与自动备份');
      const path = await cmd('export_backup_json', { backup });
      state.backup = clone(backup);
      state.backupSource = 'export';
      state.backupExportPath = path;
      state.autosave = clone(backup);
      hideBlock();
      renderBackupPreview();
      updateNavBadges();
      showToast(`完整备份已导出（${backup.songs.length} 首歌曲）：${path}`, 'success', 7000);
    } catch (e) {
      hideBlock();
      showToast(`导出完整备份失败：${errorText(e)}`, 'error', 8000);
    }
  }
  async function onBackupFileSelected(event) {
    const input = event.target;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    if (file.size > 4 * 1024 * 1024) { showToast('备份文件超过 4 MB，已拒绝载入', 'error'); return; }
    try {
      const content = await file.text();
      const backup = await invoke('parse_backup_file', { content });
      state.backup = clone(backup);
      state.backupSource = `file:${file.name}`;
      state.backupExportPath = '';
      renderBackupPreview();
      showToast(`已载入备份“${file.name}”，校验通过；尚未修改设备`, 'success', 4800);
    } catch (e) {
      showToast(`载入备份失败：${errorText(e)}`, 'error', 8000);
    }
  }
  async function loadAutosaveIntoPreview() {
    try {
      const backup = state.autosave || await invoke('load_autosave_json');
      if (!backup) { showToast('还没有可载入的自动备份', 'info'); return; }
      state.autosave = backup;
      state.backup = clone(backup);
      state.backupSource = 'autosave';
      state.backupExportPath = '';
      renderBackupPreview();
      showToast('已载入上次自动备份到预览；尚未修改设备', 'success');
    } catch (e) {
      showToast(`读取自动备份失败：${errorText(e)}`, 'error', 7500);
    }
  }
  async function restoreBackupToDevice() {
    if (!state.backup) { showToast('请先导出或载入一个备份文件', 'warn'); return; }
    if (!state.connected || !state.initialized) { showToast('请先连接并完成设备初始化，再恢复备份', 'warn'); return; }
    if (state.uploading || state.alarmBusy) { showToast('设备正在执行其他写入流程，请稍候', 'warn'); return; }
    const backup = clone(state.backup);
    const totalNotes = backup.songs.reduce((sum, song) => sum + song.notes.length, 0);
    const ok = await askConfirm(
      '恢复备份到设备？',
      `将写入 ${backup.songs.length} 首歌曲（共 ${totalNotes} 步）、全部 16 个闹钟、灯效与温湿度周期。\n备份中出现的歌曲槽会被覆盖；未出现在备份中的歌曲槽不会删除。恢复期间请勿关闭设备或远离蓝牙范围。`,
      { okText: '恢复到设备', danger: true },
    );
    if (!ok) return;
    stopLocalPreview();
    const totalSteps = backup.alarms.length + backup.songs.length + 2;
    let done = 0;
    showBlock('正在恢复备份', '正在准备写入设备…', 0.01, `0 / ${totalSteps} 个步骤`);
    try {
      for (let i = 0; i < backup.songs.length; i += 1) {
        const item = backup.songs[i];
        updateBlock(`正在上传歌曲 ${i + 1} / ${backup.songs.length}：“${item.name}”…`, done / totalSteps, `UPLOAD SONG · 槽 ${item.slot} · ${done} / ${totalSteps}`);
        const payload = { name: item.name, notes: item.notes.map((n) => ({ freqHz: n.freqHz, durationMs: n.durationMs })) };
        const info = normalizeSongInfo(await cmd('upload_song', { slot: item.slot, song: payload }));
        state.songInfos[item.slot] = info;
        state.songCache[item.slot] = clone(payload);
        done += 1;
        updateBlock(null, done / totalSteps, `已完成 ${done} / ${totalSteps}`);
      }

      for (let i = 0; i < backup.alarms.length; i += 1) {
        const alarm = normalizeAlarm(backup.alarms[i]);
        updateBlock(`正在写入闹钟 ${i + 1} / ${backup.alarms.length}…`, (done + (i + 0.45) / backup.alarms.length) / totalSteps, `SET_ALARM / GET_ALARM · 槽 ${i} · ${done} / ${totalSteps}`);
        await cmd('set_alarm', { index: i, alarm });
        const saved = normalizeAlarm(await cmd('get_alarm', { index: i }));
        state.alarms[i] = saved;
      }
      done += backup.alarms.length;

      updateBlock('正在写入灯效设置…', done / totalSteps, `SET_LED · ${done} / ${totalSteps}`);
      const led = normalizeLed(backup.led);
      await cmd('set_led', { config: led });
      state.led = clone(led); state.ledDraft = clone(led); state.ledLoaded = true; state.ledDirty = false;
      done += 1;

      updateBlock('正在下发温湿度上报周期…', done / totalSteps, `SET_ENV_INTERVAL · ${backup.envIntervalMs} ms · ${done} / ${totalSteps}`);
      await cmd('set_env_interval', { intervalMs: backup.envIntervalMs });
      state.envInterval = backup.envIntervalMs;
      store.set('envInterval', state.envInterval);
      done += 1;
      updateBlock(null, 1, `已完成 ${done} / ${totalSteps}`);

      // 重新读取槽位信息，避免备份之外已有歌曲的缓存与设备不一致。
      for (let slot = 0; slot < SONG_SLOTS; slot += 1) {
        const info = normalizeSongInfo(await cmd('get_song_info', { slot }));
        state.songInfos[slot] = info;
        if (!info.valid) state.songCache[slot] = null;
        else {
          const cached = state.songCache[slot];
          if (cached && (cached.name !== info.name || cached.notes.length !== info.noteCount)) state.songCache[slot] = null;
        }
      }
      state.envHistory = (backup.envHistory || []).map((s) => ({
        timestampMs: Number(s.timestampMs), temperature: Number(s.temperature), humidity: Number(s.humidity), valid: true, error: 0,
      })).filter((s) => Number.isFinite(s.timestampMs) && s.timestampMs > 0).slice(-MAX_ENV_HISTORY);
      store.set('envHistory', state.envHistory);
      state.alarmDraftDirty = false;
      if (state.selectedAlarm !== null) state.alarmDraft = alarmDraftFromState(state.selectedAlarm);
      if (!state.songDraftDirty) {
        state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null; state.songProgress = null;
        clearSongProgressTimer();
      }
      state.uploading = false; state.uploadingSlot = null; state.activityLabel = '';
      state.initialized = true; state.initializing = false; state.initError = null;
      hideBlock();
      renderAll();
      if (!state.songDraftDirty && songInfoFor(state.selectedSlot).valid) {
        await loadSongFromDevice(state.selectedSlot);
      } else {
        renderAll();
      }
      if (state.playStatus?.playing) schedulePlaybackPolling(1200);
      state.autosave = clone(backup);
      scheduleAutosave(700);
      showToast(`备份已恢复到设备：${backup.songs.length} 首歌曲、16 个闹钟、灯效与温湿度周期`, 'success', 7000);
    } catch (e) {
      hideBlock();
      state.uploading = false; state.uploadingSlot = null; state.activityLabel = '';
      state.songLoading = false;
      showToast(`恢复备份中断：${errorText(e)}。将重新读取设备状态，请检查哪些内容已写入。`, 'error', 9000);
      await initializeDevice();
    }
  }

  // ---------------------------------------------------------------------------
  // 总渲染
  // ---------------------------------------------------------------------------
  function renderAll() {
    updateConnectionIndicators();
    renderDashboard();
    renderSongSlots();
    renderSongEditor();
    renderAlarms();
    renderEnv();
    renderLedAll();
    renderLogs();
    renderBackupPreview();
    updateNavBadges();
    updateConnectionIndicators();
    renderActivity();
  }
  async function syncSongSelectionAfterInit() {
    if (!state.connected) return;
    if (state.songDraftDirty) { renderSongEditor(); return; }
    const slot = state.selectedSlot;
    state.songDraft = null; state.songDraftSlot = null; state.songDraftSource = null; state.songProgress = null;
    clearSongProgressTimer();
    if (songInfoFor(slot).valid) {
      await loadSongFromDevice(slot);
    } else {
      renderSongSlots();
      setSongEmpty({
        title: `槽 ${slot} 是空槽位`,
        desc: '设备里这个 Flash 槽位还没有有效歌曲。\n点击下方按钮新建草稿，编辑完成后上传即可保存到该槽。',
        button: true, buttonLabel: '新建歌曲草稿',
      });
      renderSongEditor();
    }
  }

  // ---------------------------------------------------------------------------
  // 事件绑定
  // ---------------------------------------------------------------------------
  function initStaticDom() {
    $('#autoReconnect').checked = state.autoReconnect;
    const rangeValue = [30, 60, 120, 0].includes(state.envRange) ? state.envRange : 60;
    state.envRange = rangeValue;
    $('#envRange').value = String(rangeValue);
    initAlarmSelects();
    initLedModes();
    initLedRing();
    const eq = $('#dashMiniBars');
    if (eq) {
      eq.innerHTML = Array.from({ length: 28 }, (_, i) => {
        const h = 20 + Math.round(42 * Math.abs(Math.sin(i * 0.62 + 0.55)) * (0.55 + 0.45 * Math.abs(Math.cos(i * 0.31))));
        return `<i style="--h:${h}px;--d:${(-((i * 7) % 11) * 0.085).toFixed(2)}s"></i>`;
      }).join('');
    }
    $('#ledSpeed').value = String(state.ledDraft.speed);
    $('#ledBrightness').value = String(state.ledDraft.brightness);
    updateLedSliderFill($('#ledSpeed'));
    updateLedSliderFill($('#ledBrightness'));
  }

  function bindEvents() {
    // 导航
    $('#mainNav').addEventListener('click', (event) => {
      const btn = event.target.closest('.nav-item[data-tab]');
      if (btn) switchTab(btn.dataset.tab);
    });
    document.addEventListener('click', (event) => {
      const go = event.target.closest('[data-go-tab]');
      if (go) { switchTab(go.dataset.goTab); return; }
      if (event.target.closest('#btnCreateSong')) createSongDraft(state.selectedSlot);
    });

    // 顶栏与连接
    $('#btnConnect').addEventListener('click', onTopConnectClick);
    $('#btnSideConnect').addEventListener('click', onTopConnectClick);
    $('#autoReconnect').addEventListener('change', (event) => {
      state.autoReconnect = event.target.checked;
      store.set('autoReconnect', state.autoReconnect);
      if (!state.autoReconnect) {
        clearReconnectTimer();
        if (!state.connected && !state.connecting) state.reconnectAttempts = 0;
      } else if (!state.connected && !state.connecting && state.lastDevice) {
        scheduleReconnect();
      }
      updateConnectionIndicators();
    });
    $('#btnRetryInit').addEventListener('click', () => {
      if (state.connected) initializeDevice();
      else openScanModal();
    });
    $('#dashConnectBtn').addEventListener('click', () => { if (!state.connected && !state.connecting) openScanModal(); });
    $('#dashInitBtn').addEventListener('click', () => initializeDevice());
    $('#dashStopBtn').addEventListener('click', () => stopDevicePlayback());
    $('#dashPlayPauseBtn').addEventListener('click', () => stopDevicePlayback());

    // 扫描弹窗
    $('#btnCloseScan').addEventListener('click', closeScanModal);
    $('#btnScanAgain').addEventListener('click', runScan);
    $('#scanList').addEventListener('click', (event) => {
      const btn = event.target.closest('[data-scan-connect]');
      if (btn && !btn.disabled) connectFromModal(btn.dataset.scanConnect);
    });
    $('#scanModal').addEventListener('mousedown', (event) => {
      if (event.target === $('#scanModal') && !state.connecting) closeScanModal();
    });

    // 歌曲
    $('#songSlots').addEventListener('click', (event) => {
      const row = event.target.closest('[data-slot]');
      if (row) selectSongSlot(Number(row.dataset.slot));
    });
    $('#songName').addEventListener('input', (event) => handleSongNameInput(event.target));
    $('#songName').addEventListener('blur', (event) => {
      const d = state.songDraft;
      if (d) { event.target.value = d.name; updateSongNameMeta(); }
    });
    const notesBody = $('#songNotesBody');
    notesBody.addEventListener('input', (event) => {
      if (event.target.matches('.note-input')) handleNoteInput(event.target);
    });
    notesBody.addEventListener('focusout', (event) => {
      if (event.target.matches('.note-input')) handleNoteBlur(event.target);
    });
    notesBody.addEventListener('click', (event) => handleNotesClick(event.target));
    notesBody.addEventListener('keydown', (event) => {
      if (event.key === 'Enter' && event.target.matches('.note-input')) {
        event.target.blur();
        event.preventDefault();
      }
    });
    $('#btnAddNote').addEventListener('click', () => addNoteToDraft(false));
    $('#btnAddRest').addEventListener('click', () => addNoteToDraft(true));
    $('#btnImportSong').addEventListener('click', () => $('#songFileInput').click());
    $('#songFileInput').addEventListener('change', onSongFileSelected);
    $('#btnReadSong').addEventListener('click', readSongAgain);
    $('#btnExportSongJson').addEventListener('click', () => exportCurrentSong(false));
    $('#btnExportSongCsv').addEventListener('click', () => exportCurrentSong(true));
    $('#btnDeleteSong').addEventListener('click', deleteCurrentSong);
    $('#btnDiscardSong').addEventListener('click', discardSongChanges);
    $('#btnUploadSong').addEventListener('click', uploadCurrentSong);
    $('#btnLocalPreview').addEventListener('click', toggleLocalPreview);
    $('#previewLoop').addEventListener('change', (event) => { state.previewLoop = event.target.checked; });
    $('#btnDevicePlay').addEventListener('click', devicePlayCurrentSong);
    $('#btnDeviceStop').addEventListener('click', () => stopDevicePlayback());

    // 闹钟
    $('#alarmSlots').addEventListener('click', (event) => {
      const row = event.target.closest('[data-alarm-select]');
      if (row) selectAlarmSlot(Number(row.dataset.alarmSelect));
    });
    $('#alarmSlots').addEventListener('change', (event) => {
      const toggle = event.target.closest('[data-alarm-toggle]');
      if (toggle) toggleAlarmFromList(Number(toggle.dataset.alarmToggle), toggle);
    });
    $('#btnRefreshAlarms').addEventListener('click', reloadAllAlarms);
    $('#btnNewAlarm').addEventListener('click', newAlarmFromButton);
    $('#alarmEnabled').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmRepeat').addEventListener('change', onAlarmRepeatChanged);
    $('#alarmDate').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmMonth').addEventListener('change', () => onAlarmControlChanged({ rebuildDays: true }));
    $('#alarmDay').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmWeekday').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmHour').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmMinute').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmSecond').addEventListener('change', () => onAlarmControlChanged());
    $('#alarmSong').addEventListener('change', () => onAlarmControlChanged());
    $('#btnChristmasPreset').addEventListener('click', applyChristmasPreset);
    $('#btnSaveAlarm').addEventListener('click', saveAlarmDraft);
    $('#btnClearAlarm').addEventListener('click', clearSelectedAlarm);

    // 温湿度
    $('#btnGetEnv').addEventListener('click', getEnvNow);
    $('#envIntervalPreset').addEventListener('change', onEnvPresetChange);
    $('#envIntervalInput').addEventListener('input', onEnvIntervalInput);
    $('#btnApplyInterval').addEventListener('click', applyEnvInterval);
    $('#envRange').addEventListener('change', (event) => {
      state.envRange = Number(event.target.value) || 0;
      store.set('envRange', state.envRange);
      renderEnvChart();
    });
    $('#btnExportEnv').addEventListener('click', exportEnvHistory);
    $('#btnClearEnvHistory').addEventListener('click', clearEnvHistory);

    // 灯效
    $('#ledModes').addEventListener('click', (event) => {
      const card = event.target.closest('[data-led-mode]');
      if (card) selectLedMode(Number(card.dataset.ledMode));
    });
    $('#ledSpeed').addEventListener('input', () => onLedSliderInput('speed'));
    $('#ledSpeed').addEventListener('change', onLedControlRelease);
    $('#ledBrightness').addEventListener('input', () => onLedSliderInput('brightness'));
    $('#ledBrightness').addEventListener('change', onLedControlRelease);
    $('#ledColor').addEventListener('input', onLedColorInput);
    $('#ledColor').addEventListener('change', onLedControlRelease);
    $('#btnReloadLed').addEventListener('click', reloadLedFromDevice);
    $('#btnApplyLed').addEventListener('click', () => {
      state.ledDirty = !sameLed(state.ledDraft, state.led);
      queueLedApply({ immediate: true });
    });

    // 日志
    $('#logFilters').addEventListener('click', (event) => {
      const btn = event.target.closest('button[data-filter]');
      if (!btn) return;
      state.logFilter = btn.dataset.filter;
      $$('#logFilters button').forEach((b) => b.classList.toggle('active', b === btn));
      renderLogs();
    });
    $('#logSearch').addEventListener('input', (event) => {
      state.logSearch = event.target.value;
      scheduleLogRender();
    });
    $('#btnClearLogs').addEventListener('click', async () => {
      try {
        await cmd('clear_logs');
        state.logs = [];
        state.logIds = new Set();
        state.logUnread = 0;
        renderLogs();
        renderRecentLogs();
        updateLogUnreadBadge();
      } catch (e) {
        showToast(`清空日志失败：${errorText(e)}`, 'error');
      }
    });

    // 备份与恢复弹窗
    $('#btnDataModal').addEventListener('click', openDataModal);
    $('#btnCloseData').addEventListener('click', closeDataModal);
    $('#dataModal').addEventListener('mousedown', (event) => { if (event.target === $('#dataModal')) closeDataModal(); });
    $('#btnExportBackup').addEventListener('click', exportFullBackup);
    $('#btnPickBackupFile').addEventListener('click', () => $('#backupFileInput').click());
    $('#backupFileInput').addEventListener('change', onBackupFileSelected);
    $('#btnReloadAutosave').addEventListener('click', loadAutosaveIntoPreview);
    $('#btnRestoreBackupToDevice').addEventListener('click', restoreBackupToDevice);

    // 确认弹窗
    $('#btnConfirmOk').addEventListener('click', () => closeConfirm(true));
    $('#btnConfirmCancel').addEventListener('click', () => closeConfirm(false));
    $('#confirmModal').addEventListener('mousedown', (event) => { if (event.target === $('#confirmModal')) closeConfirm(false); });
    document.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape') return;
      if (!$('#confirmModal').classList.contains('hidden')) { closeConfirm(false); return; }
      if (state.blockActive) return;
      if (!$('#scanModal').classList.contains('hidden') && !state.connecting) closeScanModal();
      else if (!$('#dataModal').classList.contains('hidden')) closeDataModal();
    });
    window.addEventListener('beforeunload', () => { stopLocalPreview(); });
  }

  async function registerTauriEvents() {
    if (typeof listen !== 'function') return;
    const bind = async (name, handler) => {
      try { await listen(name, (event) => handler(event?.payload)); }
      catch (e) { console.warn(`listen ${name} failed`, e); }
    };
    await bind('ble://log', (payload) => onLogEvent(payload));
    await bind('ble://env', (payload) => { if (state.connected) ingestEnv(payload, { fromEvent: true }); });
    await bind('ble://disconnected', (payload) => { handleBackendDisconnected(payload || {}); });
    await bind('song://progress', (payload) => onSongProgress(payload));
  }

  // ---------------------------------------------------------------------------
  // 启动
  // ---------------------------------------------------------------------------
  async function boot() {
    initStaticDom();
    bindEvents();
    await registerTauriEvents();
    try { state.appInfo = await invoke('get_app_info'); } catch { state.appInfo = null; }
    try {
      const saved = await invoke('load_autosave_json');
      state.autosave = saved || null;
      if (saved && !state.envHistory.length && Array.isArray(saved.envHistory) && saved.envHistory.length) {
        state.envHistory = saved.envHistory.map((s) => ({
          timestampMs: Number(s.timestampMs), temperature: Number(s.temperature), humidity: Number(s.humidity), valid: true, error: 0,
        })).filter((s) => Number.isFinite(s.timestampMs) && s.timestampMs > 0).slice(-MAX_ENV_HISTORY);
      }
    } catch { state.autosave = null; }
    try {
      const logs = await invoke('get_logs');
      if (Array.isArray(logs)) logs.forEach(pushLog);
    } catch { /* 日志快照加载失败不阻止启动 */ }
    renderAll();
    renderLogs();
    updateLogUnreadBadge();
    requestAnimationFrame(ledPreviewLoop);
    setInterval(tickClock, 1000);
    tickClock();
    if (window.__MUSICBOX_MOCK__) {
      console.info('[MusicBox] 浏览器演示模式：当前数据来自本机模拟桥，不是真实 BLE 设备。');
      const hint = document.createElement('div');
      hint.style.cssText = 'position:fixed;left:50%;bottom:10px;transform:translateX(-50%);z-index:900;padding:4px 11px;border-radius:99px;background:rgba(15,40,40,.82);color:#ffe0a5;font-size:10px;letter-spacing:.04em;pointer-events:none;';
      hint.textContent = '浏览器演示模式 · 模拟设备与协议帧，未连接真实蓝牙';
      document.body.appendChild(hint);
    }
  }

  boot().catch((err) => {
    console.error('MusicBox boot failed', err);
    showToast(`启动界面失败：${errorText(err)}`, 'error', 10000);
  });
})();
