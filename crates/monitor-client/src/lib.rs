//! Browser client: follows the `/ws` socket, keeps a `Snapshot` and draws the
//! agent roster and the recent edits as plain DOM. Everything that decides
//! what to show is plain Rust and tested natively; the browser glue is in
//! `web` (wasm32 only).

pub mod code;
pub mod net;
pub mod roster;

use monitor_core::Snapshot;

/// The only DOM operations the client uses. There is deliberately no way to
/// set markup: every string reaches the page as text.
pub trait Dom {
    type Node;
    fn by_id(&self, id: &str) -> Option<Self::Node>;
    fn create(&self, tag: &str) -> Self::Node;
    fn set_text(&self, node: &Self::Node, text: &str);
    fn append(&self, parent: &Self::Node, child: Self::Node);
    fn clear(&self, node: &Self::Node);
}

/// Redraw both panels from the snapshot. A missing container is skipped.
pub fn render<D: Dom>(dom: &D, snap: &Snapshot) {
    if let Some(list) = dom.by_id(roster::LIST_ID) {
        roster::render(dom, &list, &roster::rows(snap));
    }
    if let Some(panel) = dom.by_id(code::PANEL_ID) {
        code::render(dom, &panel, &code::blocks(snap));
    }
}

#[cfg(test)]
pub(crate) mod fake;
