//! ANSI modes (SM/RM), DEC private modes (DECSET/DECRST), mode reports
//! (DECRQM) and the alternate screen.

use std::time::Instant;

use meltty_input::{MouseEncoding, MouseProtocol};
use meltty_vt::Params;

use super::Terminal;
use crate::event::TermEvent;
use crate::modes::{ColorScheme, TermModes};

/// A DECRPM mode state (`CSI … ; Ps $ y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum ModeState {
    NotRecognized = 0,
    Set = 1,
    Reset = 2,
}

impl ModeState {
    fn from(on: bool) -> ModeState {
        if on { ModeState::Set } else { ModeState::Reset }
    }
}

impl Terminal {
    /// SM / RM: set or reset ANSI modes.
    pub(crate) fn set_ansi_modes(&mut self, params: &Params, on: bool) {
        for p in params {
            match p.first() {
                Some(4) => self.modes.set(TermModes::INSERT, on),
                Some(20) => self.modes.set(TermModes::LINE_FEED_NEW_LINE, on),
                other => log::trace!("unhandled ANSI mode {other:?}"),
            }
        }
    }

    /// DECSET / DECRST: set or reset DEC private modes.
    pub(crate) fn set_dec_modes(&mut self, params: &Params, on: bool) {
        for p in params {
            if let Some(mode) = p.first() {
                self.set_dec_mode(mode, on);
            }
        }
    }

    fn set_dec_mode(&mut self, mode: u16, on: bool) {
        let mouse = self.mouse;
        match mode {
            1 => self.keyboard.app_cursor = on,
            5 => {
                if self.modes.contains(TermModes::REVERSE_VIDEO) != on {
                    self.modes.set(TermModes::REVERSE_VIDEO, on);
                    self.damage_epoch += 1;
                }
            }
            6 => {
                self.modes.set(TermModes::ORIGIN, on);
                self.goto_origin(0, 0);
            }
            7 => self.modes.set(TermModes::AUTOWRAP, on),
            9 => self.set_mouse_protocol(MouseProtocol::X10, on),
            12 => {
                if self.cursor_style.blinking != on {
                    self.cursor_style.blinking = on;
                    self.push_event(TermEvent::CursorStyleChanged(self.cursor_style));
                }
            }
            25 => self.modes.set(TermModes::SHOW_CURSOR, on),
            47 => self.set_alt_screen(on, false, false),
            66 => self.keyboard.app_keypad = on,
            67 => self.keyboard.backarrow_sends_bs = on,
            69 => {
                self.modes.set(TermModes::LEFT_RIGHT_MARGINS, on);
                if !on {
                    self.margin_left = 0;
                    self.margin_right = self.cols() - 1;
                }
            }
            80 | 1070 | 8452 => self.set_sixel_mode(mode, on),
            1000 => self.set_mouse_protocol(MouseProtocol::Normal, on),
            1002 => self.set_mouse_protocol(MouseProtocol::ButtonEvent, on),
            1003 => self.set_mouse_protocol(MouseProtocol::AnyEvent, on),
            1004 => self.modes.set(TermModes::FOCUS_REPORTING, on),
            1005 => self.set_mouse_encoding(MouseEncoding::Utf8, on),
            1006 => self.set_mouse_encoding(MouseEncoding::Sgr, on),
            1007 => self.mouse.alternate_scroll = on,
            1015 => self.set_mouse_encoding(MouseEncoding::Urxvt, on),
            1016 => self.set_mouse_encoding(MouseEncoding::SgrPixels, on),
            1047 => self.set_alt_screen(on, false, true),
            1048 => {
                if on {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1049 => self.set_alt_screen(on, true, true),
            2004 => self.modes.set(TermModes::BRACKETED_PASTE, on),
            2026 => self.set_synchronized_output(on),
            2027 => self.modes.set(TermModes::GRAPHEME_CLUSTERING, on),
            2031 => self.modes.set(TermModes::COLOR_SCHEME_REPORTS, on),
            2048 => {
                self.modes.set(TermModes::IN_BAND_RESIZE, on);
                if on {
                    // The spec asks for a report on every enable.
                    self.report_in_band_size();
                }
            }
            _ => log::trace!("unhandled DEC mode {mode} {on}"),
        }
        if self.mouse != mouse {
            self.push_event(TermEvent::MouseModesChanged(self.mouse));
        }
    }

    /// Mouse tracking modes are exclusive; resetting any of them turns
    /// reporting off (like xterm).
    fn set_mouse_protocol(&mut self, protocol: MouseProtocol, on: bool) {
        self.mouse.protocol = if on { protocol } else { MouseProtocol::Off };
    }

    /// Encodings are exclusive; resetting the active one restores the
    /// default encoding, resetting another one does nothing.
    fn set_mouse_encoding(&mut self, encoding: MouseEncoding, on: bool) {
        if on {
            self.mouse.encoding = encoding;
        } else if self.mouse.encoding == encoding {
            self.mouse.encoding = MouseEncoding::Default;
        }
    }

    fn set_synchronized_output(&mut self, on: bool) {
        self.modes.set(TermModes::SYNCHRONIZED_OUTPUT, on);
        if !on {
            self.sync_since = None;
        } else if self.sync_since.is_none() {
            self.sync_since = Some(Instant::now());
        }
    }

    // ----- DECRQM ---------------------------------------------------------------------

    /// DECRQM for an ANSI mode: `CSI Ps $ p` → `CSI Ps ; Pm $ y`.
    pub(crate) fn report_ansi_mode(&mut self, params: &Params) {
        let mode = params.value_or(0, 0);
        let state = match mode {
            4 => ModeState::from(self.modes.contains(TermModes::INSERT)),
            20 => ModeState::from(self.modes.contains(TermModes::LINE_FEED_NEW_LINE)),
            _ => ModeState::NotRecognized,
        };
        self.reply(format!("\x1b[{mode};{}$y", state as u8));
    }

    /// DECRQM for a DEC private mode: `CSI ? Ps $ p` → `CSI ? Ps ; Pm $ y`.
    pub(crate) fn report_dec_mode(&mut self, params: &Params) {
        let mode = params.value_or(0, 0);
        let state = self.dec_mode_state(mode);
        self.reply(format!("\x1b[?{mode};{}$y", state as u8));
    }

    fn dec_mode_state(&self, mode: u16) -> ModeState {
        let flag = |f: TermModes| ModeState::from(self.modes.contains(f));
        let protocol = |p: MouseProtocol| ModeState::from(self.mouse.protocol == p);
        let encoding = |e: MouseEncoding| ModeState::from(self.mouse.encoding == e);
        match mode {
            1 => ModeState::from(self.keyboard.app_cursor),
            5 => flag(TermModes::REVERSE_VIDEO),
            6 => flag(TermModes::ORIGIN),
            7 => flag(TermModes::AUTOWRAP),
            9 => protocol(MouseProtocol::X10),
            12 => ModeState::from(self.cursor_style.blinking),
            25 => flag(TermModes::SHOW_CURSOR),
            47 | 1047 | 1049 => ModeState::from(self.alt_active),
            // 1048 only saves and restores; xterm reports it as reset.
            1048 => ModeState::Reset,
            66 => ModeState::from(self.keyboard.app_keypad),
            67 => ModeState::from(self.keyboard.backarrow_sends_bs),
            69 => flag(TermModes::LEFT_RIGHT_MARGINS),
            80 | 1070 | 8452 => ModeState::from(self.sixel_mode(mode)),
            1000 => protocol(MouseProtocol::Normal),
            1002 => protocol(MouseProtocol::ButtonEvent),
            1003 => protocol(MouseProtocol::AnyEvent),
            1004 => flag(TermModes::FOCUS_REPORTING),
            1005 => encoding(MouseEncoding::Utf8),
            1006 => encoding(MouseEncoding::Sgr),
            1007 => ModeState::from(self.mouse.alternate_scroll),
            1015 => encoding(MouseEncoding::Urxvt),
            1016 => encoding(MouseEncoding::SgrPixels),
            2004 => flag(TermModes::BRACKETED_PASTE),
            2026 => flag(TermModes::SYNCHRONIZED_OUTPUT),
            2027 => flag(TermModes::GRAPHEME_CLUSTERING),
            2031 => flag(TermModes::COLOR_SCHEME_REPORTS),
            2048 => flag(TermModes::IN_BAND_RESIZE),
            _ => ModeState::NotRecognized,
        }
    }

    // ----- alternate screen -------------------------------------------------------------

    /// Switch to (`on`) or from the alternate screen. `save_cursor`: save
    /// the cursor before entering and restore it after leaving (1049).
    /// `clear`: clear the alternate screen when entering (1047, 1049).
    /// Switching to the screen that is already active does nothing, like
    /// kitty.
    fn set_alt_screen(&mut self, on: bool, save_cursor: bool, clear: bool) {
        if on == self.alt_active {
            return;
        }
        let pointer = self.pointer_shape();
        // A selection belongs to the screen it was made on.
        self.selection = None;
        if on {
            if save_cursor {
                self.save_cursor();
            }
            self.alt_active = true;
            // The alternate screen starts with an empty kitty keyboard
            // stack; the primary's is kept for the return.
            self.kitty_alt = Default::default();
            // Likewise for the pointer shape stack.
            self.pointer_alt.clear();
            if clear {
                let blank = self.cursor.pen.blank();
                let rows = self.rows();
                self.alternate.clear_rows(0..rows, &blank);
                self.clear_images(crate::graphics::Screen::Alternate, true);
            }
            self.primary.reset_display_offset();
        } else {
            self.alt_active = false;
            if save_cursor {
                self.restore_cursor();
            }
        }
        self.sync_kitty_flags();
        self.cursor.pending_wrap = false;
        self.damage_epoch += 1;
        self.push_event(TermEvent::AlternateScreen(on));
        self.pointer_shape_maybe_changed(pointer);
    }

    // ----- reports ----------------------------------------------------------------------

    /// Mode 2048 report: `CSI 48 ; rows ; cols ; height_px ; width_px t`.
    pub(crate) fn report_in_band_size(&mut self) {
        let s = self.size;
        let height = u32::from(s.rows) * u32::from(s.cell_height);
        let width = u32::from(s.cols) * u32::from(s.cell_width);
        self.reply(format!("\x1b[48;{};{};{height};{width}t", s.rows, s.cols));
    }

    /// The colour scheme report: `CSI ? 997 ; 1 n` (dark) or `2` (light).
    pub(crate) fn report_color_scheme(&mut self) {
        let n = match self.color_scheme {
            ColorScheme::Dark => 1,
            ColorScheme::Light => 2,
        };
        self.reply(format!("\x1b[?997;{n}n"));
    }

    /// Tell the terminal the desktop colour scheme changed (or the user
    /// switched between a dark and a light theme). Applications that
    /// enabled mode 2031 get a report.
    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        if scheme == self.color_scheme {
            return;
        }
        self.color_scheme = scheme;
        if self.modes.contains(TermModes::COLOR_SCHEME_REPORTS) {
            self.report_color_scheme();
        }
    }

    /// The colour scheme last given to
    /// [`set_color_scheme`](Terminal::set_color_scheme).
    pub fn color_scheme(&self) -> ColorScheme {
        self.color_scheme
    }

    /// `true` while an application holds a synchronized update (mode
    /// 2026): the owner should not wake the renderer until it ends or a
    /// timeout (150 ms in meltty) passes.
    pub fn is_synchronized_update(&self) -> bool {
        self.sync_since.is_some()
    }

    /// When the current synchronized update began, if one is in progress.
    pub fn synchronized_update_since(&self) -> Option<Instant> {
        self.sync_since
    }
}
