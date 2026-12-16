//! Errors of mux operations.

/// Why a mux operation was refused. Operations that fail leave the model
/// unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MuxError {
    /// The pane is not in the tab (or window).
    #[error("no such pane")]
    NoSuchPane,
    /// The new pane's id is already used in the tab (or window).
    #[error("pane id already in use")]
    DuplicatePane,
    /// The split is not in the tab (one of its children was closed).
    #[error("no such split")]
    NoSuchSplit,
    /// The tab index is out of range.
    #[error("no such tab")]
    NoSuchTab,
    /// A pane was to be moved next to itself.
    #[error("a pane cannot move next to itself")]
    SamePane,
}
