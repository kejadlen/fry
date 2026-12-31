# Split searches across cores, and stop outdated ones

Date: 2026-12-27
Status: Accepted

## Context

Under [versioned searches](2026-12-26-versioned-search.md), one worker ran every search on one thread and always finished it. On 4
cores, a query that matches nearly all of 2 million paths took 0.5 to 1.4
seconds. A key typed during that search waited for it to finish before its
own search began.

Splitting the input evenly between threads is simple, but it has three
problems:

- Chunks hold anywhere from one record to tens of thousands, so sharing out
  whole chunks is uneven.
- Some machines, such as Macs, have cores of unequal speed, so with equal
  shares the slowest core decides when the search ends.
- Sorting all the hits on one thread afterwards takes a growing part of the
  time as cores are added.

## Decision

Searches are still versioned as in that record. `app` bumps a generation number with
each query change and discards results with an older one. Candidates stay in
append-only shared chunks, and a new batch is searched alone and merged. One
worker still takes requests in order, and it now does two more things:

- **It splits each search across all cores but one.** Threads take blocks
  of 2,048 records, counted across chunks, and each takes another block when
  it finishes its last. They sort the hits of each block. Hits sampled from
  the blocks then divide the order into ranges, and the threads take ranges
  to sort in the same way. The sorted ranges joined together are the result.
  A search of one block starts no threads.
  The last core is left for `app` and the terminal. With a thread on every
  core, fry still drew a key within a millisecond, but the terminal often
  waited 4 to 14 ms for a core before it could show the key.
- **It stops a search when a newer query arrives.** The worker checks its
  request channel before each block or range it takes. If a request with a
  higher generation is waiting, every thread stops after its current block or
  range, and the worker sends no response.

The threads are scoped to one search, and use only the standard library.

## Consequences

- On 4 cores, a broad search runs on three threads and takes about a third of
  the time it would on one. `just bench` measures it. With one or two cores, a
  search isn't split.
- A search after a pause is slower than one that follows another. On an Apple
  silicon machine, cores that had been idle ran at about a third of full speed
  at first and took about 50 ms of work to reach it. Threads can't shorten
  that, and keeping the cores busy between keys would waste power, so only
  cheaper matching helps.
- A new query waits a few milliseconds for an outdated search to stop,
  however large the input is.
- Hits and their order don't depend on the number of threads or on how the
  input was chunked, because no two hits compare equal: ties in score go by
  position.
- `matcher` still has no cancellation checks or locks. The checks are between
  blocks, so one block is the least work a stopped search can waste.
- A panic in any search thread reaches the worker, which ends fry as before.
- Each large search starts its threads anew. That costs well under a
  millisecond, and there is no idle pool to manage.
- Leaving a core free needs no thread priorities, which macOS and Linux set
  differently.
