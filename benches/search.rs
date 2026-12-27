//! Times the search worker on path-like records, from sending a request to
//! receiving its response. `just bench` runs it.

#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects)]

use std::thread;
use std::time::Duration;
use std::time::Instant;

use fry::candidate::Candidate;
use fry::candidate::Chunk;
use fry::search::Request;
use fry::search::Response;
use fry::search::Search;
use tokio::sync::mpsc;

const RUNS: usize = 5;
/// Batches vary this much when a producer is fast at times and slow at others.
const CHUNK_SIZES: [usize; 6] = [1, 40_000, 300, 7, 12_000, 2_500];
/// One record in this many matches [`RARE`].
const RARE_EVERY: usize = 50_000;
const RARE: &str = "zebra";
const BROAD: [&str; 3] = ["c", "co", "component"];
/// How long to rest before a search, as between a user's keys. Cores slow down
/// when idle and take tens of milliseconds to speed up again, so a search after
/// a pause takes longer than one that follows another.
const PAUSE: Duration = Duration::from_millis(400);
/// How far into a search the next key arrives.
const NEXT_KEY: Duration = Duration::from_millis(50);

fn main() {
    let cores = thread::available_parallelism().unwrap();
    println!("median of {RUNS} runs, {cores} cores");

    let mut bench = Bench::start();
    for records in [500_000, 2_000_000] {
        let chunks = chunks(records);
        println!("\n{records} records");

        let (time, hits) = median(|| {
            thread::sleep(PAUSE);
            let start = Instant::now();
            bench.send(BROAD[0], &chunks);
            let hits = bench.receive().hits.len();
            (start.elapsed(), hits)
        });
        let name = format!("{}, after {PAUSE:?} idle", BROAD[0]);
        println!("  {name:<28} {time:>8.1?}  {hits} hits");

        for query in BROAD.into_iter().chain([RARE]) {
            let (time, hits) = median(|| {
                let start = Instant::now();
                bench.send(query, &chunks);
                let hits = bench.receive().hits.len();
                (start.elapsed(), hits)
            });
            println!("  {query:<28} {time:>8.1?}  {hits} hits");
        }

        let (time, hits) = median(|| {
            bench.send("component", &chunks);
            thread::sleep(NEXT_KEY);
            let start = Instant::now();
            bench.send(RARE, &chunks);
            let hits = bench.receive().hits.len();
            (start.elapsed(), hits)
        });
        let name = format!("{RARE}, {NEXT_KEY:?} into component");
        println!("  {name:<28} {time:>8.1?}  {hits} hits");
    }
}

/// The run with the median time.
fn median(run: impl FnMut() -> (Duration, usize)) -> (Duration, usize) {
    let mut runs: Vec<_> = std::iter::repeat_with(run).take(RUNS).collect();
    runs.sort_unstable();
    runs.into_iter().nth(RUNS / 2).unwrap()
}

fn chunks(records: usize) -> Vec<Chunk> {
    let mut labels = (0..records).map(label);
    CHUNK_SIZES
        .into_iter()
        .cycle()
        .map(|size| {
            labels
                .by_ref()
                .take(size)
                .map(|label| Candidate::parse(label.into_bytes(), false))
                .collect::<Chunk>()
        })
        .take_while(|chunk| !chunk.is_empty())
        .collect()
}

fn label(id: usize) -> String {
    let (module, component, file) = (id % 97, id % 1009, id % 211);
    let name = if id.is_multiple_of(RARE_EVERY) {
        RARE
    } else {
        "file"
    };

    format!(
        "/Users/someone/Library/Caches/module{module}/node_modules/component_{component}/dist/{name}{file}.js"
    )
}

struct Bench {
    requests: mpsc::UnboundedSender<Request>,
    responses: mpsc::UnboundedReceiver<Response>,
    generation: u64,
}

impl Bench {
    fn start() -> Self {
        let (requests, responses) = Search::default().spawn();
        Self {
            requests,
            responses,
            generation: 0,
        }
    }

    /// Sends a search that supersedes the last one.
    fn send(&mut self, query: &str, chunks: &[Chunk]) {
        self.generation += 1;
        let request = Request {
            generation: self.generation,
            query: query.into(),
            first_id: 0,
            chunks: chunks.to_vec(),
        };
        self.requests.send(request).unwrap();
    }

    /// The last search's response. As in `app`, older ones are dropped.
    fn receive(&mut self) -> Response {
        loop {
            let response = self.responses.blocking_recv().unwrap();
            if response.generation == self.generation {
                return response;
            }
        }
    }
}
