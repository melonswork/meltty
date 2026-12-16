//! Foreground process lookups: what runs in the terminal and where.

mod common;

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use common::{Session, TIMEOUT, sh, sh_options, spawn};
use meltty_pty::{Program, SpawnOptions, parent_pid, process_args, process_cwd, process_name};

/// Polls until `f` returns `Some`.
fn eventually<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "condition never became true");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Waits until a job (not the shell) holds the foreground.
fn foreground_job(s: &Session) -> u32 {
    eventually(|| s.pty().foreground_job())
}

#[test]
fn idle_shell_is_in_the_foreground() {
    let s = sh("stty -echo; printf READY; read _");
    s.wait_for("READY");
    let pid = s.pty().child_pid();
    assert_eq!(s.pty().foreground_pid(), Some(pid));
    assert_eq!(s.pty().shell_pid(), Some(pid));
    assert_eq!(s.pty().foreground_job(), None);
}

#[test]
fn job_in_the_foreground_is_reported() {
    // `set -m` turns on job control: `sleep` runs in its own process group,
    // which the shell puts in the foreground.
    let s = sh("set -m; sleep 30");
    let job = foreground_job(&s);
    assert_ne!(job, s.pty().child_pid());
    assert_eq!(s.pty().foreground_pid(), Some(job));
    assert_eq!(
        eventually(|| process_name(job).filter(|n| n == "sleep")),
        "sleep"
    );
    assert_eq!(parent_pid(job), Some(s.pty().child_pid()));
}

#[test]
fn the_foreground_job_shows_its_arguments() {
    let s = sh("set -m; sleep 31");
    let job = foreground_job(&s);
    let args = eventually(|| process_args(job).filter(|a| a.first().is_some_and(|a| a == "sleep")));
    assert_eq!(args, ["sleep", "31"]);
    let shell = process_args(s.pty().child_pid()).expect("the shell's");
    assert!(shell.iter().any(|a| a.contains("sleep 31")), "{shell:?}");
}

#[test]
fn current_dir_follows_the_foreground_process() {
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let options = SpawnOptions {
        cwd: Some(dir.clone()),
        ..sh_options("set -m; stty -echo; printf READY; read _; cd /; sleep 30")
    };
    let s = spawn(&options);
    s.wait_for("READY");
    // The shell itself, waiting in `read`.
    assert_eq!(s.pty().current_dir().unwrap().canonicalize().unwrap(), dir);
    assert_eq!(
        process_cwd(s.pty().child_pid())
            .unwrap()
            .canonicalize()
            .unwrap(),
        dir
    );
    s.pty().write("\n");
    // Then `sleep`, started after `cd /`.
    foreground_job(&s);
    assert_eq!(s.pty().current_dir(), Some(PathBuf::from("/")));
}

#[test]
fn foreground_is_gone_after_the_session_ends() {
    let s = sh("exit 0");
    s.wait_exit();
    eventually(|| s.pty().foreground_pid().is_none().then_some(()));
    assert_eq!(s.pty().foreground_job(), None);
}

#[test]
fn login_shell_is_found_behind_login() {
    let options = SpawnOptions {
        program: Program::Shell("/bin/sh".into()),
        ..SpawnOptions::default()
    };
    let s = spawn(&options);
    s.pty().write("stty -echo; printf 'READY\\n'; read _\n");
    s.wait_for("READY\r\n");
    let shell = s.pty().shell_pid().unwrap();
    if cfg!(target_os = "macos") {
        // login(1) forks the shell and waits for it.
        assert_ne!(shell, s.pty().child_pid());
        assert_eq!(parent_pid(shell), Some(s.pty().child_pid()));
        assert_eq!(process_name(s.pty().child_pid()).as_deref(), Some("login"));
    } else {
        assert_eq!(shell, s.pty().child_pid());
    }
    // Waiting at the prompt (here: in `read`) is not a running job.
    assert_eq!(s.pty().foreground_job(), None);
}
