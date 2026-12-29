//! Importing ADIF logs into the log and undoing an import: `src/importer.ts`.

use crate::db::{QsoRow, has_table};
use crate::log::{AddOpts, Log, LogError, R, js_obj, query_maps, sources_of};
use indexmap::IndexMap;
use rusqlite::types::Value as Sql;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use w1giv_core::adif::{AdifRecord, parse_adif};
use w1giv_core::log::js_key_order;
use w1giv_core::qso::upload_problem;
use w1giv_core::records::sha1_hex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Added,
    Filled,
    Same,
}

impl Kind {
    fn text(self) -> &'static str {
        match self {
            Kind::Added => "added",
            Kind::Filled => "filled",
            Kind::Same => "same",
        }
    }
}

#[derive(Clone, Default)]
struct Sum {
    file: String,
    records: usize,
    added: i64,
    merged: i64,
    skipped: i64,
    by_station: Vec<(String, i64)>,
    import_id: Option<i64>,
    filled: Option<i64>,
}

impl Sum {
    fn json(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("file".into(), json!(self.file));
        m.insert("records".into(), json!(self.records));
        m.insert("added".into(), json!(self.added));
        m.insert("merged".into(), json!(self.merged));
        m.insert("skipped".into(), json!(self.skipped));
        m.insert(
            "byStation".into(),
            Value::Object(by_station_json(&self.by_station)),
        );
        if let Some(i) = self.import_id {
            m.insert("importId".into(), json!(i));
        }
        if let Some(i) = self.filled {
            m.insert("filled".into(), json!(i));
        }
        m
    }
}

fn by_station_json(v: &[(String, i64)]) -> Map<String, Value> {
    js_key_order(v.iter().map(|(k, n)| (k.clone(), json!(n))).collect())
        .into_iter()
        .collect()
}

struct Run {
    sum: Sum,
    held: Vec<(i64, String, String)>,
    rows: IndexMap<i64, Kind>,
}

fn state_of(created_at: &str, fields: &str) -> String {
    sha1_hex(&format!("{created_at}\n{fields}"))
}

fn start_run(source: &str, records: usize) -> Run {
    Run {
        sum: Sum {
            file: source.to_string(),
            records,
            ..Default::default()
        },
        held: vec![],
        rows: IndexMap::new(),
    }
}

/// Add records to the log (inside the caller's transaction), counting what became of them.
fn take(log: &Log, run: &mut Run, records: &[AdifRecord]) -> R<()> {
    for rec in records {
        let Some(r) = log.add_qso(rec, &run.sum.file.clone(), AddOpts::default())? else {
            run.sum.skipped += 1;
            continue;
        };
        if r.created {
            run.sum.added += 1;
        } else {
            run.sum.merged += 1;
        }
        match run.sum.by_station.iter_mut().find(|(k, _)| *k == r.station) {
            Some(e) => e.1 += 1,
            None => run.sum.by_station.push((r.station.clone(), 1)),
        }
        if r.created {
            run.rows.insert(r.id, Kind::Added);
        }
        let row = log.qso(r.id)?;
        let uploads = log.station(&r.station).is_some_and(|s| s.upload);
        if r.created
            && row
                .as_ref()
                .is_some_and(|x| x.lotw_status == "not_for_upload")
            && uploads
        {
            let row = row.unwrap();
            if let Some(why) = upload_problem(&row.full_fields(), log.now_ms) {
                run.held.push((r.id, row.call.clone(), why));
            }
        } else if run.rows.get(&r.id) != Some(&Kind::Added)
            && (r.filled == Some(true) || !run.rows.contains_key(&r.id))
        {
            run.rows.insert(
                r.id,
                if r.filled == Some(true) {
                    Kind::Filled
                } else {
                    Kind::Same
                },
            );
        }
    }
    Ok(())
}

/// Remember a file import, so that it can be undone.
fn remember(log: &Log, run: &mut Run) -> R<()> {
    log.c.execute(
        "INSERT INTO log_imports (at, source, records, added, merged, skipped, by_station) VALUES (?, ?, ?, ?, ?, ?, ?)",
        rusqlite::params![
            log.now_iso(),
            run.sum.file,
            run.sum.records as i64,
            run.sum.added,
            run.sum.merged,
            run.sum.skipped,
            w1giv_core::jsutil::to_json(&Value::Object(by_station_json(&run.sum.by_station))).unwrap_or_default()
        ],
    )?;
    run.sum.import_id = Some(log.c.last_insert_rowid());
    run.sum.filled = Some(run.rows.values().filter(|k| **k == Kind::Filled).count() as i64);
    Ok(())
}

fn save_row(log: &Log, import_id: i64, id: i64, kind: Kind) -> R<()> {
    let state = if kind == Kind::Added {
        let r = log
            .qso(id)?
            .ok_or_else(|| LogError::Other("no such QSO".into()))?;
        state_of(&r.created_at, &r.fields)
    } else {
        String::new()
    };
    log.c.execute(
        "INSERT INTO log_import_rows (import_id, qso_id, kind, state) VALUES (?, ?, ?, ?)",
        rusqlite::params![import_id, id, kind.text(), state],
    )?;
    Ok(())
}

fn finish(log: &Log, run: &Run) -> R<Value> {
    let s = &run.sum;
    log.event(
        "import",
        true,
        &format!(
            "{}: {} added, {} already in the log, {} unusable{}",
            s.file,
            s.added,
            s.merged,
            s.skipped,
            if run.held.is_empty() {
                String::new()
            } else {
                format!(", {} kept off LoTW", run.held.len())
            }
        ),
        Some(&Value::Object(s.json())),
    )?;
    let mut m = s.json();
    if !run.held.is_empty() {
        m.insert(
            "held".into(),
            Value::Array(
                run.held
                    .iter()
                    .take(20)
                    .map(|(id, call, why)| json!({ "id": id, "call": call, "why": why }))
                    .collect(),
            ),
        );
        m.insert("heldCount".into(), json!(run.held.len()));
    }
    Ok(Value::Object(m))
}

thread_local! {
    /// Set by the import routes: each chunk of the import then takes the server's write lock itself, so other writes
    /// run between chunks (as the TypeScript's import yields between chunks) instead of waiting for the whole file.
    static GATED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with the chunk gate on (see `GATED`).
pub fn gated<T>(f: impl FnOnce() -> T) -> T {
    GATED.with(|g| g.set(true));
    let r = f();
    GATED.with(|g| g.set(false));
    r
}

/// Turn the chunk gate off (after a panic unwound through `gated`).
pub fn ungate() {
    GATED.with(|g| g.set(false));
}

/// The server's write lock for one chunk, when the import is gated.
fn gate() -> Option<tokio::sync::MutexGuard<'static, ()>> {
    GATED
        .with(std::cell::Cell::get)
        .then(|| crate::routes::write::WRITE_LOCK.blocking_lock())
}

/// QSOs in one transaction of a long import.
const CHUNK: usize = 15;

fn import_now(log: &Log, records: &[AdifRecord], source: &str) -> R<Value> {
    let mut run = start_run(source, records.len());
    let _gate = gate();
    let tx = log.begin()?;
    let r = (|| -> R<()> {
        take(log, &mut run, records)?;
        if source.starts_with("import:") {
            remember(log, &mut run)?;
            let id = run.sum.import_id.unwrap();
            for (rid, kind) in run.rows.clone() {
                save_row(log, id, rid, kind)?;
            }
        }
        Ok(())
    })();
    match r {
        Ok(()) => {
            if let Err(e) = log.commit(tx) {
                log.abort(tx);
                return Err(e);
            }
        }
        Err(e) => {
            log.abort(tx);
            return Err(e);
        }
    }
    finish(log, &run)
}

/// Import an ADIF file: a little at a time when it is long (`importAdif`), so other programs can write between chunks.
pub fn import_adif(log: &Log, bytes: &[u8], source: &str) -> R<Value> {
    let records = parse_adif(bytes).records;
    if records.len() <= CHUNK {
        return import_now(log, &records, source);
    }
    let mut run = start_run(source, records.len());
    let save = |run: &mut Run| -> R<()> {
        if !source.starts_with("import:") {
            return Ok(());
        }
        remember(log, run)?;
        let id = run.sum.import_id.unwrap();
        let items: Vec<(i64, Kind)> = run.rows.iter().map(|(a, b)| (*a, *b)).collect();
        for chunk in items.chunks(50) {
            let _gate = gate();
            log.in_tx(|| {
                for (rid, kind) in chunk {
                    if log.qso(*rid)?.is_some() {
                        save_row(log, id, *rid, *kind)?;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    };
    let failed = (|| -> R<()> {
        for part in records.chunks(CHUNK) {
            let before = run.sum.clone();
            let _gate = gate();
            if let Err(e) = log.in_tx(|| take(log, &mut run, part)) {
                run.sum = before;
                return Err(e);
            }
        }
        Ok(())
    })();
    if let Err(e) = failed {
        if run.sum.added != 0 || !run.rows.is_empty() {
            save(&mut run)?;
            log.event(
                "import",
                false,
                &format!(
                    "{source}: stopped after {} added and {} already in the log: {}",
                    run.sum.added,
                    run.sum.merged,
                    e.message()
                ),
                Some(&Value::Object(run.sum.json())),
            )?;
        }
        return Err(e);
    }
    save(&mut run)?;
    finish(log, &run)
}

const COLS: &str = "id, at, source, records, added, merged, skipped, by_station, undone_at, result";

struct ImportRow {
    id: i64,
    at: String,
    source: String,
    records: i64,
    added: i64,
    merged: i64,
    skipped: i64,
    by_station: String,
    undone_at: Option<String>,
    result: Option<String>,
}

fn import_rows(log: &Log, sql: &str, args: &[Sql]) -> R<Vec<ImportRow>> {
    Ok(query_maps(log.c, sql, args)?
        .into_iter()
        .map(|m| {
            let s = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
            let n = |k: &str| m.get(k).and_then(Value::as_i64).unwrap_or(0);
            ImportRow {
                id: n("id"),
                at: s("at").unwrap_or_default(),
                source: s("source").unwrap_or_default(),
                records: n("records"),
                added: n("added"),
                merged: n("merged"),
                skipped: n("skipped"),
                by_station: s("by_station").unwrap_or_default(),
                undone_at: s("undone_at"),
                result: s("result"),
            }
        })
        .collect())
}

fn ids(log: &Log, sql: &str, args: &[Sql]) -> R<HashSet<i64>> {
    Ok(query_maps(log.c, sql, args)?
        .into_iter()
        .filter_map(|m| m.get("id").and_then(Value::as_i64))
        .collect())
}

struct Plan {
    remove: Vec<QsoRow>,
    undo: Value,
}

fn plan(log: &Log, imp: &ImportRow) -> R<Plan> {
    let in_lotw = ids(log, "SELECT DISTINCT qso_id id FROM lotw_records", &[])?;
    let mut cards = if has_table(log.c, "qsl_cards") {
        ids(log, "SELECT DISTINCT qso_id id FROM qsl_cards", &[])?
    } else {
        HashSet::new()
    };
    // the other contacts on a card
    if has_table(log.c, "qsl_card_qsos") {
        cards.extend(ids(
            log,
            "SELECT qso_id id FROM qsl_card_qsos WHERE card_id IN (SELECT id FROM qsl_cards)",
            &[],
        )?);
    }
    let contest = if has_table(log.c, "contest_qsos") {
        ids(
            log,
            "SELECT DISTINCT qso_id id FROM contest_qsos WHERE qso_id IS NOT NULL",
            &[],
        )?
    } else {
        HashSet::new()
    };
    let later = ids(
        log,
        "SELECT DISTINCT r.qso_id id FROM log_import_rows r JOIN log_imports i ON i.id = r.import_id
    WHERE r.import_id != ? AND r.kind != 'added' AND i.undone_at IS NULL",
        &[Sql::Integer(imp.id)],
    )?;
    let mut st = log.c.prepare(
        "SELECT q.*, r.state state FROM log_import_rows r JOIN qsos q ON q.id = r.qso_id
    WHERE r.import_id = ? AND r.kind = 'added' ORDER BY q.ts",
    )?;
    let list: Vec<(QsoRow, String)> = st
        .query_map([imp.id], |r| {
            Ok((
                QsoRow::from_row(r)?,
                r.get_ref("state").map(crate::db::text)?.unwrap_or_default(),
            ))
        })?
        .collect::<Result<_, _>>()?;
    let (mut remove, mut kept) = (vec![], vec![]);
    for (r, state) in &list {
        let reason = if r.is_sent() || in_lotw.contains(&r.id) {
            Some("lotw")
        } else if contest.contains(&r.id) {
            Some("contest")
        } else if cards.contains(&r.id) {
            Some("card")
        } else if sources_of(r).iter().any(|x| *x != imp.source) || later.contains(&r.id) {
            Some("source")
        } else if state_of(&r.created_at, &r.fields) != *state {
            Some("changed")
        } else {
            None
        };
        match reason {
            Some(why) => kept.push(json!({ "id": r.id, "call": r.call, "reason": why })),
            None => remove.push(r.clone()),
        }
    }
    let undo =
        json!({ "remove": remove.len(), "kept": kept, "gone": imp.added - list.len() as i64 });
    Ok(Plan { remove, undo })
}

fn to_record(log: &Log, imp: &ImportRow) -> R<Value> {
    let filled: i64 = log.c.query_row(
        "SELECT COUNT(*) n FROM log_import_rows WHERE import_id = ? AND kind = 'filled'",
        [imp.id],
        |r| r.get(0),
    )?;
    let by: Map<String, Value> = match crate::db::js_value(&imp.by_station) {
        Some(Value::Object(m)) => js_obj(m),
        _ => Map::new(),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(imp.id));
    m.insert("at".into(), json!(imp.at));
    m.insert(
        "file".into(),
        json!(imp.source.strip_prefix("import:").unwrap_or(&imp.source)),
    );
    m.insert("records".into(), json!(imp.records));
    m.insert("added".into(), json!(imp.added));
    m.insert("merged".into(), json!(imp.merged));
    m.insert("skipped".into(), json!(imp.skipped));
    m.insert("filled".into(), json!(filled));
    m.insert("byStation".into(), Value::Object(by));
    if let Some(u) = &imp.undone_at {
        m.insert("undoneAt".into(), json!(u));
    }
    let undo = match (&imp.undone_at, &imp.result) {
        (Some(u), Some(r)) if !u.is_empty() && !r.is_empty() => {
            crate::db::js_value(r).unwrap_or(Value::Null)
        }
        _ => plan(log, imp)?.undo,
    };
    m.insert("undo".into(), undo);
    Ok(Value::Object(m))
}

/// The latest file imports, newest first, each with what undoing it would do.
pub fn imports(log: &Log, limit: i64) -> R<Vec<Value>> {
    import_rows(
        log,
        &format!("SELECT {COLS} FROM log_imports ORDER BY id DESC LIMIT ?"),
        &[Sql::Integer(limit)],
    )?
    .iter()
    .map(|r| to_record(log, r))
    .collect()
}

/// A LoTW or QRZ run is reading the rows undo would take out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoError {
    Busy(String),
    Other(String),
}

impl From<LogError> for UndoError {
    fn from(e: LogError) -> Self {
        UndoError::Other(e.message())
    }
}
impl From<rusqlite::Error> for UndoError {
    fn from(e: rusqlite::Error) -> Self {
        UndoError::Other(e.to_string())
    }
}

/// What `log_imports.removed` keeps of the contacts an undo took out: the only copy left, so each record's stored
/// text goes in as it is, not through a parser that may not read it.
fn removed_json<'a>(rows: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let each: Vec<String> = rows
        .map(|(station, fields)| {
            let station = w1giv_core::jsutil::to_json(&json!(station)).unwrap_or_default();
            let fields = if serde_json::from_str::<serde::de::IgnoredAny>(fields).is_ok() {
                fields
            } else {
                "null"
            };
            format!("{{\"station\":{station},\"fields\":{fields}}}")
        })
        .collect();
    format!("[{}]", each.join(","))
}

/// Take out what an import added and still owns alone. Once per import.
pub fn undo_import(log: &Log, id: i64) -> Result<Value, UndoError> {
    let get = || -> R<Option<ImportRow>> {
        Ok(import_rows(
            log,
            &format!("SELECT {COLS} FROM log_imports WHERE id = ?"),
            &[Sql::Integer(id)],
        )?
        .into_iter()
        .next())
    };
    if get()?.is_none() {
        return Err(UndoError::Other("no such import".into()));
    }
    // given up however this ends, by a panic too
    let mut held: Vec<crate::locks::Guard> = vec![];
    let r = (|| -> Result<(), UndoError> {
        for lock in ["sync", "qrz"] {
            if !log.try_lock(lock, 120)? {
                return Err(UndoError::Busy(format!(
                    "A {} sync is running. Try again when it has finished.",
                    if lock == "sync" { "LoTW" } else { "QRZ" }
                )));
            }
            held.push(crate::locks::Guard::new(log.c, lock));
        }
        let tx = log.begin()?;
        let done = (|| -> Result<(ImportRow, Value), UndoError> {
            let imp = get()?.ok_or_else(|| UndoError::Other("no such import".into()))?;
            if imp.undone_at.as_deref().is_some_and(|u| !u.is_empty()) {
                return Err(UndoError::Other("that import was already undone".into()));
            }
            let p = plan(log, &imp)?;
            for r in &p.remove {
                log.drop_qso(r.id)?;
            }
            let removed = removed_json(
                p.remove
                    .iter()
                    .map(|r| (r.station.as_str(), r.fields.as_str())),
            );
            log.c.execute(
                "UPDATE log_imports SET undone_at = ?, result = ?, removed = ? WHERE id = ?",
                rusqlite::params![
                    log.now_iso(),
                    w1giv_core::jsutil::to_json(&p.undo).unwrap_or_default(),
                    removed,
                    id
                ],
            )?;
            log.commit(tx)?;
            Ok((imp, p.undo))
        })();
        match done {
            Ok((imp, undo)) => {
                let n = undo["remove"].as_i64().unwrap_or(0);
                let kept = undo["kept"].as_array().map(Vec::len).unwrap_or(0);
                log.event(
                    "import",
                    true,
                    &format!(
                        "{}: import undone, {n} QSOs removed, {kept} kept",
                        imp.source
                    ),
                    Some(&json!({ "import": id, "removed": n, "kept": kept })),
                )?;
                Ok(())
            }
            Err(e) => {
                log.abort(tx);
                Err(e)
            }
        }
    })();
    drop(held);
    r?;
    let imp = get()?.ok_or_else(|| UndoError::Other("no such import".into()))?;
    Ok(to_record(log, &imp)?)
}

#[cfg(test)]
mod removed {
    #[test]
    fn keeps_a_record_with_a_cut_emoji() {
        let fields = r#"{"CALL":"K1ABC","COMMENT":"x\ud83c"}"#;
        assert_eq!(
            super::removed_json([("home", fields)].into_iter()),
            format!(r#"[{{"station":"home","fields":{fields}}}]"#)
        );
    }
}
