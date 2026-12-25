//! The heard layer of the Map page (`src/features/maps.ts`): `heard_daily` sums what we decoded (`perf_rx`) and who
//! heard us (PSK Reporter, WSPRnet) per UTC day, band and call. A request for the layer brings it up to date (at most
//! once a minute); the TypeScript server's 5-minute timer does so too, and either may, since the last day finished is
//! kept in the log (`state` `heard.done`). Only `heard_daily` is rewritten, a day at a time, from rows that all stay.

use crate::db::has_table;
use crate::routes::write::WRITE_LOCK;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, types::ValueRef};
use w1giv_core::log::iso_from_ms;

const DAY: i64 = 86_400_000;

/// A call worth placing: letters and a digit, no hashed `<...>` call.
fn call_ok(col: &str) -> String {
    format!(
        "length({col}) BETWEEN 3 AND 13 AND {col} GLOB '*[0-9]*' AND {col} GLOB '*[A-Z]*' AND {col} NOT GLOB '*[<>]*'"
    )
}

fn day_of(ms: i64) -> String {
    iso_from_ms(ms).chars().take(10).collect()
}

fn day_ms(day: &str) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    (d.format("%Y-%m-%d").to_string() == day).then(|| {
        d.and_hms_opt(0, 0, 0)
            .map(|t| t.and_utc().timestamp_millis())
    })?
}

/// `rebuildDay`, inside the caller's transaction.
fn rebuild_day(db: &Connection, day: &str, a: i64) -> rusqlite::Result<()> {
    let b = a + DAY;
    db.execute("DELETE FROM heard_daily WHERE day = ?", [day])?;
    let up = "ON CONFLICT (day, src, band, call) DO UPDATE SET n = n + excluded.n, best = max(coalesce(best, excluded.best), coalesce(excluded.best, best)),
      last = max(last, excluded.last), grid = CASE WHEN grid = '' THEN excluded.grid ELSE grid END";
    let ok = call_ok("call");
    let messages = has_table(db, "digital_messages");
    // decoded by us: every decode in perf_rx; digital_messages only for a day perf_rx has nothing
    let perf = has_table(db, "perf_rx")
        && db
            .prepare("SELECT 1 FROM perf_rx WHERE at >= ? AND at < ? LIMIT 1")?
            .exists([a, b])?;
    if perf {
        db.execute(
            &format!("INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'rx', ?, upper(band), upper(call), coalesce(substr(upper(max(NULLIF(grid, ''))), 1, 6), ''), count(*), max(snr), max(at) FROM perf_rx
      WHERE at >= ? AND at < ? AND call IS NOT NULL AND {ok} GROUP BY upper(band), upper(call) {up}"),
            params![day, a, b],
        )?;
    } else if messages {
        db.execute(
            &format!("INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'rx', ?, upper(band), upper(call), '', count(*), max(snr), max(at) FROM digital_messages
      WHERE at >= ? AND at < ? AND call IS NOT NULL AND {ok} GROUP BY upper(band), upper(call) {up}"),
            params![day, a, b],
        )?;
    }
    // the grid each station sent that day (its latest), from the messages
    if messages {
        let mut set = db.prepare(
            "UPDATE heard_daily SET grid = ? WHERE src = 'rx' AND day = ? AND call = ? AND grid = ''",
        )?;
        let mut st = db.prepare(
            "SELECT upper(call) AS call, upper(substr(message, -4)) AS g, max(at) FROM digital_messages
        WHERE at >= ? AND at < ? AND call IS NOT NULL AND upper(message) GLOB '* [A-R][A-R][0-9][0-9]' AND upper(substr(message, -4)) <> 'RR73'
        GROUP BY upper(call)",
        )?;
        let mut rows = st.query([a, b])?;
        while let Some(r) = rows.next()? {
            let call: rusqlite::types::Value = r.get(0)?;
            let grid: rusqlite::types::Value = r.get(1)?;
            set.execute(params![grid, day, call])?;
        }
    }
    // heard us: PSK Reporter (seconds) and WSPRnet
    let ok = call_ok("rx_call");
    if has_table(db, "psk_reports") {
        db.execute(
            &format!("INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'tx', ?, upper(band), upper(rx_call) AS call, substr(upper(max(rx_grid)), 1, 6), count(*), max(snr), max(at) * 1000 FROM psk_reports
      WHERE at >= ? AND at < ? AND band <> '' AND {ok} GROUP BY upper(band), upper(rx_call) {up}"),
            params![day, a / 1000, b / 1000],
        )?;
    }
    if has_table(db, "perf_wspr") {
        db.execute(
            &format!("INSERT INTO heard_daily (src, day, band, call, grid, n, best, last)
      SELECT 'tx', ?, upper(band), upper(rx_call) AS call, substr(upper(max(rx_grid)), 1, 6), count(*), max(snr), max(at) FROM perf_wspr
      WHERE at >= ? AND at < ? AND {ok} GROUP BY upper(band), upper(rx_call) {up}"),
            params![day, a, b],
        )?;
    }
    Ok(())
}

/// The first day any source has.
fn first_day(db: &Connection) -> Option<String> {
    [
        "SELECT MIN(at) AS t FROM perf_rx",
        "SELECT MIN(at) AS t FROM digital_messages",
        "SELECT MIN(at) * 1000 AS t FROM psk_reports",
        "SELECT MIN(at) AS t FROM perf_wspr",
    ]
    .iter()
    .filter_map(|sql| {
        db.query_row(sql, [], |r| {
            Ok(match r.get_ref(0)? {
                ValueRef::Integer(t) => Some(t),
                ValueRef::Real(t) => Some(t as i64),
                _ => None,
            })
        })
        .ok()
        .flatten()
    })
    .filter(|t| *t > 0)
    .min()
    .map(day_of)
}

/// Where a refresh starts: the last day finished (done again, for late reports), else the first there is. None when
/// `heard.done` is not a day: the TypeScript server is left to say what it makes of it.
pub struct Start(Option<(String, i64)>);

pub fn start_day(db: &Connection) -> Option<Start> {
    let done: Option<String> = db
        .query_row("SELECT v FROM state WHERE k = 'heard.done'", [], |r| {
            r.get(0)
        })
        .optional()
        .ok()?;
    let Some(d) = done.filter(|d| !d.is_empty()).or_else(|| first_day(db)) else {
        return Some(Start(None));
    };
    let ms = day_ms(&d)?;
    Some(Start(Some((d, ms))))
}

/// `refreshHeard`: every day from `from` to today.
pub fn refresh(db: &mut Connection, from: Start, now: i64) -> rusqlite::Result<()> {
    let Some((mut day, mut a)) = from.0 else {
        return Ok(());
    };
    let today = day_of(now);
    while day <= today {
        let _lock = WRITE_LOCK.blocking_lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        rebuild_day(&tx, &day, a)?;
        tx.commit()?;
        a += DAY;
        day = day_of(a);
    }
    // yesterday is done again next time too: PSK Reporter and WSPRnet reports come in late
    let _lock = WRITE_LOCK.blocking_lock();
    db.execute(
        "INSERT INTO state (k, v) VALUES ('heard.done', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        [day_of(now - DAY)],
    )?;
    Ok(())
}
