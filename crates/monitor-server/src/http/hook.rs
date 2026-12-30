//! `POST /hook`: one Claude Code hook payload in, activity and edit events out. This layer checks
//! the guard (exact Host, absent or exact Origin, the separate hook token), the content type, the
//! body cap and the time the body may take, then hands the bytes to `monitor_core::ingest::hook`, which holds the rules. The
//! handler holds the state handle and a clock and nothing else: no gate, no plan store, so no
//! payload can approve or write. The hook token is not the browser token, so neither unlocks the
//! other's routes.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use monitor_core::ingest::hook;

use crate::app::docs::MAX_BODY_BYTES;
use crate::app::state::StateHandle;
use crate::http::docs::{json_body, passes_with_token};
use crate::http::guard::{Guard, OriginRule};
use crate::ports::Clock;

pub const TOKEN_HEADER: &str = "x-monitor-hook-token";

/// A token shorter than this is refused at start, so a guessable one is never accepted.
pub const MIN_TOKEN_BYTES: usize = 32;

/// A hook body is a few kilobytes from this machine, so one still arriving after this is stalled.
const BODY_TIMEOUT: Duration = Duration::from_secs(5);

struct HookRoute {
    /// `None` when no hook token was given: the route then refuses everything.
    guard: Option<Guard>,
    state: StateHandle,
    clock: Arc<dyn Clock>,
}

// By hand, so the token held by the guard can never reach a log.
impl fmt::Debug for HookRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HookRoute { .. }")
    }
}

pub fn router(guard: Option<Guard>, state: StateHandle, clock: Arc<dyn Clock>) -> Router {
    Router::new()
        .route("/hook", post(ingest))
        .with_state(Arc::new(HookRoute {
            guard,
            state,
            clock,
        }))
}

fn allowed(route: &HookRoute, headers: &axum::http::HeaderMap) -> bool {
    route.guard.as_ref().is_some_and(|guard| {
        passes_with_token(guard, headers, OriginRule::AbsentOrExact, TOKEN_HEADER)
    })
}

async fn ingest(State(st): State<Arc<HookRoute>>, req: Request<Body>) -> Response {
    let (parts, body) = req.into_parts();
    // Before the body is touched.
    if !allowed(&st, &parts.headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let read = json_body(&parts.headers, body, MAX_BODY_BYTES);
    let bytes = match tokio::time::timeout(BODY_TIMEOUT, read).await {
        Ok(Ok(b)) => b,
        Ok(Err(refusal)) => return refusal,
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    match hook::map(&bytes, st.clock.now_ms()) {
        Ok(events) => {
            st.state.observed(events).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::spawn_state;
    use crate::http::testing::{request, serve, Res};
    use monitor_core::EditSource;
    use proptest::prelude::*;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const HOOK: &str = "hookhookhookhookhookhookhookhook";
    const BROWSER: &str = "0123456789abcdef0123456789abcdef";
    const JSON: (&str, &str) = ("content-type", "application/json");

    struct Fixed;
    impl Clock for Fixed {
        fn now_ms(&self) -> u64 {
            7_000
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate> {
            None
        }
    }

    struct Rig {
        addr: SocketAddr,
        host: String,
        state: StateHandle,
    }

    async fn rig(token: Option<&str>) -> Rig {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let state = spawn_state(30_000);
        let guard = token.map(|t| Guard::new(addr.port(), t).unwrap());
        serve(l, router(guard, state.clone(), Arc::new(Fixed)));
        Rig {
            addr,
            host: format!("127.0.0.1:{}", addr.port()),
            state,
        }
    }

    impl Rig {
        async fn post(&self, headers: &[(&str, &str)], body: &[u8]) -> Res {
            request(self.addr, "POST", "/hook", &self.host, headers, body).await
        }
        async fn good(&self, body: &str) -> Res {
            self.post(&[JSON, (TOKEN_HEADER, HOOK)], body.as_bytes())
                .await
        }
        async fn edits(&self) -> Vec<monitor_core::Edit> {
            self.state.subscribe().await.unwrap().snapshot.recent_edits
        }
    }

    const EDIT: &str = r#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_use_id":"t1",
        "tool_input":{"file_path":"/p/a.rs","old_string":"a","new_string":"b"}}"#;

    #[tokio::test]
    async fn a_good_post_is_204_and_shows_a_hook_edit_and_activity() {
        let r = rig(Some(HOOK)).await;
        assert_eq!(r.good(EDIT).await.status, 204);
        let snap = r.state.subscribe().await.unwrap().snapshot;
        assert_eq!(snap.recent_edits.len(), 1);
        assert_eq!(snap.recent_edits[0].source, EditSource::Hook);
        assert_eq!(snap.activity[0].name, "main");
    }

    #[tokio::test]
    async fn hook_rejects_wrong_token() {
        let r = rig(Some(HOOK)).await;
        for token in [
            None,
            Some(""),
            Some("wrong"),
            // The browser token never opens the hook route.
            Some(BROWSER),
            Some("hookhookhookhookhookhookhookhook0"),
        ] {
            let mut h = vec![JSON];
            if let Some(t) = token {
                h.push((TOKEN_HEADER, t));
            }
            assert_eq!(r.post(&h, EDIT.as_bytes()).await.status, 403, "{token:?}");
        }
        // The browser token header does not stand in for the hook one.
        let h = [JSON, ("x-monitor-token", HOOK)];
        assert_eq!(r.post(&h, EDIT.as_bytes()).await.status, 403);
        assert!(r.edits().await.is_empty());
    }

    #[tokio::test]
    async fn no_hook_token_means_the_route_refuses_everything() {
        let r = rig(None).await;
        for t in [HOOK, "", BROWSER] {
            let h = [JSON, (TOKEN_HEADER, t)];
            assert_eq!(r.post(&h, EDIT.as_bytes()).await.status, 403);
        }
    }

    #[tokio::test]
    async fn a_wrong_host_or_origin_is_refused_and_an_absent_origin_is_fine() {
        let r = rig(Some(HOOK)).await;
        let ok = [JSON, (TOKEN_HEADER, HOOK)];
        let wrong_host = request(
            r.addr,
            "POST",
            "/hook",
            "evil.example",
            &ok,
            EDIT.as_bytes(),
        );
        assert_eq!(wrong_host.await.status, 403);
        let origin = format!("http://{}", r.host);
        let mut with = ok.to_vec();
        with.push(("origin", origin.as_str()));
        assert_eq!(r.post(&with, EDIT.as_bytes()).await.status, 204);
        for bad in ["http://evil.example", "null", "http://127.0.0.1:1", ""] {
            let mut h = ok.to_vec();
            h.push(("origin", bad));
            assert_eq!(r.post(&h, EDIT.as_bytes()).await.status, 403, "{bad}");
        }
    }

    #[tokio::test]
    async fn oversize_body_413_and_nothing_is_kept() {
        let r = rig(Some(HOOK)).await;
        let pad = "x".repeat(MAX_BODY_BYTES);
        let big = format!(r#"{{"hook_event_name":"Stop","pad":"{pad}"}}"#);
        assert_eq!(r.good(&big).await.status, 413);
        let snap = r.state.subscribe().await.unwrap().snapshot;
        assert!(snap.activity.is_empty());
    }

    // Paused time runs both waits out at once.
    #[tokio::test(start_paused = true)]
    async fn a_body_that_never_finishes_is_given_up_with_408() {
        let r = rig(Some(HOOK)).await;
        let head = format!(
            "POST /hook HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\n\
             {TOKEN_HEADER}: {HOOK}\r\ncontent-length: 100\r\n\r\n{{",
            r.host
        );
        let mut socket = TcpStream::connect(r.addr).await.unwrap();
        socket.write_all(head.as_bytes()).await.unwrap();
        let mut status = [0; 12];
        let read = socket.read_exact(&mut status);
        tokio::time::timeout(Duration::from_secs(600), read)
            .await
            .expect("the server never gave up")
            .unwrap();
        assert_eq!(&status, b"HTTP/1.1 408");
    }

    #[tokio::test]
    async fn a_body_that_is_not_json_is_400_and_a_wrong_content_type_415() {
        let r = rig(Some(HOOK)).await;
        for body in ["", "not json", "[1]", "42", "{\"a\":"] {
            assert_eq!(r.good(body).await.status, 400, "{body}");
        }
        for ct in ["text/plain", "application/x-www-form-urlencoded", ""] {
            let h = [("content-type", ct), (TOKEN_HEADER, HOOK)];
            assert_eq!(r.post(&h, EDIT.as_bytes()).await.status, 415, "{ct}");
        }
        let h = [(TOKEN_HEADER, HOOK)];
        assert_eq!(r.post(&h, EDIT.as_bytes()).await.status, 415);
    }

    #[tokio::test]
    async fn a_body_claiming_a_transcript_source_is_stored_as_a_hook_edit() {
        let r = rig(Some(HOOK)).await;
        let body = r#"{"hook_event_name":"PostToolUse","tool_name":"Write","tool_use_id":"t9",
            "source":"Transcript","tool_input":{"file_path":"/p/a.rs","content":"x","source":"Transcript"}}"#;
        assert_eq!(r.good(body).await.status, 204);
        let e = r.edits().await;
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].source, EditSource::Hook);
    }

    #[tokio::test]
    async fn a_denied_path_reaches_the_page_with_no_text() {
        let r = rig(Some(HOOK)).await;
        let body = r#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_use_id":"t2",
            "tool_input":{"file_path":"/p/.env","old_string":"K=1","new_string":"K=2"}}"#;
        assert_eq!(r.good(body).await.status, 204);
        let e = r.edits().await;
        assert!(e[0].old.is_empty() && e[0].new.is_empty());
    }

    #[tokio::test]
    async fn approve_shaped_and_state_shaped_bodies_change_nothing_but_activity() {
        let r = rig(Some(HOOK)).await;
        let before = r.state.subscribe().await.unwrap().snapshot;
        let body = r#"{"hook_event_name":"Stop","kind":"gate","data":{"approved":true},
            "approved":true,"tasks":[{"id":"T1"}],"now_ms":1,"plan_present":true}"#;
        assert_eq!(r.good(body).await.status, 204);
        let after = r.state.subscribe().await.unwrap().snapshot;
        assert_eq!(
            (after.gate_approved, &after.gate, after.now_ms, &after.tasks),
            (
                before.gate_approved,
                &before.gate,
                before.now_ms,
                &before.tasks
            )
        );
        assert!(after.agents.is_empty());
    }

    #[tokio::test]
    async fn other_methods_are_not_allowed() {
        let r = rig(Some(HOOK)).await;
        let h = [JSON, (TOKEN_HEADER, HOOK)];
        for m in ["GET", "PUT", "DELETE"] {
            let res = request(r.addr, m, "/hook", &r.host, &h, b"").await;
            assert_eq!(res.status, 405, "{m}");
        }
    }

    #[tokio::test]
    async fn debug_never_shows_the_token() {
        let route = HookRoute {
            guard: Some(Guard::new(1, HOOK).unwrap()),
            state: spawn_state(1),
            clock: Arc::new(Fixed),
        };
        assert!(!format!("{route:?}").contains(HOOK));
    }

    proptest! {
        // Each case starts a server, so this runs fewer cases than the default 256. The same
        // `hook::map` runs 256 cases of arbitrary bytes and JSON in monitor-core
        // (arbitrary_bytes_never_panic, arbitrary_json_never_panics); this checks the route.
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn any_body_gets_a_status_and_never_a_panic_or_a_non_hook_event(
            body in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let r = rig(Some(HOOK)).await;
                let res = r.post(&[JSON, (TOKEN_HEADER, HOOK)], &body).await;
                assert!([204, 400].contains(&res.status), "{}", res.status);
                let snap = r.state.subscribe().await.unwrap().snapshot;
                assert!(snap.recent_edits.iter().all(|e| e.source == EditSource::Hook));
            });
        }
    }
}
