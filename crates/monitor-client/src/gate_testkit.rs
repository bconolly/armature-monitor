//! An in-memory page for the gate tests: a `Dom` that also records the dialog calls in order.

use super::*;
use std::cell::RefCell;

#[derive(Default, Clone)]
pub(super) struct N {
    tag: String,
    pub(super) text: String,
    attrs: Vec<(String, String)>,
    kids: Vec<usize>,
    pub(super) disabled: bool,
}

/// A dom that records the dialog calls in order.
#[derive(Default)]
pub(super) struct Page {
    pub(super) nodes: RefCell<Vec<N>>,
    log: RefCell<Vec<String>>,
    focused: RefCell<String>,
}

impl Page {
    pub(super) fn new() -> Self {
        let p = Self::default();
        for (tag, id) in [
            ("section", GATE_ID),
            ("dialog", DIALOG_ID),
            ("p", INFO_ID),
            ("p", NOTE_ID),
            ("pre", PLAN_ID),
            ("button", CANCEL_ID),
            ("button", APPROVE_ID),
        ] {
            let n = p.create(tag);
            p.set_attr(&n, "id", id);
        }
        p
    }
    pub(super) fn id_of(&self, n: usize) -> String {
        self.attr(n, "id").unwrap_or_default()
    }
    pub(super) fn attr(&self, n: usize, k: &str) -> Option<String> {
        self.nodes.borrow()[n]
            .attrs
            .iter()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.clone())
    }
    pub(super) fn text_of(&self, id: &str) -> String {
        self.nodes.borrow()[self.by_id(id).unwrap()].text.clone()
    }
    pub(super) fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
    pub(super) fn clear_log(&self) {
        self.log.borrow_mut().clear();
    }
    pub(super) fn gate_children(&self) -> Vec<usize> {
        self.nodes.borrow()[self.by_id(GATE_ID).unwrap()]
            .kids
            .clone()
    }
    pub(super) fn disabled(&self, id: &str) -> bool {
        self.nodes.borrow()[self.by_id(id).unwrap()].disabled
    }
    pub(super) fn tags(&self) -> Vec<String> {
        self.nodes.borrow().iter().map(|n| n.tag.clone()).collect()
    }
}

impl Dom for Page {
    type Node = usize;
    fn by_id(&self, id: &str) -> Option<usize> {
        (0..self.nodes.borrow().len())
            .rev()
            .find(|n| self.attr(*n, "id").as_deref() == Some(id))
            .filter(|n| !self.detached(*n))
    }
    fn create(&self, tag: &str) -> usize {
        let mut n = self.nodes.borrow_mut();
        n.push(N {
            tag: tag.into(),
            ..N::default()
        });
        n.len() - 1
    }
    fn set_text(&self, node: &usize, text: &str) {
        self.nodes.borrow_mut()[*node].text = text.into();
    }
    fn set_attr(&self, node: &usize, name: &'static str, value: &str) {
        let mut n = self.nodes.borrow_mut();
        n[*node].attrs.retain(|(k, _)| k != name);
        n[*node].attrs.push((name.into(), value.into()));
    }
    fn append(&self, parent: &usize, child: usize) {
        self.nodes.borrow_mut()[*parent].kids.push(child);
    }
    fn clear(&self, node: &usize) {
        let mut n = self.nodes.borrow_mut();
        n[*node].text.clear();
        n[*node].kids.clear();
    }
}

impl Page {
    /// A node that was created but is neither a fixture nor under the gate container.
    fn detached(&self, n: usize) -> bool {
        if n < 7 {
            return false;
        }
        let nodes = self.nodes.borrow();
        !nodes[0].kids.contains(&n)
    }
}

impl Modal for Page {
    fn show_modal(&self, _: &usize) {
        self.log.borrow_mut().push("show_modal".into());
    }
    fn close_modal(&self, _: &usize) {
        self.log.borrow_mut().push("close_modal".into());
    }
    fn focus(&self, node: &usize) {
        let id = self.id_of(*node);
        self.log.borrow_mut().push(format!("focus {id}"));
        *self.focused.borrow_mut() = id;
    }
    fn refocus_if_focused(&self, from: &usize, to: &usize) {
        if *self.focused.borrow() == self.id_of(*from) {
            self.focus(to);
        }
    }
    fn set_disabled(&self, node: &usize, d: bool) {
        self.nodes.borrow_mut()[*node].disabled = d;
    }
}
