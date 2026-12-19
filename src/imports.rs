//! 歌曲 JSON / CSV 导入解析与规范化导出。

use serde_json::Value;

use crate::protocol::{
    validate_name, Note, ProtocolError, Song, MAX_NAME_BYTES, MAX_NOTES,
};

fn shorten_name(hint: &str) -> String {
    let hint = hint.trim();
    if validate_name(hint).is_ok() && !hint.is_empty() {
        return hint.to_string();
    }
    let mut out = String::new();
    for ch in hint.chars() {
        if out.len() + ch.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        out.push(ch);
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        "Imported".to_string()
    } else {
        out
    }
}

/// 自动推导的文件名 / 元数据标题按协议 12 字节宽度裁剪并保证非空。
pub fn fit_song_name_hint(hint: &str) -> String {
    shorten_name(hint)
}

fn file_stem(file_name: &str) -> String {
    let name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name);
    match name.rfind('.') {
        Some(pos) if pos > 0 => name[..pos].to_string(),
        _ => name.to_string(),
    }
}

fn value_to_u16(value: &Value, what: &str, line_hint: &str) -> Result<u16, ProtocolError> {
    let n = value.as_u64().ok_or_else(|| {
        ProtocolError::BadParam(format!(
            "{line_hint}{what}必须是整数，实际为 {value}"
        ))
    })?;
    u16::try_from(n).map_err(|_| {
        ProtocolError::BadParam(format!("{line_hint}{what} {n} 超出 uint16 范围"))
    })
}

fn value_for<'a>(object: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| object.get(*key))
}

fn parse_json_note(value: &Value, index: usize) -> Result<Note, ProtocolError> {
    let obj = value.as_object().ok_or_else(|| {
        ProtocolError::BadParam(format!("第 {} 个音符应为 JSON 对象", index + 1))
    })?;
    let line_hint = format!("第 {} 个音符：", index + 1);
    let freq = value_for(obj, &["freq_hz", "freqHz", "freq", "frequency"]).ok_or_else(|| {
        ProtocolError::BadParam(format!("{line_hint}缺少 freq_hz"))
    })?;
    let duration =
        value_for(obj, &["duration_ms", "durationMs", "duration", "dur", "time_ms"])
            .ok_or_else(|| ProtocolError::BadParam(format!("{line_hint}缺少 duration_ms")))?;
    let note = Note {
        freq_hz: value_to_u16(freq, "频率 freq_hz ", &line_hint)?,
        duration_ms: value_to_u16(duration, "时长 duration_ms ", &line_hint)?,
    };
    note.validate()
        .map_err(|e| ProtocolError::BadParam(format!("{line_hint}{e}")))?;
    Ok(note)
}

fn parse_json_song(content: &str, name_hint: &str) -> Result<Song, ProtocolError> {
    let value: Value = serde_json::from_str(content)
        .map_err(|e| ProtocolError::BadParam(format!("JSON 解析失败：{e}")))?;
    let (name, notes_value) = match &value {
        Value::Array(_) => (shorten_name(name_hint), &value),
        Value::Object(obj) => {
            let name = value_for(obj, &["name", "title"])
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| shorten_name(name_hint));
            let notes = value_for(obj, &["notes", "steps", "song"]);
            match notes {
                Some(v) if v.is_array() => (name, v),
                None => {
                    // 也接受单个音符对象，例如 {"freq_hz":440,"duration_ms":500}。
                    if value_for(obj, &["freq_hz", "freqHz", "freq", "frequency"]).is_some()
                        && value_for(obj, &["duration_ms", "durationMs", "duration", "dur"])
                            .is_some()
                    {
                        return Ok(Song {
                            name,
                            notes: vec![parse_json_note(&value, 0)?],
                        });
                    }
                    return Err(ProtocolError::BadParam(
                        "歌曲 JSON 缺少 notes 数组".to_string(),
                    ));
                }
                Some(_) => {
                    return Err(ProtocolError::BadParam(
                        "歌曲 JSON 的 notes 必须是数组".to_string(),
                    ))
                }
            }
        }
        _ => {
            return Err(ProtocolError::BadParam(
                "歌曲 JSON 顶层应为对象或音符数组".to_string(),
            ))
        }
    };
    let items = notes_value
        .as_array()
        .ok_or_else(|| ProtocolError::BadParam("音符列表必须是数组".to_string()))?;
    if items.is_empty() {
        return Err(ProtocolError::BadParam("导入的歌曲没有音符".to_string()));
    }
    if items.len() > MAX_NOTES {
        return Err(ProtocolError::BadParam(format!(
            "导入的歌曲有 {} 步，超过上限 {MAX_NOTES}",
            items.len()
        )));
    }
    let mut notes = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        notes.push(parse_json_note(item, i)?);
    }
    let song = Song { name, notes };
    song.validate()?;
    Ok(song)
}

fn parse_csv_song(content: &str, name_hint: &str) -> Result<Song, ProtocolError> {
    let content = content.trim_start_matches('\u{feff}');
    let mut notes = Vec::new();
    let mut header_checked = false;
    for (line_index, raw_line) in content.lines().enumerate() {
        let line_no = line_index + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let delimiter = if line.contains(',') {
            ','
        } else if line.contains(';') {
            ';'
        } else if line.contains('\t') {
            '\t'
        } else {
            ','
        };
        let cells: Vec<&str> = line.split(delimiter).map(str::trim).collect();
        if cells.len() < 2 {
            return Err(ProtocolError::BadParam(format!(
                "CSV 第 {line_no} 行至少需要 freq_hz 和 duration_ms 两列"
            )));
        }
        let lower0 = cells[0].to_ascii_lowercase();
        let lower1 = cells[1].to_ascii_lowercase();
        if !header_checked {
            header_checked = true;
            if lower0.contains("freq") || lower1.contains("dur") {
                continue;
            }
        }
        if notes.len() >= MAX_NOTES {
            return Err(ProtocolError::BadParam(format!(
                "CSV 歌曲超过 {MAX_NOTES} 步上限"
            )));
        }
        let freq: u16 = cells[0].parse().map_err(|_| {
            ProtocolError::BadParam(format!(
                "CSV 第 {line_no} 行频率“{}”不是有效整数",
                cells[0]
            ))
        })?;
        let duration: u16 = cells[1].parse().map_err(|_| {
            ProtocolError::BadParam(format!(
                "CSV 第 {line_no} 行时长“{}”不是有效整数",
                cells[1]
            ))
        })?;
        let note = Note {
            freq_hz: freq,
            duration_ms: duration,
        };
        note.validate()
            .map_err(|e| ProtocolError::BadParam(format!("CSV 第 {line_no} 行：{e}")))?;
        notes.push(note);
    }
    if notes.is_empty() {
        return Err(ProtocolError::BadParam(
            "CSV 中没有可导入的音符（需要 freq_hz,duration_ms）".to_string(),
        ));
    }
    let song = Song {
        name: shorten_name(name_hint),
        notes,
    };
    song.validate()?;
    Ok(song)
}

/// 支持：
/// - `{"name":"...", "notes":[{"freq_hz":440,"duration_ms":500}]}`（也接受 `steps` / camelCase 字段）
/// - 裸音符数组 `[{"freq_hz":440,"duration_ms":500}]`
/// - CSV：`freq_hz,duration_ms`，可选表头、`#` 注释、空行。
pub fn parse_song_import(file_name: &str, content: &str) -> Result<Song, ProtocolError> {
    let hint = file_stem(file_name);
    let trimmed = content.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        return Err(ProtocolError::BadParam("导入文件为空".to_string()));
    }
    let is_json = trimmed.starts_with('{') || trimmed.starts_with('[');
    let is_csv_ext = file_name.to_ascii_lowercase().ends_with(".csv");
    if is_json && !is_csv_ext {
        parse_json_song(content.trim_start_matches('\u{feff}'), &hint)
    } else if is_json {
        // .csv 文件里若实际是 JSON，按 JSON 解析会更友好。
        parse_json_song(content.trim_start_matches('\u{feff}'), &hint)
            .or_else(|_| parse_csv_song(content, &hint))
    } else {
        parse_csv_song(content, &hint)
    }
}

/// 导出与固件协议字段名一致的 JSON。
pub fn song_to_json(song: &Song) -> Result<String, ProtocolError> {
    song.validate()?;
    let notes: Vec<Value> = song
        .notes
        .iter()
        .map(|n| {
            serde_json::json!({
                "freq_hz": n.freq_hz,
                "duration_ms": n.duration_ms,
            })
        })
        .collect();
    let value = serde_json::json!({
        "format": "aiwb2-song-v1",
        "name": song.name,
        "notes": notes,
    });
    serde_json::to_string_pretty(&value)
        .map_err(|e| ProtocolError::Unexpected(format!("序列化歌曲 JSON 失败：{e}")))
}

pub fn song_to_csv(song: &Song) -> Result<String, ProtocolError> {
    song.validate()?;
    let mut out = String::from("freq_hz,duration_ms\n");
    for note in &song.notes {
        out.push_str(&format!("{},{}\n", note.freq_hz, note.duration_ms));
    }
    Ok(out)
}

/// 给导出文件名使用的安全片段：仅 ASCII 字母数字、下划线和连字符。
pub fn safe_filename_fragment(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_song_with_snake_case_fields() {
        let song = parse_song_import(
            "jingle.json",
            r#"{"name":"Jingle","notes":[{"freq_hz":587,"duration_ms":500},{"freq_hz":0,"duration_ms":250}]}"#,
        )
        .unwrap();
        assert_eq!(song.name, "Jingle");
        assert_eq!(
            song.notes,
            vec![
                Note { freq_hz: 587, duration_ms: 500 },
                Note { freq_hz: 0, duration_ms: 250 }
            ]
        );
    }

    #[test]
    fn parses_bare_array_and_camel_case_fields() {
        let song = parse_song_import(
            "My Melody.json",
            r#"[{"freqHz":440,"durationMs":100},{"freq":880,"duration":200}]"#,
        )
        .unwrap();
        assert_eq!(song.name, "My Melody");
        assert_eq!(song.notes.len(), 2);
        assert_eq!(song.notes[1].freq_hz, 880);
    }

    #[test]
    fn csv_supports_bom_comments_header_and_blank_lines() {
        let csv = "\u{feff}# demo\n\nfreq_hz,duration_ms\n262,500\n0,250\n330,750\n";
        let song = parse_song_import("Frere Jacques.csv", csv).unwrap();
        assert_eq!(song.name, "Frere Jacque"); // 12 字节上限
        assert_eq!(song.notes.len(), 3);
        assert_eq!(song.notes[1], Note { freq_hz: 0, duration_ms: 250 });
    }

    #[test]
    fn rejects_bad_imports_with_actionable_messages() {
        let bad_json = parse_song_import("x.json", "{\"name\":\"x\",\"notes\":[{\"freq_hz\":440}]}").unwrap_err();
        assert!(bad_json.to_string().contains("duration_ms"));
        let too_many = parse_song_import("x.csv", "freq_hz,duration_ms\n440,100\n30001,1\n").unwrap_err();
        assert!(too_many.to_string().contains("第 2 行") || too_many.to_string().contains("第 3 行"));
        let long_name = parse_song_import("x.json", "{\"name\":\"ThisNameIsWayTooLong\",\"notes\":[{\"freq_hz\":440,\"duration_ms\":100}]}").unwrap_err();
        assert!(long_name.to_string().contains("12 字节"));
        assert!(parse_song_import("x.json", "[]").is_err());
    }

    #[test]
    fn export_roundtrips_via_import() {
        let song = Song {
            name: "晴天".into(),
            notes: vec![Note { freq_hz: 523, duration_ms: 250 }, Note { freq_hz: 0, duration_ms: 125 }],
        };
        let json = song_to_json(&song).unwrap();
        assert!(json.contains("\"freq_hz\": 523"));
        assert_eq!(parse_song_import("export.json", &json).unwrap(), song);
        let csv = song_to_csv(&song).unwrap();
        assert_eq!(csv, "freq_hz,duration_ms\n523,250\n0,125\n");
        let parsed_csv = parse_song_import("song.csv", &csv).unwrap();
        assert_eq!(parsed_csv.notes, song.notes);
    }

    #[test]
    fn filename_fragment_is_safe() {
        assert_eq!(safe_filename_fragment("WeWish/Xmas:1", "track"), "WeWish_Xmas_1");
        assert_eq!(safe_filename_fragment("晴天", "track"), "track");
    }
}
