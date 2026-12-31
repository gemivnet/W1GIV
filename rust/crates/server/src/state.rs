//! What every request shares: where the log and the data folder are, the settings, the station profiles, the proxy.

use crate::db::Db;
use crate::proxy::Proxy;
use crate::settings::Settings;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};
use w1giv_core::config::{Station, parse_qrz_logbooks, parse_stations};

/// How the server is set up (the same variables as the TypeScript server's `loadConfig`).
#[derive(Clone)]
pub struct Options {
    /// The environment this server sees, as a map (tests give their own).
    pub env: HashMap<String, String>,
    /// The TypeScript server behind this one, e.g. `http://127.0.0.1:8081`.
    pub ts_url: String,
    /// The folder with `package.json`, `LICENSE` and `THIRD_PARTY_NOTICES.txt`: `W1GIV_APP_ROOT`, else the working folder.
    pub app_root: PathBuf,
}

/// The names of the environment only: a value may be a password.
impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<&String> = self.env.keys().collect();
        names.sort();
        f.debug_struct("Options")
            .field("app_root", &self.app_root)
            .field("env_names", &names)
            .finish_non_exhaustive()
    }
}

/// The environment as text, as Node reads it (a byte that is not UTF-8 becomes U+FFFD). `std::env::vars` panics on
/// one and prints the value; here only the name is said.
fn text_env(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> HashMap<String, String> {
    vars.map(|(k, v)| {
        let key = k.to_string_lossy().into_owned();
        let value = v.into_string().unwrap_or_else(|v| {
            eprintln!("the environment variable {key:?} is not UTF-8 text");
            v.to_string_lossy().into_owned()
        });
        (key, value)
    })
    .collect()
}

impl Options {
    /// `alone`: the server that runs alone was asked for (`serve`, or a subcommand of the command line). Without it
    /// `W1GIV_SERVER` in the environment does not count: started as the front door this is the front door.
    pub fn from_env(alone: bool) -> anyhow::Result<Options> {
        let mut env = text_env(std::env::vars_os());
        if alone {
            env.insert("W1GIV_SERVER".into(), crate::alone::MODE.into());
        } else if env
            .get("W1GIV_SERVER")
            .is_some_and(|v| v == crate::alone::MODE)
        {
            env.remove("W1GIV_SERVER");
        }
        let ts_url = match env.get("W1GIV_TS_URL") {
            Some(u) => u.clone(),
            None if env
                .get("W1GIV_SERVER")
                .is_some_and(|v| v == crate::alone::MODE) =>
            {
                String::new()
            }
            None => anyhow::bail!(
                "W1GIV_TS_URL is not set: the address of the TypeScript server behind this one"
            ),
        };
        let app_root = env
            .get("W1GIV_APP_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        Ok(Options {
            env,
            ts_url,
            app_root,
        })
    }
}

struct Cached {
    stamp: Option<(SystemTime, u64)>,
    stations: Option<Vec<Station>>,
}

/// Shared state.
pub struct AppState {
    pub settings: Settings,
    pub db: Db,
    pub data_dir: PathBuf,
    pub stations_path: PathBuf,
    pub app_root: PathBuf,
    pub version: String,
    pub commit: Option<String>,
    pub source_url: String,
    pub proxy: Proxy,
    /// `W1GIV_SERVER=rust-only`: no TypeScript server; every unit is this one's and nothing is passed on.
    pub only: bool,
    /// Set once the fetches of `alone::background` run.
    pub background: std::sync::OnceLock<()>,
    cache: Mutex<Cached>,
    /// A sync of this server is running (`running` in `src/server.ts`).
    pub sync_running: std::sync::atomic::AtomicBool,
    /// The loops of the owned units have been started (they wait for the TypeScript server to confirm the list).
    pub owned_started: std::sync::atomic::AtomicBool,
    /// The units the TypeScript server's list differs from ours on, a bit each (`owns::bit`): nothing new of them
    /// starts until the two agree.
    pub owns_held: std::sync::atomic::AtomicU8,
    /// The units whose loops have been started, a bit each.
    pub(crate) units_started: std::sync::atomic::AtomicU8,
    /// The retry timers: a count, so a newer one makes an older one do nothing, and whether one is waiting.
    pub(crate) retry_gen: std::sync::atomic::AtomicU64,
    pub(crate) retry_armed: std::sync::atomic::AtomicBool,
    /// Writes accepted and not answered yet; a stop waits for them.
    pub(crate) writing: std::sync::atomic::AtomicUsize,
    /// Room for the large bodies being worked on at once, in KiB (`serving.rs`).
    pub(crate) work_room: Arc<tokio::sync::Semaphore>,
    /// A sync asked for by the TypeScript server is waiting to run.
    pub(crate) sync_queued: std::sync::atomic::AtomicBool,
    /// Room for the request bodies held in memory at once, in KiB (`app.rs`).
    pub(crate) body_room: Arc<tokio::sync::Semaphore>,
    /// The services whose run is going here (`qrzRunning` and its kind in `src/server.ts`).
    pub services_running: Mutex<std::collections::HashSet<&'static str>>,
    /// The kick timers: a count each, so a newer kick makes an older timer do nothing.
    pub kick_gen: Mutex<std::collections::HashMap<&'static str, u64>>,
    /// What the Digital page's advice keeps between questions, and what waits to be written for the WSJT-X link.
    pub digital: crate::digital::State,
    pub(crate) cty: Mutex<Option<(String, Arc<w1giv_core::dxcc::Cty>)>>,
    pub(crate) shapes: Mutex<Option<Arc<w1giv_core::maps::Shapes>>>,
    /// The N0NBH reading and the error of the last fetch (`W1GIV_RUST_OWNS` unit `solar`).
    /// One client for the feeds this server fetches itself (building one loads the system's root certificates).
    http: std::sync::OnceLock<reqwest::Client>,
    /// The contest calendar as last fetched and when (`cache` of `contests()` in `src/extras.ts`).
    pub(crate) contests: Mutex<Option<(i64, Vec<w1giv_core::contests::Contest>)>>,
    pub(crate) solar: Mutex<crate::solar::Mem>,
    /// The QRZ XML client and its session key (`qrzClient` in `src/features/lookup.ts`).
    pub(crate) qrz: Mutex<Option<Arc<crate::providers::Qrz>>>,
    /// Performance questions answered in the last minute, and long `/api/psk` spans of the last 10 s.
    pub(crate) perf_kept: crate::routes::perf::Kept,
    pub(crate) plans_kept: crate::routes::services::Kept,
    pub(crate) psk_kept: crate::routes::perf::Kept,
    /// What the PSK Reporter polling is doing (`W1GIV_RUST_OWNS` unit `psk`).
    pub(crate) psk: Mutex<crate::psk::Mem>,
    pub(crate) spots: Mutex<crate::spots::Mem>,
    /// The radios, when this server runs them (`W1GIV_RUST_OWNS` unit `radio`).
    pub radio: crate::radio::Radio,
    /// The card manager's background reader (`routes/desk/worker.rs`).
    pub qsl: crate::routes::desk::worker::Worker,
    /// When this server last brought `heard_daily` up to date.
    pub(crate) heard_refreshed: Mutex<i64>,
    /// The satellite passes last computed.
    pub(crate) sats: Mutex<Option<crate::sats::Cache>>,
    pub(crate) health: Mutex<Option<(Instant, Option<String>)>>,
    /// When the contest calendar was last fetched, and the last error (`contestsHealth`).
    pub(crate) contests_health: Mutex<(Option<String>, Option<String>)>,
    /// Held while the certificate inbox is read, and while an upload is forwarded: the watcher and an upload from the
    /// page never install one file twice.
    pub(crate) inbox: Arc<tokio::sync::Mutex<()>>,
    /// What the two servers know to be wrong between them (`owns.rs`).
    pub(crate) owns_view: Mutex<crate::owns::View>,
    /// When this server started: a feed that never worked is allowed its first maximum age from here.
    pub(crate) started_ms: i64,
}

impl AppState {
    pub fn new(o: &Options) -> Arc<AppState> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let data_dir = o
            .env
            .get("W1GIV_DATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| cwd.join("data"));
        let stations_path = o
            .env
            .get("W1GIV_STATIONS")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("stations.yaml"));
        let db_path = o
            .env
            .get("W1GIV_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("w1giv.sqlite"));
        let settings = Settings::new(o.env.clone(), data_dir.clone());
        let version = o
            .env
            .get("W1GIV_VERSION_OVERRIDE")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| package_version(&o.app_root));
        let commit = o.env.get("W1GIV_COMMIT").filter(|v| !v.is_empty()).cloned();
        let source_url = o
            .env
            .get("W1GIV_SOURCE_URL")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| {
                let semver = version.split('.').count() == 3
                    && version
                        .split('.')
                        .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
                if semver {
                    format!("https://github.com/gemivnet/W1GIV/tree/v{version}")
                } else {
                    "https://github.com/gemivnet/W1GIV".to_string()
                }
            });
        Arc::new(AppState {
            settings,
            db: Db::new(db_path),
            data_dir,
            stations_path,
            app_root: o.app_root.clone(),
            version,
            commit,
            source_url,
            background: Default::default(),
            only: o
                .env
                .get("W1GIV_SERVER")
                .is_some_and(|v| v == crate::alone::MODE),
            proxy: Proxy::new(&o.ts_url).ending_after(
                o.env
                    .get("W1GIV_FORWARD_END_MS")
                    .and_then(|v| v.trim().parse::<u64>().ok()),
            ),
            cache: Mutex::new(Cached {
                stamp: None,
                stations: None,
            }),
            sync_running: std::sync::atomic::AtomicBool::new(false),
            owned_started: std::sync::atomic::AtomicBool::new(false),
            owns_held: std::sync::atomic::AtomicU8::new(0),
            units_started: std::sync::atomic::AtomicU8::new(0),
            sync_queued: std::sync::atomic::AtomicBool::new(false),
            body_room: Arc::new(tokio::sync::Semaphore::new(crate::serving::BODY_ROOM_KIB)),
            retry_gen: Default::default(),
            retry_armed: Default::default(),
            writing: Default::default(),
            work_room: Arc::new(tokio::sync::Semaphore::new(crate::serving::WORK_ROOM_KIB)),
            services_running: Mutex::new(std::collections::HashSet::new()),
            kick_gen: Mutex::new(std::collections::HashMap::new()),
            digital: Default::default(),
            cty: Mutex::new(None),
            shapes: Mutex::new(None),
            http: std::sync::OnceLock::new(),
            contests: Mutex::new(None),
            solar: Mutex::new(crate::solar::Mem::default()),
            qrz: Mutex::new(None),
            qsl: Default::default(),
            perf_kept: Default::default(),
            plans_kept: Default::default(),
            psk_kept: Default::default(),
            psk: Mutex::new(crate::psk::Mem::default()),
            spots: Mutex::new(crate::spots::Mem::default()),
            radio: Default::default(),
            heard_refreshed: Mutex::new(0),
            sats: Mutex::new(None),
            health: Mutex::new(None),
            contests_health: Mutex::new((None, None)),
            inbox: Arc::default(),
            owns_view: Mutex::default(),
            started_ms: crate::lotw::now_ms(),
        })
    }

    /// The shared HTTP client (a request sets its own time limit).
    pub fn http(&self) -> &reqwest::Client {
        self.http
            .get_or_init(|| crate::http::client().build().expect("an HTTP client"))
    }

    /// The station profiles of `stations.yaml`, read again when the file changes. None when the file is not valid (the
    /// TypeScript server says why).
    pub fn stations(&self) -> Option<Vec<Station>> {
        let meta = std::fs::metadata(&self.stations_path).ok();
        let stamp = meta
            .as_ref()
            .and_then(|m| m.modified().ok().map(|t| (t, m.len())));
        let mut c = self.cache.lock().unwrap();
        // a file that could not be read is tried again: a permission put right changes no time stamp
        if c.stamp != stamp || c.stations.is_none() {
            c.stations = if meta.is_some() {
                std::fs::read_to_string(&self.stations_path)
                    .ok()
                    .and_then(|t| parse_stations(&t).ok())
            } else {
                Some(vec![])
            };
            c.stamp = stamp;
        }
        c.stations.clone()
    }

    /// `QRZ_LOGBOOKS` as a map from station id to key.
    pub fn qrz_logbooks(&self) -> HashMap<String, String> {
        parse_qrz_logbooks(self.settings.get("QRZ_LOGBOOKS").as_deref())
    }

    /// The time zone the TypeScript server runs in (see [`resolve_tz`]).
    pub fn tz(&self) -> Option<String> {
        resolve_tz(self.settings.get("TZ").as_deref(), self.settings.var("TZ"))
    }

    /// The country file for this log: the downloaded one (kept in `dxcc_cty`), else the built-in copy.
    pub fn cty(&self, c: &rusqlite::Connection) -> Arc<w1giv_core::dxcc::Cty> {
        let row: Option<(String, String)> = if crate::db::has_table(c, "dxcc_cty") {
            c.query_row(
                "SELECT text, fetched_at FROM dxcc_cty WHERE id = 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .ok()
        } else {
            None
        };
        let key = row.as_ref().map(|r| r.1.clone()).unwrap_or_default();
        let mut g = self.cty.lock().unwrap();
        if let Some((k, v)) = g.as_ref()
            && *k == key
        {
            return v.clone();
        }
        let cty = Arc::new(match &row {
            Some((text, _)) => w1giv_core::dxcc::Cty::new(text),
            None => w1giv_core::dxcc::Cty::fallback(),
        });
        *g = Some((key, cty.clone()));
        cty
    }

    /// The map outlines (web/dist/maps in the image, web/public/maps in a checkout); None when they are not there.
    pub fn shapes(&self) -> Option<Arc<w1giv_core::maps::Shapes>> {
        let mut g = self.shapes.lock().unwrap();
        if let Some(s) = g.as_ref() {
            return Some(s.clone());
        }
        let load = |name: &str| -> Option<w1giv_core::maps::Shape> {
            ["web/dist/maps", "web/public/maps"]
                .iter()
                .find_map(|d| {
                    std::fs::read_to_string(self.app_root.join(d).join(format!("{name}.json"))).ok()
                })
                .and_then(|t| w1giv_core::maps::Shape::from_json(&t).ok())
        };
        let s = Arc::new(w1giv_core::maps::Shapes {
            cq: load("cq")?,
            itu: load("itu")?,
            states: load("states")?,
        });
        *g = Some(s.clone());
        Some(s)
    }

    /// Today's local day, as the TypeScript `localDay()` gives it (the real clock, the server's time zone).
    pub fn today(&self) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        w1giv_core::stations::local_day_ms(now, self.tz().as_deref()).unwrap_or_default()
    }

    pub fn tqsl_dir(&self) -> PathBuf {
        self.settings
            .get("TQSLDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.data_dir.join("tqsl"))
    }

    pub fn tqsl_helper(&self) -> String {
        self.settings
            .get("TQSL_CRQ_BIN")
            .unwrap_or_else(|| "tqsl-crq".into())
    }
}

fn package_version(root: &Path) -> String {
    std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("version").and_then(|x| x.as_str().map(String::from)))
        .unwrap_or_else(|| "0.0.0".into())
}

/// The time zone the TypeScript server runs in: `TZ` from the environment, else the one stored by the Settings page
/// (`applyStoredSettings` puts it into `process.env.TZ`; `setting` is that, environment first), else the machine's
/// own (what V8's ICU picks: `/etc/localtime`). `TZ` set but empty, with nothing stored, is UTC there (ICU's
/// `Etc/Unknown`; `env` is the raw environment value). The text is kept as written: `w1giv_core::stations` reads
/// it the way `Intl` and `new Date` do.
pub fn resolve_tz(setting: Option<&str>, env: Option<&str>) -> Option<String> {
    match setting {
        Some(v) if !v.is_empty() => Some(v.to_string()),
        Some(_) => None,
        None if env == Some("") => None,
        None => Some(machine_zone()),
    }
}

/// Refuse a time zone this server cannot read the way Node does (see `w1giv_core::stations::tz_supported`).
pub fn check_tz(tz: Option<&str>) -> Result<(), String> {
    match tz {
        Some(v) if !w1giv_core::stations::tz_supported(v) => Err(format!(
            "the time zone {v:?} is not one W1GIV can use: set an IANA zone name such as America/Denver"
        )),
        _ => Ok(()),
    }
}

/// The machine's time zone as ICU names it: the zone `/etc/localtime` points to, else `/etc/timezone`, else UTC.
pub fn machine_zone() -> String {
    static ZONE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ZONE.get_or_init(|| {
        if let Ok(p) = std::fs::read_link("/etc/localtime") {
            let p = p.to_string_lossy().to_string();
            if let Some(i) = p.rfind("zoneinfo/") {
                return p[i + "zoneinfo/".len()..].to_string();
            }
        }
        std::fs::read_to_string("/etc/timezone")
            .map(|t| t.trim().to_string())
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "UTC".into())
    })
    .clone()
}

#[cfg(test)]
mod tz_tests {
    use super::*;
    use crate::settings::Settings;
    use std::collections::HashMap;

    fn tz_of(env: &[(&str, &str)], stored: Option<&str>) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        if let Some(v) = stored {
            std::fs::write(
                dir.path().join("settings.json"),
                format!(r#"{{"values":{{"TZ":"{v}"}}}}"#),
            )
            .unwrap();
        }
        let env: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let s = Settings::new(env, dir.path().to_path_buf());
        resolve_tz(s.get("TZ").as_deref(), s.var("TZ"))
    }

    /// `applyStoredSettings` puts the stored value into `process.env.TZ` under the real environment; nothing set
    /// anywhere is the machine's own zone (not UTC), and an empty `TZ` with nothing stored is UTC (`Etc/Unknown`).
    #[test]
    fn the_zone_is_the_environments_then_the_stored_one_then_the_machines() {
        assert_eq!(
            tz_of(&[("TZ", "america/denver")], Some("UTC")).as_deref(),
            Some("america/denver")
        );
        assert_eq!(
            tz_of(&[], Some(":America/Denver")).as_deref(),
            Some(":America/Denver")
        );
        assert_eq!(
            tz_of(&[("TZ", "")], Some("Asia/Kolkata")).as_deref(),
            Some("Asia/Kolkata")
        );
        assert_eq!(tz_of(&[], None), Some(machine_zone()));
        assert_eq!(tz_of(&[("TZ", "")], None), None);
        // a stored zone moves the station days exactly as the TypeScript's `Intl` would
        let z = tz_of(&[], Some("america/denver"));
        let day = w1giv_core::stations::local_day_ms(1_721_014_200_000, z.as_deref()).unwrap();
        assert_eq!(day, "2024-07-14");
    }

    #[test]
    fn the_machines_zone_is_a_zone_name() {
        let z = machine_zone();
        assert!(
            w1giv_core::stations::date_zone(Some(&z)).name() == z || z == "UTC",
            "{z}"
        );
    }
}
