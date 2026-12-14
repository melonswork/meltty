//! Other Unix systems: process information is not available.

use std::path::PathBuf;

pub(crate) fn process_cwd(_pid: libc::pid_t) -> Option<PathBuf> {
    None
}

pub(crate) fn process_name(_pid: libc::pid_t) -> Option<String> {
    None
}

pub(crate) fn parent_pid(_pid: libc::pid_t) -> Option<libc::pid_t> {
    None
}
