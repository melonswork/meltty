//! Displaying images (`a=p`, and `a=T` after transmitting), including
//! relative placements.

use std::collections::HashSet;

use super::command::Command;
use super::kitty::Context;
use super::placement::{Parent, Placement, SrcRect};
use super::store::{ImageSet, MAX_PLACEMENTS, next_key};
use super::{Graphics, GraphicsError, Screen};

/// Longest chain of relative placements (kitty's limit; the protocol asks
/// for at least 8).
pub(crate) const PARENT_DEPTH_LIMIT: usize = 8;

/// A failed put: the image id to answer with, and the error.
pub(crate) type PutError = (u32, GraphicsError);

impl Graphics {
    /// `a=p`: place the image `cmd` addresses by id or number. Returns the
    /// image's id.
    pub(crate) fn put(
        &mut self,
        cmd: &Command,
        screen: Screen,
        ctx: &mut Context,
    ) -> Result<u32, PutError> {
        if cmd.unicode != 0 && cmd.parent != 0 {
            return Err(virtual_with_parent(cmd));
        }
        let set = self.set(screen);
        let Some(i) = set.find(cmd.id, cmd.number) else {
            let msg = format!(
                "Put command refers to non-existent image with id: {} and number: {}",
                cmd.id, cmd.number
            );
            return Err((cmd.id, GraphicsError::new("ENOENT", msg)));
        };
        let key = set.images[i].key;
        self.put_image(cmd, screen, key, ctx)
    }

    /// Place the image `key` with the keys of `cmd` at the cursor.
    pub(crate) fn put_image(
        &mut self,
        cmd: &Command,
        screen: Screen,
        key: u64,
        ctx: &mut Context,
    ) -> Result<u32, PutError> {
        if cmd.unicode != 0 && cmd.parent != 0 {
            return Err(virtual_with_parent(cmd));
        }
        let fail = |code, msg: String| Err((cmd.id, GraphicsError::new(code, msg)));
        let parent = if cmd.parent != 0 {
            let set = self.set(screen);
            let Some(pi) = set.by_id(cmd.parent) else {
                let msg = format!(
                    "Put command refers to a parent image with id: {} that does not exist",
                    cmd.parent
                );
                return fail("ENOPARENT", msg);
            };
            let parent_image = &set.images[pi];
            let Some(first) = parent_image.placements.first() else {
                let msg = format!(
                    "Put command refers to a parent image with id: {} that has no placements",
                    cmd.parent
                );
                return fail("ENOPARENT", msg);
            };
            let placement = if cmd.parent_placement != 0 {
                match parent_image.placement_by_id(cmd.parent_placement) {
                    Some(j) => &parent_image.placements[j],
                    None => {
                        let msg = format!(
                            "Put command refers to a parent image placement with id: {} and \
                             placement id: {} that does not exist",
                            cmd.parent, cmd.parent_placement
                        );
                        return fail("ENOPARENT", msg);
                    }
                }
            } else {
                first
            };
            Some(Parent {
                image: parent_image.key,
                placement: placement.serial,
                dx: cmd.parent_dx,
                dy: cmd.parent_dy,
            })
        } else {
            None
        };

        let total: usize = self
            .set(screen)
            .images
            .iter()
            .map(|img| img.placements.len())
            .sum();
        let clock = self.tick();
        let set = self.set_mut(screen);
        let Some(i) = set.by_key(key) else {
            return fail("ENOENT", "Put command refers to a deleted image".into());
        };
        let img = &set.images[i];
        let existing = if img.id != 0 {
            img.placement_by_id(cmd.placement)
        } else {
            None
        };
        if let (Some(j), Some(parent)) = (existing, parent) {
            let serial = img.placements[j].serial;
            if parent.image == key && parent.placement == serial {
                return fail(
                    "EINVAL",
                    "Put command refers to itself as its own parent".into(),
                );
            }
            check_ancestry(set, key, serial, Some(parent)).map_err(|e| (cmd.id, e))?;
        }
        if existing.is_none() && total >= MAX_PLACEMENTS {
            return fail("ENOSPC", "Too many placements".into());
        }

        let img = &mut set.images[i];
        let x = cmd.x as f32;
        let y = cmd.y as f32;
        let (iw, ih) = (img.width as f32, img.height as f32);
        let w = if cmd.width != 0 { cmd.width as f32 } else { iw };
        let h = if cmd.height != 0 {
            cmd.height as f32
        } else {
            ih
        };
        let is_virtual = cmd.unicode != 0;
        let placement = Placement {
            id: if img.id != 0 { cmd.placement } else { 0 },
            serial: existing.map_or_else(next_key, |j| img.placements[j].serial),
            line: if is_virtual {
                0
            } else {
                ctx.screen_top + ctx.cursor_y as i64
            },
            col: if is_virtual { 0 } else { ctx.cursor_x as i64 },
            x_off: cmd.cell_x.min(ctx.cell.w - 1),
            y_off: cmd.cell_y.min(ctx.cell.h - 1),
            src: SrcRect {
                x,
                y,
                w: w.min(iw - x.min(iw)),
                h: h.min(ih - y.min(ih)),
            },
            cols: cmd.cols,
            rows: cmd.rows,
            z: cmd.z,
            is_virtual,
            parent,
            extent: None,
            holes: None,
        };
        let (cols, rows) = placement.size_in_cells(ctx.cell);
        let serial = placement.serial;
        match existing {
            Some(j) => img.placements[j] = placement,
            None => {
                debug_assert!(img.placements.last().is_none_or(|p| p.serial < serial));
                img.placements.push(placement);
            }
        }
        img.atime = clock;
        let id = img.id;
        if parent.is_some() {
            if let Err(e) = check_ancestry(set, key, serial, None) {
                let img = &mut set.images[i];
                img.placements.retain(|p| p.serial != serial);
                return Err((cmd.id, e));
            }
        } else if cmd.cursor_movement != 1 && !is_virtual {
            ctx.cursor_move = Some((cols, rows.saturating_sub(1)));
        }
        Ok(id)
    }

    /// Remove relative placements whose parent is gone (repeatedly, down
    /// the chains), and the images left without placements by that.
    pub(crate) fn remove_orphans(&mut self, screen: Screen) {
        let set = self.set_mut(screen);
        if !set
            .images
            .iter()
            .any(|img| img.placements.iter().any(|p| p.parent.is_some()))
        {
            return;
        }
        loop {
            let alive: HashSet<(u64, u64)> = set
                .images
                .iter()
                .flat_map(|img| img.placements.iter().map(move |p| (img.key, p.serial)))
                .collect();
            let mut removed = false;
            let mut emptied = Vec::new();
            for img in &mut set.images {
                let before = img.placements.len();
                img.placements.retain(|p| {
                    p.parent
                        .is_none_or(|parent| alive.contains(&(parent.image, parent.placement)))
                });
                if img.placements.len() != before {
                    removed = true;
                    if img.placements.is_empty() {
                        emptied.push(img.key);
                    }
                }
            }
            if !removed {
                break;
            }
            set.images.retain(|img| !emptied.contains(&img.key));
        }
    }

    /// Remove the relative placements whose parent is one of the
    /// placements `removed` (their serials), down the chains, and the
    /// images left without placements by that. Like
    /// [`remove_orphans`](Graphics::remove_orphans), for when the removed
    /// placements are known: it costs one pass over the placements per
    /// level of children removed, without building a set of them all.
    pub(crate) fn remove_children(&mut self, screen: Screen, mut removed: Vec<u64>) {
        if removed.is_empty() {
            return;
        }
        let set = self.set_mut(screen);
        // Keys of the images emptied.
        let mut emptied = Vec::new();
        let mut gone = Vec::new();
        while !removed.is_empty() {
            // Serials are unique across images: they alone name a parent.
            std::mem::swap(&mut gone, &mut removed);
            gone.sort_unstable();
            removed.clear();
            for img in &mut set.images {
                if img.placements.is_empty() {
                    continue;
                }
                img.placements.retain(|p| {
                    let orphan = p
                        .parent
                        .is_some_and(|parent| gone.binary_search(&parent.placement).is_ok());
                    if orphan {
                        removed.push(p.serial);
                    }
                    !orphan
                });
                if img.placements.is_empty() {
                    emptied.push(img.key);
                }
            }
        }
        if !emptied.is_empty() {
            emptied.sort_unstable();
            set.images
                .retain(|img| emptied.binary_search(&img.key).is_err());
        }
    }
}

impl ImageSet {
    /// The placement `serial` of image `key`.
    pub fn placement(&self, key: u64, serial: u64) -> Option<&Placement> {
        let (i, j) = self.locate(key, serial)?;
        Some(&self.images[i].placements[j])
    }
}

fn virtual_with_parent(cmd: &Command) -> PutError {
    (
        cmd.id,
        GraphicsError::new(
            "EINVAL",
            "Put command creating a virtual placement cannot refer to a parent",
        ),
    )
}

/// Check the chain of parents of placement `serial` of image `key` (with
/// `parent` instead of its own if given): no cycle, not too deep, every
/// ancestor exists. kitty's `has_good_ancestry`.
fn check_ancestry(
    set: &ImageSet,
    key: u64,
    serial: u64,
    parent: Option<Parent>,
) -> Result<(), GraphicsError> {
    let mut current = (key, serial);
    let mut next = match parent {
        Some(p) => Some(p),
        None => set.placement(key, serial).and_then(|p| p.parent),
    };
    let mut depth = 0;
    while let Some(p) = next {
        if depth > 0 && current == (key, serial) {
            return Err(GraphicsError::new(
                "ECYCLE",
                "This parent reference creates a cycle",
            ));
        }
        if depth >= PARENT_DEPTH_LIMIT {
            return Err(GraphicsError::new(
                "ETOODEEP",
                "Too many levels of parent references",
            ));
        }
        depth += 1;
        let Some(placement) = set.placement(p.image, p.placement) else {
            return Err(GraphicsError::new(
                "ENOENT",
                "One of the ancestors of this ref was not found",
            ));
        };
        current = (p.image, p.placement);
        next = if current == (key, serial) {
            // Back at the start: its parent is the one being checked.
            parent.or(placement.parent)
        } else {
            placement.parent
        };
    }
    Ok(())
}
