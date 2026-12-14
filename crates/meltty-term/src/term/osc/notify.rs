//! OSC 9: ConEmu's sub-commands, of which meltty supports progress
//! (`9;4`) and the working directory (`9;9`).
//!
//! Progress is `OSC 9 ; 4 ; state ; percent ST`
//! (<https://learn.microsoft.com/en-us/windows/terminal/tutorials/progress-bar-sequences>):
//! state 0 removes the indicator, 1 shows `percent`, 2 is an error, 3 is
//! indeterminate and 4 is paused (a warning). An error or pause without
//! a percentage keeps the previous one. Percentages above 100 are
//! clamped.

use std::path::PathBuf;

use super::parse_decimal;
use crate::event::{Progress, ProgressState, TermEvent, WorkingDirectory};
use crate::term::Terminal;

impl Terminal {
    /// OSC 9.
    pub(super) fn osc_9(&mut self, rest: &[u8]) {
        let (sub, args) = match rest.iter().position(|&b| b == b';') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, &[][..]),
        };
        match parse_decimal(sub) {
            Some(4) => self.osc_progress(args),
            Some(9) => self.osc_conemu_cwd(args),
            // Other ConEmu sub-commands (sleep, message box, tab title,
            // macros, …) are ignored.
            Some(1..=12) => log::trace!("ignoring ConEmu OSC 9;{sub:?}"),
            _ => log::trace!("unhandled OSC 9"),
        }
    }

    /// `OSC 9 ; 4 ; state ; percent`.
    fn osc_progress(&mut self, args: &[u8]) {
        let mut parts = args.split(|&b| b == b';');
        let state = parts
            .next()
            .filter(|s| !s.is_empty())
            .map_or(Some(0), parse_decimal);
        let percent = parts
            .next()
            .and_then(parse_decimal)
            .map(|p| p.min(100) as u8);
        let previous = self.progress.and_then(|p| p.percent);
        let progress = match state {
            Some(0) => None,
            Some(1) => Some(Progress {
                state: ProgressState::Normal,
                percent: Some(percent.unwrap_or(0)),
            }),
            Some(2) => Some(Progress {
                state: ProgressState::Error,
                percent: percent.or(previous),
            }),
            Some(3) => Some(Progress {
                state: ProgressState::Indeterminate,
                percent: None,
            }),
            Some(4) => Some(Progress {
                state: ProgressState::Paused,
                percent: percent.or(previous),
            }),
            _ => return,
        };
        self.set_progress(progress);
    }

    /// Change the progress, telling the owner if it changed.
    pub(crate) fn set_progress(&mut self, progress: Option<Progress>) {
        if progress != self.progress {
            self.progress = progress;
            self.push_event(TermEvent::ProgressChanged(progress));
        }
    }

    /// `OSC 9 ; 9 ; path`: ConEmu's working directory report, a plain
    /// absolute path, possibly in double quotes.
    fn osc_conemu_cwd(&mut self, path: &[u8]) {
        let path = path
            .strip_prefix(b"\"")
            .and_then(|p| p.strip_suffix(b"\""))
            .unwrap_or(path);
        let Ok(path) = std::str::from_utf8(path) else {
            return;
        };
        if path.starts_with('/') && path.len() <= 4096 && !path.chars().any(char::is_control) {
            self.set_working_directory(WorkingDirectory {
                host: None,
                path: PathBuf::from(path),
            });
        }
    }
}
