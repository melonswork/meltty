//! The command palette in a window (`command_palette`): a box at the top
//! of the window listing every action and the window's tabs; `enter`
//! runs the chosen one in the pane that had the focus when it opened,
//! through the same [`TermWindow::perform`] as its keys.
//!
//! `select_theme` opens it on the themes instead (the theme files of the
//! themes directory and the built-in themes), on the theme in effect as
//! the config loader finds it (a theme file is named in many ways). The
//! application previews any other chosen one in every window
//! ([`TermWindow::palette_theme`]) and goes back when the list closes;
//! `enter` asks it to write the theme to the config file
//! ([`Request::SaveTheme`]).
//!
//! `open_layout` opens it on the named layouts of the config file;
//! `enter` asks the application to open the chosen one's windows
//! ([`Request::OpenLayout`]). `save_layout` opens it as a field for the
//! name to save the window as, listing the layouts it may replace;
//! `enter` asks the application to write it ([`Request::SaveLayout`]).
//!
//! `pane_color` opens it on colours for the focused pane
//! ([`crate::pane_title::color_choices`]); `enter` gives the pane the
//! chosen one.
//!
//! While it is open it takes the keys, input method text and pastes
//! before anything else, and nothing typed reaches a program: keys it
//! does not use go to the keybindings only (closing it first), and text
//! a binding would send is dropped.

use std::fs;
use std::path::Path;

use meltty_config::schema::{MAX_FONT_SIZE, MIN_FONT_SIZE};
use meltty_config::{Action, Appearance, Colors, Platform};

use super::TermWindow;
use super::overlays::OverlayKey;
use crate::actions::Request;
use crate::app::Shared;
use crate::command_palette::layout::PaletteLayout;
use crate::command_palette::{
    Command, CommandPalette, Entry, Mode, PaletteKey, Section, Situation, is_useful, shortcut_chips,
};
use crate::config;
use crate::input::keyboard::Keystroke;
use crate::named_layouts;
use crate::paint::command_palette::{PaletteColors, PalettePaint};
use crate::pane::PaneId;
use crate::pane_title;
use crate::prompts::{self, Jump};
use crate::settings::themes;
use crate::settings::window::SystemClipboard;

/// The palette of a window.
#[derive(Debug)]
pub(super) struct Palette {
    /// The pane focused when it opened: commands run there.
    pane: PaneId,
    palette: CommandPalette,
    /// Where it was drawn last, for the mouse.
    layout: Option<PaletteLayout>,
    /// The row a left press went down on: releasing it there runs it.
    pressed: Option<usize>,
}

impl Palette {
    /// What to draw, in `colors`, if the palette fits the window.
    pub(super) fn paint(&self, colors: PaletteColors) -> Option<PalettePaint<'_>> {
        Some(PalettePaint {
            layout: self.layout?,
            view: self.palette.view(),
            colors,
        })
    }
}

/// What the commands that could do nothing need to know of the focused
/// pane.
#[derive(Debug, Default)]
struct PaneSituation {
    has_selection: bool,
    prompt_above: bool,
    prompt_below: bool,
    last_output: bool,
}

impl TermWindow {
    /// Whether the command palette is open (it takes the keys).
    pub(super) fn palette_has_keyboard(&self) -> bool {
        self.overlays.palette.is_some()
    }

    /// Open the command palette (`command_palette`), or close it. It
    /// replaces the paste history and the password manager; the search
    /// bar stays. A window too short for a row of it does not open it.
    pub fn command_palette(&mut self, shared: &mut Shared) {
        if self.overlays.palette.is_some() {
            self.close_palette();
            return;
        }
        if !self.palette_fits(shared) {
            return;
        }
        self.close_history();
        self.close_passwords();
        self.close_sessions();
        self.close_find_all();
        let entries = self.palette_entries(shared);
        let mac = Platform::current() == Platform::MacOs;
        let palette = CommandPalette::new(entries, shared.recent_commands.names(), mac);
        self.overlays.palette = Some(Palette {
            pane: self.mux.focused_pane(),
            palette,
            layout: None,
            pressed: None,
        });
        self.window.request_redraw();
    }

    /// Open the palette on the themes (`select_theme`), the one in
    /// effect chosen, or close it. Like the command palette it replaces
    /// the paste history and the password manager, and a window too
    /// short for a row of it does not open it.
    pub fn select_theme(&mut self, shared: &mut Shared) {
        let open = self.overlays.palette.take();
        if open.is_some_and(|p| p.palette.mode() == Mode::Themes) || !self.palette_fits(shared) {
            self.window.request_redraw();
            return;
        }
        self.close_history();
        self.close_passwords();
        self.close_sessions();
        self.close_find_all();
        let config = &shared.settings.config;
        let active = config.theme.active(shared.appearance);
        let path = shared.settings.path.as_deref();
        let (entries, current) = theme_entries(path, active, &config.colors);
        let mac = Platform::current() == Platform::MacOs;
        self.overlays.palette = Some(Palette {
            pane: self.mux.focused_pane(),
            palette: CommandPalette::themes(entries, Some(&current), mac),
            layout: None,
            pressed: None,
        });
        self.window.request_redraw();
    }

    /// Open the palette on colours for the focused pane (`pane_color`),
    /// its colour chosen, or close it. Like the command palette it
    /// replaces the paste history and the password manager.
    pub fn pane_color(&mut self, shared: &mut Shared) {
        let open = self.overlays.palette.take();
        if open.is_some_and(|p| p.palette.mode() == Mode::Colors) || !self.palette_fits(shared) {
            self.window.request_redraw();
            return;
        }
        self.close_history();
        self.close_passwords();
        let pane = self.mux.focused_pane();
        let current = self
            .panes
            .get(&pane)
            .and_then(|p| p.chrome.tab_color)
            .map(|c| meltty_config::Rgb::new(c.r, c.g, c.b));
        let entries = pane_title::color_choices(&shared.settings.config.colors)
            .into_iter()
            .map(|(title, color)| Entry::color(title, color))
            .collect();
        let mac = Platform::current() == Platform::MacOs;
        self.overlays.palette = Some(Palette {
            pane,
            palette: CommandPalette::colors(entries, current, mac),
            layout: None,
            pressed: None,
        });
        self.window.request_redraw();
    }

    /// Open the palette on the named layouts (`open_layout`), or close
    /// it. Like the command palette it replaces the paste history and
    /// the password manager.
    pub fn open_layout(&mut self, shared: &mut Shared) {
        let open = self.overlays.palette.take();
        if open.is_some_and(|p| p.palette.mode() == Mode::Layouts) || !self.palette_fits(shared) {
            self.window.request_redraw();
            return;
        }
        self.close_history();
        self.close_passwords();
        self.close_sessions();
        self.close_find_all();
        let entries = shared
            .settings
            .config
            .layouts
            .iter()
            .map(|(name, layout)| {
                let tabs = layout.windows.iter().flat_map(|w| &w.tabs);
                Entry::layout(name, tabs.filter_map(|t| t.name.clone()).collect())
            })
            .collect();
        let mac = Platform::current() == Platform::MacOs;
        self.overlays.palette = Some(Palette {
            pane: self.mux.focused_pane(),
            palette: CommandPalette::layouts(entries, mac),
            layout: None,
            pressed: None,
        });
        self.window.request_redraw();
    }

    /// Open the palette as a field naming the layout to save the window
    /// as (`save_layout`), listing the layouts it may replace, or close
    /// it.
    pub fn save_layout(&mut self, shared: &mut Shared) {
        let open = self.overlays.palette.take();
        if open.is_some_and(|p| p.palette.mode() == Mode::SaveLayout) || !self.palette_fits(shared)
        {
            self.window.request_redraw();
            return;
        }
        self.close_history();
        self.close_passwords();
        self.close_sessions();
        self.close_find_all();
        let existing = named_layouts::names_in_file(&shared.settings.config);
        let mac = Platform::current() == Platform::MacOs;
        self.overlays.palette = Some(Palette {
            pane: self.mux.focused_pane(),
            palette: CommandPalette::save_layout(&existing, mac),
            layout: None,
            pressed: None,
        });
        self.window.request_redraw();
    }

    /// The theme the open theme list has chosen, for the application to
    /// show in every window; `None` when no theme list is open, nothing
    /// in it matches or the theme in effect is chosen.
    pub fn palette_theme(&self) -> Option<&str> {
        self.overlays.palette.as_ref()?.palette.chosen_theme()
    }

    /// What the window is like now, for leaving out commands that could
    /// do nothing.
    pub(super) fn situation(&self, shared: &Shared) -> Situation {
        let mut pane = PaneSituation::default();
        if let Some(p) = self.focused_pane() {
            let term = p.term().lock();
            let grid = term.grid();
            pane = PaneSituation {
                has_selection: term.selection_range().is_some(),
                prompt_above: prompts::prompt_scroll(grid, Jump::Previous).is_some(),
                prompt_below: prompts::prompt_scroll(grid, Jump::Next).is_some(),
                last_output: term.last_command_output().is_some(),
            };
        }
        Situation {
            panes: self.mux.active_tab().len(),
            tabs: self.mux.len(),
            windows: shared.windows,
            active_tab: self.mux.active(),
            can_undo_close: !self.closed.is_empty(),
            has_selection: pane.has_selection,
            paste_history: !shared.clipboard.history().is_empty(),
            search: self.find_has_keyboard() || !self.overlays.last_query.is_empty(),
            prompt_above: pane.prompt_above,
            prompt_below: pane.prompt_below,
            last_output: pane.last_output,
            font_size: self.fonts.system().size(),
            configured_font_size: super::font_size(shared.settings.config.font.size),
            font_sizes: (MIN_FONT_SIZE, MAX_FONT_SIZE),
            mac: Platform::current() == Platform::MacOs,
        }
    }

    /// The palette's commands: every action without an argument, then
    /// going to each other tab, with the keys bound to them; those that
    /// could do nothing now are left out.
    fn palette_entries(&mut self, shared: &Shared) -> Vec<Entry> {
        let config = &shared.settings.config;
        let platform = Platform::current();
        let situation = self.situation(shared);
        let chips = |action: &Action| shortcut_chips(&config.keybindings, action, platform);
        let mut entries: Vec<Entry> = Action::simple()
            .filter(|action| is_useful(action, &situation))
            .map(|action| Entry::action(action.clone(), chips(action)))
            .collect();
        self.tab_bar.update_titles(&self.mux, &self.panes);
        let views = self.tab_bar.views(self.mux.active());
        for (i, (tab, view)) in self.mux.tabs().iter().zip(&views).enumerate() {
            let Ok(n) = u16::try_from(i + 1) else {
                break;
            };
            let goto = Action::GotoTab(n);
            if is_useful(&goto, &situation) {
                entries.push(Entry::tab(tab.id(), view.title, chips(&goto)));
            }
        }
        entries
    }

    /// Close the palette.
    pub(super) fn close_palette(&mut self) {
        if self.overlays.palette.take().is_some() {
            self.window.request_redraw();
        }
    }

    /// A key while the palette is open.
    pub(super) fn palette_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        let raw = self.mouse_mods() | key.mods;
        let Some(open) = &mut self.overlays.palette else {
            return OverlayKey::Pass;
        };
        let mut clipboard = SystemClipboard(&mut shared.clipboard);
        match open.palette.key(key, raw, &mut clipboard) {
            PaletteKey::Redraw => self.window.request_redraw(),
            PaletteKey::Swallowed => {}
            PaletteKey::Close => self.close_palette(),
            PaletteKey::Run(command) => {
                return OverlayKey::Handled(self.run_palette_command(command, shared));
            }
            PaletteKey::Bindings => {
                let binding = shared.settings.config.keybindings.lookup(&stroke.bind);
                match binding.map(|b| &b.action) {
                    // Nothing typed in the palette reaches a program.
                    None => {}
                    Some(action) if action.writes_to_pane() => {}
                    // Into the query; its own keys close it or switch
                    // to the other list.
                    Some(
                        Action::Paste
                        | Action::PasteSelection
                        | Action::CommandPalette
                        | Action::SelectTheme
                        | Action::PaneColor
                        | Action::OpenLayout
                        | Action::SaveLayout,
                    ) => {
                        return OverlayKey::BindingsOnly;
                    }
                    Some(_) => {
                        self.close_palette();
                        return OverlayKey::BindingsOnly;
                    }
                }
            }
        }
        OverlayKey::Handled(None)
    }

    /// Close the palette and run `command` in the pane it opened on, as
    /// its keys would.
    fn run_palette_command(&mut self, command: Command, shared: &mut Shared) -> Option<Request> {
        let open = self.overlays.palette.take()?;
        self.window.request_redraw();
        if open.pane != self.mux.focused_pane()
            && self.panes.contains_key(&open.pane)
            && self.mux.focus_pane(open.pane).is_ok()
        {
            self.relayout();
        }
        let action = match command {
            Command::Action(action) => {
                shared.recent_commands.record(action.name());
                action
            }
            Command::Tab(tab) => {
                let index = self.mux.index_of(tab)?;
                Action::GotoTab(u16::try_from(index + 1).ok()?)
            }
            Command::Theme(name) => return Some(Request::SaveTheme(name)),
            Command::PaneColor(color) => {
                self.set_pane_color(open.pane, color.map(config::term_rgb));
                return None;
            }
            Command::OpenLayout(name) => {
                // Panes without a directory of their own start where a
                // new window from here would.
                let cwd = self.new_pane_launch(&shared.settings.config).cwd;
                return Some(Request::OpenLayout { name, cwd });
            }
            Command::SaveLayout(name) => return Some(Request::SaveLayout(name)),
        };
        log::debug!("command palette → {action}");
        self.perform(&action, shared)
    }

    /// Text an input method committed (`Some`) or is composing, for the
    /// palette's query.
    pub(super) fn palette_ime(&mut self, commit: Option<&str>, preedit: Option<&str>) {
        let Some(open) = &mut self.overlays.palette else {
            return;
        };
        match commit {
            Some(text) => {
                open.palette.insert(text);
            }
            None => open.palette.set_preedit(preedit),
        }
        self.window.request_redraw();
    }

    /// Pasted text, for the palette's query.
    pub(super) fn palette_paste(&mut self, text: &str) {
        if let Some(open) = &mut self.overlays.palette
            && open.palette.insert(text)
        {
            self.window.request_redraw();
        }
    }

    /// Before a frame: where the palette goes in a window `size` big
    /// whose panes start `top` pixels down, and how many rows it shows.
    /// What to draw comes from [`Palette::paint`]. A window made too
    /// short for a row closes it: it would take the keys unseen.
    pub(super) fn place_palette(&mut self, size: (u32, u32), top: f32) {
        let Some(open) = &self.overlays.palette else {
            return;
        };
        if !self.panes.contains_key(&open.pane) {
            // Its pane is gone: so is what it would run on.
            self.overlays.palette = None;
            return;
        }
        let layout = self.palette_layout(size, top, open.palette.lines().max(1));
        let Some(open) = &mut self.overlays.palette else {
            return;
        };
        match layout {
            Some(layout) => {
                open.layout = Some(layout);
                open.palette.set_shown(layout.rows);
            }
            None => {
                log::debug!("command palette: no room for a row, closed");
                self.overlays.palette = None;
            }
        }
    }

    /// Where the palette goes in a window `size` big whose panes start
    /// `top` pixels down, for `wanted` rows; `None` when not even one
    /// row fits.
    fn palette_layout(&self, size: (u32, u32), top: f32, wanted: usize) -> Option<PaletteLayout> {
        let m = self.fonts.metrics();
        let scale = self.fonts.system().scale_factor();
        PaletteLayout::new(size, top, (m.cell_width, m.cell_height), scale, wanted)
    }

    /// Whether the window has room for the palette with a row, as it is
    /// now.
    fn palette_fits(&self, shared: &Shared) -> bool {
        let top = self.chrome_layout(&shared.settings.config).bounds.y as f32;
        let fits = self.palette_layout(self.surface.size(), top, 1).is_some();
        if !fits {
            log::info!("command palette: the window is too small for it");
        }
        fits
    }

    /// Where the palette's caret is, for the input method's candidate
    /// window: the start of the query field.
    pub(super) fn palette_ime_area(&self) -> Option<(i32, i32, u32, u32)> {
        let layout = self.overlays.palette.as_ref()?.layout?;
        let (cw, ch) = layout.cell;
        let y = layout.field.y + (layout.field.height - ch) / 2.0;
        Some((layout.text_x as i32, y as i32, cw as u32, ch as u32))
    }

    /// The pointer moved to `(x, y)`. Returns whether the palette is
    /// under it (the panes below must not see it).
    pub(super) fn palette_pointer(&mut self, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.palette else {
            return false;
        };
        let Some(layout) = open.layout else {
            return false;
        };
        let row = layout.row_at(x, y);
        if open.palette.hover(row) {
            self.window.request_redraw();
        }
        layout.contains(x, y)
    }

    /// The pointer left the window.
    pub(super) fn palette_pointer_left(&mut self) {
        if let Some(open) = &mut self.overlays.palette
            && open.palette.hover(None)
        {
            self.window.request_redraw();
        }
    }

    /// A button press (`pressed`) or release at `(x, y)` while the
    /// palette is open; `left` for the left button, which runs the row it
    /// is pressed and released on. Returns `None` when it is not the
    /// palette's (a press outside closes it, and goes on to what is
    /// under it), else what running a clicked command asks of the
    /// application.
    pub(super) fn palette_button(
        &mut self,
        left: bool,
        pressed: bool,
        (x, y): (f32, f32),
        shared: &mut Shared,
    ) -> Option<Option<Request>> {
        let open = self.overlays.palette.as_mut()?;
        let layout = open.layout?;
        if !layout.contains(x, y) {
            if pressed {
                self.close_palette();
            }
            return None;
        }
        if !left {
            return Some(None);
        }
        let row = layout.row_at(x, y);
        if pressed {
            open.pressed = row;
            return Some(None);
        }
        let Some(row) = row.filter(|&r| open.pressed.take() == Some(r)) else {
            return Some(None);
        };
        match open.palette.click(row) {
            Some(PaletteKey::Run(command)) => Some(self.run_palette_command(command, shared)),
            Some(PaletteKey::Close) => {
                self.close_palette();
                Some(None)
            }
            _ => Some(None),
        }
    }

    /// The wheel turned `lines` (positive is up) over `(x, y)`. Returns
    /// whether the palette took it.
    pub(super) fn palette_wheel(&mut self, lines: i32, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.palette else {
            return false;
        };
        if !open.layout.is_some_and(|l| l.contains(x, y)) {
            return false;
        }
        if open.palette.scroll(lines) {
            let row = open.layout.and_then(|l| l.row_at(x, y));
            open.palette.hover(row);
            self.window.request_redraw();
        }
        true
    }
}

/// The theme list's entries: the readable theme files of the themes
/// directory next to the config file at `config`, then the built-in
/// themes, each under its appearance. The files are read now (when the
/// list opens), as the settings window's theme list reads them.
///
/// Also the title of the entry of `active`, the name of the theme in
/// effect, found as the config loader finds it: a built-in theme by any
/// of its names, a theme file by its name in any case or by a path to it.
/// A theme the list does not hold (a file elsewhere, or one that cannot
/// be read any more) is listed first under its appearance, as the config
/// file names it, in `colors` (the colours in effect): choosing it then
/// shows and writes nothing new, as for any theme in effect.
fn theme_entries(config: Option<&Path>, active: &str, colors: &Colors) -> (Vec<Entry>, String) {
    let files = config.map(themes::file_choices).unwrap_or_default();
    let section = |dark: bool| if dark { Section::Dark } else { Section::Light };
    let in_effect = match meltty_config::builtin_theme_info(active) {
        Some(info) => Some(info.name.to_owned()),
        None => {
            let dir = config.and_then(Path::parent);
            let canonical = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
            meltty_config::theme::file::resolve(active, dir).and_then(|file| {
                let file = canonical(&file);
                files
                    .iter()
                    .find(|f| f.path.as_deref().is_some_and(|p| canonical(p) == file))
                    .map(|f| f.name.clone())
            })
        }
    };
    let mut entries = Vec::with_capacity(files.len() + themes::choices().len() + 1);
    let current = in_effect.unwrap_or_else(|| {
        let dark = Appearance::of_background(colors.background) == Appearance::Dark;
        let section = section(dark);
        entries.push(Entry::theme(
            active,
            [section.title()],
            section,
            themes::strip(colors),
        ));
        active.to_owned()
    });
    entries.extend(
        files
            .iter()
            .chain(themes::choices())
            .map(|c| Entry::theme(&c.name, c.keywords(), section(c.dark), c.strip)),
    );
    (entries, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Ghostty theme file with Nord's colours on `background`.
    fn ghostty_theme(background: meltty_config::Rgb) -> String {
        let nord = meltty_config::builtin_theme("Nord").unwrap();
        let palette = nord
            .normal
            .to_array()
            .into_iter()
            .chain(nord.bright.to_array());
        let mut file = format!(
            "background = {background}\nforeground = {}\n",
            nord.foreground
        );
        for (i, c) in palette.enumerate() {
            file.push_str(&format!("palette = {i}={c}\n"));
        }
        file
    }

    #[test]
    fn theme_files_lead_their_section_of_the_theme_list() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("meltty.toml");
        let colors = Colors::default();
        let builtin = themes::choices().len();
        let (entries, current) = theme_entries(None, "Nord", &colors);
        assert_eq!((entries.len(), current.as_str()), (builtin, "Nord"));
        let (entries, _) = theme_entries(Some(&config), "Nord", &colors);
        assert_eq!(entries.len(), builtin, "no themes directory");
        let themes_dir = dir.path().join("themes");
        std::fs::create_dir(&themes_dir).unwrap();
        let nord = meltty_config::builtin_theme("Nord").unwrap();
        std::fs::write(themes_dir.join("Ember"), ghostty_theme(nord.background)).unwrap();
        std::fs::write(themes_dir.join("Broken.toml"), "nothing = 1").unwrap();
        let (entries, current) = theme_entries(Some(&config), "Ember", &colors);
        assert_eq!(entries.len(), builtin + 1, "the broken file left out");
        assert_eq!(entries[0].command, Command::Theme("Ember".into()));
        assert_eq!(entries[0].section, Some(Section::Dark));
        let mut palette = CommandPalette::themes(entries, Some(&current), true);
        palette.set_shown(12);
        let view = palette.view();
        let chosen = &view.rows[view.selected.unwrap()];
        assert_eq!(chosen.title, "Ember");
        // First under Dark.
        let dark = view.rows.iter().position(|r| r.header && r.title == "Dark");
        assert_eq!(dark.map(|i| i + 1), view.selected);
    }

    #[test]
    fn the_theme_in_effect_is_found_as_the_loader_finds_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let config = root.join("meltty.toml");
        let themes_dir = root.join("themes");
        std::fs::create_dir(&themes_dir).unwrap();
        let dark = meltty_config::Rgb::new(0x10, 0x20, 0x30);
        std::fs::write(themes_dir.join("Ember"), ghostty_theme(dark)).unwrap();
        // Named like a built-in theme: listed by its path.
        std::fs::write(themes_dir.join("Nord.conf"), ghostty_theme(dark)).unwrap();
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("Mine.conf"), ghostty_theme(dark)).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&themes_dir, root.join("link")).unwrap();
        let colors = Colors::default();
        let current = |active: &str| theme_entries(Some(&config), active, &colors).1;
        let ember = themes_dir.join("Ember");
        for active in [
            "Ember",
            "ember",
            "EMBER",
            ember.to_str().unwrap(),
            "themes/Ember",
            "./themes/Ember",
            "elsewhere/../themes/Ember",
            "link/Ember",
        ] {
            assert_eq!(current(active), "Ember", "{active}");
        }
        assert_eq!(current("themes/Nord.conf"), "themes/Nord.conf");
        // Built-in names come first, as they do for the loader.
        assert_eq!(current("Nord"), "Nord");
        assert_eq!(current("catppuccin-mocha"), "Catppuccin Mocha");
        // Listed nowhere: first under its appearance, in the colours in
        // effect, the one chosen and never previewed.
        let mine = elsewhere.join("Mine.conf");
        let mine = mine.to_str().unwrap();
        let light = Colors {
            background: meltty_config::Rgb::new(0xfa, 0xfa, 0xf0),
            ..Colors::default()
        };
        let (entries, current) = theme_entries(Some(&config), mine, &light);
        assert_eq!(current, mine);
        assert_eq!(entries[0].command, Command::Theme(mine.to_owned()));
        assert_eq!(entries[0].section, Some(Section::Light));
        assert_eq!(entries[0].swatch, Some(themes::strip(&light)));
        let palette = CommandPalette::themes(entries, Some(&current), true);
        assert_eq!(palette.selected().unwrap().title, mine);
        assert_eq!(palette.chosen_theme(), None);
        let (_, current) = theme_entries(Some(&config), "Gone", &colors);
        assert_eq!(current, "Gone", "a file that went away");
    }
}
