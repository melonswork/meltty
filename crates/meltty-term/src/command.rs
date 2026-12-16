//! Shell commands tracked through semantic prompt marks (OSC 133,
//! <https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md>).
//!
//! A shell with integration marks the parts of each command cycle:
//!
//! ```text
//! OSC 133 ; A ST   prompt starts          (row flag PROMPT)
//! OSC 133 ; B ST   command line starts    (row flag INPUT)
//! OSC 133 ; C ST   output starts          (row flag OUTPUT)
//! OSC 133 ; D ; 0 ST   command finished with exit status 0
//! ```
//!
//! The terminal marks the rows (see [`RowFlags`]), which
//! is enough to jump between prompts ([`Terminal::prev_prompt`],
//! [`Terminal::scroll_to_prompt`]), and keeps a [`CommandInfo`] for the
//! command in progress and the last finished one
//! ([`Terminal::last_command_output`]). OSC 1337 `SetMark` marks count as
//! prompts for navigation.
//!
//! The finished commands are kept too, the last [`MAX_FINISHED_COMMANDS`],
//! so the block of output under the pointer can be found
//! ([`Terminal::command_at`]) with its command line
//! ([`Terminal::command_text`]), exit status and duration.

use std::time::{Duration, Instant};

use crate::color::Rgb;
use crate::grid::Scroll;
use crate::modes::TermModes;
use crate::point::Point;
use crate::row::RowFlags;
use crate::search::Direction;
use crate::selection::{SelectionRange, SelectionType};
use crate::term::Terminal;

/// Row flags that navigation stops at.
const NAVIGATION_MARKS: RowFlags = RowFlags::PROMPT.union(RowFlags::MARK);

/// The most finished commands a terminal remembers (each holds at most
/// a 4 KiB command line).
pub const MAX_FINISHED_COMMANDS: usize = 256;

/// The most cells [`Terminal::command_text`] reads off the screen (it
/// stops at the end of the row that reaches it).
const MAX_TYPED_COMMAND: usize = 4096;

/// The least difference between a character's colour and its
/// background's (summed over red, green and blue) for
/// [`Terminal::command_text_on_screen`] to count it as seen.
const MIN_INK_CONTRAST: u32 = 32;

/// How far apart `a` and `b` are: their channels' differences, summed.
fn contrast(a: Rgb, b: Rgb) -> u32 {
    let d = |x: u8, y: u8| u32::from(x.abs_diff(y));
    d(a.r, b.r) + d(a.g, b.g) + d(a.b, b.b)
}

/// What the terminal knows about one shell command. Points are where
/// the cursor was when each mark arrived; they are `None` when the mark
/// was not sent or its text is gone (cleared, or renumbered by reflow).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandInfo {
    /// Start of the prompt (`A`).
    pub prompt: Option<Point>,
    /// Start of the command line (`B`).
    pub input: Option<Point>,
    /// Start of the output (`C`).
    pub output: Option<Point>,
    /// Where the command finished (`D`): the output ends just before.
    pub end: Option<Point>,
    /// Exit status from `D`, if the shell sent one.
    pub exit_code: Option<i32>,
    /// The command line, if the shell sent it with `C` (kitty's
    /// `cmdline=` or `cmdline_url=`).
    pub command_line: Option<String>,
    /// The application id (`aid=`) of the prompt, if any.
    pub aid: Option<String>,
    /// When the output started (`C`): the command started running.
    pub started: Option<Instant>,
    /// When the command finished (`D`).
    pub finished: Option<Instant>,
}

impl CommandInfo {
    /// How long the command ran, from `C` to `D`, if both arrived.
    pub fn duration(&self) -> Option<Duration> {
        Some(self.finished?.saturating_duration_since(self.started?))
    }

    /// The first line of the command's block: its prompt, else its
    /// command line or output.
    pub fn first_line(&self) -> Option<u64> {
        Some(self.prompt.or(self.input).or(self.output)?.line)
    }

    /// The last line known to be the command's: where it finished, else
    /// its first line.
    pub fn last_line(&self) -> Option<u64> {
        Some(
            self.end
                .or(self.output)
                .or(self.input)
                .or(self.prompt)?
                .line,
        )
    }

    /// The points, for remapping.
    pub(crate) fn points_mut(&mut self) -> [&mut Option<Point>; 4] {
        [
            &mut self.prompt,
            &mut self.input,
            &mut self.output,
            &mut self.end,
        ]
    }
}

impl Terminal {
    /// The nearest line above `line` where a prompt (or an OSC 1337 mark)
    /// starts, on the active screen.
    pub fn prev_prompt(&self, line: u64) -> Option<u64> {
        let grid = self.grid();
        let end = line.min(grid.end_line());
        (grid.first_line()..end).rev().find(|&l| {
            grid.line(l)
                .is_some_and(|r| r.flags().intersects(NAVIGATION_MARKS))
        })
    }

    /// The nearest line below `line` where a prompt (or an OSC 1337 mark)
    /// starts, on the active screen.
    pub fn next_prompt(&self, line: u64) -> Option<u64> {
        let grid = self.grid();
        let start = line.saturating_add(1).max(grid.first_line());
        (start..grid.end_line()).find(|&l| {
            grid.line(l)
                .is_some_and(|r| r.flags().intersects(NAVIGATION_MARKS))
        })
    }

    /// Scroll to the previous ([`Backward`](Direction::Backward)) or next
    /// prompt, counted from the top of the viewport, and put it at the
    /// top. Going forward past the last prompt scrolls to the bottom.
    /// Returns `true` if the viewport moved.
    pub fn scroll_to_prompt(&mut self, direction: Direction) -> bool {
        let top = self.grid().viewport_top_line();
        match direction {
            Direction::Backward => match self.prev_prompt(top) {
                Some(line) => self.scroll_to_line(line),
                None => false,
            },
            Direction::Forward => match self.next_prompt(top) {
                Some(line) => self.scroll_to_line(line),
                None => self.scroll_display(Scroll::Bottom),
            },
        }
    }

    /// The output of the last finished command: from its `C` mark (or
    /// the line after its command line) to just before its `D` mark (or
    /// the next prompt). `None` if the shell does not mark commands, the
    /// output was empty or is gone.
    pub fn last_command_output(&self) -> Option<SelectionRange> {
        self.command_output(self.last_command()?)
    }

    /// The output of `command` (one of [`finished_commands`]), as
    /// [`last_command_output`] finds it: up to its `D` mark, or the next
    /// command's prompt when it has none.
    ///
    /// [`finished_commands`]: Terminal::finished_commands
    /// [`last_command_output`]: Terminal::last_command_output
    pub fn command_output(&self, command: &CommandInfo) -> Option<SelectionRange> {
        // Commands are marked on the primary screen only.
        if self.is_alt_screen() {
            return None;
        }
        let grid = self.grid();
        let start = command.output.or_else(|| {
            let line = command.input.or(command.prompt)?.line;
            Some(Point::new(line + 1, 0))
        })?;
        let first = command.first_line()?;
        let end = command.end.or_else(|| {
            // The prompt of the command after it.
            self.finished_commands()
                .chain(self.current_command())
                .filter_map(|c| Some((c.first_line()?, c.prompt?)))
                .find(|&(line, _)| line > first)
                .map(|(_, prompt)| prompt)
        })?;
        // The cell before `end`.
        let end = if end.col > 0 {
            Point::new(end.line, end.col - 1)
        } else {
            Point::new(end.line.checked_sub(1)?, grid.cols() - 1)
        };
        if end < start || end.line < grid.first_line() {
            return None;
        }
        let start = if start.line < grid.first_line() {
            Point::new(grid.first_line(), 0)
        } else {
            start
        };
        Some(SelectionRange::new(start, end, false))
    }

    /// The shell command whose block holds `line` (an absolute line of
    /// the primary screen): from its prompt to the line before the next
    /// command's prompt, the one in progress included. `None` on the
    /// alternate screen, before the first prompt and where the shell
    /// does not mark prompts.
    pub fn command_at(&self, line: u64) -> Option<&CommandInfo> {
        if self.is_alt_screen() || line < self.grid().first_line() || line >= self.grid().end_line()
        {
            return None;
        }
        // The newest command starting at or above the line.
        self.current_command()
            .into_iter()
            .chain(self.finished_commands().rev())
            .find(|c| c.first_line().is_some_and(|first| first <= line))
    }

    /// The command line of `command`: what the shell sent with its
    /// output mark (zsh and fish do), else the text typed after its
    /// command line mark up to its output (bash), trailing blanks
    /// trimmed. `None` when neither is known or it is empty.
    pub fn command_text(&self, command: &CommandInfo) -> Option<String> {
        if let Some(line) = command
            .command_line
            .as_ref()
            .filter(|l| !l.trim().is_empty())
        {
            return Some(line.clone());
        }
        self.typed_command(command).map(|(text, _)| text)
    }

    /// The command line of `command` as the screen shows it: the text
    /// typed after its command line mark up to its output, trailing
    /// blanks trimmed (a right prompt may follow it). Never the command
    /// line the shell sent with its output mark, which is not shown
    /// anywhere: any program can send one, or draw a whole command block.
    /// `None` when the text is gone, empty, or has a character that
    /// cannot be seen (hidden, or in about its background colour).
    pub fn command_text_on_screen(&self, command: &CommandInfo) -> Option<String> {
        let (text, legible) = self.typed_command(command)?;
        legible.then_some(text)
    }

    /// The text typed after `command`'s command line mark up to its
    /// output, or to the end of the first row that does not wrap,
    /// trimmed; and whether every character of it can be seen.
    fn typed_command(&self, command: &CommandInfo) -> Option<(String, bool)> {
        let start = command.input?;
        let grid = self.primary_grid();
        if start.line < grid.first_line() {
            return None;
        }
        let palette = self.palette();
        let reverse = self.modes().contains(TermModes::REVERSE_VIDEO);
        let mut legible = true;
        // The command line ends where the output starts, or with the
        // first line that does not wrap.
        let mut text = String::new();
        let mut cells = 0;
        let mut line = start.line;
        while let Some(row) = grid.line(line) {
            if command
                .output
                .is_some_and(|o| o.line <= line && line != start.line)
            {
                break;
            }
            let from = if line == start.line { start.col } else { 0 };
            let to = match command.output {
                Some(o) if o.line == line => o.col.max(from),
                _ => row.cells().len(),
            };
            for cell in row.cells().get(from..to).unwrap_or_default() {
                cell.push_text(&mut text);
                if cell.c != ' ' && legible {
                    let colors = palette.cell_colors(cell, reverse);
                    legible = contrast(colors.fg, colors.bg) >= MIN_INK_CONTRAST;
                }
                cells += 1;
            }
            if cells >= MAX_TYPED_COMMAND || !row.flags().contains(RowFlags::WRAPPED) {
                break;
            }
            line += 1;
        }
        let text = text.trim().to_owned();
        (!text.is_empty()).then_some((text, legible))
    }

    /// Select the [`last_command_output`](Terminal::last_command_output).
    /// Returns `false` (and leaves the selection alone) if there is none.
    pub fn select_last_command_output(&mut self) -> bool {
        match self.last_command_output() {
            Some(range) => {
                self.select(SelectionType::Simple, range.start, range.end);
                true
            }
            None => false,
        }
    }
}
