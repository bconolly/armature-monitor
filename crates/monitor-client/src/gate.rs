//! The gate control and the approval dialog.
//!
//! What the control says comes from `monitor_core::gate::label`. This module is the dialog's
//! state machine: it asks for a request only on a trusted click on Approve plan, and every
//! string reaches the page as text.

// A sibling file, not a `gate/` directory: the markup scan in `lib.rs` reads `src` flat.
#[path = "gate_reply.rs"]
mod reply;

pub use reply::{
    approve_body, parse_approve_reply, parse_dialog_reply, ApproveError, LoadError, Opened,
};

use crate::Dom;
use monitor_core::gate::{label, Control, GateState};
use std::cell::RefCell;

pub const GATE_ID: &str = "gate";
pub const BUTTON_ID: &str = "gate-button";
/// The status text shown in place of the button once the plan is approved.
pub const STATUS_ID: &str = "gate-status";
pub const DIALOG_ID: &str = "gate-dialog";
pub const INFO_ID: &str = "gate-info";
pub const NOTE_ID: &str = "gate-note";
pub const PLAN_ID: &str = "gate-plan";
pub const CANCEL_ID: &str = "gate-cancel";
pub const APPROVE_ID: &str = "gate-approve";

/// The dialog operations the plain `Dom` does not have.
pub trait Modal: Dom {
    fn show_modal(&self, node: &Self::Node);
    fn close_modal(&self, node: &Self::Node);
    fn focus(&self, node: &Self::Node);
    fn set_disabled(&self, node: &Self::Node, disabled: bool);
    /// Moves focus to `to` only when `from` holds it now, so a control that is about to be
    /// disabled does not drop keyboard focus onto the page body.
    fn refocus_if_focused(&self, from: &Self::Node, to: &Self::Node);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The gate state the server last pushed.
    State(GateState),
    GateClick {
        trusted: bool,
    },
    /// The dialog generation the request was made under, and its answer.
    Loaded(u64, Result<Opened, LoadError>),
    ApproveClick {
        trusted: bool,
    },
    Approved(u64, Result<String, ApproveError>),
    /// Cancel, Esc, or the dialog closing by any other route.
    Dismissed,
    /// `false` while the link to the server is not live: nothing can be sent.
    Writes(bool),
}

/// The network call the page must make next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Dialog,
    Approve { nonce: String, hash: String },
}

enum Phase {
    Closed,
    Loading,
    Open {
        info: Opened,
        busy: bool,
        stale: Option<String>,
    },
}

pub struct Gate {
    state: GateState,
    /// Counts the dialogs asked for. A reply carries the number it was asked under, so an
    /// answer to a dialog the owner has since closed cannot act on the next one.
    generation: u64,
    phase: Phase,
    notice: Option<String>,
    /// The link is down. Clicks are ignored and the button is disabled.
    writes_off: bool,
    /// Set by an approval; the first push that replaces the button gives its status text focus.
    focus_status: bool,
    drawn: RefCell<Option<String>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            state: GateState::Hidden,
            generation: 0,
            phase: Phase::Closed,
            notice: None,
            writes_off: false,
            focus_status: false,
            drawn: RefCell::new(None),
        }
    }
}

#[derive(PartialEq)]
enum Effect {
    Show,
    Close,
    FocusCancel,
    FocusGate,
    /// The button is disabled (the link dropped), so focus goes to the container that holds
    /// the notice instead of falling to the page.
    FocusContainer,
    /// The link dropped with the dialog closed: if the gate button holds focus, it is about to
    /// be disabled, so focus goes to the container.
    LeaveButton,
}

const STALE: &str = "The plan changed after this dialog opened, or the approval expired. Close this dialog and reopen it to review the current plan.";
const DROPPED: &str = "The connection dropped, so the approval dialog was closed. Check the plan once it reconnects and approve again if needed.";
const FAILED: &str = "The approval was not accepted. Close this dialog and reopen it to try again.";

impl Gate {
    /// Feed one input. Returns the request the page must now make, if any, and draws the result.
    /// A request is returned for an approval only for a trusted click on Approve plan while the
    /// dialog is open and no approval is out.
    pub fn handle<D: Modal>(&mut self, dom: &D, input: Input) -> Option<Request> {
        let (request, effects) = self.step(input);
        // Read before the redraw disables the button, while the browser still says it has focus.
        if effects.contains(&Effect::LeaveButton) {
            if let (Some(b), Some(c)) = (dom.by_id(BUTTON_ID), dom.by_id(GATE_ID)) {
                dom.refocus_if_focused(&b, &c);
            }
        }
        self.draw(dom);
        for e in effects {
            let (id, run): (&str, fn(&D, &D::Node)) = match e {
                Effect::Show => (DIALOG_ID, D::show_modal),
                Effect::Close => (DIALOG_ID, D::close_modal),
                Effect::FocusCancel => (CANCEL_ID, D::focus),
                Effect::FocusGate => (BUTTON_ID, D::focus),
                Effect::FocusContainer => (GATE_ID, D::focus),
                Effect::LeaveButton => continue,
            };
            if let Some(n) = dom.by_id(id) {
                run(dom, &n);
            }
        }
        self.hand_focus_to_status(dom);
        request
    }

    /// The approved button is replaced by text, so focus would fall to the page. It goes to the
    /// text once, and only after an approval.
    fn hand_focus_to_status<D: Modal>(&mut self, dom: &D) {
        if !self.focus_status || label(self.state).control == Control::Button {
            return;
        }
        self.focus_status = false;
        if let Some(n) = dom.by_id(STATUS_ID).or_else(|| dom.by_id(GATE_ID)) {
            dom.focus(&n);
        }
    }

    /// The generation of the newest dialog request; the page tags its replies with it.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn step(&mut self, input: Input) -> (Option<Request>, Vec<Effect>) {
        if let Input::Loaded(g, _) | Input::Approved(g, _) = &input {
            if *g != self.generation {
                return (None, Vec::new());
            }
        }
        match (input, &mut self.phase) {
            (Input::State(s), phase) => {
                self.state = s;
                // No plan means nothing to approve: an open dialog, or one still loading,
                // goes with it, so Approve is never on screen for a plan that is not there.
                if s == GateState::Hidden && !matches!(phase, Phase::Closed) {
                    return self.drop_dialog();
                }
            }
            (Input::Writes(on), phase) => {
                self.writes_off = !on;
                if !on && !matches!(phase, Phase::Closed) {
                    let out = self.drop_dialog();
                    self.notice = Some(DROPPED.to_string());
                    return out;
                }
                if !on {
                    return (None, vec![Effect::LeaveButton]);
                }
            }
            (Input::GateClick { trusted: true }, Phase::Closed)
                if !self.writes_off && label(self.state).control == Control::Button =>
            {
                self.notice = None;
                self.focus_status = false;
                self.generation += 1;
                self.phase = Phase::Loading;
                return (Some(Request::Dialog), Vec::new());
            }
            (Input::Loaded(_, Ok(info)), Phase::Loading) => {
                self.phase = Phase::Open {
                    info,
                    busy: false,
                    stale: None,
                };
                return (None, vec![Effect::Show, Effect::FocusCancel]);
            }
            (Input::Loaded(_, Err(e)), Phase::Loading) => {
                self.phase = Phase::Closed;
                self.notice = Some(match e {
                    LoadError::NothingToApprove => {
                        "There is nothing to approve right now.".to_string()
                    }
                    LoadError::Refused(m) => m,
                });
            }
            (Input::ApproveClick { trusted: true }, Phase::Open { info, busy, stale })
                if !self.writes_off && !*busy && stale.is_none() =>
            {
                *busy = true;
                let request = Request::Approve {
                    nonce: info.nonce.clone(),
                    hash: info.hash.clone(),
                };
                return (Some(request), Vec::new());
            }
            (Input::Approved(_, Ok(_)), Phase::Open { .. }) => {
                self.focus_status = true;
                return self.close();
            }
            (Input::Approved(_, Err(e)), Phase::Open { busy, stale, .. }) => {
                *busy = false;
                *stale = Some(match e {
                    ApproveError::Stale => STALE.to_string(),
                    ApproveError::Failed => FAILED.to_string(),
                });
            }
            (Input::Dismissed, Phase::Open { .. }) => return self.close(),
            // Anything else (a synthetic click, a reply nobody asked for, a click on a closed
            // dialog) changes nothing.
            _ => {}
        }
        (None, Vec::new())
    }

    /// Closes the dialog because the page can no longer act on it. Any answer still on its way
    /// belongs to a dialog that no longer exists. The button may be gone or disabled, so focus
    /// goes to the container instead of the button `close` would name.
    fn drop_dialog(&mut self) -> (Option<Request>, Vec<Effect>) {
        self.generation += 1;
        let (request, effects) = self.close();
        let effects = effects
            .into_iter()
            .map(|e| match e {
                Effect::FocusGate => Effect::FocusContainer,
                other => other,
            })
            .collect();
        (request, effects)
    }

    fn close(&mut self) -> (Option<Request>, Vec<Effect>) {
        self.phase = Phase::Closed;
        self.notice = None;
        (None, vec![Effect::Close, Effect::FocusGate])
    }

    fn draw<D: Modal>(&self, dom: &D) {
        if let Some(container) = dom.by_id(GATE_ID) {
            self.draw_control(dom, &container);
        }
        self.draw_dialog(dom);
        if let Some(b) = dom.by_id(BUTTON_ID) {
            dom.set_disabled(&b, self.button_disabled());
        }
    }

    /// The one place that decides whether the gate button is off, so a new reason is added
    /// here and cannot be undone by a redraw that knows only some of them.
    fn button_disabled(&self) -> bool {
        self.writes_off || label(self.state).control != Control::Button
    }

    /// Rebuilt only when what it shows changes, so a push that repeats the state keeps the
    /// same button node and its focus.
    fn draw_control<D: Modal>(&self, dom: &D, container: &D::Node) {
        let l = label(self.state);
        let key = format!("{l:?}|{:?}", self.notice);
        if self.drawn.borrow().as_deref() == Some(key.as_str()) {
            return;
        }
        *self.drawn.borrow_mut() = Some(key);
        dom.clear(container);
        let node = match l.control {
            Control::Absent => return,
            Control::Status => {
                let p = dom.create("p");
                dom.set_attr(&p, "id", STATUS_ID);
                // Focusable by script only, so it is never an extra tab stop.
                dom.set_attr(&p, "tabindex", "-1");
                p
            }
            Control::Button => {
                let b = dom.create("button");
                dom.set_attr(&b, "type", "button");
                dom.set_attr(&b, "id", BUTTON_ID);
                b
            }
        };
        dom.set_text(&node, &l.text);
        dom.append(container, node);
        if let Some(n) = &self.notice {
            let p = dom.create("p");
            dom.set_attr(&p, "role", "alert");
            dom.set_text(&p, n);
            dom.append(container, p);
        }
    }

    fn draw_dialog<D: Modal>(&self, dom: &D) {
        let (plan, info, note, locked) = match &self.phase {
            Phase::Open { info, busy, stale } => (
                info.plan_text.as_str(),
                describe(info),
                stale.clone().unwrap_or_default(),
                *busy || stale.is_some(),
            ),
            _ => ("", String::new(), String::new(), true),
        };
        for (id, text) in [
            (PLAN_ID, plan),
            (INFO_ID, info.as_str()),
            (NOTE_ID, note.as_str()),
        ] {
            if let Some(n) = dom.by_id(id) {
                dom.set_text(&n, text);
            }
        }
        if let Some(n) = dom.by_id(APPROVE_ID) {
            dom.set_disabled(&n, locked);
        }
    }
}

/// Names the one line approval changes, and what it will read.
fn describe(info: &Opened) -> String {
    let line = info
        .plan_text
        .lines()
        .nth(info.ticked_line - 1)
        .unwrap_or_default();
    format!(
        "Approving ticks line {} of plan.md. That line will read: {line}. Plan hash {}.",
        info.ticked_line, info.short_hash
    )
}

#[cfg(test)]
#[path = "gate_testkit.rs"]
mod testkit;

#[cfg(test)]
#[path = "gate_noplan_tests.rs"]
mod noplan_tests;

#[cfg(test)]
#[path = "gate_writes_tests.rs"]
mod writes_tests;

#[cfg(test)]
mod tests {
    use super::testkit::Page;
    use super::*;
    use monitor_core::gate::{derive_gate, ApprovalDate, BlobHash};
    use proptest::prelude::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
    const TICKED: &str = "# Plan\r\n- [x] Plan approved\n<script>alert(1)</script>\n";

    fn opened() -> Opened {
        Opened {
            nonce: "n".repeat(32),
            plan_text: TICKED.into(),
            hash: HASH.into(),
            short_hash: HASH[..8].into(),
            ticked_line: 2,
        }
    }

    fn review() -> GateState {
        GateState::ReviewAndApprove
    }

    /// A gate that has the state, was clicked by a person, and got its dialog.
    fn open_dialog() -> (Gate, Page) {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        assert_eq!(
            g.handle(&page, Input::GateClick { trusted: true }),
            Some(Request::Dialog)
        );
        assert_eq!(g.handle(&page, Input::Loaded(1, Ok(opened()))), None);
        (g, page)
    }

    #[test]
    fn no_plan_means_no_control_in_the_dom() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(GateState::Hidden));
        assert!(page.gate_children().is_empty());
        g.handle(&page, Input::State(review()));
        assert_eq!(page.gate_children().len(), 1);
        g.handle(&page, Input::State(GateState::Hidden));
        assert!(page.gate_children().is_empty(), "no space is kept either");
    }

    #[test]
    fn review_and_approve_is_an_enabled_button() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        let b = page.gate_children()[0];
        assert_eq!(page.tags()[b], "button");
        assert_eq!(page.nodes.borrow()[b].text, "Review and approve plan");
        assert_eq!(page.id_of(b), BUTTON_ID);
        assert!(!page.nodes.borrow()[b].disabled);
    }

    #[test]
    fn plan_changed_and_a_ticked_line_with_no_marker_both_read_re_approve_as_a_button() {
        let h = BlobHash::of_blob(b"plan");
        let stale_marker = monitor_core::gate::Marker {
            date: ApprovalDate::new(1, 12, 2026).unwrap(),
            hash: BlobHash::of_blob(b"older"),
        }
        .format();
        for state in [
            derive_gate(Some(&h), false, Some(stale_marker.as_bytes())),
            derive_gate(Some(&h), true, None),
        ] {
            let page = Page::new();
            let mut g = Gate::default();
            g.handle(&page, Input::State(state));
            let b = page.gate_children()[0];
            assert_eq!(page.tags()[b], "button", "{state:?}");
            assert_eq!(page.nodes.borrow()[b].text, "Plan changed: re-approve");
            assert!(!page.nodes.borrow()[b].disabled);
        }
    }

    #[test]
    fn approved_is_text_with_the_date_and_a_click_cannot_open_the_dialog() {
        let page = Page::new();
        let mut g = Gate::default();
        let date = ApprovalDate::new(2, 12, 2026).unwrap();
        g.handle(&page, Input::State(GateState::Approved { date }));
        let c = page.gate_children()[0];
        assert_ne!(page.tags()[c], "button");
        assert_eq!(page.nodes.borrow()[c].text, "Plan approved 02/12/2026");
        assert_eq!(g.handle(&page, Input::GateClick { trusted: true }), None);
        assert!(page.log().is_empty());
    }

    #[test]
    fn an_unreadable_marker_is_text_and_a_click_cannot_open_the_dialog() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        g.handle(&page, Input::State(GateState::Unreadable));
        let kids = page.gate_children();
        assert_eq!(kids.len(), 1);
        assert_eq!(page.tags()[kids[0]], "p");
        assert_eq!(
            page.nodes.borrow()[kids[0]].text,
            "Approval marker unreadable: check docs/plan/APPROVED"
        );
        assert_eq!(g.handle(&page, Input::GateClick { trusted: true }), None);
        assert!(page.log().is_empty());
    }

    #[test]
    fn a_synthetic_click_on_the_gate_does_nothing() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        assert_eq!(g.handle(&page, Input::GateClick { trusted: false }), None);
        assert_eq!(
            g.handle(&page, Input::Loaded(1, Ok(opened()))),
            None,
            "a reply nobody asked for opens nothing"
        );
        assert!(page.log().is_empty());
    }

    #[test]
    fn opening_the_dialog_sends_no_approval_and_puts_focus_on_cancel() {
        let (_g, page) = open_dialog();
        assert_eq!(page.log(), ["show_modal", "focus gate-cancel"]);
    }

    #[test]
    fn the_dialog_shows_the_ticked_plan_as_text_and_names_the_ticked_line() {
        let (_g, page) = open_dialog();
        assert_eq!(page.text_of(PLAN_ID), TICKED);
        let info = page.text_of(INFO_ID);
        assert!(info.contains("0123456"), "{info}");
        assert!(info.contains("line 2"), "{info}");
        assert!(info.contains("- [x] Plan approved"), "{info}");
        assert!(
            page.tags().iter().all(|t| t != "script"),
            "planted markup stays text"
        );
        assert!(!page.disabled(APPROVE_ID) && !page.disabled(CANCEL_ID));
    }

    #[test]
    fn only_a_trusted_click_on_approve_sends_the_approval_for_the_shown_hash() {
        let (mut g, page) = open_dialog();
        assert_eq!(
            g.handle(&page, Input::ApproveClick { trusted: false }),
            None
        );
        let sent = g.handle(&page, Input::ApproveClick { trusted: true });
        assert_eq!(
            sent,
            Some(Request::Approve {
                nonce: "n".repeat(32),
                hash: HASH.into()
            })
        );
        assert!(page.disabled(APPROVE_ID), "no second click while it is out");
        assert_eq!(g.handle(&page, Input::ApproveClick { trusted: true }), None);
    }

    #[test]
    fn cancel_and_esc_send_nothing_and_return_focus_to_the_gate_button() {
        for _ in 0..2 {
            let (mut g, page) = open_dialog();
            page.clear_log();
            assert_eq!(g.handle(&page, Input::Dismissed), None);
            assert_eq!(page.log(), ["close_modal", "focus gate-button"]);
            // The native close event that follows our own close changes nothing.
            page.clear_log();
            assert_eq!(g.handle(&page, Input::Dismissed), None);
            assert!(page.log().is_empty());
            assert_eq!(
                g.handle(&page, Input::ApproveClick { trusted: true }),
                None,
                "approve does nothing once the dialog is closed"
            );
        }
    }

    #[test]
    fn a_stale_plan_tells_the_owner_to_reopen_and_cannot_be_approved_again() {
        let (mut g, page) = open_dialog();
        g.handle(&page, Input::ApproveClick { trusted: true });
        assert_eq!(
            g.handle(&page, Input::Approved(1, Err(ApproveError::Stale))),
            None
        );
        assert!(page.text_of(NOTE_ID).contains("reopen"));
        assert!(page.disabled(APPROVE_ID));
        assert_eq!(g.handle(&page, Input::ApproveClick { trusted: true }), None);
        assert!(!page.disabled(CANCEL_ID), "the owner can still close it");
        page.clear_log();
        g.handle(&page, Input::Dismissed);
        assert_eq!(page.log(), ["close_modal", "focus gate-button"]);
    }

    #[test]
    fn a_successful_approval_closes_the_dialog_and_returns_focus() {
        let (mut g, page) = open_dialog();
        g.handle(&page, Input::ApproveClick { trusted: true });
        page.clear_log();
        g.handle(&page, Input::Approved(1, Ok("02/12/2026".into())));
        assert_eq!(page.log(), ["close_modal", "focus gate-button"]);
    }

    #[test]
    fn once_approved_the_replaced_button_hands_focus_to_the_status_text() {
        let (mut g, page) = open_dialog();
        g.handle(&page, Input::ApproveClick { trusted: true });
        g.handle(&page, Input::Approved(1, Ok("02/12/2026".into())));
        page.clear_log();
        let date = ApprovalDate::new(2, 12, 2026).unwrap();
        g.handle(&page, Input::State(GateState::Approved { date }));
        assert_eq!(page.log(), ["focus gate-status"]);
        let c = page.gate_children()[0];
        assert_eq!(page.attr(c, "tabindex").as_deref(), Some("-1"));
        // Later pushes do not take focus again.
        page.clear_log();
        g.handle(&page, Input::State(GateState::Hidden));
        assert!(page.log().is_empty());
    }

    #[test]
    fn a_dismissed_dialog_never_moves_focus_to_a_later_status() {
        let (mut g, page) = open_dialog();
        g.handle(&page, Input::Dismissed);
        page.clear_log();
        let date = ApprovalDate::new(2, 12, 2026).unwrap();
        g.handle(&page, Input::State(GateState::Approved { date }));
        assert!(page.log().is_empty());
    }

    #[test]
    fn a_dialog_the_server_refuses_shows_a_notice_and_opens_nothing() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        g.handle(&page, Input::GateClick { trusted: true });
        g.handle(&page, Input::Loaded(1, Err(LoadError::NothingToApprove)));
        assert!(page.log().is_empty());
        let kids = page.gate_children();
        assert_eq!(kids.len(), 2, "the button and a notice");
        assert_eq!(page.attr(kids[1], "role").as_deref(), Some("alert"));
        // And the button works again.
        assert_eq!(
            g.handle(&page, Input::GateClick { trusted: true }),
            Some(Request::Dialog)
        );
    }

    #[test]
    fn a_new_state_keeps_the_same_button_node_when_nothing_changed() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        let before = page.gate_children();
        g.handle(&page, Input::State(review()));
        assert_eq!(
            page.gate_children(),
            before,
            "focus would be lost otherwise"
        );
    }

    #[test]
    fn a_reply_from_a_closed_dialog_never_touches_the_next_one() {
        let (mut g, page) = open_dialog();
        let first = g.generation();
        g.handle(&page, Input::ApproveClick { trusted: true });
        g.handle(&page, Input::Dismissed);
        assert_eq!(
            g.handle(&page, Input::GateClick { trusted: true }),
            Some(Request::Dialog)
        );
        assert_ne!(g.generation(), first);
        // The old dialog's approval answer arrives while the new one is loading, then open.
        g.handle(&page, Input::Approved(first, Ok("02/12/2026".into())));
        g.handle(&page, Input::Loaded(g.generation(), Ok(opened())));
        page.clear_log();
        g.handle(&page, Input::Approved(first, Ok("02/12/2026".into())));
        g.handle(&page, Input::Approved(first, Err(ApproveError::Stale)));
        g.handle(
            &page,
            Input::Loaded(first, Err(LoadError::NothingToApprove)),
        );
        assert!(page.log().is_empty(), "{:?}", page.log());
        assert!(!page.disabled(APPROVE_ID), "the new dialog is untouched");
        assert!(page.text_of(NOTE_ID).is_empty());
    }

    #[test]
    fn a_late_dialog_reply_does_not_open_a_dialog_the_owner_dismissed() {
        let page = Page::new();
        let mut g = Gate::default();
        g.handle(&page, Input::State(review()));
        g.handle(&page, Input::GateClick { trusted: true });
        let old = g.generation();
        g.handle(&page, Input::Loaded(old, Err(LoadError::NothingToApprove)));
        g.handle(&page, Input::GateClick { trusted: true });
        g.handle(&page, Input::Loaded(old, Ok(opened())));
        assert!(page.log().is_empty(), "the second request is still out");
    }

    #[test]
    fn a_refusal_for_a_fence_or_heading_or_lone_cr_names_those_causes() {
        let m = parse_dialog_reply(422, r#"{"reason":"approval_line_missing"}"#);
        let Err(LoadError::Refused(m)) = m else {
            panic!()
        };
        for word in ["heading", "code fence", "carriage return"] {
            assert!(m.contains(word), "{m}");
        }
    }

    /// Which dialog a reply answers, relative to the newest one, so a matching reply stays
    /// likely at any depth.
    #[derive(Debug, Clone, Copy)]
    enum Tag {
        Current,
        Previous,
    }

    /// An input whose reply tags are still relative; `resolve` turns them into generations.
    #[derive(Debug, Clone)]
    enum Step {
        Plain(Input),
        Loaded(Tag, Result<Opened, LoadError>),
        Approved(Tag, Result<String, ApproveError>),
    }

    fn resolve(step: Step, g: &Gate) -> Input {
        let at = |t: Tag| match t {
            Tag::Current => g.generation(),
            Tag::Previous => g.generation().wrapping_sub(1),
        };
        match step {
            Step::Plain(i) => i,
            Step::Loaded(t, r) => Input::Loaded(at(t), r),
            Step::Approved(t, r) => Input::Approved(at(t), r),
        }
    }

    fn any_step() -> impl Strategy<Value = Step> {
        let tag = prop_oneof![3 => Just(Tag::Current), 1 => Just(Tag::Previous)];
        let trusted = prop_oneof![3 => Just(true), 1 => Just(false)];
        prop_oneof![
            Just(Step::Plain(Input::State(GateState::Hidden))),
            Just(Step::Plain(Input::State(GateState::ReviewAndApprove))),
            Just(Step::Plain(Input::State(GateState::PlanChanged))),
            Just(Step::Plain(Input::State(GateState::Unreadable))),
            trusted
                .clone()
                .prop_map(|trusted| Step::Plain(Input::GateClick { trusted })),
            tag.clone().prop_map(|t| Step::Loaded(t, Ok(opened()))),
            tag.clone()
                .prop_map(|t| Step::Loaded(t, Err(LoadError::NothingToApprove))),
            trusted.prop_map(|trusted| Step::Plain(Input::ApproveClick { trusted })),
            tag.clone()
                .prop_map(|t| Step::Approved(t, Ok("02/12/2026".into()))),
            tag.clone()
                .prop_map(|t| Step::Approved(t, Err(ApproveError::Stale))),
            tag.prop_map(|t| Step::Approved(t, Err(ApproveError::Failed))),
            Just(Step::Plain(Input::Dismissed)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn an_approval_is_requested_only_by_a_trusted_click_and_once_per_dialog(
            steps in proptest::collection::vec(any_step(), 0..40)
        ) {
            let page = Page::new();
            let mut g = Gate::default();
            let mut dialogs = 0usize;
            let mut approvals = 0usize;
            for step in steps {
                let i = resolve(step, &g);
                let sent = g.handle(&page, i.clone());
                match sent {
                    Some(Request::Approve { .. }) => {
                        prop_assert_eq!(&i, &Input::ApproveClick { trusted: true });
                        approvals += 1;
                    }
                    Some(Request::Dialog) => {
                        prop_assert_eq!(&i, &Input::GateClick { trusted: true });
                        dialogs += 1;
                    }
                    None => {}
                }
                prop_assert!(approvals <= dialogs, "one approval at most per dialog request");
            }
        }
    }

    /// The generated runs still reach an approval after four or more dialogs, so the later
    /// part of a run is not dead input.
    #[test]
    fn generated_runs_still_open_and_approve_at_depth() {
        use proptest::strategy::ValueTree;
        use proptest::test_runner::TestRunner;
        // A fixed seed makes reaching depth reproducible rather than load- or luck-dependent.
        let mut runner = TestRunner::deterministic();
        let strategy = proptest::collection::vec(any_step(), 80..120);
        let (mut approved, mut opened_deep) = (0, 0);
        for _ in 0..512 {
            let steps = strategy.new_tree(&mut runner).expect("tree").current();
            let page = Page::new();
            let mut g = Gate::default();
            let mut dialogs = 0;
            for s in steps {
                let i = resolve(s, &g);
                let loading = matches!(g.phase, Phase::Loading);
                match g.handle(&page, i) {
                    Some(Request::Dialog) => dialogs += 1,
                    Some(Request::Approve { .. }) if dialogs >= 4 => approved += 1,
                    _ => {}
                }
                if dialogs >= 4 && loading && matches!(g.phase, Phase::Open { .. }) {
                    opened_deep += 1;
                }
            }
        }
        assert!(opened_deep > 0, "no dialog opened at depth");
        assert!(approved > 0, "no approval sent at depth");
    }
}
