//! `mise run install` on macOS: `packaging/macos/make-app` makes meltty.app
//! around the test build, as `mise run bundle` does, and
//! `packaging/macos/install-app` installs it into scratch directories
//! (never `/Applications` or `~/.local/bin`), with a stand-in for
//! Launch Services' `lsregister`.
#![cfg(target_os = "macos")]

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

/// A script of `packaging/macos`.
fn packaging(script: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/macos")
        .join(script)
}

/// A scratch directory for one test, with the install's `Applications`
/// and `bin` in it and the stand-in for `lsregister`, removed at the
/// end.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Scratch {
        let tmp = std::env::temp_dir().canonicalize().expect("temp dir");
        let dir = tmp.join(format!("meltty-install-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let lsregister = dir.join("lsregister");
        std::fs::write(
            &lsregister,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$(dirname \"$0\")/registered\"\n",
        )
        .expect("lsregister");
        chmod(&lsregister, 0o755);
        Scratch { dir }
    }

    fn appdir(&self) -> PathBuf {
        self.dir.join("Applications")
    }

    fn bindir(&self) -> PathBuf {
        self.dir.join("bin")
    }

    /// The installed app.
    fn app(&self) -> PathBuf {
        self.appdir().join("meltty.app")
    }

    /// Its binary.
    fn exe(&self) -> PathBuf {
        self.app().join("Contents/MacOS/meltty")
    }

    /// meltty.app around the test build, as `mise run bundle` makes it.
    fn bundle(&self) -> PathBuf {
        let app = self.dir.join("build/meltty.app");
        let status = Command::new(packaging("make-app"))
            .arg(env!("CARGO_BIN_EXE_meltty"))
            .arg(env!("CARGO_PKG_VERSION"))
            .arg(&app)
            .status()
            .expect("make-app");
        assert!(status.success(), "make-app: {status}");
        app
    }

    /// Install `app` with `install-app`, `path` the `PATH` it sees.
    fn install_with_path(&self, app: &Path, path: &str) -> Output {
        Command::new(packaging("install-app"))
            .arg(app)
            .env("APPDIR", self.appdir())
            .env("BINDIR", self.bindir())
            .env("LSREGISTER", self.dir.join("lsregister"))
            .env("PATH", path)
            .output()
            .expect("install-app")
    }

    /// Install `app`, with `BINDIR` on `PATH`; it must succeed.
    fn install(&self, app: &Path) -> String {
        let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.bindir().display());
        let out = self.install_with_path(app, &path);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "install-app: {stdout}{stderr}");
        assert!(!stderr.contains("install:"), "{stderr}");
        stdout
    }

    /// What `lsregister` was called with, a line per call.
    fn registered(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("registered")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// The names in `APPDIR`.
    fn applications(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.appdir())
            .expect("APPDIR")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Directories a test made read-only, the scratch one's included.
        let _ = Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(&self.dir)
            .status();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode))
        .expect("chmod");
}

/// Whether the bundle's signature holds, as Gatekeeper checks it.
fn signature_holds(app: &Path) -> bool {
    Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(app)
        .status()
        .expect("codesign")
        .success()
}

/// What `program --version` prints.
fn version(program: &Path) -> String {
    let out = Command::new(program)
        .arg("--version")
        .output()
        .expect("running the installed meltty");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn installs_the_bundle_and_links_meltty() {
    let s = Scratch::new("fresh");
    let built = s.bundle();
    let stdout = s.install(&built);
    assert!(
        stdout.contains(&format!("installed {}", s.app().display())),
        "{stdout}"
    );
    assert_eq!(s.applications(), ["meltty.app"], "nothing left beside it");
    // The links in the bundle stay links, and the signature holds.
    let icat = s.app().join("Contents/Resources/bin/icat");
    assert_eq!(
        std::fs::read_link(&icat).expect("icat is a link"),
        Path::new("../../MacOS/meltty")
    );
    assert!(signature_holds(&s.app()));
    // The documents Help opens ship in it.
    for doc in ["README.md", "docs/CONFIG.md", "docs/FEATURES.md"] {
        let file = s.app().join("Contents/Resources/doc").join(doc);
        assert!(file.is_file(), "{}", file.display());
    }
    let expected = format!("meltty {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(version(&s.exe()), expected);
    // Shells run it through BINDIR/meltty, the viewer through the
    // bundle's own links.
    let link = s.bindir().join("meltty");
    assert_eq!(std::fs::read_link(&link).expect("a link"), s.exe());
    assert_eq!(version(&link), expected);
    let help = Command::new(&icat).arg("--help").output().expect("icat");
    assert!(String::from_utf8_lossy(&help.stdout).starts_with("usage: icat"));
    assert_eq!(s.registered(), [format!("-f {}", s.app().display())]);
}

/// A pseudo-terminal: (master, slave).
fn pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (-1, -1);
    let ws = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 800,
        ws_ypixel: 480,
    };
    // SAFETY: `openpty` writes two descriptors; the name and modes may be
    // null, the size points to a valid winsize.
    let r = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            (&ws as *const libc::winsize).cast_mut(),
        )
    };
    assert_eq!(r, 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: both descriptors were just opened and are owned here.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

/// The installed `icat` waiting for a terminal that never answers: a
/// program running the installed binary, as a meltty window would. Returns
/// once it asked, with the terminal's side of the pseudo-terminal.
fn waiting_icat(s: &Scratch) -> (Child, OwnedFd) {
    let (master, slave) = pty();
    let stdio = || Stdio::from(slave.try_clone().expect("dup"));
    let mut cmd = Command::new(s.app().join("Contents/Resources/bin/icat"));
    cmd.args(["--detect-support", "--detection-timeout=60"])
        .stdin(stdio())
        .stdout(stdio())
        .stderr(stdio())
        .env_remove("TMUX");
    // SAFETY: `setsid` and `ioctl` are async-signal-safe; stdout is the
    // slave by then, which becomes the controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            libc::ioctl(1, libc::TIOCSCTTY.into(), 0);
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("icat");
    // Only the terminal's side stays open here, so the read ends if icat
    // does.
    drop(cmd);
    drop(slave);
    let mut buf = [0u8; 256];
    // SAFETY: reading into a valid buffer from an open descriptor.
    let n = unsafe { libc::read(master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    assert!(n > 0, "icat asked nothing: {:?}", child.try_wait());
    (child, master)
}

#[test]
fn reinstalling_replaces_the_copy_while_it_runs() {
    let s = Scratch::new("again");
    let built = s.bundle();
    s.install(&built);
    let stale = s.app().join("Contents/Resources/stale");
    std::fs::write(&stale, "from the copy before").expect("stale file");
    let (mut running, terminal) = waiting_icat(&s);

    let stdout = s.install(&built);
    assert!(!stale.exists(), "the old copy is gone");
    assert_eq!(s.applications(), ["meltty.app"], "nothing left beside it");
    assert!(signature_holds(&s.app()));
    assert!(version(&s.exe()).starts_with("meltty "));
    assert_eq!(s.registered().len(), 2);
    assert!(
        stdout.contains("keep the old version until meltty is quit"),
        "{stdout}"
    );
    // Still running the old binary: not killed, by the install or by
    // macOS for running a file that changed.
    assert!(running.try_wait().expect("icat").is_none(), "icat ended");
    running.kill().expect("kill");
    // Closed first: a terminal's last close waits until what was written
    // to it is read.
    drop(terminal);
    let status = running.wait().expect("icat");
    assert_eq!(status.signal(), Some(libc::SIGKILL), "ended by the test");
    let stdout = s.install(&built);
    assert!(!stdout.contains("is running"), "{stdout}");
}

#[test]
fn a_file_of_the_users_in_bindir_is_left_alone() {
    let s = Scratch::new("bindir");
    let built = s.bundle();
    let link = s.bindir().join("meltty");
    std::fs::create_dir_all(s.bindir()).expect("bin");
    std::fs::write(&link, "#!/bin/sh\necho mine\n").expect("own meltty");
    let stdout = s.install(&built);
    assert!(
        stdout.contains(&format!("left {} alone", link.display())),
        "{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(&link).expect("own meltty"),
        "#!/bin/sh\necho mine\n"
    );
    // The hint replaces the file with the link.
    let hint = stdout
        .split("(ln -sf ")
        .nth(1)
        .and_then(|rest| rest.split(" replaces it)").next())
        .expect("a hint");
    let hint = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("ln -sf {hint}"))
        .status()
        .expect("ln");
    assert!(hint.success());
    assert_eq!(std::fs::read_link(&link).expect("a link"), s.exe());
    // A directory gets no hint: `ln -sf` would link inside it.
    std::fs::remove_file(&link).expect("rm");
    std::fs::create_dir(&link).expect("mkdir");
    let stdout = s.install(&built);
    assert!(
        stdout.contains(&format!("left {} alone: it is a directory", link.display())),
        "{stdout}"
    );
    assert!(!stdout.contains("ln -sf"), "{stdout}");
    assert_eq!(std::fs::read_dir(&link).expect("dir").count(), 0);
    std::fs::remove_dir(&link).expect("rmdir");
    // A link of the user's to something else stays too.
    std::os::unix::fs::symlink("/usr/bin/true", &link).expect("symlink");
    let stdout = s.install(&built);
    assert!(stdout.contains("left"), "{stdout}");
    assert_eq!(
        std::fs::read_link(&link).expect("link"),
        Path::new("/usr/bin/true")
    );
    // A link to a meltty.app elsewhere (an earlier APPDIR) is meltty's.
    std::fs::remove_file(&link).expect("rm");
    let elsewhere = "/nowhere/meltty.app/Contents/MacOS/meltty";
    std::os::unix::fs::symlink(elsewhere, &link).expect("symlink");
    let stdout = s.install(&built);
    assert!(
        stdout.contains(&format!("instead of {elsewhere}")),
        "{stdout}"
    );
    assert_eq!(std::fs::read_link(&link).expect("link"), s.exe());
    // BINDIR off PATH gets a note.
    let out = s.install_with_path(&built, "/usr/bin:/bin:/usr/sbin:/sbin");
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("is not on PATH"));
}

#[test]
fn an_old_copy_that_cannot_be_removed_never_stops_an_install() {
    // SAFETY: `geteuid` has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipping: root removes files from read-only directories");
        return;
    }
    let s = Scratch::new("stuck");
    let built = s.bundle();
    s.install(&built);
    // As if the installed copy had files of root's (an install with sudo).
    chmod(&s.app().join("Contents/MacOS"), 0o555);
    let path = "/usr/bin:/bin:/usr/sbin:/sbin";
    let out = s.install_with_path(&built, path);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("could not remove all of the old copy"),
        "{stderr}"
    );
    assert!(signature_holds(&s.app()));
    let names = s.applications();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names[0].starts_with(".meltty.app.old."), "{names:?}");
    assert_eq!(names[1], "meltty.app");
    let stuck = s.appdir().join(&names[0]);
    // It stays in the way of no install, and goes once it can.
    let out = s.install_with_path(&built, path);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("cannot remove {}", stuck.display())),
        "{stderr}"
    );
    assert!(signature_holds(&s.app()));
    assert_eq!(s.applications(), names, "only the copy that is stuck");
    chmod(&stuck.join("Contents/MacOS"), 0o755);
    s.install(&built);
    assert_eq!(s.applications(), ["meltty.app"], "nothing left beside it");
    assert_eq!(s.registered().len(), 4);
}

#[test]
fn under_sudo_the_link_in_bindir_is_left_to_the_user() {
    let s = Scratch::new("sudo");
    let built = s.bundle();
    // `id -u` says root, as under sudo (the rest runs as the test).
    let fake = s.dir.join("fake");
    std::fs::create_dir_all(&fake).expect("fake bin");
    std::fs::write(fake.join("id"), "#!/bin/sh\necho 0\n").expect("id");
    chmod(&fake.join("id"), 0o755);
    let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", fake.display());
    let out = Command::new(packaging("install-app"))
        .arg(&built)
        .env("APPDIR", s.appdir())
        .env("BINDIR", s.bindir())
        .env("LSREGISTER", s.dir.join("lsregister"))
        .env("PATH", path)
        .env("SUDO_USER", "someone")
        .output()
        .expect("install-app");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(signature_holds(&s.app()));
    assert!(
        stdout.contains("not linking") && stdout.contains("as someone, run  ln -s"),
        "{stdout}"
    );
    assert!(!s.bindir().exists(), "BINDIR is not made");
}

#[test]
fn a_failed_copy_keeps_the_installed_app() {
    // SAFETY: `geteuid` has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipping: root writes to read-only directories");
        return;
    }
    let s = Scratch::new("readonly");
    let built = s.bundle();
    s.install(&built);
    let inode = || {
        let meta = std::fs::metadata(s.exe()).expect("installed binary");
        std::os::unix::fs::MetadataExt::ino(&meta)
    };
    let before = inode();
    chmod(&s.appdir(), 0o555);
    let out = s.install_with_path(&built, "/usr/bin:/bin:/usr/sbin:/sbin");
    chmod(&s.appdir(), 0o755);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("nothing changed"), "{stderr}");
    assert!(stderr.contains("is not writable"), "{stderr}");
    // Advice that does not build as root in the checkout.
    assert!(
        stderr.contains("APPDIR=~/Applications mise run install"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("sudo {}", packaging("install-app").display())),
        "{stderr}"
    );
    assert_eq!(inode(), before, "the installed app is untouched");
    assert!(signature_holds(&s.app()));
    assert_eq!(s.applications(), ["meltty.app"], "nothing left beside it");
    assert_eq!(s.registered().len(), 1, "registered once");
}
