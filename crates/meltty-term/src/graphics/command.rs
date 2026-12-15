//! Parsing the control data of a kitty graphics command.
//!
//! `ESC _ G <key>=<value>,<key>=<value>... ; <base64 payload> ESC \`, with
//! the exact grammar of kitty's parser: single character keys, flag values
//! of one character, unsigned values of at most ten digits that fit in 32
//! bits, signed values for `z`, `H` and `V`. Anything malformed rejects the
//! whole command (kitty logs it and does not answer).

/// One graphics command's keys. Zero is the default of every key, like in
/// the protocol (and kitty), so "not given" and "given as 0" are the same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Command {
    /// `a`: the action (`t`, `T`, `q`, `p`, `d`, `f`, `a`, `c`).
    pub action: u8,
    /// `d`: what to delete.
    pub delete: u8,
    /// `t`: transmission medium (`d`, `f`, `t`, `s`).
    pub medium: u8,
    /// `o`: compression (`z`).
    pub compression: u8,
    /// `e`: the action of a feature query.
    pub report: u8,
    /// `f`: pixel format.
    pub format: u32,
    /// `m`: more chunks follow.
    pub more: u32,
    /// `i`: image id.
    pub id: u32,
    /// `I`: image number.
    pub number: u32,
    /// `p`: placement id.
    pub placement: u32,
    /// `q`: quiet mode.
    pub quiet: u32,
    /// `w`: width of the source rectangle (compose: of the rectangle).
    pub width: u32,
    /// `h`: height of the source rectangle.
    pub height: u32,
    /// `x`: left edge of the source rectangle (frames, compose: of the
    /// destination; delete: a column).
    pub x: u32,
    /// `y`: top edge of the source rectangle.
    pub y: u32,
    /// `s`: data width in pixels (animation control: the state).
    pub data_width: u32,
    /// `v`: data height in pixels (animation control: loop count).
    pub data_height: u32,
    /// `S`: size of the data to read from a file.
    pub data_size: u32,
    /// `O`: offset of the data in a file.
    pub data_offset: u32,
    /// `c`: columns to display over (frames: base frame, animation control
    /// and compose: another frame number).
    pub cols: u32,
    /// `r`: rows to display over (frames: the frame number).
    pub rows: u32,
    /// `X`: pixel offset in the first cell (frames: blend mode, compose:
    /// source left edge).
    pub cell_x: u32,
    /// `Y`: pixel offset in the first cell (frames: background colour,
    /// compose: source top edge).
    pub cell_y: u32,
    /// `C`: cursor movement (compose: composition mode).
    pub cursor_movement: u32,
    /// `U`: create a virtual placement for Unicode placeholders.
    pub unicode: u32,
    /// `P`: parent image id of a relative placement.
    pub parent: u32,
    /// `Q`: parent placement id.
    pub parent_placement: u32,
    /// `N`: usage hints (1 = transient).
    pub hints: u32,
    /// `z`: z-index (frames, animation control: the gap in milliseconds).
    pub z: i32,
    /// `H`: horizontal offset from the parent, in cells.
    pub parent_dx: i32,
    /// `V`: vertical offset from the parent, in cells.
    pub parent_dy: i32,
}

/// Why control data was rejected (logged only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParseError {
    /// A key character that is not part of the protocol.
    UnknownKey(u8),
    /// A key not followed by `=`.
    MissingEquals,
    /// A flag value outside the allowed set.
    BadFlag(u8),
    /// A missing or out of range number.
    BadNumber,
    /// Something other than `,` or `;` after a value.
    BadSeparator,
}

#[derive(Clone, Copy)]
enum Kind {
    Flag,
    Uint,
    Int,
}

fn kind(key: u8) -> Option<Kind> {
    Some(match key {
        b'a' | b'd' | b't' | b'o' | b'e' => Kind::Flag,
        b'z' | b'H' | b'V' => Kind::Int,
        b'f' | b'm' | b'i' | b'I' | b'p' | b'q' | b'w' | b'h' | b'x' | b'y' | b'v' | b's'
        | b'S' | b'O' | b'c' | b'r' | b'X' | b'Y' | b'C' | b'U' | b'P' | b'Q' | b'N' => Kind::Uint,
        _ => return None,
    })
}

fn valid_flag(key: u8, v: u8) -> bool {
    match key {
        b'a' => b"Tacdfpqt".contains(&v),
        b'd' => b"AaCcFfIiNnPpQqRrXxYyZz".contains(&v),
        b't' => b"dfst".contains(&v),
        b'o' => v == b'z',
        b'e' => v.is_ascii_alphabetic(),
        _ => false,
    }
}

/// Parse `data` (everything after the `G`): the command and the still
/// base64-encoded payload.
pub(crate) fn parse(data: &[u8]) -> Result<(Command, &[u8]), ParseError> {
    let mut cmd = Command::default();
    let mut pos = 0;
    if data.first() == Some(&b';') {
        return Ok((cmd, &data[1..]));
    }
    while pos < data.len() {
        let key = data[pos];
        let kind = kind(key).ok_or(ParseError::UnknownKey(key))?;
        if data.get(pos + 1) != Some(&b'=') {
            return Err(ParseError::MissingEquals);
        }
        pos += 2;
        match kind {
            Kind::Flag => {
                let v = *data.get(pos).ok_or(ParseError::BadFlag(0))?;
                if !valid_flag(key, v) {
                    return Err(ParseError::BadFlag(v));
                }
                pos += 1;
                set_flag(&mut cmd, key, v);
            }
            Kind::Uint => {
                let (v, used) = read_uint(&data[pos..])?;
                pos += used;
                set_uint(&mut cmd, key, v);
            }
            Kind::Int => {
                let negative = data.get(pos) == Some(&b'-');
                if negative {
                    pos += 1;
                }
                let (v, used) = read_uint(&data[pos..])?;
                pos += used;
                let v = i64::from(v);
                let v = if negative { -v } else { v };
                let v = i32::try_from(v).map_err(|_| ParseError::BadNumber)?;
                set_int(&mut cmd, key, v);
            }
        }
        match data.get(pos) {
            None => break,
            Some(b',') => pos += 1,
            Some(b';') => return Ok((cmd, &data[pos + 1..])),
            Some(_) => return Err(ParseError::BadSeparator),
        }
    }
    Ok((cmd, &[]))
}

/// At most ten digits fitting in a `u32`; returns the value and the
/// number of bytes used.
fn read_uint(data: &[u8]) -> Result<(u32, usize), ParseError> {
    let digits = data
        .iter()
        .take(10)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits == 0 {
        return Err(ParseError::BadNumber);
    }
    let v = data[..digits]
        .iter()
        .fold(0u64, |n, &b| n * 10 + u64::from(b - b'0'));
    let v = u32::try_from(v).map_err(|_| ParseError::BadNumber)?;
    Ok((v, digits))
}

fn set_flag(cmd: &mut Command, key: u8, v: u8) {
    match key {
        b'a' => cmd.action = v,
        b'd' => cmd.delete = v,
        b't' => cmd.medium = v,
        b'o' => cmd.compression = v,
        b'e' => cmd.report = v,
        _ => {}
    }
}

fn set_uint(cmd: &mut Command, key: u8, v: u32) {
    let field = match key {
        b'f' => &mut cmd.format,
        b'm' => &mut cmd.more,
        b'i' => &mut cmd.id,
        b'I' => &mut cmd.number,
        b'p' => &mut cmd.placement,
        b'q' => &mut cmd.quiet,
        b'w' => &mut cmd.width,
        b'h' => &mut cmd.height,
        b'x' => &mut cmd.x,
        b'y' => &mut cmd.y,
        b's' => &mut cmd.data_width,
        b'v' => &mut cmd.data_height,
        b'S' => &mut cmd.data_size,
        b'O' => &mut cmd.data_offset,
        b'c' => &mut cmd.cols,
        b'r' => &mut cmd.rows,
        b'X' => &mut cmd.cell_x,
        b'Y' => &mut cmd.cell_y,
        b'C' => &mut cmd.cursor_movement,
        b'U' => &mut cmd.unicode,
        b'P' => &mut cmd.parent,
        b'Q' => &mut cmd.parent_placement,
        b'N' => &mut cmd.hints,
        _ => return,
    };
    *field = v;
}

fn set_int(cmd: &mut Command, key: u8, v: i32) {
    match key {
        b'z' => cmd.z = v,
        b'H' => cmd.parent_dx = v,
        b'V' => cmd.parent_dy = v,
        _ => {}
    }
}

/// The actions a feature query reports as supported.
const SUPPORTED_ACTIONS: &[u8] = b"tTqpdfac";

/// The keys a feature query (`a=q,e=<action>`) echoes back: those with a
/// non-default value that the action supports, in kitty's order. Starts
/// with `,e=<action>` if the action exists.
pub(crate) fn supported_keys(cmd: &Command) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let action = cmd.report;
    if !SUPPORTED_ACTIONS.contains(&action) {
        return out;
    }
    macro_rules! echo {
        (flag $k:literal, $v:expr) => {
            if $v != 0 {
                let _ = write!(out, ",{}={}", $k, char::from($v));
            }
        };
        (num $k:literal, $v:expr) => {
            if $v != 0 {
                let _ = write!(out, ",{}={}", $k, $v);
            }
        };
        (one $k:literal, $v:expr) => {
            if $v == 1 {
                let _ = write!(out, ",{}=1", $k);
            }
        };
    }
    let _ = write!(out, ",e={}", char::from(action));
    match action {
        b't' | b'T' | b'q' | b'f' => {
            echo!(flag 't', cmd.medium);
            echo!(flag 'o', cmd.compression);
            let f = cmd.format;
            if matches!(f, 24 | 32 | 100) || (action != b'f' && matches!(f, 8 | 16)) {
                let _ = write!(out, ",f={f}");
            }
            if cmd.data_width <= super::MAX_DIMENSION {
                echo!(num 's', cmd.data_width);
            }
            if cmd.data_height <= super::MAX_DIMENSION {
                echo!(num 'v', cmd.data_height);
            }
            echo!(num 'S', cmd.data_size);
            echo!(num 'O', cmd.data_offset);
            echo!(one 'N', cmd.hints);
            if action == b'f' {
                echo!(num 'x', cmd.x);
                echo!(num 'y', cmd.y);
                echo!(num 'c', cmd.cols);
                echo!(num 'r', cmd.rows);
                echo!(num 'z', cmd.z);
                echo!(one 'X', cmd.cell_x);
                echo!(num 'Y', cmd.cell_y);
            }
            if action == b'T' {
                placement_keys(cmd, &mut out);
            }
        }
        b'p' => placement_keys(cmd, &mut out),
        b'd' => {
            echo!(flag 'd', cmd.delete);
            echo!(num 'p', cmd.placement);
            echo!(num 'x', cmd.x);
            echo!(num 'y', cmd.y);
            echo!(num 'z', cmd.z);
        }
        b'a' => {
            if cmd.data_width <= 3 {
                echo!(num 's', cmd.data_width);
            }
            echo!(num 'v', cmd.data_height);
            echo!(num 'r', cmd.rows);
            echo!(num 'c', cmd.cols);
            echo!(num 'z', cmd.z);
        }
        b'c' => {
            echo!(num 'r', cmd.rows);
            echo!(num 'c', cmd.cols);
            echo!(num 'x', cmd.x);
            echo!(num 'y', cmd.y);
            echo!(num 'w', cmd.width);
            echo!(num 'h', cmd.height);
            echo!(num 'X', cmd.cell_x);
            echo!(num 'Y', cmd.cell_y);
            echo!(one 'C', cmd.cursor_movement);
        }
        _ => {}
    }
    out
}

fn placement_keys(cmd: &Command, out: &mut String) {
    use std::fmt::Write;
    let nums = [
        ('p', cmd.placement),
        ('x', cmd.x),
        ('y', cmd.y),
        ('w', cmd.width),
        ('h', cmd.height),
        ('X', cmd.cell_x),
        ('Y', cmd.cell_y),
        ('c', cmd.cols),
        ('r', cmd.rows),
    ];
    for (k, v) in nums {
        if v != 0 {
            let _ = write!(out, ",{k}={v}");
        }
    }
    if cmd.cursor_movement == 1 {
        out.push_str(",C=1");
    }
    if cmd.unicode == 1 {
        out.push_str(",U=1");
    }
    if cmd.z != 0 {
        let _ = write!(out, ",z={}", cmd.z);
    }
    if cmd.parent != 0 {
        let _ = write!(out, ",P={}", cmd.parent);
    }
    if cmd.parent_placement != 0 {
        let _ = write!(out, ",Q={}", cmd.parent_placement);
    }
    if cmd.parent_dx != 0 {
        let _ = write!(out, ",H={}", cmd.parent_dx);
    }
    if cmd.parent_dy != 0 {
        let _ = write!(out, ",V={}", cmd.parent_dy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<(Command, &[u8]), ParseError> {
        parse(s.as_bytes())
    }

    #[test]
    fn parses_every_kind_of_value() {
        let (c, payload) = p("a=T,f=100,i=4294967295,z=-2147483648,H=-3,V=7;AAAA").unwrap();
        assert_eq!(c.action, b'T');
        assert_eq!(c.format, 100);
        assert_eq!(c.id, u32::MAX);
        assert_eq!(c.z, i32::MIN);
        assert_eq!((c.parent_dx, c.parent_dy), (-3, 7));
        assert_eq!(payload, b"AAAA");
    }

    #[test]
    fn empty_control_data_and_payload() {
        let (c, payload) = p(";AAAA").unwrap();
        assert_eq!(c, Command::default());
        assert_eq!(payload, b"AAAA");
        let (c, payload) = p("").unwrap();
        assert_eq!(c, Command::default());
        assert!(payload.is_empty());
        let (c, payload) = p("i=1").unwrap();
        assert_eq!(c.id, 1);
        assert!(payload.is_empty());
    }

    #[test]
    fn rejects_malformed_control_data() {
        assert_eq!(p("j=1").unwrap_err(), ParseError::UnknownKey(b'j'));
        assert_eq!(p("i1").unwrap_err(), ParseError::MissingEquals);
        assert_eq!(p("i=").unwrap_err(), ParseError::BadNumber);
        assert_eq!(p("i=x").unwrap_err(), ParseError::BadNumber);
        assert_eq!(p("i=4294967296").unwrap_err(), ParseError::BadNumber);
        assert_eq!(p("i=12345678901").unwrap_err(), ParseError::BadSeparator);
        assert_eq!(p("z=2147483648").unwrap_err(), ParseError::BadNumber);
        assert_eq!(p("a=x").unwrap_err(), ParseError::BadFlag(b'x'));
        assert_eq!(p("a=").unwrap_err(), ParseError::BadFlag(0));
        assert_eq!(p("o=g").unwrap_err(), ParseError::BadFlag(b'g'));
        assert_eq!(p("i=1:").unwrap_err(), ParseError::BadSeparator);
        // A trailing comma is fine, like in kitty.
        assert_eq!(p("i=1,").unwrap().0.id, 1);
        assert_eq!(p("i=-1").unwrap_err(), ParseError::BadNumber);
    }

    #[test]
    fn feature_query_keys_follow_kitty() {
        let q = |s: &str| supported_keys(&p(s).unwrap().0);
        assert_eq!(q("e=T,s=1,v=1,f=24,U=1"), ",e=T,f=24,s=1,v=1,U=1");
        assert_eq!(
            q("e=T,s=1,v=1,f=24,t=d,C=1,z=-3,N=1"),
            ",e=T,t=d,f=24,s=1,v=1,N=1,C=1,z=-3"
        );
        assert_eq!(q("e=d,d=F,p=2,s=1"), ",e=d,d=F,p=2");
        assert_eq!(q("e=t,f=42,s=100000"), ",e=t");
        assert_eq!(q("e=a,s=4"), ",e=a");
        assert_eq!(q("e=a,s=3,v=1,r=2,c=1,z=-1"), ",e=a,s=3,v=1,r=2,c=1,z=-1");
        assert_eq!(q("e=f,f=8,X=1,Y=255"), ",e=f,X=1,Y=255");
        assert_eq!(
            q("e=f,c=2,r=3,z=40,X=1,f=24,s=1"),
            ",e=f,f=24,s=1,c=2,r=3,z=40,X=1"
        );
        assert_eq!(q("e=Z,f=24"), "");
        assert_eq!(q("e=c,C=2,w=3"), ",e=c,w=3");
        assert_eq!(q("e=c,r=1,c=2,w=3,X=1,C=1,U=1"), ",e=c,r=1,c=2,w=3,X=1,C=1");
    }
}
