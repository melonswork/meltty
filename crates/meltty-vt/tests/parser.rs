//! Parser state machine tests.
//!
//! Every input goes through [`parse`], which feeds it whole, byte by byte
//! and in pseudo-random chunks and asserts that all three produce the same
//! actions.

use meltty_vt::{Params, Parser, ParserConfig, Perform};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ev {
    /// Consecutive `print`/`print_str` calls, concatenated.
    Print(String),
    Exec(u8),
    Esc(Vec<u8>, char),
    /// Params rendered with their `Debug` form (`[1, 38:2::1:2:3]`).
    Csi(String, Vec<u8>, char),
    Osc(Vec<u8>, bool),
    Hook(String, Vec<u8>, char),
    /// Consecutive `put` calls, concatenated.
    Put(Vec<u8>),
    Unhook(bool),
    Apc(Vec<u8>),
}

#[derive(Default)]
struct Recorder {
    events: Vec<Ev>,
}

impl Recorder {
    fn push_text(&mut self, s: &str) {
        if let Some(Ev::Print(prev)) = self.events.last_mut() {
            prev.push_str(s);
        } else {
            self.events.push(Ev::Print(s.to_owned()));
        }
    }
}

impl Perform for Recorder {
    fn print(&mut self, c: char) {
        assert!(!c.is_ascii_control(), "control {c:?} printed");
        self.push_text(c.encode_utf8(&mut [0; 4]));
    }

    fn print_str(&mut self, s: &str) {
        assert!(!s.is_empty(), "empty print_str");
        assert!(
            !s.bytes().any(|b| b < 0x20 || b == 0x7F),
            "control in print_str {s:?}"
        );
        self.push_text(s);
    }

    fn execute(&mut self, byte: u8) {
        self.events.push(Ev::Exec(byte));
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        self.events
            .push(Ev::Esc(intermediates.to_vec(), byte as char));
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.events.push(Ev::Csi(
            format!("{params:?}"),
            intermediates.to_vec(),
            action as char,
        ));
    }

    fn osc_dispatch(&mut self, payload: &[u8], bell_terminated: bool) {
        self.events.push(Ev::Osc(payload.to_vec(), bell_terminated));
    }

    fn hook(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.events.push(Ev::Hook(
            format!("{params:?}"),
            intermediates.to_vec(),
            action as char,
        ));
    }

    fn put(&mut self, data: &[u8]) {
        assert!(!data.is_empty(), "empty put");
        if let Some(Ev::Put(prev)) = self.events.last_mut() {
            prev.extend_from_slice(data);
        } else {
            self.events.push(Ev::Put(data.to_vec()));
        }
    }

    fn unhook(&mut self, aborted: bool) {
        self.events.push(Ev::Unhook(aborted));
    }

    fn apc_dispatch(&mut self, payload: &[u8]) {
        self.events.push(Ev::Apc(payload.to_vec()));
    }
}

/// Small deterministic PRNG (xorshift64*), so tests need no dependencies.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn run(config: ParserConfig, chunks: &mut dyn Iterator<Item = &[u8]>) -> Vec<Ev> {
    let mut parser = Parser::with_config(config);
    let mut rec = Recorder::default();
    for chunk in chunks {
        parser.advance(&mut rec, chunk);
    }
    rec.events
}

fn parse_with(config: ParserConfig, input: &[u8]) -> Vec<Ev> {
    let whole = run(config, &mut std::iter::once(input));
    let bytewise = run(config, &mut input.chunks(1));
    assert_eq!(whole, bytewise, "byte-by-byte differs for {input:?}");
    for seed in 1..=4u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut rest = input;
        let mut chunks = Vec::new();
        while !rest.is_empty() {
            let n = 1 + rng.below(rest.len().min(7));
            let (a, b) = rest.split_at(n);
            chunks.push(a);
            rest = b;
        }
        let chunked = run(config, &mut chunks.into_iter());
        assert_eq!(
            whole, chunked,
            "chunked (seed {seed}) differs for {input:?}"
        );
    }
    whole
}

fn parse(input: &[u8]) -> Vec<Ev> {
    parse_with(ParserConfig::default(), input)
}

fn print(s: &str) -> Ev {
    Ev::Print(s.to_owned())
}

fn csi(params: &str, intermediates: &[u8], action: char) -> Ev {
    Ev::Csi(params.to_owned(), intermediates.to_vec(), action)
}

// ----- ground state, text and UTF-8 ----------------------------------------

#[test]
fn ascii_text_is_one_run() {
    assert_eq!(parse(b"hello world"), [print("hello world")]);
}

#[test]
fn c0_controls_execute_between_text() {
    assert_eq!(
        parse(b"a\rb\nc\x07d\x08e\tf"),
        [
            print("a"),
            Ev::Exec(b'\r'),
            print("b"),
            Ev::Exec(b'\n'),
            print("c"),
            Ev::Exec(0x07),
            print("d"),
            Ev::Exec(0x08),
            print("e"),
            Ev::Exec(b'\t'),
            print("f"),
        ]
    );
}

#[test]
fn nul_and_other_c0_are_executed() {
    assert_eq!(
        parse(b"\x00\x01\x1f"),
        [Ev::Exec(0), Ev::Exec(1), Ev::Exec(0x1f)]
    );
}

#[test]
fn del_is_ignored_in_ground() {
    assert_eq!(parse(b"a\x7fb"), [print("ab")]);
}

#[test]
fn valid_utf8_prints() {
    assert_eq!(
        parse("zażółć 漢字 👍🏽".as_bytes()),
        [print("zażółć 漢字 👍🏽")]
    );
}

#[test]
fn utf8_split_across_calls() {
    let s = "€𝄞ł";
    let bytes = s.as_bytes();
    for split in 0..=bytes.len() {
        let (a, b) = bytes.split_at(split);
        let ev = run(ParserConfig::default(), &mut [a, b].into_iter());
        assert_eq!(ev, [print(s)], "split at {split}");
    }
}

#[test]
fn invalid_utf8_becomes_replacement() {
    // Lone continuation byte, overlong encoding, surrogate, too large.
    assert_eq!(parse(b"a\x80b"), [print("a\u{FFFD}b")]);
    assert_eq!(parse(b"\xC0\xAF"), [print("\u{FFFD}\u{FFFD}")]);
    assert_eq!(parse(b"\xED\xA0\x80"), [print("\u{FFFD}\u{FFFD}\u{FFFD}")]);
    assert_eq!(parse(b"\xF5\x80"), [print("\u{FFFD}\u{FFFD}")]);
    assert_eq!(parse(b"\xFF"), [print("\u{FFFD}")]);
}

#[test]
fn truncated_utf8_sequence_is_one_replacement() {
    // E2 82 is the start of €; 'A' interrupts it.
    assert_eq!(parse(b"\xE2\x82A"), [print("\u{FFFD}A")]);
    // F0 9F 98 is 3/4 of an emoji; a new lead byte interrupts it.
    assert_eq!(parse(b"\xF0\x9F\x98\xE2\x82\xAC"), [print("\u{FFFD}€")]);
}

#[test]
fn control_interrupts_utf8_sequence() {
    assert_eq!(parse(b"\xE2\x82\n"), [print("\u{FFFD}"), Ev::Exec(b'\n')]);
    assert_eq!(
        parse(b"\xE2\x1b[m"),
        [print("\u{FFFD}"), csi("[]", b"", 'm')]
    );
}

#[test]
fn c1_bytes_are_not_controls() {
    // 0x9B would be an 8-bit CSI; in a UTF-8 terminal it is invalid text.
    assert_eq!(parse(b"\x9b31m"), [print("\u{FFFD}31m")]);
    assert_eq!(parse(b"\x90q\x9c"), [print("\u{FFFD}q\u{FFFD}")]);
}

#[test]
fn c1_code_points_encoded_as_utf8_are_printed() {
    // U+009B encoded properly is a valid scalar; the terminal decides what
    // to do with it, the parser must not treat it as CSI.
    assert_eq!(parse("\u{9b}31m".as_bytes()), [print("\u{9b}31m")]);
}

// ----- escape sequences ----------------------------------------------------

#[test]
fn esc_dispatch_simple() {
    assert_eq!(
        parse(b"\x1b7\x1b8\x1bM\x1bc"),
        [
            Ev::Esc(vec![], '7'),
            Ev::Esc(vec![], '8'),
            Ev::Esc(vec![], 'M'),
            Ev::Esc(vec![], 'c'),
        ]
    );
}

#[test]
fn esc_with_intermediates() {
    assert_eq!(
        parse(b"\x1b(0\x1b)B\x1b#8\x1b%G"),
        [
            Ev::Esc(vec![b'('], '0'),
            Ev::Esc(vec![b')'], 'B'),
            Ev::Esc(vec![b'#'], '8'),
            Ev::Esc(vec![b'%'], 'G'),
        ]
    );
}

#[test]
fn esc_too_many_intermediates_is_ignored() {
    assert_eq!(parse(b"\x1b(((0x"), [print("x")]);
}

#[test]
fn c0_inside_escape_is_executed() {
    assert_eq!(
        parse(b"\x1b(\n0"),
        [Ev::Exec(b'\n'), Ev::Esc(vec![b'('], '0')]
    );
}

#[test]
fn esc_restarts_escape() {
    assert_eq!(parse(b"\x1b(\x1b7"), [Ev::Esc(vec![], '7')]);
    assert_eq!(parse(b"\x1b[12\x1b[m"), [csi("[]", b"", 'm')]);
}

#[test]
fn can_and_sub_abort_sequences() {
    assert_eq!(parse(b"\x1b[12\x18m"), [Ev::Exec(0x18), print("m")]);
    assert_eq!(parse(b"\x1b(\x1a0"), [Ev::Exec(0x1a), print("0")]);
}

#[test]
fn del_is_ignored_inside_sequences() {
    assert_eq!(parse(b"\x1b[1\x7f;2H"), [csi("[1, 2]", b"", 'H')]);
}

#[test]
fn high_byte_abandons_escape() {
    assert_eq!(parse("\x1bé".as_bytes()), [print("é")]);
}

// ----- CSI -----------------------------------------------------------------

#[test]
fn csi_without_params() {
    assert_eq!(parse(b"\x1b[m"), [csi("[]", b"", 'm')]);
    assert_eq!(parse(b"\x1b[H"), [csi("[]", b"", 'H')]);
}

#[test]
fn csi_with_params() {
    assert_eq!(parse(b"\x1b[1;31m"), [csi("[1, 31]", b"", 'm')]);
    assert_eq!(parse(b"\x1b[10;20H"), [csi("[10, 20]", b"", 'H')]);
}

#[test]
fn csi_omitted_params_are_distinguishable() {
    assert_eq!(parse(b"\x1b[;5H"), [csi("[, 5]", b"", 'H')]);
    assert_eq!(parse(b"\x1b[5;H"), [csi("[5, ]", b"", 'H')]);
    assert_eq!(parse(b"\x1b[0;0H"), [csi("[0, 0]", b"", 'H')]);
}

#[test]
fn csi_colon_subparams() {
    assert_eq!(
        parse(b"\x1b[38:2::255:128:0m"),
        [csi("[38:2::255:128:0]", b"", 'm')]
    );
    assert_eq!(parse(b"\x1b[4:3m"), [csi("[4:3]", b"", 'm')]);
    assert_eq!(
        parse(b"\x1b[1;58:5:196;4:5m"),
        [csi("[1, 58:5:196, 4:5]", b"", 'm')]
    );
}

#[test]
fn csi_private_marker_is_first_intermediate() {
    assert_eq!(parse(b"\x1b[?25h"), [csi("[25]", b"?", 'h')]);
    assert_eq!(parse(b"\x1b[>4;2m"), [csi("[4, 2]", b">", 'm')]);
    assert_eq!(parse(b"\x1b[<1u"), [csi("[1]", b"<", 'u')]);
    assert_eq!(parse(b"\x1b[=5;1u"), [csi("[5, 1]", b"=", 'u')]);
    assert_eq!(parse(b"\x1b[?u"), [csi("[]", b"?", 'u')]);
}

#[test]
fn csi_intermediates() {
    assert_eq!(parse(b"\x1b[2 q"), [csi("[2]", b" ", 'q')]);
    assert_eq!(parse(b"\x1b[!p"), [csi("[]", b"!", 'p')]);
    assert_eq!(parse(b"\x1b[?2026$p"), [csi("[2026]", b"?$", 'p')]);
    assert_eq!(parse(b"\x1b[4$p"), [csi("[4]", b"$", 'p')]);
}

#[test]
fn csi_private_marker_after_params_is_ignored() {
    assert_eq!(parse(b"\x1b[1?hx"), [print("x")]);
}

#[test]
fn csi_param_after_intermediate_is_ignored() {
    assert_eq!(parse(b"\x1b[1 2qx"), [print("x")]);
}

#[test]
fn csi_too_many_intermediates_is_ignored() {
    assert_eq!(parse(b"\x1b[?$$px"), [print("x")]);
}

#[test]
fn csi_ignore_consumes_until_final() {
    assert_eq!(parse(b"\x1b[1?2;3;4mok"), [print("ok")]);
}

#[test]
fn c0_inside_csi_is_executed() {
    assert_eq!(
        parse(b"\x1b[1\r;2H"),
        [Ev::Exec(b'\r'), csi("[1, 2]", b"", 'H')]
    );
    assert_eq!(parse(b"\x1b[1?\n2mx"), [Ev::Exec(b'\n'), print("x")]);
}

#[test]
fn csi_params_saturate() {
    assert_eq!(
        parse(b"\x1b[99999999999999999999;70000H"),
        [csi("[65535, 65535]", b"", 'H')]
    );
}

#[test]
fn csi_many_params_are_capped() {
    let mut s = b"\x1b[".to_vec();
    for i in 0..200 {
        s.extend_from_slice(format!("{i};").as_bytes());
    }
    s.push(b'm');
    let ev = parse(&s);
    assert_eq!(ev.len(), 1);
    let Ev::Csi(params, _, 'm') = &ev[0] else {
        panic!("expected csi, got {ev:?}");
    };
    let expected: Vec<String> = (0..32).map(|i| i.to_string()).collect();
    assert_eq!(params, &format!("[{}]", expected.join(", ")));
}

#[test]
fn thirty_two_params_fit() {
    let params: Vec<String> = (1..=32).map(|i| i.to_string()).collect();
    let s = format!("\x1b[{}m", params.join(";"));
    assert_eq!(
        parse(s.as_bytes()),
        [csi(&format!("[{}]", params.join(", ")), b"", 'm')]
    );
}

// ----- OSC -----------------------------------------------------------------

#[test]
fn osc_bel_terminated() {
    assert_eq!(
        parse(b"\x1b]0;title\x07x"),
        [Ev::Osc(b"0;title".to_vec(), true), print("x")]
    );
}

#[test]
fn osc_st_terminated() {
    assert_eq!(
        parse(b"\x1b]8;;http://x\x1b\\y"),
        [Ev::Osc(b"8;;http://x".to_vec(), false), print("y")]
    );
}

#[test]
fn osc_keeps_utf8_and_c1_bytes() {
    assert_eq!(
        parse("\x1b]2;zażółć\x07".as_bytes()),
        [Ev::Osc("2;zażółć".as_bytes().to_vec(), true)]
    );
    assert_eq!(
        parse(b"\x1b]2;\x9c\xff\x07"),
        [Ev::Osc(b"2;\x9c\xff".to_vec(), true)]
    );
}

#[test]
fn osc_empty() {
    assert_eq!(parse(b"\x1b]\x07"), [Ev::Osc(vec![], true)]);
}

#[test]
fn osc_ignores_other_c0() {
    assert_eq!(
        parse(b"\x1b]0;a\nb\x00c\x07"),
        [Ev::Osc(b"0;abc".to_vec(), true)]
    );
}

#[test]
fn osc_aborted_by_can_and_sub() {
    assert_eq!(parse(b"\x1b]0;abc\x18x"), [Ev::Exec(0x18), print("x")]);
    assert_eq!(parse(b"\x1b]0;abc\x1ax"), [Ev::Exec(0x1a), print("x")]);
}

#[test]
fn osc_aborted_by_esc_restarts() {
    assert_eq!(
        parse(b"\x1b]0;abc\x1b[1mx"),
        [csi("[1]", b"", 'm'), print("x")]
    );
}

#[test]
fn osc_over_cap_is_dropped() {
    let config = ParserConfig {
        max_osc_len: 8,
        ..ParserConfig::default()
    };
    assert_eq!(
        parse_with(config, b"\x1b]0;12345678\x07x\x1b]0;123456\x07"),
        [print("x"), Ev::Osc(b"0;123456".to_vec(), true)]
    );
}

#[test]
fn osc_large_payload() {
    let mut s = b"\x1b]1337;File=:".to_vec();
    s.extend(std::iter::repeat_n(b'A', 100_000));
    s.extend_from_slice(b"\x1b\\");
    let ev = run(ParserConfig::default(), &mut std::iter::once(&s[..]));
    assert_eq!(ev.len(), 1);
    let Ev::Osc(payload, false) = &ev[0] else {
        panic!("expected osc");
    };
    assert_eq!(payload.len(), 100_000 + b"1337;File=:".len());
}

// ----- APC, SOS, PM --------------------------------------------------------

#[test]
fn apc_dispatch_kitty_graphics() {
    assert_eq!(
        parse(b"\x1b_Ga=T,f=100;iVBORw0KGgo=\x1b\\z"),
        [Ev::Apc(b"Ga=T,f=100;iVBORw0KGgo=".to_vec()), print("z")]
    );
}

#[test]
fn apc_is_not_terminated_by_bel() {
    assert_eq!(parse(b"\x1b_Gab\x07cd\x1b\\"), [Ev::Apc(b"Gabcd".to_vec())]);
}

#[test]
fn apc_over_cap_is_dropped() {
    let config = ParserConfig {
        max_apc_len: 4,
        ..ParserConfig::default()
    };
    assert_eq!(
        parse_with(config, b"\x1b_Gabcd\x1b\\\x1b_Gabc\x1b\\x"),
        [Ev::Apc(b"Gabc".to_vec()), print("x")]
    );
}

#[test]
fn apc_aborted_by_can() {
    assert_eq!(parse(b"\x1b_Gab\x18x"), [Ev::Exec(0x18), print("x")]);
}

#[test]
fn sos_and_pm_are_discarded() {
    assert_eq!(parse(b"\x1bXsecret\x1b\\a"), [print("a")]);
    assert_eq!(parse(b"\x1b^privacy\x07msg\x1b\\b"), [print("b")]);
}

// ----- DCS -----------------------------------------------------------------

#[test]
fn dcs_hook_put_unhook() {
    assert_eq!(
        parse(b"\x1bP0;1q#0;2;0;0;0#0~~@@\x1b\\x"),
        [
            Ev::Hook("[0, 1]".into(), vec![], 'q'),
            Ev::Put(b"#0;2;0;0;0#0~~@@".to_vec()),
            Ev::Unhook(false),
            print("x"),
        ]
    );
}

#[test]
fn dcs_with_intermediates_and_private_marker() {
    assert_eq!(
        parse(b"\x1bP+q544e\x1b\\"),
        [
            Ev::Hook("[]".into(), vec![b'+'], 'q'),
            Ev::Put(b"544e".to_vec()),
            Ev::Unhook(false),
        ]
    );
    assert_eq!(
        parse(b"\x1bP$qm\x1b\\"),
        [
            Ev::Hook("[]".into(), vec![b'$'], 'q'),
            Ev::Put(b"m".to_vec()),
            Ev::Unhook(false),
        ]
    );
    assert_eq!(
        parse(b"\x1bP=1s\x1b\\"),
        [Ev::Hook("[1]".into(), vec![b'='], 's'), Ev::Unhook(false),]
    );
}

#[test]
fn dcs_passes_c0_and_high_bytes() {
    assert_eq!(
        parse(b"\x1bPq\r\n\x07\xff\x7fz\x1b\\"),
        [
            Ev::Hook("[]".into(), vec![], 'q'),
            Ev::Put(b"\r\n\x07\xffz".to_vec()),
            Ev::Unhook(false),
        ]
    );
}

#[test]
fn dcs_aborted_by_can() {
    assert_eq!(
        parse(b"\x1bPqabc\x18x"),
        [
            Ev::Hook("[]".into(), vec![], 'q'),
            Ev::Put(b"abc".to_vec()),
            Ev::Unhook(true),
            Ev::Exec(0x18),
            print("x"),
        ]
    );
}

#[test]
fn dcs_aborted_by_esc_restarts() {
    assert_eq!(
        parse(b"\x1bPqab\x1b[2Jx"),
        [
            Ev::Hook("[]".into(), vec![], 'q'),
            Ev::Put(b"ab".to_vec()),
            Ev::Unhook(true),
            csi("[2]", b"", 'J'),
            print("x"),
        ]
    );
}

#[test]
fn dcs_c0_in_entry_is_ignored() {
    assert_eq!(
        parse(b"\x1bP1\n;2q\x1b\\"),
        [Ev::Hook("[1, 2]".into(), vec![], 'q'), Ev::Unhook(false),]
    );
}

#[test]
fn invalid_dcs_is_ignored_up_to_st() {
    // A private marker after a parameter makes the DCS invalid. Its data
    // is dropped, and its ST does not leak out as `ESC \`.
    assert_eq!(parse(b"\x1bP1?q data \x1b\\x"), [print("x")]);
    assert_eq!(parse(b"\x1bP1 2q data \x1b\\x"), [print("x")]);
    assert_eq!(parse(b"\x1bP$$$q data \x1b\\x"), [print("x")]);
}

#[test]
fn invalid_dcs_aborted_by_can() {
    assert_eq!(parse(b"\x1bP1?qdata\x18x"), [Ev::Exec(0x18), print("x")]);
}

#[test]
fn dcs_large_payload_is_streamed() {
    struct Count {
        bytes: usize,
        puts: usize,
    }
    impl Perform for Count {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
        fn put(&mut self, data: &[u8]) {
            self.bytes += data.len();
            self.puts += 1;
        }
    }
    let mut parser = Parser::new();
    let mut count = Count { bytes: 0, puts: 0 };
    parser.advance(&mut count, b"\x1bPq");
    let chunk = vec![b'~'; 64 * 1024];
    for _ in 0..64 {
        parser.advance(&mut count, &chunk);
    }
    parser.advance(&mut count, b"\x1b\\");
    assert_eq!(count.bytes, 64 * 64 * 1024);
    assert_eq!(count.puts, 64);
    // DCS data is never buffered.
    assert_eq!(parser.string_capacity(), 0);
}

// ----- interleaving ----------------------------------------------------------

#[test]
fn st_alone_is_an_escape() {
    assert_eq!(parse(b"\x1b\\"), [Ev::Esc(vec![], '\\')]);
}

#[test]
fn mixed_stream() {
    assert_eq!(
        parse(b"\x1b[1;32mok\x1b[0m \x1b]0;t\x07\xe2\x9c\x93\r\n"),
        [
            csi("[1, 32]", b"", 'm'),
            print("ok"),
            csi("[0]", b"", 'm'),
            print(" "),
            Ev::Osc(b"0;t".to_vec(), true),
            print("✓"),
            Ev::Exec(b'\r'),
            Ev::Exec(b'\n'),
        ]
    );
}

#[test]
fn is_ground_tracks_state() {
    struct Nop;
    impl Perform for Nop {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
    }
    let mut parser = Parser::new();
    assert!(parser.is_ground());
    parser.advance(&mut Nop, b"\x1b[");
    assert!(!parser.is_ground());
    parser.advance(&mut Nop, b"m");
    assert!(parser.is_ground());
    parser.advance(&mut Nop, b"\xe2");
    assert!(!parser.is_ground());
    parser.advance(&mut Nop, b"\x82\xac");
    assert!(parser.is_ground());
}

// ----- robustness --------------------------------------------------------------

/// Bytes that drive the state machine into interesting places.
const INTERESTING: &[u8] = b"\x1b\x1b\x1b[[]]P_X^\\\x07\x18\x1a\x7f\x9b\x90\x9c\xc3\xe2\x82\xf0\x9f;:;:0123456789?>=<$ !qmhHu\r\n\t";

fn random_input(rng: &mut Rng, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            if rng.below(3) == 0 {
                (rng.next() & 0xff) as u8
            } else {
                INTERESTING[rng.below(INTERESTING.len())]
            }
        })
        .collect()
}

#[test]
fn random_bytes_chunked_like_whole() {
    let config = ParserConfig {
        max_osc_len: 64,
        max_apc_len: 64,
    };
    for seed in 1..=64u64 {
        let mut rng = Rng(seed.wrapping_mul(0xA076_1D64_78BD_642F) | 1);
        let input = random_input(&mut rng, 2000);
        parse_with(config, &input);
    }
}

#[test]
fn random_bytes_bounded_memory() {
    struct Nop;
    impl Perform for Nop {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
    }
    let config = ParserConfig {
        max_osc_len: 1024,
        max_apc_len: 4096,
    };
    let mut parser = Parser::with_config(config);
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    for _ in 0..200 {
        let input = random_input(&mut rng, 10_000);
        parser.advance(&mut Nop, &input);
        assert!(parser.string_capacity() <= 4096);
    }
    // An endless OSC never grows past its cap.
    parser.advance(&mut Nop, b"\x18\x1b]0;");
    let junk = vec![b'a'; 100_000];
    for _ in 0..10 {
        parser.advance(&mut Nop, &junk);
        assert!(parser.string_capacity() <= 1024);
    }
    // And the parser recovers afterwards.
    parser.advance(&mut Nop, b"\x07");
    assert!(parser.is_ground());
}

#[test]
fn string_capacity_never_exceeds_cap() {
    struct Nop;
    impl Perform for Nop {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
    }
    let cap = 100_000;
    let mut parser = Parser::with_config(ParserConfig {
        max_osc_len: cap,
        max_apc_len: cap,
    });
    parser.advance(&mut Nop, b"\x1b]1337;");
    for _ in 0..99 {
        parser.advance(&mut Nop, &[b'x'; 999]);
        assert!(parser.string_capacity() <= cap);
    }
}

// ----- pausing ----------------------------------------------------------------

/// A recorder that pauses the parser after every OSC and APC.
#[derive(Default)]
struct Pausing {
    rec: Recorder,
    pause: bool,
}

impl Perform for Pausing {
    fn print(&mut self, c: char) {
        self.rec.print(c);
    }

    fn print_str(&mut self, s: &str) {
        self.rec.print_str(s);
    }

    fn execute(&mut self, byte: u8) {
        self.rec.execute(byte);
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        self.rec.esc_dispatch(intermediates, byte);
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], action: u8) {
        self.rec.csi_dispatch(params, intermediates, action);
    }

    fn osc_dispatch(&mut self, payload: &[u8], bell_terminated: bool) {
        self.rec.osc_dispatch(payload, bell_terminated);
        self.pause = true;
    }

    fn apc_dispatch(&mut self, payload: &[u8]) {
        self.rec.apc_dispatch(payload);
        self.pause = true;
    }

    fn paused(&self) -> bool {
        self.pause
    }
}

/// Feed `chunks` with `advance_until_paused`, resuming after each pause.
/// Returns the events and, for each pause, the offset in the whole
/// input where it stopped and the number of events by then.
fn run_pausing(chunks: &[&[u8]]) -> (Vec<Ev>, Vec<(usize, usize)>) {
    let mut parser = Parser::new();
    let mut p = Pausing::default();
    let mut pauses = Vec::new();
    let mut offset = 0;
    for chunk in chunks {
        let mut rest = *chunk;
        loop {
            let n = parser.advance_until_paused(&mut p, rest);
            assert!(n <= rest.len());
            offset += n;
            rest = &rest[n..];
            if p.pause {
                pauses.push((offset, p.rec.events.len()));
                p.pause = false;
            } else {
                assert!(rest.is_empty(), "stopped without a pause");
            }
            if rest.is_empty() {
                break;
            }
        }
    }
    (p.rec.events, pauses)
}

#[test]
fn advance_until_paused_stops_right_after_the_pausing_sequence() {
    let input: &[u8] = b"a\x1b]0;t\x07b\x1b_Gx\x1b\\\x1b[1mc\x1b]1;u\x1b\\d";
    let expected = parse(input);
    let (events, pauses) = run_pausing(&[input]);
    assert_eq!(events, expected);
    // Right after each terminator, with nothing after it parsed yet.
    let ends: Vec<usize> = [b"\x07b".as_slice(), b"\\\x1b[1m", b"\\d"]
        .iter()
        .map(|after| {
            let at = input
                .windows(after.len())
                .position(|w| w == *after)
                .unwrap();
            at + 1
        })
        .collect();
    assert_eq!(pauses, [(ends[0], 2), (ends[1], 4), (ends[2], 7)]);

    // Split anywhere, it pauses at the same places.
    let bytewise: Vec<&[u8]> = input.chunks(1).collect();
    assert_eq!(run_pausing(&bytewise), (expected.clone(), pauses.clone()));
    for at in 0..input.len() {
        let (a, b) = input.split_at(at);
        assert_eq!(run_pausing(&[a, b]), (expected.clone(), pauses.clone()));
    }
}

#[test]
fn advance_never_pauses() {
    let input = b"\x1b]0;t\x07b";
    let mut parser = Parser::new();
    let mut p = Pausing::default();
    parser.advance(&mut p, input);
    assert_eq!(p.rec.events, parse(input));
}
