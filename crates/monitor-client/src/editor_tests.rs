use super::*;
use monitor_core::editor::{LoadError, Loaded, SaveError, DOCS};
use std::cell::RefCell;

const H1: &str = "1111111111111111111111111111111111111111";
const H2: &str = "2222222222222222222222222222222222222222";
const PLANTED: &str = "<script>alert(1)</script>";

#[derive(Default, Clone)]
struct N {
    tag: String,
    text: String,
    attrs: Vec<(String, String)>,
    kids: Vec<usize>,
    enabled: Option<bool>,
}

/// A page with the editor's containers, and a log of every write to the textarea.
#[derive(Default)]
struct Page {
    nodes: RefCell<Vec<N>>,
    value_writes: RefCell<Vec<String>>,
    /// Pretends keyboard focus is inside the editor section.
    focus_inside: std::cell::Cell<bool>,
    /// The id of the node a refocus moved focus to.
    refocused: RefCell<Option<String>>,
}

impl Page {
    fn new() -> Self {
        let p = Self::default();
        for (tag, id) in [
            ("section", SECTION_ID),
            ("ul", DOCS_ID),
            ("label", LABEL_ID),
            ("textarea", TEXT_ID),
            ("button", REVIEW_ID),
            ("button", SAVE_ID),
            ("button", RELOAD_ID),
            ("p", NOTE_ID),
            ("pre", DIFF_ID),
            ("p", BANNER_ID),
        ] {
            let n = p.create(tag);
            p.set_attr(&n, "id", id);
        }
        p
    }
    fn n(&self, id: &str) -> N {
        self.nodes.borrow()[self.by_id(id).unwrap()].clone()
    }
    fn on(&self, id: &str) -> bool {
        self.n(id).enabled == Some(true)
    }
    fn texts_under(&self, id: &str) -> Vec<String> {
        let kids = self.n(id).kids;
        let nodes = self.nodes.borrow();
        kids.iter().map(|k| nodes[*k].text.clone()).collect()
    }
}

impl Dom for Page {
    type Node = usize;
    fn by_id(&self, id: &str) -> Option<usize> {
        let nodes = self.nodes.borrow();
        (0..nodes.len()).find(|i| nodes[*i].attrs.iter().any(|(k, v)| k == "id" && v == id))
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

impl Form for Page {
    fn set_value(&self, node: &usize, value: &str) {
        self.nodes.borrow_mut()[*node].text = value.into();
        self.value_writes.borrow_mut().push(value.into());
    }
    fn refocus_if_inside(&self, from: &usize, to: &usize) {
        let id = |n: &usize| {
            self.nodes.borrow()[*n]
                .attrs
                .iter()
                .find(|(k, _)| k == "id")
                .map(|(_, v)| v.clone())
        };
        if self.focus_inside.get() && id(from).as_deref() == Some(SECTION_ID) {
            *self.refocused.borrow_mut() = id(to);
            self.focus_inside.set(false);
        }
    }
    fn set_hidden(&self, node: &usize, hidden: bool) {
        self.set_attr(node, "data-hidden", if hidden { "true" } else { "false" });
    }
    fn set_enabled(&self, node: &usize, enabled: bool) {
        self.nodes.borrow_mut()[*node].enabled = Some(enabled);
    }
}

fn loaded(content: &str, hash: &str) -> Event {
    Event::Loaded(Ok(Loaded {
        content: content.into(),
        hash: hash.into(),
    }))
}

/// The owner types: the box holds the text first, then the editor hears about it.
fn type_in(ui: &mut EditorUi, page: &Page, text: impl Into<String>) {
    let text: String = text.into();
    let id = page.by_id(TEXT_ID).unwrap();
    page.set_text(&id, &text);
    ui.handle(page, Event::Edit(text));
}

fn open_plan(ui: &mut EditorUi, page: &Page) {
    ui.handle(page, Event::Start);
    ui.handle(
        page,
        Event::Listed(DOCS.iter().map(|d| d.to_string()).collect()),
    );
    ui.handle(page, Event::Open("plan.md".into()));
    ui.handle(page, loaded("old\n", H1));
}

#[test]
fn it_offers_the_five_documents_as_buttons_and_a_labelled_textarea() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    assert_eq!(page.texts_under(DOCS_ID).len(), 5);
    let list = page.n(DOCS_ID);
    let buttons: Vec<String> = list
        .kids
        .iter()
        .map(|li| {
            page.nodes.borrow()[page.nodes.borrow()[*li].kids[0]]
                .text
                .clone()
        })
        .collect();
    assert_eq!(buttons, DOCS);
    assert_eq!(page.n(LABEL_ID).text, "Edit plan.md");
    assert_eq!(page.n(TEXT_ID).text, "old\n");
}

#[test]
fn save_review_and_reload_follow_the_state() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    assert!(!page.on(SAVE_ID) && !page.on(REVIEW_ID) && page.on(RELOAD_ID));
    type_in(&mut ui, &page, "new\n");
    assert!(page.on(REVIEW_ID) && !page.on(SAVE_ID));
    ui.handle(&page, Event::Review);
    assert!(page.on(SAVE_ID) && !page.on(REVIEW_ID));
    let req = ui.handle(&page, Event::Save);
    assert!(matches!(req, Some(Request::Put { .. })));
    assert!(!page.on(SAVE_ID) && !page.on(TEXT_ID) && !page.on(RELOAD_ID));
}

#[test]
fn the_diff_shows_signs_as_text() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    type_in(&mut ui, &page, "new\n");
    assert!(
        page.texts_under(DIFF_ID).is_empty(),
        "no diff before review"
    );
    ui.handle(&page, Event::Review);
    let rows = page.texts_under(DIFF_ID);
    assert_eq!(rows[0], "- old");
    assert_eq!(rows[1], "+ new");
}

#[test]
fn a_conflict_says_so_keeps_the_text_and_disables_save() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    type_in(&mut ui, &page, "mine\n");
    ui.handle(&page, Event::Review);
    ui.handle(&page, Event::Save);
    ui.handle(&page, Event::Saved(Err(SaveError::Conflict)));
    assert!(page.n(NOTE_ID).text.contains("changed on disk"));
    assert_eq!(page.n(TEXT_ID).text, "mine\n");
    assert!(!page.on(SAVE_ID) && page.on(RELOAD_ID));
    ui.handle(&page, Event::Reload);
    ui.handle(&page, loaded("disk\n", H2));
    assert_eq!(page.n(TEXT_ID).text, "disk\n");
    assert_eq!(page.n(NOTE_ID).text, "");
}

#[test]
fn a_push_does_not_rewrite_the_textarea() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    type_in(&mut ui, &page, "typing");
    page.value_writes.borrow_mut().clear();
    ui.handle(&page, Event::Pushed);
    ui.handle(&page, loaded("other", H2));
    type_in(&mut ui, &page, "typing more");
    assert!(
        page.value_writes.borrow().is_empty(),
        "caret and text untouched"
    );
}

#[test]
fn text_and_names_reach_the_dom_only_as_text() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    ui.handle(&page, Event::Start);
    ui.handle(&page, Event::Listed(vec![PLANTED.into(), "plan.md".into()]));
    ui.handle(&page, Event::Open("plan.md".into()));
    ui.handle(&page, loaded(PLANTED, H1));
    type_in(&mut ui, &page, format!("{PLANTED}\nx"));
    ui.handle(&page, Event::Review);
    let tags: Vec<String> = page.nodes.borrow().iter().map(|n| n.tag.clone()).collect();
    assert!(tags.iter().all(|t| t != "script" && t != "img"), "{tags:?}");
    assert_eq!(
        page.texts_under(DOCS_ID).len(),
        1,
        "planted name not offered"
    );
    assert!(page
        .texts_under(DIFF_ID)
        .iter()
        .any(|r| r.ends_with(PLANTED)));
}

#[test]
fn a_failed_load_reports_without_opening_anything() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    ui.handle(&page, Event::Start);
    ui.handle(&page, Event::Listed(vec!["plan.md".into()]));
    ui.handle(&page, Event::Open("plan.md".into()));
    ui.handle(&page, Event::Loaded(Err(LoadError::NotUtf8)));
    assert!(page.n(NOTE_ID).text.contains("UTF-8"));
    assert_eq!(page.n(LABEL_ID).text, "Edit document");
}

#[test]
fn save_is_disabled_while_writes_are_off_and_a_save_event_sends_nothing() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    type_in(&mut ui, &page, "new\n");
    ui.handle(&page, Event::Review);
    assert!(page.on(SAVE_ID));
    ui.set_writes_off(&page, true);
    assert!(!page.on(SAVE_ID));
    assert!(page.on(TEXT_ID), "the owner can keep typing");
    assert_eq!(ui.handle(&page, Event::Save), None);
    // Still savable once the link is back: the refused save did not move the state.
    ui.set_writes_off(&page, false);
    assert!(page.on(SAVE_ID));
    assert!(matches!(
        ui.handle(&page, Event::Save),
        Some(Request::Put { .. })
    ));
}

#[test]
fn a_draw_while_writes_are_off_keeps_save_disabled() {
    let (page, mut ui) = (Page::new(), EditorUi::default());
    open_plan(&mut ui, &page);
    ui.set_writes_off(&page, true);
    type_in(&mut ui, &page, "new\n");
    ui.handle(&page, Event::Review);
    assert!(!page.on(SAVE_ID), "review enables Save only on a live link");
}

mod no_save_while_writes_are_off {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Act {
        Writes(bool),
        Ev(Event),
    }

    fn act() -> impl Strategy<Value = Act> {
        prop_oneof![
            any::<bool>().prop_map(Act::Writes),
            Just(Act::Ev(Event::Start)),
            Just(Act::Ev(Event::Listed(
                DOCS.iter().map(|d| d.to_string()).collect()
            ))),
            Just(Act::Ev(Event::Open("plan.md".into()))),
            Just(Act::Ev(loaded("old\n", H1))),
            "[a-z\n]{0,6}".prop_map(|t| Act::Ev(Event::Edit(t))),
            Just(Act::Ev(Event::Review)),
            Just(Act::Ev(Event::Save)),
            Just(Act::Ev(Event::Saved(Ok(H2.into())))),
            Just(Act::Ev(Event::Reload)),
            Just(Act::Ev(Event::Pushed)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn a_put_is_returned_only_for_a_save_while_writes_are_on(
            acts in proptest::collection::vec(act(), 0..60)
        ) {
            let (page, mut ui) = (Page::new(), EditorUi::default());
            let mut off = false;
            for a in acts {
                match a {
                    Act::Writes(on) => {
                        off = !on;
                        ui.set_writes_off(&page, off);
                    }
                    Act::Ev(e) => {
                        let is_save = e == Event::Save;
                        let r = ui.handle(&page, e);
                        if matches!(r, Some(Request::Put { .. })) {
                            prop_assert!(is_save && !off, "put sent: save={is_save} off={off}");
                        }
                        if off {
                            prop_assert!(!page.on(SAVE_ID), "Save is enabled while writes are off");
                        }
                    }
                }
            }
        }
    }
}

mod no_plan {
    use super::*;

    fn hidden(page: &Page) -> Option<String> {
        let id = page.by_id(SECTION_ID).unwrap();
        let nodes = page.nodes.borrow();
        nodes[id]
            .attrs
            .iter()
            .find(|(k, _)| k == "data-hidden")
            .map(|(_, v)| v.clone())
    }

    #[test]
    fn with_no_plan_the_section_is_hidden_and_save_is_off_and_dead() {
        let (page, mut ui) = (Page::new(), EditorUi::default());
        open_plan(&mut ui, &page);
        type_in(&mut ui, &page, "new\n");
        ui.handle(&page, Event::Review);
        assert!(page.on(SAVE_ID));
        ui.set_plan_present(&page, false);
        assert_eq!(hidden(&page).as_deref(), Some("true"));
        assert!(!page.on(SAVE_ID));
        assert_eq!(ui.handle(&page, Event::Save), None, "no put without a plan");
    }

    #[test]
    fn the_plan_coming_back_shows_the_section_and_keeps_what_was_typed() {
        let (page, mut ui) = (Page::new(), EditorUi::default());
        open_plan(&mut ui, &page);
        type_in(&mut ui, &page, "new\n");
        ui.handle(&page, Event::Review);
        ui.set_plan_present(&page, false);
        ui.set_plan_present(&page, true);
        assert_eq!(hidden(&page).as_deref(), Some("false"));
        assert_eq!(page.n(TEXT_ID).text, "new\n");
        assert!(page.on(SAVE_ID));
        assert!(matches!(
            ui.handle(&page, Event::Save),
            Some(Request::Put { .. })
        ));
    }

    #[test]
    fn a_page_that_starts_with_no_plan_draws_hidden_before_any_event() {
        let (page, mut ui) = (Page::new(), EditorUi::default());
        ui.set_plan_present(&page, false);
        assert_eq!(hidden(&page).as_deref(), Some("true"));
        assert_eq!(ui.handle(&page, Event::Save), None);
    }

    #[test]
    fn focus_inside_the_editor_moves_to_the_banner_before_it_hides() {
        let (page, mut ui) = (Page::new(), EditorUi::default());
        open_plan(&mut ui, &page);
        page.focus_inside.set(true);
        ui.set_plan_present(&page, false);
        assert_eq!(page.refocused.borrow().as_deref(), Some(BANNER_ID));
    }

    #[test]
    fn focus_elsewhere_is_left_alone_and_a_present_plan_never_moves_it() {
        let (page, mut ui) = (Page::new(), EditorUi::default());
        open_plan(&mut ui, &page);
        ui.set_plan_present(&page, false);
        assert_eq!(
            *page.refocused.borrow(),
            None,
            "focus was not in the editor"
        );
        page.focus_inside.set(true);
        ui.set_plan_present(&page, true);
        assert_eq!(*page.refocused.borrow(), None, "the plan is present");
    }
}
