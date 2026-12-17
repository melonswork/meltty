use std::path::Path;

use super::*;
use crate::settings::text_field::MemoryClipboard;

const NONE: Modifiers = Modifiers::empty();
const CTRL: Modifiers = Modifiers::CTRL;

fn named(key: NamedKey) -> KeyEvent {
    KeyEvent {
        key: Key::Named(key),
        ..KeyEvent::default()
    }
}

fn press(p: &mut SessionPicker, key: &KeyEvent, mods: Modifiers) -> SessionKey {
    p.key(key, mods, &mut MemoryClipboard::default())
}

/// A session of `process` in `cwd` on tab `tab`, focused at `at`.
fn session(process: &str, cwd: &str, tab: &str, at: u64) -> Session {
    Session {
        process: process.into(),
        cwd: (!cwd.is_empty()).then(|| cwd.into()),
        tab: tab.into(),
        focused_at: at,
        ..Session::new(PaneId::next())
    }
}

fn processes(p: &SessionPicker) -> Vec<&str> {
    p.matches().map(|s| s.process.as_str()).collect()
}

fn typed(p: &mut SessionPicker, query: &str) {
    p.insert(query);
}

/// Four panes: the editor focused now, the server before it, a shell
/// before that and one never focused.
fn four() -> (Vec<Session>, PaneId) {
    let editor = session("nvim src/main.rs", "~/src/meltty", "meltty", 40);
    let current = editor.pane;
    let mut ssh = session("ssh prod-db", "~", "servers", 30);
    ssh.host = Some("prod-db".into());
    ssh.title = Some("deploy@prod-db: /var/log".into());
    let mut shell = session("zsh", "~/src/meltty", "meltty", 20);
    shell.branch = Some("feature/jump".into());
    shell.command = Some("cargo test --workspace".into());
    let never = session("htop", "/", "top", 0);
    (vec![never, shell, editor, ssh], current)
}

#[test]
fn the_pane_focused_before_comes_first_and_the_focused_one_last() {
    let (sessions, current) = four();
    let p = SessionPicker::new(sessions, Some(current), 1, PickerMode::Jump, true);
    assert_eq!(
        processes(&p),
        ["ssh prod-db", "zsh", "htop", "nvim src/main.rs"]
    );
    assert_eq!(p.selected().unwrap().process, "ssh prod-db");
    let view = p.view();
    assert_eq!(view.selected, Some(0));
    assert!(view.rows[3].current && !view.rows[0].current);
    assert_eq!(view.placeholder, PLACEHOLDER);
}

#[test]
fn the_key_then_enter_goes_back_to_the_previous_pane() {
    let (sessions, current) = four();
    let previous = sessions[3].pane;
    let mut p = SessionPicker::new(sessions, Some(current), 1, PickerMode::Jump, true);
    assert_eq!(
        press(&mut p, &named(NamedKey::Enter), NONE),
        SessionKey::Pick(previous)
    );
}

#[test]
fn panes_never_focused_keep_their_order() {
    let a = session("a", "", "t", 0);
    let b = session("b", "", "t", 0);
    let c = session("c", "", "t", 5);
    let p = SessionPicker::new(vec![a, b, c], None, 1, PickerMode::Jump, true);
    assert_eq!(processes(&p), ["c", "a", "b"]);
}

#[test]
fn each_field_matches_on_its_own() {
    let (sessions, current) = four();
    let mut p = SessionPicker::new(sessions, Some(current), 1, PickerMode::Jump, true);
    // The program and its arguments.
    typed(&mut p, "main.rs");
    assert_eq!(processes(&p), ["nvim src/main.rs"]);
    // The host, the pane's title, the branch, the command, the tab.
    for (query, want) in [
        ("prod", "ssh prod-db"),
        ("var/log", "ssh prod-db"),
        ("feature", "zsh"),
        ("cargo test", "zsh"),
        ("servers", "ssh prod-db"),
    ] {
        p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
        typed(&mut p, query);
        assert_eq!(processes(&p).first().copied(), Some(want), "{query}");
    }
    // A directory: the panes in it, the focused one last.
    let (sessions, current) = four();
    let mut p = SessionPicker::new(sessions, Some(current), 1, PickerMode::Jump, true);
    typed(&mut p, "src/meltty");
    assert_eq!(processes(&p), ["zsh", "nvim src/main.rs"]);
    // Letters never run from one field into the next.
    let mut p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
    typed(&mut p, "htopmeltty");
    assert!(p.is_empty());
    assert_eq!(p.view().no_matches, NO_MATCHES);
}

#[test]
fn several_words_match_in_different_fields() {
    let mut p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
    typed(&mut p, "zsh feature");
    assert_eq!(processes(&p), ["zsh"]);
    let row = p.view().rows[0];
    assert_eq!(row.line1_marks, [0, 1, 2], "zsh");
    let (branch, marks) = row.branch.unwrap();
    assert_eq!(branch, "feature/jump");
    assert_eq!(marks, [0, 1, 2, 3, 4, 5, 6]);
}

#[test]
fn matched_letters_are_marked_where_they_show() {
    let mut p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
    typed(&mut p, "var");
    let row = p.view().rows[0];
    // "ssh prod-db · deploy@prod-db: /var/log": in the title's part.
    assert_eq!(row.line1, "ssh prod-db · deploy@prod-db: /var/log");
    let marked: String = row
        .line1_marks
        .iter()
        .map(|&i| row.line1.chars().nth(i).unwrap())
        .collect();
    assert_eq!(marked, "var");
    assert!(row.line1_marks[0] >= "ssh prod-db · ".chars().count());
    // The tab in the second line, after the directory.
    let mut p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
    typed(&mut p, "servers");
    let row = p.view().rows[0];
    assert_eq!(row.line2, "~ · Tab 1: servers");
    assert_eq!(row.line2_marks, [11, 12, 13, 14, 15, 16, 17]);
    // The command after the program.
    let mut p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
    typed(&mut p, "workspace");
    let row = p.view().rows[0];
    assert_eq!(row.line1, "zsh · cargo test --workspace");
    let marked: String = row
        .line1_marks
        .iter()
        .map(|&i| row.line1.chars().nth(i).unwrap())
        .collect();
    assert_eq!(marked, "workspace");
    assert!(row.line2_marks.is_empty());
}

#[test]
fn a_command_shows_when_it_says_something_else() {
    let mut shell = session("bash --norc", "~", "t", 2);
    shell.command = Some("make test".into());
    let mut editor = session("nvim notes.md", "~", "t", 1);
    editor.command = Some(" nvim notes.md ".into());
    let mut titled = session("ssh db", "~", "t", 0);
    titled.title = Some("make test".into());
    titled.command = Some("make test".into());
    let mut p = SessionPicker::new(vec![shell, editor, titled], None, 1, PickerMode::Jump, true);
    let lines: Vec<_> = p.view().rows.iter().map(|r| r.line1).collect();
    assert_eq!(
        lines,
        [
            "bash --norc · make test",
            "nvim notes.md",
            "ssh db · make test"
        ]
    );
    // A query the command matches marks it.
    typed(&mut p, "make");
    let view = p.view();
    let row = view
        .rows
        .iter()
        .find(|r| r.line1.starts_with("bash"))
        .unwrap();
    let at = "bash --norc · ".chars().count();
    assert_eq!(row.line1_marks, [at, at + 1, at + 2, at + 3]);
}

#[test]
fn a_command_shows_on_one_line_and_cut() {
    let mut s = session("zsh", "~", "t", 0);
    s.command = Some("for f in *\ndo\techo \u{1b}[31m$f\ndone\n".into());
    let p = SessionPicker::new(vec![s.clone()], None, 1, PickerMode::Jump, true);
    assert_eq!(
        p.view().rows[0].line1,
        "zsh · for f in * do echo  [31m$f done"
    );
    s.command = Some("x".repeat(10_000));
    let p = SessionPicker::new(vec![s.clone()], None, 1, PickerMode::Jump, true);
    let command = p.matches().next().unwrap().command.as_deref().unwrap();
    assert_eq!(command.chars().count(), MAX_PROCESS_CHARS);
    assert!(command.ends_with('…'));
    // Blank: none.
    s.command = Some(" \n\t ".into());
    let p = SessionPicker::new(vec![s], None, 1, PickerMode::Jump, true);
    assert_eq!(p.matches().next().unwrap().command, None);
    assert_eq!(p.view().rows[0].line1, "zsh");
}

#[test]
fn the_window_shows_when_there_are_several() {
    let mut s = session("zsh", "~", "notes", 1);
    s.window = 2;
    s.tab_index = 2;
    let p = SessionPicker::new(vec![s.clone()], None, 2, PickerMode::Jump, true);
    assert_eq!(p.view().rows[0].line2, "~ · Window 2 › Tab 3: notes");
    let p = SessionPicker::new(vec![s], None, 1, PickerMode::Jump, true);
    assert_eq!(p.view().rows[0].line2, "~ · Tab 3: notes");
    // Find in all panes says it the same way.
    assert_eq!(tab_label(Some(2), 2, "notes"), "Window 2 › Tab 3: notes");
    assert_eq!(tab_label(None, 0, "x"), "Tab 1: x");
}

#[test]
fn panes_of_a_tab_that_read_the_same_are_numbered() {
    // Two shells in one directory, one in another, an editor there.
    let keys = [
        ("bash", "~/src"),
        ("bash", "/tmp"),
        ("bash", "~/src"),
        ("nvim", "~/src"),
    ];
    assert_eq!(pane_numbers(&keys), [Some(1), None, Some(3), None]);
    assert_eq!(pane_numbers(&[("bash", "~")]), [None]);
    assert_eq!(pane_numbers::<u8>(&[]), Vec::<Option<usize>>::new());
    assert_eq!(pane_label(3, Some("bash")), "Pane 3: bash");
    assert_eq!(pane_label(3, None), "Pane 3");
    // Jump to session says which pane it is after its tab.
    let mut s = session("bash", "~/src", "build", 1);
    s.number = Some(3);
    let p = SessionPicker::new(vec![s], None, 1, PickerMode::Jump, true);
    assert_eq!(p.view().rows[0].line2, "~/src · Tab 1: build › Pane 3");
}

#[test]
fn a_pane_s_colour_marks_its_row() {
    let mut s = session("zsh", "~", "notes", 1);
    let p = SessionPicker::new(vec![s.clone()], None, 1, PickerMode::Jump, true);
    assert_eq!(p.view().rows[0].color, None);
    s.color = Some(meltty_term::Rgb::new(204, 0, 0));
    let p = SessionPicker::new(vec![s], None, 1, PickerMode::Jump, true);
    assert_eq!(
        p.view().rows[0].color,
        Some(meltty_term::Rgb::new(204, 0, 0))
    );
}

#[test]
fn details_arrive_later_and_the_choice_stays() {
    let (sessions, current) = four();
    let zsh = sessions[1].pane;
    let never = sessions[0].pane;
    let mut p = SessionPicker::new(sessions, Some(current), 1, PickerMode::Jump, true);
    press(&mut p, &named(NamedKey::ArrowDown), NONE);
    assert_eq!(p.selected().unwrap().pane, zsh);
    p.add_details(
        never,
        Details {
            process: Some("htop -d 10".into()),
            cwd: Some("~/elsewhere".into()),
            branch: Some("main".into()),
        },
    );
    assert_eq!(p.selected().unwrap().pane, zsh, "still chosen");
    let htop = p.matches().find(|s| s.pane == never).unwrap();
    assert_eq!(htop.process, "htop -d 10");
    assert_eq!(htop.cwd.as_deref(), Some("/"), "the shell's own stays");
    assert_eq!(htop.branch.as_deref(), Some("main"));
    // A query sees them.
    typed(&mut p, "-d 10");
    assert_eq!(processes(&p), ["htop -d 10"]);
}

#[test]
fn keys_move_the_choice_and_close() {
    let mut p = SessionPicker::new(four().0, None, 1, PickerMode::Jump, true);
    assert_eq!(
        press(&mut p, &named(NamedKey::End), NONE),
        SessionKey::Redraw
    );
    assert_eq!(p.view().selected, Some(3));
    press(&mut p, &named(NamedKey::ArrowDown), NONE);
    assert_eq!(p.view().selected, Some(3), "stops at the bottom");
    let ctrl_p = KeyEvent {
        key: Key::Char('p'),
        ..KeyEvent::default()
    };
    press(&mut p, &ctrl_p, CTRL);
    assert_eq!(p.view().selected, Some(2));
    assert_eq!(
        press(&mut p, &named(NamedKey::Escape), NONE),
        SessionKey::Close
    );
    let f5 = named(NamedKey::F(5));
    assert_eq!(press(&mut p, &f5, NONE), SessionKey::Bindings);
    // Releases are the picker's.
    let release = KeyEvent {
        state: KeyState::Release,
        ..named(NamedKey::Enter)
    };
    assert_eq!(press(&mut p, &release, NONE), SessionKey::Swallowed);
}

#[test]
fn rows_scroll_and_clicks_pick() {
    let sessions: Vec<_> = (0..20)
        .map(|i| session(&format!("job {i}"), "", "t", 100 - i))
        .collect();
    let panes: Vec<_> = sessions.iter().map(|s| s.pane).collect();
    let mut p = SessionPicker::new(sessions, None, 1, PickerMode::Jump, true);
    p.set_shown(5);
    assert_eq!(p.view().rows.len(), 5);
    assert_eq!(p.view().total, 20);
    press(&mut p, &named(NamedKey::PageDown), NONE);
    press(&mut p, &named(NamedKey::PageDown), NONE);
    assert_eq!(p.selected().unwrap().pane, panes[10]);
    assert_eq!(p.view().first, 6);
    assert!(p.scroll(-100));
    assert_eq!(p.view().first, 15);
    assert!(p.hover(Some(1)));
    assert_eq!(p.view().hovered, Some(1));
    assert_eq!(p.click(4), Some(SessionKey::Pick(panes[19])));
    assert_eq!(p.click(5), None, "not shown");
}

#[test]
fn choosing_a_pane_leaves_the_focused_one_out() {
    let (sessions, current) = four();
    let prompt = "Swap with…";
    let then = |_| Request::NewWindow;
    let mode = PickerMode::Choose { prompt, then };
    let mut p = SessionPicker::new(sessions, Some(current), 1, mode, true);
    assert_eq!(processes(&p), ["ssh prod-db", "zsh", "htop"]);
    assert_eq!(p.view().placeholder, prompt);
    let first = p.selected().unwrap().pane;
    assert_eq!(
        press(&mut p, &named(NamedKey::Enter), NONE),
        SessionKey::Pick(first)
    );
    // The chosen pane goes to the request the mode asks for.
    assert_eq!(p.mode().request(first), Request::NewWindow);
    assert_eq!(
        PickerMode::Jump.request(first),
        Request::FocusPane(first),
        "going there"
    );
}

#[test]
fn the_preview_is_the_chosen_panes() {
    let mut a = session("a", "", "t", 2);
    a.preview = vec!["$ make".into(), "ok".into()];
    let b = session("b", "", "t", 1);
    let mut p = SessionPicker::new(vec![a, b], None, 1, PickerMode::Jump, true);
    assert_eq!(p.view().preview, ["$ make", "ok"]);
    press(&mut p, &named(NamedKey::ArrowDown), NONE);
    assert!(p.view().preview.is_empty());
    let mut p = SessionPicker::new(Vec::new(), None, 1, PickerMode::Jump, true);
    assert!(p.view().preview.is_empty() && p.view().rows.is_empty());
    assert_eq!(
        press(&mut p, &named(NamedKey::Enter), NONE),
        SessionKey::Swallowed
    );
}

#[test]
fn programs_are_described_by_their_arguments() {
    let args = |a: &[&str]| describe_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(
        args(&["/usr/bin/nvim", "src/main.rs"]).as_deref(),
        Some("nvim src/main.rs")
    );
    assert_eq!(args(&["-zsh"]).as_deref(), Some("zsh"));
    assert_eq!(
        args(&["ssh", "-t", "prod db", ""]).as_deref(),
        Some("ssh -t 'prod db' ''")
    );
    assert_eq!(args(&["vim", "a\x1b[31mb"]).as_deref(), Some("vim a[31mb"));
    assert_eq!(args(&[]), None);
    assert_eq!(args(&["/"]), None);
    let long = args(&["cat", &"x".repeat(1000)]).unwrap();
    assert_eq!(long.chars().count(), MAX_PROCESS_CHARS);
    assert!(long.ends_with('…'));
    let many: Vec<String> = (0..10_000).map(|i| i.to_string()).collect();
    assert_eq!(
        describe_args(&many).unwrap().chars().count(),
        MAX_PROCESS_CHARS
    );
}

#[test]
fn the_home_directory_is_a_tilde() {
    let home = Some(Path::new("/Users/me"));
    assert_eq!(tilde(Path::new("/Users/me"), home), "~");
    assert_eq!(tilde(Path::new("/Users/me/src/x"), home), "~/src/x");
    assert_eq!(tilde(Path::new("/Users/meow"), home), "/Users/meow");
    assert_eq!(tilde(Path::new("/tmp"), None), "/tmp");
    assert_eq!(tilde(Path::new("/tmp"), Some(Path::new("/"))), "/tmp");
}

#[test]
fn cut_keeps_short_texts() {
    assert_eq!(cut("abc", 3), "abc");
    assert_eq!(cut("abcd", 3), "ab…");
    assert_eq!(cut("żółw", 2), "ż…");
}

fn terminal(cols: u16, rows: u16, text: &str) -> Terminal {
    let size = meltty_term::TermSize {
        cols,
        rows,
        cell_width: 10,
        cell_height: 20,
    };
    let mut t = Terminal::new(size, meltty_term::TermConfig::default());
    t.advance(text.as_bytes());
    t
}

#[test]
fn the_preview_is_the_last_lines_with_text() {
    let t = terminal(
        40,
        12,
        "one\r\n\r\ntwo\r\nthree\r\n\r\n\r\nfour\r\nfive\r\nsix\r\nseven\r\n$ ",
    );
    assert_eq!(
        preview_lines(&t),
        ["three", "four", "five", "six", "seven", "$"]
    );
    assert_eq!(preview_lines(&t).len(), PREVIEW_LINES);
    let t = terminal(40, 5, "");
    assert!(preview_lines(&t).is_empty());
    // Long lines are cut, tabs and the like dropped.
    let long = "x".repeat(1000);
    let t = terminal(1000, 3, &format!("a\tb\r\n{long}"));
    let lines = preview_lines(&t);
    assert_eq!(
        lines[0].chars().filter(|&c| c != ' ').collect::<String>(),
        "ab"
    );
    assert_eq!(lines[1].chars().count(), PREVIEW_CHARS);
}

#[test]
fn focus_stamps_grow() {
    let a = focus_stamp();
    let b = focus_stamp();
    assert!(a > 0 && b > a);
}

#[test]
fn shells_are_told_from_other_programs() {
    for shell in [
        "zsh",
        "bash",
        "-bash",
        "/bin/fish",
        "/usr/bin/dash",
        "sh",
        "nu",
        "pwsh",
    ] {
        assert!(is_shell(shell), "{shell}");
    }
    for program in ["ssh", "nvim", "tmux", "sleep", "bashtop", "", "-", "/bin/"] {
        assert!(!is_shell(program), "{program}");
    }
}

#[test]
fn jump_to_session_and_find_in_all_panes_list_panes_alike() {
    let [a, b, c, d, e] = std::array::from_fn(|_| PaneId::next());
    // In window, tab and pane order, with when each got the focus (0:
    // never); `a` is the pane the lists open from.
    let panes = [(a, 3), (b, 5), (c, 0), (d, 4), (e, 0)];
    let order = |at: Current| {
        let mut panes = panes;
        by_recent_focus(&mut panes, Some(a), at, |&(pane, stamp)| (pane, stamp));
        panes.map(|(pane, _)| pane)
    };
    // Most recently focused first, then the others as they are.
    assert_eq!(order(Current::Last), [b, d, c, e, a], "jump to session");
    assert_eq!(order(Current::First), [a, b, d, c, e], "find in all panes");
}
