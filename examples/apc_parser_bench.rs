//! Measures how fast the Rex APC parser reads a frame of terminal output.
//!
//! The parser used to read a frame one byte at a time, comparing every byte
//! with the Rex APC introducer. This measures that parser against the current
//! one on the same bytes, so the gain can be seen rather than argued.
//!
//! ```sh
//! cargo run --release --example apc_parser_bench
//! ```

use rex_rune::terminal::{ApcParser, Part};
use std::time::Instant;

/// The byte-at-a-time parser the current one replaced.
struct BytewiseParser {
    prefix: Vec<u8>,
    pending: Vec<u8>,
}
impl BytewiseParser {
    fn new(nonce: u64) -> Self {
        Self {
            prefix: format!("\x1b_rex1;{nonce};").into_bytes(),
            pending: Vec::new(),
        }
    }
    fn feed(&mut self, bytes: &[u8]) -> Vec<Part> {
        let mut parts = Vec::new();
        let mut output = Vec::new();
        for &byte in bytes {
            self.pending.push(byte);
            loop {
                if self.pending.starts_with(&self.prefix) {
                    if self.pending.ends_with(b"\x1b\\") {
                        if !output.is_empty() {
                            parts.push(Part::Output(std::mem::take(&mut output)));
                        }
                        let json = &self.pending[self.prefix.len()..self.pending.len() - 2];
                        parts.push(Part::Metadata(
                            serde_json::from_slice(json).expect("the frame carries valid metadata"),
                        ));
                        self.pending.clear();
                    }
                    break;
                }
                if self.prefix.starts_with(&self.pending) {
                    break;
                }
                output.push(self.pending.remove(0));
            }
        }
        if !output.is_empty() {
            parts.push(Part::Output(output));
        }
        parts
    }
}

/// Output as a program writes it: coloured words, cursor moves and a Rex APC
/// carrying a resize, the way a full-screen program repaints.
fn frame(nonce: u64, lines: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for line in 0..lines {
        bytes.extend_from_slice(format!("\x1b[{};1H", line % 24 + 1).as_bytes());
        bytes.extend_from_slice(b"\x1b[1;32m");
        bytes.extend_from_slice(format!("{:>4} ", line % 1000).as_bytes());
        bytes.extend_from_slice(b"\x1b[0m");
        bytes.extend_from_slice(b"src/terminal.rs  \x1b[1;34mread\x1b[0m  \x1b[33mwarn\x1b[0m\n");
    }
    bytes.extend_from_slice(
        format!("\x1b_rex1;{nonce};{{\"type\":\"resize\",\"cols\":80,\"rows\":24}}\x1b\\")
            .as_bytes(),
    );
    bytes
}

/// Plain text, as a program that only prints lines writes it.
fn plain_frame(nonce: u64, lines: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for line in 0..lines {
        bytes.extend_from_slice(format!("line {line} of ordinary terminal output\n").as_bytes());
    }
    bytes.extend_from_slice(
        format!("\x1b_rex1;{nonce};{{\"type\":\"resize\",\"cols\":80,\"rows\":24}}\x1b\\")
            .as_bytes(),
    );
    bytes
}

/// How long one parser takes to read `bytes`, in seconds.
fn time_fast(bytes: &[u8]) -> f64 {
    let mut parser = ApcParser::new(7);
    let start = Instant::now();
    let parts = parser
        .feed(bytes)
        .expect("the frame carries valid metadata");
    let seconds = start.elapsed().as_secs_f64();
    assert!(
        parts.iter().any(|part| matches!(part, Part::Metadata(_))),
        "the frame carries a Rex APC"
    );
    seconds
}
fn time_bytewise(bytes: &[u8]) -> f64 {
    let mut parser = BytewiseParser::new(7);
    let start = Instant::now();
    let parts = parser.feed(bytes);
    let seconds = start.elapsed().as_secs_f64();
    assert!(
        parts.iter().any(|part| matches!(part, Part::Metadata(_))),
        "the frame carries a Rex APC"
    );
    seconds
}

fn report(name: &str, bytes: &[u8]) {
    // The first run pays for the page faults of a fresh buffer.
    let _ = time_fast(bytes);
    let _ = time_bytewise(bytes);
    let fast = time_fast(bytes);
    let slow = time_bytewise(bytes);
    let megabytes = bytes.len() as f64 / (1024.0 * 1024.0);
    println!("{name}: {} KiB", bytes.len() / 1024,);
    println!(
        "  bytewise: {:>8.3} ms ({:>7.1} MiB/s)",
        slow * 1000.0,
        megabytes / slow,
    );
    println!(
        "  bulk:     {:>8.3} ms ({:>7.1} MiB/s)",
        fast * 1000.0,
        megabytes / fast,
    );
    println!("  gain:     {:>8.1}x", slow / fast);
}

fn main() {
    report("coloured output", &frame(7, 20_000));
    report("plain output", &plain_frame(7, 20_000));
}
