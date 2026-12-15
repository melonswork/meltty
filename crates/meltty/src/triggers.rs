//! Triggers (`[[triggers]]`): regular expressions run on each line of
//! output once it is complete, which highlight the match, notify or ring
//! the bell.
//!
//! A pane's reader thread runs a [`Scanner`] after each parsed slice:
//! under the terminal lock it copies the text of the lines the cursor
//! moved past, then matches them without the lock. Highlights go into the
//! pane's [`Highlights`], which the painter reads every frame; notify and
//! bell matches become terminal events, so they take the same path (and
//! limits) as the ones programs send.
//!
//! The cost is bounded: at most [`MAX_LINES`] lines per slice (the last
//! ones), [`MAX_LINE_CHARS`] characters per line, [`MAX_TRIGGERS`]
//! triggers, linear-time regular expressions with a size limit, and at
//! most [`MAX_HIGHLIGHT_LINES`] highlighted lines kept per pane.
//!
//! [`MAX_TRIGGERS`]: meltty_config::schema::MAX_TRIGGERS

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use meltty_config::Config;
use meltty_config::schema::TriggerAction;
use meltty_term::{Notification, Rgb, TermEvent, Terminal};
use parking_lot::{Mutex, RwLock};
use regex::Regex;

/// Most lines matched per parsed slice: the last ones completed.
pub const MAX_LINES: usize = 256;

/// Characters of a line that are matched.
pub const MAX_LINE_CHARS: usize = 1024;

/// Highlighted lines kept per pane; the oldest go first.
pub const MAX_HIGHLIGHT_LINES: usize = 4096;

/// Spans kept per highlighted line.
const MAX_SPANS: usize = 64;

/// A notify or bell trigger fires at most this often per pane.
const COOLDOWN: Duration = Duration::from_secs(2);

/// Longest notification body made from a line.
const MAX_NOTIFY_TEXT: usize = 200;

/// A compiled trigger.
#[derive(Debug)]
struct Rule {
    regex: Regex,
    action: TriggerAction,
    color: Option<Rgb>,
}

/// The compiled `[[triggers]]` of the configuration in effect.
#[derive(Debug, Default)]
pub struct TriggerSet {
    rules: Vec<Rule>,
}

impl TriggerSet {
    /// Compile `config`'s triggers (the loader has validated them; one
    /// that does not compile is skipped).
    pub fn new(config: &Config) -> TriggerSet {
        let rules = config
            .triggers
            .iter()
            .filter_map(|t| match t.compile() {
                Ok(regex) => Some(Rule {
                    regex,
                    action: t.action,
                    color: t.color.map(|c| Rgb::new(c.r, c.g, c.b)),
                }),
                Err(e) => {
                    log::warn!("trigger {:?}: {e}", t.regex);
                    None
                }
            })
            .collect();
        TriggerSet { rules }
    }
}

/// The triggers every pane runs, replaced when the configuration changes.
static CURRENT: LazyLock<RwLock<Arc<TriggerSet>>> = LazyLock::new(RwLock::default);

/// Run `config`'s triggers from now on (at startup and on every reload).
pub fn install(config: &Config) {
    *CURRENT.write() = Arc::new(TriggerSet::new(config));
}

fn current() -> Arc<TriggerSet> {
    CURRENT.read().clone()
}

/// A highlighted run of columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// First column.
    pub start: u16,
    /// One past the last column.
    pub end: u16,
    /// The tint; `None` is the palette's yellow.
    pub color: Option<Rgb>,
}

/// The highlights of a line, valid while it is not rewritten.
#[derive(Debug)]
struct Marks {
    generation: u64,
    spans: Vec<Span>,
}

/// A pane's highlighted text, by absolute line.
#[derive(Debug, Default)]
pub struct Highlights {
    lines: BTreeMap<u64, Marks>,
}

impl Highlights {
    /// The highlights of absolute `line` if it is still the text they
    /// were found in (`generation` unchanged).
    pub fn on_line(&self, line: u64, generation: u64) -> &[Span] {
        match self.lines.get(&line) {
            Some(marks) if marks.generation == generation => &marks.spans,
            _ => &[],
        }
    }

    /// Whether there are none (so frames can skip the lookups).
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn set(&mut self, line: u64, generation: u64, spans: &[Span]) {
        if spans.is_empty() {
            self.lines.remove(&line);
            return;
        }
        let marks = self.lines.entry(line).or_insert_with(|| Marks {
            generation,
            spans: Vec::new(),
        });
        marks.generation = generation;
        marks.spans.clear();
        marks
            .spans
            .extend_from_slice(&spans[..spans.len().min(MAX_SPANS)]);
        while self.lines.len() > MAX_HIGHLIGHT_LINES {
            self.lines.pop_first();
        }
    }
}

/// A complete line copied for matching.
#[derive(Debug)]
struct Pending {
    line: u64,
    generation: u64,
    /// Its text in [`Scanner::text`].
    text: Range<usize>,
    /// Its cells in [`Scanner::cells`].
    cells: Range<usize>,
}

/// Where a cell's text starts in its line, and the cell's columns.
#[derive(Debug, Clone, Copy)]
struct CellAt {
    byte: usize,
    col: u16,
    width: u16,
}

/// Runs the triggers on a pane's output (owned by its reader thread).
#[derive(Debug)]
pub struct Scanner {
    highlights: Arc<Mutex<Highlights>>,
    /// The first line not matched yet.
    next_line: u64,
    /// The triggers the copied lines are for.
    set: Arc<TriggerSet>,
    /// Text of the copied lines, one after the other.
    text: String,
    cells: Vec<CellAt>,
    pending: Vec<Pending>,
    spans: Vec<Span>,
    /// When each trigger last fired (notify, bell).
    fired: Vec<Option<Instant>>,
}

impl Scanner {
    /// A scanner for a new terminal, writing highlights to `highlights`.
    pub fn new(highlights: Arc<Mutex<Highlights>>) -> Scanner {
        Scanner {
            highlights,
            next_line: 0,
            set: Arc::default(),
            text: String::new(),
            cells: Vec::new(),
            pending: Vec::new(),
            spans: Vec::new(),
            fired: Vec::new(),
        }
    }

    /// Copy the lines the cursor moved past since the last call (under
    /// the terminal lock; [`Scanner::scan`] matches them).
    pub fn collect(&mut self, term: &Terminal) {
        self.text.clear();
        self.cells.clear();
        self.pending.clear();
        if term.is_alt_screen() {
            return;
        }
        let set = current();
        if !Arc::ptr_eq(&set, &self.set) {
            self.fired = vec![None; set.rules.len()];
            self.set = set;
        }
        let grid = term.grid();
        let cursor = grid.screen_top_line() + term.cursor().row as u64;
        let next = self.next_line.min(cursor);
        self.next_line = cursor;
        if self.set.rules.is_empty() {
            return;
        }
        let from = next
            .max(cursor.saturating_sub(MAX_LINES as u64))
            .max(grid.first_line());
        for line in from..cursor {
            let Some(row) = grid.line(line) else {
                continue;
            };
            let (text_start, cells_start) = (self.text.len(), self.cells.len());
            let len = row.content_len();
            for (col, cell) in row.cells()[..len].iter().enumerate() {
                if self.cells.len() - cells_start == MAX_LINE_CHARS {
                    break;
                }
                let byte = self.text.len() - text_start;
                let before = self.text.len();
                cell.push_text(&mut self.text);
                if self.text.len() > before {
                    let width = if cell.flags.contains(meltty_term::CellFlags::WIDE) {
                        2
                    } else {
                        1
                    };
                    self.cells.push(CellAt {
                        byte,
                        col: col as u16,
                        width,
                    });
                }
            }
            self.pending.push(Pending {
                line,
                generation: row.generation(),
                text: text_start..self.text.len(),
                cells: cells_start..self.cells.len(),
            });
        }
    }

    /// Match the lines [`Scanner::collect`] copied (without the terminal
    /// lock). Notify and bell matches are added to `events`.
    pub fn scan(&mut self, events: &mut Vec<TermEvent>) {
        if self.pending.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut highlights = Vec::new();
        for p in &self.pending {
            let text = &self.text[p.text.clone()];
            let cells = &self.cells[p.cells.clone()];
            self.spans.clear();
            for (i, rule) in self.set.rules.iter().enumerate() {
                match rule.action {
                    TriggerAction::Highlight => {
                        for m in rule.regex.find_iter(text) {
                            if m.is_empty() {
                                continue;
                            }
                            if let Some(span) = columns(cells, m.range(), rule.color) {
                                self.spans.push(span);
                            }
                        }
                    }
                    TriggerAction::Notify | TriggerAction::Bell => {
                        let ready = self.fired[i].is_none_or(|t| now - t >= COOLDOWN);
                        if ready && rule.regex.is_match(text) {
                            self.fired[i] = Some(now);
                            events.push(event(rule.action, text));
                        }
                    }
                }
            }
            highlights.push((p.line, p.generation, self.spans.clone()));
        }
        let mut store = self.highlights.lock();
        for (line, generation, spans) in &highlights {
            store.set(*line, *generation, spans);
        }
    }
}

/// The event a notify or bell trigger sends for `line`.
fn event(action: TriggerAction, line: &str) -> TermEvent {
    let body: String = line.trim().chars().take(MAX_NOTIFY_TEXT).collect();
    match (action, Notification::plain("meltty".to_owned(), body)) {
        (TriggerAction::Notify, Some(n)) => TermEvent::Notification(n),
        _ => TermEvent::Bell,
    }
}

/// The columns of the bytes `range` of a line whose cells are `cells`.
fn columns(cells: &[CellAt], range: Range<usize>, color: Option<Rgb>) -> Option<Span> {
    let first = cells
        .partition_point(|c| c.byte <= range.start)
        .checked_sub(1)?;
    let last = cells
        .partition_point(|c| c.byte < range.end)
        .checked_sub(1)?;
    let (first, last) = (cells[first], cells[last]);
    Some(Span {
        start: first.col,
        end: last.col + last.width,
        color,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{TermConfig, TermSize};

    fn config(triggers: &str) -> Config {
        meltty_config::parse(triggers).unwrap().config
    }

    /// Feed `input` and run the triggers as the reader thread does.
    fn run(scanner: &mut Scanner, term: &mut Terminal, input: &[u8]) -> Vec<TermEvent> {
        term.advance(input);
        scanner.collect(term);
        let mut events = Vec::new();
        scanner.scan(&mut events);
        events
    }

    fn spans(h: &Arc<Mutex<Highlights>>, term: &Terminal, line: u64) -> Vec<(u16, u16)> {
        let generation = term.grid().line(line).unwrap().generation();
        h.lock()
            .on_line(line, generation)
            .iter()
            .map(|s| (s.start, s.end))
            .collect()
    }

    // The trigger set is process-wide: one test sets it up for all.
    fn setup() -> (Scanner, Arc<Mutex<Highlights>>, Terminal) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            install(&config(concat!(
                "[[triggers]]\nregex = 'err\\w*'\ncolor = \"#ff0000\"\n",
                "[[triggers]]\nregex = 'DONE'\naction = \"notify\"\n",
                "[[triggers]]\nregex = 'BEEP'\naction = \"bell\"\n",
            )));
        });
        let h = Arc::new(Mutex::new(Highlights::default()));
        let term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        (Scanner::new(h.clone()), h, term)
    }

    #[test]
    fn complete_lines_are_highlighted() {
        let (mut s, h, mut t) = setup();
        run(&mut s, &mut t, b"an error here");
        assert!(h.lock().is_empty(), "not complete yet");
        run(&mut s, &mut t, b"\r\nok\r\n");
        assert_eq!(spans(&h, &t, 0), [(3, 8)]);
        assert_eq!(spans(&h, &t, 1), []);
        let red = h.lock().on_line(0, t.grid().line(0).unwrap().generation())[0].color;
        assert_eq!(red, Some(Rgb::new(255, 0, 0)));
    }

    #[test]
    fn columns_count_wide_characters() {
        let (mut s, h, mut t) = setup();
        run(&mut s, &mut t, "中文 errors\r\n".as_bytes());
        assert_eq!(spans(&h, &t, 0), [(5, 11)]);
    }

    #[test]
    fn rewritten_lines_lose_their_highlight() {
        let (mut s, h, mut t) = setup();
        run(&mut s, &mut t, b"error\r\n");
        assert_eq!(spans(&h, &t, 0), [(0, 5)]);
        t.advance(b"\x1b[Afine!\r\n");
        assert_eq!(spans(&h, &t, 0), [], "the generation changed");
    }

    #[test]
    fn notify_and_bell_fire_with_a_cooldown() {
        let (mut s, _, mut t) = setup();
        let events = run(&mut s, &mut t, b"DONE in 3s\r\nBEEP\r\nDONE again\r\n");
        let kinds: Vec<_> = events
            .iter()
            .map(|e| match e {
                TermEvent::Notification(n) => format!("notify {}", n.body),
                TermEvent::Bell => "bell".to_owned(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["notify DONE in 3s", "bell"]);
    }

    #[test]
    fn the_alternate_screen_is_not_matched() {
        let (mut s, h, mut t) = setup();
        run(&mut s, &mut t, b"\x1b[?1049herror\r\n\r\n");
        assert!(h.lock().is_empty());
    }

    #[test]
    fn bursts_match_only_the_last_lines() {
        let (mut s, h, mut t) = setup();
        let mut t2 = Terminal::new(
            TermSize::new(20, 5),
            TermConfig {
                scrollback_lines: 1000,
                ..TermConfig::default()
            },
        );
        std::mem::swap(&mut t, &mut t2);
        let mut burst = Vec::new();
        for _ in 0..MAX_LINES + 10 {
            burst.extend_from_slice(b"error\r\n");
        }
        run(&mut s, &mut t, &burst);
        assert_eq!(h.lock().lines.len(), MAX_LINES);
        assert_eq!(spans(&h, &t, 9), [], "skipped");
        assert_eq!(spans(&h, &t, 10), [(0, 5)]);
    }

    #[test]
    fn spans_map_bytes_to_columns() {
        let cells = [
            CellAt {
                byte: 0,
                col: 0,
                width: 1,
            },
            CellAt {
                byte: 1,
                col: 1,
                width: 2,
            },
            CellAt {
                byte: 4,
                col: 3,
                width: 1,
            },
        ];
        assert_eq!(
            columns(&cells, 1..4, None).map(|s| (s.start, s.end)),
            Some((1, 3))
        );
        assert_eq!(
            columns(&cells, 0..5, None).map(|s| (s.start, s.end)),
            Some((0, 4))
        );
    }
}
