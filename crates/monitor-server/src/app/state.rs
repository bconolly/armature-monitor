//! The state actor: the one owner of the live `Snapshot`.
//!
//! Every change goes through it as a message. It applies the event, bumps
//! `seq` and broadcasts in the same step, and a subscription takes its
//! snapshot and its receiver in one step too, so a new socket's snapshot
//! always carries the seq just below the first delta it receives.

use std::sync::Arc;
use std::time::Duration;

use monitor_core::gate::GateState;
use monitor_core::lane::LaneSlice;
use monitor_core::{Event, NameLimiter, Snapshot, TaskRow};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::ports::Clock;

/// Deltas buffered per subscriber before it is told it lagged.
const DELTA_BACKLOG: usize = 1024;
const INBOX: usize = 64;

#[derive(Debug, Clone)]
pub struct Delta {
    pub seq: u64,
    pub event: Arc<Event>,
}

#[derive(Debug)]
pub struct Subscription {
    /// Seq of `snapshot`; the next delta is `seq + 1`.
    pub seq: u64,
    pub snapshot: Snapshot,
    pub rx: broadcast::Receiver<Delta>,
}

/// Synchronous core of the actor, so the ordering rule is testable without a runtime.
pub struct State {
    snapshot: Snapshot,
    seq: u64,
    tx: broadcast::Sender<Delta>,
    names: NameLimiter,
}

impl State {
    #[cfg(test)]
    pub fn new(active_window_ms: u64) -> Self {
        Self::with_capacity(active_window_ms, DELTA_BACKLOG)
    }

    pub fn with_capacity(active_window_ms: u64, backlog: usize) -> Self {
        let snapshot = Snapshot {
            active_window_ms,
            ..Snapshot::default()
        };
        Self {
            snapshot,
            seq: 0,
            tx: broadcast::channel(backlog).0,
            names: NameLimiter::default(),
        }
    }

    #[cfg(test)]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Events read from a transcript. Only activity, tool names and edits are accepted: a
    /// `Tick` here would let file content move the clock, and the gate, plan
    /// and tasks are derived elsewhere, never from transcript input. Times are
    /// held near the clock and new agent names are rate limited before anything
    /// is applied or sent.
    pub fn observed(&mut self, events: Vec<Event>) {
        for e in events {
            if matches!(
                e,
                Event::Activity { .. } | Event::Tool { .. } | Event::Edit(_)
            ) {
                let e = e.clamped(self.snapshot.now_ms);
                if self.snapshot.admits(&e, &mut self.names) {
                    self.push(e);
                }
            }
        }
    }

    /// The task table read from `progress.md`, by its own adapter, never from
    /// a transcript.
    pub fn set_tasks(&mut self, rows: Vec<TaskRow>) {
        self.push(Event::Tasks(rows));
    }

    /// The lane built from the planning files, by its own adapter, never from
    /// a transcript.
    pub fn set_lane(&mut self, lane: Vec<LaneSlice>) {
        self.push(Event::Lane(lane));
    }

    /// The gate state read from disk by the gate feed, never from a transcript. Unchanged state
    /// is not pushed, so a quiet poll costs no sequence numbers.
    pub fn set_gate(&mut self, gate: GateState) {
        if self.snapshot.gate != gate {
            self.push(Event::GateState(gate));
        }
    }

    /// The clock moved. Called only with a reading from the `Clock` port.
    pub fn tick(&mut self, now_ms: u64) {
        self.push(Event::Tick { now_ms });
        if let Some(now) = self.snapshot.now_ms {
            self.names.clock(now);
        }
    }

    pub fn subscribe(&self) -> Subscription {
        Subscription {
            seq: self.seq,
            snapshot: self.snapshot.clone(),
            rx: self.tx.subscribe(),
        }
    }

    fn push(&mut self, event: Event) {
        self.snapshot.apply(&event);
        self.seq += 1;
        // No receivers is fine: nobody is watching yet.
        let _ = self.tx.send(Delta {
            seq: self.seq,
            event: Arc::new(event),
        });
    }
}

enum Msg {
    Observed(Vec<Event>),
    Tick(u64),
    Tasks(Vec<TaskRow>),
    Lane(Vec<LaneSlice>),
    Gate(GateState),
    Subscribe(oneshot::Sender<Subscription>),
    Subscribers(oneshot::Sender<usize>),
}

#[derive(Clone)]
pub struct StateHandle {
    tx: mpsc::Sender<Msg>,
}

impl StateHandle {
    pub async fn observed(&self, events: Vec<Event>) {
        let _ = self.tx.send(Msg::Observed(events)).await;
    }

    pub async fn tasks(&self, rows: Vec<TaskRow>) {
        let _ = self.tx.send(Msg::Tasks(rows)).await;
    }

    pub async fn lane(&self, lane: Vec<LaneSlice>) {
        let _ = self.tx.send(Msg::Lane(lane)).await;
    }

    pub async fn gate(&self, gate: GateState) {
        let _ = self.tx.send(Msg::Gate(gate)).await;
    }

    pub async fn tick(&self, now_ms: u64) {
        let _ = self.tx.send(Msg::Tick(now_ms)).await;
    }

    /// How many subscriptions are live now, a page's socket holding one for as long as it
    /// is open. 0 when the actor has stopped.
    pub async fn subscribers(&self) -> usize {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Msg::Subscribers(tx)).await.is_err() {
            return 0;
        }
        rx.await.unwrap_or(0)
    }

    /// `None` when the actor has stopped.
    pub async fn subscribe(&self) -> Option<Subscription> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Subscribe(tx)).await.ok()?;
        rx.await.ok()
    }
}

pub fn spawn_state(active_window_ms: u64) -> StateHandle {
    spawn_state_with(active_window_ms, DELTA_BACKLOG)
}

pub fn spawn_state_with(active_window_ms: u64, backlog: usize) -> StateHandle {
    let (tx, mut rx) = mpsc::channel(INBOX);
    tokio::spawn(async move {
        let mut st = State::with_capacity(active_window_ms, backlog);
        while let Some(msg) = rx.recv().await {
            match msg {
                Msg::Observed(events) => st.observed(events),
                Msg::Tick(now) => st.tick(now),
                Msg::Tasks(rows) => st.set_tasks(rows),
                Msg::Lane(lane) => st.set_lane(lane),
                Msg::Gate(gate) => st.set_gate(gate),
                Msg::Subscribe(reply) => {
                    let _ = reply.send(st.subscribe());
                }
                Msg::Subscribers(reply) => {
                    let _ = reply.send(st.tx.receiver_count());
                }
            }
        }
    });
    StateHandle { tx }
}

/// Ticks the state from the clock port: once now, then every `period`.
pub fn spawn_ticker(state: StateHandle, clock: Arc<dyn Clock>, period: Duration) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(period);
        loop {
            every.tick().await;
            state.tick(clock.now_ms()).await;
        }
    });
}

#[cfg(test)]
pub(crate) mod testing {
    use monitor_core::Event;

    /// A record that says only who was active and when.
    pub(crate) fn seen(agent: &str, ts_ms: u64) -> Event {
        Event::Activity {
            agent: agent.into(),
            ts_ms,
            kind: Default::default(),
            detail: None,
            tool: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::seen;
    use super::*;
    use monitor_core::{Activity, Edit, MAX_NEW_NAMES, NEW_NAME_WINDOW_MS};
    use proptest::prelude::*;

    fn edit(id: &str) -> Event {
        Event::Edit(Edit {
            source: monitor_core::EditSource::Transcript,
            id: id.into(),
            path: "/p/a.rs".into(),
            agent: Some("developer".into()),
            old: Default::default(),
            new: "x".into(),
            ts_ms: 1,
        })
    }

    #[tokio::test]
    async fn subscribers_counts_live_subscriptions_and_drops_with_them() {
        let h = spawn_state(30_000);
        assert_eq!(h.subscribers().await, 0);
        let a = h.subscribe().await.unwrap();
        let b = h.subscribe().await.unwrap();
        assert_eq!(h.subscribers().await, 2);
        drop(a);
        assert_eq!(h.subscribers().await, 1);
        drop(b);
        assert_eq!(h.subscribers().await, 0);
    }

    #[test]
    fn tasks_arrive_through_their_own_path_and_never_through_observed() {
        use monitor_core::{TaskRow, TaskState};
        let row = TaskRow {
            id: "T1".into(),
            state: TaskState::Building,
            turn: 1,
            owner_accepted: false,
        };
        let mut st = State::new(30_000);
        st.observed(vec![Event::Tasks(vec![row.clone()])]);
        assert!(st.subscribe().snapshot.tasks.is_empty());
        st.set_tasks(vec![row.clone()]);
        assert_eq!(st.subscribe().snapshot.tasks, vec![row]);
    }

    #[test]
    fn a_gate_change_is_pushed_once_and_an_unchanged_gate_is_not() {
        let mut st = State::new(30_000);
        st.set_gate(GateState::Hidden);
        assert_eq!(st.seq(), 0, "the default is already Hidden");
        let mut sub = st.subscribe();
        st.set_gate(GateState::ReviewAndApprove);
        st.set_gate(GateState::ReviewAndApprove);
        assert_eq!(st.seq(), 1);
        assert_eq!(
            *sub.rx.try_recv().unwrap().event,
            Event::GateState(GateState::ReviewAndApprove)
        );
        assert_eq!(st.subscribe().snapshot.gate, GateState::ReviewAndApprove);
    }

    #[test]
    fn a_new_socket_gets_a_snapshot_one_seq_below_the_next_delta() {
        let mut st = State::new(30_000);
        st.observed(vec![seen("main", 1), edit("e1")]);
        let mut sub = st.subscribe();
        assert_eq!(sub.seq, 2);
        assert_eq!(sub.snapshot.recent_edits.len(), 1);
        st.observed(vec![edit("e2")]);
        let d = sub.rx.try_recv().unwrap();
        assert_eq!(d.seq, sub.seq + 1);
        assert_eq!(*d.event, edit("e2"));
    }

    #[test]
    fn the_clock_moves_only_through_tick() {
        let mut st = State::new(30_000);
        st.observed(vec![
            Event::Tick { now_ms: u64::MAX },
            Event::Gate { approved: true },
            Event::GateState(GateState::PlanChanged),
            Event::Tasks(vec![]),
            Event::Lane(vec![LaneSlice {
                name: "planted".into(),
                tasks: vec![],
            }]),
            seen("main", 5),
        ]);
        let snap = st.subscribe().snapshot;
        assert_eq!(snap.now_ms, None);
        assert!(!snap.gate_approved && snap.gate == GateState::Hidden && snap.lane.is_empty());
        assert_eq!(st.seq(), 1, "only the activity record was applied");
        st.tick(10);
        assert_eq!(st.subscribe().snapshot.now_ms, Some(10));
    }

    #[test]
    fn a_tick_puts_a_silent_agent_to_sleep_and_never_wakes_one() {
        let mut st = State::new(30_000);
        st.tick(1_000);
        st.observed(vec![seen("developer", 1_000)]);
        assert_eq!(st.subscribe().snapshot.activity[0].state, Activity::Working);
        st.tick(40_000);
        assert_eq!(st.subscribe().snapshot.activity[0].state, Activity::Asleep);
        st.tick(40_001);
        assert_eq!(st.subscribe().snapshot.activity[0].state, Activity::Asleep);
    }

    const SKEW: u64 = monitor_core::MAX_SKEW_MS;

    #[test]
    fn a_far_future_time_is_held_to_the_skew_so_the_agent_can_sleep_and_wake() {
        let mut st = State::new(30_000);
        st.tick(1_000);
        let Event::Edit(mut far) = edit("e1") else {
            unreachable!()
        };
        far.ts_ms = u64::MAX;
        st.observed(vec![seen("developer", u64::MAX), Event::Edit(far)]);
        let snap = st.subscribe().snapshot;
        assert_eq!(snap.activity[0].last_ms, Some(1_000 + SKEW));
        assert_eq!(snap.recent_edits[0].ts_ms, 1_000 + SKEW);
        let later = 1_000 + SKEW + 30_001;
        st.tick(later);
        assert_eq!(st.subscribe().snapshot.activity[0].state, Activity::Asleep);
        st.observed(vec![seen("developer", later)]);
        assert_eq!(st.subscribe().snapshot.activity[0].state, Activity::Working);
    }

    #[test]
    fn a_far_future_time_read_before_the_clock_is_held_at_the_first_tick() {
        let mut st = State::new(30_000);
        st.observed(vec![seen("developer", u64::MAX)]);
        st.tick(1_000);
        let snap = st.subscribe().snapshot;
        assert_eq!(snap.activity[0].last_ms, Some(1_000 + SKEW));
        assert_eq!(snap.activity[0].state, Activity::Asleep);
    }

    #[test]
    fn a_flood_of_new_names_is_held_to_the_limit_and_known_names_still_count() {
        let mut st = State::new(30_000);
        st.tick(1_000);
        st.observed(vec![seen("main", 1_000)]);
        st.observed((0..40).map(|i| seen(&format!("n{i}"), 1_000)).collect());
        assert_eq!(st.subscribe().snapshot.activity.len(), MAX_NEW_NAMES);
        let before = st.seq();
        st.observed(vec![seen("late", 1_000)]);
        assert_eq!(st.seq(), before, "a refused name is not sent on");
        st.observed(vec![seen("main", 1_500)]);
        assert_eq!(st.subscribe().snapshot.activity[0].last_ms, Some(1_500));
        st.tick(1_000 + NEW_NAME_WINDOW_MS);
        st.observed(vec![seen("late", 1_000 + NEW_NAME_WINDOW_MS)]);
        assert_eq!(st.subscribe().snapshot.activity.len(), MAX_NEW_NAMES + 1);
    }

    proptest! {
        #[test]
        fn times_stay_within_the_skew_and_new_names_within_the_limit(
            steps in prop::collection::vec(
                prop_oneof![
                    4 => (0u8..120, prop_oneof![0u64..400_000, any::<u64>()])
                        .prop_map(|(n, ts)| (Some((n, ts)), 0)),
                    1 => prop_oneof![0u64..5_000, 0u64..120_000].prop_map(|gap| (None, gap)),
                ],
                0..150,
            ),
        ) {
            let mut st = State::new(30_000);
            let mut sub = st.subscribe();
            let mut mirror = sub.snapshot.clone();
            let (mut now, mut added, mut first_tick) = (0u64, Vec::new(), None);
            for (record, gap) in steps {
                let names = |s: &Snapshot| -> Vec<String> {
                    s.activity.iter().map(|a| a.name.clone()).collect()
                };
                let before = names(&st.snapshot);
                match record {
                    Some((n, ts)) => {
                        let Event::Edit(mut e) = edit(&format!("e{n}")) else { unreachable!() };
                        e.ts_ms = ts;
                        st.observed(vec![seen(&format!("n{n}"), ts), Event::Edit(e)]);
                    }
                    None => {
                        now += gap;
                        st.tick(now);
                        first_tick.get_or_insert(now);
                    }
                }
                for _ in names(&st.snapshot).iter().filter(|n| !before.contains(n)) {
                    added.push(st.snapshot.now_ms);
                }
                if let Some(clock) = st.snapshot.now_ms {
                    let limit = clock.saturating_add(SKEW);
                    prop_assert!(st.snapshot.activity.iter().all(|a| a.last_ms <= Some(limit)));
                    prop_assert!(st.snapshot.recent_edits.iter().all(|e| e.ts_ms <= limit));
                }
                while let Ok(d) = sub.rx.try_recv() {
                    mirror.apply(&d.event);
                }
                prop_assert_eq!(&mirror, &st.snapshot);
            }
            // Names seen before any tick belong to the window of the first one.
            // With no tick at all, every admission shares the one window.
            let start = Some(first_tick.unwrap_or(0));
            let times: Vec<u64> = added.iter().filter_map(|t| t.or(start)).collect();
            for t in &times {
                let inside = times.iter().filter(|u| (*t..t + NEW_NAME_WINDOW_MS).contains(u)).count();
                prop_assert!(inside <= MAX_NEW_NAMES, "{inside} at {t}");
            }
        }
    }

    #[test]
    fn a_slow_subscriber_lags_instead_of_blocking_the_state() {
        let mut st = State::with_capacity(30_000, 2);
        let mut sub = st.subscribe();
        st.observed((0..5).map(|i| edit(&format!("e{i}"))).collect());
        assert!(matches!(
            sub.rx.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(_))
        ));
    }

    #[tokio::test]
    async fn the_actor_orders_a_subscription_against_ingest() {
        let h = spawn_state(30_000);
        h.observed(vec![edit("e1")]).await;
        let mut sub = h.subscribe().await.unwrap();
        assert_eq!(sub.seq, 1);
        h.observed(vec![edit("e2")]).await;
        assert_eq!(sub.rx.recv().await.unwrap().seq, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn the_ticker_reads_the_clock_port() {
        struct Fixed;
        impl crate::ports::Clock for Fixed {
            fn now_ms(&self) -> u64 {
                777
            }
            fn monotonic_ms(&self) -> u64 {
                777
            }
            fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate> {
                None
            }
        }
        let h = spawn_state(30_000);
        spawn_ticker(
            h.clone(),
            std::sync::Arc::new(Fixed),
            Duration::from_secs(1),
        );
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert_eq!(h.subscribe().await.unwrap().snapshot.now_ms, Some(777));
    }

    #[derive(Debug, Clone)]
    enum Step {
        Observe(u8),
        Tick(u16),
        Subscribe,
    }

    proptest! {
        #[test]
        fn every_subscription_sees_contiguous_seqs_starting_one_above_its_snapshot(
            steps in prop::collection::vec(
                prop_oneof![
                    (0u8..4).prop_map(Step::Observe),
                    any::<u16>().prop_map(Step::Tick),
                    Just(Step::Subscribe),
                ],
                0..60,
            ),
        ) {
            let mut st = State::with_capacity(30_000, 1024);
            let mut subs = Vec::new();
            for s in steps {
                match s {
                    Step::Observe(n) => st.observed(vec![seen("main", u64::from(n)); usize::from(n) + 1]),
                    Step::Tick(t) => st.tick(u64::from(t)),
                    Step::Subscribe => subs.push(st.subscribe()),
                }
            }
            for mut sub in subs {
                let mut next = sub.seq + 1;
                while let Ok(d) = sub.rx.try_recv() {
                    prop_assert_eq!(d.seq, next);
                    next += 1;
                }
                prop_assert_eq!(next - 1, st.seq());
            }
        }
    }
}
