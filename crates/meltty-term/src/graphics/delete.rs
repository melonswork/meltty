//! Deleting images and placements (`a=d`), and clearing them with the
//! screen.
//!
//! Lowercase delete specifiers remove placements only; uppercase ones also
//! free the images left without placements. Anonymous images (no id) are
//! freed either way, as nothing can refer to them again. Virtual
//! placements are only affected by the id, number and range specifiers.

use super::command::Command;
use super::kitty::Context;
use super::placement::{CellSize, Placement};
use super::store::Image;
use super::{Graphics, Screen};

impl Graphics {
    /// `a=d`.
    pub(crate) fn delete(&mut self, cmd: &Command, ctx: &Context) {
        // A delete aborts a chunked transmission in progress.
        self.loading = None;
        let screen = ctx.screen;
        let what = if cmd.delete == 0 { b'a' } else { cmd.delete };
        let free = what.is_ascii_uppercase();
        if cmd.placement == 0 {
            // Images without placements, by id, number or range.
            let set = self.set_mut(screen);
            let unplaced = match what {
                b'I' => set.by_id(cmd.id),
                b'N' => set.by_number(cmd.number),
                b'R' => {
                    set.images
                        .retain(|img| !(in_range(img, cmd) && img.placements.is_empty()));
                    None
                }
                _ => None,
            };
            if let Some(i) = unplaced
                && set.images[i].placements.is_empty()
            {
                set.images.remove(i);
                return;
            }
        }
        let cell = ctx.cell;
        let top = ctx.screen_top;
        // Screen-relative top row and size of a placement.
        let rows_of = move |p: &Placement| -> (i64, i64, i64, i64) {
            let (cols, rows) = p.size_in_cells(cell);
            (p.line - top, i64::from(rows), p.col, i64::from(cols))
        };
        let real = |p: &Placement| !p.is_virtual;
        let in_col = move |p: &Placement, x: i64| {
            let (_, _, col, cols) = rows_of(p);
            col <= x && x < col + cols
        };
        let in_row = move |p: &Placement, y: i64| {
            let (row, rows, _, _) = rows_of(p);
            row <= y && y < row + rows
        };
        let x = i64::from(cmd.x) - 1;
        let y = i64::from(cmd.y) - 1;
        let pid = cmd.placement;
        let id_matches = |img: &Image, p: &Placement| {
            cmd.id != 0 && img.id == cmd.id && (pid == 0 || p.id == pid)
        };
        match what.to_ascii_lowercase() {
            b'a' => self.filter(screen, free, |_, p| {
                let (row, rows, _, _) = rows_of(p);
                real(p) && row + rows > 0
            }),
            b'i' => self.filter(screen, free, id_matches),
            b'r' => self.filter(screen, free, |img, _| in_range(img, cmd)),
            b'p' => self.filter(screen, free, |_, p| real(p) && in_col(p, x) && in_row(p, y)),
            b'q' => self.filter(screen, free, |_, p| {
                real(p) && p.z == cmd.z && in_col(p, x) && in_row(p, y)
            }),
            b'x' => self.filter(screen, free, |_, p| real(p) && in_col(p, x)),
            b'y' => self.filter(screen, free, |_, p| real(p) && in_row(p, y)),
            b'z' => self.filter(screen, free, |_, p| real(p) && p.z == cmd.z),
            b'c' => {
                let (cx, cy) = (ctx.cursor_x as i64, ctx.cursor_y as i64);
                self.filter(screen, free, |_, p| {
                    real(p) && in_col(p, cx) && in_row(p, cy)
                });
            }
            b'n' => {
                let set = self.set_mut(screen);
                if let Some(i) = set.by_number(cmd.number) {
                    let img = &mut set.images[i];
                    img.placements.retain(|p| pid != 0 && p.id != pid);
                    if img.placements.is_empty() && (free || img.id == 0) {
                        set.images.remove(i);
                    }
                }
                self.remove_orphans(screen);
            }
            b'f' => self.delete_frames(cmd, screen),
            _ => {}
        }
    }

    /// Remove the placements `matches` selects. Images that lost a
    /// placement and have none left are freed if `free` or anonymous.
    pub(crate) fn filter(
        &mut self,
        screen: Screen,
        free: bool,
        matches: impl Fn(&Image, &Placement) -> bool,
    ) {
        let set = self.set_mut(screen);
        set.images.retain_mut(|img| {
            let before = img.placements.len();
            let snapshot = std::mem::take(&mut img.placements);
            let kept: Vec<Placement> = snapshot.into_iter().filter(|p| !matches(img, p)).collect();
            img.placements = kept;
            let matched = img.placements.len() != before;
            !(matched && img.placements.is_empty() && (free || img.id == 0))
        });
        self.remove_orphans(screen);
    }

    /// Clear placements with the screen (kitty's `grman_clear`): all real
    /// placements (`all`, ED 3 and entering the alternate screen), or
    /// those not entirely in the scrollback (ED 2). Every image left
    /// without placements is freed.
    pub(crate) fn clear(&mut self, screen: Screen, all: bool, screen_top: i64, cell: CellSize) {
        let set = self.set_mut(screen);
        if set.images.is_empty() {
            return;
        }
        for img in &mut set.images {
            img.placements.retain(|p| {
                p.is_virtual || (!all && p.line + p.height_in_rows(cell) <= screen_top)
            });
        }
        set.images.retain(|img| !img.placements.is_empty());
        self.remove_orphans(screen);
    }

    /// Delete animation frames (`d=f`, `d=F`). Without extra frames,
    /// `d=F` deletes the image.
    fn delete_frames(&mut self, cmd: &Command, screen: Screen) {
        if cmd.id == 0 && cmd.number == 0 {
            log::debug!("graphics: delete frames without image id or number");
            return;
        }
        let set = self.set_mut(screen);
        let Some(i) = set.find(cmd.id, cmd.number) else {
            return;
        };
        if cmd.delete == b'F' {
            set.images.remove(i);
            self.remove_orphans(screen);
        }
    }
}

/// Whether the image's id is in the range `x..=y` of a range delete.
fn in_range(img: &Image, cmd: &Command) -> bool {
    img.id != 0 && cmd.x <= img.id && img.id <= cmd.y
}
