//! Handing image data to a terminal on the same machine: temporary files
//! (`t=t`) and POSIX shared memory (`t=s`). The terminal deletes them
//! once it has read them; these functions only create them (and remove
//! them when creating fails, or when asked to for the support query).

use std::ffi::CString;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A number for unique names, different in every process and call.
pub fn unique() -> u64 {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // splitmix64 of the time, the process id and the counter.
    let mut z = time ^ u64::from(std::process::id()) << 32 ^ u64::from(n).rotate_left(17);
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The directory for temporary files: one in memory where the system
/// has it (like shared memory), else the system's temporary directory.
fn temp_dir() -> PathBuf {
    platform::memory_dir().unwrap_or_else(std::env::temp_dir)
}

#[cfg(target_os = "linux")]
mod platform {
    //! Linux has `/dev/shm`, a memory file system every user may write
    //! to, which terminals accept temporary files from.

    use std::path::{Path, PathBuf};

    /// `/dev/shm`, when it is a directory this user can write to.
    pub(super) fn memory_dir() -> Option<PathBuf> {
        let shm = Path::new("/dev/shm");
        // SAFETY: `access` only checks the NUL-terminated path.
        let writable = unsafe { libc::access(c"/dev/shm".as_ptr(), libc::W_OK) == 0 };
        (shm.is_dir() && writable).then(|| shm.to_path_buf())
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    //! macOS has no memory file system for temporary files.

    use std::path::PathBuf;

    pub(super) fn memory_dir() -> Option<PathBuf> {
        None
    }
}

/// Write `data` to a new temporary file the terminal may delete: its name
/// contains `tty-graphics-protocol`, as the protocol requires, and only
/// this user can read it. Returns its absolute path.
pub fn temp_file(data: &[u8]) -> io::Result<PathBuf> {
    let dir = temp_dir();
    let dir = dir.canonicalize().unwrap_or(dir);
    let path = dir.join(format!(
        "tty-graphics-protocol-meltty-icat-{:016x}",
        unique()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    if let Err(e) = file.write_all(data) {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Remove a temporary file the terminal did not read.
pub fn remove_temp_file(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Put `data` in a new POSIX shared memory object only this user can
/// read. Returns its name (short: macOS allows 31 bytes).
pub fn shared_memory(data: &[u8]) -> io::Result<String> {
    let name = format!("/micat-{:012x}", unique() & 0xffff_ffff_ffff);
    let cname = CString::new(name.as_str()).map_err(io::Error::other)?;
    // SAFETY: `cname` is NUL-terminated; `shm_open` takes the mode as a
    // variadic `c_uint` on macOS and a `mode_t` (also `u32`) on Linux.
    let fd = unsafe {
        libc::shm_open(
            cname.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just opened and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if let Err(e) = fill(&fd, data) {
        remove_shared_memory(&name);
        return Err(e);
    }
    Ok(name)
}

/// Size the object to `data` and copy it in through a mapping (macOS
/// cannot `write` to shared memory).
fn fill(fd: &OwnedFd, data: &[u8]) -> io::Result<()> {
    let len = libc::off_t::try_from(data.len()).map_err(io::Error::other)?;
    // SAFETY: resizing the object behind an open descriptor.
    if unsafe { libc::ftruncate(fd.as_raw_fd(), len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if data.is_empty() {
        return Ok(());
    }
    // SAFETY: mapping `data.len()` bytes of the object just sized to
    // that; the result is checked before use.
    let addr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            data.len(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        )
    };
    if addr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the mapping is `data.len()` writable bytes that do not
    // overlap `data`; it is unmapped right after.
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), addr.cast::<u8>(), data.len());
        libc::munmap(addr, data.len());
    }
    Ok(())
}

/// Unlink a shared memory object the terminal did not read.
pub fn remove_shared_memory(name: &str) {
    if let Ok(cname) = CString::new(name) {
        // SAFETY: `cname` is NUL-terminated.
        unsafe { libc::shm_unlink(cname.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_numbers_differ() {
        let a: Vec<u64> = (0..100).map(|_| unique()).collect();
        let mut b = a.clone();
        b.sort_unstable();
        b.dedup();
        assert_eq!(a.len(), b.len());
    }

    #[test]
    fn temp_file_holds_the_data_privately() {
        let path = temp_file(b"pixels").unwrap();
        assert!(path.is_absolute());
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.contains("tty-graphics-protocol"), "{name}");
        assert_eq!(std::fs::read(&path).unwrap(), b"pixels");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "only the user reads it");
        remove_temp_file(&path);
        assert!(!path.exists());
    }

    /// Open an existing shared memory object read-only.
    fn open_existing(name: &CString) -> libc::c_int {
        // SAFETY: `name` is NUL-terminated; Linux's `shm_open` takes a
        // mode, macOS's none without `O_CREAT`.
        #[cfg(target_os = "linux")]
        let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY, 0) };
        // SAFETY: as above.
        #[cfg(not(target_os = "linux"))]
        let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY) };
        fd
    }

    #[test]
    fn shared_memory_holds_the_data() {
        let data: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
        let name = shared_memory(&data).unwrap();
        assert!(name.len() < 31, "{name}");
        let cname = CString::new(name.as_str()).unwrap();
        let fd = open_existing(&cname);
        assert!(fd >= 0);
        // SAFETY: just opened.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: mapping the object read-only, at least `data.len()`
        // bytes long, and unmapping it after the copy.
        let read = unsafe {
            let addr = libc::mmap(
                std::ptr::null_mut(),
                data.len(),
                libc::PROT_READ,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            );
            assert_ne!(addr, libc::MAP_FAILED);
            let v = std::slice::from_raw_parts(addr.cast::<u8>(), data.len()).to_vec();
            libc::munmap(addr, data.len());
            v
        };
        assert_eq!(read, data);
        remove_shared_memory(&name);
        assert!(open_existing(&cname) < 0, "unlinked");
    }
}
