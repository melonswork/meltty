//! Tab titles: which name a tab gets, and fitting it into the tab.

use std::borrow::Cow;
use std::path::Path;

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
            cut = Some((offset, cells));
        }
        if cells + width > max_cells {
            let (offset, cells) = cut.unwrap_or((offset, cells));
            out.push_str(&text[..offset]);
            out.push(ELLIPSIS);
            return cells + 1;
        }
        cells += width;
    }
    out.push_str(text);
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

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
