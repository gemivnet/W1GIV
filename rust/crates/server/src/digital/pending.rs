//! Contacts held for review (`wsjtx_pending`), and what else the WSJT-X hub asks of the log as it takes a QSO: the
//! database half of `src/features/wsjtx.ts`. What waits (the kept QSOs, those waiting for a 73) is in [`super::kept`].

use super::unlogged::{self, Unlogged};
use super::view::Instance;
use super::{Ctx, Fail, R, lock, messages, row, rows, text, with_log, write, write_until};
use crate::entry::position_of;
use crate::log::{AddOpts, Log, qrz_from_of};
use crate::state::AppState;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Instant;
use w1giv_core::adif::{AdifRecord, iso_ms};
use w1giv_core::config::StationKind;
use w1giv_core::jsutil::{self, round};
use w1giv_core::stations::new_qso_problems;

/// How long ago a station may have called us for a QSO with it to stand.
pub(super) const CALLED_MS: i64 = 600_000;

/// A call without the hash brackets WSJT-X puts round a non-standard one.
pub fn bare(call: &str) -> String {
    call.replace(['<', '>'], "").to_uppercase()
}

fn state_number(cx: &Ctx, k: &str) -> Option<f64> {
    let v = cx.get_state(k)?;
    Some(jsutil::number(&v))
}

fn tries_value(v: f64) -> Option<i64> {
    (v.fract() == 0.0 && (0.0..=20.0).contains(&v)).then_some(v as i64)
}

/// How many times to call a station that does not answer; 0 = never stop.
pub fn tries_limit(cx: &Ctx) -> i64 {
    tries_value(state_number(cx, "wsjtx.tries").unwrap_or(1.0)).unwrap_or(1)
}

/// The same for the first call; follows the other until it is set.
pub fn first_tries(cx: &Ctx) -> i64 {
    cx.get_state("wsjtx.tries.first")
        .filter(|s| !s.is_empty())
        .and_then(|s| tries_value(jsutil::number(&s)))
        .unwrap_or_else(|| tries_limit(cx))
}

/// SWR that earns a warning, and SWR that stops transmitting.
pub fn swr_limits(cx: &Ctx) -> (f64, f64) {
    let v = cx.get_state("wsjtx.swr").unwrap_or_else(|| "2,3".into());
    let mut p = v.split(',').map(jsutil::number);
    let (w, s) = (p.next().unwrap_or(f64::NAN), p.next().unwrap_or(f64::NAN));
    (
        if (1.2..=5.0).contains(&w) { w } else { 2.0 },
        if (1.5..=10.0).contains(&s) { s } else { 3.0 },
    )
}

/// Contacts the operator discarded from the held list (`discarded`): never logged by the server on its own.
pub fn discarded(app: &AppState, call: &str, band: &str, at: i64) {
    let mut m = lock(&app.digital.discarded);
    m.insert(format!("{}|{}", bare(call), band.to_uppercase()), at);
    m.retain(|_, t| at - *t <= 3_600_000);
}

pub fn was_discarded(app: &AppState, call: &str, band: &str, since: i64) -> bool {
    lock(&app.digital.discarded)
        .get(&format!("{}|{}", bare(call), band.to_uppercase()))
        .is_some_and(|&t| t >= since)
}

/// A field that is there and not empty.
fn has<'a>(rec: &'a AdifRecord, k: &str) -> Option<&'a str> {
    rec.get(k).map(String::as_str).filter(|v| !v.is_empty())
}

/// `YYYYMMDD` and `HHMM[SS]` as `Date.parse` of the text the TypeScript builds.
fn when(d: &str, t: &str) -> Option<i64> {
    let s = |v: &str, a, b| jsutil::slice16(v, a, b);
    let sec = s(t, 4, 6);
    iso_ms(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        s(d, 0, 4),
        s(d, 4, 6),
        s(d, 6, 8),
        s(t, 0, 2),
        s(t, 2, 4),
        if sec.is_empty() { "00".into() } else { sec }
    ))
}

/// `stampMobile`: a mobile station's last reported position fills in where the QSO was made.
fn stamp_mobile(cx: &Ctx, rec: &mut AdifRecord) -> R<()> {
    let Some(st) = cx.live().filter(|s| s.kind == StationKind::Mobile) else {
        return Ok(());
    };
    let tz = cx.app.tz();
    let log = Log::new(
        cx.c,
        cx.stations,
        tz.as_deref(),
        cx.now,
        qrz_from_of(cx.app.settings.var("QRZ_FROM")),
    );
    let here = position_of(&log, st);
    let grid = here
        .grid
        .ok_or_else(|| Fail::Unreadable("the station's position has no grid".into()))?;
    let head = |g: &str| jsutil::slice16(g, 0, 4).to_uppercase();
    let mine = has(rec, "MY_GRIDSQUARE").map(str::to_string);
    if mine.as_ref().is_some_and(|m| head(m) != head(&grid)) {
        return Ok(()); // WSJT-X says somewhere else: trust it
    }
    let len = |g: &str| g.encode_utf16().count();
    if mine.is_none_or(|m| len(&m) < len(&grid)) {
        rec.insert("MY_GRIDSQUARE".into(), grid);
    }
    let state = here.state.filter(|s| !s.is_empty());
    if has(rec, "MY_STATE").is_none()
        && let Some(s) = &state
    {
        rec.insert("MY_STATE".into(), s.clone());
    }
    if has(rec, "MY_CNTY").is_none()
        && let Some(c) = here.county.filter(|c| !c.is_empty())
    {
        rec.insert(
            "MY_CNTY".into(),
            state.map_or(c.clone(), |s| format!("{s},{c}")),
        );
    }
    Ok(())
}

/// `stampGrid`: a contact logged without the station's grid gets the one it sent in the 3 hours before.
fn stamp_grid(cx: &Ctx, rec: &mut AdifRecord) -> R<()> {
    let (Some(call), Some(_), Some(date)) =
        (has(rec, "CALL"), has(rec, "BAND"), has(rec, "QSO_DATE"))
    else {
        return Ok(());
    };
    if rec
        .get("GRIDSQUARE")
        .is_some_and(|g| !jsutil::trim(g).is_empty())
    {
        return Ok(());
    }
    let t = rec.get("TIME_OFF").or_else(|| rec.get("TIME_ON"));
    let d = rec.get("QSO_DATE_OFF").map_or(date, String::as_str);
    let Some(at) = when(d, t.map_or("", String::as_str)) else {
        return Ok(());
    };
    // a quarter of an hour more: it was young enough when the contact began
    let known = w1giv_core::wsjtx::decodes::GRID_KNOWN_MS as i64 + 900_000;
    if let Some(g) = messages::grid_sent(cx, call, at, known)? {
        rec.insert("GRIDSQUARE".into(), g);
    }
    Ok(())
}

/// Fill in where the QSO was made and the grid the other station sent. What cannot be read is left out and named: it
/// never stops the QSO from being logged, so there is nothing to return.
pub fn stamp(app: &AppState, now: i64, rec: &mut AdifRecord) {
    let done = with_log(app, now, |cx| {
        if let Err(e) = stamp_mobile(cx, rec) {
            eprintln!("digital: the station's position: {e}");
        }
        stamp_grid(cx, rec)
    });
    if let Err(e) = done {
        eprintln!("digital: the station's grid: {e}");
    }
}

/// `txPowerUsed`: the median forward power of our transmissions to the station of a record.
pub fn tx_power_used(cx: &Ctx, rec: &AdifRecord) -> Option<f64> {
    let band = rec.get("BAND").map_or(String::new(), |b| b.to_uppercase());
    let (d, on) = (has(rec, "QSO_DATE")?, has(rec, "TIME_ON")?);
    if band.is_empty() {
        return None;
    }
    let from = when(d, on)? - 180_000;
    let off_date = rec.get("QSO_DATE_OFF").map_or(d, String::as_str);
    let off = rec.get("TIME_OFF").map_or(on, String::as_str);
    let to = when(off_date, off)? + 30_000;
    let found = rows(
        cx.c,
        "SELECT fwd, msg, start FROM perf_tx WHERE start >= ? AND start <= ? AND upper(band) = ? AND fwd IS NOT NULL AND fwd > 0",
        params![from, to, band],
        |r| {
            Ok((
                super::number(r, 0)?.unwrap_or(0.0),
                text(r, 1)?,
                super::int(r, 2)?,
            ))
        },
    )
    .ok()?;
    let call = rec.get("CALL").map_or(String::new(), |c| c.to_uppercase());
    // `.split(/\s+/)[0]`: empty when the text starts with a space
    let first = |m: &str| {
        let m = m.to_uppercase().replace(['<', '>'], "");
        let w = w1giv_core::digital::words(&m)[0];
        if m.starts_with(w) {
            w.to_string()
        } else {
            String::new()
        }
    };
    let mut fwd: Vec<f64> = found
        .iter()
        .filter(|r| !call.is_empty() && first(&r.1) == call)
        .map(|r| r.0)
        .collect();
    if fwd.is_empty() {
        fwd = found
            .iter()
            .filter(|r| r.2 >= from + 150_000)
            .map(|r| r.0)
            .collect();
    }
    fwd.retain(|x| x.is_finite());
    fwd.sort_by(f64::total_cmp);
    let m = fwd.len() / 2;
    match fwd.len() {
        0 => None,
        n if n % 2 == 1 => Some(fwd[m]),
        _ => Some((fwd[m - 1] + fwd[m]) / 2.0),
    }
}

/// `wattsText`.
pub fn watts_text(w: f64) -> String {
    jsutil::number_to_string(if w >= 10.0 {
        round(w)
    } else {
        round(w * 10.0) / 10.0
    })
}

/// `unheard`: why the server cannot confirm a QSO WSJT-X logged. None: it can.
pub fn unheard(inst: &Instance, rec: &AdifRecord) -> Option<String> {
    let call = bare(rec.get("CALL").map_or("", String::as_str));
    if call.is_empty() {
        return None;
    }
    let on = has(rec, "QSO_DATE")
        .zip(has(rec, "TIME_ON"))
        .and_then(|(d, t)| when(d, t));
    let Some(on) = on else {
        return Some(format!(
            "WSJT-X sent no QSO time for {call}, so the server cannot check that the station called you. Log it anyway or discard."
        ));
    };
    let band = rec.get("BAND").map_or(String::new(), |b| b.to_uppercase());
    if inst
        .addressed
        .iter()
        .any(|c| c.call == call && (band.is_empty() || c.band == band) && c.at >= on - CALLED_MS)
    {
        return None;
    }
    if inst.watch_since.is_none_or(|w| w == 0 || w > on - 60_000) {
        let iso = w1giv_core::log::iso_from_ms(on);
        return Some(format!(
            "The server was not receiving WSJT-X's decodes before this QSO began ({} UTC), so it cannot confirm {call} called you. Log it anyway or discard.",
            iso.get(11..16).unwrap_or("")
        ));
    }
    let on_band = if band.is_empty() {
        String::new()
    } else {
        format!(" on {}", band.to_lowercase())
    };
    Some(format!(
        "Never decoded {call} calling you{on_band}: WSJT-X may have logged a leftover DX call. Log it anyway or discard."
    ))
}

/// Whether the table has its `kind` column.
pub fn has_kind(c: &Connection) -> R<bool> {
    Ok(
        rows(c, "PRAGMA table_info(wsjtx_pending)", [], |r| text(r, 1))?
            .iter()
            .any(|n| n == "kind"),
    )
}

/// The `kind` column, added to tables made before it existed. Inside a write.
fn pending_table(c: &Connection) -> R<()> {
    if !has_kind(c)? {
        c.execute_batch(
            "ALTER TABLE wsjtx_pending ADD COLUMN kind TEXT NOT NULL DEFAULT 'profile';
             UPDATE wsjtx_pending SET kind = 'unheard' WHERE reason LIKE 'Never decoded%'",
        )?;
    }
    Ok(())
}

/// What became of a QSO WSJT-X logged. It is in the log (`id`), on the held list (`pending`) or kept (`kept`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub id: Option<i64>,
    /// Why it is not in the log; for a kept one, the notice to show (`keepQso`).
    pub error: Option<String>,
    pub pending: Option<i64>,
    /// A new QSO is in the log: the hub kicks the uploads.
    pub created: bool,
    /// The log could not take it now.
    pub kept: Option<KeptIn>,
}

/// Where a QSO the log could not take waits.
#[derive(Debug, PartialEq, Eq)]
pub struct KeptIn {
    /// None: only in memory.
    pub file: Option<PathBuf>,
}

/// `logOrHold`: log a WSJT-X QSO, or keep it for review with the reason. It cannot be lost: when neither can be
/// written, for whatever reason, it is kept ([`unlogged::keep`]) before this returns, and [`retry_kept`] logs it later.
#[must_use = "`error` and `kept` are what the operator has to be told"]
pub fn log_or_hold(
    app: &AppState,
    now: i64,
    rec: &AdifRecord,
    instance: &str,
    hold: Option<&str>,
    why: &str,
) -> Held {
    let hold = hold.filter(|h| !h.is_empty());
    let failed = match try_log_or_hold(app, now, rec, instance, hold, why) {
        Ok(Some(held)) => return held,
        Ok(None) => None,
        Err(e) if e.is_busy() => None,
        Err(e) => Some(e),
    };
    let file = unlogged::keep(
        app,
        &app.db.path,
        Unlogged {
            rec: rec.clone(),
            instance: instance.to_string(),
            hold: hold.map(str::to_string),
            await73: hold.is_some() && why == "await73",
        },
    );
    let call = has(rec, "CALL").unwrap_or("a station");
    let text = match failed {
        None => format!(
            "The log is in use by another program. Your QSO with {call} goes in as soon as it is free."
        ),
        Some(e) => {
            let place = match &file {
                Some(f) => format!("It is kept in {} and", f.display()),
                None => "It is only in memory, so do not restart the server. It".into(),
            };
            format!(
                "Your QSO with {call} could not be saved: {e}. {place} goes in as soon as the log can be written."
            )
        }
    };
    eprintln!("wsjtx: {text}");
    Held {
        error: Some(text),
        kept: Some(KeptIn { file }),
        ..Held::default()
    }
}

/// Write it to the log or the held list. `Ok(None)`: the log is busy and nothing was written.
pub(super) fn try_log_or_hold(
    app: &AppState,
    now: i64,
    rec: &AdifRecord,
    instance: &str,
    hold: Option<&str>,
    why: &str,
) -> R<Option<Held>> {
    let stations = app
        .stations()
        .ok_or_else(|| Fail::Unreadable("the station profiles cannot be read".into()))?;
    let tz = app.tz();
    let hold = hold.filter(|h| !h.is_empty());
    write(app, |c| {
        pending_table(c)?;
        let problems = new_qso_problems(&stations, std::slice::from_ref(rec), tz.as_deref());
        if hold.is_some() || !problems.is_empty() {
            let reason = match (hold, problems.first()) {
                (Some(h), _) => h.to_string(),
                (None, Some(p)) => p.reason.clone(),
                (None, None) => String::new(),
            };
            let kind = if hold.is_some() { why } else { "profile" };
            let adif = jsutil::to_json(rec).map_err(|e| Fail::Unreadable(e.to_string()))?;
            c.execute(
                "INSERT INTO wsjtx_pending (at, instance, call, adif, reason, kind) VALUES (?, ?, ?, ?, ?, ?)",
                params![
                    w1giv_core::log::iso_from_ms(now),
                    instance,
                    rec.get("CALL").map_or("", String::as_str),
                    adif,
                    reason,
                    kind
                ],
            )?;
            return Ok(Held {
                error: Some(reason),
                pending: Some(c.last_insert_rowid()),
                ..Held::default()
            });
        }
        let log = Log::new(
            c,
            &stations,
            tz.as_deref(),
            now,
            qrz_from_of(app.settings.var("QRZ_FROM")),
        );
        let added = log.add_qso(rec, "wsjtx", AddOpts::default())?;
        Ok(Held {
            id: added.as_ref().map(|a| a.id),
            created: added.is_some_and(|a| a.created),
            ..Held::default()
        })
    })
}

/// A row's stored record; None when it is damaged. Such a row stays on the list, shown without its details, and does
/// not keep the others from the log.
pub(super) fn record_of(adif: &str) -> Option<AdifRecord> {
    serde_json::from_str(adif).ok()
}

/// GET /api/wsjtx/pending. The table must have its `kind` column.
pub fn pending_list(c: &Connection) -> R<Value> {
    let found = rows(
        c,
        "SELECT id, at, instance, call, reason, adif, kind FROM wsjtx_pending ORDER BY id DESC",
        [],
        |r| {
            Ok((
                super::int(r, 0)?,
                [text(r, 1)?, text(r, 2)?, text(r, 3)?, text(r, 4)?],
                text(r, 5)?,
                text(r, 6)?,
            ))
        },
    )?;
    let mut out = vec![];
    for (id, [at, instance, call, reason], adif, kind) in found {
        let q = record_of(&adif).unwrap_or_default();
        let f = |k: &str| q.get(k).map_or("", String::as_str);
        out.push(json!({
            "id": id, "at": at, "instance": instance, "call": call, "reason": reason, "kind": kind,
            "band": f("BAND"), "mode": f("MODE"), "date": f("QSO_DATE"), "time": f("TIME_ON"),
            "myGrid": f("MY_GRIDSQUARE"), "stationCall": f("STATION_CALLSIGN"),
        }));
    }
    Ok(Value::Array(out))
}

/// The held rows a retry would take: every one no profile took, or the one asked for. Damaged ones are left out.
pub fn to_retry(c: &Connection, id: Option<f64>) -> R<Vec<(i64, AdifRecord, String)>> {
    let cols = |r: &rusqlite::Row<'_>| Ok((super::int(r, 0)?, text(r, 1)?, text(r, 2)?));
    let found = match id {
        Some(id) => rows(
            c,
            "SELECT id, adif, kind FROM wsjtx_pending WHERE id = ?",
            [id],
            cols,
        )?,
        None => rows(
            c,
            "SELECT id, adif, kind FROM wsjtx_pending WHERE kind = 'profile'",
            [],
            cols,
        )?,
    };
    Ok(found
        .into_iter()
        .filter_map(|(id, adif, kind)| Some((id, record_of(&adif)?, kind)))
        .collect())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Retried {
    pub logged: i64,
    pub still: i64,
}

/// `retryPending`: try held QSOs again. A row stays when the log refuses it. A busy log is an error, as in the
/// TypeScript; what was logged before it stays logged.
pub fn retry_pending(
    app: &AppState,
    now: i64,
    id: Option<f64>,
    force: bool,
    until: Instant,
) -> R<Retried> {
    let busy = || Fail::Unreadable("database is locked".into());
    let stations = app
        .stations()
        .ok_or_else(|| Fail::Unreadable("the station profiles cannot be read".into()))?;
    let tz = app.tz();
    let c = app
        .db
        .ready()
        .ok_or_else(|| Fail::Unreadable("the log cannot be opened".into()))?;
    if !has_kind(&c)? {
        write_until(app, until, pending_table)?.ok_or_else(busy)?;
    }
    let mut logged = 0;
    for (row_id, rec, kind) in to_retry(&c, id)? {
        if (kind != "profile" && !force)
            || !new_qso_problems(&stations, std::slice::from_ref(&rec), tz.as_deref()).is_empty()
        {
            continue;
        }
        // logged and taken off the list together, and only if no one else did it in the meantime
        let done = write_until(app, until, |c| {
            if row(
                c,
                "SELECT 1 FROM wsjtx_pending WHERE id = ?",
                [row_id],
                |_| Ok(()),
            )?
            .is_none()
            {
                return Ok(false);
            }
            let log = Log::new(
                c,
                &stations,
                tz.as_deref(),
                now,
                qrz_from_of(app.settings.var("QRZ_FROM")),
            );
            if log.add_qso(&rec, "wsjtx", AddOpts::default())?.is_none() {
                return Ok(false);
            }
            c.execute("DELETE FROM wsjtx_pending WHERE id = ?", [row_id])?;
            Ok(true)
        })?
        .ok_or_else(busy)?;
        if done {
            logged += 1;
        }
    }
    let still = row(&c, "SELECT COUNT(*) FROM wsjtx_pending", [], |r| {
        super::int(r, 0)
    })?
    .unwrap_or(0);
    Ok(Retried { logged, still })
}
