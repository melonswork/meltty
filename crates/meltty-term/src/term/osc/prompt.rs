//! Semantic prompts (OSC 133): `OSC 133 ; letter [; params] ST`.
//!
//! - `A`, `N`: a prompt starts. They first do a "fresh line" (move to the
//!   start of the next line unless the cursor is already at the start of
//!   one). `k=c` or `k=s` mark a continuation prompt, `k=r` a right
//!   prompt (neither starts a command); `aid=` names the application.
//! - `P`: a prompt starts, without the fresh line.
//! - `L`: fresh line only.
//! - `B`: the command line starts.
//! - `C`: output starts (`cmdline=` / `cmdline_url=` give the command).
//! - `D [; exit] [; aid=…]`: the command finished.
//!
//! Marks are only recorded on the primary screen; full-screen programs
//! running on the alternate screen have no prompts.
//!
//! A new prompt (`A`, `N`, `P` without `k=c|s|r`) removes the progress a
//! command reported with OSC 9;4.

use std::time::Instant;

use super::cwd::percent_decode;
use super::{parse_decimal, sanitize_text};
use crate::command::{CommandInfo, MAX_FINISHED_COMMANDS};
use crate::event::TermEvent;
use crate::point::Point;
use crate::row::RowFlags;
use crate::term::Terminal;

/// Longest `aid=` kept, in bytes.
const MAX_AID_BYTES: usize = 64;
/// Longest command line kept, in bytes.
const MAX_COMMAND_LINE_BYTES: usize = 4096;

/// The kind of prompt an `A` (or `P`, `N`) starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptKind {
    Initial,
    Continuation,
    Right,
}

impl Terminal {
    /// OSC 133.
    pub(super) fn osc_semantic_prompt(&mut self, rest: &[u8]) {
        if self.alt_active {
            return;
        }
        let mut params = rest.split(|&b| b == b';');
        let Some(&[letter]) = params.next() else {
            return;
        };
        let params: Vec<&[u8]> = params.collect();
        let option = |key: &[u8]| -> Option<&[u8]> {
            params
                .iter()
                .find_map(|p| p.strip_prefix(key).and_then(|rest| rest.strip_prefix(b"=")))
        };
        match letter {
            b'A' | b'N' | b'P' => {
                let kind = match option(b"k") {
                    Some(b"c" | b"s") => PromptKind::Continuation,
                    Some(b"r") => PromptKind::Right,
                    _ => PromptKind::Initial,
                };
                if letter != b'P' && kind != PromptKind::Right {
                    self.fresh_line();
                }
                let aid = option(b"aid").map(|a| sanitize_text(a, MAX_AID_BYTES));
                self.prompt_start(kind, aid);
            }
            b'L' => self.fresh_line(),
            b'B' => {
                let point = self.cursor_point();
                self.mark_cursor_row(RowFlags::INPUT);
                self.command_mut().input = Some(point);
            }
            b'C' => {
                let point = self.cursor_point();
                self.mark_cursor_row(RowFlags::OUTPUT);
                let command_line = option(b"cmdline_url")
                    .map(|c| sanitize_text(&percent_decode(c), MAX_COMMAND_LINE_BYTES))
                    .or_else(|| {
                        option(b"cmdline").map(|c| sanitize_text(c, MAX_COMMAND_LINE_BYTES))
                    });
                let command = self.command_mut();
                command.output = Some(point);
                command.started = Some(Instant::now());
                if command_line.is_some() {
                    command.command_line = command_line;
                }
            }
            b'D' => {
                let exit_code = params
                    .first()
                    .filter(|p| !p.contains(&b'='))
                    .and_then(|p| parse_exit_code(p));
                self.command_end(exit_code);
            }
            _ => log::trace!("unhandled OSC 133 {:?}", char::from(letter)),
        }
    }

    /// Move to the start of the next line unless the cursor is at the
    /// start of one.
    fn fresh_line(&mut self) {
        if self.cursor.x != self.margin_left || self.cursor.pending_wrap {
            self.carriage_return();
            self.index();
        }
    }

    /// The cursor position as a point.
    pub(crate) fn cursor_point(&self) -> Point {
        Point::new(
            self.grid().screen_top_line() + self.cursor.y as u64,
            self.cursor.x,
        )
    }

    /// Set `flag` on the cursor row.
    fn mark_cursor_row(&mut self, flag: RowFlags) {
        let y = self.cursor.y;
        self.primary.row_mut(y).flags.insert(flag);
    }

    /// A prompt starts at the cursor.
    fn prompt_start(&mut self, kind: PromptKind, aid: Option<String>) {
        match kind {
            PromptKind::Initial => {
                // A command that printed output but never got its `D` is
                // over now.
                if let Some(old) = self.command.take()
                    && old.output.is_some()
                {
                    self.push_finished(old);
                }
                // Progress belongs to the command that reported it: back
                // at the prompt it is over, even if the program never
                // removed it (killed, crashed), like Windows Terminal.
                self.set_progress(None);
                self.mark_cursor_row(RowFlags::PROMPT);
                self.command = Some(CommandInfo {
                    prompt: Some(self.cursor_point()),
                    aid,
                    ..CommandInfo::default()
                });
            }
            PromptKind::Continuation => self.mark_cursor_row(RowFlags::PROMPT_CONTINUATION),
            PromptKind::Right => {}
        }
    }

    /// The command in progress, started if there is none (shells may
    /// send `B` or `C` without `A`).
    fn command_mut(&mut self) -> &mut CommandInfo {
        self.command.get_or_insert_with(CommandInfo::default)
    }

    /// `D`: the command finished. It becomes the last command if it
    /// produced output or has an exit status; otherwise (an empty command
    /// line) it is dropped. A failure marks its prompt row
    /// ([`RowFlags::FAILED`]). A `D` without a command in progress (a
    /// second one, when two integrations are loaded) is ignored, so it
    /// cannot replace the real last command.
    fn command_end(&mut self, exit_code: Option<i32>) {
        let Some(mut command) = self.command.take() else {
            return;
        };
        if command.output.is_none() && exit_code.is_none() {
            return;
        }
        command.end = Some(self.cursor_point());
        command.exit_code = exit_code;
        command.finished = Some(Instant::now());
        if exit_code.is_some_and(|code| code != 0)
            && let Some(prompt) = command.prompt
            && let Some(row) = self.primary.line_mut(prompt.line)
        {
            row.flags.insert(RowFlags::FAILED);
        }
        self.push_finished(command);
        self.push_event(TermEvent::CommandFinished { exit_code });
    }

    /// Keep `command` as the last finished one, forgetting the oldest
    /// beyond [`MAX_FINISHED_COMMANDS`] and those whose text left the
    /// scrollback.
    fn push_finished(&mut self, command: CommandInfo) {
        let first = self.primary.first_line();
        while self.finished.len() >= MAX_FINISHED_COMMANDS
            || self
                .finished
                .front()
                .is_some_and(|c| c.last_line().is_none_or(|line| line < first))
        {
            self.finished.pop_front();
        }
        self.finished.push_back(command);
    }

    /// The command in progress (between its prompt and its `D`), if the
    /// shell marks prompts with OSC 133.
    pub fn current_command(&self) -> Option<&CommandInfo> {
        self.command.as_ref()
    }

    /// The last command that finished (or was cut short by a new
    /// prompt).
    pub fn last_command(&self) -> Option<&CommandInfo> {
        self.finished.back()
    }

    /// The commands that finished, oldest first: the last
    /// [`MAX_FINISHED_COMMANDS`] whose text is still in the scrollback.
    pub fn finished_commands(&self) -> impl DoubleEndedIterator<Item = &CommandInfo> + '_ {
        self.finished.iter()
    }
}

/// An exit status: a decimal number, possibly negative.
fn parse_exit_code(p: &[u8]) -> Option<i32> {
    match p.strip_prefix(b"-") {
        Some(digits) => parse_decimal(digits)
            .and_then(|n| i32::try_from(n).ok())
            .map(|n| -n),
        None => parse_decimal(p).and_then(|n| i32::try_from(n).ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes() {
        assert_eq!(parse_exit_code(b"0"), Some(0));
        assert_eq!(parse_exit_code(b"130"), Some(130));
        assert_eq!(parse_exit_code(b"-1"), Some(-1));
        assert_eq!(parse_exit_code(b""), None);
        assert_eq!(parse_exit_code(b"x"), None);
        assert_eq!(parse_exit_code(b"99999999999"), None);
    }
}
