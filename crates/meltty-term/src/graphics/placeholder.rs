//! Unicode placeholders: images shown by text.
//!
//! A cell holding [`PLACEHOLDER`] shows a part of an image that has a
//! virtual placement (`U=1`): the image id is in the foreground colour
//! (24 bits, or 8 with a 256-colour index), the placement id optionally
//! in the underline colour, and the image row, column and most
//! significant id byte in up to three combining diacritics. Missing
//! diacritics are inferred from the cell to the left, so a row of cells
//! is cut into runs that each show consecutive columns of one image row.
//!
//! Since the placeholders are ordinary text, programs that know nothing
//! about images (tmux, editors) move them around, and the images with
//! them.

use crate::cell::CellRef;
use crate::color::Color;
use crate::row::Row;

/// The placeholder character (a private use code point).
pub const PLACEHOLDER: char = '\u{10EEEE}';

/// The row and column diacritics of Unicode placeholders, sorted: the
/// number a diacritic encodes is its index (kitty's
/// `rowcolumn-diacritics.txt`, combining class 230 marks of Unicode 6.0).
const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];

/// The number a row or column diacritic encodes, plus one; 0 if `c` is
/// not one of them.
pub(crate) fn diacritic_number(c: char) -> u32 {
    DIACRITICS
        .binary_search(&u32::from(c))
        .map_or(0, |i| i as u32 + 1)
}

/// The id a colour encodes: the 256-colour index, or the 24 bits of an
/// RGB colour; 0 for the default colour.
fn color_id(color: Color) -> u32 {
    match color {
        Color::Default => 0,
        Color::Named(named) => named as u32,
        Color::Indexed(i) => u32::from(i),
        Color::Rgb(c) => u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b),
    }
}

/// Placeholder cells next to each other on one row that show consecutive
/// columns of one row of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// Viewport row and first column of the run.
    pub row: usize,
    pub col: usize,
    /// Number of cells.
    pub len: u32,
    pub image_id: u32,
    /// The placement id; 0 for any virtual placement of the image.
    pub placement_id: u32,
    /// The image row and its first column shown, 0-based, in cells of the
    /// virtual placement.
    pub img_row: u32,
    pub img_col: u32,
}

/// What a placeholder cell encodes: 1-based row, column and most
/// significant id byte (0 when not given).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Code {
    id: u32,
    placement: u32,
    row: u32,
    col: u32,
    msb: u32,
}

impl Code {
    fn of(cell: CellRef<'_>) -> Code {
        let mut marks = cell.grapheme_tail().chars();
        let mut next = || marks.next().map_or(0, diacritic_number);
        let (row, col, msb) = (next(), next(), next());
        Code {
            id: color_id(cell.fg) & 0xff_ffff,
            placement: cell.underline_color().map_or(0, color_id) & 0xff_ffff,
            row,
            col,
            msb,
        }
    }

    /// Whether `self` continues a run whose last cell is `prev`.
    fn continues(&self, prev: &Code) -> bool {
        self.id == prev.id
            && self.placement == prev.placement
            && (self.row == 0 || self.row == prev.row)
            && (self.col == 0 || self.col == prev.col.wrapping_add(1))
            && (self.msb == 0 || self.msb == prev.msb)
    }
}

/// Append the runs of placeholder cells of `cells` (viewport row `row`) to
/// `out`, like kitty's `screen_render_line_graphics`.
pub(crate) fn scan_row(cells: &Row, row: usize, out: &mut Vec<Run>) {
    let mut len = 0u32;
    let mut prev = Code::default();
    let mut flush = |end: usize, len: u32, prev: &Code| {
        if len == 0 {
            return;
        }
        out.push(Run {
            row,
            col: end - len as usize,
            len,
            image_id: prev.id | prev.msb.saturating_sub(1) << 24,
            placement_id: prev.placement,
            img_row: prev.row.saturating_sub(1),
            img_col: prev.col.saturating_sub(len),
        });
    };
    for (x, cell) in cells.iter().enumerate() {
        if cell.c != PLACEHOLDER {
            flush(x, len, &prev);
            len = 0;
            continue;
        }
        let mut code = Code::of(cell);
        if len > 0 && code.continues(&prev) {
            len += 1;
            code.row = prev.row.max(1);
            code.col = prev.col.saturating_add(1);
            code.msb = prev.msb.max(1);
        } else {
            flush(x, len, &prev);
            len = 1;
            code.row = code.row.max(1);
            code.col = code.col.max(1);
            code.msb = code.msb.max(1);
        }
        prev = code;
    }
    flush(cells.len(), len, &prev);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::{Cell, CellExtra, OwnedCell};
    use crate::color::Rgb;
    use std::sync::Arc;

    fn ph(fg: Color, marks: &[u32]) -> OwnedCell {
        let tail: String = marks
            .iter()
            .map(|&n| char::from_u32(DIACRITICS[n as usize]).unwrap())
            .collect();
        let cell = Cell {
            c: PLACEHOLDER,
            fg,
            ..Cell::default()
        };
        let extra = (!tail.is_empty()).then(|| {
            Arc::new(CellExtra {
                grapheme_tail: tail,
                ..CellExtra::default()
            })
        });
        OwnedCell::new(cell, extra)
    }

    fn runs(cells: &[OwnedCell]) -> Vec<Run> {
        let mut row = Row::new(cells.len());
        for (x, cell) in cells.iter().enumerate() {
            row.put(x, cell.clone());
        }
        let mut out = Vec::new();
        scan_row(&row, 3, &mut out);
        out
    }

    #[test]
    fn diacritic_numbers() {
        assert_eq!(diacritic_number('\u{305}'), 1);
        assert_eq!(diacritic_number('\u{30D}'), 2);
        assert_eq!(diacritic_number('\u{30E}'), 3);
        assert_eq!(diacritic_number('\u{1D244}'), 297);
        assert_eq!(diacritic_number('a'), 0);
        assert_eq!(diacritic_number('\u{300}'), 0);
    }

    #[test]
    fn explicit_rows_and_columns() {
        let fg = Color::Indexed(42);
        let cells = [ph(fg, &[0, 0]), ph(fg, &[0, 1]), OwnedCell::default()];
        assert_eq!(
            runs(&cells),
            [Run {
                row: 3,
                col: 0,
                len: 2,
                image_id: 42,
                placement_id: 0,
                img_row: 0,
                img_col: 0,
            }]
        );
    }

    #[test]
    fn missing_diacritics_are_inferred() {
        let fg = Color::Indexed(42);
        // Row 1 given on the first cell only.
        let cells = [ph(fg, &[1]), ph(fg, &[]), ph(fg, &[])];
        let r = runs(&cells);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].len, r[0].img_row, r[0].img_col), (3, 1, 0));
        // A row diacritic that differs starts a new run.
        let cells = [ph(fg, &[0, 0]), ph(fg, &[1])];
        let r = runs(&cells);
        assert_eq!(r.len(), 2);
        assert_eq!((r[1].col, r[1].img_row, r[1].img_col), (1, 1, 0));
        // A column that does not follow too.
        let cells = [ph(fg, &[0, 0]), ph(fg, &[0, 5])];
        let r = runs(&cells);
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].img_col, 5);
    }

    #[test]
    fn high_id_byte_and_rgb_ids() {
        let fg = Color::Rgb(Rgb::new(0, 0, 42));
        let cells = [ph(fg, &[0, 0, 2]), ph(fg, &[])];
        let r = runs(&cells);
        assert_eq!(r[0].image_id, 42 + (2 << 24));
        assert_eq!(r[0].len, 2);
        let cells = [ph(Color::Rgb(Rgb::new(1, 2, 3)), &[])];
        assert_eq!(runs(&cells)[0].image_id, 0x01_0203);
        let cells = [ph(Color::Named(crate::color::NamedColor::Red), &[])];
        assert_eq!(runs(&cells)[0].image_id, 1);
    }

    #[test]
    fn placement_id_from_the_underline_colour() {
        let mut cell = ph(Color::Indexed(7), &[0, 0]);
        cell.extra_mut().underline_color = Some(Color::Indexed(9));
        let other = ph(Color::Indexed(7), &[]);
        let r = runs(&[cell, other]);
        // Different placement ids: two runs.
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].placement_id, 9);
        assert_eq!(r[1].placement_id, 0);
    }

    #[test]
    fn other_text_ends_runs() {
        let fg = Color::Default;
        let cells = [
            ph(fg, &[]),
            OwnedCell::default(),
            ph(fg, &[]),
            ph(Color::Indexed(1), &[]),
        ];
        let r = runs(&cells);
        assert_eq!(r.len(), 3);
        assert_eq!(r.iter().map(|r| r.col).collect::<Vec<_>>(), [0, 2, 3]);
        assert!(runs(&[]).is_empty());
    }
}
