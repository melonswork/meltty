//! Platform specific code. Everything that differs between macOS and Linux
//! lives in the `macos` / `linux` modules; generic Unix code stays here.

use std::ffi::{CStr, OsStr, OsString, c_char, c_int};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{ExitStatus, PtySize};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod other;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use other::*;

// macOS waits for output with a kqueue (in `macos`), the others with poll.
#[cfg(not(target_os = "macos"))]
mod poll_waiter;
#[cfg(not(target_os = "macos"))]
pub(crate) use poll_waiter::OutputWaiter;

/// What an `OutputWaiter` woke up for.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ready {
    /// The shutdown pipe is readable: the PTY is being closed.
    pub(crate) shutdown: bool,
    /// The terminal reported a hangup (every process closed its side).
    pub(crate) hangup: bool,
    /// The terminal's descriptor is not valid.
    pub(crate) invalid: bool,
}

/// The parts of the current user's passwd entry meltty needs.
pub(crate) struct User {
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only the macOS login wrapper needs it")
    )]
    pub name: OsString,
    pub home: PathBuf,
    pub shell: PathBuf,
}

/// The passwd entry of the real user id (`getpwuid_r(getuid())`).
pub(crate) fn current_user() -> Option<User> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut buf: Vec<c_char> = vec![0; 4096];
    loop {
        let mut pwd = MaybeUninit::<libc::passwd>::zeroed();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: all pointers are valid; `buf` is writable for `buf.len()`
        // bytes and outlives every use of the strings it ends up holding.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        // SAFETY: getpwuid_r succeeded, so `pwd` is initialized and its
        // string fields are NUL terminated strings in `buf` (or null).
        let pwd = unsafe { pwd.assume_init() };
        let string = |ptr: *const c_char| -> Option<OsString> {
            if ptr.is_null() {
                return None;
            }
            // SAFETY: non-null fields point to NUL terminated strings in `buf`.
            let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes();
            (!bytes.is_empty()).then(|| OsStr::from_bytes(bytes).to_owned())
        };
        return Some(User {
            name: string(pwd.pw_name)?,
            home: string(pwd.pw_dir).map(PathBuf::from).unwrap_or_default(),
            shell: string(pwd.pw_shell).map(PathBuf::from).unwrap_or_default(),
        });
    }
}

/// This machine's host name (`gethostname`).
pub(crate) fn host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for `len - 1` bytes, keeping a final NUL
    // even when the name is truncated (POSIX does not promise one then).
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<c_char>(), buf.len() - 1) };
    if rc != 0 {
        return None;
    }
    let name = CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Whether `path` is an absolute path to an executable regular file.
pub(crate) fn is_executable(path: &Path) -> bool {
    path.is_absolute()
        && path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Turns a `-1` return value into the current `errno`.
fn check(rc: c_int) -> io::Result<c_int> {
    if rc == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

fn to_winsize(size: PtySize) -> libc::winsize {
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.pixel_width,
        ws_ypixel: size.pixel_height,
    }
}

/// Opens a PTY pair of the given size. Both descriptors are close-on-exec,
/// the master is non-blocking and the slave has `IUTF8` set so the kernel
/// line editor erases whole UTF-8 characters.
pub(crate) fn open_pty(size: PtySize) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut master: c_int = -1;
    let mut slave: c_int = -1;
    let mut winsize = to_winsize(size);
    // SAFETY: the out pointers are valid; a null name and termios ask for
    // the defaults; `winsize` is a valid struct for the initial size, only
    // read (macOS declares the pointer `*mut`, Linux `*const`).
    check(unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut winsize,
        )
    })?;
    // SAFETY: openpty succeeded and returned two new descriptors we own.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    set_cloexec(master.as_raw_fd())?;
    set_cloexec(slave.as_raw_fd())?;
    set_nonblocking(&master)?;
    enable_iutf8(&slave)?;
    Ok((master, slave))
}

fn set_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: fcntl on a descriptor we own; F_SETFD takes an int flag.
    check(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }).map(drop)
}

fn set_nonblocking(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: fcntl on a descriptor we own.
    let flags = check(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) })?;
    // SAFETY: as above; F_SETFL takes an int flag set.
    check(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) }).map(drop)
}

fn enable_iutf8(fd: &OwnedFd) -> io::Result<()> {
    let mut termios = MaybeUninit::<libc::termios>::zeroed();
    // SAFETY: `termios` is valid for writes; `fd` is a terminal we own.
    check(unsafe { libc::tcgetattr(fd.as_raw_fd(), termios.as_mut_ptr()) })?;
    // SAFETY: tcgetattr succeeded and initialized the struct.
    let mut termios = unsafe { termios.assume_init() };
    termios.c_iflag |= libc::IUTF8;
    // SAFETY: `termios` is a valid, initialized struct.
    check(unsafe { libc::tcsetattr(fd.as_raw_fd(), libc::TCSANOW, &termios) }).map(drop)
}

/// Sets the window size (`TIOCSWINSZ`); the kernel sends `SIGWINCH` to the
/// foreground process group if the size changed.
pub(crate) fn set_winsize(fd: &OwnedFd, size: PtySize) -> io::Result<()> {
    let winsize = to_winsize(size);
    // SAFETY: TIOCSWINSZ reads a `winsize` from the valid pointer.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ as _, &winsize) }).map(drop)
}

/// Reads the window size back from the kernel (`TIOCGWINSZ`).
pub(crate) fn get_winsize(fd: &OwnedFd) -> io::Result<PtySize> {
    let mut winsize = MaybeUninit::<libc::winsize>::zeroed();
    // SAFETY: TIOCGWINSZ writes a `winsize` to the valid pointer.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCGWINSZ as _, winsize.as_mut_ptr()) })?;
    // SAFETY: the ioctl succeeded and filled the struct.
    let winsize = unsafe { winsize.assume_init() };
    Ok(PtySize {
        cols: winsize.ws_col,
        rows: winsize.ws_row,
        pixel_width: winsize.ws_xpixel,
        pixel_height: winsize.ws_ypixel,
    })
}

/// The foreground process group of the terminal (`tcgetpgrp` on the
/// master, which macOS and Linux answer without the master being anyone's
/// controlling terminal). `None` if there is none (the session is gone).
pub(crate) fn foreground_pgrp(fd: &OwnedFd) -> Option<libc::pid_t> {
    // SAFETY: tcgetpgrp only reads the descriptor's terminal state.
    let pgrp = unsafe { libc::tcgetpgrp(fd.as_raw_fd()) };
    (pgrp > 0).then_some(pgrp)
}

/// Sends `signal` to process group `pgrp`, ignoring errors (the group may
/// be gone already).
pub(crate) fn signal_group(pgrp: libc::pid_t, signal: c_int) {
    if pgrp > 0 {
        // SAFETY: killpg has no memory safety preconditions.
        unsafe { libc::killpg(pgrp, signal) };
    }
}

/// Sends `signal` to process `pid`, ignoring errors (it may be gone).
pub(crate) fn signal_process(pid: libc::pid_t, signal: c_int) {
    if pid > 0 {
        // SAFETY: kill has no memory safety preconditions.
        unsafe { libc::kill(pid, signal) };
    }
}

pub(crate) fn pollfd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

/// `poll(2)` that retries on `EINTR`. `None` waits forever. Returns the
/// number of ready descriptors (0 on timeout).
pub(crate) fn poll(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<usize> {
    let timeout_ms = timeout.map_or(-1, |t| {
        // Round up so short timeouts do not become busy loops.
        c_int::try_from(t.as_micros().div_ceil(1000)).unwrap_or(c_int::MAX)
    });
    let nfds = libc::nfds_t::try_from(fds.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    loop {
        // SAFETY: `fds` is a valid, writable slice of `nfds` pollfds.
        match check(unsafe { libc::poll(fds.as_mut_ptr(), nfds, timeout_ms) }) {
            Ok(n) => return Ok(usize::try_from(n).unwrap_or(0)),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// `read(2)` into `buf`.
pub(crate) fn read(fd: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for writes of `buf.len()` bytes.
    let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// `write(2)` from `buf`.
pub(crate) fn write(fd: &OwnedFd, buf: &[u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for reads of `buf.len()` bytes.
    let n = unsafe { libc::write(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

/// Blocks until child `pid` has exited *without reaping it*
/// (`waitid(WEXITED | WNOWAIT)`): the pid stays reserved as a zombie, so it
/// can still be signalled safely until [`reap`] is called.
pub(crate) fn wait_until_exited(pid: libc::pid_t) -> io::Result<()> {
    let id = libc::id_t::try_from(pid).map_err(|_| io::ErrorKind::InvalidInput)?;
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: `info` is valid for writes of a siginfo_t.
        match check(unsafe {
            libc::waitid(
                libc::P_PID,
                id,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        }) {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Reaps exited child `pid` and returns its status.
pub(crate) fn reap(pid: libc::pid_t) -> io::Result<ExitStatus> {
    loop {
        let mut status: c_int = 0;
        // SAFETY: `status` is valid for writes.
        match check(unsafe { libc::waitpid(pid, &mut status, 0) }) {
            Ok(_) => return Ok(ExitStatus::from_raw(status)),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Signals whose disposition is reset to the default in the child: ignored
/// signals survive `exec`, and a shell started with `SIGINT` or `SIGHUP`
/// ignored misbehaves badly.
const RESET_SIGNALS: [c_int; 12] = [
    libc::SIGCHLD,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGALRM,
    libc::SIGPIPE,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// Runs in the forked child just before `exec` (stdio already points at the
/// slave). Makes the child a session leader with the PTY as its controlling
/// terminal, resets signal state and marks every inherited descriptor above
/// 2 close-on-exec.
///
/// Only async-signal-safe functions may be called here: the parent is
/// multithreaded, so another thread may have held the allocator lock at
/// `fork` time.
pub(crate) fn child_setup(sweep: &mut FdSweep) -> io::Result<()> {
    // SAFETY: setsid has no preconditions.
    check(unsafe { libc::setsid() })?;
    // SAFETY: fd 0 is the PTY slave; TIOCSCTTY takes an int argument.
    check(unsafe { libc::ioctl(0, libc::TIOCSCTTY as _, 0) })?;
    for signal in RESET_SIGNALS {
        // SAFETY: restoring the default disposition is always valid.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    let mut set = MaybeUninit::<libc::sigset_t>::zeroed();
    // SAFETY: `set` is valid for writes; sigemptyset initializes it, then
    // pthread_sigmask reads it.
    unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        libc::pthread_sigmask(libc::SIG_SETMASK, set.as_ptr(), std::ptr::null_mut());
    }
    sweep.run();
    Ok(())
}

/// Marks descriptors `3..limit` close-on-exec one by one. Used when the
/// platform cannot list open descriptors. Async-signal-safe.
fn cloexec_range(limit: c_int) {
    for fd in 3..limit {
        // SAFETY: fcntl on an arbitrary number is harmless (EBADF if closed).
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

/// The descriptor limit to sweep when open descriptors cannot be listed:
/// the soft `RLIMIT_NOFILE`, capped so a huge limit does not make every
/// spawn slow.
fn sweep_limit() -> c_int {
    const CAP: c_int = 1 << 16;
    let mut limit = MaybeUninit::<libc::rlimit>::zeroed();
    // SAFETY: `limit` is valid for writes.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } != 0 {
        return CAP;
    }
    // SAFETY: getrlimit succeeded and filled the struct.
    let soft = unsafe { limit.assume_init() }.rlim_cur;
    c_int::try_from(soft).map_or(CAP, |soft| soft.min(CAP))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    use super::OutputWaiter;

    #[test]
    fn output_waiter_tells_output_from_shutdown_and_hangup() {
        let (output_rx, mut output_tx) = std::io::pipe().unwrap();
        let (shutdown_rx, mut shutdown_tx) = std::io::pipe().unwrap();
        let waiter = OutputWaiter::new(output_rx.as_raw_fd(), shutdown_rx.as_raw_fd()).unwrap();

        output_tx.write_all(b"x").unwrap();
        let ready = waiter.wait().unwrap();
        assert!(
            !ready.shutdown && !ready.hangup && !ready.invalid,
            "{ready:?}"
        );

        // Read the byte first: a child another test forks may hold a copy
        // of the writing end until it execs, and the wait has to outlast it.
        let mut byte = [0];
        (&output_rx).read_exact(&mut byte).unwrap();
        drop(output_tx);
        assert!(waiter.wait().unwrap().hangup);

        shutdown_tx.write_all(b"x").unwrap();
        assert!(waiter.wait().unwrap().shutdown);
    }
}
