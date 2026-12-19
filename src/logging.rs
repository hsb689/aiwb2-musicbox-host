use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use chrono::Local;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

pub const LOG_CAPACITY: usize = 1_200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: u64,
    pub time: String,
    /// tx / rx / info / warn / error / sys
    pub kind: String,
    pub text: String,
    pub hex: Option<String>,
}

#[derive(Clone)]
pub struct LogStore {
    inner: Arc<Mutex<LogInner>>,
}

struct LogInner {
    next_id: u64,
    entries: VecDeque<LogEntry>,
}

impl LogStore {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(LogInner {
                next_id: 1,
                entries: VecDeque::with_capacity(LOG_CAPACITY),
            })),
        }
    }

    pub fn push(
        &self,
        app: &AppHandle,
        kind: &str,
        text: impl Into<String>,
        hex: Option<String>,
    ) {
        let entry = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let id = guard.next_id;
            guard.next_id = guard.next_id.saturating_add(1);
            let entry = LogEntry {
                id,
                time: Local::now().format("%H:%M:%S%.3f").to_string(),
                kind: kind.to_string(),
                text: text.into(),
                hex,
            };
            while guard.entries.len() >= LOG_CAPACITY {
                guard.entries.pop_front();
            }
            guard.entries.push_back(entry.clone());
            entry
        };
        let _ = app.emit("ble://log", entry);
    }

    pub fn info(&self, app: &AppHandle, text: impl Into<String>) {
        self.push(app, "info", text, None);
    }

    pub fn warn(&self, app: &AppHandle, text: impl Into<String>) {
        self.push(app, "warn", text, None);
    }

    pub fn error(&self, app: &AppHandle, text: impl Into<String>) {
        self.push(app, "error", text, None);
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.iter().cloned().collect()
    }

    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.clear();
    }
}

impl Default for LogStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 协议调试用的十六进制格式：大写、两字符一字节、空格分隔。
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

