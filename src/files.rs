//! 本机持久化：自动备份、工程 JSON 导出 / 恢复、歌曲与环境历史导出。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::error::AppError;
use crate::imports::{safe_filename_fragment, song_to_csv, song_to_json};
use crate::protocol::{
    validate_env_interval, Alarm, LedConfig, Note, ProtocolError, Song, ALARM_SLOTS, SONG_SLOTS,
};

pub const BACKUP_FORMAT_VERSION: u32 = 1;
pub const MAX_ENV_HISTORY: usize = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackupSong {
    pub slot: u8,
    pub name: String,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EnvSample {
    pub timestamp_ms: i64,
    pub temperature: i16,
    pub humidity: u16,
    pub valid: bool,
    pub error: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBackup {
    pub format_version: u32,
    #[serde(default)]
    pub exported_at: String,
    /// 仅包含设备上有效且已下载的歌曲；最多 10 首，slot 不重复。
    pub songs: Vec<BackupSong>,
    pub alarms: Vec<Alarm>,
    pub led: LedConfig,
    pub env_interval_ms: u32,
    #[serde(default)]
    pub env_history: Vec<EnvSample>,
}

impl ProjectBackup {
    pub fn validate(&self) -> Result<(), AppError> {
        if self.format_version != BACKUP_FORMAT_VERSION {
            return Err(AppError::Other(format!(
                "不支持的备份格式版本 {}（当前仅支持 {}）",
                self.format_version, BACKUP_FORMAT_VERSION
            )));
        }
        if self.songs.len() > SONG_SLOTS {
            return Err(AppError::Other(format!(
                "备份中歌曲数 {} 超过 {SONG_SLOTS} 个槽位",
                self.songs.len()
            )));
        }
        let mut seen = HashSet::new();
        for entry in &self.songs {
            if entry.slot as usize >= SONG_SLOTS {
                return Err(AppError::Other(format!(
                    "备份中歌曲槽 {} 越界",
                    entry.slot
                )));
            }
            if !seen.insert(entry.slot) {
                return Err(AppError::Other(format!(
                    "备份中歌曲槽 {} 重复",
                    entry.slot
                )));
            }
            let song = Song {
                name: entry.name.clone(),
                notes: entry.notes.clone(),
            };
            song.validate()
                .map_err(|e| AppError::Other(format!("备份歌曲槽 {} 无效：{e}", entry.slot)))?;
        }
        if self.alarms.len() != ALARM_SLOTS {
            return Err(AppError::Other(format!(
                "备份中闹钟应有 {ALARM_SLOTS} 个，实际为 {} 个",
                self.alarms.len()
            )));
        }
        for (index, alarm) in self.alarms.iter().enumerate() {
            alarm.validate().map_err(|e| {
                AppError::Other(format!("备份中闹钟 #{index} 无效：{e}"))
            })?;
        }
        self.led
            .validate()
            .map_err(|e| AppError::Other(format!("备份中灯效设置无效：{e}")))?;
        validate_env_interval(self.env_interval_ms)
            .map_err(|e| AppError::Other(format!("备份中温湿度周期无效：{e}")))?;
        if self.env_history.len() > MAX_ENV_HISTORY {
            return Err(AppError::Other(format!(
                "备份中环境历史 {} 条，超过上限 {MAX_ENV_HISTORY}",
                self.env_history.len()
            )));
        }
        for (i, sample) in self.env_history.iter().enumerate() {
            if sample.timestamp_ms <= 0 {
                return Err(AppError::Other(format!(
                    "备份中第 {} 条环境历史缺少有效时间戳",
                    i + 1
                )));
            }
        }
        Ok(())
    }
}

pub fn parse_backup_json(content: &str) -> Result<ProjectBackup, AppError> {
    let backup: ProjectBackup = serde_json::from_str(content)
        .map_err(|e| AppError::Other(format!("备份 JSON 解析失败：{e}")))?;
    backup.validate()?;
    Ok(backup)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub export_dir: String,
    pub backup_path: String,
    pub device_name: &'static str,
    pub service_uuid: &'static str,
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub export_dir: PathBuf,
    pub backup_path: PathBuf,
}

/// 确保目录存在，并用一个临时探针确认当前进程确实有写权限。
pub fn ensure_writable_dir(path: &Path) -> bool {
    if fs::create_dir_all(path).is_err() {
        return false;
    }
    let probe = path.join(format!(".aiwb2-write-test-{}", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 按顺序选择第一个真实可写的目录。用于 AppData / 文档目录受限时的可移植降级。
pub fn pick_writable_dir<I>(candidates: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = PathBuf>,
{
    candidates.into_iter().find(|path| ensure_writable_dir(path))
}

pub fn executable_fallback_root() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("aiwb2-data")))
}

impl AppPaths {
    pub fn from_app(app: &AppHandle) -> Result<Self, AppError> {
        let resolver = app.path();
        let fallback_root = executable_fallback_root();
        let mut data_candidates = Vec::new();
        if let Ok(dir) = resolver.app_data_dir() {
            data_candidates.push(dir);
        }
        if let Some(root) = &fallback_root {
            data_candidates.push(root.join("data"));
        }
        data_candidates.push(std::env::temp_dir().join("aiwb2-musicbox-data"));
        let data_dir = pick_writable_dir(data_candidates).ok_or_else(|| {
            AppError::File("找不到可写的应用数据目录（已尝试 AppData、程序目录与临时目录）".into())
        })?;

        let mut export_candidates = Vec::new();
        if let Ok(documents) = resolver
            .document_dir()
            .or_else(|_| resolver.home_dir().map(|p| p.join("Documents")))
        {
            export_candidates.push(documents.join("AiWB2-MusicBox"));
        }
        if let Some(root) = &fallback_root {
            export_candidates.push(root.join("exports"));
        }
        export_candidates.push(data_dir.join("exports"));
        let export_dir = pick_writable_dir(export_candidates).ok_or_else(|| {
            AppError::File("找不到可写的导出目录（已尝试文档、程序目录与应用数据目录）".into())
        })?;
        let backup_path = data_dir.join("backup.json");
        Ok(Self {
            export_dir,
            backup_path,
        })
    }

    pub fn info(&self) -> AppInfo {
        AppInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            export_dir: self.export_dir.to_string_lossy().into_owned(),
            backup_path: self.backup_path.to_string_lossy().into_owned(),
            device_name: crate::protocol::DEVICE_NAME,
            service_uuid: crate::protocol::SERVICE_UUID_STR,
        }
    }
}

fn write_atomic(path: &Path, content: &str) -> Result<(), AppError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    let tmp = path.with_file_name(format!(".{file_name}.tmp"));
    fs::write(&tmp, content)
        .map_err(|e| AppError::File(format!("写入 {} 失败：{e}", tmp.display())))?;
    if fs::rename(&tmp, path).is_err() {
        // Windows 上目标已存在时某些文件系统会拒绝覆盖，退回到直接写入。
        fs::write(path, content)
            .map_err(|e| AppError::File(format!("写入 {} 失败：{e}", path.display())))?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

pub fn sanitize_file_name(input: &str) -> String {
    let base = input
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(input)
        .trim();
    let mut out = String::new();
    for ch in base.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let out = out.trim_matches(['.', ' ']).to_string();
    if out.is_empty() {
        "aiwb2-export.txt".to_string()
    } else {
        out
    }
}

pub fn save_autosave(paths: &AppPaths, backup: &ProjectBackup) -> Result<(), AppError> {
    backup.validate()?;
    let json = serde_json::to_string_pretty(backup)
        .map_err(|e| AppError::Other(format!("序列化备份失败：{e}")))?;
    write_atomic(&paths.backup_path, &json)
}

pub fn load_autosave(paths: &AppPaths) -> Result<Option<ProjectBackup>, AppError> {
    if !paths.backup_path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&paths.backup_path)
        .map_err(|e| AppError::File(format!("读取自动备份失败：{e}")))?;
    parse_backup_json(&content).map(Some)
}

pub fn export_backup(paths: &AppPaths, backup: &ProjectBackup) -> Result<String, AppError> {
    backup.validate()?;
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let file_name = format!("aiwb2-backup-{stamp}.json");
    let json = serde_json::to_string_pretty(backup)
        .map_err(|e| AppError::Other(format!("序列化备份失败：{e}")))?;
    let path = paths.export_dir.join(&file_name);
    fs::write(&path, json)
        .map_err(|e| AppError::File(format!("写入备份 {} 失败：{e}", path.display())))?;
    let _ = save_autosave(paths, backup);
    Ok(path.to_string_lossy().into_owned())
}

pub fn export_text_file(
    paths: &AppPaths,
    file_name: &str,
    content: &str,
) -> Result<String, AppError> {
    let safe = sanitize_file_name(file_name);
    let path = paths.export_dir.join(safe);
    fs::write(&path, content)
        .map_err(|e| AppError::File(format!("写入 {} 失败：{e}", path.display())))?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn export_song_file(
    paths: &AppPaths,
    slot: u8,
    song: &Song,
    as_csv: bool,
) -> Result<String, AppError> {
    if slot as usize >= SONG_SLOTS {
        return Err(AppError::Protocol(ProtocolError::BadParam(format!(
            "歌曲槽 {slot} 越界"
        ))));
    }
    let fragment = safe_filename_fragment(&song.name, "track");
    let (extension, content) = if as_csv {
        ("csv", song_to_csv(song)?)
    } else {
        ("json", song_to_json(song)?)
    };
    let file_name = format!("song-{:02}-{fragment}.{extension}", slot + 1);
    export_text_file(paths, &file_name, &content)
}

pub fn export_env_csv(paths: &AppPaths, history: &[EnvSample]) -> Result<String, AppError> {
    if history.len() > MAX_ENV_HISTORY {
        return Err(AppError::Other(format!(
            "环境历史 {} 条，超过导出上限 {MAX_ENV_HISTORY}",
            history.len()
        )));
    }
    let mut csv = String::from("time,epoch_ms,temperature_c,humidity_rh,temp_raw,humidity_raw,valid,error\n");
    for sample in history {
        let time = Local
            .timestamp_millis_opt(sample.timestamp_ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        csv.push_str(&format!(
            "{time},{},{:.2},{:.2},{},{},{},{}\n",
            sample.timestamp_ms,
            sample.temperature as f64 / 100.0,
            sample.humidity as f64 / 100.0,
            sample.temperature,
            sample.humidity,
            u8::from(sample.valid),
            sample.error
        ));
    }
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    export_text_file(paths, &format!("env-history-{stamp}.csv"), &csv)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Alarm, LedConfig};

    fn valid_backup() -> ProjectBackup {
        ProjectBackup {
            format_version: BACKUP_FORMAT_VERSION,
            exported_at: "2026-12-19T17:00:00+08:00".into(),
            songs: vec![BackupSong {
                slot: 0,
                name: "Jingle".into(),
                notes: vec![Note { freq_hz: 587, duration_ms: 500 }],
            }],
            alarms: vec![Alarm::default(); ALARM_SLOTS],
            led: LedConfig::default(),
            env_interval_ms: 2000,
            env_history: vec![EnvSample {
                timestamp_ms: 1_800_000_000_000,
                temperature: 2435,
                humidity: 5678,
                valid: true,
                error: 0,
            }],
        }
    }

    #[test]
    fn backup_roundtrip_and_validation() {
        let mut backup = valid_backup();
        backup.validate().unwrap();
        let json = serde_json::to_string(&backup).unwrap();
        let parsed = parse_backup_json(&json).unwrap();
        assert_eq!(parsed, backup);

        backup.alarms.pop();
        assert!(backup.validate().is_err());
        let mut duplicate = valid_backup();
        duplicate.songs.push(duplicate.songs[0].clone());
        assert!(duplicate.validate().is_err());
        let mut bad_led = valid_backup();
        bad_led.led.brightness = 101;
        assert!(bad_led.validate().is_err());
        let mut bad_version = valid_backup();
        bad_version.format_version = 99;
        assert!(bad_version.validate().is_err());
    }

    #[test]
    fn backup_json_accepts_snake_case_from_older_exports() {
        let backup = valid_backup();
        let value = serde_json::json!({
            "formatVersion": 1,
            "songs": [],
            "alarms": backup.alarms,
            "led": backup.led,
            "envIntervalMs": 2000
        });
        let parsed: ProjectBackup = serde_json::from_value(value).unwrap();
        assert!(parsed.env_history.is_empty());
        parsed.validate().unwrap();
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(sanitize_file_name("../../evil.json"), "evil.json");
        assert_eq!(sanitize_file_name("a:b*c?.json"), "a_b_c_.json");
        assert_eq!(sanitize_file_name("   "), "aiwb2-export.txt");
    }
}
