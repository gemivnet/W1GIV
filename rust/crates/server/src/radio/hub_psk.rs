//! Reporting what WSJT-X decodes to PSK Reporter (`src/features/pskupload.ts`): off until the operator turns it on.
//! The packets are [`w1giv_core::wsjtx::psk_upload`]'s; a thread of its own sends them, so a slow name server holds
//! nothing else up.

use super::hub::Hub;
use super::rig_lease::lk;
use serde_json::{Value, json};
use std::net::UdpSocket;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use w1giv_core::wsjtx::psk_upload::{self, PSK_HOST, PSK_PORT, Receiver, Spot};

const STATE: &str = "psk.upload";

fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// The observation domain: one random number per run.
#[allow(clippy::cast_possible_truncation)]
pub fn domain() -> u32 {
    random() as u32
}

/// Unset: a log that already had QSOs uploaded by default before the switch, and keeps doing so.
pub(super) fn settle(hub: &Hub) {
    let app = &hub.app;
    let Ok(state) = super::state_get(app, STATE) else {
        return;
    };
    let has = app.db.ready().and_then(|c| {
        c.query_row("SELECT EXISTS (SELECT 1 FROM qsos)", [], |r| {
            r.get::<_, i64>(0)
        })
        .ok()
    });
    let Some(has) = has else { return };
    if let Some(v) = psk_upload::settle_default(state.as_deref(), has == 1)
        && super::state_set(app, STATE, v).is_ok()
    {
        lk(&hub.inner).env.psk_on = v == "on";
    }
}

impl Hub {
    pub(super) fn report_decode(&self, s: &Spot) {
        let now = self.now();
        let (_, full) = {
            let mut u = lk(&self.psk);
            // asked under the queue's lock: switched off, the queue is emptied after this
            if !lk(&self.inner).env.psk_on {
                return;
            }
            u.add(s, now)
        };
        if full {
            self.psk_full.store(true, Ordering::SeqCst);
        }
    }

    /// The first instance that says who and where it is. Nothing goes out in the name of somebody the log has no live
    /// station for, nor while two computers send as WSJT-X.
    fn receiver(&self) -> Option<Receiver> {
        let base = |c: &str| w1giv_core::spots::split_call(&c.to_uppercase()).0;
        let mine = self.app.stations().and_then(|s| {
            w1giv_core::stations::live_station(&s, &self.app.today()).map(|x| base(&x.callsign))
        });
        let i = lk(&self.inner);
        if i.crowded(self.now()) {
            return None;
        }
        let antenna = i.env.rig.antenna.clone().filter(|a| !a.is_empty());
        i.listed().into_iter().find_map(|k| {
            let s = i.slots[k].inst.status.as_ref()?;
            (!s.de_call.is_empty()
                && !s.de_grid.is_empty()
                && mine.as_ref().is_none_or(|m| *m == base(&s.de_call)))
            .then(|| Receiver {
                call: s.de_call.clone(),
                grid: s.de_grid.clone(),
                software: format!("W1GIV {} (WSJT-X decodes)", self.app.version),
                antenna: antenna.clone(),
            })
        })
    }

    /// Send one datagram of what waits.
    fn flush_psk(&self) {
        // nothing leaves unless the switch reads on now; a read that fails keeps the reports for later
        match super::state_get(&self.app, STATE) {
            Ok(Some(v)) if v == "on" => {}
            Ok(_) => return lk(&self.psk).queue.clear(),
            Err(_) => return,
        }
        let rx = self.receiver();
        let now = self.now();
        let Some(batch) = lk(&self.psk).flush(rx.as_ref(), now) else {
            return;
        };
        let sent = match &batch.bytes {
            Some(b) => self.send_psk(b),
            None => Err("the report does not fit a datagram".into()),
        };
        let mut u = lk(&self.psk);
        match sent {
            Ok(()) => u.sent_ok(&batch),
            Err(e) => u.failed(batch, e),
        }
    }

    /// One socket, so every datagram has the same source port (the spec asks for that). W1GIV_PSK_UPLOAD points the
    /// tests at a stand-in.
    fn send_psk(&self, bytes: &[u8]) -> Result<(), String> {
        let to = self
            .app
            .settings
            .var("W1GIV_PSK_UPLOAD")
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("{PSK_HOST}:{PSK_PORT}"), str::to_string);
        let mut sock = lk(&self.psk_sock);
        if sock.is_none() {
            *sock = Some(UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?);
        }
        let s = sock.as_ref().ok_or("no socket")?;
        s.send_to(bytes, to.as_str())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// `GET /api/psk/upload`.
    pub(super) fn psk_status(&self) -> Value {
        let on = super::state_get(&self.app, STATE).ok().flatten().as_deref() == Some("on");
        let u = lk(&self.psk);
        json!({
            "on": on,
            "queued": u.queue.len(),
            "sent": u.sent,
            "lastSentAt": u.last_sent_at.map(super::hub_app::iso),
            "lastError": u.last_error,
        })
    }

    /// `POST /api/psk/upload`.
    pub(super) fn psk_set(&self, on: bool) -> Result<Value, super::Fail> {
        super::state_set(&self.app, STATE, if on { "on" } else { "off" })?;
        {
            let set = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
            let mut i = lk(&self.inner);
            i.psk_set = set;
            i.env.psk_on = on;
        }
        if !on {
            lk(&self.psk).queue.clear();
        }
        Ok(self.psk_status())
    }
}

/// Every 5 minutes plus a random part, so stations do not all send on the same second; sooner when a datagram is full.
pub(super) fn run(hub: &Hub) {
    let next = || {
        let every = super::env_ms(&hub.app, "W1GIV_PSK_UPLOAD_MS", 0.0, 0.0);
        if !every.is_zero() {
            return every;
        }
        #[allow(clippy::cast_precision_loss)]
        let part = (random() % 1_000_000) as f64 / 1e6;
        Duration::from_millis(psk_upload::next_delay(part) as u64)
    };
    let (mut since, mut wait) = (Instant::now(), next());
    while !hub.stopped() {
        std::thread::sleep(Duration::from_millis(50));
        let due = since.elapsed() >= wait;
        if due || hub.psk_full.swap(false, Ordering::SeqCst) {
            super::hub::guarded("the PSK Reporter upload", || hub.flush_psk());
        }
        if due {
            (since, wait) = (Instant::now(), next());
        }
    }
}
