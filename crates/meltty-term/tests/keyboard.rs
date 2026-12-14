//! kitty keyboard protocol flag stacks and XTMODKEYS.

mod common;

use common::*;
use meltty_input::KittyKeyboardFlags;

fn kitty(input: &[u8]) -> u8 {
    term(10, 3, input).keyboard_modes().kitty.bits()
}

#[test]
fn kitty_push_sets_flags() {
    assert_eq!(kitty(b"\x1b[>1u"), 1);
    assert_eq!(kitty(b"\x1b[>31u"), 31);
    assert_eq!(kitty(b"\x1b[>u"), 0);
}

#[test]
fn kitty_unknown_bits_are_ignored() {
    assert_eq!(kitty(b"\x1b[>255u"), 31);
}

#[test]
fn kitty_pop_restores_previous() {
    assert_eq!(kitty(b"\x1b[>1u\x1b[>3u\x1b[<u"), 1);
    assert_eq!(kitty(b"\x1b[>1u\x1b[>3u\x1b[<1u"), 1);
    assert_eq!(kitty(b"\x1b[>1u\x1b[>3u\x1b[<2u"), 0);
    assert_eq!(kitty(b"\x1b[>1u\x1b[<9u"), 0, "over-popping empties");
    assert_eq!(kitty(b"\x1b[<u"), 0, "popping an empty stack");
}

#[test]
fn kitty_set_modes() {
    assert_eq!(kitty(b"\x1b[>1u\x1b[=4u"), 4, "mode 1 is the default");
    assert_eq!(kitty(b"\x1b[>1u\x1b[=4;1u"), 4);
    assert_eq!(kitty(b"\x1b[>1u\x1b[=4;2u"), 5);
    assert_eq!(kitty(b"\x1b[>3u\x1b[=1;3u"), 2);
    assert_eq!(kitty(b"\x1b[>3u\x1b[=1;7u"), 3);
}

#[test]
fn kitty_set_does_not_push() {
    assert_eq!(kitty(b"\x1b[>1u\x1b[>2u\x1b[=8u\x1b[<u"), 1);
}

#[test]
fn kitty_query() {
    let (_, events) = feed(10, 3, b"\x1b[?u\x1b[>5u\x1b[?u");
    assert_eq!(replies(&events), "\x1b[?0u\x1b[?5u");
}

#[test]
fn kitty_stack_depth_is_bounded() {
    let mut input = Vec::new();
    for _ in 0..1000 {
        input.extend_from_slice(b"\x1b[>1u");
    }
    input.extend_from_slice(b"\x1b[>2u\x1b[<8u");
    assert_eq!(kitty(&input), 0);
}

#[test]
fn kitty_stacks_are_per_screen() {
    // Flags pushed on the primary screen do not apply on the alternate
    // screen, and come back after leaving it.
    let t = term(10, 3, b"\x1b[>1u\x1b[?1049h");
    assert_eq!(t.keyboard_modes().kitty, KittyKeyboardFlags::empty());
    let t = term(10, 3, b"\x1b[>1u\x1b[?1049h\x1b[>3u");
    assert_eq!(t.keyboard_modes().kitty.bits(), 3);
    let t = term(10, 3, b"\x1b[>1u\x1b[?1049h\x1b[>3u\x1b[?1049l");
    assert_eq!(t.keyboard_modes().kitty.bits(), 1);
    // Popping on the alternate screen does not touch the primary stack.
    let t = term(10, 3, b"\x1b[>1u\x1b[?1049h\x1b[<5u\x1b[?1049l");
    assert_eq!(t.keyboard_modes().kitty.bits(), 1);
}

#[test]
fn kitty_alt_stack_starts_empty_each_time() {
    let t = term(10, 3, b"\x1b[?1049h\x1b[>3u\x1b[?1049l\x1b[?1049h");
    assert_eq!(t.keyboard_modes().kitty.bits(), 0);
}

#[test]
fn kitty_query_reports_active_screen() {
    let (_, events) = feed(10, 3, b"\x1b[>1u\x1b[?1049h\x1b[?u\x1b[>4u\x1b[?u");
    assert_eq!(replies(&events), "\x1b[?0u\x1b[?4u");
}

#[test]
fn ris_resets_kitty_flags() {
    assert_eq!(kitty(b"\x1b[>1u\x1bc"), 0);
    assert_eq!(kitty(b"\x1b[>1u\x1bc\x1b[<u"), 0);
}

#[test]
fn scorc_is_not_confused_with_kitty() {
    // `CSI u` without parameters is SCORC; kitty sequences carry a
    // private marker.
    let t = term(10, 3, b"\x1b[2;3H\x1b[s\x1b[H\x1b[u");
    assert_eq!(cursor(&t), (2, 1));
    assert_eq!(t.keyboard_modes().kitty.bits(), 0);
}

#[test]
fn xtmodkeys() {
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m")
            .keyboard_modes()
            .modify_other_keys,
        2
    );
    assert_eq!(
        term(10, 3, b"\x1b[>4;1m")
            .keyboard_modes()
            .modify_other_keys,
        1
    );
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m\x1b[>4m")
            .keyboard_modes()
            .modify_other_keys,
        0
    );
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m\x1b[>m")
            .keyboard_modes()
            .modify_other_keys,
        0
    );
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m\x1b[>4;9m")
            .keyboard_modes()
            .modify_other_keys,
        2
    );
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m\x1b[>1;0m")
            .keyboard_modes()
            .modify_other_keys,
        2
    );
}

#[test]
fn xtmodkeys_reset() {
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m\x1b[>4n")
            .keyboard_modes()
            .modify_other_keys,
        0
    );
    assert_eq!(
        term(10, 3, b"\x1b[>4;2m\x1b[>1n")
            .keyboard_modes()
            .modify_other_keys,
        2
    );
}

#[test]
fn xtqmodkeys() {
    let (_, events) = feed(10, 3, b"\x1b[>4;1m\x1b[?4m");
    assert_eq!(replies(&events), "\x1b[>4;1m");
}

#[test]
fn sgr_is_not_xtmodkeys() {
    // `CSI 4 m` is an underline, not a key modifier resource.
    let t = term(10, 3, b"\x1b[4m");
    assert_eq!(t.keyboard_modes().modify_other_keys, 0);
}
