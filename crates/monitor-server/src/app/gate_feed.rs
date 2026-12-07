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
    use crate::adapters::clock::SystemClock;
    use crate::adapters::entropy::OsEntropy;
    use crate::adapters::plan_store::{FsPlanStore, MAX_DOC_BYTES};
    use crate::app::gate::{gate_from_disk, GateService};
    use crate::app::state::spawn_state;
    use crate::ports::{AuditLine, AuditLog};
    use monitor_core::gate::{label, ApprovalDate, BlobHash, Control, Marker};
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
            Just(GateState::Unreadable),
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

    const UNREADABLE: &str = "Approval marker unreadable: check docs/plan/APPROVED";

    struct NoAudit;
    impl AuditLog for NoAudit {
        fn record(&self, _: AuditLine) {}
    }

    /// The real store over a temp project whose marker matches its plan, so any state other
    /// than unreadable after the marker is broken would be visible.
    fn approved_project() -> (
        tempfile::TempDir,
        Arc<FsPlanStore>,
        std::path::PathBuf,
        Vec<u8>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("docs/plan");
        std::fs::create_dir_all(&dir).unwrap();
        let plan = b"## Planning gate checklist\n- [x] Plan approved\n";
        std::fs::write(dir.join("plan.md"), plan).unwrap();
        let marker = Marker {
            date: ApprovalDate::new(2, 12, 2026).unwrap(),
            hash: BlobHash::of_blob(plan),
        };
        let marker = marker.format().into_bytes();
        std::fs::write(dir.join("APPROVED"), &marker).unwrap();
        let store = Arc::new(FsPlanStore::new(tmp.path(), Arc::new(NoAudit)).unwrap());
        (tmp, store, dir.join("APPROVED"), marker)
    }

    fn service(store: Arc<FsPlanStore>) -> GateService {
        GateService::new(
            store,
            Arc::new(NoAudit),
            Arc::new(SystemClock),
            Box::new(OsEntropy),
        )
    }

    #[test]
    fn every_marker_the_store_refuses_to_read_is_unreadable() {
        for kind in ["symlink", "hard link", "directory", "too large"] {
            let (tmp, store, path, marker) = approved_project();
            assert_eq!(gate_from_disk(&*store), approved(), "{kind}");
            let aside = tmp.path().join("aside");
            std::fs::write(&aside, &marker).unwrap();
            std::fs::remove_file(&path).unwrap();
            match kind {
                "symlink" => std::os::unix::fs::symlink(&aside, &path).unwrap(),
                "hard link" => std::fs::hard_link(&aside, &path).unwrap(),
                "directory" => std::fs::create_dir(&path).unwrap(),
                _ => std::fs::write(&path, vec![b'a'; MAX_DOC_BYTES as usize + 1]).unwrap(),
            }
            let dialog = service(store.clone()).dialog();
            assert_ne!(dialog.status, 200, "{kind}");
            assert!(dialog.body.get("nonce").is_none(), "{kind}");
            let got = label(gate_from_disk(&*store));
            assert_eq!(
                (got.text.as_str(), got.control),
                (UNREADABLE, Control::Status),
                "{kind}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreadable_marker_is_the_same_state_in_the_push_and_the_snapshot() {
        let (_tmp, store, path, _) = approved_project();
        let state = spawn_state(30_000);
        let read = store.clone();
        let every = Duration::from_secs(1);
        spawn_gate_feed(state.clone(), move || gate_from_disk(&*read), every);
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let mut sub = state.subscribe().await.unwrap();
        assert_eq!(sub.snapshot.gate, approved());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Event::GateState(pushed) = *sub.rx.recv().await.unwrap().event else {
            panic!("not a gate event");
        };
        assert_eq!(label(pushed).text, UNREADABLE);
        let late = state.subscribe().await.unwrap().snapshot;
        assert_eq!(late.gate, pushed);
        assert!(!late.gate_approved);
    }
}
