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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The gate state the server last pushed.
    State(GateState),
    GateClick {
        trusted: bool,
    },
    Loaded(Result<Opened, LoadError>),
    ApproveClick {
        trusted: bool,
    },
    Approved(Result<String, ApproveError>),
    /// Cancel, Esc, or the dialog closing by any other route.
    Dismissed,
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
    phase: Phase,
    notice: Option<String>,
    drawn: RefCell<Option<String>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            state: GateState::Hidden,
            phase: Phase::Closed,
            notice: None,
            drawn: RefCell::new(None),
        }
    }
}

enum Effect {
    Show,
    Close,
    FocusCancel,
    FocusGate,
}

const STALE: &str = "The plan changed after this dialog opened, or the approval expired. Close this dialog and reopen it to review the current plan.";
const FAILED: &str = "The approval was not accepted. Close this dialog and reopen it to try again.";

impl Gate {
    /// Feed one input. Returns the request the page must now make, if any, and draws the result.
    /// A request is returned for an approval only for a trusted click on Approve plan while the
    /// dialog is open and no approval is out.
    pub fn handle<D: Modal>(&mut self, dom: &D, input: Input) -> Option<Request> {
        let (request, effects) = self.step(input);
        self.draw(dom);
        for e in effects {
            let (id, run): (&str, fn(&D, &D::Node)) = match e {
                Effect::Show => (DIALOG_ID, D::show_modal),
                Effect::Close => (DIALOG_ID, D::close_modal),
                Effect::FocusCancel => (CANCEL_ID, D::focus),
                Effect::FocusGate => (BUTTON_ID, D::focus),
            };
            if let Some(n) = dom.by_id(id) {
                run(dom, &n);
            }
        }
        request
    }

    fn step(&mut self, input: Input) -> (Option<Request>, Vec<Effect>) {
        match (input, &mut self.phase) {
            (Input::State(s), _) => self.state = s,
            (Input::GateClick { trusted: true }, Phase::Closed)
                if label(self.state).control == Control::Button =>
            {
                self.notice = None;
                self.phase = Phase::Loading;
                return (Some(Request::Dialog), Vec::new());
            }
            (Input::Loaded(Ok(info)), Phase::Loading) => {
                self.phase = Phase::Open {
                    info,
                    busy: false,
                    stale: None,
                };
                return (None, vec![Effect::Show, Effect::FocusCancel]);
            }
            (Input::Loaded(Err(e)), Phase::Loading) => {
                self.phase = Phase::Closed;
                self.notice = Some(match e {
                    LoadError::NothingToApprove => {
                        "There is nothing to approve right now.".to_string()
                    }
                    LoadError::Refused(m) => m,
                });
            }
            (Input::ApproveClick { trusted: true }, Phase::Open { info, busy, stale })
                if !*busy && stale.is_none() =>
            {
                *busy = true;
                let request = Request::Approve {
                    nonce: info.nonce.clone(),
                    hash: info.hash.clone(),
                };
                return (Some(request), Vec::new());
            }
            (Input::Approved(Ok(_)), Phase::Open { .. }) => return self.close(),
            (Input::Approved(Err(e)), Phase::Open { busy, stale, .. }) => {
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
            Control::Status => dom.create("p"),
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
