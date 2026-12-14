//! Platform specific code. Everything that differs between macOS and Linux
//! lives in the `macos` / `linux` modules; generic Unix code stays here.

use std::ffi::{CStr, OsStr, OsString, c_char};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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

/// Whether `path` is an absolute path to an executable regular file.
pub(crate) fn is_executable(path: &Path) -> bool {
    path.is_absolute()
        && path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
