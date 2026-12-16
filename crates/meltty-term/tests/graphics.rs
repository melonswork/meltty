//! The kitty graphics protocol: transmission, answers, placement, scrolling,
//! clearing and deletion, fed through a `Terminal` as escape sequences.

mod common;

use std::time::Instant;

use common::{CELL_H, CELL_W, cursor, new_term, new_term_with, replies, size};
use meltty_term::graphics::{ImageDraw, ImageRect};
use meltty_term::{Scroll, TermConfig, TermEvent, Terminal};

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

/// The escape sequence of a graphics command.
fn gr(ctrl: &str, payload: &[u8]) -> Vec<u8> {
    format!("\x1b_G{ctrl};{}\x1b\\", b64(payload)).into_bytes()
}

/// Send a command and return the answers it produced.
fn send(t: &mut Terminal, ctrl: &str, payload: &[u8]) -> String {
    t.advance(&gr(ctrl, payload));
    drain(t)
}

fn drain(t: &mut Terminal) -> String {
    let events: Vec<TermEvent> = t.drain_events().collect();
    replies(&events)
}

/// The answer `ESC _ G body ESC \`.
fn ans(body: &str) -> String {
    format!("\x1b_G{body}\x1b\\")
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

/// `w × h` RGB pixels with distinct values.
fn rgb(w: usize, h: usize) -> Vec<u8> {
    (0..w * h * 3).map(|i| (i % 251) as u8).collect()
}

/// `w × h` RGBA pixels with distinct values.
fn rgba(w: usize, h: usize) -> Vec<u8> {
    (0..w * h * 4).map(|i| (i % 253) as u8).collect()
}

fn png(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(px).unwrap();
    writer.finish().unwrap();
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// Transmit a 1-cell (10×20) RGB image with id `id` (no answer).
fn transmit_cell(t: &mut Terminal, id: u32) {
    send(t, &format!("a=t,f=24,s=10,v=20,i={id},q=1"), &rgb(10, 20));
}

/// Transmit and place a `w × h` RGB image at the cursor, quietly.
fn put_rgb(t: &mut Terminal, ctrl: &str, w: usize, h: usize) -> String {
    send(t, &format!("a=T,f=24,s={w},v={h},{ctrl}"), &rgb(w, h))
}

fn pixels(t: &mut Terminal, d: &ImageDraw) -> Vec<u8> {
    t.image_pixels(d.image).unwrap().rgba.to_vec()
}

fn count(t: &Terminal) -> (usize, usize) {
    let s = t.image_stats();
    (s.images, s.placements)
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("meltty-graphics-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

// ----- transmission and answers ------------------------------------------------------

#[test]
fn rgb_transmission_answers_ok_and_stores_rgba() {
    let mut t = new_term(80, 24);
    let reply = send(&mut t, "a=t,f=24,s=2,v=1,i=1", &[1, 2, 3, 4, 5, 6]);
    assert_eq!(reply, ans("i=1;OK"));
    assert_eq!(count(&t), (1, 0));
    assert_eq!(send(&mut t, "a=p,i=1", &[]), ans("i=1;OK"));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), [1, 2, 3, 255, 4, 5, 6, 255]);
}

#[test]
fn rgba_is_the_default_format() {
    let mut t = new_term(80, 24);
    let px = rgba(2, 2);
    assert_eq!(send(&mut t, "a=T,s=2,v=2,i=3", &px), ans("i=3;OK"));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), px);
    let p = t.image_pixels(d[0].image).unwrap();
    assert_eq!((p.width, p.height), (2, 2));
}

#[test]
fn no_answer_without_id_or_number() {
    let mut t = new_term(80, 24);
    assert_eq!(send(&mut t, "a=T,f=24,s=1,v=1", &[1, 2, 3]), "");
    assert_eq!(count(&t), (1, 1));
    // Errors are not answered either.
    assert_eq!(send(&mut t, "a=T,f=24,s=1,v=1", &[1]), "");
}

#[test]
fn quiet_modes() {
    let mut t = new_term(80, 24);
    assert_eq!(send(&mut t, "a=t,f=24,s=1,v=1,i=1,q=1", &[1, 2, 3]), "");
    assert_eq!(
        send(&mut t, "a=t,f=24,s=1,v=1,i=2,q=1", &[1]),
        ans("i=2;ENODATA:Insufficient image data: 1 < 3")
    );
    assert_eq!(send(&mut t, "a=t,f=24,s=1,v=1,i=2,q=2", &[1]), "");
    assert_eq!(
        send(&mut t, "a=t,f=24,s=1,v=1,i=2,q=0", &[1, 2, 3]),
        ans("i=2;OK")
    );
}

#[test]
fn chunked_transmission_answers_once_complete() {
    let mut t = new_term(80, 24);
    let px = rgba(4, 4);
    assert_eq!(send(&mut t, "a=T,s=4,v=4,i=5,m=1", &px[..30]), "");
    assert_eq!(send(&mut t, "m=1", &px[30..45]), "");
    assert_eq!(count(&t), (0, 0));
    assert_eq!(send(&mut t, "m=0", &px[45..]), ans("i=5;OK"));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), px);
    assert_eq!(cursor(&t), (1, 0));
}

#[test]
fn quiet_of_the_last_chunk_wins() {
    let mut t = new_term(80, 24);
    let px = rgba(2, 2);
    assert_eq!(send(&mut t, "a=t,s=2,v=2,i=5,m=1", &px[..6]), "");
    assert_eq!(send(&mut t, "m=0,q=1", &px[6..]), "");
    assert_eq!(count(&t), (1, 0));
    assert_eq!(send(&mut t, "a=t,s=2,v=2,i=6,q=1,m=1", &px[..6]), "");
    assert_eq!(send(&mut t, "m=0", &px[6..]), "");
}

#[test]
fn chunks_cannot_exceed_the_announced_size() {
    let mut t = new_term(80, 24);
    assert_eq!(send(&mut t, "a=t,f=24,s=1,v=1,i=1,m=1", &[0; 9]), "");
    assert_eq!(send(&mut t, "m=1", &[0; 9]), ans("i=1;EFBIG:Too much data"));
    // The transmission was abandoned: the next chunk is a new command.
    assert_eq!(send(&mut t, "m=0", &[0; 3]), "");
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn compressed_rgb() {
    let mut t = new_term(80, 24);
    let px = rgb(8, 8);
    assert_eq!(
        send(&mut t, "a=T,f=24,o=z,s=8,v=8,i=1", &zlib(&px)),
        ans("i=1;OK")
    );
    let d = draws(&mut t);
    assert_eq!(
        pixels(&mut t, &d[0])[..8],
        [px[0], px[1], px[2], 255, px[3], px[4], px[5], 255]
    );
    // Wrong decompressed size.
    assert_eq!(
        send(&mut t, "a=t,f=24,o=z,s=8,v=7,i=2", &zlib(&px)),
        ans("i=2;EINVAL:Image data size post inflation does not match expected size")
    );
    assert_eq!(
        send(&mut t, "a=t,f=24,o=z,s=8,v=8,i=2", b"not zlib at all"),
        ans("i=2;EINVAL:Failed to inflate image data with error: Failed")
    );
}

#[test]
fn png_direct_and_compressed() {
    let mut t = new_term(80, 24);
    let px = rgba(3, 2);
    let data = png(3, 2, &px);
    assert_eq!(send(&mut t, "a=T,f=100,i=1", &data), ans("i=1;OK"));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), px);
    assert_eq!(d[0].dst, rect(0.0, 0.0, 3.0, 2.0));
    assert_eq!(
        send(&mut t, "a=t,f=100,o=z,i=2", &zlib(&data)),
        ans("i=2;OK")
    );
    // Chunked PNG without a size.
    let (a, b) = data.split_at(data.len() / 3 * 2 / 3 * 3);
    assert_eq!(send(&mut t, "a=t,f=100,i=3,m=1", a), "");
    assert_eq!(send(&mut t, "m=0", b), ans("i=3;OK"));
}

#[test]
fn advance_until_image_stops_for_a_transmission_to_be_decoded() {
    let mut t = new_term(80, 24);
    let px = rgba(25, 30);
    let mut input = b"ab".to_vec();
    input.extend(gr("a=T,f=100,i=7", &png(25, 30, &px)));
    let end = input.len();
    input.extend(gr("a=q,f=24,s=1,v=1,i=9", &rgb(1, 1)));
    input.extend(b"cd");

    let (consumed, image) = t.advance_until_image(&input);
    assert_eq!(consumed, end);
    let image = image.expect("a transmission to decode");
    // Neither the image nor its answer yet, and nothing after it.
    assert_eq!((count(&t), drain(&mut t)), ((0, 0), String::new()));
    assert_eq!(cursor(&t), (2, 0));
    // Decoded on another thread, which takes the terminal's lock only to
    // make room for the pixels.
    let shared = std::sync::Mutex::new(t);
    let decoded = std::thread::scope(|s| {
        s.spawn(|| image.decode(|room| shared.lock().unwrap().make_image_room(room)))
            .join()
            .unwrap()
    });
    let mut t = shared.into_inner().unwrap();
    t.finish_image(decoded);
    assert_eq!(drain(&mut t), ans("i=7;OK"));
    assert_eq!(count(&t), (1, 1));
    // 3 columns, 2 rows: the cursor moves past it.
    assert_eq!(cursor(&t), (5, 1));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), px);
    // The query after it is not stored: no image to decode.
    let (rest, image) = t.advance_until_image(&input[consumed..]);
    assert_eq!(rest, input.len() - consumed - 2);
    let decoded = image
        .expect("the query's data")
        .decode(|room| t.make_image_room(room));
    t.finish_image(decoded);
    assert_eq!(drain(&mut t), ans("i=9;OK"));
    t.advance(&input[input.len() - 2..]);
    assert_eq!(count(&t), (1, 1));
    assert_eq!(cursor(&t), (7, 1));
}

#[test]
fn bad_png_is_reported() {
    let mut t = new_term(80, 24);
    let data = png(4, 4, &rgba(4, 4));
    let reply = send(&mut t, "a=t,f=100,i=1", &data[..data.len() - 20]);
    assert!(reply.starts_with("\x1b_Gi=1;EBADPNG:"), "{reply:?}");
    let reply = send(&mut t, "a=t,f=100,i=1", b"GIF89a");
    assert!(reply.starts_with("\x1b_Gi=1;EBADPNG:"), "{reply:?}");
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn invalid_keys_are_errors() {
    let mut t = new_term(80, 24);
    assert_eq!(
        send(&mut t, "a=t,f=24,s=0,v=1,i=1", &[]),
        ans("i=1;EINVAL:Zero width/height not allowed")
    );
    assert_eq!(
        send(&mut t, "a=t,f=24,s=10001,v=1,i=1", &[]),
        ans("i=1;EINVAL:Image too large, width or height greater than 10000")
    );
    assert_eq!(
        send(&mut t, "a=t,f=7,s=1,v=1,i=1", &[]),
        ans("i=1;EINVAL:Unknown image format: 7")
    );
    assert_eq!(
        send(&mut t, "a=t,f=24,s=1,v=1,i=1,I=2", &[1, 2, 3]),
        ans("i=1,I=2;EINVAL:Must not specify both image id and image number")
    );
}

#[test]
fn malformed_commands_are_ignored() {
    let mut t = new_term(80, 24);
    for bad in [
        &b"\x1b_Gi=1,j=2;AAAA\x1b\\"[..],
        b"\x1b_Gi=x;AAAA\x1b\\",
        b"\x1b_Ga=Z,i=1;AAAA\x1b\\",
        b"\x1b_Gi=99999999999;AAAA\x1b\\",
        b"\x1b_Gi=1,f=24,s=1,v=1;!!!!\x1b\\",
        b"\x1b_Gi=1,f=24,s=1,v=1;A\x1b\\",
        b"\x1b_G\x1b\\",
        b"\x1b_\x1b\\",
        b"\x1b_Gi\x1b\\",
    ] {
        t.advance(bad);
        assert_eq!(drain(&mut t), "", "{:?}", String::from_utf8_lossy(bad));
    }
    assert_eq!(count(&t), (0, 0));
    assert_eq!(t.grid().screen_row(0).unwrap().text(), "");
}

#[test]
fn image_numbers_get_free_ids_and_address_the_newest() {
    let mut t = new_term(80, 24);
    transmit_cell(&mut t, 1);
    assert_eq!(
        send(&mut t, "a=t,f=24,s=1,v=1,I=7", &[1, 1, 1]),
        ans("i=2,I=7;OK")
    );
    assert_eq!(
        send(&mut t, "a=t,f=24,s=1,v=1,I=7", &[2, 2, 2]),
        ans("i=3,I=7;OK")
    );
    assert_eq!(send(&mut t, "a=p,I=7", &[]), ans("i=3,I=7;OK"));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), [2, 2, 2, 255]);
    assert_eq!(
        send(&mut t, "a=p,I=8", &[]),
        ans("I=8;ENOENT:Put command refers to non-existent image with id: 0 and number: 8")
    );
}

#[test]
fn retransmitting_an_id_replaces_the_image_and_its_placements() {
    let mut t = new_term(80, 24);
    put_rgb(&mut t, "i=1,q=2", 1, 1);
    assert_eq!(count(&t), (1, 1));
    send(&mut t, "a=t,f=24,s=1,v=1,i=1", &[9, 9, 9]);
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn query_checks_without_storing() {
    let mut t = new_term(80, 24);
    assert_eq!(
        send(&mut t, "a=q,i=31,f=24,s=1,v=1", &[1, 2, 3]),
        ans("i=31;OK")
    );
    assert_eq!(count(&t), (0, 0));
    assert_eq!(
        send(&mut t, "a=q,i=31,f=24,s=2,v=1", &[1, 2, 3]),
        ans("i=31;ENODATA:Insufficient image data: 3 < 6")
    );
    assert_eq!(send(&mut t, "a=q,f=24,s=1,v=1", &[1, 2, 3]), "");
    // Indexed formats are supported.
    assert_eq!(send(&mut t, "a=q,i=1,f=8,s=1,v=1", &[3]), ans("i=1;OK"));
    // Querying does not disturb an existing image with that id.
    transmit_cell(&mut t, 31);
    send(&mut t, "a=q,i=31,f=24,s=1,v=1", &[1, 2, 3]);
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn feature_queries() {
    let mut t = new_term(80, 24);
    assert_eq!(
        send(&mut t, "a=q,i=31,e=T,s=1,v=1,f=24,U=1", &[]),
        ans("i=31,e=T,f=24,s=1,v=1,U=1;OK")
    );
    assert_eq!(
        send(&mut t, "a=q,i=31,e=T,s=1,v=1,f=24,t=d,C=1,z=-3,N=1", &[]),
        ans("i=31,e=T,t=d,f=24,s=1,v=1,N=1,C=1,z=-3;OK")
    );
    assert_eq!(
        send(&mut t, "a=q,i=31,e=d,d=F,p=2,s=1", &[]),
        ans("i=31,e=d,d=F,p=2;OK")
    );
    assert_eq!(
        send(&mut t, "a=q,i=31,e=t,f=42,s=100000", &[]),
        ans("i=31,e=t;OK")
    );
    assert_eq!(
        send(&mut t, "a=q,i=31,e=a,s=1", &[]),
        ans("i=31,e=a,s=1;OK")
    );
    assert_eq!(send(&mut t, "a=q,i=31,e=Z", &[]), ans("i=31;OK"));
    assert_eq!(send(&mut t, "a=q,i=31,e=T,q=1", &[]), "");
}

#[test]
fn feature_query_does_not_disturb_a_chunked_transmission() {
    let mut t = new_term(80, 24);
    let px = rgba(2, 2);
    assert_eq!(send(&mut t, "a=t,s=2,v=2,i=4,m=1", &px[..6]), "");
    assert_eq!(send(&mut t, "a=q,i=31,e=t", &[]), ans("i=31,e=t;OK"));
    assert_eq!(send(&mut t, "m=0", &px[6..]), ans("i=4;OK"));
}

#[test]
fn images_off_when_the_limit_is_zero() {
    let config = TermConfig {
        image_memory_limit: 0,
        ..TermConfig::default()
    };
    let mut t = new_term_with(80, 24, config);
    assert_eq!(send(&mut t, "a=T,f=24,s=1,v=1,i=1", &[1, 2, 3]), "");
    assert_eq!(count(&t), (0, 0));
    assert_eq!(cursor(&t), (0, 0));
}

// ----- files and shared memory ----------------------------------------------------------

#[test]
fn file_transmission() {
    let mut t = new_term(80, 24);
    let path = scratch("rgb-file");
    let mut data = vec![7u8; 5];
    data.extend_from_slice(&rgb(2, 1));
    std::fs::write(&path, &data).unwrap();
    let name = path.to_str().unwrap().as_bytes();
    assert_eq!(
        send(&mut t, "a=T,t=f,f=24,s=2,v=1,i=1,O=5,S=6", name),
        ans("i=1;OK")
    );
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), [0, 1, 2, 255, 3, 4, 5, 255]);
    // Regular files are not deleted.
    assert!(path.exists());
    // Too little data in the file: the generic file error.
    assert_eq!(
        send(&mut t, "a=t,t=f,f=24,s=2,v=2,i=2", name),
        ans("i=2;EBADF:Failed to read image file")
    );
}

#[test]
fn file_errors_are_all_alike() {
    let mut t = new_term(80, 24);
    let dir = scratch("");
    let fifo = scratch("fifo");
    let _ = std::fs::remove_file(&fifo);
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    for name in [
        "/nonexistent/x.rgb",
        "/dev/zero",
        "/dev/urandom",
        "/proc/self/mem",
        "/sys/power/state",
        "relative.rgb",
        dir.to_str().unwrap(),
        fifo.to_str().unwrap(),
    ] {
        assert_eq!(
            send(&mut t, "a=t,t=f,f=24,s=1,v=1,i=1", name.as_bytes()),
            ans("i=1;EBADF:Failed to read image file"),
            "{name}"
        );
    }
    let long = format!("/tmp/{}", "x".repeat(3000));
    assert_eq!(
        send(&mut t, "a=t,t=f,f=24,s=1,v=1,i=1", long.as_bytes()),
        ans("i=1;EINVAL:Filename too long")
    );
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn temporary_files_are_deleted() {
    let mut t = new_term(80, 24);
    let path = scratch("tty-graphics-protocol-it.rgb");
    std::fs::write(&path, rgb(1, 1)).unwrap();
    let name = path.to_str().unwrap().as_bytes();
    assert_eq!(
        send(&mut t, "a=t,t=t,f=24,s=1,v=1,i=1", name),
        ans("i=1;OK")
    );
    assert!(!path.exists());
    // Without the marker in the name the file stays.
    let kept = scratch("kept.rgb");
    std::fs::write(&kept, rgb(1, 1)).unwrap();
    let name = kept.to_str().unwrap().as_bytes();
    assert_eq!(
        send(&mut t, "a=t,t=t,f=24,s=1,v=1,i=2", name),
        ans("i=2;OK")
    );
    assert!(kept.exists());
}

#[test]
fn refused_transmissions_delete_their_temporary_files() {
    // Room for one small image: a 100 × 100 one is refused before its
    // file is read.
    let mut t = small_quota(1);
    let temp = scratch("tty-graphics-protocol-refused.rgba");
    std::fs::write(&temp, rgba(100, 100)).unwrap();
    let name = temp.to_str().unwrap().as_bytes();
    let reply = send(&mut t, "a=T,t=t,f=32,s=100,v=100,i=1", name);
    assert!(reply.contains("ENOSPC"), "{reply:?}");
    assert!(!temp.exists());
    // Too large for the protocol.
    std::fs::write(&temp, rgba(1, 1)).unwrap();
    let reply = send(&mut t, "a=T,t=t,f=32,s=20000,v=1,i=2", name);
    assert!(reply.contains("EINVAL"), "{reply:?}");
    assert!(!temp.exists());
    // A file sent by path is the client's own.
    let kept = scratch("tty-graphics-protocol-by-path.rgba");
    std::fs::write(&kept, rgba(100, 100)).unwrap();
    let name = kept.to_str().unwrap().as_bytes();
    let reply = send(&mut t, "a=T,t=f,f=32,s=100,v=100,i=3", name);
    assert!(reply.contains("ENOSPC"), "{reply:?}");
    assert!(kept.exists());
    // Shared memory is unlinked: sent again, it is not there.
    let shm = format!("/meltty-it-refused-{}", std::process::id());
    shared_memory(&shm, &rgba(100, 100));
    let reply = send(&mut t, "a=T,t=s,f=32,s=100,v=100,i=4", shm.as_bytes());
    assert!(reply.contains("ENOSPC"), "{reply:?}");
    assert_eq!(
        send(&mut t, "a=t,t=s,f=32,s=1,v=1,i=5", shm.as_bytes()),
        ans("i=5;EBADF:Failed to read image file")
    );
}

#[test]
fn png_file() {
    let mut t = new_term(80, 24);
    let path = scratch("image.png");
    let px = rgba(5, 3);
    std::fs::write(&path, png(5, 3, &px)).unwrap();
    let name = path.to_str().unwrap().as_bytes();
    assert_eq!(send(&mut t, "a=T,t=f,f=100,i=1", name), ans("i=1;OK"));
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0]), px);
}

/// A new POSIX shared memory object `name` holding `data`.
fn shared_memory(name: &str, data: &[u8]) {
    let c = std::ffi::CString::new(name).unwrap();
    // SAFETY: plain FFI calls on a valid name; the descriptor and mapping
    // are released before the block ends.
    unsafe {
        let fd = libc::shm_open(
            c.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            0o600 as libc::c_uint,
        );
        assert!(fd >= 0);
        assert_eq!(libc::ftruncate(fd, data.len() as libc::off_t), 0);
        let addr = libc::mmap(
            std::ptr::null_mut(),
            data.len(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        );
        assert_ne!(addr, libc::MAP_FAILED);
        std::ptr::copy_nonoverlapping(data.as_ptr(), addr.cast::<u8>(), data.len());
        libc::munmap(addr, data.len());
        libc::close(fd);
    }
}

#[test]
fn shared_memory_transmission() {
    let mut t = new_term(80, 24);
    let name = format!("/meltty-it-{}", std::process::id());
    shared_memory(&name, &rgb(2, 2));
    assert_eq!(
        send(&mut t, "a=T,t=s,f=24,s=2,v=2,i=1", name.as_bytes()),
        ans("i=1;OK")
    );
    let d = draws(&mut t);
    assert_eq!(pixels(&mut t, &d[0])[..4], [0, 1, 2, 255]);
    // Unlinked: a second read fails.
    assert_eq!(
        send(&mut t, "a=t,t=s,f=24,s=2,v=2,i=2", name.as_bytes()),
        ans("i=2;EBADF:Failed to read image file")
    );
}

// ----- quota -------------------------------------------------------------------------------

fn small_quota(images: usize) -> Terminal {
    // A 10×20 RGB cell image costs 800 bytes of pixels plus overhead.
    let config = TermConfig {
        image_memory_limit: images * (10 * 20 * 4 + 1024),
        ..TermConfig::default()
    };
    new_term_with(80, 24, config)
}

fn exists(t: &mut Terminal, id: u32) -> bool {
    let reply = send(t, &format!("a=p,i={id},C=1"), &[]);
    let ok = reply == ans(&format!("i={id};OK"));
    send(t, &format!("a=d,d=i,i={id}"), &[]);
    ok
}

#[test]
fn quota_evicts_the_least_recently_used() {
    let mut t = small_quota(2);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    put_rgb(&mut t, "i=2,q=2", 10, 20);
    put_rgb(&mut t, "i=3,q=2", 10, 20);
    assert_eq!(count(&t).0, 2);
    assert!(t.image_stats().bytes <= 2 * (800 + 1024));
    assert!(!exists(&mut t, 1));
}

#[test]
fn quota_evicts_transient_images_first() {
    let mut t = small_quota(2);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    put_rgb(&mut t, "i=2,N=1,q=2", 10, 20);
    put_rgb(&mut t, "i=3,q=2", 10, 20);
    assert_eq!(count(&t).0, 2);
    assert!(!exists(&mut t, 2));
}

#[test]
fn quota_evicts_images_without_visible_placements_first() {
    let mut t = small_quota(2);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    transmit_cell(&mut t, 2);
    draws(&mut t);
    put_rgb(&mut t, "i=3,q=2", 10, 20);
    assert_eq!(count(&t).0, 2);
    assert!(!exists(&mut t, 2), "the unplaced image goes first");
}

#[test]
fn image_larger_than_the_quota_is_refused() {
    let mut t = small_quota(1);
    assert_eq!(
        send(&mut t, "a=t,f=32,s=100,v=100,i=1", &[]),
        ans("i=1;ENOSPC:Image larger than the image memory limit")
    );
    let mut t = new_term(80, 24);
    // 10000×10000 RGBA is 400 MB, over the default 320 MiB.
    assert_eq!(
        send(&mut t, "a=t,f=32,s=10000,v=10000,i=1,m=1", &[0; 30]),
        ans("i=1;ENOSPC:Image larger than the image memory limit")
    );
}

/// Data still being received counts against the quota: a chunked
/// transmission evicts images as it grows, not only once it is decoded
/// and stored next to them.
#[test]
fn quota_charges_transmissions_in_progress() {
    let mut t = small_quota(2);
    let limit = 2 * (800 + 1024);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    put_rgb(&mut t, "i=2,q=2", 10, 20);
    let data = rgb(10, 20);
    send(&mut t, "a=t,f=24,s=10,v=20,i=3,m=1,q=2", &data[..300]);
    assert_eq!(count(&t).0, 1, "the least recently used went first");
    assert!(t.image_stats().bytes <= limit);
    send(&mut t, "m=0,q=2", &data[300..]);
    assert_eq!(count(&t).0, 2);
    assert!(t.image_stats().bytes <= limit);
    assert!(!exists(&mut t, 1));
    assert!(exists(&mut t, 2));
    assert!(exists(&mut t, 3));
}

/// Image data being received cannot be evicted: a transmission that does
/// not fit next to the data of others in progress fails.
#[test]
fn transmissions_in_progress_share_the_quota() {
    let mut t = small_quota(2);
    let limit = 2 * (800 + 1024);
    let data = rgb(30, 30);
    // An unfinished iTerm2 file holding 1203 × 3 bytes.
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    t.advance(format!("\x1b]1337;FilePart={}\x07", "AAAA".repeat(1200)).as_bytes());
    assert!(t.image_stats().bytes > 3000);
    assert_eq!(
        send(&mut t, "a=t,f=24,s=10,v=20,i=1,m=1", &data[..600]),
        ans("i=1;ENOSPC:Image data larger than the image memory left")
    );
    assert!(t.image_stats().bytes <= limit);
    assert_eq!(count(&t).0, 0);
}

/// Decoded pixels are made room for before they are decoded: an image
/// that cannot fit next to the data being received is refused, not
/// stored and evicted at once.
#[test]
fn pixels_that_cannot_fit_are_refused_before_decoding() {
    let mut t = small_quota(2);
    // An unfinished iTerm2 file holding 801 × 3 bytes of the 3648.
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    t.advance(format!("\x1b]1337;FilePart={}\x07", "AAAA".repeat(800)).as_bytes());
    // A small PNG of 20 × 20 px: 1600 bytes of pixels.
    let data = png(20, 20, &[0; 20 * 20 * 4]);
    assert!(data.len() < 200);
    assert_eq!(
        send(&mut t, "a=t,f=100,i=1", &data),
        ans("i=1;ENOSPC:Image larger than the image memory left")
    );
    assert_eq!(count(&t).0, 0);
    // Without the file it fits.
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    assert_eq!(send(&mut t, "a=t,f=100,i=1", &data), ans("i=1;OK"));
    assert_eq!(count(&t).0, 1);
}

/// Decoding without the terminal makes room for the pixels through
/// the terminal too: an image that cannot fit is refused before it is
/// decoded.
#[test]
fn pixels_decoded_without_the_terminal_are_made_room_for() {
    let mut t = small_quota(2);
    // As in pixels_that_cannot_fit_are_refused_before_decoding.
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    t.advance(format!("\x1b]1337;FilePart={}\x07", "AAAA".repeat(800)).as_bytes());
    let data = png(20, 20, &[0; 20 * 20 * 4]);
    let decode = |t: &mut Terminal| {
        let (_, image) = t.advance_until_image(&gr("a=t,f=100,i=1", &data));
        let mut asked = 0;
        let decoded = image.expect("a transmission").decode(|room| {
            asked += 1;
            t.make_image_room(room)
        });
        t.finish_image(decoded);
        assert_eq!(asked, 1);
        drain(t)
    };
    assert_eq!(
        decode(&mut t),
        ans("i=1;ENOSPC:Image larger than the image memory left")
    );
    assert_eq!(count(&t).0, 0);
    t.advance(b"\x1b]1337;MultipartFile=inline=1\x07");
    assert_eq!(decode(&mut t), ans("i=1;OK"));
    assert_eq!(count(&t).0, 1);
}

#[test]
fn lowering_the_limit_evicts() {
    let mut t = new_term(80, 24);
    for id in 1..=4 {
        put_rgb(&mut t, &format!("i={id},q=2"), 10, 20);
    }
    let config = TermConfig {
        image_memory_limit: 2 * (800 + 1024),
        ..TermConfig::default()
    };
    t.set_config(config);
    assert_eq!(count(&t).0, 2);
    t.set_config(TermConfig {
        image_memory_limit: 0,
        ..TermConfig::default()
    });
    assert_eq!(count(&t), (0, 0));
}

// ----- placement ---------------------------------------------------------------------------

#[test]
fn put_moves_the_cursor_past_the_image() {
    let mut t = new_term(80, 24);
    put_rgb(&mut t, "i=1", 10, 20);
    assert_eq!(cursor(&t), (1, 0));
    put_rgb(&mut t, "i=2", 25, 45);
    assert_eq!(cursor(&t), (4, 2));
    // C=1 keeps the cursor.
    put_rgb(&mut t, "i=3,C=1", 25, 45);
    assert_eq!(cursor(&t), (4, 2));
}

#[test]
fn put_with_pixel_offsets() {
    let mut t = new_term(80, 24);
    put_rgb(&mut t, "i=1,X=5,Y=5", 10, 20);
    assert_eq!(cursor(&t), (2, 1));
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(5.0, 5.0, 10.0, 20.0));
}

#[test]
fn put_wraps_and_scrolls() {
    let mut t = new_term(10, 5);
    t.advance(b"\x1b[1;10H");
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    assert_eq!(cursor(&t), (0, 1));
    t.advance(b"\x1b[5;1Habc\r");
    put_rgb(&mut t, "i=2,q=2", 10, 60);
    // Three rows from the last row: scrolled up by two.
    assert_eq!(cursor(&t), (1, 4));
    let d = draws(&mut t);
    let tall = d.iter().find(|d| d.dst.height == 60.0).unwrap();
    assert_eq!(tall.dst.y, 2.0 * f32::from(CELL_H));
    assert_eq!(t.grid().screen_row(2).unwrap().text(), "abc");
}

#[test]
fn huge_row_counts_do_not_hang() {
    let mut t = new_term(80, 24);
    t.advance(b"abc");
    let reply = put_rgb(&mut t, "i=1,c=1,r=2147483648", 1, 1);
    assert_eq!(reply, ans("i=1;OK"));
    assert_eq!(cursor(&t).1, 23);
    put_rgb(&mut t, "i=2,c=4294967295,r=4294967295", 1, 1);
    assert_eq!(cursor(&t).1, 23);
}

#[test]
fn tall_image_pushes_text_into_scrollback() {
    let config = TermConfig {
        scrollback_lines: 100,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 5, config);
    t.advance(b"abc\r\n");
    put_rgb(&mut t, "i=1,c=1,r=20,q=2", 1, 1);
    assert_eq!(cursor(&t), (1, 4));
    // The image ends on the cursor line; the text is above it.
    let d = draws(&mut t);
    assert_eq!(d[0].dst.y + d[0].dst.height, 5.0 * f32::from(CELL_H));
    let h = t.primary_grid().history_len();
    assert_eq!(
        t.primary_grid().lines().nth(h - 16).unwrap().1.text(),
        "abc"
    );
}

#[test]
fn source_rectangle_and_cell_box() {
    let mut t = new_term(80, 24);
    transmit_cell(&mut t, 1);
    send(&mut t, "a=p,i=1,p=1,x=2,y=3,w=5,h=6,q=2", &[]);
    send(&mut t, "a=p,i=1,p=2,x=8,w=100,q=2", &[]);
    send(&mut t, "a=p,i=1,p=3,c=4,r=2,q=2", &[]);
    send(&mut t, "a=p,i=1,p=4,r=2,q=2", &[]);
    send(&mut t, "a=p,i=1,p=5,c=3,q=2", &[]);
    let d = draws(&mut t);
    assert_eq!(d.len(), 5);
    assert_eq!(
        (d[0].src, d[0].dst.width, d[0].dst.height),
        (rect(2.0, 3.0, 5.0, 6.0), 5.0, 6.0)
    );
    // Clamped to the image.
    assert_eq!(d[1].src, rect(8.0, 0.0, 2.0, 20.0));
    // Both given: stretched over 4×2 cells.
    assert_eq!((d[2].dst.width, d[2].dst.height), (40.0, 40.0));
    // Rows given: aspect ratio kept.
    assert_eq!((d[3].dst.width, d[3].dst.height), (20.0, 40.0));
    assert_eq!((d[4].dst.width, d[4].dst.height), (30.0, 60.0));
}

#[test]
fn placement_ids_replace_placements() {
    let mut t = new_term(80, 24);
    transmit_cell(&mut t, 1);
    assert_eq!(send(&mut t, "a=p,i=1,p=7", &[]), ans("i=1,p=7;OK"));
    t.advance(b"\x1b[5;5H");
    send(&mut t, "a=p,i=1,p=7,q=1", &[]);
    assert_eq!(count(&t), (1, 1));
    let d = draws(&mut t);
    assert_eq!((d[0].dst.x, d[0].dst.y), (40.0, 80.0));
    send(&mut t, "a=p,i=1,p=8,q=1", &[]);
    assert_eq!(count(&t), (1, 2));
}

#[test]
fn draw_order_follows_z_index() {
    let mut t = new_term(80, 24);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    send(&mut t, "a=p,i=2,z=5,q=2", &[]);
    send(&mut t, "a=p,i=1,z=-1,q=2", &[]);
    send(&mut t, "a=p,i=1,z=-1073741825,q=2", &[]);
    send(&mut t, "a=p,i=2,z=0,q=2", &[]);
    let z: Vec<i32> = draws(&mut t).iter().map(|d| d.z).collect();
    assert_eq!(z, [-1073741825, -1, 0, 5]);
}

#[test]
fn put_errors() {
    let mut t = new_term(80, 24);
    assert_eq!(
        send(&mut t, "a=p,i=9", &[]),
        ans("i=9;ENOENT:Put command refers to non-existent image with id: 9 and number: 0")
    );
    assert_eq!(send(&mut t, "a=p", &[]), "");
    assert_eq!(cursor(&t), (0, 0));
}

#[test]
fn placements_scroll_into_the_scrollback() {
    let mut t = new_term(10, 5);
    // Two rows tall.
    put_rgb(&mut t, "i=1,q=2", 10, 40);
    t.advance(b"\r\n\r\n\r\n\r\n\r\n\r\n\r\n\r\n\r\n\r\n");
    assert!(draws(&mut t).is_empty());
    // The cursor ended on the image's second row, seven lines scrolled.
    t.scroll_display(Scroll::Delta(7));
    assert_eq!(draws(&mut t)[0].dst, rect(0.0, 0.0, 10.0, 40.0));
    // Half of it above the viewport: the visible half is drawn.
    t.scroll_display(Scroll::Delta(-1));
    let d = draws(&mut t)[0];
    assert_eq!(d.dst, rect(0.0, 0.0, 10.0, 20.0));
    assert_eq!(d.src, rect(0.0, 20.0, 10.0, 20.0));
    t.scroll_display(Scroll::Delta(-1));
    assert!(draws(&mut t).is_empty());
}

#[test]
fn draws_are_clipped_to_the_visible_rows() {
    let mut t = new_term(10, 2);
    // 10×80 px shown over 1×2 cells: scaled to half its height.
    put_rgb(&mut t, "i=1,c=1,r=2,q=2", 10, 80);
    // The cursor is on the image's last row: scroll its first row off.
    t.advance(b"\r\n");
    let d = draws(&mut t)[0];
    assert_eq!(d.dst, rect(0.0, 0.0, 10.0, 20.0));
    assert_eq!(d.src, rect(0.0, 40.0, 10.0, 40.0));
    // Below the last row.
    t.advance(b"\x1b[2J\x1b[2;1H");
    put_rgb(&mut t, "i=1,c=1,r=2,C=1,q=2", 10, 80);
    let d = draws(&mut t)[0];
    assert_eq!(d.dst, rect(0.0, 20.0, 10.0, 20.0));
    assert_eq!(d.src, rect(0.0, 0.0, 10.0, 40.0));
}

#[test]
fn placements_go_with_the_scrollback() {
    let config = TermConfig {
        scrollback_lines: 2,
        ..TermConfig::default()
    };
    let mut t = new_term_with(10, 5, config);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    put_rgb(&mut t, "q=2", 10, 20);
    assert_eq!(count(&t), (2, 2));
    t.advance(b"\r\n\r\n\r\n\r\n\r\n\r\n\r\n\r\n");
    // The image with an id stays (it can be placed again); the
    // anonymous one is gone with its last placement.
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn scrollback_clear_drops_placements() {
    let mut t = new_term(10, 5);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\r\n\r\n\r\n\r\n\r\n\r\n");
    assert_eq!(count(&t), (1, 1));
    t.clear_scrollback();
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn reflow_moves_images_with_their_line() {
    let mut t = new_term(10, 6);
    // A line wrapped over two rows, then an image on the third row.
    t.advance(b"0123456789ABCDE\r\n");
    put_rgb(&mut t, "i=1,q=2,C=1", 10, 20);
    t.advance(b"\r\nafter");
    assert_eq!(draws(&mut t)[0].dst.y, 2.0 * f32::from(CELL_H));
    // Narrower: the line takes three rows, the image follows.
    t.resize(common::size(5, 6));
    assert_eq!(draws(&mut t)[0].dst.y, 3.0 * f32::from(CELL_H));
    // Wider: the line fits one row.
    t.resize(common::size(20, 6));
    assert_eq!(draws(&mut t)[0].dst.y, f32::from(CELL_H));
    t.resize(common::size(10, 6));
    assert_eq!(draws(&mut t)[0].dst.y, 2.0 * f32::from(CELL_H));
}

#[test]
fn reflow_keeps_images_in_the_scrollback_on_their_line() {
    let mut t = new_term(10, 3);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\r\n0123456789ABCDE\r\nx\r\ny\r\nz");
    // In the scrollback, right above the wrapped line.
    t.scroll_display(Scroll::Top);
    assert_eq!(draws(&mut t)[0].dst.y, 0.0);
    t.resize(common::size(5, 3));
    t.scroll_display(Scroll::Top);
    let d = draws(&mut t);
    assert_eq!(d[0].dst.y, 0.0);
    let grid = t.grid();
    let top = grid.viewport_top_line();
    assert_eq!(grid.line(top + 1).unwrap().text().trim_end(), "01234");
}

#[test]
fn images_below_the_cursor_survive_a_reflow() {
    let mut t = new_term(10, 6);
    // Placed four rows below the cursor, on blank rows.
    t.advance(b"\x1b[5;1H");
    put_rgb(&mut t, "i=1,q=2,C=1", 10, 20);
    t.advance(b"\x1b[1;1H0123456789AB");
    t.resize(common::size(5, 6));
    assert_eq!(count(&t), (1, 1));
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    assert!(d[0].dst.y >= 3.0 * f32::from(CELL_H), "{:?}", d[0].dst);
}

#[test]
fn shrinking_the_alternate_screen_drops_images_scrolled_off() {
    let mut t = new_term(10, 6);
    t.advance(b"\x1b[?1049h");
    put_rgb(&mut t, "i=1,q=2,C=1", 10, 20);
    t.advance(b"\x1b[6;1H");
    t.resize(common::size(10, 3));
    assert!(draws(&mut t).is_empty());
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn alternate_screen_scrolls_images_off() {
    let mut t = new_term(10, 5);
    t.advance(b"\x1b[?1049h");
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\x1b[5;1H\n");
    assert_eq!(draws(&mut t).len(), 0);
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn scroll_region_clips_images() {
    let mut t = new_term(10, 10);
    // Region rows 3–7 (screen rows 2–6), a 1×2 cell image at its top.
    t.advance(b"\x1b[3;7r\x1b[3;1H");
    put_rgb(&mut t, "i=1,q=2", 10, 40);
    t.advance(b"\x1b[7;1H\n");
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(0.0, 40.0, 10.0, 20.0));
    assert_eq!(d[0].src, rect(0.0, 20.0, 10.0, 20.0));
    t.advance(b"\n");
    assert!(draws(&mut t).is_empty());
    // Reverse index at the top margin clips at the bottom.
    t.advance(b"\x1b[6;1H");
    put_rgb(&mut t, "i=2,q=2", 10, 40);
    t.advance(b"\x1b[3;1H\x1bM");
    let d = draws(&mut t);
    assert_eq!(d[0].dst, rect(0.0, 120.0, 10.0, 20.0));
    assert_eq!(d[0].src, rect(0.0, 0.0, 10.0, 20.0));
}

#[test]
fn images_outside_the_scroll_region_stay() {
    let mut t = new_term(10, 10);
    t.advance(b"\x1b[8;1H");
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\x1b[1;5r\x1b[5;1H\n\n\n");
    let d = draws(&mut t);
    assert_eq!(d[0].dst.y, 7.0 * f32::from(CELL_H));
    // Scrolling the whole screen moves it again.
    t.advance(b"\x1b[r\x1b[10;1H\n");
    assert_eq!(draws(&mut t)[0].dst.y, 6.0 * f32::from(CELL_H));
}

#[test]
fn reverse_scroll_moves_images_down() {
    let mut t = new_term(10, 10);
    t.advance(b"\x1b[3;1H");
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\x1b[2T");
    assert_eq!(draws(&mut t)[0].dst.y, 4.0 * f32::from(CELL_H));
    t.advance(b"\x1b[2S");
    assert_eq!(draws(&mut t)[0].dst.y, 2.0 * f32::from(CELL_H));
}

// ----- clearing ----------------------------------------------------------------------------

#[test]
fn erase_display_clears_images_on_screen() {
    let mut t = new_term(10, 5);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    transmit_cell(&mut t, 2);
    t.advance(b"\r\n\r\n\r\n\r\n\r\n\r\n");
    t.advance(b"\x1b[3;1H");
    put_rgb(&mut t, "i=3,q=2", 10, 20);
    t.advance(b"\x1b[2J");
    // The image in the scrollback stays, the one on the screen and the
    // unplaced one are gone.
    assert_eq!(count(&t), (1, 1));
    t.advance(b"\x1b[3J");
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn alternate_screen_has_its_own_images() {
    let mut t = new_term(10, 5);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\x1b[?1049h");
    assert!(draws(&mut t).is_empty());
    // Ids are per screen.
    assert_eq!(
        send(&mut t, "a=p,i=1", &[]),
        ans("i=1;ENOENT:Put command refers to non-existent image with id: 1 and number: 0")
    );
    put_rgb(&mut t, "i=1,q=2", 20, 20);
    assert_eq!(draws(&mut t)[0].dst.width, 20.0);
    t.advance(b"\x1b[?1049l");
    assert_eq!(draws(&mut t)[0].dst.width, 10.0);
    // 47 does not clear the alternate screen, 1049 does.
    t.advance(b"\x1b[?47h");
    assert_eq!(draws(&mut t)[0].dst.width, 20.0);
    t.advance(b"\x1b[?47l\x1b[?1049h");
    assert!(draws(&mut t).is_empty());
}

#[test]
fn full_reset_clears_placements() {
    let mut t = new_term(10, 5);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    t.advance(b"\x1bc");
    assert_eq!(count(&t), (0, 0));
    assert_eq!(cursor(&t), (0, 0));
}

// ----- deletion ----------------------------------------------------------------------------

/// Images 1 and 2 (one cell each), each placed twice: placement 1 at
/// (0,0) z=1 and placement 2 at (5,2) z=2 for image 1, at (0,4) z=1 and
/// (9,4) z=3 for image 2. A third image is only transmitted.
fn delete_setup() -> Terminal {
    let mut t = new_term(20, 10);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    transmit_cell(&mut t, 3);
    send(&mut t, "a=p,i=1,p=1,z=1,q=2", &[]);
    t.advance(b"\x1b[3;6H");
    send(&mut t, "a=p,i=1,p=2,z=2,q=2", &[]);
    t.advance(b"\x1b[5;1H");
    send(&mut t, "a=p,i=2,p=1,z=1,q=2", &[]);
    t.advance(b"\x1b[5;10H");
    send(&mut t, "a=p,i=2,p=2,z=3,q=2", &[]);
    assert_eq!(count(&t), (3, 4));
    t
}

#[test]
fn delete_all() {
    let mut t = delete_setup();
    send(&mut t, "a=d", &[]);
    assert_eq!(count(&t), (3, 0));
    let mut t = delete_setup();
    send(&mut t, "a=d,d=A", &[]);
    // Uppercase frees the images left without placements; the unplaced
    // image was not matched and stays.
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn delete_by_id_and_placement() {
    let mut t = delete_setup();
    send(&mut t, "a=d,d=i,i=1,p=2", &[]);
    assert_eq!(count(&t), (3, 3));
    send(&mut t, "a=d,d=i,i=1", &[]);
    assert_eq!(count(&t), (3, 2));
    send(&mut t, "a=d,d=I,i=2", &[]);
    assert_eq!(count(&t), (2, 0));
    // An image without placements is freed by I without p.
    send(&mut t, "a=d,d=I,i=3", &[]);
    assert_eq!(count(&t), (1, 0));
    send(&mut t, "a=d,d=I,i=1", &[]);
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn delete_by_number() {
    let mut t = new_term(20, 10);
    send(&mut t, "a=T,f=24,s=1,v=1,I=4,p=1,q=2", &[0; 3]);
    send(&mut t, "a=p,I=4,p=2,q=2", &[]);
    send(&mut t, "a=d,d=n,I=4,p=1", &[]);
    assert_eq!(count(&t), (1, 1));
    send(&mut t, "a=d,d=N,I=4", &[]);
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn delete_at_cursor_point_column_row_and_z() {
    let mut t = delete_setup();
    t.advance(b"\x1b[3;6H");
    send(&mut t, "a=d,d=c", &[]);
    assert_eq!(count(&t), (3, 3));

    let mut t = delete_setup();
    send(&mut t, "a=d,d=p,x=10,y=5", &[]);
    assert_eq!(count(&t), (3, 3));
    send(&mut t, "a=d,d=p,x=10,y=4", &[]);
    assert_eq!(count(&t), (3, 3));

    let mut t = delete_setup();
    send(&mut t, "a=d,d=q,x=1,y=5,z=2", &[]);
    assert_eq!(count(&t), (3, 4));
    send(&mut t, "a=d,d=q,x=1,y=5,z=1", &[]);
    assert_eq!(count(&t), (3, 3));

    let mut t = delete_setup();
    send(&mut t, "a=d,d=x,x=1", &[]);
    assert_eq!(count(&t), (3, 2));

    let mut t = delete_setup();
    send(&mut t, "a=d,d=Y,y=5", &[]);
    assert_eq!(count(&t), (2, 2));

    let mut t = delete_setup();
    send(&mut t, "a=d,d=z,z=1", &[]);
    assert_eq!(count(&t), (3, 2));
    send(&mut t, "a=d,d=Z,z=3", &[]);
    assert_eq!(count(&t), (2, 1));
}

#[test]
fn delete_id_range() {
    let mut t = delete_setup();
    send(&mut t, "a=d,d=r,x=2,y=3", &[]);
    assert_eq!(count(&t), (3, 2));
    send(&mut t, "a=d,d=R,x=1,y=3", &[]);
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn delete_frames_of_a_still_image() {
    let mut t = delete_setup();
    send(&mut t, "a=d,d=f,i=1", &[]);
    assert_eq!(count(&t), (3, 4));
    send(&mut t, "a=d,d=F,i=1", &[]);
    assert_eq!(count(&t), (2, 2));
}

#[test]
fn delete_frees_anonymous_images() {
    let mut t = new_term(20, 10);
    send(&mut t, "a=T,f=24,s=1,v=1", &rgb(1, 1));
    assert_eq!(count(&t), (1, 1));
    send(&mut t, "a=d", &[]);
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn delete_aborts_a_chunked_transmission() {
    let mut t = new_term(20, 10);
    let px = rgba(2, 2);
    send(&mut t, "a=t,s=2,v=2,i=4,m=1", &px[..6]);
    send(&mut t, "a=d,d=z,z=9", &[]);
    assert_eq!(send(&mut t, "m=0", &px[6..]), "");
    assert_eq!(count(&t), (0, 0));
}

// ----- relative placements -----------------------------------------------------------------

#[test]
fn relative_placements_follow_their_parent() {
    let mut t = new_term(20, 10);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    t.advance(b"\x1b[3;6H");
    send(&mut t, "a=p,i=1,p=1,q=2", &[]);
    let before = cursor(&t);
    assert_eq!(
        send(&mut t, "a=p,i=2,p=1,P=1,Q=1,H=2,V=-1", &[]),
        ans("i=2,p=1;OK")
    );
    assert_eq!(
        cursor(&t),
        before,
        "relative placements do not move the cursor"
    );
    let d = draws(&mut t);
    assert_eq!(d.len(), 2);
    let child = d
        .iter()
        .find(|d| d.dst.x == 70.0)
        .expect("child at column 7");
    assert_eq!(child.dst.y, 20.0);
    // Moving the parent moves the child.
    t.advance(b"\x1b[4;1H");
    send(&mut t, "a=p,i=1,p=1,q=2", &[]);
    let d = draws(&mut t);
    assert!(
        d.iter().any(|d| (d.dst.x, d.dst.y) == (20.0, 40.0)),
        "{d:?}"
    );
}

#[test]
fn deleting_a_parent_deletes_its_children() {
    let mut t = new_term(20, 10);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    transmit_cell(&mut t, 3);
    send(&mut t, "a=p,i=1,p=1,q=2", &[]);
    send(&mut t, "a=p,i=2,p=1,P=1,Q=1,q=2", &[]);
    send(&mut t, "a=p,i=3,p=1,P=2,Q=1,H=1,q=2", &[]);
    assert_eq!(count(&t), (3, 3));
    send(&mut t, "a=d,d=i,i=1", &[]);
    // The children went with the parent, and their images with them.
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn relative_placement_errors() {
    let mut t = new_term(20, 10);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    assert_eq!(
        send(&mut t, "a=p,i=2,P=9", &[]),
        ans("i=2;ENOPARENT:Put command refers to a parent image with id: 9 that does not exist")
    );
    assert_eq!(
        send(&mut t, "a=p,i=2,P=1", &[]),
        ans("i=2;ENOPARENT:Put command refers to a parent image with id: 1 that has no placements")
    );
    send(&mut t, "a=p,i=1,p=1,q=2", &[]);
    assert_eq!(
        send(&mut t, "a=p,i=2,P=1,Q=5", &[]),
        ans(
            "i=2;ENOPARENT:Put command refers to a parent image placement with id: 1 and \
             placement id: 5 that does not exist"
        )
    );
    assert_eq!(
        send(&mut t, "a=p,i=2,U=1,P=1", &[]),
        ans("i=2;EINVAL:Put command creating a virtual placement cannot refer to a parent")
    );
    assert_eq!(
        send(&mut t, "a=p,i=1,p=1,P=1,Q=1", &[]),
        ans("i=1,p=1;EINVAL:Put command refers to itself as its own parent")
    );
    // A cycle: 2 is relative to 1, then 1 relative to 2.
    send(&mut t, "a=p,i=2,p=1,P=1,Q=1,q=2", &[]);
    assert_eq!(
        send(&mut t, "a=p,i=1,p=1,P=2,Q=1", &[]),
        ans("i=1,p=1;ECYCLE:This parent reference creates a cycle")
    );
    assert_eq!(count(&t), (2, 2));
}

#[test]
fn relative_chains_are_limited() {
    let mut t = new_term(20, 10);
    for id in 1..=10 {
        transmit_cell(&mut t, id);
    }
    send(&mut t, "a=p,i=1,p=1,q=2", &[]);
    for id in 2..=9 {
        let reply = send(&mut t, &format!("a=p,i={id},p=1,P={},Q=1,H=1", id - 1), &[]);
        assert_eq!(reply, ans(&format!("i={id},p=1;OK")));
    }
    assert_eq!(
        send(&mut t, "a=p,i=10,p=1,P=9,Q=1", &[]),
        ans("i=10,p=1;ETOODEEP:Too many levels of parent references")
    );
    assert_eq!(draws(&mut t).len(), 9);
    assert_eq!(draws(&mut t)[8].dst.x.max(draws(&mut t)[0].dst.x), 80.0);
}

#[test]
fn chains_made_too_deep_by_moving_their_root_are_cut() {
    let mut t = new_term(40, 10);
    for id in 1..=10 {
        transmit_cell(&mut t, id);
    }
    send(&mut t, "a=p,i=1,p=1,q=2", &[]);
    for id in 2..=9 {
        send(
            &mut t,
            &format!("a=p,i={id},p=1,P={},Q=1,H=1,q=2", id - 1),
            &[],
        );
    }
    t.advance(b"\x1b[5;1H");
    send(&mut t, "a=p,i=10,p=1,C=1,q=2", &[]);
    assert_eq!(draws(&mut t).len(), 10);
    // Hang the chain below a later image's placement: the last link of
    // the chain becomes the ninth, too many to draw.
    assert_eq!(
        send(&mut t, "a=p,i=1,p=1,P=10,Q=1,V=1", &[]),
        ans("i=1,p=1;OK")
    );
    let d = draws(&mut t);
    assert_eq!(d.len(), 9);
    let at: Vec<(f32, f32)> = d.iter().map(|d| (d.dst.x, d.dst.y)).collect();
    for col in 0..8 {
        let x = (col * CELL_W) as f32;
        assert!(at.contains(&(x, 5.0 * CELL_H as f32)), "{col}: {at:?}");
    }
    assert!(at.contains(&(0.0, 4.0 * CELL_H as f32)), "{at:?}");
}

#[test]
fn children_of_a_placement_scrolled_off_the_alternate_screen_go_with_it() {
    let mut t = new_term(20, 5);
    t.advance(b"\x1b[?1049h");
    for id in 1..=3 {
        transmit_cell(&mut t, id);
    }
    send(&mut t, "a=p,i=1,p=1,C=1,q=2", &[]);
    // The children are anchored further down, so scrolling keeps them.
    t.advance(b"\x1b[4;1H");
    send(&mut t, "a=p,i=2,p=1,P=1,Q=1,V=3,q=2", &[]);
    send(&mut t, "a=p,i=3,p=1,P=2,Q=1,H=1,q=2", &[]);
    assert_eq!(draws(&mut t).len(), 3);
    t.advance(b"\x1b[5;1H\n");
    // The parent left the top: its children go, and their images.
    assert_eq!(count(&t), (1, 0));
    assert!(draws(&mut t).is_empty());
}

#[test]
fn children_of_a_placement_dropped_from_the_scrollback_go_with_it() {
    let config = TermConfig {
        scrollback_lines: 2,
        ..TermConfig::default()
    };
    let mut t = new_term_with(20, 5, config);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    send(&mut t, "a=p,i=1,p=1,C=1,q=2", &[]);
    t.advance(b"\x1b[5;1H");
    send(&mut t, "a=p,i=2,p=1,P=1,Q=1,V=4,q=2", &[]);
    t.advance(b"\n\n");
    assert_eq!(count(&t), (2, 2));
    // Line 0 leaves the scrollback, the child's line 4 is still stored.
    t.advance(b"\n");
    assert_eq!(count(&t), (1, 0));
}

#[test]
fn children_of_a_placement_cleared_with_the_screen_go_with_it() {
    let mut t = new_term(20, 5);
    transmit_cell(&mut t, 1);
    transmit_cell(&mut t, 2);
    t.advance(b"\x1b[5;1H");
    send(&mut t, "a=p,i=1,p=1,C=1,q=2", &[]);
    t.advance(b"\x1b[1;1H");
    send(&mut t, "a=p,i=2,p=1,P=1,Q=1,V=-4,q=2", &[]);
    // The child's line goes into the scrollback, the parent stays.
    t.advance(b"\x1b[5;1H\n");
    assert_eq!(count(&t), (2, 2));
    // ED 2 clears the parent; the child is anchored to the scrollback
    // but goes with its parent.
    t.advance(b"\x1b[2J");
    assert_eq!(count(&t), (0, 0));
}

/// 16384 placements of one image, relative to each other in chains of 8
/// (the most there may be).
fn relative_placement_flood() -> Terminal {
    let mut t = new_term(200, 50);
    let mut input = gr("a=t,f=24,s=1,v=1,i=1,q=2", &[0; 3]);
    for p in 1..=16384u32 {
        let ctrl = if p % 8 == 1 {
            format!("a=p,i=1,p={p},C=1,q=2")
        } else {
            format!("a=p,i=1,p={p},P=1,Q={},C=1,q=2", p - 1)
        };
        input.extend(format!("\x1b_G{ctrl}\x1b\\").bytes());
    }
    t.advance(&input);
    assert_eq!(count(&t), (1, 16384));
    t
}

/// Relative placements are resolved once per frame, so a flood of them
/// draws about as fast as as many plain placements (it took seconds per
/// frame).
#[test]
fn floods_of_relative_placements_draw_fast() {
    let mut t = relative_placement_flood();
    let start = Instant::now();
    for _ in 0..5 {
        assert_eq!(draws(&mut t).len(), 16384);
    }
    let elapsed = start.elapsed();
    // About 0.1 s unoptimised; it took over ten.
    assert!(elapsed.as_secs() < 5, "{elapsed:?}");
}

/// Scrolling only looks for orphans among the children of placements it
/// removed, so a flood of relative placements scrolls about as fast as
/// as many plain placements (each line rebuilt a set of them all).
#[test]
fn floods_of_relative_placements_scroll_fast() {
    let mut t = relative_placement_flood();
    let start = Instant::now();
    t.advance(&[b'\n'; 1000]);
    let elapsed = start.elapsed();
    // About 1.5 s unoptimised; it took about 10.
    assert!(elapsed.as_secs() < 5, "{elapsed:?}");
    assert_eq!(count(&t), (1, 16384));
}

// ----- indexed colour ----------------------------------------------------------------------

#[test]
fn indexed_colour_uses_the_palette() {
    let mut t = new_term(20, 10);
    assert_eq!(
        send(&mut t, "a=T,f=8,s=4,v=1,i=1", &[1, 248, 249, 255]),
        ans("i=1;OK")
    );
    let d = draws(&mut t);
    let p = t.image_pixels(d[0].image).unwrap();
    let pal = t.palette().clone();
    let c = |rgb: meltty_term::Rgb| [rgb.r, rgb.g, rgb.b, 255];
    let expected: Vec<u8> = [
        c(pal.colors[1]),
        c(pal.background),
        c(pal.foreground),
        c(pal.foreground),
    ]
    .concat();
    assert_eq!(*p.rgba, expected);
    // A palette change recolours the image.
    let mut config = TermConfig::default();
    config.palette.colors[1] = meltty_term::Rgb {
        r: 0x12,
        g: 0x34,
        b: 0x56,
    };
    t.set_config(config);
    let q = t.image_pixels(d[0].image).unwrap();
    assert_ne!(q.version, p.version);
    assert_eq!(q.rgba[..4], [0x12, 0x34, 0x56, 255]);
}

#[test]
fn indexed_colour_with_alpha() {
    let mut t = new_term(20, 10);
    send(&mut t, "a=T,f=16,s=2,v=1,i=1,q=2", &[2, 0, 249, 128]);
    let d = draws(&mut t);
    let p = t.image_pixels(d[0].image).unwrap();
    assert_eq!(p.rgba[3], 0);
    assert_eq!(p.rgba[7], 128);
}

// ----- hostile input -----------------------------------------------------------------------

#[test]
fn garbage_does_not_panic() {
    let mut t = new_term(20, 10);
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let keys = b"atdoefmiIpqwhxyvsSOcrXYCUPQNzHV";
    for _ in 0..3000 {
        let mut ctrl = String::new();
        for k in 0..(next() % 6) {
            if k > 0 {
                ctrl.push(',');
            }
            let key = keys[(next() % keys.len() as u64) as usize];
            ctrl.push(char::from(key));
            ctrl.push('=');
            match next() % 4 {
                0 => ctrl.push_str(&(next() % 5).to_string()),
                1 => ctrl.push_str(&(next() % 20000).to_string()),
                2 => ctrl.push_str(&(next() as u32).to_string()),
                _ => ctrl.push(char::from(b"TtqpdfacAizZ"[(next() % 12) as usize])),
            }
        }
        let len = (next() % 64) as usize;
        let payload: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        send(&mut t, &ctrl, &payload);
        let _ = draws(&mut t);
    }
}

#[test]
fn split_sequences_work() {
    let mut whole = new_term(20, 10);
    let seq = gr("a=T,f=24,s=2,v=2,i=1", &rgb(2, 2));
    whole.advance(&seq);
    let mut bytewise = new_term(20, 10);
    for b in &seq {
        bytewise.advance(std::slice::from_ref(b));
    }
    assert_eq!(drain(&mut whole), drain(&mut bytewise));
    assert_eq!(draws(&mut whole), {
        let mut d = draws(&mut bytewise);
        // Image keys differ between terminals.
        for x in &mut d {
            x.image = draws(&mut whole)[0].image;
        }
        d
    });
    assert_eq!(cursor(&whole), cursor(&bytewise));
    let _ = CELL_W;
}

// ----- Unicode placeholders ------------------------------------------------------------

const PH: &str = "\u{10EEEE}";

/// A placeholder cell with diacritics for `marks` (row, column, high byte).
fn ph(marks: &[char]) -> String {
    let mut s = String::from(PH);
    s.extend(marks);
    s
}

const D0: char = '\u{305}';
const D1: char = '\u{30D}';
const D2: char = '\u{30E}';

#[test]
fn placeholders_show_their_part_of_the_image() {
    let mut t = new_term(20, 5);
    // 20×40 px = 2×2 cells, with a 2×2 virtual placement.
    send(
        &mut t,
        "a=T,U=1,i=42,f=24,s=20,v=40,c=2,r=2,q=2",
        &rgb(20, 40),
    );
    assert!(draws(&mut t).is_empty(), "virtual placements draw nothing");
    assert_eq!(cursor(&t), (0, 0), "virtual placements leave the cursor");
    let text = format!(
        "\x1b[38;5;42m{}{}\r\n{}{}\x1b[39m",
        ph(&[D0, D0]),
        ph(&[D0, D1]),
        ph(&[D1, D0]),
        ph(&[D1, D1])
    );
    t.advance(text.as_bytes());
    let d = draws(&mut t);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].src, rect(0.0, 0.0, 20.0, 20.0));
    assert_eq!(d[0].dst, rect(0.0, 0.0, 20.0, 20.0));
    assert_eq!(d[1].src, rect(0.0, 20.0, 20.0, 20.0));
    assert_eq!(d[1].dst, rect(0.0, 20.0, 20.0, 20.0));
    assert!(d.iter().all(|d| d.z == -1));
    assert_eq!(pixels(&mut t, &d[0]).len(), 20 * 40 * 4);
}

#[test]
fn placeholders_move_with_the_text() {
    let mut t = new_term(20, 5);
    send(
        &mut t,
        "a=T,U=1,i=7,f=24,s=10,v=20,c=1,r=1,q=2",
        &rgb(10, 20),
    );
    t.advance(format!("\x1b[38;5;7m  {}", ph(&[])).as_bytes());
    assert_eq!(draws(&mut t)[0].dst, rect(20.0, 0.0, 10.0, 20.0));
    // Insert two lines above: the image moves down.
    t.advance(b"\x1b[1;1H\x1b[2L");
    assert_eq!(draws(&mut t)[0].dst, rect(20.0, 40.0, 10.0, 20.0));
    // Scroll it into the scrollback and back into view.
    t.advance(b"\x1b[5;1H\n\n\n\n");
    assert!(draws(&mut t).is_empty());
    t.scroll_display(Scroll::Delta(3));
    assert_eq!(draws(&mut t)[0].dst, rect(20.0, 20.0, 10.0, 20.0));
    // Overwriting the placeholder removes the image.
    t.scroll_display(Scroll::Bottom);
    t.advance(b"\x1b[1;1H\x1b[2J");
    assert!(draws(&mut t).is_empty());
}

#[test]
fn placeholders_infer_rows_and_columns() {
    let mut t = new_term(20, 5);
    send(
        &mut t,
        "a=T,U=1,i=42,f=24,s=30,v=40,c=3,r=2,q=2",
        &rgb(30, 40),
    );
    // Only the first cell of each row has a row diacritic.
    let text = format!(
        "\x1b[38;5;42m{}{PH}{PH}\r\n{}{PH}{PH}",
        ph(&[D0]),
        ph(&[D1])
    );
    t.advance(text.as_bytes());
    let d = draws(&mut t);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].dst, rect(0.0, 0.0, 30.0, 20.0));
    assert_eq!(d[1].src, rect(0.0, 20.0, 30.0, 20.0));
}

#[test]
fn placeholder_images_keep_their_aspect_ratio() {
    let mut t = new_term(20, 5);
    // 40×20 px into a 2×2 cell box (20×40 px): 20×10 px, centred.
    send(
        &mut t,
        "a=T,U=1,i=1,f=24,s=40,v=20,c=2,r=2,q=2",
        &rgb(40, 20),
    );
    let text = format!("\x1b[38;5;1m{}{PH}\r\n{}{PH}", ph(&[D0, D0]), ph(&[D1, D0]));
    t.advance(text.as_bytes());
    let d = draws(&mut t);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].src, rect(0.0, 0.0, 40.0, 10.0));
    assert_eq!(d[0].dst, rect(0.0, 15.0, 20.0, 5.0));
    assert_eq!(d[1].src, rect(0.0, 10.0, 40.0, 10.0));
    assert_eq!(d[1].dst, rect(0.0, 20.0, 20.0, 5.0));
}

#[test]
fn placeholder_size_defaults_to_the_natural_size() {
    let mut t = new_term(20, 5);
    // 15×30 px: 2×2 cells by default, fit by height and centred.
    send(&mut t, "a=T,U=1,i=1,f=24,s=15,v=30,q=2", &rgb(15, 30));
    t.advance(format!("\x1b[38;5;1m{}{PH}", ph(&[D0, D0])).as_bytes());
    let d = draws(&mut t);
    assert_eq!(d.len(), 1);
    // Box 20×40, scale 4/3: 20×40 px image.
    assert_eq!(d[0].dst, rect(0.0, 0.0, 20.0, 20.0));
    assert_eq!(d[0].src, rect(0.0, 0.0, 15.0, 15.0));
}

#[test]
fn placeholders_with_high_id_bytes_and_rgb_ids() {
    let mut t = new_term(20, 5);
    let id = 42 + (2 << 24);
    send(
        &mut t,
        &format!("a=T,U=1,i={id},f=24,s=10,v=20,q=2"),
        &rgb(10, 20),
    );
    t.advance(format!("\x1b[38;5;42m{}", ph(&[D0, D0, D2])).as_bytes());
    assert_eq!(draws(&mut t).len(), 1);
    // Without the high byte it is image 42, which does not exist.
    t.advance(format!("\r\n{}", ph(&[D0, D0])).as_bytes());
    assert_eq!(draws(&mut t).len(), 1);
    // A 24-bit id in an RGB colour.
    let id = 0x01_0203;
    send(
        &mut t,
        &format!("a=T,U=1,i={id},f=24,s=10,v=20,q=2"),
        &rgb(10, 20),
    );
    t.advance(format!("\r\n\x1b[38;2;1;2;3m{}", ph(&[])).as_bytes());
    assert_eq!(draws(&mut t).len(), 2);
}

#[test]
fn placeholder_placement_ids_come_from_the_underline_colour() {
    let mut t = new_term(20, 5);
    send(&mut t, "a=t,i=5,f=24,s=10,v=20,q=2", &rgb(10, 20));
    send(&mut t, "a=p,U=1,i=5,p=1,c=1,r=1,q=2", &[]);
    send(&mut t, "a=p,U=1,i=5,p=2,c=2,r=2,q=2", &[]);
    t.advance(format!("\x1b[38;5;5;58;5;2m{}", ph(&[D0, D0])).as_bytes());
    let d = draws(&mut t);
    // Placement 2 is two cells wide: the image is scaled to 20×40.
    assert_eq!(d[0].dst, rect(0.0, 0.0, 10.0, 20.0));
    assert_eq!(d[0].src, rect(0.0, 0.0, 5.0, 10.0));
    t.advance(format!("\r\n\x1b[58;5;1m{}", ph(&[D0, D0])).as_bytes());
    let d = draws(&mut t);
    assert_eq!(d[1].src, rect(0.0, 0.0, 10.0, 20.0));
    // An unknown placement id shows nothing.
    t.advance(format!("\r\n\x1b[58;5;3m{}", ph(&[D0, D0])).as_bytes());
    assert_eq!(draws(&mut t).len(), 2);
}

/// Placeholders of many images, each cell another one: every run finds
/// its own image (the lookups are indexed, not a scan per run).
#[test]
fn placeholders_of_many_images() {
    let mut t = new_term(20, 5);
    for id in 1..=100u8 {
        send(
            &mut t,
            &format!("a=T,U=1,i={id},f=24,s=1,v=1,c=1,r=1,q=2"),
            &[id, 0, 0],
        );
    }
    // Ids 100, 1, 99, 2, …: never the same twice in a row.
    let id_at = |cell: u8| {
        if cell.is_multiple_of(2) {
            100 - cell / 2
        } else {
            1 + cell / 2
        }
    };
    let mut text = String::new();
    for cell in 0..100u8 {
        let id = id_at(cell);
        text.push_str(&format!("\x1b[38;5;{id}m{}", ph(&[D0, D0])));
    }
    t.advance(text.as_bytes());
    let d = draws(&mut t);
    assert_eq!(d.len(), 100);
    for draw in &d {
        let x = draw.dst.x as u16 / CELL_W;
        let y = draw.dst.y as u16 / CELL_H;
        let cell = (y * 20 + x) as u8;
        assert_eq!(pixels(&mut t, draw)[0], id_at(cell), "cell {cell}");
    }
}

#[test]
fn placeholders_need_a_virtual_placement() {
    let mut t = new_term(20, 5);
    put_rgb(&mut t, "i=9,q=2", 10, 20);
    t.advance(format!("\r\n\x1b[38;5;9m{}", ph(&[D0, D0])).as_bytes());
    assert_eq!(draws(&mut t).len(), 1, "only the real placement");
    send(&mut t, "a=p,U=1,i=9,q=2", &[]);
    assert_eq!(draws(&mut t).len(), 2);
    // Deleting by id removes virtual placements too.
    send(&mut t, "a=d,d=i,i=9", &[]);
    assert!(draws(&mut t).is_empty());
}

#[test]
fn deleting_visible_placements_keeps_virtual_ones() {
    let mut t = new_term(20, 5);
    send(&mut t, "a=T,U=1,i=9,f=24,s=10,v=20,q=2", &rgb(10, 20));
    t.advance(format!("\x1b[38;5;9m{}", ph(&[])).as_bytes());
    for d in [
        "a",
        "A",
        "c",
        "p,x=1,y=1",
        "x,x=1",
        "y,y=1",
        "z,z=0",
        "q,x=1,y=1,z=0",
    ] {
        send(&mut t, &format!("a=d,d={d}"), &[]);
        assert_eq!(draws(&mut t).len(), 1, "d={d}");
    }
}

#[test]
fn relative_placements_follow_placeholders() {
    let mut t = new_term(20, 5);
    send(&mut t, "a=T,U=1,i=1,p=1,f=24,s=10,v=20,q=2", &rgb(10, 20));
    transmit_cell(&mut t, 2);
    assert_eq!(send(&mut t, "a=p,i=2,P=1,Q=1,H=2,V=1", &[]), ans("i=2;OK"));
    // Not shown while no placeholder is.
    assert!(draws(&mut t).is_empty());
    t.advance(format!("\x1b[2;4H\x1b[38;5;1m{}", ph(&[])).as_bytes());
    let d = draws(&mut t);
    assert_eq!(d.len(), 2);
    let child = d.iter().find(|d| d.z == 0).unwrap();
    assert_eq!(child.dst, rect(50.0, 40.0, 10.0, 20.0));
    // The cursor did not move for the relative placement.
    assert_eq!(cursor(&t), (4, 1));
}

#[test]
fn virtual_placements_cannot_be_relative() {
    let mut t = new_term(20, 5);
    put_rgb(&mut t, "i=1,q=2", 10, 20);
    transmit_cell(&mut t, 2);
    assert_eq!(
        send(&mut t, "a=p,i=2,U=1,P=1", &[]),
        ans("i=2;EINVAL:Put command creating a virtual placement cannot refer to a parent")
    );
}

#[test]
fn placeholder_cells_keep_their_diacritics() {
    let config = TermConfig {
        grapheme_clustering: false,
        ..TermConfig::default()
    };
    for config in [TermConfig::default(), config] {
        let mut t = new_term_with(20, 5, config);
        t.advance(ph(&[D1, D0, D2]).as_bytes());
        let c = common::cell(&t, 0, 0);
        assert_eq!(c.c, '\u{10EEEE}');
        assert_eq!(c.grapheme_tail(), "\u{30D}\u{305}\u{30E}");
        assert_eq!(cursor(&t), (1, 0));
    }
}

// ----- animation ---------------------------------------------------------------------------

use std::time::Duration;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// `n` pixels of one colour.
fn fill(n: usize, px: [u8; 4]) -> Vec<u8> {
    px.repeat(n)
}

/// A 2×1 red image with id `id`, placed at the cursor.
fn animated(t: &mut Terminal, id: u32) {
    send(t, &format!("a=T,i={id},s=2,v=1,q=2"), &fill(2, RED));
}

/// The pixels the first placement shows at `now`.
fn shown_at(t: &mut Terminal, now: Instant) -> Vec<u8> {
    let mut out = Vec::new();
    t.image_draws(now, &mut out);
    t.image_pixels(out[0].image).unwrap().rgba.to_vec()
}

fn shown(t: &mut Terminal) -> Vec<u8> {
    shown_at(t, Instant::now())
}

#[test]
fn frames_are_added_and_shown_on_request() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    assert_eq!(
        send(&mut t, "a=f,i=1,s=2,v=1", &fill(2, GREEN)),
        ans("i=1,r=2;OK")
    );
    assert_eq!(
        send(&mut t, "a=f,i=1,s=1,v=1", &fill(1, BLUE)),
        ans("i=1,r=3;OK")
    );
    assert_eq!(shown(&mut t), fill(2, RED));
    // Client driven: make frame 2 current (no answer).
    assert_eq!(send(&mut t, "a=a,i=1,c=2", &[]), "");
    assert_eq!(shown(&mut t), fill(2, GREEN));
    // Frame 3 is blue over a transparent black background.
    send(&mut t, "a=a,i=1,c=3", &[]);
    assert_eq!(shown(&mut t), [BLUE, [0; 4]].concat());
    // Frame numbers past the end are ignored.
    send(&mut t, "a=a,i=1,c=9", &[]);
    assert_eq!(shown(&mut t), [BLUE, [0; 4]].concat());
}

#[test]
fn frame_versions_change_with_the_pixels_shown() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    let key = draws(&mut t)[0].image;
    let v0 = t.image_pixels(key).unwrap().version;
    send(&mut t, "a=f,i=1,s=2,v=1,q=2", &fill(2, GREEN));
    assert_eq!(t.image_pixels(key).unwrap().version, v0);
    send(&mut t, "a=a,i=1,c=2", &[]);
    let v1 = t.image_pixels(key).unwrap().version;
    assert_ne!(v1, v0);
    // Editing the current frame changes it again.
    send(&mut t, "a=f,i=1,r=2,s=1,v=1,X=1,q=2", &fill(1, BLUE));
    assert_ne!(t.image_pixels(key).unwrap().version, v1);
    assert_eq!(shown(&mut t), [BLUE, GREEN].concat());
}

#[test]
fn frame_rectangles_backgrounds_and_base_frames() {
    let mut t = new_term(20, 5);
    // 3×1 image.
    send(&mut t, "a=T,i=1,s=3,v=1,q=2", &fill(3, RED));
    // One pixel at x=1 over an opaque blue background.
    let bg = u32::from_be_bytes(BLUE);
    send(
        &mut t,
        &format!("a=f,i=1,x=1,s=1,v=1,Y={bg},q=2"),
        &fill(1, GREEN),
    );
    // One pixel at x=2 over frame 1, half transparent: blended.
    send(&mut t, "a=f,i=1,x=2,s=1,v=1,c=1,q=2", &[0, 0, 255, 128]);
    // The same, replacing instead of blending.
    send(&mut t, "a=f,i=1,x=2,s=1,v=1,c=1,X=1,q=2", &[0, 0, 255, 128]);
    send(&mut t, "a=a,i=1,c=2", &[]);
    assert_eq!(shown(&mut t), [BLUE, GREEN, BLUE].concat());
    send(&mut t, "a=a,i=1,c=3", &[]);
    assert_eq!(shown(&mut t), [RED, RED, [127, 0, 128, 255]].concat());
    send(&mut t, "a=a,i=1,c=4", &[]);
    assert_eq!(shown(&mut t), [RED, RED, [0, 0, 255, 128]].concat());
}

#[test]
fn editing_a_frame_composes_onto_it() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    assert_eq!(
        send(&mut t, "a=f,i=1,r=1,x=1,s=1,v=1", &fill(1, GREEN)),
        ans("i=1,r=1;OK")
    );
    assert_eq!(shown(&mut t), [RED, GREEN].concat());
}

#[test]
fn frame_errors() {
    let mut t = new_term(20, 5);
    assert_eq!(
        send(&mut t, "a=f,i=5,s=1,v=1", &fill(1, RED)),
        ans("i=5;ENOENT:Animation command refers to non-existent image with id: 5 and number: 0")
    );
    // No id or number: no answer.
    assert_eq!(send(&mut t, "a=f,s=1,v=1", &fill(1, RED)), "");
    animated(&mut t, 1);
    assert_eq!(
        send(&mut t, "a=f,i=1,s=3,v=1", &fill(3, RED)),
        ans("i=1,r=2;EINVAL:Frame width 3 larger than image width: 2")
    );
    assert_eq!(
        send(&mut t, "a=f,i=1,s=2,v=1,c=7", &fill(2, RED)),
        ans("i=1,r=2;EINVAL:No frame with number: 7 found")
    );
    assert_eq!(
        send(&mut t, "a=f,i=1,s=2,v=1", &fill(1, RED)),
        ans("i=1,r=2;ENODATA:Insufficient image data: 4 < 8")
    );
    assert_eq!(
        send(&mut t, "a=f,i=1,f=8,s=2,v=1", &[1, 2]),
        ans("i=1,r=2;EINVAL:Animation is not supported for indexed color images")
    );
    send(&mut t, "a=t,i=2,f=8,s=1,v=1,q=2", &[1]);
    assert_eq!(
        send(&mut t, "a=f,i=2,s=1,v=1", &fill(1, RED)),
        ans("i=2,r=1;EINVAL:Animation is not supported for indexed color images")
    );
    assert_eq!(
        send(&mut t, "a=a,i=9,s=3", &[]),
        ans("i=9;ENOENT:Animation command refers to non-existent image with id: 9 and number: 0")
    );
}

#[test]
fn chunked_frames() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    let px = fill(2, GREEN);
    assert_eq!(send(&mut t, "a=f,i=1,s=2,v=1,m=1", &px[..3]), "");
    // Continuations need not repeat the action.
    assert_eq!(send(&mut t, "m=1", &px[3..6]), "");
    assert_eq!(send(&mut t, "a=f,m=0", &px[6..]), ans("i=1,r=2;OK"));
    send(&mut t, "a=a,i=1,c=2", &[]);
    assert_eq!(shown(&mut t), px);
}

#[test]
fn png_and_compressed_frames() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,f=100,q=2", &png(2, 1, &fill(2, GREEN)));
    send(&mut t, "a=f,i=1,o=z,s=2,v=1,q=2", &zlib(&fill(2, BLUE)));
    send(&mut t, "a=a,i=1,c=2", &[]);
    assert_eq!(shown(&mut t), fill(2, GREEN));
    send(&mut t, "a=a,i=1,c=3", &[]);
    assert_eq!(shown(&mut t), fill(2, BLUE));
}

#[test]
fn running_animations_advance_with_time() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,z=100,q=2", &fill(2, GREEN));
    send(&mut t, "a=f,i=1,s=2,v=1,z=100,q=2", &fill(2, BLUE));
    // The root frame has no gap until given one.
    send(&mut t, "a=a,i=1,r=1,z=100", &[]);
    let start = Instant::now();
    send(&mut t, "a=a,i=1,s=3", &[]);
    let mut out = Vec::new();
    let due = t.image_draws(start, &mut out).unwrap();
    assert!(due >= start + Duration::from_millis(100));
    assert_eq!(shown_at(&mut t, start), fill(2, RED));
    let later = start + Duration::from_millis(150);
    assert_eq!(shown_at(&mut t, later), fill(2, GREEN));
    let later = later + Duration::from_millis(150);
    assert_eq!(shown_at(&mut t, later), fill(2, BLUE));
    // Loops back to the root frame.
    let later = later + Duration::from_millis(150);
    assert_eq!(shown_at(&mut t, later), fill(2, RED));
    // Stopped: stays.
    send(&mut t, "a=a,i=1,s=1", &[]);
    let later = later + Duration::from_millis(500);
    assert_eq!(shown_at(&mut t, later), fill(2, RED));
    assert_eq!(t.image_draws(later, &mut out), None);
}

#[test]
fn gapless_frames_are_skipped() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,z=-1,q=2", &fill(2, GREEN));
    send(&mut t, "a=f,i=1,s=2,v=1,z=50,q=2", &fill(2, BLUE));
    send(&mut t, "a=a,i=1,r=1,z=50,s=3", &[]);
    let later = Instant::now() + Duration::from_millis(60);
    assert_eq!(shown_at(&mut t, later), fill(2, BLUE));
}

#[test]
fn loop_counts_and_loading_mode() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,z=10,q=2", &fill(2, GREEN));
    // v=3: play two loops, then stop at the last frame.
    send(&mut t, "a=a,i=1,r=1,z=10,v=3,s=3", &[]);
    let mut now = Instant::now();
    let mut seen = Vec::new();
    for _ in 0..6 {
        now += Duration::from_millis(20);
        seen.push(shown_at(&mut t, now) == fill(2, GREEN));
    }
    assert_eq!(seen, [true, false, true, true, true, true]);

    // Loading mode waits at the last frame for more frames.
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,z=10,q=2", &fill(2, GREEN));
    send(&mut t, "a=a,i=1,r=1,z=10,s=2", &[]);
    let mut now = Instant::now();
    for _ in 0..3 {
        now += Duration::from_millis(20);
        shown_at(&mut t, now);
    }
    assert_eq!(shown_at(&mut t, now), fill(2, GREEN));
    send(&mut t, "a=f,i=1,s=2,v=1,z=10,q=2", &fill(2, BLUE));
    now += Duration::from_millis(20);
    assert_eq!(shown_at(&mut t, now), fill(2, BLUE));
}

#[test]
fn animations_advance_only_while_drawn() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,z=10,q=2", &fill(2, GREEN));
    send(&mut t, "a=a,i=1,r=1,z=10,s=3", &[]);
    // Scrolled out of view: nothing is drawn, nothing is due.
    t.advance(b"\x1b[5;1H\n\n\n\n\n");
    let mut out = Vec::new();
    let later = Instant::now() + Duration::from_millis(100);
    assert_eq!(t.image_draws(later, &mut out), None);
    assert!(out.is_empty());
}

#[test]
fn composing_frames() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,q=2", &[GREEN, BLUE].concat());
    // The blue pixel of frame 2 onto the left pixel of frame 1.
    assert_eq!(
        send(&mut t, "a=c,i=1,r=2,c=1,w=1,h=1,X=1,x=0", &[]),
        ans("i=1;OK")
    );
    assert_eq!(shown(&mut t), [BLUE, RED].concat());
    let err = |t: &mut Terminal, ctrl: &str| send(t, &format!("a=c,i=1,{ctrl}"), &[]);
    assert_eq!(
        err(&mut t, "r=3,c=1"),
        ans("i=1;ENOENT:No source frame number 3 exists in image id: 1")
    );
    assert_eq!(
        err(&mut t, "r=1,c=0"),
        ans("i=1;ENOENT:No destination frame number 0 exists in image id: 1")
    );
    assert_eq!(
        err(&mut t, "r=1,c=2,w=2,x=1"),
        ans("i=1;EINVAL:The destination rectangle is out of bounds")
    );
    assert_eq!(
        err(&mut t, "r=1,c=2,w=2,X=1"),
        ans("i=1;EINVAL:The source rectangle is out of bounds")
    );
    assert_eq!(
        err(&mut t, "r=2,c=2,w=2"),
        ans(
            "i=1;EINVAL:The source and destination rectangles overlap and the src and \
             destination frames are the same"
        )
    );
    // Same frame, rectangles apart: fine.
    assert_eq!(err(&mut t, "r=2,c=2,w=1,X=1,q=1"), "");
}

#[test]
fn deleting_frames() {
    let mut t = new_term(20, 5);
    animated(&mut t, 1);
    send(&mut t, "a=f,i=1,s=2,v=1,q=2", &fill(2, GREEN));
    send(&mut t, "a=f,i=1,s=2,v=1,q=2", &fill(2, BLUE));
    send(&mut t, "a=a,i=1,c=3", &[]);
    // Delete frame 2: the current frame (blue) is now number 2.
    send(&mut t, "a=d,d=f,i=1,r=2", &[]);
    assert_eq!(shown(&mut t), fill(2, BLUE));
    send(&mut t, "a=a,i=1,c=1", &[]);
    assert_eq!(shown(&mut t), fill(2, RED));
    // Without r the root frame goes.
    send(&mut t, "a=d,d=f,i=1", &[]);
    assert_eq!(shown(&mut t), fill(2, BLUE));
    // The last frame stays with d=f, d=F deletes the image.
    send(&mut t, "a=d,d=f,i=1", &[]);
    assert_eq!(count(&t), (1, 1));
    send(&mut t, "a=d,d=F,i=1", &[]);
    assert_eq!(count(&t), (0, 0));
}

#[test]
fn frames_count_against_the_quota() {
    // Three 2×1 frames, and the data of the next while it is composed.
    let config = TermConfig {
        image_memory_limit: 3 * 8 + 1024 + 8 + 4,
        ..TermConfig::default()
    };
    let mut t = new_term_with(20, 5, config);
    animated(&mut t, 1);
    assert_eq!(
        send(&mut t, "a=f,i=1,s=2,v=1", &fill(2, GREEN)),
        ans("i=1,r=2;OK")
    );
    assert_eq!(
        send(&mut t, "a=f,i=1,s=2,v=1", &fill(2, GREEN)),
        ans("i=1,r=3;OK")
    );
    assert_eq!(
        send(&mut t, "a=f,i=1,s=2,v=1", &fill(2, GREEN)),
        ans("i=1,r=4;ENOSPC:Cache size exceeded cannot add new frames")
    );
}

#[test]
fn animation_feature_queries() {
    let mut t = new_term(80, 24);
    assert_eq!(
        send(&mut t, "a=q,i=31,e=f,r=1,X=1", &[]),
        ans("i=31,e=f,r=1,X=1;OK")
    );
    assert_eq!(
        send(&mut t, "a=q,i=31,e=c,C=1", &[]),
        ans("i=31,e=c,C=1;OK")
    );
    assert_eq!(
        send(&mut t, "a=q,i=31,e=a,s=3", &[]),
        ans("i=31,e=a,s=3;OK")
    );
}

// ----- decoding outside the parse ----------------------------------------------------

#[test]
fn advance_until_image_stops_after_the_transmission() {
    let data = png(30, 40, &rgba(30, 40));
    let mut input = b"ab".to_vec();
    input.extend(gr("a=T,f=100,o=z,i=7", &zlib(&data)));
    input.extend(b"cd\x1b[6n");

    let mut t = new_term(80, 24);
    let (parsed, job) = t.advance_until_image(&input);
    let job = job.expect("stopped for the image");
    // Right after the command, which is not answered or stored yet.
    assert_eq!(&input[parsed..], b"cd\x1b[6n");
    assert_eq!(drain(&mut t), "");
    assert_eq!(count(&t), (0, 0));
    assert_eq!(cursor(&t), (2, 0));

    let decoded = job.decode(|room| t.make_image_room(room));
    t.finish_image(decoded);
    assert_eq!(drain(&mut t), ans("i=7;OK"));
    assert_eq!(count(&t), (1, 1));
    assert_eq!(draws(&mut t)[0].dst, rect(20.0, 0.0, 30.0, 40.0));
    // The cursor moved past the image (3 columns, 2 rows) before the
    // rest is parsed.
    let (parsed, job) = t.advance_until_image(&input[parsed..]);
    assert_eq!(parsed, 6);
    assert!(job.is_none());
    assert_eq!(drain(&mut t), "\x1b[2;8R");

    // All of it at once does the same.
    let mut whole = new_term(80, 24);
    whole.advance(&input);
    assert_eq!(drain(&mut whole), format!("{}\x1b[2;8R", ans("i=7;OK")));
    assert_eq!(draws(&mut whole)[0].dst, draws(&mut t)[0].dst);
    assert_eq!(cursor(&whole), cursor(&t));
}

#[test]
fn an_image_decoded_after_a_resize_goes_to_the_cursor_then() {
    let mut t = new_term(80, 24);
    t.advance(b"\r\n\r\nabc");
    let png = png(10, 20, &rgba(10, 20));
    let (_, job) = t.advance_until_image(&gr("a=T,f=100,i=1,q=2", &png));
    let job = job.expect("stopped for the image");
    // The window shrinks while the image is decoded: the cursor line
    // moves up.
    t.resize(size(80, 2));
    assert_eq!(cursor(&t), (3, 1));
    let decoded = job.decode(|room| t.make_image_room(room));
    t.finish_image(decoded);
    assert_eq!(draws(&mut t)[0].dst, rect(30.0, 20.0, 10.0, 20.0));
}

#[test]
fn an_image_decoded_after_images_were_turned_off_is_dropped() {
    let mut t = new_term(80, 24);
    let (_, job) = t.advance_until_image(&gr("a=T,f=100,i=1", &png(10, 20, &rgba(10, 20))));
    let decoded = job
        .expect("stopped for the image")
        .decode(|room| t.make_image_room(room));
    t.set_config(TermConfig {
        image_memory_limit: 0,
        ..TermConfig::default()
    });
    t.finish_image(decoded);
    assert_eq!(drain(&mut t), "");
    assert_eq!(count(&t), (0, 0));
    assert_eq!(cursor(&t), (0, 0));
}
