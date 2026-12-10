pub mod docs;
pub mod gate;
pub mod guard;
pub mod headers;
pub mod hook;
pub mod static_files;
pub mod ws;

use std::io;
use std::net::Ipv4Addr;

use axum::http::{HeaderName, HeaderValue};
use axum::response::Response;
use axum::Router;
use std::sync::Arc;
use tokio::net::TcpListener;

use crate::app::gate::GateService;
use crate::app::launch::Launch;
use crate::app::state::StateHandle;
use crate::http::guard::Guard;
use crate::http::headers::SECURITY_HEADERS;
use crate::http::static_files::Diag;
use crate::ports::{Clock, PlanStore};

/// Listens on 127.0.0.1 only; port 0 picks a free one. Never a wildcard address,
/// so other machines cannot reach the server.
pub async fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

/// What `/hook` needs: its own token, if one was given, and a clock for the time the body lacks.
pub struct HookConfig {
    pub token: Option<String>,
    pub clock: Arc<dyn Clock>,
}

/// Every route: the page, its assets and the socket, with the security
/// headers on every response.
pub fn app(
    launch: Arc<Launch>,
    port: u16,
    state: StateHandle,
    diag: Diag,
    plan: Option<Arc<dyn PlanStore>>,
    gate: Option<Arc<GateService>>,
    hook: HookConfig,
) -> Router {
    let guard = || launch_guard(port, &launch);
    // A token the guard refuses (empty) leaves the route shut.
    let hook_guard = hook.token.and_then(|t| Guard::new(port, &t).ok());
    hook::router(hook_guard, state.clone(), hook.clock)
        .merge(ws::router(guard(), state))
        .merge(docs::router(guard(), plan))
        .merge(gate::router(guard(), gate))
        .merge(static_files::router(launch, port, diag))
        .layer(axum::middleware::map_response(security_headers))
}

fn launch_guard(port: u16, launch: &Launch) -> Guard {
    Guard::new(port, launch.token()).expect("a launch token is never empty")
}

async fn security_headers(mut res: Response) -> Response {
    for (name, value) in SECURITY_HEADERS {
        res.headers_mut().insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    res
}

#[cfg(test)]
pub mod testing {
    //! A raw HTTP/1.1 client for route tests: no client dependency needed.
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    pub struct Res {
        pub status: u16,
        pub head: String,
        pub body: String,
    }

    pub fn serve(listener: TcpListener, app: axum::Router) {
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
    }

    /// One request with chosen headers and body. `Host` and `Content-Length`
    /// are added; `headers` carry the rest.
    pub async fn request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        host: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Res {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        let mut raw = req.into_bytes();
        raw.extend_from_slice(body);
        // The server may answer and close before reading an oversize body.
        let _ = s.write_all(&raw).await;
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out).await;
        let text = String::from_utf8_lossy(&out).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap();
        Res {
            status,
            head: head.to_string(),
            body: body.to_string(),
        }
    }

    pub async fn get_raw(addr: SocketAddr, host: &str, path: &str) -> Res {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap();
        Res {
            status,
            head: head.to_string(),
            body: body.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn server_binds_loopback_only() {
        let l = bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        assert_eq!(addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(!addr.ip().is_unspecified());
    }

    #[tokio::test]
    async fn every_response_carries_the_security_headers() {
        use crate::adapters::entropy::OsEntropy;
        use crate::http::testing::{get_raw, serve};
        let launch = Arc::new(Launch::new(&mut OsEntropy).unwrap());
        let l = bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        let diag: Diag = Arc::new(std::sync::Mutex::new(Vec::new()));
        let state = crate::app::state::spawn_state(30_000);
        let hook = HookConfig {
            token: None,
            clock: Arc::new(crate::adapters::clock::SystemClock),
        };
        serve(l, app(launch, addr.port(), state, diag, None, None, hook));
        let host = format!("127.0.0.1:{}", addr.port());
        for (path, status) in [
            ("/", 200),
            ("/style.css", 200),
            ("/tokens.css", 200),
            ("/nope", 404),
            ("/ws", 403),
        ] {
            let r = get_raw(addr, &host, path).await;
            assert_eq!(r.status, status, "{path}");
            let head = r.head.to_lowercase();
            for (name, value) in SECURITY_HEADERS {
                assert!(
                    head.contains(&format!("{name}: {}", value.to_lowercase())),
                    "{path} {name}"
                );
            }
        }
    }

    #[tokio::test]
    async fn hook_token_rejected_on_api() {
        use crate::adapters::entropy::OsEntropy;
        use crate::http::testing::{request, serve};
        const HOOK: &str = "hookhookhookhookhookhookhookhook";
        let launch = Arc::new(Launch::new(&mut OsEntropy).unwrap());
        let browser = launch.token().to_string();
        let l = bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        let diag: Diag = Arc::new(std::sync::Mutex::new(Vec::new()));
        let state = crate::app::state::spawn_state(30_000);
        let hook = HookConfig {
            token: Some(HOOK.into()),
            clock: Arc::new(crate::adapters::clock::SystemClock),
        };
        serve(l, app(launch, addr.port(), state, diag, None, None, hook));
        let host = format!("127.0.0.1:{}", addr.port());
        let json = ("content-type", "application/json");
        // The hook token opens nothing but /hook.
        for (method, path) in [
            ("GET", "/ws"),
            ("GET", "/api/docs/plan.md"),
            ("POST", "/api/gate/dialog"),
            ("POST", "/api/gate/approve"),
        ] {
            let h = [
                json,
                ("x-monitor-token", HOOK),
                ("x-monitor-hook-token", HOOK),
            ];
            let r = request(addr, method, path, &host, &h, b"{}").await;
            assert_eq!(r.status, 403, "{method} {path}");
        }
        // And the browser token does not open /hook.
        let h = [
            json,
            ("x-monitor-token", browser.as_str()),
            ("x-monitor-hook-token", browser.as_str()),
        ];
        assert_eq!(
            request(addr, "POST", "/hook", &host, &h, b"{}")
                .await
                .status,
            403
        );
        let h = [json, ("x-monitor-hook-token", HOOK)];
        assert_eq!(
            request(addr, "POST", "/hook", &host, &h, b"{}")
                .await
                .status,
            204
        );
    }
}
