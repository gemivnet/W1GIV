//! The link and the log: what a decode needs of it, the QSOs WSJT-X logs (`logAdif`, `got73`, `retryKept`) and the
//! clocks of the Digital advice. Everything here may wait for the database, so none of it runs under the state lock.
//! None of the contact writes can lose a QSO ([`crate::digital::pending::log_or_hold`]).

use super::hub::{Hub, guarded};
use super::hub_rules::{Facts, Heard, RadioFacts};
use super::hub_state::Inner;
use super::rig_lease::lk;
use crate::digital::{advice, kept, lotw, messages, pending, record, strip, unlogged, with_log};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use w1giv_core::adif::{AdifRecord, parse_adif_str};
use w1giv_core::jsutil;
use w1giv_core::stations::new_qso_problems;
use w1giv_core::wsjtx::guards::TxRow;
use w1giv_core::wsjtx::logged;
use w1giv_core::wsjtx::psk_upload::Spot;
use w1giv_core::wsjtx::text::{self, bare, is_final, split_ws};
use w1giv_core::wsjtx::types::{Decode, Level, Logged};
use w1giv_core::wsjtx::{Parsed, decodes, link};

/// What the log's thread writes.
pub enum Keep {
    Tx(Box<TxRow>),
    /// The last one.
    Stop,
}

/// The state the drive per band is kept in.
const DRIVE: &str = "wsjtx.drive";

/// How long a grid a station sent is taken to still hold.
const GRID_KNOWN_MS: i64 = w1giv_core::wsjtx::decodes::GRID_KNOWN_MS as i64;

/// What `logAdif` answers for one record.
#[derive(Debug, Clone, Default)]
pub struct Logged1 {
    pub id: Option<i64>,
    pub error: Option<String>,
}

#[allow(clippy::cast_possible_truncation)]
fn whole(ms: f64) -> i64 {
    ms as i64
}

impl Hub {
    /// From state `wsjtx.drive`: the transmit drive each band was left at.
    pub(super) fn restore_drive(&self) {
        if let Ok(Some(s)) = super::state_get(&self.app, DRIVE) {
            lk(&self.inner).audio.restore(&s);
        }
    }

    /// Written after a transmission, when it changed. `kept`: what is stored.
    fn keep_drive(&self, kept: &mut String) {
        let now = lk(&self.inner).audio.stored();
        if now != *kept && super::state_set(&self.app, DRIVE, &now).is_ok() {
            *kept = now;
        }
    }

    pub(super) fn log_loop(&self, queue: Receiver<Keep>) {
        let mut drive = lk(&self.inner).audio.stored();
        loop {
            match queue.recv_timeout(Duration::from_millis(100)) {
                Ok(Keep::Tx(r)) => {
                    guarded("keeping a transmission", || self.keep_tx(*r));
                    guarded("keeping the drive", || self.keep_drive(&mut drive));
                }
                Ok(Keep::Stop) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn keep_tx(&self, r: TxRow) {
        record::record_tx(
            &self.app,
            record::Tx {
                start: r.start,
                end: r.end,
                band: r.band,
                freq: r.freq,
                mode: r.mode,
                msg: r.msg,
                watts: r.watts,
                fwd: r.fwd,
                swr: r.swr,
                swr_peak: r.swr_peak,
                alc: r.alc,
            },
        );
    }

    /// What a fresh decode leaves in the log, and for PSK Reporter.
    pub(super) fn keep(&self, h: Heard) {
        let app = &self.app;
        record::record_message(
            app,
            record::Message {
                at: h.at,
                band: h.band.clone(),
                dial: h.dial,
                df: h.df,
                mode: h.mode.clone(),
                snr: h.snr,
                message: h.message,
                call: h.call.clone(),
            },
        );
        let Some(call) = h.call.filter(|c| !c.is_empty()) else {
            return;
        };
        record::record_rx(
            app,
            record::Rx {
                at: h.at,
                band: h.band.clone(),
                freq: h.dial + h.df,
                mode: h.mode.clone(),
                call: call.clone(),
                grid: h.grid.clone(),
                snr: h.snr,
                dt: h.dt,
            },
        );
        if h.dial != 0.0 && lk(&self.inner).env.psk_on {
            self.report_decode(&Spot {
                call,
                grid: h.grid,
                hz: h.dial + h.df,
                snr: h.snr,
                mode: h.mode,
                at: h.at,
                band: h.band,
            });
        }
    }

    /// The power the watcher shows, and who has the radio.
    pub(super) fn radio_facts(&self) -> RadioFacts {
        let rid = lk(&self.inner).env.active;
        let Some(rid) = rid else {
            return RadioFacts::default();
        };
        let st = lk(&self.app.radio.watchers).get(&rid).map(|w| w.state());
        RadioFacts {
            watts: st
                .filter(|s| s["status"] == "online")
                .and_then(|s| s["power"].as_f64()),
            holder: self.app.radio.holder(rid),
            #[allow(clippy::cast_precision_loss)]
            freed_at: self.app.radio.leases.freed_at(rid).map(|t| t as f64),
        }
    }

    /// What a decode needs of the log.
    pub(super) fn facts(&self, decode: &Decode, me: String, band: String, changed: bool) -> Facts {
        let app = &self.app;
        let now = whole(self.now());
        let call = text::parse_message(&decode.message, &me)
            .call
            .map(|c| bare(&c))
            .filter(|c| !c.is_empty());
        let conn = app.db.ready();
        let marks = conn
            .as_ref()
            .and_then(|c| crate::spots::refresh(app, c, changed))
            .map(|m| m.0);
        let cty = match &conn {
            Some(c) => app.cty(c),
            None => Arc::new(w1giv_core::dxcc::Cty::fallback()),
        };
        let recent_grid = call.as_deref().and_then(|c| {
            with_log(app, now, |cx| messages::recent_grid(cx, c, GRID_KNOWN_MS))
                .ok()
                .flatten()
        });
        let pota = call.as_deref().is_some_and(|c| self.pota_active(c));
        Facts {
            unread: marks.is_none(),
            marks: marks.unwrap_or_default(),
            cty,
            me,
            band,
            recent_grid,
            pota,
        }
    }

    fn pota_active(&self, call: &str) -> bool {
        let base = w1giv_core::spots::split_call(call).0;
        if crate::owns::owns(&self.app, "spots") {
            crate::spots::current(&self.app).iter().any(|s| {
                let v = s.obj().value();
                v["source"] == "pota"
                    && v["call"]
                        .as_str()
                        .is_some_and(|c| w1giv_core::spots::split_call(c).0 == base)
            })
        } else {
            lk(&self.pota).contains(&base)
        }
    }

    /// The spots are the TypeScript server's: ask it who is activating.
    fn fetch_pota(&self) {
        let app = self.app.clone();
        let url = format!(
            "{}/api/spots?source=pota&limit=500",
            app.proxy.base().trim_end_matches('/')
        );
        let got: Option<serde_json::Value> = self.rt.block_on(async {
            let r = app
                .http()
                .get(url)
                .timeout(super::env_ms(&app, "W1GIV_POTA_TIMEOUT_MS", 5000.0, 10.0))
                .send()
                .await
                .ok()?;
            r.status().is_success().then_some(())?;
            r.json().await.ok()
        });
        let Some(list) = got.as_ref().and_then(serde_json::Value::as_array) else {
            return;
        };
        *lk(&self.pota) = list
            .iter()
            .filter(|s| s["source"] == "pota")
            .filter_map(|s| s["call"].as_str())
            .map(|c| w1giv_core::spots::split_call(c).0)
            .collect();
    }

    // ── what WSJT-X logged ────────────────────────────────────────────────────────────────────────────────────────

    /// A logged QSO from somebody who is no instance yet: it is logged, and they are not listed. False: an instance's,
    /// to go the usual way. True: dealt with, or not to be heard at all.
    pub(super) fn adif_from_stranger(&self, m: &Parsed, from: SocketAddr) -> bool {
        let Parsed::Adif { id, adif } = m else {
            return false;
        };
        let born = self.with(|i, cx, _| {
            if id.is_empty() || !link::readable_id(id) {
                return Err(true);
            }
            i.evict(cx.now);
            let address = from.ip().to_string();
            if i.pins.get(id.as_str()).is_some_and(|p| p.0 != address) {
                return Err(true);
            }
            if i.find(id).is_some() {
                return Err(false);
            }
            Ok(i.add_unlisted(id, &address, from.port(), cx.now))
        });
        match born {
            Ok(born) => {
                self.log_adif(born, adif, false);
                lk(&self.inner).sweep();
                true
            }
            Err(done) => done,
        }
    }

    /// Put a QSO WSJT-X logged into the main log, with the active rig when WSJT-X did not say. `by_hand`: the operator
    /// logs it from the saved messages, so it is not held for a station the server never heard.
    pub fn log_adif(&self, born: u64, adif: &str, by_hand: bool) -> Vec<Logged1> {
        let _one = lk(&self.logging);
        let at = self.now();
        let mut out = vec![];
        // a packet holds one contact; each one more is a write of its own on the thread that hears WSJT-X
        for rec in parse_adif_str(adif)
            .records
            .into_iter()
            .take(link::MAX_LOGGED)
        {
            if !by_hand {
                if rec.get("CALL").is_none_or(|c| jsutil::trim(c).is_empty()) {
                    continue;
                }
                let mut i = lk(&self.inner);
                if !Inner::one_more(&mut i.taken, 60_000.0, link::MAX_LOGGED_MINUTE, at) {
                    if let Some(k) = i.by_born(born) {
                        let text = "Too many contacts arrived from WSJT-X in one minute: the rest were not taken. Import its log file if they are yours.";
                        i.note(k, at, text, Some(Level::Bad));
                    }
                    break;
                }
            }
            out.push(self.log_one(born, rec, at, by_hand));
        }
        let mut i = lk(&self.inner);
        if let Some(k) = i.by_born(born) {
            logged::trim_logged(&mut i.slots[k].inst);
        }
        out
    }

    fn log_one(&self, born: u64, mut rec: AdifRecord, at: f64, by_hand: bool) -> Logged1 {
        let app = &self.app;
        let now = whole(self.now());
        let field = |rec: &AdifRecord, k: &str| rec.get(k).cloned().unwrap_or_default();
        let call = rec.get("CALL").cloned().unwrap_or_else(|| "?".into());
        let band = field(&rec, "BAND");
        let mode = field(&rec, "MODE");
        let looked = {
            let mut i = lk(&self.inner);
            let Some(k) = i.by_born(born) else {
                return Logged1::default();
            };
            let again = (!by_hand)
                .then(|| logged::logged_again(&i.slots[k].inst, &call, &band, &mode, at))
                .flatten();
            match again {
                Some(id) => {
                    let text = format!(
                        "{call} is already in the log from a few minutes ago, so it was not logged twice."
                    );
                    i.note(k, at, text, None);
                    Err(id)
                }
                None => {
                    let inst = &i.slots[k].inst;
                    let hold = (!by_hand).then(|| logged::unheard(inst, &rec)).flatten();
                    let want73 = !by_hand && hold.is_none() && logged::wants73(inst, &call, &band);
                    Ok((
                        inst.id.clone(),
                        hold,
                        want73,
                        i.env.rig.clone(),
                        i.env.active,
                    ))
                }
            }
        };
        let (instance, hold, want73, rig, rid) = match looked {
            Ok(x) => x,
            Err(id) => {
                return Logged1 {
                    id: Some(id),
                    error: None,
                };
            }
        };
        if by_hand {
            kept::drop_await(app, now, &call, &band);
        }
        if field(&rec, "MY_RIG").is_empty() && rid.is_some() {
            let name = if rig.model.is_empty() {
                rig.name
            } else {
                rig.model
            };
            if !name.is_empty() {
                rec.insert("MY_RIG".into(), name);
            }
        }
        // what actually went out to this station, else what the radio is set to, when that reading is fresh
        let measured = with_log(app, now, |cx| Ok(pending::tx_power_used(cx, &rec)))
            .ok()
            .flatten();
        if let Some(w) = measured {
            rec.insert("TX_PWR".into(), pending::watts_text(w));
        } else if field(&rec, "TX_PWR").is_empty()
            && let Some(w) = rid.and_then(|r| self.fresh_power(r))
        {
            rec.insert("TX_PWR".into(), pending::watts_text(w));
        }
        pending::stamp(app, now, &mut rec);
        let fits = app.stations().is_some_and(|s| {
            new_qso_problems(&s, std::slice::from_ref(&rec), app.tz().as_deref()).is_empty()
        });
        let held = if want73 && fits {
            let held = kept::await_73(app, now, &rec, &instance);
            if held.kept.is_none() {
                self.note_born(
                    born,
                    format!("{call} is not logged yet: waiting for their 73."),
                    None,
                );
                return Logged1 {
                    id: held.id,
                    error: held.error,
                };
            }
            held
        } else {
            pending::log_or_hold(app, now, &rec, &instance, hold.as_deref(), "unheard")
        };
        if held.kept.is_some()
            && let Some(why) = &held.error
        {
            self.note_born(born, why.clone(), Some(Level::Bad));
        }
        if held.created {
            self.kick();
        }
        {
            let mut i = lk(&self.inner);
            if let Some(k) = i.by_born(born) {
                logged::add_logged(
                    &mut i.slots[k].inst,
                    Logged {
                        at,
                        call,
                        band: field(&rec, "BAND"),
                        mode: field(&rec, "MODE"),
                        id: held.id,
                        error: held.error.clone(),
                        pending: held.pending,
                    },
                );
            }
            if held.id.is_some() {
                i.log_changed = true;
            }
        }
        Logged1 {
            id: held.id,
            error: held.error,
        }
    }

    /// The watcher's power reading, when the radio is online and it is under two minutes old.
    fn fresh_power(&self, rid: i64) -> Option<f64> {
        let st = lk(&self.app.radio.watchers).get(&rid)?.state();
        if st["status"] != "online" {
            return None;
        }
        let at = w1giv_core::adif::iso_ms(st["at"].as_str()?)?;
        let real = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        (i64::try_from(real).ok()? - at < 120_000).then(|| st["power"].as_f64())?
    }

    pub(super) fn note_born(&self, born: u64, text: String, level: Option<Level>) {
        let now = self.now();
        let mut i = lk(&self.inner);
        if let Some(k) = i.by_born(born) {
            i.note(k, now, text, level);
        }
    }

    /// Tell whoever sends the log to the services that there is something new.
    pub(super) fn kick(&self) {
        let app = self.app.clone();
        if crate::owns::owns(&app, "services") {
            let _inside = self.rt.enter();
            crate::services::job::kick_uploads(&app, None);
        } else if let Some(token) = app
            .settings
            .var("W1GIV_INTERNAL_TOKEN")
            .filter(|t| !t.is_empty())
            .map(str::to_string)
        {
            self.rt
                .spawn(async move { app.proxy.kick_uploads(&token).await });
        }
    }

    /// Their 73 to us: a contact that waited for it is logged. A busy log: it stays on the page's list.
    pub(super) fn got73(&self, born: u64, decode: &Decode, facts: &Facts) {
        if !decodes::fresh(decode) || decode.low_confidence || facts.band.is_empty() {
            return;
        }
        let p = text::parse_message(&decode.message, &facts.me);
        let Some(call) = p.call.filter(|c| !c.is_empty()) else {
            return;
        };
        let up = decode.message.trim().to_uppercase();
        if !p.to_me || !split_ws(&up).last().is_some_and(|w| is_final(w)) {
            return;
        }
        let _one = lk(&self.logging);
        let at = self.now();
        let done = kept::got_73(&self.app, whole(at), &call, &facts.band);
        if done.is_empty() {
            return;
        }
        {
            let mut i = lk(&self.inner);
            if let Some(k) = i.by_born(born) {
                for (mode, id) in done {
                    logged::add_logged(
                        &mut i.slots[k].inst,
                        Logged {
                            at,
                            call: call.clone(),
                            band: facts.band.to_lowercase(),
                            mode,
                            id,
                            error: None,
                            pending: None,
                        },
                    );
                }
                logged::trim_logged(&mut i.slots[k].inst);
            }
            i.log_changed = true;
        }
        self.kick();
    }

    /// The QSOs the log could not take, now and after a restart.
    pub fn retry_kept(&self) {
        let app = &self.app;
        if !unlogged::waiting(app, &app.db.path) {
            return;
        }
        let _one = lk(&self.logging);
        let stored = kept::retry_kept(app, whole(self.now()), |instance, call, band| {
            let i = lk(&self.inner);
            i.find(instance)
                .is_some_and(|k| logged::signed_off(&i.slots[k].inst, call, band))
        });
        let mut kick = false;
        for s in stored {
            kick |= s.held.created;
            let now = self.now();
            let mut i = lk(&self.inner);
            i.log_changed = true;
            let Some(k) = i.find(&s.instance) else {
                continue;
            };
            let listed = if s.call.is_empty() { "?" } else { &s.call };
            if let Some(l) = i.slots[k]
                .inst
                .logged
                .iter_mut()
                .find(|x| x.id.is_none() && x.call == listed && x.pending.is_none())
            {
                l.id = s.held.id;
                l.error.clone_from(&s.held.error);
                l.pending = s.held.pending;
            }
            let who = if s.call.is_empty() {
                "a station"
            } else {
                &s.call
            };
            let text = match s.held.id {
                Some(_) => format!("Your QSO with {who} is in the log now."),
                None => format!(
                    "Your QSO with {who} is waiting for review: {}",
                    s.held.error.as_deref().unwrap_or("the log did not take it")
                ),
            };
            i.note(k, now, text, None);
        }
        if kick {
            self.kick();
        }
    }

    // ── the Digital advice ────────────────────────────────────────────────────────────────────────────────────────

    /// The settings, on a thread that waits for nothing but the log and the settings file.
    pub(super) fn env_loop(self: Arc<Self>) {
        let every = super::env_ms(&self.app, "W1GIV_HUB_ENV_MS", 500.0, 10.0);
        let mut last = Instant::now();
        while !self.stopped() {
            std::thread::sleep(Duration::from_millis(20));
            if last.elapsed() >= every {
                last = Instant::now();
                guarded("reading the settings", || self.refresh_env());
            }
        }
    }

    /// What waits to be written and what the advice works out on a clock.
    pub(super) fn digital_loop(self: Arc<Self>) {
        let ms = |k: &str, d: f64| super::env_ms(&self.app, k, d, 10.0);
        let every = [
            ms("W1GIV_RECORD_TICK_MS", 1000.0),
            ms("W1GIV_RETRY_KEPT_MS", 2000.0),
            ms("W1GIV_LOG_FINISHED_MS", 10_000.0),
            ms("W1GIV_SETTLE_MS", 60_000.0),
            ms("W1GIV_POTA_ASK_MS", 15_000.0),
        ];
        let mut last = [Instant::now(); 5];
        let (mut lotw_at, mut lotw_wait) = (Instant::now(), ms("W1GIV_LOTW_FIRST_MS", 90_000.0));
        while !self.stopped() {
            std::thread::sleep(Duration::from_millis(20));
            for n in 0..every.len() {
                if last[n].elapsed() < every[n] {
                    continue;
                }
                last[n] = Instant::now();
                guarded("a clock of the Digital page", || self.digital_tick(n));
            }
            // with the TypeScript server running it fetches the list: once is enough
            if self.app.only && lotw_at.elapsed() >= lotw_wait {
                (lotw_at, lotw_wait) = (Instant::now(), Duration::from_secs(24 * 3600));
                let app = self.app.clone();
                self.rt.spawn(async move {
                    let now = super::clock_ms(&app);
                    if let Err(e) = lotw::refresh(&app, now, lotw::MIN_USERS).await {
                        eprintln!("digital: the LoTW users list: {e}");
                    }
                });
            }
        }
    }

    fn digital_tick(&self, n: usize) {
        let app = &self.app;
        match n {
            0 => record::tick(app),
            1 => self.retry_kept(),
            2 => self.log_finished(),
            3 => {
                let view = self.view(None);
                let inst = view.instance.as_ref();
                if let Err(e) = with_log(app, whole(self.now()), |cx| advice::settle_now(cx, inst))
                {
                    eprintln!("digital: {e}");
                }
            }
            _ => {
                if !crate::owns::owns(app, "spots") && !lk(&self.inner).slots.is_empty() {
                    self.fetch_pota();
                }
            }
        }
    }

    /// A contact they finished that WSJT-X never logged.
    fn log_finished(&self) {
        let app = &self.app;
        let view = self.view(None);
        let born = {
            let i = lk(&self.inner);
            i.pick(None).map(|k| i.slots[k].inst.born)
        };
        let Some(born) = born else { return };
        let done = with_log(app, whole(self.now()), |cx| {
            Ok(advice::log_finished(cx, view.instance.as_ref(), |adif| {
                self.taken(born, adif)
            }))
        });
        match done {
            Ok(r) => {
                for f in r.done {
                    self.note_born(born, f.note, None);
                }
                if let Some(e) = r.failed {
                    eprintln!("digital: {e}");
                }
            }
            Err(e) => eprintln!("digital: {e}"),
        }
    }

    pub(super) fn taken(&self, born: u64, adif: &str) -> Option<strip::Taken> {
        self.log_adif(born, adif, true)
            .into_iter()
            .next()
            .map(|l| strip::Taken {
                id: l.id,
                error: l.error,
            })
    }
}
