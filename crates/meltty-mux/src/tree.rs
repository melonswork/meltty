//! The binary split tree of a tab.

use crate::geometry::Axis;

/// Identifies a split (and so its divider) within a tab. Stable for the
/// split's lifetime: it survives other splits, closes and resizes, and
/// disappears when one of its two children is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SplitId(pub(crate) u32);

/// A node of the split tree: a pane, or a split with two children.
#[derive(Clone, Debug)]
pub(crate) enum Node<P> {
    Leaf(P),
    Split(Box<Split<P>>),
}

/// A split: two children laid out along `axis`, separated by a divider.
#[derive(Clone, Debug)]
pub(crate) struct Split<P> {
    pub id: SplitId,
    pub axis: Axis,
    /// The share of the space (excluding the divider) that `first` gets,
    /// in `[0, 1]`. The layout enforces minimum sizes on top of it.
    pub ratio: f64,
    /// Left or top child.
    pub first: Node<P>,
    /// Right or bottom child.
    pub second: Node<P>,
}

impl<P: Copy + Eq> Node<P> {
    /// All panes in tree order (left to right, top to bottom).
    pub fn leaves(&self, out: &mut Vec<P>) {
        match self {
            Node::Leaf(pane) => out.push(*pane),
            Node::Split(split) => {
                split.first.leaves(out);
                split.second.leaves(out);
            }
        }
    }

    /// Replaces the leaf `target` with the split `make` builds around it.
    /// Returns whether `target` was found.
    pub fn split_leaf(&mut self, target: P, make: &mut dyn FnMut(P) -> Split<P>) -> bool {
        match self {
            Node::Leaf(pane) if *pane == target => {
                *self = Node::Split(Box::new(make(target)));
                true
            }
            Node::Leaf(_) => false,
            Node::Split(split) => {
                split.first.split_leaf(target, make) || split.second.split_leaf(target, make)
            }
        }
    }

    /// The split with id `id`.
    pub fn split_mut(&mut self, id: SplitId) -> Option<&mut Split<P>> {
        let Node::Split(split) = self else {
            return None;
        };
        if split.id == id {
            return Some(split);
        }
        split
            .first
            .split_mut(id)
            .or_else(|| split.second.split_mut(id))
    }

    /// The nearest split above `pane` that lays out along `axis`.
    pub fn nearest_ancestor(&self, pane: P, axis: Axis) -> Option<SplitId> {
        let mut found = None;
        self.walk_to(pane, &mut |split| {
            if split.axis == axis {
                found = Some(split.id);
            }
        });
        found
    }

    /// Calls `visit` with every split on the way from this node down to
    /// `pane`, top first. Returns whether `pane` was found.
    fn walk_to(&self, pane: P, visit: &mut dyn FnMut(&Split<P>)) -> bool {
        match self {
            Node::Leaf(leaf) => *leaf == pane,
            Node::Split(split) => {
                if split.first.contains(pane) {
                    visit(split);
                    split.first.walk_to(pane, visit)
                } else if split.second.contains(pane) {
                    visit(split);
                    split.second.walk_to(pane, visit)
                } else {
                    false
                }
            }
        }
    }

    /// The split whose child is the leaf `pane`, and whether `pane` is
    /// its first child.
    pub fn parent_of(&self, pane: P) -> Option<(&Split<P>, bool)> {
        let Node::Split(split) = self else {
            return None;
        };
        if matches!(split.first, Node::Leaf(p) if p == pane) {
            return Some((split, true));
        }
        if matches!(split.second, Node::Leaf(p) if p == pane) {
            return Some((split, false));
        }
        split
            .first
            .parent_of(pane)
            .or_else(|| split.second.parent_of(pane))
    }

    /// The smallest subtree holding every pane of `panes`, `None` if one
    /// of them is not in this subtree (or `panes` is empty).
    pub fn smallest_subtree_mut(&mut self, panes: &[P]) -> Option<&mut Node<P>> {
        if panes.is_empty() || !panes.iter().all(|&p| self.contains(p)) {
            return None;
        }
        let inside = |node: &Node<P>| panes.iter().all(|&p| node.contains(p));
        let child = match &*self {
            Node::Split(split) if inside(&split.first) => Some(true),
            Node::Split(split) if inside(&split.second) => Some(false),
            _ => None,
        };
        match (child, self) {
            (Some(true), Node::Split(split)) => split.first.smallest_subtree_mut(panes),
            (Some(false), Node::Split(split)) => split.second.smallest_subtree_mut(panes),
            (_, node) => Some(node),
        }
    }

    /// Whether `pane` is a leaf of this subtree.
    pub fn contains(&self, pane: P) -> bool {
        match self {
            Node::Leaf(leaf) => *leaf == pane,
            Node::Split(split) => split.first.contains(pane) || split.second.contains(pane),
        }
    }

    /// Sets every ratio so that panes side by side get equal widths and
    /// stacked panes equal heights. Returns how many panes the subtree has
    /// side by side and stacked at most (its "columns" and "rows").
    pub fn equalize(&mut self) -> (u32, u32) {
        match self {
            Node::Leaf(_) => (1, 1),
            Node::Split(split) => {
                let (cols_1, rows_1) = split.first.equalize();
                let (cols_2, rows_2) = split.second.equalize();
                let (along_1, along_2) = match split.axis {
                    Axis::Horizontal => (cols_1, cols_2),
                    Axis::Vertical => (rows_1, rows_2),
                };
                split.ratio = f64::from(along_1) / (f64::from(along_1) + f64::from(along_2));
                match split.axis {
                    Axis::Horizontal => (cols_1.saturating_add(cols_2), rows_1.max(rows_2)),
                    Axis::Vertical => (cols_1.max(cols_2), rows_1.saturating_add(rows_2)),
                }
            }
        }
    }

    /// Exchanges the leaves `a` and `b`.
    pub fn swap_leaves(&mut self, a: P, b: P) {
        match self {
            Node::Leaf(pane) if *pane == a => *pane = b,
            Node::Leaf(pane) if *pane == b => *pane = a,
            Node::Leaf(_) => {}
            Node::Split(split) => {
                split.first.swap_leaves(a, b);
                split.second.swap_leaves(a, b);
            }
        }
    }

    /// Turns the subtree a quarter turn (see [`Tab::rotate`]): every
    /// split lays out along the other axis, and swaps its children (and
    /// their shares) where the turn takes the first one to the far side:
    /// stacked panes turning clockwise (the top one goes right) and panes
    /// side by side turning counterclockwise (the left one goes down).
    ///
    /// [`Tab::rotate`]: crate::Tab::rotate
    pub fn rotate(&mut self, clockwise: bool) {
        let Node::Split(split) = self else {
            return;
        };
        let reverse = match split.axis {
            Axis::Horizontal => !clockwise,
            Axis::Vertical => clockwise,
        };
        split.axis = split.axis.perpendicular();
        if reverse {
            std::mem::swap(&mut split.first, &mut split.second);
            split.ratio = 1.0 - split.ratio;
        }
        split.first.rotate(clockwise);
        split.second.rotate(clockwise);
    }

    /// Removes the leaf `pane`, replacing its parent split with the
    /// sibling. Returns whether it was found. Must not be called on a
    /// lone leaf (the tree cannot become empty).
    pub fn remove_leaf(&mut self, pane: P) -> bool {
        let Node::Split(split) = self else {
            return false;
        };
        let sibling = if matches!(split.first, Node::Leaf(p) if p == pane) {
            Some(std::mem::replace(&mut split.second, Node::Leaf(pane)))
        } else if matches!(split.second, Node::Leaf(p) if p == pane) {
            Some(std::mem::replace(&mut split.first, Node::Leaf(pane)))
        } else {
            None
        };
        match sibling {
            Some(sibling) => {
                *self = sibling;
                true
            }
            None => split.first.remove_leaf(pane) || split.second.remove_leaf(pane),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(id: u32, axis: Axis, first: Node<u32>, second: Node<u32>) -> Node<u32> {
        Node::Split(Box::new(Split {
            id: SplitId(id),
            axis,
            ratio: 0.5,
            first,
            second,
        }))
    }

    fn leaves(node: &Node<u32>) -> Vec<u32> {
        let mut out = Vec::new();
        node.leaves(&mut out);
        out
    }

    /// 1 | (2 / 3)
    fn sample() -> Node<u32> {
        split(
            0,
            Axis::Horizontal,
            Node::Leaf(1),
            split(1, Axis::Vertical, Node::Leaf(2), Node::Leaf(3)),
        )
    }

    #[test]
    fn leaves_in_tree_order() {
        assert_eq!(leaves(&sample()), [1, 2, 3]);
    }

    #[test]
    fn remove_collapses_parent() {
        let mut tree = sample();
        assert!(tree.remove_leaf(2));
        assert_eq!(leaves(&tree), [1, 3]);
        // The vertical split is gone, the horizontal one now holds 1 | 3.
        let Node::Split(root) = &tree else { panic!() };
        assert_eq!(root.id, SplitId(0));
        assert!(matches!(root.second, Node::Leaf(3)));
        assert!(tree.remove_leaf(1));
        assert!(matches!(tree, Node::Leaf(3)));
        assert!(!tree.remove_leaf(3));
    }

    #[test]
    fn remove_missing_pane() {
        let mut tree = sample();
        assert!(!tree.remove_leaf(9));
        assert_eq!(leaves(&tree), [1, 2, 3]);
    }

    #[test]
    fn split_lookup() {
        let mut tree = sample();
        assert_eq!(tree.split_mut(SplitId(1)).unwrap().axis, Axis::Vertical);
        assert_eq!(tree.split_mut(SplitId(0)).unwrap().axis, Axis::Horizontal);
        assert!(tree.split_mut(SplitId(5)).is_none());
        assert!(Node::Leaf(1).split_mut(SplitId(0)).is_none());
    }

    #[test]
    fn nearest_ancestor_on_an_axis() {
        let tree = sample();
        assert_eq!(tree.nearest_ancestor(3, Axis::Vertical), Some(SplitId(1)));
        assert_eq!(tree.nearest_ancestor(3, Axis::Horizontal), Some(SplitId(0)));
        assert_eq!(tree.nearest_ancestor(1, Axis::Vertical), None);
        assert_eq!(tree.nearest_ancestor(9, Axis::Horizontal), None);
    }

    #[test]
    fn equalize_weighs_by_panes_along_the_axis() {
        // 1 | (2 / 3) | 4, as 1 | ((2 / 3) | 4).
        let mut tree = split(
            0,
            Axis::Horizontal,
            Node::Leaf(1),
            split(
                1,
                Axis::Horizontal,
                split(2, Axis::Vertical, Node::Leaf(2), Node::Leaf(3)),
                Node::Leaf(4),
            ),
        );
        assert_eq!(tree.equalize(), (3, 2));
        let ratio = |tree: &mut Node<u32>, id| tree.split_mut(SplitId(id)).unwrap().ratio;
        assert!((ratio(&mut tree, 0) - 1.0 / 3.0).abs() < 1e-12);
        assert!((ratio(&mut tree, 1) - 0.5).abs() < 1e-12);
        assert!((ratio(&mut tree, 2) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn swap_leaves_exchanges_positions() {
        let mut tree = sample();
        tree.swap_leaves(1, 3);
        assert_eq!(leaves(&tree), [3, 2, 1]);
        tree.swap_leaves(2, 9);
        assert_eq!(leaves(&tree), [3, 9, 1]);
    }

    #[test]
    fn parent_of_a_leaf() {
        let tree = sample();
        let (parent, first) = tree.parent_of(3).unwrap();
        assert_eq!((parent.id, first), (SplitId(1), false));
        let (parent, first) = tree.parent_of(1).unwrap();
        assert_eq!((parent.id, first), (SplitId(0), true));
        assert!(tree.parent_of(9).is_none());
        assert!(Node::Leaf(1).parent_of(1).is_none());
    }

    #[test]
    fn smallest_subtree_holding_panes() {
        let mut tree = sample();
        let subtree = |tree: &mut Node<u32>, panes: &[u32]| {
            tree.smallest_subtree_mut(panes).map(|node| leaves(node))
        };
        assert_eq!(subtree(&mut tree, &[2, 3]), Some(vec![2, 3]));
        assert_eq!(subtree(&mut tree, &[3]), Some(vec![3]));
        assert_eq!(subtree(&mut tree, &[1, 3]), Some(vec![1, 2, 3]));
        assert_eq!(subtree(&mut tree, &[3, 9]), None);
        assert_eq!(subtree(&mut tree, &[]), None);
    }

    #[test]
    fn split_leaf_replaces_target() {
        let mut tree = sample();
        let found = tree.split_leaf(2, &mut |target| Split {
            id: SplitId(7),
            axis: Axis::Horizontal,
            ratio: 0.5,
            first: Node::Leaf(target),
            second: Node::Leaf(4),
        });
        assert!(found);
        assert_eq!(leaves(&tree), [1, 2, 4, 3]);
        assert!(!tree.split_leaf(9, &mut |_| unreachable!()));
    }

    #[test]
    fn rotate_flips_axes_and_reverses_where_the_turn_says() {
        let axis = |node: &Node<u32>| match node {
            Node::Split(split) => Some((split.axis, split.ratio)),
            Node::Leaf(_) => None,
        };
        let mut tree = sample();
        tree.rotate(true);
        // 1 over (3 | 2).
        assert_eq!(leaves(&tree), [1, 3, 2]);
        assert_eq!(axis(&tree), Some((Axis::Vertical, 0.5)));
        tree.rotate(false);
        assert_eq!(leaves(&tree), [1, 2, 3]);
        assert_eq!(axis(&tree), Some((Axis::Horizontal, 0.5)));
        tree.rotate(false);
        // (2 | 3) over 1.
        assert_eq!(leaves(&tree), [2, 3, 1]);
        let mut leaf = Node::Leaf(1);
        leaf.rotate(true);
        assert_eq!(leaves(&leaf), [1]);
    }
}
