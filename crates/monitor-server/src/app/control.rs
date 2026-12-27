//! The control service: what the four socket verbs do. State changes come from
//! `instance::step`; time is the monotonic clock only, so a wall-clock jump can
//! neither stop the monitor nor open the rate limit. Replies are [`Reply`]
//! values, which cannot hold a URL, a launch code or a token.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use monitor_core::plugin::control::{InstanceKey, Request};
use monitor_core::plugin::instance::{self, Effect, Input, State};
use monitor_core::plugin::SessionId;

use crate::app::launch::Launch;
use crate::ports::{BrowserOpener, Clock, ControlHandler, EndedMarks, Entropy, Reply};

/// Shortest gap between two `open` requests that reach the browser.
const OPEN_INTERVAL_MS: u64 = 1_000;

pub struct ControlService {
    key: InstanceKey,
    state: Mutex<State>,
    launch: Arc<Launch>,
    entropy: Mutex<Box<dyn Entropy + Send>>,
    opener: Arc<dyn BrowserOpener + Send + Sync>,
    clock: Arc<dyn Clock>,
    port: u16,
    last_open: Mutex<Option<u64>>,
    ended: Option<Arc<dyn EndedMarks>>,
}

impl ControlService {
    pub fn new(
        key: InstanceKey,
        first: SessionId,
        launch: Arc<Launch>,
        entropy: Box<dyn Entropy + Send>,
        opener: Arc<dyn BrowserOpener + Send + Sync>,
        clock: Arc<dyn Clock>,
        port: u16,
    ) -> Self {
        let now = clock.monotonic_ms();
        ControlService {
            key,
            state: Mutex::new(instance::start(first, now)),
            launch,
            entropy: Mutex::new(entropy),
            opener,
            clock,
            port,
            last_open: Mutex::new(None),
            ended: None,
        }
    }

    /// Where the end hook leaves its notes.
    pub fn with_ended_marks(mut self, marks: Arc<dyn EndedMarks>) -> Self {
        self.ended = Some(marks);
        self
    }

    /// Detaches an attached session whose end note is there: its detach was sent before
    /// this monitor could act on it. Call it after the attach, never before, so an end
    /// that lands between the two is still seen.
    pub fn drop_if_ended(&self, session: &SessionId) {
        let Some(marks) = &self.ended else {
            return;
        };
        // Held over the read and the detach: otherwise a resumed start could clear the note
        // and attach between the two, and this would drop the live session.
        let mut state = lock(&self.state);
        if marks.is_ended(&self.key, session) {
            let input = Input::Detach(session.clone(), self.clock.monotonic_ms());
            *state = instance::step(state.clone(), input).0;
        }
    }

    /// Advances the lifetime state; true once the monitor should stop.
    pub fn tick(&self) -> bool {
        let now = self.clock.monotonic_ms();
        self.apply(Input::Tick(now)).contains(&Effect::Stop)
    }

    /// Transcript growth or an open page: pushes the 30 minute idle stop back.
    pub fn activity(&self) {
        let now = self.clock.monotonic_ms();
        self.apply(Input::Activity(now));
    }

    fn apply(&self, input: Input) -> Vec<Effect> {
        let mut guard = lock(&self.state);
        let (next, effects) = instance::step(guard.clone(), input);
        *guard = next;
        effects
    }

    fn open(&self) -> Reply {
        let now = self.clock.monotonic_ms();
        {
            let mut last = lock(&self.last_open);
            if last.is_some_and(|t| now.saturating_sub(t) < OPEN_INTERVAL_MS) {
                return Reply::Rate;
            }
            *last = Some(now);
        }
        let url = match self.launch.reissue(&mut **lock(&self.entropy), self.port) {
            Ok(url) => url,
            Err(_) => return Reply::Err,
        };
        match self.opener.open(&url.into_string()) {
            Ok(()) => Reply::Ok,
            Err(_) => Reply::Err,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every guarded value is consistent between statements, so a poisoned lock is safe to reuse.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn request_key(r: &Request) -> &InstanceKey {
    match r {
        Request::Ping { key }
        | Request::Open { key }
        | Request::Attach { key, .. }
        | Request::Detach { key, .. } => key,
    }
}

impl ControlHandler for ControlService {
    fn handle(&self, request: Request) -> Reply {
        // Compare the whole key: the 24-hex short form names files, it does not authenticate.
        let (own, key) = (&self.key, request_key(&request));
        if key != own {
            return Reply::Err;
        }
        let now = self.clock.monotonic_ms();
        match request {
            Request::Ping { .. } => Reply::Ok,
            Request::Open { .. } => self.open(),
            Request::Attach { session, .. } => {
                let effects = self.apply(Input::Attach(session.clone(), now));
                if effects.contains(&Effect::AttachRefused) {
                    Reply::Full
                } else if matches!(*lock(&self.state), State::Stopped) {
                    Reply::Err
                } else {
                    self.drop_if_ended(&session);
                    Reply::Ok
                }
            }
            Request::Detach { session, .. } => {
                self.apply(Input::Detach(session, now));
                Reply::Ok
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::instance::UnixRegistry;
    use crate::ports::EntropyError;
    use monitor_core::plugin::instance::{GRACE_MS, MAX_ATTACHED};
    use monitor_core::plugin::key::instance_key;
    use proptest::prelude::*;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{mpsc, OnceLock, Weak};
    use std::thread::JoinHandle;
    use std::time::Duration;

    #[derive(Default)]
    struct FakeClock {
        wall: AtomicU64,
        mono: AtomicU64,
    }
    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.wall.load(Ordering::SeqCst)
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.load(Ordering::SeqCst)
        }
        fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate> {
            None
        }
    }
    impl FakeClock {
        fn advance(&self, ms: u64) {
            self.mono.fetch_add(ms, Ordering::SeqCst);
            self.wall.fetch_add(ms, Ordering::SeqCst);
        }
    }

    struct Seq(u64);
    impl Entropy for Seq {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            self.0 += 1;
            buf.fill(0);
            buf[..8].copy_from_slice(&self.0.to_be_bytes());
            Ok(())
        }
    }

    #[derive(Default)]
    struct Recording {
        urls: Mutex<Vec<String>>,
        fail: bool,
    }
    impl BrowserOpener for Recording {
        fn open(&self, url: &str) -> io::Result<()> {
            self.urls.lock().unwrap().push(url.to_owned());
            if self.fail {
                Err(io::Error::other("no browser"))
            } else {
                Ok(())
            }
        }
    }

    struct Rig {
        svc: ControlService,
        clock: Arc<FakeClock>,
        opener: Arc<Recording>,
        launch: Arc<Launch>,
        key: InstanceKey,
    }

    fn sid(n: usize) -> SessionId {
        SessionId::parse(&format!("s-{n}")).unwrap()
    }

    fn rig_with(fail: bool) -> Rig {
        let clock = Arc::new(FakeClock::default());
        let launch = Arc::new(Launch::with_clock(&mut Seq(1000), clock.clone()).unwrap());
        let opener = Arc::new(Recording {
            fail,
            ..Default::default()
        });
        let key = instance_key("/p/a");
        let svc = ControlService::new(
            key.clone(),
            sid(0),
            launch.clone(),
            Box::new(Seq(0)),
            opener.clone(),
            clock.clone(),
            4321,
        );
        Rig {
            svc,
            clock,
            opener,
            launch,
            key,
        }
    }

    fn rig() -> Rig {
        rig_with(false)
    }

    impl Rig {
        fn attach(&self, n: usize) -> Reply {
            self.svc.handle(Request::Attach {
                key: self.key.clone(),
                session: sid(n),
            })
        }
        fn detach(&self, n: usize) -> Reply {
            self.svc.handle(Request::Detach {
                key: self.key.clone(),
                session: sid(n),
            })
        }
        fn open(&self) -> Reply {
            self.svc.handle(Request::Open {
                key: self.key.clone(),
            })
        }
        fn urls(&self) -> Vec<String> {
            self.opener.urls.lock().unwrap().clone()
        }
    }

    #[test]
    fn ping_is_ok_for_this_key_and_an_error_for_another() {
        let r = rig();
        assert_eq!(
            r.svc.handle(Request::Ping { key: r.key.clone() }),
            Reply::Ok
        );
        let other = instance_key("/p/b");
        assert_eq!(r.svc.handle(Request::Ping { key: other }), Reply::Err);
    }

    #[test]
    fn a_key_sharing_only_the_short_prefix_is_refused() {
        let r = rig();
        let mut forged = r.key.as_str()[..24].to_owned();
        forged.push_str(&"0".repeat(16));
        assert_ne!(forged, r.key.as_str());
        let key = InstanceKey::parse(&forged).unwrap();
        assert_eq!(r.svc.handle(Request::Open { key }), Reply::Err);
        assert!(r.urls().is_empty());
    }

    #[test]
    fn the_last_detach_stops_the_monitor_after_the_grace_and_not_before() {
        let r = rig();
        assert_eq!(r.attach(1), Reply::Ok);
        assert_eq!(r.detach(0), Reply::Ok);
        assert_eq!(r.detach(1), Reply::Ok);
        r.clock.advance(GRACE_MS - 1);
        assert!(!r.svc.tick());
        r.clock.advance(1);
        assert!(r.svc.tick());
    }

    #[test]
    fn a_start_inside_the_grace_keeps_the_monitor_running() {
        let r = rig();
        r.detach(0);
        r.clock.advance(GRACE_MS - 1);
        assert_eq!(r.attach(1), Reply::Ok);
        r.clock.advance(GRACE_MS * 2);
        assert!(!r.svc.tick());
    }

    #[test]
    fn a_wall_clock_jump_does_not_move_the_lifetime() {
        let r = rig();
        assert_eq!(r.detach(0), Reply::Ok);
        r.clock.wall.fetch_add(10 * GRACE_MS, Ordering::SeqCst);
        assert!(!r.svc.tick());
        r.clock.mono.fetch_add(GRACE_MS, Ordering::SeqCst);
        assert!(r.svc.tick());
    }

    #[test]
    fn the_65th_session_is_refused_with_an_error_line() {
        let r = rig();
        for n in 1..MAX_ATTACHED {
            assert_eq!(r.attach(n), Reply::Ok, "{n}");
        }
        assert_eq!(r.attach(MAX_ATTACHED), Reply::Full);
        assert!(Reply::Full.line().starts_with("err"));
        assert_eq!(r.attach(1), Reply::Ok, "a known session is not refused");
    }

    #[test]
    fn open_hands_a_fresh_code_to_the_opener_only() {
        let r = rig();
        assert_eq!(r.open(), Reply::Ok);
        let urls = r.urls();
        assert_eq!(urls.len(), 1);
        let code = urls[0]
            .strip_prefix("http://127.0.0.1:4321/?launch=")
            .unwrap();
        assert!(r.launch.redeem(code.as_bytes()).is_some());
        assert!(r.launch.redeem(code.as_bytes()).is_none(), "single use");
    }

    #[test]
    fn a_second_open_replaces_the_first_code() {
        let r = rig();
        r.open();
        r.clock.advance(OPEN_INTERVAL_MS);
        r.open();
        let urls = r.urls();
        let code = |u: &String| u.rsplit('=').next().unwrap().to_owned();
        assert!(r.launch.redeem(code(&urls[0]).as_bytes()).is_none());
        assert!(r.launch.redeem(code(&urls[1]).as_bytes()).is_some());
    }

    #[test]
    fn open_is_limited_to_one_a_second() {
        let r = rig();
        assert_eq!(r.open(), Reply::Ok);
        assert_eq!(r.open(), Reply::Rate);
        r.clock.advance(OPEN_INTERVAL_MS - 1);
        assert_eq!(r.open(), Reply::Rate);
        assert_eq!(r.urls().len(), 1);
        r.clock.advance(1);
        assert_eq!(r.open(), Reply::Ok);
        assert_eq!(r.urls().len(), 2);
    }

    #[test]
    fn a_wall_clock_jump_does_not_open_the_rate_limit() {
        let r = rig();
        r.open();
        r.clock.wall.fetch_add(3_600_000, Ordering::SeqCst);
        assert_eq!(r.open(), Reply::Rate);
    }

    #[test]
    fn a_failing_opener_is_an_error_reply() {
        let r = rig_with(true);
        assert_eq!(r.open(), Reply::Err);
    }

    fn line() -> impl Strategy<Value = (u8, u8, u16)> {
        (0u8..4, 0u8..3, 0u16..2500)
    }

    proptest! {
        #[test]
        fn no_reply_carries_code_or_token(ops in proptest::collection::vec(line(), 1..40)) {
            let r = rig();
            let mut replies = Vec::new();
            for (verb, key_ix, advance) in ops {
                r.clock.advance(u64::from(advance));
                let key = match key_ix {
                    0 => r.key.clone(),
                    1 => instance_key("/p/other"),
                    _ => InstanceKey::parse(&format!("{}{}", &r.key.as_str()[..24], "f".repeat(16))).unwrap(),
                };
                let req = match verb {
                    0 => Request::Ping { key },
                    1 => Request::Open { key },
                    2 => Request::Attach { key, session: sid(usize::from(advance % 70)) },
                    _ => Request::Detach { key, session: sid(usize::from(advance % 70)) },
                };
                let is_own_ping = matches!(&req, Request::Ping { key } if *key == r.key);
                let reply = r.svc.handle(req);
                // The handler really ran: an own-key ping is always answered.
                prop_assert!(!is_own_ping || reply == Reply::Ok);
                replies.push(reply.line().to_owned());
            }
            let token = r.launch.token().to_owned();
            let codes: Vec<String> = r.urls().iter().map(|u| u.rsplit('=').next().unwrap().to_owned()).collect();
            for reply in &replies {
                prop_assert!(!reply.contains(&token));
                prop_assert!(!reply.contains("127.0.0.1") && !reply.contains("launch"));
                for c in &codes {
                    prop_assert!(!reply.contains(c.as_str()));
                }
            }
        }
    }

    #[tokio::test]
    async fn open_over_the_real_socket_replies_with_a_fixed_line_only() {
        use crate::ports::InstanceRegistry;
        use std::io::{Read, Write};
        let base = tempfile::Builder::new()
            .prefix("t")
            .tempdir_in("/tmp")
            .unwrap();
        let reg = UnixRegistry::new(base.path()).unwrap();
        let r = rig();
        let claim = reg.claim(&r.key).unwrap();
        let listener = reg.bind(&claim).unwrap();
        let Rig {
            svc,
            opener,
            launch,
            key,
            ..
        } = r;
        tokio::spawn(listener.serve(Arc::new(svc)));
        let ask = |line: String| {
            let mut conn = reg.connect(&key).unwrap();
            tokio::task::spawn_blocking(move || {
                conn.write_all(line.as_bytes()).unwrap();
                let mut out = String::new();
                conn.read_to_string(&mut out).unwrap();
                out
            })
        };
        let line = format!("open {}\n", key.as_str());
        assert_eq!(ask(line.clone()).await.unwrap(), "ok\n");
        assert_eq!(ask(line).await.unwrap(), "err rate\n");
        let urls = opener.urls.lock().unwrap().clone();
        assert_eq!(urls.len(), 1);
        let code = urls[0].rsplit('=').next().unwrap();
        assert!(
            launch.redeem(code.as_bytes()).is_some(),
            "the opener got a live code"
        );
    }

    /// An end note that a resumed start clears, and attaches after, while the first
    /// reader of it has not yet acted on what it read.
    #[derive(Default)]
    struct ResumedMidCheck {
        noted: AtomicBool,
        svc: OnceLock<Weak<ControlService>>,
        resume: Mutex<Option<JoinHandle<Reply>>>,
    }
    impl EndedMarks for ResumedMidCheck {
        fn mark_ended(&self, _: &InstanceKey, _: &SessionId) {}
        fn clear_ended(&self, _: &InstanceKey, _: &SessionId) {
            self.noted.store(false, Ordering::SeqCst);
        }
        fn is_ended(&self, key: &InstanceKey, session: &SessionId) -> bool {
            let read = self.noted.load(Ordering::SeqCst);
            if read {
                self.clear_ended(key, session);
                let svc = self.svc.get().and_then(Weak::upgrade).unwrap();
                let (key, session) = (key.clone(), session.clone());
                let (done, attached) = mpsc::channel();
                let resume = std::thread::spawn(move || {
                    let reply = svc.handle(Request::Attach { key, session });
                    let _ = done.send(());
                    reply
                });
                // Bounded: an attach that has to wait for this check cannot finish inside it.
                let _ = attached.recv_timeout(Duration::from_millis(500));
                *self.resume.lock().unwrap() = Some(resume);
            }
            read
        }
    }

    #[test]
    fn a_late_attach_does_not_drop_a_session_that_resumed_meanwhile() {
        let r = rig();
        let marks = Arc::new(ResumedMidCheck::default());
        marks.noted.store(true, Ordering::SeqCst);
        let svc = Arc::new(r.svc.with_ended_marks(marks.clone()));
        marks.svc.set(Arc::downgrade(&svc)).unwrap();
        // The attach of the process that was still starting when the session ended.
        let late = Request::Attach {
            key: r.key.clone(),
            session: sid(1),
        };
        assert_eq!(svc.handle(late), Reply::Ok);
        let resume = marks.resume.lock().unwrap().take().unwrap();
        assert_eq!(resume.join().unwrap(), Reply::Ok);
        let state = lock(&svc.state).clone();
        assert!(
            matches!(&state, State::Attached { sessions, .. } if sessions.contains(&sid(1))),
            "the resumed session was dropped: {state:?}"
        );
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Ev {
        /// The start hook clears the note of an earlier end.
        Clear,
        /// A monitor process attaches the session; the first one starts the monitor.
        Attach,
        /// The end hook writes its note, then sends its detach.
        Mark,
        Detach,
    }

    /// One session's events in an order the processes allow: the attach may come at any
    /// point of the end, and a resume follows the whole of it.
    fn script() -> impl Strategy<Value = Vec<Ev>> {
        (1usize..4, any::<bool>(), any::<bool>()).prop_map(|(at, ends, resumes)| {
            let mut v = vec![Ev::Clear, Ev::Mark, Ev::Detach];
            if !ends {
                v.truncate(1);
            }
            v.insert(at.min(v.len()), Ev::Attach);
            if ends && resumes {
                v.extend([Ev::Clear, Ev::Attach]);
            }
            v
        })
    }

    /// Plays the scripts interleaved by `picks` against one service and real note files.
    fn play(scripts: Vec<Vec<Ev>>, picks: Vec<usize>) -> Result<(), TestCaseError> {
        let base = tempfile::tempdir().unwrap();
        let reg = Arc::new(UnixRegistry::new(base.path()).unwrap());
        let key = instance_key("/p/a");
        let start = || {
            let r = rig();
            let svc = r.svc.with_ended_marks(reg.clone());
            svc.drop_if_ended(&sid(0));
            (svc, r.clock)
        };
        let attach = |svc: &ControlService, n: usize| {
            svc.handle(Request::Attach {
                key: key.clone(),
                session: sid(n),
            })
        };
        let mut next = vec![0; scripts.len()];
        let mut live = vec![false; scripts.len()];
        let mut monitor: Option<(ControlService, Arc<FakeClock>)> = None;
        let mut waiting = Vec::new();
        let mut picks = picks.into_iter().cycle();
        loop {
            let open: Vec<usize> = (0..scripts.len())
                .filter(|n| next[*n] < scripts[*n].len())
                .collect();
            if open.is_empty() {
                break;
            }
            let n = open[picks.next().unwrap() % open.len()];
            let ev = scripts[n][next[n]];
            next[n] += 1;
            match ev {
                Ev::Clear => reg.clear_ended(&key, &sid(n)),
                Ev::Mark => {
                    live[n] = false;
                    reg.mark_ended(&key, &sid(n));
                }
                // Sent with no monitor listening, it is lost.
                Ev::Detach => {
                    if let Some((svc, _)) = &monitor {
                        svc.handle(Request::Detach {
                            key: key.clone(),
                            session: sid(n),
                        });
                    }
                }
                Ev::Attach => {
                    live[n] = scripts[n][..next[n]]
                        .iter()
                        .rev()
                        .find(|e| **e != Ev::Attach)
                        == Some(&Ev::Clear);
                    match &monitor {
                        Some((svc, _)) => {
                            attach(svc, n);
                        }
                        // A later process retries until the first one is listening.
                        None if n > 0 => waiting.push(n),
                        None => {
                            let (svc, clock) = start();
                            for w in waiting.drain(..) {
                                attach(&svc, w);
                            }
                            monitor = Some((svc, clock));
                        }
                    }
                }
            }
            if let Some((svc, _)) = &monitor {
                let state = lock(&svc.state).clone();
                for n in (0..live.len()).filter(|n| live[*n]) {
                    let held = matches!(&state, State::Attached { sessions, .. }
                        if sessions.contains(&sid(n)));
                    prop_assert!(held, "live session {} was detached: {:?}", n, state);
                }
            }
        }
        let (svc, clock) = monitor.expect("the first session always starts one");
        clock.advance(GRACE_MS);
        prop_assert_eq!(svc.tick(), !live.contains(&true), "live: {:?}", live);
        Ok(())
    }

    proptest! {
        #[test]
        fn no_order_of_start_attach_and_end_leaves_an_ended_session_attached(
            scripts in proptest::collection::vec(script(), 1..4),
            picks in proptest::collection::vec(any::<usize>(), 1..32),
        ) {
            play(scripts, picks)?;
        }
    }
}
