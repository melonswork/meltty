//! kitty text sizing protocol (OSC 66): multicell characters.
//!
//! Screens are shown with [`show`]: the top-left cell of a multicell
//! character shows its first character, its other cells `+`.

mod common;

use common::{cell, check_invariants, cursor, feed, replies, term};
use meltty_term::{Grid, Multicell, Point, SelectionRange, SelectionType, Side, Terminal};

/// The screen rows, multicell characters drawn as their first character
/// followed by `+` for every other cell, trailing spaces trimmed.
fn show(t: &Terminal) -> Vec<String> {
    show_grid(t.grid())
}

fn show_grid(g: &Grid) -> Vec<String> {
    g.screen().map(|(_, row)| show_row(row)).collect()
}

fn show_row(row: &meltty_term::Row) -> String {
    let s: String = row
        .cells()
        .iter()
        .map(|c| match c.multicell() {
            Some(m) if m.is_origin() => c.c,
            Some(_) => '+',
            None => c.c,
        })
        .collect();
    s.trim_end().to_owned()
}

/// The multicell data of the cell at `(col, row)`.
fn mc(t: &Terminal, col: usize, row: usize) -> Multicell {
    cell(t, col, row)
        .multicell()
        .unwrap_or_else(|| panic!("no multicell at ({col}, {row})"))
}

/// Every multicell cell continues its character in the cells around it:
/// to the left and right within the block, and above and below unless
/// the block is cut by the top of the stored lines or the bottom of the
/// screen.
fn check_blocks(t: &Terminal) {
    check_invariants(t);
    for g in [t.primary_grid(), t.grid()] {
        let lines: Vec<_> = g.lines().collect();
        let cols = g.cols();
        for (i, (line, row)) in lines.iter().enumerate() {
            for (x, c) in row.cells().iter().enumerate() {
                let Some(m) = c.multicell() else {
                    continue;
                };
                let at = |i: usize, x: usize| lines[i].1.cells()[x].clone();
                let same = |o: &meltty_term::Cell, dx: i64, dy: i64| {
                    c.same_multicell_char(o)
                        && o.multicell().is_some_and(|om| {
                            i64::from(om.x) == i64::from(m.x) + dx
                                && i64::from(om.y) == i64::from(m.y) + dy
                        })
                };
                assert!(usize::from(m.x) < m.cols() && usize::from(m.y) < m.rows());
                if m.x > 0 {
                    assert!(
                        x > 0 && same(&at(i, x - 1), -1, 0),
                        "line {line} col {x}: no left part"
                    );
                }
                if usize::from(m.x) + 1 < m.cols() {
                    assert!(
                        x + 1 < cols && same(&at(i, x + 1), 1, 0),
                        "line {line} col {x}: no right part"
                    );
                }
                if m.y > 0 && i > 0 {
                    assert!(
                        same(&at(i - 1, x), 0, -1),
                        "line {line} col {x}: torn above"
                    );
                }
                if usize::from(m.y) + 1 < m.rows() && i + 1 < lines.len() {
                    assert!(same(&at(i + 1, x), 0, 1), "line {line} col {x}: torn below");
                }
            }
        }
    }
}

/// `OSC 66 ; meta ; text BEL`.
fn osc66(meta: &str, text: &str) -> String {
    format!("\x1b]66;{meta};{text}\x07")
}

fn run(cols: u16, rows: u16, input: &str) -> Terminal {
    let t = term(cols, rows, input.as_bytes());
    check_blocks(&t);
    t
}

// ----- placement -------------------------------------------------------------------

#[test]
fn osc66_scale_2_makes_2x2_blocks() {
    let t = run(10, 4, &osc66("s=2", "AB"));
    assert_eq!(show(&t)[..2], ["A+B+", "++++"]);
    assert_eq!(cursor(&t), (4, 0), "the cursor stays on the first row");
    let m = mc(&t, 3, 1);
    assert_eq!((m.scale, m.width, m.x, m.y), (2, 1, 1, 1));
    assert!(!m.explicit_width);
    assert_eq!(cell(&t, 3, 1).c, 'B', "every cell has the text");
}

#[test]
fn osc66_scale_3_heading() {
    let t = run(20, 5, &format!("{}\r\n\n\nnext", osc66("s=3", "Hi")));
    assert_eq!(show(&t)[..4], ["H++i++", "++++++", "++++++", "next"]);
    assert_eq!(t.grid().screen_row(0).map(|r| r.text()), Some("Hi".into()));
    assert_eq!(
        t.grid().screen_row(1).map(|r| r.text()),
        Some(String::new())
    );
}

#[test]
fn osc66_wide_characters_are_twice_as_wide() {
    let t = run(10, 3, &osc66("s=2", "漢a"));
    assert_eq!(show(&t)[..2], ["漢+++a+", "++++++"]);
    assert_eq!(mc(&t, 0, 0).width, 2);
    assert_eq!(cursor(&t), (6, 0));
}

#[test]
fn osc66_explicit_width_holds_all_the_text() {
    let t = run(10, 2, &osc66("w=3", "abcd"));
    assert_eq!(show(&t)[0], "a++");
    assert_eq!(cell(&t, 2, 0).grapheme_tail(), "bcd");
    assert_eq!(
        t.grid().screen_row(0).map(|r| r.text()),
        Some("abcd".into())
    );
    assert!(mc(&t, 0, 0).explicit_width);
    assert_eq!(cursor(&t), (3, 0));
}

#[test]
fn osc66_scale_and_width_multiply() {
    let t = run(10, 3, &osc66("s=2:w=2", "ab"));
    assert_eq!(show(&t)[..2], ["a+++", "++++"]);
    assert_eq!(cursor(&t), (4, 0));
}

#[test]
fn osc66_fractional_scale_and_alignment() {
    let t = run(
        10,
        2,
        &(osc66("n=1:d=2:w=1", "ab") + &osc66("n=1:d=2:w=1:v=1:h=2", "c")),
    );
    assert_eq!(show(&t)[0], "ac");
    let m = mc(&t, 0, 0);
    assert_eq!((m.cols(), m.rows(), m.fraction()), (1, 1, Some((1, 2))));
    assert_eq!(m.font_scale(), 0.5);
    let m = mc(&t, 1, 0);
    assert_eq!((m.vertical_align, m.horizontal_align), (1, 2));
    let t = run(10, 3, &osc66("s=2:n=3:d=2", "x"));
    assert_eq!(mc(&t, 0, 0).fraction(), None, "n must be below d");
    assert_eq!(mc(&t, 0, 0).font_scale(), 2.0);
}

#[test]
fn osc66_text_is_split_into_clusters() {
    let t = run(20, 2, &osc66("", "e\u{301}👍🏽❤\u{FE0F}x"));
    assert_eq!(show(&t)[0], "e👍+❤+x");
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), "\u{301}");
    assert_eq!(cell(&t, 1, 0).grapheme_tail(), "\u{1F3FD}");
    assert_eq!(mc(&t, 3, 0).width, 2, "VS16 makes it wide");
    assert_eq!(
        t.grid().screen_row(0).map(|r| r.text()),
        Some("e\u{301}👍🏽❤\u{FE0F}x".into())
    );
    assert_eq!(cursor(&t), (6, 0));
}

#[test]
fn osc66_keeps_the_pen() {
    let t = run(10, 3, &format!("\x1b[1;31;44m{}", osc66("s=2", "A")));
    let c = cell(&t, 1, 1);
    assert_eq!(
        c.fg,
        meltty_term::Color::Named(meltty_term::NamedColor::Red)
    );
    assert_eq!(
        c.bg,
        meltty_term::Color::Named(meltty_term::NamedColor::Blue)
    );
    assert!(c.flags.contains(meltty_term::CellFlags::BOLD));
}

#[test]
fn osc66_st_terminator_and_semicolons_in_text() {
    let t = run(10, 2, "\x1b]66;w=2;a;b\x1b\\");
    assert_eq!(cell(&t, 0, 0).grapheme_tail(), ";b");
}

// ----- detection -------------------------------------------------------------------

#[test]
fn osc66_detection_with_cursor_position_reports() {
    // The spec's detection: CR, CPR, a space two cells wide, CPR, a space
    // in a 2×2 block, CPR. The cursor moves by two cells each time.
    let input = format!(
        "\r\x1b[6n{}\x1b[6n{}\x1b[6n",
        osc66("w=2", " "),
        osc66("s=2", " ")
    );
    let (t, events) = feed(20, 5, input.as_bytes());
    assert_eq!(replies(&events), "\x1b[1;1R\x1b[1;3R\x1b[1;5R");
    check_blocks(&t);
}

#[test]
fn osc66_detection_on_the_last_row_scrolls() {
    let input = format!("\x1b[5;1H\r\x1b[6n{}\x1b[6n", osc66("s=2", " "));
    let (_, events) = feed(20, 5, input.as_bytes());
    assert_eq!(replies(&events), "\x1b[5;1R\x1b[4;3R");
}

#[test]
fn osc66_detection_of_drawing_parts_finds_no_support() {
    // Drawing part of a character (keys x, y, c, r) is not supported: the
    // unknown key makes the command ignored, so the cursor does not move,
    // which is what the spec's detection expects of such terminals.
    let input = format!("\r\x1b[6n{}\x1b[6n", osc66("w=2:c=1", " "));
    let (t, events) = feed(20, 5, input.as_bytes());
    assert_eq!(replies(&events), "\x1b[1;1R\x1b[1;1R");
    assert_eq!(show(&t)[0], "");
}

// ----- wrapping --------------------------------------------------------------------

#[test]
fn osc66_ending_at_the_right_edge_leaves_a_pending_wrap() {
    let t = run(5, 4, &format!("abc{}", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], ["abcX+", "   ++"]);
    assert!(t.cursor().pending_wrap);
    assert_eq!(cursor(&t), (4, 0));
    // The next character wraps.
    let t = run(
        5,
        4,
        &format!("abc{}{}", osc66("s=2", "X"), osc66("s=2", "Y")),
    );
    assert_eq!(show(&t)[..3], ["abcX+", "Y+ ++", "++"]);
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn osc66_too_wide_for_the_rest_of_the_line_wraps() {
    let t = run(5, 4, &format!("abcd{}", osc66("s=2", "X")));
    assert_eq!(show(&t)[..3], ["abcd", "X+", "++"]);
    assert!(t.grid().screen_row(0).is_some_and(|r| r.is_wrapped()));
    assert_eq!(
        t.grid().screen_row(0).map(|r| r.text()),
        Some("abcd".into()),
        "the cell left behind is not text"
    );
    assert_eq!(cursor(&t), (2, 1));
}

#[test]
fn osc66_without_autowrap_moves_back_to_fit() {
    let t = run(5, 4, &format!("\x1b[?7labcd{}", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], ["abcX+", "   ++"]);
    assert_eq!(cursor(&t), (4, 0));
}

#[test]
fn osc66_larger_than_the_screen_is_discarded() {
    let t = run(8, 4, &format!("a{}b", osc66("s=3:w=3", "X")));
    assert_eq!(show(&t)[0], "ab");
    let t = run(20, 4, &format!("a{}b", osc66("s=5", "X")));
    assert_eq!(show(&t)[0], "ab");
    // Taller than the scroll region (DECSTBM homes the cursor).
    let t = run(20, 6, &format!("\x1b[2;3r{}b", osc66("s=3", "X")));
    assert_eq!(show(&t)[0], "b");
}

#[test]
fn osc66_at_the_bottom_scrolls_up() {
    let t = run(10, 3, &format!("1\r\n2\r\n3{}", osc66("s=2", "X")));
    assert_eq!(show(&t), ["2", "3X+", " ++"]);
    assert_eq!(common::history(&t), ["1"]);
    assert_eq!(cursor(&t), (3, 1));
    let t = run(10, 4, &format!("1\r\n2\r\n3\r\n4{}", osc66("s=3", "X")));
    assert_eq!(show(&t), ["3", "4X++", " +++", " +++"]);
}

#[test]
fn osc66_below_the_scroll_region_moves_up() {
    let t = run(10, 5, &format!("\x1b[1;2r\x1b[5;1Ha{}", osc66("s=2", "X")));
    assert_eq!(show(&t)[3..], [" X+", "a++"]);
    assert_eq!(cursor(&t), (3, 3));
}

// ----- overwriting -----------------------------------------------------------------

#[test]
fn text_over_the_first_cell_erases_the_character() {
    let t = run(10, 3, &format!("{}\rY", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], ["Y", ""]);
}

#[test]
fn text_over_another_cell_of_the_first_row_erases_it() {
    let t = run(10, 3, &format!("{}\x1b[1;2HY", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], [" Y", ""]);
}

#[test]
fn text_over_a_lower_row_moves_past_it() {
    let t = run(10, 3, &format!("{}\x1b[2;1Hab", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], ["X+", "++ab"]);
    assert_eq!(cursor(&t), (4, 1));
    // Also from the middle of the character, and without autowrap.
    let t = run(10, 3, &format!("{}\x1b[?7l\x1b[2;2Hab", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], ["X+", "++ab"]);
}

#[test]
fn text_over_lower_rows_to_the_end_of_the_line_wraps_without_autowrap() {
    let t = run(4, 4, &format!("{}\x1b[?7l\x1b[2;1Ha", osc66("s=2", "XY")));
    assert_eq!(show(&t)[..3], ["X+Y+", "++++", "a"]);
}

#[test]
fn ascii_runs_over_characters_take_the_slow_path() {
    let t = run(10, 3, &format!("{}\rabcdef", osc66("s=2", "XY")));
    assert_eq!(show(&t)[..2], ["abcdef", ""]);
    let t = run(10, 3, &format!("{}\x1b[2;1Habcdef", osc66("s=2", "XY")));
    assert_eq!(show(&t)[..2], ["X+Y+", "++++abcdef"]);
}

#[test]
fn wide_text_over_two_characters_erases_both() {
    let t = run(10, 3, &format!("{}\x1b[1;2H漢", osc66("s=2", "XY")));
    assert_eq!(show(&t)[..2], [" 漢", ""]);
}

#[test]
fn characters_over_characters() {
    let t = run(
        10,
        3,
        &format!("{}\r{}", osc66("s=2", "XY"), osc66("w=3", "z")),
    );
    assert_eq!(show(&t)[..2], ["z++", ""]);
    let t = run(
        10,
        4,
        &format!("{}\x1b[2;1H{}", osc66("s=2", "XY"), osc66("s=2", "z")),
    );
    assert_eq!(show(&t)[..3], ["X+Y+", "++++z+", "    ++"]);
}

#[test]
fn combining_characters_join_the_character() {
    let t = run(10, 3, &format!("{}\u{301}", osc66("s=2", "e")));
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        assert_eq!(cell(&t, x, y).grapheme_tail(), "\u{301}");
    }
    assert_eq!(
        t.grid().screen_row(0).map(|r| r.text()),
        Some("e\u{301}".into())
    );
    // After a lower row there is nothing to join: dropped.
    let t = run(10, 3, &format!("{}\x1b[2;3H\u{301}", osc66("s=2", "e")));
    assert_eq!(cell(&t, 1, 1).grapheme_tail(), "");
}

// ----- hostile input -----------------------------------------------------------------

#[test]
fn malformed_commands_are_ignored() {
    for bad in [
        "\x1b]66;q=1;x\x07",
        "\x1b]66;s=a;x\x07",
        "\x1b]66;s=2\x07",
        "\x1b]66;\x07",
        "\x1b]66;s=2;\x07",
        "\x1b]66;;\x01\x02\x07",
    ] {
        let t = run(10, 3, bad);
        assert_eq!(show(&t)[0], "", "{bad:?}");
        assert_eq!(cursor(&t), (0, 0), "{bad:?}");
    }
}

#[test]
fn long_text_is_refused() {
    let t = run(10, 3, &osc66("w=1", &"x".repeat(4097)));
    assert_eq!(show(&t)[0], "");
    let t = run(10, 3, &osc66("w=1", &"x".repeat(4096)));
    assert_eq!(show(&t)[0], "x");
    assert_eq!(
        cell(&t, 0, 0).grapheme_tail().len(),
        meltty_term::MAX_GRAPHEME_TAIL,
        "the text kept per cell is capped"
    );
    // Many cells from one command.
    let t = run(10, 3, &osc66("s=1", &"y".repeat(4096)));
    check_blocks(&t);
}

#[test]
fn largest_blocks() {
    let t = run(49, 8, &osc66("s=7:w=7", "W"));
    assert_eq!(show(&t)[6].chars().count(), 49);
    assert_eq!(cursor(&t), (48, 0));
    assert!(t.cursor().pending_wrap);
}

// ----- erasing ----------------------------------------------------------------------

/// Two 2×2 characters `XY` at the top left, the cursor at `(col, row)`
/// (1-based), then `then`.
fn xy_then(at: &str, then: &str) -> Terminal {
    run(10, 4, &format!("{}\x1b[{at}H{then}", osc66("s=2", "XY")))
}

#[test]
fn el_over_any_cell_erases_the_character() {
    assert_eq!(show(&xy_then("2;4", "\x1b[K"))[..2], ["X+", "++"]);
    assert_eq!(show(&xy_then("2;2", "\x1b[1K"))[..2], ["  Y+", "  ++"]);
    assert_eq!(show(&xy_then("1;9", "\x1b[2K"))[..2], ["", ""]);
    assert_eq!(show(&xy_then("1;6", "\x1b[K"))[..2], ["X+Y+", "++++"]);
}

#[test]
fn ech_over_any_cell_erases_the_character() {
    assert_eq!(show(&xy_then("2;2", "\x1b[X"))[..2], ["  Y+", "  ++"]);
    assert_eq!(show(&xy_then("1;2", "\x1b[2X"))[..2], ["", ""]);
    assert_eq!(show(&xy_then("1;5", "\x1b[9X"))[..2], ["X+Y+", "++++"]);
}

#[test]
fn ed_erases_characters_crossing_its_boundary() {
    // From the second row down: both characters have rows there.
    assert_eq!(show(&xy_then("2;1", "\x1b[J"))[..2], ["", ""]);
    assert_eq!(show(&xy_then("2;3", "\x1b[J"))[..2], ["X+", "++"]);
    assert_eq!(show(&xy_then("2;9", "\x1b[J"))[..2], ["X+Y+", "++++"]);
    // From the cursor on the first row.
    assert_eq!(
        show(&xy_then("1;3", "\x1b[J"))[..2],
        ["", ""],
        "X's second row is erased"
    );
    // Above and up to the cursor.
    assert_eq!(show(&xy_then("1;1", "\x1b[1J"))[..2], ["  Y+", "  ++"]);
    assert_eq!(show(&xy_then("3;1", "\x1b[1J"))[..2], ["", ""]);
    // Below the characters.
    assert_eq!(show(&xy_then("3;1", "\x1b[J"))[..2], ["X+Y+", "++++"]);
}

#[test]
fn ed2_keeps_characters_in_the_scrollback() {
    let t = xy_then("4;1", "z\x1b[2J");
    assert_eq!(show(&t), ["", "", "", ""]);
    let history = common::history(&t);
    assert_eq!(history.len(), 4);
    assert_eq!(history[0], "XY");
    check_blocks(&t);
}

#[test]
fn clearing_the_scrollback_erases_characters_continuing_into_it() {
    // Scroll the first row of the character into the scrollback.
    let t = run(
        10,
        3,
        &format!("\x1b[2;1H{}\x1b[3;1H\n\n\x1b[3J", osc66("s=2", "X")),
    );
    assert_eq!(show(&t), ["", "", ""]);
    let t = run(
        10,
        3,
        &format!("\x1b[2;1H{}\x1b[3;1H\n\n", osc66("s=2", "X")),
    );
    assert_eq!(
        show(&t)[0],
        "++",
        "kept while the scrollback has its first row"
    );
    let mut t = t;
    t.clear_scrollback();
    assert_eq!(show(&t)[0], "");
    check_blocks(&t);
}

#[test]
fn decaln_replaces_characters() {
    let t = run(
        10,
        3,
        &format!("\x1b[2;1H{}\x1b[3;1H\n\n\x1b#8", osc66("s=2", "X")),
    );
    assert_eq!(show(&t)[0], "EEEEEEEEEE");
    assert_eq!(
        common::history(&t),
        ["", ""],
        "no torn rows left in the scrollback"
    );
}

// ----- inserting and deleting characters ---------------------------------------------

#[test]
fn ich_erases_multi_row_characters_right_of_the_cursor() {
    assert_eq!(show(&xy_then("1;3", "\x1b[@"))[..2], ["X+", "++"]);
    assert_eq!(show(&xy_then("1;1", "\x1b[@"))[..2], ["", ""]);
    // Left of the cursor they stay.
    assert_eq!(show(&xy_then("1;5", "\x1b[2@"))[..2], ["X+Y+", "++++"]);
}

#[test]
fn ich_shifts_single_row_characters_and_erases_split_ones() {
    let t = run(8, 2, &format!("{}\r\x1b[2@", osc66("w=2", "ab")));
    assert_eq!(show(&t)[0], "  a+");
    assert_eq!(cell(&t, 3, 0).multicell().map(|m| m.x), Some(1));
    // Inserting in the middle splits it.
    let t = run(8, 2, &format!("{}\x1b[1;2H\x1b[@", osc66("w=2", "ab")));
    assert_eq!(show(&t)[0], "");
    // Pushed over the right edge.
    let t = run(
        8,
        2,
        &format!("\x1b[1;6H{}\x1b[1;1H\x1b[2@", osc66("w=3", "ab")),
    );
    assert_eq!(show(&t)[0], "");
}

#[test]
fn dch_shifts_single_row_characters_and_erases_split_ones() {
    let t = run(8, 2, &format!("--{}\r\x1b[2P", osc66("w=2", "ab")));
    assert_eq!(show(&t)[0], "a+");
    let t = run(8, 2, &format!("-{}\r\x1b[2P", osc66("w=2", "ab")));
    assert_eq!(show(&t)[0], "", "the deleted cells split it");
    assert_eq!(show(&xy_then("1;3", "\x1b[P"))[..2], ["X+", "++"]);
}

#[test]
fn ich_and_dch_respect_the_margins() {
    // Margins 1–6: the character straddling the right margin is split.
    let input = format!(
        "\x1b[1;5H{}\x1b[?69h\x1b[1;6s\x1b[1;1H\x1b[@",
        osc66("w=3", "ab")
    );
    assert_eq!(show(&run(10, 2, &input))[0], "");
    let input = format!(
        "\x1b[1;2H{}\x1b[?69h\x1b[1;6s\x1b[1;1H\x1b[P",
        osc66("w=2", "ab")
    );
    assert_eq!(show(&run(10, 2, &input))[0], "a+");
}

#[test]
fn insert_mode_shifts_characters() {
    let t = run(8, 2, &format!("-{}\r\x1b[4hz", osc66("w=2", "ab")));
    assert_eq!(show(&t)[0], "z-a+");
    let t = run(
        8,
        3,
        &format!("--{}\r\x1b[4h{}", osc66("w=2", "ab"), osc66("w=2", "c")),
    );
    assert_eq!(show(&t)[0], "c+--a+");
    // Multi-row characters cannot move.
    let t = run(8, 3, &format!("-{}\r\x1b[4hz", osc66("s=2", "X")));
    assert_eq!(show(&t)[..2], ["z-", ""]);
    // Like kitty, text written at a character replaces it before the
    // insertion.
    let t = run(8, 2, &format!("{}\r\x1b[4hz", osc66("w=2", "ab")));
    assert_eq!(show(&t)[0], "z");
}

// ----- scrolling ----------------------------------------------------------------------

/// A 3×3 character `X` at the top left of a 6×5 screen and `then`.
fn big_then(then: &str) -> Terminal {
    run(6, 5, &format!("{}{then}", osc66("s=3", "X")))
}

#[test]
fn scrolling_into_the_scrollback_keeps_characters() {
    let t = big_then("\x1b[2S");
    assert_eq!(show(&t), ["+++", "", "", "", ""]);
    let h = common::history(&t);
    assert_eq!(h.len(), 2);
    assert_eq!(h[0], "X", "the text is in the first row");
    let b = t.grid().multicell_block(t.grid().screen_top_line(), 1);
    let b = b.expect("block");
    assert_eq!(
        (b.top_line, b.first_row, b.rows),
        (t.grid().screen_top_line() - 2, 0, 3)
    );
    // Line feeds at the bottom too.
    let t = big_then("\x1b[5;1H\n\n");
    assert_eq!(show(&t)[0], "+++");
}

#[test]
fn scrolling_the_alternate_screen_cuts_characters_off() {
    let t = run(6, 5, &format!("\x1b[?1049h{}\x1b[2S", osc66("s=3", "X")));
    assert_eq!(show(&t)[0], "+++");
    let t = run(6, 5, &format!("\x1b[?1049h{}\x1b[3S", osc66("s=3", "X")));
    assert_eq!(show(&t)[0], "");
}

#[test]
fn scrolling_below_the_region_top_tears_characters() {
    // A character crossing the top margin.
    let t = big_then("\x1b[2;5r\x1b[S");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    // A character inside the region scrolled off its top.
    let t = run(
        6,
        5,
        &format!("\x1b[2;5r\x1b[2;1H{}\x1b[S", osc66("s=2", "X")),
    );
    assert_eq!(show(&t), ["", "", "", "", ""]);
    // Moved up whole.
    let t = run(
        6,
        5,
        &format!("\x1b[2;5r\x1b[3;1H{}\x1b[S", osc66("s=2", "X")),
    );
    assert_eq!(show(&t), ["", "X+", "++", "", ""]);
}

#[test]
fn scrolling_up_tears_characters_crossing_the_region_bottom() {
    let t = run(
        6,
        5,
        &format!("\x1b[3;1H{}\x1b[1;3r\x1b[S", osc66("s=2", "X")),
    );
    assert_eq!(show(&t), ["", "", "", "", ""]);
}

#[test]
fn scrolling_down_cuts_characters_off_the_screen_bottom() {
    let t = big_then("\x1b[3T");
    assert_eq!(show(&t), ["", "", "", "X++", "+++"]);
    // Scrolling back up again tears them: what comes in below is not
    // their missing row.
    let t = big_then("\x1b[3T\x1b[S");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    // Reverse index at the top.
    let t = big_then("\x1bM\x1bM");
    assert_eq!(show(&t), ["", "", "X++", "+++", "+++"]);
}

#[test]
fn scrolling_down_tears_characters_crossing_the_region_bottom() {
    let t = big_then("\x1b[1;4r\x1b[2T");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    let t = big_then("\x1b[1;3r\x1b[T");
    assert_eq!(show(&t), ["", "", "", "", ""]);
}

#[test]
fn scrolling_down_tears_characters_crossing_the_region_top() {
    let t = big_then("\x1b[2;5r\x1b[T");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    // From the scrollback.
    let t = big_then("\x1b[S\x1b[T");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    assert_eq!(common::history(&t), [""]);
}

#[test]
fn il_keeps_characters_cut_off_at_the_screen_bottom() {
    let t = big_then("\x1b[2L");
    assert_eq!(show(&t), ["", "", "X++", "+++", "+++"]);
    let t = big_then("\x1b[3L");
    assert_eq!(show(&t), ["", "", "", "X++", "+++"]);
}

#[test]
fn il_tears_characters_split_by_the_cursor_line_or_the_region_bottom() {
    let t = big_then("\x1b[2;1H\x1b[L");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    let t = big_then("\x1b[1;3r\x1b[L");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    let t = big_then("\x1b[1;4r\x1b[L");
    assert_eq!(
        show(&t),
        ["", "X++", "+++", "+++", ""],
        "still in the region"
    );
    // Below the character nothing changes.
    let t = big_then("\x1b[4;1H\x1b[L");
    assert_eq!(show(&t)[..3], ["X++", "+++", "+++"]);
}

#[test]
fn dl_erases_characters_intersecting_the_deleted_lines() {
    let t = big_then("\x1b[3;1H\x1b[M");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    let t = big_then("\x1b[M");
    assert_eq!(show(&t), ["", "", "", "", ""]);
    // A character below the deleted lines moves up.
    let t = run(
        6,
        5,
        &format!("\x1b[3;1H{}\x1b[1;1H\x1b[2M", osc66("s=2", "X")),
    );
    assert_eq!(show(&t), ["X+", "++", "", "", ""]);
}

#[test]
fn rectangle_scrolls_erase_characters_in_the_rectangle() {
    let input = format!(
        "{}\x1b[?69h\x1b[2;5s\x1b[S",
        osc66("s=2", "X") + &osc66("s=2", "Y")
    );
    // The margins cover part of X and all of Y.
    assert_eq!(show(&run(8, 4, &input))[..2], ["", ""]);
    let input = format!("{}\x1b[?69h\x1b[5;8s\x1b[S", osc66("s=2", "X"));
    assert_eq!(show(&run(8, 4, &input))[..2], ["X+", "++"]);
}

#[test]
fn history_limit_drops_the_top_of_characters() {
    let t = run(6, 3, &format!("{}\x1b[3;1H\n\n", osc66("s=3", "X")));
    assert_eq!(show(&t)[0], "+++");
    let mut t = common::new_term_with(
        6,
        3,
        meltty_term::TermConfig {
            scrollback_lines: 1,
            ..Default::default()
        },
    );
    t.advance(format!("{}\x1b[3;1H\n\n", osc66("s=3", "X")).as_bytes());
    assert_eq!(show(&t)[0], "+++", "the bottom rows are still drawn");
    let b = t
        .grid()
        .multicell_block(t.grid().screen_top_line(), 0)
        .expect("block");
    assert_eq!((b.first_row, b.rows), (1, 2));
    check_blocks(&t);
}

// ----- resizing ---------------------------------------------------------------------

fn resized(cols: u16, rows: u16, input: &str, new_cols: u16, new_rows: u16) -> Terminal {
    let mut t = run(cols, rows, input);
    t.resize(common::size(new_cols, new_rows));
    check_blocks(&t);
    t
}

/// Rows of the screen (as [`show`]) with a `/` after soft-wrapped ones.
fn show_wrapped(t: &Terminal) -> Vec<String> {
    t.grid()
        .screen()
        .map(|(_, row)| {
            let mut s = show_row(row);
            if row.is_wrapped() {
                s.push('/');
            }
            s
        })
        .collect()
}

#[test]
fn reflow_moves_characters_whole() {
    // "abc" then a 2×2 X then "de", narrowed so that X wraps.
    let input = format!("abc{}de\r\n\r\nnext", osc66("s=2", "X"));
    let t = resized(10, 4, &input, 4, 6);
    assert_eq!(show_wrapped(&t), ["abc/", "X+de", "++", "next/", "", ""]);
    assert_eq!(
        t.grid().screen_row(0).map(|r| r.text()),
        Some("abc".into()),
        "the cell left at the end is not text"
    );
    assert_eq!(cursor(&t), (0, 4));
    // Narrower: the text after X wraps below its lower row.
    let t = resized(10, 4, &input, 3, 7);
    assert_eq!(
        show_wrapped(&t),
        ["abc/", "X+d/", "++e", "", "nex/", "t", ""]
    );
    // And back.
    let mut t = resized(10, 4, &input, 4, 6);
    t.resize(common::size(10, 6));
    check_blocks(&t);
    assert_eq!(show_wrapped(&t)[..4], ["abcX+de", "   ++", "next", ""]);
}

#[test]
fn reflow_keeps_text_out_of_lower_rows() {
    // Text next to the lower row stays beside it when widening.
    let input = format!("{}\r\n\x1b[2Cyy", osc66("s=2", "X"));
    let t = resized(4, 3, &input, 8, 3);
    assert_eq!(show_wrapped(&t)[..2], ["X+", "++yy"]);
    // Narrowing: the second line flows around the lower row.
    let input = format!("{}ab\r\n\x1b[2Ccdef", osc66("s=2", "X"));
    let t = resized(8, 3, &input, 4, 4);
    assert_eq!(show_wrapped(&t)[..3], ["X+ab", "++cd/", "ef"]);
}

#[test]
fn reflow_tracks_the_cursor_on_characters() {
    // The cursor after a character at the right edge (pending wrap).
    let input = format!("abc{}", osc66("s=2", "X"));
    let t = resized(5, 3, &input, 8, 3);
    assert_eq!(show(&t)[..2], ["abcX+", "   ++"]);
    assert_eq!(cursor(&t), (5, 0));
    // On the lower row.
    let input = format!("ab{}\x1b[2;4H", osc66("s=2", "X"));
    let t = resized(8, 3, &input, 3, 4);
    assert_eq!(show(&t)[..3], ["ab", "X+", "++"]);
    assert_eq!(cursor(&t), (1, 2));
}

#[test]
fn reflow_drops_incomplete_and_too_wide_characters() {
    // Scrolled off the bottom: its second row is gone.
    let input = format!("\x1b[3;1H{}\x1b[1;1H\x1b[T", osc66("s=2", "X"));
    let t = run(6, 4, &input);
    assert_eq!(show(&t)[3], "X+");
    let mut t = t;
    t.resize(common::size(5, 4));
    check_blocks(&t);
    assert!(show(&t).iter().all(String::is_empty), "{:?}", show(&t));
    // Too wide for the new width.
    let t = resized(8, 3, &format!("{}z", osc66("w=4", "W")), 3, 3);
    assert_eq!(show(&t)[0], "z");
}

#[test]
fn reflow_keeps_characters_continuing_into_the_scrollback() {
    let input = format!("{}\x1b[3;1H\n\n", osc66("s=3", "X"));
    let t = resized(6, 3, &input, 4, 3);
    assert_eq!(show(&t)[0], "+++");
    let history = common::history(&t);
    assert_eq!(history[history.len() - 2..], ["X", ""]);
}

#[test]
fn reflow_copies_text_once() {
    let input = format!("ab{}", osc66("w=2", "héllo"));
    let t = resized(8, 2, &input, 3, 2);
    assert_eq!(common::screen(&t), ["ab", "héllo"]);
}

#[test]
fn resizing_without_reflow_erases_cut_characters() {
    // The alternate screen is not reflowed.
    let input = format!("\x1b[?1049h\x1b[1;4H{}", osc66("s=2", "X"));
    let t = resized(6, 4, &input, 4, 4);
    assert_eq!(show(&t)[..2], ["", ""]);
    let t = resized(6, 4, &input, 5, 4);
    assert_eq!(show(&t)[..2], ["   X+", "   ++"]);
    // Cut at the bottom.
    let input = format!("\x1b[?1049h\x1b[3;1H{}", osc66("s=2", "X"));
    let t = resized(6, 4, &input, 6, 3);
    assert_eq!(show(&t), ["", "", ""]);
}

#[test]
fn resizing_many_times_keeps_characters_consistent() {
    let mut rng = common::Rng(0x5eed);
    let input = format!(
        "{}text {}more text that wraps around{}\r\n{}end",
        osc66("s=2", "Hi"),
        osc66("s=3:w=2", "B"),
        osc66("n=1:d=2:w=1", "x"),
        osc66("s=2", "漢字")
    );
    let mut t = run(20, 8, &input);
    for _ in 0..50 {
        let cols = 1 + rng.below(30) as u16;
        let rows = 1 + rng.below(12) as u16;
        t.resize(common::size(cols, rows));
        check_blocks(&t);
    }
}

// ----- anchors through reflow -------------------------------------------------------

/// Select from `a` (left side) to `b` (right side), resize to
/// `cols` × `rows` and return the selection, relative to the screen top.
fn selection_after_resize(
    t: &mut Terminal,
    a: (u64, usize),
    b: (u64, usize),
    cols: u16,
    rows: u16,
) -> Option<((u64, usize), (u64, usize))> {
    let top = t.grid().screen_top_line();
    t.start_selection(
        SelectionType::Simple,
        Point::new(top + a.0, a.1),
        Side::Left,
    );
    t.update_selection(Point::new(top + b.0, b.1), Side::Right);
    t.resize(common::size(cols, rows));
    check_blocks(t);
    let top = t.grid().screen_top_line();
    let rel = |p: Point| (p.line - top, p.col);
    t.selection_range()
        .map(|SelectionRange { start, end, .. }| (rel(start), rel(end)))
}

#[test]
fn reflow_moves_the_selection_with_text_after_characters() {
    // "abcX+de" / "   ++": select "de"; at 4 columns it is "X+de".
    let mut t = run(10, 4, &format!("abc{}de\r\n\r\nnext", osc66("s=2", "X")));
    let sel = selection_after_resize(&mut t, (0, 5), (0, 6), 4, 6);
    assert_eq!(sel, Some(((1, 2), (1, 3))));
    assert_eq!(t.selection_text().as_deref(), Some("de"));
}

#[test]
fn reflow_moves_the_selection_with_lower_rows_of_characters() {
    // From the lower right cell of X to the "t" of "next".
    let mut t = run(10, 4, &format!("abc{}de\r\n\r\nnext", osc66("s=2", "X")));
    let sel = selection_after_resize(&mut t, (1, 4), (2, 3), 4, 6);
    assert_eq!(show(&t)[..4], ["abc", "X+de", "++", "next"]);
    assert_eq!(sel, Some(((2, 1), (3, 3))));
}

#[test]
fn reflow_keeps_the_selection_past_the_text() {
    // Past "abcdef" by one column; at 5 columns "f" is alone on its row.
    let input = format!("{}\r\n\r\nabcdef\r\n", osc66("s=2", "X"));
    let mut t = run(10, 5, &input);
    let sel = selection_after_resize(&mut t, (2, 7), (2, 7), 5, 5);
    assert_eq!(show(&t)[..4], ["X+", "++", "abcde", "f"]);
    assert_eq!(sel, Some(((3, 2), (3, 2))));
}

#[test]
fn reflow_moves_the_selection_off_dropped_characters() {
    // W is too wide for 3 columns: the selection starting on it starts
    // on the "z" after it.
    let mut t = run(8, 3, &format!("{}z", osc66("w=4", "W")));
    let sel = selection_after_resize(&mut t, (0, 1), (0, 4), 3, 3);
    assert_eq!(show(&t)[0], "z");
    assert_eq!(sel, Some(((0, 0), (0, 0))));
    assert_eq!(t.selection_text().as_deref(), Some("z"));
}

#[test]
fn reflow_moves_the_selection_with_wide_characters() {
    // "ab漢c" wraps before 漢 at 3 columns. The selection from its
    // spacer to "c" still covers 漢 (as without multicell characters).
    let input = format!("{}\r\n\r\nab漢c\r\n", osc66("s=2", "X"));
    let mut t = run(10, 5, &input);
    let sel = selection_after_resize(&mut t, (2, 3), (2, 4), 3, 5);
    assert_eq!(common::screen(&t)[2..4], ["ab", "漢c"]);
    assert_eq!(sel, Some(((3, 0), (3, 2))));
    assert_eq!(t.selection_text().as_deref(), Some("漢c"));
}

#[test]
fn reflow_keeps_command_marks_on_grids_with_characters() {
    let input = format!(
        "{}\r\n\r\n\x1b]133;A\x07$ \x1b]133;B\x07echo a long command line\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07",
        osc66("s=2", "X")
    );
    let mut t = run(10, 10, &input);
    t.resize(common::size(30, 10));
    check_blocks(&t);
    let last = t.last_command().expect("command").clone();
    let line = |p: Option<Point>| p.expect("point").line;
    assert_eq!(last.prompt.map(|p| p.col), Some(0));
    assert_eq!(last.input.map(|p| p.col), Some(2));
    assert_eq!(line(last.input), line(last.prompt));
    assert_eq!(
        t.grid().line(line(last.output)).map(|r| r.text()),
        Some("out".into())
    );
}

// ----- random input ---------------------------------------------------------------------

/// One random piece of output exercising multicell characters.
fn random_piece(rng: &mut common::Rng) -> String {
    const META: &[&str] = &[
        "",
        "s=2",
        "s=3",
        "w=2",
        "s=2:w=2",
        "s=7",
        "w=7",
        "n=1:d=2",
        "s=2:n=1:d=3:v=2:h=2",
        "s=9",
        "w=0",
        "q=1",
    ];
    const TEXT: &[&str] = &["X", "ab", "漢", "e\u{301}", "❤\u{FE0F}", " ", "", "\u{301}"];
    const CSI: &[&str] = &[
        "J", "1J", "2J", "3J", "K", "1K", "2K", "X", "3X", "@", "2@", "P", "3P", "L", "2L", "M",
        "2M", "S", "2S", "T", "2T", "H", "2;3H", "5;9H", "A", "B", "C", "4D", "2;5r", "r", "4h",
        "4l", "?7l", "?7h", "?69h", "?69l", "2;6s", "?1049h", "?1049l", "6n", "b",
    ];
    let pick = |rng: &mut common::Rng, list: &[&str]| -> String {
        list[rng.below(list.len() as u64) as usize].to_owned()
    };
    match rng.below(8) {
        0..=2 => osc66(&pick(rng, META), &pick(rng, TEXT)),
        3..=5 => format!("\x1b[{}", pick(rng, CSI)),
        6 => pick(
            rng,
            &[
                "\r", "\n", "\x1bM", "\x1bD", "\x1bE", "\x08", "\t", "\x1b#8",
            ],
        ),
        _ => pick(rng, &["hello", "漢字", "a\u{301}", "x"]),
    }
}

#[test]
fn random_input_keeps_characters_whole() {
    let mut rng = common::Rng(0x0066_7E57_51E5);
    for _ in 0..60 {
        let mut t = common::new_term_with(
            1 + rng.below(24) as u16,
            1 + rng.below(10) as u16,
            meltty_term::TermConfig {
                scrollback_lines: rng.below(20) as usize,
                ..Default::default()
            },
        );
        for _ in 0..150 {
            let piece = random_piece(&mut rng);
            t.advance(piece.as_bytes());
            if rng.below(25) == 0 {
                t.resize(common::size(rng.below(30) as u16, rng.below(12) as u16));
            }
            check_blocks(&t);
        }
    }
}

#[test]
fn random_input_split_anywhere_gives_the_same_state() {
    let mut rng = common::Rng(0x0066_5EED);
    for _ in 0..20 {
        let input: String = (0..60).map(|_| random_piece(&mut rng)).collect();
        // `feed` compares whole, byte-by-byte and chunked processing.
        let (t, _) = feed(12, 6, input.as_bytes());
        check_blocks(&t);
    }
}
