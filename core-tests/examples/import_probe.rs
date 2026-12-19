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
