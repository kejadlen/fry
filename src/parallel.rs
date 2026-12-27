//! Splitting work across threads, with a way to stop it early.

use std::panic;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::thread;

/// Runs `job` for each index below `jobs` on up to `threads` threads, counting
/// the calling one, and returns the results in index order.
///
/// Each thread takes the next job when it finishes its last, so a slow core or
/// a costly job doesn't hold up the rest. With one job or one thread, no
/// threads are started.
///
/// The calling thread asks `keep_going` before each job it takes. Once that
/// returns false, every thread stops after the job it is on, and the result is
/// `None`.
///
/// # Panics
///
/// If a job panics, so does this, once the other threads are done.
pub(crate) fn map<T: Send>(
    threads: usize,
    jobs: usize,
    job: impl Fn(usize) -> T + Sync,
    mut keep_going: impl FnMut() -> bool,
) -> Option<Vec<T>> {
    let next = AtomicUsize::new(0);
    let stopped = AtomicBool::new(false);
    // Relaxed, because neither guards other memory. Joining the threads is what
    // hands over their results.
    let take = || {
        let index = next.fetch_add(1, Ordering::Relaxed);
        (index < jobs && !stopped.load(Ordering::Relaxed)).then_some(index)
    };
    let help = || {
        let mut done = Vec::new();
        while let Some(index) = take() {
            done.push((index, job(index)));
        }
        done
    };

    let mut done = thread::scope(|scope| {
        // If the system won't start a thread, the others do its share.
        let helpers: Vec<_> = (1..threads.min(jobs))
            .filter_map(|_| thread::Builder::new().spawn_scoped(scope, help).ok())
            .collect();

        let mut done = Vec::new();
        while let Some(index) = take() {
            if !keep_going() {
                stopped.store(true, Ordering::Relaxed);
                break;
            }
            done.push((index, job(index)));
        }
        for helper in helpers {
            done.extend(helper.join().unwrap_or_else(|p| panic::resume_unwind(p)));
        }
        done
    });
    if stopped.into_inner() {
        return None;
    }
    done.sort_unstable_by_key(|&(index, _)| index);

    Some(done.into_iter().map(|(_, result)| result).collect())
}

#[cfg(test)]
mod tests {
    use std::panic::AssertUnwindSafe;
    use std::sync::Barrier;

    use hegel::TestCase;
    use hegel::generators::integers;

    use super::*;

    #[hegel::test]
    fn results_are_in_index_order(tc: TestCase) {
        let threads = tc.draw(integers::<usize>().max_value(5));
        let jobs = tc.draw(integers::<usize>().max_value(20));

        let results = map(threads, jobs, |index| index * 2, || true);

        assert_eq!(results, Some((0..jobs).map(|index| index * 2).collect()));
    }

    #[test]
    fn jobs_run_at_the_same_time() {
        // Finishes only if each job has a thread of its own.
        let barrier = Barrier::new(3);

        let results = map(3, 3, |_| barrier.wait().is_leader(), || true).unwrap();

        assert_eq!(results.iter().filter(|&&leader| leader).count(), 1);
    }

    #[test]
    fn one_thread_is_the_calling_one() {
        let here = thread::current().id();

        for (threads, jobs) in [(0, 3), (1, 3), (4, 1)] {
            let ids = map(threads, jobs, |_| thread::current().id(), || true).unwrap();
            assert_eq!(ids, vec![here; jobs]);
        }
    }

    #[test]
    fn stopping_leaves_the_remaining_jobs() {
        for threads in [1, 3] {
            let ran = AtomicUsize::new(0);
            let mut asked = 0;

            let results = map(
                threads,
                usize::MAX / 2,
                |_| ran.fetch_add(1, Ordering::Relaxed),
                || {
                    asked += 1;
                    asked < 3
                },
            );

            // Running every job would take centuries.
            assert_eq!(results, None);
            assert!(ran.into_inner() >= 2);
        }
    }

    #[test]
    fn a_panic_in_any_thread_reaches_the_caller() {
        let here = thread::current().id();

        for panics_here in [true, false] {
            let barrier = Barrier::new(2);
            let result = panic::catch_unwind(AssertUnwindSafe(|| {
                map(
                    2,
                    2,
                    |_| {
                        // Gives each thread one job.
                        barrier.wait();
                        if (thread::current().id() == here) == panics_here {
                            panic::resume_unwind(Box::new("job"));
                        }
                    },
                    || true,
                )
            }));

            let payload = result.unwrap_err();
            assert_eq!(payload.downcast_ref(), Some(&"job"));
        }
    }
}
