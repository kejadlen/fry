//! How input streams in as batches.

// A test fails by panicking, helpers included.
#![allow(clippy::panic, clippy::expect_used)]

use std::io;
use std::io::Read;
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;
use std::time::Instant;

use fry::candidate::Splitter;
use fry::reader::Event;
use fry::reader::spawn;
use tokio::sync::mpsc;

/// Long enough that only a hang exceeds it.
const PATIENCE: Duration = Duration::from_secs(30);

/// A producer under the test's control. Each read returns the next thing sent,
/// blocking until there is one, and dropping the sender ends the input.
struct Feed {
    reads: std_mpsc::Receiver<io::Result<Vec<u8>>>,
    /// Dropped along with the feed, which tells the test the reader is done
    /// with it.
    _dropped: std_mpsc::Sender<()>,
}

impl Read for Feed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Ok(next) = self.reads.recv() else {
            return Ok(0);
        };
        let bytes = next?;
        io::Read::read(&mut bytes.as_slice(), buffer)
    }
}

type Writer = std_mpsc::Sender<io::Result<Vec<u8>>>;

fn feed() -> (Writer, Feed, std_mpsc::Receiver<()>) {
    let (writer, reads) = std_mpsc::channel();
    let (dropped, on_drop) = std_mpsc::channel();
    let feed = Feed {
        reads,
        _dropped: dropped,
    };

    (writer, feed, on_drop)
}

fn write(writer: &Writer, bytes: &[u8]) {
    assert!(writer.send(Ok(bytes.to_vec())).is_ok());
}

fn lines() -> Splitter {
    Splitter::new(b'\n', false)
}

/// The next event, or `None` once the channel has closed.
async fn next(events: &mut mpsc::Receiver<Event>) -> Option<Event> {
    let event = tokio::time::timeout(PATIENCE, events.recv()).await;
    assert!(event.is_ok(), "no event within {PATIENCE:?}");
    event.ok().flatten()
}

/// The values of the batches up to the first event that isn't one, the number
/// of batches, and that event.
async fn drain(events: &mut mpsc::Receiver<Event>) -> (Vec<Vec<u8>>, usize, Option<Event>) {
    let mut values = Vec::new();
    let mut batches = 0_usize;
    loop {
        match next(events).await {
            Some(Event::Batch(chunk)) => {
                assert!(!chunk.is_empty());
                values.extend(chunk.iter().map(|c| c.value().to_vec()));
                batches = batches.saturating_add(1);
            }
            other => return (values, batches, other),
        }
    }
}

#[tokio::test]
async fn records_arrive_in_order_and_then_the_end() {
    let input = io::Cursor::new(b"1\tone\n2\ttwo\n3\tthree".to_vec());
    let mut events = spawn(input, Splitter::new(b'\n', true));

    let mut pairs = Vec::new();
    let last = loop {
        match next(&mut events).await {
            Some(Event::Batch(chunk)) => pairs.extend(
                chunk
                    .iter()
                    .map(|c| (c.value().to_vec(), c.label().to_vec())),
            ),
            other => break other,
        }
    };

    let expected = [("1", "one"), ("2", "two"), ("3", "three")];
    assert_eq!(
        pairs,
        expected.map(|(v, l)| (v.as_bytes().to_vec(), l.as_bytes().to_vec()))
    );
    assert!(matches!(last, Some(Event::End)), "{last:?}");
    assert!(next(&mut events).await.is_none());
}

#[tokio::test]
async fn empty_input_is_only_an_end() {
    let mut events = spawn(io::empty(), lines());

    assert!(matches!(next(&mut events).await, Some(Event::End)));
    assert!(next(&mut events).await.is_none());
}

#[tokio::test]
async fn a_slow_producers_record_does_not_wait_for_more_input() {
    let (writer, source, _on_drop) = feed();
    let mut events = spawn(source, lines());

    for record in [b"first".as_slice(), b"second"] {
        write(&writer, record);
        write(&writer, b"\npart");

        // The producer is still open and has said nothing more.
        let Some(Event::Batch(chunk)) = next(&mut events).await else {
            panic!("expected a batch");
        };
        assert_eq!(chunk.len(), 1);
        assert!(chunk.iter().all(|c| c.value().ends_with(record)));
    }
}

#[tokio::test]
async fn a_fast_producers_records_share_batches() {
    let (writer, source, _on_drop) = feed();
    let expected: Vec<Vec<u8>> = (0..20_000).map(|i| i.to_string().into_bytes()).collect();
    // One record to a read, the worst case for batching.
    for record in &expected {
        write(&writer, &[record.as_slice(), b"\n"].concat());
    }
    drop(writer);

    let mut events = spawn(source, lines());
    let (values, batches, last) = drain(&mut events).await;

    assert_eq!(values, expected);
    assert!(batches < 1_000, "{batches} batches");
    assert!(matches!(last, Some(Event::End)), "{last:?}");
}

#[tokio::test]
async fn a_read_error_follows_the_records_before_it() {
    let (writer, source, _on_drop) = feed();
    write(&writer, b"a\nb\ncut off");
    assert!(writer.send(Err(io::Error::other("disk on fire"))).is_ok());

    let mut events = spawn(source, lines());
    let (values, _, last) = drain(&mut events).await;

    assert_eq!(values, [b"a", b"b"]);
    let Some(Event::Failed(error)) = last else {
        panic!("expected a failure, got {last:?}");
    };
    assert_eq!(error.to_string(), "failed to read input");
    let source = std::error::Error::source(&error).map(ToString::to_string);
    assert_eq!(source.as_deref(), Some("disk on fire"));
    assert!(next(&mut events).await.is_none());
}

#[tokio::test]
async fn an_interrupted_read_is_retried() {
    let (writer, source, _on_drop) = feed();
    write(&writer, b"a");
    assert!(writer.send(Err(io::ErrorKind::Interrupted.into())).is_ok());
    write(&writer, b"b\n");
    drop(writer);

    let mut events = spawn(source, lines());
    let (values, _, last) = drain(&mut events).await;

    assert_eq!(values, [b"ab"]);
    assert!(matches!(last, Some(Event::End)), "{last:?}");
}

#[tokio::test]
async fn a_panicking_source_closes_the_channel_without_an_end() {
    struct Panics(bool);

    impl Read for Panics {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            assert!(!std::mem::replace(&mut self.0, true), "source panicked");
            io::Read::read(&mut b"a\n".as_slice(), buffer)
        }
    }

    let mut events = spawn(Panics(false), lines());
    let (values, _, last) = drain(&mut events).await;

    assert_eq!(values, [b"a"]);
    assert!(last.is_none(), "{last:?}");
}

#[tokio::test]
async fn dropping_the_receiver_stops_an_endless_producer() {
    /// Never pauses and never ends.
    struct Endless {
        /// Held so that its drop reports the reader dropping this source.
        _feed: Feed,
    }

    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            io::Read::read(&mut b"y\n".as_slice(), buffer)
        }
    }

    let (_writer, source, on_drop) = feed();
    let mut events = spawn(Endless { _feed: source }, lines());
    // Batches keep coming although the producer never pauses.
    for _ in 0..3 {
        assert!(matches!(next(&mut events).await, Some(Event::Batch(_))));
    }
    drop(events);

    let dropped = tokio::task::spawn_blocking(move || on_drop.recv_timeout(PATIENCE)).await;
    assert!(matches!(
        dropped,
        Ok(Err(std_mpsc::RecvTimeoutError::Disconnected))
    ));
}

#[test]
fn shutting_the_runtime_down_does_not_wait_for_a_blocked_read() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let (writer, source, on_drop) = feed();

    runtime.block_on(async {
        let mut events = spawn(source, lines());
        write(&writer, b"a\n");
        assert!(matches!(next(&mut events).await, Some(Event::Batch(_))));
    });
    // Returns although the source is blocked in a read.
    drop(runtime);

    // Its next read finds nobody listening.
    write(&writer, b"b\n");
    assert_eq!(
        on_drop.recv_timeout(PATIENCE),
        Err(std_mpsc::RecvTimeoutError::Disconnected)
    );
}

/// Runs this test binary again as a child that reads its real stdin, and checks
/// that the child exits while the pipe to it is still open.
#[test]
fn the_process_exits_while_stdin_is_still_open() {
    const CHILD: &str = "FRY_TEST_READER_CHILD";

    if std::env::var_os(CHILD).is_some() {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        runtime.block_on(async {
            let mut events = spawn(io::stdin(), lines());
            assert!(matches!(next(&mut events).await, Some(Event::Batch(_))));
        });
        return;
    }

    let mut child = std::env::current_exe()
        .and_then(|exe| {
            Command::new(exe)
                .args(["--exact", "the_process_exits_while_stdin_is_still_open"])
                .env(CHILD, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
        })
        .expect("the child starts");
    let mut stdin = child.stdin.take().expect("a piped stdin");
    io::Write::write_all(&mut stdin, b"a\n").expect("the child is reading");

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(None) if started.elapsed() < PATIENCE => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => break other,
        }
    };
    if !matches!(status, Ok(Some(_))) {
        let _ = child.kill();
    }

    assert!(
        matches!(status, Ok(Some(status)) if status.success()),
        "{status:?}"
    );
    drop(stdin);

    // A filter that matched nothing would pass without reading anything.
    let output = child.wait_with_output().expect("the child's output");
    assert!(
        output.stdout.windows(8).any(|w| w == b"1 passed"),
        "{output:?}"
    );
}
