//! The approval service: the dialog's nonce and the approve transaction. It validates and maps;
//! every rule (tick, hash, nonce, step order, gate state) is in `monitor_core::gate`.
//!
//! The only way to write `plan.md` or the marker from here is `approve`, which needs a nonce
//! issued by `dialog` for the exact bytes the owner was shown. Transcript and hook ingest hold
//! no `GateService`.

#![allow(dead_code)]

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use monitor_core::gate::approval::{Failure, Outcome, Step};
use monitor_core::gate::tick::{
    approval_line_number, approval_line_ticked, tick_plan_approved, TickError, Ticked,
};
use monitor_core::gate::{
    derive_gate, ApprovalDate, BlobHash, GateState, Marker, NonceBook, MIN_ID_LEN,
};
use serde_json::{json, Value};

use crate::app::docs::{from_store_error, Reply};
use crate::ports::{AuditLine, AuditLog, Clock, Doc, Entropy, PlanStore, StoreError};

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
    nonces: NonceBook,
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
                entropy,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The gate state, always from disk: plan hash, approval line and marker bytes.
    pub fn gate_state(&self) -> GateState {
        match self.read_gate() {
            Ok((_, gate)) => gate,
            Err(_) => GateState::Hidden,
        }
    }

    fn read_gate(&self) -> Result<(Doc, GateState), StoreError> {
        let plan = self.store.read(PLAN)?;
        let marker = self.store.read_marker()?;
        let gate = derive_gate(
            Some(&plan.hash),
            approval_line_ticked(&plan.bytes),
            marker.as_deref(),
        );
        Ok((plan, gate))
    }

    /// `POST /api/gate/dialog`: the ticked bytes the owner will approve, and a one-time nonce
    /// bound to the hash of the bytes on disk now and the hash of those ticked bytes.
    pub fn dialog(&self) -> Reply {
        let mut inner = self.lock();
        let (plan, gate) = match self.read_gate() {
            Ok(v) => v,
            Err(StoreError::Missing) => return reason(409, "gate_hidden"),
            Err(e) => return from_store_error(&e),
        };
        match gate {
            GateState::Hidden => return reason(409, "gate_hidden"),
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
        let now = self.clock.monotonic_ms();
        let issued = inner
            .nonces
            .issue(id.clone(), plan.hash, approved.clone(), now);
        if issued.is_err() {
            return internal("internal");
        }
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

    /// `POST /api/gate/approve`, returning the step the transaction ended on as well. Every
    /// path ends on a terminal step: `Done`, or `FailedConsumed` after any failure.
    pub fn approve_traced(&self, body: &[u8]) -> (Reply, Step) {
        let mut inner = self.lock();
        let mut step = Step::START;
        match self.attempt(&mut inner.nonces, &mut step, body) {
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

    /// Steps 1 to 5 of the approval. The nonce is spent by `redeem` before anything is read or
    /// written, so no failure after it can leave it usable; the step machine records that.
    fn attempt(
        &self,
        nonces: &mut NonceBook,
        step: &mut Step,
        body: &[u8],
    ) -> Result<Approved, Refusal> {
        let (nonce, hash) = parse_approve(body)
            .ok_or_else(|| refused(reply(400, json!({ "error": "bad_body" }))))?;
        let redeemed = nonces
            .redeem(&nonce, &hash, self.clock.monotonic_ms())
            .map_err(|_| refused(reason(409, "nonce_invalid")))?;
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
        let written = self.write_ticked(step, &current, &ticked, &redeemed.approved_hash)?;
        let marker = Marker {
            date,
            hash: written.clone(),
        };
        self.store.write_marker(&marker).map_err(|e| Refusal {
            failure: Failure::MarkerWrite,
            reply: from_store_error(&e),
        })?;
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
    use monitor_core::gate::BlobHash;
    use serde_json::json;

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
}
