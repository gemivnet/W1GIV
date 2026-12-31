//! Station performance (`src/features/perf.ts`): the antenna variants (read and written here), compare, score and daily
//! over months of rows, and `GET /api/psk` when this server owns the unit `psk`. The statistics are in
//! `w1giv_core::perf`; here are the SQL and the answers kept for a minute, as `src/offload.ts` keeps them.
//!
//! Left to the TypeScript server: `/api/perf/status` (it carries the state of its WSPR poll loop),
//! `/api/perf/import-all` (it writes `perf_tx` and `perf_rx`), and any question with a date, number or stored value this
//! cannot read exactly.

use super::Req;
use super::sats::strict_time;
use super::write::{Out, WRITE_LOCK};
use crate::db::{has_table, query_get};
use crate::respond::Reply;
use crate::state::AppState;
use axum::http::Method;
use regex::Regex;
use rusqlite::{Connection, Row, TransactionBehavior, params, types::ValueRef};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::config::Station;
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;
use w1giv_core::perf::{self, *};
use w1giv_core::stations::live_station;

const BUSY: &str = "the log is in use by another program; try again in a moment";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn is_path(app: &AppState, p: &str) -> bool {
    matches!(
        p,
        "/api/perf/variants"
            | "/api/perf/compare"
            | "/api/perf/score"
            | "/api/perf/daily"
            | "/api/perf/status"
    ) || (p == "/api/psk" && crate::owns::owns(app, "psk"))
}

/// `/api/perf/variants/<digits>`.
fn variant_id(p: &str) -> Option<i64> {
    let i = p.strip_prefix("/api/perf/variants/")?;
    (!i.is_empty() && i.bytes().all(|c| c.is_ascii_digit())).then(|| i.parse().unwrap_or(i64::MAX))
}

pub fn is_write(req: &Req) -> bool {
    let p = req.path.as_str();
    (req.method == Method::POST && (p == "/api/perf/variants" || p == "/api/perf/import-all"))
        || ((req.method == Method::PUT || req.method == Method::DELETE) && variant_id(p).is_some())
}

// ── Answers kept ─────────────────────────────────────────────────────────────────────────────────────────────

/// An answer being worked out or worked out: the bytes of the JSON, or nothing when it could not be (not kept).
type Cell = Arc<tokio::sync::OnceCell<(Instant, Arc<Vec<u8>>)>>;

/// `kept` of `offload`: a question already being worked out is shared, an answer is used again for a while.
#[derive(Default)]
pub struct Kept(Mutex<HashMap<String, Cell>>);

impl Kept {
    pub fn forget(&self) {
        self.0.lock().unwrap().clear();
    }

    pub(crate) async fn get<F>(
        &self,
        key: String,
        keep: Duration,
        work: F,
    ) -> Result<Arc<Vec<u8>>, Option<Reply>>
    where
        F: FnOnce() -> Result<Vec<u8>, Option<Reply>> + Send + 'static,
    {
        let cell = {
            let mut m = self.0.lock().unwrap();
            if m.get(&key)
                .and_then(|c| c.get())
                .is_some_and(|(at, _)| at.elapsed() >= keep)
            {
                m.remove(&key);
            }
            if m.len() > 40 {
                m.retain(|_, c| c.get().is_none());
            }
            m.entry(key.clone()).or_default().clone()
        };
        let got = cell
            .get_or_try_init(|| async {
                let v = tokio::task::spawn_blocking(work)
                    .await
                    .map_err(|_| None)??;
                Ok::<_, Option<Reply>>((Instant::now(), Arc::new(v)))
            })
            .await;
        match got {
            Ok(v) => Ok(v.1.clone()),
            Err(e) => {
                let mut m = self.0.lock().unwrap();
                if m.get(&key).is_some_and(|c| c.get().is_none()) {
                    m.remove(&key);
                }
                Err(e)
            }
        }
    }
}

// ── Rows ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// Why a question is not answered: a row this does not read as JavaScript would.
#[derive(Debug)]
struct Unread;
impl From<rusqlite::Error> for Unread {
    fn from(_: rusqlite::Error) -> Self {
        Unread
    }
}

/// A number column. Text in one is for the TypeScript server to make of what it will.
fn num(r: &Row, i: usize) -> Result<Option<f64>, Unread> {
    match r.get_ref(i)? {
        ValueRef::Null => Ok(None),
        ValueRef::Integer(v) => Ok(Some(v as f64)),
        ValueRef::Real(v) => Ok(Some(v)),
        _ => Err(Unread),
    }
}
fn must(r: &Row, i: usize) -> Result<f64, Unread> {
    num(r, i)?.ok_or(Unread)
}
fn text<'r>(r: &'r Row, i: usize) -> Result<&'r str, Unread> {
    r.get_ref(i)?.as_str().map_err(|_| Unread)
}
fn maybe<'r>(r: &'r Row, i: usize) -> Result<Option<&'r str>, Unread> {
    r.get_ref(i)?.as_str_or_null().map_err(|_| Unread)
}

/// Every row of a query, one at a time (months of decodes are not held in memory).
fn each(
    c: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
    mut f: impl FnMut(&Row) -> Result<(), Unread>,
) -> Result<(), Unread> {
    let mut st = c.prepare_cached(sql)?;
    let mut rows = st.query(p)?;
    while let Some(r) = rows.next()? {
        f(r)?;
    }
    Ok(())
}

pub(super) fn variant_rows(c: &Connection) -> rusqlite::Result<Vec<VariantRow>> {
    let mut st = c.prepare(
        "SELECT id, station, antenna_id, name, details, bands, effective, notes FROM perf_variants ORDER BY effective, id",
    )?;
    let t = |r: &Row, i: usize| -> rusqlite::Result<String> {
        Ok(crate::db::text(r.get_ref(i)?).unwrap_or_default())
    };
    let rows = st.query_map([], |r| {
        Ok(VariantRow {
            id: r.get(0)?,
            station: t(r, 1)?,
            antenna_id: r.get(2)?,
            name: t(r, 3)?,
            details: t(r, 4)?,
            bands: t(r, 5)?,
            effective: t(r, 6)?,
            notes: t(r, 7)?,
        })
    })?;
    rows.collect()
}

pub(crate) fn variants(c: &Connection) -> rusqlite::Result<Vec<Variant>> {
    Ok(list_variants(variant_rows(c)?, &iso_from_ms(now_ms())))
}

struct Log<'a> {
    c: &'a Connection,
    call: String,
    at: Where<'a>,
}

impl Log<'_> {
    fn tx_log(&mut self, s: &Span, band: &str) -> Result<TxLog, Unread> {
        let mut rows = vec![];
        each(
            self.c,
            "SELECT start, end, watts, fwd, swr, swr_peak, alc FROM perf_tx WHERE band = ? AND start >= ? AND start < ? ORDER BY start",
            params![band, s.from - 60_000.0, s.to],
            |r| {
                rows.push(Tx {
                    start: must(r, 0)?,
                    end: must(r, 1)?,
                    watts: num(r, 2)?,
                    fwd: num(r, 3)?,
                    swr: num(r, 4)?,
                    swr_peak: num(r, 5)?,
                    alc: num(r, 6)?,
                });
                Ok(())
            },
        )?;
        Ok(TxLog::new(rows, s, &mut self.at))
    }
}

/// Seconds, as the reports are stamped.
fn seconds(s: &Span) -> (f64, f64) {
    ((s.from / 1000.0).floor(), (s.to / 1000.0).ceil())
}

impl Source for Log<'_> {
    type Error = Unread;

    fn band_data(&mut self, s: &Span, band: &str) -> Result<BandData, Unread> {
        let b = band.to_uppercase();
        let station = s.station.as_deref();
        let tx = self.tx_log(s, &b)?;
        let (c, at) = (self.c, &mut self.at);
        let (fs, ts) = seconds(s);
        // transmit, PSK Reporter: same receiver within 5 minutes, ours as if 100 W reached the feed line
        let mut refs: BySlot<(Arc<str>, f64, Option<String>)> = BySlot::default();
        let mut names: HashSet<Arc<str>> = HashSet::new();
        each(
            c,
            "SELECT rx_call, ref_call, snr, at, mode FROM psk_ref_tx WHERE band = ? AND at >= ? AND at < ?",
            params![b, fs - 600.0, ts + 600.0],
            |r| {
                let name = text(r, 1)?;
                let name = match names.get(name) {
                    Some(n) => n.clone(),
                    None => {
                        let n: Arc<str> = name.into();
                        names.insert(n.clone());
                        n
                    }
                };
                let row = (name, must(r, 2)?, maybe(r, 4)?.map(String::from));
                refs.push(text(r, 0)?, must(r, 3)?, row);
                Ok(())
            },
        )?;
        let mut power = Power::default();
        let mut raw_tx = Cells::new(&b);
        each(
            c,
            "SELECT rx_call, rx_grid, snr, at, mode FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at < ? AND snr IS NOT NULL",
            params![self.call, b, fs, ts],
            |r| {
                let (rx, grid, snr, when, mode) = (
                    text(r, 0)?,
                    text(r, 1)?,
                    must(r, 2)?,
                    must(r, 3)?,
                    maybe(r, 4)?,
                );
                let ms = when * 1000.0;
                if !at.in_station(station, ms) {
                    return Ok(());
                }
                let mut near: Vec<_> = refs
                    .near(rx, when, 300.0)
                    .filter(|(_, x)| mode_ok(mode, x.2.as_deref()))
                    .collect();
                if near.is_empty() {
                    return Ok(());
                }
                let Some((w, measured)) = tx.power_at(ms) else {
                    power.none += 1;
                    return Ok(());
                };
                if measured {
                    power.measured += 1;
                } else {
                    power.set_only += 1;
                }
                // each neighbor once: its report nearest in time
                near.sort_by(|x, y| {
                    (x.0 - when)
                        .abs()
                        .partial_cmp(&(y.0 - when).abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let mut seen = HashSet::new();
                let g = at.path(ms, grid);
                for (_, x) in near {
                    if seen.insert(x.0.clone()) {
                        raw_tx.push(adj100(snr, w) - x.1, &x.0, rx, ms, g);
                    }
                }
                Ok(())
            },
        )?;
        // WSPR: same receiver, same 2-minute slot, both declared powers
        let mut raw_w = Cells::new(&b);
        each(
            c,
            "SELECT w.rx_call, w.rx_grid, w.at, (w.snr - w.dbm) - (r.snr - r.dbm) AS d, r.ref_call FROM perf_wspr w JOIN perf_wspr_ref r
               ON r.at = w.at AND r.band = w.band AND r.rx_call = w.rx_call WHERE w.band = ? AND w.at >= ? AND w.at < ? AND w.dbm IS NOT NULL",
            params![b, s.from, s.to],
            |r| {
                let ms = must(r, 2)?;
                if at.in_station(station, ms) {
                    let g = at.path(ms, text(r, 1)?);
                    raw_w.push(must(r, 3)?, text(r, 4)?, text(r, 0)?, ms, g);
                }
                Ok(())
            },
        )?;
        // receive: the same sender decoded by us and by a neighbor receiver within 30 seconds, same mode
        let mut rrefs: BySlot<(Arc<str>, f64, Option<String>)> = BySlot::default();
        let mut any = false;
        each(
            c,
            "SELECT sender, rx_call, snr, at, mode FROM psk_ref_rx WHERE band = ? AND at >= ? AND at < ?",
            params![b, fs - 60.0, ts + 60.0],
            |r| {
                let name = text(r, 1)?;
                let name = match names.get(name) {
                    Some(n) => n.clone(),
                    None => {
                        let n: Arc<str> = name.into();
                        names.insert(n.clone());
                        n
                    }
                };
                let row = (name, must(r, 2)?, maybe(r, 4)?.map(String::from));
                rrefs.push(text(r, 0)?, must(r, 3)?, row);
                any = true;
                Ok(())
            },
        )?;
        let mut grid_of: HashMap<Arc<str>, String> = HashMap::new();
        let mut both: Vec<(Arc<str>, f64, f64, Arc<str>)> = vec![];
        if any {
            each(
                c,
                "SELECT call, grid, snr, at, mode FROM perf_rx WHERE band = ? AND at >= ? AND at < ?",
                params![b, s.from, s.to],
                |r| {
                    let call = text(r, 0)?;
                    if !rrefs.knows(call) {
                        return Ok(());
                    }
                    let ms = must(r, 3)?;
                    if !at.in_station(station, ms) {
                        return Ok(());
                    }
                    let call: Arc<str> = match names.get(call) {
                        Some(n) => n.clone(),
                        None => {
                            let n: Arc<str> = call.into();
                            names.insert(n.clone());
                            n
                        }
                    };
                    let grid = text(r, 1)?;
                    if !grid.is_empty() {
                        grid_of.insert(call.clone(), grid.to_string());
                    }
                    let (snr, mode) = (must(r, 2)?, maybe(r, 4)?);
                    for (_, x) in rrefs.near(&call, ms / 1000.0, 30.0) {
                        if mode_ok(mode, x.2.as_deref()) {
                            both.push((call.clone(), ms, snr - x.1, x.0.clone()));
                        }
                    }
                    Ok(())
                },
            )?;
        }
        let mut raw_rx = Cells::new(&b);
        for (call, ms, v, nbr) in &both {
            let g = at.path(*ms, grid_of.get(call).map_or("", String::as_str));
            raw_rx.push(*v, nbr, call, *ms, g);
        }
        Ok(BandData {
            psk: raw_tx.finish(),
            wspr: raw_w.finish(),
            rx: raw_rx.finish(),
            power,
        })
    }

    fn context(&mut self, s: &Span, band: &str) -> Result<Context, Unread> {
        let b = band.to_uppercase();
        let station = s.station.as_deref();
        let log = self.tx_log(s, &b)?;
        let (c, at) = (self.c, &mut self.at);
        let (fs, ts) = seconds(s);
        let tx_buckets: Vec<i64> = log
            .tx()
            .map(|t| (t.start / 600_000.0).floor() as i64)
            .collect();
        let bucket = |ms: f64| (ms / 600_000.0).floor() as i64;

        let mut psk = Summary::default();
        let mut psk_buckets: HashSet<i64> = tx_buckets.iter().copied().collect();
        each(
            c,
            "SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at < ?",
            params![self.call, b, fs, ts],
            |r| {
                let ms = must(r, 3)? * 1000.0;
                if !at.in_station(station, ms) {
                    return Ok(());
                }
                let snr = num(r, 2)?;
                let adj = snr.and_then(|snr| log.power_at(ms).map(|p| adj100(snr, p.0)));
                psk_buckets.insert(bucket(ms));
                psk.add(&Hit {
                    call: text(r, 0)?,
                    at: ms,
                    snr,
                    adj,
                    grid: text(r, 1)?,
                });
                Ok(())
            },
        )?;
        let mut rbn = Summary::default();
        each(
            c,
            "SELECT skimmer, snr, at FROM perf_rbn WHERE band = ? AND at >= ? AND at < ?",
            params![b, s.from, s.to],
            |r| {
                let ms = must(r, 2)?;
                if at.in_station(station, ms) {
                    rbn.add(&Hit {
                        call: text(r, 0)?,
                        at: ms,
                        snr: num(r, 1)?,
                        adj: None,
                        grid: "",
                    });
                }
                Ok(())
            },
        )?;
        let mut wspr = Summary::default();
        each(
            c,
            "SELECT rx_call, rx_grid, snr, dbm, at FROM perf_wspr WHERE band = ? AND at >= ? AND at < ?",
            params![b, s.from, s.to],
            |r| {
                let ms = must(r, 4)?;
                if at.in_station(station, ms) {
                    let snr = must(r, 2)?;
                    wspr.add(&Hit {
                        call: text(r, 0)?,
                        at: ms,
                        snr: Some(snr),
                        adj: num(r, 3)?.map(|dbm| snr - (dbm - 50.0)),
                        grid: text(r, 1)?,
                    });
                }
                Ok(())
            },
        )?;
        let mut rx = Summary::default();
        let mut rx_buckets: HashSet<i64> = HashSet::new();
        each(
            c,
            "SELECT call, grid, snr, at FROM perf_rx WHERE band = ? AND at >= ? AND at < ?",
            params![b, s.from, s.to],
            |r| {
                let ms = must(r, 3)?;
                if at.in_station(station, ms) {
                    rx_buckets.insert(bucket(ms));
                    rx.add(&Hit {
                        call: text(r, 0)?,
                        at: ms,
                        snr: num(r, 2)?,
                        adj: None,
                        grid: text(r, 1)?,
                    });
                }
                Ok(())
            },
        )?;
        let rx = rx.finish(rx_buckets.len(), at);
        let mut tune = vec![];
        each(
            c,
            "SELECT at, watts, points FROM perf_tune WHERE band = ? AND at >= ? AND at < ? ORDER BY at",
            params![b, s.from, s.to],
            |r| {
                let points: Value = jsutil::js_value(text(r, 2)?).ok_or(Unread)?;
                let points = points
                    .as_array()
                    .ok_or(Unread)?
                    .iter()
                    .map(|p| {
                        if p.is_null() {
                            return Err(Unread);
                        }
                        let mut m = Map::new();
                        for k in ["freq", "swr"] {
                            if let Some(v) = p.get(k) {
                                m.insert(k.into(), v.clone());
                            }
                        }
                        Ok(Value::Object(m))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                tune.push(json!({
                    "at": iso_from_ms(must(r, 0)? as i64),
                    "watts": num(r, 1)?.map(jsutil::Num),
                    "points": points,
                }));
                Ok(())
            },
        )?;
        let qsos: i64 = c.query_row(
            "SELECT COUNT(*) n FROM qsos WHERE upper(band) = ? AND ts >= ? AND ts < ?",
            params![b, iso_from_ms(s.from as i64), iso_from_ms(s.to as i64)],
            |r| r.get(0),
        )?;
        let hours = active_hours(tx_buckets.iter().copied().chain(rx_buckets.iter().copied()));
        Ok(Context {
            tx: tx_figures(log.tx()),
            psk: psk.finish(psk_buckets.len(), at),
            rbn: rbn.finish(0, at),
            wspr: wspr.finish(0, at),
            rx,
            tune,
            qsos,
            active_minutes: hours.iter().sum(),
            hours,
        })
    }

    fn solar(&mut self, from: f64, to: f64) -> Result<Solar, Unread> {
        let mut rows = vec![];
        each(
            self.c,
            "SELECT sfi, a, k FROM perf_solar WHERE at >= ? AND at < ?",
            params![(from / 3_600_000.0).floor() * 3_600_000.0, to],
            |r| {
                rows.push([num(r, 0)?, num(r, 1)?, num(r, 2)?]);
                Ok(())
            },
        )?;
        Ok(perf::solar(&rows))
    }

    fn bands_in(&mut self, from: f64, to: f64) -> Result<Vec<String>, Unread> {
        let mut out = vec![];
        each(
            self.c,
            "SELECT band FROM perf_tx WHERE start >= ? AND start < ? UNION SELECT band FROM perf_rx WHERE at >= ? AND at < ?
             UNION SELECT upper(band) FROM psk_reports WHERE call = ? AND at >= ? AND at < ? UNION SELECT band FROM perf_wspr WHERE at >= ? AND at < ?",
            params![from, to, from, to, self.call, (from / 1000.0).floor(), (to / 1000.0).ceil(), from, to],
            |r| {
                if let Some(b) = maybe(r, 0)?.filter(|b| !b.is_empty()) {
                    // a band with no number in front sorts as the engine happens to: not copied
                    perf::band_number(b).ok_or(Unread)?;
                    out.push(b.to_string());
                }
                Ok(())
            },
        )?;
        Ok(out)
    }
}

/// A span and a band.
type Piece = (u64, u64, Option<String>, String);

/// The log read by several threads: the bands and days of one question do not depend on each other.
struct Ahead<'a> {
    log: Log<'a>,
    app: &'a AppState,
    stations: &'a [Station],
    tz: Option<&'a str>,
    data: HashMap<Piece, BandData>,
    raw: HashMap<Piece, Context>,
}

/// At most this many threads for one question: the radio's work goes on beside it.
const THREADS: usize = 4;

fn piece(s: &Span, band: &str) -> Piece {
    (
        s.from.to_bits(),
        s.to.to_bits(),
        s.station.clone(),
        band.to_uppercase(),
    )
}

impl Source for Ahead<'_> {
    type Error = Unread;

    fn ahead(&mut self, need: Vec<(Span, String, bool)>) -> Result<(), Unread> {
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(THREADS)
            .min(need.len());
        if threads < 2 {
            return Ok(());
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let one = || -> Result<Vec<(Piece, BandData, Option<Context>)>, Unread> {
            let c = self.app.db.ready().ok_or(Unread)?;
            let tx = c.unchecked_transaction()?;
            let mut log = Log {
                c: &tx,
                call: self.log.call.clone(),
                at: Where::new(self.stations, self.tz),
            };
            let mut out = vec![];
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((s, band, raw)) = need.get(i) else {
                    return Ok(out);
                };
                let data = log.band_data(s, band)?;
                let raw = if *raw {
                    Some(log.context(s, band)?)
                } else {
                    None
                };
                out.push((piece(s, band), data, raw));
            }
        };
        let parts = std::thread::scope(|t| {
            let all: Vec<_> = (0..threads).map(|_| t.spawn(one)).collect();
            all.into_iter()
                .map(|h| h.join().unwrap_or(Err(Unread)))
                .collect::<Result<Vec<_>, _>>()
        })?;
        for (k, data, raw) in parts.into_iter().flatten() {
            if let Some(raw) = raw {
                self.raw.insert(k.clone(), raw);
            }
            self.data.insert(k, data);
        }
        Ok(())
    }

    fn band_data(&mut self, s: &Span, band: &str) -> Result<BandData, Unread> {
        match self.data.remove(&piece(s, band)) {
            Some(d) => Ok(d),
            None => self.log.band_data(s, band),
        }
    }

    fn context(&mut self, s: &Span, band: &str) -> Result<Context, Unread> {
        match self.raw.remove(&piece(s, band)) {
            Some(c) => Ok(c),
            None => self.log.context(s, band),
        }
    }

    fn solar(&mut self, from: f64, to: f64) -> Result<Solar, Unread> {
        self.log.solar(from, to)
    }

    fn bands_in(&mut self, from: f64, to: f64) -> Result<Vec<String>, Unread> {
        self.log.bands_in(from, to)
    }
}

// ── The questions ────────────────────────────────────────────────────────────────────────────────────────────

/// `Object.fromEntries(url.searchParams)`: the last value of a name.
fn last<'q>(q: &'q [(String, String)], k: &str) -> &'q str {
    q.iter().rev().find(|(n, _)| n == k).map_or("", |(_, v)| v)
}

fn bands_asked(q: &[(String, String)]) -> Vec<String> {
    last(q, "band")
        .split(',')
        .map(jsutil::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Job {
    Compare,
    Score,
    Daily,
}

/// One question worked out: its JSON. Err(None) forwards it.
fn work(a: &AppState, job: Job, q: &[(String, String)]) -> Result<Vec<u8>, Option<Reply>> {
    let stations: Vec<Station> = a.stations().ok_or(None)?;
    let tz = a.tz();
    let c = a.db.ready().ok_or(None)?;
    let tx = c.unchecked_transaction().map_err(|_| None)?;
    let rows = variant_rows(&tx).map_err(|_| None)?;
    if rows.iter().any(|r| strict_time(&r.effective).is_none()) {
        return Err(None);
    }
    let now = now_ms();
    let vs = list_variants(rows, &iso_from_ms(now));
    let call = live_station(&stations, &a.today())
        .or(stations.first())
        .map(|s| s.callsign.clone())
        .unwrap_or_default();
    let mut log = Ahead {
        log: Log {
            c: &tx,
            call,
            at: Where::new(&stations, tz.as_deref()),
        },
        app: a,
        stations: &stations,
        tz: tz.as_deref(),
        data: HashMap::new(),
        raw: HashMap::new(),
    };
    let refused = |e: Refused| match e {
        Refused::Bad(m) => Some(Reply::json(400, &json!({ "error": m }))),
        Refused::Forward => None,
    };
    let period =
        |s: &str| parse_period(s, &vs, now as f64, tz.as_deref(), &strict_time).map_err(refused);
    let unread = |_: Unread| None;
    let asked = bands_asked(q);
    let out = match job {
        Job::Compare => {
            let (pa, pb) = (period(last(q, "a"))?, period(last(q, "b"))?);
            if asked.iter().any(|b| perf::band_number(b).is_none()) {
                return Err(None);
            }
            let v = compare(&mut log, &vs, now as f64, pa, pb, &asked).map_err(unread)?;
            jsutil::to_json_vec(&v)
        }
        Job::Score => {
            let p = period(last(q, "p"))?;
            if asked.iter().any(|b| perf::band_number(b).is_none()) {
                return Err(None);
            }
            let v = scorecard(&mut log, &vs, now as f64, p, &asked).map_err(unread)?;
            jsutil::to_json_vec(&v)
        }
        Job::Daily => {
            let band = last(q, "band").to_uppercase();
            let days = jsutil::number(last(q, "days"));
            let days = if days == 0.0 || days.is_nan() {
                60.0
            } else {
                days
            };
            let days = days.clamp(2.0, 366.0);
            if days.fract() != 0.0 {
                return Err(None);
            }
            let v = daily(&mut log, &band, days as i64, now, tz.as_deref())
                .map_err(unread)?
                .ok_or(None)?;
            #[derive(serde::Serialize)]
            struct Answer {
                band: String,
                days: Vec<perf::Day>,
            }
            jsutil::to_json_vec(&Answer { band, days: v })
        }
    };
    out.map_err(|_| None)
}

fn whole(body: Vec<u8>) -> Reply {
    let mut r = Reply::json(200, &Value::Null);
    r.body = body;
    r
}

async fn heavy(app: &Arc<AppState>, job: Job, q: &[(String, String)]) -> Option<Reply> {
    if job == Job::Daily && !is_band(&last(q, "band").to_uppercase()) {
        return Some(Reply::json(400, &json!({ "error": "band, e.g. 40M" })));
    }
    // the key of `offload`: the question and its values, a name given twice with its last
    let mut m = Map::new();
    for (k, v) in q {
        m.insert(k.clone(), json!(v));
    }
    let key = format!("{}|{}", job as u8, Value::Object(m.clone()));
    let (a, q2) = (app.clone(), q.to_vec());
    let body = match app
        .perf_kept
        .get(key, Duration::from_secs(60), move || work(&a, job, &q2))
        .await
    {
        Ok(b) => b,
        Err(reply) => return reply,
    };
    if job != Job::Daily {
        return Some(whole(body.to_vec()));
    }
    // the variants are read afresh
    let a = app.clone();
    let vs = tokio::task::spawn_blocking(move || a.db.ready().and_then(|c| variants(&c).ok()))
        .await
        .ok()??;
    let mut out = body.to_vec();
    out.pop();
    out.extend_from_slice(b",\"variants\":");
    out.extend(jsutil::to_json_vec(&vs).ok()?);
    out.push(b'}');
    Some(whole(out))
}

// ── PSK Reporter ─────────────────────────────────────────────────────────────────────────────────────────────

/// `pskView` without what the polling is doing: the JSON before and after that part.
fn psk_view(
    a: &AppState,
    minutes: f64,
    band: Option<&str>,
    mode: Option<&str>,
) -> Option<(Vec<u8>, Vec<u8>)> {
    let stations = a.stations()?;
    let c = a.db.ready()?;
    let st = live_station(&stations, &a.today());
    let call = st
        .or(stations.first())
        .map(|s| s.callsign.clone())
        .unwrap_or_default();
    let me = st.and_then(|s| w1giv_core::geo::grid_to_lat_lon(&s.grid));
    let minutes = minutes.clamp(5.0, 7.0 * 1440.0); // never NaN: psk() reads that as 60
    let now = now_ms();
    let since = (now as f64 / 1000.0).floor() - minutes * 60.0;
    let mut sql = String::from(
        "SELECT rx_call, rx_grid, freq, band, mode, snr, at, dxcc FROM psk_reports WHERE call = ? AND at >= ?\n    ",
    );
    let mut args: Vec<rusqlite::types::Value> = vec![call.clone().into(), since.into()];
    if let Some(b) = band {
        sql += "AND upper(band) = upper(?)";
        args.push(b.to_string().into());
    }
    sql += " ";
    if let Some(m) = mode {
        sql += "AND upper(mode) = upper(?)";
        args.push(m.to_string().into());
    }
    sql += " ORDER BY at DESC";
    let mut rows = vec![];
    each(&c, &sql, rusqlite::params_from_iter(args), |r| {
        rows.push(w1giv_core::psk::Row {
            rx_call: text(r, 0)?.to_string(),
            rx_grid: text(r, 1)?.to_string(),
            freq: num(r, 2)?,
            band: text(r, 3)?.to_string(),
            mode: text(r, 4)?.to_string(),
            snr: num(r, 5)?,
            at: must(r, 6)?,
            dxcc: text(r, 7)?.to_string(),
        });
        Ok(())
    })
    .ok()?;
    let lists = w1giv_core::psk::view(&rows, me, since, now);
    let from = st.map(|s| {
        json!({ "grid": s.grid, "lat": me.map(|p| jsutil::Num(p.lat)), "lon": me.map(|p| jsutil::Num(p.lon)) })
    });
    let mut head = jsutil::to_json_vec(&json!({
        "enabled": a.settings.var("W1GIV_PSK") != Some("off"),
        "call": call,
        "from": from,
        "minutes": jsutil::Num(minutes),
    }))
    .ok()?;
    head.pop();
    head.push(b',');
    let tail = jsutil::to_json_vec(&lists).ok()?;
    Some((head, tail.get(1..)?.to_vec()))
}

async fn psk(app: &Arc<AppState>, q: &[(String, String)]) -> Option<Reply> {
    let first = |k: &str| query_get(q, k).filter(|v| !v.is_empty());
    let minutes = first("minutes").map_or(0.0, |v| jsutil::number(&v));
    let minutes = if minutes == 0.0 || minutes.is_nan() {
        60.0
    } else {
        minutes
    };
    let (band, mode) = (first("band"), first("mode"));
    let a = app.clone();
    let work = move || {
        let (head, tail) = psk_view(&a, minutes, band.as_deref(), mode.as_deref()).ok_or(None)?;
        // kept with a NUL between the halves (JSON holds none)
        let mut v = head;
        v.push(0);
        v.extend(tail);
        Ok::<_, Option<Reply>>(v)
    };
    let body = if minutes <= 360.0 {
        Arc::new(tokio::task::spawn_blocking(work).await.ok()?.ok()?)
    } else {
        let key = jsutil::to_json(&json!([minutes, first("band"), first("mode")])).ok()?;
        app.psk_kept
            .get(key, Duration::from_secs(10), work)
            .await
            .ok()?
    };
    let cut = body.iter().position(|b| *b == 0)?;
    let mut out = body[..cut].to_vec();
    let polling = app.psk.lock().unwrap().polling();
    out.extend_from_slice(polling.as_bytes());
    out.push(b',');
    out.extend_from_slice(&body[cut + 1..]);
    Some(whole(out))
}

pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    match req.path.as_str() {
        "/api/perf/compare" => heavy(app, Job::Compare, &req.query).await,
        "/api/perf/score" => heavy(app, Job::Score, &req.query).await,
        "/api/perf/daily" => heavy(app, Job::Daily, &req.query).await,
        "/api/psk" => psk(app, &req.query).await,
        "/api/perf/status" => status(app).await,
        "/api/perf/variants" => {
            let a = app.clone();
            tokio::task::spawn_blocking(move || {
                let c = a.db.ready()?;
                let v = variants(&c).ok()?;
                Some(Reply::json(200, &json!({ "variants": v })))
            })
            .await
            .ok()?
        }
        _ => None,
    }
}

// ── Writing variants ─────────────────────────────────────────────────────────────────────────────────────────

struct Body {
    station: String,
    antenna_id: Option<i64>,
    name: String,
    details: String,
    bands: String,
    effective: String,
    notes: String,
}

enum Change {
    Add(Body),
    Put(i64, Body),
    Delete(i64),
}

/// `variantBody`. Err(None): a value whose `String()`, `Number()` or `Date.parse` is not copied here.
fn variant_body(b: &Value, live: &str) -> Result<Body, Option<String>> {
    let m = b.as_object().ok_or(None)?;
    // `String(b.x ?? '')` of a text or nothing
    let string = |k: &str| match m.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(None::<String>),
    };
    let cut = |s: String, n: usize| {
        let out = jsutil::slice16(&s, 0, n);
        // a cut through an emoji leaves half of it in JavaScript
        s.starts_with(&out).then_some(out).ok_or(None::<String>)
    };
    let name = jsutil::trim(&string("name")?).to_string();
    if name.is_empty() {
        return Err(Some(
            "name: what the antenna setup is, e.g. \"Dipole, flat top at 25 ft\"".into(),
        ));
    }
    let eff = jsutil::trim(&string("effective")?).to_string();
    if eff.is_empty() {
        return Err(Some("effective: a date or date-time".into()));
    }
    let t = strict_time(&eff).ok_or(None)?;
    let mut bands = vec![];
    if let Some(Value::Array(list)) = m.get("bands") {
        for x in list {
            let Value::String(x) = x else {
                return Err(None);
            };
            if !x.is_ascii() {
                return Err(None);
            }
            let x: String = x
                .to_ascii_uppercase()
                .chars()
                .filter(|c| !c.is_ascii_whitespace() && *c != '\u{b}')
                .collect();
            if is_band(&x) {
                bands.push(x);
            }
        }
    }
    let station = string("station")?;
    let antenna = match m.get("antennaId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => Some(jsutil::number(s)),
        Some(Value::Number(n)) => n.as_f64(),
        _ => return Err(None),
    };
    // Number.isInteger; past 2^53 the stored form is not copied
    let antenna_id = match antenna {
        Some(a) if a.is_finite() && a.fract() == 0.0 => {
            if a.abs() > 9_007_199_254_740_991.0 {
                return Err(None);
            }
            Some(a as i64)
        }
        _ => None,
    };
    Ok(Body {
        station: if station.is_empty() {
            live.to_string()
        } else {
            station
        },
        antenna_id,
        name: cut(name, 120)?,
        details: cut(string("details")?, 2000)?,
        bands: bands.join(","),
        effective: iso_from_ms(t),
        notes: cut(string("notes")?, 2000)?,
    })
}

fn apply(c: &Connection, change: &Change) -> rusqlite::Result<(u16, Value)> {
    let list = |c: &Connection| -> rusqlite::Result<Value> {
        Ok(serde_json::to_value(variants(c)?).unwrap_or(Value::Null))
    };
    Ok(match change {
        Change::Add(v) => {
            c.execute(
                "INSERT INTO perf_variants (station, antenna_id, name, details, bands, effective, notes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![v.station, v.antenna_id, v.name, v.details, v.bands, v.effective, v.notes, iso_from_ms(now_ms())],
            )?;
            let id = c.last_insert_rowid();
            (200, json!({ "id": id, "variants": list(c)? }))
        }
        Change::Put(id, v) => {
            let n = c.execute(
                "UPDATE perf_variants SET station = ?, antenna_id = ?, name = ?, details = ?, bands = ?, effective = ?, notes = ? WHERE id = ?",
                params![v.station, v.antenna_id, v.name, v.details, v.bands, v.effective, v.notes, id],
            )?;
            if n == 0 {
                return Ok((404, json!({ "error": "no such variant" })));
            }
            (200, json!({ "variants": list(c)? }))
        }
        Change::Delete(id) => {
            c.execute("DELETE FROM perf_variants WHERE id = ?", [id])?;
            (200, json!({ "variants": list(c)? }))
        }
    })
}

/// POST, PUT and DELETE of a variant.
pub async fn write(app: &Arc<AppState>, req: &Req, ct: Option<&str>, body: Vec<u8>) -> Out {
    let reply = |status: u16, v: Value| Out::Reply(Reply::json(status, &v), false);
    if req.path == "/api/perf/import-all" {
        return import_all(app, ct, body).await;
    }
    let change = if req.method == Method::DELETE {
        let Some(id) = variant_id(&req.path) else {
            return Out::Forward;
        };
        Change::Delete(id)
    } else {
        let json_type = ct.is_some_and(|t| {
            t.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        });
        // `obj(c)`: a text body, an empty one, a number or null is refused; a list has none of the fields
        let value = if !json_type || body.is_empty() {
            Value::Null
        } else {
            match std::str::from_utf8(&body)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(t).ok())
            {
                Some(Value::Array(_)) => Value::Object(serde_json::Map::new()),
                Some(v) => v,
                None => return Out::Forward,
            }
        };
        if !value.is_object() {
            return reply(400, json!({ "error": "send JSON" }));
        }
        let Some(stations) = app.stations() else {
            return Out::Forward;
        };
        let live = live_station(&stations, &app.today())
            .map(|s| s.id.clone())
            .unwrap_or_default();
        match variant_body(&value, &live) {
            Ok(v) => match variant_id(&req.path) {
                Some(id) => Change::Put(id, v),
                None => Change::Add(v),
            },
            Err(Some(m)) => return reply(400, json!({ "error": m })),
            Err(None) => return Out::Forward,
        }
    };
    let _lock = WRITE_LOCK.lock().await;
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let Some(mut c) = a.db.open_write() else {
            return Out::Forward;
        };
        if !has_table(&c, "perf_variants") {
            return Out::Forward;
        }
        let done = (|| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let v = apply(&tx, &change)?;
            tx.commit()?;
            Ok::<_, rusqlite::Error>(v)
        })();
        match done {
            Ok((status, v)) => {
                if status == 200 {
                    a.perf_kept.forget();
                }
                reply(status, v)
            }
            Err(e) => {
                let m = e.to_string();
                if m.contains("database is locked") || m.contains("database table is locked") {
                    reply(503, json!({ "error": BUSY }))
                } else {
                    reply(500, json!({ "error": m }))
                }
            }
        }
    })
    .await
    .unwrap_or(Out::Forward)
}

// ── What has been collected ──────────────────────────────────────────────────────────────────────────────────

/// GET /api/perf/status: per source the rows, the first and the latest (kept a minute, as the TypeScript server keeps
/// it), and the WSPR poll's state (the TypeScript server runs that poll and leaves its state in `state`).
async fn status(app: &Arc<AppState>) -> Option<Reply> {
    let a = app.clone();
    let sources = match app
        .perf_kept
        .get("status".into(), Duration::from_secs(60), move || {
            sources(&a).ok_or(None)
        })
        .await
    {
        Ok(s) => s,
        Err(reply) => return reply,
    };
    let a = app.clone();
    let wspr = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
        let c = a.db.ready()?;
        let v = match crate::db::get_state(&c, "perf.wspr") {
            Some(t) => crate::db::js_value(&t)?,
            None => json!({ "okAt": null, "error": null }),
        };
        jsutil::to_json_vec(&v).ok()
    })
    .await
    .ok()??;
    let mut out = b"{\"sources\":".to_vec();
    out.extend_from_slice(&sources);
    out.extend_from_slice(b",\"wspr\":");
    out.extend(wspr);
    out.push(b'}');
    Some(whole(out))
}

/// `collectionStatus`. None: a table it makes on first use is not there yet.
fn sources(app: &AppState) -> Option<Vec<u8>> {
    let stations = app.stations()?;
    let c = app.db.ready()?;
    let call = live_station(&stations, &app.today())
        .map(|s| s.callsign.clone())
        .unwrap_or_default();
    let tx = c.unchecked_transaction().ok()?;
    #[rustfmt::skip]
    let asked: [(&str, &str, bool, i64); 11] = [
        ("PSK Reporter (who heard you)", "FROM psk_reports WHERE call = ?", true, 1000),
        ("Reverse Beacon (CW skimmers)", "FROM perf_rbn", false, 1),
        ("WSPR (wspr.live)", "FROM perf_wspr", false, 1),
        ("Decodes you heard (WSJT-X)", "FROM perf_rx", false, 1),
        ("Transmissions (power, SWR, ALC)", "FROM perf_tx", false, 1),
        ("Tune checks", "FROM perf_tune", false, 1),
        ("Neighbors heard by the same receivers (PSK)", "FROM psk_ref_tx", false, 1000),
        ("Neighbor receivers (PSK)", "FROM psk_ref_rx", false, 1000),
        ("Neighbor queries (time covered)", "FROM psk_ref_cov", false, 1000),
        ("WSPR neighbors, same slot and receiver", "FROM perf_wspr_ref", false, 1),
        ("Solar conditions (hourly)", "FROM perf_solar", false, 1),
    ];
    let mut sources = vec![];
    for (name, from, mine, scale) in asked {
        let (first, last) = match name {
            "Transmissions (power, SWR, ALC)" => ("start", "start"),
            "Neighbor queries (time covered)" => ("from_s", "to_s"),
            _ => ("at", "at"),
        };
        let sql = format!("SELECT COUNT(*), MIN({first}), MAX({last}) {from}");
        let mut st = tx.prepare(&sql).ok()?;
        let args: &[&str] = if mine { &[&call] } else { &[] };
        let (n, first, last): (i64, Option<i64>, Option<i64>) = st
            .query_row(rusqlite::params_from_iter(args), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .ok()?;
        let iso = |x: Option<i64>| x.filter(|x| *x != 0).map(|x| iso_from_ms(x * scale));
        sources.push(json!({ "source": name, "rows": n, "first": iso(first), "last": iso(last) }));
    }
    jsutil::to_json_vec(&Value::Array(sources)).ok()
}

// ── ALL.TXT ──────────────────────────────────────────────────────────────────────────────────────────────────

/// JavaScript's `\s`.
const SPACE: &str = "[\\t\\n\\x0b\\x0c\\r \\u{a0}\\u{1680}\\u{2000}-\\u{200a}\\u{2028}\\u{2029}\\u{202f}\\u{205f}\\u{3000}\\u{feff}]";

static ALL_LINE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE;
    Regex::new(&format!(
        "^([0-9]{{6}})_([0-9]{{6}}){s}+([0-9.]+){s}+(Rx|Tx){s}+([^{inner}]+){s}+(-?[0-9]+){s}+(-?[0-9.]+){s}+([0-9]+){s}+([^\\n\\r\\u{{2028}}\\u{{2029}}]*)$",
        inner = &s[1..s.len() - 1]
    ))
    .unwrap()
});

/// `senderOf`: the sender of an FT8-style message, and its grid if it carries one.
fn sender_of(msg: &str, me: &str) -> (Option<String>, Option<String>) {
    static CALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Z0-9/]*[0-9][A-Z0-9/]*$").unwrap());
    static REPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[RS]?[+-]?[0-9]+$").unwrap());
    static GRID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-R]{2}[0-9]{2}$").unwrap());
    let upper = msg.to_uppercase();
    let w: Vec<&str> = upper
        .split(|c: char| c != '\u{85}' && (c.is_whitespace() || c == '\u{feff}'))
        .filter(|w| !w.is_empty())
        .collect();
    if w.is_empty() {
        return (None, None);
    }
    let is_call = |x: &str| {
        CALL.is_match(x)
            && x.bytes().any(|b| b.is_ascii_uppercase())
            && x.len() >= 3
            && !REPORT.is_match(x)
    };
    let mut i = 1;
    if w[0] == "CQ" {
        i = if w.len() > 2 && !is_call(w[1]) { 2 } else { 1 };
    }
    let call = w
        .get(i)
        .filter(|x| is_call(x))
        .map(|x| x.replace(['<', '>'], ""));
    let grid = w
        .get(i + 1)
        .filter(|g| GRID.is_match(g) && **g != "RR73")
        .map(|g| (*g).to_string());
    if let Some(c) = &call
        && !me.is_empty()
        && *c == me.to_uppercase()
    {
        return (None, None);
    }
    (call, grid)
}

/// One line of ALL.TXT into `perf_rx` or `perf_tx`; the rows added to (rx, tx).
fn import_line(c: &Connection, line: &str, me: &str) -> rusqlite::Result<(usize, usize)> {
    let Some(m) = ALL_LINE.captures(jsutil::trim(line)) else {
        return Ok((0, 0));
    };
    let part = |i: usize| m.get(i).map_or("", |x| x.as_str());
    let (d, t) = (part(1), part(2));
    let n = |s: &str| jsutil::number(s);
    let day = w1giv_core::nets::utc_of(&format!("20{}-{}-{}", &d[0..2], &d[2..4], &d[4..6]));
    let at = day
        + n(&t[0..2]) as i64 * 3_600_000
        + n(&t[2..4]) as i64 * 60_000
        + n(&t[4..6]) as i64 * 1000;
    let mhz = n(part(3));
    if !mhz.is_finite() {
        return Ok((0, 0));
    }
    // `Math.round`
    let dial = (mhz * 1e6 + 0.5).floor();
    let Some(band) = w1giv_core::qso::band_from_freq(Some(&format!("{mhz}"))) else {
        return Ok((0, 0));
    };
    let (dir, mode, msg) = (part(4), part(5), jsutil::trim(part(9)));
    let freq = dial + n(part(8));
    if dir == "Tx" {
        // a transmission already there keeps its measured power
        let added = c
            .prepare_cached("INSERT OR IGNORE INTO perf_tx (start, end, band, freq, mode, msg) VALUES (?, ?, ?, ?, ?, ?)")?
            .execute(params![at, at + 12_640, band.to_uppercase(), freq, mode, msg])?;
        return Ok((0, added));
    }
    let (Some(call), grid) = sender_of(msg, me) else {
        return Ok((0, 0));
    };
    let added = c
        .prepare_cached("INSERT OR IGNORE INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?
        .execute(params![at, band.to_uppercase(), freq, mode, call, grid.unwrap_or_default(), n(part(6)), n(part(7))])?;
    Ok((added, 0))
}

/// POST /api/perf/import-all: decodes and transmissions from WSJT-X's ALL.TXT, 500 lines to a transaction so other
/// saves get in between.
async fn import_all(app: &Arc<AppState>, ct: Option<&str>, body: Vec<u8>) -> Out {
    let reply = |status: u16, v: Value| Out::Reply(Reply::json(status, &v), false);
    let is_json = ct.is_some_and(|t| {
        t.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
    });
    let text = String::from_utf8_lossy(&body).into_owned();
    let text = if is_json {
        let parsed = serde_json::from_str::<Value>(if text.is_empty() { "null" } else { &text });
        match parsed {
            Ok(Value::String(s)) => s,
            Ok(v) => match v.get("text") {
                None | Some(Value::Null) => String::new(),
                Some(v) => w1giv_core::log::js_string(v),
            },
            Err(_) => return Out::Forward,
        }
    } else {
        text
    };
    if text.is_empty() {
        return reply(400, json!({ "error": "send the text of ALL.TXT" }));
    }
    let Some(stations) = app.stations() else {
        return Out::Forward;
    };
    let me = live_station(&stations, &app.today())
        .map(|s| s.callsign.clone())
        .unwrap_or_default();
    // `split(/\r?\n/)`
    let lines: Arc<Vec<String>> = Arc::new(
        text.split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect(),
    );
    let (mut rx, mut tx) = (0, 0);
    for first in (0..lines.len()).step_by(500) {
        let _lock = WRITE_LOCK.lock().await;
        let (a, lines, me) = (app.clone(), lines.clone(), me.clone());
        let done = tokio::task::spawn_blocking(move || {
            let mut c = a.db.open_write()?;
            if !has_table(&c, "perf_rx") || !has_table(&c, "perf_tx") {
                return None;
            }
            Some((|| {
                let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let (mut rx, mut tx) = (0, 0);
                for line in &lines[first..lines.len().min(first + 500)] {
                    let (r, x) = import_line(&t, line, &me)?;
                    rx += r;
                    tx += x;
                }
                t.commit()?;
                Ok::<_, rusqlite::Error>((rx, tx))
            })())
        })
        .await;
        match done {
            Ok(Some(Ok((r, x)))) => {
                rx += r;
                tx += x;
            }
            Ok(None) if first == 0 => return Out::Forward,
            Ok(Some(Err(e))) => {
                let m = e.to_string();
                return if m.contains("locked") {
                    reply(503, json!({ "error": BUSY }))
                } else {
                    reply(500, json!({ "error": m }))
                };
            }
            _ => return reply(500, json!({ "error": "the import stopped" })),
        }
    }
    reply(200, json!({ "rx": rx, "tx": tx }))
}
