//! The git branch a directory is on, for the jump-to-session picker: read
//! from the repository's `HEAD` file, without running git.
//!
//! The directory and its parents (at most [`MAX_DEPTH`]) are looked at for
//! `.git`: a directory, or a file pointing to one (`gitdir: …`, as linked
//! worktrees and submodules have). Its `HEAD` names the branch
//! (`ref: refs/heads/main`) or, detached, a commit. Only regular files
//! are read, opened without waiting (a FIFO named `.git` or `HEAD`, which
//! the directory a shell reports can hold, would wait for a writer
//! forever), up to [`MAX_FILE`] bytes; anything unexpected is no branch.
//! This touches the file system, so it runs off the window's thread.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::state_file::open_regular;

/// Most directories looked at, the starting one and its parents.
pub const MAX_DEPTH: usize = 64;

/// Most bytes read of a `HEAD` or `.git` file.
pub const MAX_FILE: u64 = 4096;

/// Longest branch name kept, in characters.
const MAX_NAME: usize = 100;

/// Hex digits shown of a detached HEAD's commit.
const SHORT_COMMIT: usize = 7;

/// The branch checked out in the git repository `dir` is in: what `HEAD`
/// points to (`main`, `feature/x`), or the first digits of the commit
/// when it is detached. `None` outside a repository and for anything
/// unreadable or odd.
pub fn branch(dir: &Path) -> Option<String> {
    parse_head(&read_capped(&git_dir(dir)?.join("HEAD"))?)
}

/// The git directory of the repository `dir` is in.
fn git_dir(dir: &Path) -> Option<PathBuf> {
    for dir in dir.ancestors().take(MAX_DEPTH) {
        let dot_git = dir.join(".git");
        let Ok(meta) = fs::metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            return Some(dot_git);
        }
        // A linked worktree's or a submodule's `.git` file; nothing else
        // (a FIFO, a socket, a device) is a repository.
        if !meta.is_file() {
            return None;
        }
        let text = read_capped(&dot_git)?;
        let target = text.trim().strip_prefix("gitdir:")?.trim();
        return (!target.is_empty()).then(|| dir.join(target));
    }
    None
}

/// The text of the file at `path`, if it is a regular file of UTF-8 and
/// at most [`MAX_FILE`] bytes.
fn read_capped(path: &Path) -> Option<String> {
    let file = open_regular(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// The branch in a `HEAD` file's text.
fn parse_head(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(name) = head.strip_prefix("ref:") {
        let name = name.trim();
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let fine = !name.is_empty() && !name.chars().any(|c| c.is_control() || c.is_whitespace());
        return fine.then(|| name.chars().take(MAX_NAME).collect());
    }
    let commit = head.len() >= SHORT_COMMIT && head.bytes().all(|b| b.is_ascii_hexdigit());
    commit.then(|| head[..SHORT_COMMIT].to_ascii_lowercase())
}

/// Branches looked up for one listing: each directory once, at most
/// [`BranchCache::MAX`] of them.
#[derive(Debug, Default)]
pub struct BranchCache {
    branches: HashMap<PathBuf, Option<String>>,
}

impl BranchCache {
    /// Most directories looked up; others have no branch.
    pub const MAX: usize = 64;

    /// The branch of `dir` ([`branch`]), looked up the first time.
    pub fn get(&mut self, dir: &Path) -> Option<String> {
        if let Some(branch) = self.branches.get(dir) {
            return branch.clone();
        }
        if self.branches.len() >= Self::MAX {
            return None;
        }
        let found = branch(dir);
        self.branches.insert(dir.to_path_buf(), found.clone());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_branch_head_points_to() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        write(&repo.join(".git/HEAD"), "ref: refs/heads/main\n");
        assert_eq!(branch(&repo).as_deref(), Some("main"));
        // From deep inside, through the parents.
        let deep = repo.join("src/a/b");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(branch(&deep).as_deref(), Some("main"));
        write(&repo.join(".git/HEAD"), "ref: refs/heads/feature/jump\n");
        assert_eq!(branch(&deep).as_deref(), Some("feature/jump"));
    }

    #[test]
    fn a_detached_head_shows_its_commit() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &dir.path().join(".git/HEAD"),
            "0123456789ABCDEF0123456789abcdef01234567\n",
        );
        assert_eq!(branch(dir.path()).as_deref(), Some("0123456"));
    }

    #[test]
    fn worktrees_and_submodules_point_to_their_git_dir() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        write(&main.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(
            &main.join(".git/worktrees/wt/HEAD"),
            "ref: refs/heads/wt-branch\n",
        );
        // Relative, as `git worktree add --relative-paths` writes it.
        let wt = dir.path().join("wt");
        write(&wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n");
        fs::create_dir_all(wt.join("x/y")).unwrap();
        assert_eq!(branch(&wt.join("x/y")).as_deref(), Some("wt-branch"));
        // Absolute.
        let abs = main.join(".git/worktrees/wt");
        write(&wt.join(".git"), &format!("gitdir: {}", abs.display()));
        assert_eq!(branch(&wt).as_deref(), Some("wt-branch"));
        // Pointing nowhere.
        write(&wt.join(".git"), "gitdir: ../gone/.git\n");
        assert_eq!(branch(&wt), None);
        write(&wt.join(".git"), "not a git file\n");
        assert_eq!(branch(&wt), None);
    }

    #[test]
    fn nothing_outside_a_repository_or_for_odd_files() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        // The temporary directory is not in a repository (unless the
        // system's is: then this only checks there is no panic).
        let _ = branch(&plain);
        assert_eq!(branch(&dir.path().join("missing")), None);
        let repo = dir.path().join("repo");
        for head in [
            "",
            "ref:",
            "ref: refs/heads/a b",
            "ref: refs/heads/\x1b[31m",
            "abc",
            "zzzzzzzzzz",
        ] {
            write(&repo.join(".git/HEAD"), head);
            assert_eq!(branch(&repo), None, "{head:?}");
        }
        // Too big to be a HEAD file.
        write(
            &repo.join(".git/HEAD"),
            &format!("ref: refs/heads/{}", "a".repeat(5000)),
        );
        assert_eq!(branch(&repo), None);
        // Long names are cut.
        write(
            &repo.join(".git/HEAD"),
            &format!("ref: refs/heads/{}", "a".repeat(300)),
        );
        assert_eq!(branch(&repo).map(|b| b.len()), Some(MAX_NAME));
        // Not UTF-8.
        fs::write(repo.join(".git/HEAD"), b"ref: refs/heads/\xff\n").unwrap();
        assert_eq!(branch(&repo), None);
        // Other refs show as they are.
        write(&repo.join(".git/HEAD"), "ref: refs/remotes/origin/main");
        assert_eq!(branch(&repo).as_deref(), Some("refs/remotes/origin/main"));
    }

    /// Make a FIFO at `path`.
    fn mkfifo(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// [`branch`] of `dir`, failing the test instead of hanging it when
    /// the lookup waits.
    fn branch_in_time(dir: &Path) -> Option<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = dir.to_owned();
        std::thread::spawn(move || tx.send(branch(&dir)));
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("the lookup waits")
    }

    #[test]
    fn fifos_are_never_opened() {
        let dir = tempfile::tempdir().unwrap();
        // A FIFO for a worktree's `.git` file.
        let fifo_git = dir.path().join("fifo-git");
        mkfifo(&fifo_git.join(".git"));
        assert_eq!(branch_in_time(&fifo_git), None);
        // A FIFO for `HEAD`.
        let fifo_head = dir.path().join("fifo-head");
        mkfifo(&fifo_head.join(".git/HEAD"));
        assert_eq!(branch_in_time(&fifo_head.join("src")), None);
        // A `.git` file pointing to a directory whose `HEAD` is one.
        let linked = dir.path().join("linked");
        write(&linked.join(".git"), "gitdir: ../fifo-head/.git\n");
        assert_eq!(branch_in_time(&linked), None);
    }

    #[test]
    fn only_so_many_parents_are_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join(".git/HEAD"), "ref: refs/heads/main\n");
        let mut deep = dir.path().to_path_buf();
        for _ in 0..MAX_DEPTH - 1 {
            deep.push("d");
        }
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(branch(&deep).as_deref(), Some("main"), "the last looked at");
        deep.push("d");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(branch(&deep), None, "too deep");
    }

    #[test]
    fn the_cache_looks_each_directory_up_once() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        write(&repo.join(".git/HEAD"), "ref: refs/heads/main\n");
        let mut cache = BranchCache::default();
        assert_eq!(cache.get(&repo).as_deref(), Some("main"));
        write(&repo.join(".git/HEAD"), "ref: refs/heads/other\n");
        assert_eq!(cache.get(&repo).as_deref(), Some("main"), "cached");
        for i in 0..BranchCache::MAX {
            cache.get(&dir.path().join(format!("none-{i}")));
        }
        assert_eq!(cache.get(&repo).as_deref(), Some("main"));
        assert_eq!(cache.get(&dir.path().join("x")), None, "full");
    }
}
