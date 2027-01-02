//! The WSJT-X link: the `Hub` of `src/features/wsjtx.ts`. It owns the UDP socket and so decides when the radio
//! transmits. The decisions are [`w1giv_core::wsjtx`]'s; here are the sockets, the threads, the timers and the log.
//!
//! - [`super::hub_state`]: what is kept, behind one lock held only for sums; [`super::hub_state::Inner::send`]
//! - [`super::hub_rules`]: a packet; [`super::hub_answer`]: what is planned, Halt, the timers
//! - [`super::hub_app`]: the station app's side; [`super::hub_jobs`]: the radio side; [`super::hub_log`]: the log
//! - [`super::hub_routes`], [`super::hub_json`], [`super::hub_who`], [`super::hub_psk`]
//!
//! The server installs a hub ([`install`]) and starts it when it owns the unit `radio`.
//!
//! **Halt waits for nothing**: not the log, not the radio, not the network. It takes the lock (never held across any of
//! those), arms its repeats, and sends on a socket that does not block; what stops a carrier or morse runs on a thread
//! of its own.

use super::hub_answer::Effect;
use super::hub_rules::Heard;
use super::hub_state::{Ctx, Env, Inner, RigInfo, now_ms};
use super::rig_lease::lk;
use crate::state::AppState;
use rusqlite::OptionalExtension;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::privileges::class_setting;
use w1giv_core::rules60::gain_dbd;
use w1giv_core::wsjtx::link;
use w1giv_core::wsjtx::psk_upload;
use w1giv_core::wsjtx::{Parsed, parse};

pub enum Msg {
    Packet(Vec<u8>, SocketAddr),
    /// Timers were added.
    Wake,
    /// Test hook: an event that panics, with the lock held or without.
    Panic(bool),
    Stop,
}

pub type HaltHook = Arc<dyn Fn(&str) + Send + Sync>;

/// What a Halt did at once.
pub struct Halted {
    /// `Err`: a Halt Tx could not be sent (the others went).
    pub sent: Result<(), String>,
    /// No WSJT-X is linked.
    pub none: bool,
    /// It was sent to one that is not linked any more.
    pub elsewhere: bool,
    /// More senders pose as WSJT-X than it can go to.
    pub flooded: bool,
    /// A picture was going out.
    picture: bool,
    /// How CW and tunes ended.
    ends: Receiver<super::Halting>,
}

/// For tests: where jobs and readings wait.
struct Pause {
    what: String,
    /// Only the first to get there waits.
    first_only: bool,
    arrived: u32,
}

pub struct Hub {
    pub app: Arc<AppState>,
    pub(super) inner: Mutex<Inner>,
    pub(super) events: SyncSender<Msg>,
    /// What is to be written down, for the log's thread.
    pub(super) logs: std::sync::mpsc::Sender<super::hub_log::Keep>,
    queue: Mutex<Option<Receiver<Msg>>>,
    log_queue: Mutex<Option<Receiver<super::hub_log::Keep>>>,
    /// Itself, for the threads it starts.
    me: std::sync::Weak<Hub>,
    pub(super) rt: tokio::runtime::Handle,
    pub(super) stopping: AtomicBool,
    /// The events thread's Stop could not be queued: it ends when its line is empty.
    stop_unsent: AtomicBool,
    started: AtomicBool,
    /// One contact is logged at a time (the TypeScript is one thread). Never taken by Halt.
    pub(super) logging: Mutex<()>,
    halt_hooks: Mutex<Vec<HaltHook>>,
    pub(super) pressed: Arc<AtomicU64>,
    /// Changes on every start, so the page knows to fetch everything again.
    pub boot: String,
    pub(super) who: super::hub_who::WhoState,
    pub(super) psk: Mutex<psk_upload::Uploader>,
    pub(super) psk_sock: Mutex<Option<UdpSocket>>,
    /// A datagram is full: it is sent without waiting.
    pub(super) psk_full: AtomicBool,
    /// The POTA activators, when the spots are the TypeScript server's.
    pub(super) pota: Mutex<std::collections::HashSet<String>>,
    /// Events handled, for tests that wait.
    handled: AtomicU64,
    /// Held by a test between a reading of the settings and its being kept.
    env_hold: Mutex<()>,
    /// `W1GIV_WSJTX_ALLOW` as last read: who the link listens to.
    allow: Mutex<String>,
    /// Where a test has a job wait, and whether one does.
    pause: Mutex<Option<Pause>>,
    env_waiting: AtomicBool,
    /// Requests of the routes whose count of Halts has been taken, likewise.
    pub(super) asked: AtomicU64,
    /// Twice-a-second ticks done, likewise.
    ticked: AtomicU64,
    /// Numbers the readings of the settings.
    pub(super) reads: AtomicU64,
    /// The threads that write: joined at a stop, so nothing received is lost.
    workers: Mutex<Workers>,
    /// Test hook: the next radio job of this kind panics.
    pub(super) fail_job: Mutex<Option<String>>,
    /// For [`Hub::refresh_gate`].
    gate_log: Mutex<Option<rusqlite::Connection>>,
}

#[derive(Default)]
struct Workers {
    receiver: Option<std::thread::JoinHandle<()>>,
    events: Option<std::thread::JoinHandle<()>>,
    log: Option<std::thread::JoinHandle<()>>,
}

/// The hub of this server, made once and given to the radio half. Must be called inside the runtime.
pub fn install(app: &Arc<AppState>) -> Arc<Hub> {
    if let Some(h) = app.radio.wsjtx() {
        return h;
    }
    let (events, queue) = sync_channel(1024);
    #[allow(clippy::cast_possible_truncation)]
    let boot = {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
            ^ (u64::from(std::process::id()) << 20);
        base36(n)
    };
    let (logs, log_queue) = std::sync::mpsc::channel();
    let pressed = Arc::new(AtomicU64::new(0));
    let inner = Inner {
        pressed: pressed.clone(),
        ..Inner::default()
    };
    let hub = Arc::new_cyclic(|me| Hub {
        logs,
        log_queue: Mutex::new(Some(log_queue)),
        me: me.clone(),
        app: app.clone(),
        inner: Mutex::new(inner),
        pressed,
        events,
        queue: Mutex::new(Some(queue)),
        rt: tokio::runtime::Handle::current(),
        stopping: AtomicBool::new(false),
        stop_unsent: AtomicBool::new(false),
        started: AtomicBool::new(false),
        logging: Mutex::default(),
        halt_hooks: Mutex::default(),
        boot,
        who: Default::default(),
        psk: Mutex::new(psk_upload::Uploader::new(super::hub_psk::domain())),
        psk_sock: Mutex::default(),
        psk_full: AtomicBool::new(false),
        pota: Mutex::default(),
        handled: AtomicU64::new(0),
        ticked: AtomicU64::new(0),
        asked: AtomicU64::new(0),
        env_hold: Mutex::default(),
        allow: Mutex::default(),
        pause: Mutex::default(),
        env_waiting: AtomicBool::new(false),
        reads: AtomicU64::new(0),
        workers: Mutex::default(),
        fail_job: Mutex::default(),
        gate_log: Mutex::default(),
    });
    app.radio.provide_wsjtx(hub.clone());
    app.radio.provide_hub(hub.clone());
    hub
}

fn base36(mut n: u64) -> String {
    let mut s = String::new();
    for _ in 0..8 {
        s.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
    }
    s
}

impl Hub {
    /// Run a rule under the lock, then what it asked for with no lock held, and wake the timers.
    pub(super) fn with<R>(&self, f: impl FnOnce(&mut Inner, &Ctx, &mut Vec<Effect>) -> R) -> R {
        let mut fx = vec![];
        let (r, acted) = {
            let mut i = lk(&self.inner);
            let cx = Ctx::new(&self.app); // under the lock, so times come in order
            let r = f(&mut i, &cx, &mut fx);
            fx.append(&mut i.fx);
            (r, i.take_acted(cx.now))
        };
        self.run(fx);
        for a in acted {
            crate::digital::record::record_action(&self.app, a);
        }
        self.wake();
        r
    }

    /// Look at the state, changing nothing.
    pub(super) fn look<R>(&self, f: impl FnOnce(&Inner, &Ctx) -> R) -> R {
        let cx = Ctx::new(&self.app);
        f(&lk(&self.inner), &cx)
    }

    pub(super) fn me(&self) -> Option<Arc<Hub>> {
        self.me.upgrade()
    }

    pub(super) fn wake(&self) {
        let _ = self.events.try_send(Msg::Wake);
    }

    pub(super) fn stopped(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Called on every Halt before WSJT-X is stopped: what else keys the radio stops too (SSTV).
    pub fn on_halt(&self, f: HaltHook) {
        lk(&self.halt_hooks).push(f);
    }

    /// A Halt is counted the moment it is asked for, with nothing locked: what is being sent now stops, and a click
    /// still on its way is refused. The route does this on the request's headers, before the body is in.
    pub fn press_halt(&self) {
        self.pressed.fetch_add(1, Ordering::SeqCst);
    }

    /// The Halt button. Waits for nothing: what it stopped says how it ended through [`Halted::ends`].
    pub fn halt(&self, auto_only: bool) -> Halted {
        self.halt_by(auto_only, "server")
    }

    /// [`Hub::halt`], with what sent it for the record.
    pub fn halt_by(&self, auto_only: bool, by: &str) -> Halted {
        self.press_halt();
        // seen before anything stops: whether a picture is going out
        let picture = super::sstv_send::picture_on_air(&self.app);
        let (done, ends) = std::sync::mpsc::channel();
        let (sent, none, elsewhere, flooded) = self.with(|i, cx, _| {
            i.halt_by = by.to_string();
            let sent = i.halt_all(cx, auto_only);
            for f in &mut i.fx {
                if let Effect::RadioHalt { done: d, .. } = f {
                    *d = Some(done.clone());
                }
            }
            let elsewhere = !i.elsewhere(cx.now).is_empty();
            (sent, i.listed().is_empty(), elsewhere, i.flooded(cx.now))
        });
        // after Halt Tx has gone: a listener that hangs holds up neither it nor the carriers
        let hooks = lk(&self.halt_hooks).clone();
        for h in hooks {
            // a listener never stops the halt
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h("Halt pressed")));
        }
        Halted {
            sent,
            none,
            elsewhere,
            flooded,
            picture,
            ends,
        }
    }

    /// With no WSJT-X linked: what the Halt button is answered once what it stopped has ended. `Ok(false)`: there was
    /// nothing of the server's own on the air. Waits for the radio's keyer, so never call it before the Halt is out.
    pub fn halt_ends(&self, h: &Halted, auto_only: bool) -> Result<bool, String> {
        // at most 7 s for this server's own CW and tunes, and for a picture going out
        let end = Instant::now() + super::env_ms(&self.app, "W1GIV_PICTURE_WAIT_MS", 7000.0, 100.0);
        let own = (!auto_only)
            .then(|| h.ends.try_recv().ok())
            .flatten()
            .map(|halting| halting.ended(Duration::from_secs(7)));
        let sstv = || super::sstv_send::picture_on_air(&self.app);
        while h.picture && sstv() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(bad) = own.as_ref().and_then(|o| o.1.clone()) {
            return Err(bad);
        }
        let unconfirmed = || super::unconfirmed(&self.app);
        if (!auto_only && unconfirmed()) || (h.picture && (unconfirmed() || sstv())) {
            return Err("The radio did not confirm that it stopped, and it may still be transmitting. Switch it off at the radio. The site keeps trying to stop it.".into());
        }
        Ok(own.is_some_and(|o| o.0) || h.picture)
    }

    /// Open the socket and start the threads. Once.
    pub fn start(self: &Arc<Self>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.refresh_env();
        self.restore_boost();
        self.restore_drive();
        super::hub_psk::settle(self);
        self.retry_kept();
        let Some(queue) = lk(&self.queue).take() else {
            return;
        };
        self.listen();
        let me = self.clone();
        let events = spawn("wsjtx", move || me.events_loop(queue));
        lk(&self.workers).events = events;
        let me = self.clone();
        if let Some(queue) = lk(&self.log_queue).take() {
            let log = spawn("wsjtx-log", move || me.log_loop(queue));
            lk(&self.workers).log = log;
        }
        let me = self.clone();
        spawn("wsjtx-env", move || me.env_loop());
        let me = self.clone();
        spawn("wsjtx-digital", move || me.digital_loop());
        let me = self.clone();
        spawn("wsjtx-radio", move || me.radio_loop());
        let me = self.clone();
        spawn("wsjtx-safety", move || me.safety_loop());
        let me = self.clone();
        spawn("wsjtx-psk", move || super::hub_psk::run(&me));
    }

    /// The server stops: nothing more is sent, and what was received and what waits to be written is written, in that
    /// order. Blocking; gives up after [`STOP_WAIT`].
    pub fn stop_link(&self) {
        self.stop_link_by(Instant::now() + STOP_WAIT);
    }

    /// [`Hub::stop_link`] within the server's own time to stop.
    pub fn stop_link_by(&self, by: Instant) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        lk(&self.inner).sock = None;
        self.who.stop();
        // (a moment all the same when the radio has used the time up)
        let end = by
            .min(Instant::now() + STOP_WAIT)
            .max(Instant::now() + Duration::from_millis(500));
        let workers = std::mem::take(&mut *lk(&self.workers));
        // the receiver takes what the kernel still holds, then the events thread is told that this was the last
        join_by(workers.receiver, end);
        let mut stop = Msg::Stop;
        while let Err(std::sync::mpsc::TrySendError::Full(m)) = self.events.try_send(stop) {
            if Instant::now() >= end {
                self.stop_unsent.store(true, Ordering::SeqCst);
                break;
            }
            stop = m;
            std::thread::sleep(Duration::from_millis(5));
        }
        join_by(workers.events, end);
        // then the log's thread empties its line
        let _ = self.logs.send(super::hub_log::Keep::Stop);
        join_by(workers.log, end);
        if self.started.load(Ordering::SeqCst) {
            // last: a log that was busy is tried again for a moment
            let end = end.min(Instant::now() + Duration::from_secs(3));
            loop {
                crate::digital::record::flush(&self.app);
                if !crate::digital::record::any_waiting(&self.app) || Instant::now() >= end {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    fn listen(self: &Arc<Self>) {
        let p = self.app.settings.var("W1GIV_WSJTX_PORT");
        let port = match link::listen_port(p) {
            Ok(Some(p)) => p,
            Ok(None) => return,
            Err(e) => return eprintln!("wsjtx: {e}"),
        };
        let bound = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).and_then(|s| {
            let recv = s.try_clone()?;
            recv.set_read_timeout(Some(Duration::from_millis(200)))?;
            // one handle is for sending, and must never make a caller wait; the two share the socket's flags, so
            // the reader waits by polling
            s.set_nonblocking(true)?;
            let bound = s.local_addr()?.port();
            Ok((s, recv, bound))
        });
        let (send, recv, bound) = match bound {
            Ok(b) => b,
            Err(e) => {
                eprintln!("wsjtx: {e}");
                lk(&self.inner).listening = super::hub_state::Listening {
                    port,
                    error: Some(e.to_string()),
                };
                return;
            }
        };
        {
            let mut i = lk(&self.inner);
            i.sock = Some(Arc::new(send));
            i.listening = super::hub_state::Listening {
                port: bound,
                error: None,
            };
        }
        let me = self.clone();
        let receiver = spawn("wsjtx-udp", move || me.receive_loop(recv));
        lk(&self.workers).receiver = receiver;
    }

    fn receive_loop(&self, sock: UdpSocket) {
        let mut buf = vec![0u8; 65_536];
        // at a stop, what is already here is still taken (not for ever: a talker cannot hold the server up)
        let mut left = 4096;
        while !self.stopped() || left > 0 {
            if self.stopped() {
                left -= 1;
            }
            match sock.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if n > link::MAX_PACKET
                        || from.port() == 0
                        || !link::allowed(&from.ip().to_string(), &lk(&self.allow))
                    {
                        continue;
                    }
                    // a full queue waits here: the kernel drops what does not fit, as it does for a busy server
                    if self
                        .events
                        .send(Msg::Packet(buf[..n].to_vec(), from))
                        .is_err()
                    {
                        return;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if self.stopped() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => {
                    eprintln!("wsjtx: {e}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }

    fn events_loop(self: Arc<Self>, queue: Receiver<Msg>) {
        let mut ticked = Instant::now();
        // until told to stop: what was received before it is still written down
        loop {
            let tick_at = ticked + Duration::from_millis(500);
            let next = lk(&self.inner)
                .next_due(false)
                .map_or(tick_at, |d| d.min(tick_at));
            let wait = next.saturating_duration_since(Instant::now());
            match queue.recv_timeout(wait) {
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                // nothing is left in the line, and no Stop is coming
                Err(RecvTimeoutError::Timeout) if self.stop_unsent.load(Ordering::SeqCst) => return,
                Ok(Msg::Wake) | Err(RecvTimeoutError::Timeout) => {}
                Ok(m) => {
                    guarded("an event", || self.message(m));
                    self.handled.fetch_add(1, Ordering::SeqCst);
                }
            }
            while !self.stopped() {
                let t = lk(&self.inner).take_due(Instant::now(), false);
                let Some(t) = t else { break };
                guarded("a timer", || {
                    // what a timer sends is judged by the class and the notice as they are now
                    self.refresh_gate();
                    self.with(|i, cx, fx| i.fire(cx, t.born, t.job, fx));
                });
            }
            if ticked.elapsed() >= Duration::from_millis(500) {
                ticked = Instant::now();
                guarded("the tick", || {
                    if !lk(&self.inner).slots.is_empty() {
                        self.refresh_gate();
                    }
                    self.with(|i, cx, _fx| i.tick(cx));
                });
                self.ticked.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    /// The repeats of a Halt and the SWR guard's clock: on a thread that never touches the log, so a log that is slow
    /// to read holds neither up.
    fn safety_loop(&self) {
        while !self.stopped() {
            std::thread::sleep(Duration::from_millis(20));
            loop {
                let t = lk(&self.inner).take_due(Instant::now(), true);
                let Some(t) = t else { break };
                guarded("a safety timer", || {
                    self.with(|i, cx, fx| i.fire(cx, t.born, t.job, fx));
                });
            }
        }
    }

    fn message(&self, m: Msg) {
        match m {
            Msg::Packet(buf, from) => self.packet(&buf, from),
            Msg::Panic(locked) => {
                if locked {
                    self.with(|_, _, _| panic!("a test's panic under the lock"));
                }
                panic!("a test's panic");
            }
            Msg::Wake | Msg::Stop => {}
        }
    }

    /// One packet from WSJT-X.
    fn packet(&self, buf: &[u8], from: SocketAddr) {
        let Some(m) = parse(buf) else { return };
        // no program sends such a decode: it is kept for ever, so it is not taken at all
        if let Parsed::Decode { decode: d, .. } = &m
            && (d.message.chars().count() > link::MAX_TEXT
                || d.mode.chars().count() > link::MAX_MODE)
        {
            return;
        }
        if self.adif_from_stranger(&m, from) {
            return;
        }
        if matches!(m, Parsed::Status { .. } | Parsed::Decode { .. }) {
            self.refresh_gate();
        }
        match m {
            Parsed::Status { .. } => self.status_packet(m, from),
            Parsed::Decode { .. } => self.decode_packet(m, from),
            Parsed::Adif { ref adif, .. } => {
                let adif = adif.clone();
                let born =
                    self.with(|i, cx, _| i.admit(cx, &m, from).map(|k| i.slots[k].inst.born));
                if let Some(born) = born {
                    self.log_adif(born, &adif, false);
                }
            }
            _ => self.with(|i, cx, _| {
                if let Some(k) = i.admit(cx, &m, from) {
                    i.on_other(cx, k, m);
                }
            }),
        }
    }

    fn status_packet(&self, m: Parsed, from: SocketAddr) {
        let radio = self.radio_facts();
        self.with(|i, cx, fx| {
            let Some(k) = i.admit(cx, &m, from) else {
                return;
            };
            if let Parsed::Status { status, .. } = m {
                i.on_status(cx, k, *status, &radio, fx);
            }
        });
    }

    fn decode_packet(&self, m: Parsed, from: SocketAddr) {
        let Some((born, me, band, log_changed)) = self.with(|i, cx, _| {
            let k = i.admit(cx, &m, from)?;
            let x = &i.slots[k].inst;
            let st = x.status.as_ref();
            Some((
                x.born,
                st.map_or_else(String::new, |s| s.de_call.clone()),
                st.map_or_else(String::new, |s| w1giv_core::wsjtx::slot::band_of(s.dial_hz)),
                std::mem::take(&mut i.log_changed),
            ))
        }) else {
            return;
        };
        let Parsed::Decode { decode, .. } = m else {
            return;
        };
        let facts = self.facts(&decode, me, band, log_changed);
        // the marks could not be read: the next decode asks again
        if log_changed && facts.unread {
            lk(&self.inner).log_changed = true;
        }
        // their 73 to us logs a contact that waited for it, before anything else is done with this decode
        self.got73(born, &decode, &facts);
        let heard: Option<Heard> = self.with(|i, cx, fx| {
            let k = i.by_born(born)?;
            i.on_decode(cx, k, decode, &facts, fx)
        });
        if let Some(h) = heard
            && self.with(|i, cx, _| Inner::one_more(&mut i.kept, 15_000.0, link::MAX_KEPT, cx.now))
        {
            self.keep(h);
        }
    }

    /// Who the link listens to, as it is set now. A settings file that was never read lets nobody in.
    pub(super) fn read_allow(&self) {
        // read under the lock: an older reading never lands on a newer one
        let mut allow = lk(&self.allow);
        *allow = match self.app.settings.checked("W1GIV_WSJTX_ALLOW") {
            Ok(v) => v
                .or_else(|| self.app.settings.var("W1GIV_WSJTX_ALLOW").map(String::from))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| link::DEFAULT_ALLOW.to_string()),
            Err(_) => "none".to_string(),
        };
    }

    // ── what is kept in memory of the log ─────────────────────────────────────────────────────────────────────────

    /// Read the settings and the log's states again. What cannot be read counts as no: not accepted, not a class.
    pub(super) fn refresh_env(&self) {
        let app = &self.app;
        self.read_allow();
        let read = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        let cls = self.read_class();
        let gain = gain_dbd(app.settings.var("W1GIV_60M_GAIN_DBD"));
        let home_dxcc = app
            .stations()
            .and_then(|s| w1giv_core::stations::live_station(&s, &app.today()).map(|x| x.dxcc.0));
        let mut env = Env {
            cls,
            gain,
            home_dxcc,
            allow: lk(&self.allow).clone(),
            ..Env::default()
        };
        let mut active_read = false;
        if let Some(c) = app.db.ready() {
            let get = |k: &str| crate::db::get_state(&c, k);
            env.tries = get("wsjtx.tries");
            env.tries_first = get("wsjtx.tries.first");
            env.swr = get("wsjtx.swr");
            env.psk_on = get("psk.upload").as_deref() == Some("on");
            env.boost_on = w1giv_core::wsjtx::boost::boost_on(get("wsjtx.boost").as_deref());
            env.ack = get("operator.ack").is_some_and(|v| !v.is_empty());
            if let Ok(id) = super::active_rig(app) {
                env.active = id;
                active_read = true;
            }
            if let Some(id) = env.active {
                env.rig = c
                    .query_row(
                        "SELECT r.model, r.name, a.name FROM rigs_rigs r LEFT JOIN rigs_antennas a ON a.id = r.preset_antenna WHERE r.id = ?",
                        [id],
                        |r| {
                            let t = |i| r.get_ref(i).map(crate::db::text);
                            Ok(RigInfo {
                                model: t(0)?.unwrap_or_default(),
                                name: t(1)?.unwrap_or_default(),
                                antenna: t(2)?,
                            })
                        },
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .unwrap_or_default();
            }
        }
        // for tests: the reading is done and not yet kept
        self.env_waiting.store(true, Ordering::SeqCst);
        let between = lk(&self.env_hold);
        self.env_waiting.store(false, Ordering::SeqCst);
        drop(between);
        self.pause_at("env read");
        let mut i = lk(&self.inner);
        if read < i.env_read {
            return;
        }
        i.env_read = read;
        // which radio it is could not be read: it stays the one known last, so that one being off still refuses
        if !active_read {
            env.active = i.env.active;
            env.rig = std::mem::take(&mut i.env.rig);
        }
        // the class and the notice may have been read since
        if read < i.gate_read {
            env.cls = i.env.cls;
            env.ack = i.env.ack;
        }
        // the switch may have been pressed since
        if read < i.psk_set {
            env.psk_on = i.env.psk_on;
        }
        i.env = env;
    }

    fn read_class(&self) -> w1giv_core::privileges::ClassSetting {
        match self.app.settings.checked_now("W1GIV_LICENSE_CLASS") {
            Ok(v) => class_setting(v.as_deref()),
            Err(_) => class_setting(Some("cannot be read")),
        }
    }

    /// The license class and the operator's acceptance, read now: asked before anything that may key. What cannot be
    /// read counts as no.
    pub(super) fn refresh_gate(&self) {
        let read = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        let cls = self.read_class();
        // asked before every packet that may key: the connection is kept
        let ack = {
            let mut c = lk(&self.gate_log);
            if c.is_none() {
                *c = self.app.db.ready();
            }
            c.as_ref().is_some_and(|c| {
                crate::db::get_state(c, "operator.ack").is_some_and(|v| !v.is_empty())
            })
        };
        self.pause_at("gate read");
        let mut i = lk(&self.inner);
        if read > i.gate_read && read > i.env_read {
            i.gate_read = read;
            i.env.cls = cls;
            i.env.ack = ack;
        }
    }

    pub(super) fn presses(&self) -> u64 {
        self.pressed.load(Ordering::SeqCst)
    }

    // ── for tests ─────────────────────────────────────────────────────────────────────────────────────────────────

    /// The next radio job named `what` panics.
    #[doc(hidden)]
    pub fn test_fail_job(&self, what: &str) {
        *lk(&self.fail_job) = Some(what.to_string());
    }

    /// A Tx frequency is asked of the station app; a press of Enable Tx is.
    #[doc(hidden)]
    pub fn test_asked(&self) -> (bool, bool) {
        let i = lk(&self.inner);
        (i.move_ask.is_some(), i.enable_at.is_some())
    }

    /// The requests taken in so far (their count of Halts is read).
    #[doc(hidden)]
    pub fn test_taken(&self) -> u64 {
        self.asked.load(Ordering::SeqCst)
    }

    /// As at the server's stop.
    #[doc(hidden)]
    pub fn test_stopping(&self, yes: bool) {
        self.app.radio.stopping.store(yes, Ordering::SeqCst);
    }

    /// An instance was last heard this much longer ago.
    #[doc(hidden)]
    pub fn test_age(&self, id: &str, ms: f64) {
        let mut i = lk(&self.inner);
        if let Some(k) = i.find(id) {
            i.slots[k].inst.last_seen -= ms;
        }
    }

    /// Decodes have been received for this long.
    #[doc(hidden)]
    pub fn test_watched_for(&self, ms: f64) {
        let since = self.now() - ms;
        let mut i = lk(&self.inner);
        for k in i.listed() {
            i.slots[k].inst.watch_since = Some(since);
        }
    }

    /// The state lock, held as by a job that is slow to let go.
    #[doc(hidden)]
    pub fn test_hold_state(&self) -> impl Sized + '_ {
        lk(&self.inner)
    }

    /// The lock under which contacts are written to the log, held as by a slow write.
    #[doc(hidden)]
    pub fn test_hold_logging(&self) -> impl Sized + '_ {
        lk(&self.logging)
    }

    /// While held, a reading of the settings is not kept.
    #[doc(hidden)]
    pub fn test_hold_env(&self) -> std::sync::MutexGuard<'_, ()> {
        lk(&self.env_hold)
    }

    /// A reading is waiting on that.
    #[doc(hidden)]
    pub fn test_env_waiting(&self) -> bool {
        self.env_waiting.load(Ordering::SeqCst)
    }

    /// What the site asked the station app for is this much older, and so is the first dial reading.
    #[doc(hidden)]
    pub fn test_age_asks(&self, ms: f64) {
        let mut i = lk(&self.inner);
        i.restart_rig_at = i.restart_rig_at.map(|t| t - ms);
        i.start_wsjtx_at = i.start_wsjtx_at.map(|t| t - ms);
        for s in &mut i.slots {
            s.inst.dial_since = s.inst.dial_since.map(|t| t - ms);
        }
    }

    /// As after a restart for 0 W half a minute ago, with this CQ to call again, somebody at the page now.
    #[doc(hidden)]
    pub fn test_restarted(&self, cq: &str, band: &str) {
        let now = self.now();
        let mut i = lk(&self.inner);
        i.restart = w1giv_core::wsjtx::drive::Restart {
            at: Some(now - 30_000.0),
            sent: true,
            resume_cq: Some(cq.into()),
            resume_run: false,
            resume_band: band.into(),
        };
        i.page_at = now;
    }

    /// The CQ to call again was that of a run.
    #[doc(hidden)]
    pub fn test_resume_run(&self) {
        lk(&self.inner).restart.resume_run = true;
    }

    /// Nobody has been at a page for this long.
    #[doc(hidden)]
    pub fn test_page_away(&self, ms: f64) {
        let now = self.now();
        lk(&self.inner).page_at = now - ms;
    }
    #[doc(hidden)]
    pub fn test_page_at(&self) -> f64 {
        lk(&self.inner).page_at
    }

    /// The last click and job lie `ms` ahead of now, as after a clock set back. `seen`: the hub saw that later time too.
    #[doc(hidden)]
    pub fn test_times_ahead(&self, ms: f64, seen: bool) {
        let now = self.now();
        let mut i = lk(&self.inner);
        (i.job_at, i.replied_at, i.replied_ok) = (now + ms, now + ms, now + ms);
        if seen {
            i.clock_at = now + ms;
        }
    }

    /// Answers waiting for their slot.
    #[doc(hidden)]
    pub fn test_waiting(&self) -> usize {
        lk(&self.inner)
            .timers
            .iter()
            .filter(|t| matches!(t.job, super::hub_answer::Job::Wait(_)))
            .count()
    }

    /// The ticks done so far.
    #[doc(hidden)]
    pub fn test_ticks(&self) -> u64 {
        self.ticked.load(Ordering::SeqCst)
    }

    /// A boost is being looked at.
    #[doc(hidden)]
    pub fn test_boost_busy(&self) -> bool {
        lk(&self.inner).boost_busy
    }

    /// The next job to reach `what` waits there until [`Hub::test_go_on`].
    #[doc(hidden)]
    pub fn test_pause(&self, what: &str) {
        self.set_pause(what, false);
    }

    /// Only the first to reach `what` waits; those after it go on.
    #[doc(hidden)]
    pub fn test_pause_first(&self, what: &str) {
        self.set_pause(what, true);
    }

    fn set_pause(&self, what: &str, first_only: bool) {
        *lk(&self.pause) = Some(Pause {
            what: what.to_string(),
            first_only,
            arrived: 0,
        });
    }

    #[doc(hidden)]
    pub fn test_paused(&self) -> bool {
        self.test_arrived() > 0
    }

    /// How many have reached the pause.
    #[doc(hidden)]
    pub fn test_arrived(&self) -> u32 {
        lk(&self.pause).as_ref().map_or(0, |p| p.arrived)
    }

    #[doc(hidden)]
    pub fn test_go_on(&self) {
        *lk(&self.pause) = None;
    }

    /// One lock when no test has asked for a pause, and never one held while waiting.
    pub(super) fn pause_at(&self, what: &str) {
        self.pause_when(|w| w == what);
    }

    /// The same for the radio job named `what`.
    pub(super) fn pause_job(&self, what: &str) {
        self.pause_when(|w| w.strip_prefix("job ") == Some(what));
    }

    fn pause_when(&self, here: impl Fn(&str) -> bool) {
        match lk(&self.pause).as_mut() {
            Some(p) if here(&p.what) => {
                p.arrived += 1;
                if p.first_only && p.arrived > 1 {
                    return;
                }
            }
            _ => return,
        }
        while lk(&self.pause).as_ref().is_some_and(|p| here(&p.what)) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whether the operator's acceptance is taken as given now.
    #[doc(hidden)]
    pub fn test_env_ack(&self) -> bool {
        lk(&self.inner).env.ack
    }

    /// One reading of the settings, or only of what decides whether the radio may key.
    #[doc(hidden)]
    pub fn test_read(&self, all: bool) {
        if all {
            self.refresh_env();
        } else {
            self.refresh_gate();
        }
    }

    /// The connection the acceptance is read over is opened again at the next reading.
    #[doc(hidden)]
    pub fn test_forget_gate_log(&self) {
        *lk(&self.gate_log) = None;
    }

    /// The next packet for WSJT-X cannot be sent; those after it can.
    #[doc(hidden)]
    pub fn test_fail_next_send(&self) {
        lk(&self.inner).fail_send.store(true, Ordering::SeqCst);
    }

    /// Start a job as an effect does; `ran` is set by it.
    #[doc(hidden)]
    pub fn test_job(self: &Arc<Self>, ran: Arc<AtomicBool>) {
        self.clone()
            .job("test", move |_| ran.store(true, Ordering::SeqCst));
    }

    pub(super) fn fail_at(&self, what: &str) {
        let fail = lk(&self.fail_job).take_if(|w| w.as_str() == what);
        assert!(fail.is_none(), "a test's panic at {what}");
    }

    /// The Halts pressed so far.
    #[doc(hidden)]
    pub fn test_presses(&self) -> u64 {
        self.presses()
    }

    /// How many events have been handled.
    #[doc(hidden)]
    pub fn handled(&self) -> u64 {
        self.handled.load(Ordering::SeqCst)
    }

    #[doc(hidden)]
    pub fn test_panic(&self, locked: bool) {
        let _ = self.events.send(Msg::Panic(locked));
    }

    /// The next answer of the hub has a Halt pressed after its first packet.
    #[doc(hidden)]
    pub fn test_halt_between(&self) {
        lk(&self.inner).halt_between = true;
    }

    /// The WSJT-X socket: its port, and why it could not be had.
    pub fn listening(&self) -> (u16, Option<String>) {
        let l = lk(&self.inner).listening.clone();
        (l.port, l.error)
    }

    /// Point an instance at a port nothing can be sent to.
    #[doc(hidden)]
    pub fn test_set_port(&self, id: &str, port: u16) {
        let mut i = lk(&self.inner);
        if let Some(k) = i.find(id) {
            i.slots[k].inst.port = port;
        }
    }

    #[doc(hidden)]
    pub fn port(&self) -> u16 {
        lk(&self.inner).listening.port
    }

    pub(super) fn now(&self) -> f64 {
        now_ms(&self.app)
    }
}

/// How long a stop waits for what was received to be written.
const STOP_WAIT: Duration = Duration::from_secs(8);

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .inspect_err(|e| eprintln!("wsjtx: the {name} thread did not start: {e}"))
        .ok()
}

fn join_by(t: Option<std::thread::JoinHandle<()>>, end: Instant) {
    let Some(t) = t else { return };
    while !t.is_finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(2));
    }
    if t.is_finished() {
        let _ = t.join();
    } else {
        tracing::error!("wsjtx: a thread did not end in time, so what it held may be lost");
    }
}

/// A panic in one event, timer or feature stops neither the hub nor Halt.
pub(super) fn guarded(what: &str, f: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
        tracing::error!("wsjtx: {what} failed");
    }
}
