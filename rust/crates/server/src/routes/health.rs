//! GET /api/health (`src/features/health.ts`): every outside feed's last success, judged against how often it should
//! succeed. Native when this server runs the feeds that live in memory (the units `spots`, `solar` and `radio`): the
//! rest is in the log or on disk. What is wrong between the two servers is the `units` feed: what the TypeScript server
//! says in its answer to `GET /api/internal/owns`, then what this one sees (`owns.rs`), its silence included.

use crate::db::{self, has_table};
use crate::respond::Reply;
use crate::routes::Req;
use crate::state::AppState;
use serde_json::{Value, json};
use std::sync::Arc;

pub fn is_path(app: &AppState, p: &str) -> bool {
    p == "/api/health"
        && ["spots", "solar", "radio"]
            .iter()
            .all(|u| crate::owns::owns(app, u))
}

struct Feed {
    id: &'static str,
    label: &'static str,
    enabled: bool,
    ok_at: Value,
    error: Value,
    max_age_h: Option<i64>,
    alert: bool,
    down: bool,
}

/// `rustOwnsNotice`: the words of a notice of the last three minutes, and whether to alert on them. From the watcher
/// itself, which knows also while the log is busy, else from the log.
fn notice(app: &AppState, c: &rusqlite::Connection) -> Option<(String, bool)> {
    if let Some(n) = app.owns_view.lock().unwrap().ours.clone() {
        return Some(n);
    }
    let v = db::get_state(c, "owns.rust").and_then(|t| db::js_value(&t))?;
    let at = v.get("at").and_then(Value::as_str)?;
    let at = w1giv_core::adif::iso_ms(at)?;
    (crate::lotw::now_ms() - at < 3 * 60_000).then(|| {
        (
            v.get("error")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            v.get("alert").and_then(Value::as_bool) != Some(false),
        )
    })
}

/// One row of a query. None: the query failed (a table or column that is not there, a log that cannot be read), which
/// is never read as "no row": the TypeScript server answers then, as it does when its own query throws.
fn row<T>(
    c: &rusqlite::Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Option<Option<T>> {
    use rusqlite::OptionalExtension;
    c.query_row(sql, params, map).optional().ok()
}

/// A `<name>.last` of `state`: when it succeeded, and what went wrong. None: the TypeScript server's.
fn last_run(c: &rusqlite::Connection, key: &str, fallback: &str) -> Option<(Value, Value)> {
    let stored = row(c, "SELECT v FROM state WHERE k = ?", [key], |r| {
        r.get_ref(0).map(db::text)
    })?;
    let Some(t) = stored.flatten().filter(|t| !t.is_empty()) else {
        return Some((Value::Null, Value::Null));
    };
    let v: Value = db::js_value(&t)?;
    if v.is_null() {
        return Some((Value::Null, Value::Null));
    }
    let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let take = |k: &str| v.get(k).cloned().filter(|x| !x.is_null());
    if ok {
        return Some((take("finished").unwrap_or(Value::Null), Value::Null));
    }
    let error = if key == "qrz.last" {
        let joined = v.get("books").and_then(Value::as_array).map(|books| {
            books
                .iter()
                .filter_map(|b| {
                    let e = b
                        .get("error")
                        .and_then(Value::as_str)
                        .filter(|e| !e.is_empty())?;
                    let station = b
                        .get("station")
                        .map_or_else(|| "undefined".to_string(), w1giv_core::log::js_string);
                    Some(format!("{station}: {e}"))
                })
                .collect::<Vec<_>>()
                .join("; ")
        });
        joined.filter(|j| !j.is_empty()).map(Value::String)
    } else {
        take("error")
    };
    Some((
        Value::Null,
        error.unwrap_or_else(|| fallback.to_string().into()),
    ))
}

fn feeds(app: &AppState, c: &rusqlite::Connection, now: i64) -> Option<Vec<Feed>> {
    let mut out = vec![];
    let mut add = |id, label, enabled, ok_at, error, max_age_h, alert, down| {
        out.push(Feed {
            id,
            label,
            enabled,
            ok_at,
            error,
            max_age_h,
            alert,
            down,
        });
    };
    let setting = |k: &str| {
        app.settings
            .get(k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let env = |k: &str| app.settings.var(k);
    let iso = w1giv_core::log::iso_from_ms;
    let text = |v: Option<String>| v.map_or(Value::Null, Value::String);

    let problem = super::basic::write_problem(app);
    let waiting = crate::digital::unlogged::count(app, &app.db.path);
    let down = problem.is_some() || waiting > 0;
    add(
        "log",
        "Log can be written",
        true,
        if problem.is_some() {
            Value::Null
        } else {
            iso(now).into()
        },
        text(problem.or_else(|| {
            (waiting > 0).then(|| {
                format!(
                    "{waiting} QSO{} waiting to be saved",
                    if waiting == 1 { "" } else { "s" }
                )
            })
        })),
        None,
        true,
        down,
    );

    let (ok, err) = last_run(c, "sync.last", "last sync failed")?;
    add(
        "lotw",
        "LoTW sync",
        app.settings
            .get("LOTW_USERNAME")
            .is_some_and(|u| !u.is_empty()),
        ok,
        err,
        Some(30),
        false,
        false,
    );
    let (ok, err) = last_run(c, "qrz.last", "last run failed")?;
    let books = w1giv_core::config::parse_qrz_logbooks(app.settings.get("QRZ_LOGBOOKS").as_deref());
    add(
        "qrz",
        "QRZ Logbook sync",
        !books.is_empty(),
        ok,
        err,
        Some(30),
        false,
        false,
    );
    let (ok, err) = last_run(c, "clublog.last", "last run failed")?;
    add(
        "clublog",
        "Club Log sync",
        setting("CLUBLOG_TOKEN").is_some(),
        ok,
        err,
        Some(30),
        false,
        false,
    );
    let (ok, err) = last_run(c, "hamqth.last", "last run failed")?;
    add(
        "hamqth",
        "HamQTH sync",
        super::otherlogs::linked(app).hamqth,
        ok,
        err,
        Some(30),
        false,
        false,
    );
    let (ok, err) = last_run(c, "wrl.last", "last run failed")?;
    add(
        "wrl",
        "World Radio League sync",
        setting("WRL_API_KEY").is_some(),
        ok,
        err,
        Some(30),
        false,
        false,
    );

    let (ok, err) = crate::solar::health(c)?;
    add(
        "solar",
        "Solar (HamQSL)",
        true,
        text(ok),
        text(err),
        Some(4),
        true,
        false,
    );

    let sp = crate::spots::sources(app);
    for (id, label, s, connected) in [
        ("cluster", "DX cluster", &sp.cluster, true),
        ("rbn", "Reverse Beacon Network", &sp.rbn, true),
        ("pota", "POTA spots", &sp.pota, false),
        ("hamalert", "HamAlert", &sp.hamalert, true),
    ] {
        // (shown only once a login is set: the TypeScript server has no such feed)
        if id == "hamalert" && !s.enabled {
            continue;
        }
        let error = if !connected {
            s.last_error.clone()
        } else if s.connected {
            None
        } else {
            Some(
                s.last_error
                    .clone()
                    .unwrap_or_else(|| "not connected".into()),
            )
        };
        add(
            id,
            label,
            s.enabled,
            text(s.ok_at.clone()),
            text(error),
            Some(1),
            true,
            false,
        );
    }

    let meta = |key: &str| -> Option<Option<String>> {
        row(c, "SELECT value FROM sats_meta WHERE key = ?", [key], |r| {
            r.get::<_, Option<String>>(0)
        })
        .map(Option::flatten)
    };
    add(
        "tle",
        "Satellite elements (CelesTrak)",
        true,
        text(meta("tle_fetched")?),
        text(meta("tle_error")?),
        Some(48),
        true,
        false,
    );
    add(
        "satnogs",
        "Satellite transmitters (SatNOGS)",
        env("SATS_TX_URL") != Some("off"),
        text(meta("tx_fetched")?),
        text(meta("tx_error")?),
        Some(96),
        true,
        false,
    );

    // the country file: when it was last looked for (the built-in copy has no time)
    let checked: Option<String> = if has_table(c, "dxcc_cty") {
        row(c, "SELECT checked_at FROM dxcc_cty WHERE id = 1", [], |r| {
            r.get::<_, Option<String>>(0)
        })?
        .flatten()
    } else {
        None
    };
    add(
        "cty",
        "Country file (cty.csv)",
        env("W1GIV_CTY_URL").map(w1giv_core::jsutil::trim) != Some("off"),
        text(checked),
        Value::Null,
        Some(8 * 24),
        true,
        false,
    );

    // there only when something is wrong
    let damaged = crate::db::damaged_ids(c).ok()?;
    if !damaged.is_empty() {
        add(
            "damaged",
            "Contacts that cannot be read",
            true,
            Value::Null,
            crate::db::damaged_words(&damaged).into(),
            None,
            true,
            true,
        );
    }

    if !has_table(c, "nets_sources") {
        return None;
    }
    for (id, label, var) in [
        (
            "directory",
            "Net directory sheet",
            "W1GIV_NET_DIRECTORY_CSV",
        ),
        ("hamfests", "Hamfest sheet", "W1GIV_HAMFEST_CSV"),
    ] {
        let found = row(
            c,
            "SELECT ok_at, error FROM nets_sources WHERE source = ?",
            [id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            },
        )?;
        let (ok, err) = found.unwrap_or_default();
        add(
            id,
            label,
            app.settings.get(var).is_some_and(|v| !v.is_empty()),
            text(ok),
            text(err),
            Some(30),
            true,
            false,
        );
    }

    let (ok, err) = app.contests_health.lock().unwrap().clone();
    add(
        "contests",
        "Contest calendar (WA7BNM)",
        !env("W1GIV_CONTESTS_FILE").is_some_and(|v| !v.is_empty()),
        text(ok),
        text(err),
        None,
        false,
        false,
    );

    let dir = env("W1GIV_LICENSES_DIR")
        .map(w1giv_core::jsutil::trim)
        .filter(|d| !d.is_empty());
    let licenses = dir.is_some_and(|d| std::fs::read_dir(d).is_ok_and(|mut r| r.next().is_some()));
    add(
        "licenses",
        "FCC license build",
        dir.is_some(),
        if licenses {
            iso(now).into()
        } else {
            Value::Null
        },
        if licenses {
            Value::Null
        } else {
            "the license folder is missing or empty".into()
        },
        None,
        true,
        !licenses,
    );

    let off = matches!(env("W1GIV_WSJTX_PORT"), Some("off" | "0"));
    let w = if off {
        None
    } else {
        Some(app.radio.wsjtx()?.listening())
    };
    add(
        "wsjtx",
        "WSJT-X UDP listener",
        w.is_some(),
        match &w {
            Some((port, None)) if *port != 0 => iso(now).into(),
            _ => Value::Null,
        },
        text(w.as_ref().and_then(|w| w.1.clone())),
        None,
        true,
        w.as_ref()
            .is_some_and(|w| w.1.as_ref().is_some_and(|e| !e.is_empty())),
    );

    let theirs = app.owns_view.lock().unwrap().theirs.clone();
    let ours = notice(app, c);
    if theirs.is_some() || ours.is_some() {
        let alert = theirs.is_some() || ours.as_ref().is_some_and(|o| o.1);
        let said: Vec<String> = theirs
            .into_iter()
            .chain(ours.map(|o| o.0))
            .filter(|s| !s.is_empty())
            .collect();
        add(
            "units",
            "Which server runs what",
            true,
            Value::Null,
            said.join(". ").into(),
            None,
            alert,
            true,
        );
    }
    Some(out)
}

pub async fn health(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let strict = db::query_get(&req.query, "strict").as_deref() == Some("1");
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let c = a.db.ready()?;
        let now = super::contests::clock_ms(&a);
        let mut bad: Vec<&str> = vec![];
        let list: Vec<Value> = feeds(&a, &c, now)?
            .into_iter()
            .map(|f| {
                let since = f.ok_at.as_str().filter(|s| !s.is_empty());
                // never worked: allow the server its first maxAge to get going
                let base = match since {
                    Some(s) => w1giv_core::adif::iso_ms(s),
                    None => Some(a.started_ms),
                };
                let old = f
                    .max_age_h
                    .zip(base)
                    .is_some_and(|(h, base)| now - base > h * 3_600_000);
                let stale = f.enabled && (f.down || old);
                if f.alert && stale {
                    bad.push(f.id);
                }
                json!({ "id": f.id, "label": f.label, "enabled": f.enabled, "okAt": f.ok_at, "error": f.error,
                    "maxAgeH": f.max_age_h, "alert": f.alert, "stale": stale })
            })
            .collect();
        let summary = if bad.is_empty() {
            "ok".to_string()
        } else {
            format!("stale: {}", bad.join(", "))
        };
        let body = json!({ "ok": bad.is_empty(), "summary": summary, "checkedAt": w1giv_core::log::iso_from_ms(now),
            "stale": bad, "feeds": list });
        Some(Reply::json(
            if !bad.is_empty() && strict { 503 } else { 200 },
            &body,
        ))
    })
    .await
    .ok()?
}
