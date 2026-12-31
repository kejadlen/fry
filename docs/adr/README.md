# Decision records

Each record captures one decision: its context, the decision itself, and
what follows from it. A record isn't rewritten once accepted. When a
decision changes, a new record supersedes it.

| Record | Status |
|---|---|
| [2026-12-26: Match on bytes, ignoring ASCII case](2026-12-26-byte-matching.md) | Accepted |
| [2026-12-26: Draw with crossterm, not ratatui](2026-12-26-crossterm.md) | Accepted |
| [2026-12-26: Fit fry to its callers, not to fzf or fzy](2026-12-26-fit-callers.md) | Accepted, multi-select superseded by [a later record](2026-12-28-multi-select.md) |
| [2026-12-26: Run full-screen only, inside Rex](2026-12-26-full-screen-in-rex.md) | Accepted |
| [2026-12-26: Name the accepting key in the output](2026-12-26-name-accept-key.md) | Accepted |
| [2026-12-26: Make keyed records opt-in](2026-12-26-opt-in-keyed-records.md) | Accepted |
| [2026-12-26: Build the plain picker before a Rex launcher](2026-12-26-picker-before-launcher.md) | Accepted |
| [2026-12-26: Version searches instead of cancelling them](2026-12-26-versioned-search.md) | Superseded by [a later record](2026-12-27-split-and-stop-searches.md) |
| [2026-12-27: Split searches across cores, and stop outdated ones](2026-12-27-split-and-stop-searches.md) | Accepted |
| [2026-12-28: Remember picks in SQLite, and boost what's picked often](2026-12-28-frecency.md) | Accepted |
| [2026-12-28: Select several records with an option](2026-12-28-multi-select.md) | Accepted |

Name files `YYYY-MM-DD-short-slug.md`, dated the day the decision was made.
Records from the same day sort by slug. New records copy this shape:

```markdown
# Title

Date: YYYY-MM-DD
Status: Proposed | Accepted | Superseded by [Title](YYYY-MM-DD-short-slug.md)

## Context
## Decision
## Consequences
```
