//! What the preview runs, reports, and leaves behind.

#![allow(clippy::unwrap_used, clippy::panic, clippy::arithmetic_side_effects)]

use std::time::Duration;
use std::time::Instant;

use fry::preview::Event;
use fry::preview::Output;
use fry::preview::Preview;
use hegel::TestCase;
use hegel::generators as gs;
use rustix::process::Pid;
use rustix::process::Signal;
use tempfile::TempDir;
use tokio::sync::mpsc::Receiver;

const PATIENCE: Duration = Duration::from_secs(10);

fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn next(output: &mut Receiver<Output>) -> Output {
    eventually("output", || output.try_recv().ok())
}

/// The bytes of the run of `id` that starts next, up to when `enough` holds.
fn read_run(output: &mut Receiver<Output>, id: usize, enough: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    let started = Output {
        id,
        event: Event::Started,
    };
    assert_eq!(next(output), started);

    let mut bytes = Vec::new();
    while !enough(&bytes) {
        let Output { id: from, event } = next(output);
        let Event::Bytes(chunk) = event else {
            panic!("a second run of {from} started");
        };
        assert_eq!(from, id);
        bytes.extend(chunk);
    }
    bytes
}

/// A directory where commands record the processes they start. Whatever is
/// still running when a test ends, passed or failed, is killed.
struct Processes(TempDir);

impl Processes {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// Shell that sets `$d` to the directory, for the start of a command.
    fn prelude(&self) -> String {
        format!("d='{}'; ", self.0.path().display())
    }

    fn recorded(&self) -> Vec<Pid> {
        let text = fs_err::read_to_string(self.0.path().join("pids")).unwrap_or_default();
        text.split_inclusive('\n')
            .filter_map(|line| line.strip_suffix('\n'))
            .map(|line| Pid::from_raw(line.parse().unwrap()).unwrap())
            .collect()
    }

    fn wait_for(&self, count: usize) -> Vec<Pid> {
        eventually("processes to start", || {
            Some(self.recorded()).filter(|pids| pids.len() == count)
        })
    }
}

impl Drop for Processes {
    fn drop(&mut self) {
        for pid in self.recorded() {
            if is_alive(pid) {
                let _ = rustix::process::kill_process(pid, Signal::KILL);
            }
        }
    }
}

/// A zombie has exited and only awaits its parent, so it doesn't count.
fn is_alive(pid: Pid) -> bool {
    if cfg!(target_os = "linux") {
        fs_err::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()))
            .is_ok_and(|stat| !stat.rsplit(')').next().unwrap().starts_with(" Z"))
    } else {
        rustix::process::test_kill_process(pid).is_ok()
    }
}

fn wait_until_dead(pids: &[Pid]) {
    eventually("processes to die", || {
        (!pids.iter().any(|&pid| is_alive(pid))).then_some(())
    });
}

/// Record 1 starts a shell, a child, and a grandchild that all linger. Other
/// records just print their value.
fn lingering_tree(processes: &Processes) -> String {
    processes.prelude()
        + "if [ {} = tree ]; then \
             echo $$ >> $d/pids; \
             sh -c 'sleep 60 & echo $! >> '$d'/pids; echo $$ >> '$d'/pids; wait' & \
             wait; \
           else echo {}; fi"
}

#[test]
fn reports_the_start_and_then_the_output_with_the_record_id() {
    let (preview, mut output) = Preview::new("printf '<%s>' {} {}").unwrap();

    preview.show(7, b"two words");

    let bytes = read_run(&mut output, 7, |bytes| bytes.len() >= 22);
    assert_eq!(bytes, b"<two words><two words>");
}

fn assert_passed_as_one_word(value: &[u8]) {
    // The count shows that the value stayed one word, and the final `.` marks
    // the end.
    let (preview, mut output) = Preview::new(r#"set -- {}; printf '%s:%s.' "$#" "$1""#).unwrap();
    let expected = [b"1:", value, b"."].concat();

    preview.show(0, value);

    let bytes = read_run(&mut output, 0, |bytes| bytes.len() >= expected.len());
    assert_eq!(bytes, expected);
}

#[test]
fn awkward_values_reach_the_command_unchanged() {
    let values: [&[u8]; 9] = [
        b"",
        b"it's \"quoted\"",
        b"'; echo injected; '",
        b"$(echo injected) `echo injected` $HOME \\",
        b"two\nlines\n",
        b"-n",
        b"--help",
        b"{} *",
        b"caf\xe9 \xff\xfe",
    ];

    for value in values {
        assert_passed_as_one_word(value);
    }
}

#[hegel::test]
fn any_value_without_a_nul_reaches_the_command_unchanged(tc: TestCase) {
    let value = tc.draw(gs::vecs(gs::integers::<u8>().min_value(1)).max_size(64));

    assert_passed_as_one_word(&value);
}

#[test]
fn stderr_shows_in_order_with_stdout() {
    let (preview, mut output) = Preview::new("echo a; echo b >&2; echo c").unwrap();

    preview.show(0, b"");

    let bytes = read_run(&mut output, 0, |bytes| bytes.len() >= 6);
    assert_eq!(bytes, b"a\nb\nc\n");
}

#[test]
fn the_command_reads_nothing_from_stdin() {
    let (preview, mut output) = Preview::new("cat; echo done").unwrap();

    preview.show(0, b"");

    let bytes = read_run(&mut output, 0, |bytes| bytes.len() >= 5);
    assert_eq!(bytes, b"done\n");
}

#[test]
fn a_value_that_cannot_be_an_argument_is_reported_in_the_pane() {
    let (preview, mut output) = Preview::new("echo {}").unwrap();

    preview.show(3, b"a\0b");

    let bytes = read_run(&mut output, 3, |bytes| bytes.ends_with(b"\n"));
    assert!(bytes.starts_with(b"fry: failed to run the preview: "));

    preview.show(4, b"next");
    assert_eq!(read_run(&mut output, 4, |b| b.len() >= 5), b"next\n");
}

#[test]
fn a_highlight_that_moves_on_at_once_never_runs() {
    let processes = Processes::new();
    let command = processes.prelude() + "touch $d/{}; echo {}";
    let (preview, mut output) = Preview::new(command).unwrap();

    preview.show(1, b"first");
    preview.show(2, b"second");

    assert_eq!(read_run(&mut output, 2, |b| b.len() >= 7), b"second\n");
    assert!(!processes.0.path().join("first").exists());
}

#[test]
fn showing_the_same_record_again_does_not_restart_it() {
    let (preview, mut output) = Preview::new("echo {}").unwrap();

    preview.show(1, b"one");
    assert_eq!(read_run(&mut output, 1, |b| b.len() >= 4), b"one\n");
    preview.show(1, b"one");
    preview.show(2, b"two");

    // A rerun of 1 would have been reported before 2 started.
    assert_eq!(read_run(&mut output, 2, |b| b.len() >= 4), b"two\n");
}

#[test]
fn moving_the_highlight_kills_the_preview_and_what_it_started() {
    let processes = Processes::new();
    let (preview, mut output) = Preview::new(lingering_tree(&processes)).unwrap();
    preview.show(1, b"tree");
    let pids = processes.wait_for(3);

    preview.show(2, b"other");

    wait_until_dead(&pids);
    assert_eq!(read_run(&mut output, 1, |_| true), b"");
    assert_eq!(read_run(&mut output, 2, |b| b.len() >= 6), b"other\n");
}

#[test]
fn stopping_kills_the_preview_and_allows_showing_it_again() {
    let processes = Processes::new();
    let (preview, mut output) = Preview::new(lingering_tree(&processes)).unwrap();
    preview.show(1, b"tree");
    let pids = processes.wait_for(3);

    preview.stop();

    wait_until_dead(&pids);
    preview.show(1, b"tree");
    processes.wait_for(6);
    assert_eq!(read_run(&mut output, 1, |_| true), b"");
    assert_eq!(read_run(&mut output, 1, |_| true), b"");
    drop(preview);
    wait_until_dead(&processes.recorded());
}

#[test]
fn dropping_kills_the_preview_before_returning() {
    let processes = Processes::new();
    let (preview, _output) = Preview::new(lingering_tree(&processes)).unwrap();
    preview.show(1, b"tree");
    let pids = processes.wait_for(3);

    drop(preview);
    // Dropping waits for the shell, which recorded itself first. The rest die
    // from the same signals, but nothing waits for them.
    assert!(!is_alive(*pids.first().unwrap()), "drop didn't wait");

    wait_until_dead(&pids);
}

#[test]
fn background_processes_outliving_the_shell_are_killed() {
    let processes = Processes::new();
    let command = processes.prelude() + "sleep 60 >/dev/null 2>&1 & echo $! >> $d/pids";
    let (preview, _output) = Preview::new(command).unwrap();
    preview.show(1, b"");
    let pids = processes.wait_for(1);

    drop(preview);

    wait_until_dead(&pids);
}

/// `timeout` moves to a process group of its own. The trailing `:` keeps the
/// shell from becoming `timeout`, which would leave it in the preview's group.
#[cfg(target_os = "linux")]
#[test]
fn processes_in_their_own_group_are_killed() {
    let processes = Processes::new();
    let command = processes.prelude()
        + "timeout 60 sh -c 'echo $$ >> '$d'/pids; sleep 60 & echo $! >> '$d'/pids; wait'; :";
    let (preview, _output) = Preview::new(command).unwrap();
    preview.show(1, b"");
    let pids = processes.wait_for(2);

    drop(preview);

    wait_until_dead(&pids);
}

#[test]
fn endless_output_is_cut_off_at_1_mib_and_the_command_killed() {
    let processes = Processes::new();
    let command = processes.prelude() + "echo $$ >> $d/pids; exec yes";
    let (preview, mut output) = Preview::new(command).unwrap();
    preview.show(1, b"");

    let bytes = read_run(&mut output, 1, |bytes| bytes.len() >= 1 << 20);

    assert_eq!(bytes.len(), 1 << 20);
    wait_until_dead(&processes.recorded());
    preview.stop();
    assert!(output.try_recv().is_err());
}

#[test]
fn unread_output_blocks_the_command_and_nothing_else() {
    let processes = Processes::new();
    let command = processes.prelude() + "echo $$ >> $d/pids; exec yes {}";
    let (preview, mut output) = Preview::new(command).unwrap();
    preview.show(1, b"one");
    let first = processes.wait_for(1);
    eventually("a full channel", || {
        (output.len() == output.max_capacity()).then_some(())
    });

    preview.show(2, b"two");

    wait_until_dead(&first);
    let second = processes.wait_for(2);
    drop(preview);
    wait_until_dead(&second);
    // Only what was already queued is left.
    let mut queued = 0;
    while output.try_recv().is_ok() {
        queued += 1;
    }
    assert_eq!(queued, output.max_capacity());
}

#[test]
fn an_abandoned_receiver_does_not_stop_the_preview_from_being_killed() {
    let processes = Processes::new();
    let command = processes.prelude() + "echo $$ >> $d/pids; exec sleep 60";
    let (preview, output) = Preview::new(command).unwrap();
    drop(output);
    preview.show(1, b"");
    let pids = processes.wait_for(1);

    drop(preview);

    wait_until_dead(&pids);
}
