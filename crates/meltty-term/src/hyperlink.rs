//! OSC 8 hyperlinks (<https://gist.github.com/egmontkob/eb114294efbcd5adb1944c9f3cb5feda>).
//!
//! Cells refer to links by a small [`HyperlinkId`] stored in their
//! [`CellExtra`](crate::CellExtra); the URIs live once in a
//! `HyperlinkTable`. Links with the same application-given `id=` and
//! URI share one entry, so a link printed in pieces (wrapped by an
//! editor, split by a status line) highlights as one. Links without an
//! `id=` get an entry per OSC 8.
//!
//! Entries are not reference counted per cell (cells are copied too
//! often for that). Instead the terminal periodically collects garbage:
//! it marks the ids still used by any cell or pen and frees the rest. An
//! id is only reused after it is freed, so an id in a cell always refers
//! to the link it was printed with.
//!
//! The table holds at most 65 536 links and 16 MiB of URIs and ids; when
//! it is full even after a collection, new links print as plain text.

use std::collections::HashMap;
use std::sync::Arc;

use crate::cell::HyperlinkId;

/// An OSC 8 hyperlink.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hyperlink {
    /// The target URI, as the application sent it.
    pub uri: String,
    /// The application's `id=` parameter, which joins separately printed
    /// pieces into one link.
    pub id: Option<String>,
}

/// Most links kept at once. Links printed while the table is full (and
/// garbage collection frees nothing) are shown as plain text.
pub(crate) const MAX_HYPERLINKS: usize = 1 << 16;
/// Most bytes of URIs and ids kept at once; like [`MAX_HYPERLINKS`], a
/// link that does not fit is shown as plain text.
pub(crate) const MAX_HYPERLINK_BYTES: usize = 16 << 20;
/// Smallest number of insertions between two garbage collections.
pub(crate) const MIN_GC_INTERVAL: usize = 1024;

/// The interned hyperlinks of a terminal.
#[derive(Debug, Default, Clone)]
pub(crate) struct HyperlinkTable {
    /// Entries by id; `None` slots are free.
    slots: Vec<Option<Arc<Hyperlink>>>,
    /// Free slot indices.
    free: Vec<u32>,
    /// Entries with an `id=`, for sharing.
    by_key: HashMap<Arc<Hyperlink>, u32>,
    /// Insertions attempted since the last collection.
    inserts_since_gc: usize,
    /// Live entries right after the last collection.
    live_after_gc: usize,
    /// Bytes of URIs and ids of the live entries.
    bytes: usize,
}

/// The bytes `link` counts against [`MAX_HYPERLINK_BYTES`].
fn size_of(link: &Hyperlink) -> usize {
    link.uri.len() + link.id.as_ref().map_or(0, String::len)
}

impl HyperlinkTable {
    /// The link with `id`, if it is live.
    pub fn get(&self, id: HyperlinkId) -> Option<&Hyperlink> {
        self.slots.get(usize::try_from(id.0).ok()?)?.as_deref()
    }

    /// Number of live entries.
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// Number of slots (one past the largest id ever handed out).
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Bytes of URIs and ids of the live entries.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Insertions attempted since the last collection.
    pub fn inserts_since_gc(&self) -> usize {
        self.inserts_since_gc
    }

    /// `true` when enough insertions happened since the last collection
    /// to pay for scanning the grid again: the cost of a collection is
    /// spread over at least as many insertions as there were live links
    /// after the previous one, so the table at most doubles in between.
    pub fn wants_gc(&self) -> bool {
        self.inserts_since_gc >= self.live_after_gc.max(MIN_GC_INTERVAL)
    }

    /// Intern `link`. `None` if the table is full (by count or bytes).
    pub fn insert(&mut self, link: Hyperlink) -> Option<HyperlinkId> {
        self.inserts_since_gc += 1;
        if link.id.is_some()
            && let Some(&id) = self.by_key.get(&link)
        {
            return Some(HyperlinkId(id));
        }
        let size = size_of(&link);
        if self.bytes + size > MAX_HYPERLINK_BYTES {
            return None;
        }
        let id = match self.free.pop() {
            Some(id) => id,
            None if self.slots.len() < MAX_HYPERLINKS => {
                self.slots.push(None);
                // The slot count is capped far below u32::MAX.
                (self.slots.len() - 1) as u32
            }
            None => return None,
        };
        let link = Arc::new(link);
        if link.id.is_some() {
            self.by_key.insert(link.clone(), id);
        }
        self.slots[id as usize] = Some(link);
        self.bytes += size;
        Some(HyperlinkId(id))
    }

    /// Free every entry whose slot is not marked in `used` (indexed by
    /// id; missing indices count as unused).
    pub fn retain(&mut self, used: &[bool]) {
        self.inserts_since_gc = 0;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Some(link) = slot
                && !used.get(i).copied().unwrap_or(false)
            {
                self.bytes -= size_of(link);
                *slot = None;
            }
        }
        // Shrink past trailing free slots, then rebuild the free list.
        while self.slots.last().is_some_and(Option::is_none) {
            self.slots.pop();
        }
        self.free.clear();
        self.free.extend(
            (0..self.slots.len())
                .rev()
                .filter(|&i| self.slots[i].is_none())
                .map(|i| i as u32),
        );
        let slots = &self.slots;
        self.by_key
            .retain(|_, id| slots.get(*id as usize).is_some_and(Option::is_some));
        self.live_after_gc = self.len();
    }

    /// Drop every entry.
    pub fn clear(&mut self) {
        *self = HyperlinkTable::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(uri: &str, id: Option<&str>) -> Hyperlink {
        Hyperlink {
            uri: uri.into(),
            id: id.map(Into::into),
        }
    }

    #[test]
    fn shares_entries_with_the_same_id_and_uri() {
        let mut t = HyperlinkTable::default();
        let a = t.insert(link("u", Some("1")));
        assert_eq!(t.insert(link("u", Some("1"))), a);
        assert_ne!(t.insert(link("u", Some("2"))), a);
        assert_ne!(t.insert(link("v", Some("1"))), a);
        let anon = t.insert(link("u", None));
        assert_ne!(t.insert(link("u", None)), anon, "no id: never shared");
        assert_eq!(t.len(), 5);
        assert_eq!(t.get(a.unwrap()), Some(&link("u", Some("1"))));
    }

    #[test]
    fn retain_frees_and_reuses_slots() {
        let mut t = HyperlinkTable::default();
        let ids: Vec<_> = (0..4)
            .map(|i| t.insert(link(&i.to_string(), Some("x"))).unwrap())
            .collect();
        t.retain(&[true, false, true]);
        assert_eq!(t.len(), 2);
        assert_eq!(t.capacity(), 3, "trailing free slot dropped");
        assert!(t.get(ids[1]).is_none());
        assert!(t.get(ids[3]).is_none());
        assert_eq!(t.get(ids[2]), Some(&link("2", Some("x"))));
        // Freed keys are forgotten and their slots reused.
        let again = t.insert(link("1", Some("x"))).unwrap();
        assert_eq!(again, ids[1]);
        assert_eq!(t.insert(link("0", Some("x"))), Some(ids[0]));
    }

    #[test]
    fn full_table_refuses() {
        let mut t = HyperlinkTable::default();
        for _ in 0..MAX_HYPERLINKS {
            assert!(t.insert(link("u", None)).is_some());
        }
        assert_eq!(t.insert(link("u", None)), None);
        t.retain(&[]);
        assert_eq!(t.len(), 0);
        assert!(t.insert(link("u", None)).is_some());
    }

    #[test]
    fn bytes_are_capped() {
        let mut t = HyperlinkTable::default();
        let uri = "u".repeat(MAX_HYPERLINK_BYTES / 4);
        for _ in 0..4 {
            assert!(t.insert(link(&uri, None)).is_some());
        }
        assert_eq!(t.bytes(), MAX_HYPERLINK_BYTES);
        assert_eq!(t.insert(link("x", None)), None);
        t.retain(&[true, false]);
        assert_eq!(t.bytes(), MAX_HYPERLINK_BYTES / 4);
        assert!(t.insert(link("x", Some("id"))).is_some());
        assert_eq!(t.bytes(), MAX_HYPERLINK_BYTES / 4 + 3);
        t.clear();
        assert_eq!(t.bytes(), 0);
    }

    #[test]
    fn gc_interval_grows_with_the_table() {
        let mut t = HyperlinkTable::default();
        for _ in 0..MIN_GC_INTERVAL - 1 {
            t.insert(link("u", None));
        }
        assert!(!t.wants_gc());
        t.insert(link("u", None));
        assert!(t.wants_gc());
        t.retain(&vec![true; MIN_GC_INTERVAL]);
        assert!(!t.wants_gc());
        for _ in 0..MIN_GC_INTERVAL - 1 {
            t.insert(link("u", None));
        }
        assert!(!t.wants_gc());
        t.insert(link("u", None));
        assert!(t.wants_gc(), "as many insertions as links were kept");
        t.retain(&vec![true; 4096]);
        assert_eq!(t.len(), 2048);
        for _ in 0..2047 {
            t.insert(link("u", None));
        }
        assert!(!t.wants_gc(), "2048 kept: wait for 2048 insertions");
        t.insert(link("u", None));
        assert!(t.wants_gc());
    }
}
