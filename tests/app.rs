//! The built binary on a real pseudo-terminal, with stdin and stdout as pipes.
//!
//! These cover how the event loop connects the modules. What each event does to
//! fry's state is tested in the `app` module.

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
use std::os::unix::process::CommandExt as _;
use std::process::Child;
use std::process::ChildStdin;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::process::Pid;
use rustix::process::Signal;
use rustix::pty::OpenptFlags;
use rustix::termios::LocalModes;
use rustix::termios::Winsize;

const TIMEOUT: Duration = Duration::from_secs(30);

#[test]
fn picks_a_record_while_the_producer_is_still_running() {
    let mut fry = Fry::spawn(&["--accept", "ctrl-y", "-k", "--header", "pick"]);
    fry.wait_for("the empty list", |screen| screen.contains("pick\n>"));

    fry.send(b"1\talpha\n2\tbeta\n");
    fry.wait_for("the first records", |screen| screen.contains("▌ alpha"));
    fry.send(b"3\tgamma\n");
    fry.wait_for("a later record", |screen| screen.contains("gamma"));

    fry.type_keys(b"mm");
    fry.wait_for("the match", |screen| {
        screen.contains("▌ gamma") && !screen.contains("alpha")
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
    let mut fry = Fry::spawn_with(&["-q", "last"], |_| Stdio::from(file));
    fry.wait_for("the last record", |screen| screen.contains("▌ last"));

    fry.type_keys(b"\x15bet\r");

    let exit = fry.finish();
    assert_eq!(exit.code, Some(0), "{}", exit.screen);
    assert_eq!(exit.stdout, b"beta\n");
}

#[test]
fn no_match_exits_1_and_aborting_exits_130() {
    for (keys, code) in [(b"\r", 1), (b"\x1b", 130)] {
        let mut fry = Fry::spawn(&[]);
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
    fry.wait_for("the clipped record", |screen| screen.contains("▌ aaa"));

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
    let fry = Fry::spawn_with(&[], |slave| Stdio::from(slave.try_clone().unwrap()));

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
    // A new session has no controlling terminal.
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }

    let output = command.output().unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("can't open the terminal"), "{stderr}");
}

#[test]
fn unreadable_input_is_an_error() {
    // Reading a directory fails.
    let fry = Fry::spawn_with(&[], |_| {
        let directory = rustix::fs::open("/", OFlags::RDONLY, Mode::empty());
        Stdio::from(directory.unwrap())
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

/// A preview that shows its record and process id, then runs until killed.
const PRINT_PID: &str = "echo {} $$ .; exec sleep 1000";

fn is_running(pid: Pid) -> bool {
    rustix::process::test_kill_process(pid).is_ok()
}

/// fry, and the pseudo-terminal that controls it.
struct Fry {
    child: Child,
    stdin: Option<ChildStdin>,
    /// Never blocks on reading.
    master: Option<OwnedFd>,
    terminal: vt100::Parser,
}

impl Fry {
    fn spawn(args: &[&str]) -> Self {
        Self::spawn_with(args, |_| Stdio::piped())
    }

    /// `stdin` is given the terminal.
    fn spawn_with(args: &[&str], stdin: impl FnOnce(&OwnedFd) -> Stdio) -> Self {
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
            .stdin(stdin(&slave))
            .stdout(Stdio::piped())
            .stderr(Stdio::from(slave));
        // SAFETY: setsid and ioctl are async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stderr())?;
                Ok(())
            });
        }

        let mut fry = Self {
            child: {
                set_size(&master, 80, 24);
                command.spawn().unwrap()
            },
            stdin: None,
            master: Some(master),
            terminal: vt100::Parser::new(cells(24), cells(80), 0),
        };
        fry.stdin = fry.child.stdin.take();
        fry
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

    fn screen(&self) -> String {
        self.terminal.screen().contents()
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
