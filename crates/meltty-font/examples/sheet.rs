//! Renders a sample sheet of the font system to a PNG, the way the painter
//! lays glyphs on the cell grid.
//!
//! ```text
//! cargo run -p meltty-font --example sheet -- out.png [--family NAME] [--size PT] [--scale F]
//! ```

use std::path::PathBuf;

use meltty_font::{BitmapKind, Decoration, FontSpec, FontSystem, GlyphBitmap, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const COLS: u32 = 72;
const BG: [u8; 3] = [0x1d, 0x1f, 0x21];
const FG: [u8; 3] = [0xe6, 0xe6, 0xe6];

struct Args {
    out: PathBuf,
    spec: FontSpec,
    scale: f32,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let mut out = None;
    let mut spec = FontSpec::default();
    let mut scale = 2.0;
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--family" => spec.family = Some(value("--family")?),
            "--size" => {
                spec.size = value("--size")?
                    .parse()
                    .map_err(|e| format!("--size: {e}"))?
            }
            "--scale" => {
                scale = value("--scale")?
                    .parse()
                    .map_err(|e| format!("--scale: {e}"))?
            }
            "--thicken" => {
                spec.thicken = value("--thicken")?
                    .parse()
                    .map_err(|e| format!("--thicken: {e}"))?
            }
            "--no-builtin" => spec.builtin_glyphs = false,
            "--no-ligatures" => {
                spec.features = vec!["-calt".parse().unwrap(), "-liga".parse().unwrap()]
            }
            _ if out.is_none() && !arg.starts_with("--") => out = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument {arg:?}")),
        }
    }
    Ok(Args {
        out: out.ok_or("usage: sheet OUT.png [--family NAME] [--size PT] [--scale F]")?,
        spec,
        scale,
    })
}

/// An RGB canvas.
struct Canvas {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Canvas {
        let rgb = BG.repeat((width * height) as usize);
        Canvas { width, height, rgb }
    }

    fn blend(&mut self, x: i32, y: i32, color: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height || alpha == 0 {
            return;
        }
        let i = (y as u32 * self.width + x as u32) as usize * 3;
        let a = alpha as u32;
        for c in 0..3 {
            let d = self.rgb[i + c] as u32;
            self.rgb[i + c] = ((color[c] as u32 * a + d * (255 - a) + 127) / 255) as u8;
        }
    }

    /// Draws a bitmap whose origin is at (x, y).
    fn draw(&mut self, b: &GlyphBitmap, x: i32, y: i32, color: [u8; 3]) {
        let (x0, y0) = (x + b.left, y - b.top);
        for row in 0..b.height {
            for col in 0..b.width {
                let (px, py) = (x0 + col as i32, y0 + row as i32);
                match b.kind {
                    BitmapKind::Mask => {
                        let a = b.data[(row * b.width + col) as usize];
                        self.blend(px, py, color, a);
                    }
                    BitmapKind::Color => {
                        let i = ((row * b.width + col) * 4) as usize;
                        let p = &b.data[i..i + 4];
                        if px < 0 || py < 0 || px as u32 >= self.width || py as u32 >= self.height {
                            continue;
                        }
                        // Premultiplied "over".
                        let j = (py as u32 * self.width + px as u32) as usize * 3;
                        let inv = 255 - p[3] as u32;
                        for c in 0..3 {
                            let d = self.rgb[j + c] as u32;
                            self.rgb[j + c] = (p[c] as u32 + (d * inv + 127) / 255).min(255) as u8;
                        }
                    }
                }
            }
        }
    }

    fn fill(&mut self, x: i32, y: i32, w: u32, h: u32, color: [u8; 3]) {
        for yy in y..y + h as i32 {
            for xx in x..x + w as i32 {
                self.blend(xx, yy, color, 255);
            }
        }
    }

    fn save(&self, path: &PathBuf) -> Result<(), String> {
        let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&self.rgb)
            .map_err(|e| e.to_string())
    }
}

/// One line of the sheet.
struct Line {
    text: String,
    style: Style,
    color: [u8; 3],
    /// Decorations drawn under every cell of the line, with their colour.
    decorations: Vec<(Decoration, [u8; 3])>,
}

fn line(text: &str) -> Line {
    styled(text, Style::Regular, FG)
}

fn styled(text: &str, style: Style, color: [u8; 3]) -> Line {
    Line {
        text: text.to_owned(),
        style,
        color,
        decorations: Vec::new(),
    }
}

fn decorated(text: &str, decorations: &[(Decoration, [u8; 3])]) -> Line {
    Line {
        decorations: decorations.to_vec(),
        ..line(text)
    }
}

fn sheet() -> Vec<Line> {
    vec![
        styled("ASCII", Style::Bold, [0x81, 0xa2, 0xbe]),
        line(" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        line("[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~  The quick brown fox jumps."),
        styled(
            "Bold: The quick brown fox jumps over 0123456789",
            Style::Bold,
            FG,
        ),
        styled(
            "Italic: The quick brown fox jumps over 0123456789",
            Style::Italic,
            FG,
        ),
        styled(
            "Bold italic: The quick brown fox 0123456789",
            Style::BoldItalic,
            FG,
        ),
        line("Accents: zażółć gęślą jaźń  e\u{301}a\u{308}o\u{302}  ÅÉÎÕÜ  Ωμέγα  Привет"),
        styled("Ligatures", Style::Bold, [0x81, 0xa2, 0xbe]),
        line("-> => <= >= != == === !== <-> |> <| :: ::: ... /* */ // www <!-- -->"),
        styled(
            "-> => <= >= != == === !== |> <| :: ... /* */ www",
            Style::Bold,
            FG,
        ),
        styled("Box drawing", Style::Bold, [0x81, 0xa2, 0xbe]),
        line("┌─┬─┐ ┏━┳━┓ ╔═╦═╗ ╭─┬─╮ ┍━┯━┑ ╓─╥─╖ ╒═╤═╕ ┄┄┄ ┈┈┈ ╌╌╌ ╱╲╱╲ ╳╳"),
        line("├─┼─┤ ┣━╋━┫ ╠═╬═╣ ├─┼─┤ ┝━┿━┥ ╟─╫─╢ ╞═╪═╡ ┆┇┊┋╎╏ ╲╱╲╱ ╳╳"),
        line("└─┴─┘ ┗━┻━┛ ╚═╩═╝ ╰─┴─╯ ┕━┷━┙ ╙─╨─╜ ╘═╧═╛ ╴╵╶╷╸╹╺╻ ╼╾╽╿ ┞┟┠┡┢"),
        styled("Blocks and mosaics", Style::Bold, [0x81, 0xa2, 0xbe]),
        line("▀▄█▌▐ ░▒▓ ▁▂▃▄▅▆▇█ ▏▎▍▌▋▊▉█ ▖▗▘▙▚▛▜▝▞▟ ▔▕ 🬀🬁🬂🬃🬄🬅🬆🬇🬈🬉🬊🬋🬌🬍🬎🬏🬐🬑🬒🬓🬔🬕🬖🬗🬘🬙🬚🬛🬜🬝🬞🬟"),
        line(
            "████████ ▀▀▀▀▄▄▄▄ 🮂🮃▀🮄🮅🮆█ 🭰🭱🭲🭳🭴🭵 🭶🭷🭸🭹🭺🭻 🭼🭽🭾🭿🮀🮁 🮇🮈▐🮉🮊🮋 🮌🮍🮎🮏 🬠🬡🬢🬣🬤🬥🬦🬧🬨🬩🬪🬫🬬🬭🬮🬯🬰🬱🬲🬳🬴🬵🬶🬷🬸🬹🬺🬻",
        ),
        line("🬼🬽🬾🬿🭀 🭁🭂🭃🭄🭅🭆 🭇🭈🭉🭊🭋 🭌🭍🭎🭏🭐🭑 🭒🭓🭔🭕🭖 🭗🭘🭙🭚🭛🭜 🭝🭞🭟🭠🭡 🭢🭣🭤🭥🭦🭧 🭨🭩🭪🭫🭬🭭🭮🭯 🮚🮛 ◢🭪▉🭨◣ 🭊🭂█🭍🬿 🬹🬹"),
        line("Braille: ⠁⠂⠄⡀⠈⠐⠠⢀ ⣿⣿⣿ ⡇⢸ ⣀⣤⣶⣿⣿⣶⣤⣀ ⢀⣠⣴⣾⣿⣷⣦⣄⡀ ⠉⠛⠿⣿ ⠊⠑⠔⠢ ⢎⡱ ⣏⣹"),
        line(
            "Powerline: \u{E0B0}\u{E0B1}\u{E0B2}\u{E0B3} \u{E0B4}\u{E0B5}\u{E0B6}\u{E0B7} \u{E0B8}\u{E0B9}\u{E0BA}\u{E0BB}\u{E0BC}\u{E0BD}\u{E0BE}\u{E0BF} █\u{E0B0} \u{E0B2}█\u{E0B0} \u{E0B6}██\u{E0B4}",
        ),
        styled("Emoji and CJK", Style::Bold, [0x81, 0xa2, 0xbe]),
        line("😀🚀🎉👍🏽 🇵🇱🇯🇵 👨\u{200D}👩\u{200D}👧 ❤\u{FE0F} ❤ 1\u{FE0F}\u{20E3} ✅ ⚡"),
        line("中文字符 日本語のテキスト 한국어 텍스트 | 漢字 かな カナ"),
        styled("中文 bold 日本語", Style::Bold, FG),
        styled("Decorations", Style::Bold, [0x81, 0xa2, 0xbe]),
        decorated("single underline gjpqy  ", &[(Decoration::Underline, FG)]),
        decorated(
            "double underline gjpqy  ",
            &[(Decoration::DoubleUnderline, FG)],
        ),
        decorated(
            "curly underline: speling misteak  ",
            &[(Decoration::CurlyUnderline, [0xcc, 0x66, 0x66])],
        ),
        decorated(
            "dotted underline gjpqy  ",
            &[(Decoration::DottedUnderline, FG)],
        ),
        decorated(
            "dashed underline gjpqy  ",
            &[(Decoration::DashedUnderline, FG)],
        ),
        decorated(
            "strikethrough, overline and both: Hxg  ",
            &[
                (Decoration::Strikethrough, FG),
                (Decoration::Overline, [0x81, 0xa2, 0xbe]),
            ],
        ),
        styled("Symbols and fallback", Style::Bold, [0x81, 0xa2, 0xbe]),
        line("→ ← ↑ ↓ ⇒ ∀ ∃ ∑ ∫ √ ∞ ≈ ≠ ≤ ≥ ⌘ ⌥ ⇧ ⏎ ★ ☆ ♠ ♥ ✓ ✗ € £ ¥"),
        line(
            "Nerd: \u{E0A0} \u{F07B} \u{F120} \u{E7A8} \u{F0E7} \u{F09B}  Tofu: \u{0378} \u{0379} \u{E01F0}",
        ),
    ]
}

fn main() -> Result<(), String> {
    let args = parse_args()?;
    let start = std::time::Instant::now();
    let mut fs = FontSystem::new(&args.spec, args.scale).map_err(|e| e.to_string())?;
    let ready = start.elapsed();
    let m = *fs.metrics();
    let (cw, ch) = (m.cell_width, m.cell_height);
    let lines = sheet();
    let pad = cw;
    let mut canvas = Canvas::new(COLS * cw + 2 * pad, lines.len() as u32 * ch + 2 * pad);

    for (row, line) in lines.iter().enumerate() {
        let y = pad as i32 + row as i32 * ch as i32;
        // Build the run the way the painter does: one grapheme per cell,
        // wide graphemes taking two cells.
        let mut columns = Vec::new();
        let mut col = 0u32;
        for (offset, grapheme) in line.text.grapheme_indices(true) {
            let width = grapheme.width().clamp(1, 2) as u32;
            columns.push((offset as u32, col, width));
            col += width;
        }
        let run = fs.shape_run(&line.text, line.style);
        for g in run.iter() {
            let cell = columns
                .iter()
                .rev()
                .find(|(offset, _, _)| *offset <= g.cluster)
                .copied()
                .unwrap_or((0, 0, 1));
            let (_, col, width) = cell;
            let Some(bitmap) = fs.rasterize(g.glyph, width as u8, 1.0) else {
                continue;
            };
            let x = pad as i32 + (col * cw) as i32 + g.x.round() as i32;
            let baseline = y + m.baseline as i32 - g.y.round() as i32;
            canvas.draw(&bitmap, x, baseline, line.color);
        }
        for &(decoration, color) in &line.decorations {
            let Some(bitmap) = fs.rasterize_decoration(decoration, 1, 1.0) else {
                continue;
            };
            for col in 0..col {
                let x = pad as i32 + (col * cw) as i32;
                canvas.draw(&bitmap, x, y + m.baseline as i32, color);
            }
        }
        // Faint cell grid on the left margin to judge alignment.
        canvas.fill(0, y, 2, 1, [0x40, 0x40, 0x40]);
    }
    canvas.save(&args.out)?;
    eprintln!(
        "font system ready in {ready:.1?}, sheet in {:.1?}: {} ({}x{} cells of {cw}x{ch} px)",
        start.elapsed(),
        args.out.display(),
        COLS,
        lines.len()
    );
    Ok(())
}
