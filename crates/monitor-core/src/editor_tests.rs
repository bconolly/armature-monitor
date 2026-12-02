use super::*;

const H1: &str = "1111111111111111111111111111111111111111";

fn loaded(content: &str, hash: &str) -> Event {
    Event::Loaded(Ok(Loaded {
        content: content.into(),
        hash: hash.into(),
    }))
}

/// An editor with plan.md open and clean.
fn open() -> Editor {
    let mut e = Editor::default();
    assert_eq!(e.step(Event::Start), Some(Request::List));
    e.step(Event::Listed(DOCS.iter().map(|d| d.to_string()).collect()));
    assert_eq!(
        e.step(Event::Open("plan.md".into())),
        Some(Request::Read("plan.md".into()))
    );
    e.step(loaded("old\n", H1));
    e
}

fn reviewed() -> Editor {
    let mut e = open();
    e.step(Event::Edit("new\n".into()));
    e.step(Event::Review);
    e
}

#[test]
fn save_is_enabled_only_after_the_diff_is_reviewed() {
    let mut e = open();
    assert!(!e.view().can_save);
    e.step(Event::Edit("new\n".into()));
    assert!(!e.view().can_save && e.view().can_review);
    assert_eq!(e.step(Event::Save), None, "not yet reviewed");
    e.step(Event::Review);
    assert!(e.view().can_save);
    assert_eq!(
        e.step(Event::Save),
        Some(Request::Put {
            name: "plan.md".into(),
            content: "new\n".into(),
            base_hash: H1.into()
        })
    );
    assert_eq!(e.state(), State::Saving);
    assert!(!e.view().can_save, "no second save while one is out");
    assert_eq!(e.step(Event::Save), None);
}

#[test]
fn editing_after_review_needs_a_new_review() {
    let mut e = reviewed();
    e.step(Event::Edit("newer\n".into()));
    assert_eq!(e.state(), State::Dirty);
    assert_eq!(e.step(Event::Save), None);
    e.step(Event::Edit("old\n".into()));
    assert_eq!(e.state(), State::Clean, "back to the disk text");
}
