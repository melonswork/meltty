//! Cursor appearance and state.

/// Cursor shape (DECSCUSR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CursorShape {
    /// A full cell block.
    #[default]
    Block,
    /// An underline.
    Underline,
    /// A vertical bar at the left edge of the cell.
    Bar,
}

/// Cursor shape and blinking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CursorStyle {
    /// Shape.
    pub shape: CursorShape,
    /// Whether the cursor blinks.
    pub blinking: bool,
}

/// The cursor as the owner of a [`Terminal`](crate::Terminal) sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CursorState {
    /// Column, 0-based.
    pub col: usize,
    /// Screen row, 0-based (ignores the display offset).
    pub row: usize,
    /// The cursor sits in the last column after printing there; the next
    /// character wraps first (DECAWM pending wrap).
    pub pending_wrap: bool,
    /// DECTCEM.
    pub visible: bool,
    /// Shape and blinking.
    pub style: CursorStyle,
}
