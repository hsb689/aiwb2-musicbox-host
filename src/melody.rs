//! 把 MIDI 或音频分析得到的原始音符 / 休止序列整理成蜂鸣器可播放的单音旋律。
//!
//! 目标音域为 G3–G6（约 196–1568 Hz），兼顾无源蜂鸣器的响度与听感；
//! 整体按八度移调后，把超出音域的音再折叠回该范围。所有休止 / 发声时长
//! 四舍五入到 10 ms，并限制总步骤数不超过协议上限 512。

use crate::protocol::{Note, MAX_NOTES};

/// 以 10 ms 为粒度的一步；`key = None` 表示休止。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawRun {
    pub key: Option<u8>,
    pub duration_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MelodyFit {
    pub notes: Vec<Note>,
    pub transposed_semitones: i32,
    pub original_note_count: usize,
    pub truncated: bool,
}

const MIN_VOICED_MS: u32 = 40;
// 协议本身允许单步最长 30 秒。完整歌曲经过长音简化后，连续同音可能持续
// 数秒到十几秒，因此这里不再人为截短到 3 秒 / 1.8 秒。
const MAX_VOICED_MS: u32 = 30_000;
const MAX_REST_MS: u32 = 30_000;
const TARGET_KEY: f64 = 72.0; // C5，约 523 Hz
const MIN_KEY: i32 = 55; // G3，约 196 Hz
const MAX_KEY: i32 = 91; // G6，约 1568 Hz

fn merge_runs(input: Vec<RawRun>) -> Vec<RawRun> {
    let mut out: Vec<RawRun> = Vec::with_capacity(input.len());
    for run in input {
        if run.duration_ms == 0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if last.key == run.key {
                last.duration_ms = last.duration_ms.saturating_add(run.duration_ms);
                continue;
            }
        }
        out.push(run);
    }
    out
}

fn quantize_ms(ms: u32) -> u16 {
    let rounded = ((ms as f64 / 10.0).round() as u32).saturating_mul(10);
    rounded.clamp(30, 30_000) as u16
}

pub fn key_to_hz(key: u8) -> u16 {
    let hz = 440.0 * 2.0_f64.powf((key as f64 - 69.0) / 12.0);
    hz.round().clamp(1.0, 20_000.0) as u16
}

/// 整理原始序列。输入应已按时间顺序排列。
pub fn fit_runs_to_song(input: &[RawRun]) -> Result<MelodyFit, String> {
    // 只接受通用 MIDI 音高 12..=108（C0..C8）；越界音当作休止。
    let mut runs: Vec<RawRun> = input
        .iter()
        .map(|r| RawRun {
            key: r.key.filter(|k| (12..=108).contains(k)),
            duration_ms: r.duration_ms,
        })
        .collect();
    runs = merge_runs(runs);

    // 过短的“发声”通常是滑音、和弦错位或检测毛刺，转为休止后再合并。
    for run in &mut runs {
        if run.key.is_some() && run.duration_ms < MIN_VOICED_MS {
            run.key = None;
        }
    }
    runs = merge_runs(runs);

    // 很短的休止如果夹在两个不同音之间可以忽略；同音之间的短休止保留，
    // 因为它是“同一音重复两次”与“一个长音”的唯一区别。
    let mut cleaned: Vec<RawRun> = Vec::with_capacity(runs.len());
    for (index, run) in runs.iter().enumerate() {
        if run.key.is_none() && run.duration_ms < 50 {
            let prev_key = runs[..index].iter().rev().find_map(|r| r.key);
            let next_key = runs[index + 1..].iter().find_map(|r| r.key);
            let separates_repeat = prev_key.is_some() && prev_key == next_key && run.duration_ms >= 30;
            if !separates_repeat {
                continue;
            }
        }
        cleaned.push(*run);
    }
    let mut runs = merge_runs(cleaned);

    for run in &mut runs {
        if run.key.is_some() {
            run.duration_ms = run.duration_ms.clamp(MIN_VOICED_MS, MAX_VOICED_MS);
        } else {
            run.duration_ms = run.duration_ms.min(MAX_REST_MS);
        }
    }

    let trim = |runs: &mut Vec<RawRun>| {
        while runs.first().map(|r| r.key.is_none()).unwrap_or(false) {
            runs.remove(0);
        }
        while runs.last().map(|r| r.key.is_none()).unwrap_or(false) {
            runs.pop();
        }
    };
    trim(&mut runs);
    let original_note_count = runs.iter().filter(|r| r.key.is_some()).count();
    if original_note_count == 0 {
        return Err("没有提取到可用的旋律音高；请换一个更清晰的 MIDI 或单音乐器 / 哼唱音频".to_string());
    }

    // 超过 512 步时，优先删掉不承担“重复音间隔”的最短休止；如果仍超限，
    // 保留前 512 步并标记 truncated。
    let mut out = runs.clone();
    let mut truncated = false;
    while out.len() > MAX_NOTES {
        let mut shortest_removable_rest: Option<(usize, u32)> = None;
        for index in 0..out.len() {
            if out[index].key.is_some() {
                continue;
            }
            let prev_key = index.checked_sub(1).and_then(|i| out[i].key);
            let next_key = out.get(index + 1).and_then(|r| r.key);
            let protects_repeat =
                prev_key.is_some() && prev_key == next_key && out[index].duration_ms >= 30;
            if protects_repeat {
                continue;
            }
            if shortest_removable_rest
                .map(|(_, d)| out[index].duration_ms < d)
                .unwrap_or(true)
            {
                shortest_removable_rest = Some((index, out[index].duration_ms));
            }
        }
        if let Some((index, _)) = shortest_removable_rest {
            out.remove(index);
            out = merge_runs(out);
            truncated = true;
        } else {
            break;
        }
    }
    if out.len() > MAX_NOTES {
        out.truncate(MAX_NOTES);
        while out.last().map(|r| r.key.is_none()).unwrap_or(false) {
            out.pop();
        }
        truncated = true;
    }
    trim(&mut out);

    // 根据中位数音高整体移调八度，再逐音折叠到目标音域。
    let mut sounding_keys: Vec<i32> = out
        .iter()
        .filter_map(|r| r.key.map(i32::from))
        .collect();
    sounding_keys.sort_unstable();
    let median = sounding_keys[sounding_keys.len() / 2] as f64;
    let octave_shift = ((TARGET_KEY - median) / 12.0).round() as i32;
    let transposed_semitones = octave_shift * 12;

    let mut notes: Vec<Note> = Vec::with_capacity(out.len());
    for run in out {
        match run.key {
            None => notes.push(Note {
                freq_hz: 0,
                duration_ms: quantize_ms(run.duration_ms),
            }),
            Some(key) => {
                let mut folded = i32::from(key) + transposed_semitones;
                while folded < MIN_KEY {
                    folded += 12;
                }
                while folded > MAX_KEY {
                    folded -= 12;
                }
                notes.push(Note {
                    freq_hz: key_to_hz(folded as u8),
                    duration_ms: quantize_ms(run.duration_ms),
                });
            }
        }
    }
    // 去掉可能由尾部休止截断造成的尾部休止。
    while notes.last().map(|n| n.freq_hz == 0).unwrap_or(false) {
        notes.pop();
    }
    if notes.is_empty() {
        return Err("没有提取到可播放的旋律".to_string());
    }
    Ok(MelodyFit {
        notes,
        transposed_semitones,
        original_note_count,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transposes_octaves_into_buzzer_range() {
        let input = vec![
            RawRun { key: Some(48), duration_ms: 500 },
            RawRun { key: None, duration_ms: 200 },
            RawRun { key: Some(52), duration_ms: 500 },
        ];
        let fit = fit_runs_to_song(&input).unwrap();
        assert_eq!(fit.transposed_semitones, 24);
        assert_eq!(fit.notes.len(), 3);
        assert_eq!(fit.notes[0].freq_hz, 523); // C5
        assert_eq!(fit.notes[1].freq_hz, 0);
        assert_eq!(fit.notes[2].freq_hz, 659); // E5
        assert!(!fit.truncated);
    }

    #[test]
    fn keeps_short_repeat_gaps_but_drops_other_tiny_rests() {
        let input = vec![
            RawRun { key: Some(72), duration_ms: 300 },
            RawRun { key: None, duration_ms: 35 },
            RawRun { key: Some(72), duration_ms: 300 },
            RawRun { key: None, duration_ms: 35 },
            RawRun { key: Some(76), duration_ms: 300 },
        ];
        let fit = fit_runs_to_song(&input).unwrap();
        assert_eq!(fit.notes.len(), 4);
        assert_eq!(fit.notes[0].freq_hz, 523);
        assert_eq!(fit.notes[1].freq_hz, 0); // repeated note keeps its short gap
        assert_eq!(fit.notes[2].freq_hz, 523);
        assert_eq!(fit.notes[3].freq_hz, 659); // rest before a different note is dropped
    }

    #[test]
    fn caps_steps_at_512_and_reports_truncation() {
        let input: Vec<RawRun> = (0..600)
            .map(|i| RawRun { key: Some((60 + (i % 12)) as u8), duration_ms: 120 })
            .collect();
        let fit = fit_runs_to_song(&input).unwrap();
        assert_eq!(fit.notes.len(), 512);
        assert!(fit.truncated);
        assert_eq!(fit.original_note_count, 600);
        assert!(fit.notes.iter().all(|n| n.freq_hz >= 196 && n.freq_hz <= 1568));
    }

    #[test]
    fn removes_rests_before_truncating_voiced_notes() {
        let mut input = Vec::new();
        for i in 0..300 {
            input.push(RawRun { key: Some((60 + (i % 7)) as u8), duration_ms: 100 });
            input.push(RawRun { key: None, duration_ms: 80 + (i as u32 % 5) * 20 });
        }
        input.pop();
        let fit = fit_runs_to_song(&input).unwrap();
        assert_eq!(fit.notes.len(), 512);
        assert!(fit.truncated);
        assert_eq!(fit.original_note_count, 300);
        assert_eq!(fit.notes.iter().filter(|n| n.freq_hz > 0).count(), 300);
    }

    #[test]
    fn rejects_empty_or_noise_only_input() {
        assert!(fit_runs_to_song(&[]).is_err());
        assert!(fit_runs_to_song(&[RawRun { key: None, duration_ms: 500 }]).is_err());
        assert!(fit_runs_to_song(&[RawRun { key: Some(60), duration_ms: 10 }]).is_err());
    }
}
