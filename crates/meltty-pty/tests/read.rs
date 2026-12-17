//! Reading output: batching while the callback is busy, order and
//! completeness.

mod common;

use std::thread;
use std::time::Duration;

use common::sh_options;
use meltty_pty::{Pty, ReadEnd};

/// Runs `script` and collects the chunks its output was delivered in,
/// calling `slow` before each to decide whether that call takes a while.
fn chunks(script: &str, mut slow: impl FnMut(usize) -> Option<Duration>) -> Vec<Vec<u8>> {
    let (pty, reader) = Pty::spawn(&sh_options(script), |_| {}).expect("spawn");
    let mut chunks = Vec::new();
    let end = reader
        .run(|chunk| {
            if let Some(pause) = slow(chunks.len()) {
                thread::sleep(pause);
            }
            chunks.push(chunk.to_vec());
        })
        .expect("read");
    assert_eq!(end, ReadEnd::Eof);
    drop(pty);
    chunks
}

#[test]
fn output_read_while_the_callback_runs_comes_in_one_chunk() {
    // The first piece is processed slowly; the 200 kB after it arrive
    // meanwhile and are read ahead, far beyond what one read returns.
    let chunks = chunks(
        "printf x; sleep 0.1; head -c 200000 /dev/zero | tr '\\0' a",
        |i| (i == 0).then_some(Duration::from_millis(600)),
    );
    let total: usize = chunks.iter().map(Vec::len).sum();
    assert_eq!(total, 200_001);
    let largest = chunks.iter().map(Vec::len).max().unwrap_or(0);
    assert!(largest >= 100_000, "largest chunk {largest} bytes");
}

#[test]
fn output_arrives_complete_and_in_order_with_a_busy_callback() {
    let chunks = chunks("seq 1 100000", |i| {
        (i % 7 == 0).then_some(Duration::from_millis(2))
    });
    let text = String::from_utf8(chunks.concat()).expect("utf-8");
    let numbers: Vec<u32> = text
        .split_whitespace()
        .map(|n| n.parse().expect("number"))
        .collect();
    assert_eq!(numbers, (1..=100_000).collect::<Vec<_>>());
}

#[test]
fn closing_ends_the_reader_while_the_child_writes_without_pause() {
    // The terminal never runs dry, so the reader would never poll: it
    // still has to notice the close.
    let mut s = common::sh("trap '' HUP; printf READY; yes");
    s.wait_for("READY");
    s.pty
        .take()
        .unwrap()
        .close_with_grace(Duration::from_secs(5));
    assert_eq!(s.join_reader(), ReadEnd::Closed);
}
