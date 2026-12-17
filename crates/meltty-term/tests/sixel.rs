//! Sixel images (`DCS P1 ; P2 ; P3 q … ST`): placement at the cursor,
//! cursor movement, scrolling, the sixel modes and hostile data, fed
//! through a `Terminal` as escape sequences.

mod common;

use std::time::Instant;

use common::{CELL_H, CELL_W, check_invariants, cursor, feed, new_term, new_term_with, replies};
use meltty_term::graphics::{ImageDraw, ImageRect};
use meltty_term::{TermConfig, TermEvent, Terminal};

/// A sixel DCS with background mode `p2` around `body`.
fn sixel(p2: u8, body: &str) -> Vec<u8> {
    format!("\x1bP0;{p2};0q{body}\x1b\\").into_bytes()
}

/// A `w × h` pixel image in register 1 (red), `h` a multiple of 6.
fn block(w: u32, h: u32) -> Vec<u8> {
    let mut body = format!("\"1;1;{w};{h}#1;2;100;0;0");
    for _ in 0..h / 6 {
        body.push_str(&format!("!{w}~-"));
    }
    sixel(0, &body)
}

fn draws(t: &mut Terminal) -> Vec<ImageDraw> {
    let mut out = Vec::new();
    t.image_draws(Instant::now(), &mut out);
    out
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> ImageRect {
    ImageRect {
        x,
        y,
        width,
        height,
    }
}

fn drain(t: &mut Terminal) -> String {
    let events: Vec<TermEvent> = t.drain_events().collect();
    replies(&events)
}

/// The RGBA pixel at `x`, `y` of the image drawn first.
fn pixel(t: &mut Terminal, x: u32, y: u32) -> [u8; 4] {
    let key = draws(t)[0].image;
    let px = t.image_pixels(key).expect("image exists");
    let i = (y * px.width + x) as usize * 4;
    px.rgba[i..i + 4].try_into().unwrap()
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

// ----- placement and cursor ------------------------------------------------------

#[test]
fn sixel_is_drawn_at_the_cursor() {
    let mut input = b"\x1b[3;4H".to_vec();
    input.extend(block(15, 12));
    let (mut t, events) = feed(20, 5, &input);
    assert!(events.is_empty());
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    let (cw, ch) = (f32::from(CELL_W), f32::from(CELL_H));
    assert_eq!(d[0].dst, rect(3.0 * cw, 2.0 * ch, 15.0, 12.0));
    assert_eq!(d[0].src, rect(0.0, 0.0, 15.0, 12.0));
    assert!(d[0].z < 0, "under the text");
    assert_eq!(pixel(&mut t, 14, 11), RED);
}

#[test]
fn cursor_ends_on_the_last_row_at_the_left_edge() {
    // 12 px: one row of 20 px cells.
    let mut input = b"\x1b[2;3H".to_vec();
    input.extend(block(4, 12));
    assert_eq!(cursor(&feed(20, 5, &input).0), (2, 1));
    // 42 px: three rows.
    let mut input = b"\x1b[2;3H".to_vec();
    input.extend(block(4, 42));
    assert_eq!(cursor(&feed(20, 5, &input).0), (2, 3));
    // Text after a newline goes below the image.
    input.extend(b"\r\nok");
    let t = feed(20, 5, &input).0;
    assert_eq!(t.grid().screen_row(4).unwrap().text(), "ok");
}

#[test]
fn image_past_the_bottom_scrolls() {
    let mut input = b"top\x1b[5;1H".to_vec();
    // 3 rows high on the last row: scrolls by 2.
    input.extend(block(6, 60));
    let (mut t, _) = feed(10, 5, &input);
    assert_eq!(cursor(&t), (0, 4));
    assert_eq!(t.grid().screen_row(0).unwrap().text(), "");
    assert_eq!(t.primary_grid().history_len(), 2);
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(0.0, 2.0 * f32::from(CELL_H), 6.0, 60.0));
}

#[test]
fn image_taller_than_the_screen_goes_into_the_scrollback() {
    // 8 rows of image on a 4-row screen.
    let (mut t, _) = feed(10, 4, &block(6, 156));
    assert_eq!(cursor(&t), (0, 3));
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    // The top 4 rows are in the scrollback: only the bottom is drawn.
    let ch = f32::from(CELL_H);
    assert_eq!(d[0].dst.y, 0.0);
    assert_eq!(d[0].dst.height, 156.0 - 4.0 * ch);
    assert_eq!(d[0].src.y, 4.0 * ch);
}

#[test]
fn image_scrolls_with_the_text() {
    let mut input = block(6, 12);
    input.extend(b"\r\n\r\n\r\n");
    let (mut t, _) = feed(10, 3, &input);
    // Scrolled by one line: the image is in the scrollback.
    assert!(draws(&mut t).is_empty());
    t.scroll_display(meltty_term::Scroll::Delta(1));
    assert_eq!(draws(&mut t)[0].dst.y, 0.0);
}

#[test]
fn imagemagick_output() {
    // `magick six.png sixel:-` of an 8×12 image: red and green halves on
    // top, blue below.
    let input = b"\x1bP0;1;0q\"1;1;8;12#0;2;100;0;0#1;2;0;100;0#2;2;0;0;100\
                  #0!4~#1!4~-#2!8~-\x1b\\";
    let (mut t, _) = feed(10, 3, input);
    let d = draws(&mut t);
    assert_eq!((d[0].src.width, d[0].src.height), (8.0, 12.0));
    assert_eq!(pixel(&mut t, 0, 0), RED);
    assert_eq!(pixel(&mut t, 7, 5), GREEN);
    assert_eq!(pixel(&mut t, 3, 11), BLUE);
    // The trailing `-` does not move the cursor further down.
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn transparent_background() {
    let (mut t, _) = feed(10, 3, &sixel(1, "\"1;1;4;6#1;2;100;0;0@"));
    assert_eq!(pixel(&mut t, 0, 0), RED);
    assert_eq!(pixel(&mut t, 3, 5), [0, 0, 0, 0]);
    let (mut t, _) = feed(10, 3, &sixel(0, "\"1;1;4;6#1;2;100;0;0@"));
    assert_eq!(pixel(&mut t, 3, 5), [0, 0, 0, 255]);
}

#[test]
fn aborted_image_shows_what_arrived() {
    // CAN cancels the DCS.
    let mut input = b"\x1bPq#1;2;100;0;0~~".to_vec();
    input.push(0x18);
    // (Below the image: text written over it would cut it.)
    input.extend(b"\nx");
    let (mut t, _) = feed(10, 3, &input);
    assert_eq!(draws(&mut t).len(), 1);
    assert_eq!(t.grid().screen_row(1).unwrap().text(), "x");
}

#[test]
fn a_new_image_over_an_old_one_replaces_it() {
    let mut input = Vec::new();
    for _ in 0..50 {
        input.extend(b"\x1b[H");
        input.extend(block(12, 24));
    }
    let mut t = new_term(10, 5);
    t.advance(&input);
    assert_eq!(t.image_stats().images, 1);
    assert_eq!(draws(&mut t).len(), 1);
}

#[test]
fn alternate_screen_has_its_own_images() {
    let mut t = new_term(10, 5);
    t.advance(&block(6, 6));
    t.advance(b"\x1b[?1049h");
    assert!(draws(&mut t).is_empty());
    t.advance(&block(6, 6));
    assert_eq!(draws(&mut t).len(), 1);
    t.advance(b"\x1b[?1049l");
    assert_eq!(draws(&mut t).len(), 1);
    assert_eq!(t.image_stats().images, 2);
}

#[test]
fn erase_display_removes_images() {
    let mut t = new_term(10, 5);
    t.advance(&block(6, 6));
    t.advance(b"\x1b[2J");
    assert!(draws(&mut t).is_empty());
}

#[test]
fn sixel_with_images_disabled_is_ignored() {
    let config = TermConfig {
        image_memory_limit: 0,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 5, config);
    t.advance(b"\x1b[2;2H");
    t.advance(&block(6, 60));
    assert!(draws(&mut t).is_empty());
    assert_eq!(cursor(&t), (1, 1));
}

// ----- erasing and writing over images -------------------------------------------------

/// A 30 × 24 pixel image at the top-left corner: 3 × 2 cells.
fn image_at_home(cols: u16, rows: u16, after: &[u8]) -> Terminal {
    let mut input = b"\x1b[H".to_vec();
    input.extend(block(30, 24));
    input.extend(after);
    feed(cols, rows, &input).0
}

#[test]
fn text_written_over_a_sixel_cuts_it_out_of_those_cells() {
    let mut t = image_at_home(10, 4, b"\x1b[1;2Hx");
    let d = draws(&mut t);
    let dst: Vec<ImageRect> = d.iter().map(|d| d.dst).collect();
    assert_eq!(
        dst,
        [
            rect(0.0, 0.0, 10.0, 20.0),
            rect(20.0, 0.0, 10.0, 20.0),
            rect(0.0, 20.0, 30.0, 4.0)
        ]
    );
    let src: Vec<ImageRect> = d.iter().map(|d| d.src).collect();
    assert_eq!(src, dst, "drawn at its own size");
}

#[test]
fn spaces_over_every_cell_remove_the_sixel() {
    // How yazi's iTerm2 driver erases an image.
    let mut t = image_at_home(10, 4, b"\x1b[1;1H   \x1b[2;1H   ");
    assert!(draws(&mut t).is_empty());
    assert_eq!(t.image_stats().images, 0);
}

#[test]
fn el_and_ech_cut_sixels() {
    let mut t = image_at_home(10, 4, b"\x1b[1;2H\x1b[K\x1b[2;1H\x1b[2X");
    let dst: Vec<ImageRect> = draws(&mut t).iter().map(|d| d.dst).collect();
    assert_eq!(
        dst,
        [rect(0.0, 0.0, 10.0, 20.0), rect(20.0, 20.0, 10.0, 4.0)]
    );
    let mut t = image_at_home(10, 4, b"\x1b[1;2H\x1b[1K\x1b[2;1H\x1b[2K");
    let dst: Vec<ImageRect> = draws(&mut t).iter().map(|d| d.dst).collect();
    assert_eq!(dst, [rect(20.0, 0.0, 10.0, 20.0)]);
}

#[test]
fn ed_below_and_above_the_cursor_cut_sixels() {
    let t = image_at_home(10, 4, b"\x1b[1;1H\x1b[J");
    assert_eq!(t.image_stats().images, 0);
    let mut t = image_at_home(10, 4, b"\x1b[2;2H\x1b[1J");
    let dst: Vec<ImageRect> = draws(&mut t).iter().map(|d| d.dst).collect();
    assert_eq!(dst, [rect(20.0, 20.0, 10.0, 4.0)]);
}

#[test]
fn an_opaque_sixel_takes_over_the_text_under_it() {
    // The cells it covers whole: 2 of 3 columns, 1 of 2 rows.
    let mut input = b"XXXXXXXX\r\nXXXXXXXX\x1b[H".to_vec();
    input.extend(block(25, 24));
    let (t, _) = feed(10, 4, &input);
    let text = |y| t.grid().screen_row(y).unwrap().text();
    assert_eq!((text(0), text(1)), ("  XXXXXX".into(), "XXXXXXXX".into()));
    // Through a transparent one the text stays.
    let mut input = b"XXXXXXXX\x1b[H".to_vec();
    input.extend(sixel(1, "#1;2;100;0;0~@"));
    let (t, _) = feed(10, 4, &input);
    assert_eq!(t.grid().screen_row(0).unwrap().text(), "XXXXXXXX");
}

#[test]
fn text_cuts_a_sixel_after_it_scrolled() {
    // On the alternate screen scrolling changes the lines images are on.
    let mut input = b"\x1b[?1049h\x1b[3;1H".to_vec();
    input.extend(block(30, 24));
    input.extend(b"\x1b[2S\x1b[1;1H   \x1b[2;1H   ");
    let (mut t, _) = feed(10, 6, &input);
    assert!(draws(&mut t).is_empty());
}

#[test]
fn cut_cells_scroll_with_a_clipped_sixel() {
    // 3 rows tall in the scroll region 1–5 of 6 rows; its second row is
    // cut at the left, then its first row scrolls out of the region.
    let mut input = b"\x1b[1;5r\x1b[H".to_vec();
    input.extend(block(30, 60));
    input.extend(b"\x1b[2;1H\x1b[X\x1b[S");
    let (mut t, _) = feed(10, 6, &input);
    let dst: Vec<ImageRect> = draws(&mut t).iter().map(|d| d.dst).collect();
    assert_eq!(
        dst,
        [rect(10.0, 0.0, 20.0, 20.0), rect(0.0, 20.0, 30.0, 20.0)]
    );
}

// ----- modes ----------------------------------------------------------------------------

#[test]
fn display_mode_draws_at_the_top_left_without_moving_the_cursor() {
    let mut input = b"\x1b[?80h\x1b[3;4H".to_vec();
    // Taller than the 3-row screen: cropped, no scrolling.
    input.extend(block(30, 72));
    let (mut t, _) = feed(10, 3, &input);
    assert_eq!(cursor(&t), (3, 2));
    assert_eq!(t.primary_grid().history_len(), 0);
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(0.0, 0.0, 30.0, 3.0 * f32::from(CELL_H)));
    assert_eq!(d[0].src.height, 60.0);
    // Scrolling does not reveal what was cropped.
    t.advance(b"\x1b[3;1H\n\n");
    assert_eq!(draws(&mut t)[0].src.height, 20.0);
}

#[test]
fn mode_8452_leaves_the_cursor_right_of_the_image() {
    let mut input = b"\x1b[?8452h\x1b[2;2H".to_vec();
    // 25 px wide = 3 columns, 2 rows high.
    input.extend(block(25, 30));
    let (t, _) = feed(10, 5, &input);
    assert_eq!(cursor(&t), (4, 2));
    // Reaching the right edge: the next line's start.
    let mut input = b"\x1b[?8452h\x1b[2;9H".to_vec();
    input.extend(block(25, 12));
    let (t, _) = feed(10, 5, &input);
    assert_eq!(cursor(&t), (0, 2));
    // On the bottom row that scrolls.
    let mut input = b"\x1b[?8452h\x1b[5;9H".to_vec();
    input.extend(block(25, 12));
    let (t, _) = feed(10, 5, &input);
    assert_eq!(cursor(&t), (0, 4));
    assert_eq!(t.primary_grid().history_len(), 1);
}

#[test]
fn shared_colour_registers_with_mode_1070_reset() {
    // Private registers (the default): register 5 is back to its default.
    let mut t = new_term(10, 5);
    t.advance(&sixel(0, "#5;2;100;0;0~"));
    t.advance(b"\x1b[2J\x1b[H");
    t.advance(&sixel(0, "#5~"));
    assert_ne!(pixel(&mut t, 0, 0), RED);
    // Shared: the second image uses the first one's colour.
    let mut t = new_term(10, 5);
    t.advance(b"\x1b[?1070l");
    t.advance(&sixel(0, "#5;2;100;0;0~"));
    t.advance(b"\x1b[2J\x1b[H");
    t.advance(&sixel(0, "#5~"));
    assert_eq!(pixel(&mut t, 0, 0), RED);
}

#[test]
fn sixel_modes_are_reported() {
    let mut t = new_term(10, 5);
    t.advance(b"\x1b[?80$p\x1b[?1070$p\x1b[?8452$p");
    assert_eq!(drain(&mut t), "\x1b[?80;2$y\x1b[?1070;1$y\x1b[?8452;2$y");
    t.advance(b"\x1b[?80h\x1b[?1070l\x1b[?8452h");
    t.advance(b"\x1b[?80$p\x1b[?1070$p\x1b[?8452$p");
    assert_eq!(drain(&mut t), "\x1b[?80;1$y\x1b[?1070;2$y\x1b[?8452;1$y");
    // A full reset restores the defaults.
    t.advance(b"\x1bc\x1b[?80$p\x1b[?1070$p\x1b[?8452$p");
    assert_eq!(drain(&mut t), "\x1b[?80;2$y\x1b[?1070;1$y\x1b[?8452;2$y");
}

#[test]
fn xtsmgraphics_colour_registers() {
    let mut t = new_term(10, 5);
    t.advance(b"\x1b[?1;1;0S\x1b[?1;4;0S");
    assert_eq!(drain(&mut t), "\x1b[?1;0;1024S\x1b[?1;0;1024S");
    t.advance(b"\x1b[?1;3;256S\x1b[?1;1S");
    assert_eq!(drain(&mut t), "\x1b[?1;0;256S\x1b[?1;0;256S");
    // Fewer registers: numbers wrap around.
    t.advance(&sixel(0, "#257;2;100;0;0#1~"));
    assert_eq!(pixel(&mut t, 0, 0), RED);
    // Out of range, then reset.
    t.advance(b"\x1b[?1;3;5000S\x1b[?1;3;0S\x1b[?1;2;0S");
    assert_eq!(drain(&mut t), "\x1b[?1;3S\x1b[?1;3S\x1b[?1;0;1024S");
}

#[test]
fn xtsmgraphics_geometry() {
    let mut t = new_term(80, 24);
    t.advance(b"\x1b[?2;1;0S\x1b[?2;4;0S\x1b[?2;3;10;10S");
    assert_eq!(
        drain(&mut t),
        format!(
            "\x1b[?2;0;{};{}S\x1b[?2;0;10000;10000S\x1b[?2;3S",
            80 * CELL_W,
            24 * CELL_H
        )
    );
    // Unknown items and actions.
    t.advance(b"\x1b[?3;1;0S\x1b[?1;9;0S\x1b[?1S");
    assert_eq!(drain(&mut t), "\x1b[?3;1S\x1b[?1;2S");
}

#[test]
fn da1_advertises_sixel_while_images_are_on() {
    let mut t = new_term(10, 5);
    t.advance(b"\x1b[c");
    assert_eq!(drain(&mut t), "\x1b[?62;4;22;52c");
    let config = TermConfig {
        image_memory_limit: 0,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 5, config);
    t.advance(b"\x1b[c");
    assert_eq!(drain(&mut t), "\x1b[?62;22;52c");
}

// ----- hostile data ---------------------------------------------------------------------

#[test]
fn huge_sizes_are_bounded() {
    let mut t = new_term(10, 5);
    t.advance(&sixel(0, "\"1;1;99999999;99999999!99999999~"));
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    assert!(d[0].src.width <= 10_000.0 && d[0].src.height <= 10_000.0);
    assert!(t.image_stats().bytes <= TermConfig::DEFAULT_IMAGE_MEMORY_LIMIT);
    check_invariants(&t);
}

#[test]
fn garbage_in_a_sixel_does_not_panic() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..50 {
        let mut t = new_term(10, 5);
        let mut input = b"\x1bPq".to_vec();
        for _ in 0..2000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            input.push((seed >> 24) as u8);
        }
        t.advance(&input);
        t.advance(b"\x1b\\");
        draws(&mut t);
        check_invariants(&t);
    }
}

#[test]
fn memory_limit_bounds_a_sixel() {
    let config = TermConfig {
        image_memory_limit: 64 * 1024,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 5, config);
    // 200 × 200 px would need 160 kB: the pixels that do not fit are dropped.
    t.advance(&block(200, 198));
    assert!(t.image_stats().bytes <= 64 * 1024);
}

/// The canvas of a sixel being received counts against the memory limit
/// and evicts images before it grows: the images, the canvas and the
/// finished image never take more than the limit together.
#[test]
fn sixel_canvas_evicts_images_before_it_grows() {
    let limit = 2 * (60 * 60 * 4 + 1024) + 1000;
    let config = TermConfig {
        image_memory_limit: limit,
        ..TermConfig::default()
    };
    let mut t = new_term_with(80, 24, config);
    t.advance(&block(60, 60));
    t.advance(&block(60, 60));
    assert_eq!(t.image_stats().images, 2);
    t.advance(b"\x1bP0;0;0q\"1;1;60;60#1!60~");
    assert_eq!(t.image_stats().images, 1, "evicted for the canvas");
    assert!(t.image_stats().bytes <= limit);
    t.advance(b"\x1b\\");
    assert_eq!(t.image_stats().images, 2);
    assert!(t.image_stats().bytes <= limit);
}
