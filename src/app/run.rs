//! Connecting the state to stdin, the terminal, and the other modules' threads.

use std::future::Future;
use std::io;
use std::io::IsTerminal as _;
use std::time::Duration;

use futures_util::StreamExt as _;
use miette::Diagnostic;
use tokio::signal::unix::Signal;
use tokio::signal::unix::SignalKind;
use tokio::signal::unix::signal;
use tokio::sync::mpsc;

use crate::app::Options;
use crate::app::Outcome;
use crate::app::picker::Picker;
use crate::app::picker::Step;
use crate::candidate::Splitter;
use crate::candidate::delimiter;
use crate::frecency;
use crate::preview;
use crate::preview::Preview;
use crate::reader;
use crate::ui::Action;
use crate::ui::Terminal;
use crate::ui::TerminalError;

/// How long to wait for SIGHUP once the terminal has failed.
const HANGUP_GRACE: Duration = Duration::from_millis(100);

/// Lets the user pick one of the records on stdin.
///
/// By the time this returns, the terminal is restored and any preview is
/// killed. A thread may still be blocked reading stdin, and exiting ends it.
///
/// # Panics
///
/// Panics outside a Tokio runtime with IO and time enabled.
pub async fn run(options: Options) -> Result<Outcome, RunError> {
    // The reader would compete with the key reader for what's typed.
    if io::stdin().is_terminal() {
        return Err(RunError::NoInput);
    }

    // Before the terminal opens, so that no signal can leave it in raw mode.
    let mut signals = Signals::new().map_err(RunError::Signals)?;
    match pick(options, &mut signals).await {
        Err(RunError::Terminal(error)) => unless_hung_up(error, signals.recv()).await,
        result => result,
    }
}

#[derive(Debug, thiserror::Error, Diagnostic)]
pub enum RunError {
    #[error("stdin is a terminal, so there are no records to pick from")]
    #[diagnostic(
        code(fry::app::no_input),
        help("pipe records in, one per line, such as `ls | fry`")
    )]
    NoInput,

    #[error("failed to listen for signals")]
    #[diagnostic(code(fry::app::signals))]
    Signals(#[source] io::Error),

    #[error(transparent)]
    #[diagnostic(transparent)]
    Terminal(#[from] TerminalError),

    #[error(transparent)]
    #[diagnostic(transparent)]
    Read(#[from] reader::ReadError),

    #[error(transparent)]
    #[diagnostic(transparent)]
    Frecency(#[from] frecency::StoreError),

    #[error(transparent)]
    #[diagnostic(transparent)]
    Preview(#[from] preview::StartError),

    /// Its panic message has already been printed.
    #[error("the {0} stopped unexpectedly")]
    #[diagnostic(code(fry::app::stopped))]
    Stopped(&'static str),
}

async fn pick(options: Options, signals: &mut Signals) -> Result<Outcome, RunError> {
    let boosts = options.frecency.map(frecency::load).transpose()?;
    let started = options.preview.as_deref().map(Preview::new).transpose()?;
    let (preview, mut output) = started.unzip();
    // Declared after the preview, so it's restored before waiting for the
    // preview's processes to die.
    let mut terminal = Terminal::open()?;
    // Before asking for the size, so that no resize goes unnoticed.
    let mut actions = terminal.actions(options.accept.clone())?;

    let splitter = Splitter::new(delimiter(options.read0), options.keyed)
        .with_boosts(boosts.unwrap_or_default());
    let mut input = Some(reader::spawn(io::stdin(), splitter));
    let (requests, mut responses) = options.search().spawn();
    let mut picker = Picker::new(options, terminal.size()?);
    let mut changed = true;

    loop {
        // Sending a request fails only if the worker panicked, which the next
        // receive reports.
        tokio::select! {
            // Drawing comes last, so events that arrive together share a frame.
            biased;
            () = signals.recv() => return Ok(Outcome::Aborted),
            action = actions.next() => {
                let action = action.ok_or(RunError::Stopped("key reader"))?;
                let action = action.map_err(TerminalError::Input)?;
                if action == Action::Resize {
                    picker.resize(terminal.size()?);
                }
                match picker.act(action) {
                    Some(Step::Finish(outcome)) => return Ok(outcome),
                    Some(Step::Search(request)) => drop(requests.send(request)),
                    None => {}
                }
                changed = true;
            }
            response = responses.recv() => {
                let response = response.ok_or(RunError::Stopped("search"))?;
                if let Some(outcome) = picker.found(response) {
                    return Ok(outcome);
                }
                changed = true;
            }
            event = receive(&mut input) => {
                match event.ok_or(RunError::Stopped("input reader"))? {
                    reader::Event::Batch(chunk) => drop(requests.send(picker.add(chunk))),
                    reader::Event::End => input = None,
                    reader::Event::Failed(error) => return Err(error.into()),
                }
            }
            output = receive(&mut output) => {
                picker.previewed(output.ok_or(RunError::Stopped("preview"))?);
                changed = true;
            }
            () = std::future::ready(()), if changed => {
                if let Some(preview) = &preview {
                    match picker.preview_target() {
                        Some((id, value)) => preview.show(id, value),
                        None => preview.stop(),
                    }
                }
                picker.draw(|layout, view| terminal.draw(layout, view))?;
                changed = false;
            }
        }
    }
}

/// Receives from a channel, or waits forever if there isn't one.
async fn receive<T>(channel: &mut Option<mpsc::Receiver<T>>) -> Option<T> {
    match channel {
        Some(channel) => channel.recv().await,
        None => std::future::pending().await,
    }
}

/// Closing a terminal can make it fail just before SIGHUP arrives. That is an
/// abort, not an error.
async fn unless_hung_up(
    error: TerminalError,
    signal: impl Future<Output = ()>,
) -> Result<Outcome, RunError> {
    match tokio::time::timeout(HANGUP_GRACE, signal).await {
        Ok(()) => Ok(Outcome::Aborted),
        Err(_) => Err(error.into()),
    }
}

/// The signals that ask fry to exit.
struct Signals {
    hangup: Signal,
    interrupt: Signal,
    terminate: Signal,
}

impl Signals {
    fn new() -> io::Result<Self> {
        Ok(Self {
            hangup: signal(SignalKind::hangup())?,
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    /// Waits for any of them. Cancel safe.
    async fn recv(&mut self) {
        tokio::select! {
            _ = self.hangup.recv() => {}
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_terminal_error_is_an_abort_only_if_a_signal_follows() {
        let hung_up = unless_hung_up(TerminalError::Restored, std::future::ready(()));
        assert_eq!(hung_up.await.unwrap(), Outcome::Aborted);

        let failed = unless_hung_up(TerminalError::Restored, std::future::pending());
        assert!(matches!(
            failed.await,
            Err(RunError::Terminal(TerminalError::Restored))
        ));
    }
}
