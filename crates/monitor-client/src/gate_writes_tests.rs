//! The gate while the link is down: nothing it offers can send an approval, and coming back
//! does not bring a dialog back.

use super::testkit::Page;
use super::*;

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

fn opened() -> Opened {
    Opened {
        nonce: "n".repeat(32),
        plan_text: "# Plan\n- [x] Plan approved\n".into(),
        hash: HASH.into(),
        short_hash: HASH[..8].into(),
        ticked_line: 2,
    }
}

fn ready() -> (Gate, Page) {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::State(GateState::ReviewAndApprove));
    (g, page)
}

fn open_dialog() -> (Gate, Page) {
    let (mut g, page) = ready();
    g.handle(&page, Input::GateClick { trusted: true });
    g.handle(&page, Input::Loaded(1, Ok(opened())));
    page.clear_log();
    (g, page)
}

#[test]
fn the_button_is_disabled_while_writes_are_off_and_enabled_when_they_return() {
    let (mut g, page) = ready();
    assert!(!page.disabled(BUTTON_ID));
    g.handle(&page, Input::Writes(false));
    assert!(page.disabled(BUTTON_ID));
    g.handle(&page, Input::Writes(true));
    assert!(!page.disabled(BUTTON_ID));
}

#[test]
fn a_button_drawn_while_writes_are_off_starts_disabled() {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::Writes(false));
    g.handle(&page, Input::State(GateState::ReviewAndApprove));
    assert!(page.disabled(BUTTON_ID));
    g.handle(&page, Input::State(GateState::PlanChanged));
    assert!(page.disabled(BUTTON_ID), "a rebuilt button stays disabled");
}

#[test]
fn a_trusted_click_while_writes_are_off_asks_for_nothing() {
    let (mut g, page) = ready();
    g.handle(&page, Input::Writes(false));
    assert_eq!(g.handle(&page, Input::GateClick { trusted: true }), None);
    assert!(page.log().is_empty());
    // Back up, the same click works: nothing was queued meanwhile.
    g.handle(&page, Input::Writes(true));
    assert_eq!(
        g.handle(&page, Input::GateClick { trusted: true }),
        Some(Request::Dialog)
    );
}

#[test]
fn losing_the_link_closes_an_open_dialog_and_it_does_not_come_back() {
    let (mut g, page) = open_dialog();
    g.handle(&page, Input::Writes(false));
    assert!(page.log().contains(&"close_modal".to_string()));
    assert!(page.disabled(APPROVE_ID));
    assert_eq!(g.handle(&page, Input::ApproveClick { trusted: true }), None);
    page.clear_log();
    g.handle(&page, Input::Writes(true));
    assert!(!page.log().contains(&"show_modal".to_string()));
    assert_eq!(g.handle(&page, Input::ApproveClick { trusted: true }), None);
}

#[test]
fn an_approval_in_flight_when_the_link_drops_is_forgotten() {
    let (mut g, page) = open_dialog();
    let sent = g.handle(&page, Input::ApproveClick { trusted: true });
    assert!(matches!(sent, Some(Request::Approve { .. })));
    let generation = g.generation();
    g.handle(&page, Input::Writes(false));
    g.handle(&page, Input::Writes(true));
    // A late answer for the dropped dialog changes nothing, not even the notice.
    let before = page.gate_children().len();
    assert_eq!(
        g.handle(&page, Input::Approved(generation, Ok("ok".into()))),
        None
    );
    assert_eq!(page.gate_children().len(), before);
    assert_eq!(page.tags()[page.gate_children()[0]], "button");
}

#[test]
fn a_dialog_that_was_loading_when_the_link_dropped_never_opens() {
    let (mut g, page) = ready();
    assert_eq!(
        g.handle(&page, Input::GateClick { trusted: true }),
        Some(Request::Dialog)
    );
    let generation = g.generation();
    g.handle(&page, Input::Writes(false));
    g.handle(&page, Input::Loaded(generation, Ok(opened())));
    assert!(!page.log().contains(&"show_modal".to_string()));
}

#[test]
fn a_drop_hands_focus_to_the_gate_container_because_the_button_is_now_disabled() {
    let (mut g, page) = open_dialog();
    g.handle(&page, Input::Writes(false));
    assert_eq!(page.log(), ["close_modal", "focus gate"]);
    // A dialog still loading is dropped the same way.
    let (mut g, page) = ready();
    g.handle(&page, Input::GateClick { trusted: true });
    page.clear_log();
    g.handle(&page, Input::Writes(false));
    assert_eq!(page.log(), ["close_modal", "focus gate"]);
}

mod no_write_after_a_drop {
    use super::*;
    use proptest::prelude::*;

    fn step() -> impl Strategy<Value = Input> {
        // Replies are tagged with generation 0 or 1..=3 so some match the live dialog.
        let gen = 0u64..4;
        prop_oneof![
            any::<bool>().prop_map(Input::Writes),
            Just(Input::State(GateState::ReviewAndApprove)),
            any::<bool>().prop_map(|trusted| Input::GateClick { trusted }),
            gen.clone().prop_map(|g| Input::Loaded(g, Ok(opened()))),
            gen.clone()
                .prop_map(|g| Input::Approved(g, Ok("02/12/2026".into()))),
            gen.prop_map(|g| Input::Approved(g, Err(ApproveError::Stale))),
            Just(Input::Dismissed),
            any::<bool>().prop_map(|trusted| Input::ApproveClick { trusted }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn an_approval_is_sent_only_on_a_trusted_click_while_writes_are_on_in_a_dialog_opened_after_the_last_drop(
            steps in proptest::collection::vec(step(), 0..50)
        ) {
            let page = Page::new();
            let mut g = Gate::default();
            let mut writes_on = true;
            let mut opened_since_drop = false;
            for input in steps {
                if let Input::Writes(on) = &input {
                    writes_on = *on;
                    if !on {
                        opened_since_drop = false;
                    }
                }
                page.clear_log();
                let sent = g.handle(&page, input.clone());
                if page.log().contains(&"show_modal".to_string()) {
                    opened_since_drop = true;
                }
                if matches!(sent, Some(Request::Approve { .. })) {
                    prop_assert_eq!(&input, &Input::ApproveClick { trusted: true });
                    prop_assert!(writes_on, "approval sent while writes were off");
                    prop_assert!(opened_since_drop, "approval from a dialog that predates the drop");
                }
                if matches!(sent, Some(Request::Dialog)) {
                    prop_assert!(writes_on, "dialog requested while writes were off");
                }
            }
        }
    }
}

#[test]
fn a_dropped_link_moves_focus_off_the_button_it_is_about_to_disable() {
    let (mut g, page) = ready();
    page.focus(&page.by_id(BUTTON_ID).unwrap());
    page.clear_log();
    g.handle(&page, Input::Writes(false));
    assert!(
        page.log().contains(&"focus gate".to_string()),
        "{:?}",
        page.log()
    );
}

#[test]
fn a_dropped_link_leaves_focus_alone_when_the_button_does_not_have_it() {
    let (mut g, page) = ready();
    g.handle(&page, Input::Writes(false));
    assert!(page.log().is_empty(), "{:?}", page.log());
}
