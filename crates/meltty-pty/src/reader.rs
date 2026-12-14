//! Reading the child's output.

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;

use crate::pty::Shared;
use crate::sys;

/// Size of the reader's buffer: the largest chunk handed to the callback.
pub const READ_BUFFER_SIZE: usize = 1 << 20;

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
    /// [`Pty`](crate::Pty) is closed, calling `on_output` with each chunk
    /// (at most [`READ_BUFFER_SIZE`] bytes).
    ///
    /// Every chunk is delivered as soon as it is read, so a keystroke's echo
    /// is never held back. A read returns everything the kernel has queued:
    /// on macOS that is at most about 1 KiB (the tty's output queue limit),
    /// on Linux up to a few pages. While `on_output` runs nothing is read,
    /// which throttles a child that produces output faster than it is
    /// processed.
    ///
    /// Returns an error only for unexpected read failures; the output read
    /// before the error has been delivered.
    pub fn run(self, mut on_output: impl FnMut(&[u8])) -> io::Result<ReadEnd> {
        let mut buf = vec![0; READ_BUFFER_SIZE];
        let end = read_loop(&self.master, &self.shared, &mut buf, &mut on_output);
        // Close the master (if the handle is gone) before reporting.
        drop(self.master);
        self.shared.finish_output();
        end
    }
}

fn read_loop(
    master_fd: &OwnedFd,
    shared: &Shared,
    buf: &mut [u8],
    on_output: &mut impl FnMut(&[u8]),
) -> io::Result<ReadEnd> {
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
        // One read per wakeup: it returns everything queued, so draining
        // until EAGAIN would only add a system call per chunk.
        match sys::read(master_fd, buf) {
            Ok(0) => return Ok(ReadEnd::Eof),
            Ok(n) => on_output(&buf[..n]),
            // A hangup with nothing left to read is the end too; polling
            // again would report it forever.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && hangup => {
                return Ok(ReadEnd::Eof);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            // Linux reports a slave closed by everyone as EIO.
            Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(ReadEnd::Eof),
            Err(e) => return Err(e),
        }
    }
}
