//! Which panes are running a shell command, from zellij's own pane state.
//!
//! zellij 0.46 tracks the command in each pane (`command_state`) and tells
//! plugins when one starts or finishes. This module decides which of those
//! the bar marks. The plugin feeds it plain data, so it is tested natively.

use std::collections::{BTreeMap, BTreeSet};

/// A command must still run at this many refreshes before it is drawn, so
/// short commands never make the bar blink. It also gives a coding agent the
/// time to report its state, so starting one never flashes the marker.
pub const SHOW_AFTER_TICKS: u8 = 2;

/// What the plugin reads from zellij about one terminal pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PaneRun {
    /// zellij sees a command running in the pane.
    pub running: bool,
    /// zellij remembers a program in this pane that reports its state.
    pub remembered: bool,
    /// A status record changed after the running command started.
    pub reported_since_start: bool,
}

impl PaneRun {
    /// Build it from zellij's fields:
    /// - `running`: `command_state.phase` is Running.
    /// - `started_ms`: `command_state.running.started_ms`.
    /// - `remembered`: `attention.remembered` is set. zellij keeps it while the
    ///   program in the pane reports its state, and drops it when it exits.
    /// - `reported_ms`: the `updated_ms` of each `program_status` record.
    pub fn new(
        running: bool,
        started_ms: Option<u64>,
        remembered: bool,
        reported_ms: impl IntoIterator<Item = u64>,
    ) -> PaneRun {
        PaneRun {
            running,
            remembered,
            reported_since_start: started_ms
                .is_some_and(|started| reported_ms.into_iter().any(|at| at > started)),
        }
    }

    /// The running command is a coding agent, which reports its own state.
    ///
    /// Either zellij remembers a reporter in the pane, or a status record
    /// changed after the command started: then the command (or what it
    /// started) is what reports. The second rule still holds after
    /// `zellij action mark-pane-seen`, which drops `remembered` from an idle
    /// agent. Records left behind by an agent that exited are older than the
    /// next command, so that command still gets its marker.
    pub fn agent(&self) -> bool {
        self.remembered || self.reported_since_start
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    run: PaneRun,
    /// Refreshes this command has survived, up to `SHOW_AFTER_TICKS`.
    ticks: u8,
}

impl Entry {
    fn busy(&self) -> bool {
        self.run.running && !self.run.agent() && self.ticks >= SHOW_AFTER_TICKS
    }
}

/// Every terminal pane zellij has told us about.
#[derive(Default, Debug)]
pub struct Tracker {
    panes: BTreeMap<u32, Entry>,
}

impl Tracker {
    /// The full picture, from a pane update. Panes not listed are gone.
    /// Returns whether the drawn bar has to change.
    pub fn sync(&mut self, panes: impl IntoIterator<Item = (u32, PaneRun)>) -> bool {
        self.changes(|tracker| {
            let old = std::mem::take(&mut tracker.panes);
            for (pane, run) in panes {
                // A command that was already running keeps its count.
                let ticks = match old.get(&pane) {
                    Some(e) if e.run.running && run.running => e.ticks,
                    _ => 0,
                };
                tracker.panes.insert(pane, Entry { run, ticks });
            }
        })
    }

    /// zellij says a command started in `pane`.
    ///
    /// zellij finds commands by polling the pane's process, so an agent can
    /// report before zellij sees it start. So `remembered` from the last pane
    /// update stays: zellij clears it when a reporter exits, and that sends a
    /// pane update of its own. Any other report came before this command.
    pub fn started(&mut self, pane: u32) -> bool {
        self.changes(|tracker| {
            let remembered = tracker.panes.get(&pane).is_some_and(|e| e.run.remembered);
            tracker.panes.insert(
                pane,
                Entry {
                    run: PaneRun {
                        running: true,
                        remembered,
                        reported_since_start: false,
                    },
                    ticks: 0,
                },
            );
        })
    }

    /// zellij says the command in `pane` finished.
    pub fn finished(&mut self, pane: u32) -> bool {
        self.changes(|tracker| {
            if let Some(entry) = tracker.panes.get_mut(&pane) {
                entry.run.running = false;
                entry.ticks = 0;
            }
        })
    }

    /// One refresh went by.
    pub fn tick(&mut self) -> bool {
        self.changes(|tracker| {
            for entry in tracker.panes.values_mut() {
                if entry.run.running {
                    entry.ticks = (entry.ticks + 1).min(SHOW_AFTER_TICKS);
                }
            }
        })
    }

    /// Is a shell command running in any pane of this tab?
    pub fn tab_is_busy(&self, tab: usize, pane_to_tab: &BTreeMap<u32, usize>) -> bool {
        self.panes
            .iter()
            .any(|(pane, e)| e.busy() && pane_to_tab.get(pane) == Some(&tab))
    }

    fn busy_panes(&self) -> BTreeSet<u32> {
        self.panes
            .iter()
            .filter(|(_, e)| e.busy())
            .map(|(pane, _)| *pane)
            .collect()
    }

    /// Run `change`, and say whether the set of busy panes moved.
    fn changes(&mut self, change: impl FnOnce(&mut Tracker)) -> bool {
        let before = self.busy_panes();
        change(self);
        before != self.busy_panes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHELL: PaneRun = PaneRun {
        running: true,
        remembered: false,
        reported_since_start: false,
    };
    const AGENT: PaneRun = PaneRun {
        running: true,
        remembered: true,
        reported_since_start: false,
    };
    const IDLE: PaneRun = PaneRun {
        running: false,
        remembered: false,
        reported_since_start: false,
    };

    fn busy(tracker: &Tracker) -> Vec<u32> {
        tracker.busy_panes().into_iter().collect()
    }

    #[test]
    fn a_command_shows_after_two_refreshes() {
        let mut t = Tracker::default();
        assert!(!t.started(7));
        assert!(!t.tick());
        assert!(busy(&t).is_empty(), "one refresh is not enough");
        assert!(t.tick(), "the second refresh draws it");
        assert_eq!(busy(&t), vec![7]);
        assert!(t.finished(7), "finishing has to repaint");
        assert!(busy(&t).is_empty());
    }

    #[test]
    fn a_short_command_never_shows() {
        let mut t = Tracker::default();
        t.started(7);
        t.tick();
        assert!(!t.finished(7));
        assert!(!t.tick());
        assert!(busy(&t).is_empty());
    }

    #[test]
    fn an_agent_never_shows() {
        let mut t = Tracker::default();
        t.started(7);
        t.tick();
        // The agent reported, and zellij sent a pane update.
        t.sync([(7, AGENT)]);
        t.tick();
        t.tick();
        assert!(busy(&t).is_empty());
    }

    #[test]
    fn an_agent_that_reports_before_zellij_sees_it_start_never_shows() {
        let mut t = Tracker::default();
        // The agent's first report: zellij remembers it, before its process
        // poll notices the command.
        t.sync([(7, AGENT)]);
        t.started(7);
        t.tick();
        t.tick();
        assert!(busy(&t).is_empty());
    }

    #[test]
    fn a_command_after_an_agent_exits_shows() {
        let mut t = Tracker::default();
        t.sync([(7, AGENT)]);
        // The agent exits and zellij forgets it, then a plain command starts.
        t.finished(7);
        t.sync([(7, IDLE)]);
        t.started(7);
        t.tick();
        t.tick();
        assert_eq!(busy(&t), vec![7]);
    }

    #[test]
    fn a_pane_update_keeps_the_count_of_a_running_command() {
        let mut t = Tracker::default();
        t.started(7);
        t.tick();
        t.sync([(7, SHELL), (8, IDLE)]);
        assert!(t.tick(), "still on its second refresh");
        assert_eq!(busy(&t), vec![7]);
        // A running command seen for the first time in an update starts at 0.
        t.sync([(7, SHELL), (8, SHELL)]);
        assert_eq!(busy(&t), vec![7]);
        t.tick();
        t.tick();
        assert_eq!(busy(&t), vec![7, 8]);
    }

    #[test]
    fn a_closed_pane_drops_its_marker() {
        let mut t = Tracker::default();
        t.started(7);
        t.tick();
        t.tick();
        assert!(t.sync([(8, IDLE)]));
        assert!(busy(&t).is_empty());
    }

    #[test]
    fn tabs_are_busy_through_their_panes() {
        let mut t = Tracker::default();
        t.started(7);
        t.tick();
        t.tick();
        let pane_to_tab = BTreeMap::from([(7, 0), (8, 1)]);
        assert!(t.tab_is_busy(0, &pane_to_tab));
        assert!(!t.tab_is_busy(1, &pane_to_tab));
    }

    #[test]
    fn who_counts_as_an_agent() {
        // zellij remembers a reporter.
        assert!(PaneRun::new(true, Some(1_000), true, []).agent());
        // A record changed after the command started: what runs reports.
        assert!(PaneRun::new(true, Some(1_000), false, [500, 1_001]).agent());
        // Only records from before it, or from the same millisecond: an agent
        // ran here and exited.
        assert!(!PaneRun::new(true, Some(1_000), false, [500, 1_000]).agent());
        // A plain shell command.
        assert!(!PaneRun::new(true, Some(1_000), false, []).agent());
        // No start time: only `remembered` can say.
        assert!(!PaneRun::new(true, None, false, [5_000]).agent());
    }
}
