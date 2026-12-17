//! macOS: process information through `libproc` (`proc_pidinfo`) and
//! login shells through `login(1)`.

use std::ffi::{OsStr, OsString, c_char, c_int};
use std::io;
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use crate::options::CommandLine;
use crate::process::parse_procargs2;

const LOGIN: &str = "/usr/bin/login";
const ZSH: &str = "/bin/zsh";

/// `login -flpq <user> /bin/zsh -fc 'exec -a "$1" "$2" "${@:3}"' meltty
/// -<name> <shell> <args…>`, see `SpawnOptions::command_line` for why.
/// `None` if `login` or `zsh` is missing or the user is unknown.
pub(crate) fn login_shell_command(shell: &Path, shell_args: &[OsString]) -> Option<CommandLine> {
    if !super::is_executable(Path::new(LOGIN)) || !super::is_executable(Path::new(ZSH)) {
        return None;
    }
    let user = super::current_user()?.name;
    let mut arg0 = OsString::from("-");
    arg0.push(shell.file_name()?);
    let mut args: Vec<OsString> = vec![
        "-flpq".into(),
        user,
        ZSH.into(),
        "-fc".into(),
        // `$0` is the placeholder "meltty", `$1` the login argv[0], `$2`
        // the shell, then its arguments: passing them as arguments avoids
        // quoting anything.
        r#"exec -a "$1" "$2" "${@:3}""#.into(),
        "meltty".into(),
        arg0,
        shell.into(),
    ];
    args.extend(shell_args.iter().cloned());
    Some(CommandLine {
        program: LOGIN.into(),
        args,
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

/// The largest `KERN_PROCARGS2` buffer read: `ARG_MAX`, 1 MiB.
const MAX_PROCARGS: usize = 1 << 20;

pub(crate) fn process_args(pid: libc::pid_t) -> Option<Vec<String>> {
    // A buffer too small for the whole area (argc, the executable's path,
    // the arguments and the environment) gets its end, not its start: ask
    // how big it is first, and give up if it grew in between (the buffer
    // came back full).
    let size = sysctl_procargs2(pid, &mut [])?;
    if size > MAX_PROCARGS {
        return None;
    }
    let mut buf = vec![0u8; size + 1];
    let len = sysctl_procargs2(pid, &mut buf)?;
    if len >= buf.len() {
        return None;
    }
    parse_procargs2(&buf[..len])
}

/// `sysctl(KERN_PROCARGS2)` for `pid` into `buf`; with an empty `buf`
/// only the size the area needs. Returns the bytes written (or needed).
fn sysctl_procargs2(pid: libc::pid_t, buf: &mut [u8]) -> Option<usize> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let count = libc::c_uint::try_from(mib.len()).ok()?;
    let mut len = buf.len();
    let ptr = if buf.is_empty() {
        std::ptr::null_mut()
    } else {
        buf.as_mut_ptr().cast()
    };
    // SAFETY: `mib` holds `count` names; `ptr` is null (the kernel only
    // stores the size needed in `len`) or `buf`, valid for writes of
    // `len` bytes; the kernel sets `len` to the bytes written.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            count,
            ptr,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(len)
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

/// The locale variable for children when meltty's own environment sets
/// none: apps started from Finder or the Dock get no `LANG`, and without
/// one shells mangle non-ASCII input. Like Terminal.app's "Set locale
/// environment variables on startup": `LANG` from the system's language
/// and region (`pl_PL.UTF-8`) if macOS has that locale, else
/// `LC_CTYPE=UTF-8` (for combinations such as English in Poland).
pub(crate) fn locale_fallback() -> Option<(&'static str, OsString)> {
    static FALLBACK: std::sync::OnceLock<(&'static str, OsString)> = std::sync::OnceLock::new();
    let fallback = FALLBACK.get_or_init(|| match system_locale() {
        Some(locale) if Path::new("/usr/share/locale").join(&locale).is_dir() => {
            ("LANG", locale.into())
        }
        _ => ("LC_CTYPE", "UTF-8".into()),
    });
    Some(fallback.clone())
}

/// `<language>_<region>.UTF-8` from the user's current CoreFoundation
/// locale.
fn system_locale() -> Option<String> {
    let language = cf::current_locale_value(cf::LocaleKey::Language)?;
    let country = cf::current_locale_value(cf::LocaleKey::Country)?;
    let valid = |code: &str| !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric());
    (valid(&language) && valid(&country)).then(|| format!("{language}_{country}.UTF-8"))
}

/// The few CoreFoundation calls needed to read the current locale.
mod cf {
    use std::ffi::{c_char, c_void};

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFIndex = isize;
    type CFTypeID = usize;
    const UTF8: u32 = 0x0800_0100; // kCFStringEncodingUTF8

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFLocaleLanguageCode: CFStringRef;
        static kCFLocaleCountryCode: CFStringRef;
        fn CFLocaleCopyCurrent() -> CFTypeRef;
        fn CFLocaleGetValue(locale: CFTypeRef, key: CFStringRef) -> CFTypeRef;
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFStringGetTypeID() -> CFTypeID;
        fn CFStringGetCString(
            string: CFStringRef,
            buffer: *mut c_char,
            size: CFIndex,
            encoding: u32,
        ) -> u8;
        fn CFRelease(cf: CFTypeRef);
    }

    pub(super) enum LocaleKey {
        Language,
        Country,
    }

    /// A string component of `CFLocaleCopyCurrent()`.
    pub(super) fn current_locale_value(key: LocaleKey) -> Option<String> {
        // SAFETY: CFLocaleCopyCurrent has no preconditions and returns an
        // owned (+1) reference, released below.
        let locale = unsafe { CFLocaleCopyCurrent() };
        if locale.is_null() {
            return None;
        }
        // SAFETY: the keys are immutable framework constants.
        let key = unsafe {
            match key {
                LocaleKey::Language => kCFLocaleLanguageCode,
                LocaleKey::Country => kCFLocaleCountryCode,
            }
        };
        // SAFETY: `locale` is a valid CFLocale; the value follows the get
        // rule (not owned) and lives as long as `locale`.
        let value = unsafe { CFLocaleGetValue(locale, key) };
        let mut buf = [0 as c_char; 64];
        // SAFETY: `value` is checked to be a CFString before it is read;
        // `buf` is valid for writes of its length.
        let ok = !value.is_null()
            && unsafe { CFGetTypeID(value) == CFStringGetTypeID() }
            && unsafe { CFStringGetCString(value, buf.as_mut_ptr(), buf.len() as CFIndex, UTF8) }
                != 0;
        // SAFETY: releases the reference returned by CFLocaleCopyCurrent;
        // `value` is not used after this.
        unsafe { CFRelease(locale) };
        if !ok {
            return None;
        }
        let bytes: Vec<u8> = buf
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c.to_ne_bytes()[0])
            .collect();
        String::from_utf8(bytes).ok()
    }
}

/// Waits until a terminal has output or the PTY is shut down, with a
/// kqueue made once. poll(2) builds a kqueue and tears it down on every
/// call: with output arriving about 1 KiB at a time that was four fifths
/// of the reading thread's time.
pub(crate) struct OutputWaiter {
    kq: OwnedFd,
    master: usize,
    shutdown: usize,
}

impl OutputWaiter {
    /// Watches `master` (the terminal) and `shutdown` (a pipe that turns
    /// readable when the PTY is closed). Both must outlive the waiter.
    pub(crate) fn new(master: RawFd, shutdown: RawFd) -> io::Result<Self> {
        // SAFETY: plain FFI call; the result is checked.
        let kq = super::check(unsafe { libc::kqueue() })?;
        // SAFETY: `kqueue` returned a new descriptor that nothing else owns.
        let kq = unsafe { OwnedFd::from_raw_fd(kq) };
        let ident =
            |fd: RawFd| usize::try_from(fd).map_err(|_| io::Error::from_raw_os_error(libc::EBADF));
        let (master, shutdown) = (ident(master)?, ident(shutdown)?);
        let changes = [read_event(master), read_event(shutdown)];
        // SAFETY: `changes` holds two valid kevents and no events are
        // asked for, so the null output list is never written.
        super::check(unsafe {
            libc::kevent(
                kq.as_raw_fd(),
                changes.as_ptr(),
                2,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        })?;
        Ok(Self {
            kq,
            master,
            shutdown,
        })
    }

    /// Blocks until either descriptor is ready.
    pub(crate) fn wait(&self) -> io::Result<super::Ready> {
        let mut events = [read_event(0); 2];
        let n = loop {
            // SAFETY: `events` is valid for writes of two kevents; no
            // changes are passed.
            match super::check(unsafe {
                libc::kevent(
                    self.kq.as_raw_fd(),
                    ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    2,
                    ptr::null(),
                )
            }) {
                Ok(n) => break usize::try_from(n).unwrap_or(0),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        };
        let mut ready = super::Ready::default();
        for event in events.iter().take(n) {
            if event.flags & libc::EV_ERROR != 0 {
                ready.invalid = true;
            } else if event.ident == self.shutdown {
                ready.shutdown = true;
            } else if event.ident == self.master && event.flags & libc::EV_EOF != 0 {
                ready.hangup = true;
            }
        }
        Ok(ready)
    }
}

/// A read filter on `ident`, to add.
fn read_event(ident: usize) -> libc::kevent {
    libc::kevent {
        ident,
        filter: libc::EVFILT_READ,
        flags: libc::EV_ADD,
        fflags: 0,
        data: 0,
        udata: ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_fallback_names_an_existing_locale() {
        let (name, value) = locale_fallback().unwrap();
        match name {
            "LANG" => {
                let value = value.to_str().unwrap();
                assert!(value.ends_with(".UTF-8"), "{value}");
                assert!(Path::new("/usr/share/locale").join(value).is_dir());
            }
            "LC_CTYPE" => assert_eq!(value, "UTF-8"),
            other => panic!("unexpected variable {other}"),
        }
    }

    #[test]
    fn system_locale_looks_like_a_posix_locale() {
        // Every Mac has a language and a region configured.
        let locale = system_locale().unwrap();
        let (base, codeset) = locale.split_once('.').unwrap();
        assert_eq!(codeset, "UTF-8");
        let (language, region) = base.split_once('_').unwrap();
        assert!(!language.is_empty() && !region.is_empty(), "{locale}");
    }
}
