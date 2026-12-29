//! The log's write model: `Log` of `src/db.ts` (addQso and everything it uses, edits, deletes, busted marks, restore,
//! LoTW's copy) on one SQLite connection. The SQL is the TypeScript's, statement for statement, and so is the order
//! the statements run in; the stored text (`fields`, `defaults`, event details) is written the way `JSON.stringify`
//! writes it. `tests/writes_diff.rs` runs both implementations side by side and compares every table.

use crate::db::{self, QsoRow, has_table, parse_record};
use crate::services::common::MASS_DELETE;
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, OptionalExtension, params_from_iter};
use serde_json::{Map, Value, json};
use w1giv_core::adif::{AdifRecord, iso_ms, timestamp_ms};
use w1giv_core::config::Station;
use w1giv_core::jsutil;
use w1giv_core::log::*;
use w1giv_core::qso::{
    FUTURE_MS, MATCH_WINDOW_MS, QsoCore, adif_mode, band_edges, band_from_freq, core, is_call,
    mode_group,
};
use w1giv_core::records::{Row as RecRow, qrz_adif, qrz_fields, sha1_hex};
use w1giv_core::stations::UNASSIGNED;
use w1giv_core::stations::{assign_station, local_day};

/// Why a log operation did not happen. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogError {
    /// The log is not what the caller thinks it is (409).
    Conflict(String),
    /// The edit would give up a LoTW confirmation and the caller has not said that is fine (409).
    LosesConfirmation(String),
    /// A time text only JavaScript's looser date reader could take: the request must go to the TypeScript server.
    Unsupported,
    /// Anything else the TypeScript throws as a plain Error (422).
    Other(String),
}

impl LogError {
    pub fn message(&self) -> String {
        match self {
            LogError::Conflict(m) | LogError::LosesConfirmation(m) | LogError::Other(m) => {
                m.clone()
            }
            LogError::Unsupported => "unsupported".into(),
        }
    }
    pub fn is_conflict(&self) -> bool {
        matches!(self, LogError::Conflict(_) | LogError::LosesConfirmation(_))
    }
}

impl From<crate::db::CorruptJson> for LogError {
    fn from(e: crate::db::CorruptJson) -> Self {
        LogError::Other(e.to_string())
    }
}

impl From<w1giv_core::records::Unreadable> for LogError {
    fn from(e: w1giv_core::records::Unreadable) -> Self {
        LogError::Other(e.to_string())
    }
}

impl From<rusqlite::Error> for LogError {
    fn from(e: rusqlite::Error) -> Self {
        LogError::Other(e.to_string())
    }
}

pub type R<T> = Result<T, LogError>;

fn other<T>(m: impl Into<String>) -> R<T> {
    Err(LogError::Other(m.into()))
}

/// What `addQso` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddResult {
    pub id: i64,
    pub created: bool,
    pub filled: Option<bool>,
    pub station: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AddOpts<'a> {
    pub lotw_status: Option<&'a str>,
    pub no_merge: bool,
}

/// What the QSO page may change (`QsoEdit` of `src/db.ts`).
#[derive(Debug, Clone, Default)]
pub struct QsoEdit {
    pub call: Option<String>,
    pub band: Option<String>,
    pub mode: Option<String>,
    pub submode: Option<String>,
    pub freq: Option<String>,
    pub time: Option<String>,
    pub rst_sent: Option<String>,
    pub rst_rcvd: Option<String>,
    pub grid: Option<String>,
    pub name: Option<String>,
    pub qth: Option<String>,
    pub comment: Option<String>,
    pub notes: Option<String>,
    pub state: Option<String>,
    pub power: Option<String>,
    pub rig: Option<String>,
    pub antenna: Option<String>,
    pub lose_confirmation: bool,
}

/// Fields that describe the other station by its call.
const CALL_FIELDS: [&str; 9] = [
    "DXCC", "COUNTRY", "STATE", "CQZ", "ITUZ", "CNTY", "PFX", "CONT", "IOTA",
];

/// Every row of a query as a JSON object in column order (what `node:sqlite` hands back for `SELECT *`).
pub fn query_maps(
    c: &Connection,
    sql: &str,
    args: &[Sql],
) -> rusqlite::Result<Vec<Map<String, Value>>> {
    let mut st = c.prepare(sql)?;
    let names: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    let mut rows = st.query(params_from_iter(args.iter()))?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let mut m = Map::new();
        for (i, n) in names.iter().enumerate() {
            m.insert(
                n.clone(),
                match r.get_ref(i)? {
                    ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                    ValueRef::Integer(v) => json!(v),
                    ValueRef::Real(v) => serde_json::Number::from_f64(v)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                    ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).to_string()),
                },
            );
        }
        out.push(m);
    }
    Ok(out)
}

fn sql_of(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(w1giv_core::jsutil::to_json(other).unwrap_or_default()),
    }
}

/// The key order JavaScript gives an object read from or written as JSON.
pub fn js_obj(m: Map<String, Value>) -> Map<String, Value> {
    js_key_order(m.into_iter().collect()).into_iter().collect()
}

/// What `setQrz` is given. An `Option<Option<..>>` is `undefined` (outer `None`), `null` or a value.
#[derive(Default, Clone)]
pub struct QrzPatch {
    pub status: String,
    pub logid: Option<Option<String>>,
    pub uploaded_at: Option<String>,
    pub confirmed_at: Option<Option<String>>,
    pub error: Option<Option<String>>,
    pub hash: Option<String>,
}

/// What reassigning a row sets: station, upload status, defaults.
type Change = (String, String, String);

/// What `Log::begin` started.
#[derive(Clone, Copy)]
pub enum Tx {
    Top,
    Inner,
}

/// The log.
pub struct Log<'a> {
    pub c: &'a Connection,
    pub stations: &'a [Station],
    /// The server's time zone (`TZ`).
    pub tz: Option<&'a str>,
    /// The clock, in milliseconds since the epoch.
    pub now_ms: i64,
    /// `QRZ_FROM`: the first day QSOs go to QRZ.
    pub qrz_from: String,
}

/// `QRZ_FROM` as the TypeScript reads it.
pub fn qrz_from_of(env: Option<&str>) -> String {
    match env {
        Some(v)
            if v.len() == 10
                && v.bytes().enumerate().all(|(i, b)| {
                    if i == 4 || i == 7 {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                }) =>
        {
            v.to_string()
        }
        _ => "2026-12-08".into(),
    }
}

impl<'a> Log<'a> {
    pub fn new(
        c: &'a Connection,
        stations: &'a [Station],
        tz: Option<&'a str>,
        now_ms: i64,
        qrz_from: String,
    ) -> Self {
        Log {
            c,
            stations,
            tz,
            now_ms,
            qrz_from,
        }
    }

    pub fn now_iso(&self) -> String {
        iso_from_ms(self.now_ms)
    }

    pub fn station(&self, id: &str) -> Option<&'a Station> {
        self.stations.iter().find(|s| s.id == id)
    }

    pub fn qso(&self, id: i64) -> R<Option<QsoRow>> {
        Ok(db::qso(self.c, id)?)
    }

    fn qso_where(&self, sql: &str, args: &[Sql]) -> R<Vec<QsoRow>> {
        let mut st = self.c.prepare(sql)?;
        let rows = st.query_map(params_from_iter(args.iter()), QsoRow::from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    fn exec_batch(&self, sql: &str) -> R<()> {
        self.c.execute_batch(sql)?;
        Ok(())
    }

    fn rollback(&self) {
        if !self.c.is_autocommit() {
            let _ = self.c.execute_batch("ROLLBACK");
        }
    }

    /// Start a transaction that takes the write lock at once (`BEGIN IMMEDIATE`), so what is read inside it cannot
    /// change before it is written, even by the TypeScript server on the same file. Inside a transaction already
    /// open on this connection (a write route holds one around its read, check and write) it is a savepoint.
    pub fn begin(&self) -> R<Tx> {
        if self.c.is_autocommit() {
            let asked = std::time::Instant::now();
            self.exec_batch("BEGIN IMMEDIATE")?;
            // the beats could not be written while another program held the log
            if asked.elapsed() > std::time::Duration::from_secs(1) {
                crate::locks::renew_all(self.c);
            }
            Ok(Tx::Top)
        } else {
            self.exec_batch("SAVEPOINT w1giv_inner")?;
            Ok(Tx::Inner)
        }
    }

    pub fn commit(&self, tx: Tx) -> R<()> {
        match tx {
            Tx::Top => self.exec_batch("COMMIT"),
            Tx::Inner => self.exec_batch("RELEASE w1giv_inner"),
        }
    }

    /// Undo what `begin` started (never fails: it runs on the way out of an error).
    pub fn abort(&self, tx: Tx) {
        match tx {
            Tx::Top => self.rollback(),
            Tx::Inner => {
                let _ = self
                    .c
                    .execute_batch("ROLLBACK TO w1giv_inner; RELEASE w1giv_inner");
            }
        }
    }

    /// Run `f` in one transaction (BEGIN IMMEDIATE, as `inTx`).
    pub fn in_tx<T>(&self, f: impl FnOnce() -> R<T>) -> R<T> {
        let tx = self.begin()?;
        match f() {
            Ok(v) => {
                if let Err(e) = self.commit(tx) {
                    self.abort(tx);
                    return Err(e);
                }
                Ok(v)
            }
            Err(e) => {
                self.abort(tx);
                Err(e)
            }
        }
    }

    // ── state and events ──────────────────────────────────────────────────────────────────────────────────────────

    pub fn get_state(&self, k: &str) -> Option<String> {
        db::get_state(self.c, k)
    }

    pub fn set_state(&self, k: &str, v: &str) -> R<()> {
        self.c.execute(
            "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            [k, v],
        )?;
        Ok(())
    }

    /// `Log.event`: returns the new event's id.
    pub fn event(&self, kind: &str, ok: bool, summary: &str, detail: Option<&Value>) -> R<i64> {
        self.c.execute(
            "INSERT INTO events (at, kind, ok, summary, detail) VALUES (?, ?, ?, ?, ?)",
            rusqlite::params![
                self.now_iso(),
                kind,
                i64::from(ok),
                summary,
                detail.map(|d| w1giv_core::jsutil::to_json(d).unwrap_or_default())
            ],
        )?;
        Ok(self.c.last_insert_rowid())
    }

    // ── matching ──────────────────────────────────────────────────────────────────────────────────────────────────

    fn at(&self, ts: &str, ms: i64) -> String {
        iso_from_ms_z(timestamp_ms(ts).unwrap_or(0) + ms)
    }

    /// The row already holding this contact, on the SAME station only (see `findMatch` in `src/db.ts`).
    pub fn find_match(&self, c: &QsoCore, station: &str, from_lotw: bool) -> R<Option<QsoRow>> {
        let rows = self.qso_where(
            "SELECT * FROM qsos WHERE call = ? AND band = ? AND station = ? AND ts BETWEEN ? AND ? ORDER BY ts",
            &[
                Sql::Text(c.call.clone()),
                Sql::Text(c.band.clone()),
                Sql::Text(station.to_string()),
                Sql::Text(self.at(&c.ts, -MATCH_WINDOW_MS)),
                Sql::Text(self.at(&c.ts, MATCH_WINDOW_MS)),
            ],
        )?;
        let ok: Vec<QsoRow> = rows.iter().filter(|r| !r.is_busted()).cloned().collect();
        let live = alike(c, ok, from_lotw);
        let same = |r: &QsoRow| {
            sent_as(c, r)
                && adif_mode_key(&r.mode, &r.submode) == adif_mode_key(&c.mode, &c.submode)
        };
        if !from_lotw {
            return Ok(live
                .into_iter()
                .next()
                .or_else(|| rows.iter().find(|r| r.is_busted() && same(r)).cloned()));
        }
        let old: Vec<&QsoRow> = rows
            .iter()
            .filter(|r| r.is_busted() && sent_as(c, r))
            .collect();
        Ok(live
            .iter()
            .find(|r| same(r))
            .cloned()
            .or_else(|| old.iter().find(|r| same(r)).map(|r| (*r).clone()))
            .or_else(|| live.first().cloned())
            .or_else(|| old.first().map(|r| (*r).clone())))
    }

    /// QSOs already in the log that a contact typed by hand is probably the same as, on every station.
    pub fn probable_duplicates(&self, c: &QsoCore) -> R<Vec<QsoRow>> {
        let rows = self.qso_where(
            "SELECT * FROM qsos WHERE call = ? AND band = ? AND ts BETWEEN ? AND ? ORDER BY ts",
            &[
                Sql::Text(c.call.clone()),
                Sql::Text(c.band.clone()),
                Sql::Text(self.at(&c.ts, -MATCH_WINDOW_MS)),
                Sql::Text(self.at(&c.ts, MATCH_WINDOW_MS)),
            ],
        )?;
        Ok(alike(c, rows, false))
    }

    /// The fields a new QSO would take from its station, before it is saved.
    pub fn defaults_of(&self, rec: &AdifRecord, station: &str) -> AdifRecord {
        self.defaults_for(rec, self.station(station))
    }

    fn defaults_for(&self, rec: &AdifRecord, st: Option<&Station>) -> AdifRecord {
        defaults_for(rec, st, &mut |s, b| antenna_for_band(self.c, s, b))
    }

    fn may_upload(&self, rec: &AdifRecord, st: Option<&Station>) -> bool {
        may_upload(rec, st, self.now_ms)
    }

    fn status_for(&self, wanted: &str, st: Option<&Station>, rec: &AdifRecord) -> String {
        status_for(wanted, st, rec, self.now_ms)
    }

    // ── addQso ────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Add a contact, or merge it into the row that already holds it. None if the record is unusable.
    /// Runs in one transaction that takes the write lock first, so what it reads cannot change before it writes.
    pub fn add_qso(&self, rec: &AdifRecord, source: &str, opts: AddOpts) -> R<Option<AddResult>> {
        self.in_tx(|| self.add_qso_inner(rec, source, opts))
    }

    fn add_qso_inner(&self, rec: &AdifRecord, source: &str, opts: AddOpts) -> R<Option<AddResult>> {
        let Some(c) = core(rec) else {
            return Ok(None);
        };
        let station_id = assign_station(rec, self.stations, self.tz);
        let existing = if opts.no_merge {
            None
        } else {
            self.find_match(&c, &station_id, source == "lotw")?
        };
        let now = self.now_iso();
        if let Some(existing) = existing {
            let mut merged = parse_record(&existing.fields)?;
            // Fill only what is empty
            for (k, v) in rec {
                if merged.get(k).is_none_or(String::is_empty) {
                    merged.insert(k.clone(), v.clone());
                }
            }
            // ...except a LoTW confirmation: what the other station certified wins.
            if source == "lotw" && rec.get("QSL_RCVD").map(String::as_str) == Some("Y") {
                apply_lotw_qsl(&mut merged, rec);
            }
            let mut sources = sources_of(&existing);
            if !sources.iter().any(|s| s == source) {
                sources.push(source.to_string());
            }
            let status = if opts.lotw_status == Some("in_lotw") {
                "in_lotw".to_string()
            } else {
                existing.lotw_status.clone()
            };
            let defaults = keep_stamped(
                &parse_record(if existing.defaults.is_empty() {
                    "{}"
                } else {
                    &existing.defaults
                })?,
                self.defaults_for(&merged, self.station(&existing.station)),
                &merged,
            );
            let fields = record_json(&sort_keys(&merged));
            self.c.execute(
                "UPDATE qsos SET fields = ?, defaults = ?, lotw_status = ?, freq = COALESCE(freq, ?), sources = ?, updated_at = ? WHERE id = ?",
                rusqlite::params![
                    fields,
                    record_json(&defaults),
                    status,
                    rec.get("FREQ").map(|f| jsutil::unhalf(f)),
                    sources.join(","),
                    now,
                    existing.id
                ],
            )?;
            self.qrz_refresh(Some(&[existing.id]))?;
            return Ok(Some(AddResult {
                id: existing.id,
                created: false,
                filled: Some(fields != existing.fields),
                station: existing.station,
            }));
        }
        let st = self.station(&station_id);
        self.c.execute(
            "INSERT INTO qsos (id, station, call, band, mode, submode, mode_group, ts, freq, source, sources, lotw_status, fields,
               defaults, created_at, updated_at) VALUES (
               (SELECT MAX(COALESCE((SELECT MAX(id) FROM qsos), 0), CAST(v AS INTEGER)) + 1 FROM state WHERE k = 'qsos.id_high'),
               ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                station_id,
                c.call,
                c.band,
                c.mode,
                c.submode,
                c.mode_group,
                c.ts,
                rec.get("FREQ").map(|f| jsutil::unhalf(f)),
                source,
                source,
                self.status_for(opts.lotw_status.unwrap_or("new"), st, rec),
                record_json(&sort_keys(rec)),
                record_json(&self.defaults_for(rec, st)),
                now,
                now
            ],
        )?;
        let id = self.c.last_insert_rowid();
        self.qrz_refresh(Some(&[id]))?;
        Ok(Some(AddResult {
            id,
            created: true,
            filled: None,
            station: station_id,
        }))
    }

    // ── LoTW's copy ───────────────────────────────────────────────────────────────────────────────────────────────

    pub fn set_lotw(
        &self,
        id: i64,
        status: Option<&str>,
        uploaded_at: Option<&str>,
        qsl: Option<bool>,
        qsl_date: Option<Option<&str>>,
    ) -> R<()> {
        let Some(row) = self.qso(id)? else {
            return Ok(());
        };
        self.c.execute(
            "UPDATE qsos SET lotw_status = ?, lotw_uploaded_at = ?, lotw_qsl = ?, lotw_qsl_date = ?, updated_at = ? WHERE id = ?",
            rusqlite::params![
                status.map(str::to_string).unwrap_or(row.lotw_status),
                uploaded_at.map(str::to_string).or(row.lotw_uploaded_at),
                qsl.map(i64::from).unwrap_or(row.lotw_qsl),
                match qsl_date {
                    None => row.lotw_qsl_date,
                    Some(d) => d.map(str::to_string),
                },
                self.now_iso(),
                id
            ],
        )?;
        Ok(())
    }

    /// Keep LoTW's record. Once it said confirmed, a later copy without that changes nothing certified.
    pub fn upsert_lotw_record(&self, key: &str, qso_id: i64, rec: &AdifRecord) -> R<()> {
        self.c.execute(
            "INSERT INTO lotw_records (key, qso_id, qsl_rcvd, qslrdate, rxqso, rxqsl, fields, seen_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET qso_id = excluded.qso_id,
               qsl_rcvd = CASE WHEN qsl_rcvd = 'Y' THEN 'Y' ELSE COALESCE(excluded.qsl_rcvd, qsl_rcvd) END, qslrdate = COALESCE(excluded.qslrdate, qslrdate),
               rxqso = COALESCE(excluded.rxqso, rxqso), rxqsl = COALESCE(excluded.rxqsl, rxqsl),
               fields = CASE WHEN qsl_rcvd = 'Y' AND excluded.qsl_rcvd IS NOT 'Y' THEN fields ELSE excluded.fields END, seen_at = excluded.seen_at",
            rusqlite::params![
                key,
                qso_id,
                rec.get("QSL_RCVD"),
                rec.get("QSLRDATE"),
                rec.get("APP_LOTW_RXQSO"),
                rec.get("APP_LOTW_RXQSL"),
                record_json(&sort_keys(rec)),
                self.now_iso()
            ],
        )?;
        Ok(())
    }

    /// `applyLotwRecord` of `src/sync.ts`: fold one LoTW record into the log. (created, new QSL), or None if unusable.
    /// Runs in one transaction that takes the write lock first, so what it reads cannot change before it writes.
    pub fn apply_lotw_record(&self, rec: &AdifRecord) -> R<Option<(bool, bool)>> {
        self.in_tx(|| self.apply_lotw_record_inner(rec))
    }

    fn apply_lotw_record_inner(&self, rec: &AdifRecord) -> R<Option<(bool, bool)>> {
        let Some(res) = self.add_qso(
            rec,
            "lotw",
            AddOpts {
                lotw_status: Some("in_lotw"),
                no_merge: false,
            },
        )?
        else {
            return Ok(None);
        };
        let before = self.qso(res.id)?.unwrap();
        let qsl = rec.get("QSL_RCVD").map(String::as_str) == Some("Y");
        let date: Option<String> = if qsl {
            rec.get("QSLRDATE")
                .cloned()
                .or(before.lotw_qsl_date.clone())
        } else {
            before.lotw_qsl_date.clone()
        };
        self.set_lotw(
            res.id,
            Some("in_lotw"),
            None,
            Some(qsl || before.lotw_qsl == 1),
            Some(date.as_deref()),
        )?;
        self.upsert_lotw_record(&lotw_key(rec), res.id, rec)?;
        Ok(Some((res.created, qsl && before.lotw_qsl != 1)))
    }

    // ── QRZ ───────────────────────────────────────────────────────────────────────────────────────────────────────

    /// The call a station's QRZ book is in (from its last STATUS), else the profile's.
    pub fn qrz_call(&self, st: &Station) -> String {
        self.get_state(&format!("qrz.{}.book", st.id))
            .and_then(|t| db::js_value(&t))
            .and_then(|v| v.get("callsign").map(|c| (js_truthy(c), js_string(c))))
            .filter(|(t, _)| *t)
            .map(|(_, s)| s)
            .unwrap_or_else(|| st.callsign.clone())
    }

    /// Bring QRZ state in line with the rows (all rows, or the ids given). Returns how many rows changed.
    pub fn qrz_refresh(&self, ids: Option<&[i64]>) -> R<usize> {
        let mut changed = 0;
        let scope = match ids {
            Some(ids) => format!(
                " AND id IN ({})",
                if ids.is_empty() {
                    "NULL".to_string()
                } else {
                    ids.iter().map(|_| "?").collect::<Vec<_>>().join(",")
                }
            ),
            None => String::new(),
        };
        let args: Vec<Sql> = ids
            .unwrap_or(&[])
            .iter()
            .map(|i| Sql::Integer(*i))
            .collect();
        let out = format!(
            "(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED') = 'Y' OR (ts < '{}' AND qrz_logid IS NULL))",
            self.qrz_from
        );
        changed += self.c.execute(
            &format!(
                "UPDATE qsos SET qrz_status = 'skip' WHERE qrz_status != 'skip' AND {out}{scope}"
            ),
            params_from_iter(args.iter()),
        )?;
        changed += self.c.execute(
            &format!(
                "UPDATE qsos SET qrz_status = 'new' WHERE qrz_status = 'skip' AND NOT {out}{scope}"
            ),
            params_from_iter(args.iter()),
        )?;
        let rows = self.qso_where(
            &format!(
                "SELECT * FROM qsos WHERE qrz_status IN ('uploaded', 'confirmed', 'error') AND qrz_hash IS NOT NULL{scope}"
            ),
            &args,
        )?;
        for r in rows {
            if !r.readable() {
                continue;
            }
            let Some(st) = self.station(&r.station) else {
                continue;
            };
            let rec = qrz_fields(
                &RecRow {
                    fields: &r.fields,
                    defaults: &r.defaults,
                    band: &r.band,
                    mode: &r.mode,
                    call: &r.call,
                },
                &self.qrz_call(st),
            )?;
            if Some(sha1_hex(&qrz_adif(&rec))) != r.qrz_hash {
                self.c.execute(
                    "UPDATE qsos SET qrz_status = 'new', qrz_error = NULL WHERE id = ?",
                    [r.id],
                )?;
                changed += 1;
            }
        }
        Ok(changed)
    }

    // ── station assignment, QRZ and LoTW bookkeeping ──────────────────────────────────────────────────────────────

    /// The station, upload status and defaults a row should have, None when it already has them. The second is the
    /// station the row is held on when LoTW already has it from another one.
    fn reassigned(&self, r: &QsoRow) -> R<(Option<Change>, Option<Value>)> {
        let rec = parse_record(&r.fields)?;
        let sent = r.is_sent();
        let mut station = assign_station(&rec, self.stations, self.tz);
        let mut held = None;
        if sent && station != r.station && r.station != "unassigned" {
            held = Some(json!({ "id": r.id, "station": r.station, "now": station }));
            station = r.station.clone();
        }
        let st = self.station(&station);
        let mut status = r.lotw_status.clone();
        if status == "new" || status == "not_for_upload" {
            let keep_queue = r.lotw_status == "new"
                && station == r.station
                && st.is_some_and(|s| {
                    s.archive
                        && s.to.as_deref().is_none_or(|t| {
                            t.is_empty()
                                || local_day(&r.ts, self.tz).unwrap_or_default().as_str() <= t
                        })
                });
            status = if keep_queue && self.may_upload(&rec, st) {
                "new".into()
            } else {
                self.status_for("new", st, &rec)
            };
        }
        // the rig and antenna stamped when the QSO was logged stay: a later profile change is not history
        let defaults = if sent && station == r.station {
            r.defaults.clone()
        } else if station == r.station {
            record_json(&keep_stamped(
                &parse_record(&r.defaults)?,
                self.defaults_for(&rec, st),
                &rec,
            ))
        } else {
            record_json(&self.defaults_for(&rec, st))
        };
        if station == r.station && status == r.lotw_status && defaults == r.defaults {
            return Ok((None, held));
        }
        Ok((Some((station, status, defaults)), held))
    }

    /// `Log.reassign`: run station assignment and upload eligibility again (every server start). Returns (rows
    /// changed, rows held on the station LoTW has them under). What each row should be is worked out without the
    /// write lock; it is taken only when something has to be written, and each such row is read again inside it
    /// (one a program changed in between is worked out afresh), so nothing to change takes no lock at all.
    pub fn reassign(&self) -> R<(usize, usize)> {
        self.reassign_with(false)
    }

    /// `unassign`: a person asked for it (`w1giv-server reassign --allow-unassign`). Without that, more than 25
    /// contacts (or 5% of the log) about to lose their station at once stay where they are, with their copies at QRZ:
    /// that is more likely a profile lost or mistyped in stations.yaml than what anyone meant.
    pub fn reassign_with(&self, unassign: bool) -> R<(usize, usize)> {
        let mut rows = self.qso_where("SELECT * FROM qsos", &[])?;
        let total = rows.len();
        // a damaged contact stays exactly as it is
        rows.retain(QsoRow::readable);
        self.note_damaged()?;
        let mut held: std::collections::BTreeMap<i64, Value> = Default::default();
        let mut todo: Vec<(QsoRow, Change)> = vec![];
        for r in rows {
            let (change, h) = self.reassigned(&r)?;
            if let Some(h) = h {
                held.insert(r.id, h);
            }
            if let Some(c) = change {
                todo.push((r, c));
            }
        }
        let loses = |r: &QsoRow, c: &Change| c.0 == UNASSIGNED && r.station != UNASSIGNED;
        let lost = todo.iter().filter(|(r, c)| loses(r, c)).count();
        let many = MASS_DELETE.max((total as f64 * 0.05).ceil() as usize);
        let keep = !unassign && lost > many;
        if keep {
            todo.retain(|(r, c)| !loses(r, c));
        }
        self.note_kept(if keep { lost } else { 0 })?;
        let before: usize = self
            .get_state("reassign.held")
            .map(|v| jsutil::number(&v))
            .map(|n| if n.is_nan() { 0 } else { n as usize })
            .unwrap_or(0);
        if todo.is_empty() && held.len() == before {
            return Ok((0, held.len()));
        }
        let mut changed = 0;
        let tx = self.begin()?;
        let mut run = || -> R<()> {
            for (seen, change) in &todo {
                let mut change = change.clone();
                // read again under the lock: a row changed meanwhile is worked out afresh
                match self.qso(seen.id)? {
                    None => continue,
                    Some(now) if !now.readable() => continue,
                    Some(now) => {
                        let same = now.fields == seen.fields
                            && now.defaults == seen.defaults
                            && now.station == seen.station
                            && now.lotw_status == seen.lotw_status
                            && now.lotw_uploaded_at == seen.lotw_uploaded_at
                            && now.lotw_attempted_at == seen.lotw_attempted_at;
                        if !same {
                            held.remove(&now.id);
                            let (c, h) = self.reassigned(&now)?;
                            if let Some(h) = h {
                                held.insert(now.id, h);
                            }
                            match c {
                                Some(c) if !(keep && loses(&now, &c)) => change = c,
                                _ => continue,
                            }
                        }
                    }
                }
                let (station, status, defaults) = change;
                self.c.execute(
                    "UPDATE qsos SET station = ?, lotw_status = ?, defaults = ?, updated_at = ? WHERE id = ?",
                    rusqlite::params![station, status, defaults, self.now_iso(), seen.id],
                )?;
                changed += 1;
            }
            let before: usize = self
                .get_state("reassign.held")
                .map(|v| jsutil::number(&v))
                .map(|n| if n.is_nan() { 0 } else { n as usize })
                .unwrap_or(0);
            if held.len() != before {
                self.set_state("reassign.held", &held.len().to_string())?;
                if !held.is_empty() {
                    self.event(
                        "reassign",
                        false,
                        &format!(
                            "{} QSOs already sent to LoTW stay on the station they were sent from, though the profiles now place them elsewhere",
                            held.len()
                        ),
                        Some(&json!({ "held": held.values().take(50).collect::<Vec<_>>() })),
                    )?;
                }
            }
            Ok(())
        };
        match run() {
            Ok(()) => {
                if let Err(e) = self.commit(tx) {
                    self.abort(tx);
                    return Err(e);
                }
            }
            Err(e) => {
                self.abort(tx);
                return Err(e);
            }
        }
        Ok((changed, held.len()))
    }

    /// An event naming the contacts that cannot be read, when the list changes.
    pub fn note_damaged(&self) -> R<()> {
        let ids = db::damaged_ids(self.c)?;
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        if self.get_state("damaged.ids").unwrap_or_default() == list {
            return Ok(());
        }
        self.set_state("damaged.ids", &list)?;
        if !ids.is_empty() {
            let words = db::damaged_words(&ids);
            tracing::warn!("{words}");
            self.event("damaged", false, &words, None)?;
        }
        Ok(())
    }

    /// Say once how many contacts a reassign left on their station, and again when the number changes.
    fn note_kept(&self, kept: usize) -> R<()> {
        let before = self.get_state("reassign.kept");
        if before.as_deref().unwrap_or("0") == kept.to_string() {
            return Ok(());
        }
        self.set_state("reassign.kept", &kept.to_string())?;
        if kept > 0 {
            let words = format!(
                "{kept} QSOs would lose their station with the profiles as they are now; they were left where they are and nothing was taken off QRZ. If that is right, run w1giv-server reassign --allow-unassign"
            );
            tracing::warn!("{words}");
            self.event("reassign", false, &words, None)?;
        }
        Ok(())
    }

    /// `Log.lotwWins`: rows merged before LoTW's confirmation fields won take them from the confirming LoTW record.
    pub fn lotw_wins(&self) -> R<usize> {
        let mut st = self.c.prepare(
            "SELECT q.id, q.fields, (SELECT l.fields FROM lotw_records l WHERE l.qso_id = q.id AND l.qsl_rcvd = 'Y'
      ORDER BY l.seen_at DESC LIMIT 1) qslf FROM qsos q WHERE q.lotw_qsl = 1",
        )?;
        let rows: Vec<(i64, String, Option<String>)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        drop(st);
        let mut n = 0;
        for (id, fields, qslf) in rows {
            let Some(qslf) = qslf else { continue };
            let (Ok(mut f), Ok(qsl)) = (parse_record(&fields), parse_record(&qslf)) else {
                continue;
            };
            let before = record_json(&sort_keys(&f));
            apply_lotw_qsl(&mut f, &qsl);
            let after = record_json(&sort_keys(&f));
            if after == before {
                continue;
            }
            self.c.execute(
                "UPDATE qsos SET fields = ?, updated_at = ? WHERE id = ?",
                rusqlite::params![after, self.now_iso(), id],
            )?;
            self.qrz_refresh(Some(&[id]))?;
            n += 1;
        }
        Ok(n)
    }

    /// `Log.setQrz`: `None` leaves a column as it is; `Some(None)` empties it (where the TypeScript passes null).
    pub fn set_qrz(&self, id: i64, p: &QrzPatch) -> R<()> {
        let Some(row) = self.qso(id)? else {
            return Ok(());
        };
        self.c.execute(
            "UPDATE qsos SET qrz_status = ?, qrz_logid = ?, qrz_uploaded_at = ?, qrz_confirmed_at = ?, qrz_error = ?, qrz_hash = ? WHERE id = ?",
            rusqlite::params![
                p.status,
                p.logid.clone().unwrap_or(row.qrz_logid),
                p.uploaded_at.clone().or(row.qrz_uploaded_at),
                p.confirmed_at.clone().unwrap_or(row.qrz_confirmed_at),
                p.error.clone().unwrap_or(row.qrz_error),
                p.hash.clone().or(row.qrz_hash),
                id
            ],
        )?;
        Ok(())
    }

    /// `Log.markAttempted`: these are about to go out to LoTW.
    pub fn mark_attempted(&self, ids: &[i64]) -> R<()> {
        let now = self.now_iso();
        for id in ids {
            self.c.execute(
                "UPDATE qsos SET lotw_attempted_at = COALESCE(lotw_attempted_at, ?) WHERE id = ?",
                rusqlite::params![now, id],
            )?;
        }
        Ok(())
    }

    /// `Log.requeueStuck`: QSOs TQSL called uploaded that LoTW never showed go back in the queue.
    pub fn requeue_stuck(&self, older_than_hours: i64) -> R<usize> {
        let cutoff = iso_from_ms(self.now_ms - older_than_hours * 3_600_000);
        Ok(self.c.execute(
            "UPDATE qsos SET lotw_status = 'new' WHERE lotw_status = 'uploaded' AND lotw_uploaded_at < ? AND COALESCE(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y'",
            [cutoff],
        )?)
    }

    // ── busted ────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Runs in one transaction that takes the write lock first, so what it reads cannot change before it writes.
    pub fn mark_busted(&self, id: i64, corrected: Option<i64>) -> R<()> {
        self.in_tx(|| self.mark_busted_inner(id, corrected))
    }

    fn mark_busted_inner(&self, id: i64, corrected: Option<i64>) -> R<()> {
        let Some(r) = self.qso(id)? else {
            return Ok(());
        };
        let mut f = parse_record(&r.fields)?;
        f.insert("APP_W1GIV_BUSTED".into(), "Y".into());
        let corrected = corrected.filter(|c| *c != 0);
        if let Some(by) = corrected {
            f.insert("APP_W1GIV_CORRECTED_BY".into(), by.to_string());
        }
        self.c.execute(
            "UPDATE qsos SET fields = ?, lotw_status = CASE lotw_status WHEN 'new' THEN 'not_for_upload' ELSE lotw_status END, updated_at = ? WHERE id = ?",
            rusqlite::params![record_json(&sort_keys(&f)), self.now_iso(), id],
        )?;
        // QRZ already has the wrong call: take it off the book (the next QRZ run sends DELETE)
        if let Some(logid) = r.qrz_logid.as_deref().filter(|l| !l.is_empty()) {
            self.c.execute(
                "INSERT INTO qrz_deletes (station, logid, at) VALUES (?, ?, strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
                [&r.station, logid],
            )?;
            self.c.execute(
                "UPDATE qsos SET qrz_logid = NULL, qrz_hash = NULL, qrz_uploaded_at = NULL, qrz_confirmed_at = NULL, qrz_error = NULL WHERE id = ?",
                [id],
            )?;
        }
        self.qrz_refresh(Some(&[id]))?;
        let mut d = Map::new();
        d.insert("id".into(), json!(id));
        if let Some(by) = corrected {
            d.insert("correctedId".into(), json!(by));
        }
        d.insert("call".into(), json!(r.call));
        self.event(
            "busted",
            true,
            &format!(
                "QSO {id} ({}, {}) was a busted call{}",
                r.call,
                r.lotw_status,
                corrected
                    .map(|c| format!("; corrected as QSO {c}"))
                    .unwrap_or_default()
            ),
            Some(&Value::Object(d)),
        )?;
        Ok(())
    }

    /// A QSO marked busted by mistake counts again, and goes to LoTW if it never got there.
    /// Runs in one transaction that takes the write lock first, so what it reads cannot change before it writes.
    pub fn unbust(&self, id: i64) -> R<()> {
        self.in_tx(|| self.unbust_inner(id))
    }

    fn unbust_inner(&self, id: i64) -> R<()> {
        let Some(r) = self.qso(id)? else {
            return other("no such QSO");
        };
        let mut f = parse_record(&r.fields)?;
        if f.get("APP_W1GIV_BUSTED").map(String::as_str) != Some("Y") {
            return other("this QSO is not marked busted");
        }
        let by = jsutil::number(
            f.get("APP_W1GIV_CORRECTED_BY")
                .map(String::as_str)
                .unwrap_or("NaN"),
        );
        let by_row = if by != 0.0 && !by.is_nan() && by == by.trunc() && by.abs() < 9.0e15 {
            self.qso(by as i64)?
        } else {
            None
        };
        if let Some(o) = by_row.filter(|o| !o.is_busted()) {
            return Err(LogError::Conflict(format!(
                "QSO {} ({}) was logged as the corrected one. Delete that first, or both would count.",
                jsutil::number_to_string(by),
                o.call
            )));
        }
        f.shift_remove("APP_W1GIV_BUSTED");
        f.shift_remove("APP_W1GIV_CORRECTED_BY");
        let status = if r.lotw_status == "not_for_upload" {
            self.status_for("new", self.station(&r.station), &f)
        } else {
            r.lotw_status.clone()
        };
        self.c.execute(
            "UPDATE qsos SET fields = ?, lotw_status = ?, updated_at = ? WHERE id = ?",
            rusqlite::params![record_json(&sort_keys(&f)), status, self.now_iso(), id],
        )?;
        self.qrz_refresh(Some(&[id]))?;
        self.event(
            "busted",
            true,
            &format!("QSO {id} ({}) is no longer marked busted", r.call),
            Some(&json!({ "id": id, "call": r.call })),
        )?;
        Ok(())
    }

    /// Stop when a QSO is not the one the page showed: another call, or changed since.
    pub fn expect(&self, id: i64, call: Option<&Value>, updated: Option<&Value>) -> R<()> {
        let Some(r) = self.qso(id)? else {
            return Ok(());
        };
        let differs = |v: Option<&Value>, now: &str| {
            v.is_some_and(|v| js_truthy(v) && *v != Value::String(now.to_string()))
        };
        if differs(call, &r.call) || differs(updated, &r.updated_at) {
            return Err(LogError::Conflict(format!(
                "Nothing was changed: the QSO with {} is not as this page showed it. Reload the page and try again.",
                r.call
            )));
        }
        Ok(())
    }

    // ── edit ──────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Change a QSO from the QSO page (see `editQso` in `src/db.ts` for the rules). (id, busted)
    /// Runs in one transaction that takes the write lock first, so what it reads cannot change before it writes.
    pub fn edit_qso(&self, id: i64, e: &QsoEdit) -> R<(i64, Option<i64>)> {
        self.in_tx(|| self.edit_qso_inner(id, e))
    }

    fn edit_qso_inner(&self, id: i64, e: &QsoEdit) -> R<(i64, Option<i64>)> {
        let Some(r) = self.qso(id)? else {
            return other("no such QSO");
        };
        let mut f = parse_record(&r.fields)?;
        if f.get("APP_W1GIV_BUSTED").map(String::as_str) == Some("Y") {
            return other("this QSO is marked busted; edit the corrected one");
        }
        fn set(f: &mut AdifRecord, k: &str, v: &Option<String>) {
            let Some(v) = v else { return };
            let t = jsutil::trim(v);
            if t.is_empty() {
                f.shift_remove(k);
            } else {
                f.insert(k.to_string(), t.to_string());
            }
        }
        set(&mut f, "RST_SENT", &e.rst_sent);
        set(&mut f, "RST_RCVD", &e.rst_rcvd);
        set(&mut f, "NAME", &e.name);
        set(&mut f, "QTH", &e.qth);
        set(&mut f, "COMMENT", &e.comment);
        set(&mut f, "NOTES", &e.notes);
        set(&mut f, "MY_RIG", &e.rig);
        set(&mut f, "MY_ANTENNA", &e.antenna);
        if let Some(p) = &e.power {
            let w = watts(p).map_err(LogError::Other)?;
            set(&mut f, "TX_PWR", &Some(w));
        }
        if let Some(s) = &e.state {
            let t = jsutil::trim(s);
            if !t.is_empty() && !state_ok(t) {
                return other("state: the two letter code");
            }
            set(&mut f, "STATE", &Some(t.to_uppercase()));
        }
        if let Some(g) = &e.grid {
            let g = jsutil::trim(g);
            if !g.is_empty() && !grid_ok(g) {
                return other("grid: a 4, 6 or 8 character locator");
            }
            set(&mut f, "GRIDSQUARE", &Some(g.to_string()));
        }
        let mut next = f.clone();
        if let Some(c) = &e.call {
            let c = jsutil::trim(c).to_uppercase();
            if !is_call(&c) {
                return other("call: not a callsign");
            }
            next.insert("CALL".into(), c);
        }
        if let Some(b) = &e.band {
            next.insert("BAND".into(), jsutil::trim(b).to_uppercase());
        }
        if let Some(m) = &e.mode {
            // FT4 or USB typed as the mode is a submode in ADIF (MFSK, SSB)
            let m = adif_mode(m, e.submode.as_deref());
            next.insert("MODE".into(), m.mode);
            match m.submode.filter(|s| !s.is_empty()) {
                Some(s) => next.insert("SUBMODE".into(), s),
                None => next.shift_remove("SUBMODE"),
            };
        } else if let Some(s) = &e.submode {
            let m = jsutil::trim(s).to_uppercase();
            if m.is_empty() {
                next.shift_remove("SUBMODE");
            } else {
                next.insert("SUBMODE".into(), m);
            }
        }
        if let Some(fr) = &e.freq {
            let fr = jsutil::trim(fr);
            if !fr.is_empty() && {
                let n = jsutil::number(fr);
                n.is_nan() || n <= 0.0
            } {
                return other("freq: MHz");
            }
            if fr.is_empty() {
                next.shift_remove("FREQ");
            } else {
                next.insert("FREQ".into(), fr.to_string());
            }
            // a frequency and a band that disagree would go to LoTW as a QSO nobody can match
            let on = band_from_freq(Some(fr));
            if !fr.is_empty() && on.is_none() {
                return other(format!("freq: {fr} MHz is not on an amateur band"));
            }
            if let Some(on) = on {
                if e.band.is_none() {
                    next.insert("BAND".into(), on.to_string());
                } else if next.get("BAND").map(String::as_str) != Some(on) {
                    return other(format!(
                        "freq: {fr} MHz is not on {}",
                        next.get("BAND").map(String::as_str).unwrap_or("undefined")
                    ));
                }
            }
        }
        if let Some(t) = &e.time {
            let ms = match parse_js_date(t, self.tz) {
                JsDate::Ms(ms) => ms,
                JsDate::Invalid => return other("time: not a date"),
                JsDate::Unsupported => return Err(LogError::Unsupported),
            };
            let iso = iso_from_ms(ms);
            if ms > self.now_ms + FUTURE_MS && iso[..19] != jsutil::slice16(&r.ts, 0, 19) {
                return other("time: that is in the future (the time is UTC)");
            }
            next.insert("QSO_DATE".into(), iso[..10].replace('-', ""));
            next.insert("TIME_ON".into(), iso[11..19].replace(':', ""));
        }
        // a new band without a new frequency: the old frequency is on the wrong band
        if e.freq.is_none()
            && next.get("FREQ").is_some_and(|f| !f.is_empty())
            && next.get("BAND").map(String::as_str) != Some(r.band.as_str())
            && let Some((lo, hi)) = band_edges(next.get("BAND").map(String::as_str).unwrap_or(""))
        {
            let n = jsutil::number(&next["FREQ"]);
            if n < lo || n > hi {
                next.shift_remove("FREQ");
            }
        }
        // a new call: the old call's entity and places are someone else's
        if next.get("CALL").map(String::as_str) != Some(r.call.as_str()) {
            for k in CALL_FIELDS {
                next.shift_remove(k);
            }
            if let Some(s) = e
                .state
                .as_deref()
                .map(jsutil::trim)
                .filter(|s| !s.is_empty())
            {
                next.insert("STATE".into(), s.to_uppercase());
            }
        }
        let Some(c) = core(&next) else {
            return other("call, band, date and time are needed");
        };
        if band_edges(&c.band).is_none() {
            return other(format!("band: {} is not an amateur band", c.band));
        }
        let core_changed = c.call != r.call
            || c.band != r.band
            || c.mode != r.mode
            || c.submode != r.submode
            || c.ts != r.ts;
        let sent = r.is_sent();
        let sent_ts = f
            .get("APP_W1GIV_SENT_TS")
            .cloned()
            .unwrap_or_else(|| r.ts.clone());
        let in_place = !sent
            || (c.call == r.call
                && c.band == r.band
                && mode_group(Some(&c.mode), Some(&c.submode)).as_str() == r.mode_group
                && match (timestamp_ms(&c.ts), iso_ms(&sent_ts)) {
                    (Some(a), Some(b)) => (a - b).abs() <= MATCH_WINDOW_MS,
                    _ => false,
                });
        if core_changed && !in_place {
            if let Some(st) = self.station(&r.station).filter(|s| s.archive) {
                return other(format!(
                    "LoTW has this QSO from {}, an archived station, so a corrected one could not be sent. Its call, band, mode and time stay.",
                    st.name
                ));
            }
            if r.lotw_qsl == 1 && !e.lose_confirmation {
                return Err(LogError::LosesConfirmation(
                    "LoTW has confirmed this QSO. Changing it this way gives that confirmation up."
                        .into(),
                ));
            }
        }
        if sent && c.ts != r.ts {
            next.insert("APP_W1GIV_SENT_TS".into(), sent_ts);
        }
        let now = self.now_iso();
        // A new time may be another station's day: never onto an archive or nowhere
        let mut station = r.station.clone();
        if c.ts != r.ts && !(sent && in_place) {
            let to = assign_station(&next, self.stations, self.tz);
            let st = self.station(&to);
            if to != r.station {
                let Some(st) = st else {
                    return other("time: no station profile covers that date");
                };
                if st.archive {
                    return other(format!(
                        "time: that date belongs to {}, an archived station",
                        st.name
                    ));
                }
                station = to.clone();
            }
            let in_dates = |x: Option<&Station>, ts: &str| {
                let d = local_day(ts, self.tz).unwrap_or_default();
                x.is_none_or(|x| {
                    x.from
                        .as_deref()
                        .is_none_or(|f| f.is_empty() || d.as_str() >= f)
                        && x.to
                            .as_deref()
                            .is_none_or(|t| t.is_empty() || d.as_str() <= t)
                })
            };
            if let Some(st) = st
                && !in_dates(Some(st), &c.ts)
                && (to != r.station || in_dates(Some(st), &r.ts))
            {
                return other(format!(
                    "time: {} is dated {} to {}",
                    st.name,
                    st.from.as_deref().unwrap_or("the start"),
                    st.to.as_deref().unwrap_or("now")
                ));
            }
        }
        if core_changed && !in_place {
            // the old call's entity, state and LoTW notes belong to the old record
            let mut fresh = AdifRecord::new();
            for (k, v) in &next {
                if k.starts_with("APP_LOTW_")
                    || k.starts_with("APP_W1GIV_")
                    || k == "QSL_RCVD"
                    || k == "QSLRDATE"
                {
                    continue;
                }
                fresh.insert(k.clone(), v.clone());
            }
            let Some(a) = self.add_qso(
                &fresh,
                "edit",
                AddOpts {
                    lotw_status: None,
                    no_merge: true,
                },
            )?
            else {
                return other("the corrected QSO is not usable");
            };
            self.mark_busted(id, Some(a.id))?;
            // a contest log holding the old one follows to the corrected one
            self.follow_contest(&r, a.id, &c, &next, next.get("FREQ") != f.get("FREQ"))?;
            return Ok((a.id, Some(id)));
        }
        let st = self.station(&station);
        let mut defaults = parse_record(if r.defaults.is_empty() {
            "{}"
        } else {
            &r.defaults
        })?;
        if station != r.station {
            defaults = self.defaults_for(&next, st);
        } else if c.band != r.band && defaults.get("MY_ANTENNA").is_some_and(|a| !a.is_empty()) {
            // the antenna came from the station for the old band
            let from = st
                .and_then(|s| s.antenna.clone())
                .unwrap_or_else(|| defaults["MY_ANTENNA"].clone());
            match antenna_for_band(self.c, &from, &c.band) {
                None => {
                    defaults.shift_remove("MY_ANTENNA");
                }
                Some(a) => {
                    defaults.insert("MY_ANTENNA".into(), a);
                }
            }
        }
        let status = if sent
            || (station == r.station && r.lotw_status == "new" && self.may_upload(&next, st))
        {
            r.lotw_status.clone()
        } else {
            self.status_for("new", st, &next)
        };
        self.c.execute(
            "UPDATE qsos SET station = ?, lotw_status = ?, defaults = ?, call = ?, band = ?, mode = ?, submode = ?, mode_group = ?, ts = ?, freq = ?, fields = ?, updated_at = ? WHERE id = ?",
            rusqlite::params![
                station,
                status,
                record_json(&defaults),
                c.call,
                c.band,
                c.mode,
                c.submode,
                mode_group(Some(&c.mode), Some(&c.submode)).as_str(),
                c.ts,
                next.get("FREQ").map(|f| jsutil::unhalf(f)),
                record_json(&sort_keys(&next)),
                now,
                id
            ],
        )?;
        self.follow_contest(&r, id, &c, &next, next.get("FREQ") != f.get("FREQ"))?;
        self.qrz_refresh(Some(&[id]))?;
        self.event(
            "edit",
            true,
            &format!(
                "QSO {id} ({}) changed{}",
                r.call,
                if core_changed {
                    format!(": now {} {} {} {}", c.call, c.band, c.mode, c.ts)
                } else {
                    String::new()
                }
            ),
            Some(&json!({ "id": id })),
        )?;
        Ok((id, None))
    }

    /// `followContest`: carry a correction of `was` into the contest rows that point at it, pointed at row `to`.
    fn follow_contest(
        &self,
        was: &QsoRow,
        to: i64,
        now: &QsoCore,
        after: &AdifRecord,
        new_freq: bool,
    ) -> R<()> {
        if !has_table(self.c, "contest_qsos") {
            return Ok(());
        }
        let before = parse_record(&was.fields)?;
        let freq = after.get("FREQ");
        let text = |s: &str| Sql::Text(s.to_string());
        let mut set: Vec<(&str, Sql)> = vec![("qso_id", Sql::Integer(to))];
        if now.call != was.call {
            set.push(("call", text(&now.call)));
        }
        if now.band != was.band {
            set.push(("band", text(&now.band)));
        }
        if now.mode != was.mode || now.submode != was.submode {
            let typed = ["USB", "LSB", "FT4", "JS8", "PSK31"].contains(&now.submode.as_str());
            set.push(("mode", text(if typed { &now.submode } else { &now.mode })));
        }
        if new_freq {
            let khz = freq
                .filter(|f| !f.is_empty())
                .map(|f| jsutil::round(jsutil::number(f) * 1e6) / 1e3);
            set.push(("freq", khz.map_or(Sql::Null, Sql::Real)));
        }
        let rows = query_maps(
            self.c,
            "SELECT id, created_main, sent, rcvd FROM contest_qsos WHERE qso_id = ?",
            &[Sql::Integer(was.id)],
        )?;
        for row in &rows {
            let mut cols = set.clone();
            if now.ts != was.ts
                && (rows.len() == 1 || row.get("created_main").is_some_and(js_truthy))
            {
                cols.push(("ts", text(&now.ts)));
            }
            // the report a contest log holds is the one corrected, if it was that one
            for (col, key) in [("sent", "RST_SENT"), ("rcvd", "RST_RCVD")] {
                let held = row
                    .get(col)
                    .and_then(Value::as_str)
                    .ok_or(LogError::Unsupported)?;
                // `JSON.parse`, as followContest reads it: any value goes; text it cannot read, or `null`, throws there
                let x = jsutil::from_js::<Value>(held)
                    .ok()
                    .filter(|v| !v.is_null())
                    .ok_or(LogError::Unsupported)?;
                let Some(new) = after.get(key).filter(|v| !v.is_empty()) else {
                    continue;
                };
                let Value::Object(mut x) = x else {
                    continue;
                };
                if before.get(key) != Some(new)
                    && x.get("rst").and_then(Value::as_str).is_some()
                    && x.get("rst").and_then(Value::as_str) == before.get(key).map(String::as_str)
                {
                    x.insert("rst".into(), Value::String(new.clone()));
                    cols.push((
                        col,
                        Sql::Text(
                            jsutil::to_json(&Value::Object(x))
                                .map_err(|_| LogError::Unsupported)?,
                        ),
                    ));
                }
            }
            let names: Vec<String> = cols.iter().map(|(k, _)| format!("{k} = ?")).collect();
            let mut args: Vec<Sql> = cols.into_iter().map(|(_, v)| v).collect();
            args.push(sql_of(row.get("id").unwrap_or(&Value::Null)));
            self.c.execute(
                &format!("UPDATE contest_qsos SET {} WHERE id = ?", names.join(", ")),
                params_from_iter(args.iter()),
            )?;
        }
        Ok(())
    }

    /// `keepText`: COMMENT and NOTES of a row merged into another are added to that one's.
    pub fn keep_text(&self, id: i64, from: &AdifRecord) -> R<()> {
        self.in_tx(|| {
            let Some(r) = self.qso(id)? else {
                return Ok(());
            };
            let mut f = parse_record(&r.fields)?;
            let mut changed = false;
            for k in ["COMMENT", "NOTES"] {
                let Some(more) = from.get(k).filter(|m| !m.is_empty()) else {
                    continue;
                };
                if f.get(k)
                    .is_some_and(|x| !x.is_empty() && x.contains(more.as_str()))
                {
                    continue;
                }
                let all = match f.get(k).filter(|x| !x.is_empty()) {
                    Some(x) => format!("{x} / {more}"),
                    None => more.clone(),
                };
                f.insert(k.to_string(), all);
                changed = true;
            }
            if !changed {
                return Ok(());
            }
            self.c.execute(
                "UPDATE qsos SET fields = ?, updated_at = ? WHERE id = ?",
                rusqlite::params![record_json(&sort_keys(&f)), self.now_iso(), id],
            )?;
            self.qrz_refresh(Some(&[id]))?;
            Ok(())
        })
    }

    // ── delete, restore ───────────────────────────────────────────────────────────────────────────────────────────

    /// Delete a QSO. One already sent to LoTW is marked busted instead. (deleted, busted, undo event)
    /// Runs in one transaction that takes the write lock first, so what it reads cannot change before it writes.
    pub fn delete_qso(&self, id: i64) -> R<(bool, bool, Option<i64>)> {
        self.in_tx(|| self.delete_qso_inner(id))
    }

    fn delete_qso_inner(&self, id: i64) -> R<(bool, bool, Option<i64>)> {
        let Some(r) = self.qso(id)? else {
            return other("no such QSO");
        };
        if r.is_sent() {
            self.mark_busted(id, None)?;
            return Ok((false, true, None));
        }
        let row = query_maps(
            self.c,
            "SELECT * FROM qsos WHERE id = ?",
            &[Sql::Integer(id)],
        )?
        .into_iter()
        .next()
        .map(Value::Object)
        .unwrap_or(Value::Null);
        let tx = self.begin()?;
        let done = (|| -> R<i64> {
            let links = self.links(id)?;
            self.drop_qso(id)?;
            let detail = json!({ "id": id, "call": r.call, "row": row, "links": links });
            self.event(
                "delete",
                true,
                &format!(
                    "QSO {id} ({} {} {} {}) deleted",
                    r.call, r.band, r.mode, r.ts
                ),
                Some(&detail),
            )
        })();
        match done {
            Ok(undo) => {
                if let Err(e) = self.commit(tx) {
                    self.abort(tx);
                    return Err(e);
                }
                Ok((true, false, Some(undo)))
            }
            Err(e) => {
                self.abort(tx);
                Err(e)
            }
        }
    }

    /// Take one QSO out of the log and off everything that points at it (the caller holds the transaction).
    pub fn drop_qso(&self, id: i64) -> R<()> {
        let Some(r) = self.qso(id)? else {
            return Ok(());
        };
        if r.is_sent() {
            return other(format!("QSO {id} was sent to LoTW"));
        }
        if has_table(self.c, "qsl_cards") {
            if has_table(self.c, "qsl_card_qsos") {
                // a card holding other contacts stays, on one of them, and its pictures with it
                self.move_card_off(id)?;
                self.c.execute(
                    "DELETE FROM qsl_card_qsos WHERE qso_id = ?1 OR card_id IN (SELECT id FROM qsl_cards WHERE qso_id = ?1)",
                    [id],
                )?;
            }
            if has_table(self.c, "qsl_scans") {
                self.c.execute(
                    "UPDATE qsl_scans SET card_id = NULL WHERE card_id IN (SELECT id FROM qsl_cards WHERE qso_id = ?)",
                    [id],
                )?;
            }
            self.keep_card_record(id)?;
            self.c
                .execute("DELETE FROM qsl_cards WHERE qso_id = ?", [id])?;
        }
        if has_table(self.c, "contest_qsos") {
            self.c.execute(
                "UPDATE contest_qsos SET qso_id = NULL, created_main = 0 WHERE qso_id = ?",
                [id],
            )?;
        }
        self.c
            .execute("DELETE FROM lotw_records WHERE qso_id = ?", [id])?;
        self.c.execute("DELETE FROM qsos WHERE id = ?", [id])?;
        Ok(())
    }

    /// A card that was mailed or received has nowhere left to go with its contact: what happened stays on record
    /// (the card manager's own tables).
    fn keep_card_record(&self, id: i64) -> R<()> {
        if !has_table(self.c, "qsl_kept") {
            return Ok(());
        }
        type Kept = (
            i64,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            String,
        );
        let card: Option<Kept> = self
            .c
            .query_row(
                "SELECT c.id, q.call, q.ts, c.sent_at, c.rcvd_at, c.postage_cents, COALESCE(c.via, '') FROM qsl_cards c JOIN qsos q ON q.id = c.qso_id
                 WHERE c.qso_id = ? AND (c.sent_at IS NOT NULL OR c.rcvd_at IS NOT NULL)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?;
        let Some((card, call, ts, sent, rcvd, cents, via)) = card else {
            return Ok(());
        };
        self.c.execute(
            "INSERT OR REPLACE INTO qsl_kept (card_id, call, ts, sent_at, rcvd_at, postage_cents, via, deleted_at) VALUES (?, ?, ?, ?, ?, ?, ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            rusqlite::params![card, call, ts, sent, rcvd, cents, via],
        )?;
        let day = |d: &Option<String>| d.as_deref().and_then(|d| d.get(..10)).map(str::to_string);
        let words = [
            Some(format!(
                "the contact of {} was deleted",
                ts.get(..10).unwrap_or(&ts)
            )),
            day(&sent).map(|d| format!("our card was mailed {d}")),
            day(&rcvd).map(|d| format!("theirs arrived {d}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        self.c.execute(
            "INSERT INTO qsl_history (call, at, kind, words) VALUES (?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), 'card record kept', ?)",
            rusqlite::params![crate::routes::lookup::home_call(&call.to_uppercase()), words],
        )?;
        Ok(())
    }

    fn move_card_off(&self, id: i64) -> R<()> {
        let next: Option<(i64, i64)> = self
            .c
            .query_row(
                "SELECT c.id, e.qso_id FROM qsl_cards c JOIN qsl_card_qsos e ON e.card_id = c.id JOIN qsos q ON q.id = e.qso_id
                 WHERE c.qso_id = ?1 AND e.qso_id != ?1
                   AND NOT EXISTS (SELECT 1 FROM qsl_cards o WHERE o.qso_id = e.qso_id AND (o.queued_at IS NOT NULL OR o.sent_at IS NOT NULL OR o.rcvd_at IS NOT NULL))
                 ORDER BY q.ts DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((card, to)) = next else {
            return Ok(());
        };
        // an unused row the old page may have left on that contact
        self.c
            .execute("DELETE FROM qsl_cards WHERE qso_id = ?", [to])?;
        self.c
            .execute("UPDATE qsl_cards SET qso_id = ? WHERE id = ?", [to, card])?;
        self.c.execute(
            "DELETE FROM qsl_card_qsos WHERE card_id = ? AND qso_id = ?",
            [card, to],
        )?;
        Ok(())
    }

    /// Everything that points at a QSO: its paper card and scans, contest rows, LoTW records, imports.
    pub fn links(&self, id: i64) -> R<Value> {
        let all = |t: &str, sql: &str| -> R<Value> {
            Ok(if has_table(self.c, t) {
                Value::Array(
                    query_maps(self.c, sql, &[Sql::Integer(id)])?
                        .into_iter()
                        .map(Value::Object)
                        .collect(),
                )
            } else {
                json!([])
            })
        };
        let mut out = json!({
            "cards": all("qsl_cards", "SELECT * FROM qsl_cards WHERE qso_id = ?")?,
            "scans": all("qsl_scans", "SELECT id, card_id FROM qsl_scans WHERE card_id IN (SELECT id FROM qsl_cards WHERE qso_id = ?)")?,
            "contest": all("contest_qsos", "SELECT id, call, ts, created_main FROM contest_qsos WHERE qso_id = ?")?,
            "lotw": all("lotw_records", "SELECT * FROM lotw_records WHERE qso_id = ?")?,
            "imports": all("log_import_rows", "SELECT * FROM log_import_rows WHERE qso_id = ?")?,
        });
        // the card manager's shared cards: only said when there is one, as TypeScript knows nothing of them
        if has_table(self.c, "qsl_card_qsos") {
            let shared = query_maps(
                self.c,
                "SELECT card_id, qso_id FROM qsl_card_qsos WHERE qso_id = ?1 OR card_id IN (SELECT id FROM qsl_cards WHERE qso_id = ?1)",
                &[Sql::Integer(id)],
            )?;
            if !shared.is_empty() {
                out["cardQsos"] = Value::Array(shared.into_iter().map(Value::Object).collect());
                out["mainQso"] = json!(id);
            }
        }
        Ok(out)
    }

    /// `insert`: the row's own columns that the table has, in the table's order.
    fn insert(&self, t: &str, row: &Map<String, Value>, or: &str) -> R<i64> {
        let mut st = self.c.prepare(&format!("PRAGMA table_info({t})"))?;
        let cols: Vec<String> = st
            .query_map([], |r| r.get::<_, String>("name"))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|c| row.contains_key(c))
            .collect();
        let args: Vec<Sql> = cols.iter().map(|c| sql_of(&row[c])).collect();
        self.c.execute(
            &format!(
                "INSERT {or} INTO {t} ({}) VALUES ({})",
                cols.join(", "),
                cols.iter().map(|_| "?").collect::<Vec<_>>().join(", ")
            ),
            params_from_iter(args.iter()),
        )?;
        Ok(self.c.last_insert_rowid())
    }

    fn rows_of<'v>(l: &'v Value, k: &str) -> Vec<&'v Map<String, Value>> {
        l.get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default()
    }

    /// Hang what pointed at a deleted QSO on another row (the same one put back, or the one that replaced it).
    pub fn relink(&self, id: i64, l: &Value) -> R<()> {
        for c in Self::rows_of(l, "cards") {
            if !has_table(self.c, "qsl_cards")
                || self
                    .c
                    .query_row("SELECT 1 FROM qsl_cards WHERE qso_id = ?", [id], |_| Ok(()))
                    .is_ok()
            {
                continue;
            }
            let cid = c.get("id").cloned().unwrap_or(Value::Null);
            // the card moved to another of its contacts when this one went: it comes home, not copied
            let moved: Option<i64> = if has_table(self.c, "qsl_card_qsos") {
                self.c
                    .query_row(
                        "SELECT qso_id FROM qsl_cards WHERE id = ?",
                        [sql_of(&cid)],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .filter(|now| {
                        Self::rows_of(l, "cardQsos").iter().any(|e| {
                            e.get("card_id") == Some(&cid)
                                && e.get("qso_id").and_then(Value::as_i64) == Some(*now)
                        })
                    })
            } else {
                None
            };
            if let Some(now) = moved {
                self.c.execute(
                    "UPDATE qsl_cards SET qso_id = ?1 WHERE id = ?2",
                    rusqlite::params![id, sql_of(&cid)],
                )?;
                self.c.execute(
                    "INSERT OR IGNORE INTO qsl_card_qsos (card_id, qso_id) VALUES (?, ?)",
                    rusqlite::params![sql_of(&cid), now],
                )?;
                continue;
            }
            // the same card is back already with another of its contacts, which was put back first: one card, not a copy
            if has_table(self.c, "qsl_card_qsos")
                && self
                    .c
                    .query_row(
                        "SELECT 1 FROM qsl_cards WHERE id = ? AND created_at IS ?",
                        [
                            sql_of(&cid),
                            sql_of(c.get("created_at").unwrap_or(&Value::Null)),
                        ],
                        |_| Ok(()),
                    )
                    .is_ok()
            {
                self.c.execute(
                    "INSERT OR IGNORE INTO qsl_card_qsos (card_id, qso_id) VALUES (?, ?)",
                    rusqlite::params![sql_of(&cid), id],
                )?;
                continue;
            }
            let taken = self
                .c
                .query_row(
                    "SELECT 1 FROM qsl_cards WHERE id = ?",
                    [sql_of(&cid)],
                    |_| Ok(()),
                )
                .is_ok();
            let mut row = c.clone();
            if taken {
                let n: i64 =
                    self.c
                        .query_row(&format!("SELECT {}", next_id_sql("qsl_cards")), [], |r| {
                            r.get(0)
                        })?;
                row.insert("id".into(), json!(n));
            }
            row.insert("qso_id".into(), json!(id));
            let card = self.insert("qsl_cards", &row, "")?;
            if has_table(self.c, "qsl_kept") {
                // the card is back: its kept record is the card again
                self.c
                    .execute("DELETE FROM qsl_kept WHERE card_id = ?", [sql_of(&cid)])?;
            }
            use_id(self.c, "qsl_cards", card)?;
            if has_table(self.c, "qsl_card_qsos") {
                for e in Self::rows_of(l, "cardQsos") {
                    if e.get("card_id") == Some(&cid) && e.get("qso_id") != l.get("mainQso") {
                        self.c.execute(
                            "INSERT OR IGNORE INTO qsl_card_qsos (card_id, qso_id) VALUES (?, ?)",
                            rusqlite::params![
                                card,
                                sql_of(e.get("qso_id").unwrap_or(&Value::Null))
                            ],
                        )?;
                    }
                }
            }
            for s in Self::rows_of(l, "scans") {
                if s.get("card_id") == Some(&cid) {
                    self.c.execute(
                        "UPDATE qsl_scans SET card_id = ? WHERE id = ? AND card_id IS NULL",
                        rusqlite::params![card, sql_of(s.get("id").unwrap_or(&Value::Null))],
                    )?;
                }
            }
        }
        // a contact that was one of a card's others goes back on that card
        // (also while the card itself is not back yet: it finds its contacts there; card numbers are never used again)
        if has_table(self.c, "qsl_card_qsos") {
            for e in Self::rows_of(l, "cardQsos") {
                if e.get("qso_id") == l.get("mainQso") {
                    self.c.execute(
                        "INSERT OR IGNORE INTO qsl_card_qsos (card_id, qso_id) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM qsl_cards WHERE id = ?1 AND qso_id = ?2)",
                        rusqlite::params![sql_of(e.get("card_id").unwrap_or(&Value::Null)), id],
                    )?;
                }
            }
            // the contact a card is on is not one of its others too
            if has_table(self.c, "qsl_cards") {
                self.c.execute(
                    "DELETE FROM qsl_card_qsos WHERE qso_id = ?1 AND card_id IN (SELECT id FROM qsl_cards WHERE qso_id = ?1)",
                    [id],
                )?;
            }
        }
        if has_table(self.c, "contest_qsos") {
            for q in Self::rows_of(l, "contest") {
                let g = |k: &str| sql_of(q.get(k).unwrap_or(&Value::Null));
                self.c.execute(
                    "UPDATE contest_qsos SET qso_id = ?, created_main = ? WHERE id = ? AND qso_id IS NULL AND call = ? AND ts = ?",
                    rusqlite::params![id, g("created_main"), g("id"), g("call"), g("ts")],
                )?;
            }
        }
        for x in Self::rows_of(l, "lotw") {
            let mut row = x.clone();
            row.insert("qso_id".into(), json!(id));
            self.insert("lotw_records", &row, "OR IGNORE")?;
        }
        for x in Self::rows_of(l, "imports") {
            let mut row = x.clone();
            row.insert("qso_id".into(), json!(id));
            self.insert("log_import_rows", &row, "OR IGNORE")?;
        }
        Ok(())
    }

    /// Put back a QSO deleted from the QSO page as it was, from what its delete event kept. Once only.
    pub fn restore_qso(&self, event_id: i64) -> R<i64> {
        let detail: Option<String> = self
            .c
            .query_row(
                "SELECT detail FROM events WHERE id = ? AND kind = 'delete'",
                [event_id],
                |r| r.get_ref(0).map(db::text),
            )
            .ok()
            .flatten();
        // `JSON.parse` reads what serde may not (half a cut emoji): the TypeScript server puts such a QSO back
        let kept = match detail.as_deref().filter(|t| !t.is_empty()) {
            Some(t) => Some(jsutil::from_js::<Value>(t).map_err(|_| LogError::Unsupported)?),
            None => None,
        };
        let d: Option<Map<String, Value>> = match kept {
            Some(Value::Object(m)) => Some(m),
            _ => None,
        };
        let row = d
            .as_ref()
            .and_then(|d| d.get("row"))
            .and_then(Value::as_object)
            .filter(|_| true);
        let fields: Option<AdifRecord> = match (&d, row) {
            (Some(_), Some(row)) => row
                .get("fields")
                .and_then(Value::as_str)
                .map(parse_record)
                .transpose()
                .map_err(|_| LogError::Unsupported)?,
            (Some(d), None) => d.get("fields").and_then(Value::as_object).map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), js_string(v)))
                    .collect::<AdifRecord>()
            }),
            _ => None,
        };
        let (Some(mut d), Some(fields)) = (d, fields) else {
            return other("that deleted QSO was not kept");
        };
        if d.get("restored").is_some_and(js_truthy) {
            return Err(LogError::Conflict("that QSO was already put back".into()));
        }
        let dup = match core(&fields) {
            Some(c) => self
                .probable_duplicates(&c)?
                .into_iter()
                .find(|r| !r.is_busted()),
            None => None,
        };
        if let Some(dup) = dup {
            return Err(LogError::Conflict(format!(
                "{} is in the log around that time again (QSO {}), so the deleted one was not put back.",
                dup.call, dup.id
            )));
        }
        let call = d
            .get("call")
            .map(js_string)
            .unwrap_or_else(|| "undefined".into());
        let row = d.get("row").and_then(Value::as_object).cloned();
        let tx = self.begin()?;
        let done = (|| -> R<i64> {
            let id;
            let row_id = row
                .as_ref()
                .and_then(|r| r.get("id"))
                .map(sql_of)
                .unwrap_or(Sql::Null);
            let present = row.is_some()
                && self
                    .c
                    .query_row("SELECT 1 FROM qsos WHERE id = ?", [row_id.clone()], |_| {
                        Ok(())
                    })
                    .is_ok();
            if let (Some(row), false) = (&row, present) {
                // QRZ still has its copy while the delete waits its turn; once that has gone out it is new to QRZ again
                let logid = row.get("qrz_logid").filter(|v| js_truthy(v)).cloned();
                let on_qrz = match &logid {
                    Some(l) => {
                        self.c.execute(
                            "DELETE FROM qrz_deletes WHERE station = ? AND logid = ?",
                            [
                                sql_of(row.get("station").unwrap_or(&Value::Null)),
                                sql_of(l),
                            ],
                        )? > 0
                    }
                    None => false,
                };
                let mut merged = row.clone();
                if !(on_qrz || logid.is_none()) {
                    for k in [
                        "qrz_logid",
                        "qrz_uploaded_at",
                        "qrz_confirmed_at",
                        "qrz_error",
                        "qrz_hash",
                    ] {
                        merged.insert(k.into(), Value::Null);
                    }
                    merged.insert("qrz_status".into(), json!("new"));
                }
                merged.insert("updated_at".into(), json!(self.now_iso()));
                id = self.insert("qsos", &merged, "")?;
                if let Some(l) = d.get("links") {
                    self.relink(id, l)?;
                }
            } else {
                let Some(a) = self.add_qso(
                    &fields,
                    "restore",
                    AddOpts {
                        lotw_status: None,
                        no_merge: true,
                    },
                )?
                else {
                    return other("the deleted record is not usable");
                };
                id = a.id;
            }
            d.insert("restored".into(), json!(id));
            self.c.execute(
                "UPDATE events SET detail = ? WHERE id = ?",
                rusqlite::params![
                    w1giv_core::jsutil::to_json(&Value::Object(d.clone())).unwrap_or_default(),
                    event_id
                ],
            )?;
            self.event(
                "restore",
                true,
                &format!("QSO {id} ({call}) put back after a delete"),
                Some(&json!({ "id": id })),
            )?;
            // one put back as damaged as it was deleted is named at once
            self.note_damaged()?;
            Ok(id)
        })();
        match done {
            Ok(id) => {
                if let Err(e) = self.commit(tx) {
                    self.abort(tx);
                    return Err(e);
                }
                self.qrz_refresh(Some(&[id]))?;
                Ok(id)
            }
            Err(e) => {
                self.abort(tx);
                Err(e)
            }
        }
    }

    // ── locks ─────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Cross-process lock (`locks.rs`). False if someone else holds it, or this server is stopping.
    pub fn try_lock(&self, name: &str, stale_minutes: i64) -> R<bool> {
        if crate::locks::stopping() {
            return Ok(false);
        }
        let tx = self.begin()?;
        let r = (|| -> R<Option<String>> {
            if let Some(cur) = self
                .get_state(&format!("lock.{name}"))
                .filter(|c| !c.is_empty())
            {
                // `JSON.parse` then `{ at }`: text it cannot read, or `null`, throws and nothing is locked
                let Some(held) = db::js_value(&cur).filter(|v| !v.is_null()) else {
                    return other(format!("the {name} lock is not valid JSON"));
                };
                if crate::locks::live(&held, stale_minutes, self.now_ms) {
                    return Ok(None);
                }
            }
            let host = {
                let mut b = [0u8; 256];
                // SAFETY: gethostname writes at most len bytes into the buffer
                let n = unsafe { libc::gethostname(b.as_mut_ptr().cast(), b.len() - 1) };
                if n == 0 {
                    String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)])
                        .to_string()
                } else {
                    String::new()
                }
            };
            let id = crate::locks::new_id();
            let beat = w1giv_core::log::iso_from_ms(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64),
            );
            self.set_state(
                &format!("lock.{name}"),
                &w1giv_core::jsutil::to_json(
                    &json!({ "at": self.now_iso(), "pid": std::process::id(), "host": host, "id": id, "beat": beat }),
                )
                .unwrap_or_default(),
            )?;
            Ok(Some(id))
        })();
        match r {
            Ok(id) => {
                if let Err(e) = self.commit(tx) {
                    self.abort(tx);
                    return Err(e);
                }
                let Some(id) = id else { return Ok(false) };
                crate::locks::start(self.c.path().unwrap_or(""), name, id);
                Ok(true)
            }
            Err(e) => {
                self.abort(tx);
                Err(e)
            }
        }
    }

    /// Give up a lock `try_lock` took.
    pub fn unlock(&self, name: &str) {
        crate::locks::give_up(self.c, name);
    }
}

/// The start LoTW has, give or take the seconds it may round away.
fn sent_as(c: &QsoCore, r: &QsoRow) -> bool {
    match (timestamp_ms(&r.ts), timestamp_ms(&c.ts)) {
        (Some(a), Some(b)) => (a - b).abs() <= 60_000 && r.mode_group == c.mode_group,
        _ => false,
    }
}

/// The rows that are the same contact as c, nearest in time first.
fn alike(c: &QsoCore, rows: Vec<QsoRow>, from_lotw: bool) -> Vec<QsoRow> {
    let Some(cts) = timestamp_ms(&c.ts) else {
        return vec![];
    };
    let off = |r: &QsoRow| timestamp_ms(&r.ts).map(|t| (t - cts).abs());
    let mut v: Vec<(i64, QsoRow)> = rows
        .into_iter()
        .filter_map(|r| {
            let o = off(&r)?;
            if !(r.call == c.call
                && r.band == c.band
                && r.mode_group == c.mode_group
                && o <= MATCH_WINDOW_MS)
            {
                return None;
            }
            if from_lotw || r.source == "lotw" {
                return Some((o, r));
            }
            (mode_key(&r.mode, &r.submode) == mode_key(&c.mode, &c.submode) || o <= 2 * 60 * 1000)
                .then_some((o, r))
        })
        .collect();
    v.sort_by_key(|(o, _)| *o);
    v.into_iter().map(|(_, r)| r).collect()
}

/// `nextIdSql`: the number for a new row of a table that never hands one out twice (see `idHighSchema` in db.ts).
/// Call [`use_id`] with it once the row is in.
pub fn next_id_sql(t: &str) -> String {
    format!(
        "(SELECT MAX(COALESCE((SELECT MAX(id) FROM {t}), 0), COALESCE((SELECT CAST(v AS INTEGER) FROM state WHERE k = '{t}.id_high'), 0)) + 1)"
    )
}

/// `useId`: remember that this number is taken for good.
pub fn use_id(c: &Connection, t: &str, id: i64) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = CAST(MAX(CAST(v AS INTEGER), CAST(excluded.v AS INTEGER)) AS TEXT)",
        [format!("{t}.id_high"), id.to_string()],
    )?;
    Ok(id)
}

/// Every source that reported a row.
pub fn sources_of(r: &QsoRow) -> Vec<String> {
    let list: Vec<String> = r
        .sources
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if list.is_empty() {
        vec![r.source.clone()]
    } else {
        list
    }
}

/// The antenna a QSO on `band` was made on (see `antennaForBand` in `src/db.ts`).
pub fn antenna_for_band(c: &Connection, station: &str, band: &str) -> Option<String> {
    if band.is_empty() {
        return Some(station.to_string());
    }
    let Ok(mut st) = c.prepare("SELECT name, bands, status FROM rigs_antennas ORDER BY sort, id")
    else {
        return Some(station.to_string());
    };
    let rows: Vec<(String, String, String)> = match st.query_map([], |r| {
        Ok((
            r.get_ref(0).map(db::text)?.unwrap_or_default(),
            r.get_ref(1).map(db::text)?.unwrap_or_default(),
            r.get_ref(2).map(db::text)?.unwrap_or_default(),
        ))
    }) {
        Ok(it) => it.filter_map(Result::ok).collect(),
        Err(_) => return Some(station.to_string()),
    };
    let bands = |text: &str| -> Vec<String> {
        match db::js_value(text) {
            Some(Value::Array(a)) if a.iter().all(Value::is_string) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_uppercase)
                .collect(),
            _ => vec![],
        }
    };
    let b = band.to_uppercase();
    let own = rows.iter().find(|r| r.0 == station);
    match own {
        None => return Some(station.to_string()),
        Some(o) => {
            let ob = bands(&o.1);
            if ob.is_empty() || ob.contains(&b) {
                return Some(station.to_string());
            }
        }
    }
    let other: Vec<&(String, String, String)> = rows
        .iter()
        .filter(|r| r.2 == "up" && bands(&r.1).contains(&b))
        .collect();
    (other.len() == 1).then(|| other[0].0.clone())
}
