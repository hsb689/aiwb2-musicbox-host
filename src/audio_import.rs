//! 音频文件导入：用 Symphonia 解码，再提取适合无源蜂鸣器的长音简化旋律。
//!
//! 支持 WAV / PCM、MP3、FLAC、OGG Vorbis、M4A / AAC（由 Cargo feature 决定）。
//!
//! 这里不是“伴奏分离”或高保真扒谱。针对完整歌曲混音，处理流程为：
//! 1. 降采样到约 8 kHz，每 25 ms 做一次 1024 点 Hann 窗频谱分析；
//! 2. 对 E4–F6 的每个 MIDI 音高计算谐波显著度，再用 Viterbi 平滑音高轨迹
//!    （偏向较高、持续的主旋律声部，抑制伴奏低频和短促毛刺）；
//! 3. 以 250 ms 为基础步长取多数音高，合并连续同音；若仍超过协议上限 512 步，
//!    从最短的音符 / 休止开始合并到相邻段，使整首歌尽量保留完整时长并落在
//!    512 步内。这样不会再把整首歌截成 40 秒的“滴滴滴”。
//!
//! 对单音乐器 / 口哨 / 清晰哼唱录音仍能较好地还原音高；对和弦密集的完整歌曲，
//! 结果是主旋律的近似简化版，而不是原曲编曲。最多分析前 240 秒。

use std::f64::consts::PI as PI64;
use std::f32::consts::PI;
use std::io::Cursor;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::default::{get_codecs, get_probe};

use crate::imports::fit_song_name_hint;
use crate::melody::{fit_runs_to_song, RawRun};
use crate::midi_import::ExtractedMelody;
use crate::protocol::MAX_NOTES;

const MAX_ANALYSIS_SECONDS: usize = 240;
const TARGET_SAMPLE_RATE: f64 = 8_000.0;
const FFT_WINDOW: usize = 1024;
const HOP_SECONDS: f64 = 0.025;

/// 主旋律搜索范围：E4（约 330 Hz）到 F6（约 1397 Hz）。
/// 低于 E4 的大多是伴奏 / 贝斯；太高的音会折叠回蜂鸣器音域。
const MELODY_MIN_MIDI: u8 = 64;
const MELODY_MAX_MIDI: u8 = 89;
const MELODY_STATES: usize = (MELODY_MAX_MIDI - MELODY_MIN_MIDI + 1) as usize;

/// 基础步长 10 帧 × 25 ms = 250 ms；即使原曲很快，蜂鸣器也不会被切成碎音。
const BASE_BLOCK_FRAMES: usize = 10;
/// 12 秒以内的短音频仍用 4 帧（约 100 ms）的细粒度，保留短暂休止。
const SHORT_AUDIO_FRAMES: usize = 480;
const SHORT_BLOCK_FRAMES: usize = 4;

/// 谐波显著度权重：基频最重要，高次谐波依次递减。
const HARMONIC_WEIGHTS: [f32; 5] = [1.0, 0.5, 0.3, 0.2, 0.12];
/// 音高轨迹的轻微“高音优先”偏置：混音里旋律通常比伴奏高。
const REGISTER_PRIOR: f32 = 0.02;
const TRANSITION_JUMP_COST: f32 = 0.06;
const OCTAVE_JUMP_COST: f32 = 2.0;
const REST_SWITCH_COST: f32 = 0.4;
const REST_ACTIVE_EMISSION: f32 = 0.10;
const REST_SILENT_EMISSION: f32 = 0.50;
const SALIENCE_FLOOR: f32 = 0.015;

fn file_stem_hint(file_name: &str) -> String {
    Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Music")
        .to_string()
}

/// 解码音频为单声道 f32 样本和采样率；最多取前 `MAX_ANALYSIS_SECONDS` 秒。
fn decode_audio(file_name: &str, data: &[u8]) -> Result<(Vec<f32>, u32), String> {
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(file_name).extension().and_then(|e| e.to_str()) {
        hint.with_extension(&ext.to_ascii_lowercase());
    }
    let source = Box::new(Cursor::new(data.to_vec()));
    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
    let probed = get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("无法识别音频格式或文件已损坏：{e}"))?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|track| {
            track.codec_params.codec != CODEC_TYPE_NULL
                && track.codec_params.sample_rate.is_some()
        })
        .or_else(|| format.default_track())
        .ok_or_else(|| "音频文件没有可解码的音轨".to_string())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let sample_rate = codec_params
        .sample_rate
        .ok_or_else(|| "无法从音频文件读取采样率".to_string())?;
    if sample_rate == 0 {
        return Err("音频采样率为 0，无法分析".to_string());
    }
    let mut decoder = get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("当前构建不支持该音频编码，或编码参数无效：{e}"))?;

    let max_frames = sample_rate as usize * MAX_ANALYSIS_SECONDS;
    let mut mono: Vec<f32> = Vec::with_capacity(max_frames.min(sample_rate as usize * 30));
    loop {
        if mono.len() >= max_frames {
            break;
        }
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                return Err("音频流在解码过程中改变编码参数，暂不支持此文件".to_string());
            }
            Err(e) => return Err(format!("读取音频数据失败：{e}")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(e)) => {
                // 某些 MP3 的首包或损坏尾包会产生可跳过的解码告警；连续失败最终由空结果处理。
                if e.contains("end of stream") || e.contains("EOF") {
                    break;
                }
                return Err(format!("音频解码失败：{e}"));
            }
            Err(e) => return Err(format!("音频解码失败：{e}")),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let mut sample_buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        sample_buffer.copy_interleaved_ref(decoded);
        for frame in sample_buffer.samples().chunks_exact(channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum / channels as f32);
            if mono.len() >= max_frames {
                break;
            }
        }
    }
    if mono.len() < (sample_rate as usize / 5).max(800) {
        return Err("音频太短或没有解码出足够的音频样本（至少需要约 0.5 秒有效声音）".to_string());
    }
    Ok((mono, sample_rate))
}

/// 低通降采样（分块平均）到约 8 kHz，足够覆盖 E4–F6 的主旋律基频。
fn downsample_for_pitch(samples: &[f32], sample_rate: u32) -> (Vec<f32>, f64) {
    let factor = ((sample_rate as f64 / TARGET_SAMPLE_RATE).round() as usize).max(1);
    if factor == 1 {
        return (samples.to_vec(), f64::from(sample_rate));
    }
    let mut out = Vec::with_capacity(samples.len() / factor + 1);
    for chunk in samples.chunks_exact(factor) {
        let sum: f32 = chunk.iter().copied().sum();
        out.push(sum / factor as f32);
    }
    let rate = f64::from(sample_rate) / factor as f64;
    (out, rate)
}

fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|x| x * x).sum::<f32>() / frame.len() as f32).sqrt()
}

/// 固定长度（1024，2 的幂）的迭代式基 2 FFT；预计算位反转表和旋转因子。
struct FftPlan {
    n: usize,
    bit_reverse: Vec<usize>,
    twiddle_cos: Vec<f32>,
    twiddle_sin: Vec<f32>,
}

impl FftPlan {
    fn new(n: usize) -> Self {
        assert!(n.is_power_of_two(), "FFT 长度必须是 2 的幂");
        let bits = n.trailing_zeros();
        let mut bit_reverse = vec![0usize; n];
        for (i, slot) in bit_reverse.iter_mut().enumerate() {
            *slot = ((i as u32).reverse_bits() >> (32 - bits)) as usize;
        }
        let mut twiddle_cos = vec![0.0f32; n / 2];
        let mut twiddle_sin = vec![0.0f32; n / 2];
        for k in 0..n / 2 {
            let angle = -2.0 * PI * k as f32 / n as f32;
            twiddle_cos[k] = angle.cos();
            twiddle_sin[k] = angle.sin();
        }
        Self {
            n,
            bit_reverse,
            twiddle_cos,
            twiddle_sin,
        }
    }

    /// 对 `frame` 做加窗 FFT，将 `n / 2 + 1` 个幅度谱写入 `out`（按 `n / 4` 归一化）。
    fn magnitudes(
        &self,
        frame: &[f32],
        window: &[f32],
        re: &mut [f32],
        im: &mut [f32],
        out: &mut [f32],
    ) {
        let n = self.n;
        for i in 0..n {
            let j = self.bit_reverse[i];
            re[j] = frame[i] * window[i];
            im[j] = 0.0;
        }
        let mut len = 2usize;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let tw = k * step;
                    let wr = self.twiddle_cos[tw];
                    let wi = self.twiddle_sin[tw];
                    let a = start + k;
                    let b = a + half;
                    let vr = re[b] * wr - im[b] * wi;
                    let vi = re[b] * wi + im[b] * wr;
                    let ur = re[a];
                    let ui = im[a];
                    re[a] = ur + vr;
                    im[a] = ui + vi;
                    re[b] = ur - vr;
                    im[b] = ui - vi;
                }
            }
            len <<= 1;
        }
        let scale = 4.0 / n as f32;
        for k in 0..=n / 2 {
            out[k] = (re[k] * re[k] + im[k] * im[k]).sqrt() * scale;
        }
    }
}

/// 预先算好每个音高、每次谐波对应的 FFT bin 和插值系数。
struct Partial {
    low_bin: usize,
    frac: f32,
    weight: f32,
}

fn melody_partials(rate: f64) -> Vec<Vec<Partial>> {
    let nyquist = rate / 2.0;
    let mut all = Vec::with_capacity(MELODY_STATES);
    for midi in MELODY_MIN_MIDI..=MELODY_MAX_MIDI {
        let f0 = 440.0 * 2.0_f64.powf((f64::from(midi) - 69.0) / 12.0);
        let mut partials = Vec::new();
        for (harmonic, &weight) in HARMONIC_WEIGHTS.iter().enumerate() {
            let freq = f0 * (harmonic + 1) as f64;
            if freq >= nyquist {
                break;
            }
            let bin = freq * FFT_WINDOW as f64 / rate;
            let low_bin = bin.floor() as usize;
            if low_bin + 1 >= FFT_WINDOW / 2 + 1 {
                break;
            }
            partials.push(Partial {
                low_bin,
                frac: (bin - low_bin as f64) as f32,
                weight,
            });
        }
        all.push(partials);
    }
    all
}

/// 计算每帧的归一化谐波显著度（帧优先布局）和 RMS。
fn compute_salience(
    signal: &[f32],
    rate: f64,
    hop: usize,
    frame_count: usize,
) -> (Vec<f32>, Vec<f32>) {
    let fft = FftPlan::new(FFT_WINDOW);
    let window: Vec<f32> = (0..FFT_WINDOW)
        .map(|i| {
            let phase = 2.0 * PI64 * i as f64 / (FFT_WINDOW - 1) as f64;
            (0.5 - 0.5 * phase.cos()) as f32
        })
        .collect();
    let partials = melody_partials(rate);
    let mut re = vec![0.0f32; FFT_WINDOW];
    let mut im = vec![0.0f32; FFT_WINDOW];
    let mut mags = vec![0.0f32; FFT_WINDOW / 2 + 1];
    let mut salience = vec![0.0f32; frame_count * MELODY_STATES];
    let mut rms = vec![0.0f32; frame_count];

    for frame_index in 0..frame_count {
        let start = frame_index * hop;
        let frame = &signal[start..start + FFT_WINDOW];
        rms[frame_index] = frame_rms(frame);
        fft.magnitudes(frame, &window, &mut re, &mut im, &mut mags);
        let row = &mut salience[frame_index * MELODY_STATES..(frame_index + 1) * MELODY_STATES];
        let mut max_salience = 0.0f32;
        for (state, partial_list) in partials.iter().enumerate() {
            let mut value = 0.0f32;
            for partial in partial_list {
                let magnitude = mags[partial.low_bin] * (1.0 - partial.frac)
                    + mags[partial.low_bin + 1] * partial.frac;
                value += magnitude * partial.weight;
            }
            row[state] = value;
            if value > max_salience {
                max_salience = value;
            }
        }
        if max_salience > 1e-8 {
            for value in row.iter_mut() {
                *value /= max_salience;
            }
        }
    }
    (salience, rms)
}

/// 用 Viterbi 在“每个音高 / 休止”状态之间求一条最平滑、且偏向高音声部的轨迹。
/// 返回每帧的 MIDI 音高；`-1` 表示休止。
fn track_melody(salience: &[f32], rms: &[f32], frame_count: usize) -> Vec<i16> {
    let states = MELODY_STATES;
    let rest = states;
    let total_states = states + 1;

    let mut sorted_rms = rms.to_vec();
    sorted_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let reference_rms = sorted_rms[(sorted_rms.len() as f32 * 0.90) as usize];
    let rms_threshold = (reference_rms * 0.06).max(0.0015);

    let rest_emission_active = REST_ACTIVE_EMISSION.ln();
    let rest_emission_silent = REST_SILENT_EMISSION.ln();
    let emission = |frame: usize, state: usize| -> f32 {
        if state == rest {
            if rms[frame] > rms_threshold {
                rest_emission_active
            } else {
                rest_emission_silent
            }
        } else {
            let midi = f32::from(MELODY_MIN_MIDI) + state as f32;
            let sal = salience[frame * states + state];
            (sal + SALIENCE_FLOOR).ln() + REGISTER_PRIOR * (midi - 75.0)
        }
    };

    let transition = |prev: usize, next: usize| -> f32 {
        if prev == rest && next == rest {
            0.0
        } else if prev == rest || next == rest {
            -REST_SWITCH_COST
        } else {
            let distance = (prev as i32 - next as i32).abs();
            let mut cost = -TRANSITION_JUMP_COST * distance as f32;
            if distance >= 12 {
                cost -= OCTAVE_JUMP_COST;
            }
            cost
        }
    };

    let mut previous = vec![0.0f32; total_states];
    for state in 0..total_states {
        previous[state] = emission(0, state);
    }
    let mut back = vec![0u8; frame_count * total_states];
    let mut current = vec![0.0f32; total_states];

    for frame in 1..frame_count {
        let back_row = &mut back[frame * total_states..(frame + 1) * total_states];
        for next in 0..total_states {
            let mut best_score = f32::NEG_INFINITY;
            let mut best_prev = 0usize;
            for prev in 0..total_states {
                let score = previous[prev] + transition(prev, next);
                if score > best_score {
                    best_score = score;
                    best_prev = prev;
                }
            }
            current[next] = best_score + emission(frame, next);
            back_row[next] = best_prev as u8;
        }
        std::mem::swap(&mut previous, &mut current);
    }

    let mut state = previous
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(index, _)| index)
        .unwrap_or(rest);
    let mut path = vec![0i16; frame_count];
    for frame in (0..frame_count).rev() {
        if state == rest {
            path[frame] = -1;
        } else {
            path[frame] = i16::from(MELODY_MIN_MIDI) + state as i16;
        }
        if frame > 0 {
            state = usize::from(back[frame * total_states + state]);
        }
    }
    path
}

/// 超过 512 步时，从最短的发声段开始合并到相邻段。
///
/// 优先并入同音相邻段；否则并入较长的相邻段（相当于让更稳定的长音“吃掉”
/// 短促装饰音或短休止）。每轮至少减少一段，总时长保持不变，最终不超过 512 步。
fn compress_runs_to_limit(mut runs: Vec<RawRun>) -> (Vec<RawRun>, bool) {
    let mut compressed = false;
    while runs.len() > MAX_NOTES {
        let mut shortest: Option<usize> = None;
        let mut shortest_voiced: Option<usize> = None;
        for (index, run) in runs.iter().enumerate() {
            if run.key.is_some()
                && shortest_voiced
                    .map(|best| run.duration_ms < runs[best].duration_ms)
                    .unwrap_or(true)
            {
                shortest_voiced = Some(index);
            }
            if shortest
                .map(|best| run.duration_ms < runs[best].duration_ms)
                .unwrap_or(true)
            {
                shortest = Some(index);
            }
        }
        let index = shortest_voiced.or(shortest).unwrap_or(0);
        let neighbors: Vec<usize> = [index.checked_sub(1), (index + 1 < runs.len()).then_some(index + 1)]
            .into_iter()
            .flatten()
            .collect();
        let target = neighbors
            .iter()
            .copied()
            .find(|&candidate| runs[candidate].key == runs[index].key)
            .or_else(|| {
                neighbors
                    .iter()
                    .copied()
                    .max_by_key(|&candidate| runs[candidate].duration_ms)
            });
        let Some(target) = target else {
            break;
        };
        let absorbed = runs[index].duration_ms;
        runs[target].duration_ms = runs[target].duration_ms.saturating_add(absorbed);
        runs.remove(index);
        // 删除后，target 可能与另一侧同音段相邻，立即合并。
        let mut merged: Vec<RawRun> = Vec::with_capacity(runs.len());
        for run in runs {
            if let Some(last) = merged.last_mut() {
                if last.key == run.key {
                    last.duration_ms = last.duration_ms.saturating_add(run.duration_ms);
                    continue;
                }
            }
            merged.push(run);
        }
        runs = merged;
        compressed = true;
    }
    (runs, compressed)
}

/// 把逐帧音高轨迹压缩成适合蜂鸣器的长音步骤。
///
/// 以 250 ms 为基础步长（每步取多数音高），连续同音合并；如果超过 512 步，
/// 从最短的发声段开始合并到相邻段，直到落在 512 步上限内。
/// 返回（RawRun 序列、基础步长毫秒、是否发生简化合并）。
fn arrange_pitches(pitches: &[i16], hop_ms: f64) -> (Vec<RawRun>, u32, bool) {
    let frame_count = pitches.len();
    if frame_count == 0 {
        return (Vec::new(), 0, false);
    }
    let block = if frame_count <= SHORT_AUDIO_FRAMES {
        SHORT_BLOCK_FRAMES
    } else {
        BASE_BLOCK_FRAMES
    };
    let step_ms = ((block as f64 * hop_ms).round() as u32).max(10);
    let mut runs: Vec<RawRun> = Vec::new();
    let mut start = 0usize;
    while start < frame_count {
        let end = (start + block).min(frame_count);
        let slice = &pitches[start..end];
        let voiced = slice.iter().filter(|key| **key >= 0).count();
        let key = if voiced * 2 >= slice.len() && voiced > 0 {
            let mut counts = [0u16; MELODY_STATES];
            for &pitch in slice {
                if pitch >= i16::from(MELODY_MIN_MIDI) && pitch <= i16::from(MELODY_MAX_MIDI) {
                    counts[(pitch - i16::from(MELODY_MIN_MIDI)) as usize] += 1;
                }
            }
            counts
                .iter()
                .enumerate()
                .max_by_key(|(_, count)| **count)
                .filter(|(_, count)| **count > 0)
                .map(|(index, _)| MELODY_MIN_MIDI + index as u8)
        } else {
            None
        };
        let duration_ms = ((end - start) as f64 * hop_ms).round().max(10.0) as u32;
        if let Some(last) = runs.last_mut() {
            if last.key == key {
                last.duration_ms = last.duration_ms.saturating_add(duration_ms);
                start = end;
                continue;
            }
        }
        runs.push(RawRun { key, duration_ms });
        start = end;
    }
    let (runs, compressed) = compress_runs_to_limit(runs);
    // 250 ms 基础步长本身就是面向蜂鸣器的长音简化；短音频用 100 ms 细粒度，
    // 只有确实做了段合并时才标记为简化。
    (runs, step_ms, compressed || step_ms >= 200)
}

/// 从单声道样本中提取长音简化旋律草稿。
/// 返回（按时间排列的音符 / 休止段、基础步长 ms、是否明显简化）。
fn transcribe_mono(
    samples: &[f32],
    sample_rate: u32,
) -> Result<(Vec<RawRun>, u32, bool), String> {
    let gain = samples
        .iter()
        .map(|x| x.abs())
        .fold(0.0f32, f32::max);
    if !gain.is_finite() || gain < 1e-5 {
        return Err("音频是静音，没有可提取的旋律".to_string());
    }
    let normalized: Vec<f32> = if gain < 0.25 || gain > 0.9 {
        let scale = 0.5 / gain;
        samples.iter().map(|x| x * scale).collect()
    } else {
        samples.to_vec()
    };
    let (signal, rate) = downsample_for_pitch(&normalized, sample_rate);
    if signal.len() < FFT_WINDOW {
        return Err("音频太短，无法分析出稳定音高".to_string());
    }
    let hop = ((rate * HOP_SECONDS).round() as usize).max(1);
    let frame_count = 1 + (signal.len() - FFT_WINDOW) / hop;
    if frame_count < 4 {
        return Err("音频太短，无法分析出稳定音高".to_string());
    }
    let (salience, rms) = compute_salience(&signal, rate, hop, frame_count);
    let mut sorted_rms = rms.clone();
    sorted_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let reference_rms = sorted_rms[(sorted_rms.len() as f32 * 0.90) as usize];
    if reference_rms < 0.002 {
        return Err("音频音量太小或全是静音，无法提取旋律".to_string());
    }
    let pitches = track_melody(&salience, &rms, frame_count);
    let hop_ms = hop as f64 / rate * 1000.0;
    let (runs, step_ms, simplified) = arrange_pitches(&pitches, hop_ms);
    Ok((runs, step_ms, simplified))
}

/// 解码音频并提取蜂鸣器长音简化旋律草稿。
pub fn import_audio(file_name: &str, data: &[u8]) -> Result<ExtractedMelody, String> {
    if data.is_empty() {
        return Err("音频文件为空".to_string());
    }
    let (samples, sample_rate) = decode_audio(file_name, data)?;
    let source_duration_ms = ((samples.len() as f64 / f64::from(sample_rate)) * 1000.0)
        .round()
        .max(0.0) as u32;
    let (runs, step_ms, simplified) = transcribe_mono(&samples, sample_rate).map_err(|e| {
        format!("{e}。提示：单音蜂鸣器更适合清晰的单音乐器、口哨或哼唱录音")
    })?;
    let fit = fit_runs_to_song(&runs).map_err(|e| {
        format!("{e}。提示：复杂伴奏、鼓点与人声混响会干扰单音音高检测，可改用 MIDI 或单音乐器录音")
    })?;
    Ok(ExtractedMelody {
        notes: fit.notes,
        title: fit_song_name_hint(&file_stem_hint(file_name)),
        transposed_semitones: fit.transposed_semitones,
        original_note_count: fit.original_note_count,
        truncated: fit.truncated,
        simplified,
        source_duration_ms,
        step_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wav(sample_rate: u32, tones: &[(f32, u32)]) -> Vec<u8> {
        let mut pcm = Vec::<i16>::new();
        for &(freq, duration_ms) in tones {
            let count = (u64::from(sample_rate) * u64::from(duration_ms) / 1000) as usize;
            for index in 0..count {
                let sample = if freq > 0.0 {
                    let t = index as f32 / sample_rate as f32;
                    // 两端 5 ms 淡入淡出，避免切换爆音干扰音高检测。
                    let fade_samples = (sample_rate as f32 * 0.005).max(1.0);
                    let edge = (index as f32).min((count - 1 - index) as f32);
                    let env = (edge / fade_samples).min(1.0);
                    0.48 * env * (2.0 * std::f32::consts::PI * freq * t).sin()
                } else {
                    0.0
                };
                pcm.push((sample * 32767.0) as i16);
            }
        }
        let data_bytes = (pcm.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + pcm.len() * 2);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for sample in pcm {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn fft_finds_the_expected_sine_bin() {
        let rate = 8000.0f64;
        let freq = 440.0f64;
        let n = 1024usize;
        let frame: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq as f32 * i as f32 / rate as f32).sin())
            .collect();
        let window: Vec<f32> = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos()) as f32)
            .collect();
        let fft = FftPlan::new(n);
        let mut re = vec![0.0; n];
        let mut im = vec![0.0; n];
        let mut mags = vec![0.0; n / 2 + 1];
        fft.magnitudes(&frame, &window, &mut re, &mut im, &mut mags);
        let (peak, _) = mags
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        let peak_hz = peak as f64 * rate / n as f64;
        assert!((peak_hz - freq).abs() <= rate / n as f64, "peak_hz={peak_hz}");
    }

    #[test]
    fn extracts_melody_from_simple_wav_tones() {
        let wav = sine_wav(16000, &[(440.0, 600), (523.25, 600), (0.0, 300), (659.25, 600), (440.0, 600)]);
        let result = import_audio("humming.wav", &wav).unwrap();
        assert_eq!(result.title, "humming");
        assert!(!result.notes.is_empty());
        assert!(result.notes.len() <= MAX_NOTES);
        let freqs: Vec<u16> = result.notes.iter().map(|n| n.freq_hz).filter(|f| *f > 0).collect();
        assert_eq!(freqs.first().copied(), Some(440));
        assert!(freqs.contains(&523), "freqs={freqs:?}");
        assert!(freqs.contains(&659) || freqs.contains(&658), "freqs={freqs:?}");
        assert_eq!(freqs.last().copied(), Some(440));
        assert!(result.notes.iter().any(|n| n.freq_hz == 0), "rest should be retained");
        assert!(result.notes.iter().all(|n| n.duration_ms >= 30 && n.duration_ms <= 30_000));
        assert!(result
            .notes
            .iter()
            .all(|n| n.freq_hz == 0 || (n.freq_hz >= 190 && n.freq_hz <= 1600)));
        assert!(result.source_duration_ms >= 2600);
    }

    #[test]
    fn long_song_is_compressed_to_max_steps_with_long_notes() {
        // 模拟约 151 秒、每 25 ms 一帧的音高轨迹；每个音持续 250 ms，超过 512 段。
        let mut pitches: Vec<i16> = vec![-1; 40];
        for index in 0..600 {
            let key = 69 + (index % 7) as i16;
            pitches.extend(std::iter::repeat(key).take(10));
        }
        let total_ms: u32 = pitches.len() as u32 * 25;
        let (runs, step_ms, simplified) = arrange_pitches(&pitches, 25.0);
        assert!(runs.len() <= MAX_NOTES, "runs={}", runs.len());
        assert_eq!(step_ms, 250);
        assert!(simplified);
        let arranged_ms: u32 = runs.iter().map(|run| run.duration_ms).sum();
        assert!((arranged_ms as i64 - total_ms as i64).abs() <= 50);
        assert!(runs.iter().filter(|run| run.key.is_some()).all(|run| run.duration_ms >= step_ms));
    }

    #[test]
    fn silent_wav_and_garbage_are_rejected_with_actionable_errors() {
        let silent = sine_wav(16000, &[(0.0, 1000)]);
        let err = import_audio("silence.wav", &silent).unwrap_err();
        assert!(err.contains("静音") || err.contains("音量"));
        assert!(import_audio("garbage.wav", b"not an audio file").is_err());
        assert!(import_audio("empty.wav", &[]).is_err());
    }

    #[test]
    fn optional_mp3_fixture_when_env_is_set() {
        // 不依赖仓库外资源；把 AIWB2_TEST_MP3 指向任意可用 MP3 可手动验证解码链路。
        let Ok(path) = std::env::var("AIWB2_TEST_MP3") else {
            return;
        };
        let data = std::fs::read(&path).expect("MP3 fixture readable");
        let result = import_audio("fixture.mp3", &data).expect("MP3 should decode or give a clear pitch error");
        assert!(!result.notes.is_empty());
        assert!(result.notes.len() <= MAX_NOTES);
    }
}
