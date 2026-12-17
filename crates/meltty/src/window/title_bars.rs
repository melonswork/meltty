//! Pane title bars (`panes.handles = "title_bars"`): what each one says
//! and in which colours, and the mouse on them: a press focuses the pane
//! and picks it up to drag it (`pane_drag.rs`).
//!
//! The mux lays them out (only in tabs with several panes, not while a
//! pane is zoomed); see [`crate::pane_title`].

use std::borrow::Cow;

use meltty_mux::{Layout, Point, Rect, Tab};
use meltty_term::Rgb;

use super::TermWindow;
use crate::app::Shared;
use crate::layout;
use crate::paint::tab_bar::TitleBarPaint;
use crate::pane::PaneId;
use crate::pane_title::{TitleColors, TitleState};
use crate::tabs::PaneChrome;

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
    /// The pane's own colour.
    color: Option<Rgb>,
    /// The bell rang in the pane since it last had the focus.
    bell: bool,
    /// It is watched and printed since it was last looked at.
    alert: bool,
    /// It is watched (`watch_activity`, `watch_silence`).
    watched: bool,
}

/// The title bars `texts` in `colors` (or the colours of their panes),
/// the bell marks in `bell`, the marks of watched panes that printed in
/// `alert`.
pub(super) fn paints<'a>(
    texts: &'a [BarText],
    colors: &TitleColors,
    bell: Rgb,
    alert: Rgb,
) -> Vec<TitleBarPaint<'a>> {
    texts
        .iter()
        .map(|text| {
            let (background, foreground) = colors.tinted(text.state, text.color);
            TitleBarPaint {
                rect: layout::rect(text.rect),
                bar: layout::rect(text.bar),
                title: &text.title,
                background,
                foreground,
                bell: (text.bell.then_some(bell)).or(text.alert.then_some(alert)),
                watched: text.watched,
            }
        })
        .collect()
}

/// The title bars of the panes in `layout`, the layout of `tab` with the
/// panes' area `area` in `bounds`. `pane` says what a pane shows: its
/// title and its chrome (the colour its program or `pane_color` gave it,
/// the bell, what is watched in it). `receiving`: the window broadcasts
/// to every pane of every tab.
pub(super) fn bar_texts<'a>(
    layout: &Layout<PaneId>,
    tab: &Tab<PaneId>,
    receiving: bool,
    area: Rect,
    bounds: Rect,
    pane: impl Fn(PaneId) -> Option<(Cow<'a, str>, &'a PaneChrome)>,
) -> Vec<BarText> {
    layout
        .panes
        .iter()
        .filter_map(|place| {
            let bar = place.title_bar?;
            let (title, chrome) = pane(place.pane)?;
            let focused = place.pane == tab.focused();
            Some(BarText {
                rect: layout::tile_rect(bar, area, bounds),
                bar,
                title: title.into_owned(),
                state: TitleState::of(focused, receiving || tab.is_broadcasting()),
                color: chrome.tab_color,
                bell: chrome.title_bell && !focused,
                alert: chrome.watch.noticed(),
                watched: chrome.watch.is_watched(),
            })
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
        bar_texts(
            layout,
            self.mux.active_tab(),
            self.mux.is_broadcasting_all(),
            area,
            bounds,
            |id| {
                let pane = self.panes.get(&id)?;
                Some((self.pane_bar_title(pane), &pane.chrome))
            },
        )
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use meltty_config::Config;
    use meltty_mux::{Direction, LayoutParams};
    use meltty_term::{TermSize, Terminal};

    use super::*;
    use crate::config;

    /// The bars of `tab`'s two panes, left and right, in a 400×300 area,
    /// each pane with its chrome from `chromes`.
    fn bars(
        tab: &Tab<PaneId>,
        chromes: &HashMap<PaneId, PaneChrome>,
        colors: &TitleColors,
    ) -> [(Rgb, Rgb); 2] {
        let area = Rect::new(0, 0, 400, 300);
        let params = LayoutParams {
            title_bar: 24,
            ..LayoutParams::new(area)
        };
        let layout = tab.layout(&params);
        let texts = bar_texts(&layout, tab, false, area, area, |id| {
            Some((Cow::Borrowed("sh"), chromes.get(&id)?))
        });
        let paints = paints(&texts, colors, Rgb::new(1, 2, 3), Rgb::new(4, 5, 6));
        let at = |x: f32| {
            let bar = paints.iter().find(|b| b.bar.x == x).expect("a bar");
            (bar.background, bar.foreground)
        };
        [at(0.0), at(200.0)]
    }

    #[test]
    fn osc_6_colours_the_bar_of_the_pane_that_sent_it() {
        let config = Config::default();
        let colors = TitleColors::new(&config);
        let (left, right) = (PaneId::next(), PaneId::next());
        let mut tab = Tab::new(left);
        tab.split(left, Direction::Right, right).unwrap();
        tab.focus(left).unwrap();
        let mut chromes: HashMap<PaneId, PaneChrome> = [left, right]
            .into_iter()
            .map(|pane| (pane, PaneChrome::default()))
            .collect();
        // The right pane's program asks for blue, as the window takes it.
        let mut term = Terminal::new(TermSize::new(20, 5), config::term_config(&config));
        term.advance(b"\x1b]6;1;bg;blue;brightness;255\x07");
        let blue = Rgb::new(0, 0, 255);
        let mut took = false;
        for event in term.drain_events() {
            took |= chromes.get_mut(&right).unwrap().take_color(&event);
        }
        assert!(took);
        assert_eq!(chromes[&right].tab_color, Some(blue));
        assert_eq!(chromes[&left].tab_color, None);

        let [l, r] = bars(&tab, &chromes, &colors);
        assert_eq!(l, colors.of(TitleState::Active), "the focused pane's own");
        assert_eq!(r, colors.tinted(TitleState::Inactive, Some(blue)));
        assert_ne!(r, colors.of(TitleState::Inactive), "faded blue, not grey");
        // With the focus it has its colour in full, the other one is grey.
        tab.focus(right).unwrap();
        let [l, r] = bars(&tab, &chromes, &colors);
        assert_eq!(l, colors.of(TitleState::Inactive));
        assert_eq!(r.0, blue);

        // OSC 6 default takes it away again.
        term.advance(b"\x1b]6;1;bg;*;default\x07");
        for event in term.drain_events() {
            chromes.get_mut(&right).unwrap().take_color(&event);
        }
        let [_, r] = bars(&tab, &chromes, &colors);
        assert_eq!(r, colors.of(TitleState::Active));
    }

    #[test]
    fn watched_panes_have_a_ring_and_a_dot_after_output_out_of_sight() {
        let config = Config::default();
        let colors = TitleColors::new(&config);
        let (left, right) = (PaneId::next(), PaneId::next());
        let mut tab = Tab::new(left);
        tab.split(left, Direction::Right, right).unwrap();
        tab.focus(left).unwrap();
        let mut chromes: HashMap<PaneId, PaneChrome> = [left, right]
            .into_iter()
            .map(|pane| (pane, PaneChrome::default()))
            .collect();
        let (bell, alert) = (Rgb::new(1, 2, 3), Rgb::new(4, 5, 6));
        let marks = |chromes: &HashMap<PaneId, PaneChrome>| {
            let area = Rect::new(0, 0, 400, 300);
            let params = LayoutParams {
                title_bar: 24,
                ..LayoutParams::new(area)
            };
            let layout = tab.layout(&params);
            let texts = bar_texts(&layout, &tab, false, area, area, |id| {
                Some((Cow::Borrowed("sh"), chromes.get(&id)?))
            });
            let paints = paints(&texts, &colors, bell, alert);
            let right = paints.iter().find(|b| b.bar.x == 200.0).expect("a bar");
            (right.watched, right.bell)
        };
        assert_eq!(marks(&chromes), (false, None));
        let watch = &mut chromes.get_mut(&right).unwrap().watch;
        watch.set_activity(true);
        assert_eq!(marks(&chromes), (true, None), "a ring while watched");
        let watch = &mut chromes.get_mut(&right).unwrap().watch;
        let quiet = std::time::Duration::from_secs(30);
        assert!(
            watch
                .output(std::time::Instant::now(), 1, false, quiet)
                .is_some()
        );
        assert_eq!(marks(&chromes), (true, Some(alert)), "and a dot");
        // The bell's dot comes first.
        chromes.get_mut(&right).unwrap().title_bell = true;
        assert_eq!(marks(&chromes), (true, Some(bell)));
        chromes.get_mut(&right).unwrap().watch.looked_at();
        chromes.get_mut(&right).unwrap().title_bell = false;
        assert_eq!(marks(&chromes), (true, None));
    }
}
