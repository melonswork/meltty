//! iTerm2 inline images (`OSC 1337 ; File = …`, `MultipartFile` /
//! `FilePart` / `FileEnd`): the sequences iTerm2's and WezTerm's `imgcat`
//! write, sizing, cursor movement, scrolling, formats and hostile data,
//! fed through a `Terminal`.

mod common;

use std::io::Cursor;
use std::time::{Duration, Instant};

use common::{CELL_H, CELL_W, check_invariants, cursor, feed, new_term, new_term_with};
use image::codecs::gif::{GifEncoder, Repeat};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use meltty_term::graphics::{ImageDraw, ImageRect};
use meltty_term::{TermConfig, Terminal};

// ----- helpers ---------------------------------------------------------------------

fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = |i: usize| u32::from(*chunk.get(i).unwrap_or(&0));
        let n = b(0) << 16 | b(1) << 8 | b(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// A `w × h` image: red on top, blue at the bottom.
fn picture(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |_, y| Rgba(if y < h / 2 { RED } else { BLUE }))
}

fn encode(image: RgbaImage, format: ImageFormat) -> Vec<u8> {
    let image = if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(image).into_rgb8())
    } else {
        DynamicImage::ImageRgba8(image)
    };
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).expect("encodes");
    out.into_inner()
}

fn png(w: u32, h: u32) -> Vec<u8> {
    encode(picture(w, h), ImageFormat::Png)
}

/// What iTerm2's `imgcat --legacy` writes for `file` (outside tmux):
/// the whole file in one sequence, then a newline (which the tty turns
/// into CR LF).
fn imgcat_legacy(name: &str, file: &[u8], extra: &str) -> Vec<u8> {
    format!(
        "\x1b]1337;File=inline=1;size={};name={}{extra}:{}\x07\r\n",
        file.len(),
        b64(name.as_bytes()),
        b64(file)
    )
    .into_bytes()
}

/// What iTerm2's `imgcat` writes by default: the file in 200 character
/// parts (`fold -w 200`).
fn imgcat(name: &str, file: &[u8], extra: &str) -> Vec<u8> {
    let mut out = format!(
        "\x1b]1337;MultipartFile=inline=1;size={};name={}{extra}\x07",
        file.len(),
        b64(name.as_bytes())
    );
    let data = b64(file);
    for part in data.as_bytes().chunks(200) {
        out.push_str("\x1b]1337;FilePart=");
        out.push_str(std::str::from_utf8(part).unwrap());
        out.push('\x07');
    }
    out.push_str("\x1b]1337;FileEnd\x07\r\n");
    out.into_bytes()
}

/// What `wezterm imgcat` writes.
fn wezterm_imgcat(file: &[u8], extra: &str) -> Vec<u8> {
    format!(
        "\x1b]1337;File=size={};inline=1{extra}:{}\x1b\\",
        file.len(),
        b64(file)
    )
    .into_bytes()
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

/// The RGBA pixel at `x`, `y` of the image drawn first.
fn pixel(t: &mut Terminal, x: u32, y: u32) -> [u8; 4] {
    let key = draws(t)[0].image;
    let px = t.image_pixels(key).expect("image exists");
    let i = (y * px.width + x) as usize * 4;
    px.rgba[i..i + 4].try_into().unwrap()
}

fn row_text(t: &Terminal, y: usize) -> String {
    t.grid().screen_row(y).unwrap().text()
}

const CW: f32 = CELL_W as f32;
const CH: f32 = CELL_H as f32;

// ----- imgcat ----------------------------------------------------------------------

#[test]
fn imgcat_legacy_png() {
    // 35 × 50 px: 4 columns, 3 rows.
    let mut input = b"$ imgcat cat.png\r\n".to_vec();
    input.extend(imgcat_legacy("cat.png", &png(35, 50), ""));
    input.extend(b"$ ");
    let (mut t, events) = feed(20, 10, &input);
    assert!(events.is_empty());
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].dst, rect(0.0, CH, 35.0, 50.0));
    assert_eq!(d[0].src, rect(0.0, 0.0, 35.0, 50.0));
    assert!(d[0].z < 0, "under the text");
    assert_eq!(pixel(&mut t, 0, 0), RED);
    assert_eq!(pixel(&mut t, 34, 49), BLUE);
    // The prompt is on the line after the image.
    assert_eq!(row_text(&t, 4), "$");
    assert_eq!(cursor(&t), (2, 4));
}

#[test]
fn advance_until_image_stops_for_the_file_to_be_decoded() {
    let mut input = b"$ imgcat cat.png\r\n".to_vec();
    let file = imgcat_legacy("cat.png", &png(35, 50), "");
    // The sequence, up to its BEL; the CR LF after it waits.
    let end = input.len() + file.len() - 2;
    input.extend(&file);
    input.extend(b"$ ");
    let mut expected = new_term(20, 10);
    expected.advance(&input);

    let mut t = new_term(20, 10);
    let (consumed, image) = t.advance_until_image(&input);
    assert_eq!(consumed, end);
    let image = image.expect("an image to decode");
    // Nothing of the image yet, and nothing after it.
    assert!(draws(&mut t).is_empty());
    assert_eq!(cursor(&t), (0, 1));
    // Decoded without the terminal, then shown as its sequence would
    // have been.
    let shared = std::sync::Mutex::new(t);
    let decoded = std::thread::scope(|s| {
        s.spawn(|| image.decode(|room| shared.lock().unwrap().make_image_room(room)))
            .join()
            .unwrap()
    });
    let mut t = shared.into_inner().unwrap();
    t.finish_image(decoded);
    assert_eq!(cursor(&t), (4, 3));
    let (rest, none) = t.advance_until_image(&input[consumed..]);
    assert_eq!((rest, none.is_none()), (input.len() - consumed, true));
    let placed =
        |t: &mut Terminal| -> Vec<_> { draws(t).iter().map(|d| (d.src, d.dst, d.z)).collect() };
    assert_eq!(placed(&mut t), placed(&mut expected));
    assert_eq!(cursor(&t), cursor(&expected));
    assert_eq!(row_text(&t, 4), "$");
}

#[test]
fn a_resize_while_an_image_is_decoded_applies_before_it() {
    let input = imgcat_legacy("cat.png", &png(35, 50), "");
    let mut t = new_term(20, 10);
    t.advance(b"\r\n\r\n\r\nabc");
    let (consumed, image) = t.advance_until_image(&input);
    let decoded = image.unwrap().decode(|room| t.make_image_room(room));
    t.resize(common::size(10, 2));
    t.finish_image(decoded);
    t.advance(&input[consumed..]);
    check_invariants(&t);
    // Placed at the cursor as it is after the resize, scrolling.
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    assert_eq!(cursor(&t), (0, 1));
}

#[test]
fn imgcat_multipart_png() {
    // Big enough for many 200 character parts.
    let noise = |x: u32, y: u32| (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) as u8;
    let file = encode(
        RgbaImage::from_fn(64, 40, |x, y| Rgba([noise(x, y), noise(y, x), 7, 255])),
        ImageFormat::Png,
    );
    assert!(b64(&file).len() > 2000);
    let (mut t, _) = feed(20, 10, &imgcat("noise.png", &file, ""));
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].dst, rect(0.0, 0.0, 64.0, 40.0));
    assert_eq!(
        pixel(&mut t, 10, 20),
        [noise(10, 20), noise(20, 10), 7, 255]
    );
    assert_eq!(cursor(&t), (0, 2));
}

#[test]
fn imgcat_jpeg_at_half_the_width() {
    // 50% of 20 columns: 10 cells = 100 px; the 4:3 image is 75 px high.
    let file = encode(picture(64, 48), ImageFormat::Jpeg);
    let (mut t, _) = feed(20, 10, &imgcat("photo.jpg", &file, ";width=50%"));
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].dst, rect(0.0, 0.0, 100.0, 75.0));
    assert_eq!(d[0].src, rect(0.0, 0.0, 64.0, 48.0));
    let top = pixel(&mut t, 32, 2);
    assert!(top[0] > 200 && top[2] < 60, "red-ish {top:?}");
    // 4 rows, then the newline.
    assert_eq!(cursor(&t), (0, 4));
}

#[test]
fn imgcat_width_and_height_in_cells_stretched() {
    let file = png(10, 10);
    let (mut t, _) = feed(
        20,
        10,
        &imgcat_legacy("a.png", &file, ";width=6;height=2;preserveAspectRatio=0"),
    );
    assert_eq!(draws(&mut t)[0].dst, rect(0.0, 0.0, 6.0 * CW, 2.0 * CH));
    // Kept: a 40 px square in the 60 × 40 box, at its left.
    let (mut t, _) = feed(20, 10, &imgcat_legacy("a.png", &file, ";width=6;height=2"));
    assert_eq!(draws(&mut t)[0].dst, rect(0.0, 0.0, 2.0 * CH, 2.0 * CH));
}

#[test]
fn wezterm_imgcat_png() {
    let mut input = b"\x1b[2;3H".to_vec();
    input.extend(wezterm_imgcat(&png(25, 30), ""));
    let (mut t, _) = feed(20, 10, &input);
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(2.0 * CW, CH, 25.0, 30.0));
    // Bottom right of the image: 3 columns, 2 rows.
    assert_eq!(cursor(&t), (5, 2));
}

#[test]
fn wezterm_empty_first_argument() {
    let file = png(8, 8);
    let input = format!(
        "\x1b]1337;File=;size={};inline=1:{}\x1b\\",
        file.len(),
        b64(&file)
    );
    let (mut t, _) = feed(20, 10, input.as_bytes());
    assert_eq!(draws(&mut t).len(), 1);
}

#[test]
fn wezterm_do_not_move_cursor() {
    let mut input = b"\x1b[10;3H".to_vec();
    input.extend(wezterm_imgcat(&png(25, 60), ";doNotMoveCursor=1"));
    let (mut t, _) = feed(20, 10, &input);
    assert_eq!(cursor(&t), (2, 9));
    assert_eq!(t.primary_grid().history_len(), 0, "no scrolling");
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(2.0 * CW, 9.0 * CH, 25.0, CH));
}

// ----- placement -------------------------------------------------------------------

#[test]
fn image_cells_are_blanked() {
    let mut input = b"0123456789\r\n0123456789\r\n0123456789\x1b[1;3H".to_vec();
    input.extend(wezterm_imgcat(&png(30, 40), ""));
    let (t, _) = feed(10, 5, &input);
    assert_eq!(row_text(&t, 0), "01   56789");
    assert_eq!(row_text(&t, 1), "01   56789");
    assert_eq!(row_text(&t, 2), "0123456789");
    assert_eq!(cursor(&t), (5, 1));
}

#[test]
fn erasing_the_cells_removes_the_image() {
    // ECH over every row of an image, as TUIs erase previews.
    let mut input = b"\x1b[H".to_vec();
    input.extend(wezterm_imgcat(&png(30, 40), ";doNotMoveCursor=1"));
    input.extend(b"\x1b[3X\x1b[2;1H\x1b[3X");
    let (mut t, _) = feed(10, 5, &input);
    assert!(draws(&mut t).is_empty());
    assert_eq!(t.image_stats().images, 0);
}

#[test]
fn text_written_over_an_image_cuts_it() {
    let mut input = b"\x1b[H".to_vec();
    input.extend(wezterm_imgcat(&png(30, 40), ";doNotMoveCursor=1"));
    input.extend(b"ab");
    let (mut t, _) = feed(10, 5, &input);
    let d = draws(&mut t);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].dst, rect(2.0 * CW, 0.0, CW, CH));
    assert_eq!(d[1].dst.y, CH);
    assert_eq!(row_text(&t, 0), "ab");
}

#[test]
fn image_at_the_bottom_scrolls() {
    let mut input = b"top\x1b[5;1H".to_vec();
    // 3 rows high on the last row: scrolls by 2.
    input.extend(wezterm_imgcat(&png(10, 60), ""));
    let (mut t, _) = feed(10, 5, &input);
    assert_eq!(cursor(&t), (1, 4));
    assert_eq!(t.primary_grid().history_len(), 2);
    assert_eq!(draws(&mut t)[0].dst, rect(0.0, 2.0 * CH, 10.0, 60.0));
}

#[test]
fn image_scrolls_with_the_text() {
    let mut input = imgcat_legacy("a.png", &png(10, 20), "");
    input.extend(b"\r\n\r\n\r\n");
    let (mut t, _) = feed(10, 3, &input);
    assert!(draws(&mut t).is_empty(), "in the scrollback");
    t.scroll_display(meltty_term::Scroll::Delta(2));
    assert_eq!(draws(&mut t)[0].dst.y, 0.0);
}

#[test]
fn full_width_image_leaves_a_pending_wrap() {
    let (t, _) = feed(10, 5, &wezterm_imgcat(&png(100, 20), ""));
    assert_eq!(cursor(&t), (9, 0));
    // The next character goes to the next line.
    let (t, _) = feed(
        10,
        5,
        &[wezterm_imgcat(&png(100, 20), ""), b"x".to_vec()].concat(),
    );
    assert_eq!(row_text(&t, 1), "x");
}

#[test]
fn too_wide_image_shrinks_to_the_line() {
    // 400 × 200 px (40 × 10 cells) from column 5 of 20: 15 columns, and
    // 3 rows (3.75, truncated like iTerm2), so 120 × 60 px.
    let mut input = b"\x1b[1;6H".to_vec();
    input.extend(wezterm_imgcat(&png(400, 200), ""));
    let (mut t, _) = feed(20, 10, &input);
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(5.0 * CW, 0.0, 120.0, 60.0));
    assert_eq!(cursor(&t), (19, 2));
}

#[test]
fn redrawing_in_place_replaces_the_image() {
    let mut t = new_term(20, 10);
    for _ in 0..20 {
        t.advance(b"\x1b[H");
        t.advance(&wezterm_imgcat(&png(30, 30), ""));
    }
    assert_eq!(t.image_stats().images, 1);
}

#[test]
fn alternate_screen_has_its_own_images() {
    let mut t = new_term(20, 10);
    t.advance(&wezterm_imgcat(&png(8, 8), ""));
    t.advance(b"\x1b[?1049h");
    assert!(draws(&mut t).is_empty());
    t.advance(b"\x1b[?1049l");
    assert_eq!(draws(&mut t).len(), 1);
}

// ----- formats ---------------------------------------------------------------------

#[test]
fn every_format_decodes() {
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::Gif,
        ImageFormat::Bmp,
        ImageFormat::WebP,
        ImageFormat::Tiff,
    ] {
        let file = encode(picture(16, 12), format);
        let (mut t, _) = feed(20, 10, &wezterm_imgcat(&file, ""));
        let d = draws(&mut t);
        assert_eq!(d.len(), 1, "{format:?}");
        assert_eq!(d[0].src, rect(0.0, 0.0, 16.0, 12.0), "{format:?}");
        let top = pixel(&mut t, 8, 1);
        assert!(top[0] > 200 && top[2] < 60, "{format:?}: {top:?}");
        let bottom = pixel(&mut t, 8, 10);
        assert!(bottom[2] > 200 && bottom[0] < 60, "{format:?}: {bottom:?}");
    }
}

#[test]
fn animated_gif_plays() {
    let mut file = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut file);
        enc.set_repeat(Repeat::Infinite).unwrap();
        for color in [RED, BLUE] {
            let frame = image::Frame::from_parts(
                RgbaImage::from_pixel(4, 4, Rgba(color)),
                0,
                0,
                image::Delay::from_numer_denom_ms(200, 1),
            );
            enc.encode_frame(frame).unwrap();
        }
    }
    let (mut t, _) = feed(20, 10, &wezterm_imgcat(&file, ""));
    let start = Instant::now();
    let mut out = Vec::new();
    let due = t.image_draws(start, &mut out).expect("animates");
    assert!(due >= start + Duration::from_millis(150));
    assert_eq!(pixel_at(&mut t, start), RED);
    assert_eq!(pixel_at(&mut t, start + Duration::from_millis(250)), BLUE);
    assert_eq!(pixel_at(&mut t, start + Duration::from_millis(500)), RED);
}

fn pixel_at(t: &mut Terminal, now: Instant) -> [u8; 4] {
    let mut out = Vec::new();
    t.image_draws(now, &mut out);
    let px = t.image_pixels(out[0].image).unwrap();
    px.rgba[..4].try_into().unwrap()
}

// ----- ignored and hostile ----------------------------------------------------------

#[test]
fn downloads_are_ignored() {
    let file = png(8, 8);
    for input in [
        format!("\x1b]1337;File=size={}:{}\x07", file.len(), b64(&file)),
        format!("\x1b]1337;File=inline=0:{}\x07", b64(&file)),
        format!(
            "\x1b]1337;MultipartFile=inline=0\x07\x1b]1337;FilePart={}\x07\x1b]1337;FileEnd\x07",
            b64(&file)
        ),
    ] {
        let (mut t, _) = feed(20, 10, input.as_bytes());
        assert!(draws(&mut t).is_empty());
        assert_eq!(cursor(&t), (0, 0));
    }
}

#[test]
fn images_disabled() {
    let config = TermConfig {
        image_memory_limit: 0,
        ..TermConfig::default()
    };
    let mut t = new_term_with(20, 10, config);
    t.advance(&imgcat("a.png", &png(30, 30), ""));
    t.advance(&imgcat_legacy("a.png", &png(30, 30), ""));
    assert!(draws(&mut t).is_empty());
    assert_eq!(cursor(&t), (0, 2), "only the newlines moved it");
}

#[test]
fn broken_files_are_ignored() {
    let file = png(8, 8);
    let data = b64(&file);
    for input in [
        // No data, no colon, bad base64, truncated base64.
        "\x1b]1337;File=inline=1:\x07".to_string(),
        "\x1b]1337;File=inline=1\x07".to_string(),
        format!("\x1b]1337;File=inline=1:{}!!\x07", &data[..20]),
        format!("\x1b]1337;File=inline=1:{}\x07", &data[..data.len() - 7]),
        // Not an image, a truncated one, an unsupported format.
        format!("\x1b]1337;File=inline=1:{}\x07", b64(b"hello, world")),
        format!(
            "\x1b]1337;File=inline=1:{}\x07",
            b64(&file[..file.len() / 2])
        ),
        format!("\x1b]1337;File=inline=1:{}\x07", b64(b"%PDF-1.7\n")),
        // Parts without a start, an end without one.
        format!("\x1b]1337;FilePart={data}\x07\x1b]1337;FileEnd\x07"),
        // An end with a value, an unknown key.
        format!(
            "\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart={data}\x07\x1b]1337;FileEnd=x\x07"
        ),
        "\x1b]1337;Bogus=inline=1:AAAA\x07".to_string(),
    ] {
        let (mut t, _) = feed(20, 10, input.as_bytes());
        assert!(draws(&mut t).is_empty(), "{input:?}");
        check_invariants(&t);
    }
}

#[test]
fn a_bad_part_ends_the_transfer() {
    let data = b64(&png(8, 8));
    let input = format!(
        "\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart={}\x07\
         \x1b]1337;FilePart=*\x07\x1b]1337;FilePart={}\x07\x1b]1337;FileEnd\x07",
        &data[..8],
        &data[8..]
    );
    let (mut t, _) = feed(20, 10, input.as_bytes());
    assert!(draws(&mut t).is_empty());
}

#[test]
fn a_new_transfer_replaces_an_unfinished_one() {
    let data = b64(&png(8, 8));
    let input = format!(
        "\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart=AAAA\x07\
         \x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart={data}\x07\x1b]1337;FileEnd\x07"
    );
    let (mut t, _) = feed(20, 10, input.as_bytes());
    assert_eq!(draws(&mut t).len(), 1);
}

/// A multipart file being received counts against the memory limit and
/// evicts images as it grows, before it is decoded next to them.
#[test]
fn multipart_files_being_received_evict_images() {
    let limit = 2 * (8 * 8 * 4 + 1024) + 100;
    let config = TermConfig {
        image_memory_limit: limit,
        ..TermConfig::default()
    };
    let mut t = new_term_with(20, 10, config);
    t.advance(&imgcat("a.png", &png(8, 8), ""));
    t.advance(&imgcat("b.png", &png(8, 8), ""));
    assert_eq!(t.image_stats().images, 2);
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    t.advance(format!("\x1b]1337;FilePart={}\x07", "AAAA".repeat(400)).as_bytes());
    assert_eq!(t.image_stats().images, 1, "evicted for the file");
    assert!(t.image_stats().bytes <= limit);
}

#[test]
fn files_over_the_memory_limit_are_ignored() {
    let config = TermConfig {
        image_memory_limit: 4096,
        ..TermConfig::default()
    };
    // Declared too big.
    let mut t = new_term_with(20, 10, config.clone());
    t.advance(b"\x1b]1337;MultipartFile=inline=1;size=1000000\x07");
    t.advance(format!("\x1b]1337;FilePart={}\x07", b64(&png(8, 8))).as_bytes());
    t.advance(b"\x1b]1337;FileEnd\x07");
    assert!(draws(&mut t).is_empty());
    // Sent too big: the parts stop being kept.
    let mut t = new_term_with(20, 10, config.clone());
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    for _ in 0..100 {
        t.advance(format!("\x1b]1337;FilePart={}\x07", b64(&[0; 300])).as_bytes());
    }
    t.advance(b"\x1b]1337;FileEnd\x07");
    assert!(draws(&mut t).is_empty());
    // Decoding to more pixels than the limit: 64 × 64 × 4 = 16 kB.
    let mut t = new_term_with(20, 10, config);
    t.advance(&wezterm_imgcat(&png(64, 64), ""));
    assert!(draws(&mut t).is_empty());
    assert_eq!(t.image_stats().bytes, 0);
}

#[test]
fn huge_dimensions_are_refused_before_decoding() {
    // A PNG header claiming 20000 × 20000 pixels.
    let mut file = png(1, 1);
    file[16..20].copy_from_slice(&20_000u32.to_be_bytes());
    file[20..24].copy_from_slice(&20_000u32.to_be_bytes());
    let (mut t, _) = feed(20, 10, &wezterm_imgcat(&file, ""));
    assert!(draws(&mut t).is_empty());
    // A GIF whose screen is 65535 × 65535.
    let mut gif = encode(picture(2, 2), ImageFormat::Gif);
    gif[6..10].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    let (mut t, _) = feed(20, 10, &wezterm_imgcat(&gif, ""));
    assert!(draws(&mut t).is_empty());
}

#[test]
fn hostile_sizes_stay_on_the_screen() {
    for extra in [
        ";width=4294967295;height=4294967295",
        ";width=99999999999999999999px",
        ";height=100000%",
        ";width=0;height=0",
        ";width=-5;height=junk",
    ] {
        let mut t = new_term(20, 10);
        t.advance(b"\x1b[5;15H");
        t.advance(&wezterm_imgcat(&png(4, 4), extra));
        let d = draws(&mut t);
        assert!(d.len() <= 1, "{extra}");
        check_invariants(&t);
    }
}

#[test]
fn garbage_does_not_panic() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 24) as u8
    };
    let file = png(6, 6);
    for _ in 0..50 {
        let mut t = new_term(20, 10);
        // Random bytes in a file, then a valid file corrupted at random.
        let junk: Vec<u8> = (0..500).map(|_| next()).collect();
        t.advance(&wezterm_imgcat(&junk, ""));
        let mut bad = file.clone();
        for _ in 0..4 {
            let i = usize::from(next()) % bad.len();
            bad[i] = next();
        }
        t.advance(&wezterm_imgcat(&bad, ";width=50%"));
        draws(&mut t);
        check_invariants(&t);
    }
}

#[test]
fn reset_drops_an_unfinished_transfer() {
    let data = b64(&png(8, 8));
    let input = format!(
        "\x1b]1337;MultipartFile=inline=1\x07\x1bc\x1b]1337;FilePart={data}\x07\x1b]1337;FileEnd\x07"
    );
    let (mut t, _) = feed(20, 10, input.as_bytes());
    assert!(draws(&mut t).is_empty());
}

// ----- decoding outside the parse ----------------------------------------------------

#[test]
fn advance_until_image_stops_after_the_file() {
    for (name, input) in [
        ("legacy", imgcat_legacy("cat.png", &png(35, 50), "")),
        ("multipart", imgcat("cat.png", &png(35, 50), "")),
        ("wezterm", wezterm_imgcat(&png(35, 50), "")),
    ] {
        let mut t = new_term(20, 10);
        let (parsed, job) = t.advance_until_image(&input);
        let job = job.unwrap_or_else(|| panic!("{name}: stopped for the image"));
        // Right after the sequence; nothing shown yet.
        let rest = &input[parsed..];
        assert!(rest.is_empty() || rest == b"\r\n", "{name}: {rest:?}");
        assert!(draws(&mut t).is_empty(), "{name}");
        assert_eq!(cursor(&t), (0, 0), "{name}");

        let decoded = job.decode(|room| t.make_image_room(room));
        t.finish_image(decoded);
        let d = draws(&mut t);
        assert_eq!(d.len(), 1, "{name}");
        assert_eq!(d[0].dst, rect(0.0, 0.0, 35.0, 50.0), "{name}");
        // The cursor is right of the image's last row before the rest is
        // parsed.
        assert_eq!(cursor(&t), (4, 2), "{name}");
        let (parsed, job) = t.advance_until_image(rest);
        assert_eq!(parsed, rest.len(), "{name}");
        assert!(job.is_none(), "{name}");
        check_invariants(&t);
    }
}

#[test]
fn a_file_that_does_not_decode_is_dropped_when_finished() {
    let mut t = new_term(20, 10);
    let (_, job) = t.advance_until_image(&imgcat_legacy("junk", b"not an image", ""));
    let decoded = job
        .expect("stopped for the file")
        .decode(|room| t.make_image_room(room));
    t.finish_image(decoded);
    assert!(draws(&mut t).is_empty());
    assert_eq!(cursor(&t), (0, 0));
}
