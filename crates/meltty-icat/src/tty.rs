//! The terminal device: its size, and asking it questions.
//!
//! Answers are read from the controlling terminal (`/dev/tty`), not from
//! stdin, which may be a pipe with the image in it. Nothing here can
//! hang: without a controlling terminal there is nothing to ask, a
//! background job does not ask (changing the terminal's modes would stop
//! it with `SIGTTOU`), and reading gives up at a deadline.

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

/// The size of a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinSize {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
    /// Width of the text area in pixels, 0 if the terminal does not say.
    pub width_px: u16,
    /// Height of the text area in pixels, 0 if the terminal does not say.
    pub height_px: u16,
}

impl WinSize {
    /// The size of the terminal `fd` refers to (`TIOCGWINSZ`), if it is
    /// one with a size.
    pub fn of(fd: BorrowedFd<'_>) -> Option<WinSize> {
        // SAFETY: an all-zero `winsize` is a valid value.
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: TIOCGWINSZ writes a `winsize` to the pointer, which is
        // valid for that; `fd` is open for the duration of the call.
        let r = unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCGWINSZ, &mut ws) };
        (r == 0 && ws.ws_col > 0 && ws.ws_row > 0).then_some(WinSize {
            cols: ws.ws_col,
            rows: ws.ws_row,
            width_px: ws.ws_xpixel,
            height_px: ws.ws_ypixel,
        })
    }

    /// The cell size in pixels, if the terminal reports pixels.
    pub fn cell_size(&self) -> Option<(u32, u32)> {
        let w = u32::from(self.width_px) / u32::from(self.cols.max(1));
        let h = u32::from(self.height_px) / u32::from(self.rows.max(1));
        (w > 0 && h > 0).then_some((w, h))
    }
}

/// Whether `fd` is a terminal.
pub fn is_terminal(fd: BorrowedFd<'_>) -> bool {
    // SAFETY: `isatty` only inspects the descriptor.
    unsafe { libc::isatty(fd.as_raw_fd()) == 1 }
}

/// A terminal device to ask questions.
#[derive(Debug)]
pub struct Tty {
    fd: OwnedFd,
}

impl Tty {
    /// The controlling terminal. Fails at once without one.
    pub fn open() -> io::Result<Tty> {
        const PATH: &CStr = c"/dev/tty";
        // SAFETY: `PATH` is NUL-terminated; the descriptor is owned below.
        let fd = unsafe {
            libc::open(
                PATH.as_ptr(),
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        Ok(Tty::from_fd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// A terminal device opened elsewhere (tests use a pseudo-terminal).
    pub fn from_fd(fd: OwnedFd) -> Tty {
        Tty { fd }
    }

    /// The descriptor.
    pub fn fd(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.fd.as_fd()
    }

    /// Whether this process is in the terminal's foreground process
    /// group, so it may change the terminal's modes and read from it.
    pub fn in_foreground(&self) -> bool {
        // SAFETY: plain queries of the process and the open descriptor.
        let (fg, own) = unsafe { (libc::tcgetpgrp(self.fd.as_raw_fd()), libc::getpgrp()) };
        fg == own
    }

    /// Wait for a key press (any input), the terminal in the modes of
    /// [`Tty::ask`] meanwhile.
    pub fn wait_key(&self) -> io::Result<()> {
        // A year: select takes it, and nobody waits that long.
        let forever = Instant::now() + Duration::from_secs(365 * 24 * 3600);
        self.ask(b"", forever, |_| true).map(drop)
    }

    /// Write `bytes`, `ask` the terminal, and read its answers until
    /// `done` says they are complete or the `deadline` passes. The
    /// terminal is in non-canonical mode without echo meanwhile (and
    /// without signals: Ctrl-C arrives as a byte, for `done` to see),
    /// and its modes are put back afterwards whatever happens. Returns
    /// whether `done` was satisfied.
    pub fn ask(
        &self,
        bytes: &[u8],
        deadline: Instant,
        mut done: impl FnMut(&[u8]) -> bool,
    ) -> io::Result<bool> {
        let fd = self.fd.as_raw_fd();
        let _raw = RawMode::enter(fd)?;
        write_all(fd, bytes)?;
        let mut buf = [0u8; 1024];
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            if !wait_readable(fd, deadline - now)? {
                continue;
            }
            // SAFETY: reading into a buffer of the given length. With
            // VMIN = VTIME = 0 the read returns at once.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                let e = io::Error::last_os_error();
                match e.kind() {
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => continue,
                    _ => return Err(e),
                }
            }
            if n == 0 {
                // Readable with nothing to read: the terminal hung up.
                return Ok(false);
            }
            let n = usize::try_from(n).unwrap_or(0).min(buf.len());
            if done(&buf[..n]) {
                return Ok(true);
            }
        }
    }
}

/// Wait up to `timeout` for `fd` to be readable. `select`, not `poll`:
/// macOS's `poll` does not support devices such as `/dev/tty`.
fn wait_readable(fd: RawFd, timeout: Duration) -> io::Result<bool> {
    if usize::try_from(fd).map_or(true, |fd| fd >= libc::FD_SETSIZE) {
        return Err(io::Error::other("descriptor out of select's range"));
    }
    // SAFETY: an all-zero `fd_set` is valid; FD_ZERO and FD_SET write
    // within it for a descriptor below FD_SETSIZE (checked above).
    let mut set: libc::fd_set = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe {
        libc::FD_ZERO(&mut set);
        libc::FD_SET(fd, &mut set);
    }
    let mut tv = libc::timeval {
        tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(1),
        // Below a million: fits the i32 of macOS and the i64 of Linux.
        tv_usec: timeout.subsec_micros() as libc::suseconds_t,
    };
    // SAFETY: valid set and timeout for the duration of the call.
    let r = unsafe {
        libc::select(
            fd + 1,
            &mut set,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut tv,
        )
    };
    if r < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(e)
        };
    }
    Ok(r > 0)
}

fn write_all(fd: RawFd, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        // SAFETY: writing from a valid buffer of the given length.
        let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        let n = usize::try_from(n).unwrap_or(0).min(bytes.len());
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

/// The terminal in non-canonical mode without echo or signals, until
/// dropped.
struct RawMode {
    fd: RawFd,
    saved: libc::termios,
}

impl RawMode {
    fn enter(fd: RawFd) -> io::Result<RawMode> {
        // SAFETY: an all-zero `termios` is a valid value to fill in.
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `tcgetattr` fills the `termios` it is given.
        if unsafe { libc::tcgetattr(fd, &mut saved) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = saved;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: setting modes from a valid `termios`.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(RawMode { fd, saved })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // SAFETY: restoring the modes read in `enter` on the same
        // descriptor, which outlives this guard.
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved) };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A pseudo-terminal: (the terminal's side, the program's side).
    pub(crate) fn pty() -> (OwnedFd, OwnedFd) {
        let (mut master, mut slave) = (-1, -1);
        let ws = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 800,
            ws_ypixel: 480,
        };
        // SAFETY: `openpty` writes two descriptors; the name, modes and
        // size pointers may be null or valid.
        let r = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                (&ws as *const libc::winsize).cast_mut(),
            )
        };
        assert_eq!(r, 0, "openpty: {}", io::Error::last_os_error());
        // SAFETY: both descriptors were just opened and are owned here.
        unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
    }

    #[test]
    fn size_of_a_pty() {
        let (_master, slave) = pty();
        let tty = Tty::from_fd(slave);
        let ws = WinSize::of(tty.fd()).unwrap();
        assert_eq!((ws.cols, ws.rows), (80, 24));
        assert_eq!(ws.cell_size(), Some((10, 20)));
        assert!(is_terminal(tty.fd()));
    }

    #[test]
    fn silent_terminal_times_out() {
        let (_master, slave) = pty();
        let tty = Tty::from_fd(slave);
        let start = Instant::now();
        let answered = tty
            .ask(b"\x1b[c", start + Duration::from_millis(150), |_| true)
            .unwrap();
        assert!(!answered);
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(150), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    #[test]
    fn answers_are_read_and_modes_restored() {
        let (master, slave) = pty();
        let tty = Tty::from_fd(slave);
        // SAFETY: zeroed termios is valid; tcgetattr fills it.
        let before = unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            libc::tcgetattr(tty.fd().as_raw_fd(), &mut t);
            // The kernel's own flag for input left from the raw mode.
            t.c_lflag & !libc::PENDIN
        };
        let answer = std::thread::spawn(move || {
            let mut buf = [0u8; 16];
            // SAFETY: reading and writing valid buffers on an open fd.
            unsafe {
                let n = libc::read(master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len());
                assert!(n > 0);
                libc::write(master.as_raw_fd(), b"\x1b[?62c".as_ptr().cast(), 6);
            }
            master
        });
        let mut got = Vec::new();
        let answered = tty
            .ask(b"\x1b[c", Instant::now() + Duration::from_secs(5), |b| {
                got.extend_from_slice(b);
                got.ends_with(b"c")
            })
            .unwrap();
        let _master = answer.join().unwrap();
        assert!(answered);
        assert_eq!(got, b"\x1b[?62c");
        // SAFETY: as above.
        let after = unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            libc::tcgetattr(tty.fd().as_raw_fd(), &mut t);
            // The kernel's own flag for input left from the raw mode.
            t.c_lflag & !libc::PENDIN
        };
        assert_eq!(before, after, "modes put back");
    }

    #[test]
    fn hung_up_terminal_ends_the_wait() {
        let (master, slave) = pty();
        let tty = Tty::from_fd(slave);
        drop(master);
        let start = Instant::now();
        let r = tty.ask(b"", start + Duration::from_secs(5), |_| true);
        assert!(!matches!(r, Ok(true)));
        assert!(start.elapsed() < Duration::from_secs(4));
    }
}
