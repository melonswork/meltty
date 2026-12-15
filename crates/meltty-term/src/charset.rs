//! Character sets G0–G3 (SCS designation, SO/SI, LS2/LS3, SS2/SS3).
//!
//! A UTF-8 terminal only needs ASCII and the DEC special graphics set
//! (line drawing, used by curses programs and `tmux` borders); every other
//! designation maps to ASCII.

/// A 94-character set that can be designated into G0–G3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Charset {
    /// US ASCII (`ESC ( B`), and every set meltty does not implement.
    #[default]
    Ascii,
    /// DEC special graphics (`ESC ( 0`): box drawing and symbols.
    DecSpecialGraphics,
}

impl Charset {
    /// The set selected by final byte `byte` of an SCS sequence.
    pub fn from_designator(byte: u8) -> Charset {
        match byte {
            b'0' => Charset::DecSpecialGraphics,
            _ => Charset::Ascii,
        }
    }

    /// Map an ASCII character through this set.
    #[inline]
    pub fn map(self, c: char) -> char {
        match self {
            Charset::Ascii => c,
            Charset::DecSpecialGraphics => dec_special_graphics(c),
        }
    }
}

/// DEC special graphics for 0x5F–0x7E; other characters are unchanged.
fn dec_special_graphics(c: char) -> char {
    match c {
        '_' => ' ',
        '`' => '◆',
        'a' => '▒',
        'b' => '␉',
        'c' => '␌',
        'd' => '␍',
        'e' => '␊',
        'f' => '°',
        'g' => '±',
        'h' => '␤',
        'i' => '␋',
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        c => c,
    }
}

/// The four designated sets and which one is invoked into GL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Charsets {
    sets: [Charset; 4],
    /// Index of the set invoked into GL (SI = 0, SO = 1, LS2, LS3).
    gl: u8,
    /// A single shift (SS2/SS3) applies to the next printed character.
    single_shift: Option<u8>,
}

impl Charsets {
    /// Designate `charset` into G`slot` (0–3).
    pub fn designate(&mut self, slot: u8, charset: Charset) {
        self.sets[usize::from(slot & 3)] = charset;
    }

    /// Invoke G`slot` into GL (SI, SO, LS2, LS3).
    pub fn invoke(&mut self, slot: u8) {
        self.gl = slot & 3;
    }

    /// Use G`slot` for the next character only (SS2, SS3).
    pub fn single_shift(&mut self, slot: u8) {
        self.single_shift = Some(slot & 3);
    }

    /// `true` when ASCII text prints unchanged, so printing can take the
    /// fast path.
    #[inline]
    pub fn is_identity(&self) -> bool {
        self.single_shift.is_none() && self.sets[usize::from(self.gl)] == Charset::Ascii
    }

    /// Map an ASCII character the way the next one printed would be,
    /// without consuming a pending single shift.
    #[inline]
    pub fn peek(&self, c: char) -> char {
        let slot = self.single_shift.unwrap_or(self.gl);
        self.sets[usize::from(slot)].map(c)
    }

    /// Map one printed ASCII character, consuming a pending single shift.
    #[inline]
    pub fn map(&mut self, c: char) -> char {
        let slot = self.single_shift.take().unwrap_or(self.gl);
        self.sets[usize::from(slot)].map(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designate_and_shift() {
        let mut cs = Charsets::default();
        assert!(cs.is_identity());
        cs.designate(1, Charset::from_designator(b'0'));
        assert!(cs.is_identity(), "G1 is not invoked yet");
        assert_eq!(cs.map('q'), 'q');
        cs.invoke(1);
        assert!(!cs.is_identity());
        assert_eq!(cs.map('q'), '─');
        assert_eq!(cs.map('A'), 'A');
        cs.invoke(0);
        assert_eq!(cs.map('q'), 'q');
    }

    #[test]
    fn single_shift_applies_once() {
        let mut cs = Charsets::default();
        cs.designate(2, Charset::DecSpecialGraphics);
        cs.single_shift(2);
        assert!(!cs.is_identity());
        assert_eq!(cs.map('x'), '│');
        assert_eq!(cs.map('x'), 'x');
        assert!(cs.is_identity());
    }

    #[test]
    fn unknown_sets_are_ascii() {
        assert_eq!(Charset::from_designator(b'A'), Charset::Ascii);
        assert_eq!(Charset::from_designator(b'B'), Charset::Ascii);
        assert_eq!(Charset::from_designator(b'<'), Charset::Ascii);
    }

    #[test]
    fn line_drawing_corners() {
        let s: String = "lqkxmj".chars().map(dec_special_graphics).collect();
        assert_eq!(s, "┌─┐│└┘");
    }
}
