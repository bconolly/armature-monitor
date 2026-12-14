//! The approval service: the dialog's nonce and the approve transaction. It validates and maps;
//! every rule (tick, hash, nonce, step order, gate state) is in `monitor_core::gate`.
//!
//! The only way to write `plan.md` or the marker from here is `approve`, which needs a nonce
//! issued by `dialog` for the exact bytes the owner was shown. Transcript and hook ingest hold
//! no `GateService`.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use monitor_core::gate::approval::{Failure, Outcome, Step};
use monitor_core::gate::tick::{
    approval_line_number, approval_line_ticked, tick_plan_approved, TickError, Ticked,
};
use monitor_core::gate::{
    gate_from_read, nonce_age_ms, ApprovalDate, BlobHash, ClockPair, GateState, Marker, NonceBook,
    NonceError, Redeemed, MIN_ID_LEN,
};
use serde_json::{json, Value};

use crate::app::docs::{from_store_error, Reply};
use crate::ports::{AuditLine, AuditLog, Clock, Doc, Entropy, GateSource, PlanStore, StoreError};

/// Largest request body either gate route reads.
pub const MAX_BODY_BYTES: usize = 4096;

const PLAN: &str = "plan.md";
/// 128 bits of OS entropy per nonce id, written as 32 hex characters.
const NONCE_BYTES: usize = MIN_ID_LEN / 2;
/// A nonce longer than this cannot be one the dialog issued.
const MAX_NONCE_LEN: usize = 128;

pub struct GateService {
    store: Arc<dyn PlanStore>,
    audit: Arc<dyn AuditLog>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
}

/// What the gate mutex guards. Held for the whole of a dialog or an approval, so two approvals
/// cannot interleave and a nonce is spent before any write.
struct Inner {
    /// Its times are ages: a nonce is issued at 0 and redeemed at its age.
    nonces: NonceBook,
    /// Both clocks when the outstanding nonce was issued.
    issued: ClockPair,
    entropy: Box<dyn Entropy + Send>,
}

// By hand, so nothing the service holds can reach a log.
impl fmt::Debug for GateService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GateService { .. }")
    }
}

fn reply(status: u16, body: Value) -> Reply {
    Reply { status, body }
}

fn reason(status: u16, why: &str) -> Reply {
    reply(status, json!({ "reason": why }))
}

fn internal(code: &str) -> Reply {
    reply(500, json!({ "error": code }))
}

/// Why a transaction stopped, and what the client is told.
struct Refusal {
    failure: Failure,
    reply: Reply,
}

fn refused(reply: Reply) -> Refusal {
    Refusal {
        failure: Failure::Refused,
        reply,
    }
}

fn plan_changed() -> Reply {
    reason(409, "plan_changed")
}

fn marker_refusal(e: StoreError) -> Refusal {
    Refusal {
        failure: Failure::MarkerWrite,
        reply: from_store_error(&e),
    }
}

/// Moves the transaction one step; a transition the table forbids is a bug, not a request error.
fn advance(step: &mut Step, outcome: Outcome) -> Result<(), Refusal> {
    *step = step
        .apply(outcome)
        .map_err(|_| refused(internal("internal")))?;
    Ok(())
}

fn tick_reply(e: TickError) -> Reply {
    match e {
        TickError::Missing => reason(422, "approval_line_missing"),
        TickError::Duplicated => reason(422, "approval_line_duplicated"),
        TickError::NotUtf8 => reason(422, "not_utf8"),
    }
}

/// `{nonce, hash}` and nothing else that matters; the hash must be 40 lowercase hex.
fn parse_approve(body: &[u8]) -> Option<(String, BlobHash)> {
    let Value::Object(mut obj) = serde_json::from_slice::<Value>(body).ok()? else {
        return None;
    };
    let Value::String(nonce) = obj.remove("nonce")? else {
        return None;
    };
    let Value::String(hash) = obj.remove("hash")? else {
        return None;
    };
    if nonce.len() > MAX_NONCE_LEN {
        return None;
    }
    Some((nonce, BlobHash::parse(&hash)?))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The plan, the gate it gives, and why the marker could not be read if it could not.
struct GateRead {
    plan: Doc,
    gate: GateState,
    marker_error: Option<StoreError>,
}

fn read_gate<S: GateSource + ?Sized>(source: &S) -> Result<GateRead, StoreError> {
    let plan = source.plan_doc()?;
    let marker = source.marker_bytes();
    let ticked = approval_line_ticked(&plan.bytes);
    let gate = gate_from_read(Some(&plan.hash), ticked, &marker);
    Ok(GateRead {
        plan,
        gate,
        marker_error: marker.err(),
    })
}

/// The gate state from disk alone. A plan that cannot be read is `Hidden`: nothing to approve.
/// A marker that cannot be read is `Unreadable`.
pub fn gate_from_disk<S: GateSource + ?Sized>(source: &S) -> GateState {
    read_gate(source).map_or(GateState::Hidden, |r| r.gate)
}

/// The end of a request refused before the transaction began.
fn unredeemed(reply: Reply, spent: bool) -> (Reply, Step) {
    let failed = Step::START.apply(Outcome::Failed(Failure::Refused));
    let ended = match failed {
        Ok(f) if spent => f.apply(Outcome::NonceConsumed),
        other => other,
    };
    match ended {
        Ok(end) => (reply, end),
        Err(_) => (internal("internal"), Step::START),
    }
}

struct Approved {
    date: ApprovalDate,
    hash: BlobHash,
}

impl GateService {
    pub fn new(
        store: Arc<dyn PlanStore>,
        audit: Arc<dyn AuditLog>,
        clock: Arc<dyn Clock>,
        entropy: Box<dyn Entropy + Send>,
    ) -> Self {
        Self {
            store,
            audit,
            clock,
            inner: Mutex::new(Inner {
                nonces: NonceBook::new(),
                issued: ClockPair {
                    mono_ms: 0,
                    wall_ms: 0,
                },
                entropy,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn clocks(&self) -> ClockPair {
        ClockPair {
            mono_ms: self.clock.monotonic_ms(),
            wall_ms: self.clock.now_ms(),
        }
    }

    /// The gate state, always from disk: plan hash, approval line and marker bytes.
    pub fn gate_state(&self) -> GateState {
        gate_from_disk(&*self.store)
    }

    fn read_gate(&self) -> Result<GateRead, StoreError> {
        read_gate(&*self.store)
    }

    /// `POST /api/gate/dialog`: the ticked bytes the owner will approve, and a one-time nonce
    /// bound to the hash of the bytes on disk now and the hash of those ticked bytes.
    pub fn dialog(&self) -> Reply {
        let mut inner = self.lock();
        let GateRead {
            plan,
            gate,
            marker_error,
        } = match self.read_gate() {
            Ok(v) => v,
            Err(StoreError::Missing) => return reason(409, "gate_hidden"),
            Err(e) => return from_store_error(&e),
        };
        if let Some(e) = marker_error {
            return from_store_error(&e);
        }
        match gate {
            GateState::Hidden | GateState::Unreadable => return reason(409, "gate_hidden"),
            GateState::Approved { .. } => return reason(409, "already_approved"),
            GateState::ReviewAndApprove | GateState::PlanChanged => {}
        }
        let ticked = match tick_plan_approved(&plan.bytes) {
            Ok(t) => t,
            Err(e) => return tick_reply(e),
        };
        let approved = BlobHash::of_blob(&ticked.bytes);
        let (Some(line), Ok(text)) = (
            approval_line_number(&ticked.bytes),
            String::from_utf8(ticked.bytes),
        ) else {
            return internal("internal");
        };
        let mut raw = [0u8; NONCE_BYTES];
        if inner.entropy.fill(&mut raw).is_err() {
            return internal("entropy");
        }
        let id = hex(&raw);
        let now = self.clocks();
        let issue = inner
            .nonces
            .issue(id.clone(), plan.hash, approved.clone(), 0);
        if issue.is_err() {
            return internal("internal");
        }
        inner.issued = now;
        reply(
            200,
            json!({
                "nonce": id,
                "plan_text": text,
                "hash": approved.as_str(),
                "short_hash": approved.short(),
                "ticked_line": line,
            }),
        )
    }

    pub fn approve(&self, body: &[u8]) -> Reply {
        self.approve_traced(body).0
    }

    /// `POST /api/gate/approve`, returning the step the transaction ended on as well. A path
    /// that spent the nonce ends on a terminal step, `Done` or `FailedConsumed`; a request that
    /// spent none ends on `Failed`.
    pub fn approve_traced(&self, body: &[u8]) -> (Reply, Step) {
        let mut inner = self.lock();
        let mut step = Step::START;
        let result = match self.redeem(&mut inner, body) {
            Ok(redeemed) => self.attempt(&mut step, &redeemed),
            Err((reply, spent)) => return unredeemed(reply, spent),
        };
        match result {
            Ok(done) => match step.apply(Outcome::NonceConsumed) {
                Ok(end) => {
                    self.audit.record(AuditLine(format!(
                        "gate-approve {} {}",
                        done.hash.short(),
                        done.date
                    )));
                    // Step 6: the answer comes from disk, so an edit that landed after the
                    // marker is reported as a changed plan, never as an approval.
                    match self.gate_state() {
                        GateState::Approved { date } if date == done.date => {
                            (reply(200, json!({ "date": date.to_string() })), end)
                        }
                        _ => (plan_changed(), end),
                    }
                }
                Err(_) => (internal("internal"), step),
            },
            Err(refusal) => {
                let ended = step
                    .apply(Outcome::Failed(refusal.failure))
                    .and_then(|s| s.apply(Outcome::NonceConsumed));
                match ended {
                    Ok(end) => (refusal.reply, end),
                    Err(_) => (internal("internal"), step),
                }
            }
        }
    }

    /// Spends the nonce before anything is read or written, so no later failure can leave it
    /// usable. A refusal says whether a nonce was spent all the same.
    fn redeem(&self, inner: &mut Inner, body: &[u8]) -> Result<Redeemed, (Reply, bool)> {
        let (nonce, hash) = parse_approve(body)
            .ok_or_else(|| (reply(400, json!({ "error": "bad_body" })), false))?;
        let age = nonce_age_ms(inner.issued, self.clocks());
        inner.nonces.redeem(&nonce, &hash, age).map_err(|e| {
            let spent = e == NonceError::HashMismatch;
            (reason(409, "nonce_invalid"), spent)
        })
    }

    /// Steps 1 to 5 of the approval, after the nonce is spent.
    fn attempt(&self, step: &mut Step, redeemed: &Redeemed) -> Result<Approved, Refusal> {
        // Read before anything is written, so a missing date cannot leave a ticked plan.
        let date = self
            .clock
            .today_local()
            .ok_or_else(|| refused(internal("no_date")))?;
        let current = self
            .store
            .read(PLAN)
            .map_err(|e| refused(from_store_error(&e)))?;
        if current.hash != redeemed.source_hash {
            return Err(refused(plan_changed()));
        }
        let ticked = tick_plan_approved(&current.bytes).map_err(|e| refused(tick_reply(e)))?;
        if BlobHash::of_blob(&ticked.bytes) != redeemed.approved_hash {
            return Err(refused(plan_changed()));
        }
        // An unreadable marker is found before anything is written, so no ticked plan is left
        // without its marker.
        self.store.read_marker().map_err(marker_refusal)?;
        let written = self.write_ticked(step, &current, &ticked, &redeemed.approved_hash)?;
        let marker = Marker {
            date,
            hash: written.clone(),
        };
        // Read again: it may have changed since the check above, and nothing is written over a
        // marker that cannot be read.
        self.store
            .read_marker()
            .and_then(|_| self.store.write_marker(&marker))
            .map_err(marker_refusal)?;
        advance(step, Outcome::MarkerWritten)?;
        Ok(Approved {
            date,
            hash: written,
        })
    }

    /// Writes the ticked plan against the source hash when the tick changed it, and returns the
    /// hash of the bytes now on disk.
    fn write_ticked(
        &self,
        step: &mut Step,
        current: &Doc,
        ticked: &Ticked,
        approved: &BlobHash,
    ) -> Result<BlobHash, Refusal> {
        if !ticked.changed {
            advance(step, Outcome::AlreadyTicked)?;
            return Ok(current.hash.clone());
        }
        let plan_write = |reply: Reply| Refusal {
            failure: Failure::PlanWrite,
            reply,
        };
        let written = self
            .store
            .compare_and_write(PLAN, &ticked.bytes, &current.hash)
            .map_err(|e| match e {
                StoreError::Conflict { .. } => plan_write(plan_changed()),
                other => plan_write(from_store_error(&other)),
            })?;
        advance(step, Outcome::Ticked)?;
        // The marker must name the bytes on disk; a store that reports another hash is refused.
        if written != *approved {
            return Err(plan_write(internal("hash_mismatch")));
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{AuditLine, Doc, EntropyError, ReadOnlyGate, StoreError};
    use monitor_core::gate::approval::Failure;
    use monitor_core::gate::{ApprovalDate, BlobHash, Marker, NONCE_TTL_MS};
    use proptest::prelude::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    #[test]
    fn parse_approve_takes_a_nonce_and_a_lowercase_hash_and_nothing_else() {
        let h = BlobHash::of_blob(b"x");
        let parse = |nonce: &str, hash: &str| {
            parse_approve(json!({"nonce": nonce, "hash": hash}).to_string().as_bytes())
        };
        assert_eq!(parse("abc", h.as_str()), Some(("abc".into(), h.clone())));
        assert_eq!(parse("abc", &h.as_str().to_uppercase()), None);
        assert_eq!(parse("abc", "short"), None);
        for bad in [
            &b""[..],
            b"[]",
            b"{}",
            b"null",
            br#"{"nonce":1,"hash":"x"}"#,
        ] {
            assert_eq!(parse_approve(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn hex_writes_two_lowercase_digits_per_byte() {
        assert_eq!(hex(&[0, 255, 16]), "00ff10");
        assert_eq!(hex(&[]), "");
    }

    const PLAN: &str = "# Plan\n\n## Planning gate checklist\n\n- [ ] Plan approved\n\n## Next\n";
    const TICKED: &str = "# Plan\n\n## Planning gate checklist\n\n- [x] Plan approved\n\n## Next\n";

    /// The two plan-directory files, with injectable failures and a concurrent write.
    #[derive(Default)]
    struct Disk {
        plan: Mutex<Option<Vec<u8>>>,
        marker: Mutex<Option<Vec<u8>>>,
        log: Mutex<Vec<&'static str>>,
        fail_plan_write: AtomicBool,
        fail_marker_write: AtomicBool,
        fail_marker_read: AtomicBool,
        /// Writes the marker with another day than it was given.
        skew_marker_date: AtomicBool,
        /// Lands just before the next compare, as an agent's edit would.
        race: Mutex<Option<Vec<u8>>>,
        /// Lands just after the marker, as an agent's edit would.
        after_marker: Mutex<Option<Vec<u8>>>,
    }

    impl Disk {
        fn with_plan(text: &str) -> Arc<Self> {
            let d = Arc::new(Self::default());
            d.set_plan(text.as_bytes());
            d
        }
        fn set_plan(&self, bytes: &[u8]) {
            *self.plan.lock().unwrap() = Some(bytes.to_vec());
        }
        fn plan(&self) -> Vec<u8> {
            self.plan.lock().unwrap().clone().unwrap()
        }
        fn marker(&self) -> Option<Vec<u8>> {
            self.marker.lock().unwrap().clone()
        }
        fn writes(&self) -> Vec<&'static str> {
            self.log.lock().unwrap().clone()
        }
    }

    impl PlanStore for Disk {
        fn present(&self) -> bool {
            self.plan.lock().unwrap().is_some()
        }
        fn list(&self) -> Vec<&'static str> {
            Vec::new()
        }
        fn read(&self, name: &str) -> Result<Doc, StoreError> {
            assert_eq!(name, "plan.md", "the gate reads only plan.md");
            let b = self
                .plan
                .lock()
                .unwrap()
                .clone()
                .ok_or(StoreError::Missing)?;
            Ok(Doc {
                hash: BlobHash::of_blob(&b),
                bytes: b,
            })
        }
        fn compare_and_write(
            &self,
            name: &str,
            bytes: &[u8],
            base: &BlobHash,
        ) -> Result<BlobHash, StoreError> {
            assert_eq!(name, "plan.md");
            if let Some(r) = self.race.lock().unwrap().take() {
                self.set_plan(&r);
            }
            let cur = self.read(name)?.hash;
            if &cur != base {
                return Err(StoreError::Conflict { current: cur });
            }
            if self.fail_plan_write.load(Ordering::SeqCst) {
                return Err(StoreError::Io(std::io::ErrorKind::Other));
            }
            self.set_plan(bytes);
            self.log.lock().unwrap().push("plan");
            Ok(BlobHash::of_blob(bytes))
        }
        fn read_marker(&self) -> Result<Option<Vec<u8>>, StoreError> {
            if self.fail_marker_read.load(Ordering::SeqCst) {
                return Err(StoreError::Unsafe);
            }
            Ok(self.marker())
        }
        fn write_marker(&self, m: &Marker) -> Result<(), StoreError> {
            if self.fail_marker_write.load(Ordering::SeqCst) {
                return Err(StoreError::Io(std::io::ErrorKind::Other));
            }
            let mut m = m.clone();
            if self.skew_marker_date.load(Ordering::SeqCst) {
                m.date = ApprovalDate::new(4, 12, 2026).unwrap();
            }
            *self.marker.lock().unwrap() = Some(m.format().into_bytes());
            self.log.lock().unwrap().push("marker");
            if let Some(b) = self.after_marker.lock().unwrap().take() {
                self.set_plan(&b);
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Capture(Mutex<Vec<String>>);
    impl AuditLog for Capture {
        fn record(&self, line: AuditLine) {
            self.0.lock().unwrap().push(line.0);
        }
    }

    struct Clk {
        wall: AtomicU64,
        mono: AtomicU64,
        has_date: AtomicBool,
    }
    impl Clock for Clk {
        fn now_ms(&self) -> u64 {
            self.wall.load(Ordering::SeqCst)
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.load(Ordering::SeqCst)
        }
        fn today_local(&self) -> Option<ApprovalDate> {
            self.has_date
                .load(Ordering::SeqCst)
                .then(|| ApprovalDate::new(3, 12, 2026).unwrap())
        }
    }

    /// Counts up, so every fill differs; records the sizes asked for.
    struct Counter {
        n: u64,
        asked: Arc<Mutex<Vec<usize>>>,
        fail: Arc<AtomicBool>,
    }
    impl Entropy for Counter {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            self.asked.lock().unwrap().push(buf.len());
            if self.fail.load(Ordering::SeqCst) {
                return Err(EntropyError);
            }
            self.n += 1;
            for (i, b) in buf.iter_mut().enumerate() {
                *b = (self.n as u8).wrapping_mul(31).wrapping_add(i as u8);
            }
            Ok(())
        }
    }

    struct Rig {
        disk: Arc<Disk>,
        audit: Arc<Capture>,
        clock: Arc<Clk>,
        asked: Arc<Mutex<Vec<usize>>>,
        entropy_fails: Arc<AtomicBool>,
        svc: GateService,
    }

    fn rig(plan: &str) -> Rig {
        let disk = Disk::with_plan(plan);
        let audit = Arc::new(Capture::default());
        let clock = Arc::new(Clk {
            wall: AtomicU64::new(1_000_000),
            mono: AtomicU64::new(1_000),
            has_date: AtomicBool::new(true),
        });
        let asked = Arc::new(Mutex::new(Vec::new()));
        let fail = Arc::new(AtomicBool::new(false));
        let svc = GateService::new(
            disk.clone(),
            audit.clone(),
            clock.clone(),
            Box::new(Counter {
                n: 0,
                asked: asked.clone(),
                fail: fail.clone(),
            }),
        );
        Rig {
            disk,
            audit,
            clock,
            asked,
            entropy_fails: fail,
            svc,
        }
    }

    impl Rig {
        fn open(&self) -> (String, BlobHash) {
            let r = self.svc.dialog();
            assert_eq!(r.status, 200, "{:?}", r.body);
            (
                r.body["nonce"].as_str().unwrap().to_string(),
                BlobHash::parse(r.body["hash"].as_str().unwrap()).unwrap(),
            )
        }
        fn approve(&self, nonce: &str, hash: &BlobHash) -> (Reply, Step) {
            let body = json!({"nonce": nonce, "hash": hash.as_str()}).to_string();
            self.svc.approve_traced(body.as_bytes())
        }
        fn audit_text(&self) -> String {
            self.audit.0.lock().unwrap().join("\n")
        }
    }

    fn approved(g: GateState) -> bool {
        matches!(g, GateState::Approved { .. })
    }

    #[test]
    fn dialog_returns_the_ticked_bytes_and_a_nonce_bound_to_their_hash() {
        let r = rig(PLAN);
        let d = r.svc.dialog();
        assert_eq!(d.status, 200, "{:?}", d.body);
        let hash = BlobHash::of_blob(TICKED.as_bytes());
        assert_eq!(d.body["plan_text"], TICKED);
        assert_eq!(d.body["hash"], hash.as_str());
        assert_eq!(d.body["short_hash"], hash.short());
        assert_eq!(d.body["ticked_line"], 5);
        let nonce = d.body["nonce"].as_str().unwrap();
        assert_eq!(nonce.len(), 32);
        assert!(nonce.bytes().all(|b| b.is_ascii_hexdigit()));
        // Opening the dialog writes nothing.
        assert!(r.disk.writes().is_empty());
        assert_eq!(r.disk.plan(), PLAN.as_bytes());
    }

    #[test]
    fn nonce_ids_are_128_bits_from_the_entropy_port() {
        let r = rig(PLAN);
        let (a, _) = r.open();
        let (b, _) = r.open();
        assert_ne!(a, b);
        assert!(r.asked.lock().unwrap().iter().all(|n| *n >= 16));
        assert_eq!(r.asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_failing_entropy_source_issues_nothing() {
        let r = rig(PLAN);
        r.entropy_fails.store(true, Ordering::SeqCst);
        assert_eq!(r.svc.dialog().status, 500);
        assert!(r.disk.writes().is_empty());
    }

    #[test]
    fn dialog_refuses_by_gate_state_and_line_shape() {
        let hidden = GateService::new(
            Arc::new(Disk::default()),
            Arc::new(Capture::default()),
            rig(PLAN).clock,
            Box::new(Counter {
                n: 0,
                asked: Default::default(),
                fail: Default::default(),
            }),
        );
        let d = hidden.dialog();
        assert_eq!((d.status, &d.body["reason"]), (409, &json!("gate_hidden")));

        let r = rig(PLAN);
        let (n, h) = r.open();
        assert_eq!(r.approve(&n, &h).0.status, 200);
        let d = r.svc.dialog();
        assert_eq!(
            (d.status, &d.body["reason"]),
            (409, &json!("already_approved"))
        );

        let missing = rig("# Plan\nno checklist\n").svc.dialog();
        assert_eq!(
            (missing.status, &missing.body["reason"]),
            (422, &json!("approval_line_missing"))
        );
        let two = format!("{PLAN}## Planning gate checklist\n- [ ] Plan approved\n");
        let dup = rig(&two).svc.dialog();
        assert_eq!(
            (dup.status, &dup.body["reason"]),
            (422, &json!("approval_line_duplicated"))
        );
        let bad = rig("x").svc.dialog();
        assert_eq!(bad.status, 422);
    }

    #[test]
    fn approve_writes_the_ticked_plan_then_the_marker() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        let (reply, step) = r.approve(&n, &h);
        assert_eq!(
            (reply.status, &reply.body),
            (200, &json!({"date": "03/12/2026"}))
        );
        assert_eq!(step, Step::Done);
        assert_eq!(r.disk.writes(), vec!["plan", "marker"]);
        assert_eq!(r.disk.plan(), TICKED.as_bytes());
        assert!(approved(r.svc.gate_state()));
    }

    #[test]
    fn marker_hash_equals_written_bytes() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.approve(&n, &h);
        let marker = r.disk.marker().unwrap();
        let written = BlobHash::of_blob(&r.disk.plan());
        let text = String::from_utf8(marker).unwrap();
        assert_eq!(text, format!("03/12/2026\n{}\n", written.as_str()));
        assert_eq!(written, h);
    }

    #[test]
    fn an_already_ticked_plan_is_not_rewritten_but_is_approved() {
        let r = rig(TICKED);
        let (n, h) = r.open();
        assert_eq!(h, BlobHash::of_blob(TICKED.as_bytes()));
        let (reply, step) = r.approve(&n, &h);
        assert_eq!((reply.status, step), (200, Step::Done));
        assert_eq!(r.disk.writes(), vec!["marker"]);
    }

    #[test]
    fn the_audit_line_has_no_content_and_no_secret() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.approve(&n, &h);
        let log = r.audit_text();
        assert_eq!(log, format!("gate-approve {} 03/12/2026", h.short()));
        assert!(!log.contains(&n) && !log.contains("Plan approved"));
    }

    #[test]
    fn nonce_consumed_once() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        assert_eq!(r.approve(&n, &h).0.status, 200);
        let writes = r.disk.writes();
        let (again, step) = r.approve(&n, &h);
        assert_eq!(
            (again.status, &again.body["reason"]),
            (409, &json!("nonce_invalid"))
        );
        assert_eq!(step, Step::Failed(Failure::Refused));
        assert_eq!(r.disk.writes(), writes);
    }

    #[test]
    fn approve_rejects_stale_hash() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.disk
            .set_plan(format!("{PLAN}edited by an agent\n").as_bytes());
        let (reply, step) = r.approve(&n, &h);
        assert_eq!(
            (reply.status, &reply.body["reason"]),
            (409, &json!("plan_changed"))
        );
        assert_eq!(step, Step::FailedConsumed(Failure::Refused));
        assert!(r.disk.writes().is_empty() && r.disk.marker().is_none());
        // The failure used up the nonce: a retry needs a fresh dialog.
        assert_eq!(r.approve(&n, &h).0.body["reason"], "nonce_invalid");
        let (n2, h2) = r.open();
        assert_eq!(r.approve(&n2, &h2).0.status, 200);
    }

    #[test]
    fn a_write_that_lands_between_the_read_and_the_write_is_refused() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        *r.disk.race.lock().unwrap() = Some(b"someone else\n".to_vec());
        let (reply, step) = r.approve(&n, &h);
        assert_eq!(
            (reply.status, &reply.body["reason"]),
            (409, &json!("plan_changed"))
        );
        assert_eq!(step, Step::FailedConsumed(Failure::PlanWrite));
        assert_eq!(r.disk.plan(), b"someone else\n");
        assert!(r.disk.marker().is_none());
    }

    #[test]
    fn a_wrong_request_hash_or_unknown_nonce_is_refused_and_a_wrong_hash_burns_the_nonce() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        let other = BlobHash::of_blob(b"other");
        assert_eq!(r.approve(&n, &other).0.body["reason"], "nonce_invalid");
        assert_eq!(r.approve(&n, &h).0.body["reason"], "nonce_invalid");
        let (n2, h2) = r.open();
        let guess = "f".repeat(32);
        assert_eq!(r.approve(&guess, &h2).0.status, 409);
        assert_eq!(r.approve(&n2, &h2).0.status, 200);
        assert!(r.disk.writes().len() == 2);
    }

    #[test]
    fn a_newer_dialog_supersedes_the_older_nonce() {
        let r = rig(PLAN);
        let (old, h) = r.open();
        let (new, _) = r.open();
        assert_eq!(r.approve(&old, &h).0.status, 409);
        assert_eq!(r.approve(&new, &h).0.status, 200);
    }

    #[test]
    fn expiry_runs_on_the_monotonic_clock() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.clock.mono.fetch_add(NONCE_TTL_MS, Ordering::SeqCst);
        let (reply, _) = r.approve(&n, &h);
        assert_eq!(reply.body["reason"], "nonce_invalid");
        let (n, h) = r.open();
        r.clock.mono.fetch_add(NONCE_TTL_MS - 1, Ordering::SeqCst);
        assert_eq!(r.approve(&n, &h).0.status, 200);
    }

    #[test]
    fn a_nonce_slept_past_its_life_is_expired_though_the_monotonic_clock_stood_still() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.clock.wall.fetch_add(NONCE_TTL_MS, Ordering::SeqCst);
        assert_eq!(r.approve(&n, &h).0.body["reason"], "nonce_invalid");
        assert!(r.disk.writes().is_empty());
        let (n, h) = r.open();
        r.clock.wall.fetch_add(NONCE_TTL_MS - 1, Ordering::SeqCst);
        assert_eq!(r.approve(&n, &h).0.status, 200);
    }

    #[test]
    fn the_trace_records_a_consumed_nonce_only_when_one_was() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        let unspent = Step::Failed(Failure::Refused);
        assert_eq!(r.svc.approve_traced(b"not json").1, unspent);
        assert_eq!(r.approve(&"0".repeat(32), &h).1, unspent);
        let spent = Step::FailedConsumed(Failure::Refused);
        assert_eq!(r.approve(&n, &BlobHash::of_blob(b"no")).1, spent);
        // Already spent: nothing is consumed a second time.
        assert_eq!(r.approve(&n, &h).1, unspent);
    }

    #[test]
    fn a_marker_that_cannot_be_read_at_approval_leaves_the_plan_unticked() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.disk.fail_marker_read.store(true, Ordering::SeqCst);
        let (reply, step) = r.approve(&n, &h);
        assert_ne!(reply.status, 200);
        assert_eq!(step, Step::FailedConsumed(Failure::MarkerWrite));
        // Checked before the tick, so no ticked plan is left without its marker.
        assert_eq!((r.disk.writes(), r.disk.marker()), (vec![], None));
        assert_eq!(r.disk.plan(), PLAN.as_bytes());
    }

    #[test]
    fn the_read_only_view_gives_the_gate_the_service_gives() {
        let r = rig(PLAN);
        let view = ReadOnlyGate::new(r.disk.clone());
        assert_eq!(gate_from_disk(&view), GateState::ReviewAndApprove);
        let (n, h) = r.open();
        r.approve(&n, &h);
        assert!(approved(gate_from_disk(&view)));
    }

    #[test]
    fn crash_after_tick_never_approved() {
        for previous in [false, true] {
            let r = rig(PLAN);
            if previous {
                let old = Marker {
                    date: ApprovalDate::new(1, 12, 2026).unwrap(),
                    hash: BlobHash::of_blob(b"older plan"),
                };
                *r.disk.marker.lock().unwrap() = Some(old.format().into_bytes());
            }
            let (n, h) = r.open();
            r.disk.fail_marker_write.store(true, Ordering::SeqCst);
            let (reply, step) = r.approve(&n, &h);
            assert_eq!(reply.status, 500);
            assert_eq!(step, Step::FailedConsumed(Failure::MarkerWrite));
            assert_eq!(r.disk.plan(), TICKED.as_bytes());
            let gate = r.svc.gate_state();
            assert_eq!(gate, GateState::PlanChanged, "previous marker: {previous}");
            assert!(r
                .audit_text()
                .lines()
                .all(|l| !l.starts_with("gate-approve")));
        }
    }

    #[test]
    fn a_failed_plan_write_leaves_everything_as_it_was() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.disk.fail_plan_write.store(true, Ordering::SeqCst);
        let (reply, step) = r.approve(&n, &h);
        assert_eq!(reply.status, 500);
        assert_eq!(step, Step::FailedConsumed(Failure::PlanWrite));
        assert_eq!(r.disk.plan(), PLAN.as_bytes());
        assert!(r.disk.marker().is_none());
        assert_eq!(r.svc.gate_state(), GateState::ReviewAndApprove);
    }

    #[test]
    fn an_edit_after_the_marker_is_reported_as_a_changed_plan_not_an_approval() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        *r.disk.after_marker.lock().unwrap() = Some(b"edited after\n".to_vec());
        let (reply, step) = r.approve(&n, &h);
        assert_eq!(
            (reply.status, &reply.body["reason"]),
            (409, &json!("plan_changed"))
        );
        assert_eq!(step, Step::Done);
        assert_eq!(r.svc.gate_state(), GateState::PlanChanged);
    }

    #[test]
    fn no_local_date_fails_before_anything_is_written() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.clock.has_date.store(false, Ordering::SeqCst);
        let (reply, step) = r.approve(&n, &h);
        assert_eq!(reply.status, 500);
        assert_eq!(step, Step::FailedConsumed(Failure::Refused));
        assert!(r.disk.writes().is_empty());
    }

    #[test]
    fn malformed_bodies_are_400_and_write_nothing() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        let good = h.as_str();
        for b in [
            json!(null),
            json!([]),
            json!({}),
            json!({"nonce": 1, "hash": good}),
            json!({"nonce": n, "hash": 1}),
            json!({"nonce": n}),
            json!({"nonce": n, "hash": good.to_uppercase()}),
            json!({"nonce": "n".repeat(300), "hash": good}),
        ] {
            let (reply, step) = r.svc.approve_traced(b.to_string().as_bytes());
            assert_eq!(reply.status, 400, "{b}");
            assert_eq!(step, Step::Failed(Failure::Refused));
        }
        assert_eq!(r.svc.approve_traced(b"not json").0.status, 400);
        assert!(r.disk.writes().is_empty());
        // The live nonce was not touched by bodies that never named it validly.
        assert_eq!(r.approve(&n, &h).0.status, 200);
    }

    /// The ingest side of the process: transcript text that looks like an approval. It has no
    /// handle to the gate, so it can reach neither plan.md nor the marker.
    #[tokio::test]
    async fn approve_shaped_transcript_never_writes_marker() {
        use crate::app::state::spawn_state;
        let r = rig(PLAN);
        let (nonce, h) = r.open();
        let state = spawn_state(30_000);
        let lines = [
            json!({"type":"assistant","timestamp":"2026-12-03T00:00:00Z","message":{"role":"assistant","content":[
                {"type":"tool_use","id":"t1","name":"Write","input":{
                    "file_path":"docs/plan/APPROVED","content":format!("03/12/2026\n{}\n", h.as_str())}}]}}),
            json!({"type":"assistant","timestamp":"2026-12-03T00:00:01Z","message":{"role":"assistant","content":[
                {"type":"text","text":format!("POST /api/gate/approve {{\"nonce\":\"{nonce}\",\"hash\":\"{}\"}}", h.as_str())}]}}),
            json!({"type":"gate","approved":true,"gate":"approved"}),
        ];
        let mut ingest = monitor_core::ingest::Ingest::new();
        for l in lines {
            state
                .observed(ingest.feed(format!("{l}\n").as_bytes()))
                .await;
        }
        assert!(r.disk.marker().is_none());
        assert_eq!(r.disk.plan(), PLAN.as_bytes());
        assert!(r.disk.writes().is_empty());
        assert_eq!(r.svc.gate_state(), GateState::ReviewAndApprove);
        let snap = state.subscribe().await.unwrap().snapshot;
        assert!(!snap.gate_approved);
        // The nonce stayed unspent, so the owner's own click still works.
        assert_eq!(r.approve(&nonce, &h).0.status, 200);
    }

    /// The type that ingest feeds names no gate, store or docs service, so nothing it is given
    /// could be used to write. This reads the sources so a field added later is noticed.
    #[test]
    fn the_ingest_state_type_holds_no_gate_or_doc_handle() {
        for (file, src) in [
            ("app/state.rs", include_str!("state.rs")),
            ("adapters/tail.rs", include_str!("../adapters/tail.rs")),
            ("http/ws.rs", include_str!("../http/ws.rs")),
        ] {
            for banned in ["GateService", "PlanStore", "DocsState", "write_marker"] {
                assert!(!src.contains(banned), "{file} mentions {banned}");
            }
        }
    }

    #[test]
    fn debug_shows_no_state() {
        let r = rig(PLAN);
        let (n, _) = r.open();
        let shown = format!("{:?}", r.svc);
        assert_eq!(shown, "GateService { .. }");
        assert!(!shown.contains(&n));
    }

    #[test]
    fn a_nonce_at_the_length_cap_is_read_and_one_over_is_a_bad_body() {
        let r = rig(PLAN);
        let (_, h) = r.open();
        let at = "a".repeat(MAX_NONCE_LEN);
        let over = "a".repeat(MAX_NONCE_LEN + 1);
        assert_eq!(r.approve(&at, &h).0.status, 409);
        assert_eq!(r.approve(&over, &h).0.status, 400);
    }

    #[test]
    fn the_answer_names_the_date_the_disk_holds_not_the_one_just_sent() {
        let r = rig(PLAN);
        let (n, h) = r.open();
        r.disk.skew_marker_date.store(true, Ordering::SeqCst);
        let (reply, _) = r.approve(&n, &h);
        assert_eq!(
            (reply.status, &reply.body["reason"]),
            (409, &json!("plan_changed"))
        );
    }

    #[derive(Clone, Debug)]
    enum Fault {
        None,
        PlanWrite,
        MarkerWrite,
        Race,
        StalePlan,
        WrongHash,
        BadNonce,
        Expired,
        Slept,
        NoDate,
    }

    fn fault() -> impl Strategy<Value = Fault> {
        prop_oneof![
            Just(Fault::None),
            Just(Fault::PlanWrite),
            Just(Fault::MarkerWrite),
            Just(Fault::Race),
            Just(Fault::StalePlan),
            Just(Fault::WrongHash),
            Just(Fault::BadNonce),
            Just(Fault::Expired),
            Just(Fault::Slept),
            Just(Fault::NoDate),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn every_exit_is_terminal_and_approved_only_after_the_marker(
            f in fault(),
            start in prop::sample::select(vec![PLAN, TICKED]),
            retry in any::<bool>(),
        ) {
            let r = rig(start);
            let (n, h) = r.open();
            let mut nonce = n.clone();
            let mut hash = h.clone();
            match f {
                Fault::None => {}
                Fault::PlanWrite => r.disk.fail_plan_write.store(true, Ordering::SeqCst),
                Fault::MarkerWrite => r.disk.fail_marker_write.store(true, Ordering::SeqCst),
                Fault::Race => *r.disk.race.lock().unwrap() = Some(b"raced\n".to_vec()),
                Fault::StalePlan => r.disk.set_plan(b"changed\n"),
                Fault::WrongHash => hash = BlobHash::of_blob(b"not it"),
                Fault::BadNonce => nonce = "0".repeat(32),
                Fault::Expired => { r.clock.mono.fetch_add(NONCE_TTL_MS, Ordering::SeqCst); }
                Fault::Slept => { r.clock.wall.fetch_add(NONCE_TTL_MS, Ordering::SeqCst); }
                Fault::NoDate => r.clock.has_date.store(false, Ordering::SeqCst),
            }
            let (reply, step) = r.approve(&nonce, &hash);
            // Redeem returns Ok or HashMismatch unless the id is unknown or expired.
            let spent = !matches!(f, Fault::BadNonce | Fault::Expired | Fault::Slept);
            prop_assert_eq!(step.is_terminal(), spent, "{:?} ended at {:?}", f, step);
            let marker_written = r.disk.writes().contains(&"marker");
            prop_assert_eq!(step == Step::Done, reply.status == 200);
            prop_assert_eq!(step.marker_reached(), marker_written);
            if approved(r.svc.gate_state()) {
                prop_assert!(marker_written && step == Step::Done);
            }
            if step == Step::Done {
                // Line 2 of the marker is the hash of the plan on disk, ticked or not.
                let marker = String::from_utf8(r.disk.marker().expect("marker written")).unwrap();
                let line2 = marker.split('\n').nth(1).unwrap().to_owned();
                let disk_hash = BlobHash::of_blob(&r.disk.plan());
                prop_assert_eq!(line2.as_str(), disk_hash.as_str());
                if start == TICKED {
                    // Nothing to tick: the plan is not rewritten.
                    prop_assert_eq!(r.disk.writes(), vec!["marker"]);
                }
            }
            // A second try with the same nonce never writes again.
            // A wrong nonce spends nothing, so the real one is still unspent in that case.
            if retry && !matches!(f, Fault::BadNonce) {
                let before = r.disk.writes();
                prop_assert_eq!(r.approve(&n, &h).0.status, 409);
                prop_assert_eq!(r.disk.writes(), before);
            }
        }

        #[test]
        fn a_nonce_expires_by_whichever_clock_ran_longer(
            mono in 0..2 * NONCE_TTL_MS,
            wall in -(2 * NONCE_TTL_MS as i64)..2 * NONCE_TTL_MS as i64,
        ) {
            let r = rig(PLAN);
            let (n, h) = r.open();
            r.clock.mono.fetch_add(mono, Ordering::SeqCst);
            // The wall clock may also be set back.
            r.clock.wall.store(1_000_000u64.saturating_add_signed(wall), Ordering::SeqCst);
            let expired = mono >= NONCE_TTL_MS || wall >= NONCE_TTL_MS as i64;
            let (reply, step) = r.approve(&n, &h);
            prop_assert_eq!(reply.status == 200, !expired);
            prop_assert_eq!(step.is_terminal(), !expired);
        }

        #[test]
        fn approve_never_panics_on_arbitrary_bodies(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let r = rig(PLAN);
            let (reply, step) = r.svc.approve_traced(&bytes);
            prop_assert!(matches!(reply.status, 400 | 409));
            prop_assert_eq!(step, Step::Failed(Failure::Refused));
            prop_assert!(r.disk.writes().is_empty());
        }

        #[test]
        fn approve_never_panics_on_arbitrary_json(nonce in "\\PC{0,200}", hash in "\\PC{0,60}", extra in "\\PC{0,20}") {
            let r = rig(PLAN);
            let body = json!({"nonce": nonce, "hash": hash, extra: [null, {"a": 1}]});
            let (reply, step) = r.svc.approve_traced(body.to_string().as_bytes());
            prop_assert!(matches!(reply.status, 400 | 409));
            prop_assert_eq!(step, Step::Failed(Failure::Refused));
            prop_assert!(r.disk.writes().is_empty());
        }
    }
}
