//! The thread that decides which preview runs and forwards its output.

use std::collections::VecDeque;
use std::thread::JoinHandle;
use std::time::Duration;

use miette::Diagnostic;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::preview::process::Running;

/// How long a new highlight waits, in case it moves again.
const DEBOUNCE: Duration = Duration::from_millis(30);

/// Chunks that can wait for the app before the command blocks on its output.
const CHANNEL_CHUNKS: usize = 16;

/// Runs the preview command for one highlighted record at a time.
///
/// The work happens on the preview's own thread, so a slow or noisy command
/// never holds up the caller. Dropping the preview blocks until the running
/// command is killed, so don't call `std::process::exit` while one is alive.
#[derive(Debug)]
pub struct Preview {
    requests: mpsc::UnboundedSender<Request>,
    worker: Option<JoinHandle<()>>,
}

impl Preview {
    /// `command` is run by `sh -c`, with each `{}` replaced by the record's
    /// shell-quoted value.
    ///
    /// Output arrives on the returned receiver. It is bounded, and a command
    /// blocks while it is full.
    pub fn new(command: impl Into<String>) -> Result<(Self, mpsc::Receiver<Output>), StartError> {
        let command = command.into();
        let (requests, request_receiver) = mpsc::unbounded_channel();
        let (output, output_receiver) = mpsc::channel(CHANNEL_CHUNKS);

        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().build().map_err(StartError::Runtime)?;
        let worker = std::thread::Builder::new()
            .name("preview".into())
            .spawn(move || runtime.block_on(run(command, request_receiver, output)))
            .map_err(StartError::Thread)?;

        let preview = Self {
            requests,
            worker: Some(worker),
        };
        Ok((preview, output_receiver))
    }

    /// Previews the record with this id and value.
    ///
    /// Repeating the last id does nothing, so this is safe to call whether or
    /// not the highlight moved.
    pub fn show(&self, id: usize, value: &[u8]) {
        self.send(Request::Show {
            id,
            value: value.to_vec(),
        });
    }

    /// Kills the running preview, for when nothing is highlighted or the pane
    /// is hidden. Blocks until it is killed.
    pub fn stop(&self) {
        let (done, stopped) = std::sync::mpsc::channel();
        self.send(Request::Stop { done });
        // An error means the worker is gone, and its preview with it.
        let _ = stopped.recv();
    }

    fn send(&self, request: Request) {
        // Fails only if the worker panicked, which the panic hook reports.
        let _ = self.requests.send(request);
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        // The worker kills its preview on the way out.
        self.send(Request::Quit);
        let _ = self.worker.take().map(JoinHandle::join);
    }
}

/// News from the preview of the record `id`.
///
/// Output from an earlier run may still be queued when the same record is
/// highlighted again, so clear the pane on [`Event::Started`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub id: usize,
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A new run began. What follows replaces anything shown before.
    Started,
    /// Raw bytes of stdout and stderr, in the order they were written. A run
    /// is cut off, and its command killed, after 1 MiB.
    Bytes(Vec<u8>),
}

#[derive(Debug, thiserror::Error, Diagnostic)]
pub enum StartError {
    #[error("failed to create the preview's runtime")]
    Runtime(#[source] std::io::Error),
    #[error("failed to start the preview's thread")]
    Thread(#[source] std::io::Error),
}

#[derive(Debug)]
enum Request {
    Show { id: usize, value: Vec<u8> },
    Stop { done: std::sync::mpsc::Sender<()> },
    Quit,
}

/// A highlight waiting out [`DEBOUNCE`].
struct Pending {
    id: usize,
    value: Vec<u8>,
    due: Instant,
}

async fn run(
    command: String,
    mut requests: mpsc::UnboundedReceiver<Request>,
    output: mpsc::Sender<Output>,
) {
    let mut requested = None;
    let mut pending: Option<Pending> = None;
    // Dropping a `Running` kills it, including when this function returns.
    let mut running: Option<Running> = None;
    let mut outbox = VecDeque::new();

    loop {
        // Read only once the last chunk is on its way, so a full channel
        // stalls the command instead of growing a queue.
        let reading = outbox.is_empty();

        tokio::select! {
            // Requests come first, so that a flood of output can't delay them.
            biased;
            request = requests.recv() => match request {
                Some(Request::Show { id, value }) => {
                    if requested != Some(id) {
                        requested = Some(id);
                        // The clock cannot overflow 30 ms from now.
                        #[allow(clippy::arithmetic_side_effects)]
                        let due = Instant::now() + DEBOUNCE;
                        pending = Some(Pending { id, value, due });
                    }
                }
                Some(Request::Stop { done }) => {
                    requested = None;
                    pending = None;
                    running = None;
                    outbox.clear();
                    let _ = done.send(());
                }
                Some(Request::Quit) | None => return,
            },
            Pending { id, value, .. } = take_due(&mut pending) => {
                // Kill the old preview before starting the new one.
                drop(running.take());
                outbox.clear();
                outbox.push_back(Output { id, event: Event::Started });
                match Running::spawn(id, &command, &value) {
                    Ok(started) => running = Some(started),
                    Err(error) => {
                        let message = format!("fry: failed to run the preview: {error}\n");
                        let event = Event::Bytes(message.into_bytes());
                        outbox.push_back(Output { id, event });
                    }
                }
            }
            permit = output.reserve(), if !outbox.is_empty() => {
                match (permit, outbox.pop_front()) {
                    (Ok(permit), Some(next)) => permit.send(next),
                    // Nobody is listening any more.
                    _ => outbox.clear(),
                }
            }
            (id, bytes) = Running::read(running.as_mut()), if reading => {
                if running.as_ref().is_some_and(Running::is_spent) {
                    running = None;
                }
                if !bytes.is_empty() {
                    outbox.push_back(Output { id, event: Event::Bytes(bytes) });
                }
            }
        }
    }
}

/// Waits until the pending highlight is due and takes it. Never resolves if
/// there is none. Cancel safe.
async fn take_due(pending: &mut Option<Pending>) -> Pending {
    if let Some(next) = pending {
        tokio::time::sleep_until(next.due).await;
    }
    match pending.take() {
        Some(next) => next,
        None => std::future::pending().await,
    }
}
