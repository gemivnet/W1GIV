//! The card manager's own tables. New tables only: the log's schema version stays as it is, an older W1GIV never
//! looks at them, and nothing references another table (an older server deletes cards and QSOs without knowing of
//! these rows, which are then simply not matched by anything).

use crate::state::AppState;
use rusqlite::Connection;
use std::sync::Arc;

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS qsl_marks (call TEXT PRIMARY KEY, mark TEXT NOT NULL, reason TEXT NOT NULL DEFAULT '', set_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS qsl_history (id INTEGER PRIMARY KEY AUTOINCREMENT, call TEXT NOT NULL, at TEXT NOT NULL, kind TEXT NOT NULL, words TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS qsl_snooze (call TEXT NOT NULL, kind TEXT NOT NULL, until TEXT NOT NULL, PRIMARY KEY (call, kind));
CREATE TABLE IF NOT EXISTS qsl_card_qsos (card_id INTEGER NOT NULL, qso_id INTEGER NOT NULL, PRIMARY KEY (card_id, qso_id));
CREATE TABLE IF NOT EXISTS qsl_card_notes (card_id INTEGER PRIMARY KEY, written_at TEXT, stamp TEXT NOT NULL DEFAULT '', remark TEXT, verdict TEXT NOT NULL DEFAULT '', no_reply INTEGER NOT NULL DEFAULT 0, qsl_via TEXT, took_stamp INTEGER, mail_wrote INTEGER, via_cleared INTEGER);
CREATE TABLE IF NOT EXISTS qsl_bio (call TEXT PRIMARY KEY, fetched_at TEXT NOT NULL, biodate TEXT NOT NULL DEFAULT '', text TEXT NOT NULL DEFAULT '', sentences TEXT NOT NULL DEFAULT '[]');
CREATE TABLE IF NOT EXISTS qsl_files (id INTEGER PRIMARY KEY AUTOINCREMENT, file TEXT NOT NULL, thumb TEXT NOT NULL DEFAULT '', mime TEXT NOT NULL, kind TEXT NOT NULL, source TEXT NOT NULL DEFAULT '', call TEXT NOT NULL DEFAULT '', qso_id INTEGER, pair_id INTEGER, rotate INTEGER NOT NULL DEFAULT 0, crop TEXT NOT NULL DEFAULT '', name TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '', size INTEGER NOT NULL, sha256 TEXT NOT NULL, uploaded_at TEXT NOT NULL, deleted_at TEXT, rcvd_before TEXT);
CREATE TABLE IF NOT EXISTS qsl_kept (card_id INTEGER PRIMARY KEY, call TEXT NOT NULL, ts TEXT NOT NULL, sent_at TEXT, rcvd_at TEXT, postage_cents INTEGER, via TEXT NOT NULL DEFAULT '', deleted_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS qsl_receipts (card_id INTEGER PRIMARY KEY, qso_id INTEGER NOT NULL, file_id INTEGER, made INTEGER NOT NULL DEFAULT 0, queued INTEGER NOT NULL DEFAULT 0, mark_reason TEXT, mark_at TEXT);
CREATE TABLE IF NOT EXISTS qsl_receipt_qsos (card_id INTEGER NOT NULL, qso_id INTEGER NOT NULL, PRIMARY KEY (card_id, qso_id));
";

/// The last table of [`SCHEMA`], and the tables the old card routes make (the TypeScript server creates those).
fn there(c: &Connection) -> bool {
    crate::db::has_table(c, "qsl_receipt_qsos")
}

/// Make the tables when they are not there yet. False: the log is not ready (not made yet, or of another schema).
pub async fn ensure(app: &Arc<AppState>) -> bool {
    let a = app.clone();
    let ready = tokio::task::spawn_blocking(move || {
        a.db.ready()
            .map(|c| (crate::db::has_table(&c, "qsl_cards"), there(&c)))
    })
    .await
    .ok()
    .flatten();
    match ready {
        Some((true, true)) => true,
        Some((true, false)) => {
            let _held = crate::routes::write::WRITE_LOCK.lock().await;
            let a = app.clone();
            tokio::task::spawn_blocking(move || {
                a.db.open_write().is_some_and(|c| {
                    c.execute_batch(&format!("BEGIN IMMEDIATE;{SCHEMA}COMMIT;"))
                        .is_ok()
                })
            })
            .await
            .unwrap_or(false)
        }
        _ => false,
    }
}
