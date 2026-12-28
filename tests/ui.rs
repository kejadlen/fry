//! The ui module against a real pseudo-terminal.
//!
//! Each test runs this test binary again as a child whose controlling terminal
//! is a new pseudo-terminal, with stdin and stdout as pipes, as fry's are. The
//! `child` test below is what the child runs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use std::env;
use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::io::Write as _;
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt as _;
use std::process::Child;
use std::process::ChildStdout;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use fry::ui;
use fry::ui::AcceptKey;
use fry::ui::Action;
use fry::ui::Layout;
use fry::ui::PreviewPosition;
use fry::ui::Size;
use fry::ui::Terminal;
use fry::ui::TerminalError;
use fry::ui::View;
use futures_util::StreamExt as _;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::pty::OpenptFlags;
use rustix::termios::LocalModes;
use rustix::termios::Winsize;

const SCENARIO: &str = "FRY_UI_SCENARIO";
/// Starts the lines the child reports, to tell them from the test harness's.
const REPORT: &str = "report: ";
const TIMEOUT: Duration = Duration::from_secs(30);

#[test]
fn keys_map_to_their_actions_as_a_terminal_sends_them() {
    use AcceptKey as Key;
    use Action::Abort;
    use Action::Accept;
    use Action::CyclePreview;
    use Action::DeleteChar;
    use Action::Down;
    use Action::Insert;
    use Action::Up;

    let cases: &[(&[u8], Action)] = &[
        (b"a", Insert('a')),
        (b"Z", Insert('Z')),
        (b" ", Insert(' ')),
        ("é".as_bytes(), Insert('é')),
        // Down, in both cursor key modes, Ctrl-N, and Ctrl-J.
        (b"\x1b[B", Down),
        (b"\x1bOB", Down),
        (b"\x0e", Down),
        (b"\n", Down),
        (b"\x1b[A", Up),
        (b"\x1bOA", Up),
        (b"\x10", Up),
        (b"\x0b", Up),
        (b"\x1b[6~", Action::PageDown),
        (b"\x1b[5~", Action::PageUp),
        (b"\x7f", DeleteChar),
        (b"\x17", Action::DeleteWord),
        (b"\x15", Action::ClearQuery),
        (b"\x1f", CyclePreview),
        (b"\r", Accept(Key::Enter)),
        (b"\x1b", Abort),
        (b"\x03", Abort),
        (b"\x07", Abort),
        // Listed accept keys.
        (b"\x08", Accept(Key::Ctrl('h'))),
        (b"\x19", Accept(Key::Ctrl('y'))),
        (b"\t", Accept(Key::Tab)),
        (b"\x1b[Z", Accept(Key::ShiftTab)),
        (b"\x1b\r", Accept(Key::AltEnter)),
        (b"\x1bx", Accept(Key::Alt('x'))),
        (b"\x1b1", Accept(Key::Alt('1'))),
        (b"\x1b[D", Accept(Key::Left)),
        (b"\x1b[C", Accept(Key::Right)),
        (b"\x1b[H", Accept(Key::Home)),
        (b"\x1bOH", Accept(Key::Home)),
        (b"\x1b[1~", Accept(Key::Home)),
        (b"\x1b[F", Accept(Key::End)),
        (b"\x1bOF", Accept(Key::End)),
        (b"\x1b[4~", Accept(Key::End)),
        (b"\x1b[2~", Accept(Key::Insert)),
        (b"\x1b[3~", Accept(Key::Delete)),
        (b"\x1bOP", Accept(Key::F(1))),
        (b"\x1b[11~", Accept(Key::F(1))),
        (b"\x1bOS", Accept(Key::F(4))),
        (b"\x1b[15~", Accept(Key::F(5))),
        (b"\x1b[24~", Accept(Key::F(12))),
    ];
    let accept = "ctrl-h,ctrl-y,tab,shift-tab,alt-enter,alt-x,alt-1,left,right,home,end,\
                  insert,delete,f1,f4,f5,f12";

    let mut pty = Pty::spawn(&format!("keys {accept}"));
    assert_eq!(pty.report(), "ready");
    for (bytes, action) in cases {
        pty.type_keys(bytes);
        assert_eq!(pty.report(), format!("{action:?}"), "{bytes:?}");
    }

    pty.resize(33, 7);
    assert_eq!(pty.report(), "Resize");
    assert_eq!(pty.report(), "33x7");
}

#[test]
fn ctrl_h_deletes_unless_it_accepts() {
    let mut pty = Pty::spawn("keys tab");
    assert_eq!(pty.report(), "ready");

    pty.type_keys(b"\x08");

    assert_eq!(pty.report(), "DeleteChar");
}

#[test]
fn drawing_takes_over_the_terminal_and_dropping_gives_it_back() {
    let mut pty = Pty::spawn("draw");

    assert_eq!(pty.report(), "drawn");
    assert!(!pty.is_cooked());
    pty.wait_for_screen(|screen| screen.alternate_screen() && screen.contents() == "> query");

    pty.type_keys(b"\r");
    let (status, screen) = pty.finish();
    assert!(status.success());
    screen.assert_restored();
    assert_eq!(screen.contents(), "");
}

#[test]
fn a_panic_restores_the_terminal_and_leaves_its_message() {
    for scenario in ["panic", "panic-elsewhere"] {
        let pty = Pty::spawn(scenario);

        let (status, screen) = pty.finish();

        assert!(!status.success(), "{scenario}");
        screen.assert_restored();
        assert!(
            screen.contents().contains("the picker broke"),
            "{scenario}: {}",
            screen.contents()
        );
    }
}

#[test]
fn an_error_restores_the_terminal() {
    let pty = Pty::spawn("error");

    let (status, screen) = pty.finish();

    assert!(!status.success());
    screen.assert_restored();
}

#[test]
fn restoring_by_hand_stops_later_drawing() {
    let mut pty = Pty::spawn("restore");

    assert_eq!(pty.report(), "AlreadyOpen");
    assert_eq!(pty.report(), "Restored");
    let (status, screen) = pty.finish();
    assert!(status.success());
    screen.assert_restored();
}

#[test]
fn a_hung_up_terminal_does_not_stop_the_exit() {
    let mut pty = Pty::spawn("hangup");
    assert_eq!(pty.report(), "drawn");

    // Closes the terminal's side that the test holds, as closing a float does.
    pty.master = None;

    assert_eq!(pty.report(), "Draw");
    assert!(pty.child.wait().unwrap().success());
}

#[test]
fn no_terminal_is_an_error() {
    let mut command = child_command("no-terminal");
    command.stderr(Stdio::piped());
    // A new session has no controlling terminal, so /dev/tty can't open.
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }

    let output = command.output().unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("report: Open"), "{stdout}");
}

/// Not a test of its own: what the child processes run.
#[test]
fn child() {
    let Ok(scenario) = env::var(SCENARIO) else {
        return;
    };
    let (scenario, accept) = scenario.split_once(' ').unwrap_or((&scenario, ""));

    match scenario {
        "keys" => keys(&ui::parse_accept_keys(accept, false).unwrap()),
        "draw" => {
            let mut terminal = draw();
            report("drawn");
            next_action(&terminal);
            // Draws again after input, then drops.
            let size = terminal.size().unwrap();
            let layout = Layout::new(size, false, PreviewPosition::Hidden);
            terminal.draw(&layout, &View::default()).unwrap();
        }
        "panic" => {
            let _terminal = draw();
            panic!("the picker broke");
        }
        "panic-elsewhere" => {
            let mut terminal = draw();
            thread::spawn(|| panic!("the picker broke"))
                .join()
                .unwrap_err();
            let layout = Layout::new(Size::default(), false, PreviewPosition::Hidden);
            let error = terminal.draw(&layout, &View::default()).unwrap_err();
            assert!(matches!(error, TerminalError::Restored));
            std::process::exit(1);
        }
        "error" => {
            fn fail() -> Result<(), &'static str> {
                let _terminal = draw();
                Err("broke")
            }
            fail().unwrap();
        }
        "restore" => {
            let mut terminal = draw();
            report(&variant(&Terminal::open().unwrap_err()));
            ui::restore();
            let layout = Layout::new(Size::default(), false, PreviewPosition::Hidden);
            report(&variant(
                &terminal.draw(&layout, &View::default()).unwrap_err(),
            ));
        }
        "hangup" => {
            // The hangup signal is the app's to handle. Here it's ignored, to
            // see that the module copes with the terminal being gone.
            survive_hangup();
            let mut terminal = draw();
            report("drawn");
            let layout = Layout::new(
                Size {
                    columns: 9,
                    rows: 2,
                },
                false,
                PreviewPosition::Hidden,
            );
            let error = loop {
                match terminal.draw(&layout, &View::default()) {
                    Ok(()) => thread::sleep(Duration::from_millis(10)),
                    Err(error) => break error,
                }
            };
            report(&variant(&error));
        }
        "no-terminal" => report(&variant(&Terminal::open().unwrap_err())),
        other => panic!("unknown scenario {other}"),
    }
}

/// Replaces SIGHUP's default action, which would kill the child. The handler
/// stays after the runtime that set it up is gone.
fn survive_hangup() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let kind = tokio::signal::unix::SignalKind::hangup();
    drop(tokio::signal::unix::signal(kind).unwrap());
}

fn keys(accept: &[AcceptKey]) {
    let terminal = Terminal::open().unwrap();
    let mut actions = terminal.actions(accept.to_vec()).unwrap();
    report("ready");

    let runtime = tokio::runtime::Runtime::new().unwrap();
    // Runs until the parent kills it.
    while let Some(action) = runtime.block_on(actions.next()) {
        let action = action.unwrap();
        report(&format!("{action:?}"));
        if action == Action::Resize {
            let size = terminal.size().unwrap();
            report(&format!("{}x{}", size.columns, size.rows));
        }
    }
}

fn next_action(terminal: &Terminal) -> Action {
    let mut actions = terminal.actions(Vec::new()).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(actions.next()).unwrap().unwrap()
}

fn draw() -> Terminal {
    let mut terminal = Terminal::open().unwrap();
    let layout = Layout::new(terminal.size().unwrap(), false, PreviewPosition::Hidden);
    let view = View {
        query: "query",
        ..View::default()
    };
    terminal.draw(&layout, &view).unwrap();
    terminal
}

fn report(message: &str) {
    let mut stdout = std::io::stdout();
    writeln!(stdout, "\n{REPORT}{message}").unwrap();
    stdout.flush().unwrap();
}

/// An error's variant name.
fn variant(error: &TerminalError) -> String {
    let debug = format!("{error:?}");
    debug.split('(').next().unwrap().to_owned()
}

fn child_command(scenario: &str) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env(SCENARIO, scenario)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command
}

/// A child process and the pseudo-terminal it runs on.
struct Pty {
    child: Child,
    reports: mpsc::Receiver<String>,
    master: Option<Arc<OwnedFd>>,
    /// Everything the child has written to the terminal.
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

const COLUMNS: u16 = 80;
const ROWS: u16 = 24;

impl Pty {
    fn spawn(scenario: &str) -> Self {
        let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        rustix::pty::grantpt(&master).unwrap();
        rustix::pty::unlockpt(&master).unwrap();
        let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
        let slave = rustix::fs::open(&name, OFlags::RDWR | OFlags::NOCTTY, Mode::empty()).unwrap();
        set_size(&master, COLUMNS, ROWS);
        // A read that returns when there's nothing to read lets the reader
        // thread notice it should stop.
        rustix::fs::fcntl_setfl(&master, OFlags::NONBLOCK).unwrap();
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC).unwrap();

        let mut command = child_command(scenario);
        // stderr is the terminal, as it is for fry.
        command.stderr(Stdio::from(slave));
        // SAFETY: setsid and ioctl are async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stderr())?;
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        // Drops the test's copy of the slave.
        drop(command);

        let reports = reports(child.stdout.take().unwrap());
        let master = Arc::new(master);
        let output = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reader = thread::spawn({
            let master = Arc::downgrade(&master);
            let output = Arc::clone(&output);
            let stop = Arc::clone(&stop);
            move || {
                let mut buffer = [0; 4096];
                loop {
                    // Read before trying, so that the last read comes after
                    // the request to stop.
                    let stopping = stop.load(Ordering::SeqCst);
                    let Some(master) = master.upgrade() else {
                        break;
                    };
                    match rustix::io::read(&*master, &mut buffer) {
                        Ok(count) if count > 0 => {
                            output.lock().unwrap().extend_from_slice(&buffer[..count]);
                        }
                        _ if stopping => break,
                        _ => {
                            drop(master);
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                }
            }
        });

        Self {
            child,
            reports,
            master: Some(master),
            output,
            reader: Some(reader),
            stop,
        }
    }

    /// The child's next report.
    fn report(&mut self) -> String {
        self.reports.recv_timeout(TIMEOUT).unwrap_or_else(|error| {
            let output = self.output.lock().unwrap();
            panic!("no report: {error}: {}", output.escape_ascii());
        })
    }

    fn master(&self) -> &OwnedFd {
        self.master.as_ref().unwrap()
    }

    fn type_keys(&self, bytes: &[u8]) {
        assert_eq!(rustix::io::write(self.master(), bytes), Ok(bytes.len()));
    }

    fn resize(&self, columns: u16, rows: u16) {
        set_size(self.master(), columns, rows);
    }

    /// Whether the terminal echoes and edits lines, as it does out of raw mode.
    fn is_cooked(&self) -> bool {
        let modes = rustix::termios::tcgetattr(self.master())
            .unwrap()
            .local_modes;
        modes.contains(LocalModes::ICANON | LocalModes::ECHO)
    }

    fn wait_for_screen(&self, ready: impl Fn(&vt100::Screen) -> bool) {
        for _ in 0..1000 {
            if ready(emulate(&self.output.lock().unwrap()).screen()) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the screen never showed");
    }

    /// Waits for the child to exit and returns what it left behind.
    fn finish(mut self) -> (ExitStatus, Finished) {
        let mut waited = Duration::ZERO;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(waited < TIMEOUT, "the child didn't exit");
            waited += Duration::from_millis(5);
            thread::sleep(Duration::from_millis(5));
        };
        let cooked = self.is_cooked();

        self.stop.store(true, Ordering::SeqCst);
        self.reader.take().unwrap().join().unwrap();
        let terminal = emulate(&self.output.lock().unwrap());

        (status, Finished { cooked, terminal })
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// The terminal after the child exited.
struct Finished {
    cooked: bool,
    terminal: vt100::Parser,
}

impl Finished {
    fn contents(&self) -> String {
        self.terminal.screen().contents()
    }

    fn assert_restored(&self) {
        assert!(self.cooked, "still in raw mode");
        assert!(!self.terminal.screen().alternate_screen());
        assert!(!self.terminal.screen().hide_cursor());
    }
}

fn emulate(output: &[u8]) -> vt100::Parser {
    let cells = |count| NonZeroU16::new(count).unwrap();
    let mut terminal = vt100::Parser::new(cells(ROWS), cells(COLUMNS), 0);
    terminal.process(output);
    terminal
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

fn reports(stdout: ChildStdout) -> mpsc::Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        let mut line = String::new();
        while stdout.read_line(&mut line).is_ok_and(|count| count > 0) {
            if let Some(report) = line.trim_end().strip_prefix(REPORT) {
                let _ = sender.send(report.to_owned());
            }
            line.clear();
        }
        let mut rest = Vec::new();
        let _ = stdout.read_to_end(&mut rest);
    });
    receiver
}
