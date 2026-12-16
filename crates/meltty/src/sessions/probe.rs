//! What the jump-to-session picker looks up off the event loop: the
//! arguments of the program in each pane's foreground (meltty-pty's
//! [`process_args`]), the directory of a pane whose shell does not report
//! one ([`process_cwd`]) and the git branch of each directory ([`git`]).
//! Every read is bounded; a directory shared by several panes is read
//! once.
//!
//! [`git`]: super::git

use std::path::{Path, PathBuf};

use meltty_pty::{process_args, process_cwd};

use super::git::BranchCache;
use super::{Details, describe_args, tilde};
use crate::pane::PaneId;

/// Most panes looked up at once; the others keep what the window knew.
pub const MAX_PROBES: usize = 512;

/// What to look up about a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The pane.
    pub pane: PaneId,
    /// The process in its foreground: the job it runs, else its shell.
    pub pid: Option<u32>,
    /// The directory its shell reported on this machine (OSC 7), for the
    /// branch; `None` to ask the process for it.
    pub dir: Option<PathBuf>,
    /// Its shell reported a directory on another machine: neither the
    /// process's directory nor a branch here means anything.
    pub remote: bool,
}

/// Look up `probes` (at most [`MAX_PROBES`]), the home directory `home`
/// shown as `~`.
pub fn probe(probes: &[Probe], home: Option<&Path>) -> Vec<(PaneId, Details)> {
    let mut branches = BranchCache::default();
    probes
        .iter()
        .take(MAX_PROBES)
        .map(|probe| {
            let process = probe
                .pid
                .and_then(process_args)
                .and_then(|args| describe_args(&args));
            let (cwd, dir) = match (&probe.dir, probe.remote) {
                (_, true) => (None, None),
                (Some(dir), false) => (None, Some(dir.clone())),
                (None, false) => {
                    let dir = probe.pid.and_then(process_cwd);
                    (dir.as_deref().map(|d| tilde(d, home)), dir)
                }
            };
            let branch = dir.and_then(|d| branches.get(&d));
            let details = Details {
                process,
                cwd,
                branch,
            };
            (probe.pane, details)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_process_is_looked_up_by_its_pid() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/jump\n").unwrap();
        let me = std::process::id();
        let probes = [
            Probe {
                pane: PaneId::next(),
                pid: Some(me),
                dir: Some(dir.path().to_owned()),
                remote: false,
            },
            Probe {
                pane: PaneId::next(),
                pid: Some(me),
                dir: None,
                remote: false,
            },
            Probe {
                pane: PaneId::next(),
                pid: None,
                dir: Some(dir.path().to_owned()),
                remote: true,
            },
        ];
        let found = probe(&probes, None);
        assert_eq!(found.len(), 3);
        let (pane, details) = &found[0];
        assert_eq!(*pane, probes[0].pane);
        // The test binary, by its name.
        let process = details.process.as_deref().unwrap();
        assert!(process.starts_with("meltty"), "{process}");
        assert_eq!(details.cwd, None, "reported by the shell");
        assert_eq!(details.branch.as_deref(), Some("jump"));
        // Without a reported directory, the process's.
        let cwd = std::env::current_dir().unwrap();
        let here = cwd.display().to_string();
        assert_eq!(found[1].1.cwd.as_deref(), Some(here.as_str()));
        // Another machine: nothing from here.
        assert_eq!(found[2].1, Details::default());
    }

    #[test]
    fn gone_processes_leave_nothing() {
        let probes = [Probe {
            pane: PaneId::next(),
            pid: Some(u32::MAX - 1),
            dir: None,
            remote: false,
        }];
        assert_eq!(probe(&probes, None)[0].1, Details::default());
    }
}
