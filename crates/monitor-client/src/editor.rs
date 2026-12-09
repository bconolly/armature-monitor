//! The plan editor on the page. What it may do comes from `monitor_core::editor`; this module
//! draws that state as text and hands back the one request to make.
//!
//! The textarea is written only when the state machine's text differs from what the box
//! already holds, so a push from the socket never moves the owner's caret or text.

// A sibling file, not an `editor/` directory: the markup scan in `lib.rs` reads `src` flat.
#[path = "editor_reply.rs"]
mod reply;

pub use reply::{parse_list_reply, parse_put_reply, parse_read_reply, put_body};

use crate::Dom;
use monitor_core::diff::DiffKind;
use monitor_core::editor::{Editor, View};
pub use monitor_core::editor::{Event, Request};
use std::cell::RefCell;

/// The whole editor section; hidden while there is no plan.
pub const SECTION_ID: &str = "editor";
pub const DOCS_ID: &str = "editor-docs";
pub const LABEL_ID: &str = "editor-label";
pub const TEXT_ID: &str = "editor-text";
pub const REVIEW_ID: &str = "editor-review";
pub const SAVE_ID: &str = "editor-save";
pub const RELOAD_ID: &str = "editor-reload";
pub const NOTE_ID: &str = "editor-note";
pub const DIFF_ID: &str = "editor-diff";
/// Where focus goes when the editor section is hidden while it holds focus.
pub const BANNER_ID: &str = "banner";
/// Set on each document button; the value is one of the five allow-listed names.
pub const DOC_ATTR: &str = "data-doc";

/// The form operations the plain `Dom` does not have.
pub trait Form: Dom {
    fn set_value(&self, node: &Self::Node, value: &str);
    fn set_enabled(&self, node: &Self::Node, enabled: bool);
    fn set_hidden(&self, node: &Self::Node, hidden: bool);
    /// Move keyboard focus to `to` when it is now inside `from`, so hiding `from` does not
    /// drop focus to the page body.
    fn refocus_if_inside(&self, from: &Self::Node, to: &Self::Node);
}

#[derive(Default)]
pub struct EditorUi {
    core: Editor,
    /// The link is down: Save is disabled and a save event is dropped.
    writes_off: bool,
    /// There is no plan: the section is hidden and nothing can be saved. Text the owner typed
    /// stays in the box, so a plan that is briefly unreadable does not cost them their work.
    no_plan: bool,
    /// What the textarea holds, so a redraw does not rewrite it.
    shown: RefCell<Option<String>>,
    /// What the list and diff were last built from.
    drawn: RefCell<(String, String)>,
}

impl EditorUi {
    /// Feed one event; returns the request the page must make, and draws the result.
    pub fn handle<D: Form>(&mut self, dom: &D, event: Event) -> Option<Request> {
        if let Event::Edit(t) = &event {
            // The box already holds this text; it came from there.
            *self.shown.borrow_mut() = Some(t.clone());
        }
        if (self.writes_off || self.no_plan) && event == Event::Save {
            return None;
        }
        let request = self.core.step(event);
        self.draw(dom, &self.core.view());
        request
    }

    /// Turn writes off (the link dropped) or back on (a fresh snapshot arrived), and redraw.
    pub fn set_writes_off<D: Form>(&mut self, dom: &D, off: bool) {
        self.writes_off = off;
        self.draw(dom, &self.core.view());
    }

    /// Show the editor (a plan exists) or hide it and switch Save off (none does), and redraw.
    pub fn set_plan_present<D: Form>(&mut self, dom: &D, present: bool) {
        self.no_plan = !present;
        self.draw(dom, &self.core.view());
    }

    /// The generation a read just sent was issued under; its reply is tagged with it.
    pub fn read_generation(&self) -> u64 {
        self.core.read_generation()
    }

    fn draw<D: Form>(&self, dom: &D, v: &View) {
        if let Some(section) = dom.by_id(SECTION_ID) {
            if self.no_plan {
                if let Some(banner) = dom.by_id(BANNER_ID) {
                    dom.refocus_if_inside(&section, &banner);
                }
            }
            dom.set_hidden(&section, self.no_plan);
        }
        self.draw_docs(dom, v);
        if let Some(l) = dom.by_id(LABEL_ID) {
            let name = v.current.as_deref().unwrap_or("document");
            dom.set_text(&l, &format!("Edit {name}"));
        }
        if let Some(t) = dom.by_id(TEXT_ID) {
            if self.shown.borrow().as_deref() != Some(v.text.as_str()) {
                dom.set_value(&t, &v.text);
                *self.shown.borrow_mut() = Some(v.text.clone());
            }
            dom.set_enabled(&t, v.can_edit);
        }
        for (id, on) in [
            (REVIEW_ID, v.can_review),
            (SAVE_ID, v.can_save && !self.writes_off && !self.no_plan),
            (RELOAD_ID, v.can_reload),
        ] {
            if let Some(b) = dom.by_id(id) {
                dom.set_enabled(&b, on);
            }
        }
        if let Some(n) = dom.by_id(NOTE_ID) {
            dom.set_text(&n, v.notice.as_deref().unwrap_or_default());
        }
        self.draw_diff(dom, v);
    }

    fn draw_docs<D: Form>(&self, dom: &D, v: &View) {
        let Some(list) = dom.by_id(DOCS_ID) else {
            return;
        };
        let key = format!("{:?}|{:?}|{}", v.docs, v.current, v.can_pick);
        if self.drawn.borrow().0 == key {
            return;
        }
        self.drawn.borrow_mut().0 = key;
        dom.clear(&list);
        for name in &v.docs {
            let li = dom.create("li");
            let b = dom.create("button");
            dom.set_attr(&b, "type", "button");
            dom.set_attr(&b, DOC_ATTR, name);
            if v.current.as_deref() == Some(name) {
                dom.set_attr(&b, "aria-current", "true");
            }
            dom.set_text(&b, name);
            dom.set_enabled(&b, v.can_pick);
            dom.append(&li, b);
            dom.append(&list, li);
        }
    }

    /// Each line carries its sign as text, so the change is not shown by colour alone.
    fn draw_diff<D: Form>(&self, dom: &D, v: &View) {
        let Some(pane) = dom.by_id(DIFF_ID) else {
            return;
        };
        let key = format!("{:?}", v.diff);
        if self.drawn.borrow().1 == key {
            return;
        }
        self.drawn.borrow_mut().1 = key;
        dom.clear(&pane);
        for l in &v.diff {
            let (sign, class) = match l.kind {
                DiffKind::Added => ("+", "add"),
                DiffKind::Removed => ("-", "del"),
                DiffKind::Context => (" ", "ctx"),
            };
            let row = dom.create("div");
            dom.set_attr(&row, "class", class);
            dom.set_text(&row, &format!("{sign} {}", l.text));
            dom.append(&pane, row);
        }
    }
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
