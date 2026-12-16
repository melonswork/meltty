//! A window's unified title row (`window.decorations = "unified"`): the
//! title bar and the tab bar in one row at the top.
//!
//! The row's tabs are the tab bar's (`tab_bar.rs` handles clicks, middle
//! clicks and drags on them). Here: the system's window buttons kept in
//! place (see [`platform::TitleButtons`]), "+", the menu button (where
//! meltty draws its menus: Linux) and the window buttons meltty draws,
//! which act when released over the button they were pressed on, and the
//! empty space, which moves the window or, double clicked, zooms it as
//! the system says; a right click there opens the menus too.
//!
//! The geometry is pure, in [`crate::tabs::row`]; drawing is
//! `paint/tab_bar.rs`.

use std::time::Instant;

use meltty_config::{Action, Config};
use winit::event::{ElementState, MouseButton};
use winit::window::Window;

use super::TermWindow;
use super::tab_bar::BarInput;
use crate::app::Shared;
use crate::layout::{self, TitleBar};
use crate::menu::drawn::Anchor;
use crate::platform::{self, TitleButtons};
use crate::tabs::row::{self, RowButton, RowClicks, RowHit, RowLayout, RowSpec};

/// What the window keeps for its title row.
#[derive(Debug)]
pub(super) struct TitleRow {
    /// The system's window buttons, for unified rows where the system
    /// draws them.
    buttons: Option<TitleButtons>,
    /// Logical points the system's window buttons take at the left of the
    /// row, with the gap after them, as last placed.
    left: f32,
    /// The height the row's text needs (physical pixels) and the
    /// fullscreen state the title bar was last fitted for.
    placed: Option<(u32, bool)>,
    /// Tells double clicks on the empty space from single ones.
    clicks: RowClicks,
    /// The button the left button went down on.
    pressed: Option<RowButton>,
    /// The button under the pointer.
    pub(super) hover: Option<RowButton>,
}

impl TitleRow {
    /// The title row of `window` with `title_bar`.
    pub(super) fn new(window: &Window, title_bar: TitleBar) -> TitleRow {
        let system_buttons =
            matches!(title_bar, TitleBar::Unified(_)) && !platform::DRAWS_WINDOW_BUTTONS;
        TitleRow {
            buttons: system_buttons.then(|| TitleButtons::new(window)),
            left: 0.0,
            placed: None,
            clicks: RowClicks::default(),
            pressed: None,
            hover: None,
        }
    }

    /// The button pressed and still held, if the pointer is on it.
    pub(super) fn pressed(&self) -> Option<RowButton> {
        self.pressed.filter(|&b| self.hover == Some(b))
    }
}

impl TermWindow {
    /// Where everything in the unified title row is, while there is one.
    pub(super) fn row_layout(&self, config: &Config) -> Option<RowLayout> {
        let rect = self.chrome_layout(config).row?;
        let scale = self.fonts.system().scale_factor();
        let left = if self.fullscreen {
            0
        } else {
            layout::px(self.title_row.left, scale)
        };
        let tabs = layout::tabs_in_row(config, self.mux.len())
            .then(|| (self.mux.len(), self.mux.active()));
        Some(RowLayout::new(
            rect,
            RowSpec {
                left,
                window_buttons: platform::DRAWS_WINDOW_BUTTONS && !self.fullscreen,
                menu_button: config.window.menu_button && !platform::native_menus(),
                tabs,
                cell_width: self.fonts.metrics().cell_width,
            },
        ))
    }

    /// Fit the title bar to the row (see [`row::height`]) and note how
    /// much room the system's window buttons take in it, before a frame
    /// whose text needs another height (the window opened, the font or the scale changed, a
    /// reload) or when the window entered or left fullscreen. Returns
    /// whether the title bar's height changed (the panes move).
    pub(super) fn place_title_buttons(&mut self) -> bool {
        let TitleBar::Unified(titlebar) = self.title_bar else {
            return false;
        };
        let needed = row::text_height(self.fonts.metrics().cell_height);
        let placed = Some((needed, self.fullscreen));
        if self.title_row.buttons.is_none() || self.title_row.placed == placed {
            return false;
        }
        self.title_row.placed = placed;
        let scale = self.fonts.system().scale_factor();
        let Some(buttons) = self.title_row.buttons.as_mut() else {
            return false;
        };
        let Some(extent) = buttons.place(needed as f32 / scale, self.fullscreen) else {
            return false;
        };
        let left = extent.gap();
        log::debug!(
            "title row: title bar {} pt high, window buttons {:.0}–{:.0} pt, tabs from {left:.0} pt",
            extent.height,
            extent.left,
            extent.right
        );
        self.title_row.left = left;
        self.window.request_redraw();
        if extent.height > 0.0 && extent.height != titlebar {
            self.title_bar = TitleBar::Unified(extent.height);
            self.relayout();
            return true;
        }
        false
    }

    /// `window.decorations` changed from `old`'s to `config`'s: switch
    /// what the system decorates, and the title bar as far as the window
    /// can change it while open.
    pub(super) fn switch_title_bar(&mut self, old: &Config, config: &Config) {
        let decorated = platform::system_decorations(config.window.decorations);
        let redecorated = decorated != platform::system_decorations(old.window.decorations);
        if redecorated {
            self.window.set_decorations(decorated);
        }
        let target = platform::title_bar(config);
        let title_bar = platform::switched_title_bar(self.title_bar, target, redecorated);
        if std::mem::discriminant(&title_bar) != std::mem::discriminant(&target) {
            let name = format!("{:?}", config.window.decorations).to_lowercase();
            log::info!("window.decorations = \"{name}\": applies to new windows");
        }
        if title_bar != self.title_bar {
            self.title_bar = title_bar;
            // Dropping the old row's buttons puts them back.
            self.title_row = TitleRow::new(&self.window, title_bar);
            self.relayout();
        }
    }

    /// A mouse button on the title row: "+" and the buttons meltty draws
    /// act when released over the button they were pressed on, a left
    /// press on the empty space moves the window (a double click zooms
    /// it), tabs are left to the tab bar.
    pub(super) fn title_row_button(
        &mut self,
        state: ElementState,
        button: MouseButton,
        shared: &mut Shared,
    ) -> BarInput {
        if state == ElementState::Released {
            if button != MouseButton::Left {
                return BarInput::Elsewhere;
            }
            let Some(pressed) = self.title_row.pressed.take() else {
                return BarInput::Elsewhere;
            };
            self.window.request_redraw();
            let over = self.row_hit(&shared.settings.config) == Some(RowHit::Button(pressed));
            return BarInput::Handled(if over {
                self.row_button_clicked(pressed, shared)
            } else {
                None
            });
        }
        let Some(hit) = self.row_hit(&shared.settings.config) else {
            return BarInput::Elsewhere;
        };
        match (hit, button) {
            (RowHit::Tab(_), _) => BarInput::Elsewhere,
            (RowHit::Button(pressed), MouseButton::Left) => {
                self.title_row.pressed = Some(pressed);
                self.title_row.hover = Some(pressed);
                self.window.request_redraw();
                BarInput::Handled(None)
            }
            (RowHit::Empty, MouseButton::Right) if !platform::native_menus() => {
                if let Some(point) = self.pointer.position() {
                    let at = (point.x as f32, point.y as f32);
                    self.open_bar_menu(Anchor::Point(at.0, at.1), shared);
                }
                BarInput::Handled(None)
            }
            (RowHit::Empty, MouseButton::Left) => {
                let Some(point) = self.pointer.position() else {
                    return BarInput::Handled(None);
                };
                let interval = platform::double_click_interval();
                if self.title_row.clicks.press(Instant::now(), point, interval) {
                    platform::title_double_click(&self.window);
                } else if let Err(e) = self.window.drag_window() {
                    log::debug!("title row: cannot move the window: {e}");
                }
                BarInput::Handled(None)
            }
            _ => BarInput::Handled(None),
        }
    }

    /// What of the title row is under the pointer.
    fn row_hit(&self, config: &Config) -> Option<RowHit> {
        self.row_layout(config)?.hit(self.pointer.position()?)
    }

    /// A button of the row was clicked.
    fn row_button_clicked(
        &mut self,
        button: RowButton,
        shared: &mut Shared,
    ) -> Option<crate::actions::Request> {
        match button {
            RowButton::NewTab => return self.perform(&Action::NewTab, shared),
            RowButton::Menu => {
                let below = self
                    .row_layout(&shared.settings.config)
                    .and_then(|row| row.menu);
                if let Some(button) = below {
                    self.open_bar_menu(Anchor::Below(layout::rect(button)), shared);
                }
            }
            RowButton::Minimize => self.window.set_minimized(true),
            RowButton::Maximize => self.window.set_maximized(!self.window.is_maximized()),
            RowButton::Close => return Some(crate::actions::Request::CloseWindow),
        }
        None
    }

    /// The pointer moved or left: highlight the row button under it.
    pub(super) fn hover_title_row(&mut self, config: &Config) {
        let hover = match self.row_hit(config) {
            Some(RowHit::Button(button)) => Some(button),
            _ => None,
        };
        if hover != self.title_row.hover {
            self.title_row.hover = hover;
            self.window.request_redraw();
        }
    }
}
