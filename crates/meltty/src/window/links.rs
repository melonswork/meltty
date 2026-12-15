//! Links under the pointer: with `mouse.url_modifier` held, the OSC 8
//! hyperlink, URL or existing file under the pointer is underlined, the
//! pointer becomes a hand, and a click (press and release on the same
//! cell) opens it. What may open is decided in [`crate::links`].

use std::path::PathBuf;

use meltty_term::{Link, Point};

use super::TermWindow;
use crate::app::Shared;
use crate::input::mouse::{CellPos, Hit, reports};
use crate::input::smart;
use crate::links::{self, Target};
use crate::paint::highlight::LinkMarks;
use crate::pane::{PaneId, is_local_host};

/// The link under the pointer, and where it was looked for.
#[derive(Debug, Clone)]
pub(super) struct Hover {
    pane: PaneId,
    point: Point,
    link: Option<(LinkMarks, Target)>,
}

impl TermWindow {
    /// Look for a link under the pointer at `hit` (when the link modifier
    /// is held) and underline it. Returns whether there is one.
    pub(super) fn update_hover(&mut self, hit: Hit, shared: &Shared) -> bool {
        let url_modifier = shared.settings.config.mouse.url_modifier;
        let wanted = match hit {
            Hit::Pane(pane, pos) if links::modifier_held(self.mouse_mods(), url_modifier) => {
                self.panes.get(&pane).and_then(|p| {
                    let shift = self.mouse_mods().contains(meltty_input::Modifiers::SHIFT);
                    let reporting = reports(&p.mouse_modes, shift);
                    links::over_reporting(reporting, url_modifier).then(|| {
                        let point = p
                            .term()
                            .lock()
                            .viewport_point(pos.col as usize, pos.row as usize);
                        (pane, point)
                    })
                })
            }
            _ => None,
        };
        let Some((pane, point)) = wanted else {
            self.clear_hover();
            return false;
        };
        if let Some(hover) = &self.pointer.hover
            && hover.pane == pane
            && hover.point == point
        {
            return hover.link.is_some();
        }
        self.clear_hover();
        let link = self.find_link(pane, point);
        if let (Some((marks, _)), Some(p)) = (&link, self.panes.get_mut(&pane)) {
            p.render.highlights.link = Some(*marks);
            self.window.request_redraw();
        }
        let found = link.is_some();
        self.pointer.hover = Some(Hover { pane, point, link });
        found
    }

    /// Stop underlining the hovered link.
    pub(super) fn clear_hover(&mut self) {
        let Some(hover) = self.pointer.hover.take() else {
            return;
        };
        if hover.link.is_some()
            && let Some(p) = self.panes.get_mut(&hover.pane)
        {
            p.render.highlights.link = None;
            self.window.request_redraw();
        }
    }

    /// Whether a link is underlined at `pos` of `pane`.
    pub(super) fn link_hovered(&self, pane: PaneId, pos: CellPos) -> bool {
        let Some(hover) = &self.pointer.hover else {
            return false;
        };
        let at = self.panes.get(&pane).map(|p| {
            p.term()
                .lock()
                .viewport_point(pos.col as usize, pos.row as usize)
        });
        hover.pane == pane && hover.link.is_some() && at == Some(hover.point)
    }

    /// Open the underlined link (a click on it ended).
    pub(super) fn open_hovered_link(&self) {
        let Some((_, target)) = self.pointer.hover.as_ref().and_then(|h| h.link.as_ref()) else {
            return;
        };
        log::debug!("opening {target:?}");
        if let Err(err) = links::open(target) {
            log::warn!("cannot open {target:?}: {err}");
        }
    }

    /// The link at `point` of `pane` and what it opens: an OSC 8
    /// hyperlink, a URL in the text, or a file name of a file that
    /// exists (relative to the pane's working directory).
    fn find_link(&self, pane: PaneId, point: Point) -> Option<(LinkMarks, Target)> {
        let p = self.panes.get(&pane)?;
        let term = p.term().lock();
        if let Some(link) = term.link_at(point) {
            drop(term);
            let marks = match &link {
                Link::Hyperlink { id, .. } => LinkMarks::Hyperlink(*id),
                Link::Url(url) => LinkMarks::Range(url.start, url.end),
            };
            let local = |host: &str| {
                let name = meltty_pty::host_name();
                is_local_host(Some(host), name.as_deref())
            };
            return links::uri_target(link.uri(), local).map(|target| (marks, target));
        }
        let (start, end, text) = smart::path_at(&term, point)?;
        drop(term);
        let cwd = p.current_dir();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let target = links::path_target(&text, cwd.as_deref(), home.as_deref())?;
        Some((LinkMarks::Range(start, end), target))
    }
}
