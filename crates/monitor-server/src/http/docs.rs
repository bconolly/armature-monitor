//! `/api/docs`: list, read and compare-and-write the allow-listed plan
//! documents. This layer checks the guard, the content type and the body cap,
//! and maps the service's reply; the rules live in `app::docs`.

use std::fmt;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::app::docs::{self, Reply};
use crate::http::guard::{Guard, OriginRule, Presented};
use crate::ports::PlanStore;

/// Browsers omit Origin on same-origin GET fetches, so a missing one is
/// accepted on reads. A present Origin must still match exactly, and the token
/// header (which a foreign page cannot send without a failed preflight) and the
/// exact Host are still required. Writes stay exact.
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
    Router::new()
        .route("/api/docs", get(list))
        .route("/api/docs/{name}", get(read).put(write))
        .with_state(Arc::new(DocsState { guard, store }))
}

pub(crate) const TOKEN_HEADER: &str = "x-monitor-token";

impl DocsState {
    fn allowed(&self, headers: &HeaderMap, rule: OriginRule) -> bool {
        let presented = Presented {
            host: headers.get(header::HOST).map(|v| v.as_bytes()),
            origin: headers.get(header::ORIGIN).map(|v| v.as_bytes()),
            token: headers.get(TOKEN_HEADER).map(|v| v.as_bytes()),
        };
        self.guard.check(&presented, rule).is_ok()
    }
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

async fn list(State(st): State<Arc<DocsState>>, headers: HeaderMap) -> Response {
    if !st.allowed(&headers, GET_ORIGIN_RULE) {
        return StatusCode::FORBIDDEN.into_response();
    }
    run(&st, |store| docs::list(store)).await
}

async fn read(
    State(st): State<Arc<DocsState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if !st.allowed(&headers, GET_ORIGIN_RULE) {
        return StatusCode::FORBIDDEN.into_response();
    }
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

async fn write(
    State(st): State<Arc<DocsState>>,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    let (parts, body) = req.into_parts();
    if !st.allowed(&parts.headers, OriginRule::Exact) {
        return StatusCode::FORBIDDEN.into_response();
    }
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
        let mut h = r.headers(&[("content-type", "Application/JSON; charset=utf-8")]);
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
        h.clear();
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
}
