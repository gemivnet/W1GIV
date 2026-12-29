//! World Radio League sync (`src/wrl/client.ts`, `record.ts`, `sync.ts`): the QSOs of each station profile go to a
//! logbook of their own on the account, named after the profile. A new QSO goes with POST, an edit with PATCH (only what
//! changed), a QSO that left with DELETE; many new ones go as one ADIF file. Nothing there is ever replaced.

use super::common::{
    LogRow, MASS_DELETE, Res, Svc, gap, log_rows, now_iso, off_reason, redact, retry_after_s, send,
    sleep, slice, user_agent,
};
use crate::db::QsoRow;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;
use w1giv_core::adif::AdifRecord;
use w1giv_core::config::Station;
use w1giv_core::log::js_string;
use w1giv_core::qso::upload_problem;
use w1giv_core::records::{Row, qrz_adif, wrl_contact, wrl_sent};

/// New QSOs sent one at a time; more go as one file.
pub const FILE_AT: usize = 200;
pub const CAP: usize = 1000;
const FILE_MAX: usize = 20_000;
pub const WRITE_MS: u64 = 1100;
pub const READ_MS: u64 = 600;
const IMPORT_MS: i64 = 45 * 60_000;
const PROGRAM: &str = "W1GIV";

/// A `WrlError`.
pub struct WErr {
    pub msg: String,
    pub status: u16,
    pub code: String,
    pub existing: Option<String>,
    pub retry_after_s: Option<i64>,
}

impl WErr {
    fn plain(m: String) -> WErr {
        WErr {
            msg: m,
            status: 0,
            code: String::new(),
            existing: None,
            retry_after_s: None,
        }
    }
}

impl From<String> for WErr {
    fn from(m: String) -> WErr {
        WErr::plain(m)
    }
}

/// `keyId`: tells a refused key from another one without keeping it.
pub fn key_id(key: &str) -> String {
    let mut out = [0u8; 16];
    let params = scrypt::Params::new(14, 8, 1, 16).expect("scrypt parameters");
    if scrypt::scrypt(key.as_bytes(), b"w1giv wrl", &params, &mut out).is_err() {
        return String::new();
    }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn api(svc: &Svc) -> String {
    svc.app
        .settings
        .var("WRL_API_URL")
        .filter(|v| !v.is_empty())
        .unwrap_or("https://api.worldradioleague.com")
        .to_string()
}

struct Api<'a, 'b> {
    svc: &'a Svc<'b>,
    key: String,
}

struct Reply {
    data: Value,
    next_cursor: Option<String>,
    /// `meta` was there (not null).
    has_meta: bool,
}

impl Api<'_, '_> {
    fn redact(&self, s: &str) -> String {
        redact(s, &self.key, "[secret]")
    }

    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, WErr> {
        if method != "GET" {
            self.svc.own("wrl").map_err(WErr::plain)?;
        }
        let url = format!("{}{path}", api(self.svc));
        let ua = user_agent(self.svc.app);
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let r = send(Duration::from_secs(60), |c| {
            let mut b = c
                .request(m, url)
                .header("User-Agent", ua)
                .header("Accept", "application/json")
                .header("Authorization", format!("Bearer {}", self.key));
            if let Some(body) = body {
                b = b
                    .header("Content-Type", "application/json")
                    .body(w1giv_core::jsutil::to_json(body).unwrap_or_default());
            }
            b
        })
        .map_err(|e| {
            WErr::plain(format!(
                "World Radio League did not answer: {}",
                self.redact(&e)
            ))
        })?;
        let j: Option<Value> = if r.text.is_empty() {
            None
        } else {
            crate::db::js_value(&r.text)
        };
        if !r.ok() {
            let e = j
                .as_ref()
                .and_then(|j| j.get("error"))
                .filter(|e| !e.is_null());
            let s = |k: &str| {
                e.and_then(|e| e.get(k))
                    .filter(|v| !v.is_null())
                    .map(js_string)
            };
            let msg = match r.status {
                401 => "World Radio League refused the API key".to_string(),
                429 => "World Radio League's request limit was reached".to_string(),
                st => format!("World Radio League answered HTTP {st}"),
            };
            let what = match s("message").filter(|m| !m.is_empty()) {
                Some(m) => match s("field").filter(|f| !f.is_empty()) {
                    Some(f) => format!("{m} ({f})"),
                    None => m,
                },
                None => String::new(),
            };
            let full = format!(
                "{msg}{}",
                if what.is_empty() {
                    String::new()
                } else {
                    format!(": {what}")
                }
            );
            return Err(WErr {
                msg: slice(&self.redact(&full), 400),
                status: r.status,
                code: s("code").unwrap_or_default(),
                existing: s("existingContactId"),
                retry_after_s: retry_after_s(&r),
            });
        }
        let Some(data) = j.as_ref().and_then(|j| j.get("data")).cloned() else {
            return Err(WErr::plain(format!(
                "World Radio League answered HTTP {} without data",
                r.status
            )));
        };
        let meta = j
            .as_ref()
            .and_then(|j| j.get("meta"))
            .filter(|m| !m.is_null());
        Ok(Reply {
            data,
            next_cursor: meta
                .and_then(|m| m.get("nextCursor"))
                .filter(|c| !c.is_null())
                .map(js_string),
            has_meta: meta.is_some(),
        })
    }

    /// The ADIF file of an import, to the address the import gave: their file storage, so without the key.
    fn put_file(&self, url: &str, adif: &str) -> Result<(), WErr> {
        if !url.starts_with("https://")
            && self
                .svc
                .app
                .settings
                .var("WRL_API_URL")
                .is_none_or(str::is_empty)
        {
            return Err(WErr::plain(
                "World Radio League gave no usable upload address".into(),
            ));
        }
        self.svc.own("wrl").map_err(WErr::plain)?;
        let ua = user_agent(self.svc.app);
        let u = url.to_string();
        let body = adif.to_string();
        let r = send(Duration::from_secs(180), |c| {
            c.put(u)
                .header("User-Agent", ua)
                .header("Content-Type", "text/plain")
                .body(body)
        })
        .map_err(|e| {
            WErr::plain(format!(
                "World Radio League did not answer: {}",
                self.redact(&e)
            ))
        })?;
        if !r.ok() {
            return Err(WErr::plain(format!(
                "World Radio League did not take the file: HTTP {}",
                r.status
            )));
        }
        Ok(())
    }
}

pub struct RunOpts {
    pub retry_errors: bool,
    pub allow_deletes: bool,
    pub manual: bool,
    pub file_at: Option<usize>,
    pub gap_ms: Option<u64>,
}

#[derive(Clone)]
struct Prev {
    qso_id: i64,
    wrl_id: Option<String>,
    book: Option<String>,
    sent: String,
    status: String,
    uploaded_at: Option<String>,
}

#[derive(Clone)]
struct Item {
    id: i64,
    station: String,
    c: Value,
    sent: String,
    prev: Option<Prev>,
}

struct Plan {
    send: Vec<Item>,
    problems: Vec<(Item, String)>,
    gone: Vec<Prev>,
    current: Vec<Item>,
}

fn prev_all(c: &rusqlite::Connection) -> Vec<Prev> {
    let Ok(mut st) = c.prepare("SELECT * FROM wrl_qsos") else {
        return vec![];
    };
    let Ok(rows) = st.query_map([], |r| {
        let t = |n: &str| r.get_ref(n).map(crate::db::text).ok().flatten();
        Ok(Prev {
            qso_id: r.get("qso_id")?,
            wrl_id: t("wrl_id"),
            book: t("book"),
            sent: t("sent").unwrap_or_default(),
            status: t("status").unwrap_or_default(),
            uploaded_at: t("uploaded_at"),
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
    let c = wrl_contact(&row_of(r), &st.callsign).map_err(|e| e.to_string())?;
    Ok(Item {
        id: r.id,
        station: r.station.clone(),
        sent: wrl_sent(&row_of(r), &st.callsign).map_err(|e| e.to_string())?,
        c,
        prev,
    })
}

/// The logbook a profile's QSOs went to on earlier runs.
fn book_on(svc: &Svc, sid: &str) -> Option<String> {
    svc.get_state(&format!("wrl.logbook.{sid}"))
}

/// The contact as last sent.
fn sent_before(p: &Prev) -> Value {
    w1giv_core::jsutil::from_js(&p.sent).unwrap_or(Value::Null)
}

/// Sent as it is now, to its profile's logbook (a copy with no logbook on record was sent before they were per profile).
fn is_same(p: &Prev, it: &Item, book: Option<&str>) -> bool {
    p.sent == it.sent
        && p.book
            .as_deref()
            .is_none_or(|b| b.is_empty() || Some(b) == book)
}

fn plan(svc: &Svc, retry_errors: bool, book_of: &dyn Fn(&str) -> Option<String>) -> Res<Plan> {
    let mut prev: indexmap::IndexMap<i64, Prev> =
        prev_all(svc.c).into_iter().map(|p| (p.qso_id, p)).collect();
    let mut out = Plan {
        send: vec![],
        problems: vec![],
        gone: vec![],
        current: vec![],
    };
    let now = crate::lotw::now_ms();
    for f in log_rows(svc.c, None).map_err(|e| e.to_string())? {
        let r = &f.row;
        // damaged: left out, and never taken for one that was deleted
        if !r.readable() {
            prev.shift_remove(&r.id);
            continue;
        }
        if off_reason(&svc.stations, r).is_some() {
            continue;
        }
        let p = prev.shift_remove(&r.id);
        let it = item(&svc.stations, &f, p.clone())?;
        let same = p
            .as_ref()
            .is_some_and(|p| is_same(p, &it, book_of(&r.station).as_deref()));
        if let Some(bad) = upload_problem(&r.full_fields(), now) {
            if !(same && p.as_ref().is_some_and(|p| p.status == "error")) {
                out.problems.push((it, bad));
            }
        } else if same && (p.as_ref().is_some_and(|p| p.status == "uploaded") || !retry_errors) {
            out.current.push(it);
        } else {
            out.send.push(it);
        }
    }
    out.gone = prev.into_values().collect();
    Ok(out)
}

fn is_refused(svc: &Svc, key: &str) -> bool {
    svc.get_state("wrl.refused")
        .filter(|v| !v.is_empty())
        .is_some_and(|was| was == key_id(key))
}

/// `wrlSync`. Err is what the TypeScript throws.
pub fn wrl_sync(svc: &Svc, opts: &RunOpts) -> Res<Value> {
    let Some(key) = svc.wrl_key() else {
        return Err("World Radio League is not linked: set WRL_API_KEY".into());
    };
    if let Some(h) = svc.get_state("wrl.hold_until").filter(|h| !h.is_empty())
        && w1giv_core::adif::iso_ms(&h).is_some_and(|t| t > super::common::clock())
    {
        return Err(format!(
            "World Radio League asked to wait: waiting until {} UTC",
            h.chars().skip(11).take(5).collect::<String>()
        ));
    }
    if !opts.manual && is_refused(svc, &key) {
        return Err(
            "World Radio League refused the API key earlier: correct it, or sync by hand to try it again".into(),
        );
    }
    if let Some(none) = svc.no_stations() {
        return Err(none);
    }
    if !svc.log().try_lock("wrl", 120).map_err(|e| e.message())? {
        return Err("another World Radio League sync is running (lock in the state table)".into());
    }
    let lock = crate::locks::Guard::new(svc.c, "wrl");
    let r = run(svc, &key, opts);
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

/// `"20m"` and `"70cm"` as World Radio League lists them: 20, 0.7.
fn metres(band: &str) -> f64 {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([\d.]+)\s*(cm|mm|m)$").unwrap());
    let Some(m) = RE.captures(band) else {
        return 0.0;
    };
    let div = match m[2].to_lowercase().as_str() {
        "cm" => 100.0,
        "mm" => 1000.0,
        _ => 1.0,
    };
    let v = w1giv_core::jsutil::number(&m[1]) / div;
    w1giv_core::jsutil::number(&w1giv_core::jsutil::to_fixed(v, 4))
}

/// The same contact for the ADIF file of an import.
fn wrl_adif(c: &Value) -> AdifRecord {
    let t: String = c["timestamp"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|ch| !matches!(ch, '-' | ':' | 'T' | 'Z'))
        .collect();
    let s = |k: &str| c.get(k).filter(|v| !v.is_null()).map(js_string);
    let mut out = AdifRecord::new();
    for (k, v) in [
        ("CALL", s("call")),
        ("QSO_DATE", Some(t.chars().take(8).collect::<String>())),
        (
            "TIME_ON",
            Some(t.chars().skip(8).take(6).collect::<String>()),
        ),
        ("BAND", s("band")),
        ("FREQ", s("freq")),
        ("MODE", s("mode")),
        ("STATION_CALLSIGN", s("stationCallsign")),
        ("RST_SENT", s("rstSent")),
        ("RST_RCVD", s("rstRcvd")),
        ("TX_PWR", s("txPwr")),
        ("MY_GRIDSQUARE", s("myGridsquare")),
        ("NAME", s("name")),
        ("GRIDSQUARE", s("gridsquare")),
        ("QTH", s("qth")),
        ("STATE", s("state")),
        ("OPERATOR", s("operator")),
    ] {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            out.insert(k.into(), v);
        }
    }
    out
}

/// An edit: the fields that differ from what was sent, null for one that was emptied here.
fn changes(was: &Value, c: &Value) -> Value {
    let (a, b) = (was.as_object(), c.as_object());
    let mut keys: indexmap::IndexSet<String> = indexmap::IndexSet::new();
    for o in [a, b].into_iter().flatten() {
        for k in o.keys() {
            keys.insert(k.clone());
        }
    }
    let text = |o: Option<&Obj>, k: &str| {
        o.and_then(|o| o.get(k))
            .map(|v| w1giv_core::jsutil::to_json(v).unwrap_or_default())
    };
    let mut out = Map::new();
    for k in keys {
        if text(a, &k) != text(b, &k) {
            out.insert(
                k.clone(),
                b.and_then(|b| b.get(&k)).cloned().unwrap_or(Value::Null),
            );
        }
    }
    Value::Object(out)
}

struct Runner<'a, 'b> {
    svc: &'a Svc<'b>,
    api: Api<'a, 'b>,
    gap: Option<u64>,
    requests: u32,
    res: Obj,
    reasons: indexmap::IndexMap<String, i64>,
    ids: HashMap<String, String>,
}

impl Runner<'_, '_> {
    fn pause(&self, default: u64) -> u64 {
        self.gap.unwrap_or_else(|| gap(self.svc.app, default))
    }

    fn call(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, WErr> {
        let mut tries = 0;
        loop {
            if self.requests > 0 {
                sleep(self.pause(if method == "GET" { READ_MS } else { WRITE_MS }));
            }
            self.requests += 1;
            match self.api.request(method, path, body) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    // the minute's budget, shared with the account's other programs: wait it out; a spent day ends the run
                    if e.status != 429 || e.retry_after_s.unwrap_or(999) > 90 || tries >= 2 {
                        return Err(e);
                    }
                    sleep(self.pause(e.retry_after_s.unwrap_or(0) as u64 * 1000));
                }
            }
            tries += 1;
        }
    }

    fn all(&mut self, path: &str) -> Result<Vec<Value>, WErr> {
        let mut out = vec![];
        let mut cursor: Option<String> = Some(String::new());
        while let Some(c) = cursor {
            let p = format!(
                "{path}{}limit=100{}",
                if path.contains('?') { '&' } else { '?' },
                if c.is_empty() {
                    String::new()
                } else {
                    format!("&cursor={}", super::clublog::encode_uri_component(&c))
                }
            );
            let r = self.call("GET", &p, None)?;
            if let Some(a) = r.data.as_array() {
                out.extend(a.iter().cloned());
            }
            cursor = if r.has_meta { r.next_cursor } else { None };
        }
        Ok(out)
    }

    fn save(
        &mut self,
        it: &Item,
        id: Option<&str>,
        book: Option<Option<&str>>,
        error: Option<&str>,
    ) {
        let book_v = match (id, book) {
            (Some(_), Some(b)) => b.map(String::from),
            _ => None,
        };
        // marked only as it was read: another run may have written this row meanwhile
        let cur: Option<(Option<String>, Option<String>, String, String)> = self
            .svc
            .c
            .query_row(
                "SELECT wrl_id, book, sent, status FROM wrl_qsos WHERE qso_id = ?",
                [it.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        if cur.is_some_and(|(wrl_id, book, sent, status)| {
            it.prev.as_ref().is_none_or(|p| {
                p.wrl_id != wrl_id || p.book != book || p.sent != sent || p.status != status
            })
        }) {
            return;
        }
        let _ = self.svc.c.execute(
            "INSERT INTO wrl_qsos (qso_id, wrl_id, book, sent, status, uploaded_at, error) VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(qso_id) DO UPDATE SET wrl_id = excluded.wrl_id, book = excluded.book, sent = excluded.sent, status = excluded.status, uploaded_at = excluded.uploaded_at, error = excluded.error",
            rusqlite::params![
                it.id,
                id,
                book_v,
                it.sent,
                if error.is_some() { "error" } else { "uploaded" },
                if error.is_some() { it.prev.as_ref().and_then(|p| p.uploaded_at.clone()) } else { Some(now_iso()) },
                error,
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
    fn twin(&self, wrl_id: &str, id: i64) -> bool {
        self.svc
            .c
            .query_row(
                "SELECT 1 FROM wrl_qsos WHERE wrl_id = ? AND qso_id <> ?",
                rusqlite::params![wrl_id, id],
                |_| Ok(()),
            )
            .is_ok()
    }

    fn take_off(&mut self, wrl_id: &str, id: i64) -> Result<(), WErr> {
        if self.twin(wrl_id, id) {
            return Ok(());
        }
        match self.call("DELETE", &format!("/v1/contacts/{wrl_id}"), None) {
            Ok(_) => {}
            Err(e) if e.status == 404 => {}
            Err(e) => return Err(e),
        }
        add(&mut self.res, "deleted", 1);
        Ok(())
    }

    fn send_one(&mut self, it: &Item, book: &str) -> Result<(), WErr> {
        let prev = it.prev.clone();
        let mut old = prev
            .as_ref()
            .and_then(|p| p.wrl_id.clone())
            .filter(|w| !w.is_empty() && !self.twin(w, it.id));
        // in another logbook: out of that one, into this one
        if let Some(p) = &prev
            && let Some(w) = p.wrl_id.as_deref().filter(|w| !w.is_empty())
            && p.book
                .as_deref()
                .is_some_and(|b| !b.is_empty() && b != book)
        {
            self.take_off(w, it.id)?;
            old = None;
        }
        if let (Some(old), Some(p)) = (&old, &prev) {
            // refused last time: what is there now is not known, so the whole contact goes
            let change = if p.status == "error" {
                it.c.clone()
            } else {
                changes(&sent_before(p), &it.c)
            };
            let keep_book = p.book.clone().filter(|b| !b.is_empty());
            let b = keep_book.as_deref().unwrap_or(book);
            match self.call("PATCH", &format!("/v1/contacts/{old}"), Some(&change)) {
                Ok(_) => {
                    self.save(it, Some(old), Some(Some(b)), None);
                    return Ok(());
                }
                Err(e) if about(&e) => {
                    self.save(it, Some(old), Some(Some(b)), Some(&why(&e)));
                    return Ok(());
                }
                // 404: deleted there, so it goes again as a new one
                Err(e) if e.status == 404 => {}
                Err(e) => return Err(e),
            }
        }
        let mut body = Map::new();
        body.insert("programId".into(), json!(PROGRAM));
        body.insert("logbookId".into(), json!(book));
        if let Some(o) = it.c.as_object() {
            for (k, v) in o {
                body.insert(k.clone(), v.clone());
            }
        }
        match self.call("POST", "/v1/contacts", Some(&Value::Object(body))) {
            Ok(r) => {
                let id = r.data.get("id").map(js_string).unwrap_or_default();
                self.save(it, Some(&id), Some(Some(book)), None);
            }
            // already held, maybe in another of the account's logbooks: that copy counts
            Err(e)
                if e.code == "DUPLICATE_CONTACT"
                    && e.existing.as_deref().is_some_and(|x| !x.is_empty()) =>
            {
                let ex = e.existing.clone().unwrap_or_default();
                self.save(it, Some(&ex), Some(None), None);
            }
            Err(e) if about(&e) => self.save(it, None, None, Some(&why(&e))),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn send_file(&mut self, items: &[Item], book: &str) -> Result<(), WErr> {
        let start = self
            .call(
                "POST",
                "/v1/imports",
                Some(&json!({ "programId": PROGRAM, "logbookId": book })),
            )?
            .data;
        let url = start
            .pointer("/upload/url")
            .map(js_string)
            .unwrap_or_default();
        let body = format!(
            "W1GIV log\n<ADIF_VER:5>3.1.4 <PROGRAMID:5>W1GIV <EOH>\n{}\n",
            items
                .iter()
                .map(|i| qrz_adif(&wrl_adif(&i.c)))
                .collect::<Vec<_>>()
                .join("\n")
        );
        self.api.put_file(&url, &body)?;
        let sid = start.get("id").map(js_string).unwrap_or_default();
        let until = super::common::clock() + IMPORT_MS;
        let st = loop {
            if super::common::clock() > until {
                return Err(WErr::plain(
                    "World Radio League is still importing the log: the next run looks again"
                        .into(),
                ));
            }
            sleep(self.pause(5000));
            let st = self.call("GET", &format!("/v1/imports/{sid}"), None)?.data;
            let s = st.get("status").map(js_string).unwrap_or_default();
            if !["awaiting_upload", "uploaded", "queued", "processing"].contains(&s.as_str()) {
                break st;
            }
        };
        let status = st.get("status").map(js_string).unwrap_or_default();
        let code = st.get("errorCode").filter(|c| !c.is_null()).map(js_string);
        let done = status.starts_with("complete");
        if !done && status != "failed" {
            return Err(WErr::plain(format!(
                "World Radio League did not import the log: {}",
                code.clone().unwrap_or(status)
            )));
        }
        // what is there now, by call, so each QSO gets its id; a duplicate it skipped is the copy within 15 minutes
        let mut there: HashMap<String, Vec<Value>> = HashMap::new();
        for l in self.all(&format!(
            "/v1/contacts?logbookId={}",
            super::clublog::encode_uri_component(book)
        ))? {
            let call = l
                .get("call")
                .map(js_string)
                .unwrap_or_default()
                .to_uppercase();
            there.entry(call).or_default().push(l);
        }
        let mut missing = 0i64;
        self.svc
            .c
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        for it in items {
            let ts = it.c["timestamp"].as_str().unwrap_or("");
            let t = w1giv_core::adif::iso_ms(ts).unwrap_or(0);
            let off = |l: &Value| {
                l.get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(w1giv_core::adif::iso_ms)
                    .map(|x| (x - t).abs())
                    .unwrap_or(i64::MAX)
            };
            let own = it.c["stationCallsign"].as_str().unwrap_or("").to_string();
            let mode = it.c["mode"].as_str().unwrap_or("").to_string();
            let want = metres(it.c["band"].as_str().unwrap_or(""));
            let listed: Vec<&Value> = there
                .get(it.c["call"].as_str().unwrap_or(""))
                .map(|v| v.iter().collect())
                .unwrap_or_default();
            let mut cands: Vec<&Value> = listed
                .into_iter()
                .filter(|l: &&Value| {
                    let sc = l
                        .get("stationCallsign")
                        .filter(|v| !v.is_null())
                        .map(js_string)
                        .unwrap_or_else(|| own.clone())
                        .to_uppercase();
                    let band_ok = match l.get("band") {
                        Some(Value::Null) => true,
                        Some(b) => b.as_f64().is_some_and(|b| (b - want).abs() < 0.001),
                        None => false,
                    };
                    sc == own && band_ok && off(l) <= 15 * 60_000
                })
                .collect();
            let same_mode = |l: &Value| {
                l.get("mode")
                    .filter(|m| !m.is_null())
                    .map(js_string)
                    .is_some_and(|m| m.to_uppercase() == mode)
            };
            cands.sort_by_key(|l| (off(l), std::cmp::Reverse(same_mode(l))));
            // `Number(b) - Number(a)`: the one with the same mode first
            if let Some(hit) = cands.first() {
                let id = hit.get("id").map(js_string).unwrap_or_default();
                self.save(it, Some(&id), Some(Some(book)), None);
            } else if done {
                self.save(
                    it,
                    None,
                    None,
                    Some("Not in the log there after the import"),
                );
            } else {
                missing += 1;
            }
        }
        self.svc
            .c
            .execute_batch("COMMIT")
            .map_err(|e| e.to_string())?;
        self.res.insert("file".into(), json!(true));
        add(&mut self.res, "left", -(items.len() as i64 - missing));
        if !done {
            return Err(WErr::plain(format!(
                "World Radio League stopped the import: {}",
                code.unwrap_or_else(|| "no reason given".into())
            )));
        }
        Ok(())
    }

    /// The logbook of each station profile: the one used before, one named after the profile, or a new one.
    fn logbooks(&mut self, ids: &[String]) -> Result<HashMap<String, String>, WErr> {
        let svc = self.svc;
        let mut books: Vec<Value> = self.all("/v1/logbooks")?;
        let mut out = HashMap::new();
        let open = |books: &[Value]| -> Vec<Value> {
            books
                .iter()
                .filter(|b| !b.get("isLocked").is_some_and(super::common::truthy))
                .cloned()
                .collect()
        };
        let id_of = |b: &Value| b.get("id").map(js_string).unwrap_or_default();
        // None: not asked yet; Some(None): asked, none
        let mut standard: Option<Option<String>> = None;
        for sid in ids {
            let st = svc
                .stations
                .iter()
                .find(|s| &s.id == sid)
                .expect("a profile");
            let key = format!("wrl.logbook.{sid}");
            let was = svc.get_state(&key).or_else(|| {
                if svc.stations.len() == 1 {
                    svc.get_state("wrl.logbook")
                } else {
                    None
                }
            });
            let mut id: Option<String> = was
                .clone()
                .filter(|w| !w.is_empty() && open(&books).iter().any(|b| &id_of(b) == w));
            if id.is_none() && svc.stations.len() == 1 {
                if standard.is_none() {
                    let me = self.call("GET", "/v1/me", None)?.data;
                    standard = Some(
                        me.pointer("/defaultLogbook/logbookId")
                            .filter(|v| !v.is_null())
                            .map(js_string),
                    );
                }
                let std_id = standard.clone().flatten();
                let o = open(&books);
                id = o
                    .iter()
                    .find(|b| Some(id_of(b)) == std_id)
                    .map(id_of)
                    .or_else(|| (o.len() == 1).then(|| id_of(&o[0])));
                if id.is_none() && !o.is_empty() {
                    return Err(WErr::plain("the account has several logbooks: choose the default one on World Radio League under Integrations, Developer API".into()));
                }
            }
            if id.is_none() {
                id = open(&books)
                    .iter()
                    .find(|b| {
                        b.get("name").map(js_string).is_some_and(|n| {
                            w1giv_core::jsutil::trim(&n).to_lowercase()
                                == w1giv_core::jsutil::trim(&st.name).to_lowercase()
                        })
                    })
                    .map(id_of);
            }
            let id = match id {
                Some(i) => i,
                None => {
                    let made = self
                        .call(
                            "POST",
                            "/v1/logbooks",
                            Some(&json!({
                                "name": slice(&st.name, 100),
                                "defaultCallSign": st.callsign.to_uppercase(),
                                "description": "Uploaded by W1GIV",
                            })),
                        )?
                        .data;
                    books.push(made.clone());
                    id_of(&made)
                }
            };
            // the logbook used before was deleted there, and its contacts with it: they go again
            if let Some(w) = was.as_ref().filter(|w| !w.is_empty() && **w != id)
                && !books.iter().any(|b| &id_of(b) == w)
            {
                let _ = svc.c.execute("DELETE FROM wrl_qsos WHERE book = ?", [w]);
            }
            svc.set_state(&key, &id);
            out.insert(sid.clone(), id);
        }
        Ok(out)
    }

    fn book_of(&mut self, sid: &str) -> Result<String, WErr> {
        if !self.ids.contains_key(sid) {
            for (k, v) in self.logbooks(&[sid.to_string()])? {
                self.ids.insert(k, v);
            }
        }
        Ok(self.ids.get(sid).cloned().unwrap_or_default())
    }
}

/// An answer about this one QSO, not a failure of the run.
fn about(e: &WErr) -> bool {
    (e.status == 400 || e.status == 422) && e.code != "LOGBOOK_REQUIRED"
}

fn why(e: &WErr) -> String {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^World Radio League answered HTTP \d+: ").unwrap());
    RE.replace(&e.msg, "").into_owned()
}

fn run(svc: &Svc, key: &str, opts: &RunOpts) -> Value {
    let mut res: Obj = Map::new();
    res.insert("ok".into(), json!(true));
    res.insert("started".into(), json!(now_iso()));
    res.insert("finished".into(), json!(""));
    for k in ["uploaded", "refused", "left", "deleted"] {
        res.insert(k.into(), json!(0));
    }
    res.insert("file".into(), json!(false));
    let mut rn = Runner {
        svc,
        api: Api {
            svc,
            key: key.to_string(),
        },
        gap: opts.gap_ms,
        requests: 0,
        res,
        reasons: indexmap::IndexMap::new(),
        ids: HashMap::new(),
    };
    let mut notes: Vec<String> = vec![];
    let body = (|| -> Result<(), WErr> {
        // the logbooks known from earlier runs, so a QSO whose profile changed shows as one to send
        let known = |sid: &str| book_on(svc, sid);
        let mut p = plan(svc, opts.retry_errors, &known)?;
        if !p.send.is_empty() || !p.gone.is_empty() {
            rn.res.insert("left".into(), json!(p.send.len()));
            if !p.send.is_empty() {
                let mut sids: Vec<String> = vec![];
                for i in &p.send {
                    if !sids.contains(&i.station) {
                        sids.push(i.station.clone());
                    }
                }
                for (k, v) in rn.logbooks(&sids)? {
                    rn.ids.insert(k, v);
                }
            }
            let ids = rn.ids.clone();
            p = plan(svc, opts.retry_errors, &|sid| {
                ids.get(sid).cloned().or_else(|| book_on(svc, sid))
            })?;
            rn.res.insert("left".into(), json!(p.send.len()));
            let hold = p.gone.len()
                > MASS_DELETE.max((p.current.len() as f64 * 0.05).ceil() as usize)
                && !opts.allow_deletes;
            if hold {
                notes.push(format!(
                    "{} QSOs left the log since the last run; nothing was taken off World Radio League. If that is right, run w1giv wrl sync --allow-deletes",
                    p.gone.len()
                ));
            }
            if !hold {
                for g in &p.gone {
                    if let Some(w) = g.wrl_id.as_deref().filter(|w| !w.is_empty()) {
                        rn.take_off(w, g.qso_id)?;
                    }
                    let _ = svc
                        .c
                        .execute("DELETE FROM wrl_qsos WHERE qso_id = ?", [g.qso_id]);
                }
            }
            let has_id = |i: &&Item| {
                i.prev
                    .as_ref()
                    .is_some_and(|p| p.wrl_id.as_deref().is_some_and(|w| !w.is_empty()))
            };
            let fresh: Vec<&Item> = p.send.iter().filter(|i| !has_id(i)).collect();
            let many = fresh.len() > opts.file_at.unwrap_or(FILE_AT);
            let has_freq = |i: &Item| !i.c.get("freq").is_none_or(Value::is_null);
            let in_file: Vec<&Item> = fresh
                .iter()
                .copied()
                .filter(|i| many || !has_freq(i))
                .take(FILE_MAX)
                .collect();
            let single: Vec<&Item> = p
                .send
                .iter()
                .filter(|i| has_id(i) || (!many && has_freq(i)))
                .collect();
            let mut sids: Vec<String> = vec![];
            for i in &in_file {
                if !sids.contains(&i.station) {
                    sids.push(i.station.clone());
                }
            }
            for sid in sids {
                let group: Vec<Item> = in_file
                    .iter()
                    .filter(|i| i.station == sid)
                    .map(|i| (*i).clone())
                    .collect();
                let book = rn.book_of(&sid)?;
                rn.send_file(&group, &book)?;
            }
            for it in single.iter().take(CAP) {
                let book = rn.book_of(&it.station)?;
                rn.send_one(it, &book)?;
                add(&mut rn.res, "left", -1);
            }
        }
        for (it, why) in &p.problems {
            if let Some(w) = it
                .prev
                .as_ref()
                .and_then(|p| p.wrl_id.as_deref())
                .filter(|w| !w.is_empty())
            {
                rn.take_off(w, it.id)?;
            }
            rn.save(it, None, None, Some(&format!("Not sent: {why}")));
        }
        if rn.requests > 0 {
            svc.set_state("wrl.refused", "");
        }
        Ok(())
    })();
    if let Err(e) = body {
        notes.push(rn.api.redact(&e.msg));
        if e.status == 401 {
            svc.set_state("wrl.refused", &key_id(key));
        }
        if e.status == 429 {
            let at = crate::lotw::now_ms() + e.retry_after_s.unwrap_or(300) * 1000;
            svc.set_state("wrl.hold_until", &w1giv_core::log::iso_from_ms(at));
        }
    }
    let mut res = std::mem::take(&mut rn.res);
    if !notes.is_empty() {
        res.insert("ok".into(), json!(false));
        res.insert("error".into(), json!(notes.join("; ")));
    }
    res.insert("finished".into(), json!(now_iso()));
    if !rn.reasons.is_empty() {
        let detail = json!({ "reasons": rn.reasons.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<String, Value>>() });
        svc.event(
            "wrl",
            false,
            &format!("World Radio League: {} QSOs refused", n(&res, "refused")),
            Some(&detail),
        );
    }
    let error = res.get("error").and_then(Value::as_str).map(String::from);
    let detail = Value::Object(res.clone());
    svc.event(
        "wrl",
        res["ok"].as_bool().unwrap_or(false) && n(&res, "refused") == 0,
        &format!(
            "World Radio League: {} uploaded{}, {} refused, {} left, {} deleted{}",
            n(&res, "uploaded"),
            if res["file"].as_bool().unwrap_or(false) {
                " (as a file)"
            } else {
                ""
            },
            n(&res, "refused"),
            n(&res, "left"),
            n(&res, "deleted"),
            error.map(|e| format!("; stopped: {e}")).unwrap_or_default()
        ),
        Some(&detail),
    );
    svc.set_state(
        "wrl.last",
        &w1giv_core::jsutil::to_json(&detail).unwrap_or_default(),
    );
    detail
}

#[cfg(test)]
mod stored {
    use super::*;

    #[test]
    fn a_contact_typescript_sent_with_a_cut_emoji_is_the_same_contact() {
        // what TypeScript records, and what is made here from the same record
        let p = Prev {
            qso_id: 1,
            wrl_id: None,
            book: None,
            sent: r#"{"call":"K1ABC","timestamp":"--T00:00:00Z","band":"","mode":"","stationCallsign":"N0CALL","name":"x\ud83c"}"#.into(),
            status: "uploaded".into(),
            uploaded_at: None,
        };
        let it = Item {
            id: 1,
            station: "home".into(),
            c: Value::Null,
            sent: wrl_sent(
                &Row {
                    fields: r#"{"CALL":"K1ABC","NAME":"x\ud83c"}"#,
                    defaults: "",
                    band: "",
                    mode: "",
                    call: "K1ABC",
                },
                "N0CALL",
            )
            .unwrap(),
            prev: None,
        };
        assert!(is_same(&p, &it, None));
        assert_eq!(sent_before(&p)["call"], "K1ABC");
    }
}
