//! Scripted actions for testing the GUI: `MELTTY_DEBUG_ACTIONS`.
//!
//! The variable holds comma-separated steps that run one after another in
//! the focused window once the first frame is drawn, as if their
//! keybindings had been pressed:
//!
//! - an action name: `split_right`, `next_tab`, `increase_font_size` …
//! - `goto_tab=N` and `send_text=TEXT` for the actions with an argument;
//!   in the text `\r`, `\n`, `\t`, `\e` (Esc) and `\\` are escapes;
//! - `sleep=MS` waits before the next step.
//!
//! Steps are [`STEP_GAP`] apart so each one is drawn. With
//! `MELTTY_DEBUG_FRAME_PNG` this makes splits, tabs and font zoom
//! checkable without a keyboard (`…,sleep=500,quit` ends the run).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use meltty_config::Action;

/// Environment variable with the steps.
pub const DEBUG_ACTIONS_ENV: &str = "MELTTY_DEBUG_ACTIONS";

/// Pause between steps.
pub const STEP_GAP: Duration = Duration::from_millis(100);

/// Longest accepted `sleep=MS`.
const MAX_SLEEP: Duration = Duration::from_secs(600);

/// One step of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Run an action.
    Action(Action),
    /// Wait this long before the next step.
    Sleep(Duration),
}

/// A script being run.
#[derive(Debug, Default)]
pub struct Script {
    steps: VecDeque<Step>,
    next: Option<Instant>,
}

impl Script {
    /// A script of `steps`, not started.
    pub fn new(steps: Vec<Step>) -> Script {
        Script {
            steps: steps.into(),
            next: None,
        }
    }

    /// Start running at `now` (after the first frame). Does nothing once
    /// started.
    pub fn start(&mut self, now: Instant) {
        if self.next.is_none() && !self.steps.is_empty() {
            self.next = Some(now + STEP_GAP);
        }
    }

    /// When the next step is due, while running.
    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    /// The action due at `now`, if any. Sleeps are taken care of here.
    pub fn due(&mut self, now: Instant) -> Option<Action> {
        loop {
            let next = self.next?;
            if next > now {
                return None;
            }
            match self.steps.pop_front() {
                None => {
                    self.next = None;
                    return None;
                }
                Some(Step::Sleep(pause)) => self.next = Some(now + pause),
                Some(Step::Action(action)) => {
                    self.next = (!self.steps.is_empty()).then(|| now + STEP_GAP);
                    return Some(action);
                }
            }
        }
    }
}

/// Parse the steps of `MELTTY_DEBUG_ACTIONS`.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let step = match part.split_once('=') {
            Some(("sleep", ms)) => {
                let ms: u64 = ms.trim().parse().map_err(|_| format!("bad sleep {ms:?}"))?;
                Step::Sleep(Duration::from_millis(ms).min(MAX_SLEEP))
            }
            Some(("goto_tab", n)) => {
                let n: u16 = n.trim().parse().map_err(|_| format!("bad tab {n:?}"))?;
                Step::Action(Action::GotoTab(n))
            }
            Some(("send_text", text)) => Step::Action(Action::SendText(unescape(text))),
            _ => Step::Action(
                Action::from_name(part).ok_or_else(|| format!("unknown action {part:?}"))?,
            ),
        };
        steps.push(step);
    }
    Ok(steps)
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steps() {
        let steps = parse("split_right, sleep=250,goto_tab=2,send_text=ls\\r,quit").unwrap();
        assert_eq!(
            steps,
            [
                Step::Action(Action::SplitRight),
                Step::Sleep(Duration::from_millis(250)),
                Step::Action(Action::GotoTab(2)),
                Step::Action(Action::SendText("ls\r".into())),
                Step::Action(Action::Quit),
            ]
        );
        assert!(parse("split_sideways").is_err());
        assert!(parse("sleep=soon").is_err());
        assert_eq!(parse(" , ").unwrap(), []);
    }

    #[test]
    fn runs_steps_in_order_with_gaps_and_sleeps() {
        let mut script = Script::new(parse("next_tab,sleep=1000,quit").unwrap());
        let t0 = Instant::now();
        assert_eq!(script.due(t0), None, "not started");
        script.start(t0);
        assert_eq!(script.due(t0), None, "first step after a gap");
        let t1 = t0 + STEP_GAP;
        assert_eq!(script.due(t1), Some(Action::NextTab));
        let t2 = t1 + STEP_GAP;
        assert_eq!(script.due(t2), None, "sleeping");
        assert_eq!(script.deadline(), Some(t2 + Duration::from_secs(1)));
        assert_eq!(script.due(t2 + Duration::from_secs(1)), Some(Action::Quit));
        assert_eq!(script.deadline(), None, "done");
    }
}
