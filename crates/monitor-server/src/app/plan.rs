//! Turns changes to `plan.md` and `progress.md` into a fresh task lane.
//!
//! A change starts a quiet period; the files are re-read only once nothing has
//! changed for `DEBOUNCE_MS`, so an editor saving in several steps costs one parse.

use monitor_core::lane::{build_lane, LaneSlice};
use monitor_core::parse_progress;
use monitor_core::plan::parse_plan;

use std::sync::Arc;
use std::time::Duration;

use crate::app::state::StateHandle;
use crate::ports::{Clock, PlanSource};

pub const DEBOUNCE_MS: u64 = 300;

pub struct PlanFeed<S: PlanSource> {
    source: S,
    /// When the latest change was seen, while one is waiting to be read.
    pending_since: Option<u64>,
    last: Option<Vec<LaneSlice>>,
}

impl<S: PlanSource> PlanFeed<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            pending_since: None,
            last: None,
        }
    }

    /// `Some(lane)` when a quiet period has ended and the lane differs from the
    /// last one reported (the first read always reports). No `plan.md` gives an
    /// empty lane, never an error.
    pub fn step(&mut self, now_ms: u64) -> Option<Vec<LaneSlice>> {
        if self.source.changed() {
            self.pending_since = Some(now_ms);
        }
        let since = self.pending_since?;
        if now_ms.saturating_sub(since) < DEBOUNCE_MS {
            return None;
        }
        self.pending_since = None;
        let text = self.source.read();
        let lane = build_lane(
            &parse_plan(text.plan.as_deref().unwrap_or("")),
            &parse_progress(text.progress.as_deref().unwrap_or("")),
        );
        if self.last.as_ref() == Some(&lane) {
            return None;
        }
        self.last = Some(lane.clone());
        Some(lane)
    }
}

/// Polls the source every `period` and publishes each new lane to the state.
pub fn spawn_plan_feed<S: PlanSource + 'static>(
    state: StateHandle,
    source: S,
    clock: Arc<dyn Clock>,
    period: Duration,
) {
    tokio::spawn(async move {
        let mut feed = PlanFeed::new(source);
        let mut every = tokio::time::interval(period);
        loop {
            every.tick().await;
            let now = clock.now_ms();
            // Looking at and reading the files blocks, so it stays off the async workers.
            let Ok((back, lane)) = tokio::task::spawn_blocking(move || {
                let lane = feed.step(now);
                (feed, lane)
            })
            .await
            else {
                return;
            };
            feed = back;
            if let Some(lane) = lane {
                state.lane(lane).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::spawn_state;
    use crate::ports::fake::MemPlan;
    use proptest::prelude::*;

    const PLAN: &str = "| Task id | Slice | Name |\n|---|---|---|\n| T1 | S1 One | Alpha |\n| T2 | S1 One | Beta |\n";
    const P1: &str = "| T1 | building | 1 | x |\n";
    const P2: &str = "| T1 | done | 2 | x |\n| T2 | building | 1 | y |\n";

    fn lane_of(plan: Option<&str>, progress: Option<&str>) -> Vec<LaneSlice> {
        build_lane(
            &parse_plan(plan.unwrap_or("")),
            &parse_progress(progress.unwrap_or("")),
        )
    }

    #[test]
    fn nothing_is_read_until_the_quiet_period_ends() {
        let src = MemPlan::default();
        src.set(Some(PLAN), Some(P1));
        let mut feed = PlanFeed::new(src.clone());
        assert_eq!(feed.step(0), None);
        assert_eq!(feed.step(DEBOUNCE_MS - 1), None);
        assert_eq!(src.reads(), 0);
        assert_eq!(feed.step(DEBOUNCE_MS), Some(lane_of(Some(PLAN), Some(P1))));
        assert_eq!(src.reads(), 1);
        assert_eq!(feed.step(10 * DEBOUNCE_MS), None, "no change, no read");
        assert_eq!(src.reads(), 1);
    }

    #[test]
    fn a_progress_change_updates_the_lane_and_each_new_change_restarts_the_wait() {
        let src = MemPlan::default();
        src.set(Some(PLAN), Some(P1));
        let mut feed = PlanFeed::new(src.clone());
        feed.step(0);
        feed.step(DEBOUNCE_MS).unwrap();
        src.set(Some(PLAN), Some(P2));
        assert_eq!(feed.step(1_000), None);
        src.set(Some(PLAN), Some(P1));
        src.set(Some(PLAN), Some(P2));
        assert_eq!(feed.step(1_000 + DEBOUNCE_MS - 1), None);
        let lane = feed.step(1_000 + 2 * DEBOUNCE_MS).expect("a new lane");
        assert_eq!(lane, lane_of(Some(PLAN), Some(P2)));
        assert_eq!(lane[0].tasks[0].state_text, "done");
    }

    #[test]
    fn no_plan_file_is_an_empty_lane_not_an_error() {
        let src = MemPlan::default();
        src.set(None, Some(P1));
        let mut feed = PlanFeed::new(src);
        feed.step(0);
        assert_eq!(feed.step(DEBOUNCE_MS), Some(vec![]));
    }

    #[test]
    fn an_edit_that_leaves_the_lane_unchanged_reports_nothing() {
        let src = MemPlan::default();
        src.set(Some(PLAN), Some(P1));
        let mut feed = PlanFeed::new(src.clone());
        feed.step(0);
        feed.step(DEBOUNCE_MS).unwrap();
        src.set(Some(PLAN), Some(P1));
        feed.step(1_000);
        assert_eq!(feed.step(2_000), None);
        assert_eq!(src.reads(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_sees_the_lane_follow_a_progress_change_without_reconnecting() {
        struct Paused(tokio::time::Instant);
        impl Clock for Paused {
            fn now_ms(&self) -> u64 {
                u64::try_from(self.0.elapsed().as_millis()).unwrap()
            }
            fn monotonic_ms(&self) -> u64 {
                self.now_ms()
            }
            fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate> {
                None
            }
        }
        let src = MemPlan::default();
        src.set(Some(PLAN), Some(P1));
        let state = spawn_state(30_000);
        let clock = Arc::new(Paused(tokio::time::Instant::now()));
        spawn_plan_feed(
            state.clone(),
            src.clone(),
            clock,
            Duration::from_millis(100),
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut sub = state.subscribe().await.unwrap();
        assert_eq!(sub.snapshot.lane, lane_of(Some(PLAN), Some(P1)));
        src.set(Some(PLAN), Some(P2));
        let d = tokio::time::timeout(Duration::from_secs(2), sub.rx.recv())
            .await
            .expect("a delta within the debounce")
            .unwrap();
        let monitor_core::Event::Lane(l) = &*d.event else {
            panic!("expected a lane delta, got {:?}", d.event)
        };
        assert_eq!(l[0].tasks[0].state_text, "done");
    }

    /// Notes the thread of every call, so a test can see where the blocking work ran.
    #[derive(Clone, Default)]
    struct Threads(Arc<std::sync::Mutex<Vec<(&'static str, std::thread::ThreadId)>>>);

    impl Threads {
        fn note(&self, call: &'static str) {
            let id = std::thread::current().id();
            self.0.lock().unwrap().push((call, id));
        }
    }

    impl PlanSource for Threads {
        fn changed(&mut self) -> bool {
            self.note("changed");
            // One change, then quiet, so a read follows.
            self.0.lock().unwrap().len() == 1
        }

        fn read(&mut self) -> crate::ports::PlanText {
            self.note("read");
            crate::ports::PlanText::default()
        }
    }

    // A current-thread runtime: the test's thread is the only async worker.
    #[tokio::test]
    async fn the_source_is_never_called_on_the_async_runtime() {
        let src = Threads::default();
        let clock = Arc::new(crate::adapters::clock::SystemClock);
        spawn_plan_feed(
            spawn_state(30_000),
            src.clone(),
            clock,
            Duration::from_millis(50),
        );
        let read_seen = || src.0.lock().unwrap().iter().any(|(c, _)| *c == "read");
        for _ in 0..200 {
            if read_seen() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(read_seen(), "the source was never read");
        let here = std::thread::current().id();
        for (call, id) in src.0.lock().unwrap().iter() {
            assert_ne!(*id, here, "{call} ran on the async runtime");
        }
    }

    proptest! {
        #[test]
        fn n_rapid_changes_give_between_one_and_n_reads_and_the_final_lane_is_a_parse_of_the_final_files(
            steps in prop::collection::vec((0u64..(2 * DEBOUNCE_MS), 0usize..3, any::<bool>()), 0..40),
        ) {
            let plans = [Some(PLAN), None, Some("| Task id | Slice |\n|---|---|\n| T9 | S9 | \n")];
            let progs = [Some(P1), Some(P2), None];
            let src = MemPlan::default();
            let mut feed = PlanFeed::new(src.clone());
            let mut now = 0;
            let mut shown: Option<Vec<LaneSlice>> = None;
            let mut changes = 1; // the first call always reports a change
            let mut files = (None, None);
            for (dt, pick, edit) in steps {
                now += dt;
                if edit {
                    files = (plans[pick], progs[pick]);
                    src.set(files.0, files.1);
                    changes += 1;
                }
                if let Some(l) = feed.step(now) { shown = Some(l); }
            }
            // Quiet for longer than the debounce: the final files must be shown.
            for _ in 0..2 {
                now += 2 * DEBOUNCE_MS;
                if let Some(l) = feed.step(now) { shown = Some(l); }
            }
            prop_assert!(src.reads() >= 1 && src.reads() <= changes, "{} reads for {changes} changes", src.reads());
            prop_assert_eq!(shown.unwrap(), lane_of(files.0, files.1));
        }
    }
}
