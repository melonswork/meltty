//! Reading image data from files (`t=f`), temporary files (`t=t`) and
//! POSIX shared memory (`t=s`).
//!
//! The client may be a remote or sandboxed program, so this follows the
//! protocol's (and kitty's) rules strictly:
//!
//! - the path is checked before it is opened (opening alone can have side
//!   effects): it must be absolute, and nothing under `/proc`, `/sys` or
//!   `/dev` (except `/dev/shm`) is read;
//! - files are opened non-blocking (a FIFO must not hang the terminal) and
//!   checked again once open: the same file as the checked path, and a
//!   regular file;
//! - at most the requested (and allowed) number of bytes is read;
//! - every failure produces the same answer, so a client cannot probe for
//!   files it cannot read (the reason goes to the log);
//! - temporary files are deleted only inside a temporary directory and
//!   only if their name contains `tty-graphics-protocol`; shared memory
//!   objects are unlinked once opened, unless they are named semaphores
//!   or not regular files (see `shm.rs`).

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use super::GraphicsError;

/// Longest accepted file or shared memory name.
pub(crate) const MAX_NAME_LEN: usize = 2048;

/// The single error every failed file read produces.
pub(crate) fn file_error() -> GraphicsError {
    GraphicsError::new("EBADF", "Failed to read image file")
}

/// Log why reading failed, and produce the generic error.
fn fail(what: impl std::fmt::Display) -> GraphicsError {
    log::debug!("graphics: {what}");
    file_error()
}

/// What to read: `size` bytes (0 = to the end) at `offset`, at most `max`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReadRequest {
    pub size: u32,
    pub offset: u32,
    pub max: usize,
}

impl ReadRequest {
    /// How many bytes to read from an object of `len` bytes.
    pub(crate) fn amount(&self, len: u64) -> usize {
        let available = len.saturating_sub(u64::from(self.offset));
        let n = if self.size == 0 {
            available
        } else {
            u64::from(self.size)
        };
        usize::try_from(n).unwrap_or(usize::MAX).min(self.max)
    }
}

/// Read a file (`temporary`: `t=t`, delete it afterwards if allowed).
pub(crate) fn read_file(
    name: &[u8],
    req: ReadRequest,
    temporary: bool,
) -> Result<Vec<u8>, GraphicsError> {
    let path = Path::new(OsStr::from_bytes(name));
    if name.contains(&0) {
        return Err(fail("file name contains a NUL byte"));
    }
    if !path_is_allowed(path) {
        return Err(fail(format_args!(
            "refusing to read image file {}",
            path.display()
        )));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| fail(format_args!("cannot open {}: {e}", path.display())))?;
    let result = read_open_file(path, &file, req);
    drop(file);
    if temporary {
        delete_temporary(path);
    }
    result
}

fn read_open_file(path: &Path, file: &File, req: ReadRequest) -> Result<Vec<u8>, GraphicsError> {
    // The path may have been swapped for something else since the check.
    if !path_is_allowed(path) {
        return Err(fail(format_args!(
            "refusing to read image file {}",
            path.display()
        )));
    }
    let meta = file
        .metadata()
        .map_err(|e| fail(format_args!("cannot stat {}: {e}", path.display())))?;
    let path_meta = std::fs::metadata(path)
        .map_err(|e| fail(format_args!("cannot stat {}: {e}", path.display())))?;
    if (meta.dev(), meta.ino()) != (path_meta.dev(), path_meta.ino()) {
        return Err(fail(format_args!(
            "{} changed while opening",
            path.display()
        )));
    }
    if !meta.file_type().is_file() {
        return Err(fail(format_args!(
            "{} is not a regular file",
            path.display()
        )));
    }
    read_at(file, req.amount(meta.len()), req.offset)
        .map_err(|e| fail(format_args!("cannot read {}: {e}", path.display())))
}

/// Read up to `n` bytes at `offset`; a short file gives a short result.
pub(crate) fn read_at(file: &File, n: usize, offset: u32) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0; n];
    let mut used = 0;
    while used < n {
        match file.read_at(&mut buf[used..], u64::from(offset) + used as u64) {
            Ok(0) => break,
            Ok(k) => used += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    buf.truncate(used);
    Ok(buf)
}

/// The path check done before opening and again after: absolute, and not
/// in `/proc`, `/sys` or `/dev` (shared memory in `/dev/shm` is fine).
fn path_is_allowed(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(real) = std::fs::canonicalize(path) else {
        return false;
    };
    let mut parts = real.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s),
        _ => None,
    });
    match parts.next().map(OsStr::as_bytes) {
        None => false,
        Some(b"proc" | b"sys") => false,
        Some(b"dev") => parts.next() == Some(OsStr::new("shm")) && parts.next().is_some(),
        Some(_) => true,
    }
}

/// Delete a transmitted temporary file, if it is one: its name contains
/// `tty-graphics-protocol` and it is in a temporary directory.
fn delete_temporary(path: &Path) {
    let name = path.as_os_str().as_bytes();
    if !name
        .windows(b"tty-graphics-protocol".len())
        .any(|w| w == b"tty-graphics-protocol")
    {
        return;
    }
    let Ok(real) = std::fs::canonicalize(path) else {
        return;
    };
    if temp_dirs().iter().any(|dir| real.starts_with(dir)) {
        if let Err(e) = std::fs::remove_file(path) {
            log::debug!("graphics: cannot delete {}: {e}", path.display());
        }
    } else {
        log::debug!(
            "graphics: not deleting {}, it is not in a temporary directory",
            path.display()
        );
    }
}

/// The temporary directories, resolved.
fn temp_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/tmp"), PathBuf::from("/dev/shm")];
    if let Some(dir) = std::env::var_os("TMPDIR") {
        dirs.push(PathBuf::from(dir));
    }
    dirs.push(std::env::temp_dir());
    dirs.into_iter()
        .filter(|d| d.is_absolute())
        .filter_map(|d| std::fs::canonicalize(d).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(size: u32, offset: u32) -> ReadRequest {
        ReadRequest {
            size,
            offset,
            max: 1 << 20,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("meltty-gr-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn reads_a_regular_file_with_size_and_offset() {
        let path = scratch("plain");
        std::fs::write(&path, b"0123456789").unwrap();
        let name = path.as_os_str().as_bytes();
        assert_eq!(read_file(name, req(0, 0), false).unwrap(), b"0123456789");
        assert_eq!(read_file(name, req(3, 2), false).unwrap(), b"234");
        assert_eq!(read_file(name, req(0, 8), false).unwrap(), b"89");
        assert_eq!(read_file(name, req(100, 8), false).unwrap(), b"89");
        assert_eq!(read_file(name, req(0, 100), false).unwrap(), b"");
        let capped = ReadRequest {
            max: 4,
            ..req(0, 0)
        };
        assert_eq!(read_file(name, capped, false).unwrap(), b"0123");
        assert!(path.exists());
    }

    #[test]
    fn refuses_special_paths_with_one_error() {
        let dir = scratch("");
        for name in [
            "/dev/zero",
            "/dev/null",
            "/proc/self/environ",
            "/sys/kernel/notes",
            "relative/path",
            "/nonexistent/meltty",
            dir.to_str().unwrap(),
        ] {
            let err = read_file(name.as_bytes(), req(0, 0), false).unwrap_err();
            assert_eq!(err, file_error(), "{name}");
        }
        assert_eq!(
            read_file(b"/tmp/a\0b", req(0, 0), false).unwrap_err(),
            file_error()
        );
    }

    #[test]
    fn refuses_a_fifo_without_blocking() {
        let path = scratch("fifo");
        let _ = std::fs::remove_file(&path);
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c` is a valid NUL-terminated path.
        let rc = unsafe { libc::mkfifo(c.as_ptr(), 0o600) };
        assert_eq!(rc, 0);
        let err = read_file(path.as_os_str().as_bytes(), req(0, 0), false).unwrap_err();
        assert_eq!(err, file_error());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn symlinks_to_device_files_are_refused() {
        let path = scratch("link-to-zero");
        let _ = std::fs::remove_file(&path);
        std::os::unix::fs::symlink("/dev/zero", &path).unwrap();
        let err = read_file(path.as_os_str().as_bytes(), req(10, 0), false).unwrap_err();
        assert_eq!(err, file_error());
    }

    #[test]
    fn temporary_files_are_deleted_only_when_allowed() {
        let kept = scratch("not-a-protocol-file");
        std::fs::write(&kept, b"x").unwrap();
        read_file(kept.as_os_str().as_bytes(), req(0, 0), true).unwrap();
        assert!(kept.exists(), "name without the marker must be kept");

        let deleted = scratch("tty-graphics-protocol-1");
        std::fs::write(&deleted, b"x").unwrap();
        read_file(deleted.as_os_str().as_bytes(), req(0, 0), true).unwrap();
        assert!(!deleted.exists());

        // Even when the read fails (offset past the end is fine; a
        // directory is not), an opened temporary file is removed.
        let empty = scratch("tty-graphics-protocol-2");
        std::fs::write(&empty, b"").unwrap();
        read_file(empty.as_os_str().as_bytes(), req(0, 0), true).unwrap();
        assert!(!empty.exists());
    }
}
