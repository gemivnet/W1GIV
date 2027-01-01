//! Advice for the Digital page (`digital/index.ts`): who can hear us, who to call, how the last try went, the contact
//! under way, which band. Read-only, but for logging a contact by hand: nothing here transmits.

use super::awards::{grid_have, looked_up, why_for, worked_of, worked_on_band};
use super::strip::{Refused, StripIn, Taken, log_by_hand, qso_strip};
use super::view::{Decode, Instance, View};
use super::{
    Ctx, R, bands, chance, forest, hears, lock, lotw, messages, pending, power, record, tries,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use w1giv_core::digital::chance::{Chance, Facts};
use w1giv_core::digital::messages::{What, read};
use w1giv_core::digital::power::PowerAdvice;
use w1giv_core::digital::rank::{
    Candidate, Have, Kind, Odds, TierIn, Why, pick_best, score, tier_of,
};
use w1giv_core::digital::strip::decode_at;
use w1giv_core::digital::tries::Notice;
use w1giv_core::jsutil::{self, Num};

/// A slow answer kept for a while.
#[derive(Clone)]
pub(crate) enum Kept {
    Done,
    Missed(Arc<HashMap<String, (i64, i64)>>),
    Past(Arc<chance::History>),
    Scene(Arc<forest::Scene>),
    Power(Option<PowerAdvice>),
    Json(Value),
}

fn keep(cx: &Ctx, key: String, ms: i64, make: impl FnOnce() -> R<Kept>) -> R<Kept> {
    if let Some((at, v)) = lock(&cx.state().kept).get(&key)
        && cx.now - at < ms
        && cx.now >= *at
    {
        return Ok(v.clone());
    }
    let v = make()?;
    let mut m = lock(&cx.state().kept);
    if m.len() > 50 {
        m.clear();
    }
    m.insert(key, (cx.now, v.clone()));
    Ok(v)
}

fn keep_json(cx: &Ctx, key: String, ms: i64, make: impl FnOnce() -> R<Value>) -> R<Value> {
    Ok(match keep(cx, key, ms, || Ok(Kept::Json(make()?)))? {
        Kept::Json(v) => v,
        _ => Value::Null,
    })
}

/// Forget what was kept (after a contact is logged).
pub fn forget(cx: &Ctx) {
    lock(&cx.state().kept).clear();
}

/// What the page's "Looking for" menu asks a suggestion to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    Award,
    Grid,
    GridBand,
    GridConfirm,
}

/// The `need` of the address.
pub fn only_of(need: &str) -> Vec<Only> {
    need.split(',')
        .filter_map(|x| {
            Some(match x {
                "award" => Only::Award,
                "grid" => Only::Grid,
                "gridband" => Only::GridBand,
                "gridconfirm" => Only::GridConfirm,
                _ => return None,
            })
        })
        .collect()
}

/// New or unconfirmed for an award: what the page's filter of that name lets through.
fn for_award(w: &Why) -> bool {
    !matches!(
        w.kind,
        Kind::Call | Kind::EntityBand | Kind::GridBandConfirm
    ) && !w.weak()
}
/// A grid confirmed on other bands, not this one.
fn band_confirm(w: &Why) -> bool {
    w.kind == Kind::GridBandConfirm && !w.weak()
}

const GAVE_UP_MS: i64 = 20 * 60_000;

/// Judge the tries that have ended. A busy log: the next time.
pub fn settle_now(cx: &Ctx, inst: Option<&Instance>) -> R<()> {
    let status = inst.and_then(|i| i.status.as_ref());
    let active = status
        .filter(|s| s.tx_enabled || s.transmitting)
        .and_then(|s| read(&s.tx_message, "").to);
    let notices: Vec<Notice> = inst
        .map(|i| {
            i.notices
                .iter()
                .map(|n| Notice {
                    at: w1giv_core::adif::iso_ms(&n.at),
                    text: n.text.clone(),
                    bad: n.level.as_deref() == Some("bad"),
                })
                .collect()
        })
        .unwrap_or_default();
    let me = cx.call_of(inst);
    let run = || {
        tries::settle(
            cx,
            &tries::TryCtx {
                me: &me,
                swr_stop: pending::swr_limits(cx).1,
                notices: &notices,
                active: active.as_deref(),
            },
        )?;
        chance::learn(cx, &me)
    };
    match run() {
        Err(e) if e.is_busy() => Ok(()),
        other => other,
    }
}

/// A decode that can still be answered: from the last cycle and a bit.
fn answerable(d: &Decode, inst: &Instance, now: i64) -> bool {
    let period = inst.status.as_ref().map_or(15.0, |s| s.period_s());
    decode_at(&d.utc, now).is_some_and(|at| ((now - at) as f64) < 3.2 * period * 1000.0)
}

struct CallAdvice {
    hears: Option<w1giv_core::digital::hears::Hears>,
    why: Arc<Vec<Why>>,
    grid: Option<w1giv_core::digital::rank::GridHave>,
    missed: i64,
    chance: Option<Chance>,
}

fn to_value<T: serde::Serialize>(v: &T) -> R<Value> {
    serde_json::to_value(v).map_err(|e| super::Fail::Unreadable(e.to_string()))
}

/// GET /api/digital/advice.
pub fn advice(cx: &Ctx, view: &View, only: &[Only]) -> R<Value> {
    let now = cx.now;
    let inst = view.instance.as_ref();
    let me = cx.call_of(inst);
    let st = inst.and_then(|i| i.status.as_ref());
    let band = st.map(|s| s.band()).unwrap_or_default();
    keep(cx, "settle".into(), 2000, || {
        settle_now(cx, view.latest.as_deref().or(inst))?;
        Ok(Kept::Done)
    })?;

    let ev = if !me.is_empty() && !band.is_empty() {
        Some(hears::evidence(cx, &me, &band)?)
    } else {
        None
    };
    let here: Vec<&Decode> = match inst {
        Some(i) if !band.is_empty() => i
            .decodes
            .iter()
            .filter(|d| {
                d.band.as_deref() == Some(band.as_str())
                    && i.band_since
                        .as_deref()
                        .is_none_or(|s| s.is_empty() || d.at.as_str() >= s)
            })
            .collect(),
        _ => vec![],
    };
    // the newest decode of each call, and the grid it last gave
    let mut newest: indexmap::IndexMap<String, &Decode> = indexmap::IndexMap::new();
    let mut grids: HashMap<String, String> = HashMap::new();
    let mut copied: HashMap<String, f64> = HashMap::new();
    let mut list: indexmap::IndexSet<String> = indexmap::IndexSet::new();
    for &d in &here {
        let Some(call) = d.call.as_deref().filter(|c| !c.is_empty()) else {
            continue;
        };
        let c = call.to_uppercase();
        if let Some(g) = d.grid.as_ref().filter(|g| !g.is_empty()) {
            grids.insert(c.clone(), g.clone());
        }
        if !d.low_confidence {
            newest.insert(c.clone(), d);
        }
        copied.insert(c.clone(), d.snr as f64);
        list.insert(c);
    }
    // grids for awards only as sent over the air; where they are, for who hears us, may come from a callbook
    let grid_of = |c: &str| -> R<Option<String>> {
        match grids.get(c) {
            Some(g) => Ok(Some(g.clone())),
            None => messages::last_grid(cx, c),
        }
    };
    let mut hears_of = |c: &str| -> R<Option<w1giv_core::digital::hears::Hears>> {
        let Some(ev) = &ev else { return Ok(None) };
        let grid = match grid_of(c)? {
            Some(g) => Some(g),
            None => looked_up(cx, c)?.1,
        };
        Ok(lock(ev).hears_for(c, grid.as_deref(), copied.get(c).copied(), now))
    };
    let missed = if band.is_empty() {
        Arc::default()
    } else {
        match keep(cx, format!("missed|{band}"), 5000, || {
            Ok(Kept::Missed(Arc::new(tries::missed_on(cx, &band)?)))
        })? {
            Kept::Missed(m) => m,
            _ => Arc::default(),
        }
    };

    let qso = match inst {
        Some(i) => qso_strip(
            cx,
            &StripIn {
                inst: i,
                me: &me,
                limit: pending::tries_limit(cx),
                first: pending::first_tries(cx),
            },
            &mut hears_of,
        )?,
        None => None,
    };

    if let Some(q) = qso.as_ref().filter(|q| !q.call.is_empty()) {
        list.insert(q.call.clone());
    }
    list.shift_remove(&me);
    let calls_us = |c: &str| {
        newest.get(c).is_some_and(|d| {
            d.to_me
                && matches!(
                    read(&d.message, "").what,
                    What::Call | What::Grid | What::Report
                )
        })
    };
    let past = if band.is_empty() {
        None
    } else {
        match keep(cx, format!("past|{band}"), 5000, || {
            Ok(Kept::Past(Arc::new(chance::history(cx, &band, now)?)))
        })? {
            Kept::Past(p) => Some(p),
            _ => None,
        }
    };
    let pile = if band.is_empty() {
        None
    } else {
        Some(chance::callers(cx, &band, &me, now)?)
    };
    let scene = if band.is_empty() || !forest::ready(cx) {
        None
    } else {
        match keep(cx, format!("scene|{band}|{me}"), 5000, || {
            Ok(Kept::Scene(Arc::new(forest::scene(cx, &me, &band, now)?)))
        })? {
            Kept::Scene(s) => Some(s),
            _ => None,
        }
    };
    let wide = only.contains(&Only::GridConfirm);
    let wants_grid = |have: Have| {
        (only.contains(&Only::Grid) || only.contains(&Only::GridBand) || wide) && have == Have::No
            || (only.contains(&Only::GridBand) || wide) && have == Have::OtherBand
    };

    let mut calls = Map::new();
    let mut kept: HashMap<String, CallAdvice> = HashMap::new();
    for c in &list {
        let h = hears_of(c)?;
        let grid_now = grid_of(c)?;
        let why = why_for(cx, c, &band, grid_now.as_deref())?;
        let lotw_c = lotw::lotw_of(cx, c)?;
        let n = missed.get(c).map_or(0, |m| m.0);
        let us = inst
            .is_some_and(|i| calls_us(c) && newest.get(c).is_some_and(|d| answerable(d, i, now)));
        let rep: Option<Option<f64>> = ev.as_ref().and_then(|ev| {
            let ev = lock(ev);
            ev.them
                .get(c)
                .map(|a| a.snr)
                .or_else(|| ev.answered.get(c).map(|a| a.snr))
        });
        let ch = match (&past, &pile, copied.get(c)) {
            (Some(past), Some(pile), Some(&snr)) if !us => Some(chance::chance_of(
                cx,
                &Facts {
                    snr: Some(snr),
                    heard: rep.is_some(),
                    heard_snr: rep.flatten(),
                    recent: past.recent(c),
                    missed: past.missed(c),
                    others: pile.get(c).map_or(0, HashSet::len) as f64,
                    band: Some(past.band(c)),
                },
                |old| {
                    let s = scene.as_ref()?;
                    forest::chance(cx, s, c, grid_now.as_deref(), old)
                },
            )?),
            _ => None,
        };
        // a station already worked on this band is only worth a call when it calls us
        let on_band = worked_on_band(cx, c, &band)? && !newest.get(c).is_some_and(|d| d.moved);
        let asked: Vec<Why> = why
            .iter()
            .filter(|w| wide || w.kind != Kind::GridBandConfirm)
            .cloned()
            .collect();
        let p = ch.as_ref().map(|ch| ch.pct as f64 / 100.0);
        let pts = if !us && on_band {
            0.0
        } else {
            score(Odds {
                hears: h.as_ref(),
                why: &asked,
                missed: n,
                calls_us: us,
                chance: p,
            })
        };
        let grid = grid_have(cx, grid_of(c)?.as_deref(), &band)?;
        // a grid being looked for is a reason like any award
        let sought = grid.as_ref().is_some_and(|g| wants_grid(g.have));
        let mut tiered = asked;
        if sought {
            tiered.push(Why {
                kind: Kind::Grid,
                text: String::new(),
                short: None,
                big: true,
                weak: None,
            });
        }
        let tier = tier_of(TierIn {
            why: &tiered,
            chance: p,
            missed: n,
            calls_us: us,
            worked_on_band: on_band,
        });
        let mut m = Map::new();
        m.insert("hears".into(), to_value(&h)?);
        m.insert("why".into(), to_value(&*why)?);
        if let Some(g) = &grid {
            m.insert("grid".into(), to_value(g)?);
        }
        if let Some(l) = &lotw_c {
            m.insert(
                "lotw".into(),
                l.as_ref().map_or(Value::Null, |d| json!({ "last": d })),
            );
        }
        m.insert("worked".into(), to_value(&worked_of(cx, c)?)?);
        m.insert("missed".into(), json!(n));
        m.insert("score".into(), to_value(&Num(pts))?);
        m.insert("tier".into(), to_value(&tier)?);
        if let Some(ch) = &ch {
            m.insert("chance".into(), to_value(ch)?);
        }
        calls.insert(c.clone(), Value::Object(m));
        kept.insert(
            c.clone(),
            CallAdvice {
                hears: h,
                why,
                grid,
                missed: n,
                chance: ch,
            },
        );
    }

    // never while a contact is on: only a running CQ, or nothing, may be interrupted
    let best_now = || -> R<Value> {
        let (Some(i), Some(st)) = (inst, st) else {
            return Ok(Value::Null);
        };
        if band.is_empty() {
            return Ok(Value::Null);
        }
        let cq = read(&st.tx_message, "").what == What::Cq;
        if ((st.tx_enabled || st.transmitting) && !cq)
            || view.held
            || qso
                .as_ref()
                .is_some_and(|q| ["calling", "answered", "reports", "rogers"].contains(&q.stage))
            || w1giv_core::adif::iso_ms(&i.last_seen).is_some_and(|t| now - t > 60_000)
        {
            return Ok(Value::Null);
        }
        let mut cs: Vec<Candidate> = vec![];
        for (c, d) in &newest {
            let Some(a) = kept.get(c) else { continue };
            if !d.is_new || d.off_air || !answerable(d, i, now) {
                continue;
            }
            let us = calls_us(c);
            // working someone, or a CQ for others
            if !us && (!d.cq || d.not_for_me.as_ref().is_some_and(|s| !s.is_empty())) {
                continue;
            }
            if i.logged
                .iter()
                .any(|l| pending::bare(&l.call) == *c && l.band.to_uppercase() == band)
            {
                continue;
            }
            if d.dupe || d.no_grid || (!us && worked_on_band(cx, c, &band)? && !d.moved) {
                continue;
            }
            if let Some(&(_, until)) = missed.get(c)
                && now - until < GAVE_UP_MS
                && !(us && decode_at(&d.utc, now).is_some_and(|at| at > until))
            {
                continue;
            }
            let new_grid = a.grid.as_ref().filter(|g| wants_grid(g.have));
            // "New or unconfirmed only" is ticked: nobody else is suggested either
            if !only.is_empty()
                && !us
                && new_grid.is_none()
                && !(only.contains(&Only::Award) && a.why.iter().any(for_award))
                && !(wide && a.why.iter().any(band_confirm))
            {
                continue;
            }
            let base: Vec<Why> = a
                .why
                .iter()
                .filter(|w| wide || w.kind != Kind::GridBandConfirm)
                .cloned()
                .collect();
            let why = match new_grid {
                Some(g) if !base.iter().any(|w| w.kind == Kind::Grid) => {
                    let on = if g.have == Have::No {
                        String::new()
                    } else {
                        format!(" {}", band.to_lowercase())
                    };
                    let added = Why {
                        kind: Kind::Grid,
                        text: format!("New grid{on}: {}", g.g),
                        short: None,
                        big: true,
                        weak: None,
                    };
                    base.iter()
                        .filter(|w| w.big)
                        .cloned()
                        .chain([added])
                        .chain(base.iter().filter(|w| !w.big).cloned())
                        .collect()
                }
                _ => base,
            };
            cs.push(Candidate {
                call: c.clone(),
                seq: d.seq,
                hears: a.hears.clone(),
                why,
                missed: a.missed,
                calls_us: us,
                chance: a.chance.as_ref().map(|ch| ch.pct as f64 / 100.0),
            });
        }
        let Some(mut b) = pick_best(&cs) else {
            return Ok(Value::Null);
        };
        if let Some(ch) = kept.get(&b.call).and_then(|a| a.chance.as_ref()) {
            b.reason = format!("{} (about {}% chance)", b.reason, ch.pct);
        }
        to_value(&b)
    };
    let best = best_now()?;

    let power_now = || -> R<Value> {
        let (Some(i), Some(st), Some(r)) = (inst, st, view.rig.as_ref()) else {
            return Ok(Value::Null);
        };
        let mode = st.mode.to_uppercase();
        if band.is_empty() || !(mode == "FT8" || mode == "FT4") || view.boost_active {
            return Ok(Value::Null);
        }
        let Some(power) = r.power.filter(|&p| p != 0.0 && !p.is_nan()) else {
            return Ok(Value::Null);
        };
        if !r.online || w1giv_core::wsjtx::slot::band_of(r.freq.unwrap_or(0.0)) != band {
            return Ok(Value::Null);
        }
        let target = qso
            .as_ref()
            .filter(|q| !q.call.is_empty() && q.stage != "done")
            .map(|q| q.call.clone())
            .or_else(|| best.get("call").and_then(Value::as_str).map(str::to_string));
        let watts = jsutil::round(power);
        let no_more = i.meter.as_ref().is_some_and(|m| {
            m.band.as_deref().map(str::to_uppercase).as_deref() == Some(band.as_str())
                && m.peak_swr.unwrap_or(0.0) >= pending::swr_limits(cx).0
        });
        let key = format!(
            "power|{band}|{}|{}|{no_more}",
            jsutil::number_to_string(watts),
            target.as_deref().unwrap_or("null")
        );
        match keep(cx, key, 20_000, || {
            Ok(Kept::Power(power::suggest_power(
                cx,
                &me,
                &band,
                watts,
                target.as_deref(),
                no_more,
            )?))
        })? {
            Kept::Power(p) => to_value(&p),
            _ => Ok(Value::Null),
        }
    };

    let at = w1giv_core::log::iso_from_ms(now);
    let id = inst.map(|i| i.id.clone());
    let power_v = power_now()?;
    let tries_v = tries::latest(cx, 10)?;
    let bands_v = keep_json(cx, format!("bands|{me}"), 20_000, || {
        bands::bands_now(cx, &me)
    })?;
    let quiet = if inst.is_some() && !band.is_empty() && !view.quiet.is_null() {
        view.quiet.clone()
    } else {
        json!([])
    };
    let session = keep_json(cx, "session".into(), 2000, || bands::session_now(cx))?;
    let odds = keep_json(cx, "odds".into(), 30_000, || {
        let mut m = tries::odds(cx)?;
        m.insert("record".into(), json!(chance::track_record(cx)?));
        Ok(Value::Object(m))
    })?;
    Ok(json!({
        "at": at, "instance": id, "band": band, "calls": calls, "best": best, "qso": to_value(&qso)?,
        "power": power_v, "tries": tries_v, "bands": bands_v, "quiet": quiet, "session": session, "odds": odds,
    }))
}

/// The `days` of the address: 1 to 30.
pub fn days_of(v: Option<&str>) -> f64 {
    let n = jsutil::number(v.unwrap_or(""));
    let n = if n == 0.0 || n.is_nan() { 1.0 } else { n };
    n.clamp(1.0, 30.0)
}

/// GET /api/digital/review.
pub fn review(cx: &Ctx, inst: Option<&Instance>, days: f64) -> R<Value> {
    let me = cx.call_of(inst);
    record::flush_messages(cx.app);
    let key = format!("{me}|{days}");
    if let Some((at, v)) = lock(&cx.state().reviews).get(&key)
        && (0..30_000).contains(&(cx.now - at))
    {
        return Ok(v.clone());
    }
    let v = bands::review(cx, &me, days)?;
    let mut m = lock(&cx.state().reviews);
    if m.len() > 40 {
        m.clear();
    }
    m.insert(key, (cx.now, v.clone()));
    Ok(v)
}

/// POST /api/digital/log: the call of the body. `log_adif` is `hub.logAdif(inst, adif, true)`.
pub fn log_call(
    cx: &Ctx,
    inst: Option<&Instance>,
    call: &str,
    log_adif: impl FnOnce(&str) -> Option<Taken>,
) -> R<Result<Value, Refused>> {
    Ok(match log_by_hand(cx, inst, call, log_adif)? {
        Ok(id) => {
            forget(cx);
            Ok(json!({ "id": id }))
        }
        Err(e) => Err(e),
    })
}

/// A contact logged because WSJT-X did not.
pub struct Finished {
    pub call: String,
    /// `hub.noteAnswer(inst, note)`.
    pub note: String,
}

/// What [`log_finished`] did: the notes of `done` are to be shown whether or not something also failed.
#[must_use]
pub struct Logged {
    pub done: Vec<Finished>,
    /// The first contact that could not be looked up; it is tried again.
    pub failed: Option<super::Fail>,
}

/// `logFinished`: a contact they finished (their RR73, RRR or 73 to us, with reports both ways) that WSJT-X never
/// logged. The hub calls this every 10 s with the newest instance.
pub fn log_finished(
    cx: &Ctx,
    inst: Option<&Instance>,
    mut log_adif: impl FnMut(&str) -> Option<Taken>,
) -> Logged {
    let (mut done, mut failed) = (vec![], None);
    let Some((i, st)) = inst.and_then(|i| Some((i, i.status.as_ref()?))) else {
        return Logged { done, failed };
    };
    let grace = (2.0 * st.period_s() * 1000.0) as i64 + 5_000;
    lock(&cx.state().tried).retain(|_, t| cx.now - *t <= 3_600_000);
    for a in &i.addressed {
        let trimmed = jsutil::trim(&a.message).to_uppercase();
        let last = w1giv_core::digital::words(&trimmed).pop().unwrap_or("");
        if !matches!(last, "RR73" | "RRR" | "73")
            || cx.now - a.at < grace
            || cx.now - a.at > 10 * 60_000
        {
            continue;
        }
        let key = format!("{}|{}|{}", a.call, a.band, a.at);
        if lock(&cx.state().tried).contains_key(&key)
            || pending::was_discarded(cx.app, &a.call, &a.band, a.at - 30 * 60_000)
        {
            continue;
        }
        lock(&cx.state().tried).insert(key.clone(), cx.now);
        let out = match log_by_hand(cx, inst, &a.call, &mut log_adif) {
            Ok(out) => out,
            // not refused, the log cannot be used now: again next time; the others are not held up
            Err(e) => {
                lock(&cx.state().tried).remove(&key);
                failed.get_or_insert(e);
                continue;
            }
        };
        if out.is_ok() {
            done.push(Finished {
                call: a.call.clone(),
                note: format!(
                    "{} sent {last} but WSJT-X did not log the contact: logged it from the messages.",
                    a.call
                ),
            });
        }
    }
    Logged { done, failed }
}
