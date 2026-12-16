//! Linux: process information through `/proc`.

use std::ffi::{OsString, c_int, c_uint};
use std::fs;
use std::path::{Path, PathBuf};

use crate::options::CommandLine;
use crate::process::{MAX_ARGS_BYTES, split_args};

/// Login shells need no wrapper here: the shell runs with argv[0] `-<name>`.
pub(crate) fn login_shell_command(_shell: &Path, _shell_args: &[OsString]) -> Option<CommandLine> {
    None
}

/// No locale fallback: desktop sessions always set `LANG`.
pub(crate) fn locale_fallback() -> Option<(&'static str, OsString)> {
    None
}

pub(crate) fn process_cwd(pid: libc::pid_t) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

pub(crate) fn process_name(pid: libc::pid_t) -> Option<String> {
    // `comm` is the executable name truncated to 15 bytes, what `ps`, `top`
    // and tmux show.
    let comm = fs::read(format!("/proc/{pid}/comm")).ok()?;
    let comm = comm.strip_suffix(b"\n").unwrap_or(&comm);
    (!comm.is_empty()).then(|| String::from_utf8_lossy(comm).into_owned())
}

pub(crate) fn process_args(pid: libc::pid_t) -> Option<Vec<String>> {
    use std::io::Read as _;
    let file = fs::File::open(format!("/proc/{pid}/cmdline")).ok()?;
    let mut bytes = Vec::new();
    let limit = u64::try_from(MAX_ARGS_BYTES).unwrap_or(u64::MAX);
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(split_args(&bytes, usize::MAX))
}

pub(crate) fn parent_pid(pid: libc::pid_t) -> Option<libc::pid_t> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    parse_stat_ppid(&stat)
}

/// The lowest pid among the children of `pid`, from
/// `/proc/<pid>/task/<pid>/children` (needs `CONFIG_PROC_CHILDREN`, which
/// common distribution kernels enable).
pub(crate) fn first_child(pid: libc::pid_t) -> Option<libc::pid_t> {
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
    children
        .split_ascii_whitespace()
        .filter_map(|child| child.parse().ok())
        .min()
}

/// Extracts the parent pid from `/proc/<pid>/stat`: `pid (comm) state ppid …`.
/// `comm` may contain spaces and parentheses, so fields are counted from
/// the last `)`.
fn parse_stat_ppid(stat: &[u8]) -> Option<libc::pid_t> {
    let close = stat.iter().rposition(|&b| b == b')')?;
    let rest = std::str::from_utf8(&stat[close + 1..]).ok()?;
    let mut fields = rest.split_ascii_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

/// Marks every inherited descriptor above 2 close-on-exec in the forked
/// child.
pub(crate) struct FdSweep {
    fallback_limit: c_int,
}

impl FdSweep {
    /// Prepares a sweep (everything that needs memory happens here, in the
    /// parent).
    pub(crate) fn new() -> Self {
        Self {
            fallback_limit: super::sweep_limit(),
        }
    }

    /// Runs in the child: `close_range(3, ~0, CLOSE_RANGE_CLOEXEC)` (Linux
    /// 5.11+), else a sweep over the descriptor range. Async-signal-safe.
    pub(crate) fn run(&mut self) {
        // SAFETY: close_range only changes descriptor flags. The raw syscall
        // avoids depending on glibc 2.34's wrapper.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_close_range,
                3 as c_uint,
                c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            )
        };
        if rc != 0 {
            super::cloexec_range(self.fallback_limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ppid_with_tricky_comm() {
        assert_eq!(parse_stat_ppid(b"42 (sh) S 7 42 42 0"), Some(7));
        assert_eq!(parse_stat_ppid(b"42 (a) b (c)) R 99 1 1"), Some(99));
        assert_eq!(parse_stat_ppid(b"garbage"), None);
        assert_eq!(parse_stat_ppid(b"1 (x) S"), None);
    }
}
