//! Streaming stdin into batches of candidates.
//!
//! [`spawn`] reads on a thread of its own and hands back a channel of
//! [`Event`]s. Records read within a few milliseconds of each other share a
//! batch, so a slow producer's records arrive promptly and a fast producer's
//! arrive many at a time.
//!
//! # Shutting down
//!
//! Drop the receiver, or just return from `main`. There is nothing to join or
//! await.
//!
//! A blocking read can't be interrupted, so the reading thread is detached. If
//! the producer is quiet, the thread stays in its read until more input arrives
//! or the process exits, which ends it. It is a plain thread rather than a
//! Tokio blocking task (which `tokio::io::stdin` uses) because dropping the
//! runtime waits for those, and fry would hang until the producer wrote or
//! closed its end.

use std::io;
use std::io::Read;
use std::time::Duration;

use miette::Diagnostic;
use tokio::sync::mpsc;

use crate::candidate::Candidate;
use crate::candidate::Chunk;
use crate::candidate::Splitter;

/// How long a batch waits for more records after its first ones.
const BATCH_WINDOW: Duration = Duration::from_millis(10);
/// The most input taken by one read, 64 KiB. This affects only speed.
const BUFFER_SIZE: usize = 65_536;
/// How far reading may run ahead of batching, and batching ahead of the caller,
/// before it waits.
const CHANNEL_CAPACITY: usize = 16;

/// What the reader reports. [`Event::End`] or [`Event::Failed`] comes last, and
/// then the channel closes. A channel that closes without either means the
/// reader panicked.
#[derive(Debug)]
pub enum Event {
    /// The next records, in input order. Never empty.
    Batch(Chunk),
    /// The input ended.
    End,
    /// Reading failed. The records read before this have all been sent, except
    /// one still missing its delimiter.
    Failed(ReadError),
}

#[derive(Debug, thiserror::Error, Diagnostic)]
#[error("failed to read input")]
#[diagnostic(code(fry::reader::read))]
pub struct ReadError {
    #[from]
    source: io::Error,
}

/// What the reading thread passes to the batching task.
enum Step {
    Records(Vec<Candidate>),
    Done(io::Result<()>),
}

/// Starts reading `source`, such as [`std::io::stdin()`], to its end.
///
/// The module docs describe how to shut the reader down.
///
/// # Panics
///
/// Panics outside a Tokio runtime, or if a thread can't be started.
pub fn spawn(source: impl Read + Send + 'static, splitter: Splitter) -> mpsc::Receiver<Event> {
    let (step_tx, step_rx) = mpsc::channel(CHANNEL_CAPACITY);
    let (event_tx, event_rx) = mpsc::channel(CHANNEL_CAPACITY);

    std::thread::spawn(move || read(source, splitter, &step_tx));
    tokio::spawn(async move {
        // Giving up on the batching drops `step_rx`, which stops the thread
        // at its next send.
        tokio::select! {
            () = event_tx.closed() => {}
            () = batch(step_rx, &event_tx) => {}
        }
    });

    event_rx
}

/// Reads and splits `source` until it ends, fails, or nobody is listening.
fn read(mut source: impl Read, mut splitter: Splitter, steps: &mpsc::Sender<Step>) {
    let mut buffer = vec![0; BUFFER_SIZE];
    let result = loop {
        match source.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(len) => {
                let records = splitter.push(buffer.get(..len).unwrap_or_default());
                if !records.is_empty() && steps.blocking_send(Step::Records(records)).is_err() {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => break Err(error),
        }
    };

    // A send fails only if nobody is listening, so there's nothing left to do.
    if result.is_ok()
        && let Some(last) = splitter.finish()
    {
        let _ = steps.blocking_send(Step::Records(vec![last]));
    }
    let _ = steps.blocking_send(Step::Done(result));
}

/// Turns the reading thread's steps into events.
async fn batch(mut steps: mpsc::Receiver<Step>, events: &mpsc::Sender<Event>) {
    while let Some(step) = steps.recv().await {
        let done = match step {
            Step::Records(mut records) => {
                let done = gather(&mut steps, &mut records).await;
                let _ = events.send(Event::Batch(records.into())).await;
                done
            }
            Step::Done(result) => Some(result),
        };

        if let Some(result) = done {
            let last = match result {
                Ok(()) => Event::End,
                Err(error) => Event::Failed(error.into()),
            };
            let _ = events.send(last).await;
            return;
        }
    }
}

/// Adds the records that arrive within [`BATCH_WINDOW`] to `records`. Returns
/// how reading finished, if it did in that time.
async fn gather(
    steps: &mut mpsc::Receiver<Step>,
    records: &mut Vec<Candidate>,
) -> Option<io::Result<()>> {
    // Measured from the first records and never extended, so a producer that
    // doesn't pause can't hold a batch back.
    let window = tokio::time::sleep(BATCH_WINDOW);
    tokio::pin!(window);

    loop {
        tokio::select! {
            biased;
            () = &mut window => return None,
            step = steps.recv() => match step {
                Some(Step::Records(more)) => records.extend(more),
                Some(Step::Done(result)) => return Some(result),
                None => return None,
            },
        }
    }
}
