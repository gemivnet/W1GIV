//! What the operator pressed and what the server did by itself, kept in the table `digital_actions`: which station a
//! click named and what came of it, a press the page sent nothing for (and why), every Halt with what sent it and what
//! was on the air, and every notice. So "why did my click do nothing" has an answer later. Written the way decodes are
//! ([`super::record`]): a press only fills memory and waits for nothing. Nothing here is ever deleted.

use super::R;
use rusqlite::{Connection, params};

/// Made on first use; it has no foreign keys and leaves `SCHEMA_VERSION` alone, as the card manager's tables do.
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS digital_actions (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, instance TEXT NOT NULL, band TEXT NOT NULL,
  kind TEXT NOT NULL, call TEXT NOT NULL, message TEXT NOT NULL, result TEXT NOT NULL, source TEXT NOT NULL,
  dx TEXT NOT NULL, tx TEXT NOT NULL, tx_on INTEGER NOT NULL, transmitting INTEGER NOT NULL, since_click INTEGER);
CREATE INDEX IF NOT EXISTS digital_actions_at ON digital_actions (at);";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Action {
    pub at: f64,
    pub instance: String,
    pub band: String,
    /// click, lost, cq, stop-cq, unqueue, halt (the operator's, or one for everything), stop (the server's own), notice
    pub kind: &'static str,
    pub call: String,
    pub message: String,
    /// What came of it, or the notice itself.
    pub result: String,
    /// What sent it: button, Esc...; the level of a notice.
    pub source: String,
    /// WSJT-X at that moment: the station in DX Call, the message sent last, Enable Tx, keyed.
    pub dx: String,
    pub tx: String,
    pub tx_on: bool,
    pub transmitting: bool,
    /// Since the operator's last click (ms).
    pub since_click: Option<f64>,
}

pub(super) fn insert(c: &Connection, a: &Action) -> R<()> {
    if !crate::db::has_table(c, "digital_actions") {
        c.execute_batch(SCHEMA)?;
    }
    #[allow(clippy::cast_possible_truncation)]
    c.prepare_cached("INSERT INTO digital_actions (at, instance, band, kind, call, message, result, source, dx, tx, tx_on, transmitting, since_click) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")?
        .execute(params![a.at as i64, a.instance, a.band, a.kind, a.call, a.message, a.result, a.source, a.dx, a.tx, a.tx_on, a.transmitting, a.since_click.map(|x| x as i64)])?;
    Ok(())
}
