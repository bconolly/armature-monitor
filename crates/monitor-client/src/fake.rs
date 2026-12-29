//! In-memory DOM for tests: records every node created and its text.

use crate::Dom;
use std::cell::RefCell;

#[derive(Debug, Default, Clone)]
pub struct Node {
    pub tag: String,
    pub text: String,
    pub children: Vec<usize>,
    pub attrs: Vec<(String, String)>,
}

#[derive(Default)]
pub struct FakeDom {
    pub nodes: RefCell<Vec<Node>>,
}

impl FakeDom {
    /// A dom holding the four containers the client draws into.
    pub fn with_containers() -> Self {
        let d = Self::default();
        for tag in ["ul", "div", "div", "div"] {
            d.create(tag);
        }
        d
    }

    pub fn tags(&self) -> Vec<String> {
        self.nodes.borrow().iter().map(|n| n.tag.clone()).collect()
    }

    pub fn texts(&self) -> Vec<String> {
        self.nodes.borrow().iter().map(|n| n.text.clone()).collect()
    }

    pub fn attr_of(&self, id: usize, name: &str) -> Option<String> {
        let n = self.nodes.borrow();
        n[id]
            .attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    pub fn children_of(&self, id: usize) -> Vec<usize> {
        self.nodes.borrow()[id].children.clone()
    }

    /// The text of each child of `id`, in order.
    pub fn child_texts(&self, id: usize) -> Vec<String> {
        let t = self.texts();
        self.children_of(id).iter().map(|c| t[*c].clone()).collect()
    }
}

impl Dom for FakeDom {
    type Node = usize;

    fn by_id(&self, id: &str) -> Option<usize> {
        match id {
            crate::roster::LIST_ID => Some(0),
            crate::code::PANEL_ID => Some(1),
            crate::lane::LANE_ID => Some(2),
            crate::roster::LIVE_ID => Some(3),
            _ => None,
        }
    }

    fn create(&self, tag: &str) -> usize {
        let mut n = self.nodes.borrow_mut();
        n.push(Node {
            tag: tag.to_string(),
            ..Node::default()
        });
        n.len() - 1
    }

    fn set_text(&self, node: &usize, text: &str) {
        self.nodes.borrow_mut()[*node].text = text.to_string();
    }

    fn set_attr(&self, node: &usize, name: &'static str, value: &str) {
        let mut n = self.nodes.borrow_mut();
        let attrs = &mut n[*node].attrs;
        attrs.retain(|(k, _)| k != name);
        attrs.push((name.to_string(), value.to_string()));
    }

    fn append(&self, parent: &usize, child: usize) {
        self.nodes.borrow_mut()[*parent].children.push(child);
    }

    fn clear(&self, node: &usize) {
        let mut n = self.nodes.borrow_mut();
        n[*node].text.clear();
        n[*node].children.clear();
    }
}
