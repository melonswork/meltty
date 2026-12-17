//! Showing images: the terminal's answers decide the protocol and the
//! transfer, the window's size decides the images' size.

use std::ffi::OsString;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::os::fd::AsFd;
use std::path::Path;

use crate::args::{self, Align, Fit, Flavor, Input, Options, Passthrough, Source, Stdin, Transfer};
use crate::fit::{self, Dimension, SizeRequest};
use crate::image::{self, Header};
use crate::kitty::{self, Format, Loops, Medium, Out, Placement, Transmission, Wrap};
use crate::query::{self, Support};
use crate::transfer;
use crate::tty::{self, Tty, WinSize};
use crate::{Error, iterm, sixel};

/// Cell size assumed when the terminal does not say.
const DEFAULT_CELL: (u32, u32) = (10, 20);

/// Largest cell width or height believed, in pixels.
const MAX_CELL: u32 = 1000;

/// Window size assumed without a terminal.
const DEFAULT_WINDOW: (u16, u16) = (80, 24);

/// Exit status of a usage error.
const USAGE: u8 = 2;

/// Run the viewer with the arguments after the program name; returns the
/// exit status.
pub fn run(flavor: Flavor, args: impl IntoIterator<Item = OsString>) -> u8 {
    let name = flavor.name();
    let options = match args::parse(flavor, args) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("{name}: {e}\n\n{}", flavor.usage());
            return USAGE;
        }
    };
    if options.help {
        print!("{}", flavor.usage());
        return 0;
    }
    for note in &options.notes {
        eprintln!("{note}");
    }
    let needs_images = !(options.clear
        || options.clear_all
        || options.detect_support
        || options.print_window_size);
    let inputs = inputs(&options);
    if needs_images && inputs.is_empty() {
        eprintln!("{name}: no image given\n\n{}", flavor.usage());
        return USAGE;
    }
    if options.place.is_some() && inputs.len() > 1 {
        eprintln!("{name}: --place shows one image");
        return USAGE;
    }
    let stdout = io::stdout();
    let stdout_tty = stdout.is_terminal();
    let terminal = Terminal::find(&options, stdout_tty, |name| {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    });
    if terminal.support.interrupted {
        return 130;
    }
    let out = Out::new(
        BufWriter::with_capacity(1 << 16, stdout.lock()),
        terminal.wrap,
    );
    match show_all(&options, &inputs, &terminal, out) {
        Ok(status) => {
            if options.hold
                && let Ok(tty) = Tty::open()
            {
                // Whatever happens, the images were shown.
                let _ = tty.wait_key();
            }
            status
        }
        // The reader went away (`icat … | head`): nothing to complain about.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(e) => {
            eprintln!("{name}: {e}");
            1
        }
    }
}

/// The protocol images are shown with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// The kitty graphics protocol.
    Kitty,
    /// iTerm2's inline images.
    Iterm,
    /// Sixel graphics.
    Sixel,
    /// None the terminal is known to show.
    None,
}

/// How image data reaches a kitty terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Files (temporary files, or PNG files as they are).
    File,
    /// Shared memory.
    Memory,
    /// In the escape codes.
    Stream,
}

/// What is known about the terminal.
#[derive(Debug, Clone)]
pub struct Terminal {
    /// Its size.
    pub size: WinSize,
    /// Its cell size in pixels.
    pub cell: (u32, u32),
    /// Its answers (or what is assumed without them).
    pub support: Support,
    /// Wrapping for tmux.
    pub wrap: Wrap,
    /// The protocol to use.
    pub protocol: Protocol,
    /// How data reaches it.
    pub delivery: Delivery,
    /// Show images with Unicode placeholders.
    pub placeholder: bool,
    /// A warning for stderr (the terminal did not answer).
    pub warning: Option<String>,
}

impl Terminal {
    /// Find out about the terminal: its size from the kernel, the rest
    /// from asking it (unless the options or the situation rule that
    /// out). `env` reads environment variables.
    pub fn find(
        options: &Options,
        stdout_tty: bool,
        env: impl Fn(&str) -> Option<String>,
    ) -> Terminal {
        let tty = Tty::open().ok();
        let stdout = io::stdout();
        let size = options.window_size.or_else(|| {
            (stdout_tty.then(|| WinSize::of(stdout.as_fd())).flatten())
                .or_else(|| tty.as_ref().and_then(|t| WinSize::of(t.fd())))
        });
        let wrap = match options.passthrough {
            Passthrough::Tmux => Wrap::Tmux,
            Passthrough::None => Wrap::None,
            Passthrough::Detect if env("TMUX").is_some() => Wrap::Tmux,
            Passthrough::Detect => Wrap::None,
        };
        let cell_known = size.and_then(|s| s.cell_size()).is_some();
        // tmux answers for itself and keeps the terminal's answers, so
        // asking through it says nothing.
        let usable = tty
            .as_ref()
            .filter(|t| wrap == Wrap::None && tty::is_terminal(t.fd()) && t.in_foreground());
        let wants_answers = options.transfer == Transfer::Detect
            || !cell_known
            || options.detect_support
            || options.print_window_size;
        let asked = match usable {
            Some(t) if !options.no_query && wants_answers => {
                query::detect(t, options.detection_timeout, !cell_known).ok()
            }
            _ => None,
        };
        Terminal::from_answers(options, size, wrap, stdout_tty, asked, env)
    }

    /// Decide from the window size and the answers (`None`: not asked).
    pub fn from_answers(
        options: &Options,
        size: Option<WinSize>,
        wrap: Wrap,
        stdout_tty: bool,
        asked: Option<Support>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Terminal {
        let mut warning = None;
        let support = match asked {
            Some(support) if support.answered || support.interrupted => support,
            Some(support) => {
                warning = Some(
                    "the terminal did not answer; trying the kitty graphics protocol".to_owned(),
                );
                Support {
                    direct: true,
                    ..support
                }
            }
            // Not asked: assume the kitty graphics protocol, and what the
            // options say about the transfer.
            None => Support {
                direct: true,
                file: options.transfer == Transfer::File,
                memory: options.transfer == Transfer::Memory,
                ..Support::default()
            },
        };
        let size = options.window_size.or(size).unwrap_or(WinSize {
            cols: DEFAULT_WINDOW.0,
            rows: DEFAULT_WINDOW.1,
            width_px: 0,
            height_px: 0,
        });
        // The terminal's answers are untrusted: only plausible cells.
        let plausible =
            |&(w, h): &(u32, u32)| (1..=MAX_CELL).contains(&w) && (1..=MAX_CELL).contains(&h);
        let cell = size
            .cell_size()
            .or(support.cell_size.filter(plausible))
            .or_else(|| {
                let (w, h) = support.window_pixels?;
                Some((w / u32::from(size.cols), h / u32::from(size.rows))).filter(plausible)
            })
            .unwrap_or(DEFAULT_CELL);
        let protocol = if support.kitty() {
            Protocol::Kitty
        } else if iterm::supported(support.version.as_deref(), &env) {
            Protocol::Iterm
        } else if support.sixel {
            Protocol::Sixel
        } else {
            Protocol::None
        };
        let delivery = if !stdout_tty {
            // Output to a file or pipe must hold the images themselves.
            Delivery::Stream
        } else {
            match options.transfer {
                Transfer::File => Delivery::File,
                Transfer::Memory => Delivery::Memory,
                Transfer::Stream => Delivery::Stream,
                Transfer::Detect if support.file => Delivery::File,
                Transfer::Detect if support.memory => Delivery::Memory,
                Transfer::Detect => Delivery::Stream,
            }
        };
        Terminal {
            size,
            cell,
            support,
            wrap,
            protocol,
            delivery,
            placeholder: options.placeholder || wrap == Wrap::Tmux,
            warning,
        }
    }

    /// The text area's size in pixels.
    pub fn pixels(&self) -> (u32, u32) {
        (
            u32::from(self.size.cols).saturating_mul(self.cell.0),
            u32::from(self.size.rows).saturating_mul(self.cell.1),
        )
    }
}

/// The images to show: the command line's, and standard input when
/// `--stdin` says so.
fn inputs(options: &Options) -> Vec<Input> {
    let mut inputs = Vec::new();
    for input in &options.inputs {
        match &input.source {
            Source::File(path) if path.is_dir() => {
                let mut files = Vec::new();
                image::image_files(path, &mut files);
                inputs.extend(files.into_iter().map(|file| Input {
                    source: Source::File(file),
                    ..input.clone()
                }));
            }
            _ => inputs.push(input.clone()),
        }
    }
    let read_stdin = match options.stdin {
        Stdin::Yes => true,
        Stdin::No => false,
        // Not when the files given were directories without images.
        Stdin::Detect => options.inputs.is_empty() && !io::stdin().is_terminal(),
    };
    if read_stdin && !inputs.iter().any(|i| i.source == Source::Stdin) {
        inputs.push(Input {
            source: Source::Stdin,
            width: Dimension::Auto,
            height: Dimension::Auto,
            stretch: false,
            print_name: false,
        });
    }
    inputs
}

/// Show every image; returns the exit status.
fn show_all<W: Write>(
    options: &Options,
    inputs: &[Input],
    terminal: &Terminal,
    mut out: Out<W>,
) -> io::Result<u8> {
    let name = options.flavor.name();
    if options.print_window_size {
        let (w, h) = terminal.pixels();
        out.text(format!("{w}x{h}").as_bytes())?;
        out.flush()?;
        return Ok(0);
    }
    if options.detect_support {
        // kitty's icat's words, which --transfer-mode takes back.
        let mode = match (terminal.protocol, terminal.delivery) {
            (Protocol::Kitty, Delivery::File) if terminal.support.answered => "files",
            (Protocol::Kitty, Delivery::Memory) if terminal.support.answered => "memory",
            (Protocol::Kitty, _) if terminal.support.answered || terminal.wrap == Wrap::Tmux => {
                "stream"
            }
            _ => return Ok(1),
        };
        eprintln!("{mode}");
        return Ok(0);
    }
    if options.clear_all {
        kitty::delete_every_image(&mut out)?;
    } else if options.clear {
        kitty::delete_all(&mut out)?;
    }
    if options.clear || options.clear_all {
        out.flush()?;
        return Ok(0);
    }
    if terminal.protocol == Protocol::None {
        eprintln!(
            "{name}: this terminal shows no images with the kitty graphics protocol, iTerm2's or sixel"
        );
        return Ok(1);
    }
    if let Some(warning) = &terminal.warning {
        eprintln!("{name}: {warning}");
    }
    let mut status = 0;
    let mut next_id = options.image_id;
    for input in inputs {
        // kitten icat's ids from --image-id: one each, never 0.
        let id = (next_id != 0).then(|| {
            let id = next_id;
            next_id = next_id.wrapping_add(1).max(1);
            id
        });
        let source = match &input.source {
            Source::File(path) => image::read_file(path),
            Source::Url(url) => image::read_url(url),
            Source::Stdin => image::read_stdin(),
        };
        let shown = source.and_then(|source| {
            show(options, terminal, &mut out, input, &source, id)?;
            Ok(source)
        });
        match shown {
            Ok(source) => {
                if input.print_name {
                    out.text(format!("{}\n", source.name).as_bytes())?;
                }
                out.flush()?;
            }
            Err(Error::Io(e)) => return Err(e),
            Err(e) => {
                out.flush()?;
                let what = match &input.source {
                    Source::File(path) => path.display().to_string(),
                    Source::Url(url) => url.clone(),
                    Source::Stdin => "standard input".to_owned(),
                };
                match e {
                    Error::Read(..) => eprintln!("{name}: {e}"),
                    e => eprintln!("{name}: {what}: {e}"),
                }
                status = 1;
            }
        }
    }
    if options.hold {
        // Then wait for a key (`run`), like kitten icat.
        out.text(b"\r")?;
        if options.place.is_some() {
            out.text(b"\n")?;
        }
        out.flush()?;
    }
    Ok(status)
}

/// The size request for an input.
pub fn size_request(options: &Options, terminal: &Terminal, input: &Input) -> SizeRequest {
    let (win_w, win_h) = terminal.pixels();
    let (cw, ch) = terminal.cell;
    let mut req = SizeRequest::default();
    if let Some(place) = options.place {
        req.max_width = Some(place.cols * cw);
        req.max_height = Some(place.rows * ch);
        req.scale_up = options.scale_up;
    } else if options.flavor == Flavor::Imgcat {
        req.width = input.width.pixels(cw, win_w);
        req.height = input.height.pixels(ch, win_h);
        req.stretch = input.stretch;
        req.max_width = Some(win_w);
    } else {
        // Leave a row for the prompt when fitting the height.
        let rows = u32::from(terminal.size.rows.saturating_sub(1).max(1));
        if matches!(options.fit, Fit::Width | Fit::Both) {
            req.max_width = Some(win_w);
        }
        if matches!(options.fit, Fit::Height | Fit::Both) {
            req.max_height = Some(rows * ch);
        }
        req.scale_up = options.scale_up && options.fit != Fit::None;
    }
    if terminal.placeholder && terminal.protocol == Protocol::Kitty {
        // Placeholders number at most this many rows and columns.
        let max = kitty::MAX_PLACEHOLDER_CELLS;
        req.max_width = Some(req.max_width.unwrap_or(u32::MAX).min(max * cw));
        req.max_height = Some(req.max_height.unwrap_or(u32::MAX).min(max * ch));
    }
    req
}

/// Show one image.
fn show<W: Write>(
    options: &Options,
    terminal: &Terminal,
    out: &mut Out<W>,
    input: &Input,
    source: &image::Source,
    id: Option<u32>,
) -> Result<(), Error> {
    let header = image::header(&source.data)?;
    let req = size_request(options, terminal, input);
    let size = fit::fit((header.width, header.height), &req);
    let (cols, rows) = fit::cells(size, terminal.cell);
    let offset = match options.align {
        _ if options.place.is_some() => 0,
        Align::Left => 0,
        Align::Center => u32::from(terminal.size.cols).saturating_sub(cols) / 2,
        Align::Right => u32::from(terminal.size.cols).saturating_sub(cols),
    };
    let layout = Layout {
        cols,
        rows,
        offset,
        align_left: options.align == Align::Left,
        place: options.place,
        trailing_newline: options.trailing_newline,
        id,
    };
    match terminal.protocol {
        Protocol::Iterm => {
            let stretched = req.stretch && req.width.is_some() && req.height.is_some();
            // Changed pixels go as a PNG (an animation as its first frame).
            let changed = match options.changes_pixels() {
                true => Some(adjusted_png(options, &source.data, size)?),
                false => None,
            };
            let data = changed.as_deref().unwrap_or(&source.data);
            layout.before(out, false)?;
            iterm::show(out, &source.name, data, cols, rows, !stretched)?;
            layout.after_iterm(out)?;
        }
        Protocol::Kitty => show_kitty(options, terminal, out, source, &header, size, &layout)?,
        Protocol::Sixel => {
            // The first frame, at the size it is shown at.
            let mut still = image::decode(&source.data, size)?;
            image::adjust(&mut still, options.background, options.mirror);
            layout.before(out, false)?;
            out.text(&sixel::encode(&still))?;
            layout.after_sixel(out)?;
        }
        Protocol::None => {}
    }
    Ok(())
}

/// The image decoded at `size`, changed as the options ask, as a PNG.
fn adjusted_png(options: &Options, data: &[u8], size: (u32, u32)) -> Result<Vec<u8>, Error> {
    let mut still = image::decode(data, size)?;
    image::adjust(&mut still, options.background, options.mirror);
    let mut png = Vec::new();
    still
        .write_to(&mut io::Cursor::new(&mut png), ::image::ImageFormat::Png)
        .map_err(|e| Error::Decode(e.to_string()))?;
    Ok(png)
}

/// Where an image goes and where the cursor goes after it.
struct Layout {
    cols: u32,
    rows: u32,
    /// Columns from the left edge (for centred or right alignment).
    offset: u32,
    align_left: bool,
    place: Option<args::Place>,
    trailing_newline: bool,
    /// The kitty graphics id asked for (`--image-id`).
    id: Option<u32>,
}

impl Layout {
    /// Move the cursor to where the image's top left corner goes.
    /// `line_start`: go to the start of the line even when aligned left.
    fn before<W: Write>(&self, out: &mut Out<W>, line_start: bool) -> io::Result<()> {
        if let Some(place) = self.place {
            out.text(format!("\x1b7\x1b[{};{}H", place.y + 1, place.x + 1).as_bytes())?;
        } else if !self.align_left || line_start {
            out.text(b"\r")?;
            if self.offset > 0 {
                out.text(format!("\x1b[{}C", self.offset).as_bytes())?;
            }
        }
        Ok(())
    }

    /// After a kitty placement that left the cursor at its top left
    /// corner: below the image, or right of its last row.
    fn after_kitty<W: Write>(&self, out: &mut Out<W>) -> io::Result<()> {
        if self.place.is_some() {
            return out.text(b"\x1b8");
        }
        if self.trailing_newline {
            out.text(&b"\r\n".repeat(self.rows as usize))
        } else {
            // Index (ESC D) moves down a line, scrolling at the bottom,
            // without changing the column.
            out.text(&b"\x1bD".repeat(self.rows.saturating_sub(1) as usize))?;
            out.text(format!("\x1b[{}C", self.cols).as_bytes())
        }
    }

    /// After a sixel image, which leaves the cursor on its last row at
    /// its left edge (xterm).
    fn after_sixel<W: Write>(&self, out: &mut Out<W>) -> io::Result<()> {
        if self.place.is_some() {
            out.text(b"\x1b8")
        } else if self.trailing_newline {
            out.text(b"\r\n")
        } else {
            out.text(format!("\x1b[{}C", self.cols).as_bytes())
        }
    }

    /// After an iTerm2 image, which moves the cursor past itself.
    fn after_iterm<W: Write>(&self, out: &mut Out<W>) -> io::Result<()> {
        if self.place.is_some() {
            out.text(b"\x1b8")
        } else if self.trailing_newline {
            out.text(b"\r\n")
        } else {
            Ok(())
        }
    }

    /// Unicode placeholders for image `id`, row by row; the cursor ends
    /// below them, or right of the last row.
    fn placeholders<W: Write>(&self, out: &mut Out<W>, id: u32) -> io::Result<()> {
        for row in 0..self.rows {
            if let Some(place) = self.place {
                if row == 0 {
                    out.text(b"\x1b7")?;
                }
                out.text(format!("\x1b[{};{}H", place.y + 1 + row, place.x + 1).as_bytes())?;
            } else {
                if row > 0 {
                    out.text(b"\r\n")?;
                }
                self.before(out, true)?;
            }
            kitty::placeholder_row(out, id, row, self.cols)?;
        }
        if self.place.is_some() {
            out.text(b"\x1b8")
        } else if self.trailing_newline {
            out.text(b"\r\n")
        } else {
            Ok(())
        }
    }
}

/// Image data ready for the kitty protocol.
enum Pixels<'a> {
    /// A PNG as it is.
    Png {
        data: &'a [u8],
        path: Option<&'a Path>,
    },
    /// Decoded pixels.
    Rgba(&'a ::image::RgbaImage),
}

/// Show an image with the kitty graphics protocol: one transmission
/// placed at the cursor, then any further animation frames.
fn show_kitty<W: Write>(
    options: &Options,
    terminal: &Terminal,
    out: &mut Out<W>,
    source: &image::Source,
    header: &Header,
    size: (u32, u32),
    layout: &Layout,
) -> Result<(), Error> {
    let animate = header.animated && options.loops != Some(0);
    let mut animation = if animate {
        Some(image::decode_animation(&source.data, header.format, size)?)
    } else {
        None
    };
    for frame in animation.iter_mut().flat_map(|a| &mut a.frames) {
        image::adjust(&mut frame.image, options.background, options.mirror);
    }
    let mut still;
    let first = match &animation {
        Some(a) => Pixels::Rgba(&a.frames[0].image),
        // A PNG that needs no change goes as it is, if it is whole.
        None if header.format == ::image::ImageFormat::Png
            && !header.oriented
            && !options.changes_pixels()
            && size == (header.width, header.height)
            && image::png_decodes(&source.data) =>
        {
            Pixels::Png {
                data: &source.data,
                path: source.path.as_deref(),
            }
        }
        None => {
            still = image::decode(&source.data, size)?;
            image::adjust(&mut still, options.background, options.mirror);
            Pixels::Rgba(&still)
        }
    };
    let id = layout.id.unwrap_or_else(|| image_id(terminal.placeholder));
    let placement = Placement {
        cols: if terminal.placeholder { layout.cols } else { 0 },
        rows: if terminal.placeholder { layout.rows } else { 0 },
        z: options.z_index,
        virtual_placement: terminal.placeholder,
    };
    if !terminal.placeholder {
        layout.before(out, false)?;
    }
    send(out, terminal.delivery, id, &first, Action::Show(&placement))?;
    if let Some(animation) = animation.as_ref().filter(|a| a.frames.len() > 1) {
        for frame in &animation.frames[1..] {
            let pixels = Pixels::Rgba(&frame.image);
            send(
                out,
                terminal.delivery,
                id,
                &pixels,
                Action::Frame(frame.delay_ms),
            )?;
        }
        let loops = match (options.loops, animation.loops) {
            (Some(n), _) if n < 0 => Loops::Infinite,
            (Some(n), _) => Loops::Times(n.unsigned_abs()),
            (None, None) => Loops::Infinite,
            (None, Some(n)) => Loops::Times(n.get()),
        };
        kitty::animate(out, id, animation.frames[0].delay_ms, loops)?;
    }
    if terminal.placeholder {
        layout.placeholders(out, id)?;
    } else {
        layout.after_kitty(out)?;
    }
    Ok(())
}

/// An image id unlikely to be in use. For placeholders it fits a
/// 256-colour index plus the high byte, which survive tmux without true
/// colour.
fn image_id(placeholder: bool) -> u32 {
    let n = transfer::unique();
    if placeholder {
        let low = 1 + (n % 255) as u32;
        let high = 1 + (n >> 8) as u32 % 255;
        high << 24 | low
    } else {
        (n as u32).max(1)
    }
}

/// What a transmission does.
enum Action<'a> {
    /// Show the image at the cursor.
    Show(&'a Placement),
    /// Add an animation frame shown this many milliseconds.
    Frame(u32),
}

/// Transmit `pixels` as image `id`. A file or shared memory object that
/// cannot be made falls back to the stream.
fn send<W: Write>(
    out: &mut Out<W>,
    delivery: Delivery,
    id: u32,
    pixels: &Pixels<'_>,
    action: Action<'_>,
) -> io::Result<()> {
    let (format, raw): (Format, &[u8]) = match pixels {
        Pixels::Png { data, .. } => (Format::Png, data),
        Pixels::Rgba(img) => (
            Format::Rgba {
                width: img.width(),
                height: img.height(),
            },
            img.as_raw(),
        ),
    };
    let emit = |out: &mut Out<W>, medium: Medium<'_>| {
        let t = Transmission { id, format, medium };
        match action {
            Action::Show(p) => kitty::show(out, &t, p),
            Action::Frame(gap) => kitty::frame(out, &t, gap),
        }
    };
    match delivery {
        Delivery::File => {
            if let Pixels::Png {
                path: Some(path), ..
            } = pixels
            {
                let path = path.as_os_str().as_encoded_bytes();
                return emit(
                    out,
                    Medium::File {
                        path,
                        size: raw.len(),
                    },
                );
            }
            if let Ok(path) = transfer::temp_file(raw) {
                let bytes = path.as_os_str().as_encoded_bytes();
                return emit(
                    out,
                    Medium::TempFile {
                        path: bytes,
                        size: raw.len(),
                    },
                );
            }
        }
        Delivery::Memory => {
            if let Ok(name) = transfer::shared_memory(raw) {
                return emit(
                    out,
                    Medium::SharedMemory {
                        name: name.as_bytes(),
                        size: raw.len(),
                    },
                );
            }
        }
        Delivery::Stream => {}
    }
    match format {
        Format::Png => emit(
            out,
            Medium::Direct {
                data: raw,
                compressed: false,
            },
        ),
        Format::Rgba { .. } => {
            let data = miniz_oxide::deflate::compress_to_vec_zlib(raw, 3);
            emit(
                out,
                Medium::Direct {
                    data: &data,
                    compressed: true,
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::tests::{gif, png};
    use meltty_term::graphics::ImageDraw;
    use meltty_term::{TermConfig, TermSize};
    use std::path::PathBuf;
    use std::time::Instant;

    fn window() -> WinSize {
        WinSize {
            cols: 80,
            rows: 24,
            width_px: 800,
            height_px: 480,
        }
    }

    fn kitty(file: bool, memory: bool) -> Support {
        Support {
            answered: true,
            direct: true,
            file,
            memory,
            ..Support::default()
        }
    }

    fn scratch(name: &str, data: &[u8]) -> String {
        let dir = std::env::temp_dir().join(format!("meltty-icat-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, data).unwrap();
        path.display().to_string()
    }

    /// Run `args` against a terminal that answered `support`: the output
    /// and the exit status.
    fn run_with(flavor: Flavor, args: &[&str], support: Support) -> (Vec<u8>, u8) {
        let options = args::parse(flavor, args.iter().map(OsString::from)).unwrap();
        let wrap = match options.passthrough {
            Passthrough::Tmux => Wrap::Tmux,
            _ => Wrap::None,
        };
        let terminal =
            Terminal::from_answers(&options, Some(window()), wrap, true, Some(support), |_| {
                None
            });
        let mut buf = Vec::new();
        let status = show_all(
            &options,
            &inputs(&options),
            &terminal,
            Out::new(&mut buf, terminal.wrap),
        )
        .unwrap();
        (buf, status)
    }

    fn icat(args: &[&str]) -> Vec<u8> {
        let (out, status) = run_with(Flavor::Icat, args, kitty(false, false));
        assert_eq!(status, 0);
        out
    }

    /// meltty's terminal, 80×24 cells of 10×20 pixels, after `bytes`.
    fn term(bytes: &[u8]) -> meltty_term::Terminal {
        let size = TermSize {
            cols: 80,
            rows: 24,
            cell_width: 10,
            cell_height: 20,
        };
        let mut t = meltty_term::Terminal::new(size, TermConfig::default());
        t.advance(bytes);
        t
    }

    fn draws(t: &mut meltty_term::Terminal) -> Vec<ImageDraw> {
        let mut out = Vec::new();
        t.image_draws(Instant::now(), &mut out);
        out
    }

    /// The one image drawn: x, y, width, height in pixels.
    fn drawn(bytes: &[u8]) -> (f32, f32, f32, f32) {
        let mut t = term(bytes);
        let d = draws(&mut t);
        assert_eq!(
            d.len(),
            1,
            "{:?}",
            String::from_utf8_lossy(&bytes[..bytes.len().min(300)])
        );
        (d[0].dst.x, d[0].dst.y, d[0].dst.width, d[0].dst.height)
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    #[test]
    fn small_png_is_centred_and_the_cursor_goes_below() {
        let file = scratch("small.png", &png(200, 100));
        let out = icat(&[&file]);
        assert!(text(&out).contains("f=100"), "sent as it is");
        assert_eq!(drawn(&out), (300.0, 0.0, 200.0, 100.0));
        let t = term(&out);
        assert_eq!((t.cursor().row, t.cursor().col), (5, 0));
    }

    /// A 2 × 1 PNG: a transparent pixel, then a red one.
    fn half_transparent() -> Vec<u8> {
        let img = ::image::RgbaImage::from_raw(2, 1, vec![0, 0, 255, 0, 255, 0, 0, 255]).unwrap();
        let mut out = Vec::new();
        img.write_to(&mut io::Cursor::new(&mut out), ::image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// The pixels of the one image drawn.
    fn shown_pixels(bytes: &[u8]) -> Vec<u8> {
        let mut t = term(bytes);
        let key = draws(&mut t)[0].image;
        t.image_pixels(key).unwrap().rgba.to_vec()
    }

    #[test]
    fn image_ids_window_size_and_hold() {
        let a = scratch("ids-a.png", &png(600, 100));
        let b = scratch("ids-b.png", &png(10, 10));
        let args = [
            "--image-id=7",
            "--use-window-size=40,10,400,200",
            "--hold",
            &a,
            &b,
        ];
        let out = icat(&args);
        let out_text = text(&out);
        assert!(
            out_text.contains("i=7,") && out_text.contains("i=8,"),
            "{out_text}"
        );
        assert!(out.ends_with(b"\r"), "held at the start of the line");
        // Shrunk to the given window, 400 pixels wide.
        let mut t = term(&out);
        let d = draws(&mut t);
        assert_eq!((d[0].dst.x, d[0].dst.width), (0.0, 400.0));
    }

    #[test]
    fn sixel_when_the_terminal_has_only_that() {
        let file = scratch("sixel.png", &png(100, 40));
        let xterm = Support {
            answered: true,
            sixel: true,
            version: Some("XTerm(390)".into()),
            ..Support::default()
        };
        let (out, status) = run_with(Flavor::Icat, &["--align=left", &file], xterm);
        assert_eq!(status, 0);
        assert!(
            out.starts_with(b"\x1bP0;1;0q\"1;1;100;40#"),
            "{}",
            text(&out[..40])
        );
        assert_eq!(drawn(&out), (0.0, 0.0, 100.0, 40.0));
        let t = term(&out);
        assert_eq!((t.cursor().row, t.cursor().col), (2, 0), "below the image");
        let px = shown_pixels(&out);
        for (i, want) in [(0, [0, 0, 128]), (99 * 4 + 39 * 400, [99, 39, 128])] {
            for (a, b) in px[i..i + 3].iter().zip(want) {
                assert!(a.abs_diff(b) <= 16, "{:?} for {want:?}", &px[i..i + 3]);
            }
        }
    }

    #[test]
    fn background_and_mirror_change_the_pixels() {
        let file = scratch("half.png", &half_transparent());
        let out = icat(&["--background=#00ff00", "--mirror=horizontal", &file]);
        assert!(!text(&out).contains("f=100"), "not the file as it is");
        assert_eq!(shown_pixels(&out), [255, 0, 0, 255, 0, 255, 0, 255]);
        // Over iTerm2's protocol, as a PNG.
        let (out, status) = run_with(
            Flavor::Icat,
            &["--background=white", &file],
            Support {
                answered: true,
                version: Some("iTerm2 3.5.10".into()),
                ..Support::default()
            },
        );
        assert_eq!(status, 0);
        assert!(text(&out).contains("\x1b]1337;File="));
        assert_eq!(shown_pixels(&out), [255, 255, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn a_directory_shows_the_images_in_it_and_under_it() {
        let dir = std::env::temp_dir().join(format!("meltty-icat-dir-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("b.PNG"), png(10, 10)).unwrap();
        std::fs::write(dir.join("sub/a.png"), png(20, 10)).unwrap();
        std::fs::write(dir.join("notes.txt"), "not an image").unwrap();
        let options = args::parse(Flavor::Icat, [dir.as_os_str().to_owned()]).unwrap();
        let files: Vec<Source> = inputs(&options).into_iter().map(|i| i.source).collect();
        assert_eq!(
            files,
            [
                Source::File(dir.join("b.PNG")),
                Source::File(dir.join("sub/a.png"))
            ]
        );
        let out = icat(&[dir.to_str().unwrap()]);
        assert_eq!(draws(&mut term(&out)).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_and_shared_memory_reach_the_terminal() {
        let file = scratch("local.png", &png(30, 20));
        let (out, _) = run_with(Flavor::Icat, &["--align=left", &file], kitty(true, true));
        assert!(text(&out).contains(",t=f,"), "the PNG file itself");
        assert_eq!(drawn(&out), (0.0, 0.0, 30.0, 20.0));
        let (out, _) = run_with(
            Flavor::Icat,
            &["--align=left", "--transfer-mode=memory", &file],
            kitty(true, true),
        );
        assert!(text(&out).contains(",t=s,"));
        assert_eq!(drawn(&out), (0.0, 0.0, 30.0, 20.0));
        // Decoded pixels go in a temporary file.
        let jpeg = {
            let img = ::image::RgbImage::from_pixel(40, 10, ::image::Rgb([200, 10, 10]));
            let mut data = Vec::new();
            img.write_to(
                &mut std::io::Cursor::new(&mut data),
                ::image::ImageFormat::Jpeg,
            )
            .unwrap();
            scratch("photo.jpg", &data)
        };
        let (out, _) = run_with(Flavor::Icat, &["--align=left", &jpeg], kitty(true, false));
        assert!(text(&out).contains(",t=t,"), "{}", text(&out));
        assert_eq!(drawn(&out), (0.0, 0.0, 40.0, 10.0));
    }

    #[test]
    fn wide_images_shrink_to_the_window() {
        let file = scratch("wide.png", &png(2000, 400));
        let out = icat(&[&file]);
        assert!(
            text(&out).contains("f=32,s=800,v=160"),
            "scaled and sent as pixels"
        );
        assert!(text(&out).contains("o=z"), "compressed in the stream");
        assert_eq!(drawn(&out), (0.0, 0.0, 800.0, 160.0));
        assert_eq!(term(&out).cursor().row, 8);
        // Scaled up only when asked.
        let small = scratch("tiny.png", &png(40, 20));
        let out = icat(&["--scale-up", &small]);
        assert_eq!(drawn(&out), (0.0, 0.0, 800.0, 400.0));
        // Fitting the height leaves a row for the prompt.
        let tall = scratch("tall.png", &png(20, 40));
        let out = icat(&["--scale-up", "--fit=both", "--align=left", &tall]);
        assert_eq!(drawn(&out), (0.0, 0.0, 230.0, 460.0));
    }

    #[test]
    fn imgcat_sizes() {
        let file = scratch("sizes.png", &png(200, 100));
        let imgcat = |args: &[&str]| {
            let (out, status) = run_with(Flavor::Imgcat, args, kitty(false, false));
            assert_eq!(status, 0);
            drawn(&out)
        };
        assert_eq!(imgcat(&[&file]), (0.0, 0.0, 200.0, 100.0), "left, own size");
        assert_eq!(imgcat(&["-W", "10", &file]), (0.0, 0.0, 100.0, 50.0));
        assert_eq!(imgcat(&["-W", "50%", &file]), (0.0, 0.0, 400.0, 200.0));
        assert_eq!(imgcat(&["-H", "60px", &file]), (0.0, 0.0, 120.0, 60.0));
        assert_eq!(
            imgcat(&["-W", "2", "-H", "2", "-s", &file]),
            (0.0, 0.0, 20.0, 40.0)
        );
        assert_eq!(
            imgcat(&["-W", "2", "-H", "2", &file]),
            (0.0, 0.0, 20.0, 10.0)
        );
        let (out, _) = run_with(Flavor::Imgcat, &["-p", &file], kitty(false, false));
        assert!(text(&out).ends_with(&format!("{file}\n")));
    }

    #[test]
    fn animated_gif_sends_its_frames() {
        let file = scratch("anim.gif", &gif(8, 4, 3));
        let out = icat(&["--align=left", &file]);
        let s = text(&out);
        assert_eq!(s.matches("a=f,").count(), 2);
        assert!(s.contains("a=a,") && s.contains(",s=3,v=1"), "{s}");
        let mut t = term(&out);
        assert_eq!(draws(&mut t).len(), 1);
        assert!(
            t.image_stats().bytes >= 3 * 8 * 4 * 4,
            "three frames stored"
        );
        // --loop 0: the first frame only; --loop 2: twice.
        let s = text(&icat(&["-l", "0", &file]));
        assert!(!s.contains("a=f,") && !s.contains("a=a,"));
        let s = text(&icat(&["-l", "2", &file]));
        assert!(s.contains(",s=3,v=3"));
    }

    #[test]
    fn placeholders_show_the_image() {
        let file = scratch("ph.png", &png(200, 100));
        let out = icat(&["--unicode-placeholder", "--align=left", &file]);
        let s = text(&out);
        assert!(s.contains("U=1") && s.contains("c=20,r=5"));
        assert_eq!(s.matches('\u{10EEEE}').count(), 100);
        let mut t = term(&out);
        let d = draws(&mut t);
        assert!(!d.is_empty());
        assert_eq!(t.cursor().row, 5);
    }

    /// The bytes tmux would pass on: wrapped sequences unwrapped.
    fn untmux(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i..].starts_with(b"\x1bPtmux;") {
                i += 7;
                while i < bytes.len() {
                    match (bytes[i], bytes.get(i + 1)) {
                        (0x1b, Some(0x1b)) => {
                            out.push(0x1b);
                            i += 2;
                        }
                        (0x1b, Some(b'\\')) => {
                            i += 2;
                            break;
                        }
                        (b, _) => {
                            out.push(b);
                            i += 1;
                        }
                    }
                }
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        out
    }

    #[test]
    fn tmux_wraps_the_graphics_and_uses_placeholders() {
        let file = scratch("tmux.png", &png(50, 40));
        let out = icat(&["--passthrough=tmux", &file]);
        assert!(out.starts_with(b"\x1bPtmux;\x1b\x1b_G"));
        let s = text(&out);
        assert!(s.contains("\x1b[38;5;"), "placeholders as plain text");
        assert!(!s.contains("t=f") && !s.contains("t=s") && !s.contains("t=t"));
        let mut t = term(&untmux(&out));
        assert!(!draws(&mut t).is_empty());
    }

    #[test]
    fn place_puts_the_image_in_the_box_and_restores_the_cursor() {
        let file = scratch("place.png", &png(400, 100));
        let out = icat(&["--place", "20x5@10x2", &file]);
        assert_eq!(drawn(&out), (100.0, 40.0, 200.0, 50.0));
        let t = term(&out);
        assert_eq!((t.cursor().row, t.cursor().col), (0, 0));
    }

    #[test]
    fn no_trailing_newline_leaves_the_cursor_right_of_the_image() {
        let file = scratch("nonl.png", &png(55, 45));
        let out = icat(&["-n", "--align=left", &file]);
        let t = term(&out);
        assert_eq!((t.cursor().row, t.cursor().col), (2, 6));
    }

    #[test]
    fn broken_files_are_reported_and_the_rest_shown() {
        let bad = scratch("bad.png", b"\x89PNG\r\n\x1a\nnope");
        let good = scratch("good.png", &png(10, 10));
        let missing = PathBuf::from(&good).with_file_name("missing.png");
        let missing = missing.display().to_string();
        let (out, status) = run_with(Flavor::Icat, &[&bad, &missing, &good], kitty(false, false));
        assert_eq!(status, 1);
        assert_eq!(drawn(&out).2, 10.0);
    }

    #[test]
    fn a_truncated_png_is_reported_not_sent() {
        // Its header is whole, the rest is not: it shows at its own size,
        // which would have sent it as it is.
        let whole = png(200, 100);
        let truncated = scratch("truncated.png", &whole[..300]);
        for support in [kitty(false, false), kitty(true, false)] {
            let (out, status) = run_with(Flavor::Icat, &[&truncated], support);
            assert_eq!(status, 1);
            assert!(out.is_empty(), "{}", text(&out));
        }
    }

    #[test]
    fn iterm2_images_when_the_terminal_has_no_kitty_graphics() {
        let file = scratch("iterm.png", &png(100, 40));
        let iterm = Support {
            answered: true,
            version: Some("iTerm2 3.5.10".into()),
            ..Support::default()
        };
        let (out, status) = run_with(Flavor::Imgcat, &[&file], iterm.clone());
        assert_eq!(status, 0);
        assert!(out.starts_with(b"\x1b]1337;File=inline=1;size="));
        // meltty shows those too.
        assert_eq!(drawn(&out).2, 100.0);
        let xterm = Support {
            version: Some("XTerm(390)".into()),
            ..iterm
        };
        let (out, status) = run_with(Flavor::Icat, &[&file], xterm);
        assert_eq!(status, 1);
        assert!(out.is_empty());
    }

    #[test]
    fn silent_terminal_is_tried_with_the_stream() {
        let options = args::parse(Flavor::Icat, [OsString::from("x.png")]).unwrap();
        let t = Terminal::from_answers(
            &options,
            None,
            Wrap::None,
            true,
            Some(Support::default()),
            |_| None,
        );
        assert_eq!(t.protocol, Protocol::Kitty);
        assert_eq!(t.delivery, Delivery::Stream);
        assert!(t.warning.is_some());
        assert_eq!((t.size.cols, t.size.rows, t.cell), (80, 24, DEFAULT_CELL));
        // Output to a file holds the images themselves.
        let t = Terminal::from_answers(
            &options,
            None,
            Wrap::None,
            false,
            Some(kitty(true, true)),
            |_| None,
        );
        assert_eq!(t.delivery, Delivery::Stream);
        let t = Terminal::from_answers(
            &options,
            None,
            Wrap::None,
            true,
            Some(kitty(true, true)),
            |_| None,
        );
        assert_eq!(t.delivery, Delivery::File);
    }

    #[test]
    fn implausible_cell_sizes_are_ignored() {
        let options = args::parse(Flavor::Icat, [OsString::from("x.png")]).unwrap();
        let hostile = Support {
            cell_size: Some((u32::MAX, u32::MAX)),
            window_pixels: Some((u32::MAX, 0)),
            ..kitty(false, false)
        };
        let size = WinSize {
            width_px: 0,
            height_px: 0,
            ..window()
        };
        let t = Terminal::from_answers(
            &options,
            Some(size),
            Wrap::None,
            true,
            Some(hostile),
            |_| None,
        );
        assert_eq!(t.cell, DEFAULT_CELL);
        let honest = Support {
            cell_size: Some((9, 18)),
            ..kitty(false, false)
        };
        let t =
            Terminal::from_answers(&options, Some(size), Wrap::None, true, Some(honest), |_| {
                None
            });
        assert_eq!(t.cell, (9, 18));
        assert_eq!(t.pixels(), (720, 432));
    }

    #[test]
    fn clear_and_window_size() {
        let (out, status) = run_with(Flavor::Icat, &["--clear"], kitty(false, false));
        assert_eq!(status, 0);
        assert_eq!(text(&out), "\x1b_Ga=d,d=A,q=2\x1b\\");
        let (out, _) = run_with(Flavor::Icat, &["--clear-all"], kitty(false, false));
        assert_eq!(text(&out), "\x1b_Ga=d,d=R,x=0,y=4294967295,q=2\x1b\\");
        let (out, _) = run_with(Flavor::Icat, &["--print-window-size"], kitty(false, false));
        assert_eq!(text(&out), "800x480");
        let size = ["--print-window-size", "--use-window-size=40,10,400,200"];
        let (out, _) = run_with(Flavor::Icat, &size, kitty(false, false));
        assert_eq!(text(&out), "400x200");
        let (_, status) = run_with(Flavor::Icat, &["--detect-support"], kitty(true, false));
        assert_eq!(status, 0);
        let (_, status) = run_with(Flavor::Icat, &["--detect-support"], Support::default());
        assert_eq!(status, 1);
    }
}
