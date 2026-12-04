//! Gate state, derived only from disk facts (plan hash, approval line, marker bytes).

use super::hash::BlobHash;
use super::marker::{ApprovalDate, Marker};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum GateState {
    #[default]
    Hidden,
    ReviewAndApprove,
    Approved {
        date: ApprovalDate,
    },
    PlanChanged,
}

/// No plan gives `Hidden`. Marker line 2 equal to the plan hash gives `Approved`. A missing or
/// unparseable marker gives `PlanChanged` when the approval line is ticked and `ReviewAndApprove`
/// when it is not. Any other marker gives `PlanChanged`. A ticked line never yields `Approved`
/// without a matching marker (D-8, option b).
pub fn derive_gate(
    plan_hash: Option<&BlobHash>,
    approval_ticked: bool,
    marker: Option<&[u8]>,
) -> GateState {
    let Some(plan_hash) = plan_hash else {
        return GateState::Hidden;
    };
    match marker.and_then(Marker::parse) {
        Some(m) if m.hash == *plan_hash => GateState::Approved { date: m.date },
        Some(_) => GateState::PlanChanged,
        None if approval_ticked => GateState::PlanChanged,
        None => GateState::ReviewAndApprove,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn bytes_hash(b: &[u8]) -> BlobHash {
        BlobHash::of_blob(b)
    }

    fn marker_for(b: &[u8], day: u8) -> Vec<u8> {
        Marker {
            date: ApprovalDate::new(day, 12, 2026).unwrap(),
            hash: bytes_hash(b),
        }
        .format()
        .into_bytes()
    }

    #[test]
    fn an_unknown_field_inside_a_state_is_refused() {
        let date = r#""date":{"day":2,"month":12,"year":2026}"#;
        let good = format!(r#"{{"Approved":{{{date}}}}}"#);
        assert!(serde_json::from_str::<GateState>(&good).is_ok());
        let extra = format!(r#"{{"Approved":{{{date},"extra":1}}}}"#);
        assert!(serde_json::from_str::<GateState>(&extra).is_err());
    }

    #[test]
    fn hidden_without_plan() {
        assert_eq!(derive_gate(None, true, Some(b"x")), GateState::Hidden);
        assert_eq!(derive_gate(None, false, None), GateState::Hidden);
    }

    #[test]
    fn matching_marker_is_approved() {
        let h = bytes_hash(b"plan");
        let m = marker_for(b"plan", 2);
        let want = GateState::Approved {
            date: ApprovalDate::new(2, 12, 2026).unwrap(),
        };
        assert_eq!(derive_gate(Some(&h), false, Some(&m)), want);
        assert_eq!(derive_gate(Some(&h), true, Some(&m)), want);
    }

    #[test]
    fn ticked_line_with_no_marker_is_plan_changed() {
        let h = bytes_hash(b"plan");
        assert_eq!(derive_gate(Some(&h), true, None), GateState::PlanChanged);
        assert_eq!(
            derive_gate(Some(&h), true, Some(b"junk")),
            GateState::PlanChanged
        );
    }

    #[test]
    fn unticked_without_usable_marker_is_review() {
        let h = bytes_hash(b"plan");
        assert_eq!(
            derive_gate(Some(&h), false, None),
            GateState::ReviewAndApprove
        );
        assert_eq!(
            derive_gate(Some(&h), false, Some(b"junk")),
            GateState::ReviewAndApprove
        );
    }

    #[test]
    fn stale_marker_is_plan_changed() {
        let h = bytes_hash(b"new plan");
        let m = marker_for(b"old plan", 2);
        assert_eq!(
            derive_gate(Some(&h), false, Some(&m)),
            GateState::PlanChanged
        );
        assert_eq!(
            derive_gate(Some(&h), true, Some(&m)),
            GateState::PlanChanged
        );
    }

    /// The disk as a reference model sees it: raw bytes, never hashes.
    #[derive(Clone, Debug)]
    enum ModelMarker {
        None,
        Approved { day: u8, of: Vec<u8> },
        Garbage(&'static str),
    }

    #[derive(Clone, Debug)]
    enum Op {
        Edit(Vec<u8>),
        DeletePlan,
        Approve(u8),
        DeleteMarker,
        Corrupt(usize),
    }

    const GARBAGE: [&str; 4] = ["", "x", "01/01/2026\nZZ\n", "01/01/2026\n"];

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            // 'X' stands for a ticked approval line.
            proptest::collection::vec(prop::sample::select(vec![b'a', b'b', b'X']), 0..4)
                .prop_map(Op::Edit),
            Just(Op::DeletePlan),
            (1u8..=28).prop_map(Op::Approve),
            Just(Op::DeleteMarker),
            (0..GARBAGE.len()).prop_map(Op::Corrupt),
        ]
    }

    fn expected(plan: &Option<Vec<u8>>, marker: &ModelMarker) -> GateState {
        let Some(plan) = plan else {
            return GateState::Hidden;
        };
        let ticked = plan.contains(&b'X');
        match marker {
            ModelMarker::Approved { day, of } if of == plan => GateState::Approved {
                date: ApprovalDate::new(*day, 12, 2026).unwrap(),
            },
            ModelMarker::Approved { .. } => GateState::PlanChanged,
            ModelMarker::None | ModelMarker::Garbage(_) if ticked => GateState::PlanChanged,
            ModelMarker::None | ModelMarker::Garbage(_) => GateState::ReviewAndApprove,
        }
    }

    fn disk_marker(m: &ModelMarker) -> Option<Vec<u8>> {
        match m {
            ModelMarker::None => None,
            ModelMarker::Approved { day, of } => Some(marker_for(of, *day)),
            ModelMarker::Garbage(g) => Some(g.as_bytes().to_vec()),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn agrees_with_reference_model(ops in proptest::collection::vec(op(), 0..30)) {
            let mut plan: Option<Vec<u8>> = Some(vec![b'a']);
            let mut marker = ModelMarker::None;
            for o in ops {
                match o {
                    Op::Edit(b) => plan = Some(b),
                    Op::DeletePlan => plan = None,
                    Op::Approve(day) => {
                        if let Some(p) = &plan {
                            marker = ModelMarker::Approved { day, of: p.clone() };
                        }
                    }
                    Op::DeleteMarker => marker = ModelMarker::None,
                    Op::Corrupt(i) => marker = ModelMarker::Garbage(GARBAGE[i]),
                }
                let hash = plan.as_deref().map(bytes_hash);
                let ticked = plan.as_ref().is_some_and(|p| p.contains(&b'X'));
                let got = derive_gate(hash.as_ref(), ticked, disk_marker(&marker).as_deref());
                prop_assert_eq!(got, expected(&plan, &marker));
            }
        }

        #[test]
        fn total_and_approved_only_on_matching_line_two(
            plan in proptest::collection::vec(any::<u8>(), 0..40),
            ticked in any::<bool>(),
            marker in proptest::option::of(proptest::collection::vec(any::<u8>(), 0..120)),
        ) {
            let h = bytes_hash(&plan);
            let got = derive_gate(Some(&h), ticked, marker.as_deref());
            if let GateState::Approved { .. } = got {
                let m = marker.clone().expect("approved needs a marker");
                let line2 = m.split(|b| *b == b'\n').nth(1).expect("line 2");
                prop_assert_eq!(line2, h.as_str().as_bytes());
            }
            prop_assert_eq!(derive_gate(None, ticked, marker.as_deref()), GateState::Hidden);
        }

        #[test]
        fn ticked_with_no_marker_never_approved_or_review(plan in proptest::collection::vec(any::<u8>(), 0..40)) {
            let h = bytes_hash(&plan);
            prop_assert_eq!(derive_gate(Some(&h), true, None), GateState::PlanChanged);
        }
    }
}
