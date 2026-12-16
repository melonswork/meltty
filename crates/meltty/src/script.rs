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
//!   up) and `pixels=PX` (a trackpad scroll);
//! - simulated keys: `key=COMBO` presses a key as written in keybindings
//!   (`key=enter`, `key=shift+n`, `key=ctrl+v`), going through the
//!   keybindings and overlays like a real press (but not inline
//!   questions such as "Quit meltty?": only real keys answer those, and a
//!   scripted key goes past them to the pane), and `type=TEXT` types
//!   text as an input method commits it (escapes as in `send_text`);
//! - `mods=MODIFIERS` holds modifiers for the mouse steps that follow, as
//!   if those keys were down (`mods=cmd+alt+shift`, `mods=none` lets go);
//! - `drop=PATH` drops a file on the window, as from a file manager;
//! - `appearance=light|dark` acts as if the system's appearance changed
//!   to it (a theme with `mode = "system"` follows);
//! - `menu=PATH` chooses a menu bar item by its titles (`menu=Pane/Broadcast
//!   Input`): the native menu bar's on macOS, the menu button's on Linux.
//!
//! Steps are [`STEP_GAP`] apart so each one is drawn. With
//! `MELTTY_DEBUG_FRAME_PNG` this makes splits, tabs, font zoom, the
//! selection, the search bar and copy mode checkable without a keyboard
//! (`…,sleep=500,quit` ends the run).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use meltty_config::{Action, Appearance};
use meltty_input::{Key, KeyCombo, KeyEvent, Modifiers};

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
    /// Press a key (see [`key_event`]).
    Key(KeyCombo),
    /// Type text, as an input method commits it.
    Type(String),
    /// Hold these modifiers from now on (none: let go).
    Modifiers(Modifiers),
    /// Drop a file on the window.
    Drop(PathBuf),
    /// Pretend the system appearance changed.
    Appearance(Appearance),
    /// Choose the menu bar item at this path of titles (`/` between).
    Menu(String),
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
            Some(("key", combo)) => Step::Key(
                combo
                    .trim()
                    .parse()
                    .map_err(|e| format!("bad key {combo:?}: {e}"))?,
            ),
            Some(("type", text)) => Step::Type(unescape(text)),
            Some(("mods", mods)) => Step::Modifiers(modifiers(mods)?),
            Some(("drop", path)) => Step::Drop(PathBuf::from(unescape(path))),
            Some(("menu", path)) => Step::Menu(path.trim().to_owned()),
            Some(("appearance", a)) => Step::Appearance(match a.trim() {
                "light" => Appearance::Light,
                "dark" => Appearance::Dark,
                other => return Err(format!("unknown appearance {other:?}")),
            }),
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

/// The key press a keyboard would send for `combo`: a letter with no
/// modifiers but Shift also types itself (`shift+n` types `N`).
pub fn key_event(combo: KeyCombo) -> KeyEvent {
    let typing = !combo
        .mods
        .intersects(Modifiers::CTRL | Modifiers::ALT | Modifiers::SUPER);
    let shifted = match combo.key {
        Key::Char(c) => Some(c.to_uppercase().next().unwrap_or(c)),
        Key::Named(_) => None,
    };
    let text = match combo.key {
        Key::Char(c) if typing => Some(if combo.mods.contains(Modifiers::SHIFT) {
            c.to_uppercase().collect()
        } else {
            c.to_string()
        }),
        _ => None,
    };
    KeyEvent {
        key: combo.key,
        shifted,
        text,
        mods: combo.mods,
        ..KeyEvent::default()
    }
}

/// Modifiers written as in key combos (`cmd+alt`), or `none`.
fn modifiers(text: &str) -> Result<Modifiers, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("none") {
        return Ok(Modifiers::empty());
    }
    // The combo parser reads the names; the key is a stand-in.
    format!("{text}+a")
        .parse::<KeyCombo>()
        .map(|combo| combo.mods)
        .map_err(|e| format!("bad modifiers {text:?}: {e}"))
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
        assert_eq!(
            parse("key=shift+n,type=a\\tb,drop=/tmp/a b,appearance=light,menu=Pane/Zoom Pane")
                .unwrap(),
            [
                Step::Key(KeyCombo::new(Key::Char('n'), Modifiers::SHIFT)),
                Step::Type("a\tb".into()),
                Step::Drop("/tmp/a b".into()),
                Step::Appearance(Appearance::Light),
                Step::Menu("Pane/Zoom Pane".into()),
            ]
        );
        assert_eq!(
            parse("mods=ctrl+alt+shift,mods=none").unwrap(),
            [
                Step::Modifiers(Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
                Step::Modifiers(Modifiers::empty()),
            ]
        );
        assert!(parse("mods=elbow").is_err());
        assert!(parse("appearance=dusk").is_err());
        assert!(parse("key=shift+nope").is_err());
        assert!(parse("move=10").is_err());
        assert!(parse("press=thumb").is_err());
        assert!(parse("split_sideways").is_err());
        assert!(parse("sleep=soon").is_err());
        assert_eq!(parse(" , ").unwrap(), []);
    }

    #[test]
    fn simulated_keys_type_like_a_keyboard() {
        let key = |s: &str| key_event(s.parse().unwrap());
        let n = key("n");
        assert_eq!((n.key, n.text.as_deref()), (Key::Char('n'), Some("n")));
        let shift_n = key("shift+n");
        assert_eq!(shift_n.text.as_deref(), Some("N"));
        assert_eq!(shift_n.shifted, Some('N'));
        assert_eq!(shift_n.mods, Modifiers::SHIFT);
        assert_eq!(key("ctrl+v").text, None);
        let enter = key("enter");
        assert_eq!(enter.key, Key::Named(meltty_input::NamedKey::Enter));
        assert_eq!(enter.text, None);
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
