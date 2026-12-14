use super::*;
use proptest::prelude::*;

const H1: &str = "1111111111111111111111111111111111111111";
const H2: &str = "2222222222222222222222222222222222222222";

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
fn only_the_five_documents_are_offered_or_opened() {
    let mut e = Editor::default();
    e.step(Event::Start);
    e.step(Event::Listed(
        ["plan.md", "../secret", "progress.md", "ux.md", "plan.md"]
            .map(String::from)
            .to_vec(),
    ));
    assert_eq!(e.view().docs, ["plan.md", "ux.md"]);
    assert_eq!(e.step(Event::Open("progress.md".into())), None);
    assert_eq!(e.step(Event::Open("../plan.md".into())), None);
    assert_eq!(
        e.step(Event::Open("security.md".into())),
        None,
        "not listed"
    );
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

#[test]
fn review_diff_has_signs_against_disk() {
    let v = reviewed().view();
    let signs: Vec<_> = v.diff.iter().map(|l| (l.kind, l.text.as_str())).collect();
    use crate::diff::DiffKind::*;
    assert_eq!(signs[0], (Removed, "old"));
    assert_eq!(signs[1], (Added, "new"));
}

#[test]
fn conflict_keeps_the_text_and_blocks_save_until_reload() {
    let mut e = reviewed();
    e.step(Event::Save);
    e.step(Event::Saved(Err(SaveError::Conflict)));
    let v = e.view();
    assert_eq!(e.state(), State::Conflict);
    assert_eq!(v.text, "new\n");
    assert!(!v.can_save && !v.can_review);
    assert!(v.notice.unwrap().contains("changed on disk"));
    // Editing in a conflict neither saves nor leaves it.
    e.step(Event::Edit("more\n".into()));
    assert_eq!((e.state(), e.text()), (State::Conflict, "more\n"));
    assert_eq!(e.step(Event::Save), None);
    assert_eq!(e.step(Event::Review), None);
    // A push does not rescue it either.
    assert_eq!(e.step(Event::Pushed), None);
    assert_eq!(e.step(Event::Reload), Some(Request::Read("plan.md".into())));
    assert_eq!(e.state(), State::Conflict, "until the new text arrives");
    e.step(loaded("disk\n", H2));
    assert_eq!((e.state(), e.text()), (State::Clean, "disk\n"));
}

#[test]
fn a_failed_reload_keeps_the_owner_text() {
    let mut e = reviewed();
    e.step(Event::Reload);
    e.step(Event::Loaded(Err(LoadError::Refused)));
    assert_eq!((e.state(), e.text()), (State::Reviewed, "new\n"));
    assert!(e.view().notice.is_some());
}

#[test]
fn a_save_succeeds_to_a_clean_editor_on_the_new_base() {
    let mut e = reviewed();
    e.step(Event::Save);
    e.step(Event::Saved(Ok(H2.into())));
    assert_eq!((e.state(), e.text()), (State::Clean, "new\n"));
    e.step(Event::Edit("x\n".into()));
    e.step(Event::Review);
    match e.step(Event::Save) {
        Some(Request::Put { base_hash, .. }) => assert_eq!(base_hash, H2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_failed_save_keeps_text_and_allows_a_retry() {
    for err in [SaveError::TooLarge, SaveError::Failed] {
        let mut e = reviewed();
        e.step(Event::Save);
        e.step(Event::Saved(Err(err)));
        assert_eq!((e.state(), e.text()), (State::Reviewed, "new\n"));
        assert!(e.view().notice.is_some());
    }
}

#[test]
fn a_push_never_clobbers_unsaved_text() {
    for mut e in [reviewed(), {
        let mut d = open();
        d.step(Event::Edit("typed\n".into()));
        d
    }] {
        let before = (e.state(), e.text().to_string());
        assert_eq!(e.step(Event::Pushed), None);
        e.step(loaded("other\n", H2));
        assert_eq!((e.state(), e.text().to_string()), before);
    }
}

#[test]
fn a_push_refreshes_a_clean_editor_but_not_one_the_owner_typed_into_meanwhile() {
    let mut e = open();
    assert_eq!(e.step(Event::Pushed), Some(Request::Read("plan.md".into())));
    e.step(loaded("disk2\n", H2));
    assert_eq!(e.text(), "disk2\n");
    assert_eq!(e.step(Event::Pushed), Some(Request::Read("plan.md".into())));
    e.step(Event::Edit("mine\n".into()));
    e.step(loaded("disk3\n", H1));
    assert_eq!((e.state(), e.text()), (State::Dirty, "mine\n"));
}

#[test]
fn a_reply_nobody_asked_for_changes_nothing() {
    let mut e = open();
    e.step(Event::Edit("mine\n".into()));
    e.step(loaded("x", H2));
    e.step(Event::Saved(Ok(H2.into())));
    assert_eq!((e.state(), e.text()), (State::Dirty, "mine\n"));
}

#[test]
fn not_utf8_is_refused_with_a_message() {
    let mut e = Editor::default();
    e.step(Event::Start);
    e.step(Event::Listed(vec!["plan.md".into()]));
    e.step(Event::Open("plan.md".into()));
    e.step(Event::Loaded(Err(LoadError::NotUtf8)));
    assert!(e.view().current.is_none());
    assert!(e.view().notice.unwrap().contains("UTF-8"));
}

#[test]
fn switching_documents_needs_a_clean_editor() {
    let mut e = open();
    e.step(Event::Edit("typed\n".into()));
    assert_eq!(e.step(Event::Open("ux.md".into())), None);
    assert!(!e.view().can_pick);
}

fn event() -> impl Strategy<Value = Event> {
    let text = prop::sample::select(vec!["", "old\n", "new\n", "a\nb"]).prop_map(String::from);
    let hash = prop::sample::select(vec![H1, H2]).prop_map(String::from);
    let name = prop::sample::select(vec!["plan.md", "ux.md", "x.md", ".."]).prop_map(String::from);
    prop_oneof![
        Just(Event::Start),
        prop::collection::vec(name.clone(), 0..5).prop_map(Event::Listed),
        name.prop_map(Event::Open),
        (text.clone(), hash.clone())
            .prop_map(|(content, hash)| Event::Loaded(Ok(Loaded { content, hash }))),
        Just(Event::Loaded(Err(LoadError::Refused))),
        text.prop_map(Event::Edit),
        Just(Event::Review),
        Just(Event::Save),
        hash.prop_map(|h| Event::Saved(Ok(h))),
        prop::sample::select(vec![
            SaveError::Conflict,
            SaveError::TooLarge,
            SaveError::Failed
        ])
        .prop_map(|e| Event::Saved(Err(e))),
        Just(Event::Reload),
        Just(Event::Pushed),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Over any event sequence: Save is enabled only in Reviewed and never in Conflict;
    /// the owner's text changes only by typing or by a load that a Reload or Open asked
    /// for; Conflict ends only by a load; a Put always carries the base the editor
    /// last read or saved.
    #[test]
    fn transitions_stay_legal(events in prop::collection::vec(event(), 0..60)) {
        let mut e = Editor::default();
        let mut base: Option<String> = None;
        let mut asked = false; // a Reload or Open read is out
        let mut reading = false; // any read is out
        for ev in events {
            let (state, text) = (e.state(), e.text().to_string());
            let request = e.step(ev.clone());
            let v = e.view();
            prop_assert_eq!(v.can_save, v.state == State::Reviewed);
            prop_assert!(!(v.state == State::Conflict && v.can_save));
            prop_assert!(v.docs.iter().all(|d| is_doc(d)));
            match &request {
                Some(Request::Read(n)) => {
                    prop_assert!(is_doc(n));
                    reading = true;
                    asked = asked || matches!(ev, Event::Open(_) | Event::Reload);
                }
                Some(Request::Put { base_hash, .. }) => {
                    prop_assert_eq!(state, State::Reviewed);
                    prop_assert_eq!(Some(base_hash), base.as_ref());
                }
                _ => {}
            }
            match &ev {
                Event::Loaded(r) => {
                    if e.text() != text {
                        // Only a successful load the owner asked for may replace text.
                        let Ok(l) = r else { panic!("failed load changed the text") };
                        prop_assert_eq!(&l.content, e.text());
                        if state != State::Clean {
                            prop_assert!(asked, "unsaved text replaced without a Reload");
                        }
                    }
                    if let Ok(l) = r {
                        if reading && e.text() == l.content && v.state == State::Clean {
                            base = Some(l.hash.clone());
                        }
                    }
                    asked = false;
                    reading = false;
                }
                Event::Edit(t) => prop_assert!(e.text() == text || e.text() == t),
                _ => prop_assert_eq!(e.text(), text.as_str()),
            }
            if let (Event::Saved(Ok(h)), State::Saving) = (&ev, state) {
                base = Some(h.clone());
            }
            if state == State::Conflict && v.state != State::Conflict {
                prop_assert!(matches!(ev, Event::Loaded(Ok(_))));
            }
            if state != State::Saving && v.state == State::Saving {
                prop_assert_eq!(state, State::Reviewed);
                prop_assert!(matches!(ev, Event::Save));
            }
        }
    }
}

#[test]
fn a_review_diff_cut_short_says_so() {
    let mut e = open();
    e.step(Event::Edit("y\n".repeat(crate::diff::MAX_ROWS_OUT + 1)));
    e.step(Event::Review);
    let v = e.view();
    assert_eq!(v.diff.len(), crate::diff::MAX_ROWS_OUT);
    assert!(v.notice.expect("a notice").contains("not shown in full"));
    assert_eq!(reviewed().view().notice, None, "a whole diff needs none");
}

#[test]
fn a_save_drops_a_refresh_still_out_so_a_late_read_cannot_undo_it() {
    let mut e = open();
    assert_eq!(e.step(Event::Pushed), Some(Request::Read("plan.md".into())));
    e.step(Event::Edit("new\n".into()));
    e.step(Event::Review);
    e.step(Event::Save);
    e.step(Event::Saved(Ok(H2.into())));
    // The read that was out before the save now arrives with the old disk text.
    e.step(loaded("old\n", H1));
    assert_eq!((e.state(), e.text()), (State::Clean, "new\n"));
    // The next save is still based on the hash the save returned.
    e.step(Event::Edit("x\n".into()));
    e.step(Event::Review);
    match e.step(Event::Save) {
        Some(Request::Put { base_hash, .. }) => assert_eq!(base_hash, H2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_failed_reload_in_a_conflict_is_shown_beside_the_conflict() {
    let mut e = reviewed();
    e.step(Event::Save);
    e.step(Event::Saved(Err(SaveError::Conflict)));
    e.step(Event::Reload);
    e.step(Event::Loaded(Err(LoadError::Refused)));
    assert_eq!(e.state(), State::Conflict);
    let n = e.view().notice.expect("a notice");
    assert!(
        n.contains("changed on disk") && n.contains("could not be read"),
        "{n}"
    );
}

#[test]
fn a_failed_save_and_a_cut_diff_are_both_shown() {
    let mut e = open();
    e.step(Event::Edit("y\n".repeat(crate::diff::MAX_ROWS_OUT + 1)));
    e.step(Event::Review);
    e.step(Event::Save);
    e.step(Event::Saved(Err(SaveError::Failed)));
    let n = e.view().notice.expect("a notice");
    assert!(
        n.contains("save failed") && n.contains("not shown in full"),
        "{n}"
    );
}

fn crlf_open(content: &str) -> Editor {
    let mut e = Editor::default();
    e.step(Event::Start);
    e.step(Event::Listed(DOCS.iter().map(|d| d.to_string()).collect()));
    e.step(Event::Open("plan.md".into()));
    e.step(loaded(content, H1));
    e
}

#[test]
fn an_all_crlf_document_is_edited_as_lf_and_saved_with_crlf() {
    let mut e = crlf_open("a\r\nb\r\n");
    assert_eq!((e.state(), e.text()), (State::Clean, "a\nb\n"));
    // Opening and typing back to the same text is not a change.
    e.step(Event::Edit("a\nb\nc\n".into()));
    e.step(Event::Review);
    let v = e.view();
    assert_eq!(
        v.diff
            .iter()
            .filter(|l| l.kind != crate::diff::DiffKind::Context)
            .count(),
        1
    );
    match e.step(Event::Save) {
        Some(Request::Put { content, .. }) => assert_eq!(content, "a\r\nb\r\nc\r\n"),
        other => panic!("{other:?}"),
    }
    e.step(Event::Saved(Ok(H2.into())));
    assert_eq!(e.state(), State::Clean);
}

#[test]
fn a_lone_cr_typed_into_an_all_crlf_document_is_saved_as_crlf() {
    for typed in ["a\rb\rc\n", "a\r\rb\n", "a\n\r\nb\r"] {
        let mut e = crlf_open("a\r\nb\r\n");
        e.step(Event::Edit(typed.into()));
        e.step(Event::Review);
        match e.step(Event::Save) {
            Some(Request::Put { content, .. }) => {
                assert_eq!(
                    content.matches('\r').count(),
                    content.matches("\r\n").count(),
                    "{typed:?} saved as {content:?}"
                );
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_document_with_mixed_endings_is_read_only_with_a_notice() {
    for content in ["a\r\nb\n", "a\rb\n", "a\r\nb\r"] {
        let mut e = crlf_open(content);
        let v = e.view();
        assert!(!v.can_edit, "{content:?}");
        assert!(v.notice.expect("notice").contains("line endings"));
        e.step(Event::Edit("zzz".into()));
        assert_eq!(e.state(), State::Clean);
        assert_eq!(e.step(Event::Save), None);
    }
    // Plain LF and a document with no line end are editable.
    for content in ["a\nb\n", "ab", ""] {
        assert!(crlf_open(content).view().can_edit, "{content:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Whatever the owner types into an all-CRLF document, every line end of the
    /// saved bytes is CRLF.
    #[test]
    fn a_saved_crlf_document_keeps_crlf_on_every_line(
        lines in prop::collection::vec("[a-z ]{0,6}", 1..6),
        typed in "[a-z\n\r]{1,20}",
    ) {
        let disk = lines.iter().map(|l| format!("{l}\r\n")).collect::<String>();
        prop_assume!(typed.replace('\n', "\r\n") != disk);
        let mut e = crlf_open(&disk);
        e.step(Event::Edit(typed));
        e.step(Event::Review);
        if let Some(Request::Put { content, .. }) = e.step(Event::Save) {
            prop_assert!(content.matches('\n').count() == content.matches("\r\n").count());
            prop_assert!(content.matches('\r').count() == content.matches("\r\n").count());
        }
    }

    /// A read that was out when Save was pressed never replaces the saved text.
    #[test]
    fn no_earlier_read_replaces_text_after_a_save(
        events in prop::collection::vec(event(), 0..60),
    ) {
        let mut e = open();
        let mut reading_before_put = false;
        let mut reading = false;
        for ev in events {
            let was_loaded = matches!(ev, Event::Loaded(_));
            let text = e.text().to_string();
            match e.step(ev) {
                Some(Request::Read(_)) => { reading = true; reading_before_put = false; }
                Some(Request::Put { .. }) => reading_before_put = reading,
                None => {}
                _ => {}
            }
            if was_loaded {
                if reading_before_put {
                    prop_assert_eq!(e.text(), text.as_str());
                }
                reading = false;
                reading_before_put = false;
            }
        }
    }
}

/// Refresh R1 is out, the owner saves, the save lands, a push starts Refresh R2, and then R1's
/// late reply arrives: it must not take R2's place and put back the text from before the save.
#[test]
fn a_late_reply_to_a_dropped_read_cannot_take_the_next_reads_place() {
    let mut e = open();
    assert_eq!(e.step(Event::Pushed), Some(Request::Read("plan.md".into())));
    let r1 = e.read_generation();
    e.step(Event::Pushed);
    e.step(Event::Edit("saved\n".into()));
    e.step(Event::Review);
    assert!(matches!(e.step(Event::Save), Some(Request::Put { .. })));
    e.step(Event::Saved(Ok(H2.into())));
    assert_eq!(e.step(Event::Pushed), Some(Request::Read("plan.md".into())));
    let r2 = e.read_generation();
    assert_ne!(r1, r2);
    let Event::Loaded(old) = loaded("before\n", H1) else {
        unreachable!()
    };
    e.step(Event::LoadedAt(r1, old));
    assert_eq!(e.text(), "saved\n");
    let Event::Loaded(new) = loaded("saved\n", H2) else {
        unreachable!()
    };
    e.step(Event::LoadedAt(r2, new));
    assert_eq!(e.text(), "saved\n");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// A reply tagged with a read older than the newest one never changes the editor, and a
    /// reply tagged with a read sent before the last Save never replaces the saved text, even
    /// when later reads have gone out and been answered or not.
    #[test]
    fn an_old_reply_never_changes_the_editor(
        steps in prop::collection::vec(
            (event(), 0u64..3, prop::sample::select(vec!["old\n", "new\n"])),
            0..60,
        ),
    ) {
        let mut e = open();
        let mut gen_at_put: Option<u64> = None;
        for (ev, back, content) in steps {
            // Half the loads become tagged replies, some to an older read.
            let ev = match ev {
                Event::Loaded(r) => {
                    let g = e.read_generation().saturating_sub(back);
                    let r = r.map(|l| Loaded { content: content.into(), ..l });
                    let (state, text) = (e.state(), e.text().to_string());
                    let old = g != e.read_generation();
                    let after_put = gen_at_put.is_some_and(|p| g <= p);
                    e.step(Event::LoadedAt(g, r));
                    if old || after_put {
                        prop_assert_eq!(e.state(), state);
                        prop_assert_eq!(e.text(), text.as_str());
                    }
                    continue;
                }
                other => other,
            };
            if let Some(Request::Put { .. }) = e.step(ev) {
                gen_at_put = Some(e.read_generation());
            }
        }
    }
}
