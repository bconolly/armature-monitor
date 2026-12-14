//! `/api/docs`: list, read and compare-and-write the allow-listed plan
//! documents. This layer checks the guard, the content type and the body cap,
//! and maps the service's reply; the rules live in `app::docs`. The guard wraps
//! each route, so it answers before any path or body is parsed.

use std::fmt;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::app::docs::{self, Reply};
use crate::http::guard::{Guard, OriginRule, Presented};
use crate::ports::PlanStore;

/// Browsers omit Origin on same-origin GET fetches, so a missing one is
/// accepted on reads. A present Origin must still match exactly, and the token
/// header (which a foreign page cannot send without a failed preflight) and the
/// exact Host are still required. Writes stay exact. An Origin-less read whose
/// fetch metadata names another site is refused too.
///
/// Known limit, kept on purpose: an Origin-less read with no `Sec-Fetch-Site` header at all is
/// accepted when Host and token pass. Requiring the header would only turn away honest
/// non-browser callers (scripts, older browsers), because any such caller can send it forged,
/// and a foreign page cannot reach this route without the token. The token is the control.
pub const GET_ORIGIN_RULE: OriginRule = OriginRule::AbsentOrExact;

pub struct DocsState {
    guard: Guard,
    store: Option<Arc<dyn PlanStore>>,
}

// By hand, so the token held by the guard can never reach a log.
impl fmt::Debug for DocsState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DocsState { .. }")
    }
}

pub fn router(guard: Guard, store: Option<Arc<dyn PlanStore>>) -> Router {
    let state = Arc::new(DocsState { guard, store });
    // A method router's layer also covers its 405 answer.
    let check = from_fn_with_state(state.clone(), guarded);
    Router::new()
        .route("/api/docs", get(list).layer(check.clone()))
        .route("/api/docs/{name}", get(read).put(write).layer(check))
        .with_state(state)
}

pub(crate) const TOKEN_HEADER: &str = "x-monitor-token";

/// Host, Origin under `rule`, and token.
pub(crate) fn passes(guard: &Guard, headers: &HeaderMap, rule: OriginRule) -> bool {
    passes_with_token(guard, headers, rule, TOKEN_HEADER)
}

/// As `passes`, for a route whose token travels in another header.
pub(crate) fn passes_with_token(
    guard: &Guard,
    headers: &HeaderMap,
    rule: OriginRule,
    token_header: &str,
) -> bool {
    let presented = Presented {
        host: headers.get(header::HOST).map(|v| v.as_bytes()),
        origin: headers.get(header::ORIGIN).map(|v| v.as_bytes()),
        token: headers.get(token_header).map(|v| v.as_bytes()),
    };
    guard.check(&presented, rule).is_ok()
}

const FETCH_SITE: &str = "sec-fetch-site";

/// Browsers set `Sec-Fetch-Site` themselves and a page cannot change it. A non-browser client
/// can forge it, so this narrows the callers and is not a control on its own.
pub(crate) fn same_origin_fetch(headers: &HeaderMap) -> bool {
    headers
        .get(FETCH_SITE)
        .is_some_and(|v| v.as_bytes() == b"same-origin")
}

async fn guarded(State(st): State<Arc<DocsState>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let read = matches!(*req.method(), Method::GET | Method::HEAD);
    let rule = if read {
        GET_ORIGIN_RULE
    } else {
        OriginRule::Exact
    };
    // Without an Origin, fetch metadata is the only other word on where a read came from.
    let elsewhere = !headers.contains_key(header::ORIGIN)
        && headers.contains_key(FETCH_SITE)
        && !same_origin_fetch(headers);
    if !passes(&st.guard, headers, rule) || elsewhere {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// The store calls block on disk IO, so they run off the async threads.
async fn run(
    st: &DocsState,
    job: impl FnOnce(Option<&dyn PlanStore>) -> Reply + Send + 'static,
) -> Response {
    let store = st.store.clone();
    match tokio::task::spawn_blocking(move || job(store.as_deref())).await {
        Ok(reply) => send(reply),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(crate) fn send(reply: Reply) -> Response {
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        reply.body.to_string(),
    )
        .into_response()
}

async fn list(State(st): State<Arc<DocsState>>) -> Response {
    run(&st, |store| docs::list(store)).await
}

async fn read(State(st): State<Arc<DocsState>>, Path(name): Path<String>) -> Response {
    run(&st, move |store| docs::get(store, &name)).await
}

/// `application/json`, with or without parameters, in any letter case.
pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}

/// The JSON body, read to `cap` bytes; a refusal otherwise.
pub(crate) async fn json_body(
    headers: &HeaderMap,
    body: Body,
    cap: usize,
) -> Result<Bytes, Response> {
    if !is_json(headers) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    }
    // One byte over the cap is read so "too big" can be told apart from a read error.
    match axum::body::to_bytes(body, cap + 1).await {
        Ok(b) if b.len() <= cap => Ok(b),
        _ => Err(StatusCode::PAYLOAD_TOO_LARGE.into_response()),
    }
}

async fn write(
    State(st): State<Arc<DocsState>>,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    let (parts, body) = req.into_parts();
    if !is_json(&parts.headers) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    // One byte over the cap is read so the service can tell "too big" apart.
    let Ok(bytes) = axum::body::to_bytes(body, docs::MAX_BODY_BYTES + 1).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    run(&st, move |store| docs::put(store, &name, &bytes)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::plan_store::FsPlanStore;
    use crate::http::testing::{request, serve};
    use crate::ports::{AuditLine, AuditLog};
    use monitor_core::gate::BlobHash;
    use proptest::prelude::*;
    use std::net::SocketAddr;
    use std::sync::Mutex;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[derive(Default)]
    struct Capture(Mutex<Vec<String>>);
    impl AuditLog for Capture {
        fn record(&self, line: AuditLine) {
            self.0.lock().unwrap().push(line.0);
        }
    }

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
        std::fs::write(dir.path().join("docs/plan/plan.md"), "old\n").unwrap();
        std::fs::write(dir.path().join("docs/plan/progress.md"), "secret").unwrap();
        let audit = Arc::new(Capture::default());
        let store = FsPlanStore::new(dir.path(), audit.clone()).unwrap();
        let l = crate::http::bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        let guard = Guard::new(addr.port(), TOKEN).expect("token");
        serve(l, router(guard, Some(Arc::new(store))));
        Rig {
            dir,
            addr,
            host: format!("127.0.0.1:{}", addr.port()),
            origin: format!("http://127.0.0.1:{}", addr.port()),
            audit,
        }
    }

    impl Rig {
        fn headers<'a>(&'a self, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
            let mut h = vec![("x-monitor-token", TOKEN), ("origin", &self.origin)];
            h.extend_from_slice(extra);
            h
        }
        async fn get(&self, path: &str) -> crate::http::testing::Res {
            request(self.addr, "GET", path, &self.host, &self.headers(&[]), b"").await
        }
        async fn put(&self, path: &str, body: &str) -> crate::http::testing::Res {
            let h = self.headers(&[("content-type", "application/json")]);
            request(self.addr, "PUT", path, &self.host, &h, body.as_bytes()).await
        }
        fn plan_on_disk(&self) -> Vec<u8> {
            std::fs::read(self.dir.path().join("docs/plan/plan.md")).unwrap()
        }
    }

    fn put_body(content: &str, base: &BlobHash) -> String {
        serde_json::json!({"content": content, "base_hash": base.as_str()}).to_string()
    }

    #[tokio::test]
    async fn list_and_read_return_the_documents() {
        let r = rig().await;
        let l = r.get("/api/docs").await;
        assert_eq!(l.status, 200, "{}", l.head);
        let hash = BlobHash::of_blob(b"old\n");
        assert!(l.body.contains(r#""name":"plan.md""#) && l.body.contains(hash.as_str()));
        assert!(!l.body.contains("progress.md"));
        let d = r.get("/api/docs/plan.md").await;
        assert_eq!(d.status, 200);
        let v: serde_json::Value = serde_json::from_str(&d.body).unwrap();
        assert_eq!(v["content"], "old\n");
        assert_eq!(v["hash"], hash.as_str());
    }

    #[tokio::test]
    async fn names_outside_the_allow_list_are_refused() {
        let r = rig().await;
        for path in [
            "/api/docs/progress.md",
            "/api/docs/APPROVED",
            "/api/docs/..%2Fplan.md",
            "/api/docs/%2e%2e%2fCLAUDE.md",
            "/api/docs/PLAN.md",
        ] {
            assert_eq!(r.get(path).await.status, 403, "{path}");
            assert_eq!(r.put(path, "{}").await.status, 403, "put {path}");
        }
        assert_eq!(r.get("/api/docs/ux.md").await.status, 404);
    }

    #[tokio::test]
    async fn put_writes_and_a_stale_base_conflicts() {
        let r = rig().await;
        let ok = r
            .put(
                "/api/docs/plan.md",
                &put_body("new\n", &BlobHash::of_blob(b"old\n")),
            )
            .await;
        assert_eq!(ok.status, 200, "{}", ok.body);
        assert_eq!(r.plan_on_disk(), b"new\n");
        let stale = r
            .put(
                "/api/docs/plan.md",
                &put_body("x", &BlobHash::of_blob(b"old\n")),
            )
            .await;
        assert_eq!(stale.status, 409);
        assert!(stale.body.contains(BlobHash::of_blob(b"new\n").as_str()));
        assert_eq!(r.plan_on_disk(), b"new\n");
        let log = r.audit.0.lock().unwrap().join("\n");
        assert!(
            log.contains("plan-write plan.md") && !log.contains("new"),
            "{log}"
        );
    }

    #[tokio::test]
    async fn every_route_needs_token_host_and_origin() {
        let r = rig().await;
        let ok = r.headers(&[("content-type", "application/json")]);
        let body = put_body("n", &BlobHash::of_blob(b"old\n"));
        let no_token: Vec<_> = ok
            .iter()
            .filter(|(k, _)| *k != "x-monitor-token")
            .cloned()
            .collect();
        let wrong_token: Vec<_> = ok
            .iter()
            .map(|&(k, v)| {
                if k == "x-monitor-token" {
                    (k, "wrong")
                } else {
                    (k, v)
                }
            })
            .collect();
        let foreign: Vec<_> = ok
            .iter()
            .map(|&(k, v)| {
                if k == "origin" {
                    (k, "http://evil.example")
                } else {
                    (k, v)
                }
            })
            .collect();
        let no_origin: Vec<_> = ok.iter().filter(|(k, _)| *k != "origin").cloned().collect();
        for (method, path) in [
            ("GET", "/api/docs"),
            ("GET", "/api/docs/plan.md"),
            ("PUT", "/api/docs/plan.md"),
        ] {
            for (label, h) in [
                ("no token", &no_token),
                ("wrong token", &wrong_token),
                ("foreign origin", &foreign),
                ("no origin", &no_origin),
            ] {
                // Reads accept a missing Origin; their own test covers that.
                if method == "GET" && label == "no origin" {
                    continue;
                }
                let res = request(r.addr, method, path, &r.host, h, body.as_bytes()).await;
                assert_eq!(res.status, 403, "{method} {path} {label}");
            }
            let res = request(
                r.addr,
                method,
                path,
                "evil.example:80",
                &ok,
                body.as_bytes(),
            )
            .await;
            assert_eq!(res.status, 403, "{method} {path} host");
        }
        assert_eq!(r.plan_on_disk(), b"old\n");
    }

    #[tokio::test]
    async fn put_needs_a_json_content_type() {
        let r = rig().await;
        let body = put_body("n", &BlobHash::of_blob(b"old\n"));
        for ct in [
            None,
            Some("text/plain"),
            Some("application/x-www-form-urlencoded"),
            Some("application/jsonp"),
        ] {
            let mut h = r.headers(&[]);
            if let Some(ct) = ct {
                h.push(("content-type", ct));
            }
            let res = request(
                r.addr,
                "PUT",
                "/api/docs/plan.md",
                &r.host,
                &h,
                body.as_bytes(),
            )
            .await;
            assert_eq!(res.status, 415, "{ct:?}");
        }
        let h = r.headers(&[("content-type", "Application/JSON; charset=utf-8")]);
        let res = request(
            r.addr,
            "PUT",
            "/api/docs/plan.md",
            &r.host,
            &h,
            body.as_bytes(),
        )
        .await;
        assert_eq!(res.status, 200);
        assert_eq!(r.plan_on_disk(), b"n");
    }

    #[tokio::test]
    async fn oversize_body_is_413_and_nothing_is_written() {
        let r = rig().await;
        let big = "a".repeat(crate::app::docs::MAX_BODY_BYTES + 1);
        let res = r
            .put(
                "/api/docs/plan.md",
                &put_body(&big, &BlobHash::of_blob(b"old\n")),
            )
            .await;
        assert_eq!(res.status, 413);
        assert_eq!(r.plan_on_disk(), b"old\n");
    }

    #[tokio::test]
    async fn responses_carry_no_cors_headers_and_options_is_not_answered() {
        let r = rig().await;
        let res = r.get("/api/docs").await;
        assert!(!res.head.to_lowercase().contains("access-control-"));
        let pre = request(
            r.addr,
            "OPTIONS",
            "/api/docs/plan.md",
            &r.host,
            &r.headers(&[]),
            b"",
        )
        .await;
        assert_eq!(pre.status, 405);
        assert!(!pre.head.to_lowercase().contains("access-control-"));
    }

    #[tokio::test]
    async fn without_a_plan_directory_every_route_is_404() {
        let l = crate::http::bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        serve(
            l,
            router(Guard::new(addr.port(), TOKEN).expect("token"), None),
        );
        let host = format!("127.0.0.1:{}", addr.port());
        let origin = format!("http://{host}");
        let h = [("x-monitor-token", TOKEN), ("origin", origin.as_str())];
        assert_eq!(
            request(addr, "GET", "/api/docs", &host, &h, b"")
                .await
                .status,
            404
        );
        assert_eq!(
            request(addr, "GET", "/api/docs/plan.md", &host, &h, b"")
                .await
                .status,
            404
        );
    }

    #[tokio::test]
    async fn get_accepts_a_missing_origin_but_nothing_else_weaker() {
        let r = rig().await;
        let no_origin = [("x-monitor-token", TOKEN)];
        for path in ["/api/docs", "/api/docs/plan.md"] {
            let res = request(r.addr, "GET", path, &r.host, &no_origin, b"").await;
            assert_eq!(res.status, 200, "{path}");
            let foreign = [
                ("x-monitor-token", TOKEN),
                ("origin", "http://evil.example"),
            ];
            let res = request(r.addr, "GET", path, &r.host, &foreign, b"").await;
            assert_eq!(res.status, 403, "{path} foreign origin");
            let res = request(r.addr, "GET", path, "evil.example:80", &no_origin, b"").await;
            assert_eq!(res.status, 403, "{path} host");
            let res = request(r.addr, "GET", path, &r.host, &[], b"").await;
            assert_eq!(res.status, 403, "{path} no token");
        }
    }

    #[tokio::test]
    async fn put_with_a_missing_origin_is_refused() {
        let r = rig().await;
        let h = [
            ("x-monitor-token", TOKEN),
            ("content-type", "application/json"),
        ];
        let body = put_body("n", &BlobHash::of_blob(b"old\n"));
        let res = request(
            r.addr,
            "PUT",
            "/api/docs/plan.md",
            &r.host,
            &h,
            body.as_bytes(),
        )
        .await;
        assert_eq!(res.status, 403);
        assert_eq!(r.plan_on_disk(), b"old\n");
    }

    #[tokio::test]
    async fn a_bad_encoding_without_the_token_is_403_not_400() {
        let r = rig().await;
        for method in ["GET", "PUT"] {
            let res = request(r.addr, method, "/api/docs/%ff", &r.host, &[], b"{}").await;
            assert_eq!(res.status, 403, "{method}");
        }
        // With the token the path is parsed as before.
        assert_eq!(r.get("/api/docs/%ff").await.status, 400);
    }

    #[tokio::test]
    async fn an_origin_less_get_that_says_it_is_not_same_origin_is_refused() {
        let r = rig().await;
        for path in ["/api/docs", "/api/docs/plan.md"] {
            for (site, status) in [
                ("cross-site", 403),
                ("same-site", 403),
                ("none", 403),
                ("", 403),
                ("same-origin", 200),
            ] {
                let h = [("x-monitor-token", TOKEN), ("sec-fetch-site", site)];
                for method in ["GET", "HEAD"] {
                    let res = request(r.addr, method, path, &r.host, &h, b"").await;
                    assert_eq!(res.status, status, "{method} {path} {site:?}");
                }
            }
        }
    }

    #[tokio::test]
    async fn an_origin_less_get_with_no_fetch_metadata_is_accepted_with_host_and_token() {
        let r = rig().await;
        let h = [("x-monitor-token", TOKEN)];
        for path in ["/api/docs", "/api/docs/plan.md"] {
            for method in ["GET", "HEAD"] {
                let res = request(r.addr, method, path, &r.host, &h, b"").await;
                assert_eq!(res.status, 200, "{method} {path}");
            }
            // Still not without the token, or on another Host.
            let res = request(r.addr, "GET", path, &r.host, &[], b"").await;
            assert_eq!(res.status, 403, "{path} no token");
            let res = request(r.addr, "GET", path, "evil.example:80", &h, b"").await;
            assert_eq!(res.status, 403, "{path} foreign host");
        }
    }

    /// One path segment: plain bytes, valid and broken percent escapes.
    const SEGMENT: &str = "([A-Za-z0-9._~-]|%[0-9a-fA-F]{2}|%[g-z]{0,2}|%){1,12}";

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn without_the_token_every_docs_request_is_403(
            segment in SEGMENT,
            list_route in any::<bool>(),
            query in "(\\?[a-z=&%]{0,8})?",
            method in prop::sample::select(vec!["GET", "HEAD", "PUT", "POST", "DELETE", "OPTIONS"]),
            token in prop::option::of("[0-9a-f]{0,40}"),
            origin in any::<bool>(),
            json in any::<bool>(),
            body in prop::collection::vec(any::<u8>(), 0..64),
        ) {
            let path = if list_route {
                format!("/api/docs{query}")
            } else {
                format!("/api/docs/{segment}{query}")
            };
            let status = tokio::runtime::Runtime::new().unwrap().block_on(async {
                let r = rig().await;
                let mut h = Vec::new();
                if let Some(t) = &token {
                    h.push(("x-monitor-token", t.as_str()));
                }
                if origin {
                    h.push(("origin", r.origin.as_str()));
                }
                if json {
                    h.push(("content-type", "application/json"));
                }
                request(r.addr, method, &path, &r.host, &h, &body).await.status
            });
            prop_assert_eq!(status, 403, "{} {}", method, path);
        }
    }
}
