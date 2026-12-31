//! Turning a query, a matching mode, an order, and candidates into ordered hits.
//!
//! A candidate's id is its position in the append-only list of input. Searches
//! are versioned by the query's generation. One worker takes them in turn,
//! splits each across all cores but one, and stops one when a newer query arrives
//! (`docs/adr/2026-12-27-split-and-stop-searches.md`).

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::thread;

use tokio::sync::mpsc;

use crate::candidate::Candidate;
use crate::candidate::Chunk;
use crate::matcher;
use crate::parallel;

/// Enough records that taking one block after another costs next to nothing,
/// and few enough that a search stops within milliseconds.
const BLOCK: usize = 2048;
/// Large enough that gathering hits from every run is cheap next to sorting
/// them. This affects only speed.
const RANGE: usize = 16_384;
/// How far apart the hits are that [`combine`] samples from a run.
const SAMPLE_EVERY: usize = 64;

/// How a query matches a label (`--exact`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// The query's bytes appear in order.
    #[default]
    Fuzzy,
    /// The query appears contiguously.
    Exact,
}

/// How matches are ordered (`--order`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    /// Highest score first, counting the candidates' boosts.
    #[default]
    Rank,
    /// The order records arrived in.
    Input,
}

/// A matching candidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub id: usize,
    /// What the hit sorts by. Every hit has the same one when matches keep
    /// input order.
    score: f64,
}

impl Hit {
    /// Where `self` goes relative to `other`: higher scores first, and ties in
    /// input order.
    fn cmp_position(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.id.cmp(&other.id))
    }
}

/// Adds the hits for a new batch to earlier ones. Both must come from the same
/// [`Search`] and query, and each must be in the order it was returned in.
pub fn merge(hits: &mut Vec<Hit>, batch: Vec<Hit>) {
    hits.extend(batch);
    // The stable sort finds the two sorted runs and merges them in one pass.
    hits.sort_by(Hit::cmp_position);
}

/// The matching mode and order, which stay the same while fry runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Search {
    pub mode: Mode,
    pub order: Order,
}

impl Search {
    /// The ordered hits for `query` among `chunks`, whose first candidate has
    /// the id `first_id`. Runs on the calling thread, where the worker that
    /// [`spawn`](Self::spawn) starts would split the search.
    pub fn hits(self, query: &[u8], first_id: usize, chunks: &[Chunk]) -> Vec<Hit> {
        self.split_hits(query, first_id, chunks, Split::across(1), || true)
            .unwrap_or_default()
    }

    /// The byte offsets to highlight in the label of a hit, in increasing
    /// order. This costs much more than matching, so ask only for the labels on
    /// screen.
    pub fn positions(self, query: &[u8], label: &[u8]) -> Vec<usize> {
        match self.mode {
            Mode::Fuzzy => matcher::positions(query, label).unwrap_or_default(),
            Mode::Exact => matcher::exact(query, label)
                .map(Vec::from_iter)
                .unwrap_or_default(),
        }
    }

    /// Starts the search worker, a thread that answers each [`Request`] with a
    /// [`Response`]. It splits large searches across all cores but one, and
    /// stops once either channel is closed.
    pub fn spawn(
        self,
    ) -> (
        mpsc::UnboundedSender<Request>,
        mpsc::UnboundedReceiver<Response>,
    ) {
        let (request_tx, request_rx) = mpsc::unbounded_channel();
        let (response_tx, response_rx) = mpsc::unbounded_channel();
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let split = Split::across(search_threads(cores));
        thread::spawn(move || self.work(split, request_rx, &response_tx));

        (request_tx, response_rx)
    }

    /// Like [`hits`](Self::hits), but on several threads. `None` if
    /// `keep_going`, which is asked every few milliseconds, returned false.
    fn split_hits(
        self,
        query: &[u8],
        first_id: usize,
        chunks: &[Chunk],
        split: Split,
        mut keep_going: impl FnMut() -> bool,
    ) -> Option<Vec<Hit>> {
        let records = Records::new(chunks);
        let blocks = records.len().div_ceil(split.block);
        let search_block = |block: usize| {
            let start = block.saturating_mul(split.block);
            let mut hits: Vec<Hit> = records
                .from(start)
                .take(split.block)
                .zip(first_id.saturating_add(start)..)
                .filter_map(|(candidate, id)| {
                    let score = self.score(query, candidate)?;
                    Some(Hit { id, score })
                })
                .collect();
            hits.sort_unstable_by(Hit::cmp_position);
            hits
        };
        let runs = parallel::map(split.threads, blocks, search_block, &mut keep_going)?;

        combine(&runs, split, keep_going)
    }

    /// What `candidate` sorts by, or `None` if it doesn't match.
    fn score(self, query: &[u8], candidate: &Candidate) -> Option<f64> {
        let label = candidate.label();
        let score = match self.mode {
            Mode::Fuzzy => matcher::score(query, label)?,
            Mode::Exact => {
                matcher::exact(query, label)?;
                matcher::score(query, label)?
            }
        };

        Some(match self.order {
            // An empty query scores negative infinity, which would hide the boost.
            Order::Rank if query.is_empty() => candidate.boost(),
            Order::Rank => score + candidate.boost(),
            Order::Input => f64::NEG_INFINITY,
        })
    }

    fn work(
        self,
        split: Split,
        mut requests: mpsc::UnboundedReceiver<Request>,
        responses: &mpsc::UnboundedSender<Response>,
    ) {
        let mut queue = VecDeque::new();
        while let Some(request) = queue.pop_front().or_else(|| requests.blocking_recv()) {
            // A newer query makes a search for an older one useless, whether or
            // not it has started.
            let is_current = || {
                while let Ok(newer) = requests.try_recv() {
                    queue.push_back(newer);
                }
                queue
                    .back()
                    .is_none_or(|last| last.generation <= request.generation)
            };

            let hits = self.split_hits(
                &request.query,
                request.first_id,
                &request.chunks,
                split,
                is_current,
            );
            let Some(hits) = hits else {
                continue;
            };
            let response = Response {
                generation: request.generation,
                hits,
            };
            if responses.send(response).is_err() {
                return;
            }
        }
    }
}

/// How many threads to search with on this many cores. One core is left for the
/// event loop and the terminal, which otherwise wait milliseconds for a turn,
/// and the echo of a key waits with them.
fn search_threads(cores: usize) -> usize {
    cores.saturating_sub(1).max(1)
}

/// How to divide a search. This affects how long it takes and never its hits.
#[derive(Debug, Clone, Copy)]
struct Split {
    /// The most threads to use.
    threads: usize,
    /// How many records a thread searches at a time.
    block: usize,
    /// About how many hits a thread puts in order at a time.
    range: usize,
}

impl Split {
    fn across(threads: usize) -> Self {
        Self {
            threads,
            block: BLOCK,
            range: RANGE,
        }
    }
}

/// The records in a list of chunks, read from any position.
struct Records<'a> {
    chunks: &'a [Chunk],
    /// The position after each chunk's last record.
    ends: Vec<usize>,
}

impl<'a> Records<'a> {
    fn new(chunks: &'a [Chunk]) -> Self {
        let ends = chunks
            .iter()
            .scan(0_usize, |end, chunk| {
                *end = end.saturating_add(chunk.len());
                Some(*end)
            })
            .collect();

        Self { chunks, ends }
    }

    fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or_default()
    }

    fn from(&self, start: usize) -> impl Iterator<Item = &'a Candidate> {
        let index = self.ends.partition_point(|&end| end <= start);
        let before = index
            .checked_sub(1)
            .and_then(|previous| self.ends.get(previous))
            .copied()
            .unwrap_or_default();

        self.chunks
            .iter()
            .skip(index)
            .flat_map(|chunk| chunk.iter())
            .skip(start.saturating_sub(before))
    }
}

/// Combines ordered runs of hits into one, or returns `None` if `keep_going`
/// returned false.
///
/// Sampled hits divide the order into ranges, and each range is gathered from
/// every run and sorted by itself. No two hits are equal, since their ids
/// differ, so each belongs to exactly one range.
fn combine(runs: &[Vec<Hit>], split: Split, keep_going: impl FnMut() -> bool) -> Option<Vec<Hit>> {
    // So it is when matches keep input order.
    let ends = runs
        .iter()
        .flat_map(|run| run.first().into_iter().chain(run.last()));
    if ends.is_sorted_by(|a, b| a.cmp_position(b).is_le()) {
        return Some(runs.concat());
    }

    let mut samples: Vec<Hit> = runs
        .iter()
        .flat_map(|run| run.iter().step_by(SAMPLE_EVERY))
        .copied()
        .collect();
    samples.sort_unstable_by(Hit::cmp_position);
    let bounds: Vec<Hit> = samples
        .into_iter()
        .step_by(split.range.div_ceil(SAMPLE_EVERY))
        .skip(1)
        .collect();

    let sort_range = |range: usize| {
        let from = range
            .checked_sub(1)
            .and_then(|previous| bounds.get(previous));
        let to = bounds.get(range);
        let mut hits = Vec::new();
        for run in runs {
            let before = |bound: &Hit| run.partition_point(|hit| hit.cmp_position(bound).is_lt());
            let start = from.map_or(0, before);
            let end = to.map_or(run.len(), before);
            hits.extend_from_slice(run.get(start..end).unwrap_or_default());
        }
        hits.sort_unstable_by(Hit::cmp_position);
        hits
    };
    let ranges = bounds.len().saturating_add(1);

    parallel::map(split.threads, ranges, sort_range, keep_going).map(|ranges| ranges.concat())
}

/// A search for the worker to run.
///
/// For each new query, send every chunk so far under a higher generation. For
/// each batch that arrives afterwards, send it alone under the same generation
/// and [`merge`] its hits. Responses come in the order of their requests, so the
/// first of a generation replaces the earlier results.
///
/// A higher generation supersedes the requests before it. Those still queued
/// are dropped, and a search under way stops, both without a response. A search
/// that was about to finish may still be answered.
#[derive(Debug, Clone)]
pub struct Request {
    pub generation: u64,
    pub query: Vec<u8>,
    /// The id of the first candidate in `chunks`.
    pub first_id: usize,
    pub chunks: Vec<Chunk>,
}

/// The hits for one [`Request`].
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The request's generation.
    pub generation: u64,
    pub hits: Vec<Hit>,
}

#[cfg(test)]
mod tests {
    use hegel::TestCase;
    use hegel::generators::integers;
    use hegel::generators::sampled_from;
    use hegel::generators::vecs;

    use super::*;

    const RANK: Search = Search {
        mode: Mode::Fuzzy,
        order: Order::Rank,
    };

    fn chunk(labels: &[&[u8]]) -> Chunk {
        labels
            .iter()
            .map(|label| Candidate::parse(label.to_vec(), false))
            .collect()
    }

    fn ids(hits: &[Hit]) -> Vec<usize> {
        hits.iter().map(|hit| hit.id).collect()
    }

    fn found(search: Search, query: &str, labels: &[&[u8]]) -> Vec<usize> {
        ids(&search.hits(query.as_bytes(), 0, &[chunk(labels)]))
    }

    #[test]
    fn searching_leaves_a_core_free_if_there_is_another() {
        assert_eq!([0, 1, 2, 3, 8].map(search_threads), [1, 1, 1, 2, 7]);
    }

    #[test]
    fn rank_order_puts_the_best_first_and_ties_in_input_order() {
        let labels: [&[u8]; 5] = [b"a-x-b", b"nothing", b"ab", b"a-x-b", b"xab"];

        assert_eq!(found(RANK, "ab", &labels), [2, 0, 3, 4]);
    }

    #[test]
    fn input_order_keeps_input_order() {
        let search = Search {
            order: Order::Input,
            ..RANK
        };

        assert_eq!(found(search, "ab", &[b"a-x-b", b"b", b"ab"]), [0, 2]);
    }

    #[test]
    fn exact_mode_wants_the_query_contiguous_and_ranks_by_score() {
        let search = Search {
            mode: Mode::Exact,
            ..RANK
        };
        let labels: [&[u8]; 3] = [b"xxab", b"a_b", b"x/AB"];

        assert_eq!(found(search, "ab", &labels), [2, 0]);
    }

    #[test]
    fn an_empty_query_matches_everything_in_input_order() {
        for mode in [Mode::Fuzzy, Mode::Exact] {
            for order in [Order::Rank, Order::Input] {
                let search = Search { mode, order };

                assert_eq!(found(search, "", &[b"b", b"", b"a"]), [0, 1, 2]);
            }
        }
    }

    #[test]
    fn boosts_add_to_the_score_in_rank_order() {
        let long = [b"ab".as_slice(), &[b'-'; 1024]].concat();
        let chunks = [[
            (b"x/ab".as_slice(), 0.0),
            (b"x/ab", 0.5),
            (b"xa---b", 0.9),
            (&long, 1.0),
            (b"ab", 0.0),
        ]
        .into_iter()
        .map(|(label, boost)| Candidate::parse(label.to_vec(), false).with_boost(boost))
        .collect()];
        let input = Search {
            order: Order::Input,
            ..RANK
        };

        // A whole match stays first, a much worse match stays behind, and a
        // label too long to score stays last.
        assert_eq!(ids(&RANK.hits(b"ab", 0, &chunks)), [4, 1, 0, 2, 3]);
        // Only the boosts order an empty query's matches.
        assert_eq!(ids(&RANK.hits(b"", 0, &chunks)), [3, 2, 1, 0, 4]);
        assert_eq!(ids(&input.hits(b"ab", 0, &chunks)), [0, 1, 2, 3, 4]);
        assert_eq!(ids(&input.hits(b"", 0, &chunks)), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn matches_the_label_of_a_keyed_record() {
        let chunks = [Chunk::from([Candidate::parse(b"ab\tcd".to_vec(), true)])];

        assert_eq!(RANK.hits(b"ab", 0, &chunks), []);
        assert_eq!(ids(&RANK.hits(b"cd", 0, &chunks)), [0]);
    }

    #[test]
    fn ids_count_across_chunks_from_the_first() {
        let chunks = [chunk(&[b"a", b"b"]), chunk(&[]), chunk(&[b"a"])];

        assert_eq!(ids(&RANK.hits(b"a", 10, &chunks)), [10, 12]);
    }

    #[test]
    fn positions_follow_the_mode() {
        let exact = Search {
            mode: Mode::Exact,
            ..RANK
        };

        assert_eq!(RANK.positions(b"ab", b"a_b_ab"), [4, 5]);
        assert_eq!(RANK.positions(b"ab", b"a_b"), [0, 2]);
        assert_eq!(exact.positions(b"ab", b"a_b_ab"), [4, 5]);
        assert!(exact.positions(b"ab", b"a_b").is_empty());
        assert!(RANK.positions(b"z", b"a").is_empty());
    }

    fn request(generation: u64, query: &str, first_id: usize, labels: &[&[u8]]) -> Request {
        Request {
            generation,
            query: query.into(),
            first_id,
            chunks: vec![chunk(labels)],
        }
    }

    #[test]
    fn the_worker_answers_under_the_requests_generation() {
        let (requests, mut responses) = RANK.spawn();

        for (generation, query) in [(1, "a"), (2, "b")] {
            requests
                .send(request(generation, query, 0, &[b"a", b"b"]))
                .unwrap();

            let response = responses.blocking_recv().unwrap();
            assert_eq!(response.generation, generation);
            assert_eq!(ids(&response.hits), [usize::from(query == "b")]);
        }

        drop(requests);
        assert_eq!(responses.blocking_recv(), None);
    }

    #[test]
    fn the_worker_skips_superseded_requests() {
        let (requests, request_rx) = mpsc::unbounded_channel();
        let (response_tx, mut responses) = mpsc::unbounded_channel();
        for queued in [
            request(1, "a", 0, &[b"a"]),
            request(1, "a", 1, &[b"a"]),
            request(2, "a", 0, &[b"a", b"a"]),
            request(2, "a", 2, &[b"a"]),
        ] {
            requests.send(queued).unwrap();
        }
        drop(requests);

        RANK.work(Split::across(1), request_rx, &response_tx);
        drop(response_tx);

        let mut answered = Vec::new();
        while let Some(response) = responses.blocking_recv() {
            answered.push((response.generation, ids(&response.hits)));
        }
        assert_eq!(answered, [(2, vec![0, 1]), (2, vec![2])]);
    }

    #[test]
    fn the_worker_stops_when_no_one_wants_responses() {
        let (requests, request_rx) = mpsc::unbounded_channel();
        let (response_tx, responses) = mpsc::unbounded_channel();
        drop(responses);
        requests.send(request(1, "a", 0, &[b"a"])).unwrap();

        // `requests` is still open, so this returns only because of the
        // responses.
        RANK.work(Split::across(1), request_rx, &response_tx);
    }

    #[test]
    fn the_worker_abandons_a_superseded_search() {
        let (requests, mut responses) = RANK.spawn();
        let mut endless = request(1, "b", 0, &[]);
        // Far more than could be searched before the next request is sent.
        endless.chunks = vec![chunk(&[b"a".as_slice(); 10_000]); 200_000];

        requests.send(endless).unwrap();
        requests.send(request(1, "b", 0, &[b"b"])).unwrap();
        requests.send(request(2, "a", 0, &[b"a"])).unwrap();
        requests.send(request(2, "a", 1, &[b"b", b"a"])).unwrap();

        for id in [0, 2] {
            let response = responses.blocking_recv().unwrap();
            assert_eq!(response.generation, 2);
            assert_eq!(ids(&response.hits), [id]);
        }
    }

    #[hegel::composite]
    fn bytes(tc: &TestCase, max: usize) -> Vec<u8> {
        tc.draw(vecs(sampled_from(b"abAB/_ \xff".to_vec())).max_size(max))
    }

    #[hegel::composite]
    fn search(tc: &TestCase) -> Search {
        Search {
            mode: tc.draw(sampled_from(vec![Mode::Fuzzy, Mode::Exact])),
            order: tc.draw(sampled_from(vec![Order::Rank, Order::Input])),
        }
    }

    /// Divides `labels` into chunks, some of them empty.
    #[hegel::composite]
    fn chunked(tc: &TestCase, labels: Vec<Vec<u8>>) -> Vec<Chunk> {
        let mut chunks = Vec::new();
        let mut rest = labels.as_slice();
        while !rest.is_empty() {
            let len = tc.draw(integers::<usize>().max_value(rest.len()));
            let (batch, after) = rest.split_at(len);
            chunks.push(chunk(&batch.iter().map(Vec::as_slice).collect::<Vec<_>>()));
            rest = after;
        }

        chunks
    }

    #[hegel::composite]
    fn split(tc: &TestCase) -> Split {
        Split {
            threads: tc.draw(integers().min_value(1).max_value(4)),
            block: tc.draw(integers().min_value(1).max_value(10)),
            range: tc.draw(integers().min_value(1).max_value(200)),
        }
    }

    #[hegel::test(test_cases = 1000)]
    fn merging_batch_by_batch_equals_searching_everything(tc: TestCase) {
        let search = tc.draw(search());
        let query = tc.draw(bytes(3));
        let labels = tc.draw(vecs(bytes(8)).max_size(30));
        let chunks = tc.draw(chunked(labels));

        let mut merged = Vec::new();
        let mut first_id = 0;
        for batch in &chunks {
            merge(
                &mut merged,
                search.hits(&query, first_id, std::slice::from_ref(batch)),
            );
            first_id += batch.len();
        }

        assert_eq!(merged, search.hits(&query, 0, &chunks));
    }

    /// The hits' ids, worked out from the definition: each match on its own,
    /// then one stable sort.
    fn expected(search: Search, query: &[u8], labels: &[Vec<u8>]) -> Vec<usize> {
        let mut expected: Vec<usize> = (0..labels.len())
            .filter(|&id| match search.mode {
                Mode::Fuzzy => matcher::score(query, &labels[id]).is_some(),
                Mode::Exact => matcher::exact(query, &labels[id]).is_some(),
            })
            .collect();
        if search.order == Order::Rank {
            let score = |id: usize| matcher::score(query, &labels[id]).unwrap();
            // Stable, so ties stay in input order.
            expected.sort_by(|&a, &b| score(b).total_cmp(&score(a)));
        }

        expected
    }

    #[hegel::test(test_cases = 1000)]
    fn hits_are_the_matches_in_order_however_the_search_is_split(tc: TestCase) {
        let search = tc.draw(search());
        let query = tc.draw(bytes(3));
        let labels = tc.draw(vecs(bytes(8)).max_size(60));
        let chunks = tc.draw(chunked(labels.clone()));
        let split = tc.draw(split());

        let hits = search.split_hits(&query, 0, &chunks, split, || true);

        let hits = hits.unwrap();
        assert_eq!(ids(&hits), expected(search, &query, &labels));
        assert_eq!(hits, search.hits(&query, 0, &chunks));
    }

    #[hegel::test(test_cases = 1000)]
    fn a_stopped_search_has_no_hits(tc: TestCase) {
        let search = tc.draw(search());
        let query = tc.draw(bytes(1));
        let labels = tc.draw(vecs(bytes(8)).max_size(60));
        let chunks = tc.draw(chunked(labels));
        let split = tc.draw(split());
        let stop_after = tc.draw(integers::<usize>().max_value(20));
        let mut asked = 0;

        let hits = search.split_hits(&query, 0, &chunks, split, || {
            asked += 1;
            asked <= stop_after
        });

        // How often it asks depends on how the threads share the work.
        let whole = (asked <= stop_after).then(|| search.hits(&query, 0, &chunks));
        assert_eq!(hits, whole);
    }

    #[test]
    fn a_large_search_is_the_same_on_any_number_of_threads() {
        // Enough hits for several ranges, and few enough scores for many ties.
        // The count doesn't come from `RANGE`, or a bad one could hide itself.
        let labels: Vec<Vec<u8>> = (0..80_000)
            .map(|id| format!("{}a{}", "-".repeat(id % 7), id % 1000).into_bytes())
            .collect();
        let chunks = [chunk(&labels.iter().map(Vec::as_slice).collect::<Vec<_>>())];
        let expected = expected(RANK, b"a", &labels);

        for threads in [1, 2, 4] {
            let hits = RANK.split_hits(b"a", 0, &chunks, Split::across(threads), || true);

            assert_eq!(ids(&hits.unwrap()), expected);
        }
    }
}
