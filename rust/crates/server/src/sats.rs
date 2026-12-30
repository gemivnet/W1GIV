//! Satellites, the part of `src/features/sats.ts` with state: the tables, the computed passes kept in memory, and (the
//! unit `sats` of `W1GIV_RUST_OWNS`) the CelesTrak and SatNOGS fetch loop. The maths is `w1giv_core::sats`.
//!
//! Variables, all optional and read as the TypeScript server reads them: `SATS_TLE_URL`, `SATS_TX_URL` (`off` skips the
//! transmitters), `SATS_ACTIVE`, and for tests `W1GIV_SATS_EVERY_MS` (15 minutes between looks at what is due),
//! `W1GIV_SATS_TLE_EVERY_MS` (12 hours), `W1GIV_SATS_TX_EVERY_MS` (a day), `W1GIV_SATS_RETRY_MS` (an hour).

use crate::routes::write::WRITE_LOCK;
use crate::state::AppState;
use rusqlite::{Connection, TransactionBehavior};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use w1giv_core::geo::{LatLon, grid_to_lat_lon};
use w1giv_core::sats::{
    Pass, Tle, Transmitter, active_set, elements_ok, json_parse_error, parse_tle,
    parse_transmitters, passes_between, stored_transmitter,
};
use w1giv_core::stations::live_station;

const TLE_URL: &str = "https://celestrak.org/NORAD/elements/gp.php?GROUP=amateur&FORMAT=tle";
const TX_URL: &str = "https://db.satnogs.org/api/transmitters/?format=json";
const UA: &str = "w1giv-station-manager";
/// How far ahead one computation reaches; it is reused until a request needs more than that.
const PASS_SPAN_H: f64 = 96.0;
const HOUR: f64 = 3_600_000.0;

/// The passes last computed (`passCache`).
pub struct Cache {
    key: String,
    from: f64,
    to: f64,
    passes: Arc<Vec<Pass>>,
}

fn real_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `clock()`: the real time, or `W1GIV_FAKE_NOW`.
pub fn clock_ms(app: &AppState) -> i64 {
    match app.settings.var("W1GIV_FAKE_NOW").filter(|v| !v.is_empty()) {
        Some(v) => w1giv_core::adif::iso_ms(v).unwrap_or(0),
        None => real_ms(),
    }
}

pub fn meta(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM sats_meta WHERE key = ?", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .filter(|v| !v.is_empty())
}

fn set_meta(c: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO sats_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )
    .map(|_| ())
}

/// The stored elements that still pass [`elements_ok`]: a bad or long stale row is left out, not the page.
pub fn load_tle_at(c: &Connection, now_ms: i64) -> Option<Vec<Tle>> {
    let mut st = c
        .prepare("SELECT norad, name, line1, line2 FROM sats_tle ORDER BY name")
        .ok()?;
    st.query_map([], |r| {
        Ok(Tle {
            norad: r.get(0)?,
            name: r.get(1)?,
            line1: r.get(2)?,
            line2: r.get(3)?,
        })
    })
    .ok()?
    .collect::<rusqlite::Result<Vec<Tle>>>()
    .ok()
    .map(|mut l| {
        l.retain(|t| elements_ok(&t.line1, &t.line2, now_ms));
        l
    })
}

/// [`load_tle_at`] where there is no `AppState` at hand (the clock of the process).
pub fn load_tle(c: &Connection) -> Option<Vec<Tle>> {
    let now = std::env::var("W1GIV_FAKE_NOW")
        .ok()
        .filter(|v| !v.is_empty())
        .and_then(|v| w1giv_core::adif::iso_ms(&v))
        .unwrap_or_else(real_ms);
    load_tle_at(c, now)
}

/// The stored transmitters by catalog number; None when a row is not what this feature stores.
pub fn load_transmitters(c: &Connection) -> Option<HashMap<i64, Vec<Transmitter>>> {
    let mut st = c.prepare("SELECT data FROM sats_tx").ok()?;
    let rows: Vec<String> = st
        .query_map([], |r| r.get(0))
        .ok()?
        .collect::<rusqlite::Result<_>>()
        .ok()?;
    let mut m: HashMap<i64, Vec<Transmitter>> = HashMap::new();
    for data in rows {
        let t = stored_transmitter(&data)?;
        if t.norad.0 == t.norad.0.trunc() {
            m.entry(t.norad.0 as i64).or_default().push(t);
        }
    }
    Some(m)
}

pub fn active(app: &AppState) -> HashSet<i64> {
    active_set(app.settings.var("SATS_ACTIVE"))
}

/// The live station's position. None: stations.yaml cannot be read here. `Some(None)`: no station with a grid.
pub fn observer(app: &AppState) -> Option<Option<(String, LatLon)>> {
    let stations = app.stations()?;
    Some(
        live_station(&stations, &app.today())
            .and_then(|s| grid_to_lat_lon(&s.grid).map(|ll| (s.grid.clone(), ll))),
    )
}

/// `allPasses`: every pass whose LOS is after `now` and whose AOS is within `hours`, sorted by AOS. None when the
/// tables cannot be read.
pub fn all_passes(
    app: &AppState,
    c: &Connection,
    obs: LatLon,
    hours: f64,
    now: i64,
) -> Option<Vec<Pass>> {
    let act = active(app);
    // the stamps: the elements or transmitters were replaced
    let key = format!(
        "{},{},{},{:?},{:?}",
        obs.lat,
        obs.lon,
        act.len(),
        meta(c, "tle_fetched"),
        meta(c, "tx_fetched")
    );
    let now = now as f64;
    let want = now + hours * HOUR;
    // held while computing, so requests that arrive together compute once
    let mut cache = app.sats.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = cache
        .as_ref()
        .is_some_and(|k| k.key == key && now >= k.from && want <= k.to);
    if !fresh {
        let (from, to) = (now, now + f64::max(hours, PASS_SPAN_H) * HOUR);
        let txs = load_transmitters(c)?;
        let passes = passes_between(&load_tle_at(c, clock_ms(app))?, &txs, &act, obs, from, to);
        *cache = Some(Cache {
            key,
            from,
            to,
            passes: Arc::new(passes),
        });
    }
    let all = cache.as_ref()?.passes.clone();
    drop(cache);
    Some(
        all.iter()
            .filter(|p| p.los_ms() as f64 > now && p.aos_ms() as f64 <= want)
            .cloned()
            .collect(),
    )
}

/// A number of milliseconds from the environment (`fromEnv` of `src/gap.ts`).
fn env_ms(app: &AppState, name: &str, dflt: u64) -> u64 {
    app.settings
        .var(name)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(w1giv_core::jsutil::number)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v as u64)
        .unwrap_or(dflt)
}

/// `process.env.X || dflt`.
fn url_of(app: &AppState, name: &str, dflt: &str) -> String {
    app.settings
        .var(name)
        .filter(|v| !v.is_empty())
        .unwrap_or(dflt)
        .to_string()
}

fn transport_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout".into()
    } else if e.is_body() || e.is_decode() {
        "terminated".into()
    } else {
        "fetch failed".into()
    }
}

enum Fetched {
    Tle(Vec<Tle>),
    Tx(Vec<Transmitter>),
}

impl Fetched {
    fn len(&self) -> usize {
        match self {
            Fetched::Tle(l) => l.len(),
            Fetched::Tx(l) => l.len(),
        }
    }
}

/// One source: its text, parsed.
async fn fetch(app: &AppState, name: &str, url: &str) -> Result<Fetched, String> {
    let parsed = url::Url::parse(url).map_err(|_| format!("Failed to parse URL from {url}"))?;
    let host = match (parsed.host_str(), parsed.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (h, _) => h.unwrap_or("").to_string(),
    };
    let res = app
        .http()
        .get(parsed)
        .timeout(Duration::from_secs(60))
        .header("User-Agent", UA)
        .send()
        .await
        .map_err(|e| transport_error(&e))?;
    if !res.status().is_success() {
        return Err(format!("{host} HTTP {}", res.status().as_u16()));
    }
    let max = if name == "tle" {
        crate::http::FEED
    } else {
        crate::http::BIG
    };
    let bytes = crate::http::read(res, max)
        .await
        .map_err(|e| e.words(transport_error))?;
    let text = String::from_utf8_lossy(&bytes);
    // `res.text()` and `res.json()` drop a byte order mark
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let list = if name == "tle" {
        Fetched::Tle(parse_tle(text, clock_ms(app)))
    } else {
        let v: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| json_parse_error(text).unwrap_or_else(|| e.to_string()))?;
        Fetched::Tx(parse_transmitters(&v))
    };
    if list.len() == 0 {
        return Err(format!("{host} returned nothing usable"));
    }
    Ok(list)
}

/// `storeTle` / `storeTransmitters`: the whole table replaced in one transaction.
fn store(c: &mut Connection, list: &Fetched, at: &str) -> rusqlite::Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match list {
        Fetched::Tle(l) => {
            tx.execute("DELETE FROM sats_tle", [])?;
            for t in l {
                tx.execute(
                    "INSERT OR REPLACE INTO sats_tle (norad, name, line1, line2, fetched_at) VALUES (?, ?, ?, ?, ?)",
                    rusqlite::params![t.norad, t.name, t.line1, t.line2, at],
                )?;
            }
            set_meta(&tx, "tle_fetched", at)?;
        }
        Fetched::Tx(l) => {
            tx.execute("DELETE FROM sats_tx", [])?;
            for t in l {
                tx.execute(
                    "INSERT OR REPLACE INTO sats_tx (uuid, norad, data) VALUES (?, ?, ?)",
                    rusqlite::params![
                        t.uuid,
                        t.norad.0,
                        w1giv_core::jsutil::to_json(t).unwrap_or_default()
                    ],
                )?;
            }
            set_meta(&tx, "tx_fetched", at)?;
        }
    }
    tx.commit()
}

/// One write to the log, alone in this process.
async fn write<T: Send + 'static>(
    app: &Arc<AppState>,
    f: impl FnOnce(&AppState, &mut Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let _held = WRITE_LOCK.lock().await;
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = a.db.open_write().ok_or("unable to open database file")?;
        f(&a, &mut c)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}

/// `refresh`: fetch whatever is due; a failed source is retried after an hour.
async fn refresh(app: &Arc<AppState>) -> Result<(), String> {
    let now = real_ms();
    let stamp = w1giv_core::log::iso_from_ms(now);
    let tle_every = env_ms(app, "W1GIV_SATS_TLE_EVERY_MS", 12 * 3_600_000) as i64;
    let tx_every = env_ms(app, "W1GIV_SATS_TX_EVERY_MS", 24 * 3_600_000) as i64;
    let retry = env_ms(app, "W1GIV_SATS_RETRY_MS", 3_600_000) as i64;
    let tx_url = url_of(app, "SATS_TX_URL", TX_URL);
    let mut jobs = vec![("tle", tle_every, url_of(app, "SATS_TLE_URL", TLE_URL))];
    if tx_url != "off" {
        jobs.push(("tx", tx_every, tx_url));
    }
    for (name, every, url) in jobs {
        let at = stamp.clone();
        let due = write(app, move |_, c| {
            let due = |key: String, every: i64| match meta(c, &key) {
                None => true,
                // a stamp that is no date is never due (NaN >= every)
                Some(last) => w1giv_core::adif::iso_ms(&last).is_some_and(|t| now - t >= every),
            };
            if !due(format!("{name}_fetched"), every) || !due(format!("{name}_tried"), retry) {
                return Ok(false);
            }
            set_meta(c, &format!("{name}_tried"), &at).map_err(|e| e.to_string())?;
            Ok(true)
        })
        .await?;
        if !due {
            continue;
        }
        let result = fetch(app, name, &url).await;
        let at = stamp.clone();
        let saved = match result {
            Ok(list) => {
                let n = list.len();
                write(app, move |_, c| {
                    store(c, &list, &at).map_err(|e| e.to_string())?;
                    set_meta(c, &format!("{name}_error"), "").map_err(|e| e.to_string())
                })
                .await
                .map(|()| n)
            }
            Err(e) => Err(e),
        };
        match saved {
            Ok(n) if name == "tle" => println!("sats: {n} element sets from CelesTrak"),
            Ok(n) => println!("sats: {n} transmitters from SatNOGS"),
            Err(e) => {
                eprintln!("sats: {e}");
                write(app, move |_, c| {
                    set_meta(c, &format!("{name}_error"), &e).map_err(|e| e.to_string())
                })
                .await?;
            }
        }
    }
    Ok(())
}

/// Compute the passes now, not in the first request that needs them.
fn warm(app: &AppState) {
    let Some(c) = app.db.ready() else { return };
    let Some(Some((_, obs))) = observer(app) else {
        return;
    };
    if load_tle_at(&c, clock_ms(app)).is_some_and(|l| !l.is_empty()) {
        let _ = all_passes(app, &c, obs, 72.0, clock_ms(app));
    }
}

/// `start`: at once, then every 15 minutes. The loop ends when the server it belongs to has been dropped.
pub fn start(app: &Arc<AppState>) {
    let weak = Arc::downgrade(app);
    let every = env_ms(app, "W1GIV_SATS_EVERY_MS", 15 * 60_000).max(1);
    tokio::spawn(async move {
        loop {
            let Some(app) = weak.upgrade() else { return };
            if crate::owns::held(&app, "sats") {
                drop(app);
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            if let Err(e) = refresh(&app).await {
                eprintln!("sats: {e}");
            }
            let a = app.clone();
            let _ = tokio::task::spawn_blocking(move || warm(&a)).await;
            drop(app);
            tokio::time::sleep(Duration::from_millis(every)).await;
        }
    });
}
