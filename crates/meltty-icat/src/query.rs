//! Asking the terminal what it supports, the way kitty's icat does:
//! three graphics queries (`a=q`) that send a 1×1 image directly, in a
//! temporary file and in shared memory (an `OK` for the file or memory
//! means the terminal can read this machine's files), optionally the
//! cell and window size in pixels, the terminal's name (XTVERSION), and
//! last the primary device attributes, which every terminal answers:
//! once they arrive, every other answer has too.

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::kitty::{Keys, Out, Wrap};
use crate::reply::Scanner;
use crate::transfer;
use crate::tty::Tty;

/// Image ids of the three queries.
const DIRECT_ID: u32 = 31;
const FILE_ID: u32 = 32;
const MEMORY_ID: u32 = 33;

/// What the terminal supports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Support {
    /// The terminal answered (its device attributes arrived).
    pub answered: bool,
    /// The kitty graphics protocol, data sent in escape sequences.
    pub direct: bool,
    /// Image data in (temporary) files.
    pub file: bool,
    /// Image data in shared memory.
    pub memory: bool,
    /// Cell size in pixels.
    pub cell_size: Option<(u32, u32)>,
    /// Text area size in pixels.
    pub window_pixels: Option<(u32, u32)>,
    /// Sixel graphics (device attribute 4).
    pub sixel: bool,
    /// The terminal's name and version.
    pub version: Option<String>,
    /// Ctrl-C was typed while waiting.
    pub interrupted: bool,
}

impl Support {
    /// Whether the kitty graphics protocol works.
    pub fn kitty(&self) -> bool {
        self.direct || self.file || self.memory
    }
}

/// The query, and the files it made for it.
pub struct Probe {
    /// What to write to the terminal.
    pub bytes: Vec<u8>,
    file: Option<PathBuf>,
    memory: Option<String>,
}

impl Probe {
    /// Make the query; `ask_size`: also ask for the cell and window size
    /// in pixels.
    pub fn new(ask_size: bool) -> Probe {
        // Three bytes: one RGB pixel.
        const PIXEL: &[u8] = &[1, 2, 3];
        let file = transfer::temp_file(PIXEL).ok();
        let memory = transfer::shared_memory(PIXEL).ok();
        let mut out = Out::new(Vec::new(), Wrap::None);
        let query = |id: u32| {
            Keys::new()
                .add('a', 'q')
                .add('i', id)
                .add('s', 1)
                .add('v', 1)
                .add('f', 24)
        };
        // Writing to a Vec cannot fail.
        let _ = out.command(&query(DIRECT_ID), PIXEL);
        if let Some(path) = &file {
            let path = path.as_os_str().as_encoded_bytes();
            let _ = out.command(&query(FILE_ID).add('t', 't'), path);
        }
        if let Some(name) = &memory {
            let keys = query(MEMORY_ID).add('t', 's').add('S', PIXEL.len());
            let _ = out.command(&keys, name.as_bytes());
        }
        let mut bytes = out.into_inner();
        if ask_size {
            bytes.extend_from_slice(b"\x1b[16t\x1b[14t");
        }
        bytes.extend_from_slice(b"\x1b[>q\x1b[c");
        Probe {
            bytes,
            file,
            memory,
        }
    }

    /// Read the answers in `scanner` and remove the files the terminal
    /// did not take.
    pub fn finish(self, scanner: &Scanner) -> Support {
        let a = &scanner.answers;
        let attributes = a.attributes.as_deref().unwrap_or(&[]);
        let support = Support {
            answered: a.attributes.is_some(),
            direct: a.ok(DIRECT_ID),
            file: self.file.is_some() && a.ok(FILE_ID),
            memory: self.memory.is_some() && a.ok(MEMORY_ID),
            cell_size: a.cell_size,
            window_pixels: a.window_pixels,
            sixel: attributes.contains(&4),
            version: a.version.clone(),
            interrupted: a.interrupted,
        };
        self.cleanup();
        support
    }

    /// Remove the query's files (a terminal that read them deleted them
    /// already).
    pub fn cleanup(&self) {
        if let Some(path) = &self.file {
            transfer::remove_temp_file(path);
        }
        if let Some(name) = &self.memory {
            transfer::remove_shared_memory(name);
        }
    }
}

/// Ask the terminal `tty`, waiting at most `timeout` for its answers.
pub fn detect(tty: &Tty, timeout: Duration, ask_size: bool) -> io::Result<Support> {
    let probe = Probe::new(ask_size);
    let mut scanner = Scanner::new();
    let deadline = Instant::now() + timeout;
    let asked = tty.ask(&probe.bytes, deadline, |bytes| scanner.feed(bytes));
    let support = probe.finish(&scanner);
    asked.map(|_| support)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tty::tests::pty;
    use std::os::fd::AsRawFd;

    #[test]
    fn probe_asks_in_order_ending_with_device_attributes() {
        let probe = Probe::new(true);
        let text = String::from_utf8_lossy(&probe.bytes).into_owned();
        assert!(text.starts_with("\x1b_Ga=q,i=31,s=1,v=1,f=24;AQID\x1b\\"));
        assert!(text.ends_with("\x1b[16t\x1b[14t\x1b[>q\x1b[c"), "{text:?}");
        if probe.file.is_some() {
            assert!(text.contains("i=32,s=1,v=1,f=24,t=t;"));
        }
        if probe.memory.is_some() {
            assert!(text.contains("i=33,s=1,v=1,f=24,t=s,S=3;"));
        }
        probe.cleanup();
        let probe = Probe::new(false);
        assert!(!String::from_utf8_lossy(&probe.bytes).contains("\x1b[16t"));
        probe.cleanup();
    }

    #[test]
    fn answers_become_support() {
        let probe = Probe::new(false);
        let (file, memory) = (probe.file.clone(), probe.memory.clone());
        let mut scanner = Scanner::new();
        scanner.feed(b"\x1b_Gi=31;OK\x1b\\\x1b_Gi=32;OK\x1b\\\x1b_Gi=33;ENOENT:no\x1b\\");
        scanner.feed(b"\x1b[6;20;10t\x1bP>|meltty 0.1\x1b\\\x1b[?62;4;22c");
        let support = probe.finish(&scanner);
        assert!(support.answered && support.direct && support.kitty());
        assert_eq!(support.file, file.is_some());
        assert!(!support.memory);
        assert!(support.sixel);
        assert_eq!(support.cell_size, Some((10, 20)));
        assert_eq!(support.version.as_deref(), Some("meltty 0.1"));
        // The query's files are gone.
        if let Some(path) = file {
            assert!(!path.exists());
        }
        if let Some(name) = memory {
            transfer::remove_shared_memory(&name);
        }
    }

    #[test]
    fn terminal_without_graphics() {
        let probe = Probe::new(false);
        let mut scanner = Scanner::new();
        scanner.feed(b"\x1b[?1;2c");
        let support = probe.finish(&scanner);
        assert!(support.answered && !support.kitty() && !support.sixel);
    }

    #[test]
    fn silent_terminal_gives_up_at_the_timeout() {
        let (_master, slave) = pty();
        let tty = Tty::from_fd(slave);
        let start = Instant::now();
        let support = detect(&tty, Duration::from_millis(200), false).unwrap();
        assert!(!support.answered && !support.kitty());
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    /// A pseudo-terminal whose other side is meltty's own terminal: the
    /// queries are parsed by it and its replies written back.
    #[test]
    fn meltty_terminal_supports_every_transfer() {
        use meltty_term::{TermConfig, TermEvent, TermSize, Terminal};
        let (master, slave) = pty();
        let tty = Tty::from_fd(slave);
        let terminal = std::thread::spawn(move || {
            let size = TermSize {
                cols: 80,
                rows: 24,
                cell_width: 10,
                cell_height: 20,
            };
            let mut term = Terminal::new(size, TermConfig::default());
            let fd = master.as_raw_fd();
            let mut buf = [0u8; 4096];
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                // SAFETY: reading into a valid buffer from an open fd.
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    break;
                }
                term.advance(&buf[..n as usize]);
                for event in term.drain_events().collect::<Vec<_>>() {
                    if let TermEvent::PtyWrite(reply) = event {
                        // SAFETY: writing a valid buffer to an open fd.
                        unsafe { libc::write(fd, reply.as_ptr().cast(), reply.len()) };
                        if reply.ends_with(b"c") {
                            return master;
                        }
                    }
                }
            }
            master
        });
        let support = detect(&tty, Duration::from_secs(5), true).unwrap();
        let _master = terminal.join().unwrap();
        assert!(support.answered, "{support:?}");
        assert!(
            support.direct && support.file && support.memory,
            "{support:?}"
        );
        assert_eq!(support.cell_size, Some((10, 20)));
        assert!(support.version.unwrap_or_default().starts_with("meltty"));
    }
}
