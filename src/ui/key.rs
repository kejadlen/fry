//! Names of the keys `--accept` can take.

use std::fmt;
use std::str::FromStr;

use miette::Diagnostic;

/// A key that can accept a record.
///
/// Each key has exactly one name, which [`Display`](fmt::Display) writes and
/// [`FromStr`] reads, so the output names a key the way the caller spelled it.
/// Only the keys in [`AcceptKey::all`] parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptKey {
    Enter,
    AltEnter,
    Tab,
    ShiftTab,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    /// Ctrl with a lowercase ASCII letter.
    Ctrl(char),
    /// Alt with a lowercase ASCII letter or a digit.
    Alt(char),
    /// F1 to F12.
    F(u8),
}

impl AcceptKey {
    /// Every key `--accept` takes.
    pub fn all() -> impl Iterator<Item = Self> {
        let named = [
            Self::Enter,
            Self::AltEnter,
            Self::Tab,
            Self::ShiftTab,
            Self::Left,
            Self::Right,
            Self::Home,
            Self::End,
            Self::Insert,
            Self::Delete,
        ];
        // The other Ctrl letters are built in, or send the same byte as
        // another key.
        let ctrl = "abdefhloqrstvxyz".chars().map(Self::Ctrl);
        let alt = ('a'..='z').chain('0'..='9').map(Self::Alt);
        let function = (1..=12).map(Self::F);

        named.into_iter().chain(ctrl).chain(alt).chain(function)
    }
}

impl fmt::Display for AcceptKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enter => f.write_str("enter"),
            Self::AltEnter => f.write_str("alt-enter"),
            Self::Tab => f.write_str("tab"),
            Self::ShiftTab => f.write_str("shift-tab"),
            Self::Left => f.write_str("left"),
            Self::Right => f.write_str("right"),
            Self::Home => f.write_str("home"),
            Self::End => f.write_str("end"),
            Self::Insert => f.write_str("insert"),
            Self::Delete => f.write_str("delete"),
            Self::Ctrl(c) => write!(f, "ctrl-{c}"),
            Self::Alt(c) => write!(f, "alt-{c}"),
            Self::F(n) => write!(f, "f{n}"),
        }
    }
}

impl FromStr for AcceptKey {
    type Err = AcceptKeyError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if let Some(key) = Self::all().find(|key| key.to_string() == name) {
            return Ok(key);
        }

        let name = name.to_owned();
        Err(match taken(&name) {
            Some(why) => AcceptKeyError::Taken { name, why },
            None => AcceptKeyError::Unknown { name },
        })
    }
}

/// Why a key name that a user might reasonably try can't be an accept key.
fn taken(name: &str) -> Option<&'static str> {
    Some(match name {
        "down" | "ctrl-n" | "ctrl-j" => "it already moves down",
        "up" | "ctrl-p" | "ctrl-k" => "it already moves up",
        "pgdn" => "it already pages down",
        "pgup" => "it already pages up",
        "backspace" | "ctrl-?" => "it already deletes a character",
        "ctrl-w" => "it already deletes a word",
        "ctrl-u" => "it already clears the query",
        "ctrl-/" => "it already cycles the preview",
        "ctrl-_" | "ctrl-7" => "terminals send it as ctrl-/, which cycles the preview",
        "esc" | "ctrl-c" | "ctrl-g" => "it already aborts",
        "ctrl-[" => "terminals send it as esc, which aborts",
        "ctrl-m" => "terminals send it as enter, so use `enter`",
        "ctrl-i" => "terminals send it as tab, so use `tab`",
        _ => return None,
    })
}

/// Parses `--accept`'s comma-separated key names. With `multi`, Tab and
/// Shift-Tab are taken too.
pub fn parse_accept_keys(list: &str, multi: bool) -> Result<Vec<AcceptKey>, AcceptKeyError> {
    list.split(',')
        .map(|name| match name.parse()? {
            AcceptKey::Tab | AcceptKey::ShiftTab if multi => Err(AcceptKeyError::Taken {
                name: name.to_owned(),
                why: "it selects records with --multi",
            }),
            key => Ok(key),
        })
        .collect()
}

/// A name `--accept` can't take.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Diagnostic)]
pub enum AcceptKeyError {
    #[error("can't accept with `{name}`: {why}")]
    #[diagnostic(
        code(fry::accept::taken_key),
        help("choose another key, such as ctrl-y or ctrl-o")
    )]
    Taken { name: String, why: &'static str },

    #[error("unknown --accept key name `{name}`")]
    #[diagnostic(
        code(fry::accept::unknown_key),
        help(
            "names are lowercase and comma-separated without spaces: enter, alt-enter, tab, \
             shift-tab, left, right, home, end, insert, delete, ctrl-<letter>, \
             alt-<letter or digit>, f1 to f12"
        )
    )]
    Unknown { name: String },
}

#[cfg(test)]
mod tests {
    use hegel::TestCase;
    use hegel::generators::from_regex;
    use hegel::generators::sampled_from;
    use hegel::generators::text;
    use hegel::generators::vecs;

    use super::*;

    #[test]
    fn every_key_round_trips_through_its_name() {
        for key in AcceptKey::all() {
            assert_eq!(key.to_string().parse(), Ok(key));
        }
    }

    #[test]
    fn names() {
        let list = "enter,alt-enter,tab,shift-tab,left,right,home,end,insert,delete,\
                    ctrl-y,alt-o,alt-1,f1,f12";
        let names: Vec<String> = parse_accept_keys(list, false)
            .unwrap()
            .iter()
            .map(AcceptKey::to_string)
            .collect();

        assert_eq!(names.join(","), list);
    }

    #[test]
    fn keys_keep_the_order_given() {
        assert_eq!(
            parse_accept_keys("ctrl-y,ctrl-o", false),
            Ok(vec![AcceptKey::Ctrl('y'), AcceptKey::Ctrl('o')])
        );
    }

    #[test]
    fn built_in_keys_are_taken() {
        let built_in = [
            "down",
            "ctrl-n",
            "ctrl-j",
            "up",
            "ctrl-p",
            "ctrl-k",
            "pgdn",
            "pgup",
            "backspace",
            "ctrl-w",
            "ctrl-u",
            "ctrl-/",
            "esc",
            "ctrl-c",
            "ctrl-g",
        ];
        // Other spellings of bytes that a built-in key or a named key sends.
        let aliases = ["ctrl-?", "ctrl-_", "ctrl-7", "ctrl-[", "ctrl-m", "ctrl-i"];

        for name in built_in.into_iter().chain(aliases) {
            let error = name.parse::<AcceptKey>().unwrap_err();
            assert!(matches!(error, AcceptKeyError::Taken { .. }));
        }
    }

    #[test]
    fn multi_takes_the_keys_that_select() {
        for name in ["tab", "shift-tab"] {
            let error = parse_accept_keys(&format!("ctrl-y,{name}"), true).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("can't accept with `{name}`: it selects records with --multi")
            );
        }
        assert_eq!(
            parse_accept_keys("ctrl-y,alt-enter", true),
            Ok(vec![AcceptKey::Ctrl('y'), AcceptKey::AltEnter])
        );
    }

    #[test]
    fn every_ctrl_letter_is_a_key_or_taken() {
        for letter in 'a'..='z' {
            let name = format!("ctrl-{letter}");
            assert!(!matches!(
                name.parse::<AcceptKey>(),
                Err(AcceptKeyError::Unknown { .. })
            ));
        }
    }

    #[test]
    fn other_names_are_unknown() {
        for name in ["", "Ctrl-Y", "ctrl-Y", " ctrl-o", "f0", "f01", "f13", "y"] {
            assert_eq!(
                name.parse::<AcceptKey>(),
                Err(AcceptKeyError::Unknown {
                    name: name.to_owned()
                })
            );
        }
    }

    #[test]
    fn one_bad_name_fails_the_list() {
        for list in ["", "ctrl-y,", ",ctrl-y", "ctrl-y, ctrl-o", "ctrl-y,ctrl-c"] {
            assert!(parse_accept_keys(list, false).is_err());
        }
    }

    #[hegel::test]
    fn a_parsed_name_is_printed_back_unchanged(tc: TestCase) {
        // Mostly shaped like key names, including near misses such as `F01`.
        let near = from_regex("(ctrl-|alt-|f|F)?[+ 0-9a-z-]{0,3}").fullmatch(true);
        let name = tc.draw(hegel::one_of!(near, text()));

        let parsed = name.parse::<AcceptKey>();

        assert!(parsed.map_or(true, |key| key.to_string() == name));
    }

    #[hegel::test]
    fn a_list_of_keys_round_trips(tc: TestCase) {
        let all: Vec<AcceptKey> = AcceptKey::all().collect();
        let keys = tc.draw(vecs(sampled_from(all)).min_size(1));
        let names: Vec<String> = keys.iter().map(AcceptKey::to_string).collect();

        assert_eq!(parse_accept_keys(&names.join(","), false), Ok(keys));
    }
}
