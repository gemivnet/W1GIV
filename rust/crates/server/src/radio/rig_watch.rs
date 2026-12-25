//! The live state of one rig (`readState` and `RigWatcher` of `src/features/rigs/rigctld.ts`): polled while anyone is
//! watching (a stream, or a request for its state in the last 5 s).

use super::rig_client::{Link, RigClient, RigErr};
use super::rig_lease::lk;
use super::{R, env_ms, target, timeout};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;
use w1giv_core::radio::{Reply, band_max_power, parse_address, unsupported};

/// `Number(r.lines[i])`.
pub fn num_line(r: &Reply, i: usize) -> f64 {
    r.line(i).map_or(f64::NAN, jsutil::number)
}

/// `Number(r.values[key] ?? r.lines[i])`.
pub fn num_value(r: &Reply, key: &str, i: usize) -> f64 {
    r.value(key).map_or_else(|| num_line(r, i), jsutil::number)
}

/// Read everything the rig can tell us in one go. Reads it cannot do are remembered in `skip`.
pub fn read_state(
    c: &dyn Link,
    skip: &mut HashSet<&'static str>,
    max_power: Option<f64>,
    model: &str,
) -> Result<Map<String, Value>, RigErr> {
    let mut out = Map::new();
    let f = c.command("f")?;
    let freq = jsutil::round(num_value(&f, "Frequency", 0));
    out.insert("freq".into(), json!(freq));
    // the power setting and the meter are scaled to the HF maximum; this band's maximum may be lower
    let band_max = band_max_power(model, max_power, Some(freq));
    let meter_scale = match (max_power.filter(|m| *m != 0.0), band_max) {
        (Some(m), Some(b)) => b / m,
        _ => 1.0,
    };
    let mut opt = |key: &'static str,
                   cmd: &str,
                   use_it: &mut dyn FnMut(&Reply, &mut Map<String, Value>),
                   out: &mut Map<String, Value>| {
        if skip.contains(key) {
            return Ok(());
        }
        match c.command(cmd) {
            Ok(r) => {
                use_it(&r, out);
                Ok(())
            }
            Err(e) => match e.code {
                None => Err(e),
                Some(code) => {
                    if unsupported(code) {
                        skip.insert(key);
                    }
                    Ok(())
                }
            },
        }
    };
    opt(
        "mode",
        "m",
        &mut |r, out| {
            if let Some(m) = r.value("Mode") {
                out.insert("mode".into(), json!(m));
            }
            let pb = r.value("Passband").map_or(f64::NAN, jsutil::number);
            if pb.is_finite() {
                out.insert("passband".into(), json!(pb));
            }
        },
        &mut out,
    )?;
    opt(
        "ptt",
        "t",
        &mut |r, out| {
            out.insert(
                "ptt".into(),
                json!(r.value("PTT").or(r.line(0)) == Some("1")),
            );
        },
        &mut out,
    )?;
    opt(
        "strength",
        "l STRENGTH",
        &mut |r, out| {
            let v = num_line(r, 0);
            if v.is_finite() {
                out.insert("strength".into(), json!(v));
            }
        },
        &mut out,
    )?;
    opt(
        "rfpower",
        "l RFPOWER",
        &mut |r, out| {
            let v = num_line(r, 0);
            if v.is_finite() {
                out.insert("powerLevel".into(), json!(v));
                if let Some(b) = band_max {
                    out.insert("power".into(), json!(jsutil::round(v * b * 10.0) / 10.0));
                }
            }
        },
        &mut out,
    )?;
    // SWR, forward power and ALC only mean something while transmitting
    if out.get("ptt") == Some(&Value::Bool(true)) {
        opt(
            "swr",
            "l SWR",
            &mut |r, out| {
                let v = num_line(r, 0);
                if v.is_finite() && v >= 1.0 {
                    out.insert("swr".into(), json!(v));
                }
            },
            &mut out,
        )?;
        opt(
            "fwd",
            "l RFPOWER_METER_WATTS",
            &mut |r, out| {
                let v = num_line(r, 0);
                if v.is_finite() {
                    out.insert(
                        "fwd".into(),
                        json!(jsutil::round(v * meter_scale * 10.0) / 10.0),
                    );
                }
            },
            &mut out,
        )?;
        opt(
            "alc",
            "l ALC",
            &mut |r, out| {
                let v = num_line(r, 0);
                if v.is_finite() {
                    out.insert("alc".into(), json!(jsutil::round(v * 100.0) / 100.0));
                }
            },
            &mut out,
        )?;
    }
    Ok(out)
}

type Listener = Arc<dyn Fn(&Value) + Send + Sync>;

struct W {
    listeners: Vec<(u64, Listener)>,
    next: u64,
    touched: Option<Instant>,
    running: bool,
    generation: u64,
    client: Option<Arc<RigClient>>,
    skip: HashSet<&'static str>,
    retry_at: Option<Instant>,
    polling: bool,
    polls: u64,
    state: Value,
    at: Instant,
}

pub struct Watcher {
    pub id: i64,
    poll: Duration,
    retry: Duration,
    inner: Mutex<W>,
    cv: Condvar,
}

const IDLE: Duration = Duration::from_millis(5000);

fn now_iso() -> String {
    iso_from_ms(super::real_ms())
}

fn status_only(id: i64, status: &str, error: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("status".into(), json!(status));
    if let Some(e) = error {
        m.insert("error".into(), json!(e));
    }
    m.insert("at".into(), json!(now_iso()));
    Value::Object(m)
}

pub fn poll_ms(app: &AppState) -> Duration {
    env_ms(app, "RIGS_POLL_MS", 1000.0, 250.0)
}

/// `watcher(log, id)`.
pub fn watcher(app: &AppState, id: i64) -> Arc<Watcher> {
    let poll = poll_ms(app);
    lk(&app.radio.watchers)
        .entry(id)
        .or_insert_with(|| {
            Arc::new(Watcher {
                id,
                poll,
                retry: Duration::from_millis(3000).max(poll * 5),
                inner: Mutex::new(W {
                    listeners: vec![],
                    next: 0,
                    touched: None,
                    running: false,
                    generation: 0,
                    client: None,
                    skip: HashSet::new(),
                    retry_at: None,
                    polling: false,
                    polls: 0,
                    state: status_only(id, "offline", None),
                    at: Instant::now(),
                }),
                cv: Condvar::new(),
            })
        })
        .clone()
}

pub fn stop_all(app: &AppState) {
    let all: Vec<Arc<Watcher>> = lk(&app.radio.watchers).drain().map(|x| x.1).collect();
    for w in all {
        w.stop();
    }
}

impl Watcher {
    pub fn state(&self) -> Value {
        lk(&self.inner).state.clone()
    }

    pub fn running(&self) -> bool {
        lk(&self.inner).running
    }

    pub fn subscribe(self: &Arc<Self>, app: &Arc<AppState>, f: Listener) -> u64 {
        let id = {
            let mut w = lk(&self.inner);
            w.next += 1;
            let id = w.next;
            w.listeners.push((id, f));
            id
        };
        self.ensure(app);
        id
    }

    pub fn unsubscribe(&self, sub: u64) {
        lk(&self.inner).listeners.retain(|l| l.0 != sub);
    }

    /// Someone asked for the state: keep polling for a while, and read now if there is no fresh reading.
    pub fn touch(self: &Arc<Self>, app: &Arc<AppState>) -> Value {
        let fresh = {
            let mut w = lk(&self.inner);
            w.touched = Some(Instant::now());
            w.running && w.at.elapsed() < self.poll * 3
        };
        self.ensure(app);
        if !fresh {
            self.poll(app);
        }
        self.state()
    }

    /// The connection to use for set commands (connects on demand).
    pub fn link(&self, app: &AppState) -> R<Arc<RigClient>> {
        let at = target(app, self.id)?.and_then(|t| t.rigctld());
        let Some((host, port)) = at else {
            return Err(RigErr::link("no rigctld address set for this rig").into());
        };
        let mut w = lk(&self.inner);
        match &w.client {
            Some(c) if c.host == host && c.port == port => Ok(c.clone()),
            _ => {
                if let Some(old) = w.client.take() {
                    old.close();
                }
                let c = Arc::new(RigClient::new(&host, port, timeout(app)));
                w.client = Some(c.clone());
                w.skip.clear();
                Ok(c)
            }
        }
    }

    pub fn stop(&self) {
        let client = {
            let mut w = lk(&self.inner);
            w.running = false;
            w.generation += 1;
            w.client.take()
        };
        if let Some(c) = client {
            c.close();
        }
        self.cv.notify_all();
    }

    fn watching(&self) -> bool {
        let w = lk(&self.inner);
        !w.listeners.is_empty() || w.touched.is_some_and(|t| t.elapsed() < IDLE)
    }

    fn ensure(self: &Arc<Self>, app: &Arc<AppState>) {
        let mine = {
            let mut w = lk(&self.inner);
            if w.running || app.radio.stopping() {
                return;
            }
            w.running = true;
            w.generation += 1;
            w.generation
        };
        let (me, app) = (self.clone(), app.clone());
        std::thread::spawn(move || {
            loop {
                if lk(&me.inner).generation != mine {
                    return;
                }
                if !me.watching() || app.radio.stopping() {
                    me.stop();
                    return;
                }
                me.poll(&app);
                let w = lk(&me.inner);
                let _ = me
                    .cv
                    .wait_timeout_while(w, me.poll, |w| w.generation == mine);
            }
        });
    }

    /// Poll now even inside the back-off after a failure (a set command just worked, so the rig answers).
    pub fn refresh(&self, app: &AppState) {
        lk(&self.inner).retry_at = None;
        self.poll(app);
    }

    /// One poll at a time: who asks during one waits for that one.
    pub fn poll(&self, app: &AppState) {
        {
            let mut w = lk(&self.inner);
            if w.polling {
                let seen = w.polls;
                while w.polls == seen {
                    w = self.cv.wait(w).unwrap_or_else(|e| e.into_inner());
                }
                return;
            }
            w.polling = true;
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.poll_once(app)));
        let mut w = lk(&self.inner);
        w.polling = false;
        w.polls += 1;
        drop(w);
        self.cv.notify_all();
        if r.is_err() {
            tracing::error!("polling rig {} failed", self.id);
        }
    }

    fn poll_once(&self, app: &AppState) {
        let t = match target(app, self.id) {
            Ok(Some(t)) => t,
            Ok(None) => return self.emit(status_only(self.id, "none", Some("rig not found"))),
            Err(_) => return,
        };
        if t.control != "rigctld" {
            let status = if t.control == "manual" {
                "manual"
            } else {
                "none"
            };
            return self.emit(status_only(self.id, status, None));
        }
        if parse_address(&t.address).is_none() {
            return self.emit(status_only(self.id, "unconfigured", None));
        }
        {
            let w = lk(&self.inner);
            if w.state["status"] == "offline" && w.retry_at.is_some_and(|r| Instant::now() < r) {
                return; // back off after a failure
            }
        }
        let got = self.link(app).and_then(|c| {
            let mut skip = {
                let mut w = lk(&self.inner);
                if !c.connected() {
                    w.skip.clear(); // a new connection (maybe another radio behind it): ask everything again
                }
                w.skip.clone()
            };
            let s = read_state(&*c, &mut skip, t.max_power, &t.model);
            lk(&self.inner).skip = skip;
            Ok(s?)
        });
        match got {
            Ok(s) => {
                let mut m = Map::new();
                m.insert("id".into(), json!(self.id));
                m.insert("status".into(), json!("online"));
                m.extend(s);
                m.insert("at".into(), json!(now_iso()));
                self.emit(Value::Object(m));
            }
            Err(e) => {
                let client = {
                    let mut w = lk(&self.inner);
                    w.retry_at = Some(Instant::now() + self.retry);
                    w.client.clone()
                };
                if let Some(c) = client {
                    c.close();
                }
                self.emit(status_only(self.id, "offline", Some(&e.message())));
            }
        }
    }

    fn emit(&self, s: Value) {
        let listeners: Vec<Listener> = {
            let mut w = lk(&self.inner);
            w.state = s.clone();
            w.at = Instant::now();
            w.listeners.iter().map(|l| l.1.clone()).collect()
        };
        for l in listeners {
            // a broken listener must not stop the poller
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l(&s)));
        }
    }

    /// The last reading says the radio does not answer, and it is not old.
    pub fn known_off(&self) -> bool {
        let w = lk(&self.inner);
        w.state["status"] == "offline"
            && w.state.get("error").is_some()
            && w.at.elapsed() < self.retry
    }
}

/// Refuse what transmits while the radio is known to be off (the TypeScript server leaves this to the page).
pub fn radio_on(app: &AppState, rig: i64) -> R<()> {
    let w = lk(&app.radio.watchers).get(&rig).cloned();
    if w.is_some_and(|w| w.known_off()) {
        return Err(super::Fail::Refused(
            "the radio is off or not answering".into(),
        ));
    }
    Ok(())
}
