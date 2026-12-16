//! The image viewer in the `meltty` binary: `meltty icat …`, and the
//! `icat` and `imgcat` links to the binary, run as processes.

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use meltty_term::graphics::ImageDraw;
use meltty_term::{TermConfig, TermEvent, TermSize, Terminal};

/// A fresh directory for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("meltty-icat-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

/// `icat` and `imgcat` links to the binary in `dir`, as packages make them.
fn links(dir: &Path) -> (PathBuf, PathBuf) {
    let make = |name: &str| {
        let link = dir.join(name);
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_meltty"), &link).expect("symlink");
        link
    };
    (make("icat"), make("imgcat"))
}

/// A `width`×`height` PNG file, a red-green gradient.
fn png_file(path: &Path, width: u32, height: u32) {
    let file = std::io::BufWriter::new(File::create(path).expect("png file"));
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    let mut data = Vec::new();
    for y in 0..height {
        for x in 0..width {
            data.extend_from_slice(&[(x * 255 / width) as u8, (y * 255 / height) as u8, 80, 255]);
        }
    }
    writer.write_image_data(&data).expect("png data");
}

/// A command without a controlling terminal: its own session, like a
/// program started by a service or over a pipe.
fn detached(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("TMUX");
    // SAFETY: `setsid` is async-signal-safe; nothing else runs between
    // fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd
}

/// Wait for `child`, failing the test when it takes longer than `limit`
/// (it hangs): its status, stdout and stderr.
fn finish(mut child: Child, limit: Duration) -> (i32, Vec<u8>, String) {
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        })
    };
    let stdout = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let stdout = stdout.join().expect("stdout");
    let stderr = String::from_utf8_lossy(&stderr.join().expect("stderr")).into_owned();
    let code = status.code().unwrap_or_else(|| {
        panic!("killed by signal {:?}: {stderr}", status.signal());
    });
    (code, stdout, stderr)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn subcommand_and_links_print_their_help() {
    let dir = scratch("help");
    let (icat, imgcat) = links(&dir);
    let meltty = Path::new(env!("CARGO_BIN_EXE_meltty"));
    for (program, args, expected) in [
        (meltty, &["icat", "--help"][..], "usage: icat"),
        (meltty, &["imgcat", "--help"][..], "usage: imgcat"),
        (&icat, &["--help"][..], "usage: icat"),
        (&imgcat, &["-h"][..], "usage: imgcat"),
    ] {
        let child = detached(program).args(args).spawn().expect("spawn");
        let (status, out, err) = finish(child, Duration::from_secs(10));
        assert_eq!(status, 0, "{args:?}: {err}");
        assert!(text(&out).starts_with(expected), "{args:?}: {}", text(&out));
    }
    // The terminal's own help points at the viewer.
    let child = detached(meltty).arg("--help").spawn().expect("spawn");
    let (_, out, _) = finish(child, Duration::from_secs(10));
    assert!(text(&out).contains("meltty icat"));
    // Unknown options are usage errors, for each name.
    let child = detached(&imgcat).arg("--bogus").spawn().expect("spawn");
    let (status, _, err) = finish(child, Duration::from_secs(10));
    assert_eq!(status, 2);
    assert!(err.contains("usage: imgcat"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_a_terminal_images_go_in_the_output_and_nothing_hangs() {
    let dir = scratch("detached");
    let (icat, imgcat) = links(&dir);
    let image = dir.join("small.png");
    png_file(&image, 40, 30);
    // Nothing to ask: no support detected, at once.
    let child = detached(&icat)
        .arg("--detect-support")
        .spawn()
        .expect("spawn");
    let started = Instant::now();
    let (status, _, _) = finish(child, Duration::from_secs(10));
    assert_eq!(status, 1);
    assert!(started.elapsed() < Duration::from_secs(5));
    // To a pipe the image is in the escape codes, as the PNG it is.
    let child = detached(&icat).arg(&image).spawn().expect("spawn");
    let (status, out, err) = finish(child, Duration::from_secs(10));
    assert_eq!(status, 0, "{err}");
    let s = text(&out);
    assert!(
        s.starts_with("\r\x1b[38C\x1b_Ga=T,"),
        "centred in 80 columns: {s:?}"
    );
    assert!(s.contains("f=100") && s.contains(";iVBORw0KGgo"), "{s:?}");
    assert!(!s.contains("t=f") && !s.contains("t=t") && !s.contains("t=s"));
    // Standard input, through imgcat.
    let child = detached(&imgcat)
        .stdin(File::open(&image).expect("image"))
        .spawn()
        .expect("spawn");
    let (status, out, err) = finish(child, Duration::from_secs(10));
    assert_eq!(status, 0, "{err}");
    assert!(text(&out).contains("a=T,"));
    // Missing files are reported.
    let child = detached(&icat)
        .arg(dir.join("missing.png"))
        .spawn()
        .expect("spawn");
    let (status, _, err) = finish(child, Duration::from_secs(10));
    assert_eq!(status, 1);
    assert!(err.contains("missing.png"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pseudo-terminal of 80×24 cells of 10×20 pixels: (master, slave).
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

/// Run `program args` in a pseudo-terminal it controls, as a shell in
/// meltty runs it.
fn spawn_in(slave: &OwnedFd, program: &Path, args: &[&str]) -> Child {
    spawn_in_reading(slave, program, args, None)
}

/// [`spawn_in`] with standard input from `stdin` instead of the
/// terminal (`icat … < file`).
fn spawn_in_reading(
    slave: &OwnedFd,
    program: &Path,
    args: &[&str],
    stdin: Option<std::fs::File>,
) -> Child {
    let stdio = || Stdio::from(slave.try_clone().expect("dup"));
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(stdin.map_or_else(stdio, Stdio::from))
        .stdout(stdio())
        .stderr(stdio())
        .env_remove("TMUX");
    // SAFETY: `setsid` and `ioctl` are async-signal-safe; stdout is the
    // slave by then, which becomes the controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            #[allow(clippy::useless_conversion)] // u64 on macOS, i32/u64 on Linux.
            libc::ioctl(1, libc::TIOCSCTTY.into(), 0);
            Ok(())
        });
    }
    cmd.spawn().expect("spawn")
}

/// Read the pseudo-terminal's output into meltty's terminal until the
/// other side closes (or 20 s pass); `answer` writes its replies back.
fn terminal(master: OwnedFd, answer: bool) -> JoinHandle<(Terminal, Vec<u8>)> {
    std::thread::spawn(move || {
        let size = TermSize {
            cols: 80,
            rows: 24,
            cell_width: 10,
            cell_height: 20,
        };
        let mut term = Terminal::new(size, TermConfig::default());
        let mut seen = Vec::new();
        let fd = master.as_raw_fd();
        let mut buf = [0u8; 65536];
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            // SAFETY: reading into a valid buffer from an open descriptor.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            let Ok(n @ 1..) = usize::try_from(n) else {
                break; // Closed (EIO on Linux, 0 on macOS).
            };
            seen.extend_from_slice(&buf[..n]);
            term.advance(&buf[..n]);
            let replies: Vec<_> = term.drain_events().collect();
            for event in replies {
                if let (true, TermEvent::PtyWrite(reply)) = (answer, event) {
                    // SAFETY: writing a valid buffer to an open descriptor.
                    unsafe { libc::write(fd, reply.as_ptr().cast(), reply.len()) };
                }
            }
        }
        (term, seen)
    })
}

fn draws(term: &mut Terminal) -> Vec<ImageDraw> {
    let mut out = Vec::new();
    term.image_draws(Instant::now(), &mut out);
    out
}

#[test]
fn meltty_answers_and_shows_the_image() {
    let dir = scratch("pty");
    let (icat, _) = links(&dir);
    let image = dir.join("photo.png");
    png_file(&image, 200, 100);
    let (master, slave) = pty();
    let reader = terminal(master, true);
    let child = spawn_in(
        &slave,
        &icat,
        &["--align=left", image.to_str().expect("UTF-8")],
    );
    drop(slave);
    let (status, _, _) = finish(child, Duration::from_secs(20));
    let (mut term, seen) = reader.join().expect("terminal");
    let seen = text(&seen);
    assert_eq!(status, 0, "{seen:?}");
    assert!(seen.contains("a=q,"), "asked first");
    assert!(seen.contains(",t=f,"), "sent the file's path: {seen:?}");
    let d = draws(&mut term);
    assert_eq!(d.len(), 1, "{seen:?}");
    assert_eq!((d[0].dst.x, d[0].dst.y), (0.0, 0.0));
    assert_eq!((d[0].dst.width, d[0].dst.height), (200.0, 100.0));
    assert_eq!((term.cursor().row, term.cursor().col), (5, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `icat /dev/stdin < file`: on macOS the path resolves into `/dev/fd`,
/// which terminals do not read from, so the image goes another way.
#[test]
fn an_image_read_through_dev_stdin_is_shown() {
    let dir = scratch("dev-stdin");
    let (icat, _) = links(&dir);
    let image = dir.join("photo.png");
    png_file(&image, 200, 100);
    let (master, slave) = pty();
    let reader = terminal(master, true);
    let stdin = std::fs::File::open(&image).expect("open");
    let child = spawn_in_reading(&slave, &icat, &["--align=left", "/dev/stdin"], Some(stdin));
    drop(slave);
    let (status, _, _) = finish(child, Duration::from_secs(20));
    let (mut term, seen) = reader.join().expect("terminal");
    let seen = text(&seen);
    assert_eq!(status, 0, "{seen:?}");
    assert!(!seen.contains("/dev/"), "no path in /dev sent: {seen:?}");
    let d = draws(&mut term);
    assert_eq!(d.len(), 1, "{seen:?}");
    assert_eq!((d[0].dst.width, d[0].dst.height), (200.0, 100.0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn silent_terminal_is_waited_for_briefly() {
    let dir = scratch("silent");
    let (icat, _) = links(&dir);
    let image = dir.join("photo.png");
    png_file(&image, 20, 20);
    let (master, slave) = pty();
    let reader = terminal(master, false);
    let started = Instant::now();
    let child = spawn_in(
        &slave,
        &icat,
        &["--detection-timeout=0.3", image.to_str().expect("UTF-8")],
    );
    drop(slave);
    let (status, _, _) = finish(child, Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(5));
    let (mut term, seen) = reader.join().expect("terminal");
    let seen = text(&seen);
    assert_eq!(status, 0, "{seen:?}");
    assert!(seen.contains("did not answer"), "{seen:?}");
    // Tried anyway, in the escape codes: meltty shows it.
    assert!(!seen.contains(",t=f,"));
    assert_eq!(draws(&mut term).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The `meltty` binary installed under `prefix` as `mise run install`
/// does: `bin/meltty` (a copy of the build) and the
/// links `lib/meltty/bin/{icat,imgcat}`. Returns the binary and the links'
/// directory.
fn install(prefix: &Path) -> (PathBuf, PathBuf) {
    let bin = prefix.join("bin");
    let links = prefix.join("lib/meltty/bin");
    std::fs::create_dir_all(&bin).expect("bin");
    std::fs::create_dir_all(&links).expect("lib/meltty/bin");
    let exe = bin.join("meltty");
    // A copy (a clone on APFS), not a hard link: on macOS, running one
    // file under two paths while one of them is removed (the scratch
    // directories of tests running in parallel) gets processes killed
    // with SIGKILL now and then.
    std::fs::copy(env!("CARGO_BIN_EXE_meltty"), &exe).expect("copy of meltty");
    for name in ["icat", "imgcat"] {
        std::os::unix::fs::symlink("../../../bin/meltty", links.join(name)).expect("symlink");
    }
    (exe, links.canonicalize().expect("links"))
}

/// Run `command`, a copy made by [`install`], and again while Linux says
/// the file is busy: a test thread that forks while another one writes
/// its copy leaves that copy open for writing in the child until the
/// child execs, and running the copy then fails with ETXTBSY.
fn output_of_copy(command: &mut Command) -> std::process::Output {
    let mut tries = 0;
    loop {
        match command.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 100 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result.expect("running meltty"),
        }
    }
}

/// Run `meltty --snapshot` with `PATH` set to `path`; `None` (skip) on
/// machines without a GPU.
fn snapshot(exe: &Path, path: &str, out: &Path, args: &[&str]) -> Option<()> {
    let missing = out.with_file_name("missing.toml");
    let mut command = Command::new(exe);
    command
        .arg("--config")
        .arg(&missing)
        .arg("--snapshot")
        .arg(out)
        .args(args)
        .env("PATH", path)
        .env("RUST_LOG", "warn")
        .env_remove("TMUX");
    let output = output_of_copy(&mut command);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() && stderr.contains("adapter") {
        eprintln!("skipping: {stderr}");
        return None;
    }
    assert!(output.status.success(), "meltty failed: {stderr}");
    Some(())
}

#[test]
fn programs_in_meltty_find_the_viewer_after_their_own() {
    let dir = scratch("path");
    let (exe, links) = install(&dir.join("prefix"));
    let report = dir.join("report");
    let script = format!(
        "{{ command -v icat; command -v imgcat; printf '%s\\n' \"$PATH\"; }} > '{}'",
        report.display()
    );
    let run = |path: &str| {
        let _ = std::fs::remove_file(&report);
        let args = ["--size", "20x4", "-e", "/bin/sh", "-c", &script];
        snapshot(&exe, path, &dir.join("out.png"), &args)?;
        let text = std::fs::read_to_string(&report).expect("report");
        Some(text.lines().map(str::to_owned).collect::<Vec<_>>())
    };
    let Some(lines) = run("/usr/bin:/bin") else {
        return;
    };
    let icat = links.join("icat").display().to_string();
    let imgcat = links.join("imgcat").display().to_string();
    assert_eq!(lines[0], icat);
    assert_eq!(lines[1], imgcat);
    assert_eq!(
        lines[2],
        format!("/usr/bin:/bin:{}", links.display()),
        "appended"
    );
    // A program of the user's own with the same name wins.
    let own = dir.join("own");
    std::fs::create_dir_all(&own).expect("own bin");
    std::fs::write(own.join("icat"), "#!/bin/sh\n").expect("own icat");
    std::fs::set_permissions(
        own.join("icat"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("chmod");
    let lines = run(&format!("{}:/usr/bin:/bin", own.display())).expect("snapshot");
    assert_eq!(lines[0], own.join("icat").display().to_string());
    assert_eq!(lines[1], imgcat);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn snapshot_of_icat_by_name() {
    let dir = scratch("snapshot");
    let (exe, _) = install(&dir.join("prefix"));
    let image = dir.join("photo.png");
    png_file(&image, 160, 80);
    let out = dir.join("out.png");
    let args = [
        "--size",
        "40x10",
        "-e",
        "icat",
        "--align=left",
        image.to_str().expect("UTF-8"),
    ];
    if snapshot(&exe, "/usr/bin:/bin", &out, &args).is_none() {
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&out).expect("png")));
    let mut reader = decoder.read_info().expect("png header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("png size")];
    let info = reader.next_frame(&mut pixels).expect("png data");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    // The gradient's blue is 80 everywhere: count those pixels.
    let (px, _) = pixels[..info.buffer_size()].as_chunks::<4>();
    let shown = px.iter().filter(|p| p[2] == 80 && p[3] == 255).count();
    // Drawn pixel for pixel: the terminal's pixels are the device's.
    assert!(shown >= 160 * 80 * 9 / 10, "{shown} image pixels");
    let _ = std::fs::remove_dir_all(&dir);
}
