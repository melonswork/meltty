//! Writing to the child: a channel drained by a dedicated thread, so the UI
//! thread never blocks on a full PTY.

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc::{self, Receiver, Sender};

use zeroize::Zeroizing;

use crate::pty::Shared;
use crate::sys;

/// A cheap, cloneable handle that queues bytes for the child's input (key
/// presses, pastes, replies to terminal queries).
///
/// Writes never block: the bytes go to an unbounded queue drained by the
/// PTY's writer thread, which waits whenever the child does not read its
/// input fast enough. Bytes from one call are written contiguously and
/// calls are written in order. Input can be a password (typed at a
/// prompt, or sent by meltty's password manager): the writer thread
/// wipes every buffer once it is written or dropped.
#[derive(Clone)]
pub struct PtyWriter {
    tx: Sender<Vec<u8>>,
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
        let bytes = bytes.into();
        // Empty buffers are reserved as the writer thread's wake-up call.
        bytes.is_empty() || self.tx.send(bytes).is_ok()
    }

    /// Wakes the writer thread so it notices a shutdown.
    pub(crate) fn wake(&self) {
        let _ = self.tx.send(Vec::new());
    }
}

/// Creates the queue: the writer handle and the receiving end for
/// [`write_loop`].
pub(crate) fn channel() -> (PtyWriter, Receiver<Vec<u8>>) {
    let (tx, rx) = mpsc::channel();
    (PtyWriter { tx }, rx)
}

/// The writer thread: writes every queued buffer to the master until the
/// PTY is closed or the terminal hangs up. Every buffer is wiped
/// afterwards, also those still queued then.
pub(crate) fn write_loop(master: &OwnedFd, shared: &Shared, rx: &Receiver<Vec<u8>>) {
    write_queued(master, shared, rx);
    for buf in rx.try_iter() {
        drop(Zeroizing::new(buf));
    }
}

fn write_queued(master: &OwnedFd, shared: &Shared, rx: &Receiver<Vec<u8>>) {
    while let Ok(buf) = rx.recv() {
        let buf = Zeroizing::new(buf);
        if shared.is_closed() {
            return;
        }
        match write_all(master, shared, &buf) {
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
