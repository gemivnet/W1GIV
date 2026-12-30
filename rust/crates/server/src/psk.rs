//! PSK Reporter, the unit `psk` of `W1GIV_RUST_OWNS`: the polling loop and the live MQTT feed of `src/features/psk.ts`,
//! and what they are doing, which `GET /api/psk` shows (`routes/perf.rs`). One query per 5 minutes in all (their
//! limit): our own reports, a transmit-side neighbor query, our own again, the receive side.
//!
//! Variables, read as the TypeScript server reads them: `W1GIV_PSK` (`off`), `W1GIV_PSK_URL`, `W1GIV_PSK_NEIGHBOURS`
//! (`off`), `W1GIV_PSK_MQTT` (`off` or host:port), and for tests `W1GIV_PSK_FIRST_MS` (5 s) and `W1GIV_PSK_EVERY_MS`
//! (5 minutes). Nothing stored is ever removed.

use crate::db::has_table;
use crate::routes::write::WRITE_LOCK;
use crate::state::AppState;
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use w1giv_core::config::Station;
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;
use w1giv_core::psk::{self as core, mqtt};
use w1giv_core::qso::{band_edges, band_from_freq};
use w1giv_core::stations::live_station;

const URL: &str = "https://retrieve.pskreporter.info/query";
const BROKER: &str = "mqtt.pskreporter.info:1883";
const UA: &str = "w1giv-station-console";

/// `SubState` of the live feed.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Sub {
    pub connected: bool,
    pub since: Option<String>,
    #[serde(rename = "lastMessage")]
    pub last_message: Option<String>,
    pub error: Option<String>,
    pub tries: u64,
}

/// What the TypeScript module keeps in `pskState`.
#[derive(Default)]
pub struct Mem {
    ok_at: Option<String>,
    error: Option<String>,
    next_at: i64,
    neighbours: Option<Value>,
    live: Option<Sub>,
}

impl Mem {
    /// `"okAt":…,"error":…,"neighbours":…,"live":…,"nextAt":…`, the middle of an answer.
    pub fn polling(&self) -> String {
        let next = (self.next_at != 0).then(|| iso_from_ms(self.next_at));
        let j = |v: Value| jsutil::to_json(&v).unwrap_or_else(|_| "null".into());
        format!(
            "\"okAt\":{},\"error\":{},\"neighbours\":{},\"live\":{},\"nextAt\":{}",
            j(json!(self.ok_at)),
            j(json!(self.error)),
            j(json!(self.neighbours)),
            jsutil::to_json(&self.live).unwrap_or_else(|_| "null".into()),
            j(json!(next)),
        )
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `Math.random()`, as much as picking a receiver or a client id needs.
fn random() -> f64 {
    let n = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    (n >> 11) as f64 / (1u64 << 53) as f64
}

fn on(app: &AppState, name: &str) -> bool {
    app.settings.var(name) != Some("off")
}

fn env_ms(app: &AppState, name: &str, dflt: u64) -> u64 {
    app.settings
        .var(name)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(jsutil::number)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or(dflt, |v| v as u64)
}

/// The live station, and the call reports are asked for.
fn station(app: &AppState) -> (Option<Station>, String) {
    let stations = app.stations().unwrap_or_default();
    let st = live_station(&stations, &app.today()).cloned();
    let call = st
        .as_ref()
        .or(stations.first())
        .map(|s| s.callsign.clone())
        .unwrap_or_default();
    (st, call)
}

/// `ensureRefColumns`: mode and freq in the neighbor tables of an older log, and the coverage table.
pub fn ensure_ref_columns(c: &Connection) -> rusqlite::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    for t in ["psk_ref_tx", "psk_ref_rx"] {
        let cols: Vec<String> = tx
            .prepare(&format!("PRAGMA table_info({t})"))?
            .query_map([], |r| r.get(1))?
            .collect::<Result<_, _>>()?;
        if cols.is_empty() {
            continue;
        }
        if !cols.iter().any(|x| x == "mode") {
            tx.execute_batch(&format!("ALTER TABLE {t} ADD COLUMN mode TEXT"))?;
        }
        if !cols.iter().any(|x| x == "freq") {
            tx.execute_batch(&format!("ALTER TABLE {t} ADD COLUMN freq INTEGER"))?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS psk_ref_cov (kind TEXT NOT NULL, band TEXT NOT NULL, via TEXT NOT NULL DEFAULT '', from_s INTEGER NOT NULL, to_s INTEGER NOT NULL, rows INTEGER NOT NULL, at INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS psk_ref_cov_band ON psk_ref_cov(kind, band, to_s);",
    )?;
    tx.commit()
}

/// A connection for writing, once the TypeScript server has made the tables.
fn writer(app: &AppState) -> Result<Connection, String> {
    let c = app.db.open_write().ok_or("unable to open database file")?;
    if ![
        "psk_reports",
        "psk_ref_tx",
        "psk_ref_rx",
        "perf_tx",
        "perf_rx",
    ]
    .iter()
    .all(|t| has_table(&c, t))
    {
        return Err("the log has no PSK Reporter tables yet".into());
    }
    ensure_ref_columns(&c).map_err(|e| e.to_string())?;
    Ok(c)
}

/// `inChunks`: 500 rows a transaction, other writers in between.
fn in_chunks<T>(
    c: &mut Connection,
    items: &[T],
    mut f: impl FnMut(&Connection, &T) -> rusqlite::Result<usize>,
) -> Result<usize, String> {
    let mut n = 0;
    for chunk in items.chunks(500) {
        let _lock = WRITE_LOCK.blocking_lock();
        (|| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for item in chunk {
                n += f(&tx, item)?;
            }
            tx.commit()
        })()
        .map_err(|e: rusqlite::Error| e.to_string())?;
    }
    Ok(n)
}

/// `encodeURIComponent`.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// The words Node's `fetch` uses for what went wrong, so the error shown is the same.
fn transport_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout".into()
    } else if e.is_body() || e.is_decode() {
        "terminated".into()
    } else {
        "fetch failed".into()
    }
}

/// One query to PSK Reporter: its XML.
async fn query(app: &AppState, query: &str, timeout: u64) -> Result<String, String> {
    let base = app
        .settings
        .var("W1GIV_PSK_URL")
        .filter(|u| !u.is_empty())
        .unwrap_or(URL);
    let res = app
        .http()
        .get(format!("{base}?{query}"))
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(timeout))
        .send()
        .await
        .map_err(|e| transport_error(&e))?;
    if !res.status().is_success() {
        return Err(format!(
            "PSK Reporter answered HTTP {}",
            res.status().as_u16()
        ));
    }
    let bytes = crate::http::read(res, crate::http::FEED)
        .await
        .map_err(|e| e.words(transport_error))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if !text.contains("<receptionReports") {
        let head = jsutil::slice16(text, 0, 80);
        let mut said = String::new();
        for c in head.chars() {
            if jsutil::trim(c.encode_utf8(&mut [0; 4])).is_empty() {
                if !said.ends_with(' ') {
                    said.push(' ');
                }
            } else {
                said.push(c);
            }
        }
        return Err(format!("PSK Reporter sent something else: {said}"));
    }
    Ok(text.to_string())
}

/// `pollPsk`: reports of `call` over the last `seconds`, stored (duplicates ignored).
async fn poll_own(app: &Arc<AppState>, call: &str, seconds: i64) -> Result<usize, String> {
    let q = format!(
        "senderCallsign={}&flowStartSeconds=-{seconds}&rronly=1&noactive=1",
        encode(call)
    );
    let xml = query(app, &q, 60).await?;
    let (a, call) = (app.clone(), call.to_string());
    tokio::task::spawn_blocking(move || {
        let mut c = writer(&a)?;
        in_chunks(&mut c, &core::parse_psk_xml(&xml), |c, r| {
            let band = band_from_freq(Some(&jsutil::number_to_string(r.freq / 1e6))).unwrap_or("");
            c.prepare_cached("INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")?
                .execute(params![call, r.rx_call, r.rx_grid, r.freq, band, r.mode, r.snr, r.at, r.dxcc])
        })
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Tx,
    Rx,
}
impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Tx => "tx",
            Side::Rx => "rx",
        }
    }
}

/// `pollNeighbours`: stations in our grid square judged by the same receivers at the same moment, and the query's
/// coverage window.
#[allow(clippy::too_many_arguments)]
async fn poll_neighbours(
    app: &Arc<AppState>,
    side: Side,
    grid4: &str,
    band: &str,
    me: &str,
    seconds: i64,
    via: &str,
) -> Result<usize, String> {
    let Some((lo, hi)) = band_edges(band) else {
        return Ok(0);
    };
    if !core::is_grid4(grid4, true) || (side == Side::Tx && via.is_empty()) {
        return Ok(0);
    }
    let g = grid4.to_uppercase();
    let who = match side {
        Side::Tx => format!("receiverCallsign={}", encode(&via.to_uppercase())),
        Side::Rx => format!("callsign={g}&modify=grid"),
    };
    let q = format!(
        "{who}&flowStartSeconds=-{seconds}&rronly=1&noactive=1&frange={}-{}",
        jsutil::number_to_string(jsutil::round(lo * 1e6)),
        jsutil::number_to_string(jsutil::round(hi * 1e6))
    );
    let asked = now_ms() / 1000;
    let xml = query(app, &q, 90).await?;
    let a = app.clone();
    let (band, me, via) = (band.to_uppercase(), me.to_string(), via.to_uppercase());
    tokio::task::spawn_blocking(move || {
        let mut c = writer(&a)?;
        let reports = core::parse_ref_xml(&xml);
        let earliest = reports
            .iter()
            .filter_map(|r| r.at)
            .fold(f64::INFINITY, f64::min);
        let in_grid = |loc: &Option<String>| loc.as_deref().unwrap_or("").to_uppercase().starts_with(&g);
        let n = in_chunks(&mut c, &reports, |c, r| {
            let (Some(at), Some(snr)) = (r.at, r.snr) else {
                return Ok(0);
            };
            if r.sender.is_empty() || r.rx.is_empty() {
                return Ok(0);
            }
            let rx_grid = r.rx_grid.as_deref().unwrap_or("");
            match side {
                Side::Tx => {
                    if r.sender == me || !in_grid(&r.sender_grid) {
                        return Ok(0);
                    }
                    c.prepare_cached("INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")?
                        .execute(params![at, band, r.rx, rx_grid, r.sender, r.sender_grid.as_deref().unwrap_or(""), snr, r.mode, r.freq])
                }
                Side::Rx => {
                    if r.rx == me || !in_grid(&r.rx_grid) {
                        return Ok(0);
                    }
                    c.prepare_cached("INSERT OR IGNORE INTO psk_ref_rx (at, band, sender, rx_call, rx_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?
                        .execute(params![at, band, r.sender, r.rx, rx_grid, snr, r.mode, r.freq])
                }
            }
        })?;
        let back = (asked - seconds) as f64;
        let from = if earliest.is_finite() {
            back.max(earliest)
        } else {
            back
        };
        let _lock = WRITE_LOCK.blocking_lock();
        c.execute(
            "INSERT INTO psk_ref_cov (kind, band, via, from_s, to_s, rows, at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![side.name(), band, via, from, asked, n as i64, asked],
        )
        .map_err(|e| e.to_string())?;
        Ok(n)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}

struct Loop {
    last_ok: Option<i64>,
    k: u64,
    rr: [usize; 2],
    asked: HashMap<String, i64>,
}

/// What a neighbor slot asks: the band, how far back, and on the transmit side which receiver. None: nothing.
fn pick(
    app: &AppState,
    l: &mut Loop,
    side: Side,
    call: &str,
) -> Result<Option<(String, i64, String)>, String> {
    let c = writer(app)?;
    let e = |e: rusqlite::Error| e.to_string();
    let now = now_ms();
    let sql = match side {
        Side::Tx => {
            "SELECT band FROM perf_tx WHERE start >= ? GROUP BY +band ORDER BY MAX(start) DESC"
        }
        Side::Rx => "SELECT band FROM perf_rx WHERE at >= ? GROUP BY +band ORDER BY MAX(at) DESC",
    };
    let bands: Vec<String> = c
        .prepare(sql)
        .map_err(e)?
        .query_map([now - 25 * 60_000], |r| r.get(0))
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)?;
    if bands.is_empty() {
        return Ok(None);
    }
    let i = side as usize;
    let band = bands[l.rr[i] % bands.len()].clone();
    l.rr[i] += 1;
    let last: Option<i64> = c
        .query_row(
            "SELECT MAX(to_s) m FROM psk_ref_cov WHERE kind = ? AND band = ?",
            params![side.name(), band],
            |r| r.get(0),
        )
        .map_err(e)?;
    let secs = last
        .filter(|l| *l != 0)
        .map_or(1500, |last| now / 1000 - last + 60)
        .clamp(300, 1500);
    let mut via = String::new();
    if side == Side::Tx {
        let calls: Vec<String> = c
            .prepare("SELECT DISTINCT rx_call FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ?")
            .map_err(e)?
            .query_map(params![call, band, now / 1000 - 1500], |r| r.get(0))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;
        via = core::pick_via(&calls, &l.asked, &band, now, random());
        l.asked.retain(|_, t| now - *t <= 3_600_000);
        if !via.is_empty() {
            l.asked.insert(format!("{band}|{via}"), now);
        }
        if via.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some((band, secs, via)))
}

async fn tick(app: &Arc<AppState>, l: &mut Loop) {
    let (st, call) = station(app);
    let slot = l.k % 4;
    l.k += 1;
    let side = if slot == 1 { Side::Tx } else { Side::Rx };
    let own = |l: &Loop| slot == 0 || slot == 2 || l.last_ok.is_none();
    let done: Result<(), String> = async {
        if own(l) {
            let started = now_ms();
            poll_own(app, &call, core::own_window(l.last_ok, now_ms())).await?;
            l.last_ok = Some(started);
            let mut m = app.psk.lock().unwrap();
            m.ok_at = Some(iso_from_ms(now_ms()));
            m.error = None;
        } else if let Some(st) = &st
            && on(app, "W1GIV_PSK_NEIGHBOURS")
        {
            let Some((band, secs, via)) = pick(app, l, side, &call)? else {
                return Ok(());
            };
            let grid = jsutil::slice16(&st.grid, 0, 4);
            let n = poll_neighbours(app, side, &grid, &band, &call, secs, &via).await?;
            let mut said = json!({ "at": iso_from_ms(now_ms()), "kind": side.name(), "band": band, "stored": n, "error": null });
            if !via.is_empty() {
                said["via"] = json!(via);
            }
            app.psk.lock().unwrap().neighbours = Some(said);
        }
        Ok(())
    }
    .await;
    if let Err(e) = done {
        let mut m = app.psk.lock().unwrap();
        if own(l) {
            m.error = Some(e);
        } else {
            m.neighbours = Some(
                json!({ "at": iso_from_ms(now_ms()), "kind": side.name(), "band": "", "stored": 0, "error": e }),
            );
        }
    }
}

// ── The live feed ────────────────────────────────────────────────────────────────────────────────────────────

/// Whether we heard or sent anything on a band in the last 25 minutes, looked up once in 30 seconds.
type OnBand = HashMap<String, (i64, bool)>;

fn active_on(c: &Connection, seen: &mut OnBand, band: &str, now: i64) -> rusqlite::Result<bool> {
    if let Some((at, yes)) = seen.get(band)
        && now - at < 30_000
    {
        return Ok(*yes);
    }
    let from = now - 25 * 60_000;
    let yes = c
        .prepare_cached("SELECT 1 FROM perf_rx WHERE band = ? AND at >= ? LIMIT 1")?
        .exists(params![band, from])?
        || c.prepare_cached("SELECT 1 FROM perf_tx WHERE band = ? AND start >= ? LIMIT 1")?
            .exists(params![band, from])?;
    seen.insert(band.to_string(), (now, yes));
    Ok(yes)
}

/// `storeSpot`: a report of us, or of a sender in our grid square on a band we are on.
fn store_spot(
    app: &AppState,
    c: &Connection,
    seen: &mut OnBand,
    me: &str,
    grid: &str,
    payload: &str,
) -> rusqlite::Result<()> {
    let now = now_ms();
    let Some(s) = core::parse_spot(payload, now) else {
        return Ok(());
    };
    if s.sender == me.to_uppercase() {
        let dxcc = app
            .cty(c)
            .resolve(&s.rx)
            .map(|r| r.entity)
            .unwrap_or_default();
        c.prepare_cached("INSERT OR IGNORE INTO psk_reports (call, rx_call, rx_grid, freq, band, mode, snr, at, dxcc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")?
            .execute(params![me, s.rx, s.rx_grid, s.freq, s.band, s.mode, s.snr, s.at, dxcc])?;
        return Ok(());
    }
    let ours = jsutil::slice16(grid, 0, 4).to_uppercase();
    if s.snr.is_none()
        || !s.sender_grid.to_uppercase().starts_with(&ours)
        || !active_on(c, seen, s.band, now)?
    {
        return Ok(());
    }
    let mode = Some(s.mode.as_str()).filter(|m| !m.is_empty());
    c.prepare_cached("INSERT OR IGNORE INTO psk_ref_tx (at, band, rx_call, rx_grid, ref_call, ref_grid, snr, mode, freq) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")?
        .execute(params![s.at, s.band, s.rx, s.rx_grid, s.sender, s.sender_grid, s.snr, mode, s.freq])?;
    Ok(())
}

/// A report on the feed is about 250 bytes; one far past that is not a report.
const MAX_SPOT: usize = 2048;
const MAX_QUEUED: usize = 20_000;
const MAX_QUEUED_BYTES: usize = 4 << 20;

/// The spots waiting to be stored, limited by count and by size.
#[derive(Default)]
struct Queue {
    spots: VecDeque<String>,
    bytes: usize,
}

impl Queue {
    fn push(&mut self, payload: &[u8]) {
        if payload.len() > MAX_SPOT || self.spots.len() >= MAX_QUEUED {
            return;
        }
        let s = String::from_utf8_lossy(payload).into_owned();
        if self.bytes + s.len() > MAX_QUEUED_BYTES {
            return;
        }
        self.bytes += s.len();
        self.spots.push_back(s);
    }

    /// The first `n` are in the log.
    fn stored(&mut self, n: usize) {
        for s in self.spots.drain(..n) {
            self.bytes -= s.len();
        }
    }
}

/// Every two seconds the spots gathered go in, 300 to a transaction and up to 10 transactions a turn (`storeQueue`).
/// What does not fit, or meets a busy log, stays queued; with no live station everything waits.
async fn flush(app: Arc<AppState>, queue: Arc<Mutex<Queue>>) {
    let seen = Arc::new(Mutex::new(OnBand::new()));
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(st) = station(&app).0 else { continue };
        for _ in 0..10 {
            // only this task takes from the queue, so what is copied here is still at its head afterwards
            let batch: Vec<String> = queue
                .lock()
                .unwrap()
                .spots
                .iter()
                .take(300)
                .cloned()
                .collect();
            if batch.is_empty() {
                break;
            }
            let n = batch.len();
            let (a, seen, st) = (app.clone(), seen.clone(), st.clone());
            let _lock = WRITE_LOCK.lock().await;
            let done = tokio::task::spawn_blocking(move || -> Result<(), String> {
                let mut c = writer(&a)?;
                let e = |e: rusqlite::Error| e.to_string();
                // the country file, read before the lock is taken
                a.cty(&c);
                // a locked log is not waited for (the TypeScript server waits 40 ms): the spots stay queued
                c.busy_timeout(Duration::from_millis(40)).map_err(e)?;
                let tx = c
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(e)?;
                let mut seen = seen.lock().unwrap();
                for b in &batch {
                    store_spot(&a, &tx, &mut seen, &st.callsign, &st.grid, b).map_err(e)?;
                }
                tx.commit().map_err(e)
            })
            .await;
            if let Ok(Err(e)) = done {
                if e.contains("database is locked") || e.contains("database table is locked") {
                    break;
                }
                eprintln!("psk live: {e}");
            }
            queue.lock().unwrap().stored(n);
        }
    }
}

fn topics(app: &AppState) -> Vec<String> {
    station(app).0.map_or_else(Vec::new, |s| {
        core::live_topics(&s.callsign, &s.grid, on(app, "W1GIV_PSK_NEIGHBOURS"))
    })
}

fn set_live(app: &AppState, f: impl FnOnce(&mut Sub)) {
    if let Some(s) = app.psk.lock().unwrap().live.as_mut() {
        f(s);
    }
}

/// Node's words for a connection that failed.
fn socket_error(e: &std::io::Error, host: &str, port: u16) -> String {
    match e.kind() {
        std::io::ErrorKind::ConnectionRefused => format!("connect ECONNREFUSED {host}:{port}"),
        std::io::ErrorKind::ConnectionReset => "read ECONNRESET".into(),
        _ if e.to_string().contains("failed to lookup") => format!("getaddrinfo ENOTFOUND {host}"),
        _ => e.to_string(),
    }
}

/// One connection until it ends: why (None: the topics changed). `up` is set once subscribed.
async fn connection(
    app: &AppState,
    host: &str,
    port: u16,
    list: &[String],
    queue: &Mutex<Queue>,
    up: &mut Option<i64>,
) -> Option<String> {
    let keepalive = Duration::from_secs(u64::from(mqtt::KEEPALIVE_S));
    let mut ping =
        tokio::time::interval_at(tokio::time::Instant::now() + keepalive / 2, keepalive / 2);
    let mut heard = tokio::time::Instant::now();
    let connect = tokio::net::TcpStream::connect((host, port));
    let mut s = match tokio::time::timeout(keepalive * 2, connect).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Some(socket_error(&e, host, port)),
        Err(_) => return Some("no answer".into()),
    };
    let _ = s.set_nodelay(true);
    let id = format!(
        "w1giv-console-{:08x}",
        (random() * f64::from(u32::MAX)) as u32
    );
    if let Err(e) = s.write_all(&mqtt::connect(&id)).await {
        return Some(socket_error(&e, host, port));
    }
    let mut parser = mqtt::Parser::default();
    let mut buf = vec![0u8; 16 * 1024];
    let joined = list.join("\n");
    loop {
        tokio::select! {
            read = s.read(&mut buf) => {
                let n = match read {
                    Ok(0) => return Some("connection closed".into()),
                    Ok(n) => n,
                    Err(e) => return Some(socket_error(&e, host, port)),
                };
                heard = tokio::time::Instant::now();
                let packets = match parser.push(buf.get(..n).unwrap_or_default()) {
                    Ok(p) => p,
                    Err(e) => return Some(e),
                };
                for p in packets {
                    if p.kind == 2 {
                        // CONNACK
                        let code = p.body.get(1).copied();
                        if code != Some(0) {
                            return Some(format!("refused (code {})", code.map_or("undefined".into(), |c| c.to_string())));
                        }
                        if let Err(e) = s.write_all(&mqtt::subscribe(list)).await {
                            return Some(socket_error(&e, host, port));
                        }
                    } else if p.kind == 9 {
                        // SUBACK
                        if p.body.iter().skip(2).all(|c| *c == 0x80) {
                            return Some("subscription refused".into());
                        }
                        *up = Some(now_ms());
                        set_live(app, |l| {
                            l.connected = true;
                            l.since = Some(iso_from_ms(now_ms()));
                            l.error = None;
                        });
                    } else if p.kind == 3 {
                        let Some(payload) = mqtt::payload(p.flags, &p.body) else { continue };
                        set_live(app, |l| l.last_message = Some(iso_from_ms(now_ms())));
                        queue.lock().unwrap().push(payload);
                    }
                }
            }
            _ = ping.tick() => {
                if heard.elapsed() > keepalive * 2 {
                    return Some("no answer".into());
                }
                if topics(app).join("\n") != joined {
                    return None; // another station went live
                }
                if up.is_some() && let Err(e) = s.write_all(&mqtt::PINGREQ).await {
                    return Some(socket_error(&e, host, port));
                }
            }
        }
    }
}

/// `subscribe` of `digital/mqtt.ts`: stays connected, slower to come back each time.
async fn follow(app: Arc<AppState>, host: String, port: u16, queue: Arc<Mutex<Queue>>) {
    let (min, max) = (10_000.0f64, 15.0 * 60_000.0);
    let mut wait = min;
    loop {
        let list = topics(&app);
        if list.is_empty() {
            tokio::time::sleep(Duration::from_secs(60)).await;
            continue;
        }
        set_live(&app, |l| l.tries += 1);
        let mut up = None;
        let why = connection(&app, &host, port, &list, &queue, &mut up).await;
        let changed = why.is_none();
        set_live(&app, |l| {
            l.connected = false;
            l.since = None;
            if why.is_some() {
                l.error = why;
            }
        });
        // it held for a good while, or the topics changed: this is a new problem
        if changed || up.is_some_and(|t| (now_ms() - t) as f64 > 10.0 * wait) {
            wait = min;
        }
        tokio::time::sleep(Duration::from_millis(
            (wait * (0.8 + random() * 0.4)) as u64,
        ))
        .await;
        wait = (wait * 2.0).min(max);
    }
}

/// Start both, when this server owns the unit.
pub fn start(app: &Arc<AppState>) {
    if !on(app, "W1GIV_PSK") {
        return;
    }
    let broker = app
        .settings
        .var("W1GIV_PSK_MQTT")
        .filter(|b| !b.is_empty())
        .unwrap_or(BROKER);
    if broker != "off" {
        let mut it = broker.split(':');
        let host = it.next().unwrap_or("").to_string();
        let port = it
            .next()
            .map(jsutil::number)
            .filter(|p| p.fract() == 0.0 && *p >= 1.0 && *p <= 65535.0)
            .map_or(1883, |p| p as u16);
        app.psk.lock().unwrap().live = Some(Sub::default());
        let queue = Arc::new(Mutex::new(Queue::default()));
        tokio::spawn(follow(app.clone(), host, port, queue.clone()));
        tokio::spawn(flush(app.clone(), queue));
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mut l = Loop {
            last_ok: None,
            k: 0,
            rr: [0, 0],
            asked: HashMap::new(),
        };
        let first = env_ms(&app, "W1GIV_PSK_FIRST_MS", 5_000);
        tokio::time::sleep(Duration::from_millis(first)).await;
        loop {
            if crate::owns::held(&app, "psk") {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            tick(&app, &mut l).await;
            let every = env_ms(&app, "W1GIV_PSK_EVERY_MS", 5 * 60_000);
            app.psk.lock().unwrap().next_at = now_ms() + every as i64;
            tokio::time::sleep(Duration::from_millis(every)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 20,000 packets of 64 KB each were once held: more than a gigabyte.
    #[test]
    fn the_queue_is_limited_in_bytes() {
        let mut q = Queue::default();
        q.push(&vec![b'x'; 2049]);
        assert!(q.spots.is_empty());
        for _ in 0..30_000 {
            q.push(&[b'x'; 2048]);
        }
        assert_eq!((q.spots.len(), q.bytes), (2048, 4 << 20));
        q.stored(48);
        assert_eq!((q.spots.len(), q.bytes), (2000, 2000 * 2048));
        let mut q = Queue::default();
        for _ in 0..30_000 {
            q.push(b"{}");
        }
        assert_eq!(q.spots.len(), 20_000);
    }
}
