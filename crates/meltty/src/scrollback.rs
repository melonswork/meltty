//! The scrollback in a pager (`open_scrollback`, kitty's
//! `show_scrollback`): a pane's scrollback and screen written to a
//! private temporary file, as plain text or with SGR colours when the
//! pager shows them ([`shows_colors`]), for `terminal.scrollback_pager`
//! to open in a new tab ([`pager_argv`]). The file goes when its
//! [`TempFile`] is dropped: with the pager's pane, or when meltty quits.
//!
//! [`write_scrollback`] reads the main screen's lines a chunk at a time,
//! newest first, holding the terminal's lock only for each chunk, and
//! keeps at most [`MAX_DUMP_BYTES`] of the newest lines. It runs on a
//! thread of its own.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use meltty_term::{Cell, CellFlags, Color, Grid, Row, Terminal, UnderlineStyle};
use parking_lot::FairMutex;

/// Most bytes a dump keeps, the newest lines.
pub const MAX_DUMP_BYTES: usize = 64 << 20;

/// Rows read under one lock.
const CHUNK_ROWS: u64 = 2000;

/// Tells the files of one meltty apart.
static NEXT_FILE: AtomicU64 = AtomicU64::new(1);

/// A file that is removed when this is dropped.
#[derive(Debug)]
pub struct TempFile {
    path: PathBuf,
}

impl TempFile {
    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.path)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("cannot remove {}: {e}", self.path.display());
        }
    }
}

/// Create a new file in `dir` that only the user can read and write
/// (never one that is there already, nor through a link).
pub fn create_private_file(dir: &Path) -> io::Result<(TempFile, File)> {
    let mut last = None;
    for _ in 0..16 {
        let n = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let name = format!(
            "meltty-scrollback-{}-{n}-{nanos:08x}.txt",
            std::process::id()
        );
        let path = dir.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((TempFile { path }, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no free file name")))
}

/// Whether the pager `argv` shows colours: `less` with `-R` or `-r`
/// (alone, in a cluster such as `-SR`, or spelled out).
pub fn shows_colors(argv: &[String]) -> bool {
    let Some((program, args)) = argv.split_first() else {
        return false;
    };
    let name = Path::new(program).file_name().and_then(|n| n.to_str());
    if name != Some("less") {
        return false;
    }
    args.iter().any(|a| {
        if let Some(long) = a.strip_prefix("--") {
            long.eq_ignore_ascii_case("raw-control-chars")
        } else if let Some(short) = a.strip_prefix('-') {
            short.chars().all(|c| c.is_ascii_alphabetic()) && short.contains(['R', 'r'])
        } else {
            false
        }
    })
}

/// The pager's command line for the file at `path`: `{file}` in an
/// argument replaced by it, else the path after the last argument.
pub fn pager_argv(argv: &[String], path: &Path) -> Vec<OsString> {
    let mut out = Vec::with_capacity(argv.len() + 1);
    let mut placed = false;
    for arg in argv {
        if arg == "{file}" {
            out.push(path.as_os_str().to_owned());
            placed = true;
        } else if arg.contains("{file}") {
            out.push(arg.replace("{file}", &path.to_string_lossy()).into());
            placed = true;
        } else {
            out.push(arg.into());
        }
    }
    if !placed {
        out.push(path.as_os_str().to_owned());
    }
    out
}

/// What the notice says when the pager `program` does not start
/// because of `cause`: a program not found (meltty started from the
/// Dock or a desktop menu has a short `PATH`) wants its full path.
pub fn pager_failed(program: &str, cause: &(dyn std::error::Error + 'static)) -> String {
    let not_found = cause
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound);
    if not_found {
        format!(
            "Scrollback pager {program} not found: give its full path in terminal.scrollback_pager"
        )
    } else {
        format!("Cannot start the scrollback pager {program}: {cause}")
    }
}

/// A scrollback written to a file, for a new tab to show in the pager.
#[derive(Debug)]
pub struct PagerTab {
    /// The file.
    pub dump: Dump,
    /// The pager's command line, the file in it.
    pub command: Vec<OsString>,
    /// The tab's name.
    pub name: String,
    /// The directory of the pane the scrollback is from.
    pub cwd: Option<PathBuf>,
}

/// A scrollback written to a file.
#[derive(Debug)]
pub struct Dump {
    /// The file; removed when this is dropped.
    pub file: TempFile,
    /// Bytes written.
    pub bytes: usize,
    /// Older lines were left out: the dump would have been longer than
    /// the limit.
    pub cut: bool,
}

/// Write the scrollback and screen of `term`'s main screen to a new
/// private file in `dir`: with SGR colours if `colors`, at most
/// `max_bytes` (the newest lines). Fails when the terminal is resized or
/// reset meanwhile (its lines are numbered anew).
pub fn write_scrollback(
    term: &FairMutex<Terminal>,
    colors: bool,
    dir: &Path,
    max_bytes: usize,
) -> io::Result<Dump> {
    let (chunks, cut) = read_newest_first(term, colors, max_bytes)?;
    let (file, mut out) = create_private_file(dir)?;
    let mut bytes = 0;
    let mut write = |text: &str| -> io::Result<()> {
        out.write_all(text.as_bytes())?;
        bytes += text.len();
        Ok(())
    };
    if cut {
        write(&format!(
            "[meltty: older lines left out, the dump keeps the newest {} MiB]\n",
            max_bytes >> 20
        ))?;
    }
    for chunk in chunks.iter().rev() {
        write(chunk)?;
    }
    out.flush()?;
    Ok(Dump { file, bytes, cut })
}

/// The text of the main screen's lines in chunks, the newest first, the
/// blank lines at the end left out, and whether older lines were.
fn read_newest_first(
    term: &FairMutex<Terminal>,
    colors: bool,
    max_bytes: usize,
) -> io::Result<(Vec<String>, bool)> {
    let (epoch, mut end) = {
        let term = term.lock();
        (term.lines_epoch(), term.primary_grid().end_line())
    };
    let mut chunks: Vec<String> = Vec::new();
    let mut total = 0;
    let mut cut = false;
    let mut last = true;
    loop {
        let mut text = String::new();
        let more = {
            let term = term.lock();
            if term.lines_epoch() != epoch {
                return Err(io::Error::other(
                    "the pane was resized or reset while its scrollback was read",
                ));
            }
            let grid = term.primary_grid();
            let start = end.saturating_sub(CHUNK_ROWS).max(grid.first_line());
            if start >= end {
                false
            } else {
                push_rows(grid, start, end, last, colors, &mut text);
                end = start;
                start > grid.first_line()
            }
        };
        if last {
            trim_blank_end(&mut text);
        }
        last = false;
        total += text.len();
        if total > max_bytes {
            // Keep the newest whole lines that fit.
            let mut over = (total - max_bytes).min(text.len());
            while !text.is_char_boundary(over) {
                over += 1;
            }
            let from = text[over..].find('\n').map_or(text.len(), |i| over + i + 1);
            text.drain(..from);
            chunks.push(text);
            cut = true;
            break;
        }
        chunks.push(text);
        if !more {
            break;
        }
    }
    // A chunk of nothing but blank lines at the end leaves one.
    while chunks.first().is_some_and(String::is_empty) && chunks.len() > 1 {
        chunks.remove(0);
        if let Some(first) = chunks.first_mut() {
            trim_blank_end(first);
        }
    }
    Ok((chunks, cut))
}

/// Leave one line break at the end of `text` (none when it is empty).
fn trim_blank_end(text: &mut String) {
    let kept = text.trim_end_matches('\n').len();
    text.truncate(kept);
    if !text.is_empty() {
        text.push('\n');
    }
}

/// Append lines `start..end` of `grid` to `out`: soft-wrapped rows
/// joined, a line break after the others (and after the last row when
/// `ends` says the rows go to the end of the screen).
fn push_rows(grid: &Grid, start: u64, end: u64, ends: bool, colors: bool, out: &mut String) {
    for line in start..end {
        let Some(row) = grid.line(line) else {
            continue;
        };
        let wraps = row.is_wrapped() && !(ends && line + 1 == end);
        push_row(row, wraps, colors, out);
    }
}

/// Append `row` to `out` (with a line break unless it `wraps` on), as
/// plain text or with SGR escapes for its colours and styles. Concealed
/// text is written as spaces.
pub fn push_row(row: &Row, wraps: bool, colors: bool, out: &mut String) {
    let cells = row.cells();
    let len = if wraps {
        cells.len()
    } else {
        row.content_len()
    };
    let line_start = out.len();
    let mut current = Style::default();
    for cell in &cells[..len.min(cells.len())] {
        if cell
            .flags
            .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
        {
            continue;
        }
        if colors {
            let style = Style::of(cell);
            if style != current {
                style.write(out);
                current = style;
            }
        }
        if cell.flags.contains(CellFlags::HIDDEN) {
            let width = if cell.flags.contains(CellFlags::WIDE) {
                2
            } else {
                1
            };
            out.extend(std::iter::repeat_n(' ', width));
        } else {
            cell.push_text(out);
        }
    }
    if current != Style::default() {
        out.push_str("\x1b[0m");
    }
    if !wraps {
        if !colors {
            let kept = line_start + out[line_start..].trim_end_matches(' ').len();
            out.truncate(kept);
        }
        out.push('\n');
    }
}

/// What SGR escapes give a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    fg: Color,
    bg: Color,
    flags: CellFlags,
    underline: bool,
}

/// The cell flags that have an SGR escape here.
const SGR_FLAGS: [(CellFlags, &str); 6] = [
    (CellFlags::BOLD, "1"),
    (CellFlags::DIM, "2"),
    (CellFlags::ITALIC, "3"),
    (CellFlags::BLINK, "5"),
    (CellFlags::INVERSE, "7"),
    (CellFlags::STRIKETHROUGH, "9"),
];

impl Style {
    fn of(cell: &Cell) -> Style {
        let mask = SGR_FLAGS
            .iter()
            .fold(CellFlags::empty(), |all, (flag, _)| all | *flag);
        Style {
            fg: cell.fg,
            bg: cell.bg,
            flags: cell.flags & mask,
            underline: cell.underline != UnderlineStyle::None,
        }
    }

    /// The escape that sets this style from any other.
    fn write(&self, out: &mut String) {
        use std::fmt::Write as _;
        out.push_str("\x1b[0");
        for (flag, code) in SGR_FLAGS {
            if self.flags.contains(flag) {
                out.push(';');
                out.push_str(code);
            }
        }
        if self.underline {
            out.push_str(";4");
        }
        for (color, base) in [(self.fg, 30u16), (self.bg, 40)] {
            // Writing to a String does not fail.
            let _ = match color {
                Color::Default => Ok(()),
                Color::Named(n) => {
                    let n = n as u16;
                    let code = if n < 8 { base + n } else { base + 60 + n - 8 };
                    write!(out, ";{code}")
                }
                Color::Indexed(i) => write!(out, ";{};5;{i}", base + 8),
                Color::Rgb(c) => write!(out, ";{};2;{};{};{}", base + 8, c.r, c.g, c.b),
            };
        }
        out.push('m');
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use meltty_term::{TermConfig, TermSize};

    use super::*;

    fn term(cols: u16, rows: u16, bytes: &[u8]) -> FairMutex<Terminal> {
        let mut t = Terminal::new(TermSize::new(cols, rows), TermConfig::default());
        t.advance(bytes);
        FairMutex::new(t)
    }

    fn dump(t: &FairMutex<Terminal>, colors: bool, max: usize) -> (String, Dump) {
        let dir = tempfile::tempdir().unwrap();
        let dump = write_scrollback(t, colors, dir.path(), max).unwrap();
        let text = fs::read_to_string(dump.file.path()).unwrap();
        (text, dump)
    }

    #[test]
    fn the_file_is_private_and_goes_with_its_guard() {
        let dir = tempfile::tempdir().unwrap();
        let (file, mut out) = create_private_file(dir.path()).unwrap();
        out.write_all(b"x").unwrap();
        let path = file.path().to_owned();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let (other, _) = create_private_file(dir.path()).unwrap();
        assert_ne!(other.path(), path, "never the same file");
        drop(file);
        assert!(!path.exists(), "removed with its guard");
        // Already gone is fine.
        fs::remove_file(other.path()).unwrap();
        drop(other);
    }

    #[test]
    fn plain_text_joins_wrapped_rows_and_drops_blank_ends() {
        let t = term(
            10,
            5,
            b"one  \r\nabcdefghijklmno\r\n\x1b[31mred\x1b[m\r\n\r\n",
        );
        let (text, dump) = dump(&t, false, MAX_DUMP_BYTES);
        assert_eq!(text, "one\nabcdefghijklmno\nred\n");
        assert_eq!(dump.bytes, text.len());
        assert!(!dump.cut);
    }

    #[test]
    fn colours_and_styles_as_sgr() {
        let t = term(
            40,
            3,
            b"a\x1b[1;31mb\x1b[0;4;38;5;200mc\x1b[0;48;2;1;2;3md\x1b[0;7;92me\x1b[m f\r\n",
        );
        let (text, _) = dump(&t, true, MAX_DUMP_BYTES);
        assert_eq!(
            text,
            "a\x1b[0;1;31mb\x1b[0;4;38;5;200mc\x1b[0;48;2;1;2;3md\x1b[0;7;92me\x1b[0m f\n"
        );
    }

    #[test]
    fn concealed_text_is_written_as_spaces() {
        let t = term(20, 2, b"pw: \x1b[8msecret\x1b[m!\r\n");
        let (plain, _) = dump(&t, false, MAX_DUMP_BYTES);
        assert_eq!(plain, format!("pw:{}!\n", " ".repeat(7)));
        let (colored, _) = dump(&t, true, MAX_DUMP_BYTES);
        assert!(!colored.contains("secret"), "{colored:?}");
    }

    #[test]
    fn the_scrollback_comes_first_and_the_alternate_screen_never() {
        let mut bytes = Vec::new();
        for i in 0..30 {
            bytes.extend_from_slice(format!("line {i}\r\n").as_bytes());
        }
        bytes.extend_from_slice(b"\x1b[?1049hfull screen app");
        let t = term(20, 5, &bytes);
        let (text, _) = dump(&t, false, MAX_DUMP_BYTES);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first(), Some(&"line 0"));
        assert_eq!(lines.last(), Some(&"line 29"));
        assert_eq!(lines.len(), 30);
        assert!(!text.contains("full screen"));
    }

    #[test]
    fn many_chunks_keep_their_order() {
        let mut bytes = Vec::new();
        let n = CHUNK_ROWS as usize * 2 + 7;
        for i in 0..n {
            bytes.extend_from_slice(format!("{i}\r\n").as_bytes());
        }
        let t = term(10, 4, &bytes);
        let (text, _) = dump(&t, false, MAX_DUMP_BYTES);
        let want: String = (0..n).map(|i| format!("{i}\n")).collect();
        assert_eq!(text, want);
    }

    #[test]
    fn a_dump_over_the_limit_keeps_the_newest_lines() {
        let mut bytes = Vec::new();
        for i in 0..200 {
            bytes.extend_from_slice(format!("line {i:03}\r\n").as_bytes());
        }
        let t = term(20, 5, &bytes);
        let (text, dump) = dump(&t, false, 1000);
        assert!(dump.cut);
        let mut lines = text.lines();
        assert!(
            lines
                .next()
                .unwrap()
                .starts_with("[meltty: older lines left out")
        );
        let kept: Vec<&str> = lines.collect();
        assert_eq!(kept.last(), Some(&"line 199"));
        assert!(kept.len() < 200 && kept.len() > 50, "{}", kept.len());
        assert!(kept.iter().all(|l| l.starts_with("line ")), "whole lines");
    }

    #[test]
    fn a_cut_never_splits_a_character() {
        let mut bytes = Vec::new();
        for _ in 0..100 {
            bytes.extend_from_slice("żółć gęślą jaźń\r\n".as_bytes());
        }
        let t = term(30, 5, &bytes);
        for max in 990..1010 {
            let (text, dump) = dump(&t, false, max);
            assert!(dump.cut);
            assert!(
                text.lines().skip(1).all(|l| l == "żółć gęślą jaźń"),
                "{max}"
            );
        }
    }

    #[test]
    fn an_empty_pane_is_an_empty_file() {
        let t = term(20, 5, b"");
        let (text, _) = dump(&t, true, MAX_DUMP_BYTES);
        assert_eq!(text, "");
    }

    #[test]
    fn less_with_raw_control_chars_shows_colours() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for yes in [
            &["less", "-R", "+G"][..],
            &["/usr/bin/less", "-SR"],
            &["less", "-r"],
            &["less", "--RAW-CONTROL-CHARS"],
        ] {
            assert!(shows_colors(&argv(yes)), "{yes:?}");
        }
        for no in [
            &["less", "+G"][..],
            &["less", "+R"],
            &["nvim", "-R"],
            &["lessR", "-R"],
            &["less", "-R1"],
            &[],
        ] {
            assert!(!shows_colors(&argv(no)), "{no:?}");
        }
    }

    #[test]
    fn the_file_goes_where_the_placeholder_is_else_last() {
        let path = Path::new("/tmp/x.txt");
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pager_argv(&argv(&["less", "-R", "+G"]), path),
            ["less", "-R", "+G", "/tmp/x.txt"]
        );
        assert_eq!(
            pager_argv(&argv(&["nvim", "+", "{file}"]), path),
            ["nvim", "+", "/tmp/x.txt"]
        );
        assert_eq!(
            pager_argv(&argv(&["view", "--file={file}", "-x"]), path),
            ["view", "--file=/tmp/x.txt", "-x"]
        );
    }

    #[test]
    fn a_pager_that_does_not_start_says_why() {
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(
            pager_failed("nvim", &missing),
            "Scrollback pager nvim not found: give its full path in terminal.scrollback_pager"
        );
        let denied = io::Error::from_raw_os_error(13);
        let notice = pager_failed("/usr/local/bin/p", &denied);
        assert!(
            notice.starts_with(
                "Cannot start the scrollback pager /usr/local/bin/p: Permission denied"
            ),
            "{notice}"
        );
    }
}
