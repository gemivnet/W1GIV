//! What the forest of `w1giv_core::digital::forest` is told about a call, and how it learns. The numbers of a call are
//! read from the log as of the moment it began, the same way for a call being weighed now and for one long over, so
//! every call since the first one kept teaches it. Rust only: its table is made on first use and has its own name, and
//! the small model of `chance.rs` stays as it was (the forest is told what that one said).
//!
//! `W1GIV_CHANCE_FOREST=off` leaves the small model alone, as the tests that compare both servers need.

use super::{Ctx, Fail, R, int, lock, messages, number, row, rows, text, write};
use rusqlite::params;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use w1giv_core::digital::forest::{self as core, ENOUGH, Forest, INPUTS, Inputs, Past};
use w1giv_core::digital::messages::{What, read};
use w1giv_core::geo::{LatLon, grid_to_lat_lon, path_to};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
/// The most calls it learns from, the newest.
const LEARN: i64 = 3000;
/// Earlier calls described at each turn of the clock, until all are.
const CATCH_UP: i64 = 60;

/// The forest and what it grew from.
pub struct Grown {
    last: i64,
    n: usize,
    forest: Forest,
}

pub fn on(cx: &Ctx) -> bool {
    cx.app.settings.var("W1GIV_CHANCE_FOREST") != Some("off")
}

struct Said {
    at: i64,
    from: String,
    to: Option<String>,
    what: What,
    report: Option<f64>,
    snr: f64,
}

struct Heard {
    rx: String,
    pos: Option<LatLon>,
    grid: String,
    snr: Option<f64>,
    at: i64,
}

struct Call {
    id: i64,
    call: String,
    band: String,
    ans: bool,
}

/// What was going on on a band at a moment: read once, asked for each station.
pub struct Scene {
    t: i64,
    band: String,
    me: String,
    home: Option<LatLon>,
    said: Vec<Said>,
    by: HashMap<String, Vec<usize>>,
    to: HashMap<String, Vec<usize>>,
    heard: Vec<Heard>,
    calls: Arc<Vec<Call>>,
}

fn past_calls(cx: &Ctx, t: i64) -> R<Vec<Call>> {
    rows(
        cx.c,
        "SELECT id, call, band, ans FROM digital_chances WHERE id < ? AND until < ? ORDER BY id DESC",
        params![t, t],
        |r| {
            Ok(Call {
                id: int(r, 0)?,
                call: text(r, 1)?,
                band: text(r, 2)?,
                ans: number(r, 3)?.is_some_and(|a| a != 0.0),
            })
        },
    )
}

pub fn scene(cx: &Ctx, me: &str, band: &str, t: i64) -> R<Scene> {
    let mut said: Vec<Said> = Vec::new();
    let (mut by, mut to): (HashMap<String, Vec<usize>>, HashMap<String, Vec<usize>>) =
        Default::default();
    {
        let mut st = cx.c.prepare_cached(
            "SELECT at, snr, message FROM digital_messages WHERE at >= ? AND at < ? AND band = ? ORDER BY at",
        )?;
        let mut q = st.query(params![t - 15 * MIN, t, band])?;
        while let Some(r) = q.next()? {
            let m = read(&text(r, 2)?, "");
            let Some(from) = m.from else { continue };
            by.entry(from.clone()).or_default().push(said.len());
            if let Some(x) = &m.to {
                to.entry(x.clone()).or_default().push(said.len());
            }
            said.push(Said {
                at: int(r, 0)?,
                from,
                to: m.to,
                what: m.what,
                report: m.report.and_then(|x| x.parse().ok()),
                snr: number(r, 1)?.unwrap_or(0.0),
            });
        }
    }
    let secs = t.div_euclid(1000);
    let heard = rows(
        cx.c,
        "SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND at >= ? AND at < ? AND upper(band) = ? ORDER BY at",
        params![me, secs - 3600, secs - 8, band],
        |r| {
            let grid = text(r, 1)?;
            let four = grid.get(..4).unwrap_or("").to_string();
            Ok(Heard {
                rx: text(r, 0)?,
                pos: grid_to_lat_lon(&four),
                grid: four,
                snr: number(r, 2)?,
                at: int(r, 3)?,
            })
        },
    )?;
    Ok(Scene {
        t,
        band: band.to_string(),
        me: me.to_string(),
        home: cx
            .live()
            .and_then(|s| s.grid.get(..4))
            .and_then(grid_to_lat_lon),
        said,
        by,
        to,
        heard,
        calls: Arc::new(past_calls(cx, t)?),
    })
}

fn flag(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

fn middle(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}

/// A US call by its looks.
fn american(call: &str) -> bool {
    let b = call.as_bytes();
    match b.first() {
        Some(b'K' | b'W' | b'N') => true,
        Some(b'A') => b.get(1).is_some_and(|c| (b'A'..=b'L').contains(c)),
        _ => false,
    }
}

impl Scene {
    /// The numbers of a call to `call`. `grid`: the last one they sent.
    pub fn inputs(&self, call: &str, grid: Option<&str>) -> Inputs {
        let t = self.t;
        let of = |m: &HashMap<String, Vec<usize>>| -> Vec<&Said> {
            m.get(call)
                .map(|v| v.iter().map(|&i| &self.said[i]).collect())
                .unwrap_or_default()
        };
        let theirs = of(&self.by);
        let last = theirs.last();
        let snr = last.map_or(-13.0, |m| m.snr);
        let is = |w: &[What]| flag(last.is_some_and(|m| w.contains(&m.what)));
        let gave: Vec<f64> = theirs
            .iter()
            .filter(|m| m.to.as_deref().is_some_and(|x| x != self.me))
            .filter_map(|m| m.report)
            .collect();
        let calling: Vec<&Said> = of(&self.to)
            .into_iter()
            .filter(|m| {
                m.at >= t - MIN && m.from != self.me && matches!(m.what, What::Grid | What::Call)
            })
            .collect();
        let callers: HashSet<&str> = calling.iter().map(|m| m.from.as_str()).collect();
        let minute: Vec<&Said> = self.said.iter().filter(|m| m.at >= t - MIN).collect();

        let secs = t.div_euclid(1000);
        let me_heard = self.heard.iter().rfind(|h| h.rx == call);
        let square = grid
            .or_else(|| {
                self.heard
                    .iter()
                    .find(|h| h.rx == call)
                    .map(|h| h.grid.as_str())
            })
            .and_then(|g| g.get(..4))
            .and_then(grid_to_lat_lon);
        // how well those around them hear us
        let (mut near, mut mid) = ((0.0, -30.0f64), (0.0, -30.0f64));
        if let Some(p) = square {
            for h in &self.heard {
                let Some(at) = h.pos else { continue };
                let km = path_to(p, at).km;
                for (far, got) in [(500.0, &mut near), (1500.0, &mut mid)] {
                    if km < far {
                        got.0 += 1.0;
                        got.1 = got.1.max(h.snr.unwrap_or(-30.0));
                    }
                }
            }
        }

        let others = |c: &&Call| c.call != call && c.band == self.band;
        let sum = |v: Vec<&Call>| (v.iter().filter(|c| c.ans).count() as f64, v.len() as f64);
        let (ra, rn) = sum(self
            .calls
            .iter()
            .filter(others)
            .take_while(|c| c.id > t - 2 * HOUR)
            .take(10)
            .collect());
        let (ba, bn) = sum(self.calls.iter().filter(others).collect());
        let (ha, hn) = sum(self
            .calls
            .iter()
            .take_while(|c| c.id > t - 30 * MIN)
            .collect());
        let own: Vec<&Call> = self
            .calls
            .iter()
            .filter(|c| c.call == call && c.id < t - 2 * MIN)
            .collect();
        let missed = own
            .iter()
            .filter(|c| !c.ans && c.band == self.band && c.id > t - DAY)
            .count() as f64;
        let (oa, on) = sum(own);
        let hour = (t as f64 / HOUR as f64) % 24.0 / 24.0 * std::f64::consts::TAU;

        let x: Inputs = [
            snr,
            middle(theirs.iter().map(|m| m.snr).collect()).unwrap_or(-13.0),
            last.map_or(900.0, |m| (t - m.at) as f64 / 1000.0),
            theirs.len() as f64,
            is(&[What::Cq]),
            is(&[What::SeventyThree]),
            is(&[What::Roger]),
            is(&[What::Report]),
            is(&[What::Grid]),
            theirs
                .iter()
                .filter(|m| m.what == What::Cq && m.at >= t - 3 * MIN)
                .count() as f64,
            theirs
                .iter()
                .filter(|m| {
                    m.at >= t - 10 * MIN && matches!(m.what, What::Roger | What::SeventyThree)
                })
                .map(|m| m.to.as_deref())
                .collect::<HashSet<_>>()
                .len() as f64,
            gave.iter().copied().reduce(f64::min).unwrap_or(0.0),
            gave.len() as f64,
            callers.len() as f64,
            calling.iter().map(|m| m.snr).fold(-30.0, f64::max),
            minute.len() as f64,
            minute.iter().filter(|m| m.snr > snr).count() as f64 / (minute.len().max(1)) as f64,
            flag(me_heard.is_some()),
            me_heard.and_then(|h| h.snr).unwrap_or(-30.0),
            self.heard.iter().filter(|h| h.at >= secs - 900).count() as f64,
            self.heard.len() as f64,
            near.0,
            near.1,
            mid.0,
            mid.1,
            match (self.home, square) {
                (Some(a), Some(b)) => path_to(a, b).km,
                _ => -1.0,
            },
            square.map_or(0.0, |p| p.lat),
            square.map_or(0.0, |p| p.lon),
            (ra + 1.05) / (rn + 3.0),
            rn,
            missed,
            on,
            oa,
            (ba + 4.5) / (bn + 12.0),
            (ha + 2.0) / (hn + 5.0),
            flag(american(call)),
            hour.sin(),
            hour.cos(),
        ];
        x
    }
}

const TABLE: &str =
    "CREATE TABLE IF NOT EXISTS digital_forest (id INTEGER PRIMARY KEY, x TEXT NOT NULL, p REAL)";

fn there(cx: &Ctx) -> bool {
    crate::db::has_table(cx.c, "digital_forest")
}

/// A call that is over is kept with what was known when it began and, when the forest was asked before it could learn
/// from it, what it had said. False: the log is busy.
fn keep(cx: &Ctx, me: &str, id: i64, call: &str, band: &str, old: Option<f64>) -> R<bool> {
    let x = scene(cx, me, band, id)?.inputs(call, messages::last_grid(cx, call)?.as_deref());
    let p = old.and_then(|old| {
        lock(&cx.state().forest)
            .as_ref()
            .map(|g| g.forest.chance(&x, old))
    });
    let text = serde_json::to_string(&x.to_vec()).map_err(|e| Fail::Unreadable(e.to_string()))?;
    let done = write(cx.app, |c| {
        c.execute_batch(TABLE)?;
        c.execute(
            "INSERT OR IGNORE INTO digital_forest (id, x, p) VALUES (?, ?, ?)",
            params![id, text, p],
        )?;
        Ok(())
    })?;
    Ok(done.is_some())
}

/// A call just learned from by the small model, whose chance was `old`.
pub fn learned(cx: &Ctx, me: &str, id: i64, call: &str, band: &str, old: f64) -> R<()> {
    if on(cx) {
        keep(cx, me, id, call, band, Some(old))?;
    }
    Ok(())
}

/// Once a minute: earlier calls not described yet, and a new forest when there are new calls.
pub fn tend(cx: &Ctx, me: &str) -> R<()> {
    if !on(cx) || me.is_empty() {
        return Ok(());
    }
    let missing = if there(cx) {
        "WHERE id NOT IN (SELECT id FROM digital_forest)"
    } else {
        ""
    };
    let todo = rows(
        cx.c,
        &format!("SELECT id, call, band FROM digital_chances {missing} ORDER BY id DESC LIMIT ?"),
        [CATCH_UP],
        |r| Ok((int(r, 0)?, text(r, 1)?, text(r, 2)?)),
    )?;
    for (id, call, band) in &todo {
        if !keep(cx, me, *id, call, band, None)? {
            return Ok(());
        }
    }
    if !there(cx) || todo.len() as i64 == CATCH_UP {
        return Ok(()); // all of them first
    }
    let (last, n) = row(
        cx.c,
        "SELECT MAX(id) m, COUNT(*) n FROM digital_forest",
        [],
        |r| Ok((int(r, 0)?, int(r, 1)? as usize)),
    )?
    .unwrap_or_default();
    let n = n.min(LEARN as usize);
    if n < ENOUGH
        || lock(&cx.state().forest)
            .as_ref()
            .is_some_and(|g| g.last == last && g.n == n)
    {
        return Ok(());
    }
    let past: Vec<Past> = rows(
        cx.c,
        "SELECT f.x, c.p, c.ans FROM digital_forest f JOIN digital_chances c ON c.id = f.id ORDER BY f.id DESC LIMIT ?",
        [LEARN],
        |r| Ok((text(r, 0)?, number(r, 1)?, number(r, 2)?)),
    )?
    .into_iter()
    .filter_map(|(x, p, ans)| {
        let x: Vec<Option<f64>> = serde_json::from_str(&x).ok()?;
        let x: Vec<f64> = x.into_iter().map(|v| v.unwrap_or(0.0)).collect();
        Some(Past {
            x: <[f64; INPUTS]>::try_from(x).ok()?,
            old: p?,
            answered: ans? != 0.0,
        })
    })
    .collect();
    if let Some(forest) = core::grow(&past) {
        *lock(&cx.state().forest) = Some(Arc::new(Grown { last, n, forest }));
    }
    Ok(())
}

/// The chance of an answer, when there is a forest to ask. `old`: what the small model says.
pub fn chance(cx: &Ctx, scene: &Scene, call: &str, grid: Option<&str>, old: f64) -> Option<f64> {
    let g = lock(&cx.state().forest).clone()?;
    Some(g.forest.chance(&scene.inputs(call, grid), old))
}

pub fn ready(cx: &Ctx) -> bool {
    on(cx) && lock(&cx.state().forest).is_some()
}

/// Both models on the calls made since the forest was there to be asked: the mean squared miss of each (Brier).
pub fn against(cx: &Ctx) -> R<Option<String>> {
    if !on(cx) || !there(cx) {
        return Ok(None);
    }
    let r = row(
        cx.c,
        "SELECT COUNT(*) n, AVG((f.p - c.ans) * (f.p - c.ans)) a, AVG((c.p - c.ans) * (c.p - c.ans)) b FROM digital_forest f JOIN digital_chances c ON c.id = f.id WHERE f.p IS NOT NULL",
        [],
        |r| Ok((int(r, 0)?, number(r, 1)?, number(r, 2)?)),
    )?;
    let Some((n, Some(new), Some(old))) = r else {
        return Ok(None);
    };
    Ok((n >= 20).then(|| {
        format!("New model against the old one over {n} calls: error {new:.3} and {old:.3}, lower is better.")
    }))
}
