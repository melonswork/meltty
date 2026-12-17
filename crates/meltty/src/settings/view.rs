//! The settings window's contents, laid out like Zed's: a sidebar with a
//! search field and the pages, and the page itself, a column of rows with
//! a title and a dimmed description on the left and the control on the
//! right, under section headers.
//!
//! The view is immediate mode: every frame lays out and draws everything
//! from the [`Model`] and the view's own state (page, search, scroll,
//! focus, the field being edited, an open popup), recording where each
//! control is; input is matched against the last frame's layout. It knows
//! nothing about windows: the window glue (and the headless snapshot mode)
//! feeds it pointer, key and text input and draws its [`Canvas`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

use meltty_config::options::{OptionInfo, OptionKind, Page, options};
use meltty_config::{Action, Appearance, Config, LoadedConfig, Platform, format_combo};
use meltty_input::{Key, KeyCombo, KeyEvent, KeyState, Modifiers, NamedKey};
use meltty_render::{AtlasReset, Color, Rect, Renderer};

use super::draw::{Canvas, Palette, TextOpts, TextStyle, UiFont, color, mix};
use super::keymap::{self, KeymapRow, RecordKey, Recorder};
use super::model::{Change, Model};
use super::rows::{self, Item};
use super::text_field::{ClipboardAccess, FieldKey, TextField};
use super::themes::{self, ThemeChoice};
use super::widgets::{CONTROL_H, FieldLayout, Painter, RADIUS, State, wrap};
use crate::command_palette::query::Query;
use crate::config;
use crate::tabs::title::shortcut_label;

/// Width of the sidebar, logical pixels.
const SIDEBAR_W: f32 = 224.0;
/// Height of a sidebar entry.
const ITEM_H: f32 = 30.0;
/// Space left and right of the page.
const PAGE_PAD_X: f32 = 40.0;
/// The widest a page gets.
const PAGE_MAX_W: f32 = 760.0;
/// Space above and below a row's text.
const ROW_PAD_Y: f32 = 12.0;
/// The lowest a row gets.
const ROW_MIN_H: f32 = 56.0;
/// Space between the text of a row and its control.
const GAP: f32 = 16.0;
/// A second click within this time is a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Pixels per wheel line, logical.
const WHEEL_LINE: f32 = 48.0;
/// How fast smooth scrolling catches up (time constant).
const SCROLL_EASE: f32 = 0.07;
/// Lines of description shown at most.
const MAX_DESCRIPTION_LINES: usize = 3;
/// Rows a popup list shows at most.
const POPUP_ROWS: usize = 10;
/// Most lines of the broken-file banner's message.
const BANNER_LINES: usize = 3;
/// Most lines of the note a popup shows instead of its list.
const NOTE_LINES: usize = 4;

/// What the window glue must do after an input.
#[derive(Debug)]
pub enum Effect {
    /// The config file was written: apply it (to every window).
    Apply(Box<LoadedConfig>),
    /// Open the config file in the editor.
    OpenConfigFile,
    /// Close the settings window.
    Close,
    /// Run an application action (new window, quit …).
    Perform(Action),
    /// Show this configuration in the terminal windows without writing
    /// it (a theme under the pointer or the highlight); `None`: back to
    /// the one in effect.
    Preview(Option<Box<Config>>),
}

/// Something on screen input can reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// The search field of the sidebar.
    Search,
    /// The list of pages (a focus stop: arrows change the page).
    Pages,
    /// A page in the sidebar.
    Page(Page),
    /// "Edit in meltty.toml" (the config file's name), in the sidebar
    /// or the banner.
    EditFile,
    /// The control of an option row (switch, dropdown, picker, recorder).
    Control(usize),
    /// The text field of an option row.
    Field(usize),
    /// A stepper's up button.
    StepUp(usize),
    /// A stepper's down button.
    StepDown(usize),
    /// A colour row's swatch (opens the palette).
    Swatch(usize),
    /// A row's reset button.
    Reset(usize),
    /// "Edit in meltty.toml" (the config file's name) of a table row.
    RowEdit(usize),
    /// The open popup, outside its entries (takes clicks and the wheel).
    Popup,
    /// An entry of the open popup.
    PopupItem(usize),
    /// The search field of the open popup.
    PopupSearch,
    /// The keybinding editor's search field.
    KeymapSearch,
    /// A key combo of an action (row, combo index).
    Chip(usize, usize),
    /// The remove button of a combo.
    ChipRemove(usize, usize),
    /// Add a combo to an action.
    ChipAdd(usize),
    /// Give an action its default combos back.
    KeymapReset(usize),
}

impl Target {
    /// The option row the target belongs to.
    fn option(self) -> Option<usize> {
        match self {
            Target::Control(i)
            | Target::Field(i)
            | Target::StepUp(i)
            | Target::StepDown(i)
            | Target::Swatch(i)
            | Target::Reset(i)
            | Target::RowEdit(i) => Some(i),
            _ => None,
        }
    }

    fn is_text(self) -> bool {
        matches!(
            self,
            Target::Search | Target::Field(_) | Target::PopupSearch | Target::KeymapSearch
        )
    }
}

/// A field being edited.
#[derive(Debug, Clone)]
struct Editing {
    option: usize,
    field: TextField,
    /// The text when editing started (or was last written).
    original: String,
    scroll: f32,
}

/// What a popup offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupKind {
    Choice,
    Font,
    Color,
    /// The theme picker: light and dark sections, families grouped, a
    /// swatch strip per theme.
    Theme,
}

impl PopupKind {
    /// Whether the popup has a search field (which typing goes to).
    fn searchable(self) -> bool {
        matches!(self, PopupKind::Font | PopupKind::Theme)
    }
}

/// An open popup list (or palette) under an option's control.
#[derive(Debug, Clone)]
struct Popup {
    option: usize,
    kind: PopupKind,
    highlight: usize,
    search: TextField,
    search_scroll: f32,
    scroll: usize,
    anchor: Rect,
    /// Where the popup was drawn last.
    rect: Rect,
}

/// One entry of a popup.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    label: String,
    value: Option<toml::Value>,
    swatch: Option<Color>,
    checked: bool,
    style: EntryStyle,
    /// A theme's colours (see [`ThemeChoice::strip`]).
    strip: Option<[Color; 8]>,
}

/// How an entry of a popup is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryStyle {
    /// A choice.
    Item,
    /// A choice within a group, indented.
    Variant,
    /// A section header (Light, Dark): not a choice.
    Section,
    /// A group header (a theme family): not a choice.
    Group,
}

impl Entry {
    fn selectable(&self) -> bool {
        matches!(self.style, EntryStyle::Item | EntryStyle::Variant)
    }

    fn header(label: &str, style: EntryStyle) -> Entry {
        Entry {
            label: label.to_owned(),
            value: None,
            swatch: None,
            checked: false,
            style,
            strip: None,
        }
    }
}

/// The selectable entry nearest `at` going `by` entries (then on in the
/// same direction, else back), or `at`.
fn step_selectable(entries: &[Entry], at: usize, by: isize) -> usize {
    let n = entries.len() as isize;
    if n == 0 {
        return 0;
    }
    let target = (at as isize + by).clamp(0, n - 1);
    let dir = if by < 0 { -1 } else { 1 };
    for d in [dir, -dir] {
        let mut i = target;
        while (0..n).contains(&i) {
            if entries[i as usize].selectable() {
                return i as usize;
            }
            i += d;
        }
    }
    at
}

/// What a combo is being recorded for.
#[derive(Debug, Clone, PartialEq)]
enum Recording {
    /// The global hotkey option (its row).
    Hotkey(usize, Recorder),
    /// An action of the keybinding editor (its row).
    Binding(usize, Recorder),
}

impl Recording {
    fn recorder(&mut self) -> &mut Recorder {
        match self {
            Recording::Hotkey(_, r) | Recording::Binding(_, r) => r,
        }
    }
}

/// Smooth scrolling of the page.
#[derive(Debug, Clone, Copy, Default)]
struct Scroll {
    current: f32,
    target: f32,
    max: f32,
}

impl Scroll {
    fn by(&mut self, delta: f32) {
        self.target = (self.target + delta).clamp(0.0, self.max);
    }

    fn jump(&mut self, to: f32) {
        self.target = to.clamp(0.0, self.max);
        self.current = self.target;
    }

    fn step(&mut self, dt: f32) -> bool {
        self.target = self.target.clamp(0.0, self.max);
        let diff = self.target - self.current;
        if diff.abs() < 0.5 {
            self.current = self.target;
            return false;
        }
        let k = 1.0 - (-dt / SCROLL_EASE).exp();
        self.current += diff * k.clamp(0.05, 1.0);
        true
    }
}

/// Where something was drawn.
#[derive(Debug, Clone, Copy)]
struct Hit {
    target: Target,
    rect: Rect,
}

/// The settings window's state.
pub struct SettingsView {
    model: Model,
    /// The config file's name, for "Edit in meltty.toml".
    file_name: String,
    /// Its path, with `~` for the home directory, shown in the sidebar.
    file_shown: Option<String>,
    page: Page,
    search: TextField,
    search_scroll: f32,
    keymap_search: TextField,
    keymap_search_scroll: f32,
    scroll: Scroll,
    focus: Option<Target>,
    hover: Option<Target>,
    pressed: Option<Target>,
    pointer: Option<(f32, f32)>,
    modifiers: Modifiers,
    editing: Option<Editing>,
    popup: Option<Popup>,
    /// The theme option and value the terminal windows preview.
    previewing: Option<(usize, Option<toml::Value>)>,
    /// The theme files the theme picker offers, read when it opens.
    theme_files: Vec<ThemeChoice>,
    recording: Option<Recording>,
    /// Typed values the field cannot take, by option.
    errors: HashMap<usize, String>,
    /// Why the last keybinding change failed.
    keymap_error: Option<String>,
    families: Option<Vec<String>>,
    // The last frame's layout.
    hits: Vec<Hit>,
    focus_rects: Vec<(Target, Rect)>,
    fields: Vec<(Target, FieldLayout)>,
    content: Rect,
    last_click: Option<(Instant, Target, u32)>,
    last_frame: Option<Instant>,
    keymap_rows: Vec<KeymapRow>,
    /// Physical pixels per logical pixel, of the last frame.
    scale: f32,
    /// Where the caret is, for the input method.
    pub ime_area: Option<Rect>,
    /// Something changed: draw again.
    pub dirty: bool,
}

impl std::fmt::Debug for SettingsView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsView")
            .field("page", &self.page)
            .field("focus", &self.focus)
            .finish_non_exhaustive()
    }
}

impl SettingsView {
    /// A view of `model` showing `page`.
    pub fn new(model: Model, page: Page) -> SettingsView {
        let keymap_rows = keymap::rows(model.config(), model.platform());
        let path = model.path();
        let file_name = path.and_then(|p| p.file_name()).map_or_else(
            || "meltty.toml".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        let file_shown = path.map(|p| config::shown_path(p));
        SettingsView {
            model,
            file_name,
            file_shown,
            page,
            search: TextField::default(),
            search_scroll: 0.0,
            keymap_search: TextField::default(),
            keymap_search_scroll: 0.0,
            scroll: Scroll::default(),
            focus: None,
            hover: None,
            pressed: None,
            pointer: None,
            modifiers: Modifiers::empty(),
            editing: None,
            popup: None,
            previewing: None,
            theme_files: Vec::new(),
            recording: None,
            errors: HashMap::new(),
            keymap_error: None,
            families: None,
            hits: Vec::new(),
            focus_rects: Vec::new(),
            fields: Vec::new(),
            content: Rect::default(),
            last_click: None,
            last_frame: None,
            keymap_rows,
            scale: 1.0,
            ime_area: None,
            dirty: true,
        }
    }

    /// The page shown.
    pub fn page(&self) -> Page {
        self.page
    }

    /// The model.
    pub fn model(&self) -> &Model {
        &self.model
    }

    /// What has the keyboard focus.
    pub fn focus(&self) -> Option<Target> {
        self.focus
    }

    /// Whether the pointer is over a text field (an I-beam pointer).
    pub fn hovering_text(&self) -> bool {
        self.hover.is_some_and(Target::is_text)
    }

    /// The text in the sidebar's search field.
    pub fn query(&self) -> &str {
        self.search.text()
    }

    /// Where `target` was drawn in the last frame (physical pixels), if
    /// it was: what tests and scripts click.
    pub fn target_rect(&self, target: Target) -> Option<Rect> {
        self.hits
            .iter()
            .rev()
            .find(|h| h.target == target)
            .map(|h| h.rect)
    }

    /// The keybinding editor's row of `action`.
    pub fn action_row(&self, action: &Action) -> Option<usize> {
        self.keymap_rows.iter().position(|r| r.action == *action)
    }

    /// The system's light or dark appearance is `appearance` (shown from
    /// the next [`refresh`](Self::refresh)).
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.model.set_appearance(appearance);
    }

    /// Show a configuration that was just loaded and applied (by this
    /// window or an edit of the file elsewhere). It replaces a theme
    /// preview in the terminal windows; the next input shows that again.
    pub fn refresh(&mut self, config: &Config) {
        self.show_config(config);
        self.previewing = None;
    }

    /// The file changed but cannot be loaded: show why, with `config`
    /// still in effect. A theme preview goes on.
    pub fn reread(&mut self, config: &Config) {
        self.show_config(config);
    }

    /// The system's light or dark appearance is now `appearance`, with
    /// `config` in effect (the configuration under a theme preview, which
    /// goes on). An open theme list previews against the new appearance:
    /// the [`Effect::Preview`] that changes, if one does.
    pub fn set_system_appearance(
        &mut self,
        appearance: Appearance,
        config: &Config,
    ) -> Option<Effect> {
        self.model.set_appearance(appearance);
        self.show_config(config);
        self.take_preview()
    }

    fn show_config(&mut self, config: &Config) {
        self.model.refresh(config);
        self.keymap_rows = keymap::rows(config, self.model.platform());
        self.dirty = true;
    }

    /// The installed monospace families, for the font picker (measured
    /// once).
    pub fn set_families(&mut self, families: Vec<String>) {
        // The font list opened before they arrived, with only the family
        // in use: highlight that same entry in the whole list, in view.
        let highlighted = self
            .popup
            .as_ref()
            .filter(|p| p.kind == PopupKind::Font)
            .and_then(|p| self.entries(p).into_iter().nth(p.highlight))
            .map(|e| e.value);
        self.families = Some(families);
        if let Some(value) = highlighted
            && let Some(popup) = &self.popup
        {
            let entries = self.entries(popup);
            let at = entries
                .iter()
                .position(|e| e.selectable() && e.value == value)
                .or_else(|| entries.iter().position(|e| e.checked))
                .unwrap_or_else(|| step_selectable(&entries, 0, 0));
            if let Some(popup) = &mut self.popup {
                popup.highlight = at;
                popup.scroll = at.saturating_sub(POPUP_ROWS / 2);
            }
        }
        self.dirty = true;
    }

    /// The label of the open popup's highlighted entry.
    pub fn popup_highlight(&self) -> Option<String> {
        let popup = self.popup.as_ref()?;
        self.entries(popup)
            .into_iter()
            .nth(popup.highlight)
            .map(|e| e.label)
    }

    /// Whether the font picker still needs the families.
    pub fn wants_families(&self) -> bool {
        self.families.is_none()
            && self
                .popup
                .as_ref()
                .is_some_and(|p| p.kind == PopupKind::Font)
    }

    /// Whether the page is still scrolling into place.
    pub fn animating(&self) -> bool {
        (self.scroll.target - self.scroll.current).abs() >= 0.5
    }

    /// Stop animations (headless snapshots).
    pub fn settle(&mut self) {
        self.scroll.current = self.scroll.target;
    }

    /// Write what was typed in the field being edited (the window closes
    /// or loses the focus). A field is written only then, on Enter and
    /// when it is left, never while typing: a value typed halfway (`2` on
    /// the way to `20000` scrollback lines) would be applied, and could
    /// drop the scrollback or the images of every pane.
    pub fn flush(&mut self) -> Vec<Effect> {
        let mut out = Vec::new();
        self.commit_field(&mut out);
        out
    }

    // ------------------------------------------------------------ input

    /// The pointer moved to `(x, y)`, physical pixels.
    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
        let hover = self.hit(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
        // Dragging a selection.
        if let Some(target) = self.pressed.filter(|t| t.is_text())
            && let Some(at) = self.field_offset(target, x)
            && let Some(field) = self.field_mut(target)
        {
            field.drag(at);
            self.dirty = true;
        }
    }

    /// The pointer left the window.
    pub fn pointer_left(&mut self) {
        self.pointer = None;
        if self.hover.take().is_some() {
            self.dirty = true;
        }
    }

    /// The modifiers held changed.
    pub fn set_modifiers(&mut self, mods: Modifiers) {
        self.modifiers = mods;
    }

    /// The main mouse button went down (`true`) or up.
    pub fn mouse_button(&mut self, down: bool, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        if !down {
            self.pressed = None;
            return out;
        }
        self.dirty = true;
        let Some((x, y)) = self.pointer else {
            return out;
        };
        let target = self.hit(x, y);
        let count = match (self.last_click, target) {
            (Some((t, last, n)), Some(target)) if last == target && now - t < DOUBLE_CLICK => n + 1,
            _ => 1,
        };
        self.last_click = target.map(|t| (now, t, count));
        self.pressed = target;
        // A click outside the popup closes it.
        let in_popup = matches!(
            target,
            Some(Target::Popup | Target::PopupItem(_) | Target::PopupSearch)
        );
        if self.popup.is_some() && !in_popup {
            self.popup = None;
            if target
                .and_then(Target::option)
                .is_some_and(|i| self.popup_option() == Some(i))
            {
                return out;
            }
        }
        if self.recording.is_some() {
            // A click elsewhere stops recording.
            self.recording = None;
        }
        let Some(target) = target else {
            self.set_focus(None, now, &mut out);
            return out;
        };
        self.click(target, x, count, now, &mut out);
        out
    }

    /// Wheel or trackpad scrolling by `(dx, dy)`: lines, or physical
    /// pixels with `pixels`. Positive `dy` scrolls up.
    pub fn wheel(&mut self, dy: f32, pixels: bool, scale: f32) {
        let delta = if pixels {
            -dy
        } else {
            -dy * WHEEL_LINE * scale
        };
        if let Some(popup) = &mut self.popup
            && self
                .pointer
                .is_some_and(|(x, y)| contains(popup.rect, x, y))
        {
            let rows = (delta / (ITEM_H * scale)).round() as i64;
            let rows = if rows == 0 {
                delta.signum() as i64
            } else {
                rows
            };
            popup.scroll = (popup.scroll as i64 + rows).max(0) as usize;
            self.dirty = true;
            return;
        }
        if pixels {
            self.scroll.jump(self.scroll.target + delta);
        } else {
            self.scroll.by(delta);
        }
        self.dirty = true;
    }

    /// A key, with the clipboard for the text fields. `mac` picks the
    /// macOS conventions.
    pub fn key(
        &mut self,
        key: &KeyEvent,
        clipboard: &mut dyn ClipboardAccess,
        now: Instant,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if key.state == KeyState::Release {
            return out;
        }
        self.dirty = true;
        let mac = self.model.platform() == Platform::MacOs;
        if self.recording.is_some() {
            self.record_key(key, &mut out);
            return out;
        }
        if self.popup.is_some() && self.popup_key(key, clipboard, &mut out) {
            return out;
        }
        // The focused text field first: it takes cmd+a, cmd+c …
        if let Some(target) = self.focus.filter(|t| t.is_text())
            && let Some(field) = self.field_mut(target)
        {
            match field.key(key, mac, clipboard) {
                FieldKey::Edited => {
                    self.edited(target);
                    return out;
                }
                FieldKey::Moved => return out,
                FieldKey::Submit => {
                    if let Target::Field(_) = target {
                        self.commit_field(&mut out);
                    }
                    return out;
                }
                FieldKey::Cancel => {
                    self.cancel_field(target);
                    return out;
                }
                FieldKey::NotMine => {}
            }
        }
        if self.window_key(key, &mut out) {
            return out;
        }
        let mods = key.mods.bindable();
        let plain = mods.is_empty();
        match key.key {
            Key::Named(NamedKey::Tab) if (mods - Modifiers::SHIFT).is_empty() => {
                self.move_focus(!mods.contains(Modifiers::SHIFT), now, &mut out);
            }
            Key::Named(NamedKey::Escape) if plain => {
                if !self.search.text().is_empty() {
                    self.search.set_text("");
                    self.scroll.jump(0.0);
                } else {
                    self.set_focus(None, now, &mut out);
                }
            }
            Key::Named(NamedKey::Enter) | Key::Char(' ') if plain => {
                if let Some(target) = self.focus {
                    self.activate(target, now, &mut out);
                }
            }
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) if plain => {
                let up = key.key == Key::Named(NamedKey::ArrowUp);
                self.arrow(up, now, &mut out);
            }
            Key::Named(NamedKey::Backspace | NamedKey::Delete) if plain => {
                if let Some(Target::Chip(row, n)) = self.focus {
                    self.unbind(row, n, &mut out);
                }
            }
            Key::Named(NamedKey::PageUp) => self.scroll.by(-self.content.height * 0.9),
            Key::Named(NamedKey::PageDown) => self.scroll.by(self.content.height * 0.9),
            Key::Named(NamedKey::Home) if plain => self.scroll.by(-f32::MAX / 4.0),
            Key::Named(NamedKey::End) if plain => self.scroll.by(f32::MAX / 4.0),
            _ => {
                // Typing with nothing focused searches.
                let typed = key
                    .text
                    .as_deref()
                    .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
                if let Some(text) = typed
                    && (mods - Modifiers::SHIFT).is_empty()
                    && self.focus.is_none_or(|t| !t.is_text())
                {
                    let target = if self.page == Page::Keybindings {
                        Target::KeymapSearch
                    } else {
                        Target::Search
                    };
                    self.set_focus(Some(target), now, &mut out);
                    if let Some(field) = self.field_mut(target) {
                        field.insert(text);
                    }
                    self.edited(target);
                }
            }
        }
        out
    }

    /// Text an input method committed.
    pub fn text(&mut self, text: &str) {
        let Some(target) = self.focus.filter(|t| t.is_text()) else {
            return;
        };
        if let Some(field) = self.field_mut(target) {
            field.insert(text);
            self.edited(target);
        }
    }

    /// Text an input method is composing (`None`: done).
    pub fn preedit(&mut self, text: Option<&str>) {
        if let Some(target) = self.focus.filter(|t| t.is_text())
            && let Some(field) = self.field_mut(target)
        {
            field.set_preedit(text);
            self.dirty = true;
        }
    }

    /// Whether a text field has the keyboard (the input method is on).
    pub fn wants_text(&self) -> bool {
        self.recording.is_none() && self.focus.is_some_and(Target::is_text)
    }

    /// Show `page`.
    pub fn show_page(&mut self, page: Page, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        self.leave_field(now, &mut out);
        self.page = page;
        self.search.set_text("");
        self.popup = None;
        self.recording = None;
        self.scroll.jump(0.0);
        self.dirty = true;
        out
    }

    /// Keys the window handles itself: closing, searching, and actions
    /// that belong to the application.
    fn window_key(&mut self, key: &KeyEvent, out: &mut Vec<Effect>) -> bool {
        let mac = self.model.platform() == Platform::MacOs;
        let mods = key.mods.bindable();
        let close = if mac {
            mods == Modifiers::SUPER && key.key == Key::Char('w')
        } else {
            mods == Modifiers::CTRL | Modifiers::SHIFT && key.key == Key::Char('w')
        };
        if close {
            out.push(Effect::Close);
            return true;
        }
        let Some(binding) = self.model.config().keybindings.lookup(key) else {
            return false;
        };
        match &binding.action {
            Action::ClosePane | Action::CloseTab | Action::CloseWindow => out.push(Effect::Close),
            Action::Find => self.focus_search(Instant::now(), out),
            Action::OpenConfigFile => out.push(Effect::OpenConfigFile),
            Action::NewWindow
            | Action::Quit
            | Action::Hide
            | Action::HideOthers
            | Action::Minimize
            | Action::ToggleFullscreen
            | Action::ReloadConfig
            | Action::ToggleSecureInput => out.push(Effect::Perform(binding.action.clone())),
            _ => return false,
        }
        true
    }

    /// `find`: the page's search field gets the keyboard, its text
    /// selected.
    fn focus_search(&mut self, now: Instant, out: &mut Vec<Effect>) {
        let target = if self.page == Page::Keybindings {
            Target::KeymapSearch
        } else {
            Target::Search
        };
        self.set_focus(Some(target), now, out);
        if let Some(field) = self.field_mut(target) {
            field.select_all();
        }
    }

    /// Edit ▸ Copy, Paste, Select All or Find… chosen in the menu bar
    /// while the window has the keyboard: what their keys do in it. Copy,
    /// Paste and Select All act on the text field with the keyboard (none:
    /// nothing happens); Find… goes to the search field. Returns whether
    /// `action` is one of them.
    pub fn edit_action(
        &mut self,
        action: &Action,
        clipboard: &mut dyn ClipboardAccess,
        now: Instant,
        out: &mut Vec<Effect>,
    ) -> bool {
        if *action == Action::Find {
            self.focus_search(now, out);
            self.dirty = true;
            return true;
        }
        if !matches!(action, Action::Copy | Action::Paste | Action::SelectAll) {
            return false;
        }
        let Some(target) = self.focus.filter(|t| t.is_text()) else {
            return true;
        };
        let Some(field) = self.field_mut(target) else {
            return true;
        };
        let edited = match action {
            Action::Copy => {
                if let Some(selected) = field.selection() {
                    clipboard.set(&field.text()[selected]);
                }
                false
            }
            Action::Paste => match clipboard.get() {
                Some(text) => {
                    field.insert(&text);
                    true
                }
                None => false,
            },
            _ => {
                field.select_all();
                false
            }
        };
        if edited {
            self.edited(target);
        }
        self.dirty = true;
        true
    }

    fn hit(&self, x: f32, y: f32) -> Option<Target> {
        self.hits
            .iter()
            .rev()
            .find(|h| contains(h.rect, x, y))
            .map(|h| h.target)
    }

    fn field_offset(&self, target: Target, x: f32) -> Option<usize> {
        self.fields
            .iter()
            .find(|(t, _)| *t == target)
            .map(|(_, l)| l.offset_at(x))
    }

    fn field_mut(&mut self, target: Target) -> Option<&mut TextField> {
        match target {
            Target::Search => Some(&mut self.search),
            Target::KeymapSearch => Some(&mut self.keymap_search),
            Target::PopupSearch => self.popup.as_mut().map(|p| &mut p.search),
            Target::Field(i) => self
                .editing
                .as_mut()
                .filter(|e| e.option == i)
                .map(|e| &mut e.field),
            _ => None,
        }
    }

    fn edited(&mut self, target: Target) {
        self.dirty = true;
        match target {
            Target::Search => self.scroll.jump(0.0),
            Target::KeymapSearch => self.scroll.jump(0.0),
            Target::PopupSearch => {
                if let Some(popup) = &self.popup {
                    let first = step_selectable(&self.entries(popup), 0, 0);
                    if let Some(p) = &mut self.popup {
                        p.highlight = first;
                        p.scroll = 0;
                    }
                }
            }
            Target::Field(i) => {
                self.errors.remove(&i);
                self.model.clear_rejected(&options()[i]);
            }
            _ => {}
        }
    }

    fn click(&mut self, target: Target, x: f32, count: u32, now: Instant, out: &mut Vec<Effect>) {
        match target {
            Target::Page(page) => {
                out.extend(self.show_page(page, now));
                self.focus = Some(Target::Pages);
            }
            // The popup's search field keeps the keyboard.
            Target::Popup | Target::PopupItem(_) => self.activate(target, now, out),
            t if t.is_text() => {
                self.set_focus(Some(t), now, out);
                let at = self.field_offset(t, x);
                let extend = self.modifiers.contains(Modifiers::SHIFT);
                if let (Some(at), Some(field)) = (at, self.field_mut(t)) {
                    field.click(at, count, extend);
                }
            }
            _ => {
                self.set_focus(Some(target), now, out);
                self.activate(target, now, out);
            }
        }
    }

    /// Press the focused control (Enter, Space or a click).
    fn activate(&mut self, target: Target, now: Instant, out: &mut Vec<Effect>) {
        match target {
            Target::Pages => {}
            Target::Page(page) => out.extend(self.show_page(page, now)),
            Target::EditFile | Target::RowEdit(_) => out.push(Effect::OpenConfigFile),
            Target::Control(i) => {
                let option = &options()[i];
                match option.kind {
                    OptionKind::Bool => {
                        let on = self.model.value(option.path).and_then(toml::Value::as_bool);
                        let value = Some(toml::Value::Boolean(!on.unwrap_or(false)));
                        self.commit(option, value, out);
                    }
                    OptionKind::Choice(_) => self.open_popup(i, PopupKind::Choice),
                    OptionKind::Theme(_) => self.open_popup(i, PopupKind::Theme),
                    OptionKind::FontFamily { .. } => self.open_popup(i, PopupKind::Font),
                    OptionKind::KeyCombo => {
                        self.recording = Some(Recording::Hotkey(i, Recorder::hotkey()));
                    }
                    _ => {}
                }
            }
            Target::Swatch(i) => self.open_popup(i, PopupKind::Color),
            Target::StepUp(i) | Target::StepDown(i) => {
                let option = &options()[i];
                let up = matches!(target, Target::StepUp(_));
                self.leave_field(now, out);
                if let Some(value) = rows::step(option, self.model.value(option.path), up) {
                    self.commit(option, Some(value), out);
                }
            }
            Target::Reset(i) => {
                let option = &options()[i];
                if self.editing.as_ref().is_some_and(|e| e.option == i) {
                    self.editing = None;
                }
                self.errors.remove(&i);
                self.commit(option, None, out);
            }
            Target::PopupItem(n) => self.choose(n, out),
            Target::Chip(row, n) => {
                if let Some(r) = self.keymap_rows.get(row) {
                    let replacing = r.combos.get(n).copied();
                    self.recording = Some(Recording::Binding(
                        row,
                        Recorder::new(r.action.clone(), replacing),
                    ));
                }
            }
            Target::ChipRemove(row, n) => self.unbind(row, n, out),
            Target::ChipAdd(row) => {
                if let Some(r) = self.keymap_rows.get(row) {
                    self.recording = Some(Recording::Binding(
                        row,
                        Recorder::new(r.action.clone(), None),
                    ));
                }
            }
            Target::KeymapReset(row) => {
                if let Some(r) = self.keymap_rows.get(row) {
                    let mut combos = r.combos.clone();
                    combos.extend(r.defaults.iter().copied());
                    combos.sort();
                    combos.dedup();
                    let changes = combos.into_iter().map(Change::ResetBinding).collect();
                    self.commit_changes(changes, out);
                }
            }
            Target::Field(_)
            | Target::Search
            | Target::Popup
            | Target::PopupSearch
            | Target::KeymapSearch => {}
        }
    }

    fn arrow(&mut self, up: bool, now: Instant, out: &mut Vec<Effect>) {
        match self.focus {
            Some(Target::Pages) => {
                let i = Page::ALL.iter().position(|p| *p == self.page).unwrap_or(0);
                let next = if up {
                    i.checked_sub(1)
                } else {
                    (i + 1 < Page::ALL.len()).then_some(i + 1)
                };
                if let Some(next) = next {
                    out.extend(self.show_page(Page::ALL[next], now));
                    self.focus = Some(Target::Pages);
                }
            }
            Some(Target::Field(i)) => {
                let option = &options()[i];
                if matches!(
                    option.kind,
                    OptionKind::Float { .. } | OptionKind::Int { .. }
                ) {
                    self.leave_field(now, out);
                    if let Some(value) = rows::step(option, self.model.value(option.path), up) {
                        self.commit(option, Some(value), out);
                    }
                    self.set_focus(Some(Target::Field(i)), now, out);
                }
            }
            Some(Target::Control(i)) => {
                if matches!(
                    options()[i].kind,
                    OptionKind::Choice(_) | OptionKind::Theme(_) | OptionKind::FontFamily { .. }
                ) {
                    self.activate(Target::Control(i), now, out);
                }
            }
            _ => self
                .scroll
                .by(if up { -WHEEL_LINE } else { WHEEL_LINE } * self.scale),
        }
    }

    /// Move the keyboard focus to the next (or previous) control.
    fn move_focus(&mut self, forward: bool, now: Instant, out: &mut Vec<Effect>) {
        let order: Vec<Target> = self.focus_rects.iter().map(|(t, _)| *t).collect();
        if order.is_empty() {
            return;
        }
        let at = self.focus.and_then(|f| order.iter().position(|t| *t == f));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => order.len() - 1,
            (Some(i), true) => (i + 1) % order.len(),
            (Some(i), false) => (i + order.len() - 1) % order.len(),
        };
        self.set_focus(Some(order[next]), now, out);
        if let Some(field) = self.focus.and_then(|t| self.field_mut(t)) {
            field.select_all();
        }
        self.scroll_into_view(order[next]);
    }

    fn scroll_into_view(&mut self, target: Target) {
        let Some(&(_, rect)) = self.focus_rects.iter().find(|(t, _)| *t == target) else {
            return;
        };
        let c = self.content;
        // Only what scrolls with the page.
        if rect.x < c.x || c.height <= 0.0 {
            return;
        }
        let margin = c.height * 0.15;
        if rect.y < c.y {
            self.scroll.by(rect.y - c.y - margin);
        } else if rect.bottom() > c.bottom() {
            self.scroll.by(rect.bottom() - c.bottom() + margin);
        }
    }

    /// Focus `target` (`None`: nothing), writing the field left.
    fn set_focus(&mut self, target: Option<Target>, now: Instant, out: &mut Vec<Effect>) {
        if self.focus == target {
            return;
        }
        self.leave_field(now, out);
        if let Some(field) = self.focus.and_then(|t| self.field_mut(t)) {
            field.set_preedit(None);
        }
        self.focus = target;
        if let Some(Target::Field(i)) = target {
            let option = &options()[i];
            let text =
                rows::value_text(option, self.model.value(option.path), self.model.platform());
            let mut field = TextField::new(&text);
            field.select_all();
            self.editing = Some(Editing {
                option: i,
                field,
                original: text,
                scroll: 0.0,
            });
        }
        self.dirty = true;
    }

    /// Stop editing the field (writing it if it changed).
    fn leave_field(&mut self, _now: Instant, out: &mut Vec<Effect>) {
        if self.editing.is_some() {
            self.commit_field(out);
            self.editing = None;
        }
    }

    fn cancel_field(&mut self, target: Target) {
        match target {
            Target::Field(i) => {
                if let Some(e) = self.editing.as_mut().filter(|e| e.option == i) {
                    let original = e.original.clone();
                    e.field.set_text(&original);
                    e.field.select_all();
                }
                self.errors.remove(&i);
            }
            Target::Search | Target::KeymapSearch => {
                if let Some(f) = self.field_mut(target) {
                    if f.text().is_empty() {
                        self.focus = None;
                    } else {
                        f.set_text("");
                    }
                }
                self.scroll.jump(0.0);
            }
            Target::PopupSearch => self.popup = None,
            _ => {}
        }
        self.dirty = true;
    }

    /// Write the field being edited, if it changed and is valid.
    fn commit_field(&mut self, out: &mut Vec<Effect>) {
        let Some(e) = &self.editing else {
            return;
        };
        let i = e.option;
        let text = e.field.text().to_owned();
        if text == e.original {
            return;
        }
        let option = &options()[i];
        let padding = self.model.value("window.padding").cloned();
        match rows::parse_input(option, &text, padding.as_ref()) {
            Ok(value) => {
                self.errors.remove(&i);
                if self.commit(option, value, out)
                    && let Some(e) = &mut self.editing
                {
                    e.original = text;
                }
            }
            Err(message) => {
                self.errors.insert(i, message);
            }
        }
        self.dirty = true;
    }

    /// Write an option; whether it was taken.
    fn commit(
        &mut self,
        option: &OptionInfo,
        value: Option<toml::Value>,
        out: &mut Vec<Effect>,
    ) -> bool {
        let change = Change::Option {
            path: option.write_path(),
            value,
        };
        let result = self.model.commit(change);
        let ok = self.apply_commit(result, out);
        if !ok && let Some(i) = options().iter().position(|o| o.path == option.path) {
            // The model keeps the message for the row.
            self.errors.remove(&i);
        }
        ok
    }

    fn commit_changes(&mut self, changes: Vec<Change>, out: &mut Vec<Effect>) -> bool {
        let result = self.model.commit_all(changes);
        self.keymap_error = result.as_ref().err().cloned();
        self.apply_commit(result, out)
    }

    fn apply_commit(
        &mut self,
        result: Result<Option<LoadedConfig>, String>,
        out: &mut Vec<Effect>,
    ) -> bool {
        self.dirty = true;
        match result {
            Ok(Some(loaded)) => {
                self.refresh(&loaded.config);
                out.push(Effect::Apply(Box::new(loaded)));
                true
            }
            Ok(None) => true,
            Err(e) => {
                log::warn!("settings: not written: {e}");
                false
            }
        }
    }

    fn unbind(&mut self, row: usize, n: usize, out: &mut Vec<Effect>) {
        let Some(combo) = self
            .keymap_rows
            .get(row)
            .and_then(|r| r.combos.get(n))
            .copied()
        else {
            return;
        };
        self.commit_changes(vec![Change::Bind(combo, None)], out);
    }

    fn record_key(&mut self, key: &KeyEvent, out: &mut Vec<Effect>) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        match recording.recorder().key(key) {
            RecordKey::Captured | RecordKey::Ignored => {}
            RecordKey::Cancel => self.recording = None,
            RecordKey::Save => {
                let Some(recording) = self.recording.take() else {
                    return;
                };
                let platform = self.model.platform();
                match recording {
                    Recording::Hotkey(i, r) => {
                        let value = r
                            .combo
                            .map(|c| format_combo(&c, platform))
                            .unwrap_or_default();
                        self.commit(&options()[i], Some(toml::Value::String(value)), out);
                    }
                    Recording::Binding(_, r) => {
                        let (Some(combo), Some(action)) = (r.combo, r.action) else {
                            return;
                        };
                        let mut changes = Vec::new();
                        if let Some(old) = r.replacing.filter(|old| *old != combo) {
                            changes.push(Change::Bind(old, None));
                        }
                        changes.push(Change::Bind(combo, Some(action)));
                        self.commit_changes(changes, out);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ popups

    /// The rows of the open popup (for tests and logs): each label and
    /// whether it is a choice (not a header). Row `n` is
    /// [`Target::PopupItem`]`(n)`.
    pub fn popup_rows(&self) -> Vec<(String, bool)> {
        self.popup.as_ref().map_or_else(Vec::new, |popup| {
            self.entries(popup)
                .into_iter()
                .map(|e| (e.label.clone(), e.selectable()))
                .collect()
        })
    }

    /// What the terminal windows should preview now: the theme under the
    /// pointer in an open theme list, else the highlighted one, shown in
    /// the list's appearance (the light theme's list shows light themes
    /// on a dark system too, and the one it ticks while the other
    /// appearance's theme is in effect). An [`Effect::Preview`] when
    /// that changed since the last call (call after input); closing the
    /// list without choosing goes back.
    pub fn take_preview(&mut self) -> Option<Effect> {
        let wanted = self.popup.as_ref().and_then(|popup| {
            let option = &options()[popup.option];
            let OptionKind::Theme(appearance) = option.kind else {
                return None;
            };
            let shown = self.model.theme_appearance() == appearance;
            let at = match self.hover {
                Some(Target::PopupItem(n)) => n,
                _ => popup.highlight,
            };
            let value = self
                .entries(popup)
                .into_iter()
                .nth(at)
                .filter(Entry::selectable)?
                .value;
            (value.as_ref() != self.model.value(option.path) || !shown)
                .then_some((popup.option, value))
        });
        if wanted == self.previewing {
            return None;
        }
        self.previewing = wanted.clone();
        let config = wanted.and_then(|(option, value)| {
            let option = &options()[option];
            let OptionKind::Theme(appearance) = option.kind else {
                return None;
            };
            let mode = toml::Value::String(appearance.name().to_owned());
            self.model.preview(&[
                Change::Option {
                    path: option.write_path(),
                    value,
                },
                Change::Option {
                    path: "theme.mode",
                    value: Some(mode),
                },
            ])
        });
        Some(Effect::Preview(config.map(Box::new)))
    }

    fn popup_option(&self) -> Option<usize> {
        self.popup.as_ref().map(|p| p.option)
    }

    fn open_popup(&mut self, option: usize, kind: PopupKind) {
        if kind == PopupKind::Theme {
            self.theme_files = self
                .model
                .path()
                .map(|path| themes::file_choices(path))
                .unwrap_or_default();
        }
        let anchor = self
            .hits
            .iter()
            .find(|h| h.target == Target::Control(option) || h.target == Target::Swatch(option))
            .map(|h| h.rect)
            .unwrap_or_default();
        let mut popup = Popup {
            option,
            kind,
            highlight: 0,
            search: TextField::default(),
            search_scroll: 0.0,
            scroll: 0,
            anchor,
            rect: Rect::default(),
        };
        let entries = self.entries(&popup);
        popup.highlight = entries
            .iter()
            .position(|e| e.checked)
            .unwrap_or_else(|| step_selectable(&entries, 0, 0));
        popup.scroll = popup.highlight.saturating_sub(POPUP_ROWS / 2);
        self.popup = Some(popup);
        if kind.searchable() {
            self.focus = Some(Target::PopupSearch);
        }
        self.dirty = true;
    }

    /// What the popup offers.
    fn entries(&self, popup: &Popup) -> Vec<Entry> {
        let option = &options()[popup.option];
        let current = self.model.value(option.path);
        let entry = |label: String, value: Option<toml::Value>| Entry {
            checked: value.as_ref() == current,
            label,
            value,
            swatch: None,
            style: EntryStyle::Item,
            strip: None,
        };
        match (popup.kind, option.kind) {
            (PopupKind::Choice, OptionKind::Choice(choices)) => choices
                .iter()
                .map(|c| {
                    entry(
                        c.label.to_owned(),
                        Some(toml::Value::String(c.value.to_owned())),
                    )
                })
                .collect(),
            (PopupKind::Theme, OptionKind::Theme(appearance)) => theme_entries(
                popup.search.text(),
                current.and_then(toml::Value::as_str),
                appearance,
                &self.theme_files,
            ),
            (PopupKind::Font, OptionKind::FontFamily { optional }) => {
                let query = popup.search.text().trim().to_lowercase();
                let mut out = Vec::new();
                if optional {
                    out.push(entry("Same as the font family".to_owned(), None));
                } else {
                    out.push(entry(
                        "monospace (the system's)".to_owned(),
                        Some(toml::Value::String("monospace".to_owned())),
                    ));
                }
                if let Some(families) = &self.families {
                    out.extend(
                        families
                            .iter()
                            .map(|f| entry(f.clone(), Some(toml::Value::String(f.clone())))),
                    );
                }
                // A family set in the file but not installed stays listed.
                if let Some(toml::Value::String(name)) = current
                    && !out.iter().any(|e| e.checked)
                {
                    out.insert(
                        usize::from(true),
                        entry(name.clone(), Some(toml::Value::String(name.clone()))),
                    );
                }
                if !query.is_empty() {
                    out.retain(|e| e.label.to_lowercase().contains(&query));
                }
                out
            }
            (PopupKind::Color, OptionKind::Color { optional }) => {
                let colors = &self.model.default_config().colors;
                let mut swatches: Vec<(String, meltty_config::Rgb)> = Vec::new();
                for (name, set) in [("", &colors.normal), ("bright ", &colors.bright)] {
                    for (label, rgb) in [
                        ("black", set.black),
                        ("red", set.red),
                        ("green", set.green),
                        ("yellow", set.yellow),
                        ("blue", set.blue),
                        ("magenta", set.magenta),
                        ("cyan", set.cyan),
                        ("white", set.white),
                    ] {
                        swatches.push((format!("{name}{label}"), rgb));
                    }
                }
                swatches.push(("text".to_owned(), colors.foreground));
                swatches.push(("background".to_owned(), colors.background));
                swatches.push(("cursor".to_owned(), colors.cursor));
                swatches.push(("selection".to_owned(), colors.selection_background));
                let mut out: Vec<Entry> = swatches
                    .into_iter()
                    .map(|(label, rgb)| {
                        let value = toml::Value::String(rgb.to_string());
                        Entry {
                            checked: Some(&value) == current,
                            label,
                            value: Some(value),
                            swatch: Some(color(rgb)),
                            style: EntryStyle::Item,
                            strip: None,
                        }
                    })
                    .collect();
                if optional {
                    out.push(entry("Unset".to_owned(), None));
                }
                out
            }
            _ => Vec::new(),
        }
    }

    /// Keys for the open popup; whether it took the key.
    fn popup_key(
        &mut self,
        key: &KeyEvent,
        clipboard: &mut dyn ClipboardAccess,
        out: &mut Vec<Effect>,
    ) -> bool {
        let Some(popup) = &self.popup else {
            return false;
        };
        let entries = self.entries(popup);
        let count = entries.len();
        let mods = key.mods.bindable();
        let plain = mods.is_empty();
        let columns: usize = if popup.kind == PopupKind::Color { 8 } else { 1 };
        let by_row = columns as isize;
        let Some(popup) = &mut self.popup else {
            return false;
        };
        let step = |at: usize, by: isize| -> usize {
            let n = count as isize;
            if n == 0 {
                return 0;
            }
            (at as isize + by).clamp(0, n - 1) as usize
        };
        match key.key {
            Key::Named(NamedKey::Escape) if plain => {
                self.popup = None;
                if let Some(Target::PopupSearch) = self.focus {
                    self.focus = None;
                }
                return true;
            }
            Key::Named(NamedKey::ArrowDown) if plain && columns == 1 => {
                popup.highlight = step_selectable(&entries, popup.highlight, 1)
            }
            Key::Named(NamedKey::ArrowUp) if plain && columns == 1 => {
                popup.highlight = step_selectable(&entries, popup.highlight, -1)
            }
            Key::Named(NamedKey::ArrowDown) if plain => {
                popup.highlight = step(popup.highlight, by_row)
            }
            Key::Named(NamedKey::ArrowUp) if plain => {
                popup.highlight = step(popup.highlight, -by_row)
            }
            Key::Named(NamedKey::ArrowRight) if plain && columns > 1 => {
                popup.highlight = step(popup.highlight, 1);
            }
            Key::Named(NamedKey::ArrowLeft) if plain && columns > 1 => {
                popup.highlight = step(popup.highlight, -1);
            }
            Key::Named(NamedKey::PageDown) => {
                popup.highlight = step_selectable(&entries, popup.highlight, POPUP_ROWS as isize)
            }
            Key::Named(NamedKey::PageUp) => {
                popup.highlight = step_selectable(&entries, popup.highlight, -(POPUP_ROWS as isize))
            }
            Key::Named(NamedKey::Enter) | Key::Char(' ')
                if plain && !(key.key == Key::Char(' ') && popup.kind.searchable()) =>
            {
                let n = popup.highlight;
                self.choose(n, out);
                return true;
            }
            Key::Named(NamedKey::Tab) => {
                self.popup = None;
                return false;
            }
            _ => {
                if !popup.kind.searchable() {
                    return true;
                }
                let mac = self.model.platform() == Platform::MacOs;
                let taken = popup.search.key(key, mac, clipboard);
                if taken == FieldKey::Edited {
                    self.focus = Some(Target::PopupSearch);
                    self.edited(Target::PopupSearch);
                }
                return taken != FieldKey::NotMine;
            }
        }
        // Keep the highlight in view.
        if popup.highlight < popup.scroll * columns {
            popup.scroll = popup.highlight / columns;
        } else if popup.highlight / columns >= popup.scroll + POPUP_ROWS {
            popup.scroll = popup.highlight / columns + 1 - POPUP_ROWS;
        }
        true
    }

    /// Take entry `n` of the popup.
    fn choose(&mut self, n: usize, out: &mut Vec<Effect>) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let entries = self.entries(&popup);
        let Some(entry) = entries.get(n).filter(|e| e.selectable()) else {
            // A header: the popup stays.
            self.popup = Some(popup);
            return;
        };
        let option = &options()[popup.option];
        self.commit(option, entry.value.clone(), out);
        self.focus = Some(if popup.kind == PopupKind::Color {
            Target::Field(popup.option)
        } else {
            Target::Control(popup.option)
        });
        if popup.kind == PopupKind::Color {
            // Show the new value in the field.
            self.editing = None;
            self.focus = None;
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------ drawing

    /// Lay out and draw a frame of `width` × `height` physical pixels.
    pub fn build(
        &mut self,
        font: &mut UiFont,
        renderer: &mut Renderer,
        canvas: &mut Canvas,
        width: u32,
        height: u32,
        now: Instant,
    ) -> Result<(), AtlasReset> {
        let dt = self
            .last_frame
            .map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32())
            .min(0.1);
        self.last_frame = Some(now);
        self.scroll.step(dt);
        let pal = Palette::new(&self.model.config().colors);
        let s = font.scale();
        self.scale = s;
        canvas.clear();
        self.hits.clear();
        self.focus_rects.clear();
        self.fields.clear();
        self.ime_area = None;
        let mut p = Painter {
            font,
            renderer,
            canvas,
            pal,
            s,
        };
        let (w, h) = (width as f32, height as f32);
        let sidebar = Rect::new(0.0, 0.0, p.px(SIDEBAR_W).min(w * 0.4), h);
        p.canvas.plane(None);
        p.canvas.rect(Rect::new(0.0, 0.0, w, h), pal.background);
        p.canvas.rect(sidebar, pal.sidebar);
        p.canvas.rect(
            Rect::new(sidebar.right(), 0.0, p.px(1.0).max(1.0), h),
            pal.border,
        );
        let x0 = sidebar.right() + p.px(1.0).max(1.0);
        let mut top = 0.0;
        if let Some(problem) = self.model.file_problem.clone() {
            top = self.banner(&mut p, x0, w - x0, &problem.message)?;
        }
        self.content = Rect::new(x0, top, w - x0, h - top);
        self.sidebar(&mut p, sidebar)?;
        p.canvas.plane(Some(self.content));
        let total = if self.page == Page::Keybindings && self.search.text().trim().is_empty() {
            self.keymap_page(&mut p)?
        } else {
            self.options_page(&mut p)?
        };
        self.scroll.max = (total - self.content.height).max(0.0);
        self.scrollbar(&mut p, total);
        if self.popup.is_some() {
            self.popup(&mut p, w, h)?;
        }
        Ok(())
    }

    fn state(&self, target: Target) -> State {
        State {
            hover: self.hover == Some(target),
            focus: self.focus == Some(target),
            active: self.pressed == Some(target),
            error: false,
        }
    }

    fn hit_add(&mut self, target: Target, rect: Rect) {
        self.hits.push(Hit { target, rect });
    }

    fn focusable(&mut self, target: Target, rect: Rect) {
        self.focus_rects.push((target, rect));
    }

    /// The banner above the pages, `width` wide from `x`: the message
    /// wrapped over up to [`BANNER_LINES`] lines. Returns its bottom.
    fn banner(
        &mut self,
        p: &mut Painter<'_>,
        x: f32,
        width: f32,
        message: &str,
    ) -> Result<f32, AtlasReset> {
        let pal = p.pal;
        let pad = p.px(PAGE_PAD_X / 2.0);
        let bw = p.px(160.0);
        let text_w = (width - bw - 3.0 * pad).max(p.px(120.0));
        let text = format!("{message} — fix it to save changes here");
        let lines = wrap(p.font, &text, TextStyle::Body, text_w, BANNER_LINES);
        let line_h = p.line(TextStyle::Body);
        let text_h = line_h * lines.len() as f32;
        let rect = Rect::new(
            x,
            0.0,
            width,
            (text_h + 2.0 * p.px(10.0)).max(p.px(48.0)).round(),
        );
        p.canvas.rect(rect, pal.error_fill);
        p.hline(
            rect.x,
            rect.bottom() - p.px(1.0),
            rect.width,
            mix(pal.error_fill, pal.error, 0.4),
        );
        let button = Rect::new(
            rect.right() - pad - bw,
            (rect.y + (rect.height - p.px(CONTROL_H)) / 2.0).round(),
            bw,
            p.px(CONTROL_H),
        );
        let mut top = (rect.y + (rect.height - text_h) / 2.0).round();
        for line in lines {
            p.text(
                rect.x + pad,
                top,
                line,
                TextOpts::new(TextStyle::Body, pal.error).max_width(text_w),
            )?;
            top += line_h;
        }
        let label = self.edit_label(p, button.width);
        p.button(button, &label, self.state(Target::EditFile), false)?;
        self.hit_add(Target::EditFile, button);
        Ok(rect.bottom())
    }

    fn sidebar(&mut self, p: &mut Painter<'_>, rect: Rect) -> Result<(), AtlasReset> {
        let pal = p.pal;
        p.canvas.plane(Some(rect));
        let pad = p.px(12.0);
        let field = Rect::new(
            rect.x + pad,
            rect.y + pad,
            rect.width - 2.0 * pad,
            p.px(CONTROL_H),
        );
        let editing = self.focus == Some(Target::Search);
        let mut scroll = self.search_scroll;
        let text = self.search.text().to_owned();
        let layout = p.field(
            field,
            &text,
            "Search settings",
            editing.then_some(&self.search),
            &mut scroll,
            State {
                hover: self.hover == Some(Target::Search),
                ..State::default()
            },
        )?;
        self.search_scroll = scroll;
        if editing {
            self.ime_area = layout.caret;
        }
        self.fields.push((Target::Search, layout));
        self.hit_add(Target::Search, field);
        self.focusable(Target::Search, field);
        let query = self.search.text().trim().to_owned();
        let matching = rows::pages_matching(&query);
        let mut y = field.bottom() + p.px(14.0);
        // The footer (the file this window edits and the button that
        // opens it) always shows: in a short window the page list gets
        // tighter to leave it room, down to a line of text and a little.
        let bh = p.px(CONTROL_H);
        let path_h = p.px(6.0) + p.line(TextStyle::Small);
        let footer_h = pad + path_h + bh + pad;
        let pages = Page::ALL.len() as f32;
        let room = (rect.bottom() - footer_h - y) / pages;
        let most = p.px(ITEM_H);
        let least = (p.line(TextStyle::Body) + p.px(6.0)).min(most);
        let item_h = room.floor().clamp(least, most);
        let pages_focused = self.focus == Some(Target::Pages);
        for page in Page::ALL {
            let item = Rect::new(rect.x + pad / 2.0, y, rect.width - pad, item_h);
            let selected = page == self.page && query.is_empty();
            let hover = self.hover == Some(Target::Page(page));
            if selected {
                p.rounded(item, pal.selected, RADIUS);
            } else if hover {
                p.rounded(item, pal.hover, RADIUS);
            }
            let has = matching.contains(&page) || page == Page::Keybindings && query.is_empty();
            let color = if has { pal.text } else { pal.faint };
            let style = if selected {
                TextStyle::Strong
            } else {
                TextStyle::Body
            };
            let inner = Rect::new(item.x + pad, item.y, item.width - 2.0 * pad, item.height);
            p.text_in(
                inner,
                page.title(),
                TextOpts::new(style, color).max_width(inner.width),
            )?;
            if pages_focused && page == self.page {
                p.focus_ring(item, RADIUS);
            }
            self.hit_add(Target::Page(page), item);
            if page == self.page {
                self.focusable(Target::Pages, item);
            }
            y += item_h;
        }
        let button = Rect::new(
            rect.x + pad,
            rect.bottom() - pad - bh,
            rect.width - 2.0 * pad,
            bh,
        );
        // Only a snapshot smaller than the window can get has no room.
        if button.y >= y {
            let label = self.edit_label(p, button.width);
            p.button(button, &label, self.state(Target::EditFile), false)?;
            self.hit_add(Target::EditFile, button);
            self.focusable(Target::EditFile, button);
            // Above it, the file this window edits (`--config` may name
            // another than the usual one).
            let top = button.y - path_h;
            if let Some(shown) = &self.file_shown
                && top >= y
            {
                let x = button.x + p.px(2.0);
                let width = button.right() - x;
                let text = fit_path(shown, width, |t| p.width(t, TextStyle::Small));
                let opts = TextOpts::new(TextStyle::Small, pal.dim).max_width(width);
                p.text(x, top, &text, opts)?;
            }
        }
        Ok(())
    }

    /// "Edit in meltty.toml", with the config file's name, for a button
    /// `width` wide; "Edit the file" when the name does not fit.
    fn edit_label(&self, p: &mut Painter<'_>, width: f32) -> String {
        let label = format!("Edit in {}", self.file_name);
        if p.width(&label, TextStyle::Body) + 2.0 * p.px(10.0) <= width {
            label
        } else {
            "Edit the file".to_owned()
        }
    }

    fn scrollbar(&mut self, p: &mut Painter<'_>, total: f32) {
        let c = self.content;
        if total <= c.height || c.height <= 0.0 {
            return;
        }
        let w = p.px(4.0);
        let track = c.height - p.px(8.0);
        let len = (track * c.height / total).max(p.px(24.0));
        let at = self.scroll.current / (total - c.height) * (track - len);
        let bar = Rect::new(c.right() - w - p.px(4.0), c.y + p.px(4.0) + at, w, len);
        let color = mix(p.pal.background, p.pal.text, 0.25);
        p.canvas
            .overlay(meltty_render::Quad::new(bar, color).with_corner_radius(w / 2.0));
    }

    /// The column of a page: where text starts and controls end.
    fn columns(&self, p: &Painter<'_>) -> (f32, f32) {
        let c = self.content;
        let x0 = c.x + p.px(PAGE_PAD_X);
        let x1 = (c.right() - p.px(PAGE_PAD_X)).min(x0 + p.px(PAGE_MAX_W));
        (x0, x1.max(x0 + p.px(200.0)))
    }

    fn title(
        &mut self,
        p: &mut Painter<'_>,
        x: f32,
        y: f32,
        title: &str,
        subtitle: Option<&str>,
    ) -> Result<f32, AtlasReset> {
        let pal = p.pal;
        p.text(x, y, title, TextOpts::new(TextStyle::Title, pal.text))?;
        let mut y = y + p.line(TextStyle::Title) + p.px(4.0);
        if let Some(sub) = subtitle {
            p.text(x, y, sub, TextOpts::new(TextStyle::Small, pal.dim))?;
            y += p.line(TextStyle::Small);
        }
        Ok(y + p.px(8.0))
    }

    fn options_page(&mut self, p: &mut Painter<'_>) -> Result<f32, AtlasReset> {
        let pal = p.pal;
        let c = self.content;
        let (x0, x1) = self.columns(p);
        let origin = c.y - self.scroll.current.round();
        let query = self.search.text().trim().to_owned();
        let items = rows::items(self.page, &query);
        let mut y = origin + p.px(28.0);
        if query.is_empty() {
            let page = self.page;
            y = self.title(p, x0, y, page.title(), None)?;
        } else {
            let n = items.iter().filter(|i| matches!(i, Item::Row(_))).count();
            let title = match n {
                0 => format!("Nothing found for “{query}”"),
                1 => "1 setting".to_owned(),
                n => format!("{n} settings"),
            };
            y = self.title(
                p,
                x0,
                y,
                &title,
                Some("Matching titles, descriptions and keys"),
            )?;
        }
        for item in items {
            match item {
                Item::Header(page, section) => {
                    y += p.px(18.0);
                    let label = match page {
                        Some(page) if page.title() != section => {
                            format!("{} › {section}", page.title())
                        }
                        _ => section.to_owned(),
                    };
                    p.text(x0, y, &label, TextOpts::new(TextStyle::Heading, pal.dim))?;
                    y += p.line(TextStyle::Heading) + p.px(6.0);
                    p.hline(x0, y, x1 - x0, pal.border);
                }
                Item::Row(i) => {
                    y = self.row(p, i, x0, x1, y)?;
                    p.hline(x0, y, x1 - x0, pal.border);
                }
            }
        }
        Ok(y - origin + p.px(48.0))
    }

    /// The width of an option's control.
    fn control_width(kind: OptionKind) -> f32 {
        match kind {
            OptionKind::Bool => 40.0,
            OptionKind::Float { .. } | OptionKind::Int { .. } | OptionKind::Padding(_) => 136.0,
            // Dropdowns and text fields line up in a section.
            OptionKind::Choice(_) | OptionKind::Theme(_) | OptionKind::FontFamily { .. } => 240.0,
            OptionKind::Color { .. } => 148.0,
            OptionKind::Text { .. } | OptionKind::Modifiers | OptionKind::List { .. } => 240.0,
            OptionKind::KeyCombo => 170.0,
            OptionKind::Table => 170.0,
            OptionKind::Keybindings => 170.0,
        }
    }

    fn row(
        &mut self,
        p: &mut Painter<'_>,
        i: usize,
        x0: f32,
        x1: f32,
        top: f32,
    ) -> Result<f32, AtlasReset> {
        let pal = p.pal;
        let option = &options()[i];
        let platform = self.model.platform();
        let modified = self.model.is_modified(option);
        let cw = p.px(Self::control_width(option.kind));
        let reset_w = p.px(26.0);
        let text_w = (x1 - x0 - cw - p.px(GAP) - reset_w - p.px(8.0)).max(p.px(120.0));
        let mut title = option.title.to_owned();
        match option.platforms() {
            [only] if *only != platform => {
                title.push_str(match only {
                    Platform::MacOs => " (macOS only)",
                    Platform::Linux => " (Linux only)",
                });
            }
            _ => {}
        }
        let lines = wrap(
            p.font,
            option.description,
            TextStyle::Small,
            text_w,
            MAX_DESCRIPTION_LINES,
        );
        let error = self
            .errors
            .get(&i)
            .cloned()
            .or_else(|| self.model.problem(option).map(str::to_owned));
        // Under the description: the error, else while the hotkey is
        // recorded what the keys do or what the combo is bound to.
        let note = match (&error, &self.recording) {
            (Some(error), _) => Some((error.clone(), true)),
            (None, Some(Recording::Hotkey(r, rec))) if *r == i => {
                Some(rec.help(&self.model.config().keybindings, platform))
            }
            _ => None,
        };
        let title_h = p.line(TextStyle::Body);
        let small_h = p.line(TextStyle::Small);
        let mut text_h = title_h + p.px(2.0) + small_h * lines.len() as f32;
        if note.is_some() {
            text_h += small_h + p.px(2.0);
        }
        let h = (text_h + 2.0 * p.px(ROW_PAD_Y)).max(p.px(ROW_MIN_H));
        let bottom = top + h;
        let visible = bottom >= self.content.y && top <= self.content.bottom();
        let control_h = p.px(if option.kind == OptionKind::Bool {
            22.0
        } else {
            CONTROL_H
        });
        let control = Rect::new(
            x1 - cw,
            (top + (h - control_h) / 2.0).round(),
            cw,
            control_h,
        );
        // Focus stops, also for rows out of view.
        self.row_focus(option, i, control, modified, reset_w, p);
        if !visible {
            return Ok(bottom);
        }
        let mut y = (top + (h - text_h) / 2.0).round();
        if modified {
            let d = p.px(6.0);
            let dot = Rect::new(x0 - p.px(14.0), y + (title_h - d) / 2.0, d, d);
            p.rounded(dot, pal.accent, 3.0);
        }
        p.text(
            x0,
            y,
            &title,
            TextOpts::new(TextStyle::Body, pal.text).max_width(text_w),
        )?;
        y += title_h + p.px(2.0);
        let last = lines.len().saturating_sub(1);
        for (n, line) in lines.iter().enumerate() {
            let opts = TextOpts::new(TextStyle::Small, pal.dim);
            let opts = if n == last {
                opts.max_width(text_w)
            } else {
                opts
            };
            p.text(x0, y, line, opts)?;
            y += small_h;
        }
        if let Some((note, warning)) = &note {
            y += p.px(2.0);
            let color = if *warning { pal.error } else { pal.dim };
            p.text(
                x0,
                y,
                note,
                TextOpts::new(TextStyle::Small, color).max_width(text_w),
            )?;
        }
        if modified && option.kind != OptionKind::Table {
            let r = Rect::new(
                control.x - p.px(8.0) - reset_w,
                top + (h - reset_w) / 2.0,
                reset_w,
                reset_w,
            );
            p.icon_button(r, "↺", self.state(Target::Reset(i)), pal.dim)?;
            self.hit_add(Target::Reset(i), r);
        }
        self.control(p, i, control, error.is_some())?;
        Ok(bottom)
    }

    fn row_focus(
        &mut self,
        option: &OptionInfo,
        i: usize,
        control: Rect,
        modified: bool,
        reset_w: f32,
        p: &Painter<'_>,
    ) {
        match option.kind {
            OptionKind::Float { .. }
            | OptionKind::Int { .. }
            | OptionKind::Padding(_)
            | OptionKind::Text { .. }
            | OptionKind::Modifiers
            | OptionKind::List { .. }
            | OptionKind::Color { .. } => self.focusable(Target::Field(i), control),
            OptionKind::Table => self.focusable(Target::RowEdit(i), control),
            OptionKind::Keybindings => {}
            _ => self.focusable(Target::Control(i), control),
        }
        if modified && option.kind != OptionKind::Table {
            let r = Rect::new(control.x - p.px(8.0) - reset_w, control.y, reset_w, reset_w);
            self.focusable(Target::Reset(i), r);
        }
    }

    fn control(
        &mut self,
        p: &mut Painter<'_>,
        i: usize,
        rect: Rect,
        error: bool,
    ) -> Result<(), AtlasReset> {
        let pal = p.pal;
        let option = &options()[i];
        let platform = self.model.platform();
        let value = self.model.value(option.path).cloned();
        let text = rows::value_text(option, value.as_ref(), platform);
        let mut state = self.state(Target::Control(i));
        state.error = error;
        match option.kind {
            OptionKind::Bool => {
                let on = value
                    .as_ref()
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false);
                p.switch(rect, on, state);
                self.hit_add(Target::Control(i), rect);
            }
            OptionKind::Choice(_) | OptionKind::Theme(_) => {
                state.active |= self.popup_option() == Some(i);
                p.dropdown(rect, &text, false, state)?;
                self.hit_add(Target::Control(i), rect);
            }
            OptionKind::FontFamily { .. } => {
                state.active |= self.popup_option() == Some(i);
                let (label, placeholder) = if text.is_empty() {
                    ("Same as the font family".to_owned(), true)
                } else {
                    (text, false)
                };
                p.dropdown(rect, &label, placeholder, state)?;
                self.hit_add(Target::Control(i), rect);
            }
            OptionKind::KeyCombo => {
                let recording = match &self.recording {
                    Some(Recording::Hotkey(r, rec)) if *r == i => Some(rec.clone()),
                    _ => None,
                };
                let label = match &recording {
                    Some(rec) => match rec.combo {
                        Some(c) => shortcut_label(&c, platform),
                        None if rec.cleared => "None".to_owned(),
                        None => "Press keys…".to_owned(),
                    },
                    None if text.is_empty() => "None".to_owned(),
                    None => text,
                };
                let mut s = state;
                s.active |= recording.is_some();
                // The row says what the combo is bound to.
                s.error |= recording
                    .as_ref()
                    .is_some_and(|rec| rec.conflict(&self.model.config().keybindings).is_some());
                p.dropdown(
                    rect,
                    &label,
                    recording.is_none() && value_is_empty(value.as_ref()),
                    s,
                )?;
                self.hit_add(Target::Control(i), rect);
            }
            OptionKind::Table => {
                let label = self.edit_label(p, rect.width);
                p.button(rect, &label, self.state(Target::RowEdit(i)), false)?;
                self.hit_add(Target::RowEdit(i), rect);
                let w = p.width(&text, TextStyle::Small);
                let r = Rect::new(rect.x - p.px(12.0) - w, rect.y, w, rect.height);
                p.text_in(r, &text, TextOpts::new(TextStyle::Small, pal.dim))?;
            }
            OptionKind::Keybindings => {}
            OptionKind::Float { .. } | OptionKind::Int { .. } | OptionKind::Padding(_) => {
                let step = p.px(24.0);
                let field = Rect::new(
                    rect.x,
                    rect.y,
                    rect.width - 2.0 * step - p.px(4.0),
                    rect.height,
                );
                self.text_field(p, i, field, &text, "", error)?;
                let down = Rect::new(
                    field.right() + p.px(4.0),
                    rect.y + (rect.height - step) / 2.0,
                    step,
                    step,
                );
                let up = Rect::new(down.right(), down.y, step, step);
                p.icon_button(down, "−", self.state(Target::StepDown(i)), pal.text)?;
                p.icon_button(up, "+", self.state(Target::StepUp(i)), pal.text)?;
                self.hit_add(Target::StepDown(i), down);
                self.hit_add(Target::StepUp(i), up);
            }
            OptionKind::Color { optional } => {
                let sw = rect.height;
                let swatch = Rect::new(rect.x, rect.y, sw, sw);
                let shown = self
                    .editing
                    .as_ref()
                    .filter(|e| e.option == i)
                    .map_or(text.clone(), |e| e.field.text().to_owned());
                let rgb = shown.trim().parse::<meltty_config::Rgb>().ok().map(color);
                let mut s = self.state(Target::Swatch(i));
                s.active |= self.popup_option() == Some(i);
                p.swatch(swatch, rgb, s);
                self.hit_add(Target::Swatch(i), swatch);
                let field = Rect::new(
                    swatch.right() + p.px(8.0),
                    rect.y,
                    rect.right() - swatch.right() - p.px(8.0),
                    rect.height,
                );
                let placeholder = if optional { "Unset" } else { "" };
                self.text_field(p, i, field, &text, placeholder, error)?;
            }
            OptionKind::Text { placeholder, .. } | OptionKind::List { placeholder } => {
                self.text_field(p, i, rect, &text, placeholder, error)?;
            }
            OptionKind::Modifiers => self.text_field(p, i, rect, &text, "none", error)?,
        }
        Ok(())
    }

    fn text_field(
        &mut self,
        p: &mut Painter<'_>,
        i: usize,
        rect: Rect,
        text: &str,
        placeholder: &str,
        error: bool,
    ) -> Result<(), AtlasReset> {
        let target = Target::Field(i);
        let state = State {
            hover: self.hover == Some(target),
            focus: false,
            active: false,
            error,
        };
        let layout = match self
            .editing
            .as_mut()
            .filter(|e| e.option == i && self.focus == Some(target))
        {
            Some(e) => {
                let mut scroll = e.scroll;
                let field = e.field.clone();
                let layout = p.field(rect, text, placeholder, Some(&field), &mut scroll, state)?;
                if let Some(e) = &mut self.editing {
                    e.scroll = scroll;
                }
                self.ime_area = layout.caret;
                layout
            }
            None => {
                let mut scroll = 0.0;
                p.field(rect, text, placeholder, None, &mut scroll, state)?
            }
        };
        self.fields.push((target, layout));
        self.hit_add(target, rect);
        Ok(())
    }

    fn keymap_page(&mut self, p: &mut Painter<'_>) -> Result<f32, AtlasReset> {
        let pal = p.pal;
        let c = self.content;
        let (x0, x1) = self.columns(p);
        let platform = self.model.platform();
        let origin = c.y - self.scroll.current.round();
        let table = match platform {
            Platform::MacOs => "[keybindings.macos]",
            Platform::Linux => "[keybindings.linux]",
        };
        let subtitle = format!(
            "Click a key to change it. Changes go to {table} in {}.",
            self.file_name
        );
        let mut y = self.title(p, x0, origin + p.px(28.0), "Keybindings", Some(&subtitle))?;
        // The search field.
        let field = Rect::new(
            x0,
            y + p.px(4.0),
            (x1 - x0).min(p.px(360.0)),
            p.px(CONTROL_H),
        );
        let editing = self.focus == Some(Target::KeymapSearch);
        let mut scroll = self.keymap_search_scroll;
        let text = self.keymap_search.text().to_owned();
        let layout = p.field(
            field,
            &text,
            "Search actions and keys",
            editing.then_some(&self.keymap_search),
            &mut scroll,
            State {
                hover: self.hover == Some(Target::KeymapSearch),
                ..State::default()
            },
        )?;
        self.keymap_search_scroll = scroll;
        if editing {
            self.ime_area = layout.caret;
        }
        self.fields.push((Target::KeymapSearch, layout));
        self.hit_add(Target::KeymapSearch, field);
        self.focusable(Target::KeymapSearch, field);
        y = field.bottom() + p.px(18.0);
        if let Some(error) = self.keymap_error.clone() {
            p.text(
                x0,
                y,
                &error,
                TextOpts::new(TextStyle::Small, pal.error).max_width(x1 - x0),
            )?;
            y += p.line(TextStyle::Small) + p.px(8.0);
        }
        let keys_x = x0 + ((x1 - x0) * 0.5).round();
        p.text(x0, y, "Action", TextOpts::new(TextStyle::Heading, pal.dim))?;
        p.text(
            keys_x,
            y,
            "Keys",
            TextOpts::new(TextStyle::Heading, pal.dim),
        )?;
        y += p.line(TextStyle::Heading) + p.px(6.0);
        p.hline(x0, y, x1 - x0, pal.border);
        let query = self.keymap_search.text().trim().to_owned();
        let rows = self.keymap_rows.clone();
        let conflicts = self.model.config().keybindings.clone();
        let mut shown = 0;
        for (r, row) in rows.iter().enumerate() {
            if !query.is_empty() && !row.matches(&query, platform) {
                continue;
            }
            shown += 1;
            y = self.keymap_row(p, r, row, x0, keys_x, x1, y, &conflicts)?;
            p.hline(x0, y, x1 - x0, pal.border);
        }
        if shown == 0 {
            y += p.px(16.0);
            let none = format!("No action or key matches “{query}”");
            p.text(x0, y, &none, TextOpts::new(TextStyle::Body, pal.dim))?;
            y += p.line(TextStyle::Body);
        }
        Ok(y - origin + p.px(48.0))
    }

    #[allow(clippy::too_many_arguments)]
    fn keymap_row(
        &mut self,
        p: &mut Painter<'_>,
        r: usize,
        row: &KeymapRow,
        x0: f32,
        keys_x: f32,
        x1: f32,
        top: f32,
        keybindings: &meltty_config::Keybindings,
    ) -> Result<f32, AtlasReset> {
        let pal = p.pal;
        let platform = self.model.platform();
        let recording = match &self.recording {
            Some(Recording::Binding(at, rec)) if *at == r => Some(rec.clone()),
            _ => None,
        };
        let title_h = p.line(TextStyle::Body);
        let small_h = p.line(TextStyle::Small);
        let mut h = (title_h + small_h + p.px(2.0) + 2.0 * p.px(9.0)).max(p.px(48.0));
        let help = recording
            .as_ref()
            .map(|rec| rec.help(keybindings, platform));
        if help.is_some() {
            h += small_h + p.px(4.0);
        }
        let bottom = top + h;
        let visible = bottom >= self.content.y && top <= self.content.bottom();
        let chip_h = p.px(22.0);
        let chip_y = (top + p.px(9.0) + (title_h + small_h + p.px(2.0) - chip_h) / 2.0).round();
        let reset_w = p.px(24.0);
        let reset = Rect::new(
            x1 - reset_w,
            chip_y + (chip_h - reset_w) / 2.0,
            reset_w,
            reset_w,
        );
        let keys_right = reset.x - p.px(8.0);
        // Chips, laid out first (also for focus out of view).
        let mut x = keys_x;
        let mut chips = Vec::new();
        for (n, combo) in row.combos.iter().enumerate() {
            let replacing = recording
                .as_ref()
                .is_some_and(|rec| rec.replacing == Some(*combo));
            let label = if replacing {
                recording
                    .as_ref()
                    .and_then(|rec| rec.combo)
                    .map(|c| shortcut_label(&c, platform))
                    .unwrap_or_else(|| "Press keys…".to_owned())
            } else {
                shortcut_label(combo, platform)
            };
            let w = p.chip_width(&label);
            if x + w > keys_right && n > 0 {
                break;
            }
            let rect = Rect::new(x, chip_y, w, chip_h);
            chips.push((n, rect, label, replacing));
            self.focusable(Target::Chip(r, n), rect);
            x += w + p.px(4.0);
            if self.hover == Some(Target::Chip(r, n))
                || self.hover == Some(Target::ChipRemove(r, n))
            {
                x += p.px(18.0);
            }
        }
        let adding = recording
            .as_ref()
            .is_some_and(|rec| rec.replacing.is_none());
        let add_label = if adding {
            recording
                .as_ref()
                .and_then(|rec| rec.combo)
                .map(|c| shortcut_label(&c, platform))
                .unwrap_or_else(|| "Press keys…".to_owned())
        } else {
            "+".to_owned()
        };
        let add_w = if adding {
            p.chip_width(&add_label)
        } else {
            p.px(22.0)
        };
        let add = Rect::new(x, chip_y, add_w, chip_h);
        self.focusable(Target::ChipAdd(r), add);
        if row.is_modified() {
            self.focusable(Target::KeymapReset(r), reset);
        }
        if !visible {
            return Ok(bottom);
        }
        if recording.is_some() {
            p.canvas.rect(
                Rect::new(x0, top, x1 - x0, h),
                mix(pal.background, pal.accent, 0.06),
            );
        }
        let text_w = keys_x - x0 - p.px(GAP);
        let mut y = top + p.px(9.0);
        if row.is_modified() {
            let d = p.px(6.0);
            let dot = Rect::new(x0 - p.px(14.0), y + (title_h - d) / 2.0, d, d);
            p.rounded(dot, pal.accent, 3.0);
        }
        p.text(
            x0,
            y,
            &row.name,
            TextOpts::new(TextStyle::Body, pal.text).max_width(text_w),
        )?;
        y += title_h + p.px(2.0);
        p.text(
            x0,
            y,
            row.description,
            TextOpts::new(TextStyle::Small, pal.dim).max_width(text_w),
        )?;
        for (n, rect, label, replacing) in chips {
            let mut s = self.state(Target::Chip(r, n));
            s.active |= replacing;
            s.error = replacing
                && recording
                    .as_ref()
                    .is_some_and(|rec| rec.conflict(keybindings).is_some());
            p.chip(rect.x, rect.y, &label, s)?;
            self.hit_add(Target::Chip(r, n), rect);
            let hovered = self.hover == Some(Target::Chip(r, n))
                || self.hover == Some(Target::ChipRemove(r, n));
            if hovered && !replacing {
                let rm = Rect::new(rect.right() + p.px(1.0), rect.y, p.px(18.0), rect.height);
                p.icon_button(rm, "×", self.state(Target::ChipRemove(r, n)), pal.dim)?;
                self.hit_add(Target::ChipRemove(r, n), rm);
            }
        }
        if adding {
            let mut s = self.state(Target::ChipAdd(r));
            s.active = true;
            s.error = recording
                .as_ref()
                .is_some_and(|rec| rec.conflict(keybindings).is_some());
            p.chip(add.x, add.y, &add_label, s)?;
        } else {
            p.icon_button(add, "+", self.state(Target::ChipAdd(r)), pal.dim)?;
        }
        self.hit_add(Target::ChipAdd(r), add);
        if row.is_modified() {
            p.icon_button(reset, "↺", self.state(Target::KeymapReset(r)), pal.dim)?;
            self.hit_add(Target::KeymapReset(r), reset);
        }
        if let Some((help, warning)) = help {
            let y = top + h - p.px(9.0) - small_h;
            let color = if warning { pal.error } else { pal.dim };
            p.text(
                keys_x,
                y,
                &help,
                TextOpts::new(TextStyle::Small, color).max_width(x1 - keys_x),
            )?;
        }
        Ok(bottom)
    }

    /// What the open popup shows instead of its list, if anything (for
    /// tests and logs).
    pub fn popup_note(&self) -> Option<String> {
        let popup = self.popup.as_ref()?;
        self.note(popup, &self.entries(popup))
    }

    /// What `popup`, offering `entries`, shows instead of its list: a
    /// line, or a few.
    fn note(&self, popup: &Popup, entries: &[Entry]) -> Option<String> {
        if !popup.kind.searchable() {
            None
        } else if popup.kind == PopupKind::Font && self.families.is_none() {
            Some("Looking for fonts…".to_owned())
        } else if entries.is_empty() {
            Some(match popup.kind {
                PopupKind::Theme => self.no_theme_note(popup.search.text()),
                _ => "No font matches".to_owned(),
            })
        } else {
            None
        }
    }

    /// What the theme list says when the search `text` finds nothing:
    /// for Dracula PRO, which meltty cannot ship, where a bought copy's
    /// theme files go.
    fn no_theme_note(&self, text: &str) -> String {
        if !meltty_config::is_dracula_pro(text) {
            return "No theme matches".to_owned();
        }
        let folder = self
            .model
            .path()
            .and_then(|path| meltty_config::themes_dir(path))
            .map_or_else(
                || "the themes folder next to the config file".to_owned(),
                |dir| config::shown_path(&dir),
            );
        format!(
            "Dracula PRO is not built in: its licence forbids sharing it. Put the kitty .conf \
             files of your copy in {folder} and they show up here."
        )
    }

    fn popup(&mut self, p: &mut Painter<'_>, w: f32, h: f32) -> Result<(), AtlasReset> {
        let pal = p.pal;
        let Some(popup) = self.popup.clone() else {
            return Ok(());
        };
        // The anchor as drawn this frame.
        let anchor = self
            .hits
            .iter()
            .find(|hit| {
                hit.target == Target::Control(popup.option)
                    || (popup.kind == PopupKind::Color
                        && hit.target == Target::Swatch(popup.option))
            })
            .map_or(popup.anchor, |hit| hit.rect);
        let entries = self.entries(&popup);
        let item_h = p.px(ITEM_H);
        let pad = p.px(6.0);
        let search_h = if popup.kind.searchable() {
            p.px(CONTROL_H) + pad
        } else {
            0.0
        };
        let (cols, cell) = if popup.kind == PopupKind::Color {
            (8, p.px(26.0))
        } else {
            (1, item_h)
        };
        let rows_total = entries.len().div_ceil(cols);
        let width = match popup.kind {
            PopupKind::Color => cols as f32 * (cell + p.px(4.0)) + 2.0 * pad,
            PopupKind::Theme => anchor.width.max(p.px(360.0)),
            // Family names such as "JetBrainsMonoNL Nerd Font Propo" are long.
            PopupKind::Font => anchor.width.max(p.px(320.0)),
            PopupKind::Choice => anchor.width.max(p.px(220.0)),
        };
        let note = self.note(&popup, &entries);
        let note_w = width - 2.0 * pad;
        let note_lines = note
            .as_deref()
            .map(|note| wrap(p.font, note, TextStyle::Small, note_w, NOTE_LINES))
            .unwrap_or_default();
        let note_h = note_lines.len() as f32 * p.line(TextStyle::Small) + 2.0 * pad;
        let visible_rows = rows_total.clamp(1, POPUP_ROWS);
        let list_h = visible_rows as f32 * cell
            + if cols > 1 {
                (visible_rows as f32) * p.px(4.0)
            } else {
                0.0
            };
        let extra = if popup.kind == PopupKind::Color {
            p.line(TextStyle::Small) + pad
        } else {
            0.0
        };
        let height = list_h.max(note_h) + search_h + 2.0 * pad + extra;
        let below = anchor.bottom() + p.px(4.0);
        let y = if below + height <= h - p.px(8.0) {
            below
        } else {
            (anchor.y - p.px(4.0) - height).max(p.px(8.0))
        };
        let x = (anchor.right() - width).clamp(p.px(8.0), (w - width - p.px(8.0)).max(0.0));
        let rect = Rect::new(x, y, width, height);
        p.canvas.plane(None);
        // A soft shadow, then the popup.
        let shadow = Color::rgba(0, 0, 0, if pal.light { 40 } else { 90 });
        p.rounded(rect.inflate(p.px(1.0)), shadow, RADIUS + 1.0);
        p.bordered(rect, pal.popup, pal.border, RADIUS);
        // Clicks between the entries stay in the popup.
        self.hit_add(Target::Popup, rect);
        if let Some(open) = &mut self.popup {
            open.rect = rect;
        }
        let mut top = rect.y + pad;
        if popup.kind.searchable() {
            let field = Rect::new(rect.x + pad, top, rect.width - 2.0 * pad, p.px(CONTROL_H));
            let mut scroll = popup.search_scroll;
            let placeholder = if popup.kind == PopupKind::Theme {
                "Search themes"
            } else {
                "Search fonts"
            };
            let layout = p.field(
                field,
                popup.search.text(),
                placeholder,
                Some(&popup.search),
                &mut scroll,
                State::default(),
            )?;
            if let Some(pp) = &mut self.popup {
                pp.search_scroll = scroll;
            }
            self.ime_area = layout.caret;
            self.fields.push((Target::PopupSearch, layout));
            self.hit_add(Target::PopupSearch, field);
            top += search_h;
            let line_h = p.line(TextStyle::Small);
            for (i, line) in note_lines.iter().enumerate() {
                p.text(
                    field.x,
                    top + pad + i as f32 * line_h,
                    line,
                    TextOpts::new(TextStyle::Small, pal.dim).max_width(note_w),
                )?;
            }
        }
        let first = popup.scroll.min(rows_total.saturating_sub(visible_rows));
        for (n, entry) in entries
            .iter()
            .enumerate()
            .skip(first * cols)
            .take(visible_rows * cols)
        {
            let row = n / cols - first;
            let col = n % cols;
            let highlighted = n == popup.highlight;
            let hovered = self.hover == Some(Target::PopupItem(n));
            if cols > 1 {
                let cx = rect.x + pad + col as f32 * (cell + p.px(4.0));
                let cy = top + row as f32 * (cell + p.px(4.0));
                let r = Rect::new(cx, cy, cell, cell);
                let s = State {
                    focus: highlighted,
                    hover: hovered,
                    ..State::default()
                };
                p.swatch(r, entry.swatch, s);
                self.hit_add(Target::PopupItem(n), r);
                continue;
            }
            let r = Rect::new(
                rect.x + pad,
                top + row as f32 * cell,
                rect.width - 2.0 * pad,
                cell,
            );
            let check_w = p.px(22.0);
            match entry.style {
                EntryStyle::Section | EntryStyle::Group => {
                    let (style, colour) = if entry.style == EntryStyle::Section {
                        (TextStyle::Heading, pal.accent)
                    } else {
                        (TextStyle::Small, pal.dim)
                    };
                    let inner = Rect::new(r.x + p.px(8.0), r.y, r.width - p.px(8.0), r.height);
                    p.text_in(
                        inner,
                        &entry.label,
                        TextOpts::new(style, colour).max_width(inner.width),
                    )?;
                    continue;
                }
                EntryStyle::Item | EntryStyle::Variant => {}
            }
            if highlighted || hovered {
                p.rounded(
                    r,
                    if highlighted { pal.selected } else { pal.hover },
                    RADIUS - 2.0,
                );
            }
            if entry.checked {
                let cr = Rect::new(r.x, r.y, check_w, r.height);
                p.text_centred(cr, "✓", TextOpts::new(TextStyle::Body, pal.accent))?;
            }
            let indent = if entry.style == EntryStyle::Variant {
                p.px(12.0)
            } else {
                0.0
            };
            let mut inner = Rect::new(
                r.x + check_w + indent,
                r.y,
                r.width - check_w - indent - pad,
                r.height,
            );
            if let Some(strip) = &entry.strip {
                let strip_r = theme_strip(p, r, strip);
                inner.width = (strip_r.x - p.px(8.0) - inner.x).max(0.0);
            }
            p.text_in(
                inner,
                &entry.label,
                TextOpts::new(TextStyle::Body, pal.text).max_width(inner.width),
            )?;
            self.hit_add(Target::PopupItem(n), r);
        }
        if popup.kind == PopupKind::Color {
            let label = entries
                .get(popup.highlight)
                .map(|e| match &e.value {
                    Some(toml::Value::String(v)) => format!("{} {v}", e.label),
                    _ => e.label.clone(),
                })
                .unwrap_or_default();
            let ly = rect.bottom() - pad - p.line(TextStyle::Small);
            p.text(
                rect.x + pad,
                ly,
                &label,
                TextOpts::new(TextStyle::Small, pal.dim),
            )?;
        }
        Ok(())
    }
}

/// The theme picker's entries for the theme of `appearance`: a section
/// of the theme files the search `text` finds, one of that appearance's
/// themes, then one of the others, a family's themes under its name (a
/// family of one is listed by the theme's name), `current` ticked. A
/// theme set in the file but not offered (a theme file elsewhere) heads
/// the list. A search ranks as the command palette does
/// ([`themes::Rank`]): the best match first in each family, the family
/// with the best match first in each section, and a section whose best
/// match scores more than the others' first, so Enter takes the theme
/// the palette would.
fn theme_entries(
    text: &str,
    current: Option<&str>,
    appearance: Appearance,
    files: &[ThemeChoice],
) -> Vec<Entry> {
    let item = |label: &str, choice: &ThemeChoice, style: EntryStyle| Entry {
        label: label.to_owned(),
        value: Some(toml::Value::String(choice.name.clone())),
        swatch: None,
        checked: current == Some(choice.name.as_str()),
        style,
        strip: Some(choice.strip.map(color)),
    };
    let mut query = Query::new();
    query.set(text);
    let searching = !query.is_empty();
    let choices = themes::choices();
    let mut out = Vec::new();
    if let Some(name) = current
        && !choices.iter().chain(files).any(|c| c.name == name)
        && query
            .score(name, std::iter::empty(), "", &mut Vec::new())
            .is_some()
    {
        out.push(Entry {
            label: name.to_owned(),
            value: Some(toml::Value::String(name.to_owned())),
            swatch: None,
            checked: true,
            style: EntryStyle::Item,
            strip: None,
        });
    }
    // Each section with the score of its best theme.
    let mut sections: Vec<(i32, Vec<Entry>)> = Vec::new();
    let mut found = themes::search(files, &mut query);
    if searching {
        found.sort_by_key(|&(_, rank)| rank);
    }
    if let Some(&(_, best)) = found.first() {
        let mut section = vec![Entry::header("Theme files", EntryStyle::Section)];
        for (file, _) in found {
            section.push(item(&file.name, file, EntryStyle::Item));
        }
        sections.push((best.score(), section));
    }
    let order = match appearance {
        Appearance::Light => [(false, "Light"), (true, "Dark")],
        Appearance::Dark => [(true, "Dark"), (false, "Light")],
    };
    let found = themes::search(choices, &mut query);
    for (dark, title) in order {
        // The section's families, each in the order offered.
        let mut families: Vec<Vec<(&ThemeChoice, themes::Rank)>> = Vec::new();
        for &(choice, rank) in found.iter().filter(|(c, _)| c.dark == dark) {
            match families.last_mut() {
                Some(family) if family[0].0.family == choice.family => family.push((choice, rank)),
                _ => families.push(vec![(choice, rank)]),
            }
        }
        if searching {
            for family in &mut families {
                family.sort_by_key(|&(_, rank)| rank);
            }
            families.sort_by_key(|family| family[0].1);
        }
        let Some(best) = families.first().map(|family| family[0].1) else {
            continue;
        };
        let mut section = vec![Entry::header(title, EntryStyle::Section)];
        for family in families {
            if let [(only, _)] = family.as_slice() {
                section.push(item(&only.name, only, EntryStyle::Item));
                continue;
            }
            section.push(Entry::header(&family[0].0.family, EntryStyle::Group));
            for (choice, _) in family {
                section.push(item(variant_label(choice), choice, EntryStyle::Variant));
            }
        }
        sections.push((best.score(), section));
    }
    if searching {
        // Stable: equals keep files, this appearance, the other.
        sections.sort_by_key(|&(best, _)| std::cmp::Reverse(best));
    }
    out.extend(sections.into_iter().flat_map(|(_, entries)| entries));
    out
}

/// What a theme is listed as under its family's name: its variant
/// (`Mocha` under Catppuccin), or its name when it has no variant of its
/// own or is named as its family (`Tokyo Night`, not `Night`, under Tokyo
/// Night).
fn variant_label(choice: &ThemeChoice) -> &str {
    if choice.variant.is_empty() || choice.name == choice.family {
        &choice.name
    } else {
        &choice.variant
    }
}

/// Draw a theme's swatch strip at the right of `row`: its background
/// with the text colour and six colours on it. Returns where.
fn theme_strip(p: &mut Painter<'_>, row: Rect, strip: &[Color; 8]) -> Rect {
    let dot = p.px(9.0);
    let gap = p.px(3.0);
    let pad = p.px(5.0);
    let n = strip.len() - 1;
    let width = n as f32 * dot + (n - 1) as f32 * gap + 2.0 * pad;
    let height = dot + 2.0 * pad;
    let rect = Rect::new(
        row.right() - p.px(6.0) - width,
        row.y + (row.height - height) / 2.0,
        width,
        height,
    );
    p.bordered(rect, strip[0], mix(strip[0], strip[1], 0.25), 4.0);
    for (i, colour) in strip[1..].iter().enumerate() {
        let x = rect.x + pad + i as f32 * (dot + gap);
        p.rounded(Rect::new(x, rect.y + pad, dot, dot), *colour, 2.0);
    }
    rect
}

fn value_is_empty(value: Option<&toml::Value>) -> bool {
    match value {
        None => true,
        Some(toml::Value::String(s)) => s.is_empty(),
        _ => false,
    }
}

fn contains(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

/// A key combo as the file writes it, for logs and tests.
pub fn combo_text(combo: &KeyCombo, platform: Platform) -> String {
    format_combo(combo, platform)
}

/// `path` shortened from the front, a directory at a time
/// (`…/meltty/work.toml`), to fit `width` as `measure` measures text; the
/// file name alone when even that does not fit (drawing cuts it).
fn fit_path(path: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if measure(path) <= width {
        return path.to_owned();
    }
    let mut rest = path;
    while let Some((i, _)) = rest.char_indices().skip(1).find(|&(_, c)| c == '/') {
        rest = &rest[i..];
        let cut = format!("…{rest}");
        if measure(&cut) <= width {
            return cut;
        }
    }
    rest.trim_start_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_palette::{CommandPalette, Entry as PaletteEntry, Section};

    /// The theme Enter takes in the theme picker for `appearance` after
    /// typing `text`.
    fn picked(text: &str, appearance: Appearance) -> Option<String> {
        let entries = theme_entries(text, None, appearance, &[]);
        let first = entries.into_iter().find(Entry::selectable)?;
        Some(first.value?.as_str()?.to_owned())
    }

    #[test]
    fn a_theme_named_as_its_family_is_listed_by_its_name() {
        let label = |name: &str| {
            let choice = crate::settings::themes::choices()
                .iter()
                .find(|c| c.name == name)
                .expect("a built-in theme");
            variant_label(choice).to_owned()
        };
        assert_eq!(label("Tokyo Night"), "Tokyo Night");
        assert_eq!(label("Tokyo Night Day"), "Day");
    }

    #[test]
    fn a_theme_search_ranks_exact_names_first() {
        use Appearance::{Dark, Light};
        assert_eq!(picked("nord", Dark).as_deref(), Some("Nord"));
        assert_eq!(picked("nord", Light).as_deref(), Some("Nord"));
        assert_eq!(picked("dracula", Dark).as_deref(), Some("Dracula"));
        assert_eq!(picked("tokyo night", Dark).as_deref(), Some("Tokyo Night"));
        // Equals in the two sections: the list's own appearance first.
        assert_eq!(picked("solar", Dark).as_deref(), Some("Solarized Dark"));
        assert_eq!(picked("solar", Light).as_deref(), Some("Solarized Light"));
        // A better match in the other section comes first.
        assert_eq!(
            picked("night owl light", Dark).as_deref(),
            Some("Light Owl")
        );
        // The family with the best match first, its best match first.
        let labels: Vec<String> = theme_entries("nord", None, Appearance::Dark, &[])
            .into_iter()
            .map(|e| e.label)
            .collect();
        assert_eq!(labels[..3], ["Dark", "Nord", "Nordfox"], "{labels:?}");
        let labels: Vec<String> = theme_entries("tokyo", None, Appearance::Dark, &[])
            .into_iter()
            .map(|e| e.label)
            .collect();
        assert_eq!(
            labels[..3],
            ["Dark", "Tokyo Night", "Tokyo Night"],
            "{labels:?}"
        );
    }

    #[test]
    fn the_theme_picker_and_the_palette_pick_the_same_theme() {
        let entries = || {
            themes::choices()
                .iter()
                .map(|c| {
                    let section = if c.dark {
                        Section::Dark
                    } else {
                        Section::Light
                    };
                    PaletteEntry::theme(&c.name, c.keywords(), section, c.strip)
                })
                .collect::<Vec<_>>()
        };
        for text in [
            "nord",
            "dracula",
            "solar",
            "rose",
            "rose moon",
            "night",
            "one dark",
            "tokyo",
            "gruvbox",
            "mocha",
            "github dark",
            "frappe",
            "light",
            "dark",
            "everforest soft",
            "kanagawa",
            "material",
            "zen",
        ] {
            let mut palette = CommandPalette::themes(entries(), None, true);
            palette.insert(text);
            let chosen = palette.selected().map(|e| e.title.clone());
            // The palette lists light themes first, as the light list does.
            assert_eq!(picked(text, Appearance::Light), chosen, "{text}");
        }
    }

    #[test]
    fn paths_are_shortened_a_directory_at_a_time() {
        let chars = |t: &str| t.chars().count() as f32;
        let path = "~/.config/meltty/work.toml";
        assert_eq!(fit_path(path, 40.0, chars), path);
        assert_eq!(fit_path(path, 26.0, chars), path);
        assert_eq!(fit_path(path, 25.0, chars), "…/meltty/work.toml");
        assert_eq!(fit_path("/Users/me/a.toml", 12.0, chars), "…/me/a.toml");
        assert_eq!(fit_path(path, 12.0, chars), "…/work.toml");
        assert_eq!(fit_path(path, 5.0, chars), "work.toml");
        assert_eq!(fit_path("/é/ü/x.toml", 8.0, chars), "…/x.toml");
        assert_eq!(fit_path("work.toml", 3.0, chars), "work.toml");
    }
}
