//! The documents service: validation and mapping between the plan store and
//! the HTTP shapes. Documents travel as exact bytes, never redacted (D-2).

use std::sync::{Arc, Mutex, PoisonError};

use monitor_core::gate::{BlobHash, Marker};
use serde_json::{json, Value};

use crate::ports::{is_allowed_doc_name, Doc, PlanStore, StoreError};

/// Largest request body a `PUT` may carry.
pub const MAX_BODY_BYTES: usize = 256 * 1024;

/// A status and a JSON body, ready for the HTTP layer to send.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

fn reply(status: u16, body: Value) -> Reply {
    Reply { status, body }
}

fn error(status: u16, code: &str) -> Reply {
    reply(status, json!({ "error": code }))
}

type Open = Box<dyn Fn() -> Result<Arc<dyn PlanStore>, StoreError> + Send + Sync>;
type Report = Box<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
struct Slot {
    store: Option<Arc<dyn PlanStore>>,
    refused: Option<StoreError>,
}

/// A plan store that is opened when first needed and possible, so a `docs/plan`
/// created after start is served. Until then it answers as if there is none.
pub struct LazyStore {
    open: Open,
    report: Report,
    slot: Mutex<Slot>,
}

impl LazyStore {
    pub fn new(
        open: impl Fn() -> Result<Arc<dyn PlanStore>, StoreError> + Send + Sync + 'static,
        report: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            open: Box::new(open),
            report: Box::new(report),
            slot: Mutex::default(),
        }
    }

    /// Every caller shares one opened store, as its mutex is what serialises writes, so the
    /// slot stays locked while opening. A refusal is reported when it changes, not on every
    /// look.
    fn store(&self) -> Result<Arc<dyn PlanStore>, StoreError> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = &slot.store {
            return Ok(store.clone());
        }
        match (self.open)() {
            Ok(store) => {
                slot.store = Some(store.clone());
                Ok(store)
            }
            Err(e) => {
                if slot.refused.as_ref() != Some(&e) {
                    (self.report)(&refusal(&e));
                    slot.refused = Some(e);
                }
                Err(StoreError::Missing)
            }
        }
    }
}

/// Fixed words and an error kind only, never a path or an OS message.
fn refusal(e: &StoreError) -> String {
    match e {
        StoreError::Io(std::io::ErrorKind::NotFound) => "no docs/plan directory yet".into(),
        StoreError::Unsafe => {
            "docs/plan refused: a link, not a directory, or outside the project".into()
        }
        StoreError::Io(kind) => format!("docs/plan refused: cannot read it ({kind})"),
        _ => "docs/plan refused".into(),
    }
}

impl PlanStore for LazyStore {
    fn ready(&self) -> bool {
        self.store().is_ok()
    }
    fn present(&self) -> bool {
        self.store().is_ok_and(|s| s.present())
    }
    fn list(&self) -> Vec<&'static str> {
        self.store().map_or_else(|_| Vec::new(), |s| s.list())
    }
    fn read(&self, name: &str) -> Result<Doc, StoreError> {
        self.store()?.read(name)
    }
    fn compare_and_write(
        &self,
        name: &str,
        bytes: &[u8],
        base: &BlobHash,
    ) -> Result<BlobHash, StoreError> {
        self.store()?.compare_and_write(name, bytes, base)
    }
    fn read_marker(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.store()?.read_marker()
    }
    fn write_marker(&self, marker: &Marker) -> Result<(), StoreError> {
        self.store()?.write_marker(marker)
    }
}

/// One status per store failure. Bodies carry a short code, never a path or an
/// OS message.
pub(crate) fn from_store_error(e: &StoreError) -> Reply {
    match e {
        StoreError::NameNotAllowed => error(403, "name_not_allowed"),
        StoreError::Unsafe => error(403, "unsafe_path"),
        StoreError::Missing => error(404, "not_found"),
        StoreError::TooLarge => error(413, "too_large"),
        StoreError::Conflict { current } => reply(409, json!({ "current_hash": current.as_str() })),
        StoreError::Io(_) => error(500, "io"),
    }
}

/// `GET /api/docs`: the allow-listed documents that exist, with their hashes.
pub fn list(store: Option<&dyn PlanStore>) -> Reply {
    let Some(store) = store.filter(|s| s.ready()) else {
        return error(404, "no_plan_directory");
    };
    let docs: Vec<Value> = store
        .list()
        .into_iter()
        .filter_map(|name| {
            let doc = store.read(name).ok()?;
            Some(json!({ "name": name, "hash": doc.hash.as_str() }))
        })
        .collect();
    reply(200, json!({ "docs": docs }))
}

/// `GET /api/docs/{name}`: the exact bytes as text, with their hash.
pub fn get(store: Option<&dyn PlanStore>, name: &str) -> Reply {
    let Some(store) = store.filter(|s| s.ready()) else {
        return error(404, "no_plan_directory");
    };
    match store.read(name) {
        Ok(doc) => match String::from_utf8(doc.bytes) {
            Ok(content) => reply(
                200,
                json!({ "content": content, "hash": doc.hash.as_str() }),
            ),
            // Lossy text would not match its hash, so the editor never sees it.
            Err(_) => error(422, "not_utf8"),
        },
        Err(e) => from_store_error(&e),
    }
}

/// `PUT /api/docs/{name}` with `{content, base_hash}`. The name is checked
/// before the body is looked at.
pub fn put(store: Option<&dyn PlanStore>, name: &str, body: &[u8]) -> Reply {
    let Some(store) = store.filter(|s| s.ready()) else {
        return error(404, "no_plan_directory");
    };
    if !is_allowed_doc_name(name) {
        return error(403, "name_not_allowed");
    }
    if body.len() > MAX_BODY_BYTES {
        return error(413, "too_large");
    }
    let Some((content, base)) = parse_put(body) else {
        return error(400, "bad_body");
    };
    match store.compare_and_write(name, content.as_bytes(), &base) {
        Ok(hash) => reply(200, json!({ "hash": hash.as_str() })),
        Err(e) => from_store_error(&e),
    }
}

fn parse_put(body: &[u8]) -> Option<(String, BlobHash)> {
    let Value::Object(mut obj) = serde_json::from_slice::<Value>(body).ok()? else {
        return None;
    };
    let Value::String(content) = obj.remove("content")? else {
        return None;
    };
    let Value::String(base) = obj.remove("base_hash")? else {
        return None;
    };
    Some((content, BlobHash::parse(&base)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    /// An in-memory store with the same compare rule as the real one.
    #[derive(Default)]
    struct Mem {
        docs: Mutex<BTreeMap<&'static str, Vec<u8>>>,
        fail: Mutex<Option<StoreError>>,
    }

    impl Mem {
        fn with(name: &'static str, bytes: &[u8]) -> Self {
            let m = Mem::default();
            m.docs.lock().unwrap().insert(name, bytes.to_vec());
            m
        }
        fn failing(e: StoreError) -> Self {
            let m = Mem::default();
            *m.fail.lock().unwrap() = Some(e);
            m
        }
    }

    impl PlanStore for Mem {
        fn present(&self) -> bool {
            self.docs.lock().unwrap().contains_key("plan.md")
        }
        fn list(&self) -> Vec<&'static str> {
            crate::ports::DOC_NAMES
                .into_iter()
                .filter(|n| self.docs.lock().unwrap().contains_key(n))
                .collect()
        }
        fn read(&self, name: &str) -> Result<Doc, StoreError> {
            if let Some(e) = self.fail.lock().unwrap().clone() {
                return Err(e);
            }
            if !crate::ports::is_allowed_doc_name(name) {
                return Err(StoreError::NameNotAllowed);
            }
            let g = self.docs.lock().unwrap();
            let b = g.get(name).ok_or(StoreError::Missing)?;
            Ok(Doc {
                bytes: b.clone(),
                hash: BlobHash::of_blob(b),
            })
        }
        fn compare_and_write(
            &self,
            name: &str,
            bytes: &[u8],
            base: &BlobHash,
        ) -> Result<BlobHash, StoreError> {
            let cur = self.read(name)?;
            if &cur.hash != base {
                return Err(StoreError::Conflict { current: cur.hash });
            }
            let key = crate::ports::DOC_NAMES
                .into_iter()
                .find(|n| *n == name)
                .unwrap();
            self.docs.lock().unwrap().insert(key, bytes.to_vec());
            Ok(BlobHash::of_blob(bytes))
        }
        fn read_marker(&self) -> Result<Option<Vec<u8>>, StoreError> {
            Ok(None)
        }
        fn write_marker(&self, _: &Marker) -> Result<(), StoreError> {
            Ok(())
        }
    }

    fn body(content: &str, base: &str) -> Vec<u8> {
        json!({"content": content, "base_hash": base})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn no_plan_directory_is_404_on_every_route() {
        assert_eq!(list(None).status, 404);
        assert_eq!(get(None, "plan.md").status, 404);
        assert_eq!(put(None, "plan.md", b"{}").status, 404);
    }

    #[test]
    fn list_names_each_existing_doc_with_its_hash() {
        let m = Mem::with("ux.md", b"u");
        let r = list(Some(&m));
        assert_eq!(r.status, 200);
        assert_eq!(
            r.body,
            json!({"docs": [{"name": "ux.md", "hash": BlobHash::of_blob(b"u").as_str()}]})
        );
    }

    #[test]
    fn get_returns_exact_bytes_unredacted() {
        // A token-shaped string is shown as it is: the owner must see the bytes (D-2).
        let text = "key: sk_live_abcdefghijklmnop\r\n\u{e9}\n";
        let m = Mem::with("plan.md", text.as_bytes());
        let r = get(Some(&m), "plan.md");
        assert_eq!(r.status, 200);
        assert_eq!(r.body["content"], text);
        assert_eq!(r.body["hash"], BlobHash::of_blob(text.as_bytes()).as_str());
    }

    #[test]
    fn get_maps_names_and_missing_and_non_utf8() {
        let m = Mem::with("plan.md", &[0xff, 0xfe]);
        assert_eq!(get(Some(&m), "../plan.md").status, 403);
        assert_eq!(get(Some(&m), "progress.md").status, 403);
        assert_eq!(get(Some(&m), "ux.md").status, 404);
        assert_eq!(get(Some(&m), "plan.md").status, 422);
    }

    #[test]
    fn put_writes_when_base_matches_and_returns_the_new_hash() {
        let m = Mem::with("plan.md", b"old");
        let base = BlobHash::of_blob(b"old");
        let r = put(Some(&m), "plan.md", &body("new\r\n", base.as_str()));
        assert_eq!(r.status, 200);
        assert_eq!(
            r.body,
            json!({"hash": BlobHash::of_blob(b"new\r\n").as_str()})
        );
        assert_eq!(m.read("plan.md").unwrap().bytes, b"new\r\n");
    }

    #[test]
    fn put_with_a_stale_base_is_409_with_the_current_hash_and_writes_nothing() {
        let m = Mem::with("plan.md", b"old");
        let stale = BlobHash::of_blob(b"older");
        let r = put(Some(&m), "plan.md", &body("new", stale.as_str()));
        assert_eq!(r.status, 409);
        assert_eq!(
            r.body,
            json!({"current_hash": BlobHash::of_blob(b"old").as_str()})
        );
        assert_eq!(m.read("plan.md").unwrap().bytes, b"old");
    }

    #[test]
    fn put_refuses_a_forbidden_name_before_reading_the_body() {
        let m = Mem::default();
        assert_eq!(put(Some(&m), "progress.md", b"not json").status, 403);
        assert_eq!(put(Some(&m), "../APPROVED", b"not json").status, 403);
    }

    #[test]
    fn put_rejects_malformed_bodies_with_400() {
        let m = Mem::with("plan.md", b"old");
        let good = BlobHash::of_blob(b"old");
        for b in [
            &b""[..],
            b"not json",
            b"[]",
            b"{}",
            br#"{"content": 1, "base_hash": "x"}"#,
            &body("x", "ABCDEF"),
            &body("x", &good.as_str().to_uppercase()),
            &body("x", &format!("{} ", good.as_str())),
        ] {
            assert_eq!(put(Some(&m), "plan.md", b).status, 400, "{b:?}");
        }
        assert_eq!(m.read("plan.md").unwrap().bytes, b"old");
    }

    #[test]
    fn put_over_the_cap_is_413() {
        let m = Mem::with("plan.md", b"old");
        let big = vec![b' '; MAX_BODY_BYTES + 1];
        assert_eq!(put(Some(&m), "plan.md", &big).status, 413);
    }

    #[test]
    fn store_errors_map_to_statuses() {
        let cases = [
            (StoreError::NameNotAllowed, 403),
            (StoreError::Unsafe, 403),
            (StoreError::Missing, 404),
            (StoreError::TooLarge, 413),
            (StoreError::Io(std::io::ErrorKind::Other), 500),
        ];
        for (e, status) in cases {
            let m = Mem::failing(e.clone());
            let r = get(Some(&m), "plan.md");
            assert_eq!(r.status, status, "{e:?}");
            // Errors carry a short code only, never a path or an OS message.
            assert!(r.body["error"].is_string(), "{e:?}");
            assert!(!r.body.to_string().contains('/'), "{e:?}");
        }
    }

    /// A lazy store whose openings follow `script`: `None` succeeds, `Some(e)` refuses.
    fn scripted(script: Vec<Option<StoreError>>) -> (LazyStore, Arc<Mutex<Vec<String>>>) {
        let reports: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = reports.clone();
        let script = Mutex::new(script.into_iter());
        let lazy = LazyStore::new(
            move || match script.lock().unwrap().next().expect("opened again") {
                None => Ok(Arc::new(Mem::with("plan.md", b"p")) as Arc<dyn PlanStore>),
                Some(e) => Err(e),
            },
            move |why| seen.lock().unwrap().push(why.to_string()),
        );
        (lazy, reports)
    }

    #[test]
    fn a_refused_store_answers_like_no_store_until_it_opens() {
        let missing = StoreError::Io(std::io::ErrorKind::NotFound);
        let (lazy, reports) = scripted(vec![Some(StoreError::Unsafe); 3]);
        assert_eq!(list(Some(&lazy)).body["error"], "no_plan_directory");
        assert_eq!(get(Some(&lazy), "plan.md").status, 404);
        assert_eq!(put(Some(&lazy), "plan.md", b"{}").status, 404);
        assert_eq!(reports.lock().unwrap().len(), 1);

        // Every read and write says nothing is there, never why.
        let (lazy, _) = scripted(vec![Some(missing); 6]);
        let hash = BlobHash::of_blob(b"p");
        let marker = Marker {
            date: monitor_core::gate::ApprovalDate::new(2, 12, 2026).unwrap(),
            hash: hash.clone(),
        };
        assert!(!lazy.present() && lazy.list().is_empty());
        assert_eq!(lazy.read("plan.md"), Err(StoreError::Missing));
        let write = lazy.compare_and_write("plan.md", b"n", &hash);
        assert_eq!(write, Err(StoreError::Missing));
        assert_eq!(lazy.read_marker(), Err(StoreError::Missing));
        assert_eq!(lazy.write_marker(&marker), Err(StoreError::Missing));
    }

    fn any_refusal() -> impl Strategy<Value = Option<StoreError>> {
        prop_oneof![
            Just(Some(StoreError::Unsafe)),
            Just(Some(StoreError::Io(std::io::ErrorKind::NotFound))),
            Just(Some(StoreError::Io(std::io::ErrorKind::PermissionDenied))),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        // The script panics if asked past its end, so a reopen after success fails here.
        #[test]
        fn a_store_opens_once_and_a_reason_is_reported_only_when_it_changes(
            refusals in prop::collection::vec(any_refusal(), 0..20),
        ) {
            let mut script = refusals.clone();
            script.push(None);
            let (lazy, reports) = scripted(script);
            for _ in &refusals {
                prop_assert!(!lazy.ready());
            }
            for _ in 0..3 {
                prop_assert!(lazy.ready());
                prop_assert_eq!(lazy.list(), vec!["plan.md"]);
            }
            let mut changes = refusals;
            changes.dedup();
            prop_assert_eq!(reports.lock().unwrap().len(), changes.len());
        }
    }

    proptest! {
        #[test]
        fn put_never_panics_and_only_answers_known_statuses(
            name in prop_oneof![
                3 => prop::sample::select(vec!["plan.md", "intent.md", "ux.md", "progress.md", "../plan.md"])
                    .prop_map(str::to_owned),
                1 => "\\PC{0,24}",
            ],
            structured in any::<bool>(),
            current_base in any::<bool>(),
            text in "\\PC{0,40}",
            noise in prop::collection::vec(any::<u8>(), 0..400),
        ) {
            let m = Mem::with("plan.md", b"old");
            // Half the bodies are well formed, so the write branch is reached.
            let bytes = if structured {
                let base = BlobHash::of_blob(if current_base { b"old" } else { b"other" });
                body(&text, base.as_str())
            } else {
                noise
            };
            let r = put(Some(&m), &name, &bytes);
            prop_assert!(matches!(r.status, 200 | 400 | 403 | 404 | 409 | 413));
            if structured && name == "plan.md" {
                prop_assert_eq!(r.status, if current_base { 200 } else { 409 });
            }
            if structured && name == "intent.md" {
                prop_assert_eq!(r.status, 404);
            }
            if !crate::ports::is_allowed_doc_name(&name) {
                prop_assert_eq!(r.status, 403);
            }
        }

        #[test]
        fn put_round_trips_any_text_exactly(text in "\\PC{0,200}|[\\r\\n\\t ]{0,20}") {
            let m = Mem::with("plan.md", b"old");
            let base = BlobHash::of_blob(b"old");
            let r = put(Some(&m), "plan.md", &body(&text, base.as_str()));
            prop_assert_eq!(r.status, 200);
            let g = get(Some(&m), "plan.md");
            prop_assert_eq!(g.body["content"].as_str(), Some(text.as_str()));
            prop_assert_eq!(&g.body["hash"], &r.body["hash"]);
        }

        #[test]
        fn a_write_succeeds_if_and_only_if_base_is_current(
            old in prop::collection::vec(any::<u8>(), 0..40),
            other in prop::collection::vec(any::<u8>(), 0..40),
            use_old in any::<bool>(),
        ) {
            // Half the bases derive from `old`, so a match is not left to chance.
            let base_of = if use_old { old.clone() } else { other };
            let m = Mem::with("plan.md", &old);
            let base = BlobHash::of_blob(&base_of);
            let r = put(Some(&m), "plan.md", &body("n", base.as_str()));
            prop_assert_eq!(r.status == 200, old == base_of);
            if r.status != 200 {
                prop_assert_eq!(r.status, 409);
                let cur = BlobHash::of_blob(&old);
                prop_assert_eq!(r.body["current_hash"].as_str(), Some(cur.as_str()));
            }
        }
    }
}
