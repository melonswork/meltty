//! Scripted actions for testing the GUI: `MELTTY_DEBUG_ACTIONS`.
//!
//! The variable holds comma-separated steps that run one after another in
//! the focused window once the first frame is drawn, as if their
//! keybindings had been pressed:
//!
//! - an action name: `split_right`, `next_tab`, `increase_font_size` …
//! - `goto_tab=N` and `send_text=TEXT` for the actions with an argument;
//!   in the text `\r`, `\n`, `\t`, `\e` (Esc) and `\\` are escapes;
//! - `sleep=MS` waits before the next step;
//! - simulated mouse input in physical pixels: `move=XxY`,
//!   `press=left|middle|right`, `release=…`, `wheel=LINES` (positive is
//!   up) and `pixels=PX` (a trackpad scroll).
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
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Run an action.
    Action(Action),
    /// Simulate mouse input.
    Mouse(MouseStep),
    /// Wait this long before the next step.
    Sleep(Duration),
}

/// Simulated mouse input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseStep {
    /// Move the pointer to a physical pixel position.
    Move(f64, f64),
    /// Press a button.
    Press(winit::event::MouseButton),
    /// Release a button.
    Release(winit::event::MouseButton),
    /// Turn the wheel by lines (positive is up).
    Wheel(f32),
    /// Scroll a trackpad by pixels (positive is up).
    Pixels(f64),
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

    /// Whether there are no steps (no script).
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// When the next step is due, while running.
    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    /// The step due at `now`, if any. Sleeps are taken care of here.
    pub fn due(&mut self, now: Instant) -> Option<Step> {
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
                Some(step) => {
                    self.next = (!self.steps.is_empty()).then(|| now + STEP_GAP);
                    return Some(step);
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
            Some(("move", at)) => {
                let bad = || format!("bad position {at:?}");
                let (x, y) = at.split_once('x').ok_or_else(bad)?;
                let x: f64 = x.trim().parse().map_err(|_| bad())?;
                let y: f64 = y.trim().parse().map_err(|_| bad())?;
                Step::Mouse(MouseStep::Move(x, y))
            }
            Some(("press", b)) => Step::Mouse(MouseStep::Press(mouse_button(b)?)),
            Some(("release", b)) => Step::Mouse(MouseStep::Release(mouse_button(b)?)),
            Some(("wheel", n)) => {
                let lines: f32 = n.trim().parse().map_err(|_| format!("bad wheel {n:?}"))?;
                Step::Mouse(MouseStep::Wheel(lines))
            }
            Some(("pixels", n)) => {
                let px: f64 = n.trim().parse().map_err(|_| format!("bad pixels {n:?}"))?;
                Step::Mouse(MouseStep::Pixels(px))
            }
            _ => Step::Action(
                Action::from_name(part).ok_or_else(|| format!("unknown action {part:?}"))?,
            ),
        };
        steps.push(step);
    }
    Ok(steps)
}

fn mouse_button(name: &str) -> Result<winit::event::MouseButton, String> {
    use winit::event::MouseButton as B;
    Ok(match name.trim() {
        "left" => B::Left,
        "middle" => B::Middle,
        "right" => B::Right,
        other => return Err(format!("unknown mouse button {other:?}")),
    })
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
        assert_eq!(
            parse("move=10x20.5,press=left,release=left,wheel=-3,pixels=40").unwrap(),
            [
                Step::Mouse(MouseStep::Move(10.0, 20.5)),
                Step::Mouse(MouseStep::Press(winit::event::MouseButton::Left)),
                Step::Mouse(MouseStep::Release(winit::event::MouseButton::Left)),
                Step::Mouse(MouseStep::Wheel(-3.0)),
                Step::Mouse(MouseStep::Pixels(40.0)),
            ]
        );
        assert!(parse("move=10").is_err());
        assert!(parse("press=thumb").is_err());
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
        assert_eq!(script.due(t1), Some(Step::Action(Action::NextTab)));
        let t2 = t1 + STEP_GAP;
        assert_eq!(script.due(t2), None, "sleeping");
        assert_eq!(script.deadline(), Some(t2 + Duration::from_secs(1)));
        assert_eq!(
            script.due(t2 + Duration::from_secs(1)),
            Some(Step::Action(Action::Quit))
        );
        assert_eq!(script.deadline(), None, "done");
    }
}
