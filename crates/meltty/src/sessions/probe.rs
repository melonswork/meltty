//! What the jump-to-session picker looks up off the event loop: the
//! arguments of the program in each pane's foreground (meltty-pty's
//! [`process_args`]), the directory of a pane whose shell does not report
//! one ([`process_cwd`]) and the git branch of each directory ([`git`]).
//! Every read is bounded; a directory shared by several panes is read
//! once.
//!
//! What is found goes to the picker in parts: first the programs and
//! directories of every pane, which the kernel answers at once, then the
//! branches directory by directory. Those read files, and a slow file
//! system (a network share that stopped answering) can hold one up: the
//! picker has the rest by then.
//!
//! [`git`]: super::git

use std::path::{Path, PathBuf};

use meltty_pty::{process_args, process_cwd};

use super::{Details, describe_args, git, tilde};
use crate::pane::PaneId;

/// Most panes looked up at once; the others keep what the window knew.
pub const MAX_PROBES: usize = 512;

/// Most directories whose branch is looked up; the others show none.
pub const MAX_DIRS: usize = 64;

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
/// shown as `~`, handing what is found to `found` as it comes: the
/// programs and directories of all the panes at once, then the branch of
/// each directory (of at most [`MAX_DIRS`]) for the panes in it.
pub fn probe(probes: &[Probe], home: Option<&Path>, mut found: impl FnMut(Vec<(PaneId, Details)>)) {
    // Each directory once, with the panes in it, in the order listed.
    let mut dirs: Vec<(PathBuf, Vec<PaneId>)> = Vec::new();
    let processes = probes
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
            if let Some(dir) = dir {
                match dirs.iter().position(|(d, _)| *d == dir) {
                    Some(i) => dirs[i].1.push(probe.pane),
                    None if dirs.len() < MAX_DIRS => dirs.push((dir, vec![probe.pane])),
                    None => {}
                }
            }
            let details = Details {
                process,
                cwd,
                branch: None,
            };
            (probe.pane, details)
        })
        .collect();
    found(processes);
    for (dir, panes) in dirs {
        let Some(branch) = git::branch(&dir) else {
            continue;
        };
        let details = Details {
            branch: Some(branch),
            ..Details::default()
        };
        found(panes.into_iter().map(|p| (p, details.clone())).collect());
    }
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
        let parts = parts(&probes);
        // The programs and directories first.
        let found = &parts[0];
        assert_eq!(found.len(), 3);
        let (pane, details) = &found[0];
        assert_eq!(*pane, probes[0].pane);
        // The test binary, by its name.
        let process = details.process.as_deref().unwrap();
        assert!(process.starts_with("meltty"), "{process}");
        assert_eq!(details.cwd, None, "reported by the shell");
        assert_eq!(details.branch, None, "later");
        // Without a reported directory, the process's.
        let cwd = std::env::current_dir().unwrap();
        let here = cwd.display().to_string();
        assert_eq!(found[1].1.cwd.as_deref(), Some(here.as_str()));
        // Another machine: nothing from here.
        assert_eq!(found[2].1, Details::default());
        // Then the branch of the repository.
        let branch = Details {
            branch: Some("jump".into()),
            ..Details::default()
        };
        assert!(parts[1..].contains(&vec![(probes[0].pane, branch)]));
    }

    /// What [`probe`] hands over, part by part.
    fn parts(probes: &[Probe]) -> Vec<Vec<(PaneId, Details)>> {
        let mut parts = Vec::new();
        probe(probes, None, |part| parts.push(part));
        parts
    }

    #[test]
    fn each_directory_is_read_once_for_its_panes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = |name: &str, branch: &str| {
            let repo = dir.path().join(name);
            fs::create_dir_all(repo.join(".git")).unwrap();
            fs::write(repo.join(".git/HEAD"), format!("ref: refs/heads/{branch}")).unwrap();
            repo
        };
        let (a, b) = (repo("a", "one"), repo("b", "two"));
        let plain = dir.path().join("plain");
        fs::create_dir(&plain).unwrap();
        let pane = |dir: &Path| Probe {
            pane: PaneId::next(),
            pid: None,
            dir: Some(dir.to_owned()),
            remote: false,
        };
        let probes = [pane(&a), pane(&b), pane(&a), pane(&plain)];
        let parts = parts(&probes);
        let branch = |name: &str| Details {
            branch: Some(name.into()),
            ..Details::default()
        };
        assert_eq!(parts[0].len(), 4);
        assert_eq!(
            parts[1],
            [
                (probes[0].pane, branch("one")),
                (probes[2].pane, branch("one"))
            ]
        );
        assert_eq!(parts[1..].len(), 2, "no branch, nothing handed over");
        assert_eq!(parts[2], [(probes[1].pane, branch("two"))]);
    }

    #[test]
    fn only_so_many_directories_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let probes: Vec<_> = (0..MAX_DIRS + 3)
            .map(|i| {
                let repo = dir.path().join(format!("r{i}"));
                fs::create_dir_all(repo.join(".git")).unwrap();
                fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
                Probe {
                    pane: PaneId::next(),
                    pid: None,
                    dir: Some(repo),
                    remote: false,
                }
            })
            .collect();
        assert_eq!(parts(&probes).len(), 1 + MAX_DIRS);
    }

    #[test]
    fn gone_processes_leave_nothing() {
        let probes = [Probe {
            pane: PaneId::next(),
            pid: Some(u32::MAX - 1),
            dir: None,
            remote: false,
        }];
        assert_eq!(parts(&probes), [[(probes[0].pane, Details::default())]]);
    }
}
