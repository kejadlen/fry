//! Remembering picks, so that frequent and recent ones rank higher.
//!
//! The database holds raw picks rather than scores
//! (`docs/adr/2026-12-28-frecency.md`), so changing the constants here changes how
//! every past pick counts. It is open only while fry starts and after a pick.

use std::collections::HashMap;
use std::env;
use std::fs::DirBuilder;
use std::io;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use miette::Diagnostic;
use rusqlite::Connection;
use rusqlite::TransactionBehavior;
use rusqlite::params;
use xdg::BaseDirectories;

const DAY: i64 = 86_400;
/// How many seconds it takes a pick to count half as much.
const HALF_LIFE: i64 = 7 * DAY;
/// How old a pick is when it's deleted. By then it counts for almost nothing.
const MAX_AGE: i64 = 90 * DAY;
/// What boosts approach as picks add up. This is about what fzy's score gives
/// one more consecutive letter, so that habit settles close calls and a clearly
/// better match still wins.
const MAX_BOOST: f64 = 1.0;
/// How long to wait for another fry that is saving a pick.
const BUSY_TIMEOUT: Duration = Duration::from_millis(500);

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS picks (
        cwd BLOB, -- NULL if it couldn't be read
        value BLOB NOT NULL,
        picked_at INTEGER NOT NULL -- Unix time in seconds
    )";

/// Which picks count (`--frecency`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Those made in the current directory.
    Cwd,
    /// Those made anywhere.
    All,
}

/// How much each picked value adds to its record's score.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Boosts(HashMap<Vec<u8>, f64>);

impl Boosts {
    /// Works out the boosts at the time `now` from picked values and when each
    /// was picked.
    fn new(picks: impl IntoIterator<Item = (Vec<u8>, i64)>, now: i64) -> Self {
        let mut boosts = HashMap::new();
        for (value, picked_at) in picks {
            // A clock set back can leave picks in the future.
            let age = now.saturating_sub(picked_at).max(0);
            *boosts.entry(value).or_default() += 0.5_f64.powf(age as f64 / HALF_LIFE as f64);
        }
        for boost in boosts.values_mut() {
            *boost = MAX_BOOST * *boost / (*boost + 1.0);
        }

        Self(boosts)
    }

    /// The boost for `value`, which is 0 if it hasn't been picked.
    pub fn get(&self, value: &[u8]) -> f64 {
        self.0.get(value).copied().unwrap_or_default()
    }
}

#[derive(Debug, thiserror::Error, Diagnostic)]
pub enum StoreError {
    #[error("HOME isn't set, and --frecency needs it to find its database")]
    #[diagnostic(code(fry::frecency::no_home), help("set HOME to your home directory"))]
    NoHome,

    #[error("failed to create {}", path.display())]
    #[diagnostic(code(fry::frecency::create_directory))]
    CreateDirectory { path: PathBuf, source: io::Error },

    #[error("failed to use the frecency database at {}", path.display())]
    #[diagnostic(code(fry::frecency::database))]
    Database {
        path: PathBuf,
        source: rusqlite::Error,
    },
}

/// Reads the boosts from the picks in `scope`.
pub fn load(scope: Scope) -> Result<Boosts, StoreError> {
    with_database(|database| read(database, scope, cwd().as_deref(), now()))
}

/// Saves a pick of each of `values`.
pub fn save(values: &[Vec<u8>]) -> Result<(), StoreError> {
    with_database(|database| write(database, cwd().as_deref(), values, now()))
}

/// Runs `action` on the user's database, creating it if there isn't one.
fn with_database<T>(
    action: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
) -> Result<T, StoreError> {
    // Without HOME, the xdg crate would look the user up in the system's records.
    let directory = env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .and_then(|_| BaseDirectories::with_prefix("fry").get_state_home())
        .ok_or(StoreError::NoHome)?;
    // Only for the user, since a pick can be a command with a secret in it. The
    // xdg crate would create it with the default permissions.
    let created = DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory);
    let path = directory.join("frecency.db");

    created.map_err(|source| StoreError::CreateDirectory {
        path: directory,
        source,
    })?;
    open(&path)
        .and_then(|mut database| action(&mut database))
        .map_err(|source| StoreError::Database { path, source })
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let database = Connection::open(path)?;
    database.busy_timeout(BUSY_TIMEOUT)?;
    database.execute(SCHEMA, [])?;

    Ok(database)
}

fn read(
    database: &Connection,
    scope: Scope,
    cwd: Option<&[u8]>,
    now: i64,
) -> rusqlite::Result<Boosts> {
    // An unknown directory is NULL, which equals nothing.
    let mut query = database.prepare("SELECT value, picked_at FROM picks WHERE ?1 OR cwd = ?2")?;
    let picks = query
        .query_map(params![scope == Scope::All, cwd], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(Boosts::new(picks, now))
}

/// Adds a pick of each value, and deletes those past [`MAX_AGE`].
fn write(
    database: &mut Connection,
    cwd: Option<&[u8]>,
    values: &[impl AsRef<[u8]>],
    now: i64,
) -> rusqlite::Result<()> {
    let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "DELETE FROM picks WHERE picked_at < ?1",
        [now.saturating_sub(MAX_AGE)],
    )?;
    for value in values {
        transaction.execute(
            "INSERT INTO picks (cwd, value, picked_at) VALUES (?1, ?2, ?3)",
            params![cwd, value.as_ref(), now],
        )?;
    }

    transaction.commit()
}

/// The current directory, unless it was deleted or can't be read.
fn cwd() -> Option<Vec<u8>> {
    let cwd = env::current_dir().ok()?;
    Some(cwd.into_os_string().into_vec())
}

fn now() -> i64 {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH);
    since_epoch.map_or(0, |time| time.as_secs().cast_signed())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn database() -> Connection {
        open(Path::new(":memory:")).unwrap()
    }

    fn boosts(ages: &[(&str, i64)]) -> Boosts {
        let picks = ages.iter().map(|(value, age)| ((*value).into(), NOW - age));
        Boosts::new(picks, NOW)
    }

    #[test]
    fn picks_add_up_and_fade() {
        let boosts = boosts(&[
            ("once", 0),
            ("twice", 0),
            ("twice", 0),
            ("last week", 7 * DAY),
            ("future", -DAY),
        ]);

        assert_eq!(boosts.get(b"never"), 0.0);
        assert_eq!(boosts.get(b"once"), 1.0 / 2.0);
        assert_eq!(boosts.get(b"twice"), 2.0 / 3.0);
        assert_eq!(boosts.get(b"last week"), 0.5 / 1.5);
        assert_eq!(boosts.get(b"future"), 1.0 / 2.0);
    }

    #[test]
    fn a_boost_stays_under_the_most_and_keeps_growing() {
        let many = boosts(&[("a", 0); 1000]).get(b"a");
        let more = boosts(&[("a", 0); 1001]).get(b"a");

        assert!(many < more && more < MAX_BOOST, "{many} {more}");
    }

    #[test]
    fn the_scope_decides_which_picks_count() {
        let mut database = database();
        for (cwd, value) in [
            (Some(b"/a\xff".as_slice()), b"in a\xff".as_slice()),
            (Some(b"/b"), b"in b"),
            (None, b"unknown"),
        ] {
            write(&mut database, cwd, &[value], NOW).unwrap();
        }
        let counted = |scope, cwd| {
            let boosts = read(&database, scope, cwd, NOW).unwrap();
            [b"in a\xff".as_slice(), b"in b", b"unknown"].map(|value| boosts.get(value) > 0.0)
        };

        assert_eq!(counted(Scope::Cwd, Some(b"/a\xff")), [true, false, false]);
        assert_eq!(counted(Scope::Cwd, Some(b"/")), [false; 3]);
        assert_eq!(counted(Scope::Cwd, None), [false; 3]);
        assert_eq!(counted(Scope::All, Some(b"/b")), [true; 3]);
        assert_eq!(counted(Scope::All, None), [true; 3]);
    }

    #[test]
    fn saving_deletes_picks_older_than_90_days() {
        let mut database = database();
        write(&mut database, None, &[b"old"], NOW - 90 * DAY - 1).unwrap();
        write(&mut database, None, &[b"kept"], NOW - 90 * DAY).unwrap();

        write(&mut database, None, &[b"new", b"too"], NOW).unwrap();

        let boosts = read(&database, Scope::All, None, NOW).unwrap();
        assert_eq!(boosts.get(b"old"), 0.0);
        assert!(boosts.get(b"kept") > 0.0);
        assert!(boosts.get(b"new") > 0.0);
        assert!(boosts.get(b"too") > 0.0);
    }

    #[test]
    fn a_malformed_pick_is_an_error() {
        let database = database();
        let text = "INSERT INTO picks (value, picked_at) VALUES ('text', 0)";
        database.execute(text, []).unwrap();

        assert!(read(&database, Scope::All, None, NOW).is_err());
    }
}
