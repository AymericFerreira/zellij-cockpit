//! The helper runs of one bar.
//!
//! A bar runs at most one `cockpit-helper` at a time. A tick while a run is
//! still going starts nothing, so a helper that hangs on a slow disk cannot
//! pile up. Each run gets a number, and only the result of the run the bar
//! waits for counts: an old result never replaces a newer one.

/// How long the bar goes without a good result before it shows
/// `metrics stuck`, in seconds, at least. A long interval makes it longer:
/// see [`Runs::stuck_after`].
pub const STUCK_AFTER_S: f64 = 60.0;

/// The name of the run number in the `run_command` context.
pub const RUN_KEY: &str = "run";

#[derive(Debug, Default)]
pub struct Runs {
    /// The number of the last run started.
    last: u64,
    /// The run that has not ended yet.
    running: Option<u64>,
    /// Seconds since the last good result, or since the first tick.
    since_good: f64,
    /// Seconds between two ticks.
    interval: f64,
}

impl Runs {
    /// The bar ticks every `interval` seconds.
    pub fn new(interval: f64) -> Self {
        Self {
            interval,
            ..Self::default()
        }
    }

    /// The seconds without a good result that make the bar stuck: 60, or
    /// 3 ticks when the bar ticks less often. Each tick adds a whole
    /// interval, so a limit under one interval would be reached at every
    /// tick, even when the helper works.
    pub fn stuck_after(&self) -> f64 {
        STUCK_AFTER_S.max(3.0 * self.interval)
    }

    /// Start a run: its number, or None while the last run still goes.
    pub fn start(&mut self) -> Option<u64> {
        if self.running.is_some() {
            return None;
        }
        self.last += 1;
        self.running = Some(self.last);
        Some(self.last)
    }

    /// `secs` passed. True when the bar turned stuck just now.
    pub fn tick(&mut self, secs: f64) -> bool {
        let before = self.stuck();
        self.since_good += secs;
        self.stuck() != before
    }

    /// The result of run `run` came back, `good` when it had metrics. True
    /// when it is the run the bar waits for: then the bar can start the next
    /// one. Any other result is old, and changes nothing. A run that ended
    /// without metrics ends, but the bar still counts the time.
    pub fn finish(&mut self, run: u64, good: bool) -> bool {
        if self.running != Some(run) {
            return false;
        }
        self.running = None;
        if good {
            self.since_good = 0.0;
        }
        true
    }

    /// True when no good result came for [`Runs::stuck_after`] or more.
    pub fn stuck(&self) -> bool {
        self.since_good >= self.stuck_after()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_while_a_run_is_marked_starts_nothing() {
        let mut runs = Runs::new(3.0);
        assert_eq!(runs.start(), Some(1));
        for _ in 0..100 {
            runs.tick(3.0);
            assert_eq!(runs.start(), None);
        }
        assert!(runs.finish(1, true));
        assert_eq!(runs.start(), Some(2));
    }

    #[test]
    fn an_older_run_result_does_not_replace_a_newer_one() {
        let mut runs = Runs::new(3.0);
        assert_eq!(runs.start(), Some(1));
        assert!(runs.finish(1, true));
        assert_eq!(runs.start(), Some(2));
        // Run 1 again, late: not the run the bar waits for.
        assert!(!runs.finish(1, true));
        assert_eq!(runs.start(), None, "an old result cleared the mark");
        // A run that never started does not count either.
        assert!(!runs.finish(3, true));
        assert!(runs.finish(2, true));
        // A result comes once: the second copy is old.
        assert!(!runs.finish(2, true));
    }

    #[test]
    fn a_run_is_stuck_after_60_seconds_until_it_ends() {
        let mut runs = Runs::new(3.0);
        runs.start();
        for _ in 0..19 {
            assert!(!runs.tick(3.0));
        }
        assert!(!runs.stuck(), "stuck after 57 s");
        assert!(runs.tick(3.0), "the 60th second turns it stuck");
        assert!(runs.stuck());
        assert!(!runs.tick(3.0), "it was stuck already");
        assert!(runs.finish(1, true));
        assert!(!runs.stuck());
        // The next run starts with a clean clock.
        runs.start();
        assert!(!runs.tick(3.0));
    }

    #[test]
    fn runs_that_end_empty_turn_the_bar_stuck_after_60_seconds() {
        let mut runs = Runs::new(3.0);
        let mut seconds = 0;
        let mut stuck_at = None;
        // A helper that ends itself after 21 s with no output, run after run.
        while seconds < 90 {
            let run = runs.start().expect("the last run ended");
            for _ in 0..7 {
                seconds += 3;
                if runs.tick(3.0) {
                    stuck_at.get_or_insert(seconds);
                }
            }
            assert!(runs.finish(run, false));
        }
        assert_eq!(stuck_at, Some(60));
        assert!(runs.stuck());
        // A good result clears it.
        let run = runs.start().unwrap();
        assert!(runs.finish(run, true));
        assert!(!runs.stuck());
    }

    #[test]
    fn a_long_interval_makes_the_stuck_limit_longer() {
        let mut runs = Runs::new(60.0);
        assert_eq!(runs.stuck_after(), 180.0);
        // Three good runs in a row, one per tick: never stuck.
        for _ in 0..3 {
            let run = runs.start().unwrap();
            assert!(!runs.tick(60.0));
            assert!(runs.finish(run, true));
            assert!(!runs.stuck());
        }
        // No good result for 3 intervals: stuck.
        let run = runs.start().unwrap();
        assert!(!runs.tick(60.0));
        assert!(runs.finish(run, false));
        runs.start().unwrap();
        assert!(!runs.tick(60.0));
        assert!(runs.tick(60.0), "not stuck after 3 intervals");
        // A short interval keeps the 60 s floor.
        assert_eq!(Runs::new(1.0).stuck_after(), STUCK_AFTER_S);
    }
}
