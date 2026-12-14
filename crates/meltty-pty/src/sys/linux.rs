//! Linux: process information through `/proc`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::options::CommandLine;

/// Login shells need no wrapper here: the shell runs with argv[0] `-<name>`.
pub(crate) fn login_shell_command(_shell: &Path) -> Option<CommandLine> {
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

pub(crate) fn parent_pid(pid: libc::pid_t) -> Option<libc::pid_t> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    parse_stat_ppid(&stat)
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
