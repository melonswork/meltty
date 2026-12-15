//! Cells drawn differently from what the terminal says: the selection,
//! search matches and the link under the pointer.
//!
//! [`Highlights`] belongs to a pane's [`PaneRender`](super::PaneRender).
//! The window sets what it wants marked (a search pattern and its current
//! match, a hovered link); [`Highlights::refresh`] runs with the terminal
//! locked, just before the snapshot is updated, and works out the
//! selection and the matches in view. The snapshot then asks for the
//! [`Mark`]s of every visible row ([`Highlights::row_marks`]): a row is
//! copied again when its marks change, and [`apply`] recolours the copy,
//! so marked rows are cached like any other.

use std::sync::Arc;

use meltty_term::{
    CellFlags, HyperlinkId, Match, Point, RegexSearch, Rgb, SelectionRange, Terminal,
    UnderlineStyle,
};

use super::snapshot::SnapCell;

/// What a mark does to its cells. Later marks of a row are applied over
/// earlier ones: matches, then the current match, the selection, a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarkKind {
    /// A search match.
    Match,
    /// The current search match.
    CurrentMatch,
    /// Selected text.
    Selection,
    /// The link under the pointer: underlined.
    Link,
}

/// Columns `start..end` of a row, marked as `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// First column.
    pub start: u16,
    /// One past the last column.
    pub end: u16,
    /// What the mark is.
    pub kind: MarkKind,
}

/// Colours of the marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarkColors {
    /// Selection background; `None` swaps text and background colours.
    pub selection_background: Option<Rgb>,
    /// Selected text; `None` keeps the text colour.
    pub selection_foreground: Option<Rgb>,
    /// Text of search matches.
    pub match_foreground: Rgb,
    /// Background of search matches.
    pub match_background: Rgb,
    /// Text of the current match.
    pub current_foreground: Rgb,
    /// Background of the current match.
    pub current_background: Rgb,
}

impl MarkColors {
    /// Take the search colours from the configuration.
    pub fn set_search(&mut self, colors: &meltty_config::SearchColors) {
        let rgb = crate::config::term_rgb;
        self.match_foreground = rgb(colors.match_foreground);
        self.match_background = rgb(colors.match_background);
        self.current_foreground = rgb(colors.current_foreground);
        self.current_background = rgb(colors.current_background);
    }
}

/// A search to highlight.
#[derive(Debug, Clone)]
pub struct SearchMarks {
    /// The pattern.
    pub regex: Arc<RegexSearch>,
    /// Changes whenever the pattern does (the matches are found again).
    pub serial: u64,
    /// The current match.
    pub current: Option<Match>,
}

/// The link under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMarks {
    /// The cells of a URL found in the text, both ends included.
    Range(Point, Point),
    /// Every cell of an OSC 8 hyperlink in view.
    Hyperlink(HyperlinkId),
}

/// What the visible matches were found for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewKey {
    generation: u64,
    epoch: u64,
    top: u64,
    rows: usize,
    cols: usize,
}

/// The marks of one pane. See the [module docs](self).
#[derive(Debug, Default)]
pub struct Highlights {
    /// The search to highlight, set by the window.
    pub search: Option<SearchMarks>,
    /// The link under the pointer, set by the window.
    pub link: Option<LinkMarks>,
    /// The colours marks are drawn in: the window sets the search
    /// colours, [`refresh`](Highlights::refresh) the selection colours
    /// from the terminal's palette (which programs can change).
    pub colors: MarkColors,
    selection: Option<SelectionRange>,
    /// Matches at least partly in view, in order.
    matches: Vec<Match>,
    matches_for: Option<(ViewKey, u64)>,
    /// Cells of the hovered hyperlink in view: line, columns.
    link_cells: Vec<(u64, u16, u16)>,
    link_for: Option<(ViewKey, HyperlinkId)>,
}

impl Highlights {
    /// Bring the selection and the visible matches up to date with `term`
    /// (locked by the caller). Matches are only searched again when the
    /// text, the view or the pattern changed.
    pub fn refresh(&mut self, term: &Terminal) {
        self.selection = term.selection_range();
        let palette = term.palette();
        self.colors.selection_background = palette.selection_background;
        self.colors.selection_foreground = palette.selection_foreground;
        let grid = term.grid();
        let view = ViewKey {
            generation: term.generation(),
            epoch: term.damage_epoch(),
            top: grid.viewport_top_line(),
            rows: grid.rows(),
            cols: grid.cols(),
        };
        match &self.search {
            Some(search) => {
                let key = (view, search.serial);
                if self.matches_for != Some(key) {
                    self.matches = term.visible_matches(&search.regex);
                    self.matches_for = Some(key);
                }
            }
            None => {
                self.matches.clear();
                self.matches_for = None;
            }
        }
        match self.link {
            Some(LinkMarks::Hyperlink(id)) => {
                if self.link_for != Some((view, id)) {
                    self.link_for = Some((view, id));
                    hyperlink_cells(term, id, &mut self.link_cells);
                }
            }
            _ => {
                self.link_cells.clear();
                self.link_for = None;
            }
        }
    }

    /// The selection found by the last [`refresh`](Highlights::refresh).
    pub fn selection(&self) -> Option<SelectionRange> {
        self.selection
    }

    /// The marks of absolute line `line` of a grid `cols` wide, in the
    /// order they are applied, into `out` (cleared first).
    pub fn row_marks(&self, line: u64, cols: usize, out: &mut Vec<Mark>) {
        out.clear();
        let mut push = |columns: Option<std::ops::Range<usize>>, kind| {
            if let Some(c) = columns {
                out.push(Mark {
                    start: clamp_u16(c.start),
                    end: clamp_u16(c.end),
                    kind,
                });
            }
        };
        if let Some(search) = &self.search {
            // Matches are ordered by start; skip those that end above.
            let first = self.matches.partition_point(|m| m.end.line < line);
            for m in self.matches[first..]
                .iter()
                .take_while(|m| m.start.line <= line)
            {
                if Some(*m) != search.current {
                    push(m.columns(line, cols), MarkKind::Match);
                }
            }
            if let Some(current) = search.current {
                push(current.columns(line, cols), MarkKind::CurrentMatch);
            }
        }
        if let Some(selection) = self.selection {
            push(selection.columns(line, cols), MarkKind::Selection);
        }
        match self.link {
            Some(LinkMarks::Range(start, end)) => {
                let range = SelectionRange::new(start.min(end), start.max(end), false);
                push(range.columns(line, cols), MarkKind::Link);
            }
            Some(LinkMarks::Hyperlink(_)) => {
                let first = self.link_cells.partition_point(|&(l, _, _)| l < line);
                for &(_, start, end) in self.link_cells[first..]
                    .iter()
                    .take_while(|&&(l, _, _)| l == line)
                {
                    push(Some(usize::from(start)..usize::from(end)), MarkKind::Link);
                }
            }
            None => {}
        }
    }
}

fn clamp_u16(v: usize) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

/// Runs of cells in view whose hyperlink is `id`: line, columns.
fn hyperlink_cells(term: &Terminal, id: HyperlinkId, out: &mut Vec<(u64, u16, u16)>) {
    out.clear();
    for (line, row) in term.grid().viewport() {
        let mut run: Option<usize> = None;
        let cells = row.cells();
        for (col, cell) in cells.iter().enumerate() {
            // The right half of a wide character belongs to it.
            let linked = cell.hyperlink() == Some(id)
                || (cell.flags.contains(CellFlags::WIDE_SPACER)
                    && col > 0
                    && cells[col - 1].hyperlink() == Some(id));
            match (linked, run) {
                (true, None) => run = Some(col),
                (false, Some(start)) => {
                    out.push((line, clamp_u16(start), clamp_u16(col)));
                    run = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run {
            out.push((line, clamp_u16(start), clamp_u16(cells.len())));
        }
    }
}

/// Recolour `cells` (a row copied from the terminal) for its `marks`.
pub fn apply(marks: &[Mark], cells: &mut [SnapCell], colors: &MarkColors, background: Rgb) {
    for mark in marks {
        let end = usize::from(mark.end).min(cells.len());
        let start = usize::from(mark.start).min(end);
        for cell in &mut cells[start..end] {
            let old_fg = cell.fg;
            let (fg, bg) = match mark.kind {
                MarkKind::Match => (colors.match_foreground, colors.match_background),
                MarkKind::CurrentMatch => (colors.current_foreground, colors.current_background),
                MarkKind::Selection => match colors.selection_background {
                    Some(bg) => (colors.selection_foreground.unwrap_or(cell.fg), bg),
                    None => (
                        colors
                            .selection_foreground
                            .unwrap_or(cell.bg.unwrap_or(background)),
                        cell.fg,
                    ),
                },
                MarkKind::Link => {
                    if cell.underline == UnderlineStyle::None {
                        cell.underline = UnderlineStyle::Single;
                        cell.decoration = cell.fg;
                    }
                    continue;
                }
            };
            cell.bg = Some(bg);
            // Hidden text stays hidden.
            cell.fg = if cell.flags.contains(CellFlags::HIDDEN) {
                bg
            } else {
                fg
            };
            if cell.decoration == old_fg {
                cell.decoration = cell.fg;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meltty_term::{Direction, SelectionType, TermSize};

    fn term(text: &[u8]) -> Terminal {
        let mut t = Terminal::new(TermSize::new(20, 4), Default::default());
        t.advance(text);
        t
    }

    fn marks(h: &Highlights, line: u64) -> Vec<(u16, u16, MarkKind)> {
        let mut out = Vec::new();
        h.row_marks(line, 20, &mut out);
        out.iter().map(|m| (m.start, m.end, m.kind)).collect()
    }

    #[test]
    fn no_marks_without_highlights() {
        let t = term(b"hello");
        let mut h = Highlights::default();
        h.refresh(&t);
        assert_eq!(marks(&h, 0), []);
    }

    #[test]
    fn selection_marks_its_columns() {
        let mut t = term(b"hello world\r\nsecond line");
        t.select(SelectionType::Simple, Point::new(0, 6), Point::new(1, 2));
        let mut h = Highlights::default();
        h.refresh(&t);
        assert_eq!(marks(&h, 0), [(6, 20, MarkKind::Selection)]);
        assert_eq!(marks(&h, 1), [(0, 3, MarkKind::Selection)]);
        assert_eq!(marks(&h, 2), []);
    }

    #[test]
    fn search_marks_matches_and_the_current_one() {
        let t = term(b"ab ab\r\nab");
        let regex = Arc::new(RegexSearch::new("ab").unwrap());
        let current = t.search(&regex, Point::new(u64::MAX, 0), Direction::Backward);
        let mut h = Highlights {
            search: Some(SearchMarks {
                regex,
                serial: 1,
                current,
            }),
            ..Highlights::default()
        };
        h.refresh(&t);
        assert_eq!(
            marks(&h, 0),
            [(0, 2, MarkKind::Match), (3, 5, MarkKind::Match)]
        );
        assert_eq!(marks(&h, 1), [(0, 2, MarkKind::CurrentMatch)]);
    }

    #[test]
    fn hyperlinks_are_marked_where_they_are_in_view() {
        let t = term(b"x \x1b]8;;http://a\x1b\\link\x1b]8;;\x1b\\ y\r\n\x1b]8;;http://a\x1b\\no");
        let (id, _) = t.hyperlink_at(Point::new(0, 2)).unwrap();
        let mut h = Highlights {
            link: Some(LinkMarks::Hyperlink(id)),
            ..Highlights::default()
        };
        h.refresh(&t);
        assert_eq!(marks(&h, 0), [(2, 6, MarkKind::Link)]);
        // Another OSC 8 without an id is another link.
        assert_eq!(marks(&h, 1), []);
        h.link = Some(LinkMarks::Range(Point::new(1, 3), Point::new(1, 0)));
        h.refresh(&t);
        assert_eq!(marks(&h, 1), [(0, 4, MarkKind::Link)]);
    }

    #[test]
    fn marks_recolour_cells() {
        let fg = Rgb::new(200, 200, 200);
        let red = Rgb::new(255, 0, 0);
        let bg = Rgb::new(0, 0, 0);
        let mut cells = vec![
            SnapCell {
                ch: 'a',
                fg,
                decoration: fg,
                ..SnapCell::default()
            };
            4
        ];
        let colors = MarkColors {
            selection_background: Some(Rgb::new(1, 2, 3)),
            match_foreground: Rgb::new(9, 9, 9),
            match_background: red,
            ..MarkColors::default()
        };
        let marks = [
            Mark {
                start: 0,
                end: 2,
                kind: MarkKind::Match,
            },
            Mark {
                start: 1,
                end: 3,
                kind: MarkKind::Selection,
            },
            Mark {
                start: 3,
                end: 9,
                kind: MarkKind::Link,
            },
        ];
        apply(&marks, &mut cells, &colors, bg);
        assert_eq!((cells[0].fg, cells[0].bg), (Rgb::new(9, 9, 9), Some(red)));
        assert_eq!(cells[1].bg, Some(Rgb::new(1, 2, 3)), "selection on top");
        assert_eq!(cells[1].fg, Rgb::new(9, 9, 9), "keeps the text colour");
        assert_eq!(cells[2].fg, fg);
        assert_eq!(cells[3].underline, UnderlineStyle::Single);
        assert_eq!(cells[3].bg, None);
        // Without a selection colour, the colours swap.
        let mut cells = vec![
            SnapCell {
                ch: 'a',
                fg,
                ..SnapCell::default()
            };
            1
        ];
        let marks = [Mark {
            start: 0,
            end: 1,
            kind: MarkKind::Selection,
        }];
        apply(&marks, &mut cells, &MarkColors::default(), bg);
        assert_eq!((cells[0].fg, cells[0].bg), (bg, Some(fg)));
    }
}
