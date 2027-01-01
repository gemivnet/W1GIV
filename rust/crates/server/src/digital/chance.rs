//! The chance that a station answers a call (`digital/chance.ts`): what is read from the log to learn it and to ask it.

use super::awards::maybe_number;
use super::{Ctx, Fail, R, lock, number, record, row, rows, text, tries, write};
use rusqlite::params;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use w1giv_core::digital::chance::{self as core, Chance, Facts, Tally};
use w1giv_core::digital::messages::{What, read};
use w1giv_core::digital::tries::{group_tries, period_ms};
use w1giv_core::jsutil;

/// The weights and what they were learned from: the newest row read and how many.
pub struct Model {
    last: i64,
    n: usize,
    w: [f64; 8],
}

const LEARN: i64 = 1000;
const DAY: i64 = 86_400_000;

fn model(cx: &Ctx) -> R<Arc<Model>> {
    let last = row(cx.c, "SELECT MAX(id) m FROM digital_chances", [], |r| {
        number(r, 0)
    })?
    .flatten()
    .map_or(0, |v| v as i64);
    if let Some(m) = &*lock(&cx.state().model)
        && m.last == last
    {
        return Ok(m.clone());
    }
    let mut kept = rows(
        cx.c,
        "SELECT band, x, ans FROM digital_chances ORDER BY id DESC LIMIT ?",
        [LEARN],
        |r| Ok((text(r, 0)?, text(r, 1)?, number(r, 2)?.unwrap_or(0.0))),
    )?;
    kept.reverse();
    // a call kept before the band counted: what had happened on it by then
    let mut by: HashMap<String, Tally> = HashMap::new();
    let mut facts = Vec::with_capacity(kept.len());
    for (band, x, ans) in kept {
        let mut f = crate::db::js_value(&x)
            .and_then(|v| Facts::from_json(&v))
            .ok_or_else(|| Fail::Unreadable("a kept call's facts cannot be read".into()))?;
        let b = by.entry(band).or_default();
        f.band.get_or_insert(*b);
        b.n += 1.0;
        b.answered += ans;
        facts.push((f, ans != 0.0));
    }
    let m = Arc::new(Model {
        last,
        n: facts.len(),
        w: core::fit(&facts),
    });
    *lock(&cx.state().model) = Some(m.clone());
    Ok(m)
}

struct Past {
    call: String,
    until: i64,
    ans: bool,
}

/// How our calls on a band went, up to a moment.
pub struct History {
    all: Tally,
    own: HashMap<String, Tally>,
    rows: Vec<Past>,
    now: i64,
}

impl History {
    pub fn recent(&self, call: &str) -> Tally {
        let mut t = Tally::default();
        for r in self
            .rows
            .iter()
            .filter(|x| x.call != call && x.until > self.now - 2 * 3_600_000)
            .take(10)
        {
            t.n += 1.0;
            t.answered += if r.ans { 1.0 } else { 0.0 };
        }
        t
    }
    pub fn band(&self, call: &str) -> Tally {
        let own = self.own.get(call).copied().unwrap_or_default();
        Tally {
            n: self.all.n - own.n,
            answered: self.all.answered - own.answered,
        }
    }
    pub fn missed(&self, call: &str) -> f64 {
        self.rows
            .iter()
            .filter(|x| x.call == call && !x.ans)
            .count() as f64
    }
}

pub fn history(cx: &Ctx, band: &str, now: i64) -> R<History> {
    let tally = |r: &rusqlite::Row, at: usize| -> rusqlite::Result<Tally> {
        Ok(Tally {
            n: number(r, at)?.unwrap_or(0.0),
            answered: number(r, at + 1)?.unwrap_or(0.0),
        })
    };
    let all = row(
        cx.c,
        "SELECT COUNT(*) n, coalesce(SUM(ans), 0) a FROM digital_chances WHERE band = ? AND until < ?",
        params![band, now],
        |r| tally(r, 0),
    )?
    .unwrap_or_default();
    let own = rows(
        cx.c,
        "SELECT call, COUNT(*) n, SUM(ans) a FROM digital_chances WHERE band = ? AND until < ? GROUP BY call",
        params![band, now],
        |r| Ok((text(r, 0)?, tally(r, 1)?)),
    )?
    .into_iter()
    .collect();
    let past = rows(
        cx.c,
        "SELECT call, until, ans FROM digital_chances WHERE band = ? AND id > ? AND until < ? ORDER BY id DESC",
        params![band, now - DAY, now],
        |r| {
            Ok(Past {
                call: text(r, 0)?,
                until: super::int(r, 1)?,
                ans: number(r, 2)?.is_some_and(|a| a != 0.0),
            })
        },
    )?;
    Ok(History {
        all,
        own,
        rows: past,
        now,
    })
}

/// Who is being called by whom on this band in the last minute before `now`: not us, and not the one being worked.
pub fn callers(cx: &Ctx, band: &str, me: &str, now: i64) -> R<HashMap<String, HashSet<String>>> {
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    let mut st = cx.c.prepare_cached(
        "SELECT message FROM digital_messages WHERE at > ? AND at <= ? AND band = ? AND to_call IS NOT NULL",
    )?;
    let mut q = st.query(params![now - 60_000, now, band])?;
    while let Some(r) = q.next()? {
        let m = read(&text(r, 0)?, "");
        if let (Some(to), Some(from)) = (m.to, m.from)
            && from != me
            && matches!(m.what, What::Grid | What::Call)
        {
            out.entry(to).or_default().insert(from);
        }
    }
    Ok(out)
}

/// Every call of ours that has ended since the last one kept: what was known when it began, and whether it was
/// answered. One short write for each, so the log is never held for long.
pub fn learn(cx: &Ctx, me: &str) -> R<()> {
    if me.is_empty() {
        return Ok(());
    }
    record::flush_messages(cx.app);
    let from = row(cx.c, "SELECT MAX(until) m FROM digital_chances", [], |r| {
        number(r, 0)
    })?
    .flatten()
    .map_or(0, |v| v as i64);
    let txs = tries::transmissions(cx, "start > ? AND start <= ?", from, cx.now)?;
    let mut waiting: VecDeque<_> = group_tries(txs, me, false).into();
    while let Some(g) = waiting.pop_front() {
        let (first, last) = match (g.txs.first(), g.txs.last()) {
            (Some(a), Some(b)) => (a, b),
            _ => continue,
        };
        let t = first.start;
        let period = period_ms(&g.mode);
        if cx.now - last.start < 120_000.max(8 * period) {
            break; // not over yet, nor is anything after it
        }
        if !matches!(first.what, What::Grid | What::Call) {
            continue; // they called us
        }
        let seen = row(
            cx.c,
            "SELECT cold, answered FROM digital_tries WHERE id = ?",
            [t],
            |r| {
                Ok((
                    number(r, 0)?.unwrap_or(0.0) != 0.0,
                    number(r, 1)?.unwrap_or(0.0) != 0.0,
                ))
            },
        )?;
        if seen.is_some_and(|(cold, _)| !cold) {
            continue;
        }
        let ans = g
            .txs
            .iter()
            .any(|x| !matches!(x.what, What::Grid | What::Call))
            || seen.is_some_and(|(_, answered)| answered)
            || tries::in_log(cx, &g.call, &g.band, t, last.end)?;
        // no power, or cut short: that says nothing about them
        if !ans
            && g.txs.iter().all(|x| {
                x.fwd.is_some_and(|f| f < 1.0) || ((x.end - x.start) as f64) < 0.5 * period as f64
            })
        {
            continue;
        }
        let snr = row(
            cx.c,
            "SELECT snr FROM perf_rx WHERE band = ? AND at >= ? AND at <= ? AND call = ? ORDER BY at DESC LIMIT 1",
            params![g.band, t - 900_000, t, g.call],
            |r| maybe_number(r, 0),
        )?
        .flatten();
        let secs = t.div_euclid(1000);
        let rep = row(
            cx.c,
            "SELECT snr FROM psk_reports WHERE call = ? AND at >= ? AND at <= ? AND rx_call = ? AND upper(band) = ? ORDER BY at DESC LIMIT 1",
            params![me, secs - 3600, secs - 8, g.call, g.band],
            |r| maybe_number(r, 0),
        )?;
        let h = history(cx, &g.band, t)?;
        let f = Facts {
            snr,
            heard: rep.is_some(),
            heard_snr: rep.flatten(),
            recent: h.recent(&g.call),
            missed: h.missed(&g.call),
            others: callers(cx, &g.band, me, t)?
                .get(&g.call)
                .map_or(0, HashSet::len) as f64,
            band: Some(h.band(&g.call)),
        };
        let p = core::at(&model(cx)?.w, &core::vec(&f));
        let x = jsutil::to_json(&f.to_json()).map_err(|e| Fail::Unreadable(e.to_string()))?;
        let done = write(cx.app, |c| {
            c.execute(
                "INSERT OR IGNORE INTO digital_chances (id, until, call, band, x, p, ans) VALUES (?, ?, ?, ?, ?, ?, ?)",
                params![t, last.end, g.call, g.band, x, p, i64::from(ans)],
            )?;
            Ok(())
        })?;
        if done.is_none() {
            break; // busy: the next time, from the last one kept
        }
        super::forest::learned(cx, me, t, &g.call, &g.band, p)?;
    }
    super::forest::tend(cx, me)
}

/// The chance of an answer, to the nearest 5%, and what it rests on. `better`: the forest's word on it, given what the
/// small model says.
pub fn chance_of(cx: &Ctx, f: &Facts, better: impl FnOnce(f64) -> Option<f64>) -> R<Chance> {
    let m = model(cx)?;
    let p = core::at(&m.w, &core::vec(f));
    Ok(core::chance_from(better(p).unwrap_or(p), m.n, f))
}

/// How right it has been. None until there is something to say.
pub fn track_record(cx: &Ctx) -> R<Option<String>> {
    let r = row(
        cx.c,
        "SELECT coalesce(SUM(p >= 0.5), 0) hi, coalesce(SUM(p >= 0.5 AND ans), 0) hia, coalesce(SUM(p < 0.25), 0) lo, coalesce(SUM(p < 0.25 AND ans), 0) loa FROM (SELECT p, ans FROM digital_chances ORDER BY id DESC LIMIT 300)",
        [],
        |r| Ok([super::int(r, 0)?, super::int(r, 1)?, super::int(r, 2)?, super::int(r, 3)?]),
    )?
    .unwrap_or_default();
    let [hi, hia, lo, loa] = r;
    let said = (hi >= 10 && lo >= 10).then(|| {
        format!("Chance of an answer, checked: {hia} of {hi} answered at 50% or more, {loa} of {lo} under 25%.")
    });
    let both: Vec<String> = [said, super::forest::against(cx)?]
        .into_iter()
        .flatten()
        .collect();
    Ok((!both.is_empty()).then(|| both.join(" ")))
}
