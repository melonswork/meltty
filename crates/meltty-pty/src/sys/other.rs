//! Other Unix systems: process information is not available.

use std::path::{Path, PathBuf};

use crate::options::CommandLine;

/// Login shells need no wrapper here: the shell runs with argv[0] `-<name>`.
pub(crate) fn login_shell_command(_shell: &Path) -> Option<CommandLine> {
    None
}

pub(crate) fn process_cwd(_pid: libc::pid_t) -> Option<PathBuf> {
    None
}

pub(crate) fn process_name(_pid: libc::pid_t) -> Option<String> {
    None
}

pub(crate) fn parent_pid(_pid: libc::pid_t) -> Option<libc::pid_t> {
    None
}
