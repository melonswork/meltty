//! Pane title bars (`panes.handles = "title_bars"`): what each one says
//! and in which colours, and the mouse on them: a press focuses the pane
//! and picks it up to drag it (`pane_drag.rs`).
//!
//! The mux lays them out (only in tabs with several panes, not while a
//! pane is zoomed); see [`crate::pane_title`].

use meltty_mux::{Layout, Point, Rect};
use meltty_term::Rgb;

use super::TermWindow;
use crate::app::Shared;
use crate::layout;
use crate::paint::tab_bar::TitleBarPaint;
use crate::pane::PaneId;
use crate::pane_title::{TitleColors, TitleState};

/// What a pane's title bar shows, worked out before a frame is built.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct BarText {
    /// What is painted: the bar out over the window padding it touches.
    rect: Rect,
    /// The bar as laid out.
    bar: Rect,
    /// The title.
    title: String,
    /// Whose colours it has.
    state: TitleState,
    /// The bell rang in the pane since it last had the focus.
    bell: bool,
}

/// The title bars `texts` in `colors`, the bell marks in `bell`.
pub(super) fn paints<'a>(
    texts: &'a [BarText],
    colors: &TitleColors,
    bell: Rgb,
) -> Vec<TitleBarPaint<'a>> {
    texts
        .iter()
        .map(|text| {
            let (background, foreground) = colors.of(text.state);
            TitleBarPaint {
                rect: layout::rect(text.rect),
                bar: layout::rect(text.bar),
                title: &text.title,
                background,
                foreground,
                bell: text.bell.then_some(bell),
            }
        })
        .collect()
}

impl TermWindow {
    /// The title bars of the panes in `layout` (the active tab's, its
    /// panes' area `area` in `bounds`).
    pub(super) fn title_bar_texts(
        &self,
        layout: &Layout<PaneId>,
        area: Rect,
        bounds: Rect,
    ) -> Vec<BarText> {
        let tab = self.mux.active_tab();
        layout
            .panes
            .iter()
            .filter_map(|place| {
                let bar = place.title_bar?;
                let pane = self.panes.get(&place.pane)?;
                let focused = place.pane == tab.focused();
                Some(BarText {
                    rect: layout::tile_rect(bar, area, bounds),
                    bar,
                    title: self.pane_bar_title(pane).into_owned(),
                    state: TitleState::of(focused, tab.is_broadcasting()),
                    bell: pane.chrome.title_bell && !focused,
                })
            })
            .collect()
    }

    /// The pane whose title bar is at `point`.
    pub(super) fn title_bar_at(&self, point: Point, shared: &Shared) -> Option<PaneId> {
        let config = &shared.settings.config;
        let params = self.layout_params(config);
        if params.title_bar == 0 {
            return None;
        }
        let bounds = self.chrome_layout(config).bounds;
        let layout = self.mux.active_tab().layout(&params);
        layout
            .panes
            .iter()
            .find(|place| {
                place
                    .title_bar
                    .is_some_and(|bar| layout::tile_rect(bar, params.area, bounds).contains(point))
            })
            .map(|place| place.pane)
    }
}
