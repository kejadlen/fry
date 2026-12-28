# 0010: Remember picks in SQLite, and boost what's picked often

Date: 2026-12-28
Status: Accepted

## Context

Records that were picked often or recently (their *frecency*) are likely to
be picked again. A caller can already sort its input that way, and fry keeps
that order for an empty query, but once there's a query only fzy's score
counts. zoxide keeps track of directories by itself. Nothing does for files.

A path from `fd` is relative, so `src/main.rs` in one repository isn't the
same file as in another. A command from history is the same everywhere.

## Decision

`--frecency <cwd|all>` makes fry remember what is picked, and add a boost to
the score of records picked before. `cwd` counts only the picks made in the
current directory, and `all` counts every pick.

- **Picks are kept, not scores.** Each pick is a row in a SQLite database: the
  directory, the value, and the time. The database is
  `$XDG_STATE_HOME/fry/frecency.db`. SQLite takes care of two fry processes
  writing at once.
- **A pick counts half as much every 7 days,** and is deleted after 90.
- **Boosts are capped.** Picks add up to a weight `w`, and the boost is
  `w / (w + 1)`. It is always under 1, which is about what fzy gives one more
  consecutive letter.
- **Boosts are looked up once,** as each record is read. The database isn't
  used while the user types.
- **The strength isn't an option.** No caller needs a different one yet.

## Consequences

- fry has state that outlives it, but only for callers that ask for it.
- The half-life and the cap are estimates. Since the database holds picks,
  changing them applies to past picks too.
- Every picker shares one table. A pick boosts only records with the same
  value, so pickers rarely affect each other, and a file picked from a buffer
  list also ranks higher in a file list.
- Directories are compared exactly, so a pick in `~/repo` doesn't count in
  `~/repo/src`.
- A caller that opens fry in a float has to start it in the right directory.
- An unusable database stops fry before it draws. Once a record is accepted,
  though, failing to save it is only a warning.
- SQLite is compiled into the binary, so building fry needs a C compiler, and
  the musl releases need one for musl.
