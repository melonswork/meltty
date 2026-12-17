//! A menu meltty draws itself (Linux, where there is no toolkit to ask;
//! and macOS runs that ask for it with `MELTTY_DRAWN_MENU=1`): boxes in
//! the window over everything else, one per open level, each item a row
//! with its check mark, title, key chips and, for a submenu, an arrow.
//!
//! This is the state and geometry, in physical pixels: which levels are
//! open where, which row is highlighted, what the keys and the pointer
//! do. `paint/menu.rs` draws it.
//!
//! - Up and Down move between the rows that can be chosen, Home and End
//!   go to the first and last; Right (or Enter) opens a submenu, Left
//!   closes it; Enter chooses; Escape closes a level, the last one the
//!   menu; a letter goes to the next row starting with it.
//! - The pointer highlights the row under it and opens a submenu when it
//!   rests on its row; a click (or releasing the button that opened the
//!   menu, after moving) chooses; a press outside the boxes closes the
//!   menu. The wheel scrolls a level too long for the window.
//! - The root opens at the pointer, a submenu beside its row; either
//!   moves to the other side, or up, to stay in the window.

use meltty_render::Rect;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{Item, Menu, MenuCommand};

/// The narrowest box, points.
const MIN_WIDTH_PT: f32 = 200.0;
/// The widest box, points.
const MAX_WIDTH_PT: f32 = 480.0;
/// Space kept free between a box and the window's edges, points.
const MARGIN_PT: f32 = 4.0;
/// Space left and right of a row's contents, points.
pub const PAD_PT: f32 = 10.0;
/// Space above and below a row's text, points.
const ROW_PAD_PT: f32 = 3.0;
/// Space above the first row and below the last, points.
pub const LIST_PAD_PT: f32 = 5.0;
/// Height of a separator row, points.
const SEPARATOR_PT: f32 = 9.0;
/// Corner radius of a box, points.
pub const RADIUS_PT: f32 = 7.0;
/// Space inside a key chip, left and right of its text, points.
pub const CHIP_PAD_PT: f32 = 4.0;
/// Space between two chips, points.
pub const CHIP_GAP_PT: f32 = 3.0;
/// Space between the title and the chips, points.
const TITLE_GAP_PT: f32 = 24.0;
/// How far the pointer moves before releasing the button that opened
/// the menu chooses the row under it, points.
const DRAG_PT: f32 = 4.0;

/// Columns for the check mark at the left of each row, and for the
/// submenu arrow at the right.
pub const MARK_COLS: usize = 2;

/// The fewest rows a level shows; a window too small for that gets no
/// menu.
const MIN_ROWS: usize = 3;

/// The window a menu is drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    /// Its size, pixels.
    pub size: (f32, f32),
    /// The cell size of its font, pixels.
    pub cell: (f32, f32),
    /// Pixels per point.
    pub scale: f32,
}

impl Geometry {
    /// Points to pixels, rounded.
    pub fn px(&self, pt: f32) -> f32 {
        (pt * self.scale).round()
    }
}

/// Where a menu opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Anchor {
    /// At a point (the pointer, the cursor): its top left corner there,
    /// or another corner when that does not fit.
    Point(f32, f32),
    /// Under a button, its left edge (or right edge) lined up with it.
    Below(Rect),
}

/// Keys a menu handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKey {
    /// The previous row that can be chosen.
    Up,
    /// The next one.
    Down,
    /// The first.
    Home,
    /// The last.
    End,
    /// Close the submenu.
    Left,
    /// Open the highlighted submenu.
    Right,
    /// Choose the highlighted row (or open its submenu).
    Enter,
    /// Close the deepest level.
    Escape,
    /// Go to the next row starting with this letter.
    Char(char),
}

/// What a key, click or move did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing changed.
    Unchanged,
    /// The menu looks different (redraw it).
    Changed,
    /// The menu closed without a choice.
    Closed,
    /// An entry was chosen; the menu closed.
    Chosen(MenuCommand),
}

/// One open box: the root menu or a submenu.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// Where its menu is: indexes into the root, then into submenus.
    pub path: Vec<usize>,
    /// The box.
    pub rect: Rect,
    /// The height of each item's row.
    heights: Vec<f32>,
    /// The first item shown (more than fit scroll).
    pub first: usize,
    /// How many are shown from there.
    pub shown: usize,
    /// The highlighted item, if any.
    pub highlighted: Option<usize>,
}

impl Level {
    /// The items shown with their rows on screen.
    pub fn rows(&self, g: &Geometry) -> impl Iterator<Item = (usize, Rect)> + '_ {
        let mut y = self.rect.y + g.px(LIST_PAD_PT);
        (self.first..self.first + self.shown).map(move |i| {
            let height = self.heights[i];
            let row = Rect::new(self.rect.x, y, self.rect.width, height);
            y += height;
            (i, row)
        })
    }

    /// The row of item `i`, if it is shown.
    pub fn row(&self, g: &Geometry, i: usize) -> Option<Rect> {
        self.rows(g).find(|&(j, _)| j == i).map(|(_, r)| r)
    }

    /// How many items there are.
    pub fn len(&self) -> usize {
        self.heights.len()
    }

    /// Whether the level has no items (never: empty menus are not
    /// opened).
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    /// The item at `(x, y)`, if the point is on a shown row.
    fn item_at(&self, g: &Geometry, x: f32, y: f32) -> Option<usize> {
        if !inside(&self.rect, x, y) {
            return None;
        }
        self.rows(g)
            .find(|(_, r)| (r.y..r.bottom()).contains(&y))
            .map(|(i, _)| i)
    }

    /// Scroll so item `i` is shown.
    fn reveal(&mut self, i: usize) {
        if i < self.first {
            self.first = i;
        } else if i >= self.first + self.shown {
            self.first = i + 1 - self.shown;
        }
    }
}

/// A menu drawn in a window.
#[derive(Debug, Clone)]
pub struct DrawnMenu {
    menu: Menu,
    levels: Vec<Level>,
    geometry: Geometry,
    /// Where the press that opened the menu was, until the pointer moves
    /// away from it (then releasing that button chooses).
    opening_press: Option<(f32, f32)>,
    /// A button went down on a box (releasing it there chooses).
    pressed: bool,
}

impl DrawnMenu {
    /// `menu` opened at `anchor` in a window of `geometry`; `None` when
    /// it is empty or the window has no room for it.
    pub fn open(menu: Menu, anchor: Anchor, geometry: Geometry) -> Option<DrawnMenu> {
        if menu.is_empty() {
            return None;
        }
        let root = place(&menu, Vec::new(), &geometry, anchor)?;
        let opening_press = match anchor {
            Anchor::Point(x, y) => Some((x, y)),
            Anchor::Below(_) => None,
        };
        Some(DrawnMenu {
            menu,
            levels: vec![root],
            geometry,
            opening_press,
            pressed: false,
        })
    }

    /// The menu shown.
    pub fn menu(&self) -> &Menu {
        &self.menu
    }

    /// The open levels, the root first.
    pub fn levels(&self) -> &[Level] {
        &self.levels
    }

    /// The window it was laid out for.
    pub fn geometry(&self) -> &Geometry {
        &self.geometry
    }

    /// The items of `level`.
    pub fn items(&self, level: &Level) -> &[Item] {
        self.menu
            .submenu(&level.path)
            .map_or(&[], |m| m.items.as_slice())
    }

    /// Whether `(x, y)` is on one of the boxes.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.levels.iter().any(|l| inside(&l.rect, x, y))
    }

    /// Highlight `i` of the deepest level, scrolled into view.
    fn highlight(&mut self, i: usize) {
        if let Some(level) = self.levels.last_mut() {
            level.highlighted = Some(i);
            level.reveal(i);
        }
    }

    /// The items of the deepest level that can be chosen or opened.
    fn choosable(&self) -> Vec<usize> {
        let Some(level) = self.levels.last() else {
            return Vec::new();
        };
        self.items(level)
            .iter()
            .enumerate()
            .filter(|(_, item)| item.is_enabled())
            .map(|(i, _)| i)
            .collect()
    }

    /// Open the submenu at item `i` of level `depth` (closing deeper
    /// ones), its first row highlighted if `highlight`.
    fn open_submenu(&mut self, depth: usize, i: usize, highlight: bool) -> bool {
        self.levels.truncate(depth + 1);
        let level = &self.levels[depth];
        let Some(row) = level.row(&self.geometry, i) else {
            return false;
        };
        let mut path = level.path.clone();
        path.push(i);
        let parent = level.rect;
        let Some(menu) = self.menu.submenu(&path) else {
            return false;
        };
        if menu.is_empty() {
            return false;
        }
        let Some(mut sub) = place_beside(menu, path, &self.geometry, parent, row) else {
            return false;
        };
        if highlight {
            sub.highlighted = self
                .menu
                .submenu(&sub.path)
                .and_then(|m| m.items.iter().position(Item::is_enabled));
        }
        self.levels.push(sub);
        true
    }

    /// Handle a key.
    pub fn key(&mut self, key: MenuKey) -> Outcome {
        let depth = self.levels.len() - 1;
        let highlighted = self.levels[depth].highlighted;
        let rows = self.choosable();
        let step = |forward: bool| -> Option<usize> {
            let at = highlighted?;
            let pos = rows.iter().position(|&r| r == at)?;
            let n = rows.len();
            Some(
                rows[if forward {
                    (pos + 1) % n
                } else {
                    (pos + n - 1) % n
                }],
            )
        };
        let to = match key {
            MenuKey::Up => step(false).or(rows.last().copied()),
            MenuKey::Down => step(true).or(rows.first().copied()),
            MenuKey::Home => rows.first().copied(),
            MenuKey::End => rows.last().copied(),
            MenuKey::Char(c) => self.next_starting_with(c),
            MenuKey::Left => {
                if depth == 0 {
                    return Outcome::Unchanged;
                }
                self.levels.pop();
                return Outcome::Changed;
            }
            MenuKey::Escape => {
                if depth == 0 {
                    return Outcome::Closed;
                }
                self.levels.pop();
                return Outcome::Changed;
            }
            MenuKey::Right | MenuKey::Enter => {
                let Some(i) = highlighted else {
                    return Outcome::Unchanged;
                };
                let level = &self.levels[depth];
                return match self.items(level).get(i) {
                    Some(Item::Submenu(_)) => {
                        if self.open_submenu(depth, i, true) {
                            Outcome::Changed
                        } else {
                            Outcome::Unchanged
                        }
                    }
                    Some(Item::Entry(entry)) if key == MenuKey::Enter && entry.enabled => {
                        Outcome::Chosen(entry.command.clone())
                    }
                    _ => Outcome::Unchanged,
                };
            }
        };
        match to {
            Some(i) if Some(i) != highlighted => {
                self.levels.truncate(depth + 1);
                self.highlight(i);
                Outcome::Changed
            }
            _ => Outcome::Unchanged,
        }
    }

    /// The next item of the deepest level after the highlighted one
    /// (round to the start) whose title starts with `c`, ignoring case.
    fn next_starting_with(&self, c: char) -> Option<usize> {
        let level = self.levels.last()?;
        let items = self.items(level);
        let lower: Vec<char> = c.to_lowercase().collect();
        let starts = |item: &Item| {
            item.is_enabled()
                && item.title().is_some_and(|t| {
                    t.chars()
                        .find(|c| c.is_alphanumeric())
                        .is_some_and(|f| f.to_lowercase().eq(lower.iter().copied()))
                })
        };
        let after = level.highlighted.map_or(0, |h| h + 1);
        (after..items.len())
            .chain(0..after)
            .find(|&i| starts(&items[i]))
    }

    /// The pointer moved to `(x, y)`: highlight the row under it, open
    /// the submenu there; off the boxes, the highlight stays in the
    /// open submenus and leaves the deepest level.
    pub fn pointer_moved(&mut self, x: f32, y: f32) -> Outcome {
        if let Some((px, py)) = self.opening_press {
            let drag = self.geometry.px(DRAG_PT);
            if (x - px).abs() > drag || (y - py).abs() > drag {
                self.opening_press = None;
            }
        }
        let geometry = self.geometry;
        let hit = self.levels.iter().enumerate().rev().find_map(|(depth, l)| {
            inside(&l.rect, x, y).then(|| (depth, l.item_at(&geometry, x, y)))
        });
        let Some((depth, item)) = hit else {
            // Off every box: the deepest level loses its highlight unless
            // it leads to an open submenu.
            let last = self.levels.len() - 1;
            let level = &mut self.levels[last];
            if level.highlighted.take().is_some() {
                return Outcome::Changed;
            }
            return Outcome::Unchanged;
        };
        let level = &self.levels[depth];
        let enabled = item.filter(|&i| self.items(level).get(i).is_some_and(Item::is_enabled));
        let open_below = self.levels.get(depth + 1).map(|l| l.path.clone());
        if level.highlighted == enabled {
            // Back on the row of the open submenu, or still on the same
            // row: close what is open deeper than that submenu.
            let keep = match (&open_below, enabled) {
                (Some(path), Some(i)) if path.last() == Some(&i) => depth + 2,
                _ => depth + 1,
            };
            if self.levels.len() > keep {
                self.levels.truncate(keep);
                return Outcome::Changed;
            }
            return Outcome::Unchanged;
        }
        self.levels.truncate(depth + 1);
        self.levels[depth].highlighted = enabled;
        if let Some(i) = enabled
            && matches!(
                self.items(&self.levels[depth]).get(i),
                Some(Item::Submenu(_))
            )
        {
            self.open_submenu(depth, i, false);
        }
        Outcome::Changed
    }

    /// A mouse button went down at `(x, y)`: outside the boxes the menu
    /// closes (and the press does nothing else).
    pub fn press(&mut self, x: f32, y: f32) -> Outcome {
        if !self.contains(x, y) {
            return Outcome::Closed;
        }
        self.opening_press = None;
        self.pressed = true;
        Outcome::Unchanged
    }

    /// A mouse button came up at `(x, y)`: on an entry pressed there (or
    /// after dragging from the press that opened the menu), choose it.
    pub fn release(&mut self, x: f32, y: f32) -> Outcome {
        let pressed = std::mem::take(&mut self.pressed);
        let dragged = self.opening_press.take().is_none();
        if !pressed && !dragged {
            // The release of the click that opened the menu, where it
            // was opened.
            return Outcome::Unchanged;
        }
        let geometry = self.geometry;
        let Some((depth, i)) = self
            .levels
            .iter()
            .enumerate()
            .rev()
            .find_map(|(d, l)| l.item_at(&geometry, x, y).map(|i| (d, i)))
        else {
            return Outcome::Unchanged;
        };
        match self.items(&self.levels[depth]).get(i) {
            Some(Item::Entry(entry)) if entry.enabled => Outcome::Chosen(entry.command.clone()),
            Some(Item::Submenu(_)) if pressed => {
                if self.open_submenu(depth, i, false) {
                    Outcome::Changed
                } else {
                    Outcome::Unchanged
                }
            }
            _ => Outcome::Unchanged,
        }
    }

    /// The wheel turned `lines` (up is positive) over `(x, y)`: scroll
    /// the level there, if it is too long for the window.
    pub fn scroll(&mut self, x: f32, y: f32, lines: i32) -> Outcome {
        let Some(depth) = self.levels.iter().rposition(|l| inside(&l.rect, x, y)) else {
            return Outcome::Unchanged;
        };
        let level = &mut self.levels[depth];
        let last_first = level.len() - level.shown;
        let first = if lines > 0 {
            level.first.saturating_sub(lines.unsigned_abs() as usize)
        } else {
            (level.first + lines.unsigned_abs() as usize).min(last_first)
        };
        if first == level.first {
            return Outcome::Unchanged;
        }
        level.first = first;
        self.levels.truncate(depth + 1);
        Outcome::Changed
    }
}

/// Whether `(x, y)` is in `rect`.
fn inside(rect: &Rect, x: f32, y: f32) -> bool {
    (rect.x..rect.right()).contains(&x) && (rect.y..rect.bottom()).contains(&y)
}

/// Width of `text` in cells.
fn cells(text: &str) -> usize {
    text.graphemes(true).map(|g| g.width().clamp(1, 2)).sum()
}

/// The width of the chips showing `keys`, pixels (0 for none).
pub fn chips_width(keys: &[String], g: &Geometry) -> f32 {
    let (pad, gap) = (g.px(CHIP_PAD_PT), g.px(CHIP_GAP_PT));
    keys.iter()
        .map(|k| cells(k) as f32 * g.cell.0 + 2.0 * pad + gap)
        .sum()
}

/// Width and row heights of a box for `menu`.
fn measure(menu: &Menu, g: &Geometry) -> (f32, Vec<f32>) {
    let (cw, ch) = g.cell;
    let row = (ch + 2.0 * g.px(ROW_PAD_PT)).round();
    let mut widest: f32 = 0.0;
    let heights = menu
        .items
        .iter()
        .map(|item| {
            let chips = match item {
                Item::Entry(e) if !e.keys.is_empty() => {
                    g.px(TITLE_GAP_PT) + chips_width(&e.keys, g)
                }
                _ => 0.0,
            };
            let title = item.title().map_or(0, cells) as f32 * cw;
            widest = widest.max(title + chips);
            match item {
                Item::Separator => g.px(SEPARATOR_PT),
                _ => row,
            }
        })
        .collect();
    let marks = 2.0 * MARK_COLS as f32 * cw;
    let width = (widest + marks + 2.0 * g.px(PAD_PT))
        .clamp(g.px(MIN_WIDTH_PT), g.px(MAX_WIDTH_PT))
        .min(g.size.0 - 2.0 * g.px(MARGIN_PT))
        .floor();
    (width, heights)
}

/// How many items from `first` fit in `room` pixels of rows.
fn fitting(heights: &[f32], first: usize, room: f32) -> usize {
    let mut used = 0.0;
    heights[first..]
        .iter()
        .take_while(|&&h| {
            used += h;
            used <= room
        })
        .count()
}

/// A level for `menu` of `width` with `heights`, the box at most as tall
/// as the window allows: its height and how many rows it shows.
fn fit(heights: &[f32], g: &Geometry) -> Option<(f32, usize)> {
    let pad = 2.0 * g.px(LIST_PAD_PT);
    let room = g.size.1 - 2.0 * g.px(MARGIN_PT) - pad;
    let shown = fitting(heights, 0, room);
    if shown < heights.len().min(MIN_ROWS) {
        return None;
    }
    let height: f32 = heights[..shown].iter().sum::<f32>() + pad;
    Some((height, shown))
}

/// The root level of `menu` at `anchor`.
fn place(menu: &Menu, path: Vec<usize>, g: &Geometry, anchor: Anchor) -> Option<Level> {
    let (width, heights) = measure(menu, g);
    let (height, shown) = fit(&heights, g)?;
    let margin = g.px(MARGIN_PT);
    let (win_w, win_h) = g.size;
    let (x, y) = match anchor {
        Anchor::Point(x, y) => {
            let x = if x + width > win_w - margin {
                x - width
            } else {
                x
            };
            let y = if y + height > win_h - margin {
                y - height
            } else {
                y
            };
            (x, y)
        }
        Anchor::Below(button) => {
            let x = if button.x + width > win_w - margin {
                button.right() - width
            } else {
                button.x
            };
            (x, button.bottom())
        }
    };
    let x = x
        .clamp(margin, (win_w - margin - width).max(margin))
        .round();
    let y = y
        .clamp(margin, (win_h - margin - height).max(margin))
        .round();
    Some(Level {
        path,
        rect: Rect::new(x, y, width, height),
        heights,
        first: 0,
        shown,
        highlighted: None,
    })
}

/// A submenu's level beside `row` of the box `parent`: to its right, or
/// its left when that does not fit, its first row level with `row`.
fn place_beside(
    menu: &Menu,
    path: Vec<usize>,
    g: &Geometry,
    parent: Rect,
    row: Rect,
) -> Option<Level> {
    let (width, heights) = measure(menu, g);
    let (height, shown) = fit(&heights, g)?;
    let margin = g.px(MARGIN_PT);
    let overlap = g.px(2.0);
    let (win_w, win_h) = g.size;
    let right = parent.right() - overlap;
    let room_right = win_w - margin - right;
    let room_left = parent.x + overlap - margin;
    let min_width = g.px(MIN_WIDTH_PT);
    let (x, width) = if width <= room_right {
        (right, width)
    } else if width <= room_left {
        (parent.x + overlap - width, width)
    } else if room_right.max(room_left) >= min_width {
        // Neither side has room for the whole box: a narrower one on the
        // side with more room, its long titles cut, keeps the parent
        // visible.
        if room_right >= room_left {
            (right, room_right.floor())
        } else {
            (margin, room_left.floor())
        }
    } else {
        // No room at all: over the parent, at the window's edge.
        (win_w - margin - width, width)
    };
    let y = row.y - g.px(LIST_PAD_PT);
    let x = x
        .clamp(margin, (win_w - margin - width).max(margin))
        .round();
    let y = y
        .clamp(margin, (win_h - margin - height).max(margin))
        .round();
    Some(Level {
        path,
        rect: Rect::new(x, y, width, height),
        heights,
        first: 0,
        shown,
        highlighted: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Entry, Submenu};
    use super::*;
    use meltty_config::Action;

    fn g() -> Geometry {
        Geometry {
            size: (1000.0, 800.0),
            cell: (8.0, 16.0),
            scale: 1.0,
        }
    }

    fn entry(title: &str) -> Item {
        Item::Entry(Entry::new(title, MenuCommand::Action(Action::Copy)))
    }

    fn choose(title: &str) -> Item {
        Item::Entry(Entry::new(title, MenuCommand::Action(Action::Paste)))
    }

    fn sub(title: &str, items: Vec<Item>) -> Item {
        Item::Submenu(Submenu {
            title: title.into(),
            menu: Menu { items },
            role: None,
        })
    }

    /// Header, Copy, (disabled) Cut, ---, More ▸ (Alpha, Beta), Paste.
    fn sample() -> Menu {
        Menu {
            items: vec![
                Item::Header("A header".into()),
                entry("Copy"),
                Item::Entry(Entry::new("Cut", MenuCommand::Action(Action::Copy)).enabled(false)),
                Item::Separator,
                sub("More", vec![entry("Alpha"), entry("Beta")]),
                choose("Paste"),
            ],
        }
    }

    fn highlighted(m: &DrawnMenu) -> Vec<Option<usize>> {
        m.levels().iter().map(|l| l.highlighted).collect()
    }

    fn centre(m: &DrawnMenu, depth: usize, i: usize) -> (f32, f32) {
        let r = m.levels()[depth].row(m.geometry(), i).unwrap();
        (r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    #[test]
    fn opens_at_the_point_or_flips_to_stay_inside() {
        let m = DrawnMenu::open(sample(), Anchor::Point(100.0, 50.0), g()).unwrap();
        let r = m.levels()[0].rect;
        assert_eq!((r.x, r.y), (100.0, 50.0));
        assert!(r.width >= 200.0);
        // Rows: four of 22 px, a 9 px separator, 5 px above and below.
        assert_eq!(r.height, 5.0 * 22.0 + 9.0 + 10.0);
        let m = DrawnMenu::open(sample(), Anchor::Point(990.0, 790.0), g()).unwrap();
        let r = m.levels()[0].rect;
        assert_eq!(
            (r.right(), r.bottom()),
            (990.0, 790.0),
            "up and to the left"
        );
        assert!(DrawnMenu::open(Menu::new(), Anchor::Point(0.0, 0.0), g()).is_none());
        let tiny = Geometry {
            size: (300.0, 40.0),
            ..g()
        };
        assert!(DrawnMenu::open(sample(), Anchor::Point(0.0, 0.0), tiny).is_none());
    }

    #[test]
    fn below_a_button_at_the_right_edge_lines_up_with_its_right() {
        let button = Rect::new(960.0, 0.0, 30.0, 28.0);
        let m = DrawnMenu::open(sample(), Anchor::Below(button), g()).unwrap();
        let r = m.levels()[0].rect;
        assert_eq!((r.right(), r.y), (990.0, 28.0));
    }

    #[test]
    fn arrows_skip_what_cannot_be_chosen_and_wrap() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(0.0, 0.0), g()).unwrap();
        assert_eq!(m.key(MenuKey::Down), Outcome::Changed);
        assert_eq!(highlighted(&m), [Some(1)], "Copy, not the header");
        m.key(MenuKey::Down);
        assert_eq!(highlighted(&m), [Some(4)], "over Cut and the separator");
        m.key(MenuKey::Down);
        m.key(MenuKey::Down);
        assert_eq!(highlighted(&m), [Some(1)], "round to the top");
        m.key(MenuKey::Up);
        assert_eq!(highlighted(&m), [Some(5)]);
        m.key(MenuKey::Home);
        assert_eq!(highlighted(&m), [Some(1)]);
        m.key(MenuKey::End);
        assert_eq!(highlighted(&m), [Some(5)]);
        assert_eq!(
            m.key(MenuKey::Enter),
            Outcome::Chosen(MenuCommand::Action(Action::Paste))
        );
    }

    #[test]
    fn right_opens_a_submenu_and_left_closes_it() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(0.0, 0.0), g()).unwrap();
        m.key(MenuKey::Down);
        assert_eq!(m.key(MenuKey::Right), Outcome::Unchanged, "Copy has none");
        m.key(MenuKey::Down);
        assert_eq!(m.key(MenuKey::Right), Outcome::Changed);
        assert_eq!(highlighted(&m), [Some(4), Some(0)]);
        let (parent, child) = (m.levels()[0].rect, m.levels()[1].rect);
        assert_eq!(child.x, parent.right() - 2.0, "beside it");
        let row = m.levels()[0].row(m.geometry(), 4).unwrap();
        assert_eq!(child.y, row.y - 5.0, "first row level with its row");
        m.key(MenuKey::Down);
        assert_eq!(highlighted(&m), [Some(4), Some(1)]);
        assert_eq!(m.key(MenuKey::Left), Outcome::Changed);
        assert_eq!(highlighted(&m), [Some(4)]);
        assert_eq!(m.key(MenuKey::Left), Outcome::Unchanged);
        // Enter opens a submenu too; Escape closes one level at a time.
        m.key(MenuKey::Enter);
        assert_eq!(m.levels().len(), 2);
        assert_eq!(m.key(MenuKey::Escape), Outcome::Changed);
        assert_eq!(m.key(MenuKey::Escape), Outcome::Closed);
    }

    #[test]
    fn submenus_flip_left_at_the_right_edge() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(700.0, 0.0), g()).unwrap();
        m.key(MenuKey::Down);
        m.key(MenuKey::Down);
        m.key(MenuKey::Right);
        let (parent, child) = (m.levels()[0].rect, m.levels()[1].rect);
        assert!(
            child.right() <= parent.x + 2.0,
            "{child:?} left of {parent:?}"
        );
    }

    #[test]
    fn a_wide_submenu_gets_narrower_instead_of_covering_its_parent() {
        let long = "x".repeat(150);
        let menu = Menu {
            items: vec![
                sub("Paste from History", vec![entry(&long)]),
                entry("Quick"),
            ],
        };
        let mut m = DrawnMenu::open(menu, Anchor::Point(330.0, 0.0), g()).unwrap();
        m.key(MenuKey::Down);
        m.key(MenuKey::Right);
        let (parent, child) = (m.levels()[0].rect, m.levels()[1].rect);
        assert!(
            child.x >= parent.right() - 2.0 || child.right() <= parent.x + 2.0,
            "{child:?} beside {parent:?}"
        );
        assert!(child.right() <= 1000.0 && child.x >= 0.0);
    }

    #[test]
    fn a_letter_goes_to_the_next_row_starting_with_it() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(0.0, 0.0), g()).unwrap();
        m.key(MenuKey::Char('p'));
        assert_eq!(highlighted(&m), [Some(5)]);
        m.key(MenuKey::Char('C'));
        assert_eq!(highlighted(&m), [Some(1)], "Copy; Cut is disabled");
        assert_eq!(m.key(MenuKey::Char('C')), Outcome::Unchanged);
        assert_eq!(m.key(MenuKey::Char('z')), Outcome::Unchanged);
    }

    #[test]
    fn hovering_highlights_and_opens_submenus() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(0.0, 0.0), g()).unwrap();
        let (x, y) = centre(&m, 0, 1);
        assert_eq!(m.pointer_moved(x, y), Outcome::Changed);
        assert_eq!(highlighted(&m), [Some(1)]);
        let (x, y) = centre(&m, 0, 2);
        m.pointer_moved(x, y);
        assert_eq!(highlighted(&m), [None], "Cut cannot be chosen");
        let (x, y) = centre(&m, 0, 4);
        m.pointer_moved(x, y);
        assert_eq!(highlighted(&m), [Some(4), None], "More opened");
        let (x, y) = centre(&m, 1, 1);
        m.pointer_moved(x, y);
        assert_eq!(highlighted(&m), [Some(4), Some(1)]);
        // Off the boxes: the submenu stays, its highlight goes.
        m.pointer_moved(900.0, 700.0);
        assert_eq!(highlighted(&m), [Some(4), None]);
        // Another row of the root closes the submenu.
        let (x, y) = centre(&m, 0, 5);
        m.pointer_moved(x, y);
        assert_eq!(highlighted(&m), [Some(5)]);
    }

    #[test]
    fn clicks_choose_and_a_press_outside_closes() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(10.0, 10.0), g()).unwrap();
        // The release of the right click that opened it chooses nothing.
        assert_eq!(m.release(10.0, 10.0), Outcome::Unchanged);
        let (x, y) = centre(&m, 0, 0);
        m.press(x, y);
        assert_eq!(m.release(x, y), Outcome::Unchanged, "the header");
        let (x, y) = centre(&m, 0, 5);
        m.press(x, y);
        assert_eq!(
            m.release(x, y),
            Outcome::Chosen(MenuCommand::Action(Action::Paste))
        );
        let mut m = DrawnMenu::open(sample(), Anchor::Point(10.0, 10.0), g()).unwrap();
        assert_eq!(m.press(900.0, 700.0), Outcome::Closed);
    }

    #[test]
    fn dragging_from_the_opening_press_and_releasing_chooses() {
        let mut m = DrawnMenu::open(sample(), Anchor::Point(10.0, 10.0), g()).unwrap();
        let (x, y) = centre(&m, 0, 1);
        m.pointer_moved(x, y);
        assert_eq!(
            m.release(x, y),
            Outcome::Chosen(MenuCommand::Action(Action::Copy))
        );
    }

    #[test]
    fn long_menus_scroll_in_a_short_window() {
        let items = (0..40).map(|i| entry(&format!("Item {i}"))).collect();
        let short = Geometry {
            size: (800.0, 300.0),
            ..g()
        };
        let mut m = DrawnMenu::open(Menu { items }, Anchor::Point(0.0, 0.0), short).unwrap();
        let level = &m.levels()[0];
        assert!(level.rect.bottom() <= 296.0);
        let shown = level.shown;
        assert!((10..40).contains(&shown), "{shown}");
        m.key(MenuKey::End);
        let level = &m.levels()[0];
        assert_eq!(level.first + level.shown, 40, "scrolled to the end");
        assert_eq!(m.scroll(10.0, 10.0, 3), Outcome::Changed);
        assert_eq!(m.levels()[0].first, 40 - shown - 3);
        m.scroll(10.0, 10.0, 100);
        assert_eq!(m.levels()[0].first, 0);
        assert_eq!(m.scroll(10.0, 10.0, 1), Outcome::Unchanged);
        assert_eq!(m.scroll(700.0, 10.0, -1), Outcome::Unchanged, "not over it");
    }

    #[test]
    fn wide_titles_and_chips_widen_the_box_up_to_a_limit() {
        let mut e = Entry::new("Split Pane Right", MenuCommand::Action(Action::SplitRight));
        e.keys = vec!["Ctrl".into(), "Shift".into(), "E".into()];
        let narrow = DrawnMenu::open(
            Menu {
                items: vec![entry("A")],
            },
            Anchor::Point(0.0, 0.0),
            g(),
        )
        .unwrap();
        let wide = DrawnMenu::open(
            Menu {
                items: vec![Item::Entry(e)],
            },
            Anchor::Point(0.0, 0.0),
            g(),
        )
        .unwrap();
        assert_eq!(narrow.levels()[0].rect.width, 200.0);
        assert!(wide.levels()[0].rect.width > 300.0);
        let long = DrawnMenu::open(
            Menu {
                items: vec![entry(&"x".repeat(59))],
            },
            Anchor::Point(0.0, 0.0),
            Geometry {
                scale: 1.0,
                cell: (20.0, 16.0),
                ..g()
            },
        )
        .unwrap();
        assert_eq!(long.levels()[0].rect.width, 480.0);
    }
}
