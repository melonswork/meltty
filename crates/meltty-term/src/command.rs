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
//! The terminal marks the rows (see [`RowFlags`](crate::RowFlags)), which
//! is enough to jump between prompts, and keeps a [`CommandInfo`] for the
//! command in progress and the last finished one.

use std::time::{Duration, Instant};

use crate::point::Point;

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
