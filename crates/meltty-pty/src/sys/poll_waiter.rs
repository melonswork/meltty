//! Waiting for a terminal's output with poll(2).

use std::io;
use std::os::fd::RawFd;

use super::{Ready, poll, pollfd};

/// Waits until a terminal has output or the PTY is shut down.
pub(crate) struct OutputWaiter {
    master: RawFd,
    shutdown: RawFd,
}

impl OutputWaiter {
    /// Watches `master` (the terminal) and `shutdown` (a pipe that turns
    /// readable when the PTY is closed). Both must outlive the waiter.
    pub(crate) fn new(master: RawFd, shutdown: RawFd) -> io::Result<Self> {
        Ok(Self { master, shutdown })
    }

    /// Blocks until either descriptor is ready.
    pub(crate) fn wait(&self) -> io::Result<Ready> {
        let mut fds = [
            pollfd(self.shutdown, libc::POLLIN),
            pollfd(self.master, libc::POLLIN),
        ];
        poll(&mut fds, None)?;
        Ok(Ready {
            shutdown: fds[0].revents != 0,
            hangup: fds[1].revents & (libc::POLLHUP | libc::POLLERR) != 0,
            invalid: fds[1].revents & libc::POLLNVAL != 0,
        })
    }
}
