//! The helper runs of one bar.
//!
//! A bar runs at most one `cockpit-helper` at a time. A tick while a run is
//! still going starts nothing, so a helper that hangs on a slow disk cannot
//! pile up. Each run gets a number, and only the result of the run the bar
//! waits for counts: an old result never replaces a newer one.

/// How long a run can take before the bar shows `metrics stuck`, in seconds.
pub const STUCK_AFTER_S: f64 = 60.0;

/// The name of the run number in the `run_command` context.
pub const RUN_KEY: &str = "run";

#[derive(Debug, Default)]
pub struct Runs {
    /// The number of the last run started.
    last: u64,
    /// The run that has not ended yet, and how long it has run, in seconds.
    running: Option<(u64, f64)>,
}

impl Runs {
    /// Start a run: its number, or None while the last run still goes.
    pub fn start(&mut self) -> Option<u64> {
        if self.running.is_some() {
            return None;
        }
        self.last += 1;
        self.running = Some((self.last, 0.0));
        Some(self.last)
    }

    /// `secs` passed. True when the bar turned stuck just now.
    pub fn tick(&mut self, secs: f64) -> bool {
        let before = self.stuck();
        if let Some((_, age)) = &mut self.running {
            *age += secs;
        }
        self.stuck() != before
    }

    /// The result of run `run` came back. True when it is the run the bar
    /// waits for: then the bar can start the next one. Any other result
    /// is old, and changes nothing.
    pub fn finish(&mut self, run: u64) -> bool {
        match self.running {
            Some((current, _)) if current == run => {
                self.running = None;
                true
            }
            _ => false,
        }
    }

    /// True when the current run has gone on for [`STUCK_AFTER_S`] or more.
    pub fn stuck(&self) -> bool {
        self.running.is_some_and(|(_, age)| age >= STUCK_AFTER_S)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_while_a_run_is_marked_starts_nothing() {
        let mut runs = Runs::default();
        assert_eq!(runs.start(), Some(1));
        for _ in 0..100 {
            runs.tick(3.0);
            assert_eq!(runs.start(), None);
        }
        assert!(runs.finish(1));
        assert_eq!(runs.start(), Some(2));
    }

    #[test]
    fn an_older_run_result_does_not_replace_a_newer_one() {
        let mut runs = Runs::default();
        assert_eq!(runs.start(), Some(1));
        assert!(runs.finish(1));
        assert_eq!(runs.start(), Some(2));
        // Run 1 again, late: not the run the bar waits for.
        assert!(!runs.finish(1));
        assert_eq!(runs.start(), None, "an old result cleared the mark");
        // A run that never started does not count either.
        assert!(!runs.finish(3));
        assert!(runs.finish(2));
        // A result comes once: the second copy is old.
        assert!(!runs.finish(2));
    }

    #[test]
    fn a_run_is_stuck_after_60_seconds_until_it_ends() {
        let mut runs = Runs::default();
        assert!(!runs.tick(3.0), "no run, nothing to be stuck on");
        runs.start();
        for _ in 0..19 {
            assert!(!runs.tick(3.0));
        }
        assert!(!runs.stuck(), "stuck after 57 s");
        assert!(runs.tick(3.0), "the 60th second turns it stuck");
        assert!(runs.stuck());
        assert!(!runs.tick(3.0), "it was stuck already");
        assert!(runs.finish(1));
        assert!(!runs.stuck());
        // The next run starts its own clock.
        runs.start();
        assert!(!runs.stuck());
    }
}
