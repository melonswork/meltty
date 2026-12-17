//! The mouse in a window: wheel scrolling, mouse reports to programs,
//! focusing panes by clicking (or hovering), dragging dividers, selecting
//! text (carried out in `select.rs`), opening links (`links.rs`) and
//! moving panes (`pane_drag.rs`).
//!
//! The decisions are pure functions in [`crate::input::mouse`]; this file
//! tracks the pointer and carries them out.

use std::time::Instant;

use meltty_input::{
    Modifiers, MouseAction, MouseButton, MouseEvent, MouseModes, encode_alternate_scroll,
    encode_mouse,
};
use meltty_mux::{DividerDrag, Point, Size};
use meltty_term::Scroll;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseScrollDelta, TouchPhase};
use winit::keyboard::ModifiersState;
use winit::window::{CursorIcon, ResizeDirection};

use super::TermWindow;
use super::links::Hover;
use super::pane_drag::PaneDrag;
use super::select::{Autoscroll, Selecting};
use super::tab_bar::BarInput;
use crate::actions::Request;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::input::keyboard;
use crate::input::mouse::{
    self, Buttons, CellPos, DIVIDER_GRAB, Hit, Wheel, WheelTarget, cell_in, hit_test,
    is_menu_click, opens_context_menu, reports, wheel_target,
};
use crate::input::selection::ClickCounter;
use crate::pane::PaneId;
use crate::platform;
use crate::script::MouseStep;
use crate::tabs::row::RowClicks;

/// Most wheel steps reported to a program for one event, so a flick on a
/// trackpad does not flood it.
const MAX_WHEEL_REPORTS: u32 = 64;

/// How far from its edges, in logical pixels, an undecorated window is
/// resized from where meltty has to do it itself.
const RESIZE_BORDER: f64 = 6.0;

/// What the window knows about the mouse.
#[derive(Debug, Default)]
pub(super) struct Pointer {
    /// Where the pointer is, physical pixels; `None` outside the window.
    pos: Option<Point>,
    /// Buttons held.
    held: Buttons,
    /// The pane a button was pressed in, which gets the motion and the
    /// release, and whether the press was reported to its program.
    capture: Option<(PaneId, bool)>,
    /// A divider being dragged.
    drag: Option<DividerDrag>,
    /// Wheel fractions.
    wheel: Wheel,
    /// The last motion reported: pane and cell (pixel for SGR-pixels).
    last_motion: Option<(PaneId, u32, u32)>,
    /// The pointer shape set last.
    icon: CursorIcon,
    /// The pointer is hidden while typing.
    hidden: bool,
    /// Counts double and triple clicks.
    pub(super) clicks: ClickCounter,
    /// A selection being made with the left button.
    pub(super) selecting: Option<Selecting>,
    /// Scrolling while a selection drag is outside its pane.
    pub(super) autoscroll: Option<Autoscroll>,
    /// The link under the pointer while the link modifier is held.
    pub(super) hover: Option<Hover>,
    /// A left press on a link: its pane and cell. Releasing it on the
    /// same cell opens the link.
    link_press: Option<(PaneId, u32, u32)>,
    /// A pane picked up to move it somewhere else.
    pub(super) pane_drag: Option<PaneDrag>,
    /// The pane whose corner the pointer is in: its handle shows.
    pub(super) corner: Option<PaneId>,
    /// Tells double clicks on title bars (which rename their panes).
    pub(super) bar_clicks: RowClicks,
}

impl Pointer {
    /// Where the pointer is, physical pixels; `None` outside the window.
    pub(super) fn position(&self) -> Option<Point> {
        self.pos
    }

    /// No button is held any more, and nothing they started goes on: a
    /// menu took the mouse and kept the releases.
    fn release_all(&mut self) {
        self.held = Buttons::default();
        self.capture = None;
        self.last_motion = None;
        self.link_press = None;
        // A selection being dragged ends where it is.
        self.selecting = None;
        self.autoscroll = None;
    }
}

impl TermWindow {
    pub(super) fn cell_size(&self) -> Size {
        let m = self.fonts.metrics();
        Size::new(m.cell_width, m.cell_height)
    }

    pub(super) fn mouse_mods(&self) -> Modifiers {
        keyboard::convert_modifiers(self.modifiers.state())
    }

    /// A native menu (macOS) opened: it tracks the mouse until it closes
    /// and keeps the releases, the one of the right click that opened it
    /// too, which would otherwise stay held for good (moves reported as
    /// right-button drags, no hover or focus following the mouse). A
    /// release that still arrives finds nothing held.
    pub(super) fn native_menu_took_mouse(&mut self) {
        self.pointer.release_all();
    }

    /// Track `button` as held (`pressed`) or released when a press or
    /// release goes to an overlay instead of the panes.
    pub(super) fn release_held(&mut self, button: MouseButton, pressed: bool) {
        self.pointer.held.set(button, pressed);
        if self.pointer.held.is_empty() {
            self.pointer.capture = None;
        }
    }

    /// The pointer moved.
    pub(super) fn cursor_moved(&mut self, position: PhysicalPosition<f64>, shared: &Shared) {
        let point = Point::new(position.x.floor() as i32, position.y.floor() as i32);
        self.pointer.pos = Some(point);
        if self.pointer.hidden {
            self.pointer.hidden = false;
            self.window.set_cursor_visible(true);
        }
        if self.drag_pane(point, shared) {
            return;
        }
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        if let Some(drag) = self.pointer.drag {
            if self.mux.active_tab_mut().drag(&drag, point, &params) {
                self.relayout();
            }
            return;
        }
        if self.menu_pointer(point.x as f32, point.y as f32) {
            // A menu is open: nothing below hovers or gets motion.
            self.clear_hover();
            self.set_pointer_icon(CursorIcon::Default);
            return;
        }
        if self.palette_pointer(point.x as f32, point.y as f32)
            || self.sessions_pointer(point.x as f32, point.y as f32)
            || self.find_all_pointer(point.x as f32, point.y as f32)
        {
            // Over the palette, the session picker or find in all panes:
            // nothing below hovers.
            self.clear_hover();
            self.set_pointer_icon(CursorIcon::Default);
            return;
        }
        let layout = self.mux.active_tab().layout(&params);
        let cell = self.cell_size();
        let hit = hit_test(&layout, point, cell);
        self.set_icon_and_hover(hit, shared);
        let idle = self.pointer.held.is_empty();
        self.hover_corner(&layout, params.area, point, idle, shared);
        if let Hit::Pane(pane, _) = hit
            && config.panes.focus_follows_mouse
            && self.pointer.held.is_empty()
            && pane != self.mux.focused_pane()
        {
            let _ = self.mux.focus_pane(pane);
        }
        let target = match (self.pointer.capture, hit) {
            (Some((pane, _)), _) | (None, Hit::Pane(pane, _)) => pane,
            _ => return,
        };
        if let Some(pos) = cell_in(&layout, target, point, cell) {
            self.report_motion(target, pos);
        }
        if self.pointer.selecting.is_some() {
            self.selection_drag(&layout, point);
        }
    }

    /// The pointer left the window.
    pub(super) fn cursor_left(&mut self) {
        self.pointer.pos = None;
        self.pointer.last_motion = None;
        if self.pointer.corner.take().is_some() {
            self.window.request_redraw();
        }
        self.clear_hover();
        self.palette_pointer_left();
        self.sessions_pointer_left();
        self.find_all_pointer_left();
        if self.title_row.hover.take().is_some() {
            self.window.request_redraw();
        }
    }

    /// Report motion over `pane` at `pos` if its program asked for motion
    /// and the cell (or pixel) changed.
    fn report_motion(&mut self, pane: PaneId, pos: CellPos) {
        let Some(modes) = self.panes.get(&pane).map(|p| p.mouse_modes) else {
            return;
        };
        let mods = self.mouse_mods();
        let reporting = match self.pointer.capture {
            Some((captured, reported)) if captured == pane => reported,
            _ => reports(&modes, mods.contains(Modifiers::SHIFT)),
        };
        if !reporting {
            return;
        }
        let key = match modes.encoding {
            meltty_input::MouseEncoding::SgrPixels => (pane, pos.x, pos.y),
            _ => (pane, pos.col, pos.row),
        };
        if self.pointer.last_motion == Some(key) {
            return;
        }
        self.pointer.last_motion = Some(key);
        let event = mouse_event(self.pointer.held.lowest(), MouseAction::Motion, mods, pos);
        self.send_mouse(pane, &event, &modes);
    }

    /// A mouse button was pressed or released.
    pub(super) fn mouse_input(
        &mut self,
        state: ElementState,
        button: winit::event::MouseButton,
        shared: &mut Shared,
    ) {
        let (Some(button), Some(point)) = (mouse::button(button), self.pointer.pos) else {
            return;
        };
        let pressed = state == ElementState::Pressed;
        self.pointer.held.set(button, pressed);
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        let cell = self.cell_size();
        if !pressed {
            if button == MouseButton::Left
                && let Some((pane, col, row)) = self.pointer.link_press.take()
            {
                let layout = self.mux.active_tab().layout(&params);
                if let Hit::Pane(over, pos) = hit_test(&layout, point, cell)
                    && (over, pos.col, pos.row) == (pane, col, row)
                    && self.link_hovered(pane, pos)
                {
                    self.open_hovered_link(shared);
                }
            }
            if button == MouseButton::Left && self.pointer.selecting.is_some() {
                self.selection_release(shared);
            }
            if button == MouseButton::Left && self.pointer.drag.take().is_some() {
                let layout = self.mux.active_tab().layout(&params);
                self.set_pointer_icon(self.icon_for(hit_test(&layout, point, cell)));
                return;
            }
            if let Some((pane, true)) = self.pointer.capture {
                let layout = self.mux.active_tab().layout(&params);
                if let (Some(pos), Some(modes)) = (
                    cell_in(&layout, pane, point, cell),
                    self.panes.get(&pane).map(|p| p.mouse_modes),
                ) {
                    let event =
                        mouse_event(Some(button), MouseAction::Release, self.mouse_mods(), pos);
                    self.send_mouse(pane, &event, &modes);
                }
            }
            if self.pointer.held.is_empty() {
                self.pointer.capture = None;
            }
            return;
        }
        if is_menu_click(
            self.mouse_mods(),
            button,
            platform::CONTROL_CLICK_OPENS_MENU,
        ) && let Some(pane) = self.title_bar_at(point, shared)
        {
            // The pane's menu, about the pane, with the focus on it.
            if pane != self.mux.focused_pane() && self.mux.focus_pane(pane).is_ok() {
                self.relayout();
            }
            self.open_pane_menu(pane, (point.x as f32, point.y as f32), shared);
            return;
        }
        let bar = (button == MouseButton::Left)
            .then(|| self.title_bar_at(point, shared))
            .flatten();
        if button == MouseButton::Left
            && let Some(pane) = bar.or_else(|| self.handle_at(point, shared))
        {
            let _ = self.mux.focus_pane(pane);
            let interval = platform::double_click_interval();
            if bar.is_some()
                && self
                    .pointer
                    .bar_clicks
                    .press(Instant::now(), point, interval)
            {
                self.rename_pane();
                return;
            }
            // A title bar with nowhere to go still only focuses.
            if self.begin_pane_drag(pane, point) || bar.is_some() {
                return;
            }
        }
        if button == MouseButton::Left
            && let Some(drag) = self
                .mux
                .active_tab()
                .begin_drag(point, DIVIDER_GRAB, &params)
        {
            self.pointer.drag = Some(drag);
            self.set_pointer_icon(mouse::drag_icon(drag.axis));
            return;
        }
        let layout = self.mux.active_tab().layout(&params);
        let Hit::Pane(pane, pos) = hit_test(&layout, point, cell) else {
            return;
        };
        if pane != self.mux.focused_pane() {
            let _ = self.mux.focus_pane(pane);
        }
        let mods = self.mouse_mods();
        if button == MouseButton::Left
            && self.moves_panes(mods, shared)
            && self.begin_pane_drag(pane, point)
        {
            return;
        }
        let Some(modes) = self.panes.get(&pane).map(|p| p.mouse_modes) else {
            return;
        };
        let mut report = reports(&modes, mods.contains(Modifiers::SHIFT));
        if opens_context_menu(&modes, mods, button, platform::CONTROL_CLICK_OPENS_MENU) {
            // Not the program's: the context menu, the selection kept.
            let at = (point.x as f32, point.y as f32);
            self.open_context_menu(pane, pos, at, shared);
            return;
        }
        if button == MouseButton::Left {
            // A click on a link is meltty's, not the program's.
            let hit = Hit::Pane(pane, pos);
            if self.update_hover(hit, shared) && self.link_hovered(pane, pos) {
                self.pointer.link_press = Some((pane, pos.col, pos.row));
                report = false;
            }
        }
        if self.pointer.capture.is_none() {
            self.pointer.capture = Some((pane, report));
            self.pointer.last_motion = None;
        }
        if report {
            let event = mouse_event(Some(button), MouseAction::Press, mods, pos);
            self.send_mouse(pane, &event, &modes);
        } else if button == MouseButton::Middle {
            // The clicked pane has the focus now.
            self.paste(shared, Selection::Primary);
        } else if button == MouseButton::Left {
            self.selection_press(pane, pos);
        }
    }

    /// The wheel turned or the trackpad scrolled.
    pub(super) fn mouse_wheel(
        &mut self,
        delta: MouseScrollDelta,
        phase: TouchPhase,
        shared: &Shared,
    ) {
        let config = &shared.settings.config;
        if let (Some(point), Some(row)) = (self.pointer.pos, self.row_layout(config))
            && row.rect.contains(point)
        {
            // The title row scrolls nothing.
            return;
        }
        let cell = self.cell_size();
        // The pane under the pointer, else the focused one.
        let hit = self.pointer.pos.map_or(Hit::Nothing, |point| {
            let layout = self.mux.active_tab().layout(&self.layout_params(config));
            hit_test(&layout, point, cell)
        });
        let (pane, pos) = mouse::wheel_pane(hit, self.mux.focused_pane());
        if phase == TouchPhase::Started {
            self.pointer.wheel.reset();
        }
        let multiplier = f64::from(config.mouse.scroll_multiplier);
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => self
                .pointer
                .wheel
                .add_lines(f64::from(x) * multiplier, f64::from(y) * multiplier),
            MouseScrollDelta::PixelDelta(p) => {
                self.pointer
                    .wheel
                    .add_pixels(p.x * multiplier, p.y * multiplier, cell)
            }
        };
        if dx == 0 && dy == 0 {
            return;
        }
        if self.menu_has_keyboard() {
            // A menu is open: it scrolls, nothing below does.
            if let Some(point) = self.pointer.pos {
                self.menu_wheel(dy, point.x as f32, point.y as f32);
            }
            return;
        }
        if let Some(point) = self.pointer.pos
            && (self.palette_wheel(dy, point.x as f32, point.y as f32)
                || self.sessions_wheel(dy, point.x as f32, point.y as f32)
                || self.find_all_wheel(dy, point.x as f32, point.y as f32))
        {
            return;
        }
        let Some((modes, alt_screen)) =
            self.panes.get(&pane).map(|p| (p.mouse_modes, p.alt_screen))
        else {
            return;
        };
        let mods = self.mouse_mods();
        let shift = mods.contains(Modifiers::SHIFT);
        match wheel_target(&modes, alt_screen, shift) {
            WheelTarget::Report => {
                // Off the panes: no cell to report the wheel at.
                let Some(pos) = pos else {
                    return;
                };
                let steps = [
                    (dy, MouseButton::WheelUp, MouseButton::WheelDown),
                    (dx, MouseButton::WheelLeft, MouseButton::WheelRight),
                ];
                for (lines, positive, negative) in steps {
                    let button = if lines > 0 { positive } else { negative };
                    let event = mouse_event(Some(button), MouseAction::Press, mods, pos);
                    for _ in 0..lines.unsigned_abs().min(MAX_WHEEL_REPORTS) {
                        self.send_mouse(pane, &event, &modes);
                    }
                }
            }
            WheelTarget::AlternateScroll => {
                let lines = mouse::vertical_lines(dx, dy, shift);
                let Some(p) = self.panes.get(&pane).filter(|_| lines != 0) else {
                    return;
                };
                let button = if lines > 0 {
                    MouseButton::WheelUp
                } else {
                    MouseButton::WheelDown
                };
                let keyboard = p.term().lock().keyboard_modes();
                self.input.clear();
                if encode_alternate_scroll(button, lines.unsigned_abs(), &keyboard, &mut self.input)
                {
                    p.write(self.input.as_slice());
                }
            }
            WheelTarget::Scrollback => {
                let lines = mouse::vertical_lines(dx, dy, shift);
                if let Some(p) = self.panes.get(&pane)
                    && p.term()
                        .lock()
                        .scroll_display(Scroll::Delta(lines as isize))
                {
                    self.window.request_redraw();
                }
            }
        }
    }

    /// The pointer shape for `hit`: the shape the pane's program asked
    /// for, else whether it takes the mouse decides between a text cursor
    /// and an arrow. Shift (the reporting bypass) ignores both.
    fn icon_for(&self, hit: Hit) -> CursorIcon {
        let shift = self.mouse_mods().contains(Modifiers::SHIFT);
        let (reporting, requested) = match hit {
            Hit::Pane(pane, _) => self.panes.get(&pane).map_or((false, None), |p| {
                let requested = p.pointer_shape.filter(|_| !shift);
                (reports(&p.mouse_modes, shift), requested)
            }),
            _ => (false, None),
        };
        mouse::pointer_icon(hit, reporting, requested)
    }

    /// The edge or corner under the pointer that resizes the window: only
    /// when the window manager gives an undecorated window no edges of its
    /// own (Linux), and the window is neither maximized nor fullscreen.
    fn resize_edge(&self) -> Option<ResizeDirection> {
        if !crate::platform::UNDECORATED_EDGE_RESIZE
            || self.window.is_decorated()
            || self.fullscreen
        {
            return None;
        }
        let point = self.pointer.pos?;
        // The surface's size: X11 would ask the server for the window's.
        let (width, height) = self.surface.size();
        let border = (RESIZE_BORDER * self.window.scale_factor()).round() as i32;
        let edge = mouse::resize_edge(width, height, point, border)?;
        // Asked only at the edges: X11 asks the server on every call.
        (!self.window.is_maximized()).then_some(edge)
    }

    /// Set the pointer shape for `hit`: a resize arrow on the edges of an
    /// undecorated window, a hand over a link (looked for with the link
    /// modifier held and no button down), else
    /// [`icon_for`](Self::icon_for).
    fn set_icon_and_hover(&mut self, hit: Hit, shared: &Shared) {
        if self.pointer.held.is_empty()
            && let Some(edge) = self.resize_edge()
        {
            self.clear_hover();
            self.set_pointer_icon(mouse::resize_icon(edge));
            return;
        }
        let link = if self.pointer.held.is_empty() {
            self.update_hover(hit, shared)
        } else {
            self.pointer.hover.as_ref().is_some_and(|_| match hit {
                Hit::Pane(pane, pos) => self.link_hovered(pane, pos),
                _ => false,
            })
        };
        let icon = if link {
            CursorIcon::Pointer
        } else {
            self.icon_for(hit)
        };
        self.set_pointer_icon(icon);
    }

    pub(super) fn set_pointer_icon(&mut self, icon: CursorIcon) {
        if icon != self.pointer.icon {
            self.pointer.icon = icon;
            self.window.set_cursor(icon);
        }
    }

    /// Set the pointer shape again for what is under it now (a program
    /// changed its mouse modes, Shift was pressed).
    pub(super) fn refresh_pointer(&mut self, shared: &Shared) {
        let (Some(point), None, None) =
            (self.pointer.pos, self.pointer.drag, self.pointer.pane_drag)
        else {
            return;
        };
        let layout = self
            .mux
            .active_tab()
            .layout(&self.layout_params(&shared.settings.config));
        let hit = hit_test(&layout, point, self.cell_size());
        self.set_icon_and_hover(hit, shared);
    }

    /// Hide the pointer while typing (`mouse.hide_while_typing`); it comes
    /// back when it moves.
    pub(super) fn hide_pointer_while_typing(&mut self, shared: &Shared) {
        if shared.settings.config.mouse.hide_while_typing
            && !self.pointer.hidden
            && self.pointer.pos.is_some()
        {
            self.pointer.hidden = true;
            self.window.set_cursor_visible(false);
        }
    }

    /// Simulated mouse input from `MELTTY_DEBUG_ACTIONS`.
    pub fn simulate_mouse(&mut self, step: MouseStep, shared: &mut Shared) -> Option<Request> {
        let mut request = None;
        match step {
            MouseStep::Move(x, y) => self.pointer_moved(PhysicalPosition::new(x, y), shared),
            MouseStep::Press(button) => {
                request = self.mouse_button(ElementState::Pressed, button, shared);
            }
            MouseStep::Release(button) => {
                request = self.mouse_button(ElementState::Released, button, shared);
            }
            MouseStep::Wheel(lines) => {
                let delta = MouseScrollDelta::LineDelta(0.0, lines);
                self.mouse_wheel(delta, TouchPhase::Moved, shared);
            }
            MouseStep::Pixels(px) => {
                let delta = MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, px));
                self.mouse_wheel(delta, TouchPhase::Moved, shared);
            }
        }
        self.sync_focus();
        request
    }

    /// Simulated modifier keys from `MELTTY_DEBUG_ACTIONS` (`mods=`), held
    /// until the next `mods=` step.
    pub fn simulate_modifiers(&mut self, mods: Modifiers, shared: &Shared) {
        let mut state = ModifiersState::empty();
        state.set(ModifiersState::SHIFT, mods.contains(Modifiers::SHIFT));
        state.set(ModifiersState::CONTROL, mods.contains(Modifiers::CTRL));
        state.set(ModifiersState::ALT, mods.contains(Modifiers::ALT));
        state.set(ModifiersState::SUPER, mods.contains(Modifiers::SUPER));
        self.modifiers = state.into();
        self.refresh_pointer(shared);
    }

    /// The pointer moved: panes, dividers, then a tab being dragged and
    /// the buttons of a unified title row.
    pub(super) fn pointer_moved(&mut self, position: PhysicalPosition<f64>, shared: &Shared) {
        self.cursor_moved(position, shared);
        self.drag_tab(shared);
        self.hover_title_row(&shared.settings.config);
    }

    /// A mouse button: a pane being moved first, the edges of an
    /// undecorated window, then a unified title row, the tab bar, then
    /// the panes.
    pub(super) fn mouse_button(
        &mut self,
        state: ElementState,
        button: winit::event::MouseButton,
        shared: &mut Shared,
    ) -> Option<Request> {
        if state == ElementState::Released
            && button == winit::event::MouseButton::Left
            && let Some(request) = self.end_pane_drag()
        {
            // Released where the pointer may not be in the window.
            self.pointer.held.set(MouseButton::Left, false);
            self.refresh_pointer(shared);
            return request;
        }
        if state == ElementState::Pressed
            && button == winit::event::MouseButton::Left
            && self.pointer.held.is_empty()
            && let Some(edge) = self.resize_edge()
        {
            // The window manager takes the pointer until the button is
            // released; the press is not tracked as held.
            if let Err(e) = self.window.drag_resize_window(edge) {
                log::debug!("window: cannot resize from the edge: {e}");
            }
            return None;
        }
        if let Some(point) = self.pointer.pos
            && let Some(request) = self.menu_button(
                state == ElementState::Pressed,
                button,
                (point.x as f32, point.y as f32),
                shared,
            )
        {
            return request;
        }
        if let Some(point) = self.pointer.pos
            && let Some(request) = self.palette_button(
                button == winit::event::MouseButton::Left,
                state == ElementState::Pressed,
                (point.x as f32, point.y as f32),
                shared,
            )
        {
            return request;
        }
        if let Some(point) = self.pointer.pos
            && let Some(request) = self.find_all_button(
                button == winit::event::MouseButton::Left,
                state == ElementState::Pressed,
                (point.x as f32, point.y as f32),
            )
        {
            return request;
        }
        if let Some(point) = self.pointer.pos
            && let Some(request) = self.sessions_button(
                button == winit::event::MouseButton::Left,
                state == ElementState::Pressed,
                (point.x as f32, point.y as f32),
            )
        {
            return request;
        }
        if let Some(point) = self.pointer.pos
            && self.history_button(
                button == winit::event::MouseButton::Left,
                state == ElementState::Pressed,
                (point.x as f32, point.y as f32),
                shared,
            )
        {
            return None;
        }
        if let BarInput::Handled(request) = self.title_row_button(state, button, shared) {
            return request;
        }
        if let BarInput::Handled(request) = self.tab_bar_button(state, button, shared) {
            return request;
        }
        self.mouse_input(state, button, shared);
        None
    }

    /// Encode `event` for `pane`'s program and send it there (mouse
    /// reports never broadcast).
    fn send_mouse(&mut self, pane: PaneId, event: &MouseEvent, modes: &MouseModes) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        self.input.clear();
        if encode_mouse(event, modes, &mut self.input) {
            p.write(self.input.as_slice());
        }
    }
}

fn mouse_event(
    button: Option<MouseButton>,
    action: MouseAction,
    mods: Modifiers,
    pos: CellPos,
) -> MouseEvent {
    MouseEvent {
        button,
        action,
        mods,
        col: pos.col,
        row: pos.row,
        x: pos.x,
        y: pos.y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_that_took_the_mouse_leaves_no_button_held() {
        let pane = PaneId::next();
        let mut pointer = Pointer::default();
        // A right click that opened a native menu, and a button the
        // program got.
        pointer.held.set(MouseButton::Right, true);
        pointer.held.set(MouseButton::Left, true);
        pointer.capture = Some((pane, true));
        pointer.last_motion = Some((pane, 3, 4));
        pointer.link_press = Some((pane, 3, 4));
        pointer.release_all();
        assert!(pointer.held.is_empty());
        assert_eq!(pointer.held.lowest(), None, "moves are no drags");
        assert_eq!(pointer.capture, None);
        assert_eq!(pointer.last_motion, None);
        assert_eq!(pointer.link_press, None);
        assert!(pointer.selecting.is_none() && pointer.autoscroll.is_none());
        // The release AppKit may still deliver changes nothing.
        pointer.held.set(MouseButton::Right, false);
        assert!(pointer.held.is_empty());
    }
}
