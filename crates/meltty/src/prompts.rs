//! Jumping between shell prompts in the scrollback.
//!
//! Shells with OSC 133 integration mark the row each prompt starts on
//! ([`RowFlags::PROMPT`]); the jump actions scroll the view so the
//! previous or next marked prompt is at its top.

use meltty_term::{Grid, RowFlags, Scroll};

/// Which prompt to jump to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jump {
    /// The nearest prompt above the top of the view.
    Previous,
    /// The nearest prompt below the top of the view.
    Next,
}

/// The scroll that brings the previous or next prompt to the top of the
/// view of `grid`, or `None` when there is no such prompt (or the view
/// would not move). A prompt on the live screen scrolls back to the
/// bottom.
pub fn prompt_scroll(grid: &Grid, jump: Jump) -> Option<Scroll> {
    let top = grid.viewport_top_line();
    let is_prompt = |line: u64| {
        grid.line(line)
            .is_some_and(|row| row.flags().contains(RowFlags::PROMPT))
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
