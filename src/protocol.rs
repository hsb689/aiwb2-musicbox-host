//! Ai-WB2 MusicBox BLE 协议：操作码、数据模型、编码与解码。
//!
//! 所有多字节整数均为小端序。这里不依赖 BLE 或 Tauri，便于单元测试。

use chrono::{Datelike, Local, Timelike};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const DEVICE_NAME: &str = "Ai-WB2-MusicBox";
pub const SERVICE_UUID_STR: &str = "6e400001-b5a3-f393-e0a9-e50e24dcca9e";
pub const WRITE_UUID_STR: &str = "6e400002-b5a3-f393-e0a9-e50e24dcca9e";
pub const NOTIFY_UUID_STR: &str = "6e400003-b5a3-f393-e0a9-e50e24dcca9e";

pub const SERVICE_UUID: Uuid = Uuid::from_u128(0x6e400001_b5a3_f393_e0a9_e50e24dcca9e);
pub const WRITE_UUID: Uuid = Uuid::from_u128(0x6e400002_b5a3_f393_e0a9_e50e24dcca9e);
pub const NOTIFY_UUID: Uuid = Uuid::from_u128(0x6e400003_b5a3_f393_e0a9_e50e24dcca9e);

pub const SONG_SLOTS: usize = 10;
pub const ALARM_SLOTS: usize = 16;
pub const MAX_NOTES: usize = 512;
pub const MAX_NAME_BYTES: usize = 12;
pub const MAX_FREQ_HZ: u16 = 20_000;
pub const MIN_DURATION_MS: u16 = 1;
pub const MAX_DURATION_MS: u16 = 30_000;
pub const MAX_CHUNK_NOTES: usize = 4;
pub const COMMAND_TIMEOUT_MS: u64 = 2_000;
pub const ENV_MIN_INTERVAL_MS: u32 = 500;
pub const ENV_MAX_INTERVAL_MS: u32 = 86_400_000;
#[allow(dead_code)]
pub const ENV_DEFAULT_INTERVAL_MS: u32 = 2_000;

pub const OP_SET_TIME: u8 = 0x01;
pub const OP_GET_TIME: u8 = 0x02;
pub const OP_SET_ALARM: u8 = 0x10;
pub const OP_GET_ALARM: u8 = 0x11;
pub const OP_GET_SONG_INFO: u8 = 0x20;
pub const OP_SONG_READ: u8 = 0x21;
pub const OP_SONG_BEGIN: u8 = 0x22;
pub const OP_SONG_DATA: u8 = 0x23;
pub const OP_SONG_COMMIT: u8 = 0x24;
pub const OP_SONG_DELETE: u8 = 0x25;
pub const OP_SET_ENV_INTERVAL: u8 = 0x30;
pub const OP_GET_ENV: u8 = 0x31;
pub const OP_SET_LED: u8 = 0x40;
pub const OP_GET_LED: u8 = 0x41;
pub const OP_PLAY_SONG: u8 = 0x50;
pub const OP_STOP_MUSIC: u8 = 0x51;
pub const OP_GET_PLAY_STATUS: u8 = 0x52;

pub const EVT_ACK: u8 = 0xC0;
pub const EVT_TIME: u8 = 0x82;
pub const EVT_ALARM: u8 = 0x90;
pub const EVT_SONG_INFO: u8 = 0xA0;
pub const EVT_SONG_DATA: u8 = 0xA1;
pub const EVT_ENV: u8 = 0xD0;
pub const EVT_LED: u8 = 0xD1;
pub const EVT_PLAY_STATUS: u8 = 0xD2;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("数据包长度错误：{0}")]
    BadLength(String),
    #[error("参数无效：{0}")]
    BadParam(String),
    #[error("协议响应异常：{0}")]
    Unexpected(String),
    #[error("设备返回错误 {status_name} (0x{status:02X})：{detail}")]
    DeviceError {
        status: u8,
        status_name: &'static str,
        detail: &'static str,
    },
}

pub fn status_description(status: u8) -> &'static str {
    match status {
        0x00 => "OK：成功",
        0x01 => "BAD_LENGTH：包长度不够或错误",
        0x02 => "BAD_PARAM：参数越界",
        0x03 => "TIME_NOT_SET：时间未同步",
        0x04 => "SLOT_EMPTY：歌曲槽为空或无有效歌曲",
        0x05 => "FLASH_ERROR：内部 Flash 擦除 / 写入 / 读取失败",
        0x06 => "BUSY：设备忙",
        0x07 => "SEQUENCE_ERROR：歌曲上传顺序或音符序号错误",
        0x08 => "UNSUPPORTED：固件不支持该操作",
        _ => "未知状态",
    }
}

pub fn status_name(status: u8) -> &'static str {
    match status {
        0x00 => "OK",
        0x01 => "BAD_LENGTH",
        0x02 => "BAD_PARAM",
        0x03 => "TIME_NOT_SET",
        0x04 => "SLOT_EMPTY",
        0x05 => "FLASH_ERROR",
        0x06 => "BUSY",
        0x07 => "SEQUENCE_ERROR",
        0x08 => "UNSUPPORTED",
        _ => "UNKNOWN",
    }
}

fn device_error(status: u8) -> ProtocolError {
    ProtocolError::DeviceError {
        status,
        status_name: status_name(status),
        detail: status_description(status),
    }
}

fn expect_exact(data: &[u8], expected: usize, what: &str) -> Result<(), ProtocolError> {
    if data.len() != expected {
        return Err(ProtocolError::BadLength(format!(
            "{what}应为 {expected} 字节，实际收到 {} 字节",
            data.len()
        )));
    }
    Ok(())
}

fn expect_event(data: &[u8], event: u8, what: &str) -> Result<(), ProtocolError> {
    match data.first() {
        Some(&b) if b == event => Ok(()),
        Some(&b) => Err(ProtocolError::Unexpected(format!(
            "{what}的事件码应为 0x{event:02X}，实际为 0x{b:02X}"
        ))),
        None => Err(ProtocolError::BadLength(format!("{what}为空包"))),
    }
}

fn ensure_slot(slot: u8) -> Result<(), ProtocolError> {
    if (slot as usize) < SONG_SLOTS {
        Ok(())
    } else {
        Err(ProtocolError::BadParam(format!(
            "歌曲槽 {slot} 越界，应在 0~9"
        )))
    }
}

fn ensure_alarm_slot(index: u8) -> Result<(), ProtocolError> {
    if (index as usize) < ALARM_SLOTS {
        Ok(())
    } else {
        Err(ProtocolError::BadParam(format!(
            "闹钟索引 {index} 越界，应在 0~15"
        )))
    }
}

/// 解析固定 6 字节 ACK。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ack {
    pub opcode: u8,
    pub status: u8,
    pub aux: u16,
}

impl Ack {
    pub fn decode(data: &[u8]) -> Result<Self, ProtocolError> {
        expect_exact(data, 6, "ACK ")?;
        expect_event(data, EVT_ACK, "ACK ")?;
        Ok(Self {
            opcode: data[1],
            status: data[2],
            aux: u16::from_le_bytes([data[3], data[4]]),
        })
    }

    pub fn ok(self) -> Result<u16, ProtocolError> {
        if self.status == 0 {
            Ok(self.aux)
        } else {
            Err(device_error(self.status))
        }
    }
}

// ---------------------------------------------------------------------------
// 时间
// ---------------------------------------------------------------------------

pub fn is_leap_year(year: u16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn validate_date(year: u16, month: u8, day: u8, label: &str) -> Result<(), ProtocolError> {
    let max_day = days_in_month(year, month);
    if max_day == 0 {
        return Err(ProtocolError::BadParam(format!(
            "{label}月份 {month} 无效，应在 1~12"
        )));
    }
    if day == 0 || day > max_day {
        return Err(ProtocolError::BadParam(format!(
            "{label}{year}-{month:02} 的日期 {day} 无效，应在 1~{max_day}"
        )));
    }
    Ok(())
}

fn validate_clock_fields(
    hour: u8,
    minute: u8,
    second: u8,
    label: &str,
) -> Result<(), ProtocolError> {
    if hour > 23 {
        return Err(ProtocolError::BadParam(format!("{label}小时 {hour} 越界")));
    }
    if minute > 59 {
        return Err(ProtocolError::BadParam(format!("{label}分钟 {minute} 越界")));
    }
    if second > 59 {
        return Err(ProtocolError::BadParam(format!("{label}秒 {second} 越界")));
    }
    Ok(())
}

/// 设备本地日历时间。`valid` 只在 GET_TIME 响应中有效。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeviceTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    /// 0=周日，1=周一，…，6=周六。
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub valid: bool,
}

impl DeviceTime {
    pub fn now_local() -> Result<Self, ProtocolError> {
        let now = Local::now();
        let year = now.year();
        if !(2000..=2099).contains(&year) {
            return Err(ProtocolError::BadParam(format!(
                "本机年份 {year} 超出协议支持的 2000~2099"
            )));
        }
        Ok(Self {
            year: year as u16,
            month: now.month() as u8,
            day: now.day() as u8,
            weekday: now.weekday().num_days_from_sunday() as u8,
            hour: now.hour() as u8,
            minute: now.minute() as u8,
            second: now.second() as u8,
            valid: true,
        })
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(2000..=2099).contains(&self.year) {
            return Err(ProtocolError::BadParam(format!(
                "年份 {} 应在 2000~2099",
                self.year
            )));
        }
        validate_date(self.year, self.month, self.day, "对时日期")?;
        if self.weekday > 6 {
            return Err(ProtocolError::BadParam(format!(
                "星期 {} 越界，应在 0~6（0=周日）",
                self.weekday
            )));
        }
        validate_clock_fields(self.hour, self.minute, self.second, "对时时间")
    }

    /// 编码 SET_TIME，固定 9 字节。
    pub fn encode_set(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let [y_lo, y_hi] = self.year.to_le_bytes();
        Ok(vec![
            OP_SET_TIME,
            y_lo,
            y_hi,
            self.month,
            self.day,
            self.weekday,
            self.hour,
            self.minute,
            self.second,
        ])
    }

    /// 解码 EVT_TIME，固定 10 字节。
    pub fn decode_event(data: &[u8]) -> Result<Self, ProtocolError> {
        expect_exact(data, 10, "EVT_TIME ")?;
        expect_event(data, EVT_TIME, "EVT_TIME ")?;
        let valid = match data[9] {
            0 => false,
            1 => true,
            other => {
                return Err(ProtocolError::BadParam(format!(
                    "EVT_TIME.valid 应为 0 或 1，实际为 {other}"
                )))
            }
        };
        Ok(Self {
            year: u16::from_le_bytes([data[1], data[2]]),
            month: data[3],
            day: data[4],
            weekday: data[5],
            hour: data[6],
            minute: data[7],
            second: data[8],
            valid,
        })
    }
}

// ---------------------------------------------------------------------------
// 闹钟
// ---------------------------------------------------------------------------

pub const REPEAT_ONCE: u8 = 0;
#[allow(dead_code)]
pub const REPEAT_DAILY: u8 = 1;
pub const REPEAT_WEEKLY: u8 = 2;
pub const REPEAT_YEARLY: u8 = 3;

/// 一条闹钟配置。禁用时各字段保留也无妨；启用时按 repeat 严格校验。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Alarm {
    pub enabled: bool,
    /// 0=单次，1=每天，2=每周，3=每年。
    pub repeat: u8,
    /// 仅单次使用（每年 / 每周 / 每天可填 0）。
    pub year: u16,
    pub month: u8,
    pub day: u8,
    /// 仅每周使用；0=周日…6=周六。
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub song_id: u8,
}

impl Alarm {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.repeat > REPEAT_YEARLY {
            return Err(ProtocolError::BadParam(format!(
                "重复类型 {} 无效，应在 0~3",
                self.repeat
            )));
        }
        if self.weekday > 6 {
            return Err(ProtocolError::BadParam(format!(
                "星期 {} 越界，应在 0~6",
                self.weekday
            )));
        }
        validate_clock_fields(self.hour, self.minute, self.second, "闹钟")?;
        if self.song_id as usize >= SONG_SLOTS {
            return Err(ProtocolError::BadParam(format!(
                "歌曲槽 {} 越界，应在 0~9",
                self.song_id
            )));
        }
        if self.month > 12 {
            return Err(ProtocolError::BadParam(format!(
                "月份 {} 越界，应在 1~12",
                self.month
            )));
        }
        if self.day > 31 {
            return Err(ProtocolError::BadParam(format!(
                "日期 {} 越界，应在 1~31",
                self.day
            )));
        }
        if self.enabled {
            match self.repeat {
                REPEAT_ONCE => {
                    if !(2000..=2099).contains(&self.year) {
                        return Err(ProtocolError::BadParam(format!(
                            "单次闹钟年份 {} 应在 2000~2099",
                            self.year
                        )));
                    }
                    validate_date(self.year, self.month, self.day, "单次闹钟")?;
                }
                REPEAT_WEEKLY => {
                    if self.weekday > 6 {
                        return Err(ProtocolError::BadParam(
                            "每周闹钟的星期应在 0~6".to_string(),
                        ));
                    }
                }
                REPEAT_YEARLY => {
                    // 2 月 29 日允许存在；是否触发由固件按当年天数决定。
                    validate_date(2024, self.month, self.day, "每年闹钟")?;
                }
                _ => {}
            }
        } else if self.month != 0 || self.day != 0 {
            // 禁用项只要保持在宽松范围即可；真正启用时再做严格日期校验。
            if self.month == 0 || self.day == 0 {
                return Err(ProtocolError::BadParam(
                    "禁用的闹钟日期只能同时填 0 或同时填写有效月日".to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn encode_body(&self) -> Result<[u8; 16], ProtocolError> {
        self.validate()?;
        let mut body = [0u8; 16];
        body[0] = u8::from(self.enabled);
        body[1] = self.repeat;
        body[2..4].copy_from_slice(&self.year.to_le_bytes());
        body[4] = self.month;
        body[5] = self.day;
        body[6] = self.weekday;
        body[7] = self.hour;
        body[8] = self.minute;
        body[9] = self.second;
        body[10] = self.song_id;
        Ok(body)
    }

    pub fn decode_body(data: &[u8]) -> Result<Self, ProtocolError> {
        expect_exact(data, 16, "闹钟数据")?;
        let enabled = match data[0] {
            0 => false,
            1 => true,
            other => {
                return Err(ProtocolError::BadParam(format!(
                    "闹钟 enabled 应为 0 或 1，实际为 {other}"
                )))
            }
        };
        let alarm = Self {
            enabled,
            repeat: data[1],
            year: u16::from_le_bytes([data[2], data[3]]),
            month: data[4],
            day: data[5],
            weekday: data[6],
            hour: data[7],
            minute: data[8],
            second: data[9],
            song_id: data[10],
        };
        alarm.validate()?;
        Ok(alarm)
    }

    pub fn encode_set(&self, index: u8) -> Result<Vec<u8>, ProtocolError> {
        ensure_alarm_slot(index)?;
        let body = self.encode_body()?;
        let mut out = Vec::with_capacity(18);
        out.push(OP_SET_ALARM);
        out.push(index);
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// 解码 EVT_ALARM / SET_ALARM 风格的 `[0x90, index, alarm[16]]`。
    pub fn decode_event(data: &[u8]) -> Result<(u8, Self), ProtocolError> {
        expect_exact(data, 18, "EVT_ALARM ")?;
        expect_event(data, EVT_ALARM, "EVT_ALARM ")?;
        ensure_alarm_slot(data[1])?;
        Ok((data[1], Self::decode_body(&data[2..18])?))
    }
}

// ---------------------------------------------------------------------------
// 歌曲
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// 0 表示休止，其余 1~20000 Hz。
    pub freq_hz: u16,
    /// 1~30000 ms。
    pub duration_ms: u16,
}

impl Note {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.freq_hz > MAX_FREQ_HZ {
            return Err(ProtocolError::BadParam(format!(
                "音符频率 {} Hz 越界，应在 0~{MAX_FREQ_HZ}",
                self.freq_hz
            )));
        }
        if self.duration_ms < MIN_DURATION_MS || self.duration_ms > MAX_DURATION_MS {
            return Err(ProtocolError::BadParam(format!(
                "音符时长 {} ms 越界，应在 {MIN_DURATION_MS}~{MAX_DURATION_MS}",
                self.duration_ms
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    pub name: String,
    pub notes: Vec<Note>,
}

impl Song {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_name(&self.name)?;
        if self.notes.is_empty() {
            return Err(ProtocolError::BadParam("歌曲至少需要 1 个音符".to_string()));
        }
        if self.notes.len() > MAX_NOTES {
            return Err(ProtocolError::BadParam(format!(
                "歌曲有 {} 步，超过上限 {MAX_NOTES}",
                self.notes.len()
            )));
        }
        for (i, note) in self.notes.iter().enumerate() {
            note.validate()
                .map_err(|e| ProtocolError::BadParam(format!("第 {} 步：{e}", i + 1)))?;
        }
        Ok(())
    }

    pub fn encode_begin(&self, slot: u8) -> Result<Vec<u8>, ProtocolError> {
        ensure_slot(slot)?;
        self.validate()?;
        let mut out = Vec::with_capacity(16);
        out.push(OP_SONG_BEGIN);
        out.push(slot);
        out.extend_from_slice(&(self.notes.len() as u16).to_le_bytes());
        out.extend_from_slice(&encode_name(&self.name)?);
        Ok(out)
    }

    pub fn encode_chunk(
        &self,
        slot: u8,
        start: u16,
        count: usize,
    ) -> Result<Vec<u8>, ProtocolError> {
        ensure_slot(slot)?;
        if count == 0 || count > MAX_CHUNK_NOTES {
            return Err(ProtocolError::BadParam(format!(
                "SONG_DATA 每块音符数 {count} 越界，应在 1~{MAX_CHUNK_NOTES}"
            )));
        }
        let start_idx = start as usize;
        let end_idx = start_idx.saturating_add(count);
        if start_idx >= MAX_NOTES || end_idx > MAX_NOTES {
            return Err(ProtocolError::BadParam(format!(
                "SONG_DATA 序号范围 {start_idx}..{end_idx} 超过 {MAX_NOTES} 步上限"
            )));
        }
        let notes = self.notes.get(start_idx..end_idx).ok_or_else(|| {
            ProtocolError::BadParam(format!(
                "SONG_DATA 请求 {start_idx} 起的 {count} 步，但歌曲只有 {} 步",
                self.notes.len()
            ))
        })?;
        encode_song_data(slot, start, notes)
    }
}

pub fn validate_name(name: &str) -> Result<(), ProtocolError> {
    if name.as_bytes().contains(&0) {
        return Err(ProtocolError::BadParam(
            "歌曲名不能包含 NUL 字符".to_string(),
        ));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(ProtocolError::BadParam(format!(
            "歌曲名“{name}”占 {} 字节，超过 {MAX_NAME_BYTES} 字节上限（中文通常每字 3 字节）",
            name.len()
        )));
    }
    Ok(())
}

pub fn encode_name(name: &str) -> Result<[u8; MAX_NAME_BYTES], ProtocolError> {
    validate_name(name)?;
    let mut out = [0u8; MAX_NAME_BYTES];
    out[..name.len()].copy_from_slice(name.as_bytes());
    Ok(out)
}

pub fn decode_name(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

pub fn encode_song_data(
    slot: u8,
    start: u16,
    notes: &[Note],
) -> Result<Vec<u8>, ProtocolError> {
    ensure_slot(slot)?;
    if notes.is_empty() || notes.len() > MAX_CHUNK_NOTES {
        return Err(ProtocolError::BadParam(format!(
            "SONG_DATA 每块音符数 {} 越界，应在 1~{MAX_CHUNK_NOTES}",
            notes.len()
        )));
    }
    if (start as usize).saturating_add(notes.len()) > MAX_NOTES {
        return Err(ProtocolError::BadParam(format!(
            "SONG_DATA 序号范围超过 {MAX_NOTES} 步上限"
        )));
    }
    let mut out = Vec::with_capacity(4 + notes.len() * 4);
    out.push(OP_SONG_DATA);
    out.push(slot);
    out.extend_from_slice(&start.to_le_bytes());
    for (i, note) in notes.iter().enumerate() {
        note.validate()
            .map_err(|e| ProtocolError::BadParam(format!("第 {} 步：{e}", start as usize + i + 1)))?;
        out.extend_from_slice(&note.freq_hz.to_le_bytes());
        out.extend_from_slice(&note.duration_ms.to_le_bytes());
    }
    Ok(out)
}

pub fn encode_song_read(slot: u8, start: u16) -> Result<Vec<u8>, ProtocolError> {
    ensure_slot(slot)?;
    if start as usize >= MAX_NOTES {
        return Err(ProtocolError::BadParam(format!(
            "读取起始序号 {start} 应在 0~{}",
            MAX_NOTES - 1
        )));
    }
    let [lo, hi] = start.to_le_bytes();
    Ok(vec![OP_SONG_READ, slot, lo, hi])
}

pub fn encode_song_commit(slot: u8) -> Result<Vec<u8>, ProtocolError> {
    ensure_slot(slot)?;
    Ok(vec![OP_SONG_COMMIT, slot])
}

pub fn encode_song_delete(slot: u8) -> Result<Vec<u8>, ProtocolError> {
    ensure_slot(slot)?;
    Ok(vec![OP_SONG_DELETE, slot])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongInfo {
    pub slot: u8,
    pub valid: bool,
    pub note_count: u16,
    pub name: String,
}

pub fn decode_song_info(data: &[u8]) -> Result<SongInfo, ProtocolError> {
    expect_exact(data, 17, "EVT_SONG_INFO ")?;
    expect_event(data, EVT_SONG_INFO, "EVT_SONG_INFO ")?;
    ensure_slot(data[1])?;
    let valid = match data[2] {
        0 => false,
        1 => true,
        other => {
            return Err(ProtocolError::BadParam(format!(
                "EVT_SONG_INFO.valid 应为 0 或 1，实际为 {other}"
            )))
        }
    };
    let note_count = u16::from_le_bytes([data[3], data[4]]);
    if valid {
        if note_count == 0 || note_count as usize > MAX_NOTES {
            return Err(ProtocolError::Unexpected(format!(
                "有效歌曲的音符数 {note_count} 越界，应在 1~{MAX_NOTES}"
            )));
        }
    } else if note_count != 0 {
        return Err(ProtocolError::Unexpected(format!(
            "空槽的 note_count 应为 0，实际为 {note_count}"
        )));
    }
    Ok(SongInfo {
        slot: data[1],
        valid,
        note_count,
        name: decode_name(&data[5..17]),
    })
}

pub fn decode_song_data(data: &[u8]) -> Result<(u8, u16, Vec<Note>), ProtocolError> {
    expect_event(data, EVT_SONG_DATA, "EVT_SONG_DATA ")?;
    if data.len() < 8 || (data.len() - 4) % 4 != 0 {
        return Err(ProtocolError::BadLength(format!(
            "EVT_SONG_DATA 长度 {} 无效，应为 8/12/16/20 字节",
            data.len()
        )));
    }
    let n = (data.len() - 4) / 4;
    if n == 0 || n > MAX_CHUNK_NOTES {
        return Err(ProtocolError::BadLength(format!(
            "EVT_SONG_DATA 含 {n} 个音符，应在 1~{MAX_CHUNK_NOTES}"
        )));
    }
    ensure_slot(data[1])?;
    let start = u16::from_le_bytes([data[2], data[3]]);
    if start as usize >= MAX_NOTES || (start as usize).saturating_add(n) > MAX_NOTES {
        return Err(ProtocolError::Unexpected(format!(
            "EVT_SONG_DATA 起始序号 {start} 加 {n} 步超过 {MAX_NOTES}"
        )));
    }
    let mut notes = Vec::with_capacity(n);
    for i in 0..n {
        let off = 4 + i * 4;
        let note = Note {
            freq_hz: u16::from_le_bytes([data[off], data[off + 1]]),
            duration_ms: u16::from_le_bytes([data[off + 2], data[off + 3]]),
        };
        note.validate().map_err(|e| {
            ProtocolError::Unexpected(format!(
                "EVT_SONG_DATA 第 {} 步非法：{e}",
                start as usize + i + 1
            ))
        })?;
        notes.push(note);
    }
    Ok((data[1], start, notes))
}

// ---------------------------------------------------------------------------
// 温湿度
// ---------------------------------------------------------------------------

pub fn validate_env_interval(interval_ms: u32) -> Result<(), ProtocolError> {
    if interval_ms == 0
        || (ENV_MIN_INTERVAL_MS..=ENV_MAX_INTERVAL_MS).contains(&interval_ms)
    {
        Ok(())
    } else {
        Err(ProtocolError::BadParam(format!(
            "上报周期 {interval_ms} ms 无效，应为 0（关闭）或 {ENV_MIN_INTERVAL_MS}~{ENV_MAX_INTERVAL_MS} ms"
        )))
    }
}

pub fn encode_set_env_interval(interval_ms: u32) -> Result<[u8; 5], ProtocolError> {
    validate_env_interval(interval_ms)?;
    let [b0, b1, b2, b3] = interval_ms.to_le_bytes();
    Ok([OP_SET_ENV_INTERVAL, b0, b1, b2, b3])
}

/// 上报或查询返回的温湿度。温度 / 湿度均为“百分之一”定点数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EnvReading {
    /// 0.01 ℃，例如 2435 表示 24.35 ℃。
    pub temperature: i16,
    /// 0.01 %RH，例如 5678 表示 56.78 %RH。
    pub humidity: u16,
    pub valid: bool,
    /// 0=正常；1 参数/驱动异常，2 I2C 写失败，3 I2C 读失败，4 CRC 校验失败。
    pub error: u8,
}

#[allow(dead_code)]
impl EnvReading {
    pub fn is_ok(&self) -> bool {
        self.valid && self.error == 0
    }

    pub fn temperature_c(&self) -> f32 {
        self.temperature as f32 / 100.0
    }

    pub fn humidity_rh(&self) -> f32 {
        self.humidity as f32 / 100.0
    }

    /// 用户可读的状态说明。
    pub fn status_text(&self) -> String {
        if let Some(stage) = env_error_text(self.error) {
            return stage.to_string();
        }
        if !self.valid {
            return "读数无效".to_string();
        }
        "正常".to_string()
    }
}

#[allow(dead_code)]
pub fn env_error_text(error: u8) -> Option<&'static str> {
    match error {
        0 => None,
        1 => Some("参数或驱动异常"),
        2 => Some("I2C 写命令失败"),
        3 => Some("I2C 读取失败"),
        4 => Some("CRC 校验失败"),
        _ => Some("未知传感器错误"),
    }
}

pub fn decode_env(data: &[u8]) -> Result<EnvReading, ProtocolError> {
    expect_exact(data, 7, "EVT_ENV ")?;
    expect_event(data, EVT_ENV, "EVT_ENV ")?;
    let valid = match data[5] {
        0 => false,
        1 => true,
        other => {
            return Err(ProtocolError::BadParam(format!(
                "EVT_ENV.valid 应为 0 或 1，实际为 {other}"
            )))
        }
    };
    Ok(EnvReading {
        temperature: i16::from_le_bytes([data[1], data[2]]),
        humidity: u16::from_le_bytes([data[3], data[4]]),
        valid,
        error: data[6],
    })
}

// ---------------------------------------------------------------------------
// LED
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub const LED_MODE_OFF: u8 = 0;
pub const LED_MODE_RAINBOW_FLOW: u8 = 1;
#[allow(dead_code)]
pub const LED_MODE_BREATHING: u8 = 2;
#[allow(dead_code)]
pub const LED_MODE_STATIC: u8 = 3;
#[allow(dead_code)]
pub const LED_MODE_MUSIC_RHYTHM: u8 = 4;
#[allow(dead_code)]
pub const LED_MODE_CHASE: u8 = 5;
#[allow(dead_code)]
pub const LED_MODE_RAINBOW_BREATH: u8 = 6;
/// 温度热力条：固定量程 0~40 ℃，亮灯颗数向上取整，颜色随灯位由冷到热。
#[allow(dead_code)]
pub const LED_MODE_TEMP_HEATMAP: u8 = 7;
/// 湿度热力条：固定量程 0~100 %RH，每颗约 2.5 %RH，亮灯颗数向上取整。
pub const LED_MODE_HUMIDITY_HEATMAP: u8 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedConfig {
    pub mode: u8,
    /// 1~255，越大越快；0 非法。
    pub speed: u8,
    /// 0~100（%）。
    pub brightness: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Default for LedConfig {
    fn default() -> Self {
        // 固件出厂默认：彩虹流动、速度 128、亮度 30%。颜色对彩虹模式无影响。
        Self {
            mode: LED_MODE_RAINBOW_FLOW,
            speed: 128,
            brightness: 30,
            r: 255,
            g: 180,
            b: 80,
        }
    }
}

impl LedConfig {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.mode > LED_MODE_HUMIDITY_HEATMAP {
            return Err(ProtocolError::BadParam(format!(
                "灯效模式 {} 无效，应在 0~8",
                self.mode
            )));
        }
        if self.speed == 0 {
            return Err(ProtocolError::BadParam(
                "灯效速度不能为 0，应在 1~255".to_string(),
            ));
        }
        if self.brightness > 100 {
            return Err(ProtocolError::BadParam(format!(
                "灯效亮度 {}% 越界，应在 0~100%",
                self.brightness
            )));
        }
        Ok(())
    }

    pub fn encode_set(&self) -> Result<[u8; 7], ProtocolError> {
        self.validate()?;
        Ok([
            OP_SET_LED,
            self.mode,
            self.speed,
            self.brightness,
            self.r,
            self.g,
            self.b,
        ])
    }

    pub fn decode_event(data: &[u8]) -> Result<Self, ProtocolError> {
        expect_exact(data, 7, "EVT_LED ")?;
        expect_event(data, EVT_LED, "EVT_LED ")?;
        let cfg = Self {
            mode: data[1],
            speed: data[2],
            brightness: data[3],
            r: data[4],
            g: data[5],
            b: data[6],
        };
        cfg.validate()?;
        Ok(cfg)
    }
}

// ---------------------------------------------------------------------------
// 播放
// ---------------------------------------------------------------------------

pub fn encode_play_song(slot: u8, loop_enabled: bool) -> Result<[u8; 3], ProtocolError> {
    ensure_slot(slot)?;
    Ok([OP_PLAY_SONG, slot, u8::from(loop_enabled)])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlayStatus {
    pub playing: bool,
    /// 停止时为 None，对应线上 0xFF。
    pub slot: Option<u8>,
    pub loop_enabled: bool,
    pub current_index: u16,
    pub total_notes: u16,
    pub current_freq_hz: u16,
}

pub fn decode_play_status(data: &[u8]) -> Result<PlayStatus, ProtocolError> {
    expect_exact(data, 10, "EVT_PLAY_STATUS ")?;
    expect_event(data, EVT_PLAY_STATUS, "EVT_PLAY_STATUS ")?;
    let playing = match data[1] {
        0 => false,
        1 => true,
        other => {
            return Err(ProtocolError::BadParam(format!(
                "EVT_PLAY_STATUS.playing 应为 0 或 1，实际为 {other}"
            )))
        }
    };
    let slot = match data[2] {
        0xFF => None,
        s if (s as usize) < SONG_SLOTS => Some(s),
        other => {
            return Err(ProtocolError::BadParam(format!(
                "EVT_PLAY_STATUS.slot 为 {other}，不是 0~9 或 0xFF"
            )))
        }
    };
    if playing && slot.is_none() {
        return Err(ProtocolError::Unexpected(
            "播放状态为 playing=1，但 slot=0xFF".to_string(),
        ));
    }
    Ok(PlayStatus {
        playing,
        slot,
        loop_enabled: data[3] != 0,
        current_index: u16::from_le_bytes([data[4], data[5]]),
        total_notes: u16::from_le_bytes([data[6], data[7]]),
        current_freq_hz: u16::from_le_bytes([data[8], data[9]]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).expect("valid test hex"))
            .collect()
    }

    #[test]
    fn set_time_matches_spec_example() {
        let t = DeviceTime {
            year: 2026,
            month: 12,
            day: 19,
            weekday: 6,
            hour: 16,
            minute: 30,
            second: 0,
            valid: true,
        };
        assert_eq!(
            t.encode_set().unwrap(),
            hex("01 EA 07 0C 13 06 10 1E 00")
        );
        t.validate().unwrap();
    }

    #[test]
    fn get_time_decodes_valid_and_invalid() {
        let t = DeviceTime::decode_event(&hex("82 EA 07 0C 13 06 10 1E 00 01")).unwrap();
        assert_eq!(t.year, 2026);
        assert_eq!(t.weekday, 6);
        assert!(t.valid);
        let invalid = DeviceTime::decode_event(&hex("82 00 00 00 00 00 00 00 00 00")).unwrap();
        assert!(!invalid.valid);
        assert_eq!(invalid.year, 0);
    }

    #[test]
    fn invalid_date_and_bad_length_are_rejected() {
        let bad = DeviceTime {
            year: 2026,
            month: 2,
            day: 29,
            weekday: 0,
            hour: 0,
            minute: 0,
            second: 0,
            valid: true,
        };
        assert!(matches!(bad.encode_set(), Err(ProtocolError::BadParam(_))));
        assert!(DeviceTime::decode_event(&[0x82; 9]).is_err());
        assert!(Ack::decode(&[0xC0, 0x01, 0x00, 0x00, 0x00]).is_err());
    }

    #[test]
    fn leap_year_rules() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2100));
        assert!(is_leap_year(2000));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 13), 0);
    }

    #[test]
    fn ack_example_and_errors() {
        let ack = Ack::decode(&hex("C0 23 00 01 00 00")).unwrap();
        assert_eq!(ack.opcode, OP_SONG_DATA);
        assert_eq!(ack.ok().unwrap(), 1);
        let err = Ack::decode(&hex("C0 24 05 00 00 00")).unwrap();
        match err.ok().unwrap_err() {
            ProtocolError::DeviceError { status, .. } => assert_eq!(status, 0x05),
            other => panic!("unexpected: {other}"),
        }
    }

    #[test]
    fn alarm_yearly_christmas_matches_spec_example() {
        let alarm = Alarm {
            enabled: true,
            repeat: REPEAT_YEARLY,
            year: 0,
            month: 12,
            day: 25,
            weekday: 0,
            hour: 8,
            minute: 0,
            second: 0,
            song_id: 0,
        };
        let packet = alarm.encode_set(0).unwrap();
        assert_eq!(
            packet,
            hex("10 00 01 03 00 00 0C 19 00 08 00 00 00 00 00 00 00 00")
        );
        assert_eq!(packet.len(), 18);
    }

    #[test]
    fn alarm_roundtrip_get_alarm() {
        let alarm = Alarm {
            enabled: true,
            repeat: REPEAT_WEEKLY,
            year: 0,
            month: 0,
            day: 0,
            weekday: 1,
            hour: 9,
            minute: 5,
            second: 7,
            song_id: 2,
        };
        let mut packet = vec![EVT_ALARM, 7];
        packet.extend_from_slice(&alarm.encode_body().unwrap());
        let (index, decoded) = Alarm::decode_event(&packet).unwrap();
        assert_eq!(index, 7);
        assert_eq!(decoded, alarm);
    }

    #[test]
    fn alarm_validation_depends_on_repeat() {
        let mut alarm = Alarm {
            enabled: true,
            repeat: REPEAT_ONCE,
            year: 2026,
            month: 2,
            day: 29,
            weekday: 0,
            hour: 12,
            minute: 0,
            second: 0,
            song_id: 3,
        };
        assert!(alarm.encode_set(0).is_err());
        alarm.year = 2028;
        alarm.encode_set(15).unwrap();
        alarm.repeat = REPEAT_YEARLY;
        alarm.year = 0;
        alarm.encode_set(0).unwrap(); // 每年 2 月 29 日允许
        alarm.repeat = REPEAT_DAILY;
        alarm.month = 0;
        alarm.day = 0;
        alarm.year = 0;
        alarm.encode_set(0).unwrap();
        assert!(alarm.encode_set(16).is_err());
        alarm.song_id = 10;
        assert!(alarm.encode_set(0).is_err());
    }

    #[test]
    fn song_begin_and_chunk_examples() {
        let song = Song {
            name: "Jingle".to_string(),
            notes: vec![
                Note {
                    freq_hz: 587,
                    duration_ms: 500,
                },
                Note {
                    freq_hz: 0,
                    duration_ms: 250,
                },
            ],
        };
        let begin = song.encode_begin(1).unwrap();
        assert_eq!(begin.len(), 16);
        assert_eq!(&begin[..4], &hex("22 01 02 00")[..]);
        assert_eq!(&begin[4..10], b"Jingle");
        assert_eq!(&begin[10..], &[0; 6]);

        let data = song.encode_chunk(1, 0, 1).unwrap();
        assert_eq!(data, hex("23 01 00 00 4B 02 F4 01"));
        assert_eq!(data.len(), 8);
        song.encode_chunk(1, 0, 2).unwrap();
        assert!(song.encode_chunk(1, 0, 3).is_err());
        assert!(song.encode_chunk(1, 0, 5).is_err());
        assert_eq!(encode_song_commit(9).unwrap(), vec![0x24, 9]);
        assert_eq!(encode_song_delete(0).unwrap(), vec![0x25, 0]);
    }

    #[test]
    fn supports_512_step_songs() {
        assert_eq!(MAX_NOTES, 512);
        let song = Song {
            name: "Max512".to_string(),
            notes: vec![
                Note {
                    freq_hz: 440,
                    duration_ms: 100,
                };
                MAX_NOTES
            ],
        };
        song.validate().unwrap();
        let begin = song.encode_begin(1).unwrap();
        assert_eq!(&begin[..4], &[OP_SONG_BEGIN, 1, 0x00, 0x02]); // 512 = 0x0200
        let last_chunk = song.encode_chunk(1, 508, 4).unwrap();
        assert_eq!(&last_chunk[..4], &[OP_SONG_DATA, 1, 0xFC, 0x01]); // start 508 = 0x01FC
        assert_eq!(last_chunk.len(), 20);
        assert!(song.encode_chunk(1, 508, 5).is_err());
        assert!(song.encode_chunk(1, 512, 1).is_err());

        let mut info = vec![EVT_SONG_INFO, 1, 1, 0x00, 0x02];
        info.extend_from_slice(b"Max512\0\0\0\0\0\0");
        let decoded = decode_song_info(&info).unwrap();
        assert!(decoded.valid);
        assert_eq!(decoded.note_count, 512);
        assert_eq!(decoded.name, "Max512");
    }

    #[test]
    fn song_info_and_events_decode() {
        let mut info = vec![EVT_SONG_INFO, 0, 1, 31, 0];
        info.extend_from_slice(b"WeWishXmas\0\0");
        let decoded = decode_song_info(&info).unwrap();
        assert!(decoded.valid);
        assert_eq!(decoded.note_count, 31);
        assert_eq!(decoded.name, "WeWishXmas");
        let twelve = vec![EVT_SONG_INFO, 3, 1, 1, 0, b'A', b'B', b'C', b'D', b'E', b'F', b'G', b'H', b'I', b'J', b'K', b'L'];
        assert_eq!(decode_song_info(&twelve).unwrap().name, "ABCDEFGHIJKL");
        let empty = vec![EVT_SONG_INFO, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(!decode_song_info(&empty).unwrap().valid);

        let chunk = hex("A1 01 04 00 4B 02 F4 01 00 00 FA 00");
        let (slot, start, notes) = decode_song_data(&chunk).unwrap();
        assert_eq!((slot, start), (1, 4));
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0], Note { freq_hz: 587, duration_ms: 500 });
        assert_eq!(notes[1], Note { freq_hz: 0, duration_ms: 250 });
        assert!(decode_song_data(&hex("A1 01 04 00 4B 02 F4 01 00")).is_err());
    }

    #[test]
    fn name_and_note_limits() {
        assert_eq!(validate_name("晴天"), Ok(()));
        assert!(validate_name("ABCDEFGHIJKLM").is_err());
        assert!(validate_name("晴天晴天晴天晴天").is_err()); // 24 字节
        assert!(validate_name("a\0b").is_err());
        let mut song = Song {
            name: "x".into(),
            notes: vec![Note { freq_hz: 440, duration_ms: 100 }; MAX_NOTES],
        };
        song.validate().unwrap();
        song.notes.push(Note { freq_hz: 440, duration_ms: 100 });
        assert!(song.validate().is_err());
        assert!(Note { freq_hz: 20_001, duration_ms: 1 }.validate().is_err());
        assert!(Note { freq_hz: 0, duration_ms: 0 }.validate().is_err());
        assert!(Note { freq_hz: 0, duration_ms: 30_001 }.validate().is_err());
        assert!(Song { name: "x".into(), notes: vec![] }.validate().is_err());
    }

    #[test]
    fn env_event_examples() {
        let e = decode_env(&hex("D0 83 09 2E 16 01 00")).unwrap();
        assert_eq!(e.temperature, 2435);
        assert_eq!(e.humidity, 5678);
        assert!(e.valid);
        assert_eq!(e.error, 0);
        assert!((e.temperature_c() - 24.35).abs() < 0.001);
        assert!((e.humidity_rh() - 56.78).abs() < 0.001);
        let negative = decode_env(&hex("D0 18 FC 00 00 01 00")).unwrap();
        assert_eq!(negative.temperature, -1000);
        let fault = decode_env(&hex("D0 00 00 00 00 00 04")).unwrap();
        assert!(!fault.is_ok());
        assert_eq!(fault.status_text(), "CRC 校验失败");
        assert!(decode_env(&hex("D0 00 00 00 00 01")).is_err());
    }

    #[test]
    fn env_interval_boundaries() {
        assert_eq!(encode_set_env_interval(0).unwrap(), [0x30, 0, 0, 0, 0]);
        assert_eq!(
            encode_set_env_interval(2000).unwrap(),
            [0x30, 0xD0, 0x07, 0x00, 0x00]
        );
        let max = encode_set_env_interval(86_400_000).unwrap();
        assert_eq!(&max[1..], &86_400_000u32.to_le_bytes());
        for bad in [1, 499, 86_400_001, u32::MAX] {
            assert!(encode_set_env_interval(bad).is_err(), "bad={bad}");
        }
    }

    #[test]
    fn led_example_roundtrip_and_default() {
        let led = LedConfig {
            mode: LED_MODE_BREATHING,
            speed: 128,
            brightness: 50,
            r: 0,
            g: 255,
            b: 0,
        };
        assert_eq!(led.encode_set().unwrap(), [0x40, 0x02, 0x80, 0x32, 0x00, 0xFF, 0x00]);
        let evt = [0xD1, 0x02, 0x80, 0x32, 0x00, 0xFF, 0x00];
        assert_eq!(LedConfig::decode_event(&evt).unwrap(), led);

        let mut bad = led.clone();
        bad.speed = 0;
        assert!(bad.encode_set().is_err());
        bad.speed = 1;
        bad.brightness = 101;
        assert!(bad.encode_set().is_err());
        bad.brightness = 0;
        bad.mode = 9;
        assert!(bad.encode_set().is_err());
        // 扩展模式 7（温度热力条）与 8（湿度热力条）：保持 7 字节配置帧不变。
        for mode in [LED_MODE_TEMP_HEATMAP, LED_MODE_HUMIDITY_HEATMAP] {
            let heatmap = LedConfig {
                mode,
                speed: 128,
                brightness: 30,
                r: 0,
                g: 0,
                b: 0,
            };
            assert_eq!(heatmap.encode_set().unwrap(), [0x40, mode, 0x80, 0x1E, 0, 0, 0]);
            let evt = [0xD1, mode, 0x80, 0x1E, 0, 0, 0];
            assert_eq!(LedConfig::decode_event(&evt).unwrap(), heatmap);
        }
        let default = LedConfig::default();
        assert_eq!((default.mode, default.speed, default.brightness), (1, 128, 30));
        default.validate().unwrap();
    }

    #[test]
    fn play_control_and_status_decode() {
        assert_eq!(encode_play_song(3, true).unwrap(), [0x50, 3, 1]);
        assert!(encode_play_song(10, false).is_err());
        let playing = decode_play_status(&hex("D2 01 02 01 04 00 20 00 B0 04")).unwrap();
        assert!(playing.playing);
        assert_eq!(playing.slot, Some(2));
        assert!(playing.loop_enabled);
        assert_eq!(playing.current_index, 4);
        assert_eq!(playing.total_notes, 32);
        assert_eq!(playing.current_freq_hz, 1200);
        let stopped = decode_play_status(&hex("D2 00 FF 00 00 00 00 00 00 00")).unwrap();
        assert!(!stopped.playing);
        assert_eq!(stopped.slot, None);
        assert!(decode_play_status(&hex("D2 01 FF 00 00 00 00 00 00 00")).is_err());
    }
}
