//! 开发 / 联调小工具：用真实 Rust 导入管线解析一个音乐文件并打印摘要。
//! 用法：cargo run --example import_probe -- path/to/song.mp3

use std::env;
use std::fs;
use std::path::Path;
use std::time::Instant;

use aiwb2_protocol_tests::music_import::import_music_bytes;

fn main() {
    let Some(path) = env::args().nth(1) else {
        eprintln!("用法: import_probe <file>");
        std::process::exit(2);
    };
    let data = fs::read(&path).unwrap_or_else(|e| {
        eprintln!("读取 {path} 失败：{e}");
        std::process::exit(1);
    });
    let name = Path::new(&path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("music");
    let started = Instant::now();
    match import_music_bytes(name, &data) {
        Ok(result) => {
            let total_ms: u32 = result
                .song
                .notes
                .iter()
                .map(|note| u32::from(note.duration_ms))
                .sum();
            let voiced: Vec<u16> = result
                .song
                .notes
                .iter()
                .filter(|note| note.freq_hz > 0)
                .map(|note| note.duration_ms)
                .collect();
            let mut voiced_sorted = voiced.clone();
            voiced_sorted.sort_unstable();
            let median_voiced_ms = voiced_sorted
                .get(voiced_sorted.len() / 2)
                .copied()
                .unwrap_or(0);
            println!("source={}", result.source);
            println!("summary={}", result.summary);
            println!(
                "name={} steps={} original_notes={} truncated={} transpose={:+} elapsed_ms={}",
                result.song.name,
                result.step_count,
                result.original_note_count,
                result.truncated,
                result.transposed_semitones,
                started.elapsed().as_millis()
            );
            println!(
                "total_ms={} voiced={} rests={} median_voiced_ms={}",
                total_ms,
                voiced.len(),
                result.song.notes.len() - voiced.len(),
                median_voiced_ms
            );
            if let Ok(dump_path) = env::var("AIWB2_PROBE_DUMP") {
                let dump = result
                    .song
                    .notes
                    .iter()
                    .map(|note| format!("{},{}\n", note.freq_hz, note.duration_ms))
                    .collect::<String>();
                fs::write(&dump_path, dump).expect("write probe dump");
                println!("dump={dump_path}");
            }
            for (index, note) in result.song.notes.iter().take(16).enumerate() {
                println!(
                    "  #{:03} freq_hz={:<5} duration_ms={}",
                    index + 1,
                    note.freq_hz,
                    note.duration_ms
                );
            }
        }
        Err(error) => {
            eprintln!("ERROR: {error}");
            std::process::exit(1);
        }
    }
}
