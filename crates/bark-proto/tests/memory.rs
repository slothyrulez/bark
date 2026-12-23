//! The only test in this file, so that no other test shares its process and adds to the numbers.
#![cfg(target_os = "linux")] // It reads /proc.

use bark_proto::{FRAME_MAX, FrameReader};

/// The most memory this process has held since `forget_the_peak`, in bytes.
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .unwrap();
    let kib: usize = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kib * 1024
}

fn forget_the_peak() {
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
}

/// A small frame must not become a large one in memory.
#[test]
fn a_hostile_frame_costs_little_memory() {
    let filler = vec!["[[[0]]]"; (FRAME_MAX - 100) / 8].join(",");
    for start in [
        r#"{"accepted":["#,
        r#"{"accepted":{"x":["#,
        r#"{"run":["#,
        "[",
    ] {
        let json = format!("{start}{filler}");
        let mut reader = FrameReader::default();
        reader.push(&(json.len() as u32).to_be_bytes());
        reader.push(json.as_bytes());

        forget_the_peak();
        let before = peak();
        assert!(reader.next_frame().is_err());
        let grown = peak().saturating_sub(before);
        assert!(grown < 4 * FRAME_MAX, "{start} took {} MiB", grown >> 20);
    }
}
