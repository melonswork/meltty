//! Jumping between shell prompts in the scrollback, and the output of the
//! last command.
//!
//! Shells with OSC 133 integration mark the row each prompt starts on
//! ([`RowFlags::PROMPT`]), and programs can mark any row with OSC 1337
//! `SetMark` ([`RowFlags::MARK`]); the jump actions scroll the view so the
//! previous or next marked row is at its top, like iTerm2's marks. The
//! output of a command runs from its `C` mark to its `D` mark
//! ([`CommandInfo`]).

use meltty_term::{CommandInfo, Grid, RowFlags, Scroll};

/// Rows the prompt jumps stop at.
const STOPS: RowFlags = RowFlags::PROMPT.union(RowFlags::MARK);

/// The most text [`output_text`] returns: a command can print far more
/// than anyone wants on the clipboard.
pub const MAX_OUTPUT_TEXT: usize = 8 << 20;

/// Which prompt to jump to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jump {
    /// The nearest prompt above the top of the view.
    Previous,
    /// The nearest prompt below the top of the view.
    Next,
}

/// The scroll that brings the previous or next prompt (or mark) to the
/// top of the view of `grid`, or `None` when there is no such prompt (or
/// the view would not move). A prompt on the live screen scrolls back to
/// the bottom.
pub fn prompt_scroll(grid: &Grid, jump: Jump) -> Option<Scroll> {
    let top = grid.viewport_top_line();
    let is_prompt = |line: u64| {
        grid.line(line)
            .is_some_and(|row| row.flags().intersects(STOPS))
    };
    let target = match jump {
        Jump::Previous => (grid.first_line()..top).rev().find(|&l| is_prompt(l))?,
        Jump::Next => (top + 1..grid.end_line()).find(|&l| is_prompt(l))?,
    };
    // The display offset that puts `target` at the top, within the
    // history.
    let offset = grid
        .screen_top_line()
        .saturating_sub(target)
        .min(grid.history_len() as u64);
    let current = grid.display_offset() as u64;
    if offset == current {
        return None;
    }
    let delta = i64::try_from(offset).ok()? - i64::try_from(current).ok()?;
    Some(Scroll::Delta(isize::try_from(delta).ok()?))
}

/// The text `command` printed, from its output mark to where it
/// finished (or the end of the text, if it is still running), as lines
/// joined with `\n` (none where a line wrapped), trailing blanks trimmed.
/// Output that scrolled out of the scrollback is skipped; at most `max`
/// bytes. `None` when the command has no output mark or none of its
/// output is left.
pub fn output_text(grid: &Grid, command: &CommandInfo, max: usize) -> Option<String> {
    let start = command.output?;
    let end = command.end.map_or(grid.end_line(), |end| end.line + 1);
    let first = start.line.max(grid.first_line());
    let end = end.min(grid.end_line());
    if first >= end {
        return None;
    }
    let mut text = String::new();
    let mut line_text = String::new();
    for line in first..end {
        let Some(row) = grid.line(line) else { break };
        let cells = row.cells();
        let from = if line == start.line { start.col } else { 0 };
        let to = match command.end {
            Some(end_point) if end_point.line == line => end_point.col,
            _ => cells.len(),
        };
        let to = to.min(row.content_len());
        line_text.clear();
        for cell in cells.get(from..to).unwrap_or_default() {
            cell.push_text(&mut line_text);
        }
        if text.len() + line_text.len() + 1 > max {
            log::info!("output longer than {max} bytes, copying the start");
            break;
        }
        text.push_str(line_text.trim_end());
        if !row.is_wrapped() {
            text.push('\n');
        }
    }
    // The line `D` arrived on holds the next prompt, not output.
    let trimmed = text.trim_end_matches(['\n', ' ']).len();
    text.truncate(trimmed);
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{TermConfig, TermSize, Terminal};

    /// A 5-row terminal with three commands of `lines` lines of output.
    fn session(lines: usize) -> Terminal {
        let mut term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        for command in 0..3 {
            term.advance(format!("\x1b]133;A\x07$ cmd{command}\r\n").as_bytes());
            for line in 0..lines {
                term.advance(format!("out {command}.{line}\r\n").as_bytes());
            }
        }
        term.advance(b"\x1b]133;A\x07$ ");
        term
    }

    fn top_text(term: &Terminal) -> String {
        let grid = term.grid();
        grid.line(grid.viewport_top_line())
            .map(|row| row.text().trim_end().to_owned())
            .unwrap_or_default()
    }

    fn jump(term: &mut Terminal, jump: Jump) -> bool {
        match prompt_scroll(term.grid(), jump) {
            Some(scroll) => {
                term.scroll_display(scroll);
                true
            }
            None => false,
        }
    }

    #[test]
    fn jumps_back_and_forth_between_prompts() {
        let mut term = session(6);
        assert!(jump(&mut term, Jump::Previous));
        assert_eq!(top_text(&term), "$ cmd2");
        assert!(jump(&mut term, Jump::Previous));
        assert_eq!(top_text(&term), "$ cmd1");
        assert!(jump(&mut term, Jump::Previous));
        assert_eq!(top_text(&term), "$ cmd0");
        assert!(!jump(&mut term, Jump::Previous), "no older prompt");
        assert!(jump(&mut term, Jump::Next));
        assert_eq!(top_text(&term), "$ cmd1");
        assert!(jump(&mut term, Jump::Next));
        assert!(jump(&mut term, Jump::Next), "the live prompt");
        assert_eq!(term.display_offset(), 0, "back at the bottom");
        assert!(!jump(&mut term, Jump::Next));
    }

    fn output_of_last(term: &Terminal, max: usize) -> Option<String> {
        output_text(term.grid(), term.last_command()?, max)
    }

    #[test]
    fn last_output_runs_from_c_to_d() {
        let mut term = Terminal::new(TermSize::new(10, 5), TermConfig::default());
        term.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07");
        term.advance(b"a  b\r\n0123456789wrapped\r\n\r\nlast\r\n");
        term.advance(b"\x1b]133;D;0\x07\x1b]133;A\x07$ ");
        assert_eq!(
            output_of_last(&term, MAX_OUTPUT_TEXT).as_deref(),
            Some("a  b\n0123456789wrapped\n\nlast")
        );
        assert_eq!(output_of_last(&term, 8).as_deref(), Some("a  b"), "capped");
    }

    #[test]
    fn output_on_the_command_line_row_starts_at_the_mark() {
        let mut term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        // No newline before C (the shell printed the output right away).
        term.advance(b"\x1b]133;A\x07$ cmd\x1b]133;C\x07out\x1b]133;D;1\x07");
        assert_eq!(
            output_of_last(&term, MAX_OUTPUT_TEXT).as_deref(),
            Some("out")
        );
    }

    #[test]
    fn commands_without_output_have_none() {
        let mut term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        term.advance(b"\x1b]133;A\x07$ true\r\n\x1b]133;C\x07\x1b]133;D;0\x07");
        assert_eq!(output_of_last(&term, MAX_OUTPUT_TEXT), None);
        let term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        assert_eq!(output_of_last(&term, MAX_OUTPUT_TEXT), None, "no command");
    }

    #[test]
    fn output_that_scrolled_away_is_skipped() {
        let config = TermConfig {
            scrollback_lines: 3,
            ..TermConfig::default()
        };
        let mut term = Terminal::new(TermSize::new(20, 3), config);
        term.advance(b"\x1b]133;A\x07$ seq\r\n\x1b]133;C\x07");
        for n in 0..10 {
            term.advance(format!("{n}\r\n").as_bytes());
        }
        term.advance(b"\x1b]133;D;0\x07");
        let text = output_of_last(&term, MAX_OUTPUT_TEXT).unwrap();
        assert!(text.ends_with("8\n9"), "{text:?}");
        assert!(!text.contains('0'), "{text:?}");
    }

    #[test]
    fn jumps_stop_at_set_marks() {
        let mut term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        for mark in 0..2 {
            term.advance(format!("\x1b]1337;SetMark\x07mark {mark}\r\n").as_bytes());
            for line in 0..10 {
                term.advance(format!("line {line}\r\n").as_bytes());
            }
        }
        assert!(jump(&mut term, Jump::Previous));
        assert_eq!(top_text(&term), "mark 1");
        assert!(jump(&mut term, Jump::Previous));
        assert_eq!(top_text(&term), "mark 0");
        assert!(!jump(&mut term, Jump::Previous), "no older mark");
        assert!(jump(&mut term, Jump::Next));
        assert_eq!(top_text(&term), "mark 1");
    }

    #[test]
    fn no_marks_no_jumps() {
        let mut term = Terminal::new(TermSize::new(20, 5), TermConfig::default());
        for line in 0..20 {
            term.advance(format!("line {line}\r\n").as_bytes());
        }
        assert!(!jump(&mut term, Jump::Previous));
        assert!(!jump(&mut term, Jump::Next));
    }
}
