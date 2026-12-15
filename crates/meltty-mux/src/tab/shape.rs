//! A tab's split tree as plain data, to save a layout and rebuild it
//! (session restoration).

use super::{Tab, TabId, sanitize_ratio};
use crate::error::MuxError;
use crate::geometry::Axis;
use crate::tree::{Node, Split, SplitId};

/// The shape of a tab: its panes and how they are split, without the
/// focus or ids ([`Tab::split_tree`], [`Tab::from_split_tree`]).
#[derive(Clone, Debug, PartialEq)]
pub enum SplitTree<P> {
    /// A pane.
    Pane(P),
    /// Two parts laid out along `axis`.
    Split {
        /// Side by side or stacked.
        axis: Axis,
        /// The share of the space (excluding the divider) that `first`
        /// gets, 0 to 1.
        ratio: f64,
        /// Left or top part.
        first: Box<SplitTree<P>>,
        /// Right or bottom part.
        second: Box<SplitTree<P>>,
    },
}

impl<P> SplitTree<P> {
    /// Two parts laid out along `axis`, `first` getting `ratio` of the
    /// space.
    pub fn split(axis: Axis, ratio: f64, first: SplitTree<P>, second: SplitTree<P>) -> Self {
        SplitTree::Split {
            axis,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// The same shape with every pane replaced by what `f` makes of it,
    /// in tree order.
    pub fn map<Q>(self, f: &mut dyn FnMut(P) -> Q) -> SplitTree<Q> {
        match self {
            SplitTree::Pane(pane) => SplitTree::Pane(f(pane)),
            SplitTree::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let first = first.map(f);
                SplitTree::split(axis, ratio, first, second.map(f))
            }
        }
    }

    /// The panes in tree order (left to right, top to bottom).
    pub fn panes(&self) -> Vec<&P> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a P>) {
        match self {
            SplitTree::Pane(pane) => out.push(pane),
            SplitTree::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }
}

impl<P: Copy + Eq> Tab<P> {
    /// The shape of the tab's split tree (also while zoomed).
    pub fn split_tree(&self) -> SplitTree<P> {
        fn shape<P: Copy>(node: &Node<P>) -> SplitTree<P> {
            match node {
                Node::Leaf(pane) => SplitTree::Pane(*pane),
                Node::Split(split) => SplitTree::split(
                    split.axis,
                    split.ratio,
                    shape(&split.first),
                    shape(&split.second),
                ),
            }
        }
        shape(&self.root)
    }

    /// A new tab (with a new [`TabId`]) shaped like `tree`, `focused`
    /// focused (the first pane if `focused` is not in it). Ratios are
    /// clamped to 0–1, NaN is an even split. Refused if a pane is in
    /// `tree` twice.
    pub fn from_split_tree(tree: SplitTree<P>, focused: P) -> Result<Tab<P>, MuxError> {
        let panes: Vec<P> = tree.panes().into_iter().copied().collect();
        for (i, pane) in panes.iter().enumerate() {
            if panes[..i].contains(pane) {
                return Err(MuxError::DuplicatePane);
            }
        }
        let mut next_split = 0;
        let root = build(tree, &mut next_split);
        let focused = if panes.contains(&focused) {
            focused
        } else {
            panes[0] // Invariant: a tree has at least one pane.
        };
        let mut history = Vec::with_capacity(panes.len());
        history.push(focused);
        history.extend(panes.into_iter().filter(|&p| p != focused));
        Ok(Tab {
            id: TabId::next(),
            root,
            history,
            next_split,
            zoomed: false,
            broadcast: false,
        })
    }
}

fn build<P>(tree: SplitTree<P>, next_split: &mut u32) -> Node<P> {
    match tree {
        SplitTree::Pane(pane) => Node::Leaf(pane),
        SplitTree::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let id = SplitId(*next_split);
            *next_split = next_split.wrapping_add(1);
            let first = build(*first, next_split);
            let second = build(*second, next_split);
            Node::Split(Box::new(Split {
                id,
                axis,
                ratio: sanitize_ratio(ratio),
                first,
                second,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Direction, Rect};
    use crate::layout::LayoutParams;
    use crate::layout::tests::assert_tiles;

    fn params() -> LayoutParams {
        LayoutParams {
            divider: 1,
            ..LayoutParams::new(Rect::new(0, 0, 1001, 1001))
        }
    }

    #[test]
    fn a_tab_is_rebuilt_from_its_shape() {
        // 1 | ((2 | 4) / 3), uneven.
        let mut tab = Tab::new(1);
        tab.split_with_ratio(1, Direction::Right, 2, 0.7).unwrap();
        tab.split_with_ratio(2, Direction::Down, 3, 0.3).unwrap();
        tab.split_with_ratio(2, Direction::Right, 4, 0.4).unwrap();
        tab.focus(3).unwrap();
        tab.toggle_zoom();
        let shape = tab.split_tree();
        // New pane ids, as a restored session has.
        let rebuilt = Tab::from_split_tree(shape.clone().map(&mut |p| p + 10), 13).unwrap();
        assert_ne!(rebuilt.id(), tab.id());
        assert_eq!(rebuilt.panes(), [11, 12, 14, 13]);
        assert_eq!(rebuilt.focused(), 13);
        assert_eq!(rebuilt.zoomed(), None);
        tab.unzoom();
        let p = params();
        for pane in [1, 2, 3, 4] {
            assert_eq!(
                tab.layout(&p).pane(pane).unwrap().rect,
                rebuilt.layout(&p).pane(pane + 10).unwrap().rect,
            );
        }
        assert_eq!(rebuilt.split_tree(), shape.map(&mut |p| p + 10));
        // Splitting the rebuilt tab gets a split id of its own.
        let mut rebuilt = rebuilt;
        rebuilt.split(11, Direction::Down, 15).unwrap();
        let mut ids: Vec<_> = rebuilt
            .layout(&p)
            .dividers
            .iter()
            .map(|d| d.split)
            .collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn focus_history_follows_tree_order() {
        let tree = SplitTree::split(
            Axis::Horizontal,
            0.5,
            SplitTree::Pane(1),
            SplitTree::split(Axis::Vertical, 0.5, SplitTree::Pane(2), SplitTree::Pane(3)),
        );
        let mut tab = Tab::from_split_tree(tree.clone(), 2).unwrap();
        assert_eq!(tab.focused(), 2);
        assert_eq!(tab.close(2), Ok(crate::Closed::Pane { focus: 1 }));
        // A focus that is not in the tree: the first pane.
        let tab = Tab::from_split_tree(tree, 9).unwrap();
        assert_eq!(tab.focused(), 1);
        let single = Tab::from_split_tree(SplitTree::Pane(5), 5).unwrap();
        assert_eq!(single.panes(), [5]);
    }

    #[test]
    fn hostile_shapes_are_refused_or_tamed() {
        let twice = SplitTree::split(Axis::Vertical, 0.5, SplitTree::Pane(1), SplitTree::Pane(1));
        assert_eq!(
            Tab::from_split_tree(twice, 1).map(|t| t.panes()),
            Err(MuxError::DuplicatePane)
        );
        for ratio in [f64::NAN, -3.0, 1e300, f64::INFINITY] {
            let tree = SplitTree::split(
                Axis::Horizontal,
                ratio,
                SplitTree::Pane(1),
                SplitTree::Pane(2),
            );
            let tab = Tab::from_split_tree(tree, 1).unwrap();
            assert_tiles(&tab.layout(&params()), params().area);
        }
    }
}
