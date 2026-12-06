//! `GET /ws`: the live view socket. Server to client only.
//!
//! The browser token travels in `Sec-WebSocket-Protocol` as `monitor.<token>`
//! so it never appears in a URL. The offer must also name plain `monitor`, the
//! only protocol ever answered. The first message is a snapshot, then deltas;
//! after a broadcast lag a fresh snapshot replaces the missed deltas.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{close_code, CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::app::state::{StateHandle, Subscription};
use crate::http::guard::{Guard, OriginRule, Presented};

pub const MAX_SOCKETS: usize = 8;
/// The one protocol the server answers with.
const PROTOCOL: &str = "monitor";
const TOKEN_PREFIX: &str = "monitor.";
/// A client that stops reading cannot hold a slot longer than this per message.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Inbound frames are never valid data, so no inbound message needs to be large.
const MAX_INBOUND_BYTES: usize = 1024;

pub struct WsState {
    guard: Guard,
    state: StateHandle,
    slots: Arc<Semaphore>,
}

impl WsState {
    pub fn new(guard: Guard, state: StateHandle) -> Self {
        Self {
            guard,
            state,
            slots: Arc::new(Semaphore::new(MAX_SOCKETS)),
        }
    }
}

// By hand, so the token held by the guard can never reach a log.
impl fmt::Debug for WsState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WsState { .. }")
    }
}

pub fn router(guard: Guard, state: StateHandle) -> Router {
    Router::new()
        .route("/ws", get(upgrade))
        .with_state(Arc::new(WsState::new(guard, state)))
}

/// The offered `monitor.<token>` entry, if any, and whether the plain
/// `monitor` entry was offered too.
fn offered(headers: &HeaderMap) -> (Option<&str>, bool) {
    let mut entry = None;
    let mut plain = false;
    for v in headers.get_all(header::SEC_WEBSOCKET_PROTOCOL) {
        let Ok(v) = v.to_str() else { continue };
        for p in v.split(',').map(str::trim) {
            plain |= p == PROTOCOL;
            if entry.is_none() && p.starts_with(TOKEN_PREFIX) {
                entry = Some(p);
            }
        }
    }
    (entry, plain)
}

async fn upgrade(
    State(st): State<Arc<WsState>>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let (entry, plain) = offered(&headers);
    let presented = Presented {
        host: headers.get(header::HOST).map(|v| v.as_bytes()),
        origin: headers.get(header::ORIGIN).map(|v| v.as_bytes()),
        token: entry
            .and_then(|e| e.strip_prefix(TOKEN_PREFIX))
            .map(str::as_bytes),
    };
    // Browsers always send Origin on a socket upgrade, so a missing one is refused.
    // Without the plain name the only protocol to answer with would be the token.
    if st.guard.check(&presented, OriginRule::Exact).is_err() || !plain {
        return StatusCode::FORBIDDEN.into_response();
    }
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };
    let Ok(permit) = Arc::clone(&st.slots).try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let state = st.state.clone();
    ws.protocols([PROTOCOL])
        .max_message_size(MAX_INBOUND_BYTES)
        .max_frame_size(MAX_INBOUND_BYTES)
        .on_upgrade(move |socket| serve(socket, state, permit))
}

fn snapshot_frame(sub: &Subscription) -> Option<String> {
    let data = serde_json::to_value(&sub.snapshot).ok()?;
    Some(json!({"seq": sub.seq, "kind": "snapshot", "data": data}).to_string())
}

fn delta_frame(seq: u64, event: &monitor_core::Event) -> Option<String> {
    let mut v = serde_json::to_value(event).ok()?;
    v.as_object_mut()?.insert("seq".into(), Value::from(seq));
    Some(v.to_string())
}

async fn send(socket: &mut WebSocket, text: Option<String>) -> bool {
    let Some(text) = text else { return false };
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, socket.send(Message::text(text))).await,
        Ok(Ok(()))
    )
}

/// Holds one socket slot until the socket ends.
async fn serve(mut socket: WebSocket, state: StateHandle, _slot: OwnedSemaphorePermit) {
    let Some(mut sub) = state.subscribe().await else {
        return;
    };
    if !send(&mut socket, snapshot_frame(&sub)).await {
        return;
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                None | Some(Err(_) | Ok(Message::Close(_))) => return,
                // Pings are answered by the socket layer.
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(_)) => {
                    let frame = CloseFrame { code: close_code::POLICY, reason: "".into() };
                    let _ = socket.send(Message::Close(Some(frame))).await;
                    return;
                }
            },
            delta = sub.rx.recv() => match delta {
                Ok(d) => {
                    if !send(&mut socket, delta_frame(d.seq, &d.event)).await {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let Some(fresh) = state.subscribe().await else { return };
                    sub = fresh;
                    if !send(&mut socket, snapshot_frame(&sub)).await {
                        return;
                    }
                }
                Err(RecvError::Closed) => return,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::{spawn_state_with, StateHandle};
    use futures_util::{SinkExt, StreamExt};
    use monitor_core::{Edit, Event};
    use proptest::prelude::*;
    use serde_json::Value;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::{Error, Message};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    struct Server {
        port: u16,
        state: StateHandle,
    }

    async fn start(backlog: usize) -> Server {
        let listener = crate::http::bind_loopback(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = spawn_state_with(30_000, backlog);
        let app = router(Guard::new(port, TOKEN).expect("token"), state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Server { port, state }
    }

    type Client = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    /// Headers a browser would send; `tweak` changes them to build a bad request.
    async fn connect_with(
        port: u16,
        tweak: impl FnOnce(&mut tokio_tungstenite::tungstenite::http::HeaderMap),
    ) -> Result<Client, Error> {
        handshake(port, tweak).await.map(|(ws, _)| ws)
    }

    async fn handshake(
        port: u16,
        tweak: impl FnOnce(&mut tokio_tungstenite::tungstenite::http::HeaderMap),
    ) -> Result<(Client, String), Error> {
        let mut req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        let h = req.headers_mut();
        h.insert(
            "Origin",
            format!("http://127.0.0.1:{port}").parse().unwrap(),
        );
        h.insert(
            "Sec-WebSocket-Protocol",
            format!("monitor, monitor.{TOKEN}").parse().unwrap(),
        );
        tweak(h);
        let (ws, resp) = tokio_tungstenite::connect_async(req).await?;
        let chosen = resp
            .headers()
            .get("Sec-WebSocket-Protocol")
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        Ok((ws, chosen))
    }

    async fn connect(port: u16) -> Client {
        connect_with(port, |_| {}).await.unwrap()
    }

    fn status(r: Result<Client, Error>) -> u16 {
        match r {
            Err(Error::Http(resp)) => resp.status().as_u16(),
            Err(e) => panic!("{e:?}"),
            Ok(_) => 101,
        }
    }

    async fn next_json(ws: &mut Client) -> Value {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out")
            .expect("closed")
            .expect("error");
        match m {
            Message::Text(t) => serde_json::from_str(t.as_str()).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    fn edit(id: &str) -> Event {
        Event::Edit(Edit {
            source: Default::default(),
            id: id.into(),
            path: "/p/a.rs".into(),
            agent: None,
            old: Default::default(),
            new: "x".into(),
            ts_ms: 1,
        })
    }

    #[tokio::test]
    async fn the_first_message_is_a_snapshot_one_seq_below_the_next_delta() {
        let s = start(1024).await;
        s.state.observed(vec![edit("e1")]).await;
        let mut ws = connect(s.port).await;
        let snap = next_json(&mut ws).await;
        assert_eq!(snap["kind"], "snapshot");
        assert_eq!(snap["seq"], 1);
        assert_eq!(snap["data"]["recent_edits"][0]["id"], "e1");
        s.state.observed(vec![edit("e2")]).await;
        let delta = next_json(&mut ws).await;
        assert_eq!(delta["kind"], "edit");
        assert_eq!(delta["seq"], 2);
        assert_eq!(delta["data"]["id"], "e2");
    }

    #[tokio::test]
    async fn the_browser_protocol_offer_with_a_plain_name_is_echoed_without_the_token() {
        let s = start(1024).await;
        let (_ws, chosen) = handshake(s.port, |h| {
            h.insert(
                "Sec-WebSocket-Protocol",
                format!("monitor, monitor.{TOKEN}").parse().unwrap(),
            );
        })
        .await
        .unwrap();
        assert_eq!(chosen, "monitor");
    }

    #[tokio::test]
    async fn a_missing_monitor_prefix_or_wrong_token_is_refused() {
        let s = start(1024).await;
        for offer in [
            "bogus".to_string(),
            TOKEN.to_string(),
            "monitor".to_string(),
            "monitor.".to_string(),
            format!("monitor.{}x", TOKEN),
            "monitor.wrong".to_string(),
        ] {
            let r = connect_with(s.port, |h| {
                h.insert("Sec-WebSocket-Protocol", offer.parse().unwrap());
            })
            .await;
            assert_eq!(status(r), 403, "{offer}");
        }
        let none = connect_with(s.port, |h| {
            h.remove("Sec-WebSocket-Protocol");
        })
        .await;
        assert_eq!(status(none), 403);
    }

    #[tokio::test]
    async fn an_offer_without_the_plain_name_is_refused() {
        let s = start(1024).await;
        let r = connect_with(s.port, |h| {
            h.insert(
                "Sec-WebSocket-Protocol",
                format!("monitor.{TOKEN}").parse().unwrap(),
            );
        })
        .await;
        assert_eq!(status(r), 403);
    }

    /// One raw upgrade with the given protocol header lines; returns the response head.
    async fn upgrade_head(port: u16, offers: &[String]) -> String {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut req = format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
             Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
        );
        for offer in offers {
            req.push_str(&format!("Sec-WebSocket-Protocol: {offer}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut chunk = [0u8; 512];
            let n = s.read(&mut chunk).await.unwrap();
            assert!(n > 0, "closed before the head ended");
            head.extend_from_slice(&chunk[..n]);
        }
        let end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        String::from_utf8_lossy(&head[..end]).into_owned()
    }

    fn protocol_item() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("monitor".to_string()),
            Just(format!("monitor.{TOKEN}")),
            Just(format!("monitor.{TOKEN}x")),
            Just(TOKEN.to_string()),
            Just("monitor.wrong".to_string()),
            "[a-zA-Z0-9._-]{0,20}",
        ]
    }

    proptest! {
        #[test]
        fn no_offer_gets_a_token_bearing_protocol_echoed(
            lines in prop::collection::vec(prop::collection::vec(protocol_item(), 0..4), 0..3),
        ) {
            let offers: Vec<String> = lines.iter().map(|l| l.join(", ")).collect();
            let rt = tokio::runtime::Runtime::new().unwrap();
            let head = rt.block_on(async {
                let s = start(8).await;
                upgrade_head(s.port, &offers).await
            });
            prop_assert!(!head.contains(TOKEN), "{head}");

            let items: Vec<&str> = lines.iter().flatten().map(String::as_str).collect();
            let valid = format!("monitor.{TOKEN}");
            let first_token = items.iter().find(|p| p.starts_with("monitor."));
            let accepted = items.contains(&"monitor") && first_token == Some(&valid.as_str());
            let status = if accepted { "HTTP/1.1 101" } else { "HTTP/1.1 403" };
            prop_assert!(head.starts_with(status), "{head}");
        }
    }

    #[tokio::test]
    async fn a_foreign_missing_or_wrong_host_or_origin_is_refused() {
        let s = start(1024).await;
        let foreign = connect_with(s.port, |h| {
            h.insert("Origin", "http://evil.example".parse().unwrap());
        })
        .await;
        assert_eq!(status(foreign), 403);
        // Browsers always send Origin on a socket upgrade, so a missing one is refused.
        let missing = connect_with(s.port, |h| {
            h.remove("Origin");
        })
        .await;
        assert_eq!(status(missing), 403);
        let host = connect_with(s.port, |h| {
            h.insert("Host", "evil.example:80".parse().unwrap());
        })
        .await;
        assert_eq!(status(host), 403);
    }

    #[tokio::test]
    async fn refusals_and_debug_output_never_contain_the_token() {
        let s = start(1024).await;
        let r = connect_with(s.port, |h| {
            h.insert("Origin", "http://evil.example".parse().unwrap());
        })
        .await;
        let shown = format!("{r:?}");
        assert!(!shown.contains(TOKEN), "{shown}");
        let st = WsState::new(Guard::new(1, TOKEN).expect("token"), s.state.clone());
        assert!(!format!("{st:?}").contains(TOKEN));
    }

    #[tokio::test]
    async fn a_ninth_socket_is_refused_until_one_closes() {
        let s = start(1024).await;
        let mut open = Vec::new();
        for _ in 0..MAX_SOCKETS {
            open.push(connect(s.port).await);
        }
        assert_eq!(status(connect_with(s.port, |_| {}).await), 503);
        let mut gone = open.pop().unwrap();
        gone.close(None).await.unwrap();
        for _ in 0..100 {
            if status(connect_with(s.port, |_| {}).await) == 101 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the slot was never freed");
    }

    #[tokio::test]
    async fn a_client_data_frame_closes_the_socket() {
        let s = start(1024).await;
        for frame in [Message::text("hi"), Message::binary(vec![1u8])] {
            let mut ws = connect(s.port).await;
            next_json(&mut ws).await;
            ws.send(frame).await.unwrap();
            let end = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    match ws.next().await {
                        Some(Ok(Message::Close(c))) => break c.map(|c| u16::from(c.code)),
                        Some(Ok(_)) => continue,
                        _ => break None,
                    }
                }
            })
            .await
            .expect("socket stayed open");
            assert!(end.is_none() || end == Some(1008), "{end:?}");
        }
    }

    #[tokio::test]
    async fn ping_is_answered_and_keeps_the_socket_open() {
        let s = start(1024).await;
        let mut ws = connect(s.port).await;
        next_json(&mut ws).await;
        ws.send(Message::Ping(vec![7u8].into())).await.unwrap();
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(m, Message::Pong(_)), "{m:?}");
        s.state.observed(vec![edit("e1")]).await;
        assert_eq!(next_json(&mut ws).await["kind"], "edit");
    }

    #[tokio::test]
    async fn a_lagging_socket_gets_a_fresh_snapshot_instead_of_deltas() {
        let s = start(2).await;
        let mut ws = connect(s.port).await;
        assert_eq!(next_json(&mut ws).await["seq"], 0);
        s.state
            .observed((0..10).map(|i| edit(&format!("e{i}"))).collect())
            .await;
        let fresh = next_json(&mut ws).await;
        assert_eq!(fresh["kind"], "snapshot");
        assert_eq!(fresh["seq"], 10);
        assert_eq!(fresh["data"]["recent_edits"].as_array().unwrap().len(), 10);
    }

    #[tokio::test]
    async fn every_delta_message_carries_a_seq_and_adjacent_kind_and_data() {
        let s = start(1024).await;
        let mut ws = connect(s.port).await;
        next_json(&mut ws).await;
        s.state.tick(5).await;
        let m = next_json(&mut ws).await;
        assert_eq!(m["kind"], "tick");
        assert_eq!(m["data"]["now_ms"], 5);
        assert_eq!(m["seq"], 1);
    }
}
