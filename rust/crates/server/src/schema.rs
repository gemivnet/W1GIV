//! The database's schema version, as `src/schema.ts` keeps it. This server never changes the schema in this phase: the
//! TypeScript server (behind it) creates and upgrades every table, and this one only checks what it finds.

use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::path::Path;

/// `SCHEMA_VERSION` of `src/schema.ts`.
pub const SCHEMA_VERSION: i64 = 7;

/// The fingerprint of a fresh log at each schema version (`SCHEMA_FINGERPRINTS` in `src/schema.ts`).
pub const SCHEMA_FINGERPRINTS: [(i64, &str); 7] = [
    (1, "c51ac27e555332db"),
    (2, "930e9f2e6e957901"),
    (3, "2ee4ab1a4e3bdb21"),
    (4, "91c5abe1b461c345"),
    (5, "26f92869fc3936f6"),
    (6, "712c9c9be92f96b2"),
    (7, "972c5b97a631702e"),
];

/// A hash of every table, index and trigger definition, in a stable order.
pub fn schema_fingerprint(db: &Connection) -> rusqlite::Result<String> {
    let mut st = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name")?;
    let mut h = Sha256::new();
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (t, n, sql) = row?;
        // JavaScript's \s+ -> ' ' then trim
        let collapsed = sql
            .split(|c: char| c.is_whitespace() || c == '\u{feff}')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        h.update(format!("{t}\0{n}\0{collapsed}\n").as_bytes());
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(hex[..16].to_string())
}

/// What opening the log found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaState {
    /// No file yet, or no tables: the TypeScript server will make them.
    Empty,
    /// The schema this server speaks.
    Current,
    /// An older log: the TypeScript server copies it aside and upgrades it. Native routes stay off until it has.
    Older(i64),
}

/// A log last opened by a newer W1GIV: refused, with the words `src/schema.ts` uses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct NewerSchema(pub String);

/// `user_version` of the log at `db_path`.
pub fn user_version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// Call before serving. Refuses a log from a newer W1GIV; says whether an older one still needs the upgrade.
pub fn check_schema(db_path: &Path, app_version: &str) -> Result<SchemaState, NewerSchema> {
    if !db_path.exists() {
        return Ok(SchemaState::Empty);
    }
    let Ok(db) = Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return Ok(SchemaState::Empty);
    };
    let _ = db.busy_timeout(std::time::Duration::from_secs(30));
    let found = user_version(&db).unwrap_or(0);
    if found > SCHEMA_VERSION {
        let dir = db_path.parent().unwrap_or(Path::new(".")).join("backups");
        let mut copies: Vec<String> = std::fs::read_dir(&dir)
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|f| f.starts_with("pre-v") && f.ends_with(".sqlite"))
                    .collect()
            })
            .unwrap_or_default();
        copies.sort();
        let tail = match copies.last() {
            Some(c) => format!(
                ", or stop W1GIV and put a backup from {} in place of {} (newest: {c}).",
                dir.display(),
                db_path.display()
            ),
            None => ".".to_string(),
        };
        return Err(NewerSchema(format!(
            "this log was last opened by a newer W1GIV (schema {found}; this is {app_version}, schema {SCHEMA_VERSION}). Run that newer version again{tail}"
        )));
    }
    if found == SCHEMA_VERSION {
        return Ok(SchemaState::Current);
    }
    let tables: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(if tables == 0 {
        SchemaState::Empty
    } else {
        SchemaState::Older(found)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_log_is_refused_an_older_one_is_left_to_the_typescript_server() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("w1giv.sqlite");
        assert_eq!(check_schema(&p, "1.0.0"), Ok(SchemaState::Empty));
        let db = Connection::open(&p).unwrap();
        assert_eq!(
            check_schema(&p, "1.0.0"),
            Ok(SchemaState::Empty),
            "no tables"
        );
        db.execute_batch("CREATE TABLE t (a); PRAGMA user_version = 3;")
            .unwrap();
        assert_eq!(check_schema(&p, "1.0.0"), Ok(SchemaState::Older(3)));
        db.execute_batch("PRAGMA user_version = 7;").unwrap();
        assert_eq!(check_schema(&p, "1.0.0"), Ok(SchemaState::Current));
        db.execute_batch("PRAGMA user_version = 8;").unwrap();
        let e = check_schema(&p, "1.2.3").unwrap_err();
        assert!(e.0.starts_with("this log was last opened by a newer W1GIV (schema 8; this is 1.2.3, schema 7). Run that newer version again"), "{}", e.0);
        let b = dir.path().join("backups");
        std::fs::create_dir(&b).unwrap();
        std::fs::write(b.join("pre-v1.0.0-schema6.sqlite"), "").unwrap();
        assert!(
            check_schema(&p, "1.2.3")
                .unwrap_err()
                .0
                .contains("newest: pre-v1.0.0-schema6.sqlite")
        );
    }

    #[test]
    fn fingerprint_ignores_white_space() {
        let a = Connection::open_in_memory().unwrap();
        a.execute_batch("CREATE TABLE t (a   INTEGER,\n  b TEXT);")
            .unwrap();
        let b = Connection::open_in_memory().unwrap();
        b.execute_batch("CREATE TABLE t (a INTEGER, b TEXT);")
            .unwrap();
        assert_eq!(
            schema_fingerprint(&a).unwrap(),
            schema_fingerprint(&b).unwrap()
        );
        assert_eq!(schema_fingerprint(&a).unwrap().len(), 16);
    }
}
