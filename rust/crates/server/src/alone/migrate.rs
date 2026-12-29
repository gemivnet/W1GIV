//! The log made and brought up to date by this server, as the TypeScript server does at every start: `checkSchema`
//! (an older log is copied aside first, a newer one is refused), the `Log` constructor of `src/db.ts`, every feature's
//! tables, `markSchema`, and the columns the features add when they first need them. Only the server that runs alone
//! calls this; with the TypeScript server behind, it alone changes the schema.

use crate::log::{Log, qrz_from_of};
use crate::schema::{SCHEMA_VERSION, user_version};
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use w1giv_core::config::Station;
use w1giv_core::log::iso_from_ms;

/// `scripts/rust-schema.ts`: the SQL of `src/db.ts` and of each feature.
const SCHEMA_JSON: &str = include_str!("schema.json");

/// Columns added to the log after its first version (`src/db.ts`), then the tables beside it, in its order.
const BEFORE_QRZ_REFRESH: &str = include_str!("log_before.sql");
const AFTER_QRZ_REFRESH: &str = include_str!("log_after.sql");

/// What a caller needs to know about the log besides its path.
pub struct Ctx<'a> {
    pub stations: &'a [Station],
    pub tz: Option<&'a str>,
    pub now_ms: i64,
    pub qrz_from: Option<&'a str>,
    pub version: &'a str,
}

fn columns(c: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare(&format!("PRAGMA table_info({table})"))?;
    st.query_map([], |r| r.get::<_, String>(1))?.collect()
}

/// `ALTER TABLE ... ADD COLUMN` when the table is there and has no such column. Whether it was added.
fn add_column(c: &Connection, table: &str, column: &str, def: &str) -> rusqlite::Result<bool> {
    let cols = columns(c, table)?;
    if cols.is_empty() || cols.iter().any(|x| x == column) {
        return Ok(false);
    }
    c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {def}"))?;
    Ok(true)
}

/// The copy made before this version changes an older log (`checkSchema`). None: nothing to copy.
fn backup(c: &Connection, db: &Path, version: &str) -> anyhow::Result<Option<PathBuf>> {
    let found = user_version(c)?;
    if found >= SCHEMA_VERSION {
        return Ok(None);
    }
    let tables: i64 = c.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |r| r.get(0),
    )?;
    if tables == 0 {
        return Ok(None);
    }
    let dir = db.parent().unwrap_or(Path::new(".")).join("backups");
    std::fs::create_dir_all(&dir)?;
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^A-Za-z0-9_.-]").unwrap());
    let v = UNSAFE.replace_all(version, "_");
    let mut file = dir.join(format!("pre-v{v}-schema{found}.sqlite"));
    let mut i = 2;
    while file.exists() {
        file = dir.join(format!("pre-v{v}-schema{found}-{i}.sqlite"));
        i += 1;
    }
    copy_whole(&dir, &file, |target| {
        c.execute("VACUUM INTO ?", [target])?;
        Ok(())
    })?;
    Ok(Some(file))
}

/// A backup is written under another name, checked and synced before it gets its own: a copy cut off (a full disk, a
/// stop) never looks like one. What an earlier try left is removed.
fn copy_whole(
    dir: &Path,
    file: &Path,
    copy: impl FnOnce(&str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    for old in std::fs::read_dir(dir)?.flatten() {
        let name = old.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("pre-") && name.ends_with(".tmp") {
            std::fs::remove_file(old.path())?;
        }
    }
    let tmp = PathBuf::from(format!("{}.tmp", file.display()));
    let target = tmp
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("the backup's path is not text"))?;
    let done = copy(target).and_then(|()| {
        let copy = Connection::open_with_flags(&tmp, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let check: String = copy.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        drop(copy);
        anyhow::ensure!(check == "ok", "the backup does not pass its check: {check}");
        std::fs::File::open(&tmp)?.sync_all()?;
        std::fs::rename(&tmp, file)?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// The log opened for real use: what `open()` of `src/cli.ts` does. Returns the schema the log was at and the backup
/// made of it, if one was.
pub fn open_log(db: &Path, cx: &Ctx) -> anyhow::Result<(Connection, Option<(i64, PathBuf)>)> {
    crate::schema::check_schema(db, cx.version).map_err(|e| anyhow::anyhow!("{}", e.0))?;
    if let Some(dir) = db.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let c = Connection::open(db)?;
    c.busy_timeout(std::time::Duration::from_secs(30))?;
    let found = user_version(&c)?;
    let copied = backup(&c, db, cx.version)?.map(|b| (found, b));
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
    let schema: Value = serde_json::from_str(SCHEMA_JSON)?;
    let text = |v: &Value| {
        v.as_str().map(String::from).ok_or_else(|| {
            anyhow::anyhow!("schema.json is not as scripts/rust-schema.ts writes it")
        })
    };
    c.execute_batch(&text(&schema["core"])?)?;
    let log = Log::new(&c, cx.stations, cx.tz, cx.now_ms, qrz_from_of(cx.qrz_from));
    log_columns(&c)?;
    c.execute_batch(BEFORE_QRZ_REFRESH)?;
    log.qrz_refresh(None)
        .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    c.execute_batch(AFTER_QRZ_REFRESH)?;
    add_column(&c, "wrl_qsos", "book", "TEXT")?;
    if log
        .get_state("migrate.lotw_wins")
        .is_none_or(|v| v.is_empty())
    {
        log.lotw_wins()
            .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
        log.set_state("migrate.lotw_wins", &iso_from_ms(cx.now_ms))
            .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    }
    for f in schema["features"].as_array().into_iter().flatten() {
        c.execute_batch(&text(&f["sql"])?)?;
    }
    c.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    Ok((c, copied))
}

/// The later columns of `qsos`.
fn log_columns(c: &Connection) -> rusqlite::Result<()> {
    let cols = columns(c, "qsos")?;
    let has = |n: &str| cols.iter().any(|x| x == n);
    if !has("sources") {
        c.execute_batch("ALTER TABLE qsos ADD COLUMN sources TEXT NOT NULL DEFAULT ''")?;
    }
    if !has("qrz_status") {
        c.execute_batch(
            "ALTER TABLE qsos ADD COLUMN qrz_status TEXT NOT NULL DEFAULT 'new';
        ALTER TABLE qsos ADD COLUMN qrz_logid TEXT; ALTER TABLE qsos ADD COLUMN qrz_uploaded_at TEXT;
        ALTER TABLE qsos ADD COLUMN qrz_confirmed_at TEXT; ALTER TABLE qsos ADD COLUMN qrz_error TEXT;
        ALTER TABLE qsos ADD COLUMN qrz_hash TEXT;",
        )?;
        c.execute_batch(
            "UPDATE qsos SET qrz_status = 'skip' WHERE json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED') = 'Y'",
        )?;
    }
    if !has("lotw_attempted_at") {
        c.execute_batch("ALTER TABLE qsos ADD COLUMN lotw_attempted_at TEXT")?;
        c.execute_batch("UPDATE qsos SET lotw_attempted_at = lotw_uploaded_at")?;
    }
    Ok(())
}

/// What the features do to their tables when the server starts or first uses them.
pub fn feature_columns(c: &Connection) -> rusqlite::Result<()> {
    // the noise page (`src/features/noise.ts`)
    for (table, column, def) in [
        ("noise_log", "station", "TEXT NOT NULL DEFAULT ''"),
        ("noise_scans", "tuner_before", "TEXT"),
        ("noise_scans", "bypassed", "INTEGER"),
        ("noise_scans", "rf", "REAL"),
        ("noise_scans", "kind", "TEXT NOT NULL DEFAULT 'full'"),
        ("noise_scans", "label", "TEXT"),
        ("noise_points", "audio", "REAL"),
        ("noise_log", "audio", "REAL"),
    ] {
        add_column(c, table, column, def)?;
    }
    // PSK Reporter (`src/features/psk.ts`)
    for table in ["psk_reports", "psk_ref_tx", "psk_ref_rx"] {
        add_column(c, table, "mode", "TEXT")?;
        add_column(c, table, "freq", "INTEGER")?;
    }
    add_column(c, "contest_sessions", "from_at", "TEXT")?;
    add_column(c, "contest_sessions", "to_at", "TEXT")?;
    if add_column(
        c,
        "wsjtx_pending",
        "kind",
        "TEXT NOT NULL DEFAULT 'profile'",
    )? {
        c.execute_batch(
            "UPDATE wsjtx_pending SET kind = 'unheard' WHERE reason LIKE 'Never decoded%'",
        )?;
    }
    add_column(c, "digital_tries", "tail", "INTEGER NOT NULL DEFAULT 0")?;
    rig_columns(c)
}

/// `LATER_COLUMNS` and `ensureRigColumns` of `src/features/rigs/index.ts`.
const RIG_COLUMNS: &[(&str, &str, &str)] = &include!("rig_columns.rs.in");

fn rig_columns(c: &Connection) -> rusqlite::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
    let mut duplex = false;
    for (table, column, def) in RIG_COLUMNS {
        if add_column(&tx, table, column, def)? && *table == "rigs_memories" && *column == "duplex"
        {
            duplex = true;
        }
    }
    if duplex {
        notes_to_fields(&tx)?;
    }
    tx.commit()
}

/// What entries saved before the fields kept in their notes moves into them.
fn notes_to_fields(c: &Connection) -> rusqlite::Result<()> {
    use w1giv_core::rigs::chirp::{CROSS_MODES, DTCS_CODES, RX_ONLY_NOTE};
    static DTCS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"CHIRP tone mode DTCS ([0-9]{3})(?: ([NR]{2}))?(?:;\s*)?").unwrap()
    });
    static CROSS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"CHIRP tone mode Cross ([^;]+)(?:;\s*)?").unwrap());
    let rows: Vec<(i64, String, Option<f64>)> = c
        .prepare("SELECT id, notes, CAST(offset_hz AS REAL) AS offset_hz FROM rigs_memories WHERE notes LIKE '%CHIRP tone mode%' OR notes LIKE 'RX only (CHIRP Duplex off)%' OR offset_hz != 0")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut upd = c.prepare("UPDATE rigs_memories SET notes = ?1, duplex = ?2, tone_mode = CASE WHEN ?3 != '' THEN ?3 ELSE tone_mode END, dtcs = COALESCE(?4, dtcs), rx_dtcs = COALESCE(?4, rx_dtcs), dtcs_polarity = CASE WHEN ?5 != '' THEN ?5 ELSE dtcs_polarity END, cross_mode = CASE WHEN ?6 != '' THEN ?6 ELSE cross_mode END WHERE id = ?7")?;
    for (id, mut notes, offset) in rows {
        let offset = offset.unwrap_or(0.0);
        let mut duplex = if offset > 0.0 {
            "+"
        } else if offset < 0.0 {
            "-"
        } else {
            ""
        };
        if let Some(rest) = notes.strip_prefix(RX_ONLY_NOTE) {
            duplex = "off";
            let rest = rest.strip_prefix(';').map_or(rest, str::trim_start);
            notes = rest.to_string();
        }
        let (mut tm, mut code, mut pol, mut cross) =
            ("", None::<u32>, String::new(), String::new());
        let dtcs = DTCS.captures(&notes).and_then(|d| {
            let n: u32 = d[1].parse().ok()?;
            DTCS_CODES.contains(&n).then(|| {
                (
                    d[0].to_string(),
                    n,
                    d.get(2)
                        .map_or("NN".to_string(), |p| p.as_str().to_string()),
                )
            })
        });
        if let Some((whole, n, p)) = dtcs {
            (tm, code, pol) = ("DTCS", Some(n), p);
            notes = notes.replacen(&whole, "", 1);
        } else if let Some((whole, x)) = CROSS
            .captures(&notes)
            .map(|x| {
                (
                    x[0].to_string(),
                    w1giv_core::jsutil::trim(&x[1]).to_string(),
                )
            })
            .filter(|(_, x)| CROSS_MODES.contains(&x.as_str()))
        {
            (tm, cross) = ("Cross", x);
            notes = notes.replacen(&whole, "", 1);
        }
        static TRAILING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r";\s*$").unwrap());
        let cut = TRAILING.replace(&notes, "");
        let notes = w1giv_core::jsutil::trim(&cut);
        upd.execute(rusqlite::params![notes, duplex, tm, code, pol, cross, id])?;
    }
    Ok(())
}

#[cfg(test)]
mod cut_off {
    use super::*;

    #[test]
    fn a_copy_cut_off_or_damaged_is_never_left_as_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pre-v1-schema6.sqlite");
        let names = || -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        };
        // the disk fills part way through
        let cut = copy_whole(dir.path(), &file, |to| {
            std::fs::write(to, b"SQLite format 3")?;
            anyhow::bail!("database or disk is full")
        });
        assert!(cut.is_err());
        assert_eq!(names(), Vec::<String>::new());
        // a copy that ends but is not whole
        let damaged = copy_whole(dir.path(), &file, |to| {
            std::fs::write(to, vec![7u8; 4096])?;
            Ok(())
        });
        assert!(damaged.is_err());
        assert_eq!(names(), Vec::<String>::new());
        // what a stopped process left goes at the next try
        std::fs::write(dir.path().join("pre-v0-schema5.sqlite.tmp"), b"half").unwrap();
        copy_whole(dir.path(), &file, |to| {
            Connection::open(to)?.execute_batch("CREATE TABLE t (x)")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(names(), ["pre-v1-schema6.sqlite"]);
    }
}
