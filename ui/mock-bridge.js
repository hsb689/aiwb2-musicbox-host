/* 浏览器演示桥：仅在不存在 Tauri 运行时（直接用浏览器打开 UI）时启用。
 * Tauri 应用中 window.__TAURI__ 已存在，本文件不会覆盖或参与通信。
 */
(() => {
  'use strict';
  if (window.__TAURI__) return;
  window.__MUSICBOX_MOCK__ = true;

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const clone = (value) => JSON.parse(JSON.stringify(value));
  const pad2 = (n) => String(n).padStart(2, '0');
  const enc = new TextEncoder();
  const hex = (bytes) => bytes.map((b) => b.toString(16).toUpperCase().padStart(2, '0')).join(' ');
  const bytesOf = (...values) => values.flatMap((v) => (Array.isArray(v) ? v : [v]));
  const u16 = (n) => [n & 255, (n >> 8) & 255];
  const u32 = (n) => [n & 255, (n >> 8) & 255, (n >> 16) & 255, (n >> 24) & 255];
  const nowClock = () => {
    const d = new Date();
    return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}.${String(d.getMilliseconds()).padStart(3, '0')}`;
  };

  // 给浏览器演示准备一段历史曲线；不会在 Tauri 环境中执行。
  try {
    if (!localStorage.getItem('aiwb2.mock.seeded')) {
      const history = [];
      const now = Date.now();
      for (let i = 0; i < 42; i += 1) {
        const temp = Math.round(2465 + Math.sin(i * 0.32) * 62 + Math.sin(i * 0.11 + 0.8) * 24);
        const hum = Math.round(5630 + Math.cos(i * 0.25) * 250 + Math.sin(i * 0.09) * 90);
        history.push({ timestampMs: now - (41 - i) * 16000, temperature: temp, humidity: hum, valid: true, error: 0 });
      }
      localStorage.setItem('aiwb2.envHistory', JSON.stringify(history));
      localStorage.setItem('aiwb2.envInterval', '2000');
      localStorage.setItem('aiwb2.envRange', '60');
      localStorage.setItem('aiwb2.mock.seeded', '1');
    }
  } catch { /* 忽略 */ }

  const SERVICE_UUID = '6e400001-b5a3-f393-e0a9-e50e24dcca9e';
  const ADDRESS = 'C8:2E:18:4A:7B:01';
  const builtinSong = () => ({
    name: 'WeWishXmas',
    notes: [
      [523, 320], [523, 180], [523, 340], [0, 120], [523, 300], [523, 180], [523, 340], [0, 140],
      [523, 280], [659, 320], [523, 240], [587, 240], [554, 240], [523, 420], [0, 180],
      [587, 280], [587, 160], [587, 300], [587, 160], [587, 280], [0, 100], [659, 280], [587, 260],
      [554, 260], [523, 260], [523, 260], [494, 260], [523, 520], [0, 220], [659, 320], [784, 520],
    ].map(([freqHz, durationMs]) => ({ freqHz, durationMs })),
  });
  const demoNotes = (pairs) => pairs.map(([freqHz, durationMs]) => ({ freqHz, durationMs }));
  const songs = new Map([
    [0, builtinSong()],
    [1, { name: 'Morning Bell', notes: demoNotes([[659, 180], [784, 180], [880, 360], [784, 180], [659, 180], [587, 360], [659, 180], [523, 520]]) }],
    [2, { name: 'Jingle Bells', notes: demoNotes([[659, 240], [659, 240], [659, 480], [659, 240], [659, 240], [659, 480], [659, 240], [784, 240], [523, 300], [587, 300], [659, 620], [0, 160], [698, 240], [698, 240], [698, 480], [698, 240], [698, 240], [698, 480]]) }],
    [3, { name: '晴天', notes: demoNotes([[523, 360], [659, 240], [784, 240], [880, 480], [784, 240], [659, 240], [587, 360], [659, 240], [784, 360], [880, 240], [1047, 520], [0, 300]]) }],
    [4, { name: 'Silent Night', notes: demoNotes([[659, 360], [659, 220], [784, 560], [659, 360], [659, 220], [784, 560], [659, 220], [784, 220], [1047, 520], [0, 240], [880, 360], [1047, 220], [1175, 560]]) }],
  ]);
  const emptyAlarm = () => ({ enabled: false, repeat: 0, year: 0, month: 0, day: 0, weekday: 0, hour: 0, minute: 0, second: 0, songId: 0 });
  const alarms = Array.from({ length: 16 }, emptyAlarm);
  alarms[0] = { enabled: true, repeat: 1, year: 0, month: 0, day: 0, weekday: 0, hour: 7, minute: 30, second: 0, songId: 1 };
  alarms[1] = { enabled: true, repeat: 2, year: 0, month: 0, day: 0, weekday: 1, hour: 9, minute: 0, second: 0, songId: 2 };
  alarms[2] = { enabled: true, repeat: 3, year: 0, month: 12, day: 25, weekday: 0, hour: 8, minute: 0, second: 0, songId: 0 };
  alarms[3] = { enabled: false, repeat: 0, year: 2027, month: 1, day: 1, weekday: 0, hour: 0, minute: 0, second: 0, songId: 4 };
  let led = { mode: 1, speed: 128, brightness: 30, r: 255, g: 180, b: 80 };
  let envInterval = 2000;
  let connected = false;
  let envTimer = null;
  let envSeq = 0;
  let setAt = 0;
  let setBase = null;
  let play = { playing: false, slot: null, loop: false, index: 0, startedAt: 0, elapsedBase: 0 };
  let playTickTimer = null;

  const listeners = new Map();
  const logs = [];
  let nextLogId = 1;
  function emit(name, payload) {
    const cbs = listeners.get(name);
    if (!cbs) return;
    queueMicrotask(() => cbs.forEach((cb) => { try { cb({ event: name, id: Math.random(), payload }); } catch (e) { console.error(e); } }));
  }
  function pushLog(kind, text, frame = null) {
    const entry = { id: nextLogId++, time: nowClock(), kind, text, hex: frame };
    logs.push(entry);
    if (logs.length > 1200) logs.shift();
    emit('ble://log', entry);
  }
  function tx(label, bytes) { pushLog('tx', `发送 ${label}（${bytes.length} 字节）`, hex(bytes)); }
  function rx(label, bytes) { pushLog('rx', `RX ${bytes.length} 字节`, hex(bytes)); }
  function info(text) { pushLog('info', text); }
  function ensureConnected() {
    if (!connected) throw new Error('尚未连接设备，请先扫描并连接 Ai-WB2-MusicBox');
  }
  function songInfo(slot) {
    if (slot < 0 || slot >= 10) throw new Error('参数无效：歌曲槽越界');
    const s = songs.get(slot);
    return s ? { slot, valid: true, noteCount: s.notes.length, name: s.name } : { slot, valid: false, noteCount: 0, name: '' };
  }
  function ack(opcode, aux = 0, status = 0) { return [0xC0, opcode, status, ...u16(aux), 0]; }
  function envFrame(reading) {
    const temp = reading.temperature < 0 ? reading.temperature + 65536 : reading.temperature;
    return [0xD0, ...u16(temp), ...u16(reading.humidity), reading.valid ? 1 : 0, reading.error];
  }
  function genEnv() {
    envSeq += 1;
    const t = envSeq * 0.34;
    const temp = Math.round(2470 + Math.sin(t) * 72 + Math.sin(t * 0.41) * 26 + Math.cos(t * 1.9) * 6);
    const hum = Math.round(5610 + Math.cos(t * 0.72) * 270 + Math.sin(t * 0.29) * 95);
    return { temperature: temp, humidity: hum, valid: true, error: 0 };
  }
  function emitEnvTick() {
    if (!connected) return;
    const reading = genEnv();
    rx('温湿度周期上报', envFrame(reading));
    emit('ble://env', reading);
  }
  function scheduleEnvTimer() {
    if (envTimer) clearInterval(envTimer);
    envTimer = null;
    if (!connected || envInterval === 0) return;
    envTimer = setInterval(emitEnvTick, envInterval);
  }
  function currentDeviceTime() {
    if (!setBase) return { year: 0, month: 0, day: 0, weekday: 0, hour: 0, minute: 0, second: 0, valid: false };
    const d = new Date(setBase.getTime() + Math.floor((Date.now() - setAt) / 1000) * 1000);
    return {
      year: d.getFullYear(), month: d.getMonth() + 1, day: d.getDate(), weekday: d.getDay(),
      hour: d.getHours(), minute: d.getMinutes(), second: d.getSeconds(), valid: true,
    };
  }
  function timeFrame(t, valid = 1) {
    return [0x82, ...u16(t.year), t.month, t.day, t.weekday, t.hour, t.minute, t.second, valid];
  }
  function infoFrame(slot) {
    const info = songInfo(slot);
    const name = new Array(12).fill(0);
    const bytes = enc.encode(info.name);
    for (let i = 0; i < Math.min(12, bytes.length); i += 1) name[i] = bytes[i];
    return [0xA0, slot, info.valid ? 1 : 0, ...u16(info.noteCount), ...name];
  }
  function alarmFrame(index) {
    const a = alarms[index];
    return [0x90, index, a.enabled ? 1 : 0, a.repeat, ...u16(a.year), a.month, a.day, a.weekday, a.hour, a.minute, a.second, a.songId, 0, 0, 0, 0, 0];
  }
  function validateAlarm(index, a) {
    if (!Number.isInteger(index) || index < 0 || index > 15) throw new Error('参数无效：闹钟索引越界');
    if (!a || !Number.isInteger(a.repeat) || a.repeat < 0 || a.repeat > 3) throw new Error('参数无效：重复类型无效');
    if (a.songId < 0 || a.songId > 9) throw new Error('参数无效：歌曲槽越界');
    if (a.hour > 23 || a.minute > 59 || a.second > 59 || a.weekday > 6 || a.month > 12 || a.day > 31) throw new Error('参数无效：闹钟时间或日期越界');
    if (a.enabled) {
      if (a.repeat === 0 && (a.year < 2000 || a.year > 2099 || a.month < 1 || a.day < 1)) throw new Error('参数无效：单次闹钟日期无效');
      if (a.repeat === 3 && (a.month < 1 || a.day < 1)) throw new Error('参数无效：每年闹钟日期无效');
    }
  }
  function validateLed(c) {
    if (!c || c.mode < 0 || c.mode > 8) throw new Error('参数无效：灯效模式无效');
    if (c.speed < 1 || c.speed > 255) throw new Error('参数无效：灯效速度应为 1~255');
    if (c.brightness < 0 || c.brightness > 100) throw new Error('参数无效：灯效亮度应为 0~100');
    for (const ch of ['r', 'g', 'b']) if (!Number.isInteger(c[ch]) || c[ch] < 0 || c[ch] > 255) throw new Error('参数无效：颜色分量应为 0~255');
  }
  function validateSong(song) {
    if (!song || typeof song.name !== 'string' || enc.encode(song.name).length > 12) throw new Error('参数无效：歌曲名超过 12 字节或缺失');
    if (!Array.isArray(song.notes) || song.notes.length < 1 || song.notes.length > 512) throw new Error('参数无效：歌曲步数应为 1~512');
    for (let i = 0; i < song.notes.length; i += 1) {
      const n = song.notes[i];
      if (!Number.isInteger(n.freqHz) || n.freqHz < 0 || n.freqHz > 20000) throw new Error(`参数无效：第 ${i + 1} 步频率越界`);
      if (!Number.isInteger(n.durationMs) || n.durationMs < 1 || n.durationMs > 30000) throw new Error(`参数无效：第 ${i + 1} 步时长越界`);
    }
  }
  function stopPlayback(quiet = true) {
    play.playing = false; play.slot = null; play.loop = false; play.index = 0; play.elapsedBase = 0;
    if (playTickTimer) { clearTimeout(playTickTimer); playTickTimer = null; }
    if (!quiet) info('已发送 STOP_MUSIC，蜂鸣器静音');
  }
  function schedulePlayTick() {
    if (playTickTimer) clearTimeout(playTickTimer);
    if (!play.playing) return;
    playTickTimer = setTimeout(() => {
      playTickTimer = null;
      const song = songs.get(play.slot);
      if (!play.playing || !song || !connected) { stopPlayback(true); return; }
      const elapsed = play.elapsedBase + (Date.now() - play.startedAt);
      let total = 0;
      for (const n of song.notes) total += n.durationMs;
      if (elapsed >= total) {
        if (play.loop) {
          const wrapped = elapsed % total;
          play.elapsedBase = wrapped; play.startedAt = Date.now(); play.index = 0;
          let acc = 0;
          for (let i = 0; i < song.notes.length; i += 1) { if (wrapped < acc + song.notes[i].durationMs) { play.index = i; break; } acc += song.notes[i].durationMs; }
        } else {
          stopPlayback(true);
          return;
        }
      } else {
        let acc = 0, idx = 0;
        for (let i = 0; i < song.notes.length; i += 1) { if (elapsed < acc + song.notes[i].durationMs) { idx = i; break; } acc += song.notes[i].durationMs; }
        play.index = idx;
      }
      schedulePlayTick();
    }, 180);
  }
  function playStatus() {
    if (!play.playing) return { playing: false, slot: null, loopEnabled: false, currentIndex: 0, totalNotes: 0, currentFreqHz: 0 };
    const song = songs.get(play.slot);
    const note = song?.notes[play.index] || { freqHz: 0 };
    return { playing: true, slot: play.slot, loopEnabled: play.loop, currentIndex: play.index, totalNotes: song?.notes.length || 0, currentFreqHz: note.freqHz };
  }
  function startPlayback(slot, loop) {
    const song = songs.get(slot);
    if (!song) throw new Error('设备返回错误 SLOT_EMPTY (0x04)：歌曲槽为空或无有效歌曲');
    if (playTickTimer) clearTimeout(playTickTimer);
    play = { playing: true, slot, loop: !!loop, index: 0, elapsedBase: 0, startedAt: Date.now() };
    schedulePlayTick();
    info(`开始播放槽 ${slot}（${loop ? '循环' : '单次'}，${song.notes.length} 步）`);
    return song.notes.length;
  }
  function songJson(slot, song) { return `{\n  "format": "aiwb2-song-v1",\n  "name": ${JSON.stringify(song.name)},\n  "notes": [\n${song.notes.map((n) => `    { "freq_hz": ${n.freqHz}, "duration_ms": ${n.durationMs} }`).join(',\n')}\n  ]\n}`; }
  function parseImportSong(fileName, content) {
    const stem = fileName.replace(/^.*[\\/]/, '').replace(/\.[^.]+$/, '');
    const fit = (text, fallback) => {
      let out = '';
      for (const ch of text || '') { if (enc.encode(out + ch).length > 12) break; out += ch; }
      return out.trim() || fallback;
    };
    const trimmed = content.replace(/^\uFEFF/, '').trim();
    if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
      let data;
      try { data = JSON.parse(trimmed); } catch (e) { throw new Error(`JSON 解析失败：${e.message}`); }
      const rawNotes = Array.isArray(data) ? data : (data.notes || data.steps);
      if (!Array.isArray(rawNotes) || !rawNotes.length) throw new Error('导入的歌曲没有音符');
      const name = Array.isArray(data) ? fit(stem, 'Imported') : String(data.name || data.title || fit(stem, 'Imported'));
      if (enc.encode(name).length > 12) throw new Error('参数无效：歌曲名超过 12 字节上限');
      const notes = rawNotes.map((n, i) => ({ freqHz: Number(n.freqHz ?? n.freq_hz ?? n.freq), durationMs: Number(n.durationMs ?? n.duration_ms ?? n.dur ?? n.duration) }));
      const song = { name, notes };
      validateSong(song);
      return song;
    }
    const notes = [];
    let first = true;
    for (const rawLine of trimmed.split(/\r?\n/)) {
      const line = rawLine.trim();
      if (!line || line.startsWith('#') || line.startsWith('//')) continue;
      const cells = line.split(/[,;\t]/).map((s) => s.trim());
      if (first) { first = false; if (/freq|dur/i.test(line)) continue; }
      if (cells.length < 2) throw new Error('CSV 每行至少需要 freq_hz 和 duration_ms 两列');
      const freq = Number(cells[0]), dur = Number(cells[1]);
      if (!Number.isInteger(freq) || !Number.isInteger(dur)) throw new Error('CSV 音符字段必须是整数');
      notes.push({ freqHz: freq, durationMs: dur });
    }
    const song = { name: fit(stem, 'Imported'), notes };
    validateSong(song);
    return song;
  }
  function validateBackup(b) {
    if (!b || b.formatVersion !== 1) throw new Error('不支持的备份格式版本（当前仅支持 1）');
    if (!Array.isArray(b.alarms) || b.alarms.length !== 16) throw new Error('备份中闹钟应有 16 个');
    if (!Array.isArray(b.songs) || b.songs.length > 10) throw new Error('备份中歌曲数超过 10 个槽位');
    validateLed(b.led);
    if (!Number.isInteger(b.envIntervalMs) || !(b.envIntervalMs === 0 || (b.envIntervalMs >= 500 && b.envIntervalMs <= 86400000))) throw new Error('备份中温湿度周期无效');
    for (const s of b.songs) {
      if (s.slot < 0 || s.slot > 9) throw new Error('备份中歌曲槽越界');
      validateSong(s);
    }
    b.alarms.forEach((a, i) => validateAlarm(i, a));
    return b;
  }

  try {
    info('Ai-WB2 MusicBox 控制台 v1.4.0 已启动（浏览器演示桥）');
    info('本机导出目录：C:\\Users\\Demo\\Documents\\AiWB2-MusicBox');
  } catch { /* ignore */ }

  async function invoke(command, args = {}) {
    switch (command) {
      case 'get_app_info':
        return { version: '1.4.0-demo', exportDir: 'C:\\Users\\Demo\\Documents\\AiWB2-MusicBox', backupPath: 'C:\\Users\\Demo\\AppData\\Roaming\\com.aiwb2.musicbox\\backup.json', deviceName: 'Ai-WB2-MusicBox', serviceUuid: SERVICE_UUID };
      case 'get_logs': return clone(logs);
      case 'clear_logs': logs.length = 0; nextLogId = 1; info('日志已清空'); return null;
      case 'connection_status': return { connected, address: connected ? ADDRESS : null, name: connected ? 'Ai-WB2-MusicBox' : null };
      case 'scan_devices': {
        info('开始扫描 Ai-WB2-MusicBox（演示桥，约 0.9 秒）…');
        await sleep(900);
        info('扫描结束，发现 1 台目标设备');
        return [{ address: ADDRESS, name: 'Ai-WB2-MusicBox', rssi: -47 }];
      }
      case 'connect_device': {
        if (args.address !== ADDRESS) throw new Error(`未找到设备 ${args.address}`);
        await sleep(480);
        connected = true;
        if (!setBase) { setBase = new Date(); setAt = Date.now(); }
        info('GATT 服务已发现，Notify 已订阅（CCC=0x0001）');
        info(`已连接 Ai-WB2-MusicBox（${ADDRESS}）`);
        scheduleEnvTimer();
        return { address: ADDRESS, name: 'Ai-WB2-MusicBox' };
      }
      case 'disconnect_device': {
        const was = connected;
        stopPlayback(true);
        connected = false;
        scheduleEnvTimer();
        if (was) {
          info(`已断开与 Ai-WB2-MusicBox（${ADDRESS}）的连接`);
          emit('ble://disconnected', { address: ADDRESS, manual: true, reason: '用户主动断开' });
        }
        return null;
      }
      case 'sync_time': {
        ensureConnected();
        setBase = new Date(); setAt = Date.now();
        const d = new Date();
        const t = { year: d.getFullYear(), month: d.getMonth() + 1, day: d.getDate(), weekday: d.getDay(), hour: d.getHours(), minute: d.getMinutes(), second: d.getSeconds(), valid: true };
        const frame = [0x01, ...u16(t.year), t.month, t.day, t.weekday, t.hour, t.minute, t.second];
        await sleep(45);
        tx('SET_TIME', frame); await sleep(25); rx('ACK', ack(0x01));
        tx('GET_TIME', [0x02]); await sleep(25); const cur = currentDeviceTime(); rx('EVT_TIME', timeFrame(cur)); 
        info(`对时成功，设备时间 ${cur.year}-${pad2(cur.month)}-${pad2(cur.day)} ${pad2(cur.hour)}:${pad2(cur.minute)}:${pad2(cur.second)}（星期 ${cur.weekday}）`);
        return cur;
      }
      case 'get_time': {
        ensureConnected(); tx('GET_TIME', [0x02]); await sleep(35); const t = currentDeviceTime(); rx('EVT_TIME', timeFrame(t, t.valid ? 1 : 0)); return t;
      }
      case 'get_led': {
        ensureConnected(); tx('GET_LED', [0x41]); await sleep(35); rx('EVT_LED', [0xD1, led.mode, led.speed, led.brightness, led.r, led.g, led.b]); return clone(led);
      }
      case 'set_led': {
        ensureConnected(); validateLed(args.config); await sleep(120);
        tx('SET_LED', [0x40, args.config.mode, args.config.speed, args.config.brightness, args.config.r, args.config.g, args.config.b]); await sleep(120); rx('ACK', ack(0x40)); led = clone(args.config); return null;
      }
      case 'set_env_interval': {
        ensureConnected(); const v = Number(args.intervalMs);
        if (!Number.isInteger(v) || !(v === 0 || (v >= 500 && v <= 86400000))) throw new Error('参数无效：上报周期应为 0 或 500~86,400,000 ms');
        tx('SET_ENV_INTERVAL', [0x30, ...u32(v)]); await sleep(90); rx('ACK', ack(0x30, v & 0xFFFF)); envInterval = v; scheduleEnvTimer(); info(`温湿度上报周期设为 ${v} ms`); return null;
      }
      case 'get_env': {
        ensureConnected(); tx('GET_ENV', [0x31]); await sleep(65); const reading = genEnv(); const frame = envFrame(reading); rx('EVT_ENV', frame); emit('ble://env', reading); return reading;
      }
      case 'get_alarm': {
        ensureConnected(); const i = Number(args.index); if (i < 0 || i > 15) throw new Error('参数无效：闹钟索引越界');
        tx('GET_ALARM', [0x11, i]); await sleep(32); rx('EVT_ALARM', alarmFrame(i)); return clone(alarms[i]);
      }
      case 'set_alarm': {
        ensureConnected(); const i = Number(args.index); validateAlarm(i, args.alarm);
        tx('SET_ALARM', [0x10, i, args.alarm.enabled ? 1 : 0, args.alarm.repeat, ...u16(args.alarm.year), args.alarm.month, args.alarm.day, args.alarm.weekday, args.alarm.hour, args.alarm.minute, args.alarm.second, args.alarm.songId, 0, 0, 0, 0, 0]);
        await sleep(160); alarms[i] = clone(args.alarm); rx('ACK', ack(0x10, i)); return null;
      }
      case 'get_song_info': {
        ensureConnected(); const slot = Number(args.slot); tx('GET_SONG_INFO', [0x20, slot]); await sleep(30); const info = songInfo(slot); rx('EVT_SONG_INFO', infoFrame(slot)); return info;
      }
      case 'read_song': {
        ensureConnected(); const slot = Number(args.slot); const info = songInfo(slot);
        if (!info.valid) throw new Error('设备返回错误 SLOT_EMPTY (0x04)：歌曲槽为空或无有效歌曲');
        pushLog('info', `读取槽 ${slot}：“${info.name}” ${info.noteCount} 步`);
        const song = songs.get(slot);
        for (let start = 0; start < song.notes.length; start += 4) {
          const chunk = song.notes.slice(start, start + 4);
          tx('SONG_READ', [0x21, slot, ...u16(start)]); await sleep(24);
          rx('EVT_SONG_DATA', [0xA1, slot, ...u16(start), ...chunk.flatMap((n) => [...u16(n.freqHz), ...u16(n.durationMs)])]);
        }
        return clone(song);
      }
      case 'upload_song': {
        ensureConnected(); const slot = Number(args.slot); validateSong(args.song);
        if (play.playing && play.slot === slot) { stopPlayback(true); tx('STOP_MUSIC', [0x51]); await sleep(30); rx('ACK', ack(0x51)); }
        const total = args.song.notes.length;
        const progress = (sent, attempt, stage, message) => emit('song://progress', { slot, sent, total, attempt, stage, message });
        info(`开始向槽 ${slot} 上传歌曲“${args.song.name}”：${total} 步（第 1/2 次）`);
        progress(0, 1, 'begin', '正在擦除槽位并开始上传…');
        tx('SONG_BEGIN', [0x22, slot, ...u16(total), ...Array.from(enc.encode(args.song.name)).concat(new Array(12).fill(0)).slice(0, 12)]); await sleep(150); rx('ACK', ack(0x22));
        for (let start = 0; start < total; start += 4) {
          const chunk = args.song.notes.slice(start, start + 4);
          tx('SONG_DATA', [0x23, slot, ...u16(start), ...chunk.flatMap((n) => [...u16(n.freqHz), ...u16(n.durationMs)])]); await sleep(45);
          rx('ACK', ack(0x23, start + chunk.length));
          progress(start + chunk.length, 1, 'data', '正在分块写入音符…');
        }
        progress(total, 1, 'commit', '正在提交并校验歌曲…'); tx('SONG_COMMIT', [0x24, slot]); await sleep(100); rx('ACK', ack(0x24, total));
        progress(total, 1, 'verify', '正在核对名称与音符数…'); await sleep(35);
        songs.set(slot, clone(args.song));
        info(`槽 ${slot} 上传成功：“${args.song.name}” ${total} 步，已读回校验`);
        progress(total, 1, 'done', '上传并校验成功');
        return songInfo(slot);
      }
      case 'delete_song': {
        ensureConnected(); const slot = Number(args.slot); if (play.playing && play.slot === slot) { stopPlayback(true); tx('STOP_MUSIC', [0x51]); await sleep(25); rx('ACK', ack(0x51)); }
        tx('SONG_DELETE', [0x25, slot]); await sleep(130); rx('ACK', ack(0x25));
        if (slot === 0) songs.set(0, builtinSong()); else songs.delete(slot);
        info(`已删除歌曲槽 ${slot}`); return null;
      }
      case 'play_song': {
        ensureConnected(); const slot = Number(args.slot); tx('PLAY_SONG', [0x50, slot, args.loopEnabled ? 1 : 0]); await sleep(50);
        const n = startPlayback(slot, args.loopEnabled); rx('ACK', ack(0x50, n)); return n;
      }
      case 'stop_music': {
        ensureConnected(); tx('STOP_MUSIC', [0x51]); await sleep(35); stopPlayback(true); rx('ACK', ack(0x51)); info('已发送 STOP_MUSIC，蜂鸣器静音'); return null;
      }
      case 'get_play_status': {
        ensureConnected(); tx('GET_PLAY_STATUS', [0x52]); await sleep(28); const s = playStatus(); rx('EVT_PLAY_STATUS', [0xD2, s.playing ? 1 : 0, s.playing ? s.slot : 0xFF, s.loopEnabled ? 1 : 0, ...u16(s.currentIndex), ...u16(s.totalNotes), ...u16(s.currentFreqHz)]); return s;
      }
      case 'import_song_file': {
        await sleep(80); const song = parseImportSong(args.fileName || 'song.json', args.content || ''); info(`导入解析：${args.fileName}（${song.notes.length} 步）`); return song;
      }
      case 'import_music_file': {
        // 浏览器演示桥不做真实音频解码 / 音高检测；真实 EXE 由 Rust 后端完成解析。
        await sleep(420);
        const fileName = String(args.fileName || 'Music.mp3').replace(/^.*[\\/]/, '');
        const dot = fileName.lastIndexOf('.');
        const ext = dot >= 0 ? fileName.slice(dot + 1).toLowerCase() : '';
        let stem = dot > 0 ? fileName.slice(0, dot) : fileName;
        let fitted = '';
        for (const ch of stem || '') { if (enc.encode(fitted + ch).length > 12) break; fitted += ch; }
        const name = fitted.trim() || 'Music';
        const pattern = [[523, 300], [659, 300], [784, 300], [659, 300], [523, 300], [0, 150], [587, 300], [698, 300], [880, 300], [784, 600], [659, 300], [587, 300], [523, 600], [0, 120], [659, 300], [523, 600]];
        const song = { name, notes: demoNotes(pattern) };
        validateSong(song);
        const isMidi = ext === 'mid' || ext === 'midi';
        const source = isMidi ? 'MIDI' : `${ext ? ext.toUpperCase() : 'AUDIO'} 音频`;
        const summary = `演示模式：已模拟从 ${source}提取 ${song.notes.length} 步单音主旋律（真实 EXE 会解析所选文件本身）`;
        pushLog('info', `导入音乐文件（演示）：${fileName} → ${song.notes.length} 步草稿`);
        return { song, source, summary, originalNoteCount: song.notes.length, stepCount: song.notes.length, truncated: false, transposedSemitones: 0, simplified: false, sourceDurationMs: song.notes.reduce((sum, n) => sum + n.durationMs, 0), stepMs: 0 };
      }
      case 'export_song': {
        validateSong(args.song); await sleep(45); const ext = args.asCsv ? 'csv' : 'json'; const content = args.asCsv
          ? `freq_hz,duration_ms\n${args.song.notes.map((n) => `${n.freqHz},${n.durationMs}`).join('\n')}\n` : songJson(args.slot, args.song);
        const path = `C:\\Users\\Demo\\Documents\\AiWB2-MusicBox\\song-${pad2(args.slot + 1)}-demo.${ext}`;
        info(`已导出歌曲（演示）：${content.length} 字节 → ${path}`); return path;
      }
      case 'export_env_history_csv': {
        if (!Array.isArray(args.history) || args.history.length > 5000) throw new Error('环境历史数据无效');
        await sleep(50); const path = `C:\\Users\\Demo\\Documents\\AiWB2-MusicBox\\env-history-demo.csv`; info(`已导出环境历史 ${args.history.length} 条（演示）→ ${path}`); return path;
      }
      case 'export_backup_json': {
        const b = validateBackup(args.backup); await sleep(80); const stamp = new Date().toISOString().replace(/[-:T]/g, '').slice(0, 14);
        const copy = clone(b); copy.exportedAt = new Date().toISOString();
        try { localStorage.setItem('aiwb2.mock.autosave', JSON.stringify(copy)); } catch { /* ignore */ }
        const path = `C:\\Users\\Demo\\Documents\\AiWB2-MusicBox\\aiwb2-backup-${stamp}.json`; info(`已导出备份（演示）：${path}`); return path;
      }
      case 'save_autosave_json': {
        validateBackup(args.backup); try { localStorage.setItem('aiwb2.mock.autosave', JSON.stringify(args.backup)); } catch { /* ignore */ } return null;
      }
      case 'load_autosave_json': {
        try { const raw = localStorage.getItem('aiwb2.mock.autosave'); return raw ? validateBackup(JSON.parse(raw)) : null; } catch { return null; }
      }
      case 'parse_backup_file': {
        let b; try { b = JSON.parse(args.content); } catch (e) { throw new Error(`备份 JSON 解析失败：${e.message}`); }
        return validateBackup(b);
      }
      default: throw new Error(`演示桥不支持命令：${command}`);
    }
  }

  window.__TAURI__ = {
    core: { invoke },
    event: {
      async listen(name, callback) {
        if (!listeners.has(name)) listeners.set(name, new Set());
        listeners.get(name).add(callback);
        return () => listeners.get(name)?.delete(callback);
      },
      async once(name, callback) {
        const off = await this.listen(name, (event) => { off(); callback(event); });
        return off;
      },
    },
  };
  // 仅供浏览器演示模式的自动化截图 / 调试：注入一条模拟 Notify 事件。
  window.__MUSICBOX_MOCK_EMIT__ = emit;
})();
