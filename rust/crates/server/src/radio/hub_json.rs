//! What is shown: `hub.json()` for the page, and the plain values the Digital advice reads ([`View`]).

use super::hub::Hub;
use super::hub_app::iso;
use super::hub_state::{Ctx, Inner};
use super::rig_lease::lk;
use crate::digital::view::{self, View};
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::jsutil::Num;
use w1giv_core::wsjtx::cq::CALLED_MS;
use w1giv_core::wsjtx::link::STALE_MS;
use w1giv_core::wsjtx::slot::band_of;
use w1giv_core::wsjtx::status::{first_tries, swr_limits, tries_limit};
use w1giv_core::wsjtx::types::{DecodeOut, Instance, Level, Meter, Notice};
use w1giv_core::wsjtx::{decodes, spot};

#[allow(clippy::cast_possible_truncation)]
fn whole(ms: f64) -> i64 {
    ms as i64
}

fn num(x: Option<f64>) -> Value {
    x.map_or(Value::Null, |x| json!(Num(x)))
}

fn level(l: Option<Level>) -> Option<&'static str> {
    l.map(|l| match l {
        Level::Warn => "warn",
        Level::Bad => "bad",
    })
}

fn notice(n: &Notice) -> Value {
    let mut m = Map::new();
    m.insert("at".into(), json!(iso(n.at)));
    m.insert("text".into(), json!(n.text));
    if let Some(l) = level(n.level) {
        m.insert("level".into(), json!(l));
    }
    Value::Object(m)
}

fn meter(x: &Meter) -> Value {
    let samples: Vec<Value> = x
        .samples
        .iter()
        .map(|s| {
            let mut m = Map::new();
            m.insert("t".into(), json!(Num(s.t)));
            if let Some(a) = s.alc {
                m.insert("alc".into(), json!(Num(a)));
            }
            if let Some(f) = s.fwd {
                m.insert("fwd".into(), json!(Num(f)));
            }
            Value::Object(m)
        })
        .collect();
    let mut m = Map::new();
    m.insert("at".into(), json!(iso(x.at)));
    m.insert("swr".into(), num(x.swr));
    m.insert("peakSwr".into(), num(x.peak_swr));
    m.insert("fwd".into(), num(x.fwd));
    m.insert("alc".into(), num(x.alc));
    m.insert("band".into(), json!(x.band));
    let read = !x.samples.is_empty();
    m.insert("samples".into(), Value::Array(samples));
    if read {
        m.insert("setW".into(), num(x.set_w));
    }
    Value::Object(m)
}

/// Everything about one instance but the names of its calls.
/// A call heard, with the square it sent last.
type Heard = (String, Option<String>);

fn instance(i: &Instance, since: f64, now: f64, no_audio: Option<f64>) -> (Value, Vec<Heard>) {
    let band = i.status.as_ref().map(|s| band_of(s.dial_hz));
    #[allow(clippy::cast_precision_loss)]
    let new: Vec<Value> = i
        .decodes
        .iter()
        .filter(|d| d.seq as f64 > since)
        .map(DecodeOut::to_json)
        .collect();
    let last = i.decodes.len().saturating_sub(200);
    let mut calls: Vec<String> = vec![];
    for c in i.decodes[last..].iter().filter_map(|d| d.call.as_ref()) {
        if !c.is_empty() && !calls.contains(c) {
            calls.push(c.clone());
        }
    }
    // the square each one sent last
    let calls: Vec<Heard> = calls
        .into_iter()
        .map(|c| {
            let grid = i.decodes[last..]
                .iter()
                .rev()
                .filter(|d| d.call.as_ref() == Some(&c))
                .find_map(|d| d.grid.clone());
            (c, grid)
        })
        .collect();
    let callers: Vec<Value> = decodes::callers(i, band.as_deref(), now)
        .into_iter()
        .filter(|c| now - c.at < CALLED_MS)
        .map(|c| {
            json!({ "call": c.call, "at": iso(c.at), "utc": c.utc, "snr": c.snr, "message": c.message })
        })
        .collect();
    let logged: Vec<Value> = i
        .logged
        .iter()
        .map(|l| {
            let mut m = Map::new();
            m.insert("at".into(), json!(iso(l.at)));
            m.insert("call".into(), json!(l.call));
            m.insert("band".into(), json!(l.band));
            m.insert("mode".into(), json!(l.mode));
            m.insert("id".into(), json!(l.id));
            if let Some(e) = &l.error {
                m.insert("error".into(), json!(e));
            }
            if let Some(p) = l.pending {
                m.insert("pending".into(), json!(p));
            }
            Value::Object(m)
        })
        .collect();
    let sent: Vec<Value> = i
        .sent
        .iter()
        .map(|s| json!({ "utc": s.utc, "message": s.message, "df": s.df, "at": iso(s.at) }))
        .collect();
    let run = i.run.as_ref().map(|r| json!({ "since": iso(r.since) }));
    let asked = i
        .asked
        .as_ref()
        .map(|a| json!({ "cq": a.cq, "call": a.call, "at": iso(a.at) }));
    let queued = i
        .queued
        .as_ref()
        .map(|q| json!({ "call": q.call, "at": iso(q.at), "busyWith": q.told }));
    let tries = i.tries.as_ref().filter(|t| !t.key.is_empty()).map(|t| {
        json!({ "call": t.key.split('|').next().unwrap_or(""), "n": t.n, "stopped": t.stopped })
    });
    let online = now - i.last_seen < STALE_MS;
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.into(), v);
    };
    put("id", json!(i.id));
    put("address", json!(i.address));
    put("version", json!(i.version));
    put("lastSeen", json!(iso(i.last_seen)));
    put("online", json!(online));
    put(
        "status",
        serde_json::to_value(&i.status).unwrap_or(Value::Null),
    );
    put("band", json!(band));
    put("periodS", num(i.status.as_ref().map(|s| s.period_s())));
    put("decodes", Value::Array(new));
    put("firstSeq", json!(i.decodes.first().map(|d| d.seq)));
    put("who", Value::Null);
    put(
        "lastSeq",
        i.decodes
            .last()
            .map_or_else(|| json!(Num(since)), |d| json!(d.seq)),
    );
    put("logged", Value::Array(logged));
    put("callers", Value::Array(callers));
    put("run", run.unwrap_or(Value::Null));
    put("asked", asked.unwrap_or(Value::Null));
    put("queued", queued.unwrap_or(Value::Null));
    put("tries", tries.unwrap_or(Value::Null));
    put("notice", i.notice.as_ref().map_or(Value::Null, notice));
    put(
        "notices",
        Value::Array(i.notices.iter().map(notice).collect()),
    );
    put("sent", Value::Array(sent));
    put(
        "bandSince",
        i.band_since.map_or(Value::Null, |t| json!(iso(t))),
    );
    put("meter", i.meter.as_ref().map_or(Value::Null, meter));
    put("stalledS", num(decodes::stalled_s(i, now)));
    put("noAudioS", num(no_audio));
    (Value::Object(m), calls)
}

impl Hub {
    /// `hub.json(since)`. Blocking (the log is read).
    pub fn json(self: &Arc<Self>, since: f64) -> Value {
        let app = &self.app;
        let now = self.now();
        let no_audio = app.radio.audio.stopped_s(whole(now));
        let conn = app.db.ready();
        let state = |k: &str| conn.as_ref().and_then(|c| crate::db::get_state(c, k));
        let tries = state("wsjtx.tries");
        let limit = tries_limit(tries.as_deref());
        let first = first_tries(state("wsjtx.tries.first").as_deref(), tries.as_deref());
        let swr = swr_limits(state("wsjtx.swr").as_deref());
        // the lock only for the copy
        let (mut instances, mut calls, listening, audio, restart, start, boost, heard) = {
            let cx = Ctx::new(app);
            let i = lk(&self.inner);
            let mut listed = i.listed();
            listed.sort_by(|&a, &b| {
                whole(i.slots[b].inst.last_seen).cmp(&whole(i.slots[a].inst.last_seen))
            });
            let (instances, calls): (Vec<Value>, Vec<Vec<Heard>>) = listed
                .iter()
                .map(|&k| instance(&i.slots[k].inst, since, cx.now, no_audio))
                .unzip();
            (
                instances,
                calls,
                i.listening.clone(),
                audio_json(&i, cx.now),
                asked_json(&i.restart_rig),
                asked_json(&i.start_wsjtx),
                boost_json(&i),
                i.last_heard.clone(),
            )
        };
        for (inst, calls) in instances.iter_mut().zip(calls.drain(..)) {
            let mut who = Map::new();
            for (c, grid) in calls {
                if let Some(w) = self.who_for(&c) {
                    let w = w.heard_in(grid.as_deref());
                    who.insert(c, serde_json::to_value(&w).unwrap_or(Value::Null));
                }
            }
            inst["who"] = Value::Object(who);
        }
        let last_heard = instances.is_empty().then(|| {
            let q: Option<String> = conn.as_ref().and_then(|c| {
                c.query_row(
                    "SELECT MAX(created_at) AS t FROM qsos WHERE source = 'wsjtx'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten()
                .flatten()
            });
            [heard, q]
                .into_iter()
                .flatten()
                .filter(|x| !x.is_empty())
                .max()
        });
        let advertise = app
            .settings
            .effective("W1GIV_WSJTX_ADVERTISE")
            .filter(|s| !s.is_empty());
        let mut m = Map::new();
        let mut put = |k: &str, v: Value| {
            m.insert(k.into(), v);
        };
        put("boot", json!(self.boot));
        put(
            "listening",
            json!({ "port": listening.port, "error": listening.error, "advertise": advertise }),
        );
        put("instances", Value::Array(instances));
        put("lastHeard", json!(last_heard.flatten()));
        put("triesLimit", json!(limit));
        put("firstTries", json!(first));
        put(
            "swr",
            json!({ "warn": Num(swr.warn), "stop": Num(swr.stop) }),
        );
        put("audio", audio);
        put("restartRig", restart);
        put("startWsjtx", start);
        put("boost", boost);
        // only on a full fetch and once a minute after, to keep the 0.5 s polls small
        let due = {
            let mut i = lk(&self.inner);
            let due = since == 0.0 || now - i.awards_sent > 60_000.0;
            if due {
                i.awards_sent = now;
            }
            due
        };
        if due {
            put("awards", self.awards());
        }
        Value::Object(m)
    }

    /// One minute old at most.
    fn awards(&self) -> Value {
        if let Some((at, v)) = &lk(&self.inner).awards
            && at.elapsed() < Duration::from_secs(60)
        {
            return v.clone();
        }
        match crate::routes::awards::live_sets(&self.app) {
            Some(v) => {
                lk(&self.inner).awards = Some((Instant::now(), v.clone()));
                v
            }
            None => Value::Null,
        }
    }

    /// What the advice reads of the link: `id`, else the one heard from last. Blocking (the radio's watcher).
    pub fn view(&self, id: Option<&str>) -> View {
        let app = &self.app;
        let rig = lk(&self.inner).env.active.map(|rid| {
            let st = super::rig_watch::watcher(app, rid).state();
            view::Rig {
                online: st["status"] == "online",
                power: st["power"].as_f64(),
                freq: st["freq"].as_f64(),
            }
        });
        let cx = Ctx::new(app);
        let i = lk(&self.inner);
        let picked = i.pick(id);
        let newest = i.pick(None);
        let quiet = picked.map(|k| {
            Value::Array(
                spot::quiet_spots(&i.slots[k].inst, cx.now)
                    .iter()
                    .map(|q| json!({ "df": q.df, "text": q.text }))
                    .collect(),
            )
        });
        View {
            instance: picked.map(|k| seen(&i.slots[k].inst)),
            latest: newest
                .filter(|_| newest != picked)
                .map(|k| Box::new(seen(&i.slots[k].inst))),
            held: i.held_reason(&cx, true).is_some(),
            boost_active: i.boost.active.is_some(),
            rig,
            quiet: quiet.unwrap_or_else(|| json!([])),
        }
    }
}

fn audio_json(i: &Inner, now: f64) -> Value {
    let a = &i.audio;
    let mut m = Map::new();
    m.insert("volume".into(), num(a.volume));
    m.insert("at".into(), json!(a.at.map(iso)));
    m.insert("changedAt".into(), json!(a.changed_at.map(iso)));
    m.insert("from".into(), num(a.from));
    m.insert("reason".into(), json!(a.reason));
    // there once the station app has polled, as in the TypeScript
    if a.at.is_some() {
        m.insert("hold".into(), json!(a.hold));
    }
    m.insert("helper".into(), json!(i.helper_on(now)));
    Value::Object(m)
}

fn asked_json(a: &super::hub_state::Asked) -> Value {
    json!({ "requestedAt": a.requested, "takenAt": a.taken })
}

fn boost_json(i: &Inner) -> Value {
    let active = i
        .boost
        .active
        .as_ref()
        .map(|a| json!({ "call": a.dx, "from": Num(a.from), "to": Num(a.to) }));
    json!({ "on": i.env.boost_on, "active": active })
}

fn seen(i: &Instance) -> view::Instance {
    view::Instance {
        id: i.id.clone(),
        last_seen: iso(i.last_seen),
        status: i.status.as_ref().map(|s| view::Status {
            dial_hz: s.dial_hz,
            mode: s.mode.clone(),
            tx_message: s.tx_message.clone(),
            tx_enabled: s.tx_enabled,
            transmitting: s.transmitting,
            de_call: s.de_call.clone(),
            de_grid: s.de_grid.clone(),
            tr_period: s.tr_period.map(f64::from),
        }),
        decodes: i
            .decodes
            .iter()
            .map(|d| view::Decode {
                seq: i64::try_from(d.seq).unwrap_or(i64::MAX),
                utc: d.utc.clone(),
                at: iso(d.at),
                band: d.band.clone(),
                call: d.call.clone(),
                grid: d.grid.clone(),
                message: d.d.message.clone(),
                snr: i64::from(d.d.snr),
                cq: d.cq,
                to_me: d.to_me,
                low_confidence: d.d.low_confidence,
                is_new: d.d.is_new,
                off_air: d.d.off_air,
                dupe: d.dupe,
                moved: d.moved,
                no_grid: d.no_grid,
                not_for_me: d.not_for_me.clone(),
            })
            .collect(),
        logged: i
            .logged
            .iter()
            .map(|l| view::Logged {
                at: iso(l.at),
                call: l.call.clone(),
                band: l.band.clone(),
            })
            .collect(),
        band_since: i.band_since.map(iso),
        notices: i
            .notices
            .iter()
            .map(|n| view::Notice {
                at: iso(n.at),
                text: n.text.clone(),
                level: level(n.level).map(str::to_string),
            })
            .collect(),
        asked: i.asked.as_ref().map(|a| view::Asked {
            cq: a.cq,
            call: a.call.clone(),
            at: a.at,
        }),
        wait: i.wait.as_ref().map(|w| view::Wait {
            dx: w.dx.clone(),
            until: whole(w.until),
            replied: w.replied,
        }),
        tries: i.tries.as_ref().map(|t| view::Tries {
            key: t.key.clone(),
            n: i64::from(t.n),
        }),
        tx_acc: i.tx_acc.as_ref().map(|t| view::TxAcc {
            start: whole(t.start),
            band: t.band.clone(),
            freq: t.freq,
            mode: t.mode.clone(),
            msg: t.msg.clone(),
        }),
        meter: i.meter.as_ref().map(|m| view::Meter {
            band: Some(m.band.clone()),
            peak_swr: m.peak_swr,
        }),
        addressed: i
            .addressed
            .values()
            .map(|c| view::Caller {
                call: c.call.clone(),
                band: c.band.clone(),
                at: whole(c.at),
                message: c.message.clone(),
            })
            .collect(),
        watch_since: i.watch_since.map(whole),
    }
}
