//! Links: URLs in the text and OSC 8 hyperlinks under a point.

mod common;

use common::*;
use meltty_term::{Hyperlink, Link, Point, UrlMatch};

fn p(line: u64, col: usize) -> Point {
    Point::new(line, col)
}

fn url(t: &meltty_term::Terminal, at: Point) -> Option<String> {
    t.url_at(at).map(|u| u.url)
}

#[test]
fn url_under_the_point() {
    let t = term(40, 4, b"see https://example.com/x?a=1 now");
    assert_eq!(
        t.url_at(p(0, 10)),
        Some(UrlMatch {
            url: "https://example.com/x?a=1".into(),
            start: p(0, 4),
            end: p(0, 28),
        })
    );
    assert_eq!(
        url(&t, p(0, 4)).as_deref(),
        Some("https://example.com/x?a=1")
    );
    assert_eq!(
        url(&t, p(0, 28)).as_deref(),
        Some("https://example.com/x?a=1")
    );
    assert_eq!(url(&t, p(0, 2)), None, "before it");
    assert_eq!(url(&t, p(0, 29)), None, "the space after it");
    assert_eq!(url(&t, p(0, 31)), None, "after it");
}

#[test]
fn supported_schemes() {
    for u in [
        "http://a.b",
        "https://a.b/c",
        "ftp://files.example.org/pub",
        "file:///etc/hosts",
        "mailto:someone@example.com",
    ] {
        let t = term(60, 4, format!("x {u} y").as_bytes());
        assert_eq!(url(&t, p(0, 3)).as_deref(), Some(u), "{u}");
    }
    let t = term(40, 4, b"gopher://a.b www.example.com");
    assert_eq!(url(&t, p(0, 3)), None);
    assert_eq!(url(&t, p(0, 15)), None);
}

#[test]
fn trailing_punctuation_is_not_part_of_the_url() {
    let t = term(
        60,
        4,
        b"Visit https://example.com/page. Or (https://x.y/a_(b)).",
    );
    assert_eq!(
        url(&t, p(0, 8)).as_deref(),
        Some("https://example.com/page")
    );
    assert_eq!(url(&t, p(0, 30)), None, "the period");
    assert_eq!(url(&t, p(0, 40)).as_deref(), Some("https://x.y/a_(b)"));
}

#[test]
fn urls_end_at_quotes_and_angle_brackets() {
    let t = term(60, 4, b"<a href=\"https://q.r/s\">x</a> <https://t.u>");
    assert_eq!(url(&t, p(0, 12)).as_deref(), Some("https://q.r/s"));
    assert_eq!(url(&t, p(0, 35)).as_deref(), Some("https://t.u"));
}

#[test]
fn urls_continue_across_soft_wraps() {
    let t = term(10, 4, b"go https://example.com/long/path end");
    // "go https:/" / "/example.c" / "om/long/pa" / "th end"
    let expected = Some(UrlMatch {
        url: "https://example.com/long/path".into(),
        start: p(0, 3),
        end: p(3, 1),
    });
    assert_eq!(t.url_at(p(0, 5)), expected);
    assert_eq!(t.url_at(p(2, 4)), expected);
    assert_eq!(t.url_at(p(3, 0)), expected);
    assert_eq!(t.url_at(p(3, 3)), None);
}

#[test]
fn urls_do_not_continue_across_hard_breaks() {
    let t = term(30, 4, b"https://a.b/c\r\nd/e");
    assert_eq!(url(&t, p(0, 3)).as_deref(), Some("https://a.b/c"));
    assert_eq!(url(&t, p(1, 0)), None);
}

#[test]
fn urls_with_wide_characters() {
    let t = term(40, 4, "https://例え.jp/パス x".as_bytes());
    let u = t.url_at(p(0, 9)).unwrap();
    assert_eq!(u.url, "https://例え.jp/パス");
    assert_eq!((u.start, u.end), (p(0, 0), p(0, 19)));
}

#[test]
fn several_urls_on_a_line() {
    let t = term(60, 4, b"https://one.example https://two.example");
    assert_eq!(url(&t, p(0, 3)).as_deref(), Some("https://one.example"));
    assert_eq!(url(&t, p(0, 25)).as_deref(), Some("https://two.example"));
}

#[test]
fn urls_in_history() {
    let mut t = new_term(30, 2);
    t.advance(b"https://old.example\r\n1\r\n2\r\n3");
    assert_eq!(url(&t, p(0, 2)).as_deref(), Some("https://old.example"));
}

#[test]
fn points_outside_the_grid() {
    let t = term(30, 2, b"https://a.b");
    assert_eq!(t.url_at(p(99, 0)), None);
    assert_eq!(t.url_at(p(0, 99)), None);
    assert_eq!(t.link_at(p(u64::MAX, usize::MAX)), None);
}

#[test]
fn hyperlink_at() {
    let t = term(
        30,
        4,
        b"a \x1b]8;id=x;https://h.example\x1b\\link\x1b]8;;\x1b\\ b",
    );
    let (id, link) = t.hyperlink_at(p(0, 3)).unwrap();
    assert_eq!(
        link,
        &Hyperlink {
            uri: "https://h.example".into(),
            id: Some("x".into())
        }
    );
    assert_eq!(t.hyperlink_at(p(0, 5)).map(|(i, _)| i), Some(id));
    assert_eq!(t.hyperlink_at(p(0, 1)), None);
    assert_eq!(t.hyperlink_at(p(0, 7)), None);
}

#[test]
fn hyperlink_on_a_wide_spacer() {
    let t = term(
        30,
        4,
        "\x1b]8;;https://w.example\x1b\\漢\x1b]8;;\x1b\\".as_bytes(),
    );
    assert_eq!(t.hyperlink_at(p(0, 1)).unwrap().1.uri, "https://w.example");
}

#[test]
fn hyperlinks_take_precedence_over_urls() {
    let t = term(
        60,
        4,
        b"\x1b]8;;https://real.example\x1b\\https://shown.example\x1b]8;;\x1b\\ https://plain.example",
    );
    let link = t.link_at(p(0, 3)).unwrap();
    assert_eq!(link.uri(), "https://real.example");
    assert!(matches!(link, Link::Hyperlink { .. }));
    let link = t.link_at(p(0, 25)).unwrap();
    assert_eq!(link.uri(), "https://plain.example");
    assert!(matches!(link, Link::Url(_)));
    assert_eq!(t.link_at(p(0, 21)), None, "the space between");
}
