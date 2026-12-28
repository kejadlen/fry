# Decision records

Each record captures one decision: its context, the decision itself, and
what follows from it. A record isn't rewritten once accepted. When a
decision changes, a new record supersedes it.

| Record | Status |
|---|---|
| [0001: Fit fry to its callers, not to fzf or fzy](0001-fit-callers.md) | Accepted, multi-select superseded by 0011 |
| [0002: Run full-screen only, inside Rex](0002-full-screen-in-rex.md) | Accepted |
| [0003: Build the plain picker before a Rex launcher](0003-picker-before-launcher.md) | Accepted |
| [0004: Draw with crossterm, not ratatui](0004-crossterm.md) | Accepted |
| [0005: Match on bytes, ignoring ASCII case](0005-byte-matching.md) | Accepted |
| [0006: Make keyed records opt-in](0006-opt-in-keyed-records.md) | Accepted |
| [0007: Name the accepting key in the output](0007-name-accept-key.md) | Accepted |
| [0008: Version searches instead of cancelling them](0008-versioned-search.md) | Superseded by 0009 |
| [0009: Split searches across cores, and stop outdated ones](0009-split-and-stop-searches.md) | Accepted |
| [0010: Remember picks in SQLite, and boost what's picked often](0010-frecency.md) | Accepted |
| [0011: Select several records with an option](0011-multi-select.md) | Accepted |

New records copy this shape:

```markdown
# NNNN: Title

Date: YYYY-MM-DD
Status: Proposed | Accepted | Superseded by NNNN

## Context
## Decision
## Consequences
```
