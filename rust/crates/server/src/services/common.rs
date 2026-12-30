//! What the four services share: the run context, the configuration they read, HTTP, the log's rows with their paper
//! cards, and the reasons a QSO stays home (`offReason` of `src/clublog/sync.ts`).

use crate::db::QsoRow;
use crate::log::Log;
use crate::lotw::now_ms;
use crate::state::AppState;
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;
use w1giv_core::config::Station;
use w1giv_core::records::Card;

/// The message of a thrown error.
pub type Res<T> = Result<T, String>;

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    crate::lotw::now_iso()
}

pub fn sleep(ms: u64) {
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// A pause between requests: `W1GIV_SERVICE_GAP_MS` (a test knob, `gapMs` of `src/gap.ts`) overrides every default.
pub fn gap(app: &AppState, default: u64) -> u64 {
    app.settings
        .var("W1GIV_SERVICE_GAP_MS")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v as u64)
        .unwrap_or(default)
}

/// Everything one run needs: the connection, the profiles, the clock's zone and `QRZ_FROM`.
pub struct Svc<'a> {
    pub app: &'a AppState,
    pub c: &'a Connection,
    pub stations: Vec<Station>,
    pub tz: Option<String>,
    pub qrz_from: String,
}

impl<'a> Svc<'a> {
    pub fn new(app: &'a AppState, c: &'a Connection) -> Svc<'a> {
        Svc {
            app,
            c,
            stations: app.stations().unwrap_or_default(),
            tz: app.tz(),
            qrz_from: crate::log::qrz_from_of(app.settings.var("QRZ_FROM")),
        }
    }

    /// A `Log` with the clock as it is now (the `Log` keeps the time it was made at).
    pub fn log(&self) -> Log<'_> {
        Log::new(
            self.c,
            &self.stations,
            self.tz.as_deref(),
            now_ms(),
            self.qrz_from.clone(),
        )
    }

    /// The check just before a request that changes something elsewhere (`mustOwn` of `src/locks.ts`): the lock row
    /// still has this run's id, and its beat is renewed with it. A run that was paused, or could not write its beats,
    /// may have been taken over: then it sends nothing.
    pub fn own(&self, name: &str) -> Res<()> {
        if crate::locks::stopping() {
            return Err("stopped, nothing sent: the server is stopping".into());
        }
        let log = self.log();
        let tx = log.begin().map_err(|e| e.message())?;
        let mine = crate::locks::renew_mine(self.c, name);
        log.commit(tx).map_err(|e| e.message())?;
        if mine {
            Ok(())
        } else {
            Err(format!(
                "stopped, nothing sent: this {name} run lost its lock, another may be at work"
            ))
        }
    }

    pub fn get_state(&self, k: &str) -> Option<String> {
        self.log().get_state(k)
    }

    pub fn set_state(&self, k: &str, v: &str) {
        let _ = self.log().set_state(k, v);
    }

    pub fn event(&self, kind: &str, ok: bool, summary: &str, detail: Option<&Value>) {
        let _ = self.log().event(kind, ok, summary, detail);
    }

    /// `noStations(cfg, log)`.
    pub fn no_stations(&self) -> Option<String> {
        if !self.stations.is_empty() {
            return None;
        }
        let n: i64 = self
            .c
            .query_row("SELECT COUNT(*) FROM qsos", [], |r| r.get(0))
            .unwrap_or(0);
        (n > 0).then(|| {
            format!(
                "no station profiles in {}, but the log has {n} QSOs. They would all lose their station. Put the file back and start again.",
                self.app.stations_path.display()
            )
        })
    }

    pub fn setting(&self, k: &str) -> Option<String> {
        self.app.settings.get(k)
    }

    /// `QRZ_LOGBOOKS`: stationId to key.
    pub fn qrz_books(&self) -> std::collections::HashMap<String, String> {
        self.app.qrz_logbooks()
    }

    /// `CLUBLOG_TOKEN`, trimmed, or none.
    pub fn clublog_token(&self) -> Option<String> {
        self.setting("CLUBLOG_TOKEN")
            .map(|v| w1giv_core::jsutil::trim(&v).to_string())
            .filter(|v| !v.is_empty())
    }

    /// `WRL_API_KEY`, trimmed, or none.
    pub fn wrl_key(&self) -> Option<String> {
        self.setting("WRL_API_KEY")
            .map(|v| w1giv_core::jsutil::trim(&v).to_string())
            .filter(|v| !v.is_empty())
    }

    /// `hamqthLogin(env)`: an API key, else a username with its password.
    pub fn hamqth_login(&self) -> Option<super::hamqth::Login> {
        let t = |k: &str| {
            self.setting(k)
                .map(|v| w1giv_core::jsutil::trim(&v).to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(key) = t("HAMQTH_API_KEY") {
            return Some(super::hamqth::Login::Key(key));
        }
        let user = t("HAMQTH_USERNAME")?;
        let pass = self.setting("HAMQTH_PASSWORD").filter(|p| !p.is_empty())?;
        Some(super::hamqth::Login::Password(user, pass))
    }
}

/// The user agent every service sends: `w1giv/<version>`.
pub fn user_agent(app: &AppState) -> String {
    format!("w1giv/{}", app.version)
}

/// `new Date().toISOString().slice(0, 10)`.
pub fn today() -> String {
    now_iso().chars().take(10).collect()
}

pub struct Resp {
    pub status: u16,
    pub text: String,
    pub retry_after: Option<String>,
}

impl Resp {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// One request. The error is how `fetch` words a failure (the retry check reads these words).
pub fn send(
    timeout: Duration,
    req: impl FnOnce(&reqwest::blocking::Client) -> reqwest::blocking::RequestBuilder,
) -> Result<Resp, String> {
    let client = crate::http::secret_blocking()
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())?;
    let r = req(&client)
        .send()
        .map_err(|e| crate::lotw::report::net_error(&e))?;
    let status = r.status().as_u16();
    let retry_after = r
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    // UTF-8 as `res.text()`, without a byte order mark
    let body = crate::http::read_blocking(r, crate::http::LOG, timeout)
        .map_err(|e| e.words(crate::lotw::report::net_error))?;
    let body = String::from_utf8_lossy(&body);
    let text = body.strip_prefix('\u{feff}').unwrap_or(&body).to_string();
    Ok(Resp {
        status,
        text,
        retry_after,
    })
}

/// `Number(res.headers.get('retry-after'))`, kept when it is a positive finite number.
pub fn retry_after_s(r: &Resp) -> Option<i64> {
    let v = r.retry_after.as_deref()?;
    let n = w1giv_core::jsutil::number(v);
    (n.is_finite() && n > 0.0).then_some(n as i64)
}

/// A QSO row of the log with its paper card's dates (`logRows`).
pub struct LogRow {
    pub row: QsoRow,
    pub card: Option<Card>,
}

fn has_cards(c: &Connection) -> bool {
    crate::db::has_table(c, "qsl_cards")
}

/// The log with each QSO's paper card dates, in time order; `ids` limits it.
pub fn log_rows(c: &Connection, ids: Option<&[i64]>) -> rusqlite::Result<Vec<LogRow>> {
    let cards = has_cards(c);
    let join = if cards {
        ", c.sent_at, c.rcvd_at FROM qsos q LEFT JOIN qsl_cards c ON c.qso_id = q.id"
    } else {
        " FROM qsos q"
    };
    let wh = match ids {
        Some(ids) => format!(
            " WHERE q.id IN ({})",
            ids.iter().map(|_| "?").collect::<Vec<_>>().join(",")
        ),
        None => String::new(),
    };
    let mut st = c.prepare(&format!("SELECT q.*{join}{wh} ORDER BY q.ts"))?;
    let args: Vec<i64> = ids.map(<[i64]>::to_vec).unwrap_or_default();
    let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let row = QsoRow::from_row(r)?;
        let card = if cards {
            Some(Card {
                sent_at: r.get_ref("sent_at").map(crate::db::text)?,
                rcvd_at: r.get_ref("rcvd_at").map(crate::db::text)?,
            })
        } else {
            None
        };
        Ok(LogRow { row, card })
    })?;
    rows.collect()
}

/// `offReason`: why a QSO stays off Club Log, HamQTH and World Radio League, or none.
pub fn off_reason(stations: &[Station], r: &QsoRow) -> Option<&'static str> {
    if r.is_busted() {
        Some("A busted call is never sent")
    } else if r.station == "unassigned" || !stations.iter().any(|s| s.id == r.station) {
        Some("It belongs to no station profile")
    } else {
        None
    }
}

/// More QSOs gone than this (or 5% of the log) in one run are held until a run allows it.
pub const MASS_DELETE: usize = 25;

/// Whether a text is a JS-like positive integer (`/^\d+$/`).
pub fn digits(s: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+$").unwrap());
    RE.is_match(s)
}

/// `s.split(secret).join(with)` (nothing for an empty secret).
pub fn redact(s: &str, secret: &str, with: &str) -> String {
    if secret.is_empty() {
        s.to_string()
    } else {
        s.split(secret).collect::<Vec<_>>().join(with)
    }
}

/// `str.slice(0, n)` counted in characters (the texts here are plain).
pub fn slice(s: &str, n: usize) -> String {
    crate::lotw::head(s, n)
}

/// `Date.now()` once more, for the lock-free uses.
pub fn clock() -> i64 {
    now_ms()
}

/// JavaScript truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    w1giv_core::log::js_truthy(v)
}
