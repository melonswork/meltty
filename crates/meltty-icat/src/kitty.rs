//! The kitty graphics protocol, the client side: commands split into
//! chunks, tmux passthrough, animation frames and Unicode placeholders.
//!
//! <https://sw.kovidgoyal.net/kitty/graphics-protocol/>

use std::fmt::{Display, Write as _};
use std::io::{self, Write};

use crate::base64;

/// Most base64 bytes in one command (the protocol's limit for chunks).
pub const CHUNK: usize = 4096;

/// Raw bytes per chunk: every chunk but the last encodes to exactly
/// [`CHUNK`] bytes, without padding, as the protocol requires.
const RAW_CHUNK: usize = CHUNK / 4 * 3;

/// Largest width or height the protocol accepts (kitty's and meltty's
/// limit).
pub const MAX_DIMENSION: u32 = 10_000;

/// The Unicode placeholder character.
pub const PLACEHOLDER: char = '\u{10EEEE}';

/// The diacritics that number rows and columns of Unicode placeholders,
/// the number being the index (kitty's `rowcolumn-diacritics.txt`).
const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];

/// Most rows and columns Unicode placeholders can number.
pub const MAX_PLACEHOLDER_CELLS: u32 = DIACRITICS.len() as u32;

/// How escape sequences reach the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    /// Written as they are.
    None,
    /// Inside tmux: wrapped in its passthrough sequence (`DCS tmux;`,
    /// every ESC doubled), which tmux forwards to the terminal when its
    /// `allow-passthrough` option is on.
    Tmux,
}

/// Where escape sequences and text are written.
pub struct Out<W: Write> {
    w: W,
    wrap: Wrap,
    seq: Vec<u8>,
}

impl<W: Write> Out<W> {
    /// Output to `w`.
    pub fn new(w: W, wrap: Wrap) -> Out<W> {
        Out {
            w,
            wrap,
            seq: Vec::with_capacity(CHUNK + 256),
        }
    }

    /// How sequences are wrapped.
    pub fn wrap(&self) -> Wrap {
        self.wrap
    }

    /// Write an escape sequence meant for the terminal itself (wrapped
    /// for tmux).
    pub fn seq(&mut self, seq: &[u8]) -> io::Result<()> {
        match self.wrap {
            Wrap::None => self.w.write_all(seq),
            Wrap::Tmux => {
                self.w.write_all(b"\x1bPtmux;")?;
                for part in seq.split_inclusive(|&b| b == 0x1b) {
                    self.w.write_all(part)?;
                    if part.last() == Some(&0x1b) {
                        self.w.write_all(b"\x1b")?;
                    }
                }
                self.w.write_all(b"\x1b\\")
            }
        }
    }

    /// Write text and control functions (cursor movement, colours) that
    /// whatever reads the output handles itself, tmux included.
    pub fn text(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.w.write_all(bytes)
    }

    /// Flush the writer.
    pub fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }

    /// The writer.
    pub fn into_inner(self) -> W {
        self.w
    }

    /// Write one graphics command, `ESC _ G <keys> ; <base64 payload>
    /// ESC \`, split into chunks (`m=1` on all but the last) of at most
    /// [`CHUNK`] base64 bytes. Continuation chunks carry only `m` and
    /// the quiet key `q`, as the protocol asks.
    pub fn command(&mut self, keys: &Keys, payload: &[u8]) -> io::Result<()> {
        let mut chunks = payload.chunks(RAW_CHUNK).peekable();
        let mut first = true;
        loop {
            let chunk = chunks.next().unwrap_or(&[]);
            let more = chunks.peek().is_some();
            let mut seq = std::mem::take(&mut self.seq);
            seq.clear();
            seq.extend_from_slice(b"\x1b_G");
            if first {
                seq.extend_from_slice(keys.0.as_bytes());
                if more {
                    seq.extend_from_slice(if keys.0.is_empty() { b"m=1" } else { b",m=1" });
                }
            } else {
                seq.extend_from_slice(if more { b"m=1" } else { b"m=0" });
                if let Some(q) = keys.get('q') {
                    seq.extend_from_slice(b",q=");
                    seq.extend_from_slice(q.as_bytes());
                }
            }
            if !chunk.is_empty() {
                seq.push(b';');
                base64::encode_into(chunk, &mut seq);
            }
            seq.extend_from_slice(b"\x1b\\");
            let written = self.seq(&seq);
            self.seq = seq;
            written?;
            first = false;
            if !more {
                return Ok(());
            }
        }
    }
}

/// The control data of a command: `key=value` pairs separated by commas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys(String);

impl Keys {
    /// No keys.
    pub fn new() -> Keys {
        Keys::default()
    }

    /// Add `key=value`.
    pub fn add(mut self, key: char, value: impl Display) -> Keys {
        if !self.0.is_empty() {
            self.0.push(',');
        }
        let _ = write!(self.0, "{key}={value}");
        self
    }

    /// The value of `key`, if it was added.
    pub fn get(&self, key: char) -> Option<&str> {
        self.0.split(',').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k.len() == 1 && k.starts_with(key)).then_some(v)
        })
    }

    /// The keys as they are sent.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The format of transmitted data (`f`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A PNG file (`f=100`): the terminal decodes it.
    Png,
    /// 8-bit RGBA pixels (`f=32`), row by row.
    Rgba {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
}

/// How transmitted data reaches the terminal (`t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium<'a> {
    /// In the escape sequences, base64 encoded (`t=d`): works over ssh.
    /// `compressed`: the data is zlib compressed (`o=z`).
    Direct {
        /// The data.
        data: &'a [u8],
        /// Whether `data` is zlib compressed.
        compressed: bool,
    },
    /// A file the terminal reads (`t=f`) and leaves alone.
    File {
        /// Absolute path.
        path: &'a [u8],
        /// Bytes to read.
        size: usize,
    },
    /// A temporary file the terminal reads and deletes (`t=t`); its name
    /// contains `tty-graphics-protocol`.
    TempFile {
        /// Absolute path.
        path: &'a [u8],
        /// Bytes to read.
        size: usize,
    },
    /// A POSIX shared memory object the terminal reads and unlinks
    /// (`t=s`).
    SharedMemory {
        /// The object's name.
        name: &'a [u8],
        /// Bytes to read.
        size: usize,
    },
}

/// Image data to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transmission<'a> {
    /// Image id (`i`), not 0.
    pub id: u32,
    /// Data format.
    pub format: Format,
    /// How the data is sent.
    pub medium: Medium<'a>,
}

impl Transmission<'_> {
    /// Keys and payload of the transmission, with action `action`. Every
    /// command is quiet (`q=2`): the terminal sends no answers, which
    /// would end up in the shell's input.
    fn keys(&self, action: char) -> (Keys, &[u8]) {
        let mut keys = Keys::new().add('a', action).add('i', self.id).add('q', 2);
        keys = match self.format {
            Format::Png => keys.add('f', 100),
            Format::Rgba { width, height } => keys.add('f', 32).add('s', width).add('v', height),
        };
        match self.medium {
            Medium::Direct { data, compressed } => {
                if compressed {
                    keys = keys.add('o', 'z');
                }
                (keys, data)
            }
            Medium::File { path, size } => (keys.add('t', 'f').add('S', size), path),
            Medium::TempFile { path, size } => (keys.add('t', 't').add('S', size), path),
            Medium::SharedMemory { name, size } => (keys.add('t', 's').add('S', size), name),
        }
    }
}

/// How an image is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// Columns and rows of the box the image is fitted into; 0 leaves
    /// the image at its own size. Virtual placements need both.
    pub cols: u32,
    /// See `cols`.
    pub rows: u32,
    /// Stacking order (`z`): negative values go under the text.
    pub z: i32,
    /// A virtual placement (`U=1`), shown by Unicode placeholders.
    pub virtual_placement: bool,
}

/// Transmit an image and place it at the cursor (`a=T`), leaving the
/// cursor where it is (`C=1`): the caller moves it past the image.
pub fn show<W: Write>(out: &mut Out<W>, t: &Transmission<'_>, p: &Placement) -> io::Result<()> {
    let (mut keys, payload) = t.keys('T');
    keys = keys.add('C', 1);
    if p.cols != 0 {
        keys = keys.add('c', p.cols);
    }
    if p.rows != 0 {
        keys = keys.add('r', p.rows);
    }
    if p.z != 0 {
        keys = keys.add('z', p.z);
    }
    if p.virtual_placement {
        keys = keys.add('U', 1);
    }
    out.command(&keys, payload)
}

/// Add an animation frame to image `t.id` (`a=f`), shown for `gap_ms`
/// milliseconds. Frames are whole images: they replace the canvas
/// (`X=1`) rather than being blended onto the previous one.
pub fn frame<W: Write>(out: &mut Out<W>, t: &Transmission<'_>, gap_ms: u32) -> io::Result<()> {
    let (keys, payload) = t.keys('f');
    out.command(&keys.add('X', 1).add('z', gap_ms.max(1)), payload)
}

/// How often an animation plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loops {
    /// Forever.
    Infinite,
    /// This many times (at least once).
    Times(u32),
}

/// Start the animation of image `id` (`a=a`): the first frame shows for
/// `first_gap_ms` (it was transmitted without a gap), then it runs
/// (`s=3`) `loops` times (`v`: 1 is forever, n is n − 1 loops).
pub fn animate<W: Write>(
    out: &mut Out<W>,
    id: u32,
    first_gap_ms: u32,
    loops: Loops,
) -> io::Result<()> {
    let base = Keys::new().add('a', 'a').add('i', id).add('q', 2);
    out.command(&base.clone().add('r', 1).add('z', first_gap_ms.max(1)), &[])?;
    let v = match loops {
        Loops::Infinite => 1,
        Loops::Times(n) => n.max(1).saturating_add(1),
    };
    out.command(&base.add('s', 3).add('v', v), &[])
}

/// Delete every image with an id, on the screen or in the scrollback,
/// like kitten icat's `--clear-all` (`a=d,d=R,x=0,y=4294967295`).
pub fn delete_every_image<W: Write>(out: &mut Out<W>) -> io::Result<()> {
    let keys = Keys::new().add('a', 'd').add('d', 'R').add('x', 0);
    out.command(&keys.add('y', u32::MAX).add('q', 2), &[])
}

/// Delete every image placement on the screen and the images nothing
/// else shows (`a=d,d=A`).
pub fn delete_all<W: Write>(out: &mut Out<W>) -> io::Result<()> {
    out.command(&Keys::new().add('a', 'd').add('d', 'A').add('q', 2), &[])
}

/// Write row `row` of the Unicode placeholders of image `id`, `cols`
/// cells: the image id in the foreground colour (a 256-colour index when
/// it fits in 8 bits plus the high byte, which also survives tmux
/// without true colour; else 24 bits), and row, column and the id's
/// most significant byte in diacritics on every cell. Rows and columns
/// past [`MAX_PLACEHOLDER_CELLS`] are not written.
pub fn placeholder_row<W: Write>(out: &mut Out<W>, id: u32, row: u32, cols: u32) -> io::Result<()> {
    let Some(&row_mark) = DIACRITICS.get(row as usize) else {
        return Ok(());
    };
    let mut text = String::with_capacity(cols as usize * 12 + 24);
    let high = id >> 24;
    if id & 0x00ff_ff00 == 0 {
        let _ = write!(text, "\x1b[38;5;{}m", id & 0xff);
    } else {
        let [_, r, g, b] = id.to_be_bytes();
        let _ = write!(text, "\x1b[38;2;{r};{g};{b}m");
    }
    let mark = |n: u32| char::from_u32(n).unwrap_or(PLACEHOLDER);
    for col in 0..cols.min(MAX_PLACEHOLDER_CELLS) {
        text.push(PLACEHOLDER);
        text.push(mark(row_mark));
        text.push(mark(DIACRITICS[col as usize]));
        if high != 0 {
            text.push(mark(DIACRITICS[high as usize]));
        }
    }
    text.push_str("\x1b[39m");
    out.text(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out() -> Out<Vec<u8>> {
        Out::new(Vec::new(), Wrap::None)
    }

    fn text(out: Out<Vec<u8>>) -> String {
        String::from_utf8(out.into_inner()).unwrap()
    }

    /// The commands in `s`: (control data, payload) pairs.
    fn commands(s: &str) -> Vec<(String, String)> {
        s.split("\x1b\\")
            .filter(|c| !c.is_empty())
            .map(|c| {
                let body = c.strip_prefix("\x1b_G").expect("a graphics command");
                let (keys, payload) = body.split_once(';').unwrap_or((body, ""));
                (keys.to_owned(), payload.to_owned())
            })
            .collect()
    }

    #[test]
    fn keys_are_comma_separated() {
        let keys = Keys::new().add('a', 'T').add('i', 7).add('q', 2);
        assert_eq!(keys.as_str(), "a=T,i=7,q=2");
        assert_eq!(keys.get('q'), Some("2"));
        assert_eq!(keys.get('x'), None);
    }

    #[test]
    fn small_command_is_one_sequence() {
        let mut o = out();
        o.command(&Keys::new().add('a', 'q'), b"abc").unwrap();
        assert_eq!(text(o), "\x1b_Ga=q;YWJj\x1b\\");
        let mut o = out();
        o.command(&Keys::new().add('a', 'd'), &[]).unwrap();
        assert_eq!(text(o), "\x1b_Ga=d\x1b\\");
    }

    #[test]
    fn large_payloads_are_chunked() {
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let mut o = out();
        o.command(&Keys::new().add('a', 'T').add('q', 2), &data)
            .unwrap();
        let cmds = commands(&text(o));
        assert_eq!(cmds.len(), 4, "3072 + 3072 + 3072 + 784 bytes");
        assert_eq!(cmds[0].0, "a=T,q=2,m=1");
        assert_eq!(cmds[1].0, "m=1,q=2");
        assert_eq!(cmds[2].0, "m=1,q=2");
        assert_eq!(cmds[3].0, "m=0,q=2");
        for (_, payload) in &cmds[..3] {
            assert_eq!(payload.len(), CHUNK);
            assert!(!payload.contains('='), "no padding inside the data");
        }
        assert!(cmds[3].1.len() <= CHUNK);
        let joined: String = cmds.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(joined.as_bytes(), base64::encode(&data));
    }

    #[test]
    fn exactly_one_chunk_has_no_more_key() {
        let mut o = out();
        o.command(&Keys::new().add('a', 't'), &[7; RAW_CHUNK])
            .unwrap();
        let cmds = commands(&text(o));
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].0, "a=t");
        assert_eq!(cmds[0].1.len(), CHUNK);
    }

    #[test]
    fn tmux_passthrough_doubles_escapes() {
        let mut o = Out::new(Vec::new(), Wrap::Tmux);
        o.command(&Keys::new().add('a', 'd'), &[]).unwrap();
        o.text(b"\r\n").unwrap();
        assert_eq!(text(o), "\x1bPtmux;\x1b\x1b_Ga=d\x1b\x1b\\\x1b\\\r\n");
    }

    #[test]
    fn show_transmits_and_places_without_moving_the_cursor() {
        let mut o = out();
        let t = Transmission {
            id: 42,
            format: Format::Rgba {
                width: 2,
                height: 1,
            },
            medium: Medium::Direct {
                data: &[1, 2, 3, 4, 5, 6, 7, 8],
                compressed: false,
            },
        };
        let p = Placement {
            cols: 0,
            rows: 0,
            z: -1,
            virtual_placement: false,
        };
        show(&mut o, &t, &p).unwrap();
        let cmds = commands(&text(o));
        assert_eq!(cmds[0].0, "a=T,i=42,q=2,f=32,s=2,v=1,C=1,z=-1");
        assert_eq!(cmds[0].1, "AQIDBAUGBwg=");
    }

    #[test]
    fn files_and_shared_memory_send_their_names() {
        let cases = [
            (
                Medium::File {
                    path: b"/x/a.png",
                    size: 10,
                },
                "t=f,S=10",
            ),
            (
                Medium::TempFile {
                    path: b"/tmp/tty-graphics-protocol-1",
                    size: 20,
                },
                "t=t,S=20",
            ),
            (
                Medium::SharedMemory {
                    name: b"/icat-1",
                    size: 30,
                },
                "t=s,S=30",
            ),
        ];
        for (medium, expected) in cases {
            let mut o = out();
            let t = Transmission {
                id: 1,
                format: Format::Png,
                medium,
            };
            let p = Placement {
                cols: 10,
                rows: 5,
                z: 0,
                virtual_placement: true,
            };
            show(&mut o, &t, &p).unwrap();
            let cmds = commands(&text(o));
            assert_eq!(
                cmds[0].0,
                format!("a=T,i=1,q=2,f=100,{expected},C=1,c=10,r=5,U=1")
            );
        }
    }

    #[test]
    fn animation_commands() {
        let mut o = out();
        let t = Transmission {
            id: 9,
            format: Format::Rgba {
                width: 1,
                height: 1,
            },
            medium: Medium::Direct {
                data: &[0; 4],
                compressed: false,
            },
        };
        frame(&mut o, &t, 70).unwrap();
        animate(&mut o, 9, 100, Loops::Infinite).unwrap();
        animate(&mut o, 9, 0, Loops::Times(2)).unwrap();
        let keys: Vec<String> = commands(&text(o)).into_iter().map(|c| c.0).collect();
        assert_eq!(
            keys,
            [
                "a=f,i=9,q=2,f=32,s=1,v=1,X=1,z=70",
                "a=a,i=9,q=2,r=1,z=100",
                "a=a,i=9,q=2,s=3,v=1",
                "a=a,i=9,q=2,r=1,z=1",
                "a=a,i=9,q=2,s=3,v=3",
            ]
        );
    }

    #[test]
    fn placeholders_number_rows_and_columns() {
        let mut o = out();
        placeholder_row(&mut o, 5, 1, 2).unwrap();
        let s = text(o);
        assert_eq!(
            s,
            "\x1b[38;5;5m\u{10EEEE}\u{030D}\u{0305}\u{10EEEE}\u{030D}\u{030D}\x1b[39m"
        );
        // The high byte goes in a third diacritic; the colour keeps 8 bits.
        let mut o = out();
        placeholder_row(&mut o, 3 << 24 | 200, 0, 1).unwrap();
        assert_eq!(
            text(o),
            "\x1b[38;5;200m\u{10EEEE}\u{0305}\u{0305}\u{0310}\x1b[39m"
        );
        // Other ids take 24 bits of colour.
        let mut o = out();
        placeholder_row(&mut o, 0x0001_0203, 0, 1).unwrap();
        assert!(text(o).starts_with("\x1b[38;2;1;2;3m"));
        // Rows past the table are not written.
        let mut o = out();
        placeholder_row(&mut o, 1, MAX_PLACEHOLDER_CELLS, 1).unwrap();
        assert!(text(o).is_empty());
    }

    #[test]
    fn diacritics_are_sorted_and_combining() {
        assert!(DIACRITICS.windows(2).all(|w| w[0] < w[1]));
        assert!(DIACRITICS.iter().all(|&c| char::from_u32(c).is_some()));
    }
}
