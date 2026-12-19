//! 标准 MIDI 文件导入：解析速度、选取最高声部并整理为单音旋律。
//!
//! - 支持 Format 0/1/2、变速度、运行状态等标准 SMF（由 midly 解析）。
//! - 忽略第 10 通道（MIDI channel 9）的打击乐。
//! - 在任意时刻取“正在发声的最高音”作为主旋律；和弦不会再原样保留。
//! - 文件名或首个 TrackName 作为歌曲名，自动裁到 12 字节以内。

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};

use crate::imports::fit_song_name_hint;
use crate::melody::{fit_runs_to_song, RawRun};
use crate::protocol::Note;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedMelody {
    pub notes: Vec<Note>,
    pub title: String,
    pub transposed_semitones: i32,
    pub original_note_count: usize,
    pub truncated: bool,
    /// 是否经过蜂鸣器长音简化（MIDI 导入保持原节奏，为 false）。
    pub simplified: bool,
    /// 原音频 / MIDI 的时长（毫秒）；用于导入摘要。
    pub source_duration_ms: u32,
    /// 长音简化的基础步长（毫秒）；MIDI / 文本为 0。
    pub step_ms: u32,
}

enum TempoMap {
    Metrical { ppq: u64, changes: Vec<(u64, u64)> },
    Timecode { ticks_per_second: f64 },
}

impl TempoMap {
    fn from_smf(smf: &Smf<'_>) -> Result<Self, String> {
        match smf.header.timing {
            Timing::Metrical(ppq) => {
                let ppq = u64::from(ppq.as_int());
                if ppq == 0 {
                    return Err("MIDI 的每拍 tick 数为 0，无法计算时间".to_string());
                }
                // 默认 120 BPM。收集所有轨道里的速度事件，并处理同一 tick 的覆盖。
                let mut all: Vec<(u64, u64)> = vec![(0, 500_000)];
                for track in &smf.tracks {
                    let mut tick = 0u64;
                    for event in track {
                        tick = tick.saturating_add(u64::from(event.delta.as_int()));
                        if let TrackEventKind::Meta(MetaMessage::Tempo(tempo)) = event.kind {
                            let micros = u64::from(tempo.as_int()).max(1);
                            all.push((tick, micros));
                        }
                    }
                }
                all.sort_by_key(|(tick, _)| *tick);
                let mut changes: Vec<(u64, u64)> = Vec::with_capacity(all.len());
                for (tick, micros) in all {
                    if let Some(last) = changes.last_mut() {
                        if last.0 == tick {
                            last.1 = micros;
                            continue;
                        }
                    }
                    if tick == 0 {
                        if let Some(first) = changes.first_mut() {
                            first.1 = micros;
                        } else {
                            changes.push((0, micros));
                        }
                    } else {
                        changes.push((tick, micros));
                    }
                }
                if changes.first().map(|c| c.0) != Some(0) {
                    changes.insert(0, (0, 500_000));
                }
                Ok(Self::Metrical { ppq, changes })
            }
            Timing::Timecode(fps, subframe) => {
                let ticks_per_second = f64::from(fps.as_f32()) * f64::from(subframe);
                if ticks_per_second <= 0.0 {
                    return Err("MIDI 的 SMPTE 时间基准无效".to_string());
                }
                Ok(Self::Timecode { ticks_per_second })
            }
        }
    }

    fn tick_to_ms(&self, tick: u64) -> f64 {
        match self {
            Self::Timecode { ticks_per_second } => tick as f64 / ticks_per_second * 1000.0,
            Self::Metrical { ppq, changes } => {
                let mut last_tick = 0u64;
                let mut tempo = 500_000u64;
                let mut micros = 0u128;
                for &(change_tick, new_tempo) in changes {
                    if change_tick == 0 {
                        tempo = new_tempo;
                        last_tick = 0;
                        continue;
                    }
                    if change_tick >= tick {
                        break;
                    }
                    micros += u128::from(change_tick.saturating_sub(last_tick))
                        * u128::from(tempo);
                    last_tick = change_tick;
                    tempo = new_tempo;
                }
                micros += u128::from(tick.saturating_sub(last_tick)) * u128::from(tempo);
                micros as f64 / *ppq as f64 / 1000.0
            }
        }
    }
}

fn decode_meta_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_matches('\0')
        .trim()
        .to_string()
}

fn file_stem_hint(file_name: &str) -> String {
    Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("MIDI")
        .to_string()
}

#[derive(Debug, Clone, Copy)]
struct RawNote {
    start_ms: u32,
    end_ms: u32,
    key: u8,
    velocity: u8,
}

/// 解析 MIDI 字节并提取单音主旋律。
pub fn import_midi(file_name: &str, data: &[u8]) -> Result<ExtractedMelody, String> {
    if data.is_empty() {
        return Err("MIDI 文件为空".to_string());
    }
    let smf = Smf::parse(data).map_err(|e| format!("MIDI 解析失败：{e}"))?;
    if smf.tracks.is_empty() {
        return Err("MIDI 文件没有任何轨道".to_string());
    }
    let tempo_map = TempoMap::from_smf(&smf)?;

    // 先解析所有音符的开 / 关 tick（同一通道同一键使用先进先出配对）。
    let mut tick_notes: Vec<(u64, u64, u8, u8)> = Vec::new();
    let mut title: Option<String> = None;
    for track in &smf.tracks {
        let mut tick = 0u64;
        let mut active: HashMap<(u8, u8), Vec<(u64, u8)>> = HashMap::new();
        for event in track {
            tick = tick.saturating_add(u64::from(event.delta.as_int()));
            match event.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(bytes)) if title.is_none() => {
                    let name = decode_meta_text(bytes);
                    if !name.is_empty() {
                        title = Some(name);
                    }
                }
                TrackEventKind::Midi { channel, message } => {
                    let channel = channel.as_int();
                    if channel == 9 {
                        continue; // GM 打击乐通道
                    }
                    match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            active
                                .entry((channel, key.as_int()))
                                .or_default()
                                .push((tick, vel.as_int()));
                        }
                        MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                            if let Some(stack) = active.get_mut(&(channel, key.as_int())) {
                                if !stack.is_empty() {
                                    let (start, velocity) = stack.remove(0);
                                    if tick > start {
                                        tick_notes.push((start, tick, key.as_int(), velocity));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let track_end = tick;
        for ((_, key), stack) in active {
            for (start, velocity) in stack {
                if track_end > start {
                    tick_notes.push((start, track_end, key, velocity));
                }
            }
        }
    }
    if tick_notes.is_empty() {
        return Err("这个 MIDI 里没有找到非打击乐音符；请确认文件包含旋律声部".to_string());
    }

    // tick -> 毫秒（取整到 u32），过滤太短的装饰音。
    let mut notes: Vec<RawNote> = Vec::with_capacity(tick_notes.len());
    for (start_tick, end_tick, key, velocity) in tick_notes {
        let start_ms = tempo_map.tick_to_ms(start_tick).max(0.0);
        let end_ms = tempo_map.tick_to_ms(end_tick).max(start_ms);
        if end_ms - start_ms < 15.0 {
            continue;
        }
        let start_ms = start_ms.min(f64::from(u32::MAX)) as u32;
        let end_ms = end_ms.round().clamp(f64::from(start_ms + 20), f64::from(u32::MAX)) as u32;
        notes.push(RawNote { start_ms, end_ms, key, velocity });
    }
    if notes.is_empty() {
        return Err("MIDI 中只有极短的装饰音，没有可用的旋律音符".to_string());
    }
    notes.sort_by_key(|n| (n.start_ms, n.end_ms, std::cmp::Reverse(n.key)));
    // 防止异常巨大的 MIDI 拖慢交互：只分析最早的 4000 个音符事件。
    if notes.len() > 4_000 {
        notes.truncate(4_000);
    }

    // 扫描线：在每个时间区间选择正在发声的最高音（同音高取力度较大者）。
    let mut times = BTreeSet::new();
    for note in &notes {
        times.insert(note.start_ms);
        times.insert(note.end_ms);
    }
    let times: Vec<u32> = times.into_iter().collect();
    let mut runs: Vec<RawRun> = Vec::new();
    for pair in times.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if end <= start {
            continue;
        }
        let mut best: Option<(u8, u8)> = None;
        for note in &notes {
            if note.start_ms <= start && note.end_ms >= end {
                let better = match best {
                    None => true,
                    Some((key, velocity)) => {
                        note.key > key || (note.key == key && note.velocity > velocity)
                    }
                };
                if better {
                    best = Some((note.key, note.velocity));
                }
            }
        }
        let key = best.map(|(key, _)| key);
        let duration = end - start;
        // 同一音高在边界处重新起音时，即便 MIDI 没有留空隙，也要为蜂鸣器
        // 插入一个很短的发声间隔，否则重复音会被合并成一个长音。
        let rearticulated = key
            .map(|k| notes.iter().any(|n| n.key == k && n.start_ms == start))
            .unwrap_or(false);
        if let Some(last) = runs.last_mut() {
            if last.key == key {
                if rearticulated {
                    let gap = 30u32.min(last.duration_ms.saturating_sub(80));
                    last.duration_ms = last.duration_ms.saturating_sub(gap);
                    runs.push(RawRun {
                        key: None,
                        duration_ms: if gap > 0 { gap } else { 30 },
                    });
                } else {
                    last.duration_ms = last.duration_ms.saturating_add(duration);
                    continue;
                }
            }
        }
        runs.push(RawRun { key, duration_ms: duration });
    }

    let fit = fit_runs_to_song(&runs)?;
    let title_hint = title.unwrap_or_else(|| file_stem_hint(file_name));
    let source_duration_ms = fit
        .notes
        .iter()
        .map(|note| u32::from(note.duration_ms))
        .sum();
    Ok(ExtractedMelody {
        notes: fit.notes,
        title: fit_song_name_hint(&title_hint),
        transposed_semitones: fit.transposed_semitones,
        original_note_count: fit.original_note_count,
        truncated: fit.truncated,
        simplified: false,
        source_duration_ms,
        step_ms: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vlq(mut value: u32) -> Vec<u8> {
        let mut out = vec![(value & 0x7F) as u8];
        value >>= 7;
        while value > 0 {
            out.push(((value & 0x7F) as u8) | 0x80);
            value >>= 7;
        }
        out.reverse();
        out
    }

    fn smf(ppq: u16, tracks: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"MThd");
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // Format 0（单轨）
        out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        out.extend_from_slice(&ppq.to_be_bytes());
        for track in tracks {
            out.extend_from_slice(b"MTrk");
            out.extend_from_slice(&(track.len() as u32).to_be_bytes());
            out.extend_from_slice(&track);
        }
        out
    }

    fn delta(ms: u32, data: &[u8]) -> Vec<u8> {
        let mut out = vlq(ms);
        out.extend_from_slice(data);
        out
    }

    fn end_track() -> Vec<u8> {
        vec![0x00, 0xFF, 0x2F, 0x00]
    }

    fn tempo_event(tick: u32, micros: u32) -> Vec<u8> {
        let mut out = vlq(tick);
        out.extend_from_slice(&[0xFF, 0x51, 0x03]);
        out.push(((micros >> 16) & 0xFF) as u8);
        out.push(((micros >> 8) & 0xFF) as u8);
        out.push((micros & 0xFF) as u8);
        out
    }

    fn name_event(name: &str) -> Vec<u8> {
        let mut out = vec![0x00, 0xFF, 0x03];
        out.extend_from_slice(&vlq(name.len() as u32));
        out.extend_from_slice(name.as_bytes());
        out
    }

    #[test]
    fn extracts_simple_melody_with_timing_and_octave_fit() {
        // 480 ticks/拍、120 BPM：每音 480 tick = 500 ms。
        let mut track = Vec::new();
        track.extend(name_event("Test Melody"));
        track.extend(tempo_event(0, 500_000));
        for (start, end, key) in [(0, 480, 0x3C), (480, 960, 0x40), (960, 1440, 0x43)] {
            if start == 0 {
                track.extend(delta(0, &[0x90, key, 0x64]));
                track.extend(delta(480, &[0x80, key, 0x00]));
            } else {
                track.extend(delta(0, &[0x90, key, 0x64]));
                track.extend(delta(480, &[0x80, key, 0x00]));
            }
            let _ = end;
        }
        track.extend(end_track());
        let bytes = smf(480, vec![track]);
        let result = import_midi("fallback.mid", &bytes).unwrap();
        assert_eq!(result.title, "Test Melody");
        assert_eq!(result.notes.len(), 3);
        assert_eq!(result.notes[0].freq_hz, 523); // C5，整体上移一个八度
        assert_eq!(result.notes[1].freq_hz, 659);
        assert_eq!(result.notes[2].freq_hz, 784);
        assert_eq!(result.notes[0].duration_ms, 500);
        assert_eq!(result.transposed_semitones, 12);
        assert!(!result.truncated);
    }

    #[test]
    fn skyline_picks_highest_note_from_chords() {
        let mut track = Vec::new();
        track.extend(tempo_event(0, 500_000));
        // 同时按下 C4 与 E4；E4 是主旋律，C4 不应产生额外步骤。
        track.extend(delta(0, &[0x90, 0x3C, 0x50]));
        track.extend(delta(0, &[0x90, 0x40, 0x64]));
        track.extend(delta(480, &[0x80, 0x40, 0x00]));
        track.extend(delta(0, &[0x80, 0x3C, 0x00]));
        track.extend(delta(0, &[0x90, 0x43, 0x64]));
        track.extend(delta(480, &[0x80, 0x43, 0x00]));
        track.extend(end_track());
        let result = import_midi("chord.mid", &smf(480, vec![track])).unwrap();
        // 两个音 E4、G4；中位数偏离 C5 不足一个八度，保持原八度。
        assert_eq!(result.notes.len(), 2);
        assert_eq!(result.notes[0].freq_hz, 330);
        assert_eq!(result.notes[1].freq_hz, 392);
        assert_eq!(result.title, "chord");
    }

    #[test]
    fn honors_tempo_changes_and_percussion_channel_is_ignored() {
        let mut track = Vec::new();
        track.extend(tempo_event(0, 1_000_000)); // 60 BPM：480 tick = 1000 ms
        track.extend(delta(0, &[0x90, 0x3C, 0x64]));
        track.extend(delta(480, &[0x80, 0x3C, 0x00]));
        track.extend(tempo_event(0, 500_000)); // 之后恢复 120 BPM：480 tick = 500 ms
        track.extend(delta(0, &[0x90, 0x40, 0x64]));
        // 通道 10（索引 9）的鼓声不应作为旋律
        track.extend(delta(0, &[0x99, 36, 0x7F]));
        track.extend(delta(480, &[0x80, 0x40, 0x00]));
        track.extend(delta(0, &[0x89, 36, 0x00]));
        track.extend(end_track());
        let result = import_midi("tempo.mid", &smf(480, vec![track])).unwrap();
        // C4 + E4，整体移到 C5 + E5。
        assert_eq!(result.notes.len(), 2);
        assert_eq!(result.notes[0].duration_ms, 1000);
        assert_eq!(result.notes[1].duration_ms, 500);
    }

    #[test]
    fn keeps_repeated_same_pitch_notes_separated_by_a_short_gap() {
        let mut track = Vec::new();
        track.extend(tempo_event(0, 500_000));
        // 两个连续的 C4 八分音符（每个 240 tick = 250 ms），中间没有静音。
        track.extend(delta(0, &[0x90, 0x3C, 0x64]));
        track.extend(delta(240, &[0x80, 0x3C, 0x00]));
        track.extend(delta(0, &[0x90, 0x3C, 0x64]));
        track.extend(delta(240, &[0x80, 0x3C, 0x00]));
        track.extend(end_track());
        let result = import_midi("repeat.mid", &smf(480, vec![track])).unwrap();
        assert_eq!(result.notes.len(), 3);
        assert_eq!(result.notes[0].freq_hz, 523);
        assert_eq!(result.notes[1].freq_hz, 0);
        assert_eq!(result.notes[1].duration_ms, 30);
        assert_eq!(result.notes[2].freq_hz, 523);
        assert_eq!(result.original_note_count, 2);
    }

    #[test]
    fn rejects_empty_non_melodic_or_invalid_midi() {
        assert!(import_midi("empty.mid", &[]).is_err());
        assert!(import_midi("bad.mid", b"not a midi file").is_err());
        let mut track = Vec::new();
        track.extend(delta(0, &[0x99, 36, 0x7F]));
        track.extend(delta(240, &[0x89, 36, 0x00]));
        track.extend(end_track());
        let only_drums = smf(480, vec![track]);
        let err = import_midi("drums.mid", &only_drums).unwrap_err();
        assert!(err.contains("非打击乐"));
    }
}
