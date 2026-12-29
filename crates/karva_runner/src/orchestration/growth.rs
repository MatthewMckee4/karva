//! Deciding when a run that started with one worker needs more.

use std::time::{Duration, Instant};

use crate::partition::WORKER_COST;

/// Watches the only worker of a run whose tests have no recorded durations.
pub(super) struct Growth {
    /// Most workers the run may use.
    limit: usize,

    /// Worker currently holding every test.
    worker_id: usize,

    spawned: Instant,

    /// Time from the spawn until the first test was ready, which a new worker repeats,
    /// and the sample being taken since.
    pace: Option<(Duration, Sample)>,

    /// Whether the worker has been asked to release tests.
    requested: bool,
}

/// Start of the period over which the pace is measured.
struct Sample {
    began: Instant,

    /// Tests finished by then.
    finished: usize,
}

impl Growth {
    pub(super) fn new(worker_id: usize, limit: usize) -> Self {
        Self {
            limit,
            worker_id,
            spawned: Instant::now(),
            pace: None,
            requested: false,
        }
    }

    pub(super) fn worker_id(&self) -> usize {
        self.worker_id
    }

    pub(super) fn limit(&self) -> usize {
        self.limit
    }

    /// Whether the worker's answer is still outstanding.
    pub(super) fn is_waiting(&self) -> bool {
        self.requested
    }

    /// Returns how many workers the run should have, once it is worth adding any.
    ///
    /// Call this from when the first test is ready. `progress` counts finished and
    /// unfinished tests, and is called only when a decision is due. After returning a
    /// count, this never returns another.
    pub(super) fn workers_needed(
        &mut self,
        now: Instant,
        progress: impl FnOnce() -> (usize, usize),
    ) -> Option<usize> {
        if self.requested {
            return None;
        }
        let Some((startup, sample)) = &mut self.pace else {
            let sample = Sample {
                began: now,
                finished: progress().0,
            };
            self.pace = Some((now.duration_since(self.spawned), sample));
            return None;
        };

        // The first tests often pay for caches that later ones reuse, and one slow test
        // says little about the others, so watch for half as long as a new worker takes
        // to start.
        // Receipt: on 14 cores, first runs of 14 small released suites were timed after
        // watching for a quarter, half and all of the startup. A quarter added workers in
        // vain to `inflect`, `installer` and `scramp`, taking up to twice as long. Half
        // did so only to `cssselect2` (73 ms), and saved up to 64 ms over waiting for all
        // of it in the four suites that need more workers.
        let elapsed = now.duration_since(sample.began);
        if elapsed < *startup / 2 {
            return None;
        }
        let (finished, unfinished) = progress();
        let tests = finished.saturating_sub(sample.finished);

        let count = |tests: usize| u32::try_from(tests).unwrap_or(u32::MAX);
        let remaining = (elapsed / count(tests.max(1))).saturating_mul(count(unfinished));
        // Too many workers cost little each, while too few can cost most of the
        // remaining time when later tests are slower than the sampled ones.
        let workers = self.limit.min(unfinished.saturating_add(1));
        let shared = *startup + WORKER_COST * count(workers) + remaining / count(workers);
        if shared >= remaining {
            // Many quick tests must not hide slow ones that follow, but a test still
            // running must count for all of its time.
            if tests > 0 {
                *sample = Sample {
                    began: now,
                    finished,
                };
            }
            return None;
        }

        tracing::debug!(
            target: "karva_runner::orchestration",
            startup_ms = startup.as_millis(),
            elapsed_ms = elapsed.as_millis(),
            tests,
            unfinished,
            remaining_ms = remaining.as_millis(),
            shared_ms = shared.as_millis(),
            "The only worker needs help"
        );
        self.requested = true;
        Some(workers)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rstest::rstest;

    use super::Growth;

    const MILLISECOND: Duration = Duration::from_millis(1);

    /// Checks every 10 ms, starting `startup` ms after the spawn, until workers are added.
    ///
    /// `finished` returns how many of the tests are done after some milliseconds. Returns
    /// when workers were added, in milliseconds after startup, and how many there should be.
    fn grow(startup: u32, tests: u32, finished: impl Fn(u32) -> u32) -> Option<(u32, usize)> {
        let mut growth = Growth::new(0, 8);
        let began = growth.spawned + startup * MILLISECOND;
        (0..200)
            .map(|check| check * 10)
            .take_while(|&elapsed| finished(elapsed) < tests)
            .find_map(|elapsed| {
                let done = finished(elapsed);
                growth
                    .workers_needed(began + elapsed * MILLISECOND, || {
                        (done as usize, (tests - done) as usize)
                    })
                    .map(|workers| (elapsed, workers))
            })
    }

    #[test]
    fn quick_suites_keep_one_worker() {
        assert_eq!(grow(80, 100, |elapsed| elapsed), None);
    }

    #[rstest]
    #[case::many_tests(100, 40, 8)]
    #[case::fewer_tests_than_workers(3, 60, 4)]
    #[case::two_tests(2, 90, 3)]
    fn slow_suites_add_workers(#[case] tests: u32, #[case] after: u32, #[case] workers: usize) {
        assert_eq!(
            grow(80, tests, |elapsed| elapsed / 1_000),
            Some((after, workers))
        );
    }

    #[test]
    fn one_slow_test_does_not_speak_for_the_rest() {
        // The first test takes 30 ms and the others 0.2 ms each.
        let finished = |elapsed: u32| elapsed.saturating_sub(30) * 5;

        assert_eq!(grow(80, 100, finished), None);
    }

    #[test]
    fn slow_tests_after_many_quick_ones_are_noticed() {
        // 90 tests take 1 ms each, then 10 take 100 ms each.
        let finished = |elapsed: u32| elapsed.min(90) + elapsed.saturating_sub(90) / 100;

        let (elapsed, _) = grow(80, 100, finished).expect("slow tests should be noticed");

        assert!(elapsed <= 250, "added workers after {elapsed} ms");
    }

    #[rstest]
    #[case::short(80, true)]
    #[case::outweighing_the_tests(1_000, false)]
    fn startup_is_weighed_against_the_tests(#[case] startup: u32, #[case] adds: bool) {
        assert_eq!(grow(startup, 100, |elapsed| elapsed / 8).is_some(), adds);
    }

    #[test]
    fn workers_are_added_once() {
        let mut growth = Growth::new(0, 8);
        let mut check = |elapsed: u32| {
            growth.workers_needed(growth.spawned + elapsed * MILLISECOND, || (0, 1_000))
        };

        assert_eq!(check(100), None);
        assert_eq!(check(200), Some(8));
        assert_eq!(check(1_000), None);
    }
}
