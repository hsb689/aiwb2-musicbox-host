//! 统一音乐文件导入入口：JSON / CSV / MIDI / 常见音频文件。

use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::Serialize;

use crate::audio_import::import_audio;
use crate::imports::parse_song_import;
use crate::midi_import::{import_midi, ExtractedMelody};
use crate::protocol::{Song, MAX_NOTES};

pub const MAX_MUSIC_FILE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_BASE64_CHARS: usize = 46 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub song: Song,
    /// MIDI / WAV 音频 / MP3 音频 / JSON / CSV
    pub source: String,
    pub summary: String,
    pub original_note_count: usize,
    pub step_count: usize,
    pub truncated: bool,
    pub transposed_semitones: i32,
    /// 音频是否经过“长音简化”以覆盖整首歌并适配 512 步上限。
    pub simplified: bool,
    /// 原曲 / 原 MIDI 的时长（毫秒）。
    pub source_duration_ms: u32,
    /// 长音简化的基础步长（毫秒）；MIDI / 文本为 0。
    pub step_ms: u32,
}

fn melody_result(source: &str, melody: ExtractedMelody) -> Result<ImportResult, String> {
    let song = Song {
        name: melody.title,
        notes: melody.notes,
    };
    song.validate()
        .map_err(|e| format!("自动提取的歌曲未通过协议校验：{e}"))?;
    let step_count = song.notes.len();
    let mut details: Vec<String> = Vec::new();
    if melody.transposed_semitones != 0 {
        details.push(format!(
            "整体移调 {:+} 半音适配蜂鸣器音域",
            melody.transposed_semitones
        ));
    }
    if melody.simplified {
        let seconds = melody.source_duration_ms as f64 / 1000.0;
        details.push(format!(
            "覆盖约 {seconds:.0} 秒，基础步长约 {} ms",
            melody.step_ms
        ));
    }
    if melody.truncated {
        details.push(format!(
            "原旋律超过 {MAX_NOTES} 步，已自动精简 / 截取为 {step_count} 步"
        ));
    }
    let suffix = if details.is_empty() {
        String::new()
    } else {
        format!("（{}）", details.join("；"))
    };
    let kind = if melody.simplified {
        "蜂鸣器长音简化旋律"
    } else {
        "单音主旋律"
    };
    let summary = if source.ends_with("音频") {
        format!("已从 {source}提取 {step_count} 步{kind}{suffix}")
    } else {
        format!("已从 {source} 提取 {step_count} 步{kind}{suffix}")
    };
    Ok(ImportResult {
        song,
        source: source.to_string(),
        summary,
        original_note_count: melody.original_note_count,
        step_count,
        truncated: melody.truncated,
        transposed_semitones: melody.transposed_semitones,
        simplified: melody.simplified,
        source_duration_ms: melody.source_duration_ms,
        step_ms: melody.step_ms,
    })
}

/// 根据扩展名导入音乐文件字节。
///
/// - `.mid` / `.midi`：解析 MIDI 并智能提取最高声部。
/// - `.wav` / `.mp3` / `.flac` / `.ogg` / `.m4a` / `.aac`：解码并做单音音高转录。
/// - `.json` / `.csv` / `.txt`：沿用文本解析器。
pub fn import_music_bytes(file_name: &str, data: &[u8]) -> Result<ImportResult, String> {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "mid" | "midi" => {
            let melody = import_midi(file_name, data)?;
            melody_result("MIDI", melody)
        }
        "wav" | "mp3" | "flac" | "ogg" | "m4a" | "aac" => {
            let melody = import_audio(file_name, data)?;
            let source = format!("{} 音频", ext.to_ascii_uppercase());
            melody_result(&source, melody)
        }
        "json" | "csv" | "txt" => {
            let text = String::from_utf8(data.to_vec())
                .map_err(|_| "文本歌曲文件不是有效的 UTF-8 编码".to_string())?;
            let song = parse_song_import(file_name, &text).map_err(|e| e.to_string())?;
            let step_count = song.notes.len();
            let source_duration_ms = song
                .notes
                .iter()
                .map(|note| u32::from(note.duration_ms))
                .sum();
            let source = if ext == "csv" { "CSV" } else { "JSON" };
            Ok(ImportResult {
                song,
                source: source.to_string(),
                summary: format!("已从 {source} 导入 {step_count} 步到草稿"),
                original_note_count: step_count,
                step_count,
                truncated: false,
                transposed_semitones: 0,
                simplified: false,
                source_duration_ms,
                step_ms: 0,
            })
        }
        other => {
            let label = if other.is_empty() { "未知" } else { other };
            Err(format!(
                "不支持的音乐文件格式（.{label}）。可导入：MIDI（.mid/.midi）、WAV、MP3、FLAC、OGG、M4A/AAC，以及歌曲 JSON / CSV"
            ))
        }
    }
}

/// 接收前端 FileReader 的 base64 Data URL 内容。
pub fn import_music_base64(file_name: &str, data_base64: &str) -> Result<ImportResult, String> {
    let encoded = data_base64.trim();
    // 允许调用方误传完整 Data URL；通常前端已截去前缀。
    let encoded = match encoded.find(";base64,") {
        Some(index) => &encoded[index + 8..],
        None => encoded,
    };
    if encoded.is_empty() {
        return Err("没有收到文件内容".to_string());
    }
    if encoded.len() > MAX_BASE64_CHARS {
        return Err(format!(
            "音乐文件过大，最大支持 {} MB",
            MAX_MUSIC_FILE_BYTES / 1024 / 1024
        ));
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "文件内容不是有效的 base64 数据".to_string())?;
    if bytes.len() > MAX_MUSIC_FILE_BYTES {
        return Err(format!(
            "音乐文件过大（{} MB），最大支持 {} MB",
            bytes.len() / 1024 / 1024,
            MAX_MUSIC_FILE_BYTES / 1024 / 1024
        ));
    }
    import_music_bytes(file_name, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Note;

    #[test]
    fn dispatches_csv_and_reports_import_metadata() {
        let result = import_music_bytes("demo.csv", b"freq_hz,duration_ms\n523,250\n0,100\n659,500\n").unwrap();
        assert_eq!(result.source, "CSV");
        assert_eq!(result.step_count, 3);
        assert_eq!(result.original_note_count, 3);
        assert!(!result.truncated);
        assert_eq!(result.transposed_semitones, 0);
        assert_eq!(result.song.notes[0], Note { freq_hz: 523, duration_ms: 250 });
        assert!(result.summary.contains("3 步"));
    }

    #[test]
    fn base64_entry_accepts_plain_and_data_url_payloads() {
        let json = br#"{"name":"Rain","notes":[{"freq_hz":440,"duration_ms":300}]}"#;
        let encoded = STANDARD.encode(json);
        let from_plain = import_music_base64("rain.json", &encoded).unwrap();
        assert_eq!(from_plain.song.name, "Rain");
        assert_eq!(from_plain.step_count, 1);
        let with_prefix = format!("data:application/json;base64,{encoded}");
        let from_data_url = import_music_base64("rain.json", &with_prefix).unwrap();
        assert_eq!(from_data_url.song, from_plain.song);
    }

    #[test]
    fn rejects_unknown_extensions_empty_data_and_bad_base64() {
        let unsupported = import_music_bytes("video.avi", b"123").unwrap_err();
        assert!(unsupported.contains("不支持"));
        assert!(import_music_base64("x.json", "").is_err());
        assert!(import_music_base64("x.json", "not-base64!!").is_err());
        assert!(import_music_bytes("broken.json", b"not json").is_err());
    }
}
