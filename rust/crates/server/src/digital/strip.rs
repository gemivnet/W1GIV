//! The contact under way, in words, and logging it by hand (`digital/strip.ts`).

use super::view::{Instance, Status};
use super::{Ctx, R, number, record, row, rows, text};
use crate::log::{Log, qrz_from_of};
use regex::Regex;
use rusqlite::params;
use serde::Serialize;
use std::sync::LazyLock;
use w1giv_core::adif::{AdifRecord, adif_timestamp, iso_ms, write_adif};
use w1giv_core::digital::hears::Hears;
use w1giv_core::digital::iso_seconds;
use w1giv_core::digital::messages::{Read, What, read};
use w1giv_core::digital::strip::{Exchange, Got, Sent, both_reports, decode_at};
use w1giv_core::jsutil::to_fixed;
use w1giv_core::qso::core;
use w1giv_core::stations::{assign_station, new_qso_problems};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rescue {
    pub seq: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QsoStrip {
    pub call: String,
    pub instance: String,
    pub stage: &'static str,
    pub step: i64,
    pub now: String,
    pub next: String,
    pub tries: i64,
    pub tries_limit: i64,
    pub since_ms: i64,
    pub hears: Option<Hears>,
    pub rescue: Option<Rescue>,
    pub can_log: bool,
}

const KEEP_MS: i64 = 10 * 60_000;
/// One run with a station: a longer silence between our transmissions starts another.
const GAP_MS: i64 = 5 * 60_000;

fn level(w: What) -> i64 {
    match w {
        What::Cq | What::Other => 0,
        What::Call | What::Grid => 1,
        What::Report => 2,
        What::Rreport => 3,
        What::Roger => 4,
        What::SeventyThree => 5,
    }
}

fn sent(msg: &str, at: i64, band: String, freq: f64, mode: String) -> Sent {
    Sent {
        r: read(msg, ""),
        at,
        msg: String::new(),
        band,
        freq,
        mode,
    }
}

/// Our transmissions since `from`, oldest first: those in the database, and the one going out now.
pub fn sent_since(cx: &Ctx, inst: Option<&Instance>, from: i64) -> R<Vec<Sent>> {
    let mut out = rows(
        cx.c,
        "SELECT start, msg, band, freq, mode FROM perf_tx WHERE start >= ? AND start <= ? ORDER BY start",
        params![from, cx.now],
        |r| {
            let msg = text(r, 1)?;
            let mut s = sent(
                &msg,
                super::int(r, 0)?,
                text(r, 2)?,
                number(r, 3)?.unwrap_or(0.0),
                text(r, 4)?,
            );
            s.msg = w1giv_core::jsutil::trim(&msg).to_uppercase();
            Ok(s)
        },
    )?;
    if let Some(a) = inst.and_then(|i| i.tx_acc.as_ref())
        && a.start >= from
        && !out.iter().any(|o| o.at == a.start)
    {
        let mut s = sent(&a.msg, a.start, a.band.clone(), a.freq, a.mode.clone());
        s.msg = a.msg.to_uppercase();
        out.push(s);
    }
    Ok(out)
}

/// The last run of messages between us and a station.
pub fn exchange(cx: &Ctx, all: &[Sent], me: &str, call: &str) -> R<Option<Exchange>> {
    let ours: Vec<&Sent> = all
        .iter()
        .filter(|s| s.r.to.as_deref() == Some(call) && s.r.from.as_deref() == Some(me))
        .collect();
    let Some(&last) = ours.last() else {
        return Ok(None);
    };
    let mut mine = vec![last.clone()];
    for &s in ours.iter().rev().skip(1) {
        if s.band != last.band || mine[mine.len() - 1].at - s.at > GAP_MS {
            break;
        }
        mine.push(s.clone());
    }
    mine.reverse();
    let got = rows(
        cx.c,
        "SELECT at, message AS msg, band, snr, df FROM digital_messages WHERE call = ? AND at >= ? AND at <= ? AND band = ? ORDER BY at",
        params![call, mine[0].at - 150_000, cx.now + 60_000, last.band],
        |r| {
            let msg = text(r, 1)?;
            Ok(Got {
                r: read(&msg, me),
                at: super::int(r, 0)?,
                msg,
            })
        },
    )?;
    let theirs: Vec<Got> = got
        .into_iter()
        .filter(|r| r.r.to.as_deref() == Some(me))
        .collect();
    let start = theirs.first().map_or(mine[0].at, |t| mine[0].at.min(t.at));
    Ok(Some(Exchange {
        call: call.to_string(),
        band: last.band.clone(),
        mine,
        theirs,
        start,
    }))
}

/// Already logged, or waiting for review on the page.
pub fn logged(cx: &Ctx, inst: Option<&Instance>, x: &Exchange) -> R<bool> {
    let in_hub = inst.is_some_and(|i| {
        i.logged.iter().any(|l| {
            l.call.to_uppercase() == x.call
                && l.band.to_uppercase() == x.band
                && iso_ms(&l.at).is_some_and(|at| at >= x.start - 60_000)
        })
    });
    Ok(in_hub
        || row(
            cx.c,
            "SELECT 1 FROM qsos WHERE call = ? AND upper(band) = ? AND ts >= ? AND COALESCE(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y'",
            params![x.call, x.band, iso_seconds(x.start - KEEP_MS)],
            |_| Ok(()),
        )?
        .is_some()
        || row(
            cx.c,
            "SELECT 1 FROM wsjtx_pending WHERE call = ? AND at >= ? AND kind != 'await73'",
            params![x.call, iso_seconds(x.start - 60_000)],
            |_| Ok(()),
        )?
        .is_some())
}

fn sending(w: What) -> Option<&'static str> {
    Some(match w {
        What::Call | What::Grid => "Calling them",
        What::Report => "Sending your report",
        What::Rreport => "Sending your report back",
        What::Roger => "Sending RR73",
        What::SeventyThree => "Sending 73",
        _ => return None,
    })
}
fn waiting_for(w: What) -> Option<&'static str> {
    Some(match w {
        What::Call | What::Grid => "Waiting for their answer",
        What::Report => "Waiting for their report",
        What::Rreport => "Waiting for their RR73",
        What::Roger => "Waiting for their 73",
        What::SeventyThree => "Finishing",
        _ => return None,
    })
}
fn up_next(w: What) -> Option<&'static str> {
    Some(match w {
        What::Call | What::Grid => "Your call goes out next",
        What::Report | What::Rreport => "Your report goes out next",
        What::Roger => "Your RR73 goes out next",
        What::SeventyThree => "Your 73 goes out next",
        _ => return None,
    })
}
fn after(w: What) -> Option<&'static str> {
    Some(match w {
        What::Call | What::Grid => "Then they send your report",
        What::Report => "Then they send theirs",
        What::Rreport => "Then they send RR73",
        What::Roger | What::SeventyThree => "Then it is done",
        _ => return None,
    })
}
fn once_heard(w: What) -> Option<&'static str> {
    Some(match w {
        What::Report => "Then you send RR73",
        What::Rreport => "Then you send 73",
        What::Roger => "Then it is done",
        What::SeventyThree => "",
        _ => return None,
    })
}
fn theirs_word(w: What) -> Option<&'static str> {
    Some(match w {
        What::Call | What::Grid => "their call",
        What::Report | What::Rreport => "their report",
        What::Roger => "their RR73",
        What::SeventyThree => "their 73",
        _ => return None,
    })
}

/// Who a station we are calling is working instead, from the newest thing it sent.
fn busy_with(cx: &Ctx, call: &str, band: &str, from: i64, me: &str) -> R<Option<String>> {
    let Some(m) = row(
        cx.c,
        "SELECT message AS m FROM digital_messages WHERE call = ? AND band = ? AND at >= ? AND at <= ? ORDER BY at DESC LIMIT 1",
        params![call, band, from, cx.now + 60_000],
        |r| text(r, 0),
    )?
    else {
        return Ok(None);
    };
    let x = read(&m, me);
    Ok(x.to.filter(|to| {
        to != me
            && matches!(
                x.what,
                What::Report | What::Rreport | What::Call | What::Grid
            )
    }))
}

pub struct StripIn<'a> {
    pub inst: &'a Instance,
    pub me: &'a str,
    pub limit: i64,
    /// For the opening call.
    pub first: i64,
}

fn has(ms: impl Iterator<Item = What>, w: &[What]) -> bool {
    let mut ms = ms;
    ms.any(|m| w.contains(&m))
}

pub fn qso_strip(
    cx: &Ctx,
    o: &StripIn,
    hears: &mut dyn FnMut(&str) -> R<Option<Hears>>,
) -> R<Option<QsoStrip>> {
    let (inst, me, now) = (o.inst, o.me, cx.now);
    let Some(st): Option<&Status> = inst.status.as_ref().filter(|_| !me.is_empty()) else {
        return Ok(None);
    };
    record::flush_messages(cx.app);
    let p = (st.period_s() * 1000.0) as i64;
    let live = st.tx_enabled || st.transmitting;
    let cur: Read = read(&st.tx_message, "");
    let all = sent_since(cx, Some(inst), now - KEEP_MS - GAP_MS)?;
    let last = all.last();

    // WSJT-X names the message sent last until the next one starts: what was clicked since then is what is on now
    let clicked = inst.asked.as_ref().filter(|a| {
        !st.transmitting
            && last.is_none_or(|l| a.at > l.at as f64)
            && (live || (now as f64) - a.at < 15_000.0)
    });
    let cq_next = clicked.is_some_and(|a| a.cq) && cur.what != What::Cq;
    if cq_next {
        return Ok(Some(QsoStrip {
            call: String::new(),
            instance: inst.id.clone(),
            stage: "cq",
            step: 0,
            now: "Your CQ goes out next".into(),
            next: "The first station that answers gets your report".into(),
            tries: 0,
            tries_limit: 0,
            since_ms: 0,
            hears: None,
            rescue: None,
            can_log: false,
        }));
    }
    if live && cur.what == What::Cq && clicked.is_none_or(|a| a.call.is_none()) {
        let mut i = all.len();
        while i > 0 && all[i - 1].r.what == What::Cq {
            i -= 1;
        }
        return Ok(Some(QsoStrip {
            call: String::new(),
            instance: inst.id.clone(),
            stage: "cq",
            step: 0,
            now: if st.transmitting {
                "Calling CQ"
            } else {
                "Calling CQ: listening for answers"
            }
            .into(),
            next: "The first station that answers gets your report".into(),
            tries: (all.len() - i) as i64,
            tries_limit: 0,
            since_ms: now - all.get(i).map_or(now, |s| s.at),
            hears: None,
            rescue: None,
            can_log: false,
        }));
    }
    let call = match (&cur.to, cur.from.as_deref()) {
        _ if clicked.is_some_and(|a| a.call.is_some()) => clicked.and_then(|a| a.call.clone()),
        (Some(to), Some(from)) if live && from == me => Some(to.clone()),
        _ => last
            .filter(|l| l.r.from.as_deref() == Some(me) && now - l.at < KEEP_MS)
            .and_then(|l| l.r.to.clone()),
    };
    let Some(call) = call else { return Ok(None) };

    // the run may have ended long ago when this is a fresh click on a station worked or called before
    let x = exchange(cx, &all, me, &call)?
        .filter(|x| !(live && x.mine.last().is_some_and(|m| m.at < now - GAP_MS)));
    let mine: &[Sent] = x.as_ref().map_or(&[], |x| &x.mine);
    let theirs: &[Got] = x.as_ref().map_or(&[], |x| &x.theirs);
    let waiting = inst
        .wait
        .as_ref()
        .is_some_and(|w| w.dx == call && !w.replied && now <= w.until);
    let is_logged = match &x {
        Some(x) => logged(cx, Some(inst), x)?,
        None => false,
    };
    let in_qso = !theirs.is_empty();
    let on_air = st.transmitting && cur.to.as_deref() == Some(call.as_str());
    let (last_mine, last_theirs) = (mine.last(), theirs.last());
    let last_at = 0
        .max(last_mine.map_or(0, |m| m.at + p))
        .max(last_theirs.map_or(0, |m| m.at + p));
    let mine_has = |w: &[What]| has(mine.iter().map(|m| m.r.what), w);
    let theirs_has = |w: &[What]| has(theirs.iter().map(|m| m.r.what), w);
    let done = !on_air
        && (theirs_has(&[What::SeventyThree])
            || (mine_has(&[What::SeventyThree]) && theirs_has(&[What::Roger]))
            || (is_logged && (!live || mine_has(&[What::SeventyThree]))));
    // finished and in the log it makes way at once for whoever is next; not in the log, it stays until it is
    if !live
        && !waiting
        && (!in_qso || now - last_at > if done && is_logged { 12_000 } else { KEEP_MS })
    {
        return Ok(None);
    }
    // quiet: two of their turns gone by with nothing from them
    let quiet = match (last_mine, last_theirs) {
        (Some(m), Some(t)) => m.at > t.at && now > t.at + 5 * p + 3000,
        _ => false,
    };
    // a moment for WSJT-X to take the server's own reply, or to come back on after its own transmission
    let theirs_newest = last_theirs.is_some_and(|t| last_mine.is_none_or(|m| t.at > m.at));
    let taken = inst
        .wait
        .as_ref()
        .is_some_and(|w| w.dx == call && w.replied);
    let off = !live
        && !waiting
        && match last_theirs {
            Some(t) if theirs_newest => !taken || now > t.at + p,
            _ => {
                now > last_mine.map_or(0, |m| {
                    m.at + if m.r.what == What::Roger { 2 } else { 1 } * p + 3000
                })
            }
        };
    let stalled = in_qso && !done && (off || quiet);
    let both = x.as_ref().and_then(both_reports);
    let stage = if done {
        "done"
    } else if stalled {
        "stalled"
    } else if !in_qso {
        "calling"
    } else if theirs_has(&[What::Roger, What::SeventyThree])
        || mine_has(&[What::Roger, What::SeventyThree])
    {
        "rogers"
    } else if mine_has(&[What::Report, What::Rreport]) {
        "reports"
    } else {
        "answered"
    };

    // with transmit on WSJT-X is already sending the answer again
    let rescue = match &x {
        Some(x) if stalled && !live => rescue_for(inst, &call, &x.band, theirs, now),
        _ => None,
    };
    // while it is going well WSJT-X logs it by itself
    let can_log = both.is_some() && !is_logged && (done || stalled);
    let n = match &inst.tries {
        Some(t) if t.key.starts_with(&format!("{call}|")) => t.n,
        _ => mine.len() as i64,
    };
    let our_turn = live
        && !on_air
        && match (last_mine, last_theirs) {
            (None, _) => true,
            (Some(m), Some(t)) => t.at > m.at,
            _ => false,
        };
    let ours = if live && cur.to.as_deref() == Some(call.as_str()) {
        cur.what
    } else {
        last_mine.map_or(What::Other, |m| m.r.what)
    };
    let limit = if matches!(ours, What::Call | What::Grid) {
        o.first
    } else {
        o.limit
    };
    let (line, next): (String, String) = if done {
        (
            if is_logged {
                "Done and logged"
            } else {
                "Done, but not logged yet"
            }
            .into(),
            if !is_logged && can_log {
                "Log it now if WSJT-X does not"
            } else {
                ""
            }
            .into(),
        )
    } else if let (true, Some(t)) = (stalled, last_theirs) {
        let step = theirs_word(t.r.what).unwrap_or("their last message");
        let line = if on_air {
            format!(
                "{} again: nothing heard since {step}",
                sending(ours).unwrap_or("Transmitting")
            )
        } else if live {
            format!("Nothing heard since {step}")
        } else if last_mine.is_some_and(|m| m.at > t.at) {
            format!("Stopped: nothing heard since {step}")
        } else {
            format!("Stopped after {step}: transmit is off")
        };
        let mut next = match &rescue {
            Some(r) => format!("\"Pick it back up\" answers \"{}\"", r.message),
            None if live => "It keeps sending until the tries run out".into(),
            None => "Wait for them to send again".into(),
        };
        if can_log {
            next = w1giv_core::jsutil::trim(&format!(
                "Both reports went across: you can log it. {}",
                if rescue.is_some() { next.as_str() } else { "" }
            ))
            .to_string();
        }
        (line, next)
    } else if on_air {
        (
            sending(ours).unwrap_or("Transmitting").into(),
            waiting_for(ours).unwrap_or("").into(),
        )
    } else if our_turn {
        (
            up_next(ours).unwrap_or("Your message goes out next").into(),
            after(ours).unwrap_or("").into(),
        )
    } else {
        let other = match (stage, last_mine) {
            ("calling", Some(m)) => busy_with(cx, &call, &m.band, mine[0].at - p, me)?,
            _ => None,
        };
        let line = match other {
            Some(o) => format!("{call} is working {o}"),
            None => waiting_for(ours).unwrap_or("Waiting").into(),
        };
        let next = if stage == "calling" {
            if limit == 0 {
                "Keeps calling until you stop it".into()
            } else if n >= limit {
                "No more calls unless they answer".into()
            } else {
                format!(
                    "{} more {}, then transmit stops",
                    limit - n,
                    if limit - n == 1 { "call" } else { "calls" }
                )
            }
        } else if is_logged {
            "Logged".into()
        } else {
            once_heard(ours).unwrap_or("").into()
        };
        (line, next)
    };
    let step = mine
        .iter()
        .map(|m| level(m.r.what))
        .chain(theirs.iter().map(|m| level(m.r.what)))
        .fold(0, i64::max);
    // the server allows an R-report one more (its answer ends in a 73)
    let most = if limit != 0 && ours == What::Rreport {
        limit + 1
    } else {
        limit
    };
    Ok(Some(QsoStrip {
        stage,
        step: if done { 5 } else { step },
        now: line,
        next,
        tries: n,
        tries_limit: most,
        since_ms: x.as_ref().map_or(0, |x| (now - x.start).max(0)),
        hears: hears(&call)?,
        rescue,
        can_log,
        call,
        instance: inst.id.clone(),
    }))
}

/// Their newest message to us in the last 10 minutes on this band, as WSJT-X still has it, unless it is a 73.
fn rescue_for(inst: &Instance, call: &str, band: &str, theirs: &[Got], now: i64) -> Option<Rescue> {
    for d in inst.decodes.iter().rev() {
        if d.call.as_deref().map(str::to_uppercase).as_deref() != Some(call)
            || !d.to_me
            || d.band.as_deref() != Some(band)
        {
            continue;
        }
        let trimmed = w1giv_core::jsutil::trim(&d.message);
        let up = trimmed.to_uppercase();
        // a list WSJT-X sent again (after a restart) has no band of its own: only what was really heard on this one counts
        if !decode_at(&d.utc, now).is_some_and(|at| now - at < KEEP_MS)
            || !theirs.iter().any(|t| t.msg == up)
        {
            continue;
        }
        let w = read(&d.message, "").what;
        return (!matches!(w, What::SeventyThree | What::Other)).then(|| Rescue {
            seq: d.seq,
            message: trimmed.to_string(),
        });
    }
    None
}

/// Why a contact cannot be logged by hand.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub status: u16,
    pub message: String,
}

/// What `hub.logAdif` answered for the one record.
#[derive(Debug, Default)]
pub struct Taken {
    pub id: Option<i64>,
    pub error: Option<String>,
}

fn refused<T>(message: impl Into<String>) -> R<Result<T, Refused>> {
    Ok(Err(Refused {
        status: 422,
        message: message.into(),
    }))
}

/// `/\b([A-R]{2}\d{2})$/`.
fn end_grid(message: &str) -> Option<String> {
    static END: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?-u:\b)([A-R]{2}[0-9]{2})$").unwrap());
    END.captures(message).map(|m| m[1].to_string())
}

/// Log the contact with a station by hand, from what was exchanged: the last run in half an hour. `log_adif` is
/// `hub.logAdif(inst, adif, true)`: the way a QSO WSJT-X logs goes. Returns the new QSO's id.
pub fn log_by_hand(
    cx: &Ctx,
    inst: Option<&Instance>,
    call: &str,
    log_adif: impl FnOnce(&str) -> Option<Taken>,
) -> R<Result<i64, Refused>> {
    let c = w1giv_core::jsutil::trim(call).to_uppercase();
    if !(3..=15).contains(&c.len())
        || !c
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
        || !c.bytes().any(|b| b.is_ascii_digit())
    {
        return refused("not a callsign");
    }
    record::flush_messages(cx.app);
    let Some(inst) = inst else {
        return refused("WSJT-X is not linked: use the log form");
    };
    let me = cx.call_of(Some(inst));
    let all = sent_since(cx, Some(inst), cx.now - 30 * 60_000)?;
    let Some(x) = exchange(cx, &all, &me, &c)?.filter(|x| !x.theirs.is_empty()) else {
        return refused(format!("no contact with {c} in the last 30 minutes"));
    };
    let Some((rst_sent, rst_rcvd)) = both_reports(&x) else {
        return refused(format!(
            "reports were not exchanged both ways with {c}, so there is no contact to log"
        ));
    };
    let st = cx.live();
    let ymdhms = |ms: i64| {
        let s = w1giv_core::log::iso_from_ms(ms);
        (
            s.get(..10).unwrap_or("").replace('-', ""),
            s.get(11..19).unwrap_or("").replace(':', ""),
        )
    };
    let (Some(first), Some(their_last), Some(mine_last)) =
        (x.theirs.first(), x.theirs.last(), x.mine.last())
    else {
        return refused(format!("no contact with {c} in the last 30 minutes"));
    };
    // from their first message to us: our own calls before that were to nobody yet
    let (d1, t1) = ymdhms(first.at);
    let (d2, t2) = ymdhms(cx.now.min(mine_last.at.max(their_last.at)));
    let mode = mine_last.mode.to_uppercase();
    let de_grid = inst.status.as_ref().map_or("", |s| s.de_grid.as_str());
    let head = |g: &str| w1giv_core::jsutil::slice16(g, 0, 4).to_uppercase();
    let same_square = st.is_some_and(|s| {
        s.callsign.to_uppercase() == me && (de_grid.is_empty() || head(&s.grid) == head(de_grid))
    });
    let mut grid = inst
        .decodes
        .iter()
        .rev()
        .find(|d| {
            d.call.as_deref().map(str::to_uppercase).as_deref() == Some(c.as_str())
                && d.grid.as_deref().is_some_and(|g| !g.is_empty())
        })
        .and_then(|d| d.grid.clone());
    if grid.is_none() {
        grid = rows(
            cx.c,
            "SELECT message FROM digital_messages WHERE call = ? AND at >= ? ORDER BY at DESC LIMIT 200",
            params![c, cx.now - 86_400_000],
            |r| text(r, 0),
        )?
        .iter()
        .filter_map(|m| end_grid(m))
        .find(|g| g != "RR73");
    }
    let mut rec = AdifRecord::new();
    let mut put = |k: &str, v: String| {
        rec.insert(k.to_string(), v);
    };
    put("CALL", c.clone());
    put("QSO_DATE", d1.clone());
    put("TIME_ON", t1.clone());
    put("QSO_DATE_OFF", d2);
    put("TIME_OFF", t2);
    put("BAND", x.band.to_lowercase());
    put("FREQ", to_fixed(mine_last.freq / 1e6, 6));
    if mode == "FT4" {
        put("MODE", "MFSK".into());
        put("SUBMODE", "FT4".into());
    } else {
        put("MODE", mode);
    }
    put("RST_SENT", rst_sent);
    put("RST_RCVD", rst_rcvd);
    put("STATION_CALLSIGN", me.clone());
    put(
        "MY_GRIDSQUARE",
        match st.filter(|_| same_square) {
            Some(s) => s.grid.clone(),
            None => de_grid.to_string(),
        },
    );
    if let Some(g) = grid.filter(|g| !g.is_empty()) {
        put("GRIDSQUARE", g);
    }
    let Some(q) = core(&rec).filter(|_| adif_timestamp(Some(&d1), Some(&t1)).is_some()) else {
        return refused("that contact is missing its time or band");
    };
    let tz = cx.app.tz();
    if let Some(p) =
        new_qso_problems(cx.stations, std::slice::from_ref(&rec), tz.as_deref()).first()
    {
        return refused(p.reason.clone());
    }
    let log = Log::new(
        cx.c,
        cx.stations,
        tz.as_deref(),
        cx.now,
        qrz_from_of(cx.app.settings.var("QRZ_FROM")),
    );
    if logged(cx, Some(inst), &x)?
        || log
            .find_match(&q, &assign_station(&rec, cx.stations, tz.as_deref()), false)?
            .is_some()
    {
        return Ok(Err(Refused {
            status: 409,
            message: format!("{c} on {} is already in the log", x.band.to_lowercase()),
        }));
    }
    match log_adif(&write_adif(&[rec], "w1giv")) {
        Some(Taken { id: Some(id), .. }) if id != 0 => Ok(Ok(id)),
        out => refused(
            out.and_then(|o| o.error)
                .unwrap_or_else(|| "the log did not take it".into()),
        ),
    }
}
