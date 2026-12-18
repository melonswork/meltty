//! SGR: colours, attributes and underline styles.

mod common;

use common::*;
use meltty_term::{CellFlags, Color, NamedColor, OwnedCell, Rgb, UnderlineStyle};

/// The first cell after printing `x` with `sgr` (the SGR parameters).
fn styled(sgr: &str) -> OwnedCell {
    let input = format!("\x1b[{sgr}mx");
    cell(&term(10, 2, input.as_bytes()), 0, 0)
}

fn flags(sgr: &str) -> CellFlags {
    styled(sgr).flags
}

#[test]
fn sgr_attributes() {
    assert_eq!(flags("1"), CellFlags::BOLD);
    assert_eq!(flags("2"), CellFlags::DIM);
    assert_eq!(flags("3"), CellFlags::ITALIC);
    assert_eq!(flags("5"), CellFlags::BLINK);
    assert_eq!(flags("6"), CellFlags::BLINK);
    assert_eq!(flags("7"), CellFlags::INVERSE);
    assert_eq!(flags("8"), CellFlags::HIDDEN);
    assert_eq!(flags("9"), CellFlags::STRIKETHROUGH);
    assert_eq!(flags("53"), CellFlags::OVERLINE);
    assert_eq!(
        flags("1;3;9"),
        CellFlags::BOLD | CellFlags::ITALIC | CellFlags::STRIKETHROUGH
    );
}

#[test]
fn sgr_attribute_resets() {
    assert_eq!(flags("1;2;22"), CellFlags::empty());
    assert_eq!(flags("3;23"), CellFlags::empty());
    assert_eq!(flags("5;25"), CellFlags::empty());
    assert_eq!(flags("7;27"), CellFlags::empty());
    assert_eq!(flags("8;28"), CellFlags::empty());
    assert_eq!(flags("9;29"), CellFlags::empty());
    assert_eq!(flags("53;55"), CellFlags::empty());
    assert_eq!(flags("1;7;0"), CellFlags::empty());
}

#[test]
fn sgr_empty_and_omitted_reset() {
    assert_eq!(styled("1;31m\x1b[").flags, CellFlags::empty());
    let c = styled("1;31m\x1b[;4");
    assert_eq!(c.flags, CellFlags::empty());
    assert_eq!(c.fg, Color::Default);
    assert_eq!(c.underline, UnderlineStyle::Single);
}

#[test]
fn sgr_underline_styles() {
    assert_eq!(styled("4").underline, UnderlineStyle::Single);
    assert_eq!(styled("21").underline, UnderlineStyle::Double);
    assert_eq!(styled("4:0").underline, UnderlineStyle::None);
    assert_eq!(styled("4:1").underline, UnderlineStyle::Single);
    assert_eq!(styled("4:2").underline, UnderlineStyle::Double);
    assert_eq!(styled("4:3").underline, UnderlineStyle::Curly);
    assert_eq!(styled("4:4").underline, UnderlineStyle::Dotted);
    assert_eq!(styled("4:5").underline, UnderlineStyle::Dashed);
    assert_eq!(styled("4:9").underline, UnderlineStyle::Single);
    assert_eq!(styled("4:3;24").underline, UnderlineStyle::None);
    assert_eq!(styled("4:3;4:0").underline, UnderlineStyle::None);
}

#[test]
fn sgr_basic_colors() {
    let c = styled("31;42");
    assert_eq!(c.fg, Color::Named(NamedColor::Red));
    assert_eq!(c.bg, Color::Named(NamedColor::Green));
    let c = styled("97;104");
    assert_eq!(c.fg, Color::Named(NamedColor::BrightWhite));
    assert_eq!(c.bg, Color::Named(NamedColor::BrightBlue));
    let c = styled("30;47");
    assert_eq!(c.fg, Color::Named(NamedColor::Black));
    assert_eq!(c.bg, Color::Named(NamedColor::White));
    let c = styled("90;100");
    assert_eq!(c.fg, Color::Named(NamedColor::BrightBlack));
    assert_eq!(c.bg, Color::Named(NamedColor::BrightBlack));
}

#[test]
fn sgr_default_colors() {
    let c = styled("31;42;39;49");
    assert_eq!(c.fg, Color::Default);
    assert_eq!(c.bg, Color::Default);
}

#[test]
fn sgr_256_colors_semicolon() {
    let c = styled("38;5;196;48;5;21");
    assert_eq!(c.fg, Color::Indexed(196));
    assert_eq!(c.bg, Color::Indexed(21));
}

#[test]
fn sgr_256_colors_colon() {
    let c = styled("38:5:196;48:5:3");
    assert_eq!(c.fg, Color::Indexed(196));
    assert_eq!(c.bg, Color::Indexed(3));
}

#[test]
fn sgr_rgb_semicolon() {
    let c = styled("38;2;255;128;0;48;2;1;2;3");
    assert_eq!(c.fg, Color::Rgb(Rgb::new(255, 128, 0)));
    assert_eq!(c.bg, Color::Rgb(Rgb::new(1, 2, 3)));
}

#[test]
fn sgr_rgb_colon_with_colour_space() {
    assert_eq!(
        styled("38:2::255:128:0").fg,
        Color::Rgb(Rgb::new(255, 128, 0))
    );
    assert_eq!(
        styled("38:2:0:255:128:0").fg,
        Color::Rgb(Rgb::new(255, 128, 0))
    );
}

#[test]
fn sgr_rgb_colon_without_colour_space() {
    assert_eq!(styled("38:2:10:20:30").fg, Color::Rgb(Rgb::new(10, 20, 30)));
    assert_eq!(styled("48:2:10:20:30").bg, Color::Rgb(Rgb::new(10, 20, 30)));
}

#[test]
fn sgr_rgb_missing_components_are_zero() {
    assert_eq!(styled("38:2::255").fg, Color::Rgb(Rgb::new(255, 0, 0)));
}

#[test]
fn sgr_extended_color_followed_by_more() {
    let c = styled("38;5;100;1;48:2::9:9:9;4");
    assert_eq!(c.fg, Color::Indexed(100));
    assert_eq!(c.bg, Color::Rgb(Rgb::new(9, 9, 9)));
    assert_eq!(c.flags, CellFlags::BOLD);
    assert_eq!(c.underline, UnderlineStyle::Single);
}

#[test]
fn sgr_malformed_extended_colors_are_ignored() {
    assert_eq!(styled("38;5").fg, Color::Default);
    assert_eq!(styled("38;2;1;2").fg, Color::Default);
    assert_eq!(styled("38;5;300").fg, Color::Default);
    assert_eq!(styled("38;2;256;0;0").fg, Color::Default);
    assert_eq!(styled("38;9;1").fg, Color::Default);
    assert_eq!(styled("38:9:1").fg, Color::Default);
    assert_eq!(styled("38").fg, Color::Default);
    // The colon form never consumes the next parameter.
    assert_eq!(styled("38:5;1").flags, CellFlags::BOLD);
}

#[test]
fn sgr_underline_color() {
    let c = styled("4:3;58:2::255:0:0");
    assert_eq!(c.underline, UnderlineStyle::Curly);
    assert_eq!(c.underline_color(), Some(Color::Rgb(Rgb::new(255, 0, 0))));
    assert_eq!(styled("58;5;9").underline_color(), Some(Color::Indexed(9)));
    assert_eq!(styled("58:5:9").underline_color(), Some(Color::Indexed(9)));
    assert_eq!(
        styled("58;2;1;2;3").underline_color(),
        Some(Color::Rgb(Rgb::new(1, 2, 3)))
    );
}

#[test]
fn sgr_underline_color_reset() {
    let c = styled("58;5;9;59");
    assert_eq!(c.underline_color(), None);
    assert!(c.extra().is_none(), "an empty extra is dropped");
    assert!(styled("58;5;9;0").extra().is_none());
}

#[test]
fn sgr_underline_color_is_shared_between_cells() {
    let t = term(10, 2, b"\x1b[58;5;9mab");
    let a = cell(&t, 0, 0);
    let b = cell(&t, 1, 0);
    let (Some(ea), Some(eb)) = (a.extra(), b.extra()) else {
        panic!("extras expected");
    };
    assert!(std::sync::Arc::ptr_eq(ea, eb));
}

#[test]
fn sgr_unknown_codes_are_ignored() {
    assert_eq!(flags("1;1234;3"), CellFlags::BOLD | CellFlags::ITALIC);
    assert_eq!(flags("1;65535"), CellFlags::BOLD);
}

#[test]
fn sgr_pen_persists_across_lines() {
    let t = term(10, 3, b"\x1b[1;31ma\r\nb\x1b[0mc");
    assert_eq!(cell(&t, 0, 1).flags, CellFlags::BOLD);
    assert_eq!(cell(&t, 0, 1).fg, Color::Named(NamedColor::Red));
    assert_eq!(cell(&t, 1, 1).flags, CellFlags::empty());
}

#[test]
fn erase_uses_background_only() {
    // Background colour erase: erased cells take the pen's background but
    // no other attributes.
    let t = term(5, 2, b"\x1b[1;4;31;44m\x1b[2K");
    let c = cell(&t, 3, 0);
    assert_eq!(c.bg, Color::Named(NamedColor::Blue));
    assert_eq!(c.fg, Color::Default);
    assert_eq!(c.flags, CellFlags::empty());
    assert_eq!(c.underline, UnderlineStyle::None);
}

#[test]
fn sgr_many_params() {
    // More than the parameter limit must not panic; what fits applies.
    let mut s = String::from("\x1b[");
    for _ in 0..100 {
        s.push_str("1;");
    }
    s.push_str("3mx");
    let t = term(5, 2, s.as_bytes());
    assert!(cell(&t, 0, 0).flags.contains(CellFlags::BOLD));
}

#[test]
fn decsc_saves_pen() {
    let t = term(10, 2, b"\x1b[1;31m\x1b7\x1b[0m\x1b8x");
    assert_eq!(cell(&t, 0, 0).flags, CellFlags::BOLD);
    assert_eq!(cell(&t, 0, 0).fg, Color::Named(NamedColor::Red));
}
