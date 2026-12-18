//! Grid cells.
//!
//! A [`Cell`] is 16 bytes and `Copy`: the base character, foreground and
//! background colour, attribute flags, underline style and whether it has
//! [`CellExtra`], data most cells never have (grapheme cluster tails,
//! underline colour, hyperlinks, kitty text-sizing data). The row keeps
//! that data, by column (see [`Row`](crate::Row)): clearing and copying
//! cells is plain memory moves, and a row hands out a cell with its data
//! as a [`CellRef`]. An [`OwnedCell`] holds both on its own.
//!
//! The extra is reference counted rather than boxed: the pen shares one
//! `CellExtra` (underline colour, hyperlink) with every cell it writes, so
//! printing a hyperlink or coloured underline does not allocate per cell,
//! and copying rows into a render snapshot only bumps reference counts.
//! Mutation goes through [`Arc::make_mut`] (copy on write).

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use bitflags::bitflags;

use crate::color::Color;

bitflags! {
    /// Cell attributes and wide-character bookkeeping.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct CellFlags: u16 {
        /// SGR 1.
        const BOLD = 1 << 0;
        /// SGR 2 (faint).
        const DIM = 1 << 1;
        /// SGR 3.
        const ITALIC = 1 << 2;
        /// SGR 5 or 6.
        const BLINK = 1 << 3;
        /// SGR 7: swap foreground and background.
        const INVERSE = 1 << 4;
        /// SGR 8: draw the text in the background colour.
        const HIDDEN = 1 << 5;
        /// SGR 9.
        const STRIKETHROUGH = 1 << 6;
        /// SGR 53.
        const OVERLINE = 1 << 7;
        /// The left half of a double-width character; the next cell is a
        /// [`WIDE_SPACER`](CellFlags::WIDE_SPACER).
        const WIDE = 1 << 8;
        /// The right half of a double-width character. Holds no text.
        const WIDE_SPACER = 1 << 9;
        /// A blank in the last column of a soft-wrapped row, left because
        /// the wide character that followed did not fit. Not part of the
        /// text: reflow and copy skip it.
        const LEADING_WIDE_SPACER = 1 << 10;
    }
}

/// Underline style (SGR 4, 4:0–4:5, 21, 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum UnderlineStyle {
    /// No underline.
    #[default]
    None = 0,
    /// SGR 4 / 4:1.
    Single,
    /// SGR 21 / 4:2.
    Double,
    /// SGR 4:3 (undercurl).
    Curly,
    /// SGR 4:4.
    Dotted,
    /// SGR 4:5.
    Dashed,
}

/// Identifies an OSC 8 hyperlink in the terminal's hyperlink table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HyperlinkId(pub u32);

/// kitty text sizing protocol (OSC 66) data of a cell that belongs to a
/// multicell character.
///
/// A multicell character (written by `OSC 66 ; metadata ; text ST`) is a
/// block of [`cols`](Multicell::cols) × [`rows`](Multicell::rows) cells
/// showing its text at [`font_scale`](Multicell::font_scale) times the
/// normal size. Every cell of the block carries the same text and
/// metadata plus its own position in the block (`x`, `y`), so each row of
/// the block can be drawn (and survives scrolling) on its own. Only the
/// top-left cell contributes to the text of a row (copying gives the text
/// once). Field ranges follow
/// <https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Multicell {
    /// Scale `s`, 1–7: the block is `scale` rows tall and `scale × width`
    /// columns wide.
    pub scale: u8,
    /// Width in scaled cells, 1–7: `w` when the application gave one,
    /// else the width of the text (1 or 2).
    pub width: u8,
    /// Fractional scale numerator `n`, 0–15.
    pub numerator: u8,
    /// Fractional scale denominator `d`, 0–15. The fraction applies only
    /// when `0 < n < d`.
    pub denominator: u8,
    /// Vertical alignment `v` of fractionally scaled text in the block,
    /// 0–2 (top, bottom, centre).
    pub vertical_align: u8,
    /// Horizontal alignment `h` of fractionally scaled text in the block,
    /// 0–2 (left, right, centre).
    pub horizontal_align: u8,
    /// This cell's column inside the block, `0..cols()`.
    pub x: u8,
    /// This cell's row inside the block, `0..rows()`.
    pub y: u8,
    /// The application set the width with `w` (variation selectors and
    /// spacing marks never resize such a character).
    pub explicit_width: bool,
}

impl Multicell {
    /// Columns the block covers: `scale × width`.
    pub fn cols(&self) -> usize {
        usize::from(self.scale.max(1)) * usize::from(self.width.max(1))
    }

    /// Rows the block covers: `scale`.
    pub fn rows(&self) -> usize {
        usize::from(self.scale.max(1))
    }

    /// The fractional scale `(n, d)`, if it applies (`0 < n < d`).
    pub fn fraction(&self) -> Option<(u8, u8)> {
        (self.numerator > 0 && self.denominator > self.numerator)
            .then_some((self.numerator, self.denominator))
    }

    /// Font size relative to normal text: `scale × n / d`.
    pub fn font_scale(&self) -> f32 {
        let s = f32::from(self.scale.max(1));
        match self.fraction() {
            Some((n, d)) => s * f32::from(n) / f32::from(d),
            None => s,
        }
    }

    /// `true` for the top-left cell of the block, the one that holds the
    /// character as far as text and copying are concerned.
    pub fn is_origin(&self) -> bool {
        self.x == 0 && self.y == 0
    }

    /// The same character's data for the cell at `(x, y)` of the block.
    pub fn at(self, x: usize, y: usize) -> Multicell {
        Multicell {
            x: u8::try_from(x).unwrap_or(u8::MAX),
            y: u8::try_from(y).unwrap_or(u8::MAX),
            ..self
        }
    }

    /// `true` if `other` has the same metadata (everything but the
    /// position in the block).
    pub fn same_metadata(&self, other: &Multicell) -> bool {
        self.at(0, 0) == other.at(0, 0)
    }
}

/// Rarely used cell data, kept out of line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CellExtra {
    /// The code points after [`Cell::c`] in this cell's grapheme cluster:
    /// combining marks, ZWJ sequences, variation selectors, emoji
    /// modifiers, kitty unicode-placeholder diacritics. Capped at
    /// [`MAX_GRAPHEME_TAIL`] bytes.
    pub grapheme_tail: String,
    /// Underline colour (SGR 58); `None` is the foreground colour.
    pub underline_color: Option<Color>,
    /// OSC 8 hyperlink.
    pub hyperlink: Option<HyperlinkId>,
    /// kitty text sizing data: the cell is part of a multicell character.
    pub multicell: Option<Multicell>,
}

/// Longest grapheme cluster tail kept per cell, in bytes. Further
/// combining characters are dropped, so hostile input cannot grow a cell
/// without bound.
pub const MAX_GRAPHEME_TAIL: usize = 128;

impl CellExtra {
    /// `true` when nothing is set, so the extra can be dropped.
    pub fn is_empty(&self) -> bool {
        self.grapheme_tail.is_empty()
            && self.underline_color.is_none()
            && self.hyperlink.is_none()
            && self.multicell.is_none()
    }
}

/// One grid cell, without the data its row keeps for it
/// ([`CellExtra`]): see the [module documentation](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// The first code point of the cell's text (`' '` when empty).
    pub c: char,
    /// Foreground colour.
    pub fg: Color,
    /// Background colour.
    pub bg: Color,
    /// Attributes.
    pub flags: CellFlags,
    /// Underline style.
    pub underline: UnderlineStyle,
    /// The cell has [`CellExtra`] (in its row, or its [`OwnedCell`]).
    pub(crate) has_extra: bool,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell {
            c: ' ',
            fg: Color::Default,
            bg: Color::Default,
            flags: CellFlags::empty(),
            underline: UnderlineStyle::None,
            has_extra: false,
        }
    }
}

impl Cell {
    /// An erased cell with background `bg` (background colour erase).
    pub fn blank(bg: Color) -> Cell {
        Cell {
            bg,
            ..Cell::default()
        }
    }

    /// `true` if the cell shows nothing and carries no text: a space with
    /// the default background and no visible attributes. Used to trim
    /// trailing cells (reflow, copy) and find the end of content.
    pub fn is_blank(&self) -> bool {
        self.c == ' '
            && self.bg == Color::Default
            && self.underline == UnderlineStyle::None
            && !self.has_extra
            && !self.flags.intersects(
                CellFlags::INVERSE
                    | CellFlags::STRIKETHROUGH
                    | CellFlags::OVERLINE
                    | CellFlags::WIDE
                    | CellFlags::WIDE_SPACER,
            )
    }

    /// `true` if the cell equals [`Cell::default()`] (cheaper than `==`).
    #[inline]
    pub fn is_default(&self) -> bool {
        self.c == ' '
            && self.fg == Color::Default
            && self.bg == Color::Default
            && self.flags.is_empty()
            && self.underline == UnderlineStyle::None
            && !self.has_extra
    }

    /// `true` if the cell has [`CellExtra`].
    pub fn has_extra(&self) -> bool {
        self.has_extra
    }

    /// The cell without its claim to extra data: for writing as a plain
    /// cell.
    #[inline]
    pub(crate) fn plain(self) -> Cell {
        Cell {
            has_extra: false,
            ..self
        }
    }

    /// Turn the cell into a space, keeping its colours, but dropping its
    /// text, wide-character flags and extra. Used when half of a wide
    /// character is overwritten.
    pub fn clear_text(&mut self) {
        self.c = ' ';
        self.flags
            .remove(CellFlags::WIDE | CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER);
        self.has_extra = false;
    }
}

/// A cell of a row together with its extra data, which the row keeps:
/// see [`Row::cell`](crate::Row::cell). Dereferences to the [`Cell`].
#[derive(Debug, Clone, Copy)]
pub struct CellRef<'a> {
    cell: &'a Cell,
    extra: Option<&'a Arc<CellExtra>>,
}

impl Deref for CellRef<'_> {
    type Target = Cell;

    fn deref(&self) -> &Cell {
        self.cell
    }
}

impl<'a> CellRef<'a> {
    /// `cell` with `extra` (which must be its extra, if it has one).
    #[inline]
    pub(crate) fn new(cell: &'a Cell, extra: Option<&'a Arc<CellExtra>>) -> CellRef<'a> {
        CellRef { cell, extra }
    }

    /// The cell.
    pub fn cell(&self) -> &'a Cell {
        self.cell
    }

    /// The cell's extra data, if it has any.
    pub fn extra(&self) -> Option<&'a Arc<CellExtra>> {
        self.extra
    }

    /// The grapheme cluster tail (empty for most cells).
    pub fn grapheme_tail(&self) -> &'a str {
        self.extra.map_or("", |e| e.grapheme_tail.as_str())
    }

    /// Underline colour (SGR 58), if set.
    pub fn underline_color(&self) -> Option<Color> {
        self.extra.and_then(|e| e.underline_color)
    }

    /// OSC 8 hyperlink, if any.
    pub fn hyperlink(&self) -> Option<HyperlinkId> {
        self.extra.and_then(|e| e.hyperlink)
    }

    /// kitty text sizing data, if any.
    pub fn multicell(&self) -> Option<Multicell> {
        self.extra.and_then(|e| e.multicell)
    }

    /// Append the cell's text (base character and tail) to `out`. Wide
    /// spacers, leading wide spacers and the cells of a multicell
    /// character other than its top-left one contribute nothing, so a
    /// character's text is copied once.
    pub fn push_text(&self, out: &mut String) {
        if self
            .flags
            .intersects(CellFlags::WIDE_SPACER | CellFlags::LEADING_WIDE_SPACER)
            || self.multicell().is_some_and(|m| !m.is_origin())
        {
            return;
        }
        out.push(self.c);
        out.push_str(self.grapheme_tail());
    }

    /// `true` if `other` belongs to the same multicell character as this
    /// cell would at another position: same metadata and same text. Rows
    /// of a character are recognised this way rather than by trusting
    /// `y` and `scale`, as characters can be partially scrolled off or
    /// torn.
    pub fn same_multicell_char(&self, other: CellRef<'_>) -> bool {
        match (self.multicell(), other.multicell()) {
            (Some(a), Some(b)) => {
                a.same_metadata(&b)
                    && self.c == other.c
                    && self.grapheme_tail() == other.grapheme_tail()
            }
            _ => false,
        }
    }

    /// The cell and its extra, detached from the row.
    pub fn detach(&self) -> OwnedCell {
        OwnedCell {
            cell: *self.cell,
            extra: self.extra.cloned(),
        }
    }
}

/// A cell with its extra data, detached from any row (see [`CellRef`]
/// for the accessors). Dereferences to the [`Cell`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnedCell {
    cell: Cell,
    extra: Option<Arc<CellExtra>>,
}

impl Deref for OwnedCell {
    type Target = Cell;

    fn deref(&self) -> &Cell {
        &self.cell
    }
}

impl DerefMut for OwnedCell {
    fn deref_mut(&mut self) -> &mut Cell {
        &mut self.cell
    }
}

impl From<Cell> for OwnedCell {
    /// The cell without extra data.
    fn from(cell: Cell) -> OwnedCell {
        OwnedCell {
            cell: cell.plain(),
            extra: None,
        }
    }
}

impl OwnedCell {
    /// `cell` with `extra`.
    pub fn new(mut cell: Cell, extra: Option<Arc<CellExtra>>) -> OwnedCell {
        cell.has_extra = extra.is_some();
        OwnedCell { cell, extra }
    }

    /// The cell and its extra, as a row hands them out.
    pub fn as_cell_ref(&self) -> CellRef<'_> {
        CellRef::new(&self.cell, self.extra.as_ref())
    }

    /// The cell.
    pub fn cell(&self) -> Cell {
        self.cell
    }

    /// The extra data, if any.
    pub fn extra(&self) -> Option<&Arc<CellExtra>> {
        self.extra.as_ref()
    }

    /// The cell and its extra.
    pub fn into_parts(self) -> (Cell, Option<Arc<CellExtra>>) {
        (self.cell, self.extra)
    }

    /// The grapheme cluster tail (empty for most cells).
    pub fn grapheme_tail(&self) -> &str {
        self.as_cell_ref().grapheme_tail()
    }

    /// Underline colour (SGR 58), if set.
    pub fn underline_color(&self) -> Option<Color> {
        self.as_cell_ref().underline_color()
    }

    /// OSC 8 hyperlink, if any.
    pub fn hyperlink(&self) -> Option<HyperlinkId> {
        self.as_cell_ref().hyperlink()
    }

    /// kitty text sizing data, if any.
    pub fn multicell(&self) -> Option<Multicell> {
        self.as_cell_ref().multicell()
    }

    /// Append the cell's text to `out`: see [`CellRef::push_text`].
    pub fn push_text(&self, out: &mut String) {
        self.as_cell_ref().push_text(out);
    }

    /// Mutable access to the extra, creating it if needed (copy on write
    /// if it is shared with other cells).
    pub fn extra_mut(&mut self) -> &mut CellExtra {
        self.cell.has_extra = true;
        Arc::make_mut(self.extra.get_or_insert_with(Default::default))
    }

    /// Drop the text, wide-character flags and extra, keeping the
    /// colours: see [`Cell::clear_text`].
    pub fn clear_text(&mut self) {
        self.cell.clear_text();
        self.extra = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_is_16_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 16);
    }

    #[test]
    fn default_is_blank() {
        assert!(Cell::default().is_blank());
        assert!(!Cell::blank(Color::Indexed(1)).is_blank());
        let mut c = Cell {
            flags: CellFlags::BOLD | CellFlags::ITALIC,
            ..Cell::default()
        };
        assert!(c.is_blank(), "invisible attributes on a space");
        c.flags = CellFlags::INVERSE;
        assert!(!c.is_blank());
        let c = Cell {
            c: 'x',
            ..Cell::default()
        };
        assert!(!c.is_blank());
    }

    #[test]
    fn extra_is_copy_on_write() {
        let shared = Arc::new(CellExtra {
            underline_color: Some(Color::Indexed(3)),
            ..CellExtra::default()
        });
        let mut a = OwnedCell::new(Cell::default(), Some(shared.clone()));
        let b = a.clone();
        a.extra_mut().grapheme_tail.push('\u{301}');
        assert_eq!(a.grapheme_tail(), "\u{301}");
        assert_eq!(b.grapheme_tail(), "");
        assert_eq!(a.underline_color(), Some(Color::Indexed(3)));
        assert_eq!(shared.grapheme_tail, "");
    }

    #[test]
    fn push_text_skips_spacers() {
        let mut s = String::new();
        let mut c = OwnedCell::from(Cell {
            c: 'e',
            ..Cell::default()
        });
        c.extra_mut().grapheme_tail.push('\u{301}');
        c.push_text(&mut s);
        let spacer = OwnedCell::from(Cell {
            flags: CellFlags::WIDE_SPACER,
            ..Cell::default()
        });
        spacer.push_text(&mut s);
        assert_eq!(s, "e\u{301}");
    }

    fn multicell_cell(c: char, m: Multicell) -> OwnedCell {
        OwnedCell::new(
            Cell {
                c,
                ..Cell::default()
            },
            Some(Arc::new(CellExtra {
                multicell: Some(m),
                ..CellExtra::default()
            })),
        )
    }

    #[test]
    fn multicell_geometry() {
        let m = Multicell {
            scale: 3,
            width: 2,
            ..Multicell::default()
        };
        assert_eq!((m.cols(), m.rows(), m.fraction()), (6, 3, None));
        assert_eq!(m.font_scale(), 3.0);
        assert!(m.is_origin() && !m.at(1, 0).is_origin());
        assert!(m.same_metadata(&m.at(5, 2)));
        assert!(!m.same_metadata(&Multicell { scale: 2, ..m }));
        let half = Multicell {
            numerator: 1,
            denominator: 2,
            ..m
        };
        assert_eq!((half.fraction(), half.font_scale()), (Some((1, 2)), 1.5));
        let whole = Multicell {
            numerator: 2,
            denominator: 2,
            ..m
        };
        assert_eq!(whole.fraction(), None, "n must be below d");
        assert_eq!(Multicell::default().cols(), 1, "zero values count as 1");
    }

    #[test]
    fn push_text_gives_a_multicell_character_once() {
        let m = Multicell {
            scale: 2,
            width: 1,
            ..Multicell::default()
        };
        let mut s = String::new();
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            multicell_cell('A', m.at(x, y)).push_text(&mut s);
        }
        assert_eq!(s, "A");
    }

    #[test]
    fn same_multicell_char() {
        let m = Multicell {
            scale: 2,
            width: 1,
            ..Multicell::default()
        };
        let a = multicell_cell('A', m);
        let a = a.as_cell_ref();
        assert!(a.same_multicell_char(multicell_cell('A', m.at(1, 1)).as_cell_ref()));
        assert!(!a.same_multicell_char(multicell_cell('B', m).as_cell_ref()));
        assert!(
            !a.same_multicell_char(multicell_cell('A', Multicell { width: 2, ..m }).as_cell_ref())
        );
        let mut tailed = multicell_cell('A', m);
        tailed.extra_mut().grapheme_tail.push('\u{301}');
        assert!(!a.same_multicell_char(tailed.as_cell_ref()));
        assert!(!a.same_multicell_char(OwnedCell::default().as_cell_ref()));
    }

    #[test]
    fn clear_text_keeps_colours() {
        let mut c = Cell {
            c: '漢',
            bg: Color::Indexed(4),
            flags: CellFlags::WIDE | CellFlags::BOLD,
            ..Cell::default()
        };
        c.clear_text();
        assert_eq!(c.c, ' ');
        assert_eq!(c.bg, Color::Indexed(4));
        assert_eq!(c.flags, CellFlags::BOLD);
    }
}
