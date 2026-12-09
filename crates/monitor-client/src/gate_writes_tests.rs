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
