//! What each key asks of fry. `docs/reference.md` lists the keys.

use crossterm::event::Event;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;

use crate::ui::AcceptKey;

/// What a key press or terminal event asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Add a character to the end of the query.
    Insert(char),
    /// Delete the query's last character.
    DeleteChar,
    /// Delete the query's last word.
    DeleteWord,
    ClearQuery,
    Up,
    Down,
    PageUp,
    PageDown,
    CyclePreview,
    /// Select the highlighted record, or deselect it, and move down. Does
    /// nothing without `--multi`.
    ToggleDown,
    /// The same, but move up.
    ToggleUp,
    /// Accept the selected records, or the highlighted one if none
    /// are. The key is the one that was pressed.
    Accept(AcceptKey),
    Abort,
    /// The terminal changed size, so the screen needs drawing again.
    Resize,
}

/// The action for a terminal event, if it has one.
///
/// `accept` is the `--accept` list. `enter` accepts whether or not it's there.
pub fn action(event: &Event, accept: &[AcceptKey]) -> Option<Action> {
    match event {
        Event::Resize(..) => Some(Action::Resize),
        Event::Key(key) if key.kind != KeyEventKind::Release => key_action(*key, accept),
        _ => None,
    }
}

fn key_action(key: KeyEvent, accept: &[AcceptKey]) -> Option<Action> {
    // Listed keys come first, so that ctrl-h can be taken from Backspace.
    let accepted =
        accept_key(key).filter(|name| *name == AcceptKey::Enter || accept.contains(name));
    if let Some(name) = accepted {
        return Some(Action::Accept(name));
    }

    let action =
        match (key.modifiers, key.code) {
            (KeyModifiers::NONE, KeyCode::Down)
            | (KeyModifiers::CONTROL, KeyCode::Char('n' | 'j')) => Action::Down,
            (KeyModifiers::NONE, KeyCode::Up)
            | (KeyModifiers::CONTROL, KeyCode::Char('p' | 'k')) => Action::Up,
            (KeyModifiers::NONE, KeyCode::PageDown) => Action::PageDown,
            (KeyModifiers::NONE, KeyCode::PageUp) => Action::PageUp,
            // Some terminals send ctrl-h's byte for Backspace.
            (KeyModifiers::NONE, KeyCode::Backspace)
            | (KeyModifiers::CONTROL, KeyCode::Char('h')) => Action::DeleteChar,
            (KeyModifiers::CONTROL, KeyCode::Char('w')) => Action::DeleteWord,
            (KeyModifiers::CONTROL, KeyCode::Char('u')) => Action::ClearQuery,
            // Ctrl-/ sends byte 0x1f, which crossterm calls ctrl-7. Terminals
            // with extended key reporting name the key itself.
            (KeyModifiers::CONTROL, KeyCode::Char('7' | '/' | '_')) => Action::CyclePreview,
            (KeyModifiers::NONE, KeyCode::Tab) => Action::ToggleDown,
            (KeyModifiers::SHIFT, KeyCode::BackTab) => Action::ToggleUp,
            (KeyModifiers::NONE, KeyCode::Esc)
            | (KeyModifiers::CONTROL, KeyCode::Char('c' | 'g')) => Action::Abort,
            // Uppercase letters come with Shift.
            (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(c)) if !c.is_control() => {
                Action::Insert(c)
            }
            _ => return None,
        };
    Some(action)
}

/// The `--accept` name of a key, if it has one.
fn accept_key(key: KeyEvent) -> Option<AcceptKey> {
    let name = match (key.modifiers, key.code) {
        (KeyModifiers::NONE, KeyCode::Enter) => AcceptKey::Enter,
        (KeyModifiers::ALT, KeyCode::Enter) => AcceptKey::AltEnter,
        (KeyModifiers::NONE, KeyCode::Tab) => AcceptKey::Tab,
        (KeyModifiers::SHIFT, KeyCode::BackTab) => AcceptKey::ShiftTab,
        (KeyModifiers::NONE, KeyCode::Left) => AcceptKey::Left,
        (KeyModifiers::NONE, KeyCode::Right) => AcceptKey::Right,
        (KeyModifiers::NONE, KeyCode::Home) => AcceptKey::Home,
        (KeyModifiers::NONE, KeyCode::End) => AcceptKey::End,
        (KeyModifiers::NONE, KeyCode::Insert) => AcceptKey::Insert,
        (KeyModifiers::NONE, KeyCode::Delete) => AcceptKey::Delete,
        (KeyModifiers::NONE, KeyCode::F(n)) => AcceptKey::F(n),
        (KeyModifiers::CONTROL, KeyCode::Char(c)) => AcceptKey::Ctrl(c),
        (KeyModifiers::ALT, KeyCode::Char(c)) => AcceptKey::Alt(c),
        _ => return None,
    };
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn every_accept_key_accepts_only_when_listed() {
        for name in AcceptKey::all() {
            let (code, modifiers) = match name {
                AcceptKey::Enter => (KeyCode::Enter, KeyModifiers::NONE),
                AcceptKey::AltEnter => (KeyCode::Enter, KeyModifiers::ALT),
                AcceptKey::Tab => (KeyCode::Tab, KeyModifiers::NONE),
                AcceptKey::ShiftTab => (KeyCode::BackTab, KeyModifiers::SHIFT),
                AcceptKey::Left => (KeyCode::Left, KeyModifiers::NONE),
                AcceptKey::Right => (KeyCode::Right, KeyModifiers::NONE),
                AcceptKey::Home => (KeyCode::Home, KeyModifiers::NONE),
                AcceptKey::End => (KeyCode::End, KeyModifiers::NONE),
                AcceptKey::Insert => (KeyCode::Insert, KeyModifiers::NONE),
                AcceptKey::Delete => (KeyCode::Delete, KeyModifiers::NONE),
                AcceptKey::Ctrl(c) => (KeyCode::Char(c), KeyModifiers::CONTROL),
                AcceptKey::Alt(c) => (KeyCode::Char(c), KeyModifiers::ALT),
                AcceptKey::F(n) => (KeyCode::F(n), KeyModifiers::NONE),
            };
            let event = press(code, modifiers);
            let accepted = Some(Action::Accept(name));

            assert_eq!(action(&event, &[name]), accepted, "{name}");
            assert_eq!(
                action(&event, &[]) == accepted,
                name == AcceptKey::Enter,
                "{name}"
            );
        }
    }

    #[test]
    fn built_in_keys() {
        const NONE: KeyModifiers = KeyModifiers::NONE;
        const CTRL: KeyModifiers = KeyModifiers::CONTROL;
        let cases = [
            (KeyCode::Down, NONE, Action::Down),
            (KeyCode::Char('n'), CTRL, Action::Down),
            (KeyCode::Char('j'), CTRL, Action::Down),
            (KeyCode::Up, NONE, Action::Up),
            (KeyCode::Char('p'), CTRL, Action::Up),
            (KeyCode::Char('k'), CTRL, Action::Up),
            (KeyCode::PageDown, NONE, Action::PageDown),
            (KeyCode::PageUp, NONE, Action::PageUp),
            (KeyCode::Backspace, NONE, Action::DeleteChar),
            (KeyCode::Char('h'), CTRL, Action::DeleteChar),
            (KeyCode::Char('w'), CTRL, Action::DeleteWord),
            (KeyCode::Char('u'), CTRL, Action::ClearQuery),
            (KeyCode::Char('7'), CTRL, Action::CyclePreview),
            (KeyCode::Char('/'), CTRL, Action::CyclePreview),
            (KeyCode::Char('_'), CTRL, Action::CyclePreview),
            (KeyCode::Tab, NONE, Action::ToggleDown),
            (KeyCode::BackTab, KeyModifiers::SHIFT, Action::ToggleUp),
            (KeyCode::Esc, NONE, Action::Abort),
            (KeyCode::Char('c'), CTRL, Action::Abort),
            (KeyCode::Char('g'), CTRL, Action::Abort),
            (KeyCode::Char('a'), NONE, Action::Insert('a')),
            (KeyCode::Char('A'), KeyModifiers::SHIFT, Action::Insert('A')),
        ];

        for (code, modifiers, expected) in cases {
            let event = press(code, modifiers);
            assert_eq!(action(&event, &[]), Some(expected), "{event:?}");
        }
    }

    #[test]
    fn events_without_an_action() {
        let release = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Enter,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        for event in [
            release,
            Event::FocusGained,
            press(KeyCode::Up, KeyModifiers::CONTROL),
            press(KeyCode::Char('\u{9b}'), KeyModifiers::NONE),
        ] {
            assert_eq!(action(&event, &[]), None, "{event:?}");
        }
    }

    #[test]
    fn resizing_redraws() {
        assert_eq!(action(&Event::Resize(1, 1), &[]), Some(Action::Resize));
    }
}
