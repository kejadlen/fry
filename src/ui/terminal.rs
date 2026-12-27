//! Taking over `/dev/tty`, and giving it back.

use std::future;
use std::io;
use std::io::Write as _;
use std::panic;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::Once;
use std::sync::PoisonError;
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::EventStream;
use crossterm::queue;
use crossterm::style::ResetColor;
use crossterm::terminal::DisableLineWrap;
use crossterm::terminal::EnableLineWrap;
use crossterm::terminal::EndSynchronizedUpdate;
use crossterm::terminal::EnterAlternateScreen;
use crossterm::terminal::LeaveAlternateScreen;
use fs_err::File;
use fs_err::OpenOptions;
use futures_util::Stream;
use futures_util::StreamExt as _;
use miette::Diagnostic;

use crate::ui::AcceptKey;
use crate::ui::Action;
use crate::ui::Layout;
use crate::ui::Size;
use crate::ui::View;
use crate::ui::action;
use crate::ui::render::render;

/// `/dev/tty` while fry has taken it over. It's global because the panic hook
/// has to reach it.
static TTY: Mutex<Option<File>> = Mutex::new(None);

/// The terminal, in raw mode and showing the alternate screen.
///
/// Dropping it restores the terminal, and so does a panic on any thread,
/// before the panic message prints. Code that exits without dropping it, such
/// as through [`std::process::exit`], must call [`restore`] first.
///
/// Only one can be open at a time.
#[derive(Debug)]
pub struct Terminal {
    _private: (),
}

impl Terminal {
    /// Takes over the terminal. Nothing is drawn until [`Terminal::draw`].
    pub fn open() -> Result<Self, TerminalError> {
        restore_on_panic();
        let mut tty = lock();
        if tty.is_some() {
            return Err(TerminalError::AlreadyOpen);
        }

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(TerminalError::Open)?;
        crossterm::terminal::enable_raw_mode().map_err(TerminalError::Setup)?;
        // Without line wrap, a character the terminal draws wider than
        // expected can't scroll the screen.
        let entered = send(&mut file, |bytes| {
            queue!(bytes, EnterAlternateScreen, DisableLineWrap)
        });
        // Stored even if that failed, so that dropping undoes what took.
        *tty = Some(file);
        drop(tty);

        let terminal = Self { _private: () };
        entered.map_err(TerminalError::Setup)?;
        Ok(terminal)
    }

    pub fn size(&self) -> Result<Size, TerminalError> {
        let (columns, rows) = crossterm::terminal::size().map_err(TerminalError::Size)?;
        Ok(Size { columns, rows })
    }

    /// Replaces the screen with `view`, in one write.
    pub fn draw(&mut self, layout: &Layout, view: &View) -> Result<(), TerminalError> {
        let frame = render(layout, view).map_err(TerminalError::Draw)?;
        // A panic elsewhere may have restored the terminal, and drawing now
        // would scribble over the panic message.
        let mut tty = lock();
        let file = tty.as_mut().ok_or(TerminalError::Restored)?;
        file.write_all(&frame).map_err(TerminalError::Draw)
    }

    /// The actions for the keys typed from now on, and for resizes. `accept`
    /// is the `--accept` list.
    pub fn actions(
        &self,
        accept: Vec<AcceptKey>,
    ) -> Result<impl Stream<Item = io::Result<Action>> + Unpin + use<>, TerminalError> {
        // `EventStream::new` panics if crossterm can't set up its reader, and
        // polling reports that as an error instead.
        crossterm::event::poll(Duration::ZERO).map_err(TerminalError::Input)?;

        Ok(EventStream::new().filter_map(move |event| {
            let next = event.map(|event| action(&event, &accept)).transpose();
            future::ready(next)
        }))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        restore();
    }
}

/// Puts the terminal back as [`Terminal::open`] found it, if it's open.
///
/// Errors are ignored: this runs on the way out, when there's nothing left to
/// do about them, and the terminal may be gone, as after SIGHUP.
pub fn restore() {
    let Some(mut file) = lock().take() else {
        return;
    };

    let _ = send(&mut file, |bytes| {
        queue!(
            bytes,
            EndSynchronizedUpdate,
            ResetColor,
            EnableLineWrap,
            Show,
            LeaveAlternateScreen
        )
    });
    let _ = crossterm::terminal::disable_raw_mode();
}

/// Why the terminal couldn't be used.
#[derive(Debug, thiserror::Error, Diagnostic)]
pub enum TerminalError {
    #[error("can't open the terminal")]
    #[diagnostic(
        code(fry::ui::open),
        help("fry draws on /dev/tty, so run it from a terminal")
    )]
    Open(#[source] io::Error),

    #[error("failed to set up the terminal")]
    #[diagnostic(code(fry::ui::setup))]
    Setup(#[source] io::Error),

    #[error("failed to read the terminal's size")]
    #[diagnostic(code(fry::ui::size))]
    Size(#[source] io::Error),

    #[error("failed to read keys from the terminal")]
    #[diagnostic(code(fry::ui::input))]
    Input(#[source] io::Error),

    #[error("failed to draw on the terminal")]
    #[diagnostic(code(fry::ui::draw))]
    Draw(#[source] io::Error),

    #[error("the terminal is already open")]
    #[diagnostic(code(fry::ui::already_open))]
    AlreadyOpen,

    #[error("the terminal was restored while fry was still using it")]
    #[diagnostic(code(fry::ui::restored))]
    Restored,
}

fn lock() -> MutexGuard<'static, Option<File>> {
    TTY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes the queued commands all at once.
fn send(file: &mut File, queue: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    let mut bytes = Vec::new();
    queue(&mut bytes)?;
    file.write_all(&bytes)
}

/// Restores the terminal before the panic hook prints, so that the message
/// isn't lost with the alternate screen.
fn restore_on_panic() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
    });
}
