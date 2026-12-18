//! Reading the child's output.
//!
//! Two threads share the work: a gatherer reads the terminal and appends
//! what it read to a pending batch, and the thread running
//! [`PtyReader::run`] takes the whole batch and hands it to the callback.
//! A tty hands out its output in small pieces (on macOS at most about
//! 1 KiB per read), so reading costs a `poll` and a `read` per piece; done
//! by a thread of its own that cost overlaps with the processing, and
//! output that arrives while the callback runs is read meanwhile (so the
//! child is not stalled on the tty's small queue) and processed in one go
//! afterwards.
//!
//! A child streaming output refills the queue microseconds after it is
//! emptied, so while the consumer keeps up the gatherer reads on for a
//! moment (`SPIN_FOR`) before it waits, rather than paying a wait and a
//! wakeup per queueful. It wakes a waiting consumer only for `WAKE_AT`
//! bytes or when it is about to wait itself, so a stream does not cost a
//! wakeup per piece either, and an echo still goes out at once.

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::pty::Shared;
use crate::sys;

/// The largest batch handed to the callback, and so the most output read
/// ahead while the callback runs; past it the child is throttled.
pub const READ_BUFFER_SIZE: usize = 1 << 20;

/// The most a single read takes from the terminal (a tty returns far
/// less: about 1 KiB on macOS, a few pages on Linux).
const READ_SIZE: usize = 64 * 1024;

/// How long the gatherer reads on after the queue ran dry, once a burst
/// of at least [`SPIN_AFTER`] bytes came and while less than [`WAKE_AT`]
/// bytes wait for the consumer. Measured on macOS (`cat` of a large
/// file): 10 µs doubles the throughput; longer is slower, as the writer
/// seems to get the CPU back only once the gatherer gives up. With a
/// backlog the child waits on the consumer anyway, and reading on only
/// takes the CPU from it (region scrolls measured up to 15% slower).
const SPIN_FOR: Duration = Duration::from_micros(10);

/// The burst after which the gatherer reads on: a child that filled the
/// queue is likely blocked on it and about to write more, while a
/// keystroke's echo is not followed by anything.
const SPIN_AFTER: usize = 1024;

/// Pending output that wakes a waiting consumer before the gatherer goes
/// idle: a stream is handed over in pieces of about this size.
const WAKE_AT: usize = 64 * 1024;

/// Why [`PtyReader::run`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadEnd {
    /// The terminal reported end of file: every process that had it open
    /// (the child and anything it started) closed it or exited.
    Eof,
    /// The [`Pty`](crate::Pty) was closed or dropped.
    Closed,
}

/// The output side of a [`Pty`](crate::Pty), returned by
/// [`Pty::spawn`](crate::Pty::spawn). Meant to be moved to a dedicated
/// thread and [run](PtyReader::run) there.
///
/// Dropping a reader without running it is fine; a reader that is never
/// run nor dropped keeps the terminal open after the [`Pty`](crate::Pty)
/// is closed.
pub struct PtyReader {
    master: Arc<OwnedFd>,
    shared: Arc<Shared>,
}

impl fmt::Debug for PtyReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtyReader")
            .field("pid", &self.shared.pid)
            .finish_non_exhaustive()
    }
}

impl PtyReader {
    pub(crate) fn new(master: Arc<OwnedFd>, shared: Arc<Shared>) -> Self {
        Self { master, shared }
    }

    /// Reads the child's output until end of file or until the
    /// [`Pty`](crate::Pty) is closed, calling `on_output` with it in
    /// chunks of at most [`READ_BUFFER_SIZE`] bytes, in order.
    ///
    /// Output is delivered as soon as `on_output` is free to take it, so a
    /// keystroke's echo is never held back. While `on_output` runs another
    /// thread keeps reading, up to [`READ_BUFFER_SIZE`] bytes, which the
    /// next call gets in one chunk; a child that produces output faster
    /// than that is throttled.
    ///
    /// Returns once all output read has been delivered: with an error only
    /// for unexpected read failures.
    pub fn run(self, mut on_output: impl FnMut(&[u8])) -> io::Result<ReadEnd> {
        let batches = Arc::new(Batches::default());
        let master = Arc::clone(&self.master);
        let shared = Arc::clone(&self.shared);
        let gatherer = Arc::clone(&batches);
        let spawned = thread::Builder::new()
            .name("meltty-pty-gather".into())
            .spawn(move || {
                let end = gather(
                    &master,
                    &shared,
                    |bytes| gatherer.push(bytes),
                    || gatherer.flush(),
                );
                // Close the master (if the handle is gone) before reporting.
                drop(master);
                gatherer.finish(end);
            });
        let end = match spawned {
            Ok(handle) => {
                drop(self.master);
                let end = consume(&batches, &mut on_output);
                // The gatherer finished before it reported the end.
                let _ = handle.join();
                end
            }
            Err(e) => {
                // No thread to spare: read and process in turn here.
                log::warn!("reading the terminal on the processing thread: {e}");
                let end = gather(
                    &self.master,
                    &self.shared,
                    |bytes| {
                        on_output(bytes);
                        Some(0)
                    },
                    || {},
                );
                drop(self.master);
                end
            }
        };
        self.shared.finish_output();
        end
    }
}

/// The output read and not yet taken, handed from the gatherer to the
/// consumer.
#[derive(Default)]
struct Batches {
    state: Mutex<BatchState>,
    changed: Condvar,
}

#[derive(Default)]
struct BatchState {
    /// Output read and not yet taken, at most [`READ_BUFFER_SIZE`] bytes.
    pending: Vec<u8>,
    /// Why the gatherer stopped, once it did.
    end: Option<io::Result<ReadEnd>>,
    /// The consumer stopped (it unwound out of the callback): the gatherer
    /// stops at its next read.
    consumer_gone: bool,
}

impl Batches {
    /// Appends `bytes` to the pending output, waiting while that would make
    /// it more than [`READ_BUFFER_SIZE`]. Wakes a waiting consumer once
    /// [`WAKE_AT`] bytes are pending; [`Batches::flush`] wakes it for
    /// less. Returns how many bytes are pending then, or `None` once the
    /// consumer is gone.
    fn push(&self, bytes: &[u8]) -> Option<usize> {
        let mut state = self.state.lock();
        while state.pending.len() + bytes.len() > READ_BUFFER_SIZE && !state.consumer_gone {
            self.changed.wait(&mut state);
        }
        if state.consumer_gone {
            return None;
        }
        if state.pending.capacity() == 0 {
            // Reserved once: the batch never grows past it.
            state.pending.reserve_exact(READ_BUFFER_SIZE);
        }
        let before = state.pending.len();
        state.pending.extend_from_slice(bytes);
        // The consumer waits only on an empty batch: woken here for a
        // stream's worth, by `flush` for less.
        if before < WAKE_AT && state.pending.len() >= WAKE_AT {
            self.changed.notify_all();
        }
        Some(state.pending.len())
    }

    /// Wakes a waiting consumer for whatever is pending: the gatherer is
    /// about to wait for more.
    fn flush(&self) {
        if !self.state.lock().pending.is_empty() {
            self.changed.notify_all();
        }
    }

    /// Records why the gatherer stopped.
    fn finish(&self, end: io::Result<ReadEnd>) {
        self.state.lock().end = Some(end);
        self.changed.notify_all();
    }
}

/// Marks the consumer gone when it unwinds, so the gatherer does not wait
/// for it forever.
struct ConsumerGuard<'a>(&'a Batches);

impl Drop for ConsumerGuard<'_> {
    fn drop(&mut self) {
        self.0.state.lock().consumer_gone = true;
        self.0.changed.notify_all();
    }
}

/// Hands each pending batch to `on_output` until the gatherer stopped and
/// everything it read was delivered.
fn consume(batches: &Batches, on_output: &mut impl FnMut(&[u8])) -> io::Result<ReadEnd> {
    let _guard = ConsumerGuard(batches);
    let mut batch = Vec::with_capacity(READ_BUFFER_SIZE);
    loop {
        {
            let mut state = batches.state.lock();
            while state.pending.is_empty() && state.end.is_none() {
                batches.changed.wait(&mut state);
            }
            if state.pending.is_empty()
                && let Some(end) = state.end.take()
            {
                return end;
            }
            // Swap the buffers: the gatherer goes on filling the emptied
            // one, and neither is allocated again.
            std::mem::swap(&mut state.pending, &mut batch);
            // The gatherer may be waiting for room.
            batches.changed.notify_all();
        }
        on_output(&batch);
        batch.clear();
    }
}

/// Reads the terminal until end of file, until the PTY is closed or until
/// `deliver` returns `None`, handing `deliver` each piece read and
/// calling `flush` before each wait for more. `deliver` returns how many
/// bytes wait for the consumer.
fn gather(
    master_fd: &OwnedFd,
    shared: &Shared,
    mut deliver: impl FnMut(&[u8]) -> Option<usize>,
    mut flush: impl FnMut(),
) -> io::Result<ReadEnd> {
    let mut buf = vec![0; READ_SIZE];
    let waiter = sys::OutputWaiter::new(master_fd.as_raw_fd(), shared.shutdown_rx.as_raw_fd())?;
    loop {
        flush();
        let ready = waiter.wait()?;
        if ready.shutdown || shared.is_closed() {
            return Ok(ReadEnd::Closed);
        }
        if ready.invalid {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        let hangup = ready.hangup;
        // Bytes read since the wait, bytes waiting for the consumer, and
        // since when the queue is dry.
        let mut burst = 0;
        let mut backlog = 0;
        let mut dry_since: Option<Instant> = None;
        // Read until nothing is queued, waiting only then: a child that
        // keeps writing refills the queue while it is read.
        loop {
            match sys::read(master_fd, &mut buf) {
                Ok(0) => return Ok(ReadEnd::Eof),
                Ok(n) => {
                    burst += n;
                    dry_since = None;
                    match deliver(&buf[..n]) {
                        Some(waiting) if !shared.is_closed() => backlog = waiting,
                        _ => return Ok(ReadEnd::Closed),
                    }
                }
                // A hangup with nothing left to read is the end too;
                // polling again would report it forever.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && hangup => {
                    return Ok(ReadEnd::Eof);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let dry = *dry_since.get_or_insert_with(Instant::now);
                    if burst < SPIN_AFTER || backlog >= WAKE_AT || dry.elapsed() >= SPIN_FOR {
                        break;
                    }
                    std::hint::spin_loop();
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // Linux reports a slave closed by everyone as EIO.
                Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(ReadEnd::Eof),
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_is_delivered_before_the_end() {
        let batches = Batches::default();
        assert!(batches.push(b"one ").is_some());
        assert!(batches.push(b"two").is_some());
        batches.finish(Ok(ReadEnd::Eof));
        let mut got = Vec::new();
        let end = consume(&batches, &mut |b: &[u8]| got.push(b.to_vec()));
        assert_eq!(end.unwrap(), ReadEnd::Eof);
        assert_eq!(got, [b"one two".to_vec()]);
    }

    #[test]
    fn a_full_batch_waits_for_the_consumer() {
        let batches = Arc::new(Batches::default());
        let producer = {
            let batches = Arc::clone(&batches);
            thread::spawn(move || {
                let piece = vec![b'x'; READ_SIZE];
                // Three batches' worth: the producer has to wait twice.
                for _ in 0..3 * READ_BUFFER_SIZE / READ_SIZE {
                    assert!(batches.push(&piece).is_some());
                }
                batches.finish(Ok(ReadEnd::Eof));
            })
        };
        let mut sizes = Vec::new();
        let end = consume(&batches, &mut |b: &[u8]| {
            sizes.push(b.len());
            thread::sleep(Duration::from_millis(5));
        });
        producer.join().unwrap();
        assert_eq!(end.unwrap(), ReadEnd::Eof);
        assert_eq!(sizes.iter().sum::<usize>(), 3 * READ_BUFFER_SIZE);
        assert!(sizes.iter().all(|&n| n <= READ_BUFFER_SIZE), "{sizes:?}");
    }

    #[test]
    fn a_small_batch_goes_out_when_the_gatherer_goes_idle() {
        let batches = Arc::new(Batches::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let consumer = {
            let batches = Arc::clone(&batches);
            thread::spawn(move || consume(&batches, &mut |b: &[u8]| tx.send(b.to_vec()).unwrap()))
        };
        let timeout = Duration::from_secs(10);
        assert!(batches.push(b"echo").is_some());
        batches.flush();
        assert_eq!(rx.recv_timeout(timeout).unwrap(), b"echo");
        // A stream wakes the consumer by itself.
        assert!(batches.push(&vec![b'x'; WAKE_AT]).is_some());
        assert_eq!(rx.recv_timeout(timeout).unwrap().len(), WAKE_AT);
        batches.finish(Ok(ReadEnd::Eof));
        assert_eq!(consumer.join().unwrap().unwrap(), ReadEnd::Eof);
    }

    #[test]
    fn a_consumer_that_unwinds_releases_a_waiting_producer() {
        let batches = Arc::new(Batches::default());
        assert!(batches.push(&vec![0; READ_BUFFER_SIZE]).is_some());
        let producer = {
            let batches = Arc::clone(&batches);
            thread::spawn(move || batches.push(b"more"))
        };
        drop(ConsumerGuard(&batches));
        assert!(producer.join().unwrap().is_none());
    }
}
