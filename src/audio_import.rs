//! 音频文件导入：用 Symphonia 解码，再用 YIN 基频估计提取单音主旋律。
//!
//! 支持 WAV / PCM、MP3、FLAC、OGG Vorbis、M4A / AAC（由 Cargo feature 决定）。
//! 这是“哼唱 / 单音乐器 / 简单主旋律”级别的转录，不是伴奏分离或歌声克隆：
//! 对和弦密集、鼓点很重或人声混响明显的歌曲，提取结果只是近似旋律，需在
//! 编辑器中试听后删改。最多分析前 120 秒，内存占用与处理时间都有上限。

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

const MAX_ANALYSIS_SECONDS: usize = 120;
const TARGET_SAMPLE_RATE: f64 = 8_000.0;
const WINDOW_SAMPLES: usize = 512;
const HOP_SECONDS: f64 = 0.025;
const MIN_FREQ_HZ: f64 = 65.0;
const MAX_FREQ_HZ: f64 = 1_600.0;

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
        let mut sample_buffer =
            SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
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

/// 低通降采样（分块平均）到约 8 kHz，足够覆盖 65–1600 Hz 的旋律基频。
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

fn midi_key_for_frequency(freq: f64) -> Option<u8> {
    if !(60.0..=1_800.0).contains(&freq) {
        return None;
    }
    let midi = 69.0 + 12.0 * (freq / 440.0).log2();
    let key = midi.round();
    if (24.0..=108.0).contains(&key) {
        Some(key as u8)
    } else {
        None
    }
}

/// YIN 累积均值归一化差分函数；返回四舍五入后的 MIDI 音高。
fn detect_frame_key(
    frame: &[f32],
    sample_rate: f64,
    min_tau: usize,
    max_tau: usize,
) -> Option<u8> {
    if frame.len() <= max_tau {
        return None;
    }
    let w = frame.len() - max_tau;
    let mut d = vec![0.0f32; max_tau + 1];
    for tau in 1..=max_tau {
        let mut sum = 0.0f32;
        for j in 0..w {
            let diff = frame[j] - frame[j + tau];
            sum += diff * diff;
        }
        d[tau] = sum;
    }
    let mut cmnd = vec![1.0f32; max_tau + 1];
    let mut running = 0.0f32;
    for tau in 1..=max_tau {
        running += d[tau];
        cmnd[tau] = if running > 1e-12 {
            d[tau] * tau as f32 / running
        } else {
            1.0
        };
    }

    // 第一个低于阈值的局部极小值作为基音周期。
    let mut tau_est: Option<usize> = None;
    for tau in min_tau..max_tau {
        if cmnd[tau] < 0.20 {
            let mut best = tau;
            while best + 1 < max_tau && cmnd[best + 1] < cmnd[best] {
                best += 1;
            }
            tau_est = Some(best);
            break;
        }
    }
    if tau_est.is_none() {
        let (idx, &value) = cmnd[min_tau..max_tau]
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
        if value < 0.38 {
            tau_est = Some(min_tau + idx);
        }
    }
    let tau = tau_est?;
    let refined = if tau > min_tau && tau + 1 < max_tau {
        let a = cmnd[tau - 1];
        let b = cmnd[tau];
        let c = cmnd[tau + 1];
        let denom = a - 2.0 * b + c;
        let shift = if denom.abs() > 1e-9 {
            (0.5 * (a - c) / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        tau as f64 + f64::from(shift)
    } else {
        tau as f64
    };
    let freq = sample_rate / refined;
    midi_key_for_frequency(freq)
}

fn smooth_keys(keys: &mut [Option<u8>]) {
    if keys.len() < 3 {
        return;
    }
    let original = keys.to_vec();
    for index in 1..keys.len() - 1 {
        if original[index - 1].is_some()
            && original[index - 1] == original[index + 1]
            && original[index] != original[index - 1]
        {
            keys[index] = original[index - 1];
        }
    }
}

/// 从单声道样本中估计每 25 ms 的音高，然后合并成原始音符 / 休止段。
fn transcribe_mono(samples: &[f32], sample_rate: u32) -> Result<Vec<RawRun>, String> {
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
    if signal.len() < WINDOW_SAMPLES {
        return Err("音频太短，无法分析出稳定音高".to_string());
    }
    let hop = ((rate * HOP_SECONDS).round() as usize).max(1);
    let frame_count = 1 + (signal.len() - WINDOW_SAMPLES) / hop;
    if frame_count < 4 {
        return Err("音频太短，无法分析出稳定音高".to_string());
    }

    let mut rms_values = Vec::with_capacity(frame_count);
    for index in 0..frame_count {
        let start = index * hop;
        rms_values.push(frame_rms(&signal[start..start + WINDOW_SAMPLES]));
    }
    let mut sorted_rms = rms_values.clone();
    sorted_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let reference_rms = sorted_rms[(sorted_rms.len() as f32 * 0.90) as usize];
    if reference_rms < 0.002 {
        return Err("音频音量太小或全是静音，无法提取旋律".to_string());
    }
    let rms_threshold = (reference_rms * 0.06).max(0.0015);

    let min_tau = ((rate / MAX_FREQ_HZ).floor() as usize).max(2);
    let max_tau = ((rate / MIN_FREQ_HZ).ceil() as usize).min(WINDOW_SAMPLES / 2);
    if max_tau <= min_tau + 2 {
        return Err("音频采样率过低，无法可靠提取旋律".to_string());
    }

    let mut keys: Vec<Option<u8>> = Vec::with_capacity(frame_count);
    for (index, rms) in rms_values.iter().enumerate() {
        if *rms < rms_threshold {
            keys.push(None);
            continue;
        }
        let start = index * hop;
        let frame = &signal[start..start + WINDOW_SAMPLES];
        keys.push(detect_frame_key(frame, rate, min_tau, max_tau));
    }
    smooth_keys(&mut keys);

    let hop_ms = hop as f64 / rate * 1000.0;
    let mut runs: Vec<RawRun> = Vec::new();
    let mut run_start = 0usize;
    for index in 1..=keys.len() {
        let changed = index == keys.len() || keys[index] != keys[run_start];
        if !changed {
            continue;
        }
        let frames = index - run_start;
        let duration_ms = (frames as f64 * hop_ms).round().max(10.0) as u32;
        runs.push(RawRun {
            key: keys[run_start],
            duration_ms,
        });
        run_start = index;
    }
    Ok(runs)
}

/// 解码音频并提取单音主旋律草稿。返回的 `original_note_count` 是去噪合并后、
/// 截断前的发声段数。
pub fn import_audio(file_name: &str, data: &[u8]) -> Result<ExtractedMelody, String> {
    if data.is_empty() {
        return Err("音频文件为空".to_string());
    }
    let (samples, sample_rate) = decode_audio(file_name, data)?;
    let runs = transcribe_mono(&samples, sample_rate).map_err(|e| {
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
    fn extracts_melody_from_simple_wav_tones() {
        let wav = sine_wav(16000, &[(440.0, 600), (523.25, 600), (0.0, 300), (659.25, 600), (440.0, 600)]);
        let result = import_audio("humming.wav", &wav).unwrap();
        assert_eq!(result.title, "humming");
        assert!(!result.notes.is_empty());
        assert!(result.notes.len() <= 240);
        let freqs: Vec<u16> = result.notes.iter().map(|n| n.freq_hz).filter(|f| *f > 0).collect();
        assert_eq!(freqs.first().copied(), Some(440));
        assert!(freqs.contains(&523), "freqs={freqs:?}");
        assert!(freqs.contains(&659) || freqs.contains(&658), "freqs={freqs:?}");
        assert_eq!(freqs.last().copied(), Some(440));
        assert!(result.notes.iter().any(|n| n.freq_hz == 0), "rest should be retained");
        assert!(result.notes.iter().all(|n| n.duration_ms >= 30 && n.duration_ms <= 3000));
        assert!(result
            .notes
            .iter()
            .all(|n| n.freq_hz == 0 || (n.freq_hz >= 190 && n.freq_hz <= 1600)));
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
        assert!(result.notes.len() <= 240);
    }
}
