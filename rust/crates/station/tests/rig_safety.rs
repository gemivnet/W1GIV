//! The radio is never left keyed: a radio and its rigctld that record what reached them and how they stood when
//! rigctld was killed, against the agent's stops, restarts and WSJT-X's deaths, one by one and in random order.
mod common;

use common::*;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use w1giv_station::agent::{Agent, JobState, SstvJobInfo, SstvState};
use w1giv_station::platform::Proc;

const PID: u32 = 7;

#[derive(Default)]
struct Radio {
    /// rigctld answers.
    alive: AtomicBool,
    /// The radio answers rigctld.
    there: AtomicBool,
    ptt: AtomicI32,
    /// A running WSJT-X is transmitting normally.
    wsjtx_tx: AtomicBool,
    /// 'T 0' is refused; 't' answers an error; 'f' and 'T 0' are never answered.
    refuse_t0: AtomicBool,
    unreadable: AtomicBool,
    hung: AtomicBool,
    /// Every answer comes this late.
    delay_ms: std::sync::atomic::AtomicU64,
    /// Halt Tx reaches WSJT-X but its unkey does not reach the radio.
    halt_keeps_key: AtomicBool,
    log: Mutex<Vec<String>>,
    broke: Mutex<Vec<String>>,
    /// Whether the radio was keyed when WSJT-X was closed.
    closed_keyed: Mutex<Option<bool>>,
    /// Hamlib's code when 'T 0' is refused (0: -9).
    refuse_code: AtomicI32,
    /// The code 't' answers when it cannot say (0: -5).
    unread_code: AtomicI32,
    /// The stand-in rigctld program leaves this file when the app starts it.
    started: Mutex<Option<std::path::PathBuf>>,
    spawned: AtomicBool,
}

impl Radio {
    /// The app started a rigctld since the last look: it answers.
    fn look_for_a_start(&self) {
        let file = self.started.lock().unwrap().clone();
        if file.is_some_and(|f| std::fs::remove_file(f).is_ok()) {
            self.alive.store(true, Ordering::SeqCst);
            self.hung.store(false, Ordering::SeqCst);
            self.spawned.store(true, Ordering::SeqCst);
        }
    }
}

struct World {
    radio: Arc<Radio>,
    port: u16,
    server: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The W1GIV server does not answer.
    down: Arc<AtomicBool>,
    c: Ctx,
}

async fn serve(l: TcpListener, radio: Arc<Radio>) {
    loop {
        let Ok((mut s, _)) = l.accept().await else {
            return;
        };
        let radio = radio.clone();
        tokio::spawn(async move {
            let mut chunk = [0u8; 256];
            let mut pending = String::new();
            loop {
                let n = s.read(&mut chunk).await.unwrap_or(0);
                radio.look_for_a_start();
                if n == 0 || !radio.alive.load(Ordering::SeqCst) {
                    // reset, not closed: thousands of runs must not fill the computer's ports with TIME_WAIT
                    let _ = s.set_zero_linger();
                    return;
                }
                pending.push_str(&String::from_utf8_lossy(&chunk[..n]));
                while let Some(i) = pending.find('\n') {
                    let line: String = pending.drain(..=i).collect();
                    let line = line.trim();
                    if radio.hung.load(Ordering::SeqCst) {
                        let _ = s.set_zero_linger();
                        return;
                    }
                    let there = radio.there.load(Ordering::SeqCst);
                    let reply = match line {
                        "T 1" | "T 0" => {
                            radio.log.lock().unwrap().push(line.into());
                            if line == "T 0" && there && radio.wsjtx_tx.load(Ordering::SeqCst) {
                                radio.broke.lock().unwrap().push("T 0 cut WSJT-X".into());
                            }
                            if !there {
                                "RPRT -5\n".into()
                            } else if line == "T 0" && radio.refuse_t0.load(Ordering::SeqCst) {
                                format!("RPRT {}\n", code_or(&radio.refuse_code, -9))
                            } else {
                                radio.ptt.store(i32::from(line == "T 1"), Ordering::SeqCst);
                                "RPRT 0\n".into()
                            }
                        }
                        "t" if !there => "RPRT -5\n".into(),
                        "t" if radio.unreadable.load(Ordering::SeqCst) => {
                            format!("RPRT {}\n", code_or(&radio.unread_code, -5))
                        }
                        "t" => format!("{}\n", radio.ptt.load(Ordering::SeqCst)),
                        "f" if there => "14074000\n".to_string(),
                        _ => "RPRT -5\n".into(),
                    };
                    let late = radio.delay_ms.load(Ordering::SeqCst);
                    if late > 0 {
                        tokio::time::sleep(Duration::from_millis(late)).await;
                    }
                    let _ = s.write_all(reply.as_bytes()).await;
                }
            }
        });
    }
}

impl World {
    async fn new() -> World {
        w1giv_station::log::quiet();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let radio = Arc::new(Radio::default());
        radio.alive.store(true, Ordering::SeqCst);
        radio.there.store(true, Ordering::SeqCst);
        let server = tokio::spawn(serve(l, radio.clone()));
        let wav = {
            let mut b = vec![0u8; 244];
            b[..4].copy_from_slice(b"RIFF");
            b[8..16].copy_from_slice(b"WAVEfmt ");
            b[16..20].copy_from_slice(&16u32.to_le_bytes());
            b[24..28].copy_from_slice(&12000u32.to_le_bytes());
            b[36..40].copy_from_slice(b"data");
            b[40..44].copy_from_slice(&200u32.to_le_bytes());
            b
        };
        let mut hello = hello_with(|h| h.config.radio.as_mut().unwrap().rigctld_port = Some(port));
        hello.idle.idle = false;
        let down = Arc::new(AtomicBool::new(false));
        let d2 = down.clone();
        let up = with_hello(hello, move |path, _| {
            if path.starts_with("/api/sstv/agent/wav/") {
                Reply::Bytes(wav.clone())
            } else {
                Reply::Json(json!({}))
            }
        });
        let c = agent_with(move |path, body| {
            if d2.load(Ordering::SeqCst) {
                Reply::Err(503, "down".into())
            } else {
                up(path, body)
            }
        })
        .await;
        c.a.hello_step().await.unwrap();
        c.a.rig_settle_ms.store(1, Ordering::SeqCst);
        c.a.late_watch_ms.store(3, Ordering::SeqCst);
        c.p.close_stops.store(true, Ordering::SeqCst);
        c.a.st().wsjtx_exe = Some("/usr/bin/wsjtx".into());
        let w = World {
            radio,
            port,
            server: Mutex::new(Some(server)),
            down,
            c,
        };
        w.procs(true);
        w.hook();
        w
    }

    fn hook(&self) {
        // a rigctld the app starts is a running program like any other, and answers
        let (radio, a, p, port) = (
            self.radio.clone(),
            Arc::downgrade(&self.c.a),
            Arc::downgrade(&self.c.p),
            self.port,
        );
        let seen = std::sync::atomic::AtomicU64::new(0);
        *self.c.p.before_processes.lock().unwrap() = Some(Arc::new(move || {
            let (Some(a), Some(p)) = (a.upgrade(), p.upgrade()) else {
                return;
            };
            let started = a.rig_generation();
            if started > seen.swap(started, Ordering::SeqCst) {
                radio.alive.store(true, Ordering::SeqCst);
                radio.hung.store(false, Ordering::SeqCst);
                let mut procs = p.rigctld_procs.lock().unwrap();
                procs.clear();
                procs.push(Proc {
                    pid: PID,
                    cmd: format!("rigctld -t {port}"),
                });
            }
        }));
        let (radio, a, p): (_, Weak<Agent>, _) = (
            self.radio.clone(),
            Arc::downgrade(&self.c.a),
            Arc::downgrade(&self.c.p),
        );
        *self.c.p.hook.lock().unwrap() = Some(Arc::new(move |call: &str| {
            let Some(p) = p.upgrade() else { return };
            match call {
                "haltTx"
                    if p.halt_fails.load(Ordering::SeqCst) <= 0
                        && !p.halt_error.load(Ordering::SeqCst) =>
                {
                    if radio.wsjtx_tx.swap(false, Ordering::SeqCst)
                        && !radio.halt_keeps_key.load(Ordering::SeqCst)
                    {
                        radio.ptt.store(0, Ordering::SeqCst);
                    }
                }
                // closed while it transmits: the key stays
                "closeWsjtx" => {
                    let keyed = radio.ptt.load(Ordering::SeqCst) == 1;
                    *radio.closed_keyed.lock().unwrap() = Some(keyed);
                    radio.wsjtx_tx.store(false, Ordering::SeqCst)
                }
                "startWsjtx" => {
                    if a.upgrade().is_some_and(|a| a.st().may_be_keyed) {
                        let mut broke = radio.broke.lock().unwrap();
                        broke.push("WSJT-X started beside a radio that may be keyed".into());
                    }
                }
                k if k == format!("kill {PID}") => {
                    let keyed = radio.ptt.load(Ordering::SeqCst);
                    radio
                        .log
                        .lock()
                        .unwrap()
                        .push(format!("killed ptt={keyed}"));
                    radio.alive.store(false, Ordering::SeqCst);
                    p.rigctld_procs.lock().unwrap().clear();
                }
                _ => {}
            }
        }));
    }

    /// The station app ends and another starts on the same folder. `clean`: it was told to stop, else it crashed.
    /// `everything_dies`: WSJT-X and rigctld go with it (a container).
    #[cfg(unix)]
    async fn restart(&mut self, clean: bool, everything_dies: bool) {
        if clean {
            self.c.a.shutdown(everything_dies).await;
        }
        if everything_dies {
            self.c.p.wsjtx_running.store(false, Ordering::SeqCst);
            self.radio.wsjtx_tx.store(false, Ordering::SeqCst);
            self.radio.alive.store(false, Ordering::SeqCst);
            self.procs(false);
        }
        let clock = self.c.clock.clone();
        self.c.a = Agent::with_clock(
            self.c.p.clone(),
            w1giv_station::client::Client::new(&format!("{}/", self.c.srv.url()), Some("tok")),
            "1.2.0",
            self.c.home.path(),
            Arc::new(move || clock.load(Ordering::SeqCst)),
        );
        let a = &self.c.a;
        a.no_sleep.store(true, Ordering::SeqCst);
        let _ = a.hello_step().await;
        a.rig_settle_ms.store(1, Ordering::SeqCst);
        a.late_watch_ms.store(3, Ordering::SeqCst);
        a.st().wsjtx_exe = Some("/usr/bin/wsjtx".into());
        self.hook();
        self.with_a_rigctld_program();
    }

    #[cfg(unix)]
    /// Everything outside the app works again. Nothing is done for it: it gets the radio to receive by its own jobs.
    /// `refusing`: all but the radio's refusal of 'T 0'. `stay_off`: a stopped station is not started again.
    async fn everything_works_again(&self, refusing: bool, stay_off: bool) {
        self.down.store(false, Ordering::SeqCst);
        self.c.p.procs_broken.store(0, Ordering::SeqCst);
        self.radio.there.store(true, Ordering::SeqCst);
        self.radio.refuse_t0.store(refusing, Ordering::SeqCst);
        self.radio.unreadable.store(false, Ordering::SeqCst);
        for round in 0..12 {
            // (there already, after enough rounds to see that it stays: the rest of the bound is not needed)
            if round >= 4 && !self.keyed() && !self.a().st().may_be_keyed {
                break;
            }
            self.c.tick(31_000);
            let a = self.a();
            let _ = a.hello_step().await;
            a.link_step().await.unwrap();
            a.check_wsjtx_running().await;
            if !stay_off || a.st().station_on {
                let _ = a.watch_step().await;
                let _ = a.watch_step().await;
            }
            a.st().next_rig = 0;
            let _ = a.rig_step().await;
            let _ = a.unkey_step().await;
        }
    }

    /// WSJT-X unkeys at the end of its transmission; through a rigctld that is hung or gone that unkey is lost.
    fn wsjtx_stops_transmitting(&self) {
        if self.radio.wsjtx_tx.swap(false, Ordering::SeqCst)
            && self.radio.alive.load(Ordering::SeqCst)
            && !self.radio.hung.load(Ordering::SeqCst)
        {
            self.radio.ptt.store(0, Ordering::SeqCst);
        }
    }

    fn a(&self) -> &Arc<Agent> {
        &self.c.a
    }

    fn procs(&self, listed: bool) {
        let mut l = self.c.p.rigctld_procs.lock().unwrap();
        l.clear();
        if listed {
            l.push(Proc {
                pid: PID,
                cmd: format!("rigctld -t {}", self.port),
            });
        }
    }

    /// A rigctld is running (again).
    fn rigctld_up(&self) {
        self.radio.alive.store(true, Ordering::SeqCst);
        self.radio.hung.store(false, Ordering::SeqCst);
        self.procs(true);
    }

    fn problem(&self, part: &str) -> bool {
        self.a().st().problems.iter().any(|p| p.contains(part))
    }

    fn keyed(&self) -> bool {
        self.radio.ptt.load(Ordering::SeqCst) == 1
    }

    fn log(&self) -> Vec<String> {
        self.radio.log.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.radio.log.lock().unwrap().clear();
        self.c.p.clear_calls();
    }

    fn wsjtx_runs(&self, transmitting: bool) {
        self.c.p.wsjtx_running.store(true, Ordering::SeqCst);
        self.radio.wsjtx_tx.store(transmitting, Ordering::SeqCst);
        if transmitting {
            self.radio.ptt.store(1, Ordering::SeqCst);
        }
    }

    async fn picture(&self) {
        self.a()
            .sstv_start(&SstvJobInfo {
                id: 5,
                seconds: 60.0,
            })
            .await;
    }

    #[cfg(unix)]
    fn picture_on(&self) -> bool {
        let s = self.a().st();
        s.sstv_starting
            || s.sstv
                .as_ref()
                .is_some_and(|x| x.state == SstvState::Playing)
    }

    fn picture_state(&self) -> Option<SstvState> {
        self.a().st().sstv.as_ref().map(|s| s.state)
    }

    fn running_station(&self) {
        let mut s = self.a().st();
        s.wsjtx_seen = true;
        s.station_on = true;
        s.rig_wanted = true;
    }

    /// rigctld was killed, and the radio was on receive when it was.
    fn assert_killed_on_receive(&self, what: &str) {
        let log = self.log();
        let at = log.iter().position(|l| l.starts_with("killed"));
        let at = at.unwrap_or_else(|| panic!("{what}: rigctld was not stopped: {log:?}"));
        assert_eq!(log[at], "killed ptt=0", "{what}: {log:?}");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(s) = self.server.lock().unwrap().take() {
            s.abort();
        }
        *self.c.p.hook.lock().unwrap() = None;
    }
}

#[tokio::test]
async fn safety_a_station_stop_halts_and_unkeys_before_rigctld_goes() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    // neither the Halt nor the close unkeys: only the app's own 'T 0' can
    w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
    w.a().stop_station().await.unwrap();
    assert_eq!(
        w.c.p.calls_where(|c| c == "haltTx" || c == "closeWsjtx")[0],
        "haltTx"
    );
    w.assert_killed_on_receive("station stop");
}

#[tokio::test]
async fn safety_every_stop_of_rigctld_ends_the_picture_and_unkeys_first() {
    for how in [
        "station stop",
        "restart radio",
        "dead rigctld",
        "new settings",
    ] {
        let w = World::new().await;
        w.running_station();
        w.picture().await;
        assert!(w.keyed(), "{how}: keyed");
        w.clear();
        match how {
            "station stop" => w.a().stop_station().await.unwrap(),
            "restart radio" => w.a().restart_radio_link().await.unwrap(),
            "new settings" => w.a().stop_rigctld().await,
            _ => {
                // it takes connections no more: the second look restarts it
                for _ in 0..2 {
                    w.radio.hung.store(true, Ordering::SeqCst);
                    w.a().st().next_rig = 0;
                    w.server.lock().unwrap().as_ref().unwrap().abort();
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    w.a().rig_step().await.unwrap();
                }
            }
        }
        assert_eq!(w.picture_state(), Some(SstvState::Stopped), "{how}");
        if how == "dead rigctld" {
            assert!(w.a().st().may_be_keyed, "the next rigctld gets the 'T 0'");
        } else {
            w.assert_killed_on_receive(how);
        }
    }
}

#[tokio::test]
async fn safety_a_key_left_over_from_before_is_taken_off_before_rigctld_is_stopped() {
    let w = World::new().await;
    w.radio.ptt.store(1, Ordering::SeqCst);
    w.a().st().may_be_keyed = true;
    w.a().stop_rigctld().await;
    w.assert_killed_on_receive("new settings");
}

#[tokio::test]
async fn safety_a_hung_rigctld_that_wsjtx_used_is_replaced_and_the_new_one_gets_t_0() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
    w.radio.hung.store(true, Ordering::SeqCst);
    w.a().stop_rigctld().await;
    assert!(w.a().st().may_be_keyed);
    w.clear();
    w.rigctld_up();
    w.a().unkey_step().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_after_wsjtx_is_closed_the_unkey_is_read_back_and_no_wsjtx_starts_until_then() {
    for how in [
        "restart",
        "start from the site",
        "station stop",
        "found gone",
    ] {
        let w = World::new().await;
        w.running_station();
        w.wsjtx_runs(true);
        w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
        w.radio.refuse_t0.store(true, Ordering::SeqCst);
        match how {
            "restart" => {
                w.a().restart_wsjtx("test", true).await.unwrap();
            }
            "start from the site" => w.a().start_wsjtx_from_site().await.unwrap(),
            "station stop" => w.a().stop_station().await.unwrap(),
            _ => {
                w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
                w.radio.wsjtx_tx.store(false, Ordering::SeqCst);
                w.a().start_wsjtx().await.unwrap(); // the job reads ok
                w.a().st().may_be_keyed = false;
                w.a().st().wsjtx_deferred = false;
                w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
                w.radio.broke.lock().unwrap().clear();
                w.clear();
                w.a().check_wsjtx_running().await;
            }
        }
        assert!(w.keyed() && w.a().st().may_be_keyed, "{how}: {:?}", w.log());
        assert!(w.c.p.calls_where(|c| c == "startWsjtx").is_empty(), "{how}");
        w.radio.refuse_t0.store(false, Ordering::SeqCst);
        w.rigctld_up();
        w.a().unkey_step().await.unwrap();
        assert!(!w.keyed(), "{how}: {:?}", w.log());
        let starts = w.c.p.calls_where(|c| c == "startWsjtx").len();
        let waits = how == "restart" || how == "start from the site";
        assert_eq!(starts, usize::from(waits), "{how}");
        assert!(w.radio.broke.lock().unwrap().is_empty(), "{how}");
    }
}

#[tokio::test]
async fn safety_a_wsjtx_that_dies_while_its_job_only_waits_is_noticed_and_the_radio_unkeyed() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    let waiting = JobState {
        state: "waiting".into(),
        detail: None,
    };
    w.a().st().jobs.insert("wsjtx".into(), waiting);
    w.a().check_wsjtx_running().await;
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.radio.wsjtx_tx.store(false, Ordering::SeqCst);
    w.c.tick(31_000);
    w.a().check_wsjtx_running().await;
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_a_wsjtx_that_died_unnoticed_has_its_key_taken_off_before_the_next_one_starts() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.radio.wsjtx_tx.store(false, Ordering::SeqCst);
    w.a().start_station().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
    assert_eq!(w.c.p.calls_where(|c| c == "startWsjtx").len(), 1);
    assert!(w.radio.broke.lock().unwrap().is_empty());
}

#[tokio::test]
async fn safety_the_radio_returning_restarts_wsjtx_only_after_the_picture() {
    let w = World::new().await;
    w.running_station();
    w.picture().await;
    for starting in [false, true] {
        {
            let mut s = w.a().st();
            s.radio_down = true;
            s.next_rig = 0;
            if starting {
                s.sstv.as_mut().unwrap().state = SstvState::Done;
                s.sstv_starting = true;
            }
        }
        w.clear();
        w.a().rig_step().await.unwrap();
        assert!(w.c.p.calls_where(|c| c == "closeWsjtx").is_empty());
        assert!(!w.log().contains(&"T 0".to_string()), "{:?}", w.log());
        assert!(w.a().st().need_wsjtx);
    }
    {
        let mut s = w.a().st();
        s.sstv_starting = false;
        s.next_rig = 0;
    }
    w.a().rig_step().await.unwrap();
    assert_eq!(w.c.p.calls_where(|c| c == "closeWsjtx").len(), 1);
    assert!(!w.a().st().need_wsjtx);
}

#[tokio::test]
async fn safety_a_radio_that_cannot_say_stops_the_repeats_with_a_problem_one_that_says_keyed_never()
{
    let w = World::new().await;
    assert!(w.a().ptt(true).await);
    w.radio.unreadable.store(true, Ordering::SeqCst);
    for _ in 0..4 {
        w.a().unkey_step().await.unwrap();
        assert!(w.a().st().may_be_keyed);
    }
    w.a().unkey_step().await.unwrap();
    assert!(!w.a().st().may_be_keyed);
    let report = w.a().report(false).await;
    assert!(
        report["problems"]
            .to_string()
            .contains("check that it is on receive"),
        "{report}"
    );

    w.radio.unreadable.store(false, Ordering::SeqCst);
    assert!(w.a().ptt(true).await);
    // it takes 'T 0' and goes on transmitting
    let log = w.radio.clone();
    for _ in 0..12 {
        log.ptt.store(1, Ordering::SeqCst);
        log.refuse_t0.store(true, Ordering::SeqCst);
        w.a().unkey_step().await.unwrap();
    }
    assert!(w.a().st().may_be_keyed);
}

// ── in random order ────────────────────────────────────────────────────────────────────────────────────────────
#[cfg(unix)]
struct Rng(u64);
#[cfg(unix)]
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

#[cfg(unix)]
async fn event(w: &World, n: u64, killed_unseen: &AtomicBool) -> &'static str {
    let a = w.a();
    let tx = w.radio.wsjtx_tx.load(Ordering::SeqCst);
    match n {
        0 if !tx => {
            if a.st().sstv.is_none() {
                w.picture().await;
            }
            "picture"
        }
        1 if !tx => {
            a.ptt(true).await;
            "T 1"
        }
        // (the app stops only what it keys itself: a picture)
        2 if !tx => {
            a.ptt(false).await;
            a.sstv_end(SstvState::Stopped, Some("stopped")).await;
            "stop"
        }
        3 => {
            w.c.p.playing.store(false, Ordering::SeqCst);
            a.sstv_step().await.unwrap();
            "picture end"
        }
        4 => {
            a.stop_station().await.unwrap();
            "station stop"
        }
        5 => {
            a.start_station().await.unwrap();
            "station start"
        }
        // (the app sees an exit while its station runs: it started that rigctld)
        6 if a.st().station_on && a.st().rig_wanted => {
            w.radio.alive.store(false, Ordering::SeqCst);
            w.radio.wsjtx_tx.store(false, Ordering::SeqCst); // its way to the radio is gone
            w.procs(false);
            a.st().next_rig = 0;
            a.rig_step().await.unwrap();
            "rigctld exit"
        }
        7 => {
            w.rigctld_up();
            "rigctld back"
        }
        8 => {
            w.radio.there.store(false, Ordering::SeqCst);
            "radio gone"
        }
        9 => {
            w.radio.there.store(true, Ordering::SeqCst);
            "radio back"
        }
        // the operator: a running WSJT-X can only be enabled once the app is done with the radio
        10 if w.c.p.wsjtx_running.load(Ordering::SeqCst)
            && !w.radio.hung.load(Ordering::SeqCst)
            && w.radio.alive.load(Ordering::SeqCst)
            && w.radio.there.load(Ordering::SeqCst)
            && !a.st().may_be_keyed =>
        {
            w.radio.wsjtx_tx.store(true, Ordering::SeqCst);
            w.radio.ptt.store(1, Ordering::SeqCst);
            "WSJT-X transmits"
        }
        11 if w.c.p.wsjtx_running.load(Ordering::SeqCst) => {
            w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
            if w.radio.wsjtx_tx.swap(false, Ordering::SeqCst) {
                killed_unseen.store(true, Ordering::SeqCst);
            }
            "WSJT-X killed"
        }
        12 => {
            a.st().next_rig = 0;
            a.rig_step().await.unwrap();
            "rig step"
        }
        13 => {
            a.unkey_step().await.unwrap();
            "unkey step"
        }
        14 => {
            w.c.tick(31_000);
            a.check_wsjtx_running().await;
            "look for WSJT-X"
        }
        15 => {
            a.restart_radio_link().await.unwrap();
            "restart radio"
        }
        16 => {
            a.restart_wsjtx("test", true).await.unwrap();
            "restart WSJT-X"
        }
        17 => {
            w.radio.refuse_t0.fetch_xor(true, Ordering::SeqCst);
            "T 0 refused or not"
        }
        18 => {
            w.radio.halt_keeps_key.fetch_xor(true, Ordering::SeqCst);
            "Halt unkeys or not"
        }
        19 => {
            let was = w.down.fetch_xor(true, Ordering::SeqCst);
            w.c.tick(61_000);
            let _ = a.hello_step().await;
            a.link_step().await.unwrap();
            if was { "server back" } else { "server lost" }
        }
        20 => {
            w.c.p.procs_broken.fetch_xor(1, Ordering::SeqCst);
            "looks fail or not"
        }
        21 => {
            w.radio.unreadable.fetch_xor(true, Ordering::SeqCst);
            "PTT reads or not"
        }
        22 => {
            w.radio.hung.store(true, Ordering::SeqCst);
            "rigctld hangs"
        }
        23 if tx => {
            w.wsjtx_stops_transmitting();
            "WSJT-X ends its transmission"
        }
        // switched off (nothing transmits then), and a rigctld that says nothing to anything
        24 => {
            w.radio.there.store(false, Ordering::SeqCst);
            w.radio.hung.store(true, Ordering::SeqCst);
            w.radio.wsjtx_tx.store(false, Ordering::SeqCst);
            w.radio.ptt.store(0, Ordering::SeqCst);
            "radio off, rigctld silent"
        }
        // the server is lost while WSJT-X transmits, and the Halt does not take the key with it: receive, and soon
        26 if !w.down.load(Ordering::SeqCst)
            && w.c.p.wsjtx_running.load(Ordering::SeqCst)
            && !w.radio.hung.load(Ordering::SeqCst)
            && w.radio.alive.load(Ordering::SeqCst)
            && w.radio.there.load(Ordering::SeqCst)
            && !w.radio.refuse_t0.load(Ordering::SeqCst)
            && !w.radio.unreadable.load(Ordering::SeqCst)
            && !a.st().may_be_keyed
            && !w.picture_on() =>
        {
            w.radio.wsjtx_tx.store(true, Ordering::SeqCst);
            w.radio.ptt.store(1, Ordering::SeqCst);
            w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
            w.down.store(true, Ordering::SeqCst);
            w.c.tick(61_000);
            a.link_step().await.unwrap();
            a.unkey_step().await.unwrap();
            if w.keyed() {
                let mut broke = w.radio.broke.lock().unwrap();
                broke.push("still keyed after the server was lost".into());
            }
            "server lost under WSJT-X"
        }
        _ => "",
    }
}

#[cfg(unix)]
async fn one_run(seed: u64) {
    let mut w = World::new().await;
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let killed_unseen = AtomicBool::new(false);
    w.with_a_rigctld_program();
    w.running_station();
    w.c.p.present.store(true, Ordering::SeqCst);
    let mut story = vec![];
    for _ in 0..(3 + r.below(14)) {
        let n = r.below(27);
        if n == 25 && !w.radio.wsjtx_tx.load(Ordering::SeqCst) {
            w.a().ptt(true).await;
            w.restart(false, false).await;
            story.push("app crashed with the key held");
        } else if r.below(12) == 0 {
            let (clean, all) = (r.below(2) == 0, r.below(2) == 0);
            w.restart(clean, all).await;
            story.push(match (clean, all) {
                (true, true) => "app and all stopped",
                (true, false) => "app restarted",
                (false, true) => "app and all crashed",
                (false, false) => "app crashed",
            });
        } else if r.below(8) == 0 {
            // at the same time: a picture or an unkey against a stop
            let m = [0, 2, 13][r.below(3) as usize];
            let stop = [4, 15][r.below(2) as usize];
            let (x, y) = tokio::join!(
                event(&w, m, &killed_unseen),
                event(&w, stop, &killed_unseen)
            );
            story.push(x);
            story.push(y);
        } else {
            let at = Instant::now();
            story.push(event(&w, n, &killed_unseen).await);
            if std::env::var_os("W1GIV_FUZZ_SLOW").is_some() && at.elapsed().as_millis() > 100 {
                println!("{:?} {}", at.elapsed(), story.last().unwrap());
            }
        }
        let broke = w.radio.broke.lock().unwrap().clone();
        assert!(broke.is_empty(), "seed {seed}: {broke:?} after {story:?}");
    }
    // a picture still going out is keyed on purpose: it ends
    w.c.p.playing.store(false, Ordering::SeqCst);
    let _ = w.a().sstv_step().await;
    // and so does a transmission of WSJT-X
    w.wsjtx_stops_transmitting();
    let (refusing, stay_off) = (r.below(4) == 0, r.below(3) == 0);
    w.everything_works_again(refusing, stay_off).await;
    let broke = w.radio.broke.lock().unwrap().clone();
    assert!(
        broke.is_empty(),
        "seed {seed}: {broke:?} at the end, after {story:?}"
    );
    // (a radio that refuses 'T 0' and is keyed stays so; one on receive is taken as that: nothing waits for ever)
    assert!(
        !(refusing && !w.keyed() && w.a().st().may_be_keyed),
        "seed {seed}: on receive and still held for keyed after {story:?}, {:?}",
        w.log()
    );
    assert!(
        !w.keyed() || refusing,
        "seed {seed}: still keyed after {story:?}, {:?}",
        w.log()
    );
}

/// About a minute; longer with W1GIV_FUZZ_SECONDS.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn safety_in_any_order_of_events_nothing_is_left_keyed() {
    let secs = std::env::var("W1GIV_FUZZ_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(55);
    if let Some(seed) = std::env::var("W1GIV_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        return one_run(seed).await;
    }
    let end = Instant::now() + Duration::from_secs(secs);
    let mut workers = tokio::task::JoinSet::new();
    for first in 0..8u64 {
        workers.spawn(async move {
            let mut seed = first;
            while Instant::now() < end {
                let began = Instant::now();
                one_run(seed).await;
                // at most about 80 runs a second in all: this computer's ports are shared with whatever else runs on it
                tokio::time::sleep(Duration::from_millis(100).saturating_sub(began.elapsed()))
                    .await;
                seed += 8;
            }
            seed / 8
        });
    }
    let mut runs = 0;
    while let Some(n) = workers.join_next().await {
        match n {
            Ok(n) => runs += n,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }
    println!("{runs} random runs");
}

/// Sixty silent seconds, the link's step, then the unkey job's.
async fn server_lost(w: &World) {
    w.c.tick(61_000);
    w.a().link_step().await.unwrap();
    w.a().unkey_step().await.unwrap();
}

impl World {
    fn server_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn safety_a_server_lost_while_keyed_ends_with_the_radio_on_receive() {
    for how in ["pressed, the key stays", "the press fails", "no window"] {
        let w = World::new().await;
        w.running_station();
        w.wsjtx_runs(true);
        w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
        if how == "no window" {
            w.c.p.halt_fails.store(1000, Ordering::SeqCst);
        }
        if how == "the press fails" {
            w.c.p.halt_error.store(true, Ordering::SeqCst);
        }
        w.server_down(true);
        server_lost(&w).await;
        assert!(!w.keyed(), "{how}: {:?}", w.log());
    }
}

#[tokio::test]
async fn safety_a_server_lost_with_no_wsjtx_sends_nothing_to_the_radio() {
    let w = World::new().await;
    w.running_station();
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.server_down(true);
    server_lost(&w).await;
    assert!(w.log().is_empty(), "{:?}", w.log());
}

impl World {
    /// The computer has a rigctld, and this app has started nothing yet.
    fn with_rigctld_exe(&self) {
        self.a().st().rigctld_exe = Some("/nonexistent/rigctld".into());
    }
}

#[tokio::test]
async fn safety_the_first_start_takes_off_a_key_left_by_the_app_before() {
    let w = World::new().await;
    w.with_rigctld_exe();
    w.radio.ptt.store(1, Ordering::SeqCst);
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.a().start_station().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
    assert_eq!(w.c.p.calls_where(|c| c == "startWsjtx").len(), 1);
    assert!(w.radio.broke.lock().unwrap().is_empty());
}

#[tokio::test]
async fn safety_a_stop_that_takes_everything_with_it_halts_and_unkeys_first() {
    for how in ["WSJT-X transmits", "a picture goes out"] {
        let w = World::new().await;
        w.running_station();
        if how == "a picture goes out" {
            w.wsjtx_runs(false);
            w.picture().await;
        } else {
            w.wsjtx_runs(true);
            w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
        }
        w.clear();
        w.a().shutdown(true).await;
        assert!(!w.keyed(), "{how}: {:?}", w.log());
        assert!(
            w.c.p.calls().contains(&"haltTx".to_string()),
            "{how}: halted"
        );
        // and nothing is started or keyed afterwards
        w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
        w.a().start_wsjtx().await.unwrap();
        assert!(w.c.p.calls_where(|c| c == "startWsjtx").is_empty(), "{how}");
        assert!(!w.a().ptt(true).await, "{how}");
    }
}

#[tokio::test]
async fn safety_an_app_stop_that_leaves_wsjtx_running_does_not_cut_it() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    w.a().shutdown(false).await;
    assert!(w.keyed() && w.log().is_empty(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_an_app_started_after_one_that_crashed_while_keyed_unkeys() {
    let w = World::new().await;
    assert!(w.a().ptt(true).await);
    // the next app on the same folder: no hello yet, and WSJT-X runs on
    let next = w1giv_station::agent::Agent::new(
        w.c.p.clone(),
        w1giv_station::client::Client::new("http://127.0.0.1:1", None),
        "1.2.0",
        w.c.home.path(),
    );
    next.rig_settle_ms.store(1, Ordering::SeqCst);
    next.unkey_step().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
    assert!(!next.st().may_be_keyed);
    assert!(!w.c.home.path().join("keyed").exists(), "the note is gone");
}

#[cfg(unix)]
impl World {
    /// A rigctld program the app can really start: it makes the fake one answer.
    fn with_a_rigctld_program(&self) {
        let dir = self.c.home.path();
        let (exe, started) = (dir.join("rigctld-stand-in"), dir.join("rigctld-started"));
        let text = format!("echo > '{}'\nexec sleep 20", started.display());
        common::write_script(&exe, &text);
        *self.radio.started.lock().unwrap() = Some(started);
        self.a().st().rigctld_exe = Some(exe.to_string_lossy().into_owned());
        // (the stand-in rigctld is the fake one, on the station's port)
        *self.a().pick_rig_addr.lock().unwrap() = Some(w1giv_station::guard::RigAddr {
            host: "127.0.0.1".into(),
            port: self.port,
        });
    }
}

#[cfg(unix)]
#[tokio::test]
async fn safety_a_stopped_station_that_could_not_unkey_starts_a_rigctld_for_it() {
    let w = World::new().await;
    w.with_a_rigctld_program();
    w.running_station();
    w.c.p.present.store(true, Ordering::SeqCst);
    w.wsjtx_runs(true);
    w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
    w.radio.hung.store(true, Ordering::SeqCst);
    w.a().stop_station().await.unwrap();
    assert!(w.keyed() && w.a().st().may_be_keyed);
    w.c.tick(31_000);
    w.a().unkey_step().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
    assert!(!w.a().st().may_be_keyed && !w.a().st().rig_wanted);
    assert_eq!(w.a().st().jobs["rigctld"].state, "off", "stopped again");
}

fn code_or(code: &AtomicI32, or: i32) -> i32 {
    match code.load(Ordering::SeqCst) {
        0 => or,
        n => n,
    }
}

#[tokio::test]
async fn safety_a_refused_t_0_is_not_the_end_of_it_and_has_a_way_out() {
    // refused and unreadable, for good: kept trying, a problem that names what to do, and Start gets out
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(false);
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.radio.ptt.store(1, Ordering::SeqCst);
    w.radio.refuse_t0.store(true, Ordering::SeqCst);
    w.radio.unreadable.store(true, Ordering::SeqCst);
    w.radio.unread_code.store(-9, Ordering::SeqCst);
    w.a().st().may_be_keyed = true;
    for _ in 0..8 {
        w.a().unkey_step().await.unwrap();
    }
    assert!(w.a().st().may_be_keyed, "not given up");
    assert!(
        w.problem("refuses to be switched"),
        "{:?}",
        w.a().st().problems
    );
    w.a().start_wsjtx_from_site().await.unwrap();
    assert_eq!(w.c.p.calls_where(|c| c == "startWsjtx").len(), 1);
    // but not while the radio says it transmits, nor when rigctld does not reach it
    for (code, unreadable) in [(-9, false), (-5, true)] {
        let w = World::new().await;
        w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
        w.radio.ptt.store(1, Ordering::SeqCst);
        w.radio.refuse_t0.store(true, Ordering::SeqCst);
        w.radio.refuse_code.store(code, Ordering::SeqCst);
        w.radio.unreadable.store(unreadable, Ordering::SeqCst);
        w.radio.unread_code.store(code, Ordering::SeqCst);
        w.a().st().may_be_keyed = true;
        for _ in 0..8 {
            w.a().unkey_step().await.unwrap();
        }
        w.a().start_wsjtx_from_site().await.unwrap();
        assert!(
            w.c.p.calls_where(|c| c == "startWsjtx").is_empty(),
            "{code}"
        );
        assert!(w.a().st().may_be_keyed, "{code}");
    }
}

#[tokio::test]
async fn safety_a_refused_t_0_on_a_radio_that_reads_receive_is_receive_and_no_cat_ptt_is_given_up()
{
    let w = World::new().await;
    w.radio.refuse_t0.store(true, Ordering::SeqCst);
    w.a().st().may_be_keyed = true;
    w.a().unkey_step().await.unwrap();
    assert!(!w.a().st().may_be_keyed, "it reads receive");
    for code in [-4, -11] {
        w.radio.unreadable.store(true, Ordering::SeqCst);
        w.radio.refuse_code.store(code, Ordering::SeqCst);
        w.radio.unread_code.store(code, Ordering::SeqCst);
        w.a().st().may_be_keyed = true;
        for _ in 0..5 {
            w.a().unkey_step().await.unwrap();
        }
        assert!(!w.a().st().may_be_keyed, "{code}");
        assert!(w.problem("does not say"), "{code}");
    }
}

#[tokio::test]
async fn safety_a_failed_look_at_the_programs_is_not_rigctld_gone() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    w.c.p.procs_broken.store(1, Ordering::SeqCst);
    for _ in 0..3 {
        w.a().st().next_rig = 0;
        w.a().rig_step().await.unwrap();
        w.a().unkey_step().await.unwrap();
    }
    assert!(w.keyed() && !w.a().st().may_be_keyed, "{:?}", w.log());
    assert!(w.radio.broke.lock().unwrap().is_empty());
    assert_eq!(w.a().st().jobs["rigctld"].state, "ok");
}

#[tokio::test]
async fn safety_a_failed_look_at_wsjtx_counts_as_running() {
    let w = World::new().await;
    w.c.p.procs_broken.store(1, Ordering::SeqCst);
    w.a().start_station().await.unwrap();
    assert!(w.a().st().station_on);
    assert!(w.c.p.calls_where(|c| c == "startWsjtx").is_empty());
    w.clear();
    w.a().start_wsjtx_from_site().await.unwrap();
    let calls = w.c.p.calls();
    let halt = calls.iter().position(|c| c == "haltTx");
    let close = calls.iter().position(|c| c == "closeWsjtx");
    assert!(halt.is_some() && halt < close, "{calls:?}");
    // a start that waits for receive goes on waiting while nobody knows
    let w = World::new().await;
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.a().st().wsjtx_deferred = true;
    w.c.p.procs_broken.store(1, Ordering::SeqCst);
    w.a().unkey_step().await.unwrap();
    assert!(w.a().st().wsjtx_deferred);
    w.c.p.procs_broken.store(0, Ordering::SeqCst);
    w.a().unkey_step().await.unwrap();
    assert_eq!(w.c.p.calls_where(|c| c == "startWsjtx").len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn safety_a_halt_that_hangs_does_not_hold_back_the_next_rigctld() {
    let w = World::new().await;
    let dir = w.c.home.path();
    let (exe, starts) = (dir.join("rigctld-that-dies"), dir.join("starts"));
    let text = format!("echo x >> '{}'\nsleep 0.2", starts.display());
    common::write_script(&exe, &text);
    w.a().st().rigctld_exe = Some(exe.to_string_lossy().into_owned());
    w.procs(false);
    // (this one dies at once: it is not to be listed as running)
    *w.c.p.before_processes.lock().unwrap() = None;
    w.wsjtx_runs(true);
    w.c.p.halt_hangs.store(true, Ordering::SeqCst);
    w.a().start_rigctld().await.unwrap();
    let count = || std::fs::read_to_string(&starts).map_or(0, |s| s.lines().count());
    let end = Instant::now() + Duration::from_secs(6);
    while count() < 2 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(count() >= 2, "started again after the one that died");
    assert!(w.c.p.calls().contains(&"haltTx".to_string()));
    w.a().st().rig_wanted = false;
}

#[tokio::test]
async fn safety_wsjtx_is_halted_and_the_radio_unkeyed_before_it_is_closed() {
    for how in ["restart", "start from the site"] {
        let w = World::new().await;
        w.running_station();
        w.wsjtx_runs(true);
        // Halt presses, and the radio stays keyed
        w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
        w.clear();
        if how == "restart" {
            w.a().restart_wsjtx("test", true).await.unwrap();
        } else {
            w.a().start_wsjtx_from_site().await.unwrap();
        }
        let calls = w.c.p.calls();
        let halt = calls.iter().position(|c| c == "haltTx");
        let close = calls.iter().position(|c| c == "closeWsjtx");
        assert!(halt.is_some() && halt < close, "{how}: {calls:?}");
        assert_eq!(*w.radio.closed_keyed.lock().unwrap(), Some(false), "{how}");
    }
}

#[tokio::test]
async fn safety_a_player_that_hangs_leaves_the_radio_on_receive() {
    for how in ["at the start", "while it plays"] {
        let w = World::new().await;
        w.running_station();
        w.wsjtx_runs(false);
        let done = async {
            if how == "at the start" {
                w.c.p.play_hangs.store(true, Ordering::SeqCst);
                w.picture().await;
            } else {
                w.picture().await;
                assert!(w.keyed());
                w.c.p.play_hangs.store(true, Ordering::SeqCst);
                w.a().sstv_step().await.unwrap();
            }
        };
        let done = tokio::time::timeout(Duration::from_secs(4), done).await;
        assert!(done.is_ok(), "{how}: still waiting on the player");
        assert!(!w.keyed(), "{how}: {:?}", w.log());
    }
}

#[tokio::test]
async fn safety_a_failing_device_look_does_not_hide_a_wsjtx_that_died() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(true);
    w.c.p.present_error.store(true, Ordering::SeqCst);
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.c.tick(31_000);
    w.a().watch_step().await.unwrap();
    w.a().unkey_step().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_sleep_is_held_off_only_while_the_station_is_on_and_a_notice_unkeys() {
    let w = World::new().await;
    w.running_station();
    w.c.p.present.store(true, Ordering::SeqCst);
    w.a().watch_step().await.unwrap();
    assert_eq!(w.c.p.power.lock().unwrap().last(), Some(&(true, w.port)));
    w.a().stop_station().await.unwrap();
    w.a().watch_step().await.unwrap();
    assert_eq!(w.c.p.power.lock().unwrap().last(), Some(&(false, w.port)));
    // what the Windows app sends on a suspend or logoff notice
    w.rigctld_up();
    w.radio.ptt.store(1, Ordering::SeqCst);
    let port = w.port;
    let unkeyed = tokio::task::spawn_blocking(move || w1giv_station::platform::notice_unkey(port));
    assert!(unkeyed.await.unwrap());
    assert!(!w.keyed(), "{:?}", w.log());
}

#[test]
fn safety_windows_hears_of_sleep_and_logoff() {
    let text = include_str!("../src/platform/windows/power.rs");
    for part in [
        "PBT_APMSUSPEND",
        "WM_ENDSESSION",
        "notice_unkey_at",
        "ES_SYSTEM_REQUIRED",
    ] {
        assert!(text.contains(part), "{part}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn safety_a_rigctld_that_answers_nothing_while_keyed_is_replaced() {
    let w = World::new().await;
    w.with_a_rigctld_program();
    w.running_station();
    w.c.p.present.store(true, Ordering::SeqCst);
    assert!(w.a().ptt(true).await);
    w.radio.hung.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        w.a().st().next_rig = 0;
        w.a().rig_step().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        w.a().unkey_step().await.unwrap();
    }
    assert!(!w.keyed(), "{:?}", w.log());
}

/// Looks for a hung rigctld and takes the key off, a few rounds.
async fn rounds(w: &World, n: usize) {
    for _ in 0..n {
        w.a().st().next_rig = 0;
        w.a().rig_step().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        w.a().unkey_step().await.unwrap();
    }
}

#[tokio::test]
async fn safety_a_rigctld_gone_silent_under_a_transmitting_wsjtx_is_replaced() {
    let w = World::new().await;
    w.running_station();
    w.c.p.present.store(true, Ordering::SeqCst);
    w.wsjtx_runs(true);
    w.radio.halt_keeps_key.store(true, Ordering::SeqCst);
    w.radio.hung.store(true, Ordering::SeqCst);
    w.wsjtx_stops_transmitting(); // its unkey is lost in the hung rigctld
    assert!(w.keyed() && !w.a().st().may_be_keyed);
    let replaced = |w: &World| w.log().iter().any(|l| l.starts_with("killed"));
    rounds(&w, 2).await;
    assert!(replaced(&w), "{:?}", w.log());
    w.rigctld_up();
    rounds(&w, 1).await;
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_a_slow_rigctld_is_not_cut_off() {
    // the real waits: 5 s for every answer, an error one, so that only the silence rule could replace it
    let w = World::new().await;
    w.a().rig_settle_ms.store(600, Ordering::SeqCst);
    w.running_station();
    w.wsjtx_runs(false);
    w.radio.there.store(false, Ordering::SeqCst);
    w.radio.delay_ms.store(5000, Ordering::SeqCst);
    for _ in 0..2 {
        w.a().st().next_rig = 0;
        w.a().rig_step().await.unwrap();
    }
    assert!(w.c.p.calls_where(|c| c.starts_with("kill")).is_empty());
}

#[tokio::test]
async fn safety_the_key_coming_off_brings_an_owed_restart_forward() {
    let w = World::new().await;
    w.running_station();
    {
        let mut s = w.a().st();
        s.need_wsjtx = true;
        s.next_rig = i64::MAX / 2;
        s.may_be_keyed = true;
    }
    w.a().unkey_step().await.unwrap();
    assert_eq!(w.a().st().next_rig, 0);
}

#[tokio::test]
async fn safety_every_way_of_being_keyed_is_noted_on_disk() {
    let w = World::new().await;
    w.running_station();
    w.wsjtx_runs(false);
    let note = w.c.home.path().join("keyed");
    // a lost server, then WSJT-X found gone: neither goes through 'T 1'
    for how in ["server lost", "wsjtx gone"] {
        w.radio.refuse_t0.store(true, Ordering::SeqCst);
        w.radio.ptt.store(1, Ordering::SeqCst);
        if how == "server lost" {
            w.down.store(true, Ordering::SeqCst);
            w.c.tick(61_000);
            w.a().link_step().await.unwrap();
        } else {
            w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
            w.c.tick(31_000);
            w.a().check_wsjtx_running().await;
        }
        assert_eq!(
            std::fs::read_to_string(&note).unwrap_or_default(),
            w.port.to_string(),
            "{how}"
        );
        w.radio.refuse_t0.store(false, Ordering::SeqCst);
        w.a().unkey_step().await.unwrap();
        assert!(!note.exists(), "{how}");
    }
}

#[tokio::test]
async fn safety_a_fresh_wsjtx_is_not_restarted_for_what_came_before() {
    let w = World::new().await;
    w.running_station();
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    {
        let mut s = w.a().st();
        s.need_wsjtx = true;
        s.radio_down = true;
        s.wsjtx_deferred = true;
    }
    w.a().unkey_step().await.unwrap();
    assert_eq!(w.c.p.calls_where(|c| c == "startWsjtx").len(), 1);
    w.clear();
    w.a().st().next_rig = 0;
    w.c.tick(600_000);
    w.a().rig_step().await.unwrap();
    let cut = w.c.p.calls_where(|c| c == "haltTx" || c == "closeWsjtx");
    assert!(cut.is_empty(), "{cut:?}");
}

#[tokio::test]
async fn safety_a_start_owed_after_a_failed_look_is_made() {
    let w = World::new().await;
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.c.p.procs_broken.store(1, Ordering::SeqCst);
    w.a().start_station().await.unwrap();
    w.a().unkey_step().await.unwrap();
    assert!(w.c.p.calls_where(|c| c == "startWsjtx").is_empty());
    w.c.p.procs_broken.store(0, Ordering::SeqCst);
    for _ in 0..2 {
        w.a().unkey_step().await.unwrap();
    }
    assert_eq!(w.c.p.calls_where(|c| c == "startWsjtx").len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn safety_a_restart_with_the_server_away_still_unkeys() {
    let mut w = World::new().await;
    w.with_a_rigctld_program();
    w.running_station();
    w.c.p.present.store(true, Ordering::SeqCst);
    assert!(w.a().ptt(true).await);
    let saved = std::fs::read_to_string(w.c.home.path().join("radio.json")).unwrap_or_default();
    assert!(!saved.contains("tok"), "{saved}");
    w.down.store(true, Ordering::SeqCst);
    w.radio.alive.store(false, Ordering::SeqCst);
    w.procs(false);
    w.restart(false, false).await;
    for _ in 0..3 {
        w.a().unkey_step().await.unwrap();
    }
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_a_refusal_names_what_helps() {
    for (code, unreadable, names) in [
        (-9, true, "press Start WSJT-X"),
        (-9, false, "switch the radio off"),
        (-5, true, "press Restart radio"),
    ] {
        let w = World::new().await;
        w.radio.ptt.store(1, Ordering::SeqCst);
        w.radio.refuse_t0.store(true, Ordering::SeqCst);
        w.radio.refuse_code.store(code, Ordering::SeqCst);
        w.radio.unreadable.store(unreadable, Ordering::SeqCst);
        w.radio.unread_code.store(code, Ordering::SeqCst);
        w.a().st().may_be_keyed = true;
        for _ in 0..4 {
            w.a().unkey_step().await.unwrap();
        }
        assert!(w.problem(names), "{code}: {:?}", w.a().st().problems);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn safety_a_stopped_station_replaces_a_hung_rigctld_for_the_unkey() {
    let w = World::new().await;
    w.with_a_rigctld_program();
    w.c.p.present.store(true, Ordering::SeqCst);
    w.radio.ptt.store(1, Ordering::SeqCst);
    w.radio.hung.store(true, Ordering::SeqCst);
    w.a().st().may_be_keyed = true;
    w.a().unkey_step().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
}

#[cfg(unix)]
#[tokio::test]
async fn safety_a_rigctld_left_by_restart_radio_with_the_station_off_is_replaced() {
    let w = World::new().await;
    w.with_a_rigctld_program();
    w.c.p.present.store(true, Ordering::SeqCst);
    w.a().st().rig_wanted = true;
    w.radio.ptt.store(1, Ordering::SeqCst);
    w.radio.hung.store(true, Ordering::SeqCst);
    w.a().st().may_be_keyed = true;
    w.a().unkey_step().await.unwrap();
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_a_wsjtx_that_dies_with_the_station_off_is_noticed() {
    let w = World::new().await;
    w.wsjtx_runs(true);
    w.a().st().wsjtx_seen = true;
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    w.radio.wsjtx_tx.store(false, Ordering::SeqCst);
    w.a().check_wsjtx_running().await;
    assert!(!w.keyed(), "{:?}", w.log());
}

#[tokio::test]
async fn safety_no_wsjtx_starts_when_a_rigctld_dies_while_its_settings_are_written() {
    let w = World::new().await;
    w.c.p.wsjtx_running.store(false, Ordering::SeqCst);
    // what a rigctld's exit does, at each look at the programs
    let a = Arc::downgrade(&w.c.a);
    *w.c.p.before_processes.lock().unwrap() = Some(Arc::new(move || {
        if let Some(a) = a.upgrade() {
            a.st().may_be_keyed = true;
        }
    }));
    w.a().start_wsjtx().await.unwrap();
    assert!(w.c.p.calls_where(|c| c == "startWsjtx").is_empty());
    assert!(w.a().st().wsjtx_deferred);
}
