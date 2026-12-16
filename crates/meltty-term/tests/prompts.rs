//! Semantic prompts (OSC 133): row marks, command tracking and
//! navigation.

mod common;

use common::*;
use meltty_term::{Direction, Point, RowFlags, TermEvent, Terminal};

/// A shell cycle: prompt, command line, output, exit status.
fn cycle(command: &str, output: &str, exit: i32) -> String {
    format!(
        "\x1b]133;A\x07$ \x1b]133;B\x07{command}\r\n\x1b]133;C\x07{output}\x1b]133;D;{exit}\x07"
    )
}

/// Flags of the screen rows.
fn row_flags(t: &Terminal) -> Vec<RowFlags> {
    t.grid().screen().map(|(_, row)| row.flags()).collect()
}

fn line_of_screen_row(t: &Terminal, y: usize) -> u64 {
    t.grid().screen_top_line() + y as u64
}

#[test]
fn marks_prompt_input_and_output_rows() {
    let input = cycle("ls", "a\r\nb\r\n", 0);
    let t = term(20, 6, input.as_bytes());
    let flags = row_flags(&t);
    assert_eq!(flags[0], RowFlags::PROMPT | RowFlags::INPUT);
    assert_eq!(flags[1], RowFlags::OUTPUT);
    assert_eq!(flags[2], RowFlags::empty());
    assert_eq!(screen_str(&t), "$ ls|a|b");
}

#[test]
fn command_finished_event_with_exit_code() {
    let input = cycle("false", "", 1);
    let (_, events) = feed(20, 6, input.as_bytes());
    assert_eq!(events, [TermEvent::CommandFinished { exit_code: Some(1) }]);
}

#[test]
fn d_without_exit_code() {
    let input = b"\x1b]133;A\x07$ \x1b]133;B\x07x\r\n\x1b]133;C\x07out\r\n\x1b]133;D\x07";
    let (t, events) = feed(20, 6, input);
    assert_eq!(events, [TermEvent::CommandFinished { exit_code: None }]);
    assert_eq!(t.last_command().unwrap().exit_code, None);
}

#[test]
fn d_with_options() {
    let input = b"\x1b]133;A;aid=42\x07\x1b]133;C\x07\x1b]133;D;130;aid=42;err=SIGINT\x07";
    let (t, events) = feed(20, 6, input);
    assert_eq!(
        events,
        [TermEvent::CommandFinished {
            exit_code: Some(130)
        }]
    );
    let last = t.last_command().unwrap();
    assert_eq!(last.exit_code, Some(130));
    assert_eq!(last.aid.as_deref(), Some("42"));
    let (_, events) = feed(20, 6, b"\x1b]133;C\x07\x1b]133;D;aid=1\x07");
    assert_eq!(events, [TermEvent::CommandFinished { exit_code: None }]);
}

#[test]
fn last_command_records_points() {
    let input = cycle("ls", "a\r\nb\r\n", 0);
    let t = term(20, 6, input.as_bytes());
    let last = t.last_command().unwrap();
    let top = line_of_screen_row(&t, 0);
    assert_eq!(last.prompt, Some(Point::new(top, 0)));
    assert_eq!(last.input, Some(Point::new(top, 2)));
    assert_eq!(last.output, Some(Point::new(top + 1, 0)));
    assert_eq!(last.end, Some(Point::new(top + 3, 0)));
    assert_eq!(last.exit_code, Some(0));
    assert!(t.current_command().is_none());
}

#[test]
fn current_command_while_running() {
    let input = b"\x1b]133;A\x07$ \x1b]133;B\x07sleep 9\r\n\x1b]133;C\x07";
    let t = term(20, 6, input);
    let current = t.current_command().unwrap();
    assert!(current.output.is_some());
    assert!(current.end.is_none());
    assert!(t.last_command().is_none());
}

#[test]
fn empty_command_line_is_not_a_command() {
    // fish sends D after an empty command line, without C.
    let input = [
        cycle("ls", "x\r\n", 0).as_bytes(),
        b"\x1b]133;A\x07$ \x1b]133;B\x07\r\n\x1b]133;D\x07",
    ]
    .concat();
    let (t, events) = feed(20, 8, &input);
    assert_eq!(events, [TermEvent::CommandFinished { exit_code: Some(0) }]);
    assert_eq!(
        t.last_command().unwrap().command_line,
        None,
        "still the ls command"
    );
    assert!(t.last_command().unwrap().output.is_some());
}

#[test]
fn command_line_from_c() {
    let t = term(20, 6, b"\x1b]133;C;cmdline_url=echo%20hi%3Bx\x07");
    assert_eq!(
        t.current_command().unwrap().command_line.as_deref(),
        Some("echo hi;x")
    );
    let t = term(20, 6, b"\x1b]133;C;cmdline=ls\\ -l\x07");
    assert_eq!(
        t.current_command().unwrap().command_line.as_deref(),
        Some("ls\\ -l")
    );
}

#[test]
fn new_prompt_ends_an_unfinished_command() {
    let input = b"\x1b]133;A\x07$ \x1b]133;C\x07out\r\n\x1b]133;A\x07$ ";
    let (t, events) = feed(20, 6, input);
    assert!(events.is_empty(), "no D, no event");
    assert!(t.last_command().unwrap().output.is_some());
    assert!(t.current_command().unwrap().output.is_none());
}

#[test]
fn a_does_a_fresh_line() {
    let t = term(20, 6, b"partial\x1b]133;A\x07$ ");
    assert_eq!(screen_str(&t), "partial|$");
    assert_eq!(row_flags(&t)[1], RowFlags::PROMPT);
    let t = term(20, 6, b"\x1b]133;A\x07$ ");
    assert_eq!(cursor(&t), (2, 0), "already at the start of a line");
    let t = term(5, 6, b"abcde\x1b]133;A\x07$");
    assert_eq!(
        screen_str(&t),
        "abcde|$",
        "pending wrap counts as not at the start"
    );
}

#[test]
fn p_has_no_fresh_line_and_l_has_only_that() {
    let t = term(20, 6, b"x\x1b]133;P;k=i\x07$ ");
    assert_eq!(screen_str(&t), "x$");
    assert_eq!(row_flags(&t)[0], RowFlags::PROMPT);
    let t = term(20, 6, b"x\x1b]133;L\x07y\x1b]133;L\x07\x1b]133;L\x07");
    assert_eq!(screen_str(&t), "x|y");
    assert_eq!(cursor(&t), (0, 2));
}

#[test]
fn prompt_kinds() {
    let input = b"\x1b]133;A\x07$ for x\r\n\x1b]133;A;k=s\x07> do\r\n\x1b]133;A;k=c\x07> \x1b]133;A;k=r\x07";
    let t = term(20, 6, input);
    let flags = row_flags(&t);
    assert_eq!(flags[0], RowFlags::PROMPT);
    assert_eq!(flags[1], RowFlags::PROMPT_CONTINUATION);
    assert_eq!(flags[2], RowFlags::PROMPT_CONTINUATION);
    assert_eq!(
        cursor(&t),
        (2, 2),
        "a right prompt does not move the cursor"
    );
    let prompt = t.current_command().unwrap().prompt.unwrap();
    assert_eq!(
        prompt.line,
        line_of_screen_row(&t, 0),
        "continuations keep the command"
    );
}

#[test]
fn marks_are_ignored_on_the_alternate_screen() {
    let (t, events) = feed(
        20,
        6,
        b"\x1b[?1049h\x1b]133;A\x07x\x1b]133;C\x07\x1b]133;D;0\x07",
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TermEvent::CommandFinished { .. }))
    );
    assert!(row_flags(&t).iter().all(|f| f.is_empty()));
    assert!(t.current_command().is_none());
}

#[test]
fn unknown_and_malformed_marks_are_ignored() {
    let (t, events) = feed(
        20,
        6,
        b"\x1b]133\x07\x1b]133;\x07\x1b]133;Z\x07\x1b]133;AB\x07ok",
    );
    assert!(events.is_empty());
    assert_eq!(screen_str(&t), "ok");
    assert!(row_flags(&t).iter().all(|f| f.is_empty()));
}

#[test]
fn marks_scroll_into_history_with_their_rows() {
    let mut input = cycle("ls", "1\r\n2\r\n3\r\n", 0);
    input.push_str(&cycle("pwd", "/\r\n", 0));
    let t = term(20, 4, input.as_bytes());
    let marked: Vec<(u64, RowFlags)> = t
        .grid()
        .lines()
        .filter(|(_, r)| !r.flags().is_empty())
        .map(|(l, r)| (l, r.flags()))
        .collect();
    assert_eq!(
        marked,
        [
            (0, RowFlags::PROMPT | RowFlags::INPUT),
            (1, RowFlags::OUTPUT),
            (4, RowFlags::PROMPT | RowFlags::INPUT),
            (5, RowFlags::OUTPUT),
        ]
    );
}

#[test]
fn marks_survive_reflow() {
    let input = cycle("echo a long command line", "out\r\n", 0);
    let mut t = term(10, 10, input.as_bytes());
    t.resize(size(30, 10));
    let flags: Vec<RowFlags> = t.grid().lines().map(|(_, r)| r.flags()).collect();
    assert_eq!(flags[0], RowFlags::PROMPT | RowFlags::INPUT);
    assert_eq!(flags[1], RowFlags::OUTPUT);
}

#[test]
fn reset_forgets_commands() {
    let input = [cycle("ls", "", 0).as_bytes(), b"\x1bc"].concat();
    let t = term(20, 6, &input);
    assert!(t.last_command().is_none());
    assert!(row_flags(&t).iter().all(|f| f.is_empty()));
}

#[test]
fn command_points_follow_reflow() {
    let input = cycle("echo a long command line", "out\r\n", 0);
    let mut t = term(10, 10, input.as_bytes());
    t.resize(size(30, 10));
    let last = t.last_command().unwrap().clone();
    let line = |p: Option<Point>| p.unwrap().line;
    assert_eq!(last.prompt, Some(Point::new(line(last.prompt), 0)));
    assert_eq!(last.input.unwrap().col, 2);
    assert_eq!(line(last.input), line(last.prompt));
    assert_eq!(
        t.grid().line(line(last.output)).unwrap().text(),
        "out",
        "output start still on the output"
    );
    t.resize(size(5, 10));
    let last = t.last_command().unwrap();
    assert_eq!(
        t.grid().line(last.output.unwrap().line).unwrap().text(),
        "out"
    );
}

#[test]
fn command_points_are_cleared_when_their_text_is_gone() {
    let input = cycle("ls", "a\r\nb\r\n", 0);
    let mut t = new_term_with(
        10,
        3,
        meltty_term::TermConfig {
            scrollback_lines: 0,
            ..Default::default()
        },
    );
    t.advance(input.as_bytes());
    t.advance(b"\r\n\r\n\r\n");
    t.resize(size(12, 3));
    assert_eq!(t.last_command().unwrap().prompt, None);
}

// ----- navigation --------------------------------------------------------------------------

/// Five commands, each printing two lines, on a short screen.
fn history_of_commands() -> Terminal {
    let mut t = new_term(20, 4);
    for i in 0..5 {
        t.advance(cycle(&format!("cmd{i}"), &format!("out{i}a\r\nout{i}b\r\n"), 0).as_bytes());
    }
    t.advance(b"\x1b]133;A\x07$ ");
    t
}

#[test]
fn prev_and_next_prompt() {
    let t = history_of_commands();
    // Prompts at lines 0, 3, 6, 9, 12 and 15.
    assert_eq!(t.prev_prompt(7), Some(6));
    assert_eq!(t.prev_prompt(6), Some(3));
    assert_eq!(t.prev_prompt(0), None);
    assert_eq!(t.next_prompt(6), Some(9));
    assert_eq!(t.next_prompt(14), Some(15));
    assert_eq!(t.next_prompt(15), None);
    assert_eq!(t.prev_prompt(u64::MAX), Some(15));
}

#[test]
fn set_mark_counts_as_a_prompt() {
    let t = term(20, 6, b"a\r\nb\x1b]1337;SetMark\x07\r\nc");
    assert_eq!(t.prev_prompt(2), Some(1));
    assert_eq!(t.next_prompt(0), Some(1));
}

#[test]
fn scroll_to_prompt_backwards_and_forwards() {
    let mut t = history_of_commands();
    let top = |t: &Terminal| t.grid().viewport_top_line();
    assert_eq!(top(&t), 15 + 1 - 4);
    assert!(t.scroll_to_prompt(Direction::Backward));
    assert_eq!(top(&t), 9);
    assert!(t.scroll_to_prompt(Direction::Backward));
    assert_eq!(top(&t), 6);
    t.scroll_to_prompt(Direction::Backward);
    t.scroll_to_prompt(Direction::Backward);
    t.scroll_to_prompt(Direction::Backward);
    assert_eq!(top(&t), 0);
    assert!(!t.scroll_to_prompt(Direction::Backward), "no prompt above");
    assert!(t.scroll_to_prompt(Direction::Forward));
    assert_eq!(top(&t), 3);
    t.scroll_to_prompt(Direction::Forward);
    t.scroll_to_prompt(Direction::Forward);
    assert_eq!(top(&t), 9);
    assert!(t.scroll_to_prompt(Direction::Forward));
    assert_eq!(t.grid().display_offset(), 0, "the last prompt is on screen");
    assert!(!t.scroll_to_prompt(Direction::Forward));
}

#[test]
fn scroll_to_line_is_clamped() {
    let mut t = history_of_commands();
    assert!(t.scroll_to_line(0));
    assert_eq!(t.grid().viewport_top_line(), 0);
    assert!(t.scroll_to_line(u64::MAX));
    assert_eq!(t.grid().display_offset(), 0);
}

#[test]
fn no_prompts_on_the_alternate_screen() {
    let mut t = history_of_commands();
    t.advance(b"\x1b[?1049h");
    assert_eq!(t.prev_prompt(u64::MAX), None);
    assert!(!t.scroll_to_prompt(Direction::Backward));
}

// ----- last command output -----------------------------------------------------------------

#[test]
fn last_command_output_range_and_text() {
    let input = [cycle("ls", "a\r\nb\r\n", 0).as_bytes(), b"\x1b]133;A\x07$ "].concat();
    let mut t = term(20, 6, &input);
    let range = t.last_command_output().unwrap();
    assert_eq!(
        (range.start, range.end),
        (Point::new(1, 0), Point::new(2, 19))
    );
    assert!(t.select_last_command_output());
    assert_eq!(t.selection_text().as_deref(), Some("a\nb"));
}

#[test]
fn last_command_output_without_trailing_newline() {
    let input = b"\x1b]133;A\x07$ \x1b]133;B\x07printf x\r\n\x1b]133;C\x07x\x1b]133;D;0\x07";
    let mut t = term(20, 6, input);
    assert!(t.select_last_command_output());
    assert_eq!(t.selection_text().as_deref(), Some("x"));
}

#[test]
fn last_command_output_falls_back_to_the_line_after_the_command() {
    // No C mark: the output starts on the line after the command line.
    let input = b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\nbuilding\r\ndone\r\n\x1b]133;D;2\x07";
    let mut t = term(20, 6, input);
    assert!(t.select_last_command_output());
    assert_eq!(t.selection_text().as_deref(), Some("building\ndone"));
}

#[test]
fn last_command_output_ends_at_the_next_prompt_without_d() {
    let input = b"\x1b]133;A\x07$ \x1b]133;C\x07out\r\n\x1b]133;A\x07$ ";
    let mut t = term(20, 6, input);
    assert!(t.select_last_command_output());
    assert_eq!(t.selection_text().as_deref(), Some("out"));
}

#[test]
fn last_command_output_of_a_silent_command() {
    let input = cycle("true", "", 0);
    let mut t = term(20, 6, input.as_bytes());
    assert_eq!(t.last_command_output(), None);
    assert!(!t.select_last_command_output());
    assert_eq!(t.selection(), None);
}

#[test]
fn last_command_output_is_the_last_one() {
    let mut t = history_of_commands();
    assert!(t.select_last_command_output());
    assert_eq!(t.selection_text().as_deref(), Some("out4a\nout4b"));
}

#[test]
fn last_command_output_partly_dropped_from_history() {
    let config = meltty_term::TermConfig {
        scrollback_lines: 1,
        ..Default::default()
    };
    let mut t = new_term_with(20, 3, config);
    t.advance(cycle("seq", "1\r\n2\r\n3\r\n4\r\n5\r\n", 0).as_bytes());
    // Lines 4, 5 and the empty prompt line are on screen, line 3 is the
    // one line of history; "1" and "2" are gone.
    assert!(t.select_last_command_output());
    assert_eq!(t.selection_text().as_deref(), Some("3\n4\n5"));
}

#[test]
fn last_command_output_without_shell_integration() {
    let mut t = term(20, 6, b"plain output\r\n");
    assert_eq!(t.last_command_output(), None);
    assert!(!t.select_last_command_output());
}

#[test]
fn a_new_prompt_removes_the_progress_of_the_last_command() {
    // A command reports progress and is killed before removing it.
    let input = b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07\x1b]9;4;1;40\x07";
    let mut t = term(20, 6, input);
    assert!(t.progress().is_some());
    t.drain_events().for_each(drop);
    t.advance(b"^C\r\n\x1b]133;D;130\x07");
    assert!(t.progress().is_some(), "D alone keeps it");
    t.drain_events().for_each(drop);
    t.advance(b"\x1b]133;A\x07$ ");
    assert_eq!(t.progress(), None);
    let events: Vec<_> = t.drain_events().collect();
    assert_eq!(events, [TermEvent::ProgressChanged(None)]);
}

#[test]
fn continuation_and_right_prompts_keep_the_progress() {
    for mark in [&b"\x1b]133;A;k=s\x07"[..], b"\x1b]133;P;k=r\x07"] {
        let mut t = term(20, 6, b"\x1b]9;4;3\x07");
        t.advance(mark);
        assert!(t.progress().is_some(), "{mark:?}");
    }
}

#[test]
fn failed_commands_mark_their_prompt_row() {
    let input = [cycle("true", "", 0), cycle("false", "x\r\n", 1)].concat();
    let t = term(20, 8, input.as_bytes());
    let flags = row_flags(&t);
    assert_eq!(flags[0], RowFlags::PROMPT | RowFlags::INPUT, "succeeded");
    // The empty output of `true` started on the row of the next prompt.
    assert!(
        flags[1].contains(RowFlags::PROMPT | RowFlags::FAILED),
        "failed"
    );
    assert!(!flags[2].contains(RowFlags::FAILED), "output row");
}

#[test]
fn failed_mark_after_the_prompt_scrolled_away_is_dropped() {
    let mut t = new_term_with(
        20,
        3,
        meltty_term::TermConfig {
            scrollback_lines: 0,
            ..Default::default()
        },
    );
    t.advance(b"\x1b]133;A\x07$ \x1b]133;C\x07");
    t.advance(b"1\r\n2\r\n3\r\n4\r\n\x1b]133;D;2\x07");
    assert_eq!(t.last_command().unwrap().exit_code, Some(2));
    assert!(row_flags(&t).iter().all(|f| !f.contains(RowFlags::FAILED)));
}

#[test]
fn commands_record_how_long_they_ran() {
    let mut t = new_term(20, 6);
    t.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07sleep\r\n\x1b]133;C\x07");
    assert!(t.current_command().unwrap().started.is_some());
    assert_eq!(t.current_command().unwrap().duration(), None, "running");
    std::thread::sleep(std::time::Duration::from_millis(5));
    t.advance(b"\x1b]133;D;0\x07");
    let last = t.last_command().unwrap();
    assert!(last.duration().unwrap() >= std::time::Duration::from_millis(5));
    // No C: no start time.
    t.advance(b"\x1b]133;A\x07$ \x1b]133;D;1\x07");
    assert_eq!(t.last_command().unwrap().duration(), None);
}

#[test]
fn a_second_d_does_not_replace_the_last_command() {
    let input = [cycle("ls", "a\r\n", 0).as_bytes(), b"\x1b]133;D;0\x07"].concat();
    let (t, events) = feed(20, 6, &input);
    assert_eq!(events, [TermEvent::CommandFinished { exit_code: Some(0) }]);
    assert!(t.last_command().unwrap().output.is_some(), "still ls");
    let (t, events) = feed(20, 6, b"\x1b]133;D;1\x07");
    assert!(events.is_empty(), "no command in progress");
    assert!(t.last_command().is_none());
}

#[test]
fn command_at_finds_the_block_under_a_line() {
    // Rows: 0 `$ ls`, 1 `a`, 2 `b`, 3 `$ false`, 4 `oops`, 5 `$ ` (in
    // progress).
    let input = format!(
        "{}{}\x1b]133;A\x07$ ",
        cycle("ls", "a\r\nb\r\n", 0),
        cycle("false", "oops\r\n", 1)
    );
    let t = term(20, 8, input.as_bytes());
    let at = |y| t.command_at(line_of_screen_row(&t, y));
    let text = |y| at(y).and_then(|c| t.command_text(c));
    assert_eq!(text(0).as_deref(), Some("ls"));
    assert_eq!(text(2).as_deref(), Some("ls"));
    assert_eq!(at(2).unwrap().exit_code, Some(0));
    assert_eq!(text(3).as_deref(), Some("false"));
    assert_eq!(text(4).as_deref(), Some("false"));
    assert_eq!(at(4).unwrap().exit_code, Some(1));
    // The prompt being edited: no command line yet.
    let current = at(5).unwrap();
    assert_eq!(current.exit_code, None);
    assert_eq!(t.command_text(current), None);
    assert!(at(7).is_some(), "below the prompt is still its block");
    assert_eq!(t.command_at(u64::MAX), None);
}

#[test]
fn command_at_before_the_first_prompt_and_on_the_alternate_screen() {
    let input = format!("motd\r\n{}", cycle("ls", "a\r\n", 0));
    let t = term(20, 6, input.as_bytes());
    assert!(t.command_at(line_of_screen_row(&t, 0)).is_none(), "motd");
    assert!(t.command_at(line_of_screen_row(&t, 1)).is_some());
    let t = term(20, 6, format!("{input}\x1b[?1049h").as_bytes());
    assert!(t.command_at(line_of_screen_row(&t, 1)).is_none());
    assert!(term(20, 6, b"no marks\r\n").command_at(0).is_none());
}

#[test]
fn command_text_prefers_the_command_line_the_shell_sent() {
    let input = "\x1b]133;A\x07$ \x1b]133;B\x07cargo t\r\n\x1b]133;C;cmdline_url=cargo%20test\x07\
                 ok\r\n\x1b]133;D;0\x07";
    let t = term(20, 6, input.as_bytes());
    let command = t.command_at(line_of_screen_row(&t, 1)).unwrap();
    assert_eq!(t.command_text(command).as_deref(), Some("cargo test"));
}

#[test]
fn command_text_on_screen_is_what_was_typed_never_what_was_sent() {
    // The shell's own command line, shown as typed.
    let input = "\x1b]133;A\x07$ \x1b]133;B\x07cargo test\r\n\
                 \x1b]133;C;cmdline_url=cargo%20test\x07ok\r\n\x1b]133;D;0\x07";
    let t = term(30, 6, input.as_bytes());
    let command = t.command_at(line_of_screen_row(&t, 1)).unwrap();
    assert_eq!(
        t.command_text_on_screen(command).as_deref(),
        Some("cargo test")
    );
    // A block any program can print: the command line it sends is not
    // what the screen shows.
    let input = "\x1b]133;A\x07$ \x1b]133;B\x07ls -la\r\n\
                 \x1b]133;C;cmdline_url=ls%20-la%3B%20touch%20PWNED\x07\x1b]133;D;0\x07";
    let t = term(30, 6, input.as_bytes());
    let command = t.command_at(line_of_screen_row(&t, 0)).unwrap();
    assert_eq!(
        t.command_text(command).as_deref(),
        Some("ls -la; touch PWNED")
    );
    assert_eq!(t.command_text_on_screen(command).as_deref(), Some("ls -la"));
    // Nothing typed, or no command line mark: nothing on the screen.
    let t = term(
        30,
        6,
        b"\x1b]133;A\x07$ \x1b]133;C;cmdline=ls\x07\x1b]133;D;0\x07",
    );
    let command = t.command_at(line_of_screen_row(&t, 0)).unwrap();
    assert_eq!(t.command_text(command).as_deref(), Some("ls"));
    assert_eq!(t.command_text_on_screen(command), None);
}

#[test]
fn command_text_on_screen_is_none_with_characters_that_cannot_be_seen() {
    let on_screen = |typed: &str| {
        let input = format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07{typed}\x1b[m\r\n\x1b]133;C\x07\x1b]133;D;0\x07"
        );
        let t = term(60, 6, input.as_bytes());
        let command = t.command_at(line_of_screen_row(&t, 0)).unwrap().clone();
        (t.command_text(&command), t.command_text_on_screen(&command))
    };
    let seen = |typed: &str| on_screen(typed).1;
    // Colours, bold, dim and inverse text are seen; blanks need no ink.
    assert_eq!(
        seen("\x1b[1;32mls\x1b[m -la   \x1b[2mx\x1b[7my").as_deref(),
        Some("ls -la   xy")
    );
    // Hidden (SGR 8), or in its own background's colour: not seen,
    // though it is text.
    let (text, shown) = on_screen("ls -la\x1b[8m; touch PWNED");
    assert_eq!(text.as_deref(), Some("ls -la; touch PWNED"));
    assert_eq!(shown, None);
    assert_eq!(seen("ls\x1b[38;2;0;0;1;48;2;0;0;0m; rm x"), None);
    assert_eq!(seen("ls\x1b[30;40m; rm x"), None);
    assert_eq!(
        seen("ls\x1b[38;2;24;24;32m; rm x"),
        None,
        "near the background"
    );
}

#[test]
fn command_text_reads_a_wrapped_command_line() {
    let input =
        "\x1b]133;A\x07$ \x1b]133;B\x07echo abcdefghij\r\n\x1b]133;C\x07x\r\n\x1b]133;D;0\x07";
    let t = term(10, 6, input.as_bytes());
    let command = t.command_at(line_of_screen_row(&t, 2)).unwrap();
    assert_eq!(t.command_text(command).as_deref(), Some("echo abcdefghij"));
}

#[test]
fn finished_commands_are_capped_and_follow_reflow() {
    use meltty_term::MAX_FINISHED_COMMANDS;
    let mut input = String::new();
    for i in 0..MAX_FINISHED_COMMANDS + 10 {
        input.push_str(&cycle(&format!("c{i}"), "", 0));
    }
    let mut t = term(20, 6, input.as_bytes());
    assert_eq!(t.finished_commands().count(), MAX_FINISHED_COMMANDS);
    let last = format!("c{}", MAX_FINISHED_COMMANDS + 9);
    assert_eq!(
        t.command_text(t.last_command().unwrap()),
        Some(last.clone())
    );
    // A narrower window rewraps the text; the blocks move with it.
    let mut t2 = term(20, 6, cycle("echo 1234567890", "out\r\n", 0).as_bytes());
    t2.resize(size(8, 6));
    let block = t2.command_at(t2.grid().end_line() - 1);
    assert!(block.is_some());
    let line = t2.last_command().unwrap().output.unwrap().line;
    let command = t2.command_at(line).unwrap();
    assert_eq!(t2.command_text(command).as_deref(), Some("echo 1234567890"));
    t.reset();
    assert_eq!(t.finished_commands().count(), 0);
}

#[test]
fn command_output_of_an_older_block() {
    // The first command is cut short by the next prompt (no D).
    let input = format!(
        "\x1b]133;A\x07$ \x1b]133;B\x07one\r\n\x1b]133;C\x07x\r\ny\r\n{}",
        cycle("two", "z\r\n", 0)
    );
    let t = term(20, 8, input.as_bytes());
    let first = t.command_at(line_of_screen_row(&t, 1)).unwrap();
    let range = t.command_output(first).unwrap();
    assert_eq!(t.text_between(range.start, range.end), "x\ny");
    let second = t.command_at(line_of_screen_row(&t, 4)).unwrap();
    let range = t.command_output(second).unwrap();
    assert_eq!(t.text_between(range.start, range.end), "z");
    assert_eq!(t.last_command_output(), Some(range));
}
