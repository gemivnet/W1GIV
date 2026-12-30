//! Solar and propagation data from N0NBH (hamqsl.com/solarxml.php), the unit `solar` of `W1GIV_RUST_OWNS`: the fetch loop
//! and the in-memory copy of `src/features/solar.ts`, and `GET /api/solar`. The copy is also in the log (`solar_cache`, one
//! row, so a restart shows the last value at once) and the hourly readings in `perf_solar`; the error of the last attempt
//! is in `state` as `solar.error`, so the TypeScript server's `/api/health` (which this server does not replace) can tell.
//!
//! Variables, all optional and read as the TypeScript server reads them: `W1GIV_SOLAR_URL` (the feed), `W1GIV_SOLAR_EVERY_MS`
//! (an hour) and `W1GIV_SOLAR_RETRY_MS` (10 minutes after a failed fetch).

use crate::respond::Reply;
use crate::state::AppState;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use w1giv_core::solar::{Solar, parse_solar_xml, staleness};

const FEED: &str = "https://www.hamqsl.com/solarxml.php";
const UA: &str = "w1giv-station-manager";

/// What the TypeScript module keeps in variables: the last good reading with when it was fetched, and the last error.
#[derive(Default)]
pub struct Mem {
    current: Option<(Solar, String)>,
    last_error: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `fromEnv` of `src/gap.ts`: a number of milliseconds, 0 or more.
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

/// `recordSolar`: one row per hour, the latest reading in it.
fn record(c: &Connection, s: &Solar, at: i64) {
    // a negative zero is stored as zero
    let n = |v: &Option<w1giv_core::jsutil::Num>| v.map(|x| x.0 + 0.0);
    let _ = c.execute(
        "INSERT OR REPLACE INTO perf_solar (at, sfi, a, k, ssn, xray) VALUES (?, ?, ?, ?, ?, ?)",
        rusqlite::params![
            at.div_euclid(3_600_000) * 3_600_000,
            n(&s.sfi),
            n(&s.a),
            n(&s.k),
            n(&s.sunspots),
            s.xray
        ],
    );
}

fn stored(c: &Connection) -> Option<(String, String)> {
    c.query_row(
        "SELECT fetched_at, xml FROM solar_cache WHERE id = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .ok()
}

/// `load`: the stored copy, when there is none in memory yet. A copy that does not parse is left for the next fetch.
fn load(app: &AppState) {
    let Some(c) = app.db.open_write() else { return };
    let Some((fetched_at, xml)) = stored(&c) else {
        return;
    };
    if let Ok(data) = parse_solar_xml(&xml) {
        if let Some(t) = w1giv_core::adif::iso_ms(&fetched_at) {
            record(&c, &data, t);
        }
        app.solar.lock().unwrap().current = Some((data, fetched_at));
    }
}

/// `ownedHealth` of `src/features/solar.ts`: when the last fetch worked (N0NBH's own time once that is stale), and the
/// error if any, both from the log. None: the log could not be asked, which is not "nothing is wrong".
pub fn health(c: &Connection) -> Option<(Option<String>, Option<String>)> {
    use rusqlite::OptionalExtension;
    let last: Option<String> = c
        .query_row("SELECT v FROM state WHERE k = 'solar.error'", [], |r| {
            r.get(0)
        })
        .optional()
        .ok()?;
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT fetched_at, xml FROM solar_cache WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()?;
    let Some((fetched_at, data)) =
        row.and_then(|(at, xml)| Some((at, parse_solar_xml(&xml).ok()?)))
    else {
        return Some((None, last));
    };
    let stale = staleness(data.updated.as_deref(), &data.updated_text, now_ms());
    let at = match (&stale, &data.updated) {
        (Some(_), Some(u)) if !u.is_empty() => u.clone(),
        _ => fetched_at,
    };
    Some((Some(at), last.or(stale)))
}

/// `GET /api/solar`.
pub fn route(app: &AppState) -> Reply {
    let have = app.solar.lock().unwrap().current.is_some();
    if !have {
        load(app);
    }
    let m = app.solar.lock().unwrap();
    let Some((data, fetched_at)) = &m.current else {
        return Reply::json(
            503,
            &match &m.last_error {
                Some(e) => json!({ "error": format!("no solar data yet ({e})") }),
                None => json!({ "error": "no solar data yet" }),
            },
        );
    };
    let json = |v: &Value| w1giv_core::jsutil::to_json(v).unwrap_or_default();
    // `{ ...current.data, fetchedAt, error, stale }`, written as text so the numbers keep JavaScript's form
    let mut text = w1giv_core::jsutil::to_json(data).unwrap_or_default();
    text.pop(); // the closing brace
    let opt = |v: Option<String>| v.map(Value::String).unwrap_or(Value::Null);
    text += &format!(
        ",\"fetchedAt\":{},\"error\":{},\"stale\":{}}}",
        json(&json!(fetched_at)),
        json(&opt(m.last_error.clone())),
        json(&opt(staleness(
            data.updated.as_deref(),
            &data.updated_text,
            now_ms()
        )))
    );
    let mut r = Reply::json(200, &Value::Null);
    r.body = text.into_bytes();
    r
}

/// The words Node's `fetch` and `res.text()` use for what went wrong, so the error shown is the same.
fn transport_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout".into()
    } else if e.is_body() || e.is_decode() {
        "terminated".into()
    } else {
        "fetch failed".into()
    }
}

async fn get(app: &AppState) -> Result<String, String> {
    let url = app
        .settings
        .var("W1GIV_SOLAR_URL")
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or(FEED)
        .to_string();
    let res = app
        .http()
        .get(&url)
        .timeout(Duration::from_secs(30))
        .header("User-Agent", UA)
        .send()
        .await
        .map_err(|e| transport_error(&e))?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    let bytes = crate::http::read(res, crate::http::SMALL)
        .await
        .map_err(|e| e.words(transport_error))?;
    let text = String::from_utf8_lossy(&bytes);
    // `res.text()` drops a byte order mark
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

fn set_error(c: &Connection, e: Option<&str>) {
    let _ = match e {
        Some(e) => c.execute(
            "INSERT INTO state (k, v) VALUES ('solar.error', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            [e],
        ),
        None => c.execute("DELETE FROM state WHERE k = 'solar.error'", []),
    };
}

/// `refresh`: one fetch; a failure keeps the last good reading and records the error.
async fn refresh(app: &Arc<AppState>) {
    let result: Result<(Solar, String, String), String> = async {
        let xml = get(app).await?;
        let data = parse_solar_xml(&xml)?;
        let fetched_at = w1giv_core::log::iso_from_ms(now_ms());
        Ok((data, xml, fetched_at))
    }
    .await;
    let a = app.clone();
    let saved = tokio::task::spawn_blocking(move || -> Result<(), String> {
        match result {
            Ok((data, xml, fetched_at)) => {
                let c = a.db.open_write().ok_or("unable to open database file")?;
                c.execute(
                    "INSERT INTO solar_cache (id, fetched_at, xml) VALUES (1, ?, ?)
                     ON CONFLICT(id) DO UPDATE SET fetched_at = excluded.fetched_at, xml = excluded.xml",
                    rusqlite::params![fetched_at, xml],
                )
                .map_err(|e| e.to_string())?;
                set_error(&c, None);
                record(&c, &data, now_ms());
                let mut m = a.solar.lock().unwrap();
                m.current = Some((data, fetched_at));
                m.last_error = None;
                Ok(())
            }
            Err(e) => Err(e),
        }
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(e) = saved {
        app.solar.lock().unwrap().last_error = Some(e.clone());
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(c) = a.db.open_write() {
                set_error(&c, Some(&e));
            }
        })
        .await;
    }
}

/// `start`: show the stored copy, fetch when it is an hour old (at once after a long stop), then hourly; retry sooner after
/// an error. The loop ends when the server it belongs to has been dropped.
pub fn start(app: &Arc<AppState>) {
    let weak = Arc::downgrade(app);
    let (every, retry) = (
        env_ms(app, "W1GIV_SOLAR_EVERY_MS", 60 * 60_000),
        env_ms(app, "W1GIV_SOLAR_RETRY_MS", 10 * 60_000),
    );
    tokio::spawn(async move {
        let Some(app) = weak.upgrade() else { return };
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || load(&a)).await;
        let age = app.solar.lock().unwrap().current.as_ref().map(|(_, at)| {
            w1giv_core::adif::iso_ms(at)
                .map(|t| now_ms() - t)
                .unwrap_or(i64::MAX)
        });
        let first = match age {
            Some(age) => (every as i64).saturating_sub(age).max(0) as u64,
            None => 0,
        };
        drop(app);
        tokio::time::sleep(Duration::from_millis(first)).await;
        loop {
            let Some(app) = weak.upgrade() else { return };
            if crate::owns::held(&app, "solar") {
                drop(app);
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            refresh(&app).await;
            let failed = app.solar.lock().unwrap().last_error.is_some();
            drop(app);
            tokio::time::sleep(Duration::from_millis(if failed { retry } else { every })).await;
        }
    });
}
