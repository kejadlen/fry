# fry architecture

fry is one Rust crate. The library holds all the logic, and the binary only
parses arguments, runs the library, and writes the result. This page
describes the library's modules and how data moves between them. The
reasons behind these choices are in the [decision records](adr/README.md).

## Modules

fry is split into the following modules:

| Module | Responsibility |
|---|---|
| `matcher` | fzy's match test, score, and match positions, plus substring search. Pure functions with no IO. |
| `candidate` | Splitting input into records and parsing keyed records. |
| `search` | Turning a query, a matching mode, an order, and candidates into ordered hits. |
| `parallel` | Splitting a search's work across threads, and stopping it early. |
| `frecency` | Remembering picks in a database, and turning them into boosts. |
| `reader` | Streaming stdin into batches of candidates. |
| `preview` | Running the preview command for the highlighted record. |
| `ansi` | Parsing color codes in preview output and clipping lines to the pane. |
| `ui` | Drawing on `/dev/tty` and mapping keys to actions. |
| `app` | The event loop, and the only owner of state. |

## Data flow

`app` owns all state. Every other module either is a pure function or talks
to `app` over a channel, so no state is shared between tasks.

Input arrives while fry is already running. `reader` sends batches of
candidates as `fd` or `rg` produces them, and `app` keeps them as an
append-only list of shared chunks. A search works on a copy of that list,
which costs one reference count per chunk. Reading never waits for a
search, and a search never waits for reading.

With `--frecency`, `app` reads past picks from the database before it opens
the terminal, and turns them into a boost for each value. `reader` attaches
the boost to each candidate, so a search only has to add it. After the binary
writes the accepted records, it saves a pick of each.

Searches are versioned. Each query change bumps a generation number, and a
single search worker receives the query, the generation, and the chunks.
When a newer generation arrives, the worker stops the search it is running
and skips older ones still waiting, so fast typing never queues stale work.
`app` discards any result with an older generation that was already on its
way. When a new batch arrives, only that batch is searched with the current
query, and its hits are merged into the existing results.

The worker splits all but small searches across all cores but one, which is
left for the event loop and the terminal so that keys show promptly.
Threads take one block of records at a time, so a slow core or a costly
block doesn't hold up the others. They then put the hits in order the same
way, one range at a time. The hits and their order are the same however the
search was split.

Until a new query's first result arrives, the list still shows the old
query's hits. Keys that move, select, or accept in that time wait for the
result, so typing a query and pressing Enter at once accepts the first match
in that query's list. Typing on drops movement that is still waiting. It
doesn't drop a selection, so edits typed after one wait as well.

The preview follows the highlight. When the highlight moves, `preview`
waits about 30 ms in case it moves again, kills any preview still running,
and starts the new one. It tags output with the record's id, and `app`
drops output tagged with any other id.

Drawing is a function of state. `ui` maps each key to an action for `app`
to apply, then redraws the whole frame from `app`'s state in one write.

fry always leaves the terminal usable. A guard restores it when fry exits
or panics. So does SIGHUP, SIGINT, or SIGTERM, such as when Rex closes the
float, and fry then exits with status 130.
