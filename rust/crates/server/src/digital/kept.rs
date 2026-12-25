//! What waits to be logged: the QSOs the log could not take, tried again (`retryKept`), and those held until the other
//! station's 73 (`awaiting`, `dropAwait`, `got73` of `src/features/wsjtx.ts`).

use super::pending::{
    CALLED_MS, Held, has_kind, log_or_hold, record_of, retry_pending, try_log_or_hold,
};
use super::{Fail, R, row, rows, text, unlogged, write};
use crate::state::AppState;
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use std::time::Instant;
use w1giv_core::adif::AdifRecord;

/// The fields of a record that are not empty, whatever their order: the file leaves out empty ones, and may put the
/// others in another order.
fn filled(rec: &AdifRecord) -> BTreeMap<&str, &str> {
    rec.iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

/// Whether this very contact is on the held list: stored before a crash, and the kept file not yet rewritten.
fn is_held(app: &AppState, rec: &AdifRecord) -> R<bool> {
    let c = app
        .db
        .ready()
        .ok_or_else(|| Fail::Unreadable("the log cannot be opened".into()))?;
    let found = rows(
        &c,
        "SELECT adif FROM wsjtx_pending WHERE call = ?",
        [rec.get("CALL").map_or("", String::as_str)],
        |r| text(r, 0),
    )?;
    Ok(found
        .iter()
        .filter_map(|a| record_of(a))
        .any(|q| filled(&q) == filled(rec)))
}

/// A kept QSO that is stored now.
#[derive(Debug)]
pub struct Stored {
    pub instance: String,
    pub call: String,
    pub held: Held,
}

pub use w1giv_core::wsjtx::logged::signed_off;

/// `retryKept`: try the QSOs the log could not take, oldest first, until one still does not go. Blocking.
///
/// `has_signed_off(instance, call, band)` is the hub's answer to whether that station has sent its final message
/// ([`signed_off`] of the instance with that id; false when the instance is gone). A QSO kept while its 73 was awaited
/// is then logged, not put on the waiting list. It is asked with nothing locked.
pub fn retry_kept(
    app: &AppState,
    now: i64,
    has_signed_off: impl Fn(&str, &str, &str) -> bool,
) -> Vec<Stored> {
    let mut stored = vec![];
    unlogged::drain(app, &app.db.path, |u| {
        let hold = u.hold.as_deref();
        let why = if u.await73 { "await73" } else { "unheard" };
        let held = match is_held(app, &u.rec) {
            Ok(true) => Some(Held {
                error: Some(hold.unwrap_or("held for review").to_string()),
                ..Held::default()
            }),
            Ok(false) => {
                let field = |k: &str| u.rec.get(k).map_or("", String::as_str);
                // their 73 came while the log could not be written: nothing to wait for any more
                let came = u.await73 && has_signed_off(&u.instance, field("CALL"), field("BAND"));
                try_log_or_hold(app, now, &u.rec, &u.instance, hold.filter(|_| !came), why)
                    .ok()
                    .flatten()
            }
            Err(_) => None,
        };
        let Some(held) = held else { return false };
        // an older copy that waited for the same 73
        if held.id.is_some() && u.await73 {
            let field = |k: &str| u.rec.get(k).map_or("", String::as_str);
            match awaited(app, field("CALL"), field("BAND"), now, CALLED_MS) {
                Ok(ids) => drop_rows(app, &ids),
                Err(e) => eprintln!("wsjtx: {e}"),
            }
        }
        stored.push(Stored {
            instance: u.instance.clone(),
            call: u.rec.get("CALL").cloned().unwrap_or_default(),
            held,
        });
        true
    });
    stored
}

/// `awaiting`: the held QSOs with a station on a band that wait for its 73, not older than `max_ms`: id and mode. A
/// damaged row has no band, and is passed over.
pub fn awaiting(
    c: &Connection,
    call: &str,
    band: &str,
    now: i64,
    max_ms: i64,
) -> R<Vec<(i64, String)>> {
    if !has_kind(c)? {
        return Ok(vec![]); // no column, no such row
    }
    let found = rows(
        c,
        "SELECT id, adif FROM wsjtx_pending WHERE kind = 'await73' AND call = ? AND at >= ?",
        params![call, w1giv_core::log::iso_from_ms(now - max_ms)],
        |r| Ok((super::int(r, 0)?, text(r, 1)?)),
    )?;
    Ok(found
        .into_iter()
        .filter_map(|(id, adif)| {
            let q = record_of(&adif).unwrap_or_default();
            let on = q.get("BAND").map_or("", String::as_str);
            (on.to_uppercase() == band.to_uppercase())
                .then(|| (id, q.get("MODE").cloned().unwrap_or_default()))
        })
        .collect())
}

fn awaited(app: &AppState, call: &str, band: &str, now: i64, max_ms: i64) -> R<Vec<(i64, String)>> {
    let c = app
        .db
        .ready()
        .ok_or_else(|| Fail::Unreadable("the log cannot be opened".into()))?;
    awaiting(&c, call, band, now, max_ms)
}

/// Take rows off the held list. One that cannot be taken off now is listed twice, not lost.
fn drop_rows(app: &AppState, ids: &[(i64, String)]) {
    for (id, _) in ids {
        if let Err(e) = write(app, |c| {
            c.execute("DELETE FROM wsjtx_pending WHERE id = ?", [id])?;
            Ok(())
        }) {
            eprintln!("wsjtx: {e}");
        }
    }
}

/// Hold a QSO until their 73 (the call that `wants73`). An older copy of it goes only once this one is stored.
#[must_use = "`error` and `kept` are what the operator has to be told"]
pub fn await_73(app: &AppState, now: i64, rec: &AdifRecord, instance: &str) -> Held {
    let call = rec
        .get("CALL")
        .map(String::as_str)
        .filter(|c| !c.is_empty())
        .unwrap_or("?");
    let band = rec.get("BAND").map_or("", String::as_str);
    let older = awaited(app, call, band, now, CALLED_MS).unwrap_or_else(|e| {
        eprintln!("wsjtx: {e}");
        vec![]
    });
    let reason = format!("{call} has not sent 73 yet.");
    let held = log_or_hold(app, now, rec, instance, Some(&reason), "await73");
    if held.kept.is_none() {
        drop_rows(app, &older);
    }
    held
}

/// `dropAwait`: the QSO is being logged by hand, so what waited for their 73 goes.
pub fn drop_await(app: &AppState, now: i64, call: &str, band: &str) {
    match awaited(app, call, band, now, 30 * 60_000) {
        Ok(ids) => drop_rows(app, &ids),
        Err(e) => eprintln!("wsjtx: {e}"),
    }
}

/// `got73`: their 73 is in, so what waited for it is logged: the mode and the id of each. A busy log: it stays on the
/// page's list.
pub fn got_73(app: &AppState, now: i64, call: &str, band: &str) -> Vec<(String, Option<i64>)> {
    let mut done = vec![];
    let run = || -> R<()> {
        for (row_id, mode) in awaited(app, call, band, now, CALLED_MS)? {
            #[allow(clippy::cast_precision_loss)]
            let id = Some(row_id as f64);
            if retry_pending(app, now, id, true, Instant::now())?.logged == 0 {
                continue;
            }
            let c = app
                .db
                .ready()
                .ok_or_else(|| Fail::Unreadable("the log cannot be opened".into()))?;
            let qso = row(
                &c,
                "SELECT id FROM qsos WHERE call = ? ORDER BY id DESC LIMIT 1",
                [call],
                |r| super::int(r, 0),
            )?;
            done.push((mode, qso));
        }
        Ok(())
    }();
    if let Err(e) = run {
        eprintln!("wsjtx: {e}");
    }
    done
}
