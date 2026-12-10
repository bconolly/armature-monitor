//! The gate when there is no plan: nothing to click, nothing that can approve, and the page
//! recovers by itself when a plan appears.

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

fn open_dialog() -> (Gate, Page) {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::State(GateState::ReviewAndApprove));
    g.handle(&page, Input::GateClick { trusted: true });
    g.handle(&page, Input::Loaded(1, Ok(opened())));
    page.clear_log();
    (g, page)
}

#[test]
fn the_plan_vanishing_under_an_open_dialog_closes_it_and_approve_is_dead() {
    let (mut g, page) = open_dialog();
    g.handle(&page, Input::State(GateState::Hidden));
    assert_eq!(page.log(), ["close_modal", "focus gate"]);
    assert!(page.disabled(APPROVE_ID));
    assert_eq!(g.handle(&page, Input::ApproveClick { trusted: true }), None);
    assert!(page.gate_children().is_empty());
}

#[test]
fn an_answer_to_a_dialog_asked_before_the_plan_vanished_opens_nothing() {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::State(GateState::ReviewAndApprove));
    g.handle(&page, Input::GateClick { trusted: true });
    g.handle(&page, Input::State(GateState::Hidden));
    page.clear_log();
    assert_eq!(g.handle(&page, Input::Loaded(1, Ok(opened()))), None);
    assert!(page.log().is_empty());
}

#[test]
fn a_plan_that_appears_later_brings_the_button_back_without_a_reload() {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::State(GateState::Hidden));
    assert!(page.gate_children().is_empty());
    g.handle(&page, Input::State(GateState::ReviewAndApprove));
    assert_eq!(page.gate_children().len(), 1);
    assert_eq!(
        g.handle(&page, Input::GateClick { trusted: true }),
        Some(Request::Dialog)
    );
}

#[test]
fn a_click_with_no_plan_asks_for_nothing() {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::State(GateState::Hidden));
    assert_eq!(g.handle(&page, Input::GateClick { trusted: true }), None);
}

#[test]
fn a_drop_closes_the_dialog_and_focus_goes_to_the_container_not_the_button() {
    let (mut g, page) = open_dialog();
    g.handle(&page, Input::Writes(false));
    assert_eq!(page.log(), ["close_modal", "focus gate"]);
}

#[test]
fn the_button_stays_disabled_across_a_no_plan_gap_while_writes_are_off() {
    let page = Page::new();
    let mut g = Gate::default();
    g.handle(&page, Input::State(GateState::ReviewAndApprove));
    g.handle(&page, Input::Writes(false));
    g.handle(&page, Input::State(GateState::Hidden));
    g.handle(&page, Input::State(GateState::PlanChanged));
    assert!(page.disabled(BUTTON_ID));
    g.handle(&page, Input::Writes(true));
    assert!(!page.disabled(BUTTON_ID));
}
