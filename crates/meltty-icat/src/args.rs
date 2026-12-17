//! The command lines: `icat` (kitty's `kitten icat` options) and
//! `imgcat` (iTerm2's `imgcat` options), parsed into one [`Options`].

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use crate::fit::Dimension;
use crate::tty::WinSize;

/// Which command line is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    /// `icat` and `meltty icat`: kitty's options.
    Icat,
    /// `imgcat`: iTerm2's options.
    Imgcat,
}

impl Flavor {
    /// The command's name.
    pub fn name(self) -> &'static str {
        match self {
            Flavor::Icat => "icat",
            Flavor::Imgcat => "imgcat",
        }
    }

    /// The help text.
    pub fn usage(self) -> &'static str {
        match self {
            Flavor::Icat => ICAT_USAGE,
            Flavor::Imgcat => IMGCAT_USAGE,
        }
    }
}

/// `icat --help`.
pub const ICAT_USAGE: &str = "\
usage: icat [OPTIONS] FILE|DIRECTORY|URL...
       COMMAND | icat [OPTIONS]

Show images in the terminal with the kitty graphics protocol (meltty,
kitty, Ghostty, WezTerm, Konsole …), also inside tmux; else iTerm2's
inline images, or sixel in 256 colours (xterm, foot …). PNG, JPEG, GIF,
WebP, BMP and TIFF; animated GIF, PNG and WebP play. A directory shows
the files with those extensions in it and under it, by name. Images
wider than the window are shrunk to fit it. Same as `meltty icat`.

Options:
      --align left|center|right  Where the image goes in the line
                                 (default center)
      --place WxH@XxY            Fit the image in a box W cells wide and H
                                 high at column X, row Y (from 0); the
                                 cursor stays where it is
      --fit width|height|both|none
                                 Shrink images larger than the window's
                                 width (default), height, both or neither
      --scale-up                 Also enlarge smaller images, to fill the
                                 --place box or the --fit size
      --background COLOR         Show transparent images over COLOR:
                                 #RGB, #RRGGBB, rgb:R/G/B (hex) or black,
                                 white, red, green, blue, yellow, cyan,
                                 magenta, gray (default none)
      --mirror none|horizontal|vertical|both
                                 Flip the image left to right
                                 (horizontal), top to bottom (vertical)
                                 or both
  -z, --z-index N                Stacking order: below 0 the image goes
                                 under the text
  -l, --loop N                   Play animations N times (-1 forever, 0
                                 shows the first frame; default: as the
                                 file says)
  -n, --no-trailing-newline      Leave the cursor right of the image's
                                 last row
      --clear                    Remove the images on the screen and exit
      --clear-all                Remove every image, also those in the
                                 scrollback, and exit
      --stdin yes|no|detect      Read an image from standard input
                                 (default detect: when no FILE is given
                                 and it is not a terminal)
      --transfer-mode detect|file|memory|stream
                                 How image data gets to the terminal:
                                 files or shared memory when it is on this
                                 machine, else in the escape codes (the
                                 default detects it; `files` is file)
      --passthrough detect|tmux|none
                                 Wrap the escape codes for tmux (detect:
                                 inside tmux; it needs `set -g
                                 allow-passthrough on`)
      --unicode-placeholder      Show images with Unicode placeholders
                                 (always inside tmux)
      --detection-timeout SECS   Wait this long for the terminal to answer
                                 (default 2)
      --no-query                 Do not ask the terminal: assume the kitty
                                 graphics protocol and the stream transfer
      --detect-support           Say whether the terminal shows images:
                                 print the transfer mode (memory, files or
                                 stream) and exit 0, or exit 1
      --print-window-size        Print the window size in pixels (WxH)
      --use-window-size COLS,ROWS,WIDTH,HEIGHT
                                 Take this window size (in cells and in
                                 pixels) instead of the terminal's
      --image-id N               Give the images the kitty graphics ids
                                 N, N+1, … (default: ids unlikely to be
                                 in use)
      --hold                     Wait for a key press before exiting
  -h, --help                     Print this help and exit
";

/// `imgcat --help`.
pub const IMGCAT_USAGE: &str = "\
usage: imgcat [-p] [-n] [-W WIDTH] [-H HEIGHT] [-r] [-s] [-u] [-t TYPE] [-f] FILE...
       COMMAND | imgcat [-W WIDTH] [-H HEIGHT] [-r] [-s]

Show images inline. meltty's imgcat takes iTerm2 imgcat's options and
shows images with the kitty graphics protocol (see `meltty icat --help`
for more options).

Options:
  -h, --help                   Print this help and exit
  -p, --print                  Print the file name or URL after each image
  -n, --no-print               Do not print it (default)
  -u, --url                    The following arguments are URLs (downloaded
                               with curl)
  -f, --file                   The following arguments are files (default)
  -t, --type TYPE              A type hint (not needed: the format is read
                               from the data)
  -r, --preserve-aspect-ratio  Keep the aspect ratio when scaling (default)
  -s, --stretch                Stretch the image to -W and -H
  -W, --width N                Image width: N cells, Npx pixels, N% of the
                               window, or auto
  -H, --height N               Image height, the same way
  -l, --legacy                 Accepted for compatibility (no effect)
      --no-query               Do not ask the terminal what it supports

-W and -H apply to the files after them. Without them an image keeps its
own size, shrunk to the window's width.
";

/// Where the image goes in the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// At the left edge.
    Left,
    /// In the middle.
    Center,
    /// At the right edge.
    Right,
}

/// Which window dimensions images are shrunk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// The window's width.
    Width,
    /// The window's height.
    Height,
    /// Both.
    Both,
    /// Neither.
    None,
}

/// How the image is flipped (`--mirror`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mirror {
    /// Not at all.
    None,
    /// Left to right.
    Horizontal,
    /// Top to bottom.
    Vertical,
    /// Both ways.
    Both,
}

/// How image data gets to the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    /// Ask the terminal; the fastest it supports.
    Detect,
    /// Temporary files (and files as they are, for PNG).
    File,
    /// POSIX shared memory.
    Memory,
    /// In the escape codes (works over ssh).
    Stream,
}

/// Wrapping of the escape codes for a terminal multiplexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passthrough {
    /// tmux when inside tmux (`$TMUX`).
    Detect,
    /// Always tmux.
    Tmux,
    /// Never.
    None,
}

/// Reading an image from standard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdin {
    /// When no file is given and stdin is not a terminal.
    Detect,
    /// Always.
    Yes,
    /// Never.
    No,
}

/// A box of cells: `--place WxH@XxY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Width in cells.
    pub cols: u32,
    /// Height in cells.
    pub rows: u32,
    /// Column of the left edge, from 0.
    pub x: u32,
    /// Row of the top edge, from 0.
    pub y: u32,
}

/// Where an image comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file.
    File(PathBuf),
    /// A URL, downloaded with curl.
    Url(String),
    /// Standard input.
    Stdin,
}

/// One image to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// Where it comes from.
    pub source: Source,
    /// Width asked for (`imgcat -W`).
    pub width: Dimension,
    /// Height asked for (`imgcat -H`).
    pub height: Dimension,
    /// Stretch to `width` × `height` (`imgcat -s`).
    pub stretch: bool,
    /// Print the name after the image (`imgcat -p`).
    pub print_name: bool,
}

/// Everything the command line says.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Which command line it was.
    pub flavor: Flavor,
    /// The images, in order.
    pub inputs: Vec<Input>,
    /// `--help`.
    pub help: bool,
    /// `--align`.
    pub align: Align,
    /// `--place`.
    pub place: Option<Place>,
    /// `--fit`.
    pub fit: Fit,
    /// `--scale-up`.
    pub scale_up: bool,
    /// Colour transparent pixels are composed over (`--background`).
    pub background: Option<[u8; 3]>,
    /// `--mirror`.
    pub mirror: Mirror,
    /// `--z-index`.
    pub z_index: i32,
    /// `--loop`: `None` plays as the file says, negative forever.
    pub loops: Option<i32>,
    /// Not `--no-trailing-newline`.
    pub trailing_newline: bool,
    /// `--clear`.
    pub clear: bool,
    /// `--clear-all`.
    pub clear_all: bool,
    /// `--use-window-size`.
    pub window_size: Option<WinSize>,
    /// `--image-id`: the first image's id, 0 for ids picked at random.
    pub image_id: u32,
    /// `--hold`.
    pub hold: bool,
    /// `--stdin`.
    pub stdin: Stdin,
    /// `--transfer-mode`.
    pub transfer: Transfer,
    /// `--passthrough`.
    pub passthrough: Passthrough,
    /// `--unicode-placeholder`.
    pub placeholder: bool,
    /// `--detection-timeout`.
    pub detection_timeout: Duration,
    /// `--no-query`.
    pub no_query: bool,
    /// `--detect-support`.
    pub detect_support: bool,
    /// `--print-window-size`.
    pub print_window_size: bool,
    /// Notes about options accepted without effect, for stderr.
    pub notes: Vec<String>,
}

impl Options {
    /// Whether the pixels are changed before they are shown
    /// (`--background`, `--mirror`): a file cannot go as it is.
    pub fn changes_pixels(&self) -> bool {
        self.background.is_some() || self.mirror != Mirror::None
    }

    /// The defaults of `flavor`.
    pub fn new(flavor: Flavor) -> Options {
        Options {
            flavor,
            inputs: Vec::new(),
            help: false,
            // kitty's icat centres, iTerm2's imgcat starts at the left.
            align: match flavor {
                Flavor::Icat => Align::Center,
                Flavor::Imgcat => Align::Left,
            },
            place: None,
            fit: Fit::Width,
            scale_up: false,
            background: None,
            mirror: Mirror::None,
            z_index: 0,
            loops: None,
            trailing_newline: true,
            clear: false,
            clear_all: false,
            window_size: None,
            image_id: 0,
            hold: false,
            stdin: Stdin::Detect,
            transfer: Transfer::Detect,
            passthrough: Passthrough::Detect,
            placeholder: false,
            detection_timeout: Duration::from_secs(2),
            no_query: false,
            detect_support: false,
            print_window_size: false,
            notes: Vec::new(),
        }
    }
}

/// A command line error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct UsageError(pub String);

/// Parse the arguments after the program name.
pub fn parse(
    flavor: Flavor,
    args: impl IntoIterator<Item = OsString>,
) -> Result<Options, UsageError> {
    let mut parser = Parser {
        args: args.into_iter().collect::<Vec<_>>().into_iter(),
        options: Options::new(flavor),
        width: Dimension::Auto,
        height: Dimension::Auto,
        stretch: false,
        print_name: false,
        urls: false,
    };
    match flavor {
        Flavor::Icat => parser.icat()?,
        Flavor::Imgcat => parser.imgcat()?,
    }
    Ok(parser.options)
}

struct Parser {
    args: std::vec::IntoIter<OsString>,
    options: Options,
    // imgcat's settings for the files that follow.
    width: Dimension,
    height: Dimension,
    stretch: bool,
    print_name: bool,
    urls: bool,
}

/// `--name=value` split, for long options.
fn split_long(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((name, value)) if name.starts_with("--") => (name, Some(value)),
        _ => (arg, None),
    }
}

impl Parser {
    fn value(&mut self, name: &str, inline: Option<&str>) -> Result<String, UsageError> {
        if let Some(v) = inline {
            return Ok(v.to_owned());
        }
        let v = self
            .args
            .next()
            .ok_or_else(|| UsageError(format!("{name} needs a value")))?;
        v.into_string()
            .map_err(|v| UsageError(format!("{name}: invalid value {v:?}")))
    }

    fn input(&mut self, arg: OsString) {
        let source = if arg == "-" {
            Source::Stdin
        } else {
            let text = arg.to_string_lossy();
            let is_url = text.starts_with("http://") || text.starts_with("https://");
            if self.urls || (self.options.flavor == Flavor::Icat && is_url) {
                Source::Url(text.into_owned())
            } else {
                Source::File(PathBuf::from(arg))
            }
        };
        self.options.inputs.push(Input {
            source,
            width: self.width,
            height: self.height,
            stretch: self.stretch,
            print_name: self.print_name,
        });
    }

    fn icat(&mut self) -> Result<(), UsageError> {
        while let Some(arg) = self.args.next() {
            let Some(text) = arg.to_str().map(str::to_owned) else {
                self.input(arg);
                continue;
            };
            if text == "--" {
                while let Some(arg) = self.args.next() {
                    self.input(arg);
                }
                break;
            }
            if !text.starts_with('-') || text == "-" {
                self.input(arg);
                continue;
            }
            let (name, inline) = split_long(&text);
            match name {
                "-h" | "--help" => self.options.help = true,
                "--align" => {
                    self.options.align = match self.value(name, inline)?.as_str() {
                        "left" => Align::Left,
                        "center" => Align::Center,
                        "right" => Align::Right,
                        v => return Err(bad(name, v, "left, center or right")),
                    }
                }
                "--place" => {
                    let v = self.value(name, inline)?;
                    self.options.place = Some(parse_place(&v)?);
                }
                "--fit" => {
                    self.options.fit = match self.value(name, inline)?.as_str() {
                        "width" => Fit::Width,
                        "height" => Fit::Height,
                        "both" => Fit::Both,
                        "none" => Fit::None,
                        v => return Err(bad(name, v, "width, height, both or none")),
                    }
                }
                "--scale-up" => self.options.scale_up = true,
                "--background" => {
                    let v = self.value(name, inline)?;
                    self.options.background = match v.as_str() {
                        "none" | "" => None,
                        v => Some(parse_color(v).ok_or_else(|| {
                            UsageError(format!(
                                "--background: {v:?} is not #RGB, #RRGGBB, rgb:R/G/B or a colour name"
                            ))
                        })?),
                    }
                }
                "--mirror" => {
                    self.options.mirror = match self.value(name, inline)?.as_str() {
                        "none" => Mirror::None,
                        "horizontal" => Mirror::Horizontal,
                        "vertical" => Mirror::Vertical,
                        "both" => Mirror::Both,
                        v => return Err(bad(name, v, "none, horizontal, vertical or both")),
                    }
                }
                "-z" | "--z-index" => {
                    let v = self.value(name, inline)?;
                    self.options.z_index = number(name, &v)?;
                }
                "-l" | "--loop" => {
                    let v = self.value(name, inline)?;
                    self.options.loops = Some(number(name, &v)?);
                }
                "-n" | "--no-trailing-newline" => self.options.trailing_newline = false,
                "--clear" => self.options.clear = true,
                "--clear-all" => self.options.clear_all = true,
                "--hold" => self.options.hold = true,
                "--image-id" => {
                    let v = self.value(name, inline)?;
                    self.options.image_id = number(name, &v)?;
                }
                "--use-window-size" => {
                    let v = self.value(name, inline)?;
                    self.options.window_size = Some(parse_window_size(&v)?);
                }
                "--stdin" => {
                    self.options.stdin = match self.value(name, inline)?.as_str() {
                        "detect" => Stdin::Detect,
                        "yes" => Stdin::Yes,
                        "no" => Stdin::No,
                        v => return Err(bad(name, v, "yes, no or detect")),
                    }
                }
                "--transfer-mode" => {
                    self.options.transfer = match self.value(name, inline)?.as_str() {
                        "detect" => Transfer::Detect,
                        // `files` is what --detect-support prints (as kitty's
                        // icat does).
                        "file" | "files" => Transfer::File,
                        "memory" => Transfer::Memory,
                        "stream" => Transfer::Stream,
                        v => return Err(bad(name, v, "detect, file, memory or stream")),
                    }
                }
                "--passthrough" => {
                    self.options.passthrough = match self.value(name, inline)?.as_str() {
                        "detect" => Passthrough::Detect,
                        "tmux" => Passthrough::Tmux,
                        "none" => Passthrough::None,
                        v => return Err(bad(name, v, "detect, tmux or none")),
                    }
                }
                "--unicode-placeholder" => self.options.placeholder = true,
                "--detection-timeout" => {
                    let v = self.value(name, inline)?;
                    self.options.detection_timeout = seconds(name, &v)?;
                }
                "--no-query" => self.options.no_query = true,
                "--detect-support" => self.options.detect_support = true,
                "--print-window-size" => self.options.print_window_size = true,
                // kitty options that change nothing here.
                "--silent" => {}
                "--engine" => {
                    self.value(name, inline)?;
                }
                _ => return Err(UsageError(format!("unknown option {name}"))),
            }
        }
        Ok(())
    }

    fn imgcat(&mut self) -> Result<(), UsageError> {
        while let Some(arg) = self.args.next() {
            let Some(text) = arg.to_str().map(str::to_owned) else {
                self.input(arg);
                continue;
            };
            if text == "--" {
                while let Some(arg) = self.args.next() {
                    self.input(arg);
                }
                break;
            }
            if !text.starts_with('-') || text == "-" {
                self.input(arg);
                continue;
            }
            let (name, inline) = split_long(&text);
            // `-W50` as well as `-W 50`.
            let (name, inline) = match name.as_bytes() {
                [b'-', b'W' | b'H' | b't', _, ..] if inline.is_none() => {
                    (&name[..2], Some(&name[2..]))
                }
                _ => (name, inline),
            };
            match name {
                "-h" | "--help" => self.options.help = true,
                "-p" | "--print" => self.print_name = true,
                "-n" | "--no-print" => self.print_name = false,
                "-u" | "--url" => self.urls = true,
                "-f" | "--file" => self.urls = false,
                "-t" | "--type" => {
                    self.value(name, inline)?;
                }
                "-r" | "--preserve-aspect-ratio" => self.stretch = false,
                "-s" | "--stretch" => self.stretch = true,
                "-W" | "--width" => {
                    let v = self.value(name, inline)?;
                    self.width = dimension(name, &v)?;
                }
                "-H" | "--height" => {
                    let v = self.value(name, inline)?;
                    self.height = dimension(name, &v)?;
                }
                "-l" | "--legacy" => {
                    let note = "imgcat: -l (--legacy) has no effect: images are sent with the kitty graphics protocol";
                    if !self.options.notes.iter().any(|n| n == note) {
                        self.options.notes.push(note.into());
                    }
                }
                "--no-query" => self.options.no_query = true,
                _ => return Err(UsageError(format!("unknown option {name}"))),
            }
        }
        Ok(())
    }
}

fn bad(name: &str, value: &str, expected: &str) -> UsageError {
    UsageError(format!("{name}: {value:?} is not one of {expected}"))
}

fn number<T: std::str::FromStr>(name: &str, value: &str) -> Result<T, UsageError> {
    value
        .trim()
        .parse()
        .map_err(|_| UsageError(format!("{name}: {value:?} is not a number")))
}

fn seconds(name: &str, value: &str) -> Result<Duration, UsageError> {
    let s: f64 = number(name, value)?;
    if !(s.is_finite() && (0.0..=600.0).contains(&s)) {
        return Err(UsageError(format!(
            "{name}: {value:?} is not 0–600 seconds"
        )));
    }
    Ok(Duration::from_secs_f64(s))
}

fn dimension(name: &str, value: &str) -> Result<Dimension, UsageError> {
    Dimension::parse(value).ok_or_else(|| {
        UsageError(format!(
            "{name}: {value:?} is not N (cells), Npx (pixels), N% or auto"
        ))
    })
}

/// A colour: `#RGB`, `#RRGGBB`, `rgb:R/G/B` with 1–4 hex digits a
/// component, or a basic name.
fn parse_color(value: &str) -> Option<[u8; 3]> {
    let hex = |s: &str| -> Option<u8> {
        if s.is_empty() || s.len() > 4 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // Scaled to 8 bits, like X11: `f` is 255, `fff` is 255.
        let v = u32::from_str_radix(s, 16).ok()?;
        let max = (1u32 << (4 * s.len())) - 1;
        Some(((v * 255 + max / 2) / max) as u8)
    };
    let lower = value.to_ascii_lowercase();
    if let Some(digits) = lower.strip_prefix('#') {
        let n = match digits.len() {
            3 => 1,
            6 => 2,
            _ => return None,
        };
        let c = |i: usize| hex(digits.get(i * n..(i + 1) * n)?);
        return Some([c(0)?, c(1)?, c(2)?]);
    }
    if let Some(parts) = lower.strip_prefix("rgb:") {
        let mut parts = parts.split('/');
        let mut c = || hex(parts.next()?);
        let rgb = [c()?, c()?, c()?];
        return parts.next().is_none().then_some(rgb);
    }
    Some(match lower.as_str() {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" => [0, 255, 255],
        "magenta" => [255, 0, 255],
        "gray" | "grey" => [190, 190, 190],
        _ => return None,
    })
}

/// `COLS,ROWS,WIDTH,HEIGHT`: cells, then pixels.
fn parse_window_size(value: &str) -> Result<WinSize, UsageError> {
    let err = || {
        UsageError(format!(
            "--use-window-size: expected COLS,ROWS,WIDTH,HEIGHT, got {value:?}"
        ))
    };
    let n: Vec<u16> = value
        .split(',')
        .map(|n| n.trim().parse().map_err(|_| err()))
        .collect::<Result<_, _>>()?;
    match n[..] {
        [cols, rows, width_px, height_px] if cols > 0 && rows > 0 => Ok(WinSize {
            cols,
            rows,
            width_px,
            height_px,
        }),
        _ => Err(err()),
    }
}

/// `WxH@XxY`.
fn parse_place(value: &str) -> Result<Place, UsageError> {
    let err = || UsageError(format!("--place: expected WxH@XxY in cells, got {value:?}"));
    let (size, at) = value.split_once('@').ok_or_else(err)?;
    let pair = |s: &str| -> Result<(u32, u32), UsageError> {
        let (a, b) = s.split_once('x').ok_or_else(err)?;
        let n = |v: &str| v.trim().parse::<u32>().ok().filter(|&n| n <= 10_000);
        Ok((n(a).ok_or_else(err)?, n(b).ok_or_else(err)?))
    };
    let (cols, rows) = pair(size)?;
    let (x, y) = pair(at)?;
    if cols == 0 || rows == 0 {
        return Err(err());
    }
    Ok(Place { cols, rows, x, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icat(args: &[&str]) -> Result<Options, UsageError> {
        parse(Flavor::Icat, args.iter().map(OsString::from))
    }

    fn imgcat(args: &[&str]) -> Result<Options, UsageError> {
        parse(Flavor::Imgcat, args.iter().map(OsString::from))
    }

    fn file(path: &str) -> Source {
        Source::File(PathBuf::from(path))
    }

    #[test]
    fn kitten_icat_options() {
        let o = icat(&[
            "--clear-all",
            "--hold",
            "--image-id=7",
            "--use-window-size",
            "100,30,1000,600",
        ])
        .unwrap();
        assert!(o.clear_all && o.hold);
        assert_eq!(o.image_id, 7);
        let size = o.window_size.unwrap();
        assert_eq!(
            (size.cols, size.rows, size.width_px, size.height_px),
            (100, 30, 1000, 600)
        );
        for bad in [
            "100,30,1000",
            "0,30,1000,600",
            "a,b,c,d",
            "1,2,3,4,5",
            "99999,1,1,1",
        ] {
            assert!(icat(&["--use-window-size", bad]).is_err(), "{bad}");
        }
        assert!(icat(&["--image-id", "-1"]).is_err());
    }

    #[test]
    fn background_and_mirror() {
        let o = icat(&["--background", "#0f8", "--mirror=both", "a.png"]).unwrap();
        assert_eq!(o.background, Some([0, 255, 136]));
        assert_eq!(o.mirror, Mirror::Both);
        assert!(o.changes_pixels());
        let o = icat(&["--background=none", "a.png"]).unwrap();
        assert!(!o.changes_pixels());
        for (v, rgb) in [
            ("#102030", [16, 32, 48]),
            ("rgb:f/80/ffff", [255, 128, 255]),
            ("Grey", [190, 190, 190]),
        ] {
            assert_eq!(parse_color(v), Some(rgb), "{v}");
        }
        for v in [
            "#12",
            "#1234567",
            "rgb:1/2",
            "rgb:1/2/3/4",
            "rgb:12345/0/0",
            "puce",
            "#ggg",
        ] {
            assert_eq!(parse_color(v), None, "{v}");
        }
        assert!(icat(&["--mirror", "sideways", "a.png"]).is_err());
        assert!(icat(&["--background", "puce", "a.png"]).is_err());
    }

    #[test]
    fn icat_defaults() {
        let o = icat(&["a.png"]).unwrap();
        assert_eq!(o.inputs.len(), 1);
        assert_eq!(o.inputs[0].source, file("a.png"));
        assert_eq!(o.align, Align::Center);
        assert_eq!(o.fit, Fit::Width);
        assert_eq!(o.transfer, Transfer::Detect);
        assert!(o.trailing_newline && !o.scale_up && !o.clear);
        assert_eq!(o.detection_timeout, Duration::from_secs(2));
    }

    #[test]
    fn icat_options() {
        let o = icat(&[
            "--align=left",
            "--place",
            "40x10@2x3",
            "--scale-up",
            "-z",
            "-1",
            "--loop=0",
            "-n",
            "--transfer-mode",
            "stream",
            "--passthrough=none",
            "--unicode-placeholder",
            "--detection-timeout",
            "0.5",
            "--stdin=no",
            "--fit",
            "both",
            "--no-query",
            "x.gif",
            "https://example.com/y.png",
            "-",
        ])
        .unwrap();
        assert_eq!(o.align, Align::Left);
        assert_eq!(
            o.place,
            Some(Place {
                cols: 40,
                rows: 10,
                x: 2,
                y: 3
            })
        );
        assert!(o.scale_up && o.placeholder && o.no_query && !o.trailing_newline);
        assert_eq!((o.z_index, o.loops), (-1, Some(0)));
        assert_eq!(o.transfer, Transfer::Stream);
        assert_eq!(o.passthrough, Passthrough::None);
        assert_eq!(o.stdin, Stdin::No);
        assert_eq!(o.fit, Fit::Both);
        assert_eq!(o.detection_timeout, Duration::from_millis(500));
        let sources: Vec<Source> = o.inputs.into_iter().map(|i| i.source).collect();
        assert_eq!(
            sources,
            [
                file("x.gif"),
                Source::Url("https://example.com/y.png".into()),
                Source::Stdin
            ]
        );
    }

    #[test]
    fn transfer_mode_takes_what_detect_support_prints() {
        for (mode, transfer) in [
            ("file", Transfer::File),
            ("files", Transfer::File),
            ("memory", Transfer::Memory),
            ("stream", Transfer::Stream),
            ("detect", Transfer::Detect),
        ] {
            let o = icat(&["--transfer-mode", mode, "x.png"]).unwrap();
            assert_eq!(o.transfer, transfer, "{mode}");
        }
        assert!(icat(&["--transfer-mode=shm", "x.png"]).is_err());
    }

    #[test]
    fn icat_errors() {
        assert!(icat(&["--align", "middle"]).is_err());
        assert!(icat(&["--place", "10x10"]).is_err());
        assert!(icat(&["--place", "0x10@1x1"]).is_err());
        assert!(icat(&["--place", "ax10@1x1"]).is_err());
        assert!(icat(&["-z"]).is_err());
        assert!(icat(&["-z", "x"]).is_err());
        assert!(icat(&["--detection-timeout", "nan"]).is_err());
        assert!(icat(&["--detection-timeout", "-1"]).is_err());
        assert!(icat(&["--no-such-option"]).is_err());
        assert!(
            icat(&["-W", "10"]).is_err(),
            "imgcat's options are not icat's"
        );
    }

    #[test]
    fn icat_double_dash_ends_options() {
        let o = icat(&["--", "-n", "--help"]).unwrap();
        assert!(o.trailing_newline && !o.help);
        assert_eq!(o.inputs.len(), 2);
        assert_eq!(o.inputs[0].source, file("-n"));
    }

    #[test]
    fn imgcat_defaults() {
        let o = imgcat(&["a.png"]).unwrap();
        assert_eq!(o.align, Align::Left);
        let i = &o.inputs[0];
        assert_eq!((i.width, i.height), (Dimension::Auto, Dimension::Auto));
        assert!(!i.stretch && !i.print_name);
        assert!(o.notes.is_empty());
    }

    #[test]
    fn imgcat_options_apply_to_the_files_after_them() {
        // The example from iTerm2's imgcat help.
        let o = imgcat(&[
            "-p",
            "-W",
            "500px",
            "-u",
            "http://host.tld/path/to/image.jpg",
            "-W",
            "80",
            "-f",
            "image.png",
        ])
        .unwrap();
        assert_eq!(o.inputs.len(), 2);
        let (a, b) = (&o.inputs[0], &o.inputs[1]);
        assert_eq!(
            a.source,
            Source::Url("http://host.tld/path/to/image.jpg".into())
        );
        assert_eq!(a.width, Dimension::Pixels(500));
        assert!(a.print_name);
        assert_eq!(b.source, file("image.png"));
        assert_eq!(b.width, Dimension::Cells(80));
        assert!(b.print_name);
    }

    #[test]
    fn imgcat_sizes_and_flags() {
        let o = imgcat(&[
            "-W",
            "250px",
            "-H",
            "250px",
            "-s",
            "avatar.png",
            "-r",
            "--height=50%",
            "b.png",
            "-W40",
            "-n",
            "c.png",
        ])
        .unwrap();
        let i = &o.inputs;
        assert!(i[0].stretch);
        assert_eq!(i[0].height, Dimension::Pixels(250));
        assert!(!i[1].stretch);
        assert_eq!(i[1].height, Dimension::Percent(50.0));
        assert_eq!(i[2].width, Dimension::Cells(40));
        assert!(!i[2].print_name);
    }

    #[test]
    fn imgcat_accepts_what_it_does_not_need() {
        let o = imgcat(&["-t", "image/png", "-l", "--legacy", "-", "--no-query"]).unwrap();
        assert_eq!(o.inputs[0].source, Source::Stdin);
        assert_eq!(o.notes.len(), 1, "one note for -l");
        assert!(o.no_query);
    }

    #[test]
    fn imgcat_errors() {
        assert!(imgcat(&["-W"]).is_err());
        assert!(imgcat(&["-W", "wide"]).is_err());
        assert!(imgcat(&["-H", "12pt"]).is_err());
        assert!(imgcat(&["-x"]).is_err());
        assert!(
            imgcat(&["--place", "1x1@0x0"]).is_err(),
            "icat's options are not imgcat's"
        );
    }

    #[test]
    fn help_for_both() {
        assert!(icat(&["--help"]).unwrap().help);
        assert!(imgcat(&["-h"]).unwrap().help);
        assert!(Flavor::Icat.usage().contains("--place"));
        assert!(Flavor::Imgcat.usage().contains("--preserve-aspect-ratio"));
    }
}
