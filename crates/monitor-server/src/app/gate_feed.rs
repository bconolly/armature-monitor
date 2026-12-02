//! Tells the state what the gate says, by re-reading the plan and the marker on a timer.
//!
//! The feed is given a read-only closure, not the approval service, so nothing it holds can
//! approve, and nothing it reports comes from a transcript or a hook.

use std::time::Duration;

use monitor_core::gate::GateState;

use crate::app::state::StateHandle;

/// How often the disk is re-read. The files are tiny and the read is on a blocking thread.
pub const GATE_POLL: Duration = Duration::from_secs(1);

/// Remembers the last report so only a change is pushed.
#[derive(Default)]
pub struct GateFeed {
    last: Option<GateState>,
}

impl GateFeed {
    /// `Some(state)` when `now` differs from the last report; the first read always reports.
    pub fn step(&mut self, now: GateState) -> Option<GateState> {
        if self.last == Some(now) {
            return None;
        }
        self.last = Some(now);
        Some(now)
    }
}

pub fn spawn_gate_feed<F>(state: StateHandle, read: F, period: Duration)
where
    F: Fn() -> GateState + Send + Sync + Clone + 'static,
{
    tokio::spawn(async move {
        let mut feed = GateFeed::default();
        let mut every = tokio::time::interval(period);
        loop {
            every.tick().await;
            let read = read.clone();
            // A failed join (panic in the read) leaves the last report standing.
            let Ok(now) = tokio::task::spawn_blocking(read).await else {
                continue;
            };
            if let Some(g) = feed.step(now) {
                state.gate(g).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::spawn_state;
    use monitor_core::gate::ApprovalDate;
    use monitor_core::Event;
    use proptest::prelude::*;
    use std::sync::{Arc, Mutex};

    fn approved() -> GateState {
        GateState::Approved {
            date: ApprovalDate::new(2, 12, 2026).unwrap(),
        }
    }

    #[test]
    fn only_a_change_is_reported() {
        let mut f = GateFeed::default();
        assert_eq!(f.step(GateState::Hidden), Some(GateState::Hidden));
        assert_eq!(f.step(GateState::Hidden), None);
        assert_eq!(f.step(GateState::PlanChanged), Some(GateState::PlanChanged));
        assert_eq!(f.step(GateState::PlanChanged), None);
        assert_eq!(f.step(approved()), Some(approved()));
    }

    fn any_state() -> impl Strategy<Value = GateState> {
        prop_oneof![
            Just(GateState::Hidden),
            Just(GateState::ReviewAndApprove),
            Just(GateState::PlanChanged),
            Just(approved()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn the_reports_replay_to_the_latest_state(seq in proptest::collection::vec(any_state(), 1..30)) {
            let mut f = GateFeed::default();
            let mut shown = None;
            for s in &seq {
                if let Some(r) = f.step(*s) {
                    prop_assert_ne!(Some(r), shown, "a repeat was reported");
                    shown = Some(r);
                }
            }
            prop_assert_eq!(shown, seq.last().copied());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_disk_change_reaches_a_subscriber_as_a_gate_event() {
        let state = spawn_state(30_000);
        let disk = Arc::new(Mutex::new(GateState::ReviewAndApprove));
        let d = disk.clone();
        spawn_gate_feed(
            state.clone(),
            move || *d.lock().unwrap(),
            Duration::from_secs(1),
        );
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let mut sub = state.subscribe().await.unwrap();
        assert_eq!(sub.snapshot.gate, GateState::ReviewAndApprove);
        *disk.lock().unwrap() = approved();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let d = sub.rx.recv().await.unwrap();
        assert_eq!(*d.event, Event::GateState(approved()));
    }
}
