//! The fetches and timers of the TypeScript server that no unit names, for the way with no Node process: the country
//! file, the net directory and hamfest sheets, Part 97, our WSPR spots and the Map page's heard
//! days. With the TypeScript server running it does all of these, so nothing here starts then.

use crate::state::AppState;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::future::Future;
use std::sync::{Arc, Weak};
use std::time::Duration;
use w1giv_core::adif::iso_ms;
use w1giv_core::log::iso_from_ms;
use w1giv_core::{dxcc::Cty, part97, sheets};

const UA: &str = "w1giv-station-manager";
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `clock()`: the time, or the one the screenshots are taken at.
fn clock(app: &AppState) -> i64 {
    app.settings
        .var("W1GIV_FAKE_NOW")
        .and_then(iso_ms)
        .unwrap_or_else(now_ms)
}

/// A setting or environment value; empty counts as not set.
fn set(app: &AppState, key: &str) -> Option<String> {
    app.settings
        .effective(key)
        .map(|v| v.to_string())
        .filter(|v| !v.is_empty())
}

async fn blocking<T: Send + 'static>(
    app: &Arc<AppState>,
    f: impl FnOnce(&Arc<AppState>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let a = app.clone();
    tokio::task::spawn_blocking(move || f(&a))
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

fn writer(app: &AppState) -> Result<Connection, String> {
    app.db
        .open_write()
        .ok_or_else(|| "unable to open database file".to_string())
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// What `fetch` says of a request that got no answer.
fn unanswered(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "The operation was aborted due to timeout".into()
    } else {
        "fetch failed".into()
    }
}

async fn get(
    app: &Arc<AppState>,
    url: &str,
    headers: &[(&str, &str)],
    secs: u64,
) -> Result<reqwest::Response, String> {
    let mut r = app
        .http()
        .get(url)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(secs));
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.send().await.map_err(unanswered)
}

/// `res.text()`: UTF-8 whatever the headers say, without a byte order mark.
async fn text(res: reqwest::Response, max: usize) -> Result<String, String> {
    let b = crate::http::read(res, max).await.map_err(|e| {
        e.words(|e| {
            if e.is_timeout() {
                "The operation was aborted due to timeout".into()
            } else {
                "fetch failed".into()
            }
        })
    })?;
    let t = String::from_utf8_lossy(&b);
    Ok(t.strip_prefix('\u{feff}').unwrap_or(&t).to_string())
}

/// Runs `tick` after `first`, then again after whatever it answers, while the server it belongs to is there.
fn every<F, Fut>(app: &Arc<AppState>, first: i64, tick: F)
where
    F: Fn(Arc<AppState>) -> Fut + Send + 'static,
    Fut: Future<Output = i64> + Send + 'static,
{
    // tests: every first run at once
    let first = app
        .settings
        .var("W1GIV_BACKGROUND_FIRST_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(first);
    let weak: Weak<AppState> = Arc::downgrade(app);
    tokio::spawn(async move {
        let mut wait = first;
        loop {
            tokio::time::sleep(Duration::from_millis(wait.max(0) as u64)).await;
            let Some(app) = weak.upgrade() else { return };
            wait = tick(app).await;
        }
    });
}

// ── the country file (`refreshCty`) ─────────────────────────────────────────────────────────────────────────────

const CTY_URL: &str = "https://www.country-files.com/cty/cty.csv";

async fn cty(app: &Arc<AppState>) -> Result<(), String> {
    let url = match set(app, "W1GIV_CTY_URL").map(|v| v.trim().to_string()) {
        Some(v) if v == "off" || v == "none" => return Ok(()),
        Some(v) if !v.is_empty() => v,
        _ => CTY_URL.into(),
    };
    let row: Option<(String, String, Option<String>)> = blocking(app, |a| {
        writer(a)?
            .query_row(
                "SELECT url, checked_at, last_modified FROM dxcc_cty WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sql)
    })
    .await?;
    let now = now_ms();
    if let Some((_, checked, _)) = &row
        && iso_ms(checked).is_some_and(|t| now - t < WEEK)
    {
        return Ok(());
    }
    let since = row
        .as_ref()
        .filter(|r| r.0 == url)
        .and_then(|r| r.2.clone())
        .filter(|s| !s.is_empty());
    let headers: Vec<(&str, &str)> = since
        .iter()
        .map(|s| ("If-Modified-Since", s.as_str()))
        .collect();
    let res = get(app, &url, &headers, 60).await?;
    let at = iso_from_ms(now);
    if res.status().as_u16() == 304 && row.is_some() {
        return blocking(app, move |a| {
            writer(a)?
                .execute("UPDATE dxcc_cty SET checked_at = ? WHERE id = 1", [at])
                .map_err(sql)
                .map(|_| ())
        })
        .await;
    }
    if !res.status().is_success() {
        return Err(format!("cty.csv HTTP {}", res.status().as_u16()));
    }
    let modified = res
        .headers()
        .get("last-modified")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = text(res, crate::http::FEED).await?;
    blocking(app, move |a| {
        let file = Cty::new(&body);
        if file.size() < 300 || file.resolve("W1AW").is_none_or(|r| r.dxcc != 291.0) {
            return Err(format!("cty.csv from {url} does not look like a country file"));
        }
        writer(a)?
            .execute(
                "INSERT INTO dxcc_cty (id, text, url, fetched_at, checked_at, last_modified) VALUES (1, ?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET text = excluded.text, url = excluded.url, fetched_at = excluded.fetched_at,
                   checked_at = excluded.checked_at, last_modified = excluded.last_modified",
                params![body, url, at, at, modified],
            )
            .map_err(sql)
            .map(|_| ())
    })
    .await
}

// ── the net directory and hamfest sheets ────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum Sheet {
    Directory,
    Hamfests,
}

impl Sheet {
    fn name(self) -> &'static str {
        match self {
            Sheet::Directory => "directory",
            Sheet::Hamfests => "hamfests",
        }
    }
    fn env(self) -> &'static str {
        match self {
            Sheet::Directory => "W1GIV_NET_DIRECTORY_CSV",
            Sheet::Hamfests => "W1GIV_HAMFEST_CSV",
        }
    }
}

/// `due`: the last good copy is a day old; after a failure, again after 3 hours.
fn due(c: &Connection, sheet: Sheet, now: i64) -> Result<bool, String> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = c
        .query_row(
            "SELECT attempted_at, ok_at, error FROM nets_sources WHERE source = ?",
            [sheet.name()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((Some(attempted), ok, error)) = row else {
        return Ok(true);
    };
    if ok.and_then(|o| iso_ms(&o)).is_some_and(|t| now - t < DAY) {
        return Ok(false);
    }
    let wait = if error.is_some_and(|e| !e.is_empty()) {
        3 * HOUR
    } else {
        DAY
    };
    Ok(iso_ms(&attempted).is_some_and(|t| now - t >= wait))
}

async fn read_sheet(app: &Arc<AppState>, place: &str) -> Result<String, String> {
    let lower = place.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return match std::fs::read(place) {
            Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(format!("ENOENT: no such file or directory, open '{place}'"))
            }
            Err(e) => Err(e.to_string()),
        };
    }
    let res = get(app, place, &[("Accept", "text/csv")], 30).await?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    let html = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/html"));
    if html {
        return Err("got a web page, not CSV (is the sheet still published?)".into());
    }
    text(res, crate::http::FEED).await
}

fn mark_ok(
    c: &Connection,
    sheet: Sheet,
    rows: usize,
    updated: Option<&str>,
    at: &str,
) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO nets_sources (source, attempted_at, ok_at, error, rows, updated) VALUES (?, ?, ?, NULL, ?, ?)
         ON CONFLICT(source) DO UPDATE SET attempted_at = excluded.attempted_at, ok_at = excluded.ok_at, error = NULL, rows = excluded.rows, updated = excluded.updated",
        params![sheet.name(), at, at, rows as i64, updated],
    )
}

fn store_directory(c: &mut Connection, body: &str, at: &str) -> Result<(), String> {
    let dir = sheets::parse_directory(body)?;
    if dir.nets.is_empty() {
        return Err("no nets found in the sheet".into());
    }
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    (|| -> rusqlite::Result<()> {
        tx.execute("DELETE FROM nets_directory", [])?;
        for n in &dir.nets {
            tx.execute(
                "INSERT INTO nets_directory (key, row, day, time, name, sponsor, location, type, audio, freqs, info, last_checked, rule, flagged)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    n.key,
                    n.row as i64,
                    n.day,
                    n.time,
                    n.name,
                    n.sponsor,
                    n.location,
                    n.kind,
                    n.audio,
                    Value::from(n.freqs.clone()).to_string(),
                    n.info,
                    n.last_checked,
                    n.rule.to_string(),
                    n.flagged as i64
                ],
            )?;
        }
        // a followed net whose row changed keeps its follow when its name is still unique
        let follows: Vec<(String, String)> = tx
            .prepare("SELECT key, name FROM nets_follows")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (key, name) in follows {
            if dir.nets.iter().any(|n| n.key == key) {
                continue;
            }
            let name = name.to_lowercase();
            let same: Vec<_> = dir
                .nets
                .iter()
                .filter(|n| n.name.to_lowercase() == name)
                .collect();
            let [one] = same[..] else { continue };
            let taken = tx
                .prepare("SELECT 1 FROM nets_follows WHERE key = ?")?
                .exists([&one.key])?;
            if !taken {
                tx.execute(
                    "UPDATE nets_follows SET key = ? WHERE key = ?",
                    params![one.key, key],
                )?;
                tx.execute(
                    "UPDATE nets_checkins SET ref = ? WHERE source = 'directory' AND ref = ?",
                    params![one.key, key],
                )?;
            }
        }
        mark_ok(&tx, Sheet::Directory, dir.nets.len(), dir.updated.as_deref(), at)?;
        Ok(())
    })()
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

fn store_hamfests(c: &mut Connection, body: &str, at: &str) -> Result<(), String> {
    let list = sheets::parse_hamfests(body)?;
    if list.is_empty() {
        return Err("no hamfests found in the sheet".into());
    }
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    (|| -> rusqlite::Result<()> {
        tx.execute("DELETE FROM nets_hamfests", [])?;
        for h in &list {
            tx.execute(
                "INSERT INTO nets_hamfests (key, row, state, date_text, start, end, time, name, location, address, price, website, comment, cancelled)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    h.key,
                    h.row as i64,
                    h.state,
                    h.date_text,
                    h.start,
                    h.end,
                    h.time,
                    h.name,
                    h.location,
                    h.address,
                    h.price,
                    h.website,
                    h.comment,
                    h.cancelled as i64
                ],
            )?;
        }
        mark_ok(&tx, Sheet::Hamfests, list.len(), None, at)?;
        Ok(())
    })()
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

/// Fetch one sheet if it is due; a failure keeps the last good copy and records the error.
async fn sheet(app: &Arc<AppState>, sheet: Sheet) -> Result<(), String> {
    let Some(place) = set(app, sheet.env()) else {
        return Ok(());
    };
    let now = now_ms();
    if !blocking(app, move |a| due(&writer(a)?, sheet, now)).await? {
        return Ok(());
    }
    let read = read_sheet(app, &place).await;
    blocking(app, move |a| {
        let mut c = writer(a)?;
        let at = iso_from_ms(now);
        let stored = read.and_then(|body| match sheet {
            Sheet::Directory => store_directory(&mut c, &body, &at),
            Sheet::Hamfests => store_hamfests(&mut c, &body, &at),
        });
        if let Err(e) = stored {
            c.execute(
                "INSERT INTO nets_sources (source, attempted_at, error) VALUES (?, ?, ?)
                 ON CONFLICT(source) DO UPDATE SET attempted_at = excluded.attempted_at, error = excluded.error",
                params![sheet.name(), at, e],
            )
            .map_err(sql)?;
        }
        Ok(())
    })
    .await
}

// ── Part 97 ─────────────────────────────────────────────────────────────────────────────────────────────────────

const ECFR: &str = "https://www.ecfr.gov";

fn meta(c: &Connection, key: &str, value: Option<&str>) -> rusqlite::Result<usize> {
    match value {
        Some(v) => c.execute(
            "INSERT INTO part97_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, v],
        ),
        None => c.execute("DELETE FROM part97_meta WHERE key = ?", [key]),
    }
}

async fn ecfr(app: &Arc<AppState>, base: &str, now: i64) -> Result<(), String> {
    let fetch = async |url: String| -> Result<String, String> {
        let res = get(app, &url, &[], 90).await?;
        if !res.status().is_success() {
            return Err(format!("eCFR answered HTTP {}", res.status().as_u16()));
        }
        text(res, crate::http::BIG).await
    };
    let titles = fetch(format!("{base}/api/versioner/v1/titles.json")).await?;
    let titles: Value = serde_json::from_str(&titles).map_err(|e| e.to_string())?;
    let t47 = titles["titles"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["number"].as_f64() == Some(47.0));
    let date = |k: &str| {
        t47.and_then(|t| t[k].as_str())
            .filter(|d| !d.is_empty())
            .map(str::to_string)
    };
    let as_of = date("up_to_date_as_of")
        .or_else(|| date("latest_amended_on"))
        .filter(|d| w1giv_core::nets::is_date(d))
        .ok_or("eCFR gave no date for title 47")?;
    let xml = fetch(format!(
        "{base}/api/versioner/v1/full/{as_of}/title-47.xml?part=97"
    ))
    .await?;
    blocking(app, move |a| {
        let doc = part97::parse(&xml)?;
        // the real part has about 60 sections: far fewer means a damaged answer
        if doc.sections.len() < 40 {
            return Err(format!(
                "only {} sections found in the eCFR XML of Part 97",
                doc.sections.len()
            ));
        }
        let mut c = writer(a)?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(sql)?;
        (|| -> rusqlite::Result<()> {
            tx.execute_batch("DELETE FROM part97_sections; DELETE FROM part97_subparts;")?;
            for (i, (id, title)) in doc.subparts.iter().enumerate() {
                tx.execute(
                    "INSERT INTO part97_subparts (id, ord, title) VALUES (?, ?, ?)",
                    params![id, i as i64, title],
                )?;
            }
            for (i, s) in doc.sections.iter().enumerate() {
                tx.execute(
                    "INSERT INTO part97_sections (num, ord, subpart, heading, blocks, citation, text) VALUES (?, ?, ?, ?, ?, ?, ?)",
                    params![s.num, i as i64, s.subpart, s.heading, Value::from(s.blocks.clone()).to_string(), s.citation, s.text],
                )?;
            }
            meta(&tx, "as_of", Some(&as_of))?;
            meta(&tx, "fetched_at", Some(&iso_from_ms(now)))?;
            meta(&tx, "error", None)?;
            Ok(())
        })()
        .map_err(sql)?;
        tx.commit().map_err(sql)
    })
    .await
}

fn ecfr_base(app: &AppState) -> Option<String> {
    match set(app, "W1GIV_ECFR_URL") {
        Some(v) if v == "off" => None,
        Some(v) => Some(v.trim_end_matches('/').to_string()),
        None => Some(ECFR.into()),
    }
}

/// `refreshPart97`: on any failure the old copy stays and the error is recorded.
async fn refresh_part97(app: &Arc<AppState>, base: &str) -> Result<bool, String> {
    let now = clock(app);
    blocking(app, move |a| {
        meta(&writer(a)?, "attempted_at", Some(&iso_from_ms(now))).map_err(sql)
    })
    .await?;
    match ecfr(app, base, now).await {
        Ok(()) => Ok(true),
        Err(e) => {
            blocking(app, move |a| {
                meta(&writer(a)?, "error", Some(&e)).map_err(sql)
            })
            .await?;
            Ok(false)
        }
    }
}

// ── our WSPR spots from wspr.live (`pollWspr`, `pollWsprNeighbors`) ─────────────────────────────────────────────

const WSPR_URL: &str = "https://db1.wspr.live/";
const WSPR_BANDS: [(i64, &str); 12] = [
    (1, "160M"),
    (3, "80M"),
    (5, "60M"),
    (7, "40M"),
    (10, "30M"),
    (14, "20M"),
    (18, "17M"),
    (21, "15M"),
    (24, "12M"),
    (28, "10M"),
    (50, "6M"),
    (144, "2M"),
];

/// `Number(v)`; None for what is not a number.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Null => Some(0.0),
        _ => None,
    }
}

fn string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

async fn wspr_rows(app: &Arc<AppState>, query: &str, secs: u64) -> Result<Vec<Vec<Value>>, String> {
    let base = set(app, "RIGS_WSPR_URL").unwrap_or_else(|| WSPR_URL.into());
    let url = reqwest::Url::parse_with_params(&base, [("query", query)])
        .map_err(|_| "Failed to parse URL".to_string())?;
    let res = get(app, url.as_str(), &[], secs).await?;
    if !res.status().is_success() {
        return Err(format!("wspr.live answered HTTP {}", res.status().as_u16()));
    }
    let body: Value =
        serde_json::from_str(&text(res, crate::http::FEED).await?).map_err(|e| e.to_string())?;
    Ok(body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_array().cloned())
        .collect())
}

fn callish(s: &str) -> bool {
    (3..=15).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
}

/// Stored 500 to a transaction, so the log is not held for long.
async fn store_rows(
    app: &Arc<AppState>,
    rows: Vec<Vec<Value>>,
    each: fn(&Connection, &[Value]) -> rusqlite::Result<usize>,
) -> Result<usize, String> {
    blocking(app, move |a| {
        let mut c = writer(a)?;
        let mut n = 0;
        for chunk in rows.chunks(500) {
            let tx = c
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(sql)?;
            for r in chunk.iter().filter(|r| r.len() >= 7) {
                n += each(&tx, r).map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
        }
        Ok(n)
    })
    .await
}

fn keep_spot(c: &Connection, r: &[Value]) -> rusqlite::Result<usize> {
    let code = number(&r[1]);
    let band = WSPR_BANDS
        .iter()
        .find(|b| code == Some(b.0 as f64))
        .map(|b| b.1.to_string())
        .or_else(|| {
            let mhz = number(&r[2])? / 1e6;
            w1giv_core::qso::band_of_mhz(mhz).map(str::to_uppercase)
        });
    let Some(band) = band else { return Ok(0) };
    c.execute(
        "INSERT OR IGNORE INTO perf_wspr (at, band, freq, rx_call, rx_grid, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![
            number(&r[0]).map(|t| t * 1000.0),
            band,
            number(&r[2]),
            string(&r[3]).to_uppercase(),
            string(&r[4]),
            number(&r[5]),
            number(&r[6])
        ],
    )
}

fn keep_neighbor(c: &Connection, r: &[Value]) -> rusqlite::Result<usize> {
    let code = number(&r[1]);
    let Some(band) = WSPR_BANDS.iter().find(|b| code == Some(b.0 as f64)) else {
        return Ok(0);
    };
    c.execute(
        "INSERT OR IGNORE INTO perf_wspr_ref (at, band, rx_call, rx_grid, ref_call, snr, dbm) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![
            number(&r[0]).map(|t| t * 1000.0),
            band.1,
            string(&r[2]).to_uppercase(),
            string(&r[3]),
            string(&r[4]).to_uppercase(),
            number(&r[5]),
            number(&r[6])
        ],
    )
}

fn since(from: i64) -> String {
    iso_from_ms(from)
        .chars()
        .take(19)
        .collect::<String>()
        .replace('T', " ")
}

async fn wspr(app: &Arc<AppState>, first: bool) -> Result<(), String> {
    let (call, grid) = blocking(app, |a| {
        let stations = a.stations().unwrap_or_default();
        let live = w1giv_core::stations::live_station(&stations, &a.today());
        let call = live
            .or_else(|| stations.first())
            .map(|s| s.callsign.clone())
            .unwrap_or_default();
        let grid: String = live
            .map(|s| s.grid.chars().take(4).collect())
            .unwrap_or_default();
        Ok((call, grid))
    })
    .await?;
    if !callish(&call) {
        return Ok(());
    }
    let last: Option<i64> = blocking(app, |a| {
        writer(a)?
            .query_row("SELECT MAX(at) FROM perf_wspr", [], |r| r.get(0))
            .map_err(sql)
    })
    .await?;
    let from = match last.filter(|&l| l != 0 && !first) {
        Some(l) => l - 3 * HOUR,
        None => now_ms() - 30 * DAY,
    };
    let ts = since(from);
    let rows = wspr_rows(
        app,
        &format!("SELECT toUnixTimestamp(time), band, frequency, rx_sign, rx_loc, snr, power FROM wspr.rx WHERE tx_sign = '{call}' AND time >= '{ts}' ORDER BY time LIMIT 50000 FORMAT JSONCompact"),
        60,
    )
    .await?;
    let n = store_rows(app, rows, keep_spot).await?;
    let g = grid.as_bytes();
    let square = g.len() == 4
        && g[..2]
            .iter()
            .all(|b| matches!(b.to_ascii_uppercase(), b'A'..=b'R'))
        && g[2..].iter().all(u8::is_ascii_digit);
    if (n > 0 || first) && square {
        let grid = grid.to_uppercase();
        let rows = wspr_rows(
            app,
            &format!("SELECT toUnixTimestamp(time), band, rx_sign, rx_loc, tx_sign, snr, power FROM wspr.rx WHERE time >= '{ts}' AND tx_loc LIKE '{grid}%' AND tx_sign != '{call}' AND (time, band, rx_sign) IN (SELECT time, band, rx_sign FROM wspr.rx WHERE tx_sign = '{call}' AND time >= '{ts}') LIMIT 100000 FORMAT JSONCompact"),
            90,
        )
        .await?;
        store_rows(app, rows, keep_neighbor).await?;
    }
    Ok(())
}

/// The poll's state since this server started, which `/api/perf/status` reads.
async fn keep_wspr(app: &Arc<AppState>, ok_at: Option<String>, error: Option<String>) {
    let v = json!({ "okAt": ok_at, "error": error }).to_string();
    let _ = blocking(app, move |a| {
        writer(a)?
            .execute(
                "INSERT INTO state (k, v) VALUES ('perf.wspr', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [v],
            )
            .map_err(sql)
    })
    .await;
}

// ── starting them ───────────────────────────────────────────────────────────────────────────────────────────────

fn say(who: &str, r: Result<(), String>) {
    if let Err(e) = r {
        eprintln!("{who}: {e}");
    }
}

pub fn start(app: &Arc<AppState>) {
    every(app, 5_000, async |app| {
        say("dxcc", cty(&app).await);
        6 * HOUR
    });

    if set(app, Sheet::Directory.env()).is_some() || set(app, Sheet::Hamfests.env()).is_some() {
        every(app, 0, async |app| {
            say("nets", sheet(&app, Sheet::Directory).await);
            say("nets", sheet(&app, Sheet::Hamfests).await);
            HOUR / 2
        });
    }

    if let Some(base) = ecfr_base(app) {
        // at once when there is no copy or it is a week old, then weekly; 6 h after a failure
        let fetched: Option<i64> = app.db.ready().and_then(|c| {
            c.query_row(
                "SELECT value FROM part97_meta WHERE key = 'fetched_at'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|t| iso_ms(&t))
        });
        let first = fetched.map_or(0, |f| (WEEK - (clock(app) - f)).clamp(0, WEEK));
        let weak = Arc::downgrade(app);
        tokio::spawn(async move {
            let mut wait = first;
            loop {
                tokio::time::sleep(Duration::from_millis(wait.max(0) as u64)).await;
                let Some(app) = weak.upgrade() else { return };
                wait = match refresh_part97(&app, &base).await {
                    Ok(true) => WEEK,
                    Ok(false) => 6 * HOUR,
                    Err(e) => {
                        eprintln!("part97: {e}");
                        6 * HOUR
                    }
                };
            }
        });
    }

    let a = app.clone();
    let polls = set(app, "W1GIV_WSPR_POLL").as_deref() != Some("off");
    tokio::spawn(async move {
        keep_wspr(&a, None, None).await;
        if !polls {
            return;
        }
        let first = std::sync::Arc::new(std::sync::Mutex::new((true, None::<String>)));
        every(&a, 20_000, move |app| {
            let state = first.clone();
            async move {
                let (first, mut ok_at) = state.lock().unwrap().clone();
                let done = wspr(&app, first).await;
                let error = match done {
                    Ok(()) => {
                        ok_at = Some(iso_from_ms(now_ms()));
                        *state.lock().unwrap() = (false, ok_at.clone());
                        None
                    }
                    Err(e) => Some(e),
                };
                keep_wspr(&app, ok_at, error).await;
                HOUR / 2
            }
        });
    });

    every(app, 45_000, async |app| {
        say(
            "maps",
            blocking(&app, |a| {
                let mut c = writer(a)?;
                let now = now_ms();
                *a.heard_refreshed.lock().unwrap() = now;
                match crate::heard::start_day(&c) {
                    Some(from) => crate::heard::refresh(&mut c, from, now).map_err(sql),
                    None => Ok(()),
                }
            })
            .await,
        );
        HOUR / 12
    });
}
