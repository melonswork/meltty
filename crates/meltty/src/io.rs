//! The PTY reader thread: child output → [`Terminal`], replies back to the
//! PTY, wake-ups to the main thread.
//!
//! Per pane (see `docs/ARCHITECTURE.md`, threading model):
//!
//! - The reader thread runs [`PtyReader::run`] (1 MiB reads) and parses
//!   each chunk in slices of at most [`MAX_PARSE_CHUNK`] bytes, taking the
//!   terminal lock once per slice so the painter is never starved.
//! - Images are decoded with the lock released: parsing stops after the
//!   sequence that completes one ([`Terminal::advance_until_image`]), and
//!   the image is placed under the lock once it is decoded, before the
//!   rest of the slice is parsed.
//! - Terminal replies ([`TermEvent::PtyWrite`]: DA, DSR, …) go straight to
//!   the PTY writer thread; other terminal events go to the main thread.
//! - Wake-ups are coalesced with an atomic "dirty" flag: one wake-up is in
//!   flight until the main thread has taken it ([`IoShared::take_wake`]).
//! - During a synchronized update (mode 2026) wake-ups are held until the
//!   update ends or [`SYNC_TIMEOUT`] passes; the main thread gets the
//!   deadline so it can draw whatever is there by then.
//! - The child waiter (in `meltty-pty`) reports the exit status.
//! - Triggers (`[[triggers]]`) run on the lines each slice completed: the
//!   text is copied under the lock and matched after it (see
//!   [`crate::triggers`]).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use meltty_pty::{ExitStatus, PtyReader, ReadEnd};
use meltty_term::{TermEvent, Terminal};
use parking_lot::FairMutex;

use crate::triggers::Scanner;

/// Most bytes parsed per terminal lock hold.
pub const MAX_PARSE_CHUNK: usize = 64 * 1024;

/// Longest time a synchronized update (mode 2026) may hold back drawing.
pub const SYNC_TIMEOUT: Duration = Duration::from_millis(150);

/// What a pane's IO threads tell the rest of the program. Implemented by
/// the event loop proxy in the GUI and by a recorder in snapshot mode.
pub trait Notify: Send + Sync + 'static {
    /// The terminal content changed. Called at most once until
    /// [`IoShared::take_wake`] resets the flag.
    fn wake(&self);
    /// Terminal events other than replies, in order.
    fn term_events(&self, events: Vec<TermEvent>);
    /// A synchronized update is holding back wake-ups: draw at `deadline`
    /// if it has not ended by then.
    fn sync_hold(&self, deadline: Instant);
    /// The child exited (called once, after its last output was parsed).
    fn exited(&self, status: ExitStatus);
}

/// State shared between a pane's reader thread and the main thread.
#[derive(Debug, Default)]
pub struct IoShared {
    /// A wake-up was sent and not yet taken.
    dirty: AtomicBool,
}

impl IoShared {
    /// Take the pending wake-up (called by the main thread before it draws).
    /// Returns whether one was pending.
    pub fn take_wake(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// Mark the pane dirty; returns `true` if the caller must send the
    /// wake-up (none was in flight).
    fn mark_dirty(&self) -> bool {
        !self.dirty.swap(true, Ordering::AcqRel)
    }
}

/// Feeds child output into the terminal. Owned by the reader thread.
pub struct OutputHandler {
    term: Arc<FairMutex<Terminal>>,
    shared: Arc<IoShared>,
    notify: Arc<dyn Notify>,
    reply: Box<dyn FnMut(Vec<u8>) + Send>,
    /// Terminal events collected while parsing one read.
    events: Vec<TermEvent>,
    /// The start of the synchronized update already announced.
    announced_sync: Option<Instant>,
    /// Runs the triggers.
    scanner: Option<Scanner>,
}

impl OutputHandler {
    /// A handler writing replies with `reply`.
    pub fn new(
        term: Arc<FairMutex<Terminal>>,
        shared: Arc<IoShared>,
        notify: Arc<dyn Notify>,
        reply: Box<dyn FnMut(Vec<u8>) + Send>,
    ) -> OutputHandler {
        OutputHandler {
            term,
            shared,
            notify,
            reply,
            events: Vec::new(),
            announced_sync: None,
            scanner: None,
        }
    }

    /// Run the triggers on the output with `scanner`.
    pub fn with_scanner(mut self, scanner: Scanner) -> OutputHandler {
        self.scanner = Some(scanner);
        self
    }

    /// Parse one chunk of child output.
    pub fn handle(&mut self, bytes: &[u8]) {
        let mut sync_since = None;
        for slice in bytes.chunks(MAX_PARSE_CHUNK) {
            let mut rest = slice;
            let mut image = None;
            loop {
                {
                    let mut term = self.term.lock();
                    if let Some(decoded) = image.take() {
                        term.finish_image(decoded);
                    }
                    let (parsed, next) = term.advance_until_image(rest);
                    rest = &rest[parsed..];
                    image = next;
                    for event in term.drain_events() {
                        match event {
                            TermEvent::PtyWrite(reply) => (self.reply)(reply),
                            other => self.events.push(other),
                        }
                    }
                    sync_since = term.synchronized_update_since();
                    if let Some(scanner) = &mut self.scanner {
                        scanner.collect(&term);
                    }
                }
                if let Some(scanner) = &mut self.scanner {
                    scanner.scan(&mut self.events);
                }
                // Decoding can take a while: not while holding the lock,
                // so the painter and the other threads go on.
                match &mut image {
                    Some(image) => image.decode(),
                    None => break,
                }
            }
        }
        if !self.events.is_empty() {
            self.notify.term_events(std::mem::take(&mut self.events));
        }
        if let Some(since) = sync_since
            && since.elapsed() < SYNC_TIMEOUT
        {
            if self.announced_sync != Some(since) {
                self.announced_sync = Some(since);
                self.notify.sync_hold(since + SYNC_TIMEOUT);
            }
            return;
        }
        if self.shared.mark_dirty() {
            self.notify.wake();
        }
    }
}

/// Start the reader thread of a pane.
pub fn spawn_reader(reader: PtyReader, mut handler: OutputHandler) -> io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("meltty-pty-read".into())
        .spawn(move || match reader.run(|bytes| handler.handle(bytes)) {
            Ok(ReadEnd::Eof) => log::debug!("pty: end of output"),
            Ok(ReadEnd::Closed) => log::debug!("pty: closed"),
            Err(e) => log::warn!("pty: read failed: {e}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{TermConfig, TermSize};
    use parking_lot::Mutex;

    #[derive(Default)]
    struct Recorder {
        wakes: Mutex<usize>,
        events: Mutex<Vec<TermEvent>>,
        holds: Mutex<Vec<Instant>>,
    }

    impl Notify for Recorder {
        fn wake(&self) {
            *self.wakes.lock() += 1;
        }
        fn term_events(&self, events: Vec<TermEvent>) {
            self.events.lock().extend(events);
        }
        fn sync_hold(&self, deadline: Instant) {
            self.holds.lock().push(deadline);
        }
        fn exited(&self, _: ExitStatus) {}
    }

    struct Fixture {
        handler: OutputHandler,
        recorder: Arc<Recorder>,
        replies: Arc<Mutex<Vec<u8>>>,
        shared: Arc<IoShared>,
    }

    fn fixture() -> Fixture {
        let term = Arc::new(FairMutex::new(Terminal::new(
            TermSize::new(20, 5),
            TermConfig::default(),
        )));
        let recorder = Arc::new(Recorder::default());
        let replies = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(IoShared::default());
        let sink = replies.clone();
        let handler = OutputHandler::new(
            term,
            shared.clone(),
            recorder.clone(),
            Box::new(move |b| sink.lock().extend(b)),
        );
        Fixture {
            handler,
            recorder,
            replies,
            shared,
        }
    }

    #[test]
    fn wake_ups_are_coalesced() {
        let mut f = fixture();
        f.handler.handle(b"a");
        f.handler.handle(b"b");
        assert_eq!(*f.recorder.wakes.lock(), 1);
        assert!(f.shared.take_wake());
        assert!(!f.shared.take_wake());
        f.handler.handle(b"c");
        assert_eq!(*f.recorder.wakes.lock(), 2);
        let term = f.handler.term.lock();
        assert_eq!(term.grid().screen_row(0).unwrap().text(), "abc");
    }

    #[test]
    fn replies_go_back_and_events_forward() {
        let mut f = fixture();
        f.handler.handle(b"\x1b[c\x07");
        assert!(f.replies.lock().starts_with(b"\x1b[?"), "DA reply");
        assert!(f.recorder.events.lock().contains(&TermEvent::Bell));
    }

    #[test]
    fn synchronized_update_holds_wake_ups() {
        let mut f = fixture();
        f.handler.handle(b"\x1b[?2026hpartial");
        f.handler.handle(b" more");
        assert_eq!(*f.recorder.wakes.lock(), 0);
        assert_eq!(f.recorder.holds.lock().len(), 1, "announced once");
        f.handler.handle(b"\x1b[?2026l");
        assert_eq!(*f.recorder.wakes.lock(), 1);
    }

    /// A 2 × 2 PNG.
    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&[255; 16]).unwrap();
        writer.finish().unwrap();
        out
    }

    fn base64(data: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = |i: usize| u32::from(*chunk.get(i).unwrap_or(&0));
            let n = b(0) << 16 | b(1) << 8 | b(2);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn images_are_placed_before_the_output_after_them() {
        let mut f = fixture();
        let data = base64(&png());
        let kitty = format!("a\x1b_Ga=T,f=100,i=3;{data}\x1b\\b");
        let iterm = format!("\x1b]1337;File=inline=1:{data}\x07c\x1b[6n");
        f.handler.handle(format!("{kitty}\r\n{iterm}").as_bytes());
        let term = f.handler.term.lock();
        assert_eq!(term.image_stats().images, 2);
        // Each image took a cell before the text after it.
        assert_eq!(term.grid().screen_row(0).unwrap().text(), "a b");
        assert_eq!(term.grid().screen_row(1).unwrap().text(), " c");
        // The kitty answer, then the cursor report after both images.
        assert_eq!(*f.replies.lock(), b"\x1b_Gi=3;OK\x1b\\\x1b[2;3R");
    }

    #[test]
    fn large_chunks_are_parsed_in_slices() {
        let mut f = fixture();
        let mut data = b"x\r\n".repeat(MAX_PARSE_CHUNK);
        data.extend_from_slice(b"end");
        f.handler.handle(&data);
        let term = f.handler.term.lock();
        assert_eq!(term.grid().screen_row(4).unwrap().text(), "end");
        assert_eq!(term.grid().screen_row(3).unwrap().text(), "x");
    }
}
