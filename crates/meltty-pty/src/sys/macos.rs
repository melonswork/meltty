//! macOS: process information through `libproc` (`proc_pidinfo`) and
//! login shells through `login(1)`.

use std::ffi::{OsStr, OsString, c_char, c_int};
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::options::CommandLine;

const LOGIN: &str = "/usr/bin/login";
const ZSH: &str = "/bin/zsh";

/// `login -flpq <user> /bin/zsh -fc 'exec -a "$1" "$2"' meltty -<name> <shell>`,
/// see `SpawnOptions::command_line` for why. `None` if `login` or `zsh` is
/// missing or the user is unknown.
pub(crate) fn login_shell_command(shell: &Path) -> Option<CommandLine> {
    if !super::is_executable(Path::new(LOGIN)) || !super::is_executable(Path::new(ZSH)) {
        return None;
    }
    let user = super::current_user()?.name;
    let mut arg0 = OsString::from("-");
    arg0.push(shell.file_name()?);
    Some(CommandLine {
        program: LOGIN.into(),
        args: vec![
            "-flpq".into(),
            user,
            ZSH.into(),
            "-fc".into(),
            // `$0` is the placeholder "meltty", `$1` the login argv[0], `$2`
            // the shell: passing them as arguments avoids quoting the path.
            r#"exec -a "$1" "$2""#.into(),
            "meltty".into(),
            arg0,
            shell.into(),
        ],
        arg0: None,
    })
}

/// Calls `proc_pidinfo` for a fixed-size `flavor` struct. `None` unless the
/// kernel filled the whole struct (dead process, no permission …).
fn pidinfo<T>(pid: libc::pid_t, flavor: c_int) -> Option<T> {
    let size = c_int::try_from(size_of::<T>()).ok()?;
    let mut info = MaybeUninit::<T>::zeroed();
    // SAFETY: the buffer is valid for writes of `size` bytes and the kernel
    // writes at most `size` bytes into it.
    let written = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
    if written != size {
        return None;
    }
    // SAFETY: the kernel filled all `size` bytes, and the libproc structs
    // requested here are plain C data valid for any bit pattern.
    Some(unsafe { info.assume_init() })
}

/// Turns a NUL terminated C char buffer into bytes (without the NUL).
fn c_bytes(buf: &[c_char]) -> Vec<u8> {
    buf.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c.to_ne_bytes()[0])
        .collect()
}

pub(crate) fn process_cwd(pid: libc::pid_t) -> Option<PathBuf> {
    let info: libc::proc_vnodepathinfo = pidinfo(pid, libc::PROC_PIDVNODEPATHINFO)?;
    let path = c_bytes(info.pvi_cdir.vip_path.as_flattened());
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(&path)))
}

pub(crate) fn process_name(pid: libc::pid_t) -> Option<String> {
    // `proc_name` returns the executable's name (up to 2 × MAXCOMLEN
    // bytes), what Activity Monitor and `ps -c` show.
    let mut buf = [0u8; 2 * libc::MAXCOMLEN + 1];
    let len = u32::try_from(buf.len()).ok()?;
    // SAFETY: `buf` is valid for writes of `len` bytes.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), len) };
    if let Ok(n @ 1..) = usize::try_from(n) {
        let name = &buf[..n.min(buf.len())];
        let name = name.split(|&b| b == 0).next().unwrap_or(name);
        if !name.is_empty() {
            return Some(String::from_utf8_lossy(name).into_owned());
        }
    }
    // Fall back to the last component of the executable path.
    let path = process_path(pid)?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

fn process_path(pid: libc::pid_t) -> Option<PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = u32::try_from(buf.len()).ok()?;
    // SAFETY: `buf` is valid for writes of `len` bytes.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), len) };
    let n = usize::try_from(n).ok().filter(|&n| n > 0)?;
    buf.truncate(n.min(buf.len()));
    Some(Path::new(OsStr::from_bytes(&buf)).to_path_buf())
}

pub(crate) fn parent_pid(pid: libc::pid_t) -> Option<libc::pid_t> {
    let info: libc::proc_bsdshortinfo = pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO)?;
    libc::pid_t::try_from(info.pbsi_ppid).ok()
}

/// The lowest pid among the children of `pid` (`proc_listchildpids`).
pub(crate) fn first_child(pid: libc::pid_t) -> Option<libc::pid_t> {
    let mut pids = [0 as libc::pid_t; 16];
    let size = c_int::try_from(size_of_val(&pids)).ok()?;
    // SAFETY: the buffer is valid for writes of `size` bytes.
    let count = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), size) };
    let count = usize::try_from(count).ok()?.min(pids.len());
    pids[..count].iter().copied().filter(|&p| p > 0).min()
}

/// Marks every inherited descriptor above 2 close-on-exec in the forked
/// child. The descriptor list buffer is allocated in the parent, because
/// the child may not allocate.
pub(crate) struct FdSweep {
    fds: Vec<libc::proc_fdinfo>,
    fallback_limit: c_int,
}

impl FdSweep {
    /// Prepares a sweep, sized for the descriptors open right now plus
    /// headroom for those other threads open before the `fork`.
    pub(crate) fn new() -> Self {
        // SAFETY: getpid has no preconditions.
        let pid = unsafe { libc::getpid() };
        // SAFETY: a null buffer asks for the size the list needs.
        let needed =
            unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        let count = usize::try_from(needed).unwrap_or(0) / size_of::<libc::proc_fdinfo>();
        let empty = libc::proc_fdinfo {
            proc_fd: -1,
            proc_fdtype: 0,
        };
        Self {
            fds: vec![empty; count * 2 + 64],
            fallback_limit: super::sweep_limit(),
        }
    }

    /// Runs in the child: lists the open descriptors (`proc_pidinfo` is a
    /// plain system call, async-signal-safe) and marks them close-on-exec.
    /// Falls back to sweeping the whole descriptor range if the list does
    /// not fit the buffer.
    pub(crate) fn run(&mut self) {
        let Ok(size) = c_int::try_from(self.fds.len() * size_of::<libc::proc_fdinfo>()) else {
            super::cloexec_range(self.fallback_limit);
            return;
        };
        // SAFETY: getpid has no preconditions.
        let pid = unsafe { libc::getpid() };
        // SAFETY: the buffer is valid for writes of `size` bytes.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                self.fds.as_mut_ptr().cast(),
                size,
            )
        };
        let Ok(written @ 1..) = usize::try_from(written) else {
            super::cloexec_range(self.fallback_limit);
            return;
        };
        // A completely full buffer may have been truncated.
        if written >= self.fds.len() * size_of::<libc::proc_fdinfo>() {
            super::cloexec_range(self.fallback_limit);
            return;
        }
        let count = written / size_of::<libc::proc_fdinfo>();
        for info in &self.fds[..count] {
            if info.proc_fd > 2 {
                // SAFETY: fcntl on a listed descriptor; harmless if closed.
                unsafe { libc::fcntl(info.proc_fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
        }
    }
}
