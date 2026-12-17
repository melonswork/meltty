//! The `meltty` binary's command line, run as a process.

use std::fs::File;
use std::path::PathBuf;
use std::process::{Command, Output};

fn meltty(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_meltty"))
        .args(args)
        .env("RUST_LOG", "warn")
        .output()
        .expect("running meltty")
}

fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("meltty-cli-{}-{name}", std::process::id()))
}

/// No configuration file, so the user's own does not change the output.
fn no_config() -> String {
    scratch("missing.toml").display().to_string()
}

#[test]
fn version_and_help() {
    let out = meltty(&["--version"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("meltty "));
    let out = meltty(&["--help"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--snapshot"));
}

#[test]
fn bad_arguments_exit_with_usage() {
    let out = meltty(&["--size", "10x10"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--snapshot"));
}

#[test]
fn print_default_config_parses() {
    let out = meltty(&["--print-default-config"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).expect("UTF-8");
    assert!(text.contains("[font]"));
}

#[test]
fn check_config_lists_every_problem() {
    let dir = std::env::temp_dir().join(format!("meltty-check-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("meltty.toml");
    std::fs::write(&file, "[font]\nsise = 14\n[window]\nopacity = 1.5\n").expect("write");
    let out = meltty(&["--check-config", "--config", file.to_str().expect("UTF-8")]);
    let text = String::from_utf8(out.stdout).expect("UTF-8");
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("unknown key `font.sise`"), "{text}");
    assert!(
        text.contains("window.opacity: 1.5 is out of range"),
        "{text}"
    );
    std::fs::write(&file, "[font]\nsize = 14\n").expect("write");
    let out = meltty(&["--check-config", "--config", file.to_str().expect("UTF-8")]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("no problems"));
    std::fs::remove_dir_all(&dir).ok();
}

/// Decode a PNG: (width, height, RGBA pixels).
fn read_png(path: &PathBuf) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(File::open(path).expect("png")));
    let mut reader = decoder.read_info().expect("png header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("png size")];
    let info = reader.next_frame(&mut pixels).expect("png data");
    pixels.truncate(info.buffer_size());
    (info.width, info.height, pixels)
}

/// Run a snapshot; `None` (skip) on machines without a GPU.
fn snapshot(name: &str, args: &[&str]) -> Option<(u32, u32, Vec<u8>)> {
    let out_path = scratch(name);
    let out_str = out_path.display().to_string();
    let config = no_config();
    let mut all = vec!["--config", &config, "--snapshot", &out_str];
    all.extend_from_slice(args);
    let out = meltty(&all);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && stderr.contains("adapter") {
        eprintln!("skipping: {stderr}");
        return None;
    }
    assert!(out.status.success(), "meltty failed: {stderr}");
    let png = read_png(&out_path);
    let _ = std::fs::remove_file(&out_path);
    Some(png)
}

/// Pixels in the image that are not the first (background) pixel.
fn ink(pixels: &[u8]) -> usize {
    let (px, _) = pixels.as_chunks::<4>();
    px.iter().filter(|p| **p != px[0]).count()
}

#[test]
fn snapshot_of_input_bytes() {
    let input = scratch("input.txt");
    std::fs::write(&input, b"\x1b[31mhello\x1b[0m\x1b[?25l").expect("input file");
    let empty = scratch("empty.txt");
    std::fs::write(&empty, b"\x1b[?25l").expect("input file");
    let input = input.display().to_string();
    let empty = empty.display().to_string();
    let Some((w, h, pixels)) = snapshot("input.png", &["--input", &input, "--size", "20x4"]) else {
        return;
    };
    assert!(w > 20 && h > 4, "{w}x{h}");
    assert!(ink(&pixels) > 50, "text drawn");
    let Some((w2, h2, blank)) = snapshot("empty.png", &["--input", &empty, "--size", "20x4"])
    else {
        return;
    };
    assert_eq!((w, h), (w2, h2));
    assert_eq!(ink(&blank), 0, "nothing drawn");
}

#[test]
fn snapshot_of_a_command() {
    let Some((_, _, pixels)) = snapshot(
        "command.png",
        &[
            "--size",
            "20x4",
            "--wait-ms",
            "5000",
            "-e",
            "printf",
            "hello",
        ],
    ) else {
        return;
    };
    assert!(ink(&pixels) > 50, "command output drawn");
}

#[test]
fn snapshot_of_a_split_layout() {
    let empty = scratch("layout.txt");
    std::fs::write(&empty, b"\x1b[?25l").expect("input file");
    let empty = empty.display().to_string();
    let args = ["--input", &empty, "--size", "40x10"];
    let Some((w, h, single)) = snapshot("single.png", &args) else {
        return;
    };
    let split = [&args[..], &["--snapshot-layout", "split_right"]].concat();
    let Some((w2, h2, pixels)) = snapshot("split.png", &split) else {
        return;
    };
    assert_eq!((w, h), (w2, h2), "the same window");
    assert_ne!(single, pixels);
    let (px, _) = pixels.as_chunks::<4>();
    let at = |x: u32, y: u32| px[(y * w + x) as usize];
    // The new pane on the right has the focus; the left one is dimmed.
    let (left, right) = (at(1, h - 2), at(w - 2, h - 2));
    assert_ne!(left, right, "inactive pane dimmed");
    // A divider: a column in neither pane's colour all the way down
    // (between the paddings).
    let divider = (w / 3..2 * w / 3).find(|&x| {
        let top = at(x, h / 4);
        top != left && top != right && (h / 4..3 * h / 4).all(|y| at(x, y) == top)
    });
    assert!(divider.is_some(), "no divider between the panes");

    let out = meltty(&["--snapshot", "x.png", "--snapshot-layout", "copy"]);
    assert_eq!(out.status.code(), Some(2), "not a layout action");
}

#[test]
fn snapshot_of_a_named_layout() {
    let config = scratch("layouts.toml");
    std::fs::write(
        &config,
        concat!(
            "[[layouts.dev.tabs]]\nsplit = \"right\"\npanes = [\n",
            "  { color = \"#ff0000\", command = [\"printf\", '\\033[?25l'], focus = true },\n",
            "  { size = 25, command = [\"true\"] },\n]\n",
            "[[layouts.dev.tabs]]\nname = \"two\"\ncommand = [\"true\"]\n",
        ),
    )
    .expect("config file");
    let config = config.display().to_string();
    let out_path = scratch("named.png");
    let out_str = out_path.display().to_string();
    let args = [
        "--config",
        &config,
        "--snapshot",
        &out_str,
        "--size",
        "40x10",
    ];
    let out = meltty(&[&args[..], &["--layout", "dev"]].concat());
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && stderr.contains("adapter") {
        eprintln!("skipping: {stderr}");
        return;
    }
    assert!(out.status.success(), "meltty failed: {stderr}");
    let (w, h, pixels) = read_png(&out_path);
    let _ = std::fs::remove_file(&out_path);
    let Some((w1, h1, _)) = snapshot("plain.png", &["--size", "40x10", "--input", &config]) else {
        return;
    };
    assert_eq!(w, w1);
    assert!(h > h1, "a tab bar for the two tabs");
    let (px, _) = pixels.as_chunks::<4>();
    // The active tab takes the focused pane's colour.
    let red = (0..w / 2).any(|x| {
        let [r, g, b, _] = px[(2 * w + x) as usize];
        r > 150 && g < 90 && b < 90
    });
    assert!(red, "the first tab is red");
    // The left pane gets three quarters: the divider is right of the
    // middle.
    let at = |x: u32, y: u32| px[(y * w + x) as usize];
    let y = h - h1 / 2;
    let divider = (w / 2..w).find(|&x| at(x, y) != at(1, y) && at(x + 1, y) == at(w - 2, y));
    assert!(divider.is_some_and(|x| x > w * 2 / 3), "{divider:?} of {w}");

    let out = meltty(&[&args[..], &["--layout", "nope"]].concat());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no layout named \"nope\""));
    let _ = std::fs::remove_file(&config);
}

#[test]
fn settings_snapshots_play_appearance_steps() {
    // The window's page background, at its right edge.
    let background = |name: &str, steps: &[&str]| {
        let out_path = scratch(name);
        let out_str = out_path.display().to_string();
        let config = no_config();
        let mut args = vec![
            "--config",
            &config,
            "--settings-snapshot",
            &out_str,
            "--size",
            "640x400",
        ];
        args.extend_from_slice(steps);
        let out = meltty(&args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() && stderr.contains("adapter") {
            eprintln!("skipping: {stderr}");
            return None;
        }
        assert!(out.status.success(), "meltty failed: {stderr}");
        let (w, h, pixels) = read_png(&out_path);
        let _ = std::fs::remove_file(&out_path);
        let (px, _) = pixels.as_chunks::<4>();
        let [r, g, b, _] = px[((h / 2) * w + w - 20) as usize];
        Some(meltty_config::Rgb::new(r, g, b))
    };
    let theme = |name: &str| meltty_config::builtin_theme(name).unwrap().background;
    let Some(dark) = background("settings-dark.png", &[]) else {
        return;
    };
    assert_eq!(dark, theme("meltty Dark"), "dark at first");
    let light = background("settings-light.png", &["--steps", "appearance=light"]);
    assert_eq!(light, Some(theme("meltty Light")));
    let back = background(
        "settings-back.png",
        &["--steps", "appearance=light,appearance=dark"],
    );
    assert_eq!(back, Some(theme("meltty Dark")));
}
