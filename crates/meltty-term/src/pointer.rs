//! Mouse pointer shapes applications ask for with OSC 22
//! (<https://sw.kovidgoyal.net/kitty/pointer-shapes/>).

/// A pointer shape, named after the CSS `cursor` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum PointerShape {
    Alias,
    Cell,
    Copy,
    Crosshair,
    Default,
    EResize,
    EwResize,
    Grab,
    Grabbing,
    Help,
    Move,
    NResize,
    NeResize,
    NeswResize,
    NoDrop,
    NotAllowed,
    NsResize,
    NwResize,
    NwseResize,
    Pointer,
    Progress,
    SResize,
    SeResize,
    SwResize,
    Text,
    VerticalText,
    WResize,
    Wait,
    ZoomIn,
    ZoomOut,
}

/// CSS names, in the order of the variants.
const NAMES: [(&str, PointerShape); 30] = [
    ("alias", PointerShape::Alias),
    ("cell", PointerShape::Cell),
    ("copy", PointerShape::Copy),
    ("crosshair", PointerShape::Crosshair),
    ("default", PointerShape::Default),
    ("e-resize", PointerShape::EResize),
    ("ew-resize", PointerShape::EwResize),
    ("grab", PointerShape::Grab),
    ("grabbing", PointerShape::Grabbing),
    ("help", PointerShape::Help),
    ("move", PointerShape::Move),
    ("n-resize", PointerShape::NResize),
    ("ne-resize", PointerShape::NeResize),
    ("nesw-resize", PointerShape::NeswResize),
    ("no-drop", PointerShape::NoDrop),
    ("not-allowed", PointerShape::NotAllowed),
    ("ns-resize", PointerShape::NsResize),
    ("nw-resize", PointerShape::NwResize),
    ("nwse-resize", PointerShape::NwseResize),
    ("pointer", PointerShape::Pointer),
    ("progress", PointerShape::Progress),
    ("s-resize", PointerShape::SResize),
    ("se-resize", PointerShape::SeResize),
    ("sw-resize", PointerShape::SwResize),
    ("text", PointerShape::Text),
    ("vertical-text", PointerShape::VerticalText),
    ("w-resize", PointerShape::WResize),
    ("wait", PointerShape::Wait),
    ("zoom-in", PointerShape::ZoomIn),
    ("zoom-out", PointerShape::ZoomOut),
];

/// X11 cursor font names (`X11/cursorfont.h`) accepted for xterm
/// compatibility.
const X11_ALIASES: [(&str, PointerShape); 24] = [
    ("xterm", PointerShape::Text),
    ("ibeam", PointerShape::Text),
    ("left_ptr", PointerShape::Default),
    ("arrow", PointerShape::Default),
    ("top_left_arrow", PointerShape::Default),
    ("hand1", PointerShape::Pointer),
    ("hand2", PointerShape::Pointer),
    ("watch", PointerShape::Wait),
    ("cross", PointerShape::Crosshair),
    ("tcross", PointerShape::Crosshair),
    ("fleur", PointerShape::Move),
    ("question_arrow", PointerShape::Help),
    ("sb_h_double_arrow", PointerShape::EwResize),
    ("sb_v_double_arrow", PointerShape::NsResize),
    ("top_side", PointerShape::NResize),
    ("bottom_side", PointerShape::SResize),
    ("left_side", PointerShape::WResize),
    ("right_side", PointerShape::EResize),
    ("top_left_corner", PointerShape::NwResize),
    ("top_right_corner", PointerShape::NeResize),
    ("bottom_left_corner", PointerShape::SwResize),
    ("bottom_right_corner", PointerShape::SeResize),
    ("X_cursor", PointerShape::NotAllowed),
    ("plus", PointerShape::Cell),
];

impl PointerShape {
    /// The CSS name (`"pointer"`, `"ew-resize"`, …).
    pub fn name(self) -> &'static str {
        NAMES[self as usize].0
    }

    /// The shape with CSS name or X11 cursor font name `name`.
    pub fn from_name(name: &str) -> Option<PointerShape> {
        NAMES
            .iter()
            .chain(X11_ALIASES.iter())
            .find(|(n, _)| *n == name)
            .map(|&(_, shape)| shape)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_roundtrip() {
        for (name, shape) in NAMES {
            assert_eq!(shape.name(), name);
            assert_eq!(PointerShape::from_name(name), Some(shape));
        }
        assert_eq!(
            PointerShape::from_name("hand2"),
            Some(PointerShape::Pointer)
        );
        assert_eq!(PointerShape::from_name("xterm"), Some(PointerShape::Text));
        assert_eq!(PointerShape::from_name("Pointer"), None);
        assert_eq!(PointerShape::from_name(""), None);
    }
}
