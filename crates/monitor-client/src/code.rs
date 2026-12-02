//! The code panel: the most recent edits, newest first, as plain text.

use crate::Dom;
use monitor_core::Snapshot;

pub const PANEL_ID: &str = "code";
pub const MAX_BLOCKS: usize = 10;
pub const MAX_LINES: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub header: String,
    pub body: String,
}

pub fn blocks(snap: &Snapshot) -> Vec<Block> {
    snap.recent_edits
        .iter()
        .rev()
        .take(MAX_BLOCKS)
        .map(|e| Block {
            header: match &e.agent {
                Some(a) => format!("{} by {a}", e.path),
                None => e.path.clone(),
            },
            body: cut(&e.new),
        })
        .collect()
}

fn cut(text: &str) -> String {
    let total = text.lines().count();
    if total <= MAX_LINES {
        return text.to_string();
    }
    let mut out: Vec<String> = text.lines().take(MAX_LINES).map(String::from).collect();
    out.push(format!("... {} more lines", total - MAX_LINES));
    out.join("\n")
}

pub fn render<D: Dom>(dom: &D, panel: &D::Node, blocks: &[Block]) {
    dom.clear(panel);
    for b in blocks {
        let article = dom.create("article");
        for (tag, text) in [("h3", &b.header), ("pre", &b.body)] {
            let n = dom.create(tag);
            dom.set_text(&n, text);
            dom.append(&article, n);
        }
        dom.append(panel, article);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::{Edit, Event};

    fn edit(id: &str, path: &str, agent: Option<&str>, new: &str) -> Event {
        Event::Edit(Edit {
            id: id.into(),
            path: path.into(),
            agent: agent.map(Into::into),
            old: String::new(),
            new: new.into(),
            ts_ms: 0,
        })
    }

    #[test]
    fn newest_first_capped_with_agent_in_header() {
        let mut s = Snapshot::default();
        for i in 0..12 {
            s.apply(&edit(
                &format!("e{i}"),
                &format!("f{i}.rs"),
                Some("dev"),
                "x",
            ));
        }
        let b = blocks(&s);
        assert_eq!(b.len(), MAX_BLOCKS);
        assert_eq!(b[0].header, "f11.rs by dev");
        assert_eq!(b[9].header, "f2.rs by dev");
        s.apply(&edit("z", "z.rs", None, "x"));
        assert_eq!(blocks(&s)[0].header, "z.rs");
    }

    #[test]
    fn long_bodies_are_cut_with_a_count() {
        let mut s = Snapshot::default();
        let body = (0..MAX_LINES + 5)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        s.apply(&edit("a", "a.rs", None, &body));
        let b = &blocks(&s)[0].body;
        assert_eq!(b.lines().count(), MAX_LINES + 1);
        assert!(b.ends_with("... 5 more lines"));
        assert!(b.starts_with("l0\n"));
    }

    #[test]
    fn rendering_uses_a_heading_and_a_pre_with_text_only() {
        let dom = FakeDom::with_containers();
        let bs = [Block {
            header: "a.rs".into(),
            body: "fn x() {}".into(),
        }];
        render(&dom, &1, &bs);
        render(&dom, &1, &bs);
        let kids = dom.children_of(1);
        assert_eq!(kids.len(), 1);
        let parts = dom.children_of(kids[0]);
        let tags: Vec<_> = parts.iter().map(|p| dom.tags()[*p].clone()).collect();
        assert_eq!(tags, ["h3", "pre"]);
        assert_eq!(dom.texts()[parts[1]], "fn x() {}");
    }
}
