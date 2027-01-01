//! Our calls to stations and how they went (`digital/tries.ts`). Transmissions (`perf_tx`) are grouped into tries; what
//! happened and why is read from the saved messages around them.

use super::{Ctx, R, number, record, row, rows, text, write};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::HashMap;
use w1giv_core::digital::iso_seconds;
use w1giv_core::digital::messages::{Read, What, read};
use w1giv_core::digital::tries::{
    GAP_MS, Group, HOUR, Notice, Tx, group_tries, is_tail, our_fault, period_ms, same_call,
};

pub(crate) struct TryCtx<'a> {
    pub me: &'a str,
    /// SWR at which the server stops transmitting.
    pub swr_stop: f64,
    pub notices: &'a [Notice],
    /// The station being worked right now: not over yet.
    pub active: Option<&'a str>,
}

pub(crate) fn transmissions(cx: &Ctx, wh: &str, from: i64, to: i64) -> R<Vec<Tx>> {
    rows(
        cx.c,
        &format!(
            "SELECT start, end, band, mode, msg, fwd, swr FROM perf_tx WHERE {wh} ORDER BY start"
        ),
        params![from, to],
        |r| {
            Ok(Tx {
                start: super::int(r, 0)?,
                end: super::int(r, 1)?,
                band: text(r, 2)?,
                mode: text(r, 3)?,
                msg: text(r, 4)?,
                fwd: number(r, 5)?,
                swr: number(r, 6)?,
                what: What::Other,
            })
        },
    )
}

fn has_tail(c: &Connection) -> R<bool> {
    Ok(
        rows(c, "PRAGMA table_info(digital_tries)", [], |r| text(r, 1))?
            .iter()
            .any(|n| n == "tail"),
    )
}

/// A table from before the tail column gets it, and its tail-ends marked from the messages kept. False: the log is
/// busy, the next time.
pub fn with_tail(cx: &Ctx, me: &str) -> R<bool> {
    if !has_tail(cx.c)? {
        let done = write(cx.app, |c| {
            if !has_tail(c)? {
                c.execute_batch(
                    "ALTER TABLE digital_tries ADD COLUMN tail INTEGER NOT NULL DEFAULT 0",
                )?;
            }
            Ok(())
        })?;
        if done.is_none() {
            return Ok(false);
        }
    }
    // the backfill needs our call, so it waits for the first settle
    if !me.is_empty() && cx.get_state("tries.tails").is_none_or(|v| v.is_empty()) {
        let at = w1giv_core::log::iso_from_ms(cx.now);
        let done = write(cx.app, |c| {
            mark_tails(c, me)?;
            c.execute(
                "INSERT INTO state (k, v) VALUES ('tries.tails', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [&at],
            )?;
            Ok(())
        })?;
        return Ok(done.is_some());
    }
    Ok(true)
}

/// Marks the tail-ends among tries judged before the column existed, from the messages kept.
pub fn mark_tails(c: &Connection, me: &str) -> R<usize> {
    let tries = rows(
        c,
        "SELECT id, call, band, mode FROM digital_tries WHERE tail = 0",
        [],
        |r| Ok((super::int(r, 0)?, text(r, 1)?, text(r, 2)?, text(r, 3)?)),
    )?;
    let mut n = 0;
    for (id, call, band, mode) in tries {
        let p = period_ms(&mode);
        let prev = row(
            c,
            "SELECT at, message FROM digital_messages WHERE call = ? AND band = ? AND at < ? AND at >= ? ORDER BY at DESC LIMIT 1",
            params![call, band, id, id - 2 * p - 2000],
            |r| Ok((super::int(r, 0)?, text(r, 1)?)),
        )?;
        if let Some((at, message)) = prev
            && is_tail(Some((&read(&message, ""), at)), id, p, me)
        {
            c.prepare_cached("UPDATE digital_tries SET tail = 1 WHERE id = ?")?
                .execute([id])?;
            n += 1;
        }
    }
    Ok(n)
}

/// Logged from this run: a QSO's time falls within it (or just before, when they called first).
pub fn in_log(cx: &Ctx, call: &str, band: &str, from: i64, to: i64) -> R<bool> {
    let yes = row(
        cx.c,
        "SELECT 1 FROM qsos WHERE call = ? AND upper(band) = ? AND ts >= ? AND ts <= ?
         AND coalesce(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y'",
        params![
            call,
            band,
            iso_seconds(from - 150_000),
            iso_seconds(to + 90_000)
        ],
        |_| Ok(()),
    )?
    .is_some();
    Ok(yes
        || row(
            cx.c,
            "SELECT 1 FROM wsjtx_pending WHERE call = ? AND at >= ? AND at <= ?",
            params![call, iso_seconds(from), iso_seconds(to + 180_000)],
            |_| Ok(()),
        )?
        .is_some())
}

struct Verdict {
    tries: i64,
    outcome: &'static str,
    cause: &'static str,
    text: String,
    confidence: &'static str,
    tail: bool,
    cold: bool,
    answered: bool,
}

struct Heard {
    at: i64,
    r: Read,
}

fn mine_word(w: What) -> &'static str {
    match w {
        What::Report | What::Rreport => "report",
        What::Roger => "RR73",
        What::SeventyThree => "73",
        What::Grid | What::Call => "call",
        _ => "message",
    }
}

fn heard_by(cx: &Ctx, call: &str, band: &str, from: i64, to: i64) -> R<Vec<Heard>> {
    rows(
        cx.c,
        "SELECT at, message FROM digital_messages WHERE call = ? AND at >= ? AND at <= ? AND band = ? ORDER BY at",
        params![call, from, to, band.to_uppercase()],
        |r| {
            Ok(Heard {
                at: super::int(r, 0)?,
                r: read(&text(r, 1)?, ""),
            })
        },
    )
}

/// How one try went. None when the run is only the tail of an earlier contact.
fn judge(cx: &Ctx, g: &Group, ctx: &TryCtx) -> R<Option<Verdict>> {
    let p = period_ms(&g.mode);
    let (Some(first), Some(last)) = (g.txs.first(), g.txs.last()) else {
        return Ok(None);
    };
    if matches!(first.what, What::Roger | What::SeventyThree | What::Other) {
        return Ok(None);
    }
    let heard = heard_by(
        cx,
        &g.call,
        &g.band,
        first.start - 150_000,
        last.start + 6 * p,
    )?;
    let to_us = |m: &Heard| same_call(m.r.to.as_deref(), ctx.me);
    let before: Vec<&Heard> = heard.iter().filter(|m| m.at < first.start).collect();
    let after: Vec<&Heard> = heard.iter().filter(|m| m.at >= first.start).collect();
    let cold = !before.iter().any(|m| to_us(m));
    let tail = is_tail(before.last().map(|m| (&m.r, m.at)), first.start, p, ctx.me);
    let ans: Vec<&Heard> = after.iter().copied().filter(|m| to_us(m)).collect();
    let n = match ans.first() {
        Some(a) => g.txs.iter().filter(|t| t.start < a.at).count().max(1),
        None => g.txs.len(),
    } as i64;
    let v = |outcome, cause, text: String, confidence| {
        Ok(Some(Verdict {
            tries: n,
            outcome,
            cause,
            text,
            confidence,
            tail,
            cold,
            answered: outcome == "worked" || !ans.is_empty() || !cold,
        }))
    };
    let s = |x: &str| x.to_string();
    // busy: a report, R-report or grid to someone else (RR73 and 73 end a contact, so they say nothing)
    fn working<'h>(ms: &[&'h Heard], me: &str) -> Option<&'h Heard> {
        ms.iter().copied().find(|m| {
            m.r.to.is_some()
                && !same_call(m.r.to.as_deref(), me)
                && matches!(
                    m.r.what,
                    What::Report | What::Rreport | What::Grid | What::Call
                )
        })
    }
    let cqs = |ms: &[&Heard]| ms.iter().filter(|m| m.r.what == What::Cq).count();
    let band_alive = || -> R<bool> {
        Ok(row(
            cx.c,
            "SELECT 1 FROM digital_messages WHERE at > ? AND at <= ? AND band = ? LIMIT 1",
            params![last.start + 1000, last.start + 5 * p, g.band],
            |_| Ok(()),
        )?
        .is_some())
    };
    let said = |m: &Heard| matches!(m.r.what, What::Roger | What::SeventyThree | What::Rreport);
    let call = &g.call;

    if in_log(cx, call, &g.band, first.start, last.end)? {
        let text = if cold && n > 1 {
            format!("Worked after {n} calls.")
        } else {
            s("Worked.")
        };
        return v("worked", "unknown", text, "likely");
    }

    if !ans.is_empty() || !cold {
        let theirs: Vec<&Heard> = before
            .iter()
            .copied()
            .filter(|m| to_us(m))
            .chain(ans.iter().copied())
            .collect();
        let Some(lt) = theirs.last() else {
            return Ok(None);
        };
        let contact = |w| {
            matches!(
                w,
                What::Report | What::Rreport | What::Roger | What::SeventyThree
            )
        };
        if theirs.iter().any(|m| said(m)) && g.txs.iter().any(|t| contact(t.what)) {
            return v(
                "worked",
                "unknown",
                s("Both reports went across, but it is not in the log."),
                "maybe",
            );
        }
        let mine: Vec<Tx> = g.txs.iter().filter(|t| t.start >= lt.at).cloned().collect();
        let later: Vec<&Heard> = after.iter().copied().filter(|m| m.at > lt.at).collect();
        let other = working(&later, ctx.me);
        if mine.is_empty() {
            let next = transmissions(cx, "start >= ? AND start <= ?", lt.at, lt.at + GAP_MS)?
                .iter()
                .filter_map(|t| read(&t.msg, "").to)
                .find(|to| *to != g.call && to != "CQ");
            let text = match next {
                Some(to) => {
                    format!("They answered while you were working {to}, and got nothing back.")
                }
                None => s("They answered, and nothing was sent back."),
            };
            return v("lost", "you", text, "likely");
        }
        if let Some(fault) = our_fault(&mine, p, ctx.swr_stop, ctx.notices) {
            return v("lost", "you", fault, "likely");
        }
        if let Some(o) = other {
            let to = o.r.to.as_deref().unwrap_or_default();
            return v(
                "lost",
                "busy",
                format!("They answered you, then went on to {to}."),
                "likely",
            );
        }
        let c = cqs(&later);
        if c > 0 {
            let what = mine.last().map_or("message", |t| mine_word(t.what));
            return v(
                "lost",
                "not-copied",
                format!("They went back to CQ, so your {what} probably did not get through."),
                if c > 1 { "likely" } else { "maybe" },
            );
        }
        if band_alive()? {
            return v(
                "lost",
                "faded",
                s("They answered, then you stopped hearing them."),
                if mine.len() > 1 { "likely" } else { "maybe" },
            );
        }
        return v(
            "lost",
            "unknown",
            s("They answered, then nothing more was decoded on the band. Not known why."),
            "unknown",
        );
    }

    if let Some(fault) = our_fault(&g.txs, p, ctx.swr_stop, ctx.notices) {
        return v("no-answer", "you", fault, "likely");
    }
    if let Some(o) = working(&after, ctx.me) {
        let to = o.r.to.as_deref().unwrap_or_default();
        // only their last message before the call says whom they were working: one further back may be a contact they
        // had left, or a call nobody had answered yet
        let busy =
            |m: &Heard| m.r.to == o.r.to && !matches!(m.r.what, What::Roger | What::SeventyThree);
        let text = if before.last().is_some_and(|m| busy(m)) {
            format!("They were already working {to}.")
        } else if before.last().is_some_and(|m| m.r.to != o.r.to) && before.iter().any(|m| busy(m))
        {
            format!("They went back to {to}, whom they had called earlier.")
        } else {
            format!("They answered {to} instead.")
        };
        return v("no-answer", "busy", text, "likely");
    }
    let c = cqs(&after);
    if c > 0 {
        let copied = row(
            cx.c,
            "SELECT 1 FROM psk_reports WHERE call = ? AND rx_call = ? AND at >= ? AND at <= ? AND upper(band) = ? LIMIT 1",
            params![
                ctx.me,
                call,
                first.start.div_euclid(1000),
                (last.start + 6 * p + 999).div_euclid(1000),
                g.band
            ],
            |_| Ok(()),
        )?
        .is_some();
        if copied {
            return v(
                "no-answer",
                "unknown",
                s("They reported hearing you but kept calling CQ. Not known why."),
                "unknown",
            );
        }
        // after a tail-end they had only just finished a contact: they started calling CQ, they did not keep at it
        return if tail {
            v(
                "no-answer",
                "not-copied",
                s("They went on to call CQ, so they may not have copied you."),
                if c > 1 { "likely" } else { "maybe" },
            )
        } else if c > 1 {
            v(
                "no-answer",
                "not-copied",
                s("They kept calling CQ, so they probably did not copy you."),
                "likely",
            )
        } else {
            v(
                "no-answer",
                "not-copied",
                s("They called CQ again, so they may not have copied you."),
                "maybe",
            )
        };
    }
    // a tail-end often goes unanswered: the station may leave, or answer another caller we did not copy
    let text = match (tail, after.is_empty()) {
        (true, false) => "They did not answer you.",
        (true, true) => "They were not heard again after their contact.",
        (false, false) => "They did not answer you. Not known why.",
        (false, true) => "You did not hear them again. Not known why.",
    };
    v("no-answer", "unknown", s(text), "unknown")
}

/// Finished tries since 45 minutes ago, judged and kept in `digital_tries` (a later look may know more and corrects the
/// row). All judged first, then one short write of the few rows. A busy log: the next time, from the same
/// transmissions.
pub(crate) fn settle(cx: &Ctx, ctx: &TryCtx) -> R<()> {
    if ctx.me.is_empty() || !with_tail(cx, ctx.me)? {
        return Ok(());
    }
    record::flush_messages(cx.app);
    let since = cx.now - 45 * 60_000;
    // messages were not always saved: a try from before that cannot be judged
    let Some(from) = row(cx.c, "SELECT MIN(at) m FROM digital_messages", [], |r| {
        number(r, 0)
    })?
    .flatten()
    .map(|v| v as i64) else {
        return Ok(());
    };
    let txs = transmissions(cx, "start >= ? AND start <= ?", since - 4 * GAP_MS, cx.now)?;
    let newest = txs.iter().map(|t| t.start).max();
    let groups = group_tries(txs, ctx.me, true);
    let mut judged = vec![];
    for g in &groups {
        let (Some(first), Some(last)) = (g.txs.first(), g.txs.last()) else {
            continue;
        };
        if first.start < since.max(from) {
            continue;
        }
        // a contact in the log is judged at once; any other waits until the station has had its turn to answer (1.5 s more:
        // the decodes), not for the minutes a late answer is listened for: one that comes judges it again
        let done = in_log(cx, &g.call, &g.band, first.start, last.end)?;
        if !done
            && (cx.now - last.start < 2 * period_ms(&g.mode) + 1500
                || (Some(last.start) == newest && ctx.active == Some(g.call.as_str())))
        {
            continue;
        }
        let Some(v) = judge(cx, g, ctx)? else {
            continue;
        };
        let heard = row(
            cx.c,
            "SELECT 1 FROM psk_reports WHERE call = ? AND rx_call = ? AND at >= ? AND at <= ? AND upper(band) = ? LIMIT 1",
            params![
                ctx.me,
                g.call,
                (first.start - HOUR).div_euclid(1000),
                (first.start - 8000).div_euclid(1000),
                g.band
            ],
            |_| Ok(()),
        )?
        .is_some();
        judged.push((first.start, last.end, g, v, heard));
    }
    if judged.is_empty() {
        return Ok(());
    }
    write(cx.app, |c| {
        let mut st = c.prepare_cached(
            "INSERT INTO digital_tries (id, until, call, band, mode, tries, outcome, cause, text, confidence, cold, answered, heard, tail) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)\n      ON CONFLICT(id) DO UPDATE SET until = excluded.until, tries = excluded.tries, outcome = excluded.outcome, cause = excluded.cause, text = excluded.text, confidence = excluded.confidence, cold = excluded.cold, answered = excluded.answered, tail = excluded.tail",
        )?;
        for (start, end, g, v, heard) in &judged {
            st.execute(params![
                start,
                end,
                g.call,
                g.band,
                g.mode,
                v.tries,
                v.outcome,
                v.cause,
                v.text,
                v.confidence,
                i64::from(v.cold),
                i64::from(v.answered),
                i64::from(*heard),
                i64::from(v.tail)
            ])?;
        }
        Ok(())
    })?;
    Ok(())
}

/// The last tries, newest first.
pub fn latest(cx: &Ctx, n: i64) -> R<Value> {
    with_tail(cx, "")?;
    let out = rows(
        cx.c,
        "SELECT id, call, band, tries, outcome, cause, text, confidence, tail FROM digital_tries ORDER BY id DESC LIMIT ?",
        [n],
        |r| {
            let id = super::int(r, 0)?;
            Ok(json!({
                "id": id, "call": text(r, 1)?, "band": text(r, 2)?, "tries": super::int(r, 3)?,
                "outcome": text(r, 4)?, "cause": text(r, 5)?, "text": text(r, 6)?, "confidence": text(r, 7)?,
                "tail": number(r, 8)?.is_some_and(|v| v != 0.0), "at": w1giv_core::log::iso_from_ms(id),
            }))
        },
    )?;
    Ok(Value::Array(out))
}

/// Per call on a band: calls in the last 24 h that led nowhere, and when the last such try ended.
pub fn missed_on(cx: &Ctx, band: &str) -> R<HashMap<String, (i64, i64)>> {
    Ok(rows(
        cx.c,
        "SELECT call, SUM(tries) n, MAX(until) until FROM digital_tries WHERE band = ? AND id >= ? AND outcome != 'worked' AND cause != 'you' GROUP BY call",
        params![band, cx.now - 24 * HOUR],
        |r| Ok((text(r, 0)?, (super::int(r, 1)?, super::int(r, 2)?))),
    )?
    .into_iter()
    .collect())
}

/// Counts of first calls (not answers to a station that called us) and how many were answered.
pub fn odds(cx: &Ctx) -> R<serde_json::Map<String, Value>> {
    with_tail(cx, "")?;
    let t = row(
        cx.c,
        "SELECT COUNT(*) n, coalesce(SUM(outcome = 'worked'), 0) w FROM digital_tries WHERE tail = 1 AND cause != 'you'",
        [],
        |r| Ok((super::int(r, 0)?, super::int(r, 1)?)),
    )?
    .unwrap_or_default();
    let [n, a, hn, ha] = row(
        cx.c,
        "SELECT COUNT(*) n, coalesce(SUM(answered), 0) a, coalesce(SUM(heard), 0) hn, coalesce(SUM(heard * answered), 0) ha FROM digital_tries WHERE cold = 1 AND tail = 0 AND cause != 'you'",
        [],
        |r| Ok([super::int(r, 0)?, super::int(r, 1)?, super::int(r, 2)?, super::int(r, 3)?]),
    )?
    .unwrap_or_default();
    let ready = n >= 200;
    let calibration = (ready && hn >= 20 && n - hn >= 20).then(|| {
        format!(
            "Stations that had reported your signal answered {ha} of {hn} calls; the rest {} of {}.",
            a - ha,
            n - hn
        )
    });
    let mut m = serde_json::Map::new();
    m.insert("tries".into(), json!(n));
    m.insert("answered".into(), json!(a));
    m.insert("percentReady".into(), json!(ready));
    m.insert("tails".into(), json!({ "n": t.0, "worked": t.1 }));
    m.insert("calibration".into(), json!(calibration));
    Ok(m)
}
