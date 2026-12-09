//! The page and its assets, embedded in the binary. A request is matched
//! against a fixed table, never against the file system, so no path can reach
//! another file.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::app::launch::Launch;
use crate::http::guard::Guard;
use crate::http::launch_guard;

const INDEX: &str = include_str!("../../../../web/index.html");
const TOKEN_SLOT: &str = "__MONITOR_TOKEN__";

/// Embedded assets: path, content type, bytes.
const ASSETS: &[(&str, &str, &[u8])] = &[
    (
        "/tokens.css",
        "text/css; charset=utf-8",
        include_bytes!("../../../../web/tokens.css"),
    ),
    (
        "/style.css",
        "text/css; charset=utf-8",
        include_bytes!("../../../../web/style.css"),
    ),
    (
        "/favicon.svg",
        "image/svg+xml",
        include_bytes!("../../../../web/favicon.svg"),
    ),
    (
        "/boot.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../../../../web/boot.js"),
    ),
    // Built by scripts/build.sh and checked in, so tests need no wasm toolchain.
    (
        "/pkg/monitor_client.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../../../../web/dist/monitor_client.js"),
    ),
    (
        "/pkg/monitor_client_bg.wasm",
        "application/wasm",
        include_bytes!("../../../../web/dist/monitor_client_bg.wasm"),
    ),
];

/// Where operator hints go. Never receives a token or a launch code.
pub type Diag = Arc<Mutex<dyn Write + Send>>;

struct Site {
    launch: Arc<Launch>,
    guard: Guard,
    diag: Diag,
    hinted: AtomicBool,
}

pub fn router(launch: Arc<Launch>, port: u16, diag: Diag) -> Router {
    let guard = launch_guard(port, &launch);
    Router::new()
        .route("/", get(index))
        .fallback(get(asset))
        .with_state(Arc::new(Site {
            launch,
            guard,
            diag,
            hinted: AtomicBool::new(false),
        }))
}

fn launch_param(query: &str) -> Option<&str> {
    query.split('&').find_map(|kv| kv.strip_prefix("launch="))
}

fn page(token: &str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            // The token page must never be cached or replayed from history.
            (header::CACHE_CONTROL, "no-store"),
        ],
        INDEX.replace(TOKEN_SLOT, token),
    )
        .into_response()
}

async fn index(
    State(site): State<Arc<Site>>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if !site
        .guard
        .host_ok(headers.get(header::HOST).map(|v| v.as_bytes()))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(code) = query.as_deref().and_then(launch_param) else {
        return page("");
    };
    match site.launch.redeem(code.as_bytes()) {
        Some(token) => page(token),
        None => {
            // The real code a second time usually means another process used it
            // first. Any page can send other guesses, so those say nothing.
            if site.launch.is_spent(code.as_bytes()) && !site.hinted.swap(true, Ordering::Relaxed) {
                if let Ok(mut d) = site.diag.lock() {
                    let _ = writeln!(
                        d,
                        "launch code already used; restart armature-monitor for a new URL"
                    );
                }
            }
            StatusCode::FORBIDDEN.into_response()
        }
    }
}

async fn asset(State(site): State<Arc<Site>>, headers: HeaderMap, uri: Uri) -> Response {
    if !site
        .guard
        .host_ok(headers.get(header::HOST).map(|v| v.as_bytes()))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match ASSETS.iter().find(|(p, _, _)| *p == uri.path()) {
        Some((_, ct, bytes)) => ([(header::CONTENT_TYPE, *ct)], *bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::entropy::OsEntropy;
    use crate::http::testing::{get_raw, serve};

    #[test]
    fn the_page_links_an_embedded_same_origin_icon() {
        // A `data:` icon would be blocked by the CSP, which logs a console error.
        assert!(INDEX.contains(r#"<link rel="icon" type="image/svg+xml" href="/favicon.svg">"#));
        assert!(ASSETS
            .iter()
            .any(|(p, ct, _)| *p == "/favicon.svg" && *ct == "image/svg+xml"));
    }

    struct Rig {
        addr: std::net::SocketAddr,
        launch: Arc<Launch>,
        log: Arc<Mutex<Vec<u8>>>,
    }

    async fn rig() -> Rig {
        let launch = Arc::new(Launch::new(&mut OsEntropy).unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let diag: Diag = log.clone();
        let l = crate::http::bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        serve(l, router(launch.clone(), addr.port(), diag));
        Rig { addr, launch, log }
    }

    fn code(r: &Rig) -> String {
        let url = r.launch.launch_url(r.addr.port()).unwrap();
        url.split("?launch=").nth(1).unwrap().to_string()
    }

    fn host(r: &Rig) -> String {
        format!("127.0.0.1:{}", r.addr.port())
    }

    #[tokio::test]
    async fn the_plain_page_carries_no_token() {
        let r = rig().await;
        let res = get_raw(r.addr, &host(&r), "/").await;
        assert_eq!(res.status, 200);
        assert!(!res.body.contains(r.launch.token()));
        assert!(!res.body.contains(TOKEN_SLOT));
    }

    #[tokio::test]
    async fn the_launch_url_serves_the_token_once() {
        let r = rig().await;
        let path = format!("/?launch={}", code(&r));
        let first = get_raw(r.addr, &host(&r), &path).await;
        assert_eq!(first.status, 200);
        assert!(first.body.contains(r.launch.token()));
        assert!(first
            .head
            .to_lowercase()
            .contains("cache-control: no-store"));
        let second = get_raw(r.addr, &host(&r), &path).await;
        assert_eq!(second.status, 403);
        assert!(!second.body.contains(r.launch.token()));
    }

    #[tokio::test]
    async fn a_wrong_code_is_refused_without_a_hint_and_without_burning() {
        let r = rig().await;
        let res = get_raw(r.addr, &host(&r), "/?launch=nope").await;
        assert_eq!(res.status, 403);
        assert!(r.log.lock().unwrap().is_empty());
        assert!(r.launch.launch_url(1).is_some());
    }

    #[tokio::test]
    async fn a_burned_code_prints_one_restart_hint_and_no_secret() {
        let r = rig().await;
        let c = code(&r);
        let token = r.launch.token().to_string();
        let path = format!("/?launch={c}");
        get_raw(r.addr, &host(&r), &path).await;
        for _ in 0..3 {
            assert_eq!(get_raw(r.addr, &host(&r), &path).await.status, 403);
        }
        let logged = String::from_utf8(r.log.lock().unwrap().clone()).unwrap();
        assert_eq!(
            logged.matches("restart armature-monitor").count(),
            1,
            "{logged}"
        );
        assert!(!logged.contains(&token) && !logged.contains(&c));
    }

    #[tokio::test]
    async fn only_a_reuse_of_the_real_code_prints_the_hint() {
        let r = rig().await;
        let path = format!("/?launch={}", code(&r));
        get_raw(r.addr, &host(&r), &path).await;
        // Any page can make the browser send a guess; it must not mislead the owner.
        let guess = get_raw(r.addr, &host(&r), "/?launch=nope").await;
        assert_eq!(guess.status, 403);
        assert!(r.log.lock().unwrap().is_empty());
        get_raw(r.addr, &host(&r), &path).await;
        assert!(!r.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_foreign_host_is_refused_everywhere() {
        let r = rig().await;
        for path in ["/", "/style.css", "/tokens.css", "/nope"] {
            assert_eq!(
                get_raw(r.addr, "evil.example:80", path).await.status,
                403,
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn assets_come_from_the_table_only() {
        let r = rig().await;
        let css = get_raw(r.addr, &host(&r), "/style.css").await;
        assert_eq!((css.status, css.head.contains("text/css")), (200, true));
        for path in [
            "/nope",
            "/../Cargo.toml",
            "/%2e%2e/Cargo.toml",
            "/style.css/x",
        ] {
            assert_eq!(get_raw(r.addr, &host(&r), path).await.status, 404, "{path}");
        }
    }

    #[tokio::test]
    async fn the_built_client_is_served_with_its_content_types() {
        let r = rig().await;
        for (path, ct) in [
            ("/boot.js", "text/javascript"),
            ("/pkg/monitor_client.js", "text/javascript"),
            ("/pkg/monitor_client_bg.wasm", "application/wasm"),
        ] {
            let res = get_raw(r.addr, &host(&r), path).await;
            assert_eq!(res.status, 200, "{path}");
            assert!(res.head.to_lowercase().contains(ct), "{path}: {}", res.head);
        }
        // The loader is the only script on the page and it is not inline.
        let page = get_raw(r.addr, &host(&r), "/").await.body;
        assert!(page.contains(r#"<script type="module" src="/boot.js"></script>"#));
        assert_eq!(page.matches("<script").count(), 1);
    }

    #[test]
    fn launch_param_is_found_among_other_pairs() {
        assert_eq!(launch_param("a=1&launch=xyz&b=2"), Some("xyz"));
        assert_eq!(launch_param("a=1"), None);
        assert_eq!(launch_param(""), None);
    }
}
