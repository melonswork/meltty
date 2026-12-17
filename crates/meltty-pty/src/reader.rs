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

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::thread;

use parking_lot::{Condvar, Mutex};

use crate::pty::Shared;
use crate::sys;

/// The largest batch handed to the callback, and so the most output read
/// ahead while the callback runs; past it the child is throttled.
pub const READ_BUFFER_SIZE: usize = 1 << 20;

/// The most a single read takes from the terminal (a tty returns far
/// less: about 1 KiB on macOS, a few pages on Linux).
const READ_SIZE: usize = 64 * 1024;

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
                let end = gather(&master, &shared, |bytes| gatherer.push(bytes));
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
                let end = gather(&self.master, &self.shared, |bytes| {
                    on_output(bytes);
                    true
                });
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
    /// it more than [`READ_BUFFER_SIZE`]. `false` once the consumer is gone.
    fn push(&self, bytes: &[u8]) -> bool {
        let mut state = self.state.lock();
        while state.pending.len() + bytes.len() > READ_BUFFER_SIZE && !state.consumer_gone {
            self.changed.wait(&mut state);
        }
        if state.consumer_gone {
            return false;
        }
        if state.pending.capacity() == 0 {
            // Reserved once: the batch never grows past it.
            state.pending.reserve_exact(READ_BUFFER_SIZE);
        }
        let was_empty = state.pending.is_empty();
        state.pending.extend_from_slice(bytes);
        if was_empty {
            // The consumer waits only for an empty batch to fill.
            self.changed.notify_all();
        }
        true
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
/// `deliver` returns `false`, handing `deliver` each piece read.
fn gather(
    master_fd: &OwnedFd,
    shared: &Shared,
    mut deliver: impl FnMut(&[u8]) -> bool,
) -> io::Result<ReadEnd> {
    let mut buf = vec![0; READ_SIZE];
    let master = master_fd.as_raw_fd();
    let shutdown = shared.shutdown_rx.as_raw_fd();
    loop {
        let mut fds = [
            sys::pollfd(shutdown, libc::POLLIN),
            sys::pollfd(master, libc::POLLIN),
        ];
        sys::poll(&mut fds, None)?;
        if fds[0].revents != 0 || shared.is_closed() {
            return Ok(ReadEnd::Closed);
        }
        if fds[1].revents & libc::POLLNVAL != 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        let hangup = fds[1].revents & (libc::POLLHUP | libc::POLLERR) != 0;
        // Read until nothing is queued, polling only then: a child that
        // keeps writing refills the queue while it is read.
        loop {
            match sys::read(master_fd, &mut buf) {
                Ok(0) => return Ok(ReadEnd::Eof),
                Ok(n) => {
                    if !deliver(&buf[..n]) || shared.is_closed() {
                        return Ok(ReadEnd::Closed);
                    }
                }
                // A hangup with nothing left to read is the end too;
                // polling again would report it forever.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && hangup => {
                    return Ok(ReadEnd::Eof);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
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

    use std::time::Duration;

    #[test]
    fn a_batch_is_delivered_before_the_end() {
        let batches = Batches::default();
        assert!(batches.push(b"one "));
        assert!(batches.push(b"two"));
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
                    assert!(batches.push(&piece));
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
    fn a_consumer_that_unwinds_releases_a_waiting_producer() {
        let batches = Arc::new(Batches::default());
        assert!(batches.push(&vec![0; READ_BUFFER_SIZE]));
        let producer = {
            let batches = Arc::clone(&batches);
            thread::spawn(move || batches.push(b"more"))
        };
        drop(ConsumerGuard(&batches));
        assert!(!producer.join().unwrap());
    }
}
