//! The socket protocol, without the socket: offered subprotocols and the
//! frame handling that turns server messages into a `Snapshot`.

use monitor_core::connection::{Connection, Effect};
use monitor_core::{Event, Snapshot};
use serde_json::Value;

/// A snapshot is at most 50 edits of 16 KiB plus agents; anything larger is
/// not from this server. The browser has already buffered a frame before this
/// check runs, so the cap bounds parsing work, not memory; that is acceptable
/// because the socket is same-origin and token-authenticated.
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// What the page offers: the plain name the server answers with, and the
/// token entry that carries the token without putting it in a URL.
pub fn protocols(token: &str) -> [String; 2] {
    ["monitor".to_string(), format!("monitor.{token}")]
}

/// Delta kinds this client understands; any other kind is skipped.
const KNOWN_KINDS: [&str; 9] = [
    "agent",
    "tasks",
    "edit",
    "gate",
    "gate_state",
    "activity",
    "tool",
    "tick",
    "lane",
];

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    TooLarge,
    Malformed,
}

/// Follows the server's frames. A delta only counts after the first snapshot
/// and only when its `seq` is newer than the last one applied.
#[derive(Default)]
pub struct Session {
    seq: Option<u64>,
    snapshot: Option<Snapshot>,
    snapshots: u64,
}

impl Session {
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    /// How many snapshots have been taken in, so a caller can tell one just arrived.
    pub fn snapshots(&self) -> u64 {
        self.snapshots
    }

    /// The socket dropped. The last state stays for the page to show as last known, but no delta
    /// counts until the next connection's snapshot, whatever its `seq`.
    pub fn reset_for_reconnect(&mut self) {
        self.seq = None;
    }

    /// Apply one text frame. `Ok(true)` when the view changed.
    pub fn apply_text(&mut self, text: &str) -> Result<bool, FrameError> {
        if text.len() > MAX_FRAME_BYTES {
            return Err(FrameError::TooLarge);
        }
        let mut v: Value = serde_json::from_str(text).map_err(|_| FrameError::Malformed)?;
        let obj = v.as_object_mut().ok_or(FrameError::Malformed)?;
        let seq = obj
            .remove("seq")
            .and_then(|s| s.as_u64())
            .ok_or(FrameError::Malformed)?;
        let is_snapshot = obj.get("kind").and_then(Value::as_str) == Some("snapshot");
        if is_snapshot {
            let data = obj.remove("data").ok_or(FrameError::Malformed)?;
            let snap: Snapshot = serde_json::from_value(data).map_err(|_| FrameError::Malformed)?;
            self.snapshot = Some(snap);
            self.seq = Some(seq);
            self.snapshots += 1;
            return Ok(true);
        }
        if let Some(k) = v.get("kind").and_then(Value::as_str) {
            if !KNOWN_KINDS.contains(&k) {
                return Ok(false);
            }
        }
        let event: Event = serde_json::from_value(v).map_err(|_| FrameError::Malformed)?;
        match (&mut self.snapshot, self.seq) {
            (Some(snap), Some(last)) if seq > last => {
                snap.apply(&event);
                self.seq = Some(seq);
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// The session and the connection state together. The page calls these from its socket
/// callbacks; nothing here sends anything.
#[derive(Default)]
pub struct Link {
    pub session: Session,
    conn: Connection,
    last_data_ms: Option<u64>,
}

/// What the page shows for the link's state.
#[derive(Debug, PartialEq, Eq)]
pub struct LinkView {
    /// Header text.
    pub label: String,
    /// Banner text while down, else none.
    pub banner: Option<String>,
    /// Value of `data-connection` on the root, which the stylesheet reads.
    pub state: &'static str,
    /// Whether Approve and Save may be used.
    pub writes: bool,
}

impl Link {
    pub fn connection(&self) -> Connection {
        self.conn
    }

    pub fn view(&self) -> LinkView {
        LinkView {
            label: self.conn.label(),
            banner: self.conn.banner().map(|b| {
                format!(
                    "{b} If the monitor was restarted, open the new launch URL it printed. \
                     Approve and Save are disabled until the connection returns."
                )
            }),
            state: match self.conn {
                Connection::Connecting { .. } => "connecting",
                Connection::Live => "live",
                Connection::Reconnecting { .. } => "reconnecting",
            },
            writes: self.conn.writes_enabled(),
        }
    }

    /// One text frame at wall-clock `now_ms`. A readable frame counts as data; a snapshot
    /// makes the link live.
    pub fn on_message(&mut self, text: &str, now_ms: u64) -> Result<bool, FrameError> {
        let before = self.session.snapshots();
        let changed = self.session.apply_text(text)?;
        self.last_data_ms = Some(now_ms);
        if self.session.snapshots() != before {
            self.conn = self.conn.snapshot_received().0;
        }
        Ok(changed)
    }

    /// The socket closed or never opened. Says when to try again.
    pub fn on_close(&mut self, jitter_permille: u32) -> Effect {
        self.session.reset_for_reconnect();
        let (conn, effect) = self.conn.closed(self.last_data_ms, jitter_permille);
        self.conn = conn;
        effect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(seq: u64) -> String {
        format!(
            r#"{{"seq":{seq},"kind":"snapshot","data":{{"agents":[],"tasks":[],"recent_edits":[],"gate_approved":false}}}}"#
        )
    }

    fn agent(seq: u64, name: &str) -> String {
        format!(
            r#"{{"seq":{seq},"kind":"agent","data":{{"id":"{name}","name":"{name}","parent":null,"status":"Active","last_tool":null}}}}"#
        )
    }

    #[test]
    fn protocols_offer_plain_name_and_token_entry() {
        assert_eq!(
            protocols("abc"),
            ["monitor".to_string(), "monitor.abc".to_string()]
        );
    }

    #[test]
    fn a_snapshot_then_a_delta_builds_the_view() {
        let mut s = Session::default();
        assert_eq!(s.apply_text(&snap(4)), Ok(true));
        assert_eq!(s.apply_text(&agent(5, "dev")), Ok(true));
        assert_eq!(s.snapshot().unwrap().agents[0].name, "dev");
    }

    #[test]
    fn a_delta_before_any_snapshot_is_ignored() {
        let mut s = Session::default();
        assert_eq!(s.apply_text(&agent(1, "dev")), Ok(false));
        assert!(s.snapshot().is_none());
    }

    #[test]
    fn a_stale_or_repeated_seq_is_ignored() {
        let mut s = Session::default();
        s.apply_text(&snap(4)).unwrap();
        assert_eq!(s.apply_text(&agent(4, "dev")), Ok(false));
        assert_eq!(s.apply_text(&agent(3, "dev")), Ok(false));
        assert!(s.snapshot().unwrap().agents.is_empty());
    }

    #[test]
    fn a_fresh_snapshot_replaces_state_even_with_a_lower_seq() {
        let mut s = Session::default();
        s.apply_text(&snap(4)).unwrap();
        s.apply_text(&agent(5, "dev")).unwrap();
        assert_eq!(s.apply_text(&snap(2)), Ok(true));
        assert!(s.snapshot().unwrap().agents.is_empty());
        assert_eq!(s.apply_text(&agent(3, "rev")), Ok(true));
    }

    #[test]
    fn bad_frames_are_errors_and_change_nothing() {
        let mut s = Session::default();
        s.apply_text(&snap(1)).unwrap();
        for bad in [
            "",
            "not json",
            "[]",
            r#"{"kind":"agent","data":{}}"#,
            r#"{"seq":2,"kind":"agent","data":{"id":1}}"#,
            r#"{"seq":-1,"kind":"snapshot","data":{}}"#,
        ] {
            assert_eq!(s.apply_text(bad), Err(FrameError::Malformed), "{bad}");
        }
        assert_eq!(s.apply_text(&agent(2, "ok")), Ok(true));
    }

    #[test]
    fn an_unknown_kind_is_ignored_so_a_newer_server_does_not_break_the_page() {
        let mut s = Session::default();
        s.apply_text(&snap(1)).unwrap();
        assert_eq!(
            s.apply_text(r#"{"seq":2,"kind":"nope","data":null}"#),
            Ok(false)
        );
        // The retired "plan" kind is now just another unknown kind.
        assert_eq!(
            s.apply_text(r#"{"seq":3,"kind":"plan","data":true}"#),
            Ok(false)
        );
        // Ignored, not consumed: the next known delta still applies.
        assert_eq!(s.apply_text(&agent(3, "dev")), Ok(true));
        assert_eq!(
            s.apply_text(r#"{"kind":"nope","data":null}"#),
            Err(FrameError::Malformed)
        );
    }

    #[test]
    fn a_lane_delta_replaces_the_lane() {
        let mut s = Session::default();
        s.apply_text(&snap(1)).unwrap();
        let f = r#"{"seq":2,"kind":"lane","data":[{"name":"S1","tasks":[{"name":"A","id":"T1","state":"Done","state_text":"done"}]}]}"#;
        assert_eq!(s.apply_text(f), Ok(true));
        assert_eq!(s.snapshot().unwrap().lane[0].tasks[0].id, "T1");
    }

    #[test]
    fn a_gate_state_delta_sets_the_gate_the_page_draws() {
        use monitor_core::gate::{ApprovalDate, GateState};
        let mut s = Session::default();
        s.apply_text(&snap(1)).unwrap();
        assert_eq!(s.snapshot().unwrap().gate, GateState::Hidden);
        let f = r#"{"seq":2,"kind":"gate_state","data":{"Approved":{"date":{"day":2,"month":12,"year":2026}}}}"#;
        assert_eq!(s.apply_text(f), Ok(true));
        let want = GateState::Approved {
            date: ApprovalDate::new(2, 12, 2026).unwrap(),
        };
        assert_eq!(s.snapshot().unwrap().gate, want);
        let f = r#"{"seq":3,"kind":"gate_state","data":"PlanChanged"}"#;
        assert_eq!(s.apply_text(f), Ok(true));
        assert_eq!(s.snapshot().unwrap().gate, GateState::PlanChanged);
    }

    #[test]
    fn an_oversize_frame_is_refused_before_parsing() {
        let mut s = Session::default();
        let big = " ".repeat(MAX_FRAME_BYTES + 1);
        assert_eq!(s.apply_text(&big), Err(FrameError::TooLarge));
    }

    #[test]
    fn every_delta_kind_the_server_sends_is_accepted() {
        let mut s = Session::default();
        s.apply_text(&snap(1)).unwrap();
        let frames = [
            r#"{"seq":2,"kind":"tasks","data":[]}"#,
            r#"{"seq":4,"kind":"gate","data":{"approved":true}}"#,
            r#"{"seq":5,"kind":"activity","data":{"agent":"dev","ts_ms":9}}"#,
            r#"{"seq":6,"kind":"tick","data":{"now_ms":10}}"#,
            r#"{"seq":7,"kind":"edit","data":{"source":"Transcript","id":"e","path":"a","agent":null,"old":"","new":"x","ts_ms":1}}"#,
            r#"{"seq":8,"kind":"tool","data":{"agent":"dev","name":"Edit"}}"#,
        ];
        for f in frames {
            assert_eq!(s.apply_text(f), Ok(true), "{f}");
        }
        let snap = s.snapshot().unwrap();
        assert!(snap.gate_approved);
        assert_eq!(snap.recent_edits.len(), 1);
    }

    #[test]
    fn the_link_is_live_only_after_a_snapshot_and_drops_to_reconnecting_on_close() {
        let mut l = Link::default();
        assert!(!l.connection().writes_enabled());
        l.on_message(&snap(4), 7_000).unwrap();
        assert!(l.connection().writes_enabled());
        l.on_message(&agent(5, "dev"), 8_000).unwrap();
        assert_eq!(l.on_close(0), Effect::RetryIn { delay_ms: 500 });
        assert!(!l.connection().writes_enabled());
        assert_eq!(
            l.connection().banner().unwrap(),
            "Connection lost. Showing last known state from 00:00:08 UTC."
        );
        // Last known state stays on screen.
        assert_eq!(l.session.snapshot().unwrap().agents[0].name, "dev");
    }

    #[test]
    fn a_delta_on_the_new_socket_before_its_snapshot_neither_applies_nor_re_enables_writes() {
        let mut l = Link::default();
        l.on_message(&snap(4), 1).unwrap();
        l.on_close(0);
        assert_eq!(l.on_message(&agent(99, "x"), 2), Ok(false));
        assert!(l.session.snapshot().unwrap().agents.is_empty());
        assert!(!l.connection().writes_enabled());
        l.on_message(&snap(1), 3).unwrap();
        assert!(l.connection().writes_enabled());
        assert!(l.connection().banner().is_none());
    }

    #[test]
    fn an_unreadable_frame_is_not_data() {
        let mut l = Link::default();
        l.on_message(&snap(1), 5_000).unwrap();
        assert!(l.on_message("junk", 9_000).is_err());
        l.on_close(0);
        assert!(l.connection().banner().unwrap().contains("00:00:05"));
    }

    #[test]
    fn the_view_tracks_the_connection_for_the_header_banner_and_stylesheet() {
        let mut l = Link::default();
        let v = l.view();
        assert_eq!(
            (v.label.as_str(), v.state, v.writes, v.banner.is_none()),
            ("Connecting...", "connecting", false, true)
        );
        l.on_message(&snap(1), 8_000).unwrap();
        let v = l.view();
        assert_eq!(
            (v.label.as_str(), v.state, v.writes, v.banner.is_none()),
            ("Connected.", "live", true, true)
        );
        l.on_close(0);
        l.on_close(0);
        let v = l.view();
        assert_eq!(v.label, "Reconnecting (attempt 2)");
        assert_eq!((v.state, v.writes), ("reconnecting", false));
        let banner = v.banner.unwrap();
        assert!(banner.starts_with("Connection lost. Showing last known state from 00:00:08 UTC."));
        assert!(banner.ends_with("Approve and Save are disabled until the connection returns."));
    }

    #[test]
    fn the_down_banner_tells_the_owner_to_open_the_new_launch_url() {
        let mut l = Link::default();
        l.on_close(0);
        let b = l.view().banner.unwrap();
        assert!(
            b.contains("If the monitor was restarted, open the new launch URL it printed."),
            "{b}"
        );
        assert!(b.ends_with("Approve and Save are disabled until the connection returns."));
    }

    #[test]
    fn a_link_that_never_got_data_says_so_in_the_banner() {
        let mut l = Link::default();
        l.on_close(0);
        let b = l.view().banner.unwrap();
        assert!(
            b.starts_with("Connection lost. No data received yet."),
            "{b}"
        );
    }

    #[test]
    fn repeated_failures_back_off_to_the_cap() {
        let mut l = Link::default();
        let delays: Vec<_> = (0..7).map(|_| l.on_close(0)).collect();
        assert_eq!(delays[6], Effect::RetryIn { delay_ms: 10_000 });
        assert_eq!(delays[0], Effect::RetryIn { delay_ms: 500 });
    }
}
