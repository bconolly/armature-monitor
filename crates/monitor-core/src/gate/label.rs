//! What the gate control says and whether it is a button, decided from the gate state alone.

use super::state::GateState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Nothing is drawn and no space is kept for it.
    Absent,
    /// Text only; it cannot be activated, so it cannot open the dialog.
    Status,
    Button,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateLabel {
    pub text: String,
    pub control: Control,
}

/// Total, and the text is never empty. `Hidden` is `Absent`: the caller draws nothing for it.
pub fn label(state: GateState) -> GateLabel {
    let (text, control) = match state {
        GateState::Hidden => ("No plan".to_string(), Control::Absent),
        GateState::ReviewAndApprove => ("Review and approve plan".to_string(), Control::Button),
        GateState::PlanChanged => ("Plan changed: re-approve".to_string(), Control::Button),
        GateState::Approved { date } => (format!("Plan approved {date}"), Control::Status),
        GateState::Unreadable => (
            "Approval marker unreadable: check docs/plan/APPROVED".to_string(),
            Control::Status,
        ),
    };
    GateLabel { text, control }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::ApprovalDate;
    use proptest::prelude::*;

    fn date(d: u8, m: u8, y: u16) -> ApprovalDate {
        ApprovalDate::new(d, m, y).unwrap()
    }

    #[test]
    fn review_and_approve_is_a_button() {
        let l = label(GateState::ReviewAndApprove);
        assert_eq!(l.text, "Review and approve plan");
        assert_eq!(l.control, Control::Button);
    }

    #[test]
    fn plan_changed_is_a_button_that_asks_to_re_approve() {
        // Also the state of a ticked approval line with no marker (D-8, option b).
        let l = label(GateState::PlanChanged);
        assert_eq!(l.text, "Plan changed: re-approve");
        assert_eq!(l.control, Control::Button);
    }

    #[test]
    fn approved_is_status_text_with_the_date() {
        let l = label(GateState::Approved {
            date: date(2, 12, 2026),
        });
        assert_eq!(l.text, "Plan approved 02/12/2026");
        assert_eq!(l.control, Control::Status);
    }

    #[test]
    fn an_unreadable_marker_is_status_text_with_no_button() {
        let l = label(GateState::Unreadable);
        assert_eq!(
            l.text,
            "Approval marker unreadable: check docs/plan/APPROVED"
        );
        assert_eq!(l.control, Control::Status);
    }

    #[test]
    fn hidden_draws_nothing() {
        assert_eq!(label(GateState::Hidden).control, Control::Absent);
    }

    fn any_state() -> impl Strategy<Value = GateState> {
        prop_oneof![
            Just(GateState::Hidden),
            Just(GateState::ReviewAndApprove),
            Just(GateState::PlanChanged),
            Just(GateState::Unreadable),
            (1u8..=31, 1u8..=12, 0u16..=9999).prop_map(|(d, m, y)| GateState::Approved {
                date: date(d, m, y)
            }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn the_label_is_never_empty(s in any_state()) {
            prop_assert!(!label(s).text.trim().is_empty());
        }

        #[test]
        fn a_button_exists_only_to_review_or_re_approve(s in any_state()) {
            let is_button = label(s).control == Control::Button;
            let may_approve = matches!(s, GateState::ReviewAndApprove | GateState::PlanChanged);
            prop_assert_eq!(is_button, may_approve);
        }

        #[test]
        fn the_control_is_present_exactly_when_there_is_a_plan(s in any_state()) {
            prop_assert_eq!(label(s).control != Control::Absent, s != GateState::Hidden);
        }

        #[test]
        fn an_approved_label_carries_the_date_text(d in 1u8..=31, m in 1u8..=12, y in 0u16..=9999) {
            let dt = date(d, m, y);
            let l = label(GateState::Approved { date: dt });
            prop_assert!(l.text.ends_with(&dt.to_string()));
        }
    }
}
