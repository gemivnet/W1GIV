//! /healthz, /api/version, /licenses, /api/stations, /api/facets.

use crate::respond::Reply;
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use w1giv_core::config::Station;

/// How long the result of the write test is kept (`writeProblem` in `src/dbsafe.ts`).
const WRITE_TEST_AGE: Duration = Duration::from_secs(15);
const MIN_FREE: u64 = 20 * 2u64.pow(20);

/// Why the log cannot be written (a full disk, a read-only mount), or None. Another program writing right now is fine.
pub(super) fn write_problem(app: &AppState) -> Option<String> {
    {
        let c = app.health.lock().unwrap();
        if let Some((at, e)) = c.as_ref()
            && at.elapsed() < WRITE_TEST_AGE
        {
            return e.clone();
        }
    }
    let mut error: Option<String> = None;
    if let Ok(c) = app.db.open() {
        let r = c.execute_batch("BEGIN IMMEDIATE").and_then(|_| {
            let w = c.execute(
                "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                rusqlite::params!["health.write", format!("{} {}", now_iso(), "x".repeat(1000))],
            );
            match w {
                Ok(_) => c.execute_batch("COMMIT"),
                Err(e) => {
                    let _ = c.execute_batch("ROLLBACK");
                    Err(e)
                }
            }
        });
        if let Err(e) = r {
            let busy = matches!(&e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::DatabaseBusy || f.code == rusqlite::ErrorCode::DatabaseLocked);
            if !busy {
                error = Some(e.to_string());
            }
        }
    } else {
        error = Some("unable to open database file".into());
    }
    if error.is_none()
        && let Some(avail) = free_bytes(crate::db::dir_of(&app.db.path))
        && avail < MIN_FREE
    {
        error = Some(format!(
            "the disk with the log is full ({} MB left)",
            (avail as f64 / 2f64.powi(20)).round()
        ));
    }
    *app.health.lock().unwrap() = Some((Instant::now(), error.clone()));
    error
}

fn now_iso() -> String {
    chrono_like_iso(std::time::SystemTime::now())
}

/// `new Date().toISOString()`.
pub fn chrono_like_iso(t: std::time::SystemTime) -> String {
    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        d.subsec_millis()
    )
}

pub(crate) fn free_bytes(dir: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `s` a valid out pointer
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_bsize as u64)
}

pub async fn healthz(app: &Arc<AppState>) -> Option<Reply> {
    let a = app.clone();
    let problem = tokio::task::spawn_blocking(move || {
        a.db.ready()?;
        Some(write_problem(&a))
    })
    .await
    .ok()??;
    Some(match problem {
        Some(p) => Reply::json(
            503,
            &json!({ "ok": false, "error": format!("the log cannot be written: {p}") }),
        ),
        None => Reply::json(200, &json!({ "ok": true })),
    })
}

const ONLINE_MS: i64 = 120_000;

pub async fn version(app: &Arc<AppState>) -> Option<Reply> {
    let a = app.clone();
    let stations = tokio::task::spawn_blocking(move || -> Option<Vec<Value>> {
        let c = a.db.ready()?;
        // the paired station computers' app versions too, for the sidebar; no station table yet: none
        let Ok(mut st) =
            c.prepare("SELECT name, version, last_seen FROM station_agents ORDER BY id")
        else {
            return Some(vec![]);
        };
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get_ref(0).map(crate::db::text)?,
                    r.get_ref(1).map(crate::db::text)?,
                    r.get_ref(2).map(crate::db::text)?,
                ))
            })
            .ok()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as i64;
        let mut out = vec![];
        for row in rows {
            let (name, version, last_seen) = row.ok()?;
            let online = last_seen
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(w1giv_core::adif::iso_ms)
                .is_some_and(|t| now - t < ONLINE_MS);
            out.push(json!({ "name": name, "version": version, "online": online }));
        }
        Some(out)
    })
    .await
    .ok()??;
    Some(Reply::json(
        200,
        &json!({ "version": app.version, "commit": app.commit, "schema": crate::schema::SCHEMA_VERSION, "source": app.source_url, "stations": stations }),
    ))
}

pub fn licenses(app: &Arc<AppState>, path: &str) -> Option<Reply> {
    let f = if path == "/licenses" {
        app.app_root.join("THIRD_PARTY_NOTICES.txt")
    } else {
        app.app_root.join("LICENSE")
    };
    Some(match std::fs::read(&f) {
        // send(res, 200, text, 'text/plain; charset=utf-8') adds "; charset=utf-8" again
        Ok(b) => Reply::text(
            200,
            String::from_utf8_lossy(&b).into_owned(),
            "text/plain; charset=utf-8",
        ),
        Err(_) => Reply::json(
            404,
            &json!({ "error": "not in this build: see the source repository" }),
        ),
    })
}

/// `positionOf`: where a station is now: a mobile profile's last reported position, any other profile's own grid.
fn position_of(c: &rusqlite::Connection, s: &Station) -> Option<Value> {
    if s.kind == w1giv_core::StationKind::Mobile
        && let Some(raw) = crate::db::get_state(c, &format!("station.{}.position", s.id))
        && !raw.is_empty()
    {
        // `JSON.parse` can give any value, which is returned as it is; text this does not read is forwarded
        return serde_json::from_str::<Value>(&raw).ok();
    }
    let mut m = Map::new();
    m.insert("grid".into(), json!(s.grid));
    if let Some(x) = &s.state {
        m.insert("state".into(), json!(x));
    }
    if let Some(x) = &s.county {
        m.insert("county".into(), json!(x));
    }
    Some(Value::Object(m))
}

pub async fn stations(app: &Arc<AppState>) -> Option<Reply> {
    let a = app.clone();
    let list = tokio::task::spawn_blocking(move || -> Option<Value> {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        let mut out = vec![];
        for s in &stations {
            let mut v = serde_json::to_value(s).ok()?;
            v.as_object_mut()?
                .insert("here".into(), position_of(&c, s)?);
            out.push(v);
        }
        Some(Value::Array(out))
    })
    .await
    .ok()??;
    Some(Reply::json(200, &list))
}

pub async fn facets(app: &Arc<AppState>) -> Option<Reply> {
    let a = app.clone();
    let v = tokio::task::spawn_blocking(move || crate::db::facets(&a.db.ready()?).ok())
        .await
        .ok()??;
    Some(Reply::json(200, &v))
}

/// GET /api/tune: the last tune result per band (the `tune.` rows of `state` that hold an object; `tune.auto` and
/// `tune.keyed` are settings). None: a row this server does not read as JavaScript would.
pub async fn tune_results(app: &Arc<AppState>) -> Option<Reply> {
    let a = app.clone();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let c = a.db.ready()?;
        let mut st = c
            .prepare("SELECT k, v FROM state WHERE k LIKE 'tune.%'")
            .ok()?;
        let rows: Vec<(String, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok()?
            .collect::<rusqlite::Result<_>>()
            .ok()?;
        let mut out = Map::new();
        for (k, v) in rows {
            // what JSON.parse may read and this does not: asked there
            let v: Value = crate::db::js_value(&v)?;
            if v.is_object() || v.is_array() {
                out.insert(k.get(5..)?.to_string(), v);
            }
        }
        Some(Reply::json(200, &Value::Object(out)))
    })
    .await
    .ok()?
}
