//! Tab titles: which name a tab gets, fitting it into the tab, and the
//! shortcut shown next to it.

use std::borrow::Cow;
use std::path::Path;

use meltty_config::{Action, Keybindings, Platform};
use meltty_input::{Key, KeyCombo, Modifiers, NamedKey};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The title of a tab with nothing to name it after yet (the shell is
/// still starting).
pub const FALLBACK: &str = "meltty";

/// The ellipsis that ends a shortened title.
pub const ELLIPSIS: char = '…';

/// What a tab is called, from its focused pane: the title its program set
/// (OSC 0/2), else the name of the foreground program, else the last
/// component of the directory the shell reported (`~` for `home`), else
/// [`FALLBACK`]. Blank candidates are skipped.
pub fn tab_title<'a>(
    title: Option<&'a str>,
    process: Option<&'a str>,
    cwd: Option<&'a Path>,
    home: Option<&Path>,
) -> Cow<'a, str> {
    let present = |s: Option<&'a str>| s.map(str::trim).filter(|s| !s.is_empty());
    if let Some(title) = present(title).or_else(|| present(process)) {
        return Cow::Borrowed(title);
    }
    match cwd {
        Some(dir) if home.is_some_and(|home| home == dir) => Cow::Borrowed("~"),
        Some(dir) => match dir.file_name() {
            Some(name) => name.to_string_lossy(),
            None => Cow::Owned(dir.to_string_lossy().into_owned()),
        },
        None => Cow::Borrowed(FALLBACK),
    }
}

/// What a pane's title bar says: the title its program set, else the
/// foreground program and the last component of its directory
/// (`vim — src`, `~` for `home`), else whichever of them there is, else
/// [`FALLBACK`].
pub fn pane_title<'a>(
    title: Option<&'a str>,
    process: Option<&'a str>,
    cwd: Option<&'a Path>,
    home: Option<&Path>,
) -> Cow<'a, str> {
    let present = |s: Option<&'a str>| s.map(str::trim).filter(|s| !s.is_empty());
    if let Some(title) = present(title) {
        return Cow::Borrowed(title);
    }
    match (present(process), cwd) {
        (Some(process), Some(_)) => {
            let dir = tab_title(None, None, cwd, home);
            Cow::Owned(format!("{process} — {dir}"))
        }
        (process, cwd) => tab_title(None, process, cwd, home),
    }
}

/// Width of a grapheme in cells, as the tab bar draws it (1 or 2).
pub fn grapheme_cells(grapheme: &str) -> usize {
    grapheme.width().clamp(1, 2)
}

/// Copy `text` into `out`, shortened with [`ELLIPSIS`] to at most
/// `max_cells` cells. Returns the cells used. Leading and trailing
/// whitespace is dropped.
pub fn ellipsize(text: &str, max_cells: usize, out: &mut String) -> usize {
    out.clear();
    if max_cells == 0 {
        return 0;
    }
    let text = text.trim();
    let mut cells = 0;
    // Where the text must be cut if it does not fit: room for the
    // ellipsis is kept.
    let mut cut = None;
    for (offset, grapheme) in text.grapheme_indices(true) {
        let width = grapheme_cells(grapheme);
        if cut.is_none() && cells + width > max_cells - 1 {
            cut = Some(offset);
        }
        if cells + width > max_cells {
            let offset = cut.unwrap_or(offset);
            // No space left dangling before the ellipsis.
            let kept = text[..offset].trim_end();
            out.push_str(kept);
            out.push(ELLIPSIS);
            return text_cells(kept) + 1;
        }
        cells += width;
    }
    out.push_str(text);
    cells
}

/// Width of `text` in cells, as the tab bar draws it.
pub fn text_cells(text: &str) -> usize {
    text.graphemes(true).map(grapheme_cells).sum()
}

/// Tabs that show the shortcut going to them (`goto_tab` 1 to 9).
pub const SHORTCUT_TABS: u16 = 9;

/// The shortcut labels of the first [`SHORTCUT_TABS`] tabs, by index:
/// the combo bound to `goto_tab` for that tab with the fewest modifiers,
/// written as [`shortcut_label`] does; empty for a tab nothing goes to.
pub fn tab_shortcuts(keybindings: &Keybindings, platform: Platform) -> Vec<String> {
    (1..=SHORTCUT_TABS)
        .map(|n| {
            shortcut(keybindings, &Action::GotoTab(n))
                .map(|combo| shortcut_label(&combo, platform))
                .unwrap_or_default()
        })
        .collect()
}

/// The combo to show for `action`: of those bound to it, the one with the
/// fewest modifiers (the first in combo order among equals).
pub fn shortcut(keybindings: &Keybindings, action: &Action) -> Option<KeyCombo> {
    keybindings
        .combos_for(action)
        .min_by_key(|combo| combo.mods.bits().count_ones())
}

/// How a tab shows a key combo: macOS's symbols (`⌃⌥⇧⌘`, then the key:
/// `⌘1`, `⇧⌘T`), elsewhere modifier names joined with `+` (`Alt+1`,
/// `Ctrl+Shift+T`).
pub fn shortcut_label(combo: &KeyCombo, platform: Platform) -> String {
    let mut out = String::new();
    for name in modifier_names(combo.mods, platform) {
        out.push_str(name);
        match platform {
            // Hyper and Meta are words: keep them apart from the key.
            Platform::MacOs if name.chars().count() > 1 => out.push('-'),
            Platform::MacOs => {}
            Platform::Linux => out.push('+'),
        }
    }
    out.push_str(&key_name(combo.key, platform));
    out
}

/// The modifiers in `mods` as the platform names them, in its order:
/// `⌃ ⌥ ⇧ ⌘` on macOS, `Ctrl Alt Shift Super` elsewhere, then `Hyper`
/// and `Meta`.
pub fn modifier_names(mods: Modifiers, platform: Platform) -> impl Iterator<Item = &'static str> {
    let names = match platform {
        Platform::MacOs => [
            (Modifiers::CTRL, "⌃"),
            (Modifiers::ALT, "⌥"),
            (Modifiers::SHIFT, "⇧"),
            (Modifiers::SUPER, "⌘"),
            (Modifiers::HYPER, "Hyper"),
            (Modifiers::META, "Meta"),
        ],
        Platform::Linux => [
            (Modifiers::CTRL, "Ctrl"),
            (Modifiers::ALT, "Alt"),
            (Modifiers::SHIFT, "Shift"),
            (Modifiers::SUPER, "Super"),
            (Modifiers::HYPER, "Hyper"),
            (Modifiers::META, "Meta"),
        ],
    };
    names
        .into_iter()
        .filter(move |(m, _)| mods.contains(*m))
        .map(|(_, name)| name)
}

/// A key without modifiers as the platform shows it: `T`, `F5`, `Space`,
/// symbols for Enter, Tab, Escape and the like on macOS (`↩`), short
/// names elsewhere (`PgUp`), arrows as arrows.
pub fn key_name(key: Key, platform: Platform) -> String {
    let mac = platform == Platform::MacOs;
    let mut out = String::new();
    match key {
        Key::Char(' ') => out.push_str("Space"),
        Key::Char(c) => out.extend(c.to_uppercase()),
        Key::Named(NamedKey::F(n)) => {
            out.push('F');
            out.push_str(&n.to_string());
        }
        Key::Named(named) => {
            let symbol = match named {
                NamedKey::Enter if mac => Some("↩"),
                NamedKey::Tab if mac => Some("⇥"),
                NamedKey::Escape if mac => Some("⎋"),
                NamedKey::Backspace if mac => Some("⌫"),
                NamedKey::Delete if mac => Some("⌦"),
                NamedKey::PageUp if mac => Some("⇞"),
                NamedKey::PageDown if mac => Some("⇟"),
                NamedKey::Escape => Some("Esc"),
                NamedKey::Delete => Some("Del"),
                NamedKey::PageUp => Some("PgUp"),
                NamedKey::PageDown => Some("PgDn"),
                NamedKey::ArrowLeft => Some("←"),
                NamedKey::ArrowRight => Some("→"),
                NamedKey::ArrowUp => Some("↑"),
                NamedKey::ArrowDown => Some("↓"),
                _ => None,
            };
            match symbol {
                Some(symbol) => out.push_str(symbol),
                None => {
                    // The config spelling, capitalized: "Home".
                    let name = KeyCombo::new(key, Modifiers::empty()).to_string();
                    let mut chars = name.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_titles_name_the_program_and_where_it_runs() {
        let home = Path::new("/home/me");
        let src = Some(Path::new("/home/me/src"));
        let title = |t, p, cwd| pane_title(t, p, cwd, Some(home)).into_owned();
        assert_eq!(
            title(Some("vim: main.rs"), Some("vim"), src),
            "vim: main.rs"
        );
        assert_eq!(title(Some("  "), Some("vim"), src), "vim — src");
        assert_eq!(title(None, Some("zsh"), Some(home)), "zsh — ~");
        assert_eq!(title(None, Some("zsh"), None), "zsh");
        assert_eq!(title(None, None, src), "src");
        assert_eq!(title(None, None, None), FALLBACK);
    }

    fn combo(text: &str) -> KeyCombo {
        text.parse().expect("a valid combo")
    }

    #[test]
    fn shortcuts_read_like_the_platform_writes_them() {
        let mac = |c: &str| shortcut_label(&combo(c), Platform::MacOs);
        let linux = |c: &str| shortcut_label(&combo(c), Platform::Linux);
        assert_eq!(mac("cmd+1"), "⌘1");
        assert_eq!(mac("cmd+shift+t"), "⇧⌘T");
        assert_eq!(mac("ctrl+alt+enter"), "⌃⌥↩");
        assert_eq!(mac("cmd+f5"), "⌘F5");
        assert_eq!(linux("alt+1"), "Alt+1");
        assert_eq!(linux("ctrl+shift+t"), "Ctrl+Shift+T");
        assert_eq!(linux("super+pageup"), "Super+PgUp");
        assert_eq!(linux("ctrl+home"), "Ctrl+Home");
        assert_eq!(linux("ctrl+space"), "Ctrl+Space");
        let hyper = KeyCombo::new(Key::Char('k'), Modifiers::HYPER | Modifiers::SUPER);
        assert_eq!(shortcut_label(&hyper, Platform::MacOs), "⌘Hyper-K");
        assert_eq!(text_cells("⌘1"), 2);
    }

    #[test]
    fn each_of_the_first_nine_tabs_gets_its_goto_tab_combo() {
        let mac = tab_shortcuts(&Keybindings::defaults(Platform::MacOs), Platform::MacOs);
        assert_eq!(mac.len(), 9);
        assert_eq!(mac[0], "⌘1");
        assert_eq!(mac[8], "⌘9");
        let linux = tab_shortcuts(&Keybindings::defaults(Platform::Linux), Platform::Linux);
        assert_eq!(linux[1], "Alt+2");

        let mut table = Keybindings::empty();
        table.bind(combo("ctrl+shift+3"), Action::GotoTab(3));
        table.bind(combo("alt+3"), Action::GotoTab(3));
        let shortcuts = tab_shortcuts(&table, Platform::Linux);
        assert_eq!(shortcuts[2], "Alt+3", "the combo with fewer modifiers");
        assert_eq!(shortcuts[0], "", "nothing goes to tab 1");
    }

    #[test]
    fn the_program_title_comes_first() {
        let cwd = Path::new("/home/me/src");
        assert_eq!(
            tab_title(Some("vim main.rs"), Some("vim"), Some(cwd), None),
            "vim main.rs"
        );
    }

    #[test]
    fn then_the_foreground_program() {
        let cwd = Path::new("/home/me/src");
        assert_eq!(tab_title(None, Some("htop"), Some(cwd), None), "htop");
        assert_eq!(tab_title(Some("  "), Some("zsh"), None, None), "zsh");
    }

    #[test]
    fn then_the_directory() {
        let home = Path::new("/home/me");
        let src = Path::new("/home/me/src");
        assert_eq!(tab_title(None, None, Some(src), Some(home)), "src");
        assert_eq!(tab_title(None, Some(""), Some(home), Some(home)), "~");
        assert_eq!(tab_title(None, None, Some(Path::new("/")), Some(home)), "/");
    }

    #[test]
    fn and_finally_the_fallback() {
        assert_eq!(tab_title(None, None, None, None), FALLBACK);
        assert_eq!(tab_title(Some(""), Some(" "), None, None), FALLBACK);
    }

    fn fit(text: &str, max: usize) -> (String, usize) {
        let mut out = String::new();
        let cells = ellipsize(text, max, &mut out);
        (out, cells)
    }

    #[test]
    fn short_titles_are_kept() {
        assert_eq!(fit("zsh", 10), ("zsh".into(), 3));
        assert_eq!(fit("  zsh  ", 3), ("zsh".into(), 3));
        assert_eq!(fit("", 3), (String::new(), 0));
    }

    #[test]
    fn no_space_dangles_before_the_ellipsis() {
        assert_eq!(fit("Tab 1 with a long title", 6), ("Tab 1…".into(), 6));
        assert_eq!(fit("Tab 1 with a long title", 5), ("Tab…".into(), 4));
    }

    #[test]
    fn long_titles_end_with_an_ellipsis() {
        assert_eq!(fit("abcdefgh", 5), ("abcd…".into(), 5));
        assert_eq!(fit("abcdef", 6), ("abcdef".into(), 6));
        assert_eq!(fit("abcdefg", 6), ("abcde…".into(), 6));
        assert_eq!(fit("abc", 1), ("…".into(), 1));
        assert_eq!(fit("abc", 0), (String::new(), 0));
    }

    #[test]
    fn wide_characters_and_clusters_are_not_split() {
        // Each CJK character takes two cells.
        assert_eq!(fit("日本語のタイトル", 7), ("日本語…".into(), 7));
        assert_eq!(fit("日本語のタイトル", 6), ("日本…".into(), 5));
        // A family emoji (ZWJ sequence) is one grapheme of two cells.
        let family = "👨\u{200d}👩\u{200d}👧";
        let (out, cells) = fit(&format!("{family}{family}x"), 4);
        assert_eq!((out.as_str(), cells), (&format!("{family}…")[..], 3));
        assert_eq!(fit("e\u{301}tude", 3), ("e\u{301}t…".into(), 3));
    }
}
