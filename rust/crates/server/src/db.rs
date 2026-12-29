//! Reading the log: the same SQL as `src/db.ts` for the read paths, on one connection per request (WAL lets any number
//! read while the TypeScript server writes). Nothing here changes the schema.

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row, params_from_iter, types::Value as Sql};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use w1giv_core::adif::AdifRecord;
use w1giv_core::config::Station;
use w1giv_core::jsutil;

/// The log's file.
#[derive(Debug, Clone)]
pub struct Db {
    pub path: PathBuf,
}

/// How long this server waits for another program holding the log (the TypeScript server's own is 40 ms; this one
/// waits on a worker thread that nothing else depends on).
const BUSY: Duration = Duration::from_millis(2000);

impl Db {
    pub fn new(path: PathBuf) -> Self {
        Db { path }
    }

    /// An existing log, never a new file.
    pub fn open(&self) -> rusqlite::Result<Connection> {
        let c = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        c.busy_timeout(BUSY)?;
        Ok(c)
    }

    /// A connection for writing: waits for another program holding the log as the TypeScript server's own does for
    /// a change (30 s), and keeps foreign keys on, as `src/db.ts` does.
    pub fn open_write(&self) -> Option<Connection> {
        let c = self.open().ok()?;
        c.busy_timeout(Duration::from_secs(30)).ok()?;
        c.execute_batch("PRAGMA foreign_keys = ON;").ok()?;
        (crate::schema::user_version(&c).ok()? == crate::schema::SCHEMA_VERSION).then_some(c)
    }

    /// Whether this log is at the schema version this server reads (7), so a native route may use it.
    pub fn ready(&self) -> Option<Connection> {
        let c = self.open().ok()?;
        (crate::schema::user_version(&c).ok()? == crate::schema::SCHEMA_VERSION).then_some(c)
    }
}

/// A column as text the way JavaScript would show it (a number read from a TEXT column cannot happen, but a log made by
/// hand may hold one).
pub fn text(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(jsutil::number_to_string(f)),
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).to_string()),
        ValueRef::Blob(_) => None,
    }
}

fn col(r: &Row<'_>, name: &str) -> Option<String> {
    r.get_ref(name).ok().and_then(text)
}

pub use w1giv_core::jsutil::{js_text, js_value};

/// A row of `qsos`.
#[derive(Debug, Clone, Default)]
pub struct QsoRow {
    pub id: i64,
    pub station: String,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub submode: String,
    pub mode_group: String,
    pub ts: String,
    pub freq: Option<String>,
    pub source: String,
    pub sources: String,
    pub lotw_status: String,
    pub lotw_uploaded_at: Option<String>,
    pub lotw_attempted_at: Option<String>,
    pub lotw_qsl: i64,
    pub lotw_qsl_date: Option<String>,
    pub qrz_status: Option<String>,
    pub qrz_logid: Option<String>,
    pub qrz_uploaded_at: Option<String>,
    pub qrz_confirmed_at: Option<String>,
    pub qrz_error: Option<String>,
    pub qrz_hash: Option<String>,
    pub fields: String,
    pub defaults: String,
    pub created_at: String,
    pub updated_at: String,
}

impl QsoRow {
    pub fn from_row(r: &Row<'_>) -> rusqlite::Result<QsoRow> {
        let s = |n: &str| col(r, n).unwrap_or_default();
        Ok(QsoRow {
            id: r.get("id")?,
            station: s("station"),
            call: s("call"),
            band: s("band"),
            mode: s("mode"),
            submode: s("submode"),
            mode_group: s("mode_group"),
            ts: s("ts"),
            freq: col(r, "freq"),
            source: s("source"),
            sources: s("sources"),
            lotw_status: s("lotw_status"),
            lotw_uploaded_at: col(r, "lotw_uploaded_at"),
            lotw_attempted_at: col(r, "lotw_attempted_at"),
            lotw_qsl: r
                .get::<_, Option<i64>>("lotw_qsl")
                .ok()
                .flatten()
                .unwrap_or(0),
            lotw_qsl_date: col(r, "lotw_qsl_date"),
            qrz_status: col(r, "qrz_status"),
            qrz_logid: col(r, "qrz_logid"),
            qrz_uploaded_at: col(r, "qrz_uploaded_at"),
            qrz_confirmed_at: col(r, "qrz_confirmed_at"),
            qrz_error: col(r, "qrz_error"),
            qrz_hash: col(r, "qrz_hash"),
            fields: s("fields"),
            defaults: s("defaults"),
            created_at: s("created_at"),
            updated_at: s("updated_at"),
        })
    }

    /// Whether what is stored for the contact can be read: JSON objects holding texts (a null is as good as absent).
    /// One that cannot is never shown, exported or sent anywhere as if it held less than it does.
    pub fn readable(&self) -> bool {
        let defaults = Some(self.defaults.as_str()).filter(|d| !d.is_empty());
        parse_record(&self.fields).is_ok() && defaults.is_none_or(|d| parse_record(d).is_ok())
    }

    /// Every field of a QSO as served and exported: the station's defaults under what the sources said.
    pub fn full_fields(&self) -> AdifRecord {
        let mut out = AdifRecord::new();
        for text in [
            if self.defaults.is_empty() {
                "{}"
            } else {
                &self.defaults
            },
            &self.fields,
        ] {
            if let Ok(Value::Object(m)) = jsutil::from_js(text) {
                for (k, v) in m {
                    if !v.is_null() {
                        out.insert(k, json_text(&v));
                    }
                }
            }
        }
        out
    }

    /// LoTW has it, or was (or may have been) sent it: what LoTW holds can never be taken back.
    pub fn is_sent(&self) -> bool {
        self.lotw_attempted_at
            .as_deref()
            .is_some_and(|s| !s.is_empty())
            || self
                .lotw_uploaded_at
                .as_deref()
                .is_some_and(|s| !s.is_empty())
            || self.lotw_status == "uploaded"
            || self.lotw_status == "in_lotw"
    }

    /// Marked busted (APP_W1GIV_BUSTED = Y).
    pub fn is_busted(&self) -> bool {
        self.fields.contains("APP_W1GIV_BUSTED")
            && js_value(&self.fields)
                .and_then(|v| {
                    v.get("APP_W1GIV_BUSTED")
                        .and_then(|x| x.as_str().map(|s| s == "Y"))
                })
                .unwrap_or(false)
    }
}

/// A JSON value as `String(v)` would show it (the log keeps strings; anything else is a hand edit).
pub fn json_text(v: &Value) -> String {
    w1giv_core::log::js_string(v)
}

/// The Logbook's filters (`QsoFilter` in `src/db.ts`).
#[derive(Debug, Clone, Default)]
pub struct QsoFilter {
    pub station: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub lotw_status: Option<String>,
    pub call: Option<String>,
    pub not_stations: Vec<String>,
    pub qrz_status: Option<String>,
    pub clublog: Option<String>,
    pub hamqth: Option<String>,
    pub wrl: Option<String>,
    pub q: Option<String>,
    pub band: Option<String>,
    pub mode: Option<String>,
    pub confirmed: Option<bool>,
    pub sort_qsl: bool,
    pub ids: Option<Vec<i64>>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// URLSearchParams.get: the first value of a name.
pub fn query_get(q: &[(String, String)], k: &str) -> Option<String> {
    q.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

impl QsoFilter {
    /// `qsoFilter` of `src/db.ts` (what GET /api/qsos reads from the query), with the station list and QRZ links.
    pub fn from_query(
        q: &[(String, String)],
        stations: &[Station],
        qrz_linked: &dyn Fn(&str) -> bool,
    ) -> QsoFilter {
        let get = |k: &str| query_get(q, k).filter(|v| !v.is_empty());
        let confirmed = query_get(q, "confirmed").map(|v| v == "true" || v == "1");
        let ids = get("ids").map(|s| {
            s.split(',')
                .map(jsutil::number)
                .filter(|n| n.is_finite() && *n == n.trunc() && *n > 0.0)
                .map(|n| n as i64)
                .collect::<Vec<_>>()
        });
        let mut f = QsoFilter {
            station: get("station"),
            since: get("since"),
            until: get("until"),
            call: get("call"),
            lotw_status: get("lotw"),
            qrz_status: get("qrz"),
            clublog: get("clublog"),
            hamqth: get("hamqth"),
            wrl: get("wrl"),
            q: get("q"),
            band: get("band"),
            mode: get("mode"),
            confirmed,
            sort_qsl: query_get(q, "sort").as_deref() == Some("qsl"),
            not_stations: if query_get(q, "archive").as_deref() == Some("false") {
                stations
                    .iter()
                    .filter(|s| s.archive)
                    .map(|s| s.id.clone())
                    .collect()
            } else {
                vec![]
            },
            ids,
            limit: None,
            offset: None,
        };
        // a QRZ state means a QRZ logbook: rows of stations without one (and unassigned rows) are not "to upload"
        if f.qrz_status.is_some() {
            f.not_stations.extend(
                stations
                    .iter()
                    .filter(|s| !qrz_linked(&s.id))
                    .map(|s| s.id.clone()),
            );
            f.not_stations.push("unassigned".into());
        }
        f
    }

    fn order(&self) -> &'static str {
        if self.sort_qsl {
            "lotw_qsl_date DESC, ts DESC, id DESC"
        } else {
            "ts DESC, id DESC"
        }
    }

    fn where_clause(&self) -> (String, Vec<Sql>) {
        let mut w: Vec<String> = vec![];
        let mut a: Vec<Sql> = vec![];
        let s = |x: &str| Sql::Text(x.to_string());
        if let Some(v) = &self.station {
            w.push("station = ?".into());
            a.push(s(v));
        }
        if let Some(ids) = &self.ids {
            w.push(format!(
                "id IN ({})",
                if ids.is_empty() {
                    "NULL".to_string()
                } else {
                    ids.iter().map(|_| "?").collect::<Vec<_>>().join(",")
                }
            ));
            a.extend(ids.iter().map(|i| Sql::Integer(*i)));
        }
        if !self.not_stations.is_empty() {
            w.push(format!(
                "station NOT IN ({})",
                self.not_stations
                    .iter()
                    .map(|_| "?")
                    .collect::<Vec<_>>()
                    .join(",")
            ));
            a.extend(self.not_stations.iter().map(|x| s(x)));
        }
        if let Some(v) = &self.since {
            w.push("ts >= ?".into());
            a.push(s(v));
        }
        if let Some(v) = &self.until {
            w.push("ts <= ?".into());
            a.push(s(v));
        }
        if let Some(v) = &self.lotw_status {
            w.push("lotw_status = ?".into());
            a.push(s(v));
        }
        if let Some(v) = &self.qrz_status {
            w.push("qrz_status = ?".into());
            a.push(s(v));
        }
        let copy = |v: &Option<String>| match v.as_deref() {
            Some("matched") => Some("status = 'uploaded' AND matched_at IS NOT NULL"),
            Some("unmatched") => Some("status = 'uploaded' AND matched_at IS NULL"),
            Some("error") => Some("status = 'error'"),
            _ => None,
        };
        if let Some(c) = copy(&self.clublog) {
            w.push(format!("id IN (SELECT qso_id FROM clublog_qsos WHERE {c})"));
        }
        if let Some(c) = copy(&self.hamqth) {
            w.push(format!("id IN (SELECT qso_id FROM hamqth_qsos WHERE {c})"));
        }
        if matches!(self.wrl.as_deref(), Some("uploaded" | "error")) {
            w.push("id IN (SELECT qso_id FROM wrl_qsos WHERE status = ?)".into());
            a.push(s(self.wrl.as_deref().unwrap()));
        }
        if let Some(v) = &self.call {
            w.push("call = ?".into());
            a.push(s(&v.to_uppercase()));
        }
        if let Some(v) = &self.band {
            w.push("band = ?".into());
            a.push(s(&v.to_uppercase()));
        }
        if let Some(v) = &self.mode {
            w.push("(mode = ? OR submode = ?)".into());
            a.push(s(&v.to_uppercase()));
            a.push(s(&v.to_uppercase()));
        }
        if let Some(c) = self.confirmed {
            w.push("lotw_qsl = ?".into());
            a.push(Sql::Integer(i64::from(c)));
        }
        if let Some(q) = self
            .q
            .as_deref()
            .map(jsutil::trim)
            .filter(|q| !q.is_empty())
        {
            let esc: String = q
                .chars()
                .flat_map(|c| {
                    if matches!(c, '%' | '_' | '\\') {
                        vec!['\\', c]
                    } else {
                        vec![c]
                    }
                })
                .collect();
            let like = format!("%{esc}%");
            let fields: Vec<String> = [
                "GRIDSQUARE",
                "NAME",
                "QTH",
                "COMMENT",
                "NOTES",
                "COUNTRY",
                "STATE",
            ]
            .iter()
            .map(|k| format!("json_extract(iif(json_valid(fields), fields, NULL), '$.{k}') LIKE ? ESCAPE '\\'"))
            .collect();
            w.push(format!(
                "(call LIKE ? ESCAPE '\\' OR {})",
                fields.join(" OR ")
            ));
            for _ in 0..=fields.len() {
                a.push(s(&like));
            }
        }
        (
            if w.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", w.join(" AND "))
            },
            a,
        )
    }
}

/// `Log.qsos`.
pub fn qsos(c: &Connection, f: &QsoFilter) -> rusqlite::Result<Vec<QsoRow>> {
    let (w, mut a) = f.where_clause();
    let sql = format!(
        "SELECT * FROM qsos {w} ORDER BY {} LIMIT ? OFFSET ?",
        f.order()
    );
    a.push(Sql::Integer(f.limit.unwrap_or(-1)));
    a.push(Sql::Integer(f.offset.unwrap_or(0)));
    let mut st = c.prepare(&sql)?;
    st.query_map(params_from_iter(a), QsoRow::from_row)?
        .collect()
}

/// `Log.qsoIds`: every matching id, in list order (paging left out).
pub fn qso_ids(c: &Connection, f: &QsoFilter) -> rusqlite::Result<Vec<i64>> {
    let (w, a) = f.where_clause();
    let mut st = c.prepare(&format!("SELECT id FROM qsos {w} ORDER BY {}", f.order()))?;
    st.query_map(params_from_iter(a), |r| r.get(0))?.collect()
}

/// `Log.countQsos`.
pub fn count_qsos(c: &Connection, f: &QsoFilter) -> rusqlite::Result<i64> {
    let (w, a) = f.where_clause();
    c.query_row(
        &format!("SELECT COUNT(*) n FROM qsos {w}"),
        params_from_iter(a),
        |r| r.get(0),
    )
}

/// `Log.qso`.
pub fn qso(c: &Connection, id: i64) -> rusqlite::Result<Option<QsoRow>> {
    let mut st = c.prepare("SELECT * FROM qsos WHERE id = ?")?;
    let mut rows = st.query_map([id], QsoRow::from_row)?;
    rows.next().transpose()
}

/// The ids of the contacts `QsoRow::readable` refuses.
pub fn damaged_ids(c: &Connection) -> rusqlite::Result<Vec<i64>> {
    // the common row (an object of texts and nulls) is settled by SQLite; only the others are read here
    let sound = |col: &str| {
        format!(
            "CASE WHEN NOT json_valid({col}) THEN 0 WHEN json_type({col}) != 'object' THEN 0 \
             ELSE NOT EXISTS (SELECT 1 FROM json_each({col}) WHERE type NOT IN ('text', 'null')) END"
        )
    };
    let mut st = c.prepare(&format!(
        "SELECT * FROM qsos WHERE NOT ({}) OR (defaults != '' AND NOT ({})) ORDER BY id",
        sound("fields"),
        sound("defaults")
    ))?;
    let rows: Vec<QsoRow> = st
        .query_map([], QsoRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .iter()
        .filter(|r| !r.readable())
        .map(|r| r.id)
        .collect())
}

/// How damaged contacts are named, in health and in the events.
pub fn damaged_words(ids: &[i64]) -> String {
    let named: Vec<String> = ids.iter().take(50).map(i64::to_string).collect();
    let more = if ids.len() > 50 { " and more" } else { "" };
    format!(
        "{} QSOs cannot be read and are left out of every upload and export (id {}{more})",
        ids.len(),
        named.join(", ")
    )
}

/// `Log.facets`: bands and modes in the log.
pub fn facets(c: &Connection) -> rusqlite::Result<Value> {
    let one = |col: &str| -> rusqlite::Result<Vec<Value>> {
        let mut st = c.prepare(&format!(
            "SELECT DISTINCT {col} v FROM qsos WHERE {col} != '' ORDER BY {col}"
        ))?;
        st.query_map([], |r| {
            Ok(r.get_ref(0)
                .map(text)
                .ok()
                .flatten()
                .map(Value::String)
                .unwrap_or(Value::Null))
        })?
        .collect()
    };
    let mut m = Map::new();
    m.insert("bands".into(), Value::Array(one("band")?));
    m.insert("modes".into(), Value::Array(one("mode")?));
    Ok(Value::Object(m))
}

/// `Log.getState`.
pub fn get_state(c: &Connection, k: &str) -> Option<String> {
    c.query_row("SELECT v FROM state WHERE k = ?", [k], |r| {
        r.get_ref(0).map(text)
    })
    .ok()
    .flatten()
}

/// `Log.events(limit)`: the newest first.
pub fn events(c: &Connection, limit: i64) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT * FROM events ORDER BY id DESC LIMIT ?")?;
    let rows = st.query_map([limit], |r| {
        let mut m = Map::new();
        m.insert("id".into(), Value::from(r.get::<_, i64>("id")?));
        m.insert(
            "at".into(),
            col(r, "at").map(Value::String).unwrap_or(Value::Null),
        );
        m.insert(
            "kind".into(),
            col(r, "kind").map(Value::String).unwrap_or(Value::Null),
        );
        m.insert(
            "ok".into(),
            Value::from(r.get::<_, Option<i64>>("ok")?.unwrap_or(0)),
        );
        m.insert(
            "summary".into(),
            col(r, "summary").map(Value::String).unwrap_or(Value::Null),
        );
        m.insert(
            "detail".into(),
            col(r, "detail").map(Value::String).unwrap_or(Value::Null),
        );
        Ok(Value::Object(m))
    })?;
    rows.collect()
}

/// `Log.summary`: per-station counts for the status view.
pub fn summary(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(
        "SELECT station, COUNT(*) total, MIN(ts) first, MAX(ts) last,
           SUM(lotw_status = 'in_lotw') in_lotw, SUM(lotw_qsl) confirmed,
           SUM(lotw_status = 'new') to_upload, SUM(lotw_status = 'uploaded') uploaded,
           SUM(lotw_status = 'not_for_upload') not_for_upload
         FROM qsos GROUP BY station ORDER BY MAX(ts) DESC",
    )?;
    let rows = st.query_map([], |r| {
        let mut m = Map::new();
        m.insert(
            "station".into(),
            col(r, "station").map(Value::String).unwrap_or(Value::Null),
        );
        m.insert("total".into(), Value::from(r.get::<_, i64>("total")?));
        for k in ["first", "last"] {
            m.insert(
                k.into(),
                col(r, k).map(Value::String).unwrap_or(Value::Null),
            );
        }
        for k in [
            "in_lotw",
            "confirmed",
            "to_upload",
            "uploaded",
            "not_for_upload",
        ] {
            m.insert(
                k.into(),
                r.get::<_, Option<i64>>(k)?
                    .map(Value::from)
                    .unwrap_or(Value::Null),
            );
        }
        Ok(Value::Object(m))
    })?;
    rows.collect()
}

/// Whether a table exists.
pub fn has_table(c: &Connection, name: &str) -> bool {
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

/// The file of a log, for the disk check.
pub fn dir_of(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("."))
}

/// A `fields` or `defaults` column that is not JSON (or is `null`): `JSON.parse` or the line after it throws in
/// TypeScript, so the operation is refused here with the same effect (nothing is changed by it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorruptJson;

impl std::fmt::Display for CorruptJson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the log holds a QSO whose fields are not valid JSON")
    }
}

impl std::error::Error for CorruptJson {}

/// A JSON object of fields as an ADIF record (`JSON.parse` of a `fields` or `defaults` column). Any other JSON that is
/// no object (a number, text, a list) reads as no fields, as in TypeScript; an empty text is a `defaults` column left
/// empty (`JSON.parse(defaults || '{}')`).
pub fn parse_record(text: &str) -> Result<AdifRecord, CorruptJson> {
    let mut out = AdifRecord::new();
    if text.is_empty() {
        return Ok(out);
    }
    match jsutil::from_js::<Value>(text) {
        Ok(Value::Object(m)) => {
            for (k, v) in m {
                match v {
                    Value::String(v) => {
                        out.insert(k, v);
                    }
                    // as good as absent, never the text "null"
                    Value::Null => {}
                    _ => return Err(CorruptJson),
                }
            }
        }
        _ => return Err(CorruptJson),
    }
    Ok(out)
}

#[cfg(test)]
mod stored_json {
    use super::*;

    #[test]
    fn read_as_javascript_reads_it() {
        let v =
            js_value(r#"{"a":"x\ud83c","b":"\ud83c\udf89","c":"\\ud83c","d":"\udf89y"}"#).unwrap();
        assert_eq!(v["a"], "x\u{fffd}");
        assert_eq!(v["b"], "\u{1f389}");
        assert_eq!(v["c"], "\\ud83c");
        assert_eq!(v["d"], "\u{fffd}y");
        assert!(js_value("{no").is_none());
    }

    #[test]
    fn a_cut_emoji_does_not_hide_the_busted_mark() {
        let r = QsoRow {
            fields: r#"{"CALL":"K1ABC","APP_W1GIV_BUSTED":"Y","COMMENT":"x\ud83c"}"#.into(),
            ..Default::default()
        };
        assert!(r.is_busted());
        assert_eq!(
            r.full_fields().get("CALL").map(String::as_str),
            Some("K1ABC")
        );
    }
}
