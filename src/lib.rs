mod audio_import;
mod ble;
mod error;
mod files;
mod imports;
mod logging;
mod melody;
mod midi_import;
mod music_import;
mod protocol;

use std::fmt::Display;

use ble::{BleManager, ConnectionStatus, DeviceInfo, DeviceSession};
use files::{
    AppInfo, AppPaths, EnvSample, ProjectBackup, export_backup, export_env_csv,
    export_song_file, load_autosave, parse_backup_json, pick_writable_dir, save_autosave,
};
use imports::parse_song_import;
use logging::{LogEntry, LogStore};
use music_import::{import_music_base64, ImportResult};
use protocol::{
    Alarm, DeviceTime, EnvReading, LedConfig, PlayStatus, Song, SongInfo,
};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

pub struct AppState {
    app: AppHandle,
    ble: BleManager,
    logs: LogStore,
    paths: AppPaths,
}

impl AppState {
    fn fail(&self, context: &str, error: impl Display) -> String {
        let message = error.to_string();
        self.logs.error(&self.app, format!("{context}：{message}"));
        message
    }

    fn info(&self, message: impl Into<String>) {
        self.logs.info(&self.app, message);
    }
}

// ---------------------------------------------------------------------------
// BLE 连接
// ---------------------------------------------------------------------------

#[tauri::command]
async fn scan_devices(state: State<'_, AppState>) -> Result<Vec<DeviceInfo>, String> {
    state
        .ble
        .scan()
        .await
        .map_err(|e| state.fail("扫描失败", e))
}

#[tauri::command]
async fn connect_device(
    state: State<'_, AppState>,
    address: String,
) -> Result<DeviceSession, String> {
    state
        .ble
        .connect(&address)
        .await
        .map_err(|e| state.fail("连接失败", e))
}

#[tauri::command]
async fn disconnect_device(state: State<'_, AppState>) -> Result<(), String> {
    state
        .ble
        .disconnect()
        .await
        .map_err(|e| state.fail("断开连接失败", e))
}

#[tauri::command]
async fn connection_status(state: State<'_, AppState>) -> Result<ConnectionStatus, String> {
    Ok(state.ble.connection_status().await)
}

// ---------------------------------------------------------------------------
// 时间
// ---------------------------------------------------------------------------

#[tauri::command]
async fn sync_time(state: State<'_, AppState>) -> Result<DeviceTime, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .sync_time()
        .await
        .map_err(|e| state.fail("对时失败", e))
}

#[tauri::command]
async fn get_time(state: State<'_, AppState>) -> Result<DeviceTime, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .get_time()
        .await
        .map_err(|e| state.fail("读取时间失败", e))
}

// ---------------------------------------------------------------------------
// 闹钟
// ---------------------------------------------------------------------------

#[tauri::command]
async fn set_alarm(state: State<'_, AppState>, index: u8, alarm: Alarm) -> Result<(), String> {
    let _flow = state.ble.lock_flow().await;
    state.info(format!("保存闹钟 #{index}（启用={}）", alarm.enabled));
    state
        .ble
        .set_alarm(index, &alarm)
        .await
        .map_err(|e| state.fail(&format!("保存闹钟 #{index} 失败"), e))
}

#[tauri::command]
async fn get_alarm(state: State<'_, AppState>, index: u8) -> Result<Alarm, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .get_alarm(index)
        .await
        .map_err(|e| state.fail(&format!("读取闹钟 #{index} 失败"), e))
}

// ---------------------------------------------------------------------------
// 歌曲
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_song_info(state: State<'_, AppState>, slot: u8) -> Result<SongInfo, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .get_song_info(slot)
        .await
        .map_err(|e| state.fail(&format!("读取槽 {slot} 信息失败"), e))
}

#[tauri::command]
async fn read_song(state: State<'_, AppState>, slot: u8) -> Result<Song, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .read_song(slot)
        .await
        .map_err(|e| state.fail(&format!("读取槽 {slot} 音符失败"), e))
}

#[tauri::command]
async fn upload_song(state: State<'_, AppState>, slot: u8, song: Song) -> Result<SongInfo, String> {
    state
        .ble
        .upload_song(slot, &song)
        .await
        .map_err(|e| state.fail(&format!("上传槽 {slot} 失败"), e))
}

#[tauri::command]
async fn delete_song(state: State<'_, AppState>, slot: u8) -> Result<(), String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .delete_song(slot)
        .await
        .map_err(|e| state.fail(&format!("删除槽 {slot} 失败"), e))
}

// ---------------------------------------------------------------------------
// 温湿度
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_env(state: State<'_, AppState>) -> Result<EnvReading, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .get_env()
        .await
        .map_err(|e| state.fail("读取温湿度失败", e))
}

#[tauri::command]
async fn set_env_interval(state: State<'_, AppState>, interval_ms: u32) -> Result<(), String> {
    let _flow = state.ble.lock_flow().await;
    state.info(format!("设置温湿度上报周期为 {interval_ms} ms"));
    state
        .ble
        .set_env_interval(interval_ms)
        .await
        .map_err(|e| state.fail("设置温湿度上报周期失败", e))
}

// ---------------------------------------------------------------------------
// LED
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_led(state: State<'_, AppState>) -> Result<LedConfig, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .get_led()
        .await
        .map_err(|e| state.fail("读取灯效失败", e))
}

#[tauri::command]
async fn set_led(state: State<'_, AppState>, config: LedConfig) -> Result<(), String> {
    let _flow = state.ble.lock_flow().await;
    state.info(format!(
        "应用灯效 mode={} speed={} brightness={} rgb=({},{},{})",
        config.mode, config.speed, config.brightness, config.r, config.g, config.b
    ));
    state
        .ble
        .set_led(&config)
        .await
        .map_err(|e| state.fail("设置灯效失败", e))
}

// ---------------------------------------------------------------------------
// 音乐试听
// ---------------------------------------------------------------------------

#[tauri::command]
async fn play_song(
    state: State<'_, AppState>,
    slot: u8,
    loop_enabled: bool,
) -> Result<u16, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .play_song(slot, loop_enabled)
        .await
        .map_err(|e| state.fail("播放歌曲失败", e))
}

#[tauri::command]
async fn stop_music(state: State<'_, AppState>) -> Result<(), String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .stop_music()
        .await
        .map_err(|e| state.fail("停止播放失败", e))
}

#[tauri::command]
async fn get_play_status(state: State<'_, AppState>) -> Result<PlayStatus, String> {
    let _flow = state.ble.lock_flow().await;
    state
        .ble
        .get_play_status()
        .await
        .map_err(|e| state.fail("查询播放状态失败", e))
}

// ---------------------------------------------------------------------------
// 日志
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_logs(state: State<'_, AppState>) -> Vec<LogEntry> {
    state.logs.snapshot()
}

#[tauri::command]
fn clear_logs(state: State<'_, AppState>) {
    state.logs.clear();
    state.info("日志已清空");
}

// ---------------------------------------------------------------------------
// 本机文件 / 工程备份
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_app_info(state: State<'_, AppState>) -> AppInfo {
    state.paths.info()
}

#[tauri::command]
fn export_backup_json(
    state: State<'_, AppState>,
    backup: ProjectBackup,
) -> Result<String, String> {
    let path = export_backup(&state.paths, &backup).map_err(|e| state.fail("导出备份失败", e))?;
    state.info(format!("已导出备份：{path}"));
    Ok(path)
}

#[tauri::command]
fn save_autosave_json(
    state: State<'_, AppState>,
    backup: ProjectBackup,
) -> Result<(), String> {
    save_autosave(&state.paths, &backup).map_err(|e| state.fail("写入自动备份失败", e))
}

#[tauri::command]
fn load_autosave_json(state: State<'_, AppState>) -> Result<Option<ProjectBackup>, String> {
    load_autosave(&state.paths).map_err(|e| state.fail("读取自动备份失败", e))
}

#[tauri::command]
fn parse_backup_file(content: String) -> Result<ProjectBackup, String> {
    parse_backup_json(&content).map_err(|e| e.to_string())
}

#[tauri::command]
fn import_song_file(file_name: String, content: String) -> Result<Song, String> {
    parse_song_import(&file_name, &content).map_err(|e| format!("导入歌曲失败：{e}"))
}

#[tauri::command]
async fn import_music_file(
    file_name: String,
    data_base64: String,
    state: State<'_, AppState>,
) -> Result<ImportResult, String> {
    let display_name = file_name.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        import_music_base64(&file_name, &data_base64)
    })
    .await
    .map_err(|e| format!("音乐解析任务异常：{e}"))?;
    match joined {
        Ok(result) => {
            state.info(format!(
                "导入音乐文件“{display_name}”：{}",
                result.summary
            ));
            Ok(result)
        }
        Err(error) => {
            state
                .logs
                .warn(&state.app, format!("导入音乐文件“{display_name}”失败：{error}"));
            Err(error)
        }
    }
}

#[tauri::command]
fn export_song(slot: u8, song: Song, as_csv: bool, state: State<'_, AppState>) -> Result<String, String> {
    let path = export_song_file(&state.paths, slot, &song, as_csv)
        .map_err(|e| state.fail("导出歌曲失败", e))?;
    state.info(format!("已导出歌曲：{path}"));
    Ok(path)
}

#[tauri::command]
fn export_env_history_csv(
    history: Vec<EnvSample>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let path = export_env_csv(&state.paths, &history)
        .map_err(|e| state.fail("导出环境历史失败", e))?;
    state.info(format!("已导出环境历史：{path}"));
    Ok(path)
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            // 先选一个当前进程真实可写的数据目录供 WebView2 使用：
            // 正常系统优先 LocalAppData；若受限则退到程序旁 aiwb2-data 或临时目录。
            {
                let fallback_root = files::executable_fallback_root();
                let mut candidates = Vec::new();
                if let Ok(dir) = handle.path().local_data_dir() {
                    candidates.push(dir.join("aiwb2-musicbox").join("webview"));
                }
                if let Ok(dir) = handle.path().data_dir() {
                    candidates.push(dir.join("aiwb2-musicbox").join("webview"));
                }
                if let Some(root) = &fallback_root {
                    candidates.push(root.join("webview"));
                }
                candidates.push(std::env::temp_dir().join("aiwb2-musicbox").join("webview"));
                let webview_dir = pick_writable_dir(candidates).ok_or_else(|| {
                    "找不到可写的 WebView 数据目录（已尝试 AppData、程序目录与临时目录）".to_string()
                })?;
                // 显式传入已存在且可写的绝对路径，避免 WebView2 首次启动卡在创建环境。
                WebviewWindowBuilder::new(
                    app,
                    "aiwb2-musicbox",
                    WebviewUrl::App("index.html".into()),
                )
                .title("Ai-WB2 MusicBox 控制台")
                .inner_size(1440.0, 900.0)
                .min_inner_size(1120.0, 720.0)
                .resizable(true)
                .center()
                .data_directory(webview_dir)
                .build()
                .map_err(|e| format!("创建主窗口失败：{e}"))?;
            }
            let paths = AppPaths::from_app(&handle)?;
            let logs = LogStore::new();
            let ble = BleManager::new(handle.clone(), logs.clone());
            logs.info(
                &handle,
                format!("Ai-WB2 MusicBox 控制台 v{} 已启动", env!("CARGO_PKG_VERSION")),
            );
            logs.info(
                &handle,
                format!("本机导出目录：{}", paths.export_dir.display()),
            );
            app.manage(AppState {
                app: handle,
                ble,
                logs,
                paths,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            scan_devices,
            connect_device,
            disconnect_device,
            connection_status,
            sync_time,
            get_time,
            set_alarm,
            get_alarm,
            get_song_info,
            read_song,
            upload_song,
            delete_song,
            get_env,
            set_env_interval,
            get_led,
            set_led,
            play_song,
            stop_music,
            get_play_status,
            get_logs,
            clear_logs,
            get_app_info,
            export_backup_json,
            save_autosave_json,
            load_autosave_json,
            parse_backup_file,
            import_song_file,
            import_music_file,
            export_song,
            export_env_history_csv,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Ai-WB2 MusicBox 控制台失败");
}
