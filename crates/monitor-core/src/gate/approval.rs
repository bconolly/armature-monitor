//! The approval transaction: `Validated` to `PlanTicked` (or `PlanUnchanged`) to
//! `MarkerWritten` to `Done`. The plan is always written before the marker, so a crash between
//! the two never reads as Approved. Pure: the caller feeds in what its store did.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Refused,
    PlanWrite,
    MarkerWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Validated,
    PlanTicked,
    PlanUnchanged,
    MarkerWritten,
    Done,
    /// A step failed. The trace ends here when the failure came before any nonce was spent.
    Failed(Failure),
    /// The nonce is consumed after a failure, so a retry needs a fresh dialog.
    FailedConsumed(Failure),
}

/// The one store action a step waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    TickPlan,
    WriteMarker,
    ConsumeNonce,
}

/// What the store reported for the step that just ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The ticked plan was written.
    Ticked,
    /// The line was already ticked, nothing was written.
    AlreadyTicked,
    MarkerWritten,
    NonceConsumed,
    Failed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IllegalTransition {
    pub from: Step,
    pub outcome: Outcome,
}

impl Step {
    pub const START: Step = Step::Validated;

    pub fn apply(self, outcome: Outcome) -> Result<Step, IllegalTransition> {
        use Outcome as O;
        use Step as S;
        match (self, outcome) {
            (S::Validated, O::Ticked) => Ok(S::PlanTicked),
            (S::Validated, O::AlreadyTicked) => Ok(S::PlanUnchanged),
            (S::PlanTicked | S::PlanUnchanged, O::MarkerWritten) => Ok(S::MarkerWritten),
            (S::MarkerWritten, O::NonceConsumed) => Ok(S::Done),
            (S::Validated | S::PlanTicked | S::PlanUnchanged, O::Failed(f)) => Ok(S::Failed(f)),
            (S::Failed(f), O::NonceConsumed) => Ok(S::FailedConsumed(f)),
            _ => Err(IllegalTransition {
                from: self,
                outcome,
            }),
        }
    }

    /// The action to run next, or `None` once the run is over. The plan is always ticked
    /// before the marker is written, and a failure still consumes the nonce.
    pub fn next_action(self) -> Option<Action> {
        match self {
            Step::Validated => Some(Action::TickPlan),
            Step::PlanTicked | Step::PlanUnchanged => Some(Action::WriteMarker),
            Step::MarkerWritten | Step::Failed(_) => Some(Action::ConsumeNonce),
            Step::Done | Step::FailedConsumed(_) => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Step::Done | Step::FailedConsumed(_))
    }

    /// True once the marker has been written, the only point from which Approved is allowed.
    pub fn marker_reached(self) -> bool {
        matches!(self, Step::MarkerWritten | Step::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::hash::BlobHash;
    use crate::gate::marker::{ApprovalDate, Marker};
    use crate::gate::state::{derive_gate, GateState};
    use crate::gate::tick::{approval_line_ticked, tick_plan_approved};
    use proptest::prelude::*;

    const STEPS: [Step; 7] = [
        Step::Validated,
        Step::PlanTicked,
        Step::PlanUnchanged,
        Step::MarkerWritten,
        Step::Done,
        Step::Failed(Failure::Refused),
        Step::FailedConsumed(Failure::Refused),
    ];
    const OUTCOMES: [Outcome; 6] = [
        Outcome::Ticked,
        Outcome::AlreadyTicked,
        Outcome::MarkerWritten,
        Outcome::NonceConsumed,
        Outcome::Failed(Failure::PlanWrite),
        Outcome::Failed(Failure::MarkerWrite),
    ];

    #[test]
    fn happy_paths() {
        let run = |first| {
            Step::START
                .apply(first)
                .and_then(|s| s.apply(Outcome::MarkerWritten))
                .and_then(|s| s.apply(Outcome::NonceConsumed))
        };
        assert_eq!(run(Outcome::Ticked), Ok(Step::Done));
        assert_eq!(run(Outcome::AlreadyTicked), Ok(Step::Done));
    }

    #[test]
    fn every_failure_ends_with_the_nonce_consumed() {
        for f in [Failure::Refused, Failure::PlanWrite, Failure::MarkerWrite] {
            for s in [Step::Validated, Step::PlanTicked, Step::PlanUnchanged] {
                let failed = s.apply(Outcome::Failed(f)).unwrap();
                assert!(!failed.is_terminal());
                assert_eq!(
                    failed.apply(Outcome::NonceConsumed),
                    Ok(Step::FailedConsumed(f))
                );
            }
        }
    }

    #[test]
    fn marker_before_plan_is_illegal() {
        assert!(Step::Validated.apply(Outcome::MarkerWritten).is_err());
    }

    #[test]
    fn a_failure_cannot_follow_the_marker() {
        for o in [
            Outcome::Failed(Failure::MarkerWrite),
            Outcome::Failed(Failure::Refused),
        ] {
            assert!(Step::MarkerWritten.apply(o).is_err());
        }
    }

    #[test]
    fn terminal_steps_accept_nothing() {
        for s in STEPS.into_iter().filter(|s| s.is_terminal()) {
            for o in OUTCOMES {
                assert!(s.apply(o).is_err());
            }
        }
    }

    #[test]
    fn transitions_are_exactly_the_legal_table() {
        for s in STEPS {
            for o in OUTCOMES {
                let legal = matches!(
                    (s, o),
                    (Step::Validated, Outcome::Ticked | Outcome::AlreadyTicked)
                        | (
                            Step::PlanTicked | Step::PlanUnchanged,
                            Outcome::MarkerWritten
                        )
                        | (
                            Step::MarkerWritten | Step::Failed(_),
                            Outcome::NonceConsumed
                        )
                        | (
                            Step::Validated | Step::PlanTicked | Step::PlanUnchanged,
                            Outcome::Failed(_)
                        )
                );
                assert_eq!(s.apply(o).is_ok(), legal, "{s:?} + {o:?}");
            }
        }
    }

    /// The disk: plan bytes and an optional marker. Crashes leave it as the last write left it.
    #[derive(Debug)]
    struct Store {
        plan: Vec<u8>,
        marker: Option<Vec<u8>>,
        marker_written: bool,
    }

    fn approved(g: GateState) -> bool {
        matches!(g, GateState::Approved { .. })
    }

    impl Store {
        fn gate(&self) -> GateState {
            let h = BlobHash::of_blob(&self.plan);
            derive_gate(
                Some(&h),
                approval_line_ticked(&self.plan),
                self.marker.as_deref(),
            )
        }
    }

    /// Where the run stops: `Crash(n)` dies before action `n` (0 tick, 1 marker, 2 consume),
    /// `Fail(n)` makes action `n` report a store failure with no effect.
    #[derive(Clone, Copy, Debug)]
    enum Fault {
        None,
        Crash(usize),
        Fail(usize),
    }

    fn run(store: &mut Store, fault: Fault) -> Step {
        let date = ApprovalDate::new(3, 12, 2026).unwrap();
        let mut step = Step::START;
        let mut index = 0;
        while let Some(action) = step.next_action() {
            match fault {
                Fault::Crash(n) if n == index => return step,
                Fault::Fail(n) if n == index => {
                    let f = match action {
                        Action::TickPlan => Failure::PlanWrite,
                        _ => Failure::MarkerWrite,
                    };
                    // Consumption is infallible, so that action cannot fail. A failure still
                    // consumes the nonce: a retry needs a fresh dialog.
                    return step
                        .apply(Outcome::Failed(f))
                        .and_then(|s| s.apply(Outcome::NonceConsumed))
                        .expect("failure then consume is legal");
                }
                _ => {}
            }
            let outcome = match action {
                Action::TickPlan => {
                    let t = tick_plan_approved(&store.plan).expect("generated plan ticks");
                    store.plan = t.bytes;
                    if t.changed {
                        Outcome::Ticked
                    } else {
                        Outcome::AlreadyTicked
                    }
                }
                Action::WriteMarker => {
                    let m = Marker {
                        date,
                        hash: BlobHash::of_blob(&store.plan),
                    };
                    store.marker = Some(m.format().into_bytes());
                    store.marker_written = true;
                    Outcome::MarkerWritten
                }
                Action::ConsumeNonce => Outcome::NonceConsumed,
            };
            step = step.apply(outcome).expect("driver only takes legal steps");
            index += 1;
        }
        step
    }

    #[test]
    fn next_action_is_the_one_legal_action_per_step() {
        let outcome_of = |a: Action| match a {
            Action::TickPlan => Outcome::Ticked,
            Action::WriteMarker => Outcome::MarkerWritten,
            Action::ConsumeNonce => Outcome::NonceConsumed,
        };
        for s in STEPS {
            for a in [Action::TickPlan, Action::WriteMarker, Action::ConsumeNonce] {
                assert_eq!(
                    s.apply(outcome_of(a)).is_ok(),
                    s.next_action() == Some(a),
                    "{s:?} {a:?}"
                );
            }
            assert_eq!(s.next_action().is_none(), s.is_terminal(), "{s:?}");
        }
    }

    fn plan(approved_state: char, tail: &str) -> Vec<u8> {
        format!("## Planning gate checklist\n- [{approved_state}] Plan approved\n{tail}")
            .into_bytes()
    }

    fn store_strategy() -> impl Strategy<Value = Store> {
        (
            prop::sample::select(vec![' ', 'x', 'X']),
            "[a-z \n]{0,20}",
            any::<bool>(),
        )
            .prop_map(|(c, tail, has_prev)| {
                let plan = plan(c, &tail);
                // A previous approval of other bytes, so its line 2 never equals the ticked hash.
                let prev = has_prev.then(|| {
                    let mut other = plan.clone();
                    other.extend_from_slice(b"old");
                    Marker {
                        date: ApprovalDate::new(1, 12, 2026).unwrap(),
                        hash: BlobHash::of_blob(&other),
                    }
                    .format()
                    .into_bytes()
                });
                Store {
                    plan,
                    marker: prev,
                    marker_written: false,
                }
            })
    }

    fn fault() -> impl Strategy<Value = Fault> {
        prop_oneof![
            Just(Fault::None),
            (0usize..3).prop_map(Fault::Crash),
            (0usize..2).prop_map(Fault::Fail),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn never_approved_unless_the_marker_was_written(mut s in store_strategy(), f in fault()) {
            let before = s.gate();
            prop_assert!(!approved(before));
            let step = run(&mut s, f);
            // The model's own flag decides, not the store's: Approved needs the marker step.
            if approved(s.gate()) {
                prop_assert!(step.marker_reached());
            }
            prop_assert_eq!(step.marker_reached(), s.marker_written);
            if matches!(f, Fault::Fail(_)) {
                prop_assert!(matches!(step, Step::FailedConsumed(_)));
            }
            if matches!(f, Fault::None) {
                prop_assert_eq!(step, Step::Done);
                prop_assert!(approved(s.gate()));
            }
        }

        #[test]
        fn a_crash_after_the_plan_write_is_plan_changed(mut s in store_strategy(), f in fault()) {
            let step = run(&mut s, f);
            let plan_written = matches!(f, Fault::Crash(n) if n >= 1) || matches!(f, Fault::Fail(1));
            if plan_written && !s.marker_written {
                prop_assert!(!step.is_terminal() || matches!(step, Step::FailedConsumed(_)));
                // D-8 option b: a ticked line without a matching marker is never Review and approve.
                prop_assert_eq!(s.gate(), GateState::PlanChanged);
            }
        }

        #[test]
        fn a_crash_before_any_write_leaves_the_gate_unchanged(mut s in store_strategy()) {
            let before = s.gate();
            run(&mut s, Fault::Crash(0));
            prop_assert_eq!(s.gate(), before);
            run(&mut s, Fault::Fail(0));
            prop_assert_eq!(s.gate(), before);
        }

        #[test]
        fn transitions_never_leave_the_table(path in proptest::collection::vec(0usize..6, 0..8)) {
            let mut s = Step::START;
            for i in path {
                if let Ok(next) = s.apply(OUTCOMES[i]) {
                    prop_assert!(!s.is_terminal());
                    s = next;
                }
            }
        }
    }
}
