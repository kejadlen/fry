//! The built binary on a real pseudo-terminal, with stdin and stdout as pipes.
//!
//! These cover what `docs/reference.md` promises a caller, and how the event
//! loop connects the modules. What each event does to fry's state is tested in
//! the `app` module, and the panic hook that restores the terminal in `ui.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use std::io::Read as _;
use std::io::Seek as _;
use std::io::Write as _;
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Child;
use std::process::ChildStdin;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::process::Pid;
use rustix::process::Signal;
use rustix::pty::OpenptFlags;
use rustix::termios::LocalModes;
use rustix::termios::Winsize;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(30);

/// Held while a child starts. A pseudo-terminal can't portably be opened
/// close-on-exec, so another test's child could inherit it, and closing it
/// would then not hang it up.
static SPAWNING: Mutex<()> = Mutex::new(());

#[test]
fn picks_a_record_while_the_producer_is_still_running() {
    let mut fry = Fry::spawn(&["--accept", "ctrl-y", "-k", "--header", "pick"]);
    fry.wait_for("the empty list", |screen| screen.contains("pick\n>"));

    fry.send(b"1\talpha\n2\tbeta\n");
    fry.wait_for("the first records", |screen| screen.contains(" →alpha"));
    fry.send(b"3\tgamma\n");
    fry.wait_for("a later record", |screen| screen.contains("gamma"));

    fry.type_keys(b"mm");
    fry.wait_for("the match", |screen| {
        screen.contains(" →gamma") && !screen.contains("alpha")
    });
    fry.type_keys(b"\x19");

    // stdin is still open.
    let exit = fry.finish();
    assert_eq!(exit.code, Some(0), "{}", exit.screen);
    assert_eq!(exit.stdout, b"ctrl-y\n3\n");
    exit.assert_restored();
}

#[test]
fn keys_typed_all_at_once_accept_the_new_querys_match() {
    // Enough records that Enter arrives before the search is done.
    let mut file = tempfile::tempfile().unwrap();
    let filler = "some/filler/path\n".repeat(100_000);
    write!(file, "alpha\nbeta\n{filler}last\n").unwrap();
    file.rewind().unwrap();
    let mut fry = Fry::spawn_with(&["-q", "last"], |command, _| {
        command.stdin(file);
    });
    fry.wait_for("the last record", |screen| screen.contains(" →last"));

    fry.type_keys(b"\x15bet\r");

    let exit = fry.finish();
    assert_eq!(exit.code, Some(0), "{}", exit.screen);
    assert_eq!(exit.stdout, b"beta\n");
}

#[test]
fn no_match_exits_1_and_aborting_exits_130() {
    let cases: [(&[&str], &[u8], i32); 5] = [
        (&[], b"\r", 1),
        // An accept key is no different from Enter.
        (&["--accept", "ctrl-y"], b"\x19", 1),
        (&[], b"\x1b", 130),
        (&[], b"\x03", 130),
        (&[], b"\x07", 130),
    ];
    for (args, keys, code) in cases {
        let mut fry = Fry::spawn(args);
        fry.wait_for("the prompt", |screen| screen.starts_with('>'));

        fry.type_keys(keys);

        let exit = fry.finish();
        assert_eq!(exit.code, Some(code), "{}", exit.screen);
        assert_eq!(exit.stdout, b"");
        exit.assert_restored();
    }
}

#[test]
fn resizing_redraws() {
    let mut fry = Fry::spawn(&[]);
    let record = format!("{}end", "a".repeat(80));
    fry.send(format!("{record}\n").as_bytes());
    fry.wait_for("the clipped record", |screen| screen.contains(" →aaa"));

    // Only fry can fill in the rest. A shrinking screen would clip by itself.
    fry.resize(100, 24);

    fry.wait_for("the whole record", |screen| screen.contains(&record));
}

#[test]
fn the_preview_follows_the_highlight_and_stops_while_hidden() {
    let mut fry = Fry::spawn(&["--preview", PRINT_PID]);
    fry.send(b"one\ntwo\n");
    let first = fry.preview_pid("one");

    fry.type_keys(b"\x0e");
    let second = fry.preview_pid("two");
    fry.wait_until("the first preview to die", || !is_running(first));

    // Right, bottom, hidden.
    fry.type_keys(b"\x1f\x1f");
    fry.wait_until("the hidden preview to die", || !is_running(second));
}

#[test]
fn every_way_out_kills_the_preview_and_restores_the_terminal() {
    enum Leave {
        Type(&'static [u8]),
        Send(Signal),
    }
    let cases = [
        ("accept", Leave::Type(b"\r"), 0),
        ("abort", Leave::Type(b"\x03"), 130),
        ("SIGHUP", Leave::Send(Signal::HUP), 130),
        ("SIGINT", Leave::Send(Signal::INT), 130),
        ("SIGTERM", Leave::Send(Signal::TERM), 130),
    ];

    for (name, leave, code) in cases {
        let mut fry = Fry::spawn(&["--preview", PRINT_PID]);
        fry.send(b"one\n");
        let preview = fry.preview_pid("one");

        match leave {
            Leave::Type(keys) => fry.type_keys(keys),
            Leave::Send(signal) => {
                rustix::process::kill_process(Pid::from_child(&fry.child), signal).unwrap();
            }
        }

        let exit = fry.finish();
        assert_eq!(exit.code, Some(code), "{name}: {}", exit.screen);
        assert!(!is_running(preview), "{name}");
        exit.assert_restored();
    }
}

#[test]
fn closing_the_terminal_exits_130() {
    let mut fry = Fry::spawn(&["--preview", PRINT_PID]);
    fry.send(b"one\n");
    let preview = fry.preview_pid("one");

    fry.master = None;

    assert_eq!(fry.wait(), Some(130));
    assert!(!is_running(preview));
}

#[test]
fn a_terminal_on_stdin_is_an_error() {
    let fry = Fry::spawn_with(&[], |command, slave| {
        command.stdin(slave.try_clone().unwrap());
    });

    let exit = fry.finish();

    assert_eq!(exit.code, Some(2));
    assert!(
        exit.screen.contains("stdin is a terminal"),
        "{}",
        exit.screen
    );
    assert!(exit.screen.contains("ls | fry"), "{}", exit.screen);
    exit.assert_restored();
}

#[test]
fn no_terminal_is_an_error() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fry"));
    command.stdin(Stdio::null());
    command.stderr(Stdio::piped());
    // A new session has no controlling terminal.
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }

    let output = output(&mut command);

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("can't open the terminal"), "{stderr}");
}

#[test]
fn unreadable_input_is_an_error() {
    // Reading a directory fails.
    let fry = Fry::spawn_with(&[], |command, _| {
        let directory = rustix::fs::open("/", OFlags::RDONLY, Mode::empty());
        command.stdin(directory.unwrap());
    });

    let exit = fry.finish();

    assert_eq!(exit.code, Some(2));
    assert!(
        exit.screen.contains("failed to read input"),
        "{}",
        exit.screen
    );
    exit.assert_restored();
}

#[test]
fn input_and_output_formats() {
    struct Case {
        args: &'static [&'static str],
        input: &'static [u8],
        shown: &'static str,
        output: &'static [u8],
    }
    let case = |args, input, shown, output| Case {
        args,
        input,
        shown,
        output,
    };
    let cases = [
        case(&[], b"one\ntwo\n", " →one\n  two", b"one\n"),
        case(&[], b"unterminated", " →unterminated", b"unterminated\n"),
        case(
            &["-0"],
            b"one\ntwo\0three\0",
            " →one two\n  three",
            b"one\ntwo\0",
        ),
        case(&["--read0"], b"one\0", " →one", b"one\0"),
        case(
            &["-0", "--accept", "ctrl-y"],
            b"one\0",
            " →one",
            b"enter\0one\0",
        ),
        case(&["--accept", "ctrl-y"], b"one\n", " →one", b"enter\none\n"),
        case(&[], b"1\tone\n", " →1       one", b"1\tone\n"),
        case(&["--keyed"], b"1\tone\n", " →one", b"1\n"),
        // Split on the first tab only, and the label's tab expands.
        case(&["-k"], b"1\ta\tb\n", " →a       b", b"1\n"),
        case(&["-k"], b"bare\n", " →bare", b"bare\n"),
        // Only the label is matched.
        case(&["-k", "-q", "o"], b"o\tx\nx\to\n", " →o", b"x\n"),
        case(&["-q", "tw"], b"one\ntwo\n", "> tw\n →two", b"two\n"),
        case(&["--query", "-x"], b"a\na-x\n", "> -x\n →a-x", b"a-x\n"),
    ];

    for Case {
        args,
        input,
        shown,
        output,
    } in cases
    {
        let mut fry = Fry::with_input(args, input, shown);

        fry.type_keys(b"\r");

        let exit = fry.finish();
        assert_eq!(exit.code, Some(0), "{args:?}: {}", exit.screen);
        assert_eq!(
            exit.stdout.escape_ascii().to_string(),
            output.escape_ascii().to_string(),
            "{args:?}"
        );
        exit.assert_restored();
    }
}

#[test]
fn multi_accepts_every_selected_record_and_remembers_each() {
    let state = tempfile::tempdir().unwrap();
    let args = ["-m", "-k", "--accept", "ctrl-y", "--frecency", "all"];
    let mut fry = Fry::spawn_with(&args, |command, _| {
        command.env("XDG_STATE_HOME", state.path());
    });
    fry.send(b"1\tone\n2\ttwo\n3\tthree\n");
    fry.wait_for("the records", |screen| screen.contains("three"));

    // Down, Tab, Shift-Tab.
    fry.type_keys(b"\x0e\t\x1b[Z");
    fry.wait_for("the selection", |screen| {
        screen.contains(" 2 selected\n  one\n▌→two\n▌ three")
    });
    fry.type_keys(b"one\x19");

    let exit = fry.finish();
    assert_eq!(exit.code, Some(0), "{}", exit.screen);
    assert_eq!(exit.stdout, b"ctrl-y\n2\n3\n");
    exit.assert_restored();
    let database = rusqlite::Connection::open(state.path().join("fry/frecency.db")).unwrap();
    let picks: Vec<Vec<u8>> = database
        .prepare("SELECT value FROM picks ORDER BY rowid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(picks, [b"2", b"3"]);
}

#[test]
fn bytes_that_are_not_utf_8_are_replaced_on_screen_and_kept_in_output() {
    type Case = (
        &'static [&'static str],
        &'static [u8],
        &'static str,
        &'static [u8],
    );
    let cases: [Case; 2] = [
        (&[], b"a\xffb\n", "a\u{fffd}b", b"a\xffb\n"),
        (&["-k"], b"\xfe\tl\xff\n", "l\u{fffd}", b"\xfe\n"),
    ];

    for (args, records, shown, output) in cases {
        let mut fry = Fry::with_input(args, records, " →");
        // The emulator drops replacement characters, so look at what it was
        // sent.
        let replaced = fry
            .drawn
            .windows(shown.len())
            .any(|at| at == shown.as_bytes());
        assert!(replaced, "{args:?}: {}", fry.drawn.escape_ascii());

        fry.type_keys(b"\r");

        assert_eq!(fry.finish().stdout, output, "{args:?}");
    }
}

#[test]
fn matching_and_ordering() {
    let long = format!("{}b", "a".repeat(1030));
    let clipped = "a".repeat(78);
    let cases: [(&[&str], &str, &[&str]); 8] = [
        // An empty query keeps input order.
        (&[], "xaxb\nab\nba\n", &["xaxb", "ab", "ba"]),
        // Fuzzy, ignoring case, best first.
        (
            &["-q", "aB"],
            "xaxb\nba\nxxAb\nab\n",
            &["ab", "xxAb", "xaxb"],
        ),
        (
            &["-q", "ab", "--order", "rank"],
            "xaxb\nab\n",
            &["ab", "xaxb"],
        ),
        (
            &["-q", "ab", "--order", "input"],
            "xaxb\nba\nxxAb\nab\n",
            &["xaxb", "xxAb", "ab"],
        ),
        (&["-e", "-q", "aB"], "xaxb\nxxAb\nab\n", &["ab", "xxAb"]),
        (
            &["--exact", "-q", "ab", "--order", "input"],
            "xaxb\nxxAb\nab\n",
            &["xxAb", "ab"],
        ),
        // Too long to score, so it ranks below the scored matches.
        (&["-q", "ab"], "LONG\nxaxb\n", &["xaxb", &clipped]),
        (&["-e", "-q", "ab"], "LONG\nxab\n", &["xab", &clipped]),
    ];

    for (args, records, expected) in cases {
        let records = records.replace("LONG", &long);
        let expected: Vec<String> = expected
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let marker = if index == 0 { " →" } else { "  " };
                format!("{marker}{label}")
            })
            .collect();
        let mut fry = Fry::with_input(args, records.as_bytes(), " →");

        let listed = |screen: &str| screen.lines().skip(1).eq(expected.iter());
        fry.wait_for(&format!("{args:?} list {expected:?}"), listed);
    }
}

#[test]
fn matches_are_highlighted() {
    let long = format!("{}ab\n", "x".repeat(1030));
    let start_of_long = format!("ab{long}");
    let cases: [(&[&str], &str, &[u16]); 5] = [
        // fzy prefers the consecutive pair to the first of each.
        (&["-q", "ab"], "xaxbxab\n", &[7, 8]),
        // The first occurrence, not fzy's pick.
        (&["-e", "-q", "ab"], "xabx/ab\n", &[3, 4]),
        (&["-q", "AB"], "ab\n", &[2, 3]),
        // fzy doesn't highlight a label this long, but exact mode does.
        (&["-q", "ab"], &start_of_long, &[]),
        (&["-e", "-q", "ab"], &start_of_long, &[2, 3]),
    ];

    for (args, records, columns) in cases {
        let fry = Fry::with_input(args, records.as_bytes(), " →");

        assert_eq!(fry.underlined(1), columns, "{args:?}: {}", fry.screen());
    }
}

#[test]
fn every_accept_key_accepts_and_is_named() {
    let mut keys: Vec<(String, Vec<u8>)> = [
        ("enter", "\r"),
        ("alt-enter", "\x1b\r"),
        ("tab", "\t"),
        ("shift-tab", "\x1b[Z"),
        ("left", "\x1b[D"),
        ("right", "\x1b[C"),
        ("home", "\x1b[H"),
        ("home", "\x1b[1~"),
        ("end", "\x1b[F"),
        ("end", "\x1b[4~"),
        ("insert", "\x1b[2~"),
        ("delete", "\x1b[3~"),
        ("f1", "\x1bOP"),
        ("f2", "\x1bOQ"),
        ("f3", "\x1bOR"),
        ("f4", "\x1bOS"),
        ("f5", "\x1b[15~"),
        ("f6", "\x1b[17~"),
        ("f7", "\x1b[18~"),
        ("f8", "\x1b[19~"),
        ("f9", "\x1b[20~"),
        ("f10", "\x1b[21~"),
        ("f11", "\x1b[23~"),
        ("f12", "\x1b[24~"),
    ]
    .map(|(name, bytes)| (name.to_owned(), bytes.into()))
    .into();
    for letter in *b"abdefhloqrstvxyz" {
        // Ctrl with a letter sends its position in the alphabet.
        let name = format!("ctrl-{}", char::from(letter));
        keys.push((name, vec![letter - b'a' + 1]));
    }
    for character in (b'a'..=b'z').chain(b'0'..=b'9') {
        let name = format!("alt-{}", char::from(character));
        keys.push((name, vec![0x1b, character]));
    }
    let names: Vec<&str> = keys.iter().map(|(name, _)| name.as_str()).collect();
    let all = names.join(",");

    for (name, bytes) in &keys {
        let mut fry = Fry::with_input(&["--accept", &all], b"one\n", " →one");

        fry.type_keys(bytes);

        let exit = fry.finish();
        assert_eq!(exit.code, Some(0), "{name}: {}", exit.screen);
        assert_eq!(
            String::from_utf8(exit.stdout).unwrap(),
            format!("{name}\none\n")
        );
    }
}

#[test]
fn keys_that_are_not_listed_do_not_accept() {
    let mut fry = Fry::with_input(&["--accept", "ctrl-y"], b"one\n", " →one");

    // Tab, ctrl-o, alt-a, and f1, then a character to show they were read.
    fry.type_keys(b"\t\x0f\x1ba\x1bOPo");
    fry.wait_for_line(0, "> o");
    fry.type_keys(b"\r");

    assert_eq!(fry.finish().stdout, b"enter\none\n");
}

#[test]
fn keys_that_move_the_highlight() {
    let records: String = (0..100).map(|n| format!("r{n}\n")).collect();
    let mut fry = Fry::with_input(&[], records.as_bytes(), " →r0");
    // Down, Ctrl-N, Ctrl-J, Up, Ctrl-P, Ctrl-K, then PgDn and PgUp, where a
    // page is the 23 rows under the prompt.
    let steps: [(&[u8], u32); 12] = [
        (b"\x1b[B", 1),
        (b"\x0e", 2),
        (b"\x0a", 3),
        (b"\x1bOB", 4),
        (b"\x1b[A", 3),
        (b"\x10", 2),
        (b"\x0b", 1),
        (b"\x1bOA", 0),
        (b"\x1b[6~", 23),
        (b"\x1b[6~", 46),
        (b"\x1b[5~", 23),
        (b"\x1b[5~", 0),
    ];

    for (keys, record) in steps {
        fry.type_keys(keys);

        let highlighted = format!(" →r{record}");
        fry.wait_for(&highlighted, |screen| {
            screen.lines().any(|line| line == highlighted)
        });
    }
}

#[test]
fn keys_that_edit_the_query() {
    let mut fry = Fry::with_input(&["-q", "one two six"], b"one two six\n", " →one");
    let steps: [(&[u8], &str); 6] = [
        (b"\x7f", "> one two si"),
        // Ctrl-H.
        (b"\x08", "> one two s"),
        // Ctrl-W.
        (b"\x17", "> one two "),
        (b"\x17", "> one "),
        (b"X", "> one X"),
        // Ctrl-U.
        (b"\x15", "> "),
    ];

    for (keys, prompt) in steps {
        fry.type_keys(keys);

        fry.wait_for_line(0, prompt);
    }
}

#[test]
fn the_header_is_above_the_prompt_and_the_list() {
    let mut fry = Fry::with_input(&["--header", "pick one"], b"one\ntwo\n", " →one");

    fry.wait_for("the layout", |screen| {
        screen == "pick one\n> \n →one\n  two"
    });
}

#[test]
fn the_highlight_follows_the_best_match_until_a_key_moves_it() {
    let mut fry = Fry::spawn(&["-q", "ab", "--preview", "true"]);
    fry.send(b"xaxxb\n");
    fry.wait_for("the first match", |screen| screen.contains(" →xaxxb"));
    // Up and Down have nowhere to go, so neither moves the highlight. Ctrl-/
    // shows that they were read, without changing the query.
    fry.type_keys(b"\x10\x0e\x1f");
    fry.wait_for_line(11, &"─".repeat(80));

    fry.send(b"xaxb\n");
    fry.wait_for_line(1, " →xaxb");

    fry.type_keys(b"\x0e");
    fry.wait_for_line(2, " →xaxxb");
    fry.send(b"ab\n");
    fry.wait_for_line(1, "  ab");
    fry.wait_for_line(3, " →xaxxb");

    // A new query goes back to the best match.
    fry.type_keys(b"\x7f");
    fry.wait_for_line(0, "> a");
    fry.wait_for_line(1, " →ab");
}

#[test]
fn a_record_appears_once_the_slow_producer_finishes_it() {
    let mut fry = Fry::spawn(&[]);
    fry.send(b"one\ntw");
    fry.wait_for_line(1, " →one");

    fry.type_keys(b"t");
    fry.wait_for("no match yet", |screen| screen == "> t");
    fry.send(b"o\nthree");
    fry.wait_for_line(1, " →two");
    // The end of input ends the last record.
    fry.stdin = None;
    fry.wait_for_line(2, "  three");
}

#[test]
fn the_preview_is_beside_then_below_then_hidden() {
    let mut fry = Fry::with_input(&["--preview", "echo shown"], b"one\n", "│shown");
    let beside = format!("{:<39}│", " →one");
    fry.wait_for_line(0, &format!("{:<39}│shown", "> "));
    fry.wait_for_line(1, &beside);

    // Ctrl-/.
    fry.type_keys(b"\x1f");
    fry.wait_for_line(11, &"─".repeat(80));
    fry.wait_for_line(12, "shown");

    fry.type_keys(b"\x1f");
    fry.wait_for("no preview", |screen| screen == "> \n →one");

    fry.type_keys(b"\x1f");
    fry.wait_for_line(0, &format!("{:<39}│shown", "> "));
}

#[test]
fn cycling_does_nothing_without_a_preview() {
    let mut fry = Fry::with_input(&[], b"one\n", " →one");

    fry.type_keys(b"\x1fo");

    fry.wait_for("the same layout", |screen| screen == "> o\n →one");
}

#[test]
fn the_preview_follows_the_query_and_clears_without_a_match() {
    let mut fry = Fry::with_input(&["--preview", PRINT_PID], b"one\ntwo\n", " →one");
    let first = fry.preview_pid("one");

    fry.type_keys(b"tw");
    let second = fry.preview_pid("two");
    fry.wait_until("the first preview to die", || !is_running(first));

    fry.type_keys(b"z");
    fry.wait_until("the second preview to die", || !is_running(second));
    fry.wait_for("an empty pane", |screen| !screen.contains("two"));
}

#[test]
fn the_preview_is_given_the_value_quoted() {
    // Each would be changed, or run, by a shell that saw it unquoted.
    let cases: [(&[&str], &[u8], &str); 3] = [
        (
            &[],
            b"a  'b' \"c\" $HOME `id`; *\n",
            "[a  'b' \"c\" $HOME `id`; *]",
        ),
        (&["-k"], b"the value\tlabel\n", "[the value]"),
        (&["-0"], b"two\nlines\0", "│lines]"),
    ];

    for (args, records, shown) in cases {
        let mut args = args.to_vec();
        args.extend(["--preview", r"printf '[%s]\n' {}"]);

        Fry::with_input(&args, records, shown);
    }
}

#[test]
fn the_preview_shows_both_streams_with_colors_cut_off_at_the_edge() {
    // A title, a screen clear, and a cursor move around colored text.
    let command = concat!(
        r"printf '\033]0;title\007\033[2J\033[31;1mred\033[0m\033[5;5H!\n'; ",
        "echo error >&2; ",
        "printf '%050d\\n' 0; echo last",
    );
    let mut fry = Fry::with_input(&["--preview", command], b"one\n", "│last");

    let pane: Vec<String> = fry
        .screen()
        .lines()
        .map(|line| line.split_once('│').unwrap().1.to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(pane, ["red!", "error", &"0".repeat(40), "last"]);
    fry.wait_for_line(0, &format!("{:<39}│red!", "> "));
    let red = fry.cell(0, 40);
    assert_eq!(red.fgcolor(), vt100::Color::Idx(1));
    assert!(red.bold());
    let plain = fry.cell(0, 43);
    assert_eq!(plain.fgcolor(), vt100::Color::Default);
    assert!(!plain.bold());
}

#[test]
fn a_preview_with_too_much_output_is_killed() {
    let mut fry = Fry::spawn(&["--preview", "echo {} $$ .; exec yes"]);
    fry.send(b"one\n");

    let preview = fry.preview_pid("one");

    fry.wait_until("the preview to die", || !is_running(preview));
    fry.wait_for("its output", |screen| screen.contains("│y"));
}

#[test]
fn invalid_options_are_errors() {
    let cases: [(&[&str], &str); 7] = [
        (&["--nope"], "unexpected argument"),
        (&["--order", "size"], "invalid value"),
        (&["--header"], "a value is required"),
        (&["--accept", "ctrl-i"], "use `tab`"),
        (&["--accept", "ctrl-m"], "use `enter`"),
        (&["--accept", "ctrl-n"], "already moves down"),
        (&["--accept", "tab, f1"], "unknown --accept key name"),
    ];

    for (args, message) in cases {
        let exit = Fry::spawn(args).finish();

        assert_eq!(exit.code, Some(2), "{args:?}: {}", exit.screen);
        assert_eq!(exit.stdout, b"", "{args:?}");
        assert!(exit.screen.contains(message), "{args:?}: {}", exit.screen);
        exit.assert_restored();
    }
}

#[test]
fn a_panic_is_an_error() {
    // No thread can have a stack this large, so starting the runtime panics.
    // The terminal isn't open yet: `ui.rs` covers restoring it on a panic.
    let fry = Fry::spawn_with(&[], |command, _| {
        command.env("RUST_MIN_STACK", (1_u64 << 60).to_string());
    });

    let exit = fry.finish();

    assert_eq!(exit.code, Some(2), "{}", exit.screen);
    assert_eq!(exit.stdout, b"");
    assert!(
        exit.screen.contains("Main thread panicked"),
        "{}",
        exit.screen
    );
    exit.assert_restored();
}

#[test]
fn an_error_that_cannot_be_reported_still_exits_2() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut command = Command::new(env!("CARGO_BIN_EXE_fry"));
    command
        .args(["--accept", "nope"])
        .stdin(Stdio::null())
        .stderr(writer);

    let output = output(&mut command);

    assert_eq!(output.status.code(), Some(2), "{}", output.status);
}

/// Runs fry in `directory`, with its state in `state`, and accepts the first
/// record once the screen shows `shown`.
fn pick(state: &Path, directory: &Path, args: &[&str], shown: &str) -> Exit {
    let mut fry = Fry::spawn_with(args, |command, _| {
        command.env("XDG_STATE_HOME", state).current_dir(directory);
    });
    fry.send(b"1\tone\n2\ttwo\n3\tthree");
    fry.stdin = None;
    fry.wait_for(shown, |screen| screen.contains(shown));
    fry.type_keys(b"\r");

    fry.finish()
}

#[test]
fn frecency_remembers_picks_by_directory() {
    let [state, here, there] = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let state = state.path().join("new");
    let accepts = |directory: &TempDir, args: &[&str], shown, output: &[u8]| {
        let exit = pick(&state, directory.path(), &[&["-k"], args].concat(), shown);
        assert_eq!(exit.code, Some(0), "{args:?}: {}", exit.screen);
        assert_eq!(exit.stdout, output, "{args:?}");
        exit.assert_restored();
    };
    let cwd = ["--frecency", "cwd"];
    let all = ["--frecency", "all"];
    let unpicked = " →one\n  two\n  three";

    // Without the option, nothing is remembered or even created.
    accepts(&here, &["-q", "tw"], " →two", b"2\n");
    assert!(!state.exists());

    accepts(
        &here,
        &[&cwd[..], &["-q", "thr"]].concat(),
        " →three",
        b"3\n",
    );
    let mode = fs_err::metadata(state.join("fry")).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o700);

    // The last record has no delimiter, and is boosted all the same.
    accepts(&here, &cwd, " →three\n  one\n  two", b"3\n");
    // Two picks of "three" beat the shorter "two".
    accepts(
        &here,
        &[&all[..], &["-q", "t"]].concat(),
        " →three\n  two",
        b"3\n",
    );
    accepts(&there, &all, " →three\n  one\n  two", b"3\n");
    accepts(&here, &[], unpicked, b"1\n");
    accepts(
        &here,
        &[&all[..], &["--order", "input"]].concat(),
        unpicked,
        b"1\n",
    );
    // Neither "three" from `here` nor "one" counts in `state`.
    let exit = pick(&state, &state, &["-k", "--frecency", "cwd"], unpicked);
    assert_eq!(exit.stdout, b"1\n");
}

#[test]
fn a_pick_is_saved_with_the_time_it_was_made() {
    let unix_time = || {
        let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        i64::try_from(since_epoch.as_secs()).unwrap()
    };
    let state = tempfile::tempdir().unwrap();

    let before = unix_time();
    let exit = pick(state.path(), state.path(), &["--frecency", "all"], " →1");
    let after = unix_time();

    assert_eq!(exit.code, Some(0), "{}", exit.screen);
    let database = rusqlite::Connection::open(state.path().join("fry/frecency.db")).unwrap();
    let picked_at: i64 = database
        .query_row("SELECT picked_at FROM picks", [], |row| row.get(0))
        .unwrap();
    assert!(
        (before..=after).contains(&picked_at),
        "{before} {picked_at} {after}"
    );
}

#[test]
fn aborting_and_accepting_nothing_remember_nothing() {
    let state = tempfile::tempdir().unwrap();
    for (keys, code) in [(b"\x1b".as_slice(), 130), (b"zz\r", 1)] {
        let mut fry = Fry::spawn_with(&["--frecency", "all"], |command, _| {
            command.env("XDG_STATE_HOME", state.path());
        });
        fry.send(b"one\ntwo\n");
        fry.wait_for("the records", |screen| screen.contains(" →one\n  two"));
        fry.type_keys(b"\x0e");
        fry.wait_for("the highlight", |screen| screen.contains(" →two"));
        fry.type_keys(keys);
        assert_eq!(fry.finish().code, Some(code));
    }

    let database = rusqlite::Connection::open(state.path().join("fry/frecency.db")).unwrap();
    let picks: i64 = database
        .query_row("SELECT count(*) FROM picks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(picks, 0);
}

#[test]
fn frecency_falls_back_to_the_home_directory() {
    let home = tempfile::tempdir().unwrap();
    let mut fry = Fry::spawn_with(&["--frecency", "all"], |command, _| {
        command.env("HOME", home.path()).env("XDG_STATE_HOME", "");
    });

    fry.wait_for("the prompt", |screen| screen.starts_with('>'));

    let database = home.path().join(".local/state/fry/frecency.db");
    assert!(database.exists());
}

#[test]
fn frecency_without_a_home_directory_is_an_error() {
    let state = tempfile::tempdir().unwrap();
    for home in [None, Some("")] {
        let exit = Fry::spawn_with(&["--frecency", "all"], |command, _| {
            command.env("XDG_STATE_HOME", state.path());
            match home {
                Some(home) => command.env("HOME", home),
                None => command.env_remove("HOME"),
            };
        })
        .finish();

        assert_eq!(exit.code, Some(2), "{home:?}: {}", exit.screen);
        assert!(exit.screen.contains("HOME isn't set"), "{}", exit.screen);
        exit.assert_restored();
    }
}

#[test]
fn an_unusable_frecency_database_is_an_error() {
    let state = tempfile::tempdir().unwrap();
    let file = state.path().join("file");
    fs_err::write(&file, "").unwrap();
    fs_err::create_dir_all(state.path().join("corrupt/fry")).unwrap();
    fs_err::write(
        state.path().join("corrupt/fry/frecency.db"),
        "not a database".repeat(100),
    )
    .unwrap();
    let cases = [
        (file, "failed to create"),
        (state.path().join("corrupt"), "failed to use the frecency"),
    ];

    for (state_home, message) in cases {
        let exit = Fry::spawn_with(&["--frecency", "all"], |command, _| {
            command.env("XDG_STATE_HOME", state_home);
        })
        .finish();

        assert_eq!(exit.code, Some(2), "{}", exit.screen);
        assert!(exit.screen.contains(message), "{}", exit.screen);
        exit.assert_restored();
    }
}

#[test]
fn a_pick_that_cannot_be_saved_is_still_output() {
    let state = tempfile::tempdir().unwrap();
    let mut fry = Fry::spawn_with(&["--frecency", "all"], |command, _| {
        command.env("XDG_STATE_HOME", state.path());
    });
    fry.send(b"one\n");
    fry.wait_for("the record", |screen| screen.contains(" →one"));
    // Another process is writing, and doesn't finish.
    let database = rusqlite::Connection::open(state.path().join("fry/frecency.db")).unwrap();
    database.execute_batch("BEGIN IMMEDIATE").unwrap();

    fry.type_keys(b"\r");

    let exit = fry.finish();
    assert_eq!(exit.code, Some(0), "{}", exit.screen);
    assert_eq!(exit.stdout, b"one\n");
    assert!(exit.screen.contains("wasn't remembered"), "{}", exit.screen);
    exit.assert_restored();
}

/// A preview that shows its record and process id, then runs until killed.
const PRINT_PID: &str = "echo {} $$ .; exec sleep 1000";

/// Runs a command that has no pseudo-terminal to its end.
fn output(command: &mut Command) -> Output {
    command.stdout(Stdio::piped());
    let spawning = SPAWNING.lock().unwrap_or_else(PoisonError::into_inner);
    let child = command.spawn().unwrap();
    drop(spawning);

    child.wait_with_output().unwrap()
}

fn is_running(pid: Pid) -> bool {
    rustix::process::test_kill_process(pid).is_ok()
}

/// fry, and the pseudo-terminal that controls it.
struct Fry {
    child: Child,
    stdin: Option<ChildStdin>,
    /// Everything fry has written to the terminal.
    drawn: Vec<u8>,
    /// Never blocks on reading.
    master: Option<OwnedFd>,
    terminal: vt100::Parser,
}

impl Fry {
    fn spawn(args: &[&str]) -> Self {
        Self::spawn_with(args, |_, _| {})
    }

    /// `setup` may change the command, and is given the terminal. Stdin is a
    /// pipe unless it says otherwise.
    fn spawn_with(args: &[&str], setup: impl FnOnce(&mut Command, &OwnedFd)) -> Self {
        let _spawning = SPAWNING.lock().unwrap_or_else(PoisonError::into_inner);
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY;
        let master = rustix::pty::openpt(flags).unwrap();
        rustix::pty::grantpt(&master).unwrap();
        rustix::pty::unlockpt(&master).unwrap();
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC).unwrap();
        let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let slave = rustix::fs::open(&name, flags, Mode::empty()).unwrap();
        rustix::fs::fcntl_setfl(&master, OFlags::NONBLOCK).unwrap();

        let mut command = Command::new(env!("CARGO_BIN_EXE_fry"));
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        setup(&mut command, &slave);
        // SAFETY: setsid and ioctl are async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stderr())?;
                Ok(())
            });
        }

        set_size(&master, 80, 24);
        let mut child = command.spawn().unwrap();

        Self {
            stdin: child.stdin.take(),
            child,
            master: Some(master),
            terminal: vt100::Parser::new(cells(24), cells(80), 0),
            drawn: Vec::new(),
        }
    }

    /// Spawns fry, sends it `records`, ends the input, and waits until the
    /// screen shows `shown`.
    fn with_input(args: &[&str], records: &[u8], shown: &str) -> Self {
        let mut fry = Self::spawn(args);
        fry.send(records);
        fry.stdin = None;
        fry.wait_for(shown, |screen| screen.contains(shown));
        fry
    }

    /// Waits until a row of the screen, counting from 0, reads `expected`.
    fn wait_for_line(&mut self, row: usize, expected: &str) {
        self.wait_for(expected, |screen| {
            screen.lines().nth(row).unwrap_or_default() == expected
        });
    }

    fn cell(&self, row: u16, column: u16) -> &vt100::Cell {
        self.terminal.screen().cell(row, column).unwrap()
    }

    /// The columns of a row that are underlined, as matches are.
    fn underlined(&self, row: u16) -> Vec<u16> {
        (0..80)
            .filter(|&column| self.cell(row, column).underline())
            .collect()
    }

    fn send(&mut self, records: &[u8]) {
        self.stdin.as_mut().unwrap().write_all(records).unwrap();
    }

    fn type_keys(&mut self, bytes: &[u8]) {
        let master = self.master.as_ref().unwrap();
        assert_eq!(rustix::io::write(master, bytes), Ok(bytes.len()));
    }

    fn resize(&mut self, columns: u16, rows: u16) {
        self.terminal
            .screen_mut()
            .set_size(cells(rows), cells(columns));
        set_size(self.master.as_ref().unwrap(), columns, rows);
    }

    /// The process id that [`PRINT_PID`] shows for `record`.
    fn preview_pid(&mut self, record: &str) -> Pid {
        let find = |screen: &str| {
            let line = screen.lines().next()?;
            let (_, shown) = line.split_once(&format!("│{record} "))?;
            Pid::from_raw(shown.strip_suffix(" .")?.parse().ok()?)
        };
        self.wait_for("the preview", |screen| find(screen).is_some());
        find(&self.screen()).unwrap()
    }

    /// The text on the screen, with `→` before the highlighted record's label.
    /// Only its colors tell it apart otherwise.
    fn screen(&self) -> String {
        let screen = self.terminal.screen();
        let mark = |(row, line): (u16, &str)| {
            let highlighted = screen.cell(row, 1).is_some_and(vt100::Cell::inverse);
            line.chars()
                .enumerate()
                .map(|(column, c)| if highlighted && column == 1 { '→' } else { c })
                .collect::<String>()
        };
        let lines: Vec<String> = (0..).zip(screen.contents().split('\n')).map(mark).collect();
        lines.join("\n")
    }

    fn wait_for(&mut self, what: &str, ready: impl Fn(&str) -> bool) {
        let start = Instant::now();
        while !ready(&self.screen()) {
            assert!(
                start.elapsed() < TIMEOUT,
                "never saw {what}:\n{}",
                self.screen()
            );
            self.read_screen();
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_until(&mut self, what: &str, done: impl Fn() -> bool) {
        self.wait_for(what, |_| done());
    }

    /// Takes in what fry has drawn so far.
    fn read_screen(&mut self) {
        let mut buffer = [0; 4096];
        while let Some(master) = &self.master
            && let Ok(count) = rustix::io::read(master, &mut buffer)
            && count > 0
        {
            self.terminal.process(&buffer[..count]);
            self.drawn.extend_from_slice(&buffer[..count]);
        }
    }

    /// Waits for fry to exit by itself, and returns its status code.
    fn wait(&mut self) -> Option<i32> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "fry didn't exit:\n{}",
                self.screen()
            );
            self.read_screen();
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn finish(mut self) -> Exit {
        let code = self.wait();
        let modes = rustix::termios::tcgetattr(self.master.as_ref().unwrap())
            .unwrap()
            .local_modes;
        self.read_screen();
        let mut stdout = Vec::new();
        let mut pipe = self.child.stdout.take().unwrap();
        pipe.read_to_end(&mut stdout).unwrap();

        Exit {
            code,
            stdout,
            screen: self.screen(),
            restored: modes.contains(LocalModes::ICANON | LocalModes::ECHO)
                && !self.terminal.screen().alternate_screen()
                && !self.terminal.screen().hide_cursor(),
        }
    }
}

impl Drop for Fry {
    fn drop(&mut self) {
        // Terminated rather than killed, so that it kills its preview.
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = rustix::process::kill_process(Pid::from_child(&self.child), Signal::TERM);
            // On macOS, a process that controls a terminal can't finish exiting
            // until its output is read or the terminal is closed.
            self.master = None;
            let _ = self.child.wait();
        }
    }
}

/// What fry left behind.
struct Exit {
    code: Option<i32>,
    stdout: Vec<u8>,
    screen: String,
    restored: bool,
}

impl Exit {
    fn assert_restored(&self) {
        assert!(self.restored, "{}", self.screen);
    }
}

fn cells(count: u16) -> NonZeroU16 {
    NonZeroU16::new(count).unwrap()
}

fn set_size(master: &OwnedFd, columns: u16, rows: u16) {
    let size = Winsize {
        ws_row: rows,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    rustix::termios::tcsetwinsize(master, size).unwrap();
}
