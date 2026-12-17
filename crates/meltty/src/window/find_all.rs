//! Find in all panes in a window (`find_in_all_panes`): the
//! [`FindAll`] list in the command palette's box, over the whole window.
//!
//! The application gathers the panes of every window
//! ([`TermWindow::find_candidates`]) and opens it in one. It searches a
//! little every frame. The chosen match is scrolled to and highlighted
//! when its pane is in view (this window's current tab), and Escape
//! scrolls those panes back. Enter asks the application to go to the
//! match ([`Request::GoToMatch`]): to its window, tab and pane, where it
//! is selected and copied (`find.copy_on_find`,
//! [`TermWindow::go_to_match`]).
//!
//! While it is open it takes the keys, input method text and pastes, as
//! the palette does: keys it does not use go to the keybindings only
//! (closing it first), and text a binding would send is dropped.

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meltty_config::{Action, Platform};
use meltty_mux::LayoutParams;
use meltty_term::{Match, RegexSearch, Scroll, SelectionType, Terminal};

use super::TermWindow;
use super::overlays::OverlayKey;
use super::sessions::PanePlace;
use crate::actions::Request;
use crate::app::Shared;
use crate::command_palette::layout::PaletteLayout;
use crate::find::copy_found;
use crate::find_all::{self, Candidate, Choices, FindAll, FindAllKey, Found, Target};
use crate::input::keyboard::Keystroke;
use crate::paint::command_palette::{PaletteColors, PalettePaint};
use crate::paint::highlight::SearchMarks;
use crate::pane::PaneId;
use crate::sessions::{pane_label, tab_label};
use crate::settings::window::SystemClipboard;

/// Time spent searching per frame.
const SEARCH_BUDGET: Duration = Duration::from_millis(4);

/// Find in all panes, open in a window.
#[derive(Debug)]
pub(super) struct FindAllOverlay {
    state: FindAll,
    /// Where it was drawn last, for the mouse.
    layout: Option<PaletteLayout>,
    /// What a left press went down on: releasing it there acts.
    pressed: Option<Press>,
    /// Panes of this window scrolled to show a match, and where their
    /// view was (`None`: at the bottom).
    moved: Vec<(PaneId, Option<u64>)>,
    /// The match shown in its pane, with the serial of its pattern.
    shown: Option<(Found, u64)>,
    /// A match of a pane to scroll into view below the box, once the
    /// box is placed.
    reveal: Option<(PaneId, Match)>,
    /// When to look for new output in the panes searched, between frames
    /// (panes of other tabs draw none).
    next_check: Option<Instant>,
    /// The box is at the bottom of the window: a match chosen was in
    /// rows under it that scrolling could not move out from under it.
    at_bottom: bool,
}

/// What a press went down on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Row(usize),
    Chip(usize),
}

impl FindAllOverlay {
    /// What to draw, in `colors`, if it fits the window.
    pub(super) fn paint(&self, colors: PaletteColors) -> Option<PalettePaint<'_>> {
        Some(PalettePaint {
            layout: self.layout?,
            view: self.state.view(),
            colors,
        })
    }
}

impl TermWindow {
    /// Whether find in all panes is open (it takes the keys).
    pub(super) fn find_all_has_keyboard(&self) -> bool {
        self.overlays.find_all.is_some()
    }

    /// The panes of this window for find in all panes, in tab and pane
    /// order as the session picker gets them (the application sorts
    /// them as it lists them), labelled as it tells them apart: with
    /// their tab (and `window`'s number, when given), in tabs of several
    /// panes their name (the one given them first, else their title, else
    /// their program's) and their number when another pane of the tab
    /// has the same name and directory, then their directory
    /// ([`pane_places`](Self::pane_places)). `searching`: this is the
    /// window it opens in, whose current tab is the scope "This tab".
    pub fn find_candidates(&mut self, window: Option<usize>, searching: bool) -> Vec<Candidate> {
        self.tab_bar.update_titles(&self.mux, &self.panes);
        let views = self.tab_bar.views(self.mux.active());
        let active = self.mux.active();
        // As jump to session shows directories.
        let home = meltty_config::path::home_dir();
        let mut candidates = Vec::new();
        for (index, tab) in self.mux.tabs().iter().enumerate() {
            let tab_name = views.get(index).map_or("", |v| v.title);
            for place in self.pane_places(tab, home.as_deref()) {
                let pane = place.pane;
                let Some(p) = self.panes.get(&pane) else {
                    continue;
                };
                let label = pane_header(tab_label(window, index, tab_name), tab.len(), &place);
                candidates.push(Candidate {
                    target: Target {
                        pane,
                        term: p.term().clone(),
                        label,
                    },
                    in_tab: searching && index == active,
                    focused_at: p.focused_at,
                });
            }
        }
        candidates
    }

    /// Open find in all panes over `candidates`, with the query and
    /// toggles of the search bar open, else of the last one. It replaces
    /// the search bar, the paste
    /// history, the password manager, the palette and the jump-to-session
    /// picker. A window too short for a row of it does not open it.
    pub fn open_find_all(&mut self, candidates: Vec<Candidate>, shared: &Shared) {
        let top = self.chrome_layout(&shared.settings.config).bounds.y as f32;
        if self.find_all_layout(self.surface.size(), top, 1).is_none() {
            log::info!("find in all panes: the window is too small for it");
            return;
        }
        // Widening a search from the search bar: its query and toggles
        // go on.
        let mut choices = Choices::last();
        if let Some(bar) = self.overlays.find.as_ref().map(|f| f.bar())
            && !bar.query().is_empty()
        {
            choices.query = bar.query().to_owned();
            choices.regex = bar.is_regex();
            choices.case = bar.case();
        }
        self.close_find(false);
        self.close_history();
        self.close_passwords();
        self.close_palette();
        self.close_sessions();
        let mac = Platform::current() == Platform::MacOs;
        log::debug!("find in all panes: {} panes", candidates.len());
        self.overlays.find_all = Some(FindAllOverlay {
            state: FindAll::new(candidates, choices, mac),
            layout: None,
            pressed: None,
            moved: Vec::new(),
            shown: None,
            next_check: None,
            at_bottom: false,
            reveal: None,
        });
        self.window.request_redraw();
    }

    /// Close find in all panes, scrolling the panes it moved back.
    /// Returns whether it was open.
    pub fn close_find_all(&mut self) -> bool {
        self.close_find_all_but(None)
    }

    /// Close find in all panes, scrolling the panes it moved back but
    /// `keep`. Returns whether it was open.
    fn close_find_all_but(&mut self, keep: Option<PaneId>) -> bool {
        let Some(open) = self.overlays.find_all.take() else {
            return false;
        };
        open.state.choices().remember();
        let shown = open.shown.as_ref().map(|(found, _)| found.pane);
        for (pane, view) in &open.moved {
            let Some(p) = self.panes.get_mut(pane) else {
                continue;
            };
            p.render.highlights.search = None;
            if Some(*pane) == keep {
                continue;
            }
            let mut term = p.term().lock();
            match view {
                None => term.scroll_display(Scroll::Bottom),
                Some(top) => term.scroll_to_line(*top),
            };
        }
        if let Some(p) = shown.and_then(|pane| self.panes.get_mut(&pane)) {
            p.render.highlights.search = None;
        }
        self.window.request_redraw();
        true
    }

    /// A key while find in all panes is open.
    pub(super) fn find_all_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        // With Option held even when it types characters on macOS (the
        // toggles tell the two apart).
        let raw = self.mouse_mods() | key.mods;
        let Some(open) = &mut self.overlays.find_all else {
            return OverlayKey::Pass;
        };
        let mut clipboard = SystemClipboard(&mut shared.clipboard);
        match open.state.key(key, raw, Instant::now(), &mut clipboard) {
            FindAllKey::Redraw => self.window.request_redraw(),
            FindAllKey::Swallowed => {}
            FindAllKey::Close => {
                self.close_find_all();
            }
            FindAllKey::Go(found) => {
                return OverlayKey::Handled(Some(self.go_from_find_all(found)));
            }
            FindAllKey::Bindings => {
                let binding = shared.settings.config.keybindings.lookup(&stroke.bind);
                match binding.map(|b| &b.action) {
                    // Nothing typed here reaches a program.
                    None => {}
                    Some(action) if action.writes_to_pane() => {}
                    // Into the query, or closing it.
                    Some(Action::Paste | Action::PasteSelection | Action::FindInAllPanes) => {
                        return OverlayKey::BindingsOnly;
                    }
                    Some(_) => {
                        self.close_find_all();
                        return OverlayKey::BindingsOnly;
                    }
                }
            }
        }
        OverlayKey::Handled(None)
    }

    /// Close find in all panes to go to `found`: what to ask of the
    /// application, with the search that found it.
    fn go_from_find_all(&mut self, found: Found) -> Request {
        let search = self
            .overlays
            .find_all
            .as_ref()
            .and_then(|open| open.state.pattern())
            .map(|(search, _)| search);
        self.close_find_all_but(Some(found.pane));
        log::debug!("find in all panes → {}", found.pane);
        Request::GoToMatch {
            pane: found.pane,
            found: search.map(|search| (found.found, search)),
        }
    }

    /// Go to `found`, a match of find in all panes in `pane` of this
    /// window, with the search that found it: focus the pane (its tab)
    /// and, if the match is still one ([`select_match`]), select it,
    /// scroll to it and copy it (`find.copy_on_find`). Without it the
    /// pane is only focused.
    ///
    /// The match is selected where it was found, before its tab is laid
    /// out: the panes of a tab not shown keep their size until it is
    /// (see [`resize_panes`](Self::resize_panes)), and the reflow that
    /// gives them the window's moves the selection with the text. The
    /// tab is laid out at once and the selection scrolled to after.
    pub fn go_to_match(
        &mut self,
        pane: PaneId,
        found: Option<(Match, Arc<RegexSearch>)>,
        shared: &mut Shared,
    ) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let selected = found.and_then(|(m, search)| {
            let selected = select_match(&mut p.term().lock(), &search, m);
            if selected.is_none() {
                log::debug!("find in all panes: the match is gone, {pane} only focused");
            }
            selected
        });
        if pane != self.mux.focused_pane() && self.mux.focus_pane(pane).is_ok() {
            self.relayout();
            self.sync_focus();
        }
        if self.layout_dirty {
            let start = Instant::now();
            self.resize_panes(shared);
            self.resize_pace.done(start, Instant::now());
        }
        if let Some(selected) = selected {
            if let Some(p) = self.panes.get(&pane) {
                reveal_selection(&mut p.term().lock());
            }
            copy_found(
                &mut shared.clipboard,
                &shared.settings.config.find,
                &selected,
            );
        }
        self.window.request_redraw();
    }

    /// Input method text for the query.
    pub(super) fn find_all_ime(&mut self, commit: Option<&str>, preedit: Option<&str>) {
        let Some(open) = &mut self.overlays.find_all else {
            return;
        };
        match commit {
            Some(text) => {
                open.state.insert(text, Instant::now());
            }
            None => open.state.set_preedit(preedit),
        }
        self.window.request_redraw();
    }

    /// Search for `text` as it is, if find in all panes is open
    /// (`use_selection_for_find`).
    pub(super) fn find_all_use_text(&mut self, text: &str) {
        if let Some(open) = &mut self.overlays.find_all {
            open.state.use_text(text, Instant::now());
            self.window.request_redraw();
        }
    }

    /// Pasted text, for the query.
    pub(super) fn find_all_paste(&mut self, text: &str) {
        if let Some(open) = &mut self.overlays.find_all
            && open.state.insert(text, Instant::now())
        {
            self.window.request_redraw();
        }
    }

    /// When find in all panes looks for new output in its panes next.
    pub(super) fn find_all_deadline(&self) -> Option<Instant> {
        self.overlays.find_all.as_ref()?.next_check
    }

    /// Between frames: look for new output in the panes find in all
    /// panes searched, and draw again if what it lists changes.
    pub(super) fn find_all_timer(&mut self, now: Instant) {
        let Some(open) = &mut self.overlays.find_all else {
            return;
        };
        if open.next_check.is_none_or(|due| due > now) {
            return;
        }
        let changes = open.state.changes();
        let busy = open.state.step(now, SEARCH_BUDGET);
        open.next_check = Some(now + find_all::engine::REFRESH_EVERY);
        if busy || open.state.changes() != changes {
            self.window.request_redraw();
        }
    }

    /// Before a frame: search a little, and show the chosen match in its
    /// pane if that is in view.
    pub(super) fn update_find_all(&mut self) {
        let Some(open) = &mut self.overlays.find_all else {
            return;
        };
        let now = Instant::now();
        if open.state.step(now, SEARCH_BUDGET) {
            self.window.request_redraw();
        }
        open.next_check = Some(now + find_all::engine::REFRESH_EVERY);
        let want = open
            .state
            .selected()
            .zip(open.state.pattern())
            .map(|(found, (regex, serial))| (found, regex, serial));
        let key = want
            .as_ref()
            .map(|(found, _, serial)| (found.clone(), *serial));
        if key == open.shown {
            return;
        }
        if let Some((old, _)) = open.shown.take()
            && let Some(p) = self.panes.get_mut(&old.pane)
        {
            p.render.highlights.search = None;
        }
        open.shown = key;
        self.window.request_redraw();
        let Some((found, regex, serial)) = want else {
            return;
        };
        if !self.mux.active_tab().contains(found.pane) {
            return;
        }
        let Some(p) = self.panes.get_mut(&found.pane) else {
            return;
        };
        if !open.moved.iter().any(|(pane, _)| *pane == found.pane) {
            let term = p.term().lock();
            let view = (term.display_offset() > 0).then(|| term.grid().viewport_top_line());
            open.moved.push((found.pane, view));
        }
        open.reveal = Some((found.pane, found.found));
        p.render.highlights.search = Some(SearchMarks {
            regex,
            serial,
            current: Some(found.found),
        });
    }

    /// Before a frame: where the box goes in a window `size` big whose
    /// panes start `top` pixels down and are laid out with `params`. A
    /// window made too short for a row closes it. The chosen match is
    /// then scrolled into view below the box.
    pub(super) fn place_find_all(&mut self, size: (u32, u32), top: f32, params: &LayoutParams) {
        let Some(open) = &self.overlays.find_all else {
            return;
        };
        let at_bottom = open.at_bottom;
        let layout = self.find_all_layout(size, top, open.state.lines().max(1));
        match layout {
            Some(layout) => {
                if let Some(open) = &mut self.overlays.find_all {
                    let flipped = layout.at_bottom(size.1 as f32);
                    open.layout = Some(if at_bottom { flipped } else { layout });
                    open.state.set_shown(layout.rows);
                }
                self.reveal_found(params, (layout, layout.at_bottom(size.1 as f32)));
            }
            None => {
                log::debug!("find in all panes: no room for a row, closed");
                self.close_find_all();
            }
        }
    }

    /// Scroll the pane of the chosen match so that its lines show beside
    /// the box, if they do not already. When they cannot (a match on a
    /// short screen under the box), the box goes to the other end of the
    /// window, `placed` (at the top, at the bottom), if they show there.
    fn reveal_found(&mut self, params: &LayoutParams, placed: (PaletteLayout, PaletteLayout)) {
        let Some(open) = &mut self.overlays.find_all else {
            return;
        };
        let Some((pane, m)) = open.reveal.take() else {
            return;
        };
        let tiles = self.mux.active_tab().layout(params);
        let (Some(place), Some(p)) = (tiles.pane(pane), self.panes.get(&pane)) else {
            return;
        };
        let content = place.content;
        let cell = self.fonts.metrics().cell_height.max(1) as f32;
        // The pane's rows under the box placed as `layout`, at its top and
        // at its bottom.
        let covered = |layout: &PaletteLayout| {
            let panel = layout.panel;
            let (top, bottom) = (content.y as f32, (content.y + content.height as i32) as f32);
            let beside = panel.right() <= content.x as f32
                || panel.x >= (content.x + content.width as i32) as f32
                || panel.bottom() <= top
                || panel.y >= bottom;
            if beside {
                (0, 0)
            } else if panel.y - top <= bottom - panel.bottom() {
                // Nearer the pane's top: the rows down to the box's bottom.
                (((panel.bottom() - top) / cell).ceil().max(0.0) as u64, 0)
            } else {
                (0, ((bottom - panel.y) / cell).ceil().max(0.0) as u64)
            }
        };
        let mut term = p.term().lock();
        let grid = term.grid();
        if m.start.line < grid.first_line() {
            return;
        }
        let rows = grid.rows() as u64;
        let lines = m.start.line..=m.end.line;
        let view = grid.viewport_top_line();
        let scrolls = grid.first_line()..=grid.screen_top_line();
        // Where the view goes with the box placed as `layout`, and whether
        // the match then shows.
        let plan = |layout: &PaletteLayout| {
            let hidden = covered(layout);
            let to = preview_top(lines.clone(), view, rows, hidden);
            let top = to.unwrap_or(view).clamp(*scrolls.start(), *scrolls.end());
            (to, shows(lines.clone(), top, rows, hidden))
        };
        let (here, there) = if open.at_bottom {
            (placed.1, placed.0)
        } else {
            placed
        };
        let (mut to, fits) = plan(&here);
        if !fits {
            let (to_there, fits_there) = plan(&there);
            if fits_there {
                open.at_bottom = !open.at_bottom;
                open.layout = Some(there);
                to = to_there;
                self.window.request_redraw();
            }
        }
        if let Some(to) = to {
            term.scroll_to_line(to);
        }
    }

    /// The box in a window `size` big whose panes start `top` pixels
    /// down, for `wanted` rows.
    fn find_all_layout(&self, size: (u32, u32), top: f32, wanted: usize) -> Option<PaletteLayout> {
        let m = self.fonts.metrics();
        let scale = self.fonts.system().scale_factor();
        PaletteLayout::sized(
            size,
            top,
            (m.cell_width, m.cell_height),
            scale,
            wanted,
            (find_all::WIDTH_PT, find_all::MAX_ROWS),
        )
    }

    /// Where the query's caret is, for the input method.
    pub(super) fn find_all_ime_area(&self) -> Option<(i32, i32, u32, u32)> {
        let layout = self.overlays.find_all.as_ref()?.layout?;
        let (cw, ch) = layout.cell;
        let y = layout.field.y + (layout.field.height - ch) / 2.0;
        Some((layout.text_x as i32, y as i32, cw as u32, ch as u32))
    }

    /// The pointer moved to `(x, y)`. Returns whether the box is under
    /// it (the panes below must not see it).
    pub(super) fn find_all_pointer(&mut self, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.find_all else {
            return false;
        };
        let Some(layout) = open.layout else {
            return false;
        };
        if open.state.hover(layout.row_at(x, y)) {
            self.window.request_redraw();
        }
        layout.contains(x, y)
    }

    /// The pointer left the window.
    pub(super) fn find_all_pointer_left(&mut self) {
        if let Some(open) = &mut self.overlays.find_all
            && open.state.hover(None)
        {
            self.window.request_redraw();
        }
    }

    /// A button press or release at `(x, y)` while find in all panes is
    /// open; `left` for the left button: a click on a match goes there,
    /// one on a chip toggles it. Returns `None` when it is not the box's
    /// (a press outside closes it and goes on to what is under it), else
    /// what going to a match asks of the application.
    pub(super) fn find_all_button(
        &mut self,
        left: bool,
        pressed: bool,
        (x, y): (f32, f32),
    ) -> Option<Option<Request>> {
        let open = self.overlays.find_all.as_mut()?;
        let layout = open.layout?;
        if !layout.contains(x, y) {
            if pressed {
                self.close_find_all();
            }
            return None;
        }
        if !left {
            return Some(None);
        }
        let labels = open.state.labels();
        let under = layout
            .chip_at(&labels, x, y)
            .map(Press::Chip)
            .or_else(|| layout.row_at(x, y).map(Press::Row));
        if pressed {
            open.pressed = under;
            return Some(None);
        }
        let Some(under) = under.filter(|&u| open.pressed.take() == Some(u)) else {
            return Some(None);
        };
        match under {
            Press::Chip(chip) => {
                open.state.toggle(chip);
                self.window.request_redraw();
                Some(None)
            }
            Press::Row(row) => match open.state.click(row) {
                Some(FindAllKey::Go(found)) => Some(Some(self.go_from_find_all(found))),
                _ => Some(None),
            },
        }
    }

    /// The wheel turned `lines` (positive is up) over `(x, y)`. Returns
    /// whether the box took it.
    pub(super) fn find_all_wheel(&mut self, lines: i32, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.find_all else {
            return false;
        };
        if !open.layout.is_some_and(|l| l.contains(x, y)) {
            return false;
        }
        if open.state.scroll(lines) {
            let row = open.layout.and_then(|l| l.row_at(x, y));
            open.state.hover(row);
            self.window.request_redraw();
        }
        true
    }
}

/// The header of a pane's matches: `place` in its tab (`tab`, as
/// [`tab_label`] says it, with `panes` panes): "Tab 1: zsh", then in a
/// tab of several panes " › " and its name, numbered when another pane
/// of the tab reads the same ("Pane 2: zsh"), then " · " and its
/// directory.
fn pane_header(tab: String, panes: usize, place: &PanePlace) -> String {
    let mut label = tab;
    if panes > 1 {
        let name = match place.number {
            Some(number) => Some(pane_label(number, place.name.as_deref())),
            None => place.name.clone(),
        };
        if let Some(name) = name {
            label.push_str(" › ");
            label.push_str(&name);
        }
    }
    if let Some(cwd) = &place.cwd {
        label.push_str(" · ");
        label.push_str(cwd);
    }
    label
}

/// The rows of a view of a pane `rows` high starting at line `top` that
/// show, `hidden` rows at its top and at its bottom being under the box
/// (at least one row shows).
fn shown_rows(top: u64, rows: u64, (above, below): (u64, u64)) -> std::ops::Range<u64> {
    let above = above.min(rows.saturating_sub(1));
    let below = below.min(rows.saturating_sub(1) - above);
    top + above..top + rows - below
}

/// Whether `lines` all show in the view starting at `top` (see
/// [`shown_rows`]).
fn shows(lines: RangeInclusive<u64>, top: u64, rows: u64, hidden: (u64, u64)) -> bool {
    let shown = shown_rows(top, rows, hidden);
    shown.contains(lines.start()) && shown.contains(lines.end())
}

/// Where the view of a pane `rows` high, starting at line `top`, whose
/// `hidden` rows at the top and at the bottom are under the box, should
/// start to show `lines` (a match's first and last, wrapped) beside the
/// box: `None` if they already do, else with them in the middle of the
/// rows that show, the first one at the top of them if they do not all
/// fit.
fn preview_top(lines: RangeInclusive<u64>, top: u64, rows: u64, hidden: (u64, u64)) -> Option<u64> {
    if shows(lines.clone(), top, rows, hidden) {
        return None;
    }
    let (first, last) = (*lines.start(), *lines.end());
    let shown = shown_rows(0, rows, hidden);
    let span = last
        .saturating_sub(first)
        .saturating_add(1)
        .min(shown.end - shown.start);
    let rows_shown = shown.end - shown.start;
    Some(first.saturating_sub(shown.start + (rows_shown - span).div_ceil(2)))
}

/// Select `m`, a match `search` found in `term` earlier, if it is still
/// one there (the search finds those cells, with the rest of their line
/// around them: lines may have changed or left the history since), and
/// return the text selected.
fn select_match(term: &mut Terminal, search: &RegexSearch, m: Match) -> Option<String> {
    if !term.is_match(search, m) {
        return None;
    }
    term.select(SelectionType::Simple, m.start, m.end);
    term.selection_text()
}

/// Scroll `term` so that its selection shows, if its first or last line
/// does not: its first line in the middle, as a search shows its match.
fn reveal_selection(term: &mut Terminal) {
    let Some(range) = term.selection_range() else {
        return;
    };
    let grid = term.grid();
    let (top, rows) = (grid.viewport_top_line(), grid.rows() as u64);
    let shows = |line: u64| (top..top + rows).contains(&line);
    if !shows(range.start.line) || !shows(range.end.line) {
        term.scroll_to_line(range.start.line.saturating_sub(rows / 2));
    }
}

#[cfg(test)]
mod tests {
    use meltty_term::{Direction, Point, TermConfig, TermSize};

    use super::*;

    fn size(cols: u16, rows: u16) -> TermSize {
        TermSize {
            cols,
            rows,
            cell_width: 10,
            cell_height: 20,
        }
    }

    fn term(cols: u16, text: &str) -> Terminal {
        let mut t = Terminal::new(size(cols, 4), TermConfig::default());
        t.advance(text.as_bytes());
        t
    }

    /// The newest match of `search` in `t`.
    fn newest(t: &Terminal, search: &RegexSearch) -> Match {
        t.search(search, Point::new(u64::MAX, 0), Direction::Backward)
            .expect("a match")
    }

    #[test]
    fn a_match_that_needs_its_line_around_it_is_selected() {
        // "dle" inside "needle": the text alone does not match \Bdle.
        let mut t = term(20, "needle\r\nok");
        let search = RegexSearch::new(r"\Bdle").unwrap();
        let m = newest(&t, &search);
        assert_eq!(select_match(&mut t, &search, m).as_deref(), Some("dle"));
        assert_eq!(t.selection_text().as_deref(), Some("dle"));
    }

    #[test]
    fn a_match_ending_in_the_blank_of_a_wrapped_row_is_selected() {
        // "xa " wraps to "bcd": the blank ends the first row.
        let mut t = term(3, "xa bcd");
        let search = RegexSearch::new("a ").unwrap();
        let m = newest(&t, &search);
        assert!(select_match(&mut t, &search, m).is_some());
        assert!(t.selection_range().is_some());
    }

    #[test]
    fn a_match_whose_cells_changed_is_not_selected() {
        let mut t = term(20, "error 1\r\nok");
        let search = RegexSearch::new(r"error \d").unwrap();
        let m = newest(&t, &search);
        t.advance(b"\x1b[1;1Herror x");
        assert_eq!(select_match(&mut t, &search, m), None);
        assert!(t.selection_range().is_none(), "nothing selected");
        t.advance(b"\x1b[1;1Herror 2");
        assert_eq!(select_match(&mut t, &search, m).as_deref(), Some("error 2"));
    }

    #[test]
    fn a_match_selected_before_a_reflow_is_scrolled_to_where_it_went() {
        // 300 lines of 45 characters in 80 columns, a pane in a tab not
        // shown: the window's columns are fewer now.
        let lines: Vec<String> = (0..300)
            .map(|i| format!("{}needle-{i:03}", "x".repeat(35)))
            .collect();
        let mut t = Terminal::new(size(80, 10), TermConfig::default());
        t.advance(lines.join("\r\n").as_bytes());
        let search = RegexSearch::new("needle-150").unwrap();
        let m = newest(&t, &search);
        assert_eq!(
            select_match(&mut t, &search, m).as_deref(),
            Some("needle-150")
        );
        // Shown: every line wraps, the match too.
        t.resize(size(40, 10));
        let range = t.selection_range().expect("still selected");
        assert_ne!(range.start.line, m.start.line, "the lines moved");
        assert_eq!(range.end.line, range.start.line + 1);
        reveal_selection(&mut t);
        let grid = t.grid();
        let top = grid.viewport_top_line();
        assert!((top..top + 10).contains(&range.start.line), "in view");
        assert_eq!(t.selection_text().as_deref(), Some("needle-150"));
        // In view already: the view stays.
        t.scroll_to_line(range.start.line.saturating_sub(2));
        let top = t.grid().viewport_top_line();
        reveal_selection(&mut t);
        assert_eq!(t.grid().viewport_top_line(), top);
        // Its first row the last in view, the rest of it below: in the
        // middle, all of it.
        t.scroll_to_line(range.start.line - 9);
        reveal_selection(&mut t);
        let top = t.grid().viewport_top_line();
        assert_eq!(top, range.start.line - 5);
        assert!(range.end.line < top + 10);
    }

    fn place(name: Option<&str>, cwd: Option<&str>, number: Option<usize>) -> PanePlace {
        PanePlace {
            pane: PaneId::next(),
            name: name.map(str::to_owned),
            cwd: cwd.map(str::to_owned),
            number,
        }
    }

    #[test]
    fn pane_headers_tell_panes_of_one_tab_apart() {
        let tab = || tab_label(None, 0, "bash");
        // Two shells in /tmp, one in /usr/share: the same name, so the
        // directory and the number say which.
        let headers = [
            pane_header(tab(), 3, &place(Some("bash"), Some("/usr/share"), None)),
            pane_header(tab(), 3, &place(Some("bash"), Some("/tmp"), Some(2))),
            pane_header(tab(), 3, &place(Some("bash"), Some("/tmp"), Some(3))),
        ];
        assert_eq!(
            headers,
            [
                "Tab 1: bash › bash · /usr/share",
                "Tab 1: bash › Pane 2: bash · /tmp",
                "Tab 1: bash › Pane 3: bash · /tmp",
            ]
        );
        // A pane alone in its tab: the tab says which.
        assert_eq!(
            pane_header(tab(), 1, &place(Some("bash"), Some("~"), None)),
            "Tab 1: bash · ~"
        );
        // Nothing known yet.
        assert_eq!(
            pane_header(tab(), 2, &place(None, None, None)),
            "Tab 1: bash"
        );
        assert_eq!(
            pane_header(tab(), 2, &place(None, None, Some(1))),
            "Tab 1: bash › Pane 1"
        );
    }

    #[test]
    fn a_match_below_the_box_stays_where_it_is() {
        // 30 rows from line 100, the top 10 under the box.
        assert_eq!(preview_top(115..=115, 100, 30, (10, 0)), None);
        assert_eq!(preview_top(110..=110, 100, 30, (10, 0)), None);
        assert_eq!(preview_top(129..=129, 100, 30, (10, 0)), None);
        assert_eq!(preview_top(110..=129, 100, 30, (10, 0)), None);
    }

    #[test]
    fn a_match_under_the_box_or_off_screen_goes_to_the_middle_below_it() {
        // Lines 110 to 129 show: the middle one is 120.
        assert_eq!(preview_top(105..=105, 100, 30, (10, 0)), Some(85));
        assert_eq!(preview_top(500..=500, 100, 30, (10, 0)), Some(480));
        assert_eq!(preview_top(20..=20, 100, 30, (10, 0)), Some(0));
        // Nothing hidden: the middle of the pane.
        assert_eq!(preview_top(500..=500, 100, 30, (0, 0)), Some(485));
    }

    #[test]
    fn a_wrapped_match_shows_whole_below_the_box() {
        // Its first row the last that shows, its second below.
        assert_eq!(preview_top(129..=130, 100, 30, (10, 0)), Some(110));
        // Two rows show: both of them.
        assert_eq!(preview_top(129..=130, 100, 30, (28, 0)), Some(101));
        // Too long for the rows that show: its first row at their top.
        assert_eq!(preview_top(500..=530, 100, 30, (10, 0)), Some(490));
        // Half under the box.
        assert_eq!(preview_top(109..=110, 100, 30, (10, 0)), Some(90));
    }

    #[test]
    fn a_pane_under_the_whole_box_shows_the_match_in_its_last_row() {
        assert_eq!(preview_top(500..=500, 100, 30, (40, 0)), Some(471));
        assert_eq!(preview_top(129..=129, 100, 30, (40, 0)), None);
        // One row shows: the match's first.
        assert_eq!(preview_top(129..=130, 100, 30, (40, 0)), Some(100));
        assert_eq!(preview_top(5..=5, 0, 0, (0, 0)), Some(5));
    }

    #[test]
    fn with_the_box_at_the_bottom_a_match_goes_to_the_middle_above_it() {
        // 30 rows from line 100, the bottom 10 under the box: lines 100
        // to 119 show.
        assert_eq!(preview_top(101..=101, 100, 30, (0, 10)), None);
        assert!(shows(119..=119, 100, 30, (0, 10)));
        assert!(!shows(120..=120, 100, 30, (0, 10)));
        assert_eq!(preview_top(125..=125, 100, 30, (0, 10)), Some(115));
    }
}
