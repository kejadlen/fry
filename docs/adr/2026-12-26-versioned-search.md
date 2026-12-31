# Version searches instead of cancelling them

Date: 2026-12-26
Status: Superseded by [Split searches across cores, and stop outdated ones](2026-12-27-split-and-stop-searches.md)

## Context

Input streams in while the user types, and each keystroke changes the
query. Without care, searches pile up behind fast typing, or the UI waits
on a search. fzy splits each search across worker threads. Cancelling a
search partway through needs a cancellation check inside the matching
loop.

## Decision

Searches run on one worker and are versioned. Each query change bumps a
generation number, `app` sends the generation along with the query and the
candidate chunks, and it discards any result with an older generation.
Candidates are kept as append-only shared chunks, so a search reads a cheap
snapshot of them while more input arrives. A new batch is searched alone
and merged into the current results.

## Consequences

- A stale search runs to completion and its result is dropped, which
  wastes some work on very large inputs.
- `matcher` and `search` need no cancellation checks or locks.
- If one worker turns out to be too slow on a large `fd` listing,
  splitting the search across workers gets its own decision.
