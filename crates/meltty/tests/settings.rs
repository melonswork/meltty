//! The settings window driven like a user would: frames drawn headlessly,
//! clicks on the controls where they were drawn, keys and typing, and the
//! config file checked after each change. Tests skip (pass with a note)
//! on machines without a GPU.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use meltty_app::config;
use meltty_app::paint::fonts::Fonts;
use meltty_app::script::key_event;
use meltty_app::settings::draw::{Canvas, Palette, UiFont};
use meltty_app::settings::model::Model;
use meltty_app::settings::text_field::MemoryClipboard;
use meltty_app::settings::view::{Effect, SettingsView, Target};
use meltty_app::snapshot_mode::render_scene;
use meltty_config::edit::NEW_FILE_HEADER as HEADER;
use meltty_config::options::{Page, options};
use meltty_config::{Action, Appearance, Config, Platform};
use meltty_input::KeyCombo;
use meltty_render::{Color, Scene};

mod common;
use common::Gpu;

const SCALE: f32 = 2.0;
const WIDTH: u32 = 1960;
const HEIGHT: u32 = 1360;

/// A settings window over a config file in a temporary directory.
struct Harness {
    view: SettingsView,
    font: UiFont,
    renderer: Gpu,
    canvas: Canvas,
    scene: Scene,
    clipboard: MemoryClipboard,
    now: Instant,
    path: PathBuf,
    effects: Vec<Effect>,
    /// The window's size, physical pixels.
    size: (u32, u32),
    _dir: tempfile::TempDir,
}

impl Harness {
    /// The window on `page`, the file holding `src` (`None`: no file),
    /// or `None` without a GPU.
    fn new(src: Option<&str>, page: Page) -> Option<Harness> {
        // One test at a time on the GPU (see common::gpu).
        let renderer = common::gpu()?;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meltty.toml");
        if let Some(src) = src {
            fs::write(&path, src).unwrap();
        }
        let platform = Platform::current();
        let config = meltty_config::load_for(&path, platform)
            .map(|l| l.config)
            .unwrap_or_else(|_| Config::default_for(platform));
        let spec = config::font_spec(&config);
        let index = Fonts::new(None, &spec, SCALE)
            .expect("fonts")
            .index()
            .clone();
        let font = UiFont::new(index, &spec, SCALE).expect("interface font");
        let model = Model::new(&config, Some(path.clone()), platform, Appearance::Dark);
        let mut h = Harness {
            view: SettingsView::new(model, page),
            font,
            renderer,
            canvas: Canvas::default(),
            scene: Scene::new(),
            clipboard: MemoryClipboard::default(),
            now: Instant::now(),
            path,
            effects: Vec::new(),
            size: (WIDTH, HEIGHT),
            _dir: dir,
        };
        h.frame();
        Some(h)
    }

    /// Draw a frame, letting the scrolling settle.
    fn frame(&mut self) {
        self.view.settle();
        meltty_app::settings::build_frame(
            &mut self.view,
            &mut self.font,
            &mut self.renderer,
            &mut self.canvas,
            &mut self.scene,
            self.size,
            self.now,
        );
    }

    /// Make the window `width` by `height` physical pixels and draw it.
    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width, height);
        self.frame();
    }

    fn later(&mut self) {
        self.now += Duration::from_millis(100);
    }

    fn take(&mut self, effects: Vec<Effect>) {
        self.effects.extend(effects);
        // As the window does after input.
        self.effects.extend(self.view.take_preview());
        self.frame();
    }

    /// The system switches to `appearance`, as the application tells the
    /// window.
    fn switch_appearance(&mut self, appearance: Appearance) {
        let config = self.view.model().config().clone();
        let preview = self.view.set_system_appearance(appearance, &config);
        self.effects.extend(preview);
        self.frame();
    }

    /// Move the pointer over `target`.
    fn hover(&mut self, target: Target) {
        let rect = self
            .view
            .target_rect(target)
            .unwrap_or_else(|| panic!("{target:?} is not on screen"));
        self.view
            .pointer_moved(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        self.take(Vec::new());
    }

    /// The previews asked for since the last call, in order: `Some` a
    /// configuration for the terminal windows to show, `None` back to the
    /// one in effect.
    fn take_previews(&mut self) -> Vec<Option<Config>> {
        let mut previews = Vec::new();
        self.effects.retain(|e| match e {
            Effect::Preview(config) => {
                previews.push(config.as_deref().cloned());
                false
            }
            _ => true,
        });
        previews
    }

    /// Scroll the page down until `target` is on screen.
    fn reveal(&mut self, target: Target) {
        self.view.wheel(1000.0, false, SCALE);
        self.frame();
        for _ in 0..100 {
            if self.shown(target) {
                return;
            }
            self.view.wheel(-1.0, false, SCALE);
            self.frame();
        }
        panic!("{target:?} is not on the page");
    }

    /// Click the middle of `target`.
    fn click(&mut self, target: Target) {
        let rect = self
            .view
            .target_rect(target)
            .unwrap_or_else(|| panic!("{target:?} is not on screen"));
        self.click_at(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    }

    fn click_at(&mut self, x: f32, y: f32) {
        self.later();
        self.view.pointer_moved(x, y);
        let effects = self.view.mouse_button(true, self.now);
        self.view.mouse_button(false, self.now);
        self.take(effects);
    }

    /// Press a key combo as written in the file (`cmd+w`, `enter`).
    fn key(&mut self, combo: &str) {
        self.later();
        let combo: KeyCombo = combo.parse().unwrap();
        let key = key_event(combo);
        self.view.set_modifiers(key.mods);
        let effects = self.view.key(&key, &mut self.clipboard, self.now);
        self.view.set_modifiers(Default::default());
        self.take(effects);
    }

    /// Type text into the focused field.
    fn type_text(&mut self, text: &str) {
        self.later();
        self.view.text(text);
        self.frame();
    }

    /// Stop typing for a second.
    fn pause(&mut self) {
        self.now += Duration::from_secs(1);
        self.frame();
    }

    fn file(&self) -> String {
        fs::read_to_string(&self.path).unwrap_or_default()
    }

    fn shown(&self, target: Target) -> bool {
        self.view.target_rect(target).is_some()
    }

    fn applied(&self) -> usize {
        self.effects
            .iter()
            .filter(|e| matches!(e, Effect::Apply(_)))
            .count()
    }

    /// The colour of a physical pixel of the last frame.
    fn pixel(&mut self, x: u32, y: u32) -> [u8; 3] {
        let (width, height) = self.size;
        let image = render_scene(&mut self.renderer, &self.scene, width, height).expect("render");
        let [r, g, b, _] = image.pixel(x, y).expect("inside");
        [r, g, b]
    }

    /// How many pixels of the area from `top` to `bottom` and `left` to
    /// `right` (physical pixels) differ from its first one: whether
    /// something is drawn there.
    fn ink(&mut self, top: f32, bottom: f32, left: f32, right: f32) -> usize {
        let (width, height) = self.size;
        let image = render_scene(&mut self.renderer, &self.scene, width, height).expect("render");
        let (x0, x1) = (left.ceil() as u32, right.floor() as u32);
        let (y0, y1) = (top.ceil() as u32, bottom.floor() as u32);
        let first = image.pixel(x0, y0).expect("inside");
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y) != Some(first))
            .count()
    }
}

fn row(path: &str) -> usize {
    options()
        .iter()
        .position(|o| o.path == path)
        .unwrap_or_else(|| panic!("no row for {path}"))
}

/// The platform's primary modifier, as the file writes it.
fn primary() -> &'static str {
    match Platform::current() {
        Platform::MacOs => "cmd",
        Platform::Linux => "ctrl",
    }
}

#[test]
fn a_switch_writes_its_option_and_back_to_the_default_removes_it() {
    let Some(mut h) = Harness::new(Some("# mine\n"), Page::Appearance) else {
        return;
    };
    let ligatures = row("font.ligatures");
    h.click(Target::Control(ligatures));
    assert_eq!(h.file(), "# mine\n\n[font]\nligatures = false\n");
    assert_eq!(h.applied(), 1);
    // Modified: the row offers a reset.
    assert!(h.shown(Target::Reset(ligatures)));
    h.click(Target::Control(ligatures));
    assert_eq!(h.file(), "# mine\n", "the default is not written");
    assert!(!h.shown(Target::Reset(ligatures)));
}

#[test]
fn a_missing_file_is_created_on_the_first_change() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    assert!(!h.path.exists());
    h.click(Target::Control(row("font.thicken")));
    let text = h.file();
    assert!(text.starts_with("# meltty configuration."), "{text}");
    assert!(text.ends_with("[font]\nthicken = true\n"), "{text}");
}

#[test]
fn a_number_field_is_written_on_enter_not_while_typing() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let size = row("font.size");
    h.click(Target::Field(size));
    assert_eq!(h.view.focus(), Some(Target::Field(size)));
    h.key(&format!("{}+a", primary()));
    h.type_text("15");
    h.pause();
    assert!(!h.path.exists(), "not while typing, pause or not");
    h.key("enter");
    assert!(h.file().ends_with("[font]\nsize = 15.0\n"), "{}", h.file());
    // Out of range: shown on the row, not written.
    h.key(&format!("{}+a", primary()));
    h.type_text("2");
    h.key("enter");
    assert!(h.file().ends_with("size = 15.0\n"));
    // Escape puts the written value back; the steppers step from it.
    h.key("escape");
    h.click(Target::StepUp(size));
    assert!(h.file().ends_with("size = 16.0\n"), "{}", h.file());
    h.click(Target::Reset(size));
    assert!(!h.file().contains("size"), "{}", h.file());
}

#[test]
fn a_number_typed_halfway_is_never_applied() {
    // `2` on the way to 20000 scrollback lines would drop the scrollback
    // of every pane.
    let Some(mut h) = Harness::new(None, Page::Terminal) else {
        return;
    };
    let lines = row("terminal.scrollback_lines");
    h.reveal(Target::Field(lines));
    let select_all = format!("{}+a", primary());
    h.click(Target::Field(lines));
    h.key(&select_all);
    h.type_text("2");
    h.pause();
    h.type_text("0000");
    h.pause();
    assert_eq!(h.applied(), 0);
    assert!(!h.path.exists());
    // Escape gives back the value from before the typing, so leaving the
    // field writes nothing.
    h.key("escape");
    h.click_at(5.0, (HEIGHT - 5) as f32);
    assert_ne!(h.view.focus(), Some(Target::Field(lines)));
    assert!(!h.path.exists(), "{}", h.file());
    // Leaving the field writes what it says, once.
    h.click(Target::Field(lines));
    h.key(&select_all);
    h.type_text("2");
    h.pause();
    h.type_text("0000");
    h.key("tab");
    assert_eq!(h.applied(), 1);
    assert!(
        h.file().ends_with("[terminal]\nscrollback_lines = 20000\n"),
        "{}",
        h.file()
    );
}

#[test]
fn enter_writes_a_text_field_at_once() {
    let Some(mut h) = Harness::new(None, Page::Terminal) else {
        return;
    };
    let shell = row("terminal.shell");
    h.click(Target::Field(shell));
    h.type_text("/bin/zsh");
    h.key("enter");
    assert!(
        h.file().ends_with("[terminal]\nshell = \"/bin/zsh\"\n"),
        "{}",
        h.file()
    );
}

#[test]
fn list_items_holding_a_comma_stay_whole() {
    let src = "[terminal]\nshell_args = [\"-c\", \"exec tmux new -s a,b\"]\n";
    let Some(mut h) = Harness::new(Some(src), Page::Terminal) else {
        return;
    };
    let args = row("terminal.shell_args");
    h.click(Target::Field(args));
    h.key("end");
    h.type_text(", -x");
    h.key("enter");
    assert_eq!(
        h.file(),
        "[terminal]\nshell_args = [\"-c\", \"exec tmux new -s a,b\", \"-x\"]\n"
    );
}

#[test]
fn dropdowns_open_and_take_a_choice_from_the_keyboard() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let style = row("cursor.style");
    h.reveal(Target::Control(style));
    h.click(Target::Control(style));
    assert!(h.shown(Target::PopupItem(0)), "the list is open");
    // Block is chosen; one down is Bar.
    h.key("down");
    h.key("enter");
    assert!(!h.shown(Target::PopupItem(0)), "closed");
    assert!(
        h.file().ends_with("[cursor]\nstyle = \"bar\"\n"),
        "{}",
        h.file()
    );
    // Escape closes without a change.
    h.click(Target::Control(style));
    h.key("down");
    h.key("escape");
    assert!(h.file().ends_with("style = \"bar\"\n"));
    // A click outside closes it too.
    h.click(Target::Control(style));
    h.click_at(5.0, (HEIGHT - 5) as f32);
    assert!(!h.shown(Target::PopupItem(0)));
}

/// Row `label` of the open popup.
fn popup_row(h: &Harness, label: &str) -> Target {
    let rows = h.view.popup_rows();
    let n = rows
        .iter()
        .position(|(l, choice)| l == label && *choice)
        .unwrap_or_else(|| panic!("no {label} in {rows:?}"));
    Target::PopupItem(n)
}

#[test]
fn themes_preview_in_the_terminal_windows_until_one_is_chosen() {
    let src = "# mine\ntheme = \"Nord\"\n";
    let Some(mut h) = Harness::new(Some(src), Page::Appearance) else {
        return;
    };
    let dark = row("theme.dark");
    let in_effect = h.view.model().config().colors.background;
    h.click(Target::Control(dark));
    assert!(
        h.take_previews().is_empty(),
        "the theme in effect is not previewed"
    );
    // The highlighted theme shows; the file stays as it was.
    h.key("down");
    let previews = h.take_previews();
    let [Some(shown)] = previews.as_slice() else {
        panic!("one preview: {previews:?}");
    };
    assert_ne!(shown.colors.background, in_effect);
    assert_eq!(h.file(), src);
    // Escape goes back.
    h.key("escape");
    assert_eq!(h.take_previews(), vec![None]);
    assert_eq!(h.file(), src);
    // So does the pointer: over a theme it shows, over the one in effect
    // it goes back.
    h.click(Target::Control(dark));
    let other = popup_row(&h, "Carbonfox");
    let current = popup_row(&h, "Nord");
    h.hover(other);
    assert!(matches!(h.take_previews().as_slice(), [Some(_)]));
    h.hover(current);
    assert_eq!(h.take_previews(), vec![None]);
    // Choosing writes the theme, which the windows apply in place of the
    // preview. One theme becomes Zed's table: that theme, always.
    h.hover(other);
    assert!(matches!(h.take_previews().as_slice(), [Some(_)]));
    h.click(other);
    assert_eq!(
        h.file(),
        "# mine\ntheme = { mode = \"dark\", dark = \"Carbonfox\" }\n"
    );
    assert_eq!(h.applied(), 1);
    assert!(h.take_previews().is_empty());
}

#[test]
fn the_light_theme_is_previewed_on_a_dark_system() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let light = meltty_config::builtin_theme("meltty Light").unwrap();
    assert_ne!(h.view.model().config().colors.background, light.background);
    // The light theme is not in effect: its list shows it.
    h.click(Target::Control(row("theme.light")));
    let previews = h.take_previews();
    let [Some(shown)] = previews.as_slice() else {
        panic!("one preview: {previews:?}");
    };
    assert_eq!(shown.colors.background, light.background);
    h.key("escape");
    assert_eq!(h.take_previews(), vec![None]);
    assert!(!h.path.exists(), "nothing written");
}

#[test]
fn one_theme_s_other_appearance_is_previewed_from_its_list() {
    // Catppuccin Latte, always: the dark theme's list shows meltty Dark,
    // the theme it ticks, on a dark system too.
    let src = "theme = \"Catppuccin Latte\"\n";
    let Some(mut h) = Harness::new(Some(src), Page::Appearance) else {
        return;
    };
    let dark = meltty_config::builtin_theme("meltty Dark").unwrap();
    h.click(Target::Control(row("theme.dark")));
    let previews = h.take_previews();
    let [Some(shown)] = previews.as_slice() else {
        panic!("one preview: {previews:?}");
    };
    assert_eq!(shown.colors.background, dark.background);
    h.hover(popup_row(&h, "Mirage"));
    h.hover(popup_row(&h, "meltty Dark"));
    let previews = h.take_previews();
    let [Some(_), Some(shown)] = previews.as_slice() else {
        panic!("two previews: {previews:?}");
    };
    assert_eq!(shown.colors.background, dark.background);
    h.key("escape");
    assert_eq!(h.take_previews(), vec![None]);
    // Nord, always, on a light system: the light theme's list.
    let Some(mut h) = Harness::new(Some("theme = \"Nord\"\n"), Page::Appearance) else {
        return;
    };
    h.switch_appearance(Appearance::Light);
    h.click(Target::Control(row("theme.light")));
    let previews = h.take_previews();
    let [Some(shown)] = previews.as_slice() else {
        panic!("one preview: {previews:?}");
    };
    let light = meltty_config::builtin_theme("meltty Light").unwrap();
    assert_eq!(shown.colors.background, light.background);
    h.key("escape");
    assert_eq!(h.take_previews(), vec![None]);
    // Its own list has it in effect: nothing to preview.
    h.click(Target::Control(row("theme.dark")));
    assert!(h.take_previews().is_empty());
    assert_eq!(h.file(), "theme = \"Nord\"\n");
}

#[test]
fn the_theme_picker_has_light_and_dark_sections_and_a_search() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("theme.light")));
    assert_eq!(h.view.focus(), Some(Target::PopupSearch));
    let rows = h.view.popup_rows();
    let at = |label: &str| rows.iter().position(|(l, _)| l == label).unwrap();
    assert_eq!(rows[0], ("Light".to_owned(), false), "light themes first");
    assert!(at("Light") < at("Catppuccin Latte"));
    assert!(at("Catppuccin Latte") < at("Dark"));
    assert!(at("Dark") < at("Mocha"), "then the dark ones");
    assert!(at("Catppuccin") < at("Mocha"), "a family's under its name");
    // Headers are not choices: a click on one keeps the list open.
    h.click_at(
        h.view.target_rect(popup_row(&h, "meltty Light")).unwrap().x + 4.0,
        h.view.target_rect(popup_row(&h, "meltty Light")).unwrap().y - 4.0,
    );
    assert!(!h.view.popup_rows().is_empty());
    // Typing searches; the arrows skip the headers.
    h.type_text("solar");
    let labels: Vec<String> = h.view.popup_rows().into_iter().map(|(l, _)| l).collect();
    assert_eq!(
        labels,
        ["Light", "Solarized Light", "Dark", "Solarized Dark"],
        "{labels:?}"
    );
    // Space is typed too, not a choice.
    h.key("space");
    assert!(!h.view.popup_rows().is_empty(), "still open");
    assert!(!h.path.exists(), "nothing chosen");
    h.key("backspace");
    h.key("enter");
    assert_eq!(
        h.file(),
        format!("{HEADER}theme = {{ light = \"Solarized Light\" }}\n")
    );
    // The dark theme's list has the dark themes first.
    h.click(Target::Control(row("theme.dark")));
    assert_eq!(h.view.popup_rows()[0], ("Dark".to_owned(), false));
    h.type_text("solar");
    h.key("down");
    h.key("enter");
    assert_eq!(
        h.file(),
        format!("{HEADER}theme = {{ light = \"Solarized Light\", dark = \"Solarized Light\" }}\n"),
        "the arrows go on into the other section"
    );
}

#[test]
fn the_theme_search_finds_aliases_variants_and_other_spellings() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("theme.dark")));
    let labels =
        |h: &Harness| -> Vec<String> { h.view.popup_rows().into_iter().map(|(l, _)| l).collect() };
    for (typed, rows) in [
        ("rose", &["Dark", "Rosé Pine", "Rosé Pine", "Moon"][..]),
        ("frappe", &["Dark", "Catppuccin Frappé"]),
        ("main", &["Dark", "Rosé Pine"]),
        ("catppuccin-mocha", &["Dark", "Catppuccin Mocha"]),
        ("night owl light", &["Light", "Light Owl"]),
    ] {
        h.key(&format!("{}+a", primary()));
        h.key("backspace");
        h.type_text(typed);
        // The best matches first; looser ones may follow.
        let found = labels(&h);
        assert_eq!(found[..rows.len().min(found.len())], *rows, "{typed}");
    }
    // Enter takes the first theme found.
    h.key("enter");
    assert_eq!(
        h.file(),
        format!("{HEADER}theme = {{ dark = \"Light Owl\" }}\n")
    );
}

#[test]
fn a_theme_search_takes_the_exact_name_first() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    // Nightfox's family comes before Nord's, Nordfox in it.
    h.click(Target::Control(row("theme.dark")));
    h.type_text("nord");
    let found: Vec<String> = h.view.popup_rows().into_iter().map(|(l, _)| l).collect();
    assert_eq!(found[..3], ["Dark", "Nord", "Nordfox"], "{found:?}");
    h.key("enter");
    assert_eq!(h.file(), format!("{HEADER}theme = {{ dark = \"Nord\" }}\n"));
}

#[test]
fn a_theme_search_that_finds_nothing_says_so() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("theme.dark")));
    // Below the search field.
    let below = |h: &Harness| {
        let popup = h.view.target_rect(Target::Popup).expect("open");
        let search = h.view.target_rect(Target::PopupSearch).expect("a search");
        (
            search.bottom() + 4.0,
            popup.bottom() - 4.0,
            search.x,
            search.right(),
        )
    };
    h.type_text("zzz");
    assert!(h.view.popup_rows().is_empty());
    let (top, bottom, left, right) = below(&h);
    assert!(h.ink(top, bottom, left, right) > 50, "a note");
}

#[test]
fn a_search_for_dracula_pro_says_where_a_bought_copy_goes() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("theme.dark")));
    h.type_text("zzz");
    assert_eq!(h.view.popup_note().as_deref(), Some("No theme matches"));
    let popup = h.view.target_rect(Target::Popup).expect("open");
    h.key(&format!("{}+a", primary()));
    h.type_text("dracula pro");
    assert!(h.view.popup_rows().is_empty());
    let note = h.view.popup_note().expect("a note");
    let themes = h.path.parent().unwrap().join("themes");
    assert!(note.starts_with("Dracula PRO is not built in"), "{note}");
    assert!(
        note.contains(&config::shown_path(&themes)),
        "the folder: {note}"
    );
    // Several lines, in a taller popup.
    let taller = h.view.target_rect(Target::Popup).expect("open");
    assert!(taller.height > popup.height, "{taller:?} {popup:?}");
    let search = h.view.target_rect(Target::PopupSearch).unwrap();
    let line = 2.0 * 14.0;
    let lower = (search.bottom() + 2.0 * line, taller.bottom() - 2.0);
    assert!(
        h.ink(lower.0, lower.1, search.x, search.right()) > 50,
        "a second line"
    );
    // Its kitty files, once there, are listed.
    fs::create_dir(&themes).unwrap();
    let mut kitty = String::from("foreground #f8f8f2\nbackground #22212c\n");
    for i in 0..16 {
        kitty.push_str(&format!("color{i} #{:06x}\n", 0x0f0f0f * (i + 1)));
    }
    fs::write(themes.join("dracula-pro.conf"), kitty).unwrap();
    h.key("escape");
    h.click(Target::Control(row("theme.dark")));
    h.type_text("dracula pro");
    let rows = h.view.popup_rows();
    assert_eq!(rows.first().map(|r| r.0.as_str()), Some("Theme files"));
    assert_eq!(rows.get(1).map(|r| r.0.as_str()), Some("dracula-pro"));
    assert_eq!(h.view.popup_note(), None);
}

#[test]
fn theme_files_next_to_the_config_file_are_offered() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let themes = h.path.parent().unwrap().join("themes");
    fs::create_dir(&themes).unwrap();
    let dark = meltty_config::builtin_theme("Nord").unwrap();
    let mut ember = format!(
        "foreground = \"{}\"\nbackground = \"{}\"\n",
        dark.foreground, dark.background
    );
    for (table, colors) in [("normal", &dark.normal), ("bright", &dark.bright)] {
        ember.push_str(&format!("[{table}]\n"));
        let names = [
            "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
        ];
        for (name, c) in names.iter().zip(colors.to_array()) {
            ember.push_str(&format!("{name} = \"{c}\"\n"));
        }
    }
    fs::write(themes.join("Ember.toml"), ember).unwrap();
    h.click(Target::Control(row("theme.dark")));
    let rows = h.view.popup_rows();
    assert_eq!(rows[0], ("Theme files".to_owned(), false), "{rows:?}");
    assert_eq!(rows[1], ("Ember".to_owned(), true));
    // It previews and is written by the name that selects it.
    h.hover(popup_row(&h, "Ember"));
    let previews = h.take_previews();
    let [Some(shown)] = previews.as_slice() else {
        panic!("one preview: {previews:?}");
    };
    assert_eq!(shown.colors.background, dark.background);
    h.click(popup_row(&h, "Ember"));
    assert_eq!(
        h.file(),
        format!("{HEADER}theme = {{ dark = \"Ember\" }}\n")
    );
    let applied = h.effects.iter().find_map(|e| match e {
        Effect::Apply(loaded) => Some(loaded),
        _ => None,
    });
    assert!(applied.expect("applied").diagnostics.is_empty());
    // The row shows it, and the list ticks it.
    h.click(Target::Control(row("theme.dark")));
    let entries = h.view.popup_rows();
    assert_eq!(entries[1], ("Ember".to_owned(), true));
    assert!(
        !entries.iter().skip(2).any(|(l, _)| l == "Ember"),
        "listed once"
    );
}

#[test]
fn the_theme_mode_is_a_dropdown() {
    let Some(mut h) = Harness::new(Some("theme = \"Nord\"\n"), Page::Appearance) else {
        return;
    };
    let mode = row("theme.mode");
    h.click(Target::Control(mode));
    assert_eq!(
        h.view.popup_rows(),
        [
            ("Follow the system".to_owned(), true),
            ("Always light".to_owned(), true),
            ("Always dark".to_owned(), true),
        ]
    );
    // Choosing what the one theme already says leaves it as written.
    h.click(popup_row(&h, "Always dark"));
    h.click(Target::Control(row("theme.dark")));
    h.key("enter");
    assert_eq!(h.file(), "theme = \"Nord\"\n");
    assert_eq!(h.applied(), 0);
    h.click(Target::Control(mode));
    h.click(popup_row(&h, "Follow the system"));
    assert_eq!(h.file(), "theme = { dark = \"Nord\" }\n");
    // Back to meltty's own themes: nothing is left to write.
    h.click(Target::Reset(row("theme.dark")));
    assert_eq!(h.file(), "");
}

#[test]
fn the_theme_section_s_dropdowns_line_up() {
    let Some(h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let rect = |path: &str| h.view.target_rect(Target::Control(row(path))).unwrap();
    let mode = rect("theme.mode");
    for path in ["theme.light", "theme.dark", "font.family"] {
        let other = rect(path);
        assert_eq!((other.x, other.width), (mode.x, mode.width), "{path}");
    }
}

#[test]
fn a_click_inside_the_font_list_keeps_its_search_focused() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("font.family")));
    assert_eq!(h.view.focus(), Some(Target::PopupSearch));
    // The padding under the last font.
    let list = h.view.target_rect(Target::Popup).expect("the list is open");
    h.click_at(list.x + list.width / 2.0, list.bottom() - 2.0);
    assert!(h.shown(Target::Popup), "still open");
    assert_eq!(h.view.focus(), Some(Target::PopupSearch));
}

#[test]
fn the_font_list_highlights_the_font_in_use_once_the_families_arrive() {
    let src = "[font]\nfamily = \"Zeta Mono\"\n";
    let Some(mut h) = Harness::new(Some(src), Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("font.family")));
    assert!(h.view.wants_families());
    assert_eq!(h.view.popup_highlight().as_deref(), Some("Zeta Mono"));
    // The installed families arrive (the window lists them on a thread),
    // the one in use far down the list.
    let mut families: Vec<String> = (0..30).map(|n| format!("Alpha Mono {n:02}")).collect();
    families.push("Zeta Mono".to_owned());
    families.push("Zulu Mono".to_owned());
    h.view.set_families(families);
    h.frame();
    assert_eq!(h.view.popup_highlight().as_deref(), Some("Zeta Mono"));
    assert!(h.shown(popup_row(&h, "Zeta Mono")), "scrolled into view");
    // Enter keeps it.
    h.key("enter");
    assert!(!h.shown(Target::Popup), "closed");
    assert_eq!(h.file(), src);
    assert_eq!(h.applied(), 0);
}

#[test]
fn search_finds_options_on_every_page() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let opacity = row("window.opacity");
    let size = row("font.size");
    assert!(!h.shown(Target::Field(opacity)));
    // Typing with nothing focused searches.
    h.type_text("x");
    h.key("o");
    h.key("p");
    assert_eq!(h.view.query(), "op", "typed keys go to the search field");
    h.key("backspace");
    h.key("backspace");
    h.type_text("opacity");
    assert!(h.shown(Target::Field(opacity)));
    assert!(!h.shown(Target::Field(size)));
    // By key.
    h.key(&format!("{}+a", primary()));
    h.type_text("window.padding");
    assert!(h.shown(Target::Field(row("window.padding.x"))));
    assert!(!h.shown(Target::Field(opacity)));
    // Escape clears the search, a second one leaves the field.
    h.key("escape");
    assert_eq!(h.view.query(), "");
    assert!(h.shown(Target::Field(size)));
    h.key("escape");
    assert_eq!(h.view.focus(), None);
}

#[test]
fn tab_moves_the_focus_through_the_controls() {
    let Some(mut h) = Harness::new(None, Page::Window) else {
        return;
    };
    h.key("tab");
    assert_eq!(h.view.focus(), Some(Target::Search));
    h.key("tab");
    assert_eq!(h.view.focus(), Some(Target::Pages));
    // Arrows on the page list change the page.
    h.key("down");
    assert_eq!(h.view.page(), Page::Tabs);
    h.key("up");
    assert_eq!(h.view.page(), Page::Window);
    h.key("shift+tab");
    assert_eq!(h.view.focus(), Some(Target::Search));
    // Space presses a focused switch.
    let blur = row("window.blur");
    while h.view.focus() != Some(Target::Control(blur)) {
        h.key("tab");
    }
    h.key("space");
    assert!(
        h.file().ends_with("[window]\nblur = true\n"),
        "{}",
        h.file()
    );
}

#[test]
fn the_page_list_switches_pages() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Page(Page::Mouse));
    assert_eq!(h.view.page(), Page::Mouse);
    assert!(h.shown(Target::Control(row("mouse.hide_while_typing"))));
    assert!(!h.shown(Target::Control(row("font.ligatures"))));
}

#[test]
fn the_smallest_window_still_shows_the_file_it_edits() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let item = |h: &Harness, page| h.view.target_rect(Target::Page(page)).expect("a page");
    // Room to spare: the pages are as tall as they get.
    assert_eq!(item(&h, Page::Appearance).height, 30.0 * SCALE);
    let (width, height) = meltty_app::settings::window::MIN_SIZE;
    h.resize(
        (width as f32 * SCALE) as u32,
        (height as f32 * SCALE) as u32,
    );
    // The pages get tighter, all of them still there to click.
    let first = item(&h, Page::Appearance);
    assert!(first.height < 30.0 * SCALE, "{first:?}");
    for page in Page::ALL {
        assert!(h.shown(Target::Page(page)), "{page:?}");
    }
    // Below the last one: the file's path, then the button opening it.
    let last = item(&h, Page::Keybindings);
    let button = h
        .view
        .target_rect(Target::EditFile)
        .expect("the button in the smallest window");
    assert!(last.bottom() < button.y, "{last:?} {button:?}");
    let path = h.ink(
        last.bottom() + 1.0,
        button.y - 1.0,
        button.x,
        button.right(),
    );
    assert!(path > 0, "no path drawn above the button");
    h.click(Target::Page(Page::Keybindings));
    assert_eq!(h.view.page(), Page::Keybindings);
}

#[test]
fn a_broken_file_shows_a_banner_and_is_never_written() {
    let src = "[window\nopacity = 0.5\n";
    let Some(mut h) = Harness::new(Some(src), Page::Appearance) else {
        return;
    };
    let problem = h.view.model().file_problem.clone().expect("a syntax error");
    assert!(problem.message.contains("line 1"), "{problem:?}");
    h.click(Target::Control(row("font.ligatures")));
    assert_eq!(h.file(), src);
    assert_eq!(h.applied(), 0);
    // The banner's button opens the file.
    h.click(Target::EditFile);
    assert!(
        h.effects
            .iter()
            .any(|e| matches!(e, Effect::OpenConfigFile))
    );
    // Fixed in the editor: the watcher's reload clears the banner.
    fs::write(&h.path, "[window]\nopacity = 0.5\n").unwrap();
    let loaded = meltty_config::load_for(&h.path, Platform::current()).unwrap();
    h.view.refresh(&loaded.config);
    h.frame();
    assert!(h.view.model().file_problem.is_none());
    h.click(Target::Control(row("font.ligatures")));
    assert_eq!(
        h.file(),
        "[window]\nopacity = 0.5\n\n[font]\nligatures = false\n"
    );
}

#[test]
fn a_long_error_wraps_in_the_banner() {
    let Some(fine) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let theme = Target::Control(row("theme.mode"));
    let page_top = fine.view.target_rect(theme).unwrap().y;
    // toml_edit lists every escape it expects: a long message.
    let src = "[window]\nshell = \"\\q\"\n";
    let Some(broken) = Harness::new(Some(src), Page::Appearance) else {
        return;
    };
    let message = broken.view.model().file_problem.clone().unwrap().message;
    assert!(message.len() > 100, "{message}");
    // A banner of one line is 48 pixels high; this one is higher, so the
    // message is wrapped rather than cut, and the page moves down by it.
    let banner = broken.view.target_rect(theme).unwrap().y - page_top;
    assert!(banner > 48.0 * SCALE, "{banner}");
    assert!(banner < 100.0 * SCALE, "at most three lines: {banner}");
}

#[test]
fn the_field_being_edited_has_the_accent_border() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let pal = Palette::new(&h.view.model().config().colors);
    let size = Target::Field(row("font.size"));
    let field = h.view.target_rect(size).unwrap();
    // Mid top edge: the border is a pixel (two at this scale) thick.
    let (x, y) = ((field.x + field.width / 2.0) as u32, field.y.ceil() as u32);
    let near = |p: [u8; 3], c: Color| {
        p.iter()
            .zip([c.r, c.g, c.b])
            .all(|(a, b)| a.abs_diff(b) <= 6)
    };
    assert!(!near(h.pixel(x, y), pal.accent));
    h.click(size);
    assert!(near(h.pixel(x, y), pal.accent), "{:?}", h.pixel(x, y));
}

#[test]
fn the_font_list_is_wide_enough_for_long_names() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let family = Target::Control(row("font.family"));
    let control = h.view.target_rect(family).unwrap();
    h.click(family);
    let list = h.view.target_rect(Target::Popup).expect("open");
    assert!(list.width >= 320.0 * SCALE, "{}", list.width);
    assert!(list.width > control.width);
}

#[test]
fn external_edits_show_up_when_the_window_refreshes() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let ligatures = row("font.ligatures");
    assert!(!h.shown(Target::Reset(ligatures)));
    fs::write(&h.path, "[font]\nligatures = false\n").unwrap();
    let loaded = meltty_config::load_for(&h.path, Platform::current()).unwrap();
    h.view.refresh(&loaded.config);
    h.frame();
    assert!(h.shown(Target::Reset(ligatures)));
    // And a change from the window keeps what the editor wrote.
    h.click(Target::Control(row("font.thicken")));
    assert_eq!(h.file(), "[font]\nligatures = false\nthicken = true\n");
}

#[test]
fn recording_a_keybinding_writes_the_platform_table() {
    let Some(mut h) = Harness::new(None, Page::Keybindings) else {
        return;
    };
    let platform = Platform::current();
    let table = match platform {
        Platform::MacOs => "[keybindings.macos]",
        Platform::Linux => "[keybindings.linux]",
    };
    let r = h.view.action_row(&Action::ToggleZoom).expect("a row");
    h.reveal(Target::ChipAdd(r));
    h.click(Target::ChipAdd(r));
    // A key alone types text: refused.
    h.key("y");
    let combo = format!("{}+alt+shift+y", primary());
    h.key(&combo);
    h.key("enter");
    let text = h.file();
    assert!(text.contains(table), "{text}");
    assert!(text.contains("= \"toggle_zoom\""), "{text}");
    // Unbind it again with its chip's remove button.
    let r = h.view.action_row(&Action::ToggleZoom).unwrap();
    let recorded: KeyCombo = combo.parse().unwrap();
    let n = meltty_config::load_for(&h.path, platform)
        .unwrap()
        .config
        .keybindings
        .combos_for(&Action::ToggleZoom)
        .position(|c| c == recorded)
        .expect("bound");
    let chip = Target::Chip(r, n);
    let rect = h.view.target_rect(chip).expect("the new chip");
    h.view.pointer_moved(rect.x + 2.0, rect.y + 2.0);
    h.frame();
    h.click(Target::ChipRemove(r, n));
    let text = h.file();
    assert!(!text.contains("toggle_zoom"), "{text}");
    assert!(!text.contains("none"), "the default binding stays: {text}");
}

#[test]
fn a_conflicting_combo_is_shown_and_taken_from_the_other_action() {
    let Some(mut h) = Harness::new(None, Page::Keybindings) else {
        return;
    };
    let new_tab = match Platform::current() {
        Platform::MacOs => "cmd+t",
        Platform::Linux => "ctrl+shift+t",
    };
    // Found by searching.
    h.click(Target::KeymapSearch);
    h.type_text("zoom");
    let r = h.view.action_row(&Action::ToggleZoom).unwrap();
    h.click(Target::ChipAdd(r));
    h.key(new_tab);
    h.key("enter");
    let config = meltty_config::load_for(&h.path, Platform::current())
        .unwrap()
        .config;
    let combo: KeyCombo = new_tab.parse().unwrap();
    assert_eq!(
        config.keybindings.get(&combo).map(|b| b.action.clone()),
        Some(Action::ToggleZoom)
    );
    assert_eq!(
        config.keybindings.combos_for(&Action::NewTab).count() + 1,
        meltty_config::Keybindings::defaults(Platform::current())
            .combos_for(&Action::NewTab)
            .count()
    );
    // Resetting the action gives the combo back to its default action.
    let r = h.view.action_row(&Action::ToggleZoom).unwrap();
    h.click(Target::KeymapReset(r));
    let config = meltty_config::load_for(&h.path, Platform::current())
        .unwrap()
        .config;
    assert_eq!(
        config.keybindings.get(&combo).map(|b| b.action.clone()),
        Some(Action::NewTab)
    );
    assert!(!h.file().contains("toggle_zoom"), "{}", h.file());
}

#[test]
fn the_hotkey_recorder_clears_the_hotkey_and_takes_bound_combos() {
    let Some(mut h) = Harness::new(Some("hotkey = \"ctrl+grave\"\n"), Page::Keyboard) else {
        return;
    };
    let hotkey = row("hotkey");
    h.reveal(Target::Control(hotkey));
    // ⌫ clears, Enter saves that: no hotkey, the default.
    h.click(Target::Control(hotkey));
    h.key("backspace");
    h.key("enter");
    assert_eq!(h.file(), "");
    assert_eq!(h.applied(), 1);
    // A combo bound to an action is named on the row, and Enter takes it.
    let new_tab = match Platform::current() {
        Platform::MacOs => "cmd+t",
        Platform::Linux => "ctrl+shift+t",
    };
    h.click(Target::Control(hotkey));
    h.key(new_tab);
    h.key("enter");
    assert_eq!(h.file(), format!("hotkey = \"{new_tab}\"\n"));
}

#[test]
fn escape_cancels_recording() {
    let Some(mut h) = Harness::new(None, Page::Keybindings) else {
        return;
    };
    let r = h.view.action_row(&Action::ToggleZoom).unwrap();
    h.reveal(Target::ChipAdd(r));
    h.click(Target::ChipAdd(r));
    h.key(&format!("{}+alt+shift+y", primary()));
    h.key("escape");
    assert!(!h.path.exists(), "nothing written");
}

#[test]
fn close_keys_close_the_window() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let close = match Platform::current() {
        Platform::MacOs => "cmd+w",
        Platform::Linux => "ctrl+shift+w",
    };
    h.key(close);
    assert!(h.effects.iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn the_window_takes_the_theme_colours() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let config = h.view.model().config().clone();
    let bg = config.colors.background;
    // Far right of the page, below the title.
    assert_eq!(h.pixel(WIDTH - 40, HEIGHT / 2), [bg.r, bg.g, bg.b]);
    // A light background.
    let src = "[colors]\nbackground = \"#fafafa\"\nforeground = \"#202020\"\n";
    let Some(mut light) = Harness::new(Some(src), Page::Appearance) else {
        return;
    };
    assert_eq!(light.pixel(WIDTH - 40, HEIGHT / 2), [0xfa, 0xfa, 0xfa]);
}

#[test]
fn the_window_follows_the_system_appearance() {
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    let dark = meltty_config::builtin_theme("meltty Dark")
        .unwrap()
        .background;
    let light = meltty_config::builtin_theme("meltty Light")
        .unwrap()
        .background;
    assert_eq!(h.pixel(WIDTH - 40, HEIGHT / 2), [dark.r, dark.g, dark.b]);
    h.switch_appearance(Appearance::Light);
    assert_eq!(h.pixel(WIDTH - 40, HEIGHT / 2), [light.r, light.g, light.b]);
    assert!(h.take_previews().is_empty());
    // A theme that does not follow the system stays.
    let Some(mut nord) = Harness::new(Some("theme = \"Nord\"\n"), Page::Appearance) else {
        return;
    };
    let bg = nord.view.model().config().colors.background;
    nord.switch_appearance(Appearance::Light);
    assert_eq!(nord.pixel(WIDTH - 40, HEIGHT / 2), [bg.r, bg.g, bg.b]);
}

#[test]
fn a_theme_preview_goes_on_when_the_system_appearance_switches() {
    let Some(mut h) = Harness::new(Some("theme = \"Nord\"\n"), Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("theme.dark")));
    h.hover(popup_row(&h, "Carbonfox"));
    assert!(matches!(h.take_previews().as_slice(), [Some(_)]));
    h.switch_appearance(Appearance::Light);
    assert!(h.take_previews().is_empty(), "the same theme still shows");
    // Escape still goes back.
    h.key("escape");
    assert_eq!(h.take_previews(), vec![None]);
    // The theme in effect for the dark appearance, highlighted in its list
    // on a dark system: nothing to preview, until the system is light.
    let Some(mut h) = Harness::new(None, Page::Appearance) else {
        return;
    };
    h.click(Target::Control(row("theme.dark")));
    assert!(h.take_previews().is_empty());
    h.switch_appearance(Appearance::Light);
    let previews = h.take_previews();
    let [Some(shown)] = previews.as_slice() else {
        panic!("one preview: {previews:?}");
    };
    let dark = meltty_config::builtin_theme("meltty Dark").unwrap();
    assert_eq!(shown.colors.background, dark.background);
    h.switch_appearance(Appearance::Dark);
    assert_eq!(h.take_previews(), vec![None]);
    h.switch_appearance(Appearance::Light);
    assert!(matches!(h.take_previews().as_slice(), [Some(_)]));
    h.key("escape");
    assert_eq!(h.take_previews(), vec![None]);
    assert!(!h.path.exists(), "nothing written");
}
