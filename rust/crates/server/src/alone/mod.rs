//! The server that runs alone: `W1GIV_SERVER=rust-only` (`w1giv-server serve`). One program, no TypeScript server
//! behind it: every unit is this one's, nothing is passed on, and it makes and upgrades the log itself. The other two
//! ways of running are untouched: with them this module does nothing, and there is never a second writer of
//! `stations.yaml`, `settings.json` or `secret.key`.

pub mod background;
pub mod migrate;
pub mod profiles;
pub mod refuse;
pub mod restart;
pub mod settings_write;
pub mod yaml_edit;

use crate::log::{Log, qrz_from_of};
use crate::lotw::now_ms;
use crate::state::AppState;

/// The value of `W1GIV_SERVER` that means this.
pub const MODE: &str = "rust-only";

pub(crate) fn say_backup(backup: Option<(i64, std::path::PathBuf)>) {
    if let Some((found, b)) = backup {
        println!(
            "upgrading the log from schema {found} to {}; the copy from before is {}",
            crate::schema::SCHEMA_VERSION,
            b.display()
        );
    }
}

/// What `serve` of `src/cli.ts` does with the log before anything else starts.
pub fn prepare(app: &AppState) -> anyhow::Result<()> {
    let Some(stations) = app.stations() else {
        anyhow::bail!(
            "{} cannot be read as station profiles: fix it and start again",
            app.stations_path.display()
        );
    };
    let tz = app.tz();
    let qrz_from = app.settings.var("QRZ_FROM");
    let cx = migrate::Ctx {
        stations: &stations,
        tz: tz.as_deref(),
        now_ms: now_ms(),
        qrz_from,
        version: &app.version,
    };
    let (c, backup) = migrate::open_log(&app.db.path, &cx)?;
    say_backup(backup);
    // with no profiles every QSO would lose its station, and its copy at QRZ would be deleted
    if stations.is_empty() {
        let n: i64 = c.query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))?;
        if n > 0 {
            anyhow::bail!(
                "{} Put the file back and start again.",
                profiles_lost(&app.stations_path, n)
            );
        }
    }
    let cfg = crate::lotw::Cfg::load(app);
    crate::lotw::tqsl::write_station_data(&cfg, &stations, &[])
        .map_err(|e| anyhow::anyhow!("{}", e.0))?;
    let log = Log::new(
        &c,
        &stations,
        tz.as_deref(),
        now_ms(),
        qrz_from_of(qrz_from),
    );
    let (changed, _) = log
        .reassign()
        .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    if changed > 0 {
        println!("stations.yaml applied: {changed} QSOs changed station or upload state");
    }
    let dead = crate::locks::clear_dead(&c);
    if !dead.is_empty() {
        println!("released what a stopped run held: {}", dead.join(", "));
    }
    migrate::feature_columns(&c)?;
    settle_psk_upload(&log)?;
    Ok(())
}

/// Why nothing goes on with a log that has contacts and no station profiles.
pub(crate) fn profiles_lost(path: &std::path::Path, n: i64) -> String {
    format!(
        "no station profiles in {}, but the log has {n} QSOs. They would all lose their station.",
        path.display()
    )
}

/// `settleDefault` (`src/features/pskupload.ts`): a log that already had QSOs keeps uploading to PSK Reporter.
fn settle_psk_upload(log: &Log) -> anyhow::Result<()> {
    let existing: bool = log
        .c
        .query_row("SELECT EXISTS (SELECT 1 FROM qsos) AS e", [], |r| r.get(0))?;
    if let Some(v) = w1giv_core::wsjtx::psk_upload::settle_default(
        log.get_state("psk.upload").as_deref(),
        existing,
    ) {
        log.set_state("psk.upload", v)
            .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    }
    Ok(())
}
