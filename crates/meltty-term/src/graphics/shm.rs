//! Reading image data from a POSIX shared memory object (`t=s`).
//!
//! The object is unlinked once it is open and checked (the protocol makes
//! the terminal responsible for that), also when reading fails. Names come
//! from untrusted output, and on Linux the namespace (`/dev/shm`) also
//! holds named semaphores (`sem.NAME`) and whatever else users put there,
//! so semaphore names and (on Linux) anything but a regular file are left
//! alone. Like for files, every failure produces the same error.

use std::ffi::CString;
use std::fs::File;
use std::os::fd::{FromRawFd, OwnedFd};

use super::GraphicsError;
use super::file::{ReadRequest, file_error};

/// Read and unlink the shared memory object `name`.
pub(crate) fn read_shm(name: &[u8], req: ReadRequest) -> Result<Vec<u8>, GraphicsError> {
    let Ok(cname) = CString::new(name) else {
        log::debug!("graphics: shared memory name contains a NUL byte");
        return Err(file_error());
    };
    if is_semaphore(name) {
        log::debug!("graphics: {cname:?} names a semaphore, not shared memory");
        return Err(file_error());
    }
    let fd = platform::open(&cname).map_err(|e| {
        log::debug!("graphics: cannot open shared memory {cname:?}: {e}");
        file_error()
    })?;
    let file = File::from(fd);
    let meta = file.metadata().map_err(|e| {
        log::debug!("graphics: cannot stat shared memory {cname:?}: {e}");
        file_error()
    })?;
    if let Err(e) = platform::check(&meta) {
        log::debug!("graphics: shared memory {cname:?}: {e}");
        return Err(file_error());
    }
    // SAFETY: `cname` is a valid NUL-terminated string.
    unsafe { libc::shm_unlink(cname.as_ptr()) };
    platform::read(&file, &meta, req).map_err(|e| {
        log::debug!("graphics: cannot read shared memory {cname:?}: {e}");
        file_error()
    })
}

/// Whether `name` is that of a named semaphore, which glibc keeps in the
/// shared memory namespace as `sem.NAME`.
fn is_semaphore(name: &[u8]) -> bool {
    name.strip_prefix(b"/").unwrap_or(name).starts_with(b"sem.")
}

/// Take ownership of a descriptor returned by `shm_open`.
fn owned(fd: libc::c_int) -> std::io::Result<OwnedFd> {
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a freshly opened descriptor nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
mod platform {
    //! On Linux shared memory objects are files in `/dev/shm`: open them
    //! non-blocking (in case of a FIFO) and read them.

    use std::ffi::CStr;
    use std::fs::{File, Metadata};
    use std::os::fd::OwnedFd;

    use super::{ReadRequest, owned};
    use crate::graphics::file::read_at;

    pub(super) fn open(name: &CStr) -> std::io::Result<OwnedFd> {
        // SAFETY: `name` is a valid NUL-terminated string.
        let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK, 0) };
        owned(fd)
    }

    /// Only regular files (`/dev/shm` may hold FIFOs, directories …).
    pub(super) fn check(meta: &Metadata) -> std::io::Result<()> {
        if meta.file_type().is_file() {
            Ok(())
        } else {
            Err(std::io::Error::other("not a regular file"))
        }
    }

    pub(super) fn read(file: &File, meta: &Metadata, req: ReadRequest) -> std::io::Result<Vec<u8>> {
        read_at(file, req.amount(meta.len()), req.offset)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    //! On macOS shared memory objects cannot be `read()`, only mapped. They
    //! cannot be resized once created, so a mapping cannot fault.

    use std::ffi::CStr;
    use std::fs::{File, Metadata};
    use std::os::fd::{AsRawFd, OwnedFd};

    use super::{ReadRequest, owned};

    /// Shared memory has a namespace of its own (and no file type).
    pub(super) fn check(_meta: &Metadata) -> std::io::Result<()> {
        Ok(())
    }

    pub(super) fn open(name: &CStr) -> std::io::Result<OwnedFd> {
        // SAFETY: `name` is a valid NUL-terminated string; `shm_open` is
        // variadic on macOS and takes no mode without `O_CREAT`.
        let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY) };
        owned(fd)
    }

    pub(super) fn read(file: &File, meta: &Metadata, req: ReadRequest) -> std::io::Result<Vec<u8>> {
        let available = meta.len().saturating_sub(u64::from(req.offset));
        let n = req
            .amount(meta.len())
            .min(usize::try_from(available).unwrap_or(usize::MAX));
        if n == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: plain query of a system constant.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page = u64::try_from(page).ok().filter(|&p| p > 0).unwrap_or(4096);
        let offset = u64::from(req.offset);
        let start = offset - offset % page;
        let delta = usize::try_from(offset - start).unwrap_or(0);
        let len = n + delta;
        let start = libc::off_t::try_from(start).map_err(std::io::Error::other)?;
        // SAFETY: mapping `len` bytes of an open descriptor read-only; the
        // result is checked before use.
        let addr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                start,
            )
        };
        if addr == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the mapping covers `len` readable bytes and stays valid
        // until the `munmap` below; the object cannot shrink on macOS.
        let bytes = unsafe { std::slice::from_raw_parts(addr.cast::<u8>().add(delta), n) }.to_vec();
        // SAFETY: unmapping exactly the mapping created above.
        unsafe { libc::munmap(addr, len) };
        Ok(bytes)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    //! Shared memory transmission is only supported on macOS and Linux.

    use std::ffi::CStr;
    use std::fs::{File, Metadata};
    use std::os::fd::OwnedFd;

    use super::ReadRequest;

    pub(super) fn open(_name: &CStr) -> std::io::Result<OwnedFd> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    pub(super) fn check(_: &Metadata) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    pub(super) fn read(_: &File, _: &Metadata, _: ReadRequest) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a shared memory object holding `data`.
    fn create(name: &str, data: &[u8]) {
        let c = CString::new(name).unwrap();
        // SAFETY: valid name; the descriptor is wrapped right away.
        let fd = unsafe {
            libc::shm_open(
                c.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                0o600 as libc::c_uint,
            )
        };
        let fd = owned(fd).unwrap();
        let file = File::from(fd);
        file.set_len(data.len() as u64).unwrap();
        use std::os::fd::AsRawFd;
        // SAFETY: mapping the object just sized to `data.len()` bytes.
        let addr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                data.len(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        assert_ne!(addr, libc::MAP_FAILED);
        // SAFETY: the mapping is `data.len()` writable bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), addr.cast::<u8>(), data.len());
            libc::munmap(addr, data.len());
        }
    }

    fn exists(name: &str) -> bool {
        let c = CString::new(name).unwrap();
        // SAFETY: valid name; a successful open is closed right away. The
        // mode is ignored without `O_CREAT`, but Linux declares the
        // parameter (macOS makes it variadic).
        let fd = unsafe { libc::shm_open(c.as_ptr(), libc::O_RDONLY, 0 as libc::c_uint) };
        owned(fd).is_ok()
    }

    #[test]
    fn reads_and_unlinks_shared_memory() {
        let name = format!("/meltty-gr-{}", std::process::id());
        create(&name, b"0123456789");
        let req = ReadRequest {
            size: 4,
            offset: 3,
            max: 1 << 20,
        };
        assert_eq!(read_shm(name.as_bytes(), req).unwrap(), b"3456");
        assert!(!exists(&name), "the object must be unlinked");
        assert_eq!(read_shm(name.as_bytes(), req).unwrap_err(), file_error());
    }

    #[test]
    fn semaphore_names_are_neither_read_nor_unlinked() {
        let name = format!("/sem.meltty-gr-{}", std::process::id());
        create(&name, b"0123456789");
        let req = ReadRequest {
            size: 0,
            offset: 0,
            max: 1 << 20,
        };
        let result = read_shm(name.as_bytes(), req);
        let kept = exists(&name);
        let c = CString::new(name).unwrap();
        // SAFETY: valid name.
        unsafe { libc::shm_unlink(c.as_ptr()) };
        assert_eq!(result.unwrap_err(), file_error());
        assert!(kept, "a semaphore's name must survive");
    }

    #[test]
    fn missing_or_bad_names_fail_with_one_error() {
        let req = ReadRequest {
            size: 0,
            offset: 0,
            max: 10,
        };
        assert_eq!(
            read_shm(b"/meltty-does-not-exist", req).unwrap_err(),
            file_error()
        );
        assert_eq!(read_shm(b"/a\0b", req).unwrap_err(), file_error());
    }
}
