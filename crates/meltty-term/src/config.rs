//! Terminal configuration.

use crate::color::Palette;
use crate::cursor::CursorStyle;

/// Settings of a [`Terminal`](crate::Terminal). Apply changes to a live
/// terminal with [`Terminal::set_config`](crate::Terminal::set_config).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermConfig {
    /// Maximum number of scrollback lines of the primary screen.
    pub scrollback_lines: usize,
    /// Colours. Applications can change entries at runtime (OSC 4/10/11);
    /// a config reload resets them to these values.
    pub palette: Palette,
    /// Initial state of mode 2027 (grapheme clustering). Like kitty, on by
    /// default: VS16 widens emoji and ZWJ sequences form one cell cluster.
    pub grapheme_clustering: bool,
    /// Largest OSC payload in bytes (OSC 1337 inline images are large).
    pub max_osc_bytes: usize,
    /// Largest APC payload in bytes (kitty graphics chunks).
    pub max_apc_bytes: usize,
    /// Cursor style used until an application sets one, and after
    /// `CSI 0 SP q`.
    pub cursor_style: CursorStyle,
    /// Initial state of mode 1007: in the alternate screen, the mouse
    /// wheel sends cursor keys (scrolls in `less`, `man`, …).
    pub alternate_scroll: bool,
    /// Characters that end a word for semantic (double click) selection,
    /// in addition to whitespace.
    pub word_separators: String,
    /// Memory for images (kitty graphics protocol, iTerm2 inline images,
    /// sixel), image data still being received included, in bytes; 0
    /// turns image protocols off.
    pub image_memory_limit: usize,
    /// Whether programs may set the clipboard with OSC 52. The terminal
    /// only advertises it (attribute 52 in the DA1 reply, `Ms` through
    /// XTGETTCAP); its owner decides what to do with
    /// [`TermEvent::ClipboardStore`].
    ///
    /// [`TermEvent::ClipboardStore`]: crate::TermEvent::ClipboardStore
    pub osc52_copy: bool,
}

impl TermConfig {
    /// Default scrollback length.
    pub const DEFAULT_SCROLLBACK_LINES: usize = 10_000;
    /// Default word separators (alacritty's).
    pub const DEFAULT_WORD_SEPARATORS: &str = ",│`|:\"' ()[]{}<>\t";
    /// Default image memory limit: 320 MiB, like kitty.
    pub const DEFAULT_IMAGE_MEMORY_LIMIT: usize = 320 << 20;
}

impl Default for TermConfig {
    fn default() -> TermConfig {
        TermConfig {
            scrollback_lines: TermConfig::DEFAULT_SCROLLBACK_LINES,
            palette: Palette::default(),
            grapheme_clustering: true,
            max_osc_bytes: meltty_vt::ParserConfig::DEFAULT_MAX_OSC_LEN,
            max_apc_bytes: meltty_vt::ParserConfig::DEFAULT_MAX_APC_LEN,
            cursor_style: CursorStyle::default(),
            alternate_scroll: true,
            word_separators: TermConfig::DEFAULT_WORD_SEPARATORS.to_owned(),
            image_memory_limit: TermConfig::DEFAULT_IMAGE_MEMORY_LIMIT,
            osc52_copy: true,
        }
    }
}
