//! The context menu in a window (ADR 0008): opened by a right click
//! that is not the program's, or by `context_menu` at the cursor or the
//! selection, and a pane's menu by a right click on its title bar;
//! built by [`crate::menu::context`], drawn by meltty ([`DrawnMenu`])
//! or the system's on macOS, and the item chosen carried out here.
//!
//! An open menu is modal: it takes the keys, the pointer, the buttons
//! and the wheel until it closes (Escape, a click outside, the window
//! losing the focus or changing size).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use meltty_config::{Config, Platform, RunIn};
use meltty_input::{Key, KeyState, Modifiers, NamedKey};

use super::TermWindow;
use super::overlays::OverlayKey;
use crate::actions::Request;
use crate::app::Shared;
use crate::clipboard::Selection;
use crate::editor::{Edit, Editor};
use crate::find_all::Choices;
use crate::image_out;
use crate::input::keyboard::Keystroke;
use crate::input::mouse::{self, CellPos};
use crate::layout::LayoutCommand;
use crate::links;
use crate::menu::context::{self, ContextCommand, Env, Spot};
use crate::menu::drawn::{Anchor, DrawnMenu, Geometry, MenuKey, Outcome};
use crate::menu::modes::TermState;
use crate::menu::{Keys, Menu, MenuCommand};
use crate::paint::command_palette::PaletteColors;
use crate::paint::menu::MenuPaint;
use crate::pane::{Pane, PaneId, PaneLaunch, is_local_host};
use crate::platform;
use crate::prompts;

/// A menu meltty draws, open in a window.
#[derive(Debug)]
pub(crate) struct OpenMenu {
    /// The pane it is about: its items act on that pane.
    pane: PaneId,
    menu: DrawnMenu,
    /// It is the menus of the title row's menu button (not a context
    /// menu).
    bar: bool,
}

impl OpenMenu {
    /// What to draw of it.
    pub(super) fn paint(&self, config: &Config) -> MenuPaint<'_> {
        MenuPaint {
            menu: &self.menu,
            colors: PaletteColors::new(config),
        }
    }
}

impl TermWindow {
    /// Whether a menu is open (and has the keyboard).
    pub(super) fn menu_has_keyboard(&self) -> bool {
        self.overlays.menu.is_some()
    }

    /// Whether the menus of the menu button are open.
    pub(super) fn bar_menu_open(&self) -> bool {
        self.overlays.menu.as_ref().is_some_and(|open| open.bar)
    }

    /// Close the open menu, if any.
    pub(super) fn close_menu(&mut self) {
        if self.overlays.menu.take().is_some() {
            self.window.request_redraw();
        }
    }

    /// The window as a menu sees it.
    fn menu_geometry(&self) -> Geometry {
        let (width, height) = self.surface.size();
        let m = self.fonts.metrics();
        Geometry {
            size: (width as f32, height as f32),
            cell: (m.cell_width as f32, m.cell_height as f32),
            scale: self.fonts.system().scale_factor(),
        }
    }

    /// The context menu for `pos` of `pane`, opened at `at` (window
    /// pixels): a right click.
    pub(super) fn open_context_menu(
        &mut self,
        pane: PaneId,
        pos: CellPos,
        at: (f32, f32),
        shared: &Shared,
    ) {
        let Some(menu) = self.context_menu_for(pane, pos, shared) else {
            return;
        };
        self.show_menu(pane, menu, at);
    }

    /// The menu of `pane`'s title bar, opened at `at` (window pixels): a
    /// right click on it.
    pub(super) fn open_pane_menu(&mut self, pane: PaneId, at: (f32, f32), shared: &Shared) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let terminal = TermState::of(&p.term().lock());
        let editor = Editor::of(&shared.settings.config);
        let env = self.menu_env(p, terminal, editor, shared);
        let menu = context::pane_menu(&self.pane_bar_title(p), &env);
        self.show_menu(pane, menu, at);
    }

    /// `context_menu`: the context menu of the focused pane at its
    /// selection (its first cell), else at the cursor, opened below that
    /// cell.
    pub fn context_menu_at_cursor(&mut self, shared: &mut Shared) {
        if self.overlays.menu.is_some() {
            self.close_menu();
            return;
        }
        let pane = self.mux.focused_pane();
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let (col, row) = {
            let term = p.term().lock();
            let grid = term.grid();
            let top = grid.viewport_top_line();
            let rows = grid.rows() as u64;
            let in_view = |line: u64| line >= top && line < top + rows;
            match term.selection_range().filter(|r| in_view(r.start.line)) {
                Some(range) => (range.start.col, (range.start.line - top) as usize),
                None => {
                    let cursor = term.cursor();
                    let line = grid.screen_top_line() + cursor.row as u64;
                    if in_view(line) {
                        (cursor.col, (line - top) as usize)
                    } else {
                        (0, 0)
                    }
                }
            }
        };
        let config = &shared.settings.config;
        let layout = self.mux.active_tab().layout(&self.layout_params(config));
        let Some(rect) = layout.pane(pane).map(|p| p.content) else {
            return;
        };
        let m = self.fonts.metrics();
        let (cw, ch) = (m.cell_width, m.cell_height);
        let (col, row) = (col as u32, row as u32);
        let pos = CellPos {
            col,
            row,
            x: col * cw,
            y: row * ch + ch / 2,
        };
        let at = (
            (rect.x + (col * cw) as i32) as f32,
            (rect.y + ((row + 1) * ch) as i32) as f32,
        );
        if let Some(menu) = self.context_menu_for(pane, pos, shared) {
            self.show_menu(pane, menu, at);
        }
    }

    /// What the context menu of `pos` of `pane` holds.
    fn context_menu_for(&self, pane: PaneId, pos: CellPos, shared: &Shared) -> Option<Menu> {
        let p = self.panes.get(&pane)?;
        let cwd = p.current_dir();
        let home = meltty_config::path::home_dir();
        let host = meltty_pty::host_name();
        let local = |h: &str| is_local_host(Some(h), host.as_deref());
        let (target, terminal) = {
            let mut term = p.term().lock();
            let point = term.viewport_point(pos.col as usize, pos.row as usize);
            let spot = Spot {
                point,
                pixel: (pos.x as f32, pos.y as f32),
            };
            let target = context::detect(&mut term, spot, cwd.as_deref(), home.as_deref(), local);
            (target, TermState::of(&term))
        };
        let editor = Editor::of(&shared.settings.config);
        let env = self.menu_env(p, terminal, editor, shared);
        Some(context::context_menu(&target, &env))
    }

    /// What the context menu and the title bar's menu of `p` need besides
    /// what was clicked.
    fn menu_env<'a>(
        &self,
        p: &Pane,
        terminal: TermState,
        editor: Option<Editor>,
        shared: &'a Shared,
    ) -> Env<'a> {
        let config = &shared.settings.config;
        let tab = self.mux.active_tab();
        Env {
            keys: Keys {
                keybindings: &config.keybindings,
                platform: Platform::current(),
            },
            panes: tab.len(),
            tabs: self.mux.len(),
            windows: shared.windows,
            zoomed: tab.zoomed().is_some(),
            broadcasting: tab.is_broadcasting(),
            watch_activity: p.chrome.watch.watches_activity(),
            watch_silence: p.chrome.watch.watches_silence(),
            colors: crate::pane_title::color_choices(&config.colors).to_vec(),
            color: p
                .chrome
                .tab_color
                .map(|c| meltty_config::Rgb::new(c.r, c.g, c.b)),
            history: shared
                .clipboard
                .history()
                .entries()
                .take(context::PASTE_HISTORY_ITEMS)
                .cloned()
                .collect(),
            terminal,
            search_url: &config.context_menu.search_url,
            editor,
            actions: &config.context_menu.actions,
            menus: self.menus_without_button(shared),
            copy_mode: self.copy_mode_of(p.id()),
        }
    }

    /// The menu button's menus, for the end of the context menu, where
    /// the window has no menu bar (macOS) and no menu button to open them:
    /// on Linux with the window manager's title bar (`window.decorations
    /// = "full"`, the default), unless `window.menu_button` is off.
    pub(super) fn menus_without_button(&self, shared: &Shared) -> Option<Menu> {
        let config = &shared.settings.config;
        let button = self
            .row_layout(config)
            .is_some_and(|row| row.menu.is_some());
        let wanted = !platform::native_menus() && config.window.menu_button && !button;
        wanted.then(|| self.button_menu(shared))
    }

    /// Show `menu` about `pane` at `at` (window pixels): the system's
    /// menu on macOS, else one meltty draws.
    pub(super) fn show_menu(&mut self, pane: PaneId, menu: Menu, at: (f32, f32)) {
        if platform::native_menus() {
            self.close_palette();
            platform::popup_menu(&self.window, &menu, at, pane);
            // It keeps the release of the click that opened it.
            self.native_menu_took_mouse();
            return;
        }
        self.open_drawn_menu(pane, menu, Anchor::Point(at.0, at.1), false);
    }

    /// Draw `menu` about `pane` at `anchor`; `bar`: it is the menu
    /// button's.
    pub(super) fn open_drawn_menu(&mut self, pane: PaneId, menu: Menu, anchor: Anchor, bar: bool) {
        self.close_palette();
        let Some(drawn) = DrawnMenu::open(menu, anchor, self.menu_geometry()) else {
            log::info!("menu: the window is too small for it");
            return;
        };
        self.overlays.menu = Some(OpenMenu {
            pane,
            menu: drawn,
            bar,
        });
        self.window.request_redraw();
    }

    /// Before a frame: a menu whose pane is gone closes.
    pub(super) fn drop_stale_menu(&mut self) {
        if let Some(open) = &self.overlays.menu
            && !self.panes.contains_key(&open.pane)
        {
            self.overlays.menu = None;
        }
    }

    /// A key while a menu is open: its own keys, the first letters of
    /// its items; a key with Ctrl or Super closes it and goes to the
    /// keybindings; the rest does nothing.
    pub(super) fn menu_key(&mut self, stroke: &Keystroke, shared: &mut Shared) -> OverlayKey {
        let key = &stroke.key;
        if key.state == KeyState::Release {
            return OverlayKey::Handled(None);
        }
        let raw = self.mouse_mods() | key.mods;
        let menu_key = match &key.key {
            Key::Named(NamedKey::ArrowUp) => MenuKey::Up,
            Key::Named(NamedKey::ArrowDown) => MenuKey::Down,
            Key::Named(NamedKey::ArrowLeft) => MenuKey::Left,
            Key::Named(NamedKey::ArrowRight) => MenuKey::Right,
            Key::Named(NamedKey::Home | NamedKey::PageUp) => MenuKey::Home,
            Key::Named(NamedKey::End | NamedKey::PageDown) => MenuKey::End,
            Key::Named(NamedKey::Enter) | Key::Char(' ') => MenuKey::Enter,
            Key::Named(NamedKey::Escape) => MenuKey::Escape,
            _ if raw.intersects(Modifiers::CTRL | Modifiers::SUPER) => {
                self.close_menu();
                return OverlayKey::BindingsOnly;
            }
            Key::Char(c) => MenuKey::Char(*c),
            _ => return OverlayKey::Handled(None),
        };
        let Some(open) = &mut self.overlays.menu else {
            return OverlayKey::Pass;
        };
        let outcome = open.menu.key(menu_key);
        OverlayKey::Handled(self.menu_outcome(outcome, shared))
    }

    /// The pointer moved to `(x, y)`. Returns whether a menu is open
    /// (and nothing below hovers).
    pub(super) fn menu_pointer(&mut self, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.menu else {
            return false;
        };
        if open.menu.pointer_moved(x, y) == Outcome::Changed {
            self.window.request_redraw();
        }
        true
    }

    /// A button pressed or released at `(x, y)` while a menu is open; a
    /// press outside its boxes closes it and does nothing else (the
    /// selection stays). `None` without a menu, else what the item
    /// chosen asks of the application.
    pub(super) fn menu_button(
        &mut self,
        pressed: bool,
        button: winit::event::MouseButton,
        (x, y): (f32, f32),
        shared: &mut Shared,
    ) -> Option<Option<Request>> {
        let open = self.overlays.menu.as_mut()?;
        let outcome = if pressed {
            open.menu.press(x, y)
        } else {
            open.menu.release(x, y)
        };
        // The panes see neither the press nor the release.
        if let Some(button) = mouse::button(button) {
            self.release_held(button, pressed);
        }
        Some(self.menu_outcome(outcome, shared))
    }

    /// The wheel turned `lines` over `(x, y)`. Returns whether a menu is
    /// open (and took it).
    pub(super) fn menu_wheel(&mut self, lines: i32, x: f32, y: f32) -> bool {
        let Some(open) = &mut self.overlays.menu else {
            return false;
        };
        if lines != 0 && open.menu.scroll(x, y, lines) == Outcome::Changed {
            self.window.request_redraw();
        }
        true
    }

    fn menu_outcome(&mut self, outcome: Outcome, shared: &mut Shared) -> Option<Request> {
        match outcome {
            Outcome::Unchanged => None,
            Outcome::Changed => {
                self.window.request_redraw();
                None
            }
            Outcome::Closed => {
                self.close_menu();
                None
            }
            Outcome::Chosen(command) => {
                let pane = self.overlays.menu.take().map(|open| open.pane);
                self.window.request_redraw();
                self.run_menu_command(pane, command, shared)
            }
        }
    }

    /// Carry out `command` of a menu about `pane` (focused first). With
    /// `pane` gone (its program exited while a native menu was open),
    /// only what concerns the application runs: the rest would act on
    /// whatever pane has the focus now.
    pub fn run_menu_command(
        &mut self,
        pane: Option<PaneId>,
        command: MenuCommand,
        shared: &mut Shared,
    ) -> Option<Request> {
        if let Some(pane) = pane {
            if !self.panes.contains_key(&pane) {
                if !command.is_app_level() {
                    log::info!("menu: {pane} is gone, not running {command:?}");
                    return None;
                }
            } else if pane != self.mux.focused_pane() && self.mux.focus_pane(pane).is_ok() {
                self.relayout();
            }
        }
        log::debug!("menu → {command:?}");
        match command {
            MenuCommand::Action(action) => return self.perform(&action, shared),
            MenuCommand::Mode(mode) => {
                // As if the program had turned it off.
                self.update_focused(shared, |term| term.advance(mode.off_sequence()));
            }
            MenuCommand::KeyboardShortcuts => return Some(Request::OpenKeybindings),
            // The system's own items (macOS) are not in drawn menus.
            MenuCommand::Standard(_) => {}
            MenuCommand::Context(command) => return self.run_context_command(command, shared),
        }
        None
    }

    fn run_context_command(
        &mut self,
        command: ContextCommand,
        shared: &mut Shared,
    ) -> Option<Request> {
        use ContextCommand as C;
        match command {
            C::OpenLink(target) => open(&target),
            C::Copy(text) => shared.clipboard.set_text(Selection::Clipboard, &text),
            C::Open(path) => open(&links::Target::Open(path)),
            C::Reveal(path) => open(&links::Target::Reveal(path)),
            C::Split(argv, cwd) => {
                let launch = PaneLaunch {
                    command: Some(argv),
                    cwd,
                };
                return self.split_with(launch, shared).0;
            }
            C::Run(argv, cwd, run_in) => {
                let cwd = cwd.filter(|dir| dir.is_dir());
                match run_in {
                    RunIn::Background => run_in_background(&argv, cwd.as_deref()),
                    RunIn::Split => {
                        let launch = PaneLaunch {
                            command: Some(argv),
                            cwd,
                        };
                        return self.split_with(launch, shared).0;
                    }
                    RunIn::Tab => {
                        let launch = PaneLaunch {
                            command: Some(argv),
                            cwd,
                        };
                        return self
                            .run_layout_with(LayoutCommand::NewTab, Some(launch), shared)
                            .0;
                    }
                }
            }
            C::SplitHere(dir) => return self.split_with(shell_in(Some(dir)), shared).0,
            C::TabHere(dir) => {
                return self
                    .run_layout_with(LayoutCommand::NewTab, Some(shell_in(Some(dir))), shared)
                    .0;
            }
            C::TypeInSplit(line, cwd) => {
                if !context::is_one_line(&line) {
                    return None;
                }
                let (request, spawned) = self.split_with(shell_in(cwd), shared);
                if let Some(p) = spawned.and_then(|pane| self.panes.get(&pane)) {
                    // Typed ahead: the shell reads it once it is ready.
                    p.write(format!("{line}\r"));
                }
                return request;
            }
            C::CopyImage(key) => {
                if let Some(image) = self.image_png(key) {
                    let size = (image.pixels.width, image.pixels.height);
                    shared
                        .clipboard
                        .set_image(size, &image.pixels.rgba, &image.png);
                }
            }
            C::SaveImage(key) => {
                if let Some(PngImage { png, .. }) = self.image_png(key) {
                    let name = image_out::file_name(crate::snapshot_mode::unix_now());
                    if let Some(notice) = platform::save_image_as(&self.window, &name, png) {
                        self.show_notice(notice);
                    }
                }
            }
            C::OpenImage(key) => {
                if let Some(PngImage { png, .. }) = self.image_png(key) {
                    let name = image_out::file_name(crate::snapshot_mode::unix_now());
                    let written = platform::cache_dir()
                        .ok_or_else(|| std::io::Error::other("no cache directory"))
                        .and_then(|cache| image_out::viewer_file(&cache, &name, &png));
                    match written {
                        Ok(path) => open(&links::Target::Open(path)),
                        Err(e) => log::warn!("cannot write the image for the viewer: {e}"),
                    }
                }
            }
            C::CopyOutput(line) => {
                if let Some(text) = self.command_block_text(line, false) {
                    shared.clipboard.set_text(Selection::Clipboard, &text);
                }
            }
            C::CopyCommandAndOutput(line) => {
                if let Some(text) = self.command_block_text(line, true) {
                    shared.clipboard.set_text(Selection::Clipboard, &text);
                }
            }
            C::SelectOutput(line) => self.update_focused(shared, |term| {
                let range = term
                    .command_at(line)
                    .cloned()
                    .and_then(|c| term.command_output(&c));
                if let Some(range) = range {
                    term.select(meltty_term::SelectionType::Simple, range.start, range.end);
                    term.reveal_line(range.start.line);
                }
            }),
            C::SearchWeb(url) => {
                if let Err(e) = platform::open_url(&url) {
                    log::warn!("cannot open {url}: {e}");
                }
            }
            C::FindInAllPanes(query) => {
                // Closed first: the request opens one that is closed and
                // closes one that is open.
                self.close_find_all();
                Choices::remember_text(query);
                return Some(Request::FindInAllPanes);
            }
            C::Paste(text) => {
                shared.clipboard.record_paste(&text);
                self.paste_text(&text, shared);
            }
            C::PaneColor(color) => {
                let pane = self.mux.focused_pane();
                self.set_pane_color(pane, color.map(crate::config::term_rgb));
            }
            C::CopyModeYank => self.yank(shared),
        }
        None
    }

    /// A split of the focused pane running `launch`; also the pane
    /// spawned, if it was.
    pub(super) fn split_with(
        &mut self,
        launch: PaneLaunch,
        shared: &mut Shared,
    ) -> (Option<Request>, Option<PaneId>) {
        let direction = meltty_mux::Direction::Right;
        self.run_layout_with(LayoutCommand::Split(direction), Some(launch), shared)
    }

    /// Run `edit` (an editor opening a file): in the background if the
    /// editor has a window, else in a split, in `dir`.
    pub(super) fn run_edit(&mut self, edit: Edit, dir: Option<PathBuf>, shared: &mut Shared) {
        if edit.windowed {
            run_in_background(&edit.argv, dir.as_deref());
        } else {
            let launch = PaneLaunch {
                command: Some(edit.argv),
                cwd: dir,
            };
            // Nothing to quit or open elsewhere comes of a split.
            let _ = self.split_with(launch, shared);
        }
    }

    /// The focused pane's image `key`, and as PNG.
    fn image_png(&self, key: u64) -> Option<PngImage> {
        let pixels = self.focused_pane()?.term().lock().image_pixels(key)?;
        let png = image_out::png(pixels.width, pixels.height, &pixels.rgba);
        if png.is_none() {
            log::warn!("image {key}: cannot encode it as PNG");
        }
        Some(PngImage { png: png?, pixels })
    }

    /// The output of the focused pane's command whose block holds
    /// `line`, after its command line when `with_command`.
    fn command_block_text(&self, line: u64, with_command: bool) -> Option<String> {
        let term = self.focused_pane()?.term().lock();
        let command = term.command_at(line)?.clone();
        let range = term.command_output(&command)?;
        let mut output = term.text_between(range.start, range.end);
        if output.len() > prompts::MAX_OUTPUT_TEXT {
            let mut end = prompts::MAX_OUTPUT_TEXT;
            while !output.is_char_boundary(end) {
                end -= 1;
            }
            output.truncate(end);
        }
        if !with_command {
            return Some(output);
        }
        let mut text = term.command_text(&command).unwrap_or_default();
        text.push('\n');
        text.push_str(&output);
        Some(text)
    }
}

/// An image's pixels and the same as PNG.
struct PngImage {
    pixels: meltty_term::graphics::ImagePixels,
    png: Vec<u8>,
}

/// A shell in `cwd`.
fn shell_in(cwd: Option<PathBuf>) -> PaneLaunch {
    PaneLaunch { command: None, cwd }
}

/// Run `argv` without a terminal in `cwd`, its output dropped, never
/// through a shell.
pub(super) fn run_in_background(argv: &[OsString], cwd: Option<&Path>) {
    let Some((program, args)) = argv.split_first() else {
        return;
    };
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    log::debug!("context menu: running {argv:?}");
    if let Err(e) = platform::spawn_reaped(&mut command) {
        log::warn!("cannot run {program:?}: {e}");
    }
}

fn open(target: &links::Target) {
    log::debug!("opening {target:?}");
    if let Err(e) = links::open(target) {
        log::warn!("cannot open {target:?}: {e}");
    }
}
