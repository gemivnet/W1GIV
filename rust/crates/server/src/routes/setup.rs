//! The Settings page and the setup wizard (`src/features/setup.ts`, `src/settings.ts`) and two routes of the station
//! profiles (`src/features/profiles.ts`): what only reads, plus the LoTW login test and a mobile profile's position.
//!
//! Forwarded, because the TypeScript server holds what they change in its own process: `PUT /api/settings` (settings
//! go into its environment and config), the profile writes (its station list, and the YAML keeps its comments there)
//! and `POST /api/restart`. This server never writes `settings.json` or `secret.key`, so the operator acceptance that
//! changes the license class, and a certificate request or upload that needs a passphrase made or kept, go there too.
//!
//! A secret's value is never sent: only its last four characters, as the TypeScript server does. Anything that cannot
//! be read exactly (a stored file that does not parse) is forwarded, so no doubt ever reads as "set" or as "accepted".

use crate::alone::settings_write;
use crate::db::has_table;
use crate::lotw::{self, report};
use crate::respond::Reply;
use crate::routes::Req;
use crate::routes::feature::{Stop, body_object, ok, write as write_in};
use crate::routes::write::{Out, WRITE_LOCK};
use crate::state::AppState;
use axum::http::Method;
use regex::Regex;
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use w1giv_core::jsutil;
use w1giv_core::privileges::{LICENSE_CLASSES, parse_license_class};

const BUSY: &str = "the log is in use by another program; try again in a moment";

static REQUEST_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^/api/setup/certificate/request/([A-Za-z0-9_.-]+\.tq5)$").unwrap()
});
static POSITION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/api/stations/([a-z0-9-]+)/position$").unwrap());

pub fn is_path(p: &str) -> bool {
    matches!(p, "/api/settings" | "/api/setup" | "/api/stations/warnings")
        || REQUEST_FILE.is_match(p)
}

pub fn is_write(app: &AppState, req: &Req) -> bool {
    let p = req.path.as_str();
    req.method == Method::PUT && POSITION.is_match(p)
        || app.only && req.method == Method::PUT && p == "/api/settings"
        || req.method == Method::POST
            && (matches!(
                p,
                "/api/settings/test/lotw"
                    | "/api/setup/operator"
                    | "/api/setup/certificate/request"
            ) || p == "/api/setup/certificate/upload" && crate::owns::owns(app, "sync"))
}

pub async fn read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let a = app.clone();
    let path = req.path.clone();
    tokio::task::spawn_blocking(move || match path.as_str() {
        "/api/settings" => settings(&a),
        "/api/setup" => setup_state(&a),
        "/api/stations/warnings" => a.stations().map(|s| {
            Reply::json(
                200,
                &json!({ "warnings": w1giv_core::stations::profile_warnings(&s) }),
            )
        }),
        p => request_file(&a, REQUEST_FILE.captures(p)?.get(1)?.as_str()),
    })
    .await
    .ok()?
}

// ── GET /api/settings ───────────────────────────────────────────────────────────────────────────────────────────

pub(crate) struct Def {
    pub(crate) key: &'static str,
    group: &'static str,
    pub(crate) label: &'static str,
    help: &'static str,
    pub(crate) secret: bool,
    restart: bool,
}

const fn d(
    key: &'static str,
    group: &'static str,
    label: &'static str,
    help: &'static str,
    secret: bool,
    restart: bool,
) -> Def {
    Def {
        key,
        group,
        label,
        help,
        secret,
        restart,
    }
}

/// `SETTINGS` of `src/settings.ts`, as the page is told of them (the checks stay with the writes, over there).
#[rustfmt::skip]
pub(crate) const DEFS: [Def; 27] = [
    d("W1GIV_LICENSE_CLASS", "operator", "Control operator license class", "With a US class set, Enable Tx is turned off before WSJT-X sends data outside that class's privileges (47 CFR 97.301, 97.305). Not a US license, or not set: nothing is checked, and your own license and country's rules apply.", false, false),
    d("W1GIV_HOME_LATLON", "operator", "Home position", "Latitude, longitude of the station, used only for the distance and bearing of each Memories entry. Empty: the centre of the home station's grid square.", false, false),
    d("LOTW_USERNAME", "lotw", "LoTW username", "Your Logbook of The World website login, usually your callsign.", false, false),
    d("LOTW_PASSWORD", "lotw", "LoTW password", "The LoTW website password, used to download your QSOs and QSLs.", true, false),
    d("TQSL_KEY_PASSWORD", "lotw", "Certificate key passphrase", "Protects the private key of your LoTW certificate on this server. Made for you when you request a certificate here.", true, false),
    d("P12_PASSWORD", "lotw", "Certificate backup passphrase", "Protects the .p12 backup written after a certificate is installed. Made for you when not set.", true, false),
    d("QRZ_USERNAME", "qrz", "QRZ username", "For callsign lookups through QRZ XML (needs a QRZ XML subscription).", false, false),
    d("QRZ_PASSWORD", "qrz", "QRZ password", "The QRZ.com password for those lookups.", true, false),
    d("QRZ_LOGBOOKS", "qrz", "QRZ Logbook API keys", "One QRZ logbook per station profile: its API key from the logbook settings on QRZ.com.", true, false),
    d("CLUBLOG_TOKEN", "clublog", "Club Log API token", "From Club Log: Settings, API tab. Every QSO goes to the Club Log log of its callsign.", true, false),
    d("HAMQTH_API_KEY", "hamqth", "HamQTH API key", "From HamQTH: Modify profile, Account & privacy, Apps and API keys. With a key, no password is needed.", true, false),
    d("HAMQTH_USERNAME", "hamqth", "HamQTH callsign", "The callsign you log in to HamQTH with. Only used without an API key.", false, false),
    d("HAMQTH_PASSWORD", "hamqth", "HamQTH password", "The HamQTH password. Only used without an API key.", true, false),
    d("TZ", "server", "Time zone", "Local time for the nightly sync, net times and daily totals.", false, true),
    d("WRL_API_KEY", "wrl", "World Radio League API key", "From World Radio League: Integrations, Developer API, Generate API key. It is shown once.", true, false),
    d("SYNC_AT", "server", "Nightly sync time", "When the LoTW, QRZ, Club Log, HamQTH and World Radio League sync runs each night, local time (default 03:30).", false, true),
    d("W1GIV_HOSTS", "server", "Site names", "The names this site is reached by (for example w1giv.example.net). Requests naming another host are refused. Empty: any.", false, false),
    d("W1GIV_WSJTX_ALLOW", "server", "Who may send WSJT-X traffic", "Addresses allowed to talk to the WSJT-X link. Default: private networks.", false, false), // gitleaks:allow (a variable name)
    d("W1GIV_WSJTX_ADVERTISE", "server", "Address WSJT-X sends to", "This server's address as the station computer sees it, shown in the setup steps.", false, false), // gitleaks:allow (a variable name)
    d("KUMA_PUSH_URL", "server", "Monitor push address", "Called with status=up or down after each nightly sync (Uptime Kuma and the like).", false, false),
    d("W1GIV_DXCLUSTER", "feeds", "DX cluster", "host:port of a DX cluster for live spots (default dxc.ve7cc.net:23), or off. Several, comma-separated: the next is tried when one fails or stays silent after login.", false, true),
    d("W1GIV_RBN", "feeds", "Reverse Beacon Network", "1 adds skimmer spots heard near you and who hears you.", false, true),
    d("W1GIV_POTA", "feeds", "POTA spots", "0 stops polling Parks on the Air activator spots.", false, true),
    d("HAMALERT_USERNAME", "feeds", "HamAlert username", "The account name you log in to hamalert.org with. Your triggers there decide which alerts come: they show on Spots, with a sound and a notice.", false, false),
    d("HAMALERT_PASSWORD", "feeds", "HamAlert password", "The hamalert.org password, sent only to HamAlert's own telnet server (hamalert.org port 7300), which takes it unencrypted: use one you use nowhere else. Under 128 characters.", true, false),
    d("W1GIV_NET_DIRECTORY_CSV", "feeds", "Net directory sheet", "A published sheet of nets (CSV address) in the CAND format.", false, true),
    d("W1GIV_HAMFEST_CSV", "feeds", "Hamfest sheet", "A published sheet of hamfests (CSV address).", false, true), // gitleaks:allow (a variable name)
];

/// `SettingsStore.all()`: the stored values with the secrets opened, and the secrets that cannot be.
struct Store {
    values: HashMap<String, String>,
    unreadable: Vec<String>,
}

/// None when the file holds something only the TypeScript server reads its own way.
fn store(app: &AppState) -> Option<Store> {
    let mut out = Store {
        values: HashMap::new(),
        unreadable: vec![],
    };
    let text = match std::fs::read_to_string(app.data_dir.join("settings.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(out),
        Err(_) => return None,
    };
    let doc = crate::db::js_value(&text)?;
    let doc = doc.as_object()?;
    let part = |k: &str| match doc.get(k) {
        None | Some(Value::Null) => Some(Map::new()),
        Some(v) => v.as_object().cloned(),
    };
    for (k, v) in part("values")? {
        out.values.insert(k, v.as_str()?.to_string());
    }
    let secrets = part("secrets")?;
    // a key that is missing or not 32 bytes opens nothing, there as here
    let key = match std::fs::read(app.data_dir.join("secret.key")) {
        Ok(k) => Some(k).filter(|k| k.len() == 32),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    // each secret on its own: one that does not open (another key, a damaged value) is listed as unreadable, can be
    // typed again, and hides nothing else
    for (k, v) in secrets {
        let sealed = v.as_str()?;
        match key
            .as_deref()
            .and_then(|key| crate::settings::open(key, sealed))
        {
            Some(plain) => {
                out.values.insert(k, plain);
            }
            None => out.unreadable.push(k),
        }
    }
    Some(out)
}

/// The hint shown for a secret: `text.slice(-4)`, and nothing for one under 8 characters (the last four of a short one
/// would be most of it). `Err` where that would cut a character in half.
fn last_four(s: &str) -> Result<Option<String>, ()> {
    let u: Vec<u16> = s.encode_utf16().collect();
    if u.len() < 8 {
        return Ok(None);
    }
    String::from_utf16(&u[u.len() - 4..])
        .map(Some)
        .map_err(|_| ())
}

fn settings(app: &AppState) -> Option<Reply> {
    let store = store(app)?;
    let mut list = vec![];
    for def in &DEFS {
        let env = app.settings.real_env(def.key);
        let stored = store.values.get(def.key).filter(|v| !v.is_empty());
        let source = if env.is_some() {
            "environment"
        } else if stored.is_some() {
            "app"
        } else if store.unreadable.iter().any(|k| k == def.key) {
            "unreadable"
        } else {
            "unset"
        };
        let v = env.or(stored.map(String::as_str)).unwrap_or("");
        let mut m = Map::new();
        m.insert("key".into(), def.key.into());
        m.insert("group".into(), def.group.into());
        m.insert("label".into(), def.label.into());
        m.insert("help".into(), def.help.into());
        m.insert("secret".into(), def.secret.into());
        m.insert("restart".into(), def.restart.into());
        if def.key == "W1GIV_LICENSE_CLASS" {
            let choices: Vec<Value> = LICENSE_CLASSES
                .iter()
                .map(|c| json!({ "value": c.value(), "label": c.label() }))
                .collect();
            m.insert("choices".into(), choices.into());
        }
        m.insert("source".into(), source.into());
        if !v.is_empty() {
            if def.secret {
                if let Some(end) = last_four(v).ok()? {
                    m.insert("hint".into(), format!("…{end}").into());
                }
            } else {
                m.insert("value".into(), v.into());
            }
        }
        list.push(Value::Object(m));
    }
    Some(Reply::json(
        200,
        &json!({ "settings": list, "supervised": supervised(app) }),
    ))
}

fn supervised(app: &AppState) -> bool {
    app.settings.var("W1GIV_SUPERVISED") == Some("1")
}

// ── GET /api/setup ──────────────────────────────────────────────────────────────────────────────────────────────

/// `process.env[key]` of the TypeScript server: the environment, else the stored value, else an empty variable as it is.
fn ts_env(app: &AppState, key: &str) -> Option<String> {
    app.settings
        .get(key)
        .or_else(|| app.settings.var(key).map(String::from))
}

/// The station ids of `QRZ_LOGBOOKS` in the order `Object.keys` gives them: whole numbers first, then as written.
fn logbook_ids(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    for part in text.split(',') {
        let Some((id, key)) = part.split_once('=') else {
            continue;
        };
        let (id, key) = (jsutil::trim(id), jsutil::trim(key));
        if !id.is_empty() && !key.is_empty() && !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
    }
    let index = |s: &str| {
        s.parse::<u32>()
            .ok()
            .filter(|n| n.to_string() == s && *n < u32::MAX)
    };
    ids.sort_by_key(|s| match index(s) {
        Some(n) => (0, n),
        None => (1, 0),
    });
    ids
}

/// A state value: `Some(None)` when there is no row. None when it cannot be read as the text it should be.
fn state(c: &rusqlite::Connection, k: &str) -> Option<Option<String>> {
    c.query_row("SELECT v FROM state WHERE k = ?", [k], |r| {
        r.get::<_, String>(0)
    })
    .optional()
    .ok()
}

fn setup_state(app: &AppState) -> Option<Reply> {
    let stations = app.stations()?;
    let c = app.db.ready()?;
    // a settings file that cannot be read exactly: the TypeScript server's
    store(app)?;
    let cfg = lotw::Cfg::load(app);
    std::fs::create_dir_all(&cfg.tqsl_dir).ok()?;
    let (certs, cert_error) = match lotw::tqsl::list_certificates(&cfg) {
        Ok(l) => (l, None),
        Err(e) => (vec![], Some(e.0)),
    };
    let active: Vec<Value> = certs
        .iter()
        .filter(|x| x.status == "active")
        .map(|x| {
            let mut m = Map::new();
            m.insert("call".into(), x.call.clone().into());
            if let Some(v) = &x.expires {
                m.insert("expires".into(), v.clone().into());
            }
            if let Some(v) = &x.qso_from {
                m.insert("qsoFrom".into(), v.clone().into());
            }
            Value::Object(m)
        })
        .collect();
    let dir = app.data_dir.join("requests");
    let mut requests: Vec<String> = vec![];
    if dir.exists() {
        for e in std::fs::read_dir(&dir).ok()? {
            let name = e.ok()?.file_name().into_string().ok()?;
            if name.ends_with(".tq5") {
                requests.push(name);
            }
        }
    }
    requests.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let (mut agents, mut online) = (0, 0);
    if has_table(&c, "station_agents") {
        let now = lotw::now_ms();
        let mut st = c.prepare("SELECT last_seen FROM station_agents").ok()?;
        let rows = st.query_map([], |r| r.get::<_, Option<String>>(0)).ok()?;
        for seen in rows {
            agents += 1;
            if seen
                .ok()?
                .and_then(|s| w1giv_core::adif::iso_ms(&s))
                .is_some_and(|t| now - t < 120_000)
            {
                online += 1;
            }
        }
    }
    let live: Vec<_> = stations.iter().filter(|s| !s.archive).collect();
    let callsign = live
        .first()
        .copied()
        .or(stations.first())
        .map(|s| s.callsign.clone());
    let user = ts_env(app, "LOTW_USERNAME");
    let set = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.is_empty());
    let trimmed = |k: &str| ts_env(app, k).is_some_and(|v| !jsutil::trim(&v).is_empty());
    let books = logbook_ids(&ts_env(app, "QRZ_LOGBOOKS").unwrap_or_default());
    let xml = set(&ts_env(app, "QRZ_USERNAME"));
    let ack = state(&c, "operator.ack")?;
    let psk = state(&c, "psk.upload")?.as_deref() == Some("on");
    let license = parse_license_class(ts_env(app, "W1GIV_LICENSE_CLASS").as_deref());
    let mut certificate = Map::new();
    certificate.insert("done".into(), (!active.is_empty()).into());
    certificate.insert("active".into(), active.into());
    certificate.insert("requests".into(), requests.into());
    if let Some(e) = cert_error {
        certificate.insert("error".into(), e.into());
    }
    let profile_done = !stations.is_empty();
    let operator_done = set(&ack);
    let steps = json!({
        "profile": { "done": profile_done, "stations": stations.len(), "live": live.len(), "callsign": callsign },
        "lotw": { "done": set(&user) && set(&ts_env(app, "LOTW_PASSWORD")), "username": user },
        "certificate": certificate,
        "qrz": { "done": !books.is_empty() || xml, "books": books, "xml": xml },
        "clublog": { "done": trimmed("CLUBLOG_TOKEN") },
        "hamqth": { "done": trimmed("HAMQTH_API_KEY") || trimmed("HAMQTH_USERNAME") && set(&ts_env(app, "HAMQTH_PASSWORD")) },
        "wrl": { "done": trimmed("WRL_API_KEY") },
        "station": { "done": agents > 0, "agents": agents, "online": online },
        "operator": { "done": operator_done, "at": ack, "licenseClass": license.map(|l| l.value()), "psk": psk },
    });
    Some(Reply::json(
        200,
        &json!({ "needed": !profile_done || !operator_done, "steps": steps, "supervised": supervised(app) }),
    ))
}

// ── GET /api/setup/certificate/request/:file ────────────────────────────────────────────────────────────────────

/// The name has no slash (the path pattern), so it stays inside the folder.
fn request_file(app: &AppState, name: &str) -> Option<Reply> {
    let file = app.data_dir.join("requests").join(name);
    if !file.exists() {
        return Some(Reply::json(404, &json!({ "error": "no such request" })));
    }
    let body = std::fs::read(file).ok()?;
    Some(Reply {
        status: 200,
        headers: vec![
            (
                "content-disposition".into(),
                format!("attachment; filename=\"{name}\""),
            ),
            ("cache-control".into(), "no-store".into()),
        ],
        content_type: "application/octet-stream".into(),
        body,
    })
}

// ── writes ──────────────────────────────────────────────────────────────────────────────────────────────────────

fn reply(status: u16, v: Value) -> Out {
    Out::Reply(Reply::json(status, &v), false)
}

/// The body as `c.body()` and `obj()` give it: an object, or nothing. None: the TypeScript server words the refusal.
fn object(ct: Option<&str>, body: &[u8]) -> Option<Map<String, Value>> {
    let json = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    if !json || body.is_empty() {
        return Some(Map::new());
    }
    match serde_json::from_str::<Value>(&String::from_utf8_lossy(body)).ok()? {
        Value::Object(m) => Some(m),
        _ => Some(Map::new()),
    }
}

/// `String(b.k ?? fallback)`.
fn text_or(b: &Map<String, Value>, k: &str, fallback: Option<String>) -> String {
    match b.get(k) {
        None | Some(Value::Null) => fallback.unwrap_or_default(),
        Some(v) => w1giv_core::log::js_string(v),
    }
}

pub async fn write(
    app: &Arc<AppState>,
    req: &Req,
    ct: Option<String>,
    p12: String,
    body: Vec<u8>,
) -> Out {
    if req.path == "/api/setup/certificate/upload" {
        return upload_certificate(app, &req.query, p12, body).await;
    }
    if req.path == "/api/setup/operator" {
        return operator(app, ct, body).await;
    }
    if app.only && req.path == "/api/settings" {
        return put_settings(app, ct, body).await;
    }
    let Some(b) = object(ct.as_deref(), &body) else {
        return Out::Forward;
    };
    if req.path == "/api/settings/test/lotw" {
        return test_lotw(app, b).await;
    }
    if req.path == "/api/setup/certificate/request" {
        return request_certificate(app, b).await;
    }
    let Some(id) = POSITION.captures(&req.path).and_then(|m| m.get(1)) else {
        return Out::Forward;
    };
    let id = id.as_str().to_string();
    let _held = WRITE_LOCK.lock().await;
    let a = app.clone();
    tokio::task::spawn_blocking(move || position(&a, &id, &b))
        .await
        .unwrap_or_else(|_| reply(500, json!({ "error": "the write stopped" })))
}

/// PUT /api/stations/:id/position (`setPosition`): one row of `state`, which both servers read each time.
fn position(app: &AppState, id: &str, b: &Map<String, Value>) -> Out {
    static GRID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?i-u:[A-R]{2}[0-9]{2}([A-X]{2})?)$").unwrap());
    let bad = |e: String| reply(422, json!({ "error": e }));
    let Some(stations) = app.stations() else {
        return Out::Forward;
    };
    let Some(s) = stations.iter().find(|s| s.id == id) else {
        return bad(format!("no profile {id}"));
    };
    if s.kind != w1giv_core::StationKind::Mobile {
        return bad("only a mobile profile moves; edit the grid of this one instead".into());
    }
    let grid = jsutil::trim(&text_or(b, "grid", None)).to_string();
    if !GRID.is_match(&grid) {
        return bad("grid must be a 4 or 6 character locator".into());
    }
    // `.slice(0, n) || undefined`; a cut through a character is left to the TypeScript server
    let cut = |v: String, n: usize| -> Option<Option<String>> {
        let u: Vec<u16> = v.encode_utf16().collect();
        let s = String::from_utf16(&u[..u.len().min(n)]).ok()?;
        Some((!s.is_empty()).then_some(s))
    };
    let state = jsutil::trim(&text_or(b, "state", None)).to_uppercase();
    let county = jsutil::trim(&text_or(b, "county", None)).to_string();
    let (Some(state), Some(county)) = (cut(state, 2), cut(county, 40)) else {
        return Out::Forward;
    };
    let now = match app.settings.var("W1GIV_FAKE_NOW").filter(|v| !v.is_empty()) {
        Some(t) => match w1giv_core::adif::iso_ms(t) {
            Some(t) => t,
            None => return Out::Forward,
        },
        None => lotw::now_ms(),
    };
    let mut p = Map::new();
    let (head, tail) = grid.split_at(4);
    p.insert(
        "grid".into(),
        format!("{}{}", head.to_uppercase(), tail.to_lowercase()).into(),
    );
    if let Some(v) = state {
        p.insert("state".into(), v.into());
    }
    if let Some(v) = county {
        p.insert("county".into(), v.into());
    }
    p.insert("at".into(), w1giv_core::log::iso_from_ms(now).into());
    let source = if b.get("source").and_then(Value::as_str) == Some("gps") {
        "gps"
    } else {
        "typed"
    };
    p.insert("source".into(), source.into());
    let p = Value::Object(p);
    let Some(c) = app.db.open_write() else {
        return Out::Forward;
    };
    let Ok(text) = jsutil::to_json(&p) else {
        return Out::Forward;
    };
    let done = c.execute(
        "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        rusqlite::params![format!("station.{id}.position"), text],
    );
    match done {
        Ok(_) => reply(200, p),
        Err(e) if e.to_string().contains("locked") => reply(503, json!({ "error": BUSY })),
        Err(e) => reply(500, json!({ "error": e.to_string() })),
    }
}

/// POST /api/settings/test/lotw: only the login is checked (QSLs from tomorrow on: none).
async fn test_lotw(app: &Arc<AppState>, b: Map<String, Value>) -> Out {
    let username = text_or(&b, "username", ts_env(app, "LOTW_USERNAME"));
    let password = text_or(&b, "password", ts_env(app, "LOTW_PASSWORD"));
    if username.is_empty() || password.is_empty() {
        return reply(
            422,
            json!({ "error": "give the LoTW username and password" }),
        );
    }
    let base = lotw::Cfg::load(app).base_url;
    let done = tokio::task::spawn_blocking(move || {
        let tomorrow = w1giv_core::log::iso_from_ms(lotw::now_ms() + 86_400_000);
        let c = report::Creds {
            username: &username,
            password: &password,
            base_url: &base,
        };
        report::fetch_report(&c, "qsls", Some(&tomorrow[..10])).map(|_| ())
    })
    .await;
    match done {
        Ok(Ok(())) => reply(200, json!({ "ok": true })),
        Ok(Err(e)) => {
            let why = if e.0 == "LoTW rejected the username/password" {
                "LoTW refused that username and password".to_string()
            } else {
                format!("LoTW could not be reached: {}", e.0)
            };
            reply(200, json!({ "ok": false, "error": why }))
        }
        Err(_) => reply(500, json!({ "error": "the check stopped" })),
    }
}

// ── the operator warning ────────────────────────────────────────────────────────────────────────────────────────

/// POST /api/setup/operator: the warning accepted, the license class, PSK Reporter on or off. A class that differs
/// from the one set has to be written to `settings.json`, which is the TypeScript server's.
async fn operator(app: &Arc<AppState>, ct: Option<String>, body: Vec<u8>) -> Out {
    write_in(app, move |cx| {
        let b = body_object(ct.as_deref(), &body)?;
        let refuse = |e: &str| Ok(Reply::json(422, &json!({ "error": e })));
        if b.get("ack") != Some(&Value::Bool(true)) {
            return refuse("Tick that you have read it and are the control operator.");
        }
        if let Some(v) = b.get("licenseClass") {
            let v = match v {
                Value::Null => String::new(),
                v => w1giv_core::log::js_string(v),
            };
            if !v.is_empty() && parse_license_class(Some(&v)).is_none() {
                return refuse("Choose a license class from the list.");
            }
            if cx.app.settings.real_env("W1GIV_LICENSE_CLASS").is_some() {
                return refuse(
                    "Control operator license class is set by the server's environment (W1GIV_LICENSE_CLASS); change it there",
                );
            }
            // alone, the class is written here, before the acceptance it goes with
            if cx.app.only {
                let v = Some(v).filter(|v| !v.is_empty());
                if let Err(e) = settings_write::set(cx.app, &[("W1GIV_LICENSE_CLASS".into(), v)]) {
                    return refuse(e.words());
                }
            } else {
                // the file as it is now, not what an earlier reading of it held
                let now = store(cx.app)
                    .ok_or(Stop::Forward)?
                    .values
                    .remove("W1GIV_LICENSE_CLASS");
                if now.unwrap_or_default() != jsutil::trim(&v) {
                    return Err(Stop::Forward);
                }
            }
        }
        if let Some(Value::Bool(on)) = b.get("psk") {
            cx.log
                .set_state("psk.upload", if *on { "on" } else { "off" })?;
        }
        cx.log
            .set_state("operator.ack", &w1giv_core::log::iso_from_ms(lotw::now_ms()))?;
        Ok(ok(json!({ "ok": true })))
    })
    .await
}

// ── PUT /api/settings, when this server runs alone ──────────────────────────────────────────────────────────────

/// The body as `c.body()` and `obj()` of `setup.ts` give it: an object, else nothing; bad JSON is 400.
fn put_body(ct: Option<&str>, body: &[u8]) -> Result<Map<String, Value>, Out> {
    let json_type = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    if !json_type || body.is_empty() {
        return Ok(Map::new());
    }
    match jsutil::from_js::<Value>(&String::from_utf8_lossy(body)) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Ok(Map::new()),
        Err(_) => Err(reply(400, json!({ "error": "send JSON" }))),
    }
}

async fn put_settings(app: &Arc<AppState>, ct: Option<String>, body: Vec<u8>) -> Out {
    let b = match put_body(ct.as_deref(), &body) {
        Ok(b) => b,
        Err(out) => return out,
    };
    let a = app.clone();
    tokio::task::spawn_blocking(move || put_changes(&a, b))
        .await
        .unwrap_or_else(|_| reply(500, json!({ "error": "the write stopped" })))
}

fn put_changes(app: &AppState, mut b: Map<String, Value>) -> Out {
    // the confirmation of the Settings page that a lost secret.key is to be replaced
    let new_key = b.remove("newSecretKey") == Some(Value::Bool(true));
    static ONE_BOOK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^QRZ_LOGBOOK:(.+)$").unwrap());
    static BOOK_KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{4,64}$").unwrap());
    let mut changes: Vec<(String, Option<String>)> = vec![];
    let mut books: Option<Vec<(String, String)>> = None;
    for (k, v) in &b {
        let text = (!v.is_null()).then(|| w1giv_core::log::js_string(v));
        let Some(id) = ONE_BOOK.captures(k).map(|m| m[1].to_string()) else {
            changes.push((k.clone(), text));
            continue;
        };
        let Some(stations) = app.stations() else {
            return refused("stations.yaml cannot be read".into());
        };
        if !stations.iter().any(|s| s.id == id) {
            return refused(format!("no station profile {id}"));
        }
        let key = jsutil::trim(text.as_deref().unwrap_or("")).to_string();
        if !key.is_empty() && !BOOK_KEY.is_match(&key) {
            return refused("a QRZ Logbook API key is letters, digits and dashes".into());
        }
        let books = books.get_or_insert_with(|| {
            let now = ts_env(app, "QRZ_LOGBOOKS").unwrap_or_default();
            let keys = w1giv_core::config::parse_qrz_logbooks(Some(&now));
            logbook_ids(&now)
                .into_iter()
                .filter_map(|id| Some((id.clone(), keys.get(&id)?.clone())))
                .collect()
        });
        match books.iter().position(|(x, _)| *x == id) {
            Some(i) if key.is_empty() => {
                books.remove(i);
            }
            Some(i) => books[i].1 = key,
            None if !key.is_empty() => books.push((id, key)),
            None => {}
        }
    }
    if let Some(books) = books {
        let text: Vec<String> = books.iter().map(|(i, k)| format!("{i}={k}")).collect();
        changes.retain(|(k, _)| k != "QRZ_LOGBOOKS");
        changes.push((
            "QRZ_LOGBOOKS".into(),
            Some(text.join(",")).filter(|t| !t.is_empty()),
        ));
    }
    let set = settings_write::set_with(app, &changes, new_key);
    // who may talk to the WSJT-X link holds from this answer on, not from the hub's next look
    if let Some(h) = app.radio.hub() {
        h.settings_saved();
    }
    let changed = match set {
        Ok(c) => c,
        Err(settings_write::SetError::Lost(e)) => return lost(e),
        Err(settings_write::SetError::Refused(e)) => return refused(e),
        Err(settings_write::SetError::Failed(e)) => return reply(500, json!({ "error": e })),
    };
    let restart: Vec<&str> = DEFS
        .iter()
        .filter(|d| d.restart && changed.iter().any(|c| c == d.key))
        .map(|d| d.key)
        .collect();
    let list = settings(app).and_then(|r| serde_json::from_slice::<Value>(&r.body).ok());
    let Some(list) = list else {
        return reply(
            500,
            json!({ "error": "saved; the settings cannot be shown" }),
        );
    };
    reply(
        200,
        json!({ "changed": changed, "restart": restart, "settings": list["settings"] }),
    )
}

// ── the certificate ─────────────────────────────────────────────────────────────────────────────────────────────

/// `realDay`: YYYY-MM-DD and a day there is.
fn real_day(s: &str) -> bool {
    w1giv_core::nets::is_date(s) && {
        let n = |a: usize, b: usize| s[a..b].parse::<u32>().unwrap_or(0);
        chrono::NaiveDate::from_ymd_opt(n(0, 4) as i32, n(5, 7), n(8, 10)).is_some()
    }
}

fn have(v: &Option<String>) -> bool {
    v.as_deref().is_some_and(|v| !v.is_empty())
}

/// The passphrases an upload makes or keeps, as `uploadCertificate` of `setup.ts` does. An answer: stop there.
fn passphrases(app: &AppState, p12: bool, pass: &str, cfg: &lotw::Cfg) -> Option<Out> {
    use settings_write::SetError;
    let failed = |e: SetError| match e {
        SetError::Lost(e) => lost(e),
        e => reply(500, json!({ "error": e.words() })),
    };
    let needed = || refused("set TQSL_KEY_PASSWORD in the server environment first".into());
    if p12 {
        if pass.is_empty() {
            return None;
        }
        // the typed one is saved only once it has opened the file
        match settings_write::ensure_passphrase(app, "TQSL_KEY_PASSWORD") {
            Ok(_) => None,
            Err(SetError::Refused(_)) => Some(needed()),
            Err(e) => Some(failed(e)),
        }
    } else {
        // without a key passphrase the .tq6 is refused below
        if !have(&cfg.key_password) {
            return None;
        }
        match settings_write::ensure_passphrase(app, "P12_PASSWORD") {
            Ok(_) | Err(SetError::Refused(_) | SetError::Lost(_)) => None,
            Err(e) => Some(failed(e)),
        }
    }
}

/// What is sealed cannot be opened: the page may ask to make a new key.
fn lost(e: String) -> Out {
    reply(422, json!({ "error": e, "secretKeyLost": true }))
}

fn refused(e: String) -> Out {
    reply(422, json!({ "error": e }))
}

/// POST /api/setup/certificate/request: a .tq5 made here by the helper. Without a key passphrase the TypeScript
/// server makes and keeps one, so the request is its to do.
async fn request_certificate(app: &Arc<AppState>, b: Map<String, Value>) -> Out {
    let Some(stations) = app.stations() else {
        return Out::Forward;
    };
    let home = stations.iter().find(|s| !s.archive).or(stations.first());
    let call = jsutil::trim(&text_or(&b, "call", home.map(|s| s.callsign.clone()))).to_uppercase();
    static CALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Z0-9]{3,}(/[A-Z0-9]{1,4})?$").unwrap());
    if !CALL.is_match(&call) {
        return refused("give the callsign the certificate is for".into());
    }
    let t = |k: &str| jsutil::trim(&text_or(&b, k, None)).to_string();
    let (name, addr1, addr2, city, state) =
        (t("name"), t("addr1"), t("addr2"), t("city"), t("state"));
    let (zip, email) = (t("zip"), t("email"));
    let country = Some(t("country")).filter(|c| !c.is_empty());
    let country = country.unwrap_or_else(|| "USA".into());
    let dxcc = match b.get("dxcc") {
        None | Some(Value::Null) => home.map_or(291.0, |s| s.dxcc.0),
        Some(Value::Bool(x)) => f64::from(u8::from(*x)),
        Some(v) => jsutil::number(&w1giv_core::log::js_string(v)),
    };
    let (not_before, not_after) = (t("notBefore"), t("notAfter"));
    for (k, v) in [
        ("name", &name),
        ("addr1", &addr1),
        ("city", &city),
        ("zip", &zip),
        ("email", &email),
        ("notBefore", &not_before),
    ] {
        if v.is_empty() {
            return refused(format!("{k} is needed for the request"));
        }
    }
    let fields = [
        &call,
        &name,
        &addr1,
        &addr2,
        &city,
        &state,
        &zip,
        &country,
        &email,
        &not_before,
        &not_after,
    ];
    if fields.iter().any(|v| v.contains(['\r', '\n'])) {
        return refused("one line per field".into());
    }
    if !real_day(&not_before) || !not_after.is_empty() && !real_day(&not_after) {
        return refused("dates are YYYY-MM-DD".into());
    }
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
        // `\S` of JavaScript: its white space counts U+FEFF and not U+0085, unlike the one here
        const S: &str = r"[^\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";
        Regex::new(&format!(r"^{S}+@{S}+\.{S}+$")).unwrap()
    });
    if !EMAIL.is_match(&email) {
        return refused("the email address LoTW will write to".into());
    }
    if !(dxcc.fract() == 0.0 && (1.0..=600.0).contains(&dxcc)) {
        return refused("dxcc is an entity number (291 is the USA)".into());
    }
    let mut cfg = lotw::Cfg::load(app);
    if app.only && !have(&cfg.key_password) {
        match settings_write::ensure_passphrase(app, "TQSL_KEY_PASSWORD") {
            Ok(p) => cfg.key_password = Some(p),
            Err(settings_write::SetError::Refused(_)) => {
                return refused("set TQSL_KEY_PASSWORD in the server environment first".into());
            }
            Err(settings_write::SetError::Lost(e)) => return lost(e),
            Err(e) => return reply(500, json!({ "error": e.words() })),
        }
    }
    let Some(pass) = cfg.key_password.clone().filter(|p| !p.is_empty()) else {
        return Out::Forward;
    };
    // a NUL cannot go into the helper's environment
    if fields.iter().any(|v| v.contains('\0')) {
        if app.only {
            return refused("one line per field".into());
        }
        return Out::Forward;
    }
    let dir = app.data_dir.join("requests");
    let file = format!(
        "{}-{}.tq5",
        call.replace('/', "_"),
        &w1giv_core::log::iso_from_ms(lotw::now_ms())[..10]
    );
    let out = dir.join(&file);
    let dxcc = format!("{}", dxcc as i64);
    tokio::task::spawn_blocking(move || {
        if std::fs::create_dir_all(&dir).is_err() || std::fs::create_dir_all(&cfg.tqsl_dir).is_err()
        {
            return Out::Forward;
        }
        let env = lotw::tqsl::tqsl_env(
            &cfg,
            &[
                ("CRQ_CALL", &call),
                ("CRQ_NAME", &name),
                ("CRQ_ADDR1", &addr1),
                ("CRQ_ADDR2", &addr2),
                ("CRQ_CITY", &city),
                ("CRQ_STATE", &state),
                ("CRQ_ZIP", &zip),
                ("CRQ_COUNTRY", &country),
                ("CRQ_EMAIL", &email),
                ("CRQ_DXCC", &dxcc),
                ("CRQ_NOT_BEFORE", &not_before),
                ("CRQ_NOT_AFTER", &not_after),
                ("TQSL_KEY_PASSWORD", &pass),
            ],
        );
        let args = ["request".to_string(), out.to_string_lossy().into_owned()];
        let timeout = std::time::Duration::from_secs(600);
        match lotw::tqsl::run(&cfg.helper, &args, &env, timeout) {
            Err(e) => reply(500, json!({ "error": e.0 })),
            Ok(r) if r.code != 0 => {
                let said = if r.stderr.is_empty() {
                    &r.stdout
                } else {
                    &r.stderr
                };
                let said = lotw::tail(jsutil::trim(said), 500);
                reply(
                    500,
                    json!({ "error": format!("the request could not be made: {said}") }),
                )
            }
            Ok(_) => reply(
                200,
                json!({ "file": file, "download": format!("/api/setup/certificate/request/{file}") }),
            ),
        }
    })
    .await
    .unwrap_or_else(|_| reply(500, json!({ "error": "the request stopped" })))
}

/// The upload written into the inbox, under a name of its own: a different file already there keeps its name and this
/// one gets -2, -3, ... The name it got.
fn put(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::io::Result<String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir)?;
    let mut target = name.to_string();
    let dot = name.rfind('.').unwrap_or(name.len());
    let mut i = 2;
    while dir.join(&target).exists() && std::fs::read(dir.join(&target))? != bytes {
        target = format!("{}-{i}{}", &name[..dot], &name[dot..]);
        i += 1;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(dir.join(&target))?
        .write_all(bytes)?;
    Ok(target)
}

/// POST /api/setup/certificate/upload: a .tq6 from ARRL or a .p12 backup put in the inbox and installed. When a
/// passphrase has to be made or kept, the TypeScript server does it.
async fn upload_certificate(
    app: &Arc<AppState>,
    query: &[(String, String)],
    pass: String,
    bytes: Vec<u8>,
) -> Out {
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^A-Za-z0-9_.-]").unwrap());
    let name = crate::db::query_get(query, "name").unwrap_or_default();
    // one `_` for each UTF-16 unit, then the first 80
    let name: String = UNSAFE
        .replace_all(&name, |c: &regex::Captures| {
            "_".repeat(c[0].encode_utf16().count())
        })
        .chars()
        .take(80)
        .collect();
    let lower = name.to_ascii_lowercase();
    let p12 = lower.ends_with(".p12");
    if !p12 && !lower.ends_with(".tq6") {
        return refused("send a .tq6 (from ARRL) or a .p12 (a certificate backup)".into());
    }
    // past the limit the TypeScript server words the refusal; alone, its words are these
    if bytes.len() > 256 * 1024 {
        if app.only {
            return reply(413, json!({ "error": "body too large" }));
        }
        return Out::Forward;
    }
    if bytes.is_empty() {
        return refused("the file is empty".into());
    }
    let mut cfg = lotw::Cfg::load(app);
    if app.only {
        if let Some(out) = passphrases(app, p12, &pass, &cfg) {
            return out;
        }
        cfg = lotw::Cfg::load(app);
    }
    if p12 {
        if pass.is_empty() {
            return refused("a .p12 needs the passphrase it was saved with".into());
        }
        // alone, the key passphrase was made or kept above
        if !app.only && cfg.p12_password.as_deref() != Some(pass.as_str())
            || !have(&cfg.key_password)
        {
            return Out::Forward;
        }
    } else {
        if !have(&cfg.key_password) {
            return refused(
                "this .tq6 answers a request made with a key passphrase this server does not have: set TQSL_KEY_PASSWORD"
                    .into(),
            );
        }
        if !app.only && !have(&cfg.p12_password) {
            return Out::Forward;
        }
    }
    let a = app.clone();
    let typed = p12.then_some(pass);
    let done = tokio::task::spawn_blocking(move || -> Result<(bool, String), String> {
        let dir = a.data_dir.join("inbox");
        let (target, results) = crate::lotw::schedule::install_now(&a, typed.clone(), || {
            put(&dir, &name, &bytes).map_err(|e| e.to_string())
        })?;
        // it opened the file: now it is the one to keep
        let mut not_saved = String::new();
        if a.only
            && let Some(pass) = typed
            && results.iter().any(|r| r.ok && r.file == target)
            && cfg.p12_password.as_deref() != Some(pass.as_str())
        {
            match settings_write::set(&a, &[("P12_PASSWORD".into(), Some(pass))]) {
                Ok(_) | Err(settings_write::SetError::Refused(_)) => {}
                Err(e) => {
                    not_saved = format!("; the passphrase could not be saved: {}", e.words());
                }
            }
        }
        let mine = results
            .iter()
            .find(|r| r.file == target)
            .or_else(|| results.last());
        Ok((
            mine.is_some_and(|r| r.ok),
            mine.map_or_else(
                || "this file was installed before".into(),
                |r| r.detail.clone(),
            ) + &not_saved,
        ))
    })
    .await;
    let (installed, detail) = match done {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => return reply(500, json!({ "error": e })),
        Err(_) => return reply(500, json!({ "error": "the upload stopped" })),
    };
    if installed {
        crate::lotw::schedule::sync_after_certificate(app);
    }
    let certificates = match super::status::certificates(app).await {
        Some(Ok(list)) => list,
        _ => json!([]),
    };
    reply(
        200,
        json!({ "installed": installed, "detail": detail, "certificates": certificates }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logbook_ids_come_as_object_keys_do() {
        assert_eq!(
            logbook_ids("home=a, 10=b,2=c,home=d,=x,bare,07=e"),
            ["2", "10", "home", "07"]
        );
    }

    #[test]
    fn the_hint_never_cuts_a_character_in_half() {
        assert_eq!(last_four("abcdefgh"), Ok(Some("efgh".into())));
        assert_eq!(last_four("abcdefg"), Ok(None));
        assert_eq!(last_four("xxxx🎉abc"), Err(()));
        assert_eq!(last_four("xxxx🎉ab"), Ok(Some("🎉ab".into())));
    }

    #[test]
    fn request_paths_cannot_leave_the_folder() {
        for p in [
            "/api/setup/certificate/request/../x.tq5",
            "/api/setup/certificate/request/a/b.tq5",
            "/api/setup/certificate/request/x.p12",
            "/api/setup/certificate/request/x.tq5/",
        ] {
            assert!(!is_path(p), "{p}");
        }
        assert!(is_path(
            "/api/setup/certificate/request/N0CALL-2025-06-14.tq5"
        ));
    }
}
