//! LoTW's side of the sync, in Rust: the report download, the upload through the tqsl-crq helper, the confirm pull, the
//! stuck-upload check, the lock, the nightly schedule with its catch-up and retries, and the certificate inbox. Ports of
//! `src/lotw/report.ts`, `src/lotw/tqsl.ts`, `src/sync.ts` (the LoTW part), `src/inbox.ts` and the scheduler of
//! `src/server.ts`. What comes after LoTW in the nightly run (QRZ, Club Log, HamQTH, World Radio League) still runs in
//! the TypeScript server: `POST /api/internal/sync-rest` there, called at the point `sync()` of `src/sync.ts` runs it.
//!
//! Everything here is blocking code on its own threads (SQLite, the helper process and the HTTP client all block).
//! It runs only when `W1GIV_RUST_OWNS` names `sync`.

pub mod inbox;
pub mod job;
pub mod report;
pub mod schedule;
pub mod tqsl;
pub mod upload;

use crate::state::AppState;
use std::path::PathBuf;

/// The settings this part reads: `loadConfig` of `src/config.ts`, the same variables.
#[derive(Clone)]
pub struct Cfg {
    pub username: Option<String>,
    pub password: Option<String>,
    pub base_url: String,
    pub key_password: Option<String>,
    pub helper: String,
    pub tqsl_dir: PathBuf,
    pub p12_password: Option<String>,
    pub sync_at: String,
    pub kuma: Option<String>,
    pub inbox_dir: Option<String>,
    pub data_dir: PathBuf,
}

/// Passwords and the monitor address (which holds a token) are said to be set or not, never shown.
impl std::fmt::Debug for Cfg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cfg")
            .field("username", &self.username)
            .field("base_url", &self.base_url)
            .field("data_dir", &self.data_dir)
            .field("sync_at", &self.sync_at)
            .finish_non_exhaustive()
    }
}

impl Cfg {
    pub fn load(app: &AppState) -> Cfg {
        let g = |k: &str| app.settings.get(k);
        Cfg {
            username: g("LOTW_USERNAME"),
            password: g("LOTW_PASSWORD"),
            base_url: g("LOTW_BASE_URL").unwrap_or_else(|| "https://lotw.arrl.org".into()),
            key_password: g("TQSL_KEY_PASSWORD"),
            helper: app.tqsl_helper(),
            tqsl_dir: app.tqsl_dir(),
            p12_password: g("P12_PASSWORD"),
            sync_at: g("SYNC_AT").unwrap_or_else(|| "03:30".into()),
            kuma: g("KUMA_PUSH_URL"),
            inbox_dir: g("W1GIV_INBOX"),
            data_dir: app.data_dir.clone(),
        }
    }
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    w1giv_core::log::iso_from_ms(now_ms())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The last `n` characters (`text.slice(-n)`).
pub fn tail(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// The first `n` characters (`text.slice(0, n)`).
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// At start (this server owns `sync`): `lotw_wins` once (the guard the TypeScript constructor keeps), `reassign` (the
/// TypeScript server runs it at every serve start), then the schedule and the inbox timer.
pub fn startup(app: &std::sync::Arc<AppState>) {
    if let Some(c) = app.db.open_write() {
        let stations = app.stations().unwrap_or_default();
        let tz = app.tz();
        let log = crate::log::Log::new(
            &c,
            &stations,
            tz.as_deref(),
            now_ms(),
            crate::log::qrz_from_of(app.settings.var("QRZ_FROM")),
        );
        if log.get_state("migrate.lotw_wins").is_none() {
            let _ = log.lotw_wins();
            let _ = log.set_state("migrate.lotw_wins", &now_iso());
        }
        // the TypeScript constructor settles the QRZ queue at every start
        let _ = log.qrz_refresh(None);
        match log.reassign() {
            Ok((changed, _)) if changed > 0 => {
                println!("stations.yaml applied: {changed} QSOs changed station or upload state")
            }
            Err(e) => eprintln!("reassign: {}", e.message()),
            _ => {}
        }
    }
    // W1GIV_RUST_SCHEDULE=off: own the sync but start no timer (the tests drive a sync through POST /api/sync)
    if app.settings.var("W1GIV_RUST_SCHEDULE") != Some("off") {
        schedule::start(app);
    }
}
