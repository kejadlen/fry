# Select several records with an option

Date: 2026-12-28
Status: Accepted

## Context

[Fit fry to its callers](2026-12-26-fit-callers.md) left multi-select out of scope, for callers to
handle where needed. A caller can't do that well, though: it would have to run
fry once per record, losing the query and the list each time.

## Decision

`--multi` lets the user select any number of records and accept them together.

- **It's an option.** A caller that expects one record never gets more.
- **Tab and Shift-Tab select,** then move down or up. With `--multi`, listing
  them in `--accept` is an error.
- **Output is in the order of selection.** Input order would lose the user's
  order, which the caller has no other way to learn.
- **With nothing selected, accepting takes the highlighted record,** so picking
  one record works the same with and without `--multi`.
- **Records stay selected when the query changes,** so that one selection can
  come from several queries. The prompt's row shows how many there are,
  since some may be out of sight.

## Consequences

- With `--accept`, the key's name is still the first output record, and every
  record after it is a value.
- `{}` in a preview command is still only the highlighted record's value.
- With `--frecency`, each accepted value is saved as its own pick.
- Selecting is the one thing that typing on can't undo, so edits typed after a
  Tab that is waiting for a search wait too.
- There is no key to select every match, and no limit on how many are selected.
