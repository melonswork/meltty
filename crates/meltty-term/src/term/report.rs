//! Queries answered with a reply to the PTY: device attributes (DA1, DA2,
//! DA3), device status reports (DSR, CPR), XTVERSION and the xterm window
//! operations meltty supports (size reports and the title stack).

use meltty_vt::Params;

use super::Terminal;
use crate::modes::TermModes;

/// The attributes meltty advertises in its primary device attributes
/// reply (`CSI ? 62 ; … c`): 62 = VT220 conformance level, 22 = ANSI
/// colour. Extend this list when a feature with its own attribute lands
/// (52 = OSC 52 clipboard).
pub(crate) const DA1_ATTRIBUTES: &str = "62;22";

/// [`DA1_ATTRIBUTES`] with 4 = sixel graphics, sent while images are
/// enabled.
const DA1_ATTRIBUTES_SIXEL: &str = "62;4;22";

/// The version reported by XTVERSION and DA2.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Most titles kept by `CSI 22 t`; pushing more drops the oldest.
const MAX_TITLE_STACK: usize = 16;

/// The crate version as one number for DA2: `major * 10000 + minor * 100 +
/// patch` (0.1.0 → 100).
fn version_number() -> u32 {
    let mut parts = VERSION
        .split(['.', '-', '+'])
        .map(|p| p.parse::<u32>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    major * 10_000 + minor * 100 + patch
}

impl Terminal {
    /// DA1 (`CSI c`): primary device attributes.
    pub(crate) fn primary_device_attributes(&mut self, params: &Params) {
        if params.value_or(0, 0) == 0 {
            let attributes = if self.graphics.enabled() {
                DA1_ATTRIBUTES_SIXEL
            } else {
                DA1_ATTRIBUTES
            };
            self.reply(format!("\x1b[?{attributes}c"));
        }
    }

    /// DA2 (`CSI > c`): secondary device attributes, `CSI > 1 ; version ;
    /// 0 c` (1 = VT220-class terminal, like kitty and ghostty).
    pub(crate) fn secondary_device_attributes(&mut self, params: &Params) {
        if params.value_or(0, 0) == 0 {
            self.reply(format!("\x1b[>1;{};0c", version_number()));
        }
    }

    /// DA3 (`CSI = c`): tertiary device attributes (a unit id of zeros).
    pub(crate) fn tertiary_device_attributes(&mut self, params: &Params) {
        if params.value_or(0, 0) == 0 {
            self.reply("\x1bP!|00000000\x1b\\");
        }
    }

    /// DSR (`CSI n`): operating status (5) and cursor position (6).
    pub(crate) fn device_status_report(&mut self, params: &Params) {
        match params.value_or(0, 0) {
            5 => self.reply("\x1b[0n"),
            6 => {
                let (row, col) = self.report_position();
                self.reply(format!("\x1b[{row};{col}R"));
            }
            _ => {}
        }
    }

    /// DEC-specific DSR (`CSI ? n`): extended cursor position (6, with
    /// page 1) and the colour scheme (996).
    pub(crate) fn dec_device_status_report(&mut self, params: &Params) {
        match params.value_or(0, 0) {
            6 => {
                let (row, col) = self.report_position();
                self.reply(format!("\x1b[?{row};{col};1R"));
            }
            996 => self.report_color_scheme(),
            _ => {}
        }
    }

    /// The 1-based cursor position for CPR, relative to the margins in
    /// origin mode.
    fn report_position(&self) -> (usize, usize) {
        let (mut x, mut y) = (self.cursor.x, self.cursor.y);
        if self.modes.contains(TermModes::ORIGIN) {
            x = x.saturating_sub(self.margin_left);
            y = y.saturating_sub(self.scroll_top);
        }
        (y + 1, x + 1)
    }

    /// XTVERSION (`CSI > q`): `DCS > | meltty <version> ST`.
    pub(crate) fn report_version(&mut self, params: &Params) {
        if params.value_or(0, 0) == 0 {
            self.reply(format!("\x1bP>|meltty {VERSION}\x1b\\"));
        }
    }

    /// XTWINOPS (`CSI Ps ; … t`). Only reports and the title stack are
    /// supported: applications may not move, resize or iconify windows.
    pub(crate) fn window_ops(&mut self, params: &Params) {
        let s = self.size;
        match params.value_or(0, 0) {
            // Text area size in pixels (`14 ; 2` asks for the window,
            // which is the same thing without decorations).
            14 => {
                let height = u32::from(s.rows) * u32::from(s.cell_height);
                let width = u32::from(s.cols) * u32::from(s.cell_width);
                self.reply(format!("\x1b[4;{height};{width}t"));
            }
            // Cell size in pixels.
            16 => self.reply(format!("\x1b[6;{};{}t", s.cell_height, s.cell_width)),
            // Text area size in cells.
            18 => self.reply(format!("\x1b[8;{};{}t", s.rows, s.cols)),
            // Screen size in cells: the text area is all meltty exposes.
            19 => self.reply(format!("\x1b[9;{};{}t", s.rows, s.cols)),
            // Push the window title (0: icon and window, 2: window).
            22 if matches!(params.value_or(1, 0), 0 | 2) => self.push_title(),
            // Pop the window title.
            23 if matches!(params.value_or(1, 0), 0 | 2) => self.pop_title(),
            other => log::trace!("unhandled XTWINOPS {other}"),
        }
    }

    fn push_title(&mut self) {
        if self.title_stack.len() >= MAX_TITLE_STACK {
            self.title_stack.remove(0);
        }
        self.title_stack.push(self.title.clone());
    }

    fn pop_title(&mut self) {
        if let Some(title) = self.title_stack.pop() {
            self.set_title(title);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::TermEvent;

    #[test]
    fn title_stack_push_and_pop() {
        let mut t = Terminal::default();
        t.set_title(Some("a".into()));
        t.advance(b"\x1b[22;0t");
        t.set_title(Some("b".into()));
        t.advance(b"\x1b[22;2t");
        t.set_title(None);
        t.drain_events().for_each(drop);

        t.advance(b"\x1b[23;2t");
        assert_eq!(t.title(), Some("b"));
        t.advance(b"\x1b[23;0t");
        assert_eq!(t.title(), Some("a"));
        let events: Vec<_> = t.drain_events().collect();
        assert_eq!(events, [TermEvent::TitleChanged(Some("a".into()))]);
        t.advance(b"\x1b[23;0t");
        assert_eq!(t.title(), Some("a"), "empty stack: unchanged");
    }

    #[test]
    fn title_stack_icon_only_is_ignored() {
        let mut t = Terminal::default();
        t.set_title(Some("a".into()));
        t.advance(b"\x1b[22;1t");
        t.set_title(Some("b".into()));
        t.advance(b"\x1b[23;1t\x1b[23;0t");
        assert_eq!(t.title(), Some("b"));
    }

    #[test]
    fn title_stack_is_capped() {
        let mut t = Terminal::default();
        for i in 0..100 {
            t.set_title(Some(i.to_string()));
            t.advance(b"\x1b[22t");
        }
        assert_eq!(t.title_stack.len(), MAX_TITLE_STACK);
        for _ in 0..100 {
            t.advance(b"\x1b[23t");
        }
        let oldest = 100 - MAX_TITLE_STACK;
        assert_eq!(t.title(), Some(oldest.to_string().as_str()));
    }
}
