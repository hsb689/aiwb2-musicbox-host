//! 仅测试用的独立宿主，避免 Tauri GUI 依赖影响无界面测试。
//! 直接复用主项目的协议与导入解析源码；生产代码保持单一来源。

#[path = "../../src/protocol.rs"]
pub mod protocol;

#[path = "../../src/imports.rs"]
pub mod imports;

#[path = "../../src/melody.rs"]
pub mod melody;

#[path = "../../src/midi_import.rs"]
pub mod midi_import;

#[path = "../../src/audio_import.rs"]
pub mod audio_import;

#[path = "../../src/music_import.rs"]
pub mod music_import;
