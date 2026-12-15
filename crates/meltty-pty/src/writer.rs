//! Writing to the child: a channel drained by a dedicated thread, so the UI
//! thread never blocks on a full PTY.

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc::{self, Receiver, Sender};

use zeroize::Zeroize;

use crate::pty::Shared;
use crate::sys;

/// A cheap, cloneable handle that queues bytes for the child's input (key
/// presses, pastes, replies to terminal queries).
///
/// Writes never block: the bytes go to an unbounded queue drained by the
/// PTY's writer thread, which waits whenever the child does not read its
/// input fast enough. Bytes from one call are written contiguously and
/// calls are written in order. Input can be a password (typed at a
/// prompt, or sent by meltty's password manager): every buffer is wiped
/// once it is written or dropped unwritten, wherever that happens (see
/// [`Input`]).
#[derive(Clone)]
pub struct PtyWriter {
    tx: Sender<Input>,
}

/// A buffer of input for the child, wiped when it is dropped: after it is
/// written, when the PTY closed before it was sent (the channel hands it
/// back) and when it was still queued as the writer thread ended (dropped
/// with the channel).
pub(crate) struct Input(Vec<u8>);

impl Drop for Input {
    fn drop(&mut self) {
        // `zeroize` wipes the whole allocation, so the stores are not
        // optimized away.
        self.0.zeroize();
        #[cfg(test)]
        tests::note_wiped(self.0.capacity());
    }
}

impl fmt::Debug for PtyWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtyWriter").finish_non_exhaustive()
    }
}

impl PtyWriter {
    /// Queues `bytes` for the child. Returns `false` if the PTY is closed
    /// (or the terminal hung up), in which case the bytes are dropped.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) -> bool {
        let bytes = Input(bytes.into());
        // Empty buffers are reserved as the writer thread's wake-up call.
        // A buffer the closed channel hands back is wiped as it drops.
        bytes.0.is_empty() || self.tx.send(bytes).is_ok()
    }

    /// Wakes the writer thread so it notices a shutdown.
    pub(crate) fn wake(&self) {
        let _ = self.tx.send(Input(Vec::new()));
    }
}

/// Creates the queue: the writer handle and the receiving end for
/// [`write_loop`].
pub(crate) fn channel() -> (PtyWriter, Receiver<Input>) {
    let (tx, rx) = mpsc::channel();
    (PtyWriter { tx }, rx)
}

/// The writer thread: writes every queued buffer to the master until the
/// PTY is closed or the terminal hangs up. Every buffer is wiped
/// afterwards (see [`Input`]), also those still queued then.
pub(crate) fn write_loop(master: &OwnedFd, shared: &Shared, rx: &Receiver<Input>) {
    while let Ok(buf) = rx.recv() {
        if shared.is_closed() {
            return;
        }
        match write_all(master, shared, &buf.0) {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => {
                // EIO: nothing has the terminal open any more.
                log::debug!("pty {} input closed: {err}", shared.pid);
                return;
            }
        }
    }
}

/// Writes all of `buf`, waiting for the master to become writable when the
/// child's input queue is full. Returns `Ok(false)` if the PTY was closed
/// meanwhile.
fn write_all(master: &OwnedFd, shared: &Shared, mut buf: &[u8]) -> io::Result<bool> {
    let mut hangup = false;
    while !buf.is_empty() {
        match sys::write(master, buf) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                hangup = false;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // A hangup that still refuses writes would make this loop spin.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && hangup => {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let mut fds = [
                    sys::pollfd(shared.shutdown_rx.as_raw_fd(), libc::POLLIN),
                    sys::pollfd(master.as_raw_fd(), libc::POLLOUT),
                ];
                sys::poll(&mut fds, None)?;
                if fds[0].revents != 0 {
                    return Ok(false);
                }
                hangup = fds[1].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// Buffers of input wiped on this thread, and their bytes.
        static WIPED: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }

    /// An [`Input`] of `capacity` bytes was wiped.
    pub(super) fn note_wiped(capacity: usize) {
        if capacity > 0 {
            WIPED.with(|w| w.set((w.get().0 + 1, w.get().1 + capacity)));
        }
    }

    fn wiped() -> (usize, usize) {
        WIPED.with(Cell::get)
    }

    #[test]
    fn input_for_a_closed_pty_is_wiped() {
        let (writer, rx) = channel();
        drop(rx);
        let before = wiped();
        assert!(!writer.write(b"hunter2".to_vec()));
        assert_eq!(wiped(), (before.0 + 1, before.1 + 7));
    }

    #[test]
    fn input_still_queued_is_wiped_with_the_queue() {
        let (writer, rx) = channel();
        assert!(writer.write(b"secret".to_vec()));
        assert!(writer.write(String::from("password\r")));
        writer.wake();
        let before = wiped();
        // As when the writer thread ends with buffers left.
        drop(rx);
        assert_eq!(wiped(), (before.0 + 2, before.1 + 15));
    }
}
