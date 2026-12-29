//! HamQTH sync (`src/hamqth/client.ts`, `record.ts`, `sync.ts`): every QSO of every station profile goes to the HamQTH
//! log of the profile's callsign, with the nightly run or by hand. A few changes go one at a time (POST, PUT, DELETE);
//! many go as one file that REPLACES the log there, only for a log W1GIV itself filled.

use super::common::{
    LogRow, MASS_DELETE, Res, Svc, gap, log_rows, now_iso, off_reason, redact as redact_with,
    retry_after_s, send, sleep, slice, user_agent,
};
use crate::db::QsoRow;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use w1giv_core::adif::AdifRecord;
use w1giv_core::config::Station;
use w1giv_core::log::js_string;
use w1giv_core::qso::upload_problem;
use w1giv_core::records::{Row, hamqth_fields, hamqth_hash_of, hamqth_key, qrz_adif};

/// Changes sent one at a time; more go as one file.
pub const WHOLE_AT: usize = 200;
/// QSOs sent one at a time in a run when the log there may not be replaced.
pub const CAP: usize = 1000;
pub const GAP_MS: u64 = 1000;
/// QSOs asked about in the other stations' logs per nightly run.
pub const CHECKS: usize = 300;
pub const RECHECK_DAYS: i64 = 30;
const IMPORT_MS: i64 = 10 * 60_000;

#[derive(Clone)]
pub enum Login {
    Key(String),
    Password(String, String),
}

impl Login {
    fn text(&self) -> String {
        match self {
            Login::Key(k) => k.clone(),
            Login::Password(u, p) => format!("{u}\0{p}"),
        }
    }

    fn key(&self) -> Option<&str> {
        match self {
            Login::Key(k) => Some(k),
            _ => None,
        }
    }

    fn password(&self) -> Option<&str> {
        match self {
            Login::Password(_, p) => Some(p),
            _ => None,
        }
    }

    /// `loginId`: tells a refused login from another one without keeping it.
    pub fn id(&self) -> String {
        let user = match self {
            Login::Password(u, _) => u.to_uppercase(),
            _ => String::new(),
        };
        let mut out = [0u8; 16];
        let params = scrypt::Params::new(14, 8, 1, 16).expect("scrypt parameters");
        let salt = format!("w1giv hamqth {user}");
        if scrypt::scrypt(self.text().as_bytes(), salt.as_bytes(), &params, &mut out).is_err() {
            return String::new();
        }
        out.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A `HamqthError`.
pub struct HErr {
    pub msg: String,
    pub status: u16,
    pub retry_after_s: Option<i64>,
}

impl HErr {
    fn plain(m: String) -> HErr {
        HErr {
            msg: m,
            status: 0,
            retry_after_s: None,
        }
    }
}

impl From<String> for HErr {
    fn from(m: String) -> HErr {
        HErr::plain(m)
    }
}

/// Tokens by login, for the hour they are good. Memory only.
static TOKENS: LazyLock<Mutex<HashMap<String, (String, i64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn api(svc: &Svc) -> String {
    svc.app
        .settings
        .var("HAMQTH_API_URL")
        .filter(|v| !v.is_empty())
        .unwrap_or("https://www.hamqth.com/api/v2")
        .to_string()
}

pub enum Body {
    None,
    Json(Value),
    /// The callsign and the gzipped ADIF of a whole log.
    File(String, Vec<u8>),
}

pub struct Api<'a, 'b> {
    svc: &'a Svc<'b>,
    login: Login,
}

impl Api<'_, '_> {
    pub fn redact(&self, s: &str) -> String {
        let cached = TOKENS
            .lock()
            .ok()
            .and_then(|t| t.get(&self.login.text()).map(|x| x.0.clone()));
        let secrets = [
            self.login.key().map(String::from),
            self.login.password().map(String::from),
            cached,
        ];
        secrets
            .into_iter()
            .flatten()
            .filter(|x| !x.is_empty())
            .fold(s.to_string(), |a, x| redact_with(&a, &x, "[secret]"))
    }

    /// `auth: false` for the endpoints that need none. A 204 answers null.
    pub fn request(
        &self,
        method: &str,
        path: &str,
        body: &Body,
        auth: bool,
    ) -> Result<Value, HErr> {
        if !auth {
            return self.send(method, path, body, None);
        }
        if let Some(k) = self.login.key() {
            return self.send(method, path, body, Some(k));
        }
        let had = self.cached();
        let token = match &had {
            Some(t) => t.clone(),
            None => self.new_token()?,
        };
        match self.send(method, path, body, Some(&token)) {
            Err(e) if e.status == 401 && had.is_some() => {
                let t = self.new_token()?;
                self.send(method, path, body, Some(&t))
            }
            r => r,
        }
    }

    fn cached(&self) -> Option<String> {
        let t = TOKENS.lock().ok()?;
        let (tok, until) = t.get(&self.login.text())?;
        (*until > super::common::clock()).then(|| tok.clone())
    }

    fn new_token(&self) -> Result<String, HErr> {
        let user = match &self.login {
            Login::Password(u, _) => json!(u),
            _ => Value::Null,
        };
        let pass = match &self.login {
            Login::Password(_, p) => json!(p),
            _ => Value::Null,
        };
        let r = self.send(
            "POST",
            "/login",
            &Body::Json(json!({ "callsign": user, "password": pass })),
            None,
        )?;
        let Some(token) = r
            .get("token")
            .filter(|t| super::common::truthy(t))
            .map(js_string)
        else {
            return Err(HErr::plain(
                "HamQTH answered the login without a token".into(),
            ));
        };
        // a few minutes early, so a token does not run out in the middle of a run
        let expires = r.get("expiresIn").and_then(Value::as_f64).unwrap_or(3600.0);
        let until = super::common::clock() + ((expires - 300.0).max(60.0) * 1000.0) as i64;
        if let Ok(mut t) = TOKENS.lock() {
            t.insert(self.login.text(), (token.clone(), until));
        }
        Ok(token)
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        body: &Body,
        bearer: Option<&str>,
    ) -> Result<Value, HErr> {
        // logging in changes nothing there
        if method != "GET" && path != "/login" {
            self.svc.own("hamqth").map_err(HErr::plain)?;
        }
        let url = format!("{}{path}", api(self.svc));
        let ua = user_agent(self.svc.app);
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let timeout = if matches!(body, Body::File(..)) {
            180
        } else {
            60
        };
        let r = send(Duration::from_secs(timeout), |c| {
            let mut b = c
                .request(m, url)
                .header("User-Agent", ua)
                .header("Accept", "application/json");
            if let Some(t) = bearer {
                b = b.header("Authorization", format!("Bearer {t}"));
            }
            match body {
                Body::None => b,
                Body::Json(v) => b
                    .header("Content-Type", "application/json")
                    .body(w1giv_core::jsutil::to_json(v).unwrap_or_default()),
                Body::File(call, gz) => b.multipart(
                    reqwest::blocking::multipart::Form::new()
                        .text("callsign", call.clone())
                        .part(
                            "file",
                            reqwest::blocking::multipart::Part::bytes(gz.clone())
                                .file_name("w1giv.adi.gz")
                                .mime_str("application/gzip")
                                .expect("a media type"),
                        ),
                ),
            }
        })
        .map_err(|e| HErr::plain(format!("HamQTH did not answer: {}", self.redact(&e))))?;
        let json: Option<Value> = if r.text.is_empty() {
            None
        } else {
            crate::db::js_value(&r.text)
        };
        if !r.ok() {
            let pick = |k: &str| {
                json.as_ref()
                    .and_then(|j| j.get(k))
                    .filter(|v| !v.is_null())
                    .map(js_string)
            };
            let what = pick("detail").or_else(|| pick("title"));
            let msg = match r.status {
                401 => format!(
                    "HamQTH refused the {}",
                    if self.login.key().is_some() {
                        "API key"
                    } else {
                        "login"
                    }
                ),
                429 => "HamQTH's request limit was reached".to_string(),
                s => format!("HamQTH answered HTTP {s}"),
            };
            let full = format!(
                "{msg}{}",
                what.filter(|w| super::common::truthy(&json!(w)))
                    .map(|w| format!(": {w}"))
                    .unwrap_or_default()
            );
            return Err(HErr {
                msg: slice(&self.redact(&full), 400),
                status: r.status,
                retry_after_s: retry_after_s(&r),
            });
        }
        match json {
            Some(v) => Ok(v),
            None if r.status == 204 => Ok(Value::Null),
            None => Err(HErr::plain(format!(
                "HamQTH answered HTTP {} without JSON",
                r.status
            ))),
        }
    }
}

pub struct RunOpts {
    pub retry_errors: bool,
    pub allow_deletes: bool,
    pub replace: bool,
    pub manual: bool,
    pub checks: Option<usize>,
    pub whole_at: Option<usize>,
    pub gap_ms: Option<u64>,
}

#[derive(Clone)]
struct Prev {
    qso_id: i64,
    call: String,
    key: Option<String>,
    status: String,
    uploaded_at: Option<String>,
    matched_at: Option<String>,
    checked_at: Option<String>,
    hash: String,
}

#[derive(Clone)]
struct Item {
    id: i64,
    call: String,
    rec: AdifRecord,
    key: String,
    hash: String,
    prev: Option<Prev>,
}

impl Item {
    fn is_current(&self) -> bool {
        self.prev
            .as_ref()
            .is_some_and(|p| p.hash == self.hash && p.call == self.call)
    }
}

struct Plan {
    send: Vec<Item>,
    problems: Vec<(Item, String)>,
    gone: Vec<Prev>,
    /// Callsigns whose log there holds a contact that cannot be read here: that log is never replaced by a file,
    /// which would leave the contact out of it.
    damaged: std::collections::HashSet<String>,
    current: Vec<Item>,
}

fn prev_all(c: &rusqlite::Connection) -> Vec<Prev> {
    let Ok(mut st) = c.prepare("SELECT * FROM hamqth_qsos") else {
        return vec![];
    };
    let Ok(rows) = st.query_map([], |r| {
        let t = |n: &str| r.get_ref(n).map(crate::db::text).ok().flatten();
        Ok(Prev {
            qso_id: r.get("qso_id")?,
            call: t("call").unwrap_or_default(),
            key: t("key"),
            hash: t("hash").unwrap_or_default(),
            status: t("status").unwrap_or_default(),
            uploaded_at: t("uploaded_at"),
            matched_at: t("matched_at"),
            checked_at: t("checked_at"),
        })
    }) else {
        return vec![];
    };
    rows.filter_map(Result::ok).collect()
}

fn row_of(r: &QsoRow) -> Row<'_> {
    Row {
        fields: &r.fields,
        defaults: &r.defaults,
        band: &r.band,
        mode: &r.mode,
        call: &r.call,
    }
}

fn item(stations: &[Station], f: &LogRow, prev: Option<Prev>) -> Res<Item> {
    let r = &f.row;
    let st = stations
        .iter()
        .find(|s| s.id == r.station)
        .expect("a station of the profile");
    let rec = hamqth_fields(
        &row_of(r),
        r.lotw_qsl,
        r.lotw_qsl_date.as_deref(),
        &st.callsign,
        f.card.as_ref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(Item {
        id: r.id,
        call: st.callsign.to_uppercase(),
        key: hamqth_key(&rec),
        hash: hamqth_hash_of(
            &row_of(r),
            r.lotw_qsl,
            r.lotw_qsl_date.as_deref(),
            &st.callsign,
            f.card.as_ref(),
        )
        .map_err(|e| e.to_string())?,
        rec,
        prev,
    })
}

fn plan(svc: &Svc, retry_errors: bool) -> Res<Plan> {
    let mut prev: indexmap::IndexMap<i64, Prev> =
        prev_all(svc.c).into_iter().map(|p| (p.qso_id, p)).collect();
    let mut out = Plan {
        send: vec![],
        problems: vec![],
        gone: vec![],
        damaged: Default::default(),
        current: vec![],
    };
    let now = crate::lotw::now_ms();
    for f in log_rows(svc.c, None).map_err(|e| e.to_string())? {
        let r = &f.row;
        // damaged: left out, and never taken for one that was deleted
        if !r.readable() {
            if let Some(p) = prev.shift_remove(&r.id) {
                out.damaged.insert(p.call);
            }
            continue;
        }
        if off_reason(&svc.stations, r).is_some() {
            continue;
        }
        let p = prev.shift_remove(&r.id);
        let it = item(&svc.stations, &f, p.clone())?;
        if let Some(bad) = upload_problem(&r.full_fields(), now) {
            if !(it.is_current() && p.as_ref().is_some_and(|p| p.status == "error")) {
                out.problems.push((it, bad));
            }
            continue;
        }
        if it.is_current() && (p.as_ref().is_some_and(|p| p.status == "uploaded") || !retry_errors)
        {
            out.current.push(it);
        } else {
            out.send.push(it);
        }
    }
    out.gone = prev.into_values().collect();
    Ok(out)
}

fn is_refused(svc: &Svc, l: &Login) -> bool {
    svc.get_state("hamqth.refused")
        .filter(|v| !v.is_empty())
        .is_some_and(|was| was == l.id())
}

/// `hamqthSync`. Err is what the TypeScript throws.
pub fn hamqth_sync(svc: &Svc, opts: &RunOpts) -> Res<Value> {
    let Some(login) = svc.hamqth_login() else {
        return Err(
            "HamQTH is not linked: set HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD"
                .into(),
        );
    };
    if let Some(h) = svc.get_state("hamqth.hold_until").filter(|h| !h.is_empty())
        && w1giv_core::adif::iso_ms(&h).is_some_and(|t| t > super::common::clock())
    {
        return Err(format!(
            "HamQTH asked to wait: waiting until {} UTC",
            h.chars().skip(11).take(5).collect::<String>()
        ));
    }
    if !opts.manual && is_refused(svc, &login) {
        return Err(
            "HamQTH refused the login earlier: correct it, or sync by hand to try it again".into(),
        );
    }
    if let Some(none) = svc.no_stations() {
        return Err(none);
    }
    if !svc.log().try_lock("hamqth", 120).map_err(|e| e.message())? {
        return Err("another HamQTH sync is running (lock in the state table)".into());
    }
    let lock = crate::locks::Guard::new(svc.c, "hamqth");
    let r = run(svc, &login, opts);
    drop(lock);
    Ok(r)
}

type Obj = Map<String, Value>;

fn n(o: &Obj, k: &str) -> i64 {
    o.get(k).and_then(Value::as_i64).unwrap_or(0)
}

fn add(o: &mut Obj, k: &str, d: i64) {
    let v = n(o, k) + d;
    o.insert(k.into(), json!(v));
}

fn key_from(s: &str) -> Value {
    let mut p = s.split('|');
    let mut g = || p.next().unwrap_or("").to_string();
    json!({ "call": g(), "qso_date": g(), "time_on": g(), "band": g(), "mode": g() })
}

fn as_json(f: &AdifRecord) -> Value {
    Value::Object(
        f.iter()
            .map(|(k, v)| (k.to_lowercase(), Value::String(v.clone())))
            .collect(),
    )
}

struct Runner<'a, 'b> {
    svc: &'a Svc<'b>,
    api: Api<'a, 'b>,
    gap: u64,
    requests: u32,
    res: Obj,
    reasons: indexmap::IndexMap<String, i64>,
}

impl Runner<'_, '_> {
    fn call(&mut self, method: &str, path: &str, body: &Body, auth: bool) -> Result<Value, HErr> {
        if self.requests > 0 {
            sleep(self.gap);
        }
        self.requests += 1;
        self.api.request(method, path, body, auth)
    }

    /// The request, or the HTTP status when it is one of these (an answer about this QSO, not a failure of the run).
    fn ask(
        &mut self,
        statuses: &[u16],
        method: &str,
        path: &str,
        body: &Body,
    ) -> Result<(u16, String), HErr> {
        match self.call(method, path, body, true) {
            Ok(_) => Ok((200, String::new())),
            Err(e) if statuses.contains(&e.status) => {
                let why = e
                    .msg
                    .strip_prefix(&format!("HamQTH answered HTTP {}: ", e.status))
                    .unwrap_or(&e.msg)
                    .to_string();
                Ok((e.status, why))
            }
            Err(e) => Err(e),
        }
    }

    fn save(&mut self, it: &Item, key: Option<&str>, error: Option<&str>) {
        // another call, date, time, band or mode: what the other log was asked no longer holds
        let same = it
            .prev
            .as_ref()
            .is_some_and(|p| p.key.as_deref() == Some(it.key.as_str()) && p.call == it.call);
        let at = now_iso();
        let prev = it.prev.as_ref();
        // marked only as it was read: another run may have written this row meanwhile
        let cur: Option<(String, Option<String>, String, String)> = self
            .svc
            .c
            .query_row(
                "SELECT call, key, hash, status FROM hamqth_qsos WHERE qso_id = ?",
                [it.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        if cur.is_some_and(|(call, key, hash, status)| {
            prev.is_none_or(|p| {
                p.call != call || p.key != key || p.hash != hash || p.status != status
            })
        }) {
            return;
        }
        let _ = self.svc.c.execute(
            "INSERT INTO hamqth_qsos (qso_id, call, key, hash, status, uploaded_at, error, matched_at, checked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(qso_id) DO UPDATE SET call = excluded.call, key = excluded.key, hash = excluded.hash, status = excluded.status,
             uploaded_at = excluded.uploaded_at, error = excluded.error, matched_at = excluded.matched_at, checked_at = excluded.checked_at",
            rusqlite::params![
                it.id,
                it.call,
                key,
                it.hash,
                if error.is_some() { "error" } else { "uploaded" },
                if error.is_some() { prev.and_then(|p| p.uploaded_at.clone()) } else { Some(at) },
                error,
                if same { prev.and_then(|p| p.matched_at.clone()) } else { None },
                if same { prev.and_then(|p| p.checked_at.clone()) } else { None },
            ],
        );
        if let Some(e) = error {
            add(&mut self.res, "refused", 1);
            *self.reasons.entry(e.to_string()).or_insert(0) += 1;
        } else {
            add(&mut self.res, "uploaded", 1);
        }
    }

    /// Another QSO here that is the same copy there.
    fn twin(&self, own: &str, key: &str, id: i64) -> bool {
        self.svc
            .c
            .query_row(
                "SELECT 1 FROM hamqth_qsos WHERE call = ? AND key = ? AND qso_id <> ? AND status = 'uploaded'",
                rusqlite::params![own, key, id],
                |_| Ok(()),
            )
            .is_ok()
    }

    fn take_off(&mut self, own: &str, key: &str, id: i64) -> Result<(), HErr> {
        if self.twin(own, key, id) {
            return Ok(());
        }
        let mut q = key_from(key);
        q["callsign"] = json!(own);
        let qs = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(
                q.as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str().unwrap_or(""))),
            )
            .finish();
        self.ask(&[404], "DELETE", &format!("/log/qso?{qs}"), &Body::None)?;
        add(&mut self.res, "deleted", 1);
        Ok(())
    }

    fn put(&mut self, it: &Item, original: &str) -> Result<(u16, String), HErr> {
        let body =
            json!({ "callsign": it.call, "original": key_from(original), "qso": as_json(&it.rec) });
        self.ask(&[404, 409, 422], "PUT", "/log/qso", &Body::Json(body))
    }

    fn send_one(&mut self, it: &Item) -> Result<(), HErr> {
        let old = it.prev.as_ref().and_then(|p| p.key.clone());
        if let (Some(o), Some(p)) = (&old, &it.prev)
            && p.call != it.call
        {
            self.take_off(&p.call.clone(), o, it.id)?;
        }
        let mut there: Option<String> = match (&old, &it.prev) {
            (Some(o), Some(p)) if p.call == it.call && !self.twin(&it.call, o, it.id) => {
                Some(o.clone())
            }
            _ => None,
        };
        let mut r = match &there {
            Some(t) => self.put(it, t)?,
            None => (404, String::new()),
        };
        if r.0 == 409 {
            let t = there.clone().unwrap_or_default();
            self.take_off(&it.call, &t, it.id)?;
            there = None;
            r = (404, String::new());
        }
        if r.0 == 404 {
            there = None;
            let body = Body::Json(json!({ "callsign": it.call, "qso": as_json(&it.rec) }));
            r = self.ask(&[409, 422], "POST", "/log/qso", &body)?;
            // in the log there already: brought up to date
            if r.0 == 409 {
                r = self.put(it, &it.key)?;
            }
        }
        if r.0 == 200 {
            self.save(it, Some(&it.key), None);
        } else {
            let why = if r.1.is_empty() {
                format!("HamQTH answered HTTP {}", r.0)
            } else {
                r.1
            };
            self.save(it, there.as_deref(), Some(&why));
        }
        Ok(())
    }

    fn send_whole(&mut self, own: &str, items: &[Item], gone: &[Prev]) -> Result<(), HErr> {
        let mut by_key: indexmap::IndexMap<&str, &Item> = indexmap::IndexMap::new();
        for it in items {
            by_key.entry(it.key.as_str()).or_insert(it);
        }
        let adif = format!(
            "W1GIV log of {own}\n<ADIF_VER:5>3.1.4 <PROGRAMID:5>W1GIV <EOH>\n{}\n",
            by_key
                .values()
                .map(|it| qrz_adif(&it.rec))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, adif.as_bytes()).map_err(|e| e.to_string())?;
        let gz = gz.finish().map_err(|e| e.to_string())?;
        let up = self.call(
            "POST",
            "/log/uploads",
            &Body::File(own.to_string(), gz),
            true,
        )?;
        self.svc.set_state(&format!("hamqth.{own}.log"), "ours");
        let id = up.get("id").map(js_string).unwrap_or_default();
        let until = super::common::clock() + IMPORT_MS;
        let st = loop {
            if super::common::clock() > until {
                return Err(HErr::plain(
                    "HamQTH is still importing the log: the next run sends it again".into(),
                ));
            }
            sleep(self.gap * 2);
            let st = self.call("GET", &format!("/log/uploads/{id}"), &Body::None, true)?;
            let s = st.get("status").map(js_string).unwrap_or_default();
            if s == "done" || s == "failed" {
                break st;
            }
        };
        if st.get("status").and_then(Value::as_str) == Some("failed") {
            let why = st
                .get("error")
                .filter(|e| !e.is_null())
                .map(js_string)
                .unwrap_or_else(|| "no reason given".into());
            return Err(HErr::plain(format!(
                "HamQTH could not import the log: {why}"
            )));
        }
        // "CALL=K1ABC QSO_DATE=20250301 TIME_ON=1500 BAND=20M MODE=CW": without the mode
        let short = |k: &str| k.split('|').take(4).collect::<Vec<_>>().join("|");
        let mut bad: HashMap<String, String> = HashMap::new();
        let records = st
            .pointer("/rejected/records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut patterns: HashMap<String, regex::Regex> = HashMap::new();
        for x in &records {
            let rec = x.get("record").map(js_string).unwrap_or_default();
            let mut f = |name: &str| -> String {
                patterns
                    .entry(name.to_string())
                    .or_insert_with(|| regex::Regex::new(&format!(r"(?:^| ){name}=(\S+)")).unwrap())
                    .captures(&rec)
                    .map(|c| c[1].to_string())
                    .unwrap_or_default()
            };
            let key = [
                f("CALL"),
                f("QSO_DATE"),
                f("TIME_ON").chars().take(4).collect(),
                f("BAND"),
            ]
            .join("|")
            .to_uppercase();
            bad.insert(key, x.get("message").map(js_string).unwrap_or_default());
        }
        let mut placed = 0i64;
        self.svc
            .c
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        for it in items {
            let why = bad.get(&short(&it.key).to_uppercase()).cloned();
            if why.is_some() {
                placed += 1;
            }
            match &why {
                Some(w) => self.save(it, None, Some(w)),
                None => self.save(it, Some(&it.key), None),
            }
        }
        for g in gone {
            let _ = self
                .svc
                .c
                .execute("DELETE FROM hamqth_qsos WHERE qso_id = ?", [g.qso_id]);
            if g.key.as_deref().is_some_and(|k| !k.is_empty()) {
                add(&mut self.res, "deleted", 1);
            }
        }
        self.svc
            .c
            .execute_batch("COMMIT")
            .map_err(|e| e.to_string())?;
        self.res.insert("whole".into(), json!(true));
        let total = st
            .pointer("/rejected/total")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let lost = total - placed;
        if lost > 0 {
            self.res.insert("ok".into(), json!(false));
            self.res.insert(
                "error".into(),
                json!(format!("HamQTH refused {lost} more QSOs it did not name")),
            );
        }
        Ok(())
    }
}

fn run(svc: &Svc, login: &Login, opts: &RunOpts) -> Value {
    let mut res: Obj = Map::new();
    res.insert("ok".into(), json!(true));
    res.insert("started".into(), json!(now_iso()));
    res.insert("finished".into(), json!(""));
    for k in ["uploaded", "refused", "left", "deleted"] {
        res.insert(k.into(), json!(0));
    }
    res.insert("whole".into(), json!(false));
    res.insert("checked".into(), json!(0));
    res.insert("matched".into(), json!(0));
    let mut rn = Runner {
        svc,
        api: Api {
            svc,
            login: login.clone(),
        },
        gap: opts.gap_ms.unwrap_or_else(|| gap(svc.app, GAP_MS)),
        requests: 0,
        res,
        reasons: indexmap::IndexMap::new(),
    };
    let mut notes: Vec<String> = vec![];
    let body = (|| -> Result<(), HErr> {
        let p = plan(svc, opts.retry_errors)?;
        rn.res.insert("left".into(), json!(p.send.len()));
        let many = MASS_DELETE.max((p.current.len() as f64 * 0.05).ceil() as usize);
        let hold = p.gone.len() > many && !opts.allow_deletes;
        if hold {
            notes.push(format!(
                "{} QSOs left the log since the last run; nothing was taken off HamQTH. If that is right, run w1giv hamqth sync --allow-deletes",
                p.gone.len()
            ));
        }
        if opts.replace && !p.damaged.is_empty() {
            notes.push(
                "The log at HamQTH was not replaced: it holds QSOs that cannot be read here".into(),
            );
        }
        for (it, why) in &p.problems {
            if let Some(pv) = &it.prev
                && let Some(k) = pv.key.as_deref().filter(|k| !k.is_empty())
            {
                rn.take_off(&pv.call, k, it.id)?;
            }
            rn.save(it, None, Some(&format!("Not sent: {why}")));
        }
        // a QSO whose station changed callsign comes off the old one's log, so that callsign is looked at too
        let mut calls: indexmap::IndexSet<String> = indexmap::IndexSet::new();
        for i in &p.send {
            calls.insert(i.call.clone());
        }
        if !hold {
            for g in &p.gone {
                calls.insert(g.call.clone());
            }
        }
        if opts.replace {
            for i in &p.current {
                calls.insert(i.call.clone());
            }
        }
        for own in &calls {
            let send: Vec<&Item> = p.send.iter().filter(|i| &i.call == own).collect();
            let gone: Vec<&Prev> = if hold {
                vec![]
            } else {
                p.gone.iter().filter(|g| &g.call == own).collect()
            };
            let step = (|| -> Result<(), HErr> {
                let state = format!("hamqth.{own}.log");
                if svc.get_state(&state).is_none_or(|v| v.is_empty()) {
                    let q = url::form_urlencoded::Serializer::new(String::new())
                        .extend_pairs([
                            ("mycall", own.as_str()),
                            ("hiscall", own.as_str()),
                            ("date", super::common::today().as_str()),
                            ("band", "20M"),
                        ])
                        .finish();
                    let v = rn.call("GET", &format!("/verify?{q}"), &Body::None, false)?;
                    svc.set_state(
                        &state,
                        if v.get("log") == Some(&Value::Bool(false)) {
                            "ours"
                        } else {
                            "theirs"
                        },
                    );
                }
                let may_replace = !hold
                    && !p.damaged.contains(own)
                    && (opts.replace || svc.get_state(&state).as_deref() == Some("ours"));
                if may_replace
                    && (opts.replace || send.len() + gone.len() > opts.whole_at.unwrap_or(WHOLE_AT))
                {
                    // a QSO still on another callsign's log comes off that one first
                    for it in &send {
                        if let Some(pv) = &it.prev
                            && let Some(k) = pv.key.as_deref().filter(|k| !k.is_empty())
                            && &pv.call != own
                        {
                            rn.take_off(&pv.call, k, it.id)?;
                        }
                    }
                    let keep: Vec<Item> = p
                        .current
                        .iter()
                        .filter(|i| {
                            &i.call == own && i.prev.as_ref().is_none_or(|p| p.status != "error")
                        })
                        .cloned()
                        .collect();
                    let before = n(&rn.res, "uploaded");
                    let mut all: Vec<Item> = send.iter().map(|i| (*i).clone()).collect();
                    all.extend(keep.iter().cloned());
                    let gone_v: Vec<Prev> = gone.iter().map(|g| (*g).clone()).collect();
                    rn.send_whole(own, &all, &gone_v)?;
                    let up = before.max(n(&rn.res, "uploaded") - keep.len() as i64);
                    rn.res.insert("uploaded".into(), json!(up));
                    add(&mut rn.res, "left", -(send.len() as i64));
                    return Ok(());
                }
                for g in &gone {
                    if let Some(k) = g.key.as_deref().filter(|k| !k.is_empty()) {
                        rn.take_off(&g.call, k, g.qso_id)?;
                    }
                    let _ = svc
                        .c
                        .execute("DELETE FROM hamqth_qsos WHERE qso_id = ?", [g.qso_id]);
                }
                for it in send.iter().take(CAP) {
                    rn.send_one(it)?;
                    add(&mut rn.res, "left", -1);
                }
                Ok(())
            })();
            match step {
                Ok(()) => {}
                // not a callsign this login manages: said, and the other callsigns go on
                Err(e) if e.status == 403 => notes.push(format!("{own}: {}", e.msg)),
                Err(e) => return Err(e),
            }
        }
        if rn.requests > 0 {
            svc.set_state("hamqth.refused", "");
        }
        if let Some(limit) = opts.checks {
            check(&mut rn, svc, limit)?;
        }
        Ok(())
    })();
    if let Err(e) = body {
        notes.push(rn.api.redact(&e.msg));
        if e.status == 401 {
            svc.set_state("hamqth.refused", &login.id());
        }
        if e.status == 429 {
            let at = crate::lotw::now_ms() + e.retry_after_s.unwrap_or(300) * 1000;
            svc.set_state("hamqth.hold_until", &w1giv_core::log::iso_from_ms(at));
        }
    }
    let mut res = std::mem::take(&mut rn.res);
    if !notes.is_empty() {
        res.insert("ok".into(), json!(false));
        let mut parts: Vec<String> = vec![];
        if let Some(e) = res
            .get("error")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
        {
            parts.push(e.to_string());
        }
        parts.extend(notes);
        res.insert("error".into(), json!(parts.join("; ")));
    }
    res.insert("finished".into(), json!(now_iso()));
    if !rn.reasons.is_empty() {
        let detail = json!({ "reasons": rn.reasons.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<String, Value>>() });
        svc.event(
            "hamqth",
            false,
            &format!("HamQTH: {} QSOs refused", n(&res, "refused")),
            Some(&detail),
        );
    }
    let error = res.get("error").and_then(Value::as_str).map(String::from);
    let detail = Value::Object(res.clone());
    svc.event(
        "hamqth",
        res["ok"].as_bool().unwrap_or(false) && n(&res, "refused") == 0,
        &format!(
            "HamQTH: {} uploaded{}, {} refused, {} left, {} deleted, {} of {} found in the other log{}",
            n(&res, "uploaded"),
            if res["whole"].as_bool().unwrap_or(false) { " (whole log)" } else { "" },
            n(&res, "refused"),
            n(&res, "left"),
            n(&res, "deleted"),
            n(&res, "matched"),
            n(&res, "checked"),
            error.map(|e| format!("; stopped: {e}")).unwrap_or_default()
        ),
        Some(&detail),
    );
    svc.set_state(
        "hamqth.last",
        &w1giv_core::jsutil::to_json(&detail).unwrap_or_default(),
    );
    detail
}

/// Ask whether the other stations' HamQTH logs have our QSOs, newest first.
fn check(rn: &mut Runner, svc: &Svc, limit: usize) -> Result<(), HErr> {
    let now = crate::lotw::now_ms();
    let at = w1giv_core::log::iso_from_ms(now);
    let old = w1giv_core::log::iso_from_ms(now - RECHECK_DAYS * 86_400_000);
    let rows: Vec<(i64, String, String)> = {
        let mut q = svc
            .c
            .prepare(
                "SELECT h.qso_id, h.call, h.key FROM hamqth_qsos h JOIN qsos q ON q.id = h.qso_id
                 WHERE h.status = 'uploaded' AND h.matched_at IS NULL AND (h.checked_at IS NULL OR h.checked_at < ?) ORDER BY h.checked_at IS NOT NULL, q.ts DESC",
            )
            .map_err(|e| e.to_string())?;
        q.query_map([&old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect()
    };
    let mut without: std::collections::HashSet<String> = {
        let mut q = svc
            .c
            .prepare("SELECT call FROM hamqth_nolog WHERE at >= ?")
            .map_err(|e| e.to_string())?;
        q.query_map([&old], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect()
    };
    for (qso_id, call, key) in rows {
        if n(&rn.res, "checked") as usize >= limit {
            return Ok(());
        }
        let k = key_from(&key);
        let kcall = k["call"].as_str().unwrap_or("").to_string();
        if without.contains(&kcall) {
            continue;
        }
        let d = k["qso_date"].as_str().unwrap_or("");
        let date = if d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()) {
            format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8])
        } else {
            d.to_string()
        };
        let q = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("mycall", call.as_str()),
                ("hiscall", kcall.as_str()),
                ("date", date.as_str()),
                ("band", k["band"].as_str().unwrap_or("")),
            ])
            .finish();
        let v = rn.call("GET", &format!("/verify?{q}"), &Body::None, false)?;
        add(&mut rn.res, "checked", 1);
        if v.get("log") == Some(&Value::Bool(false)) {
            without.insert(kcall.clone());
            let _ = svc.c.execute(
                "INSERT INTO hamqth_nolog (call, at) VALUES (?, ?) ON CONFLICT(call) DO UPDATE SET at = excluded.at",
                rusqlite::params![kcall, at],
            );
            continue;
        }
        let found = v.get("found").is_some_and(super::common::truthy);
        let _ = svc.c.execute(
            "UPDATE hamqth_qsos SET checked_at = ?, matched_at = ? WHERE qso_id = ?",
            rusqlite::params![at, if found { Some(at.clone()) } else { None }, qso_id],
        );
        if found {
            add(&mut rn.res, "matched", 1);
        }
    }
    Ok(())
}
