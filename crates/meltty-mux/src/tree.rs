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
}
