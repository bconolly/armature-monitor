//! `/api/gate/dialog` and `/api/gate/approve`. This layer checks the guard, the fetch metadata,
//! the content type and the body cap, then maps the service's reply; the rules live in
//! `app::gate`. Both routes are `POST` only and need the exact `Origin`: there is no
//! absent-Origin allowance here.

use std::fmt;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use serde_json::{json, Value};

use crate::app::docs::Reply;
use crate::app::gate::{GateService, MAX_BODY_BYTES};
use crate::http::docs::{is_json, send, TOKEN_HEADER};
use crate::http::guard::{Guard, OriginRule, Presented};

struct GateRoutes {
    guard: Guard,
    service: Option<Arc<GateService>>,
}

// By hand, so the token held by the guard can never reach a log.
impl fmt::Debug for GateRoutes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GateRoutes { .. }")
    }
}

pub fn router(guard: Guard, service: Option<Arc<GateService>>) -> Router {
    Router::new()
        .route("/api/gate/dialog", post(dialog))
        .route("/api/gate/approve", post(approve))
        .with_state(Arc::new(GateRoutes { guard, service }))
}

impl GateRoutes {
    /// Host, exact Origin and token. A missing Origin is refused: unlike a read, an approval is
    /// never a request a browser may send without one.
    fn allowed(&self, headers: &HeaderMap) -> bool {
        let presented = Presented {
            host: headers.get(header::HOST).map(|v| v.as_bytes()),
            origin: headers.get(header::ORIGIN).map(|v| v.as_bytes()),
            token: headers.get(TOKEN_HEADER).map(|v| v.as_bytes()),
        };
        self.guard.check(&presented, OriginRule::Exact).is_ok()
    }
}

/// Browsers set `Sec-Fetch-Site` themselves and a page cannot change it. A non-browser client
/// can forge it, so this narrows the callers and is not a control on its own.
fn same_origin_fetch(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_some_and(|v| v.as_bytes() == b"same-origin")
}

/// The JSON body, read to the cap; a refusal otherwise.
async fn json_body(headers: &HeaderMap, body: Body) -> Result<Bytes, Response> {
    if !is_json(headers) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    }
    // One byte over the cap is read so "too big" can be told apart from a read error.
    match axum::body::to_bytes(body, MAX_BODY_BYTES + 1).await {
        Ok(b) if b.len() <= MAX_BODY_BYTES => Ok(b),
        _ => Err(StatusCode::PAYLOAD_TOO_LARGE.into_response()),
    }
}

/// The service blocks on disk IO and holds the gate mutex, so it runs off the async threads.
async fn run(job: impl FnOnce() -> Reply + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(job).await {
        Ok(reply) => send(reply),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn bad_body() -> Response {
    send(Reply {
        status: 400,
        body: json!({ "error": "bad_body" }),
    })
}

async fn dialog(State(st): State<Arc<GateRoutes>>, req: Request<Body>) -> Response {
    let (parts, body) = req.into_parts();
    if !st.allowed(&parts.headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let bytes = match json_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(refusal) => return refusal,
    };
    if serde_json::from_slice::<Value>(&bytes).is_err() {
        return bad_body();
    }
    let Some(service) = st.service.clone() else {
        return send(Reply {
            status: 409,
            body: json!({ "reason": "gate_hidden" }),
        });
    };
    run(move || service.dialog()).await
}

async fn approve(State(st): State<Arc<GateRoutes>>, req: Request<Body>) -> Response {
    let (parts, body) = req.into_parts();
    if !st.allowed(&parts.headers) || !same_origin_fetch(&parts.headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let bytes = match json_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(refusal) => return refusal,
    };
    let Some(service) = st.service.clone() else {
        // No plan directory, so no dialog was ever opened and no nonce exists.
        return send(Reply {
            status: 409,
            body: json!({ "reason": "nonce_invalid" }),
        });
    };
    run(move || service.approve(&bytes)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::entropy::OsEntropy;
    use crate::adapters::plan_store::FsPlanStore;
    use crate::app::gate::{GateService, MAX_BODY_BYTES};
    use crate::http::testing::{request, serve, Res};
    use crate::ports::{AuditLine, AuditLog, Clock};
    use monitor_core::gate::{ApprovalDate, BlobHash};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const PLAN: &str = "# Plan\n\n## Planning gate checklist\n\n- [ ] Plan approved\n";
    const TICKED: &str = "# Plan\n\n## Planning gate checklist\n\n- [x] Plan approved\n";
    const JSON: (&str, &str) = ("content-type", "application/json");
    const SAME: (&str, &str) = ("sec-fetch-site", "same-origin");

    #[derive(Default)]
    struct Capture(Mutex<Vec<String>>);
    impl AuditLog for Capture {
        fn record(&self, line: AuditLine) {
            self.0.lock().unwrap().push(line.0);
        }
    }

    struct Fixed;
    impl Clock for Fixed {
        fn now_ms(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            1
        }
        fn today_local(&self) -> Option<ApprovalDate> {
            ApprovalDate::new(3, 12, 2026)
        }
    }

    type Case<'a> = (&'a str, Vec<(&'a str, &'a str)>, &'a str);

    struct Rig {
        dir: tempfile::TempDir,
        addr: SocketAddr,
        host: String,
        origin: String,
        audit: Arc<Capture>,
    }

    async fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs/plan")).unwrap();
        std::fs::write(dir.path().join("docs/plan/plan.md"), PLAN).unwrap();
        let audit = Arc::new(Capture::default());
        let store = Arc::new(FsPlanStore::new(dir.path(), audit.clone()).unwrap());
        let svc = GateService::new(store, audit.clone(), Arc::new(Fixed), Box::new(OsEntropy));
        let l = crate::http::bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        serve(
            l,
            router(
                Guard::new(addr.port(), TOKEN).expect("token"),
                Some(Arc::new(svc)),
            ),
        );
        Rig {
            dir,
            addr,
            host: format!("127.0.0.1:{}", addr.port()),
            origin: format!("http://127.0.0.1:{}", addr.port()),
            audit,
        }
    }

    impl Rig {
        async fn post(&self, path: &str, extra: &[(&str, &str)], body: &[u8]) -> Res {
            let mut h = vec![("x-monitor-token", TOKEN), ("origin", self.origin.as_str())];
            h.extend_from_slice(extra);
            request(self.addr, "POST", path, &self.host, &h, body).await
        }
        async fn dialog(&self) -> serde_json::Value {
            let r = self.post("/api/gate/dialog", &[JSON], b"{}").await;
            assert_eq!(r.status, 200, "{}", r.body);
            serde_json::from_str(&r.body).unwrap()
        }
        fn approve_body(d: &serde_json::Value) -> String {
            serde_json::json!({"nonce": d["nonce"], "hash": d["hash"]}).to_string()
        }
        fn plan(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("docs/plan/plan.md")).unwrap()
        }
        fn marker(&self) -> Option<String> {
            std::fs::read_to_string(self.dir.path().join("docs/plan/APPROVED")).ok()
        }
    }

    #[tokio::test]
    async fn dialog_then_approve_writes_the_ticked_plan_and_the_marker() {
        let r = rig().await;
        let d = r.dialog().await;
        assert_eq!(d["plan_text"], TICKED);
        // Opening the dialog changed nothing on disk.
        assert_eq!((r.plan().as_str(), r.marker()), (PLAN, None));
        let a = r
            .post(
                "/api/gate/approve",
                &[JSON, SAME],
                Rig::approve_body(&d).as_bytes(),
            )
            .await;
        assert_eq!(a.status, 200, "{}", a.body);
        assert_eq!(a.body, r#"{"date":"03/12/2026"}"#);
        assert_eq!(r.plan(), TICKED);
        let hash = BlobHash::of_blob(TICKED.as_bytes());
        assert_eq!(
            r.marker().unwrap(),
            format!("03/12/2026\n{}\n", hash.as_str())
        );
        let log = r.audit.0.lock().unwrap().join("\n");
        assert!(
            log.contains(&format!("gate-approve {} 03/12/2026", hash.short())),
            "{log}"
        );
        assert!(!log.contains(d["nonce"].as_str().unwrap()) && !log.contains(TOKEN));
        // Spent: the same request again is refused and writes nothing.
        let again = r
            .post(
                "/api/gate/approve",
                &[JSON, SAME],
                Rig::approve_body(&d).as_bytes(),
            )
            .await;
        assert_eq!(again.status, 409);
    }

    #[tokio::test]
    async fn both_routes_need_token_host_and_the_exact_origin() {
        let r = rig().await;
        let d = r.dialog().await;
        let body = Rig::approve_body(&d);
        for path in ["/api/gate/dialog", "/api/gate/approve"] {
            let cases: Vec<Case> = vec![
                ("no token", vec![JSON, SAME, ("origin", &r.origin)], &r.host),
                (
                    "bad token",
                    vec![
                        JSON,
                        SAME,
                        ("origin", &r.origin),
                        ("x-monitor-token", "nope"),
                    ],
                    &r.host,
                ),
                (
                    "no origin",
                    vec![JSON, SAME, ("x-monitor-token", TOKEN)],
                    &r.host,
                ),
                (
                    "foreign origin",
                    vec![
                        JSON,
                        SAME,
                        ("x-monitor-token", TOKEN),
                        ("origin", "http://evil.example"),
                    ],
                    &r.host,
                ),
                (
                    "foreign host",
                    vec![
                        JSON,
                        SAME,
                        ("x-monitor-token", TOKEN),
                        ("origin", &r.origin),
                    ],
                    "evil.example",
                ),
            ];
            for (what, headers, host) in cases {
                let res = request(r.addr, "POST", path, host, &headers, body.as_bytes()).await;
                assert_eq!(res.status, 403, "{path} {what}");
            }
        }
        assert_eq!((r.plan().as_str(), r.marker()), (PLAN, None));
        // The real nonce was never spent by the refused requests.
        let a = r
            .post("/api/gate/approve", &[JSON, SAME], body.as_bytes())
            .await;
        assert_eq!(a.status, 200);
    }

    #[tokio::test]
    async fn approve_needs_same_origin_fetch_metadata() {
        let r = rig().await;
        let d = r.dialog().await;
        let body = Rig::approve_body(&d);
        for value in [
            None,
            Some("cross-site"),
            Some("same-site"),
            Some("none"),
            Some("Same-Origin"),
            Some(""),
        ] {
            let mut extra = vec![JSON];
            if let Some(v) = value {
                extra.push(("sec-fetch-site", v));
            }
            let res = r.post("/api/gate/approve", &extra, body.as_bytes()).await;
            assert_eq!(res.status, 403, "{value:?}");
        }
        assert_eq!((r.plan().as_str(), r.marker()), (PLAN, None));
        let ok = r
            .post("/api/gate/approve", &[JSON, SAME], body.as_bytes())
            .await;
        assert_eq!(ok.status, 200);
    }

    #[tokio::test]
    async fn bodies_must_be_json_and_small() {
        let r = rig().await;
        let d = r.dialog().await;
        let body = Rig::approve_body(&d);
        let plain = r
            .post(
                "/api/gate/approve",
                &[("content-type", "text/plain"), SAME],
                body.as_bytes(),
            )
            .await;
        assert_eq!(plain.status, 415);
        let none = r.post("/api/gate/approve", &[SAME], body.as_bytes()).await;
        assert_eq!(none.status, 415);
        let big = vec![b' '; MAX_BODY_BYTES + 1];
        assert_eq!(
            r.post("/api/gate/approve", &[JSON, SAME], &big)
                .await
                .status,
            413
        );
        assert_eq!(r.post("/api/gate/dialog", &[JSON], &big).await.status, 413);
        assert_eq!(
            r.post("/api/gate/dialog", &[JSON], b"not json")
                .await
                .status,
            400
        );
        for bad in [
            &b""[..],
            b"[]",
            b"{}",
            br#"{"nonce":1,"hash":2}"#,
            b"\xff\xfe",
        ] {
            let res = r.post("/api/gate/approve", &[JSON, SAME], bad).await;
            assert_eq!(res.status, 400, "{bad:?}");
        }
        assert_eq!((r.plan().as_str(), r.marker()), (PLAN, None));
        assert_eq!(
            r.post("/api/gate/approve", &[JSON, SAME], body.as_bytes())
                .await
                .status,
            200
        );
    }

    #[tokio::test]
    async fn the_gate_routes_answer_post_only() {
        let r = rig().await;
        for path in ["/api/gate/dialog", "/api/gate/approve"] {
            let h = [("x-monitor-token", TOKEN), ("origin", r.origin.as_str())];
            for method in ["GET", "PUT", "DELETE"] {
                let res = request(r.addr, method, path, &r.host, &h, b"").await;
                assert_eq!(res.status, 405, "{method} {path}");
            }
        }
    }

    #[tokio::test]
    async fn without_a_plan_directory_the_dialog_is_closed() {
        let l = crate::http::bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        serve(
            l,
            router(Guard::new(addr.port(), TOKEN).expect("token"), None),
        );
        let host = format!("127.0.0.1:{}", addr.port());
        let origin = format!("http://127.0.0.1:{}", addr.port());
        let h = [
            ("x-monitor-token", TOKEN),
            ("origin", origin.as_str()),
            JSON,
            SAME,
        ];
        let d = request(addr, "POST", "/api/gate/dialog", &host, &h, b"{}").await;
        assert_eq!((d.status, d.body.contains("gate_hidden")), (409, true));
        let a = request(
            addr,
            "POST",
            "/api/gate/approve",
            &host,
            &h,
            br#"{"nonce":"x","hash":"y"}"#,
        )
        .await;
        assert_eq!(a.status, 409);
    }
}
