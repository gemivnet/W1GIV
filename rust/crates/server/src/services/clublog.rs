//! Club Log sync (`src/clublog/client.ts`, `record.ts`, `sync.ts`): every QSO of every station profile goes to the Club
//! Log log of the profile's callsign, in batches of 100; what left the log comes off by qsoid; then the matches are
//! read back. A refused token (401) stops automatic runs; a 429 holds until its Retry-After.

use super::common::{
    LogRow, MASS_DELETE, Res, Svc, digits, gap, log_rows, now_iso, off_reason, redact,
    retry_after_s, send, sleep, slice, user_agent,
};
use crate::db::QsoRow;
use crate::log::Log;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::Duration;
use w1giv_core::config::Station;
use w1giv_core::jsutil::trim;
use w1giv_core::log::{JsDate, js_string, parse_js_date};
use w1giv_core::qso::{core, upload_problem};
use w1giv_core::records::{Row, clublog_fields, qrz_adif, sha1_hex};

pub const UPLOAD_CAP: usize = 5000;
pub const BATCH: usize = 100;
pub const MATCH_MS: i64 = 15 * 60 * 1000;
pub const GAP_MS: u64 = 1100;

/// A `ClublogError`.
pub struct CErr {
    pub msg: String,
    pub status: u16,
    pub retry_after_s: Option<i64>,
}

impl CErr {
    fn plain(m: String) -> CErr {
        CErr {
            msg: m,
            status: 0,
            retry_after_s: None,
        }
    }
}

impl From<String> for CErr {
    fn from(m: String) -> CErr {
        CErr::plain(m)
    }
}

fn token_id(t: &str) -> String {
    let h = Sha256::digest(t.as_bytes());
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .chars()
        .take(12)
        .collect()
}

fn api(svc: &Svc) -> String {
    svc.app
        .settings
        .var("CLUBLOG_API_URL")
        .filter(|v| !v.is_empty())
        .unwrap_or("https://clublog.org/api/v1")
        .to_string()
}

/// `clublogRequest`.
fn request(
    svc: &Svc,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, CErr> {
    if method != "GET" {
        svc.own("clublog").map_err(CErr::plain)?;
    }
    let url = format!("{}{path}", api(svc));
    let ua = user_agent(svc.app);
    let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let r = send(Duration::from_secs(60), |c| {
        let mut b = c
            .request(m, url)
            .header("Authorization", format!("Bearer {token}"))
            .header("User-Agent", ua)
            .header("Accept", "application/json");
        if let Some(body) = body {
            b = b
                .header("Content-Type", "application/json")
                .body(w1giv_core::jsutil::to_json(body).unwrap_or_default());
        }
        b
    })
    .map_err(|e| {
        CErr::plain(format!(
            "Club Log did not answer: {}",
            redact(&e, token, "[token]")
        ))
    })?;
    let json: Option<Value> = if r.text.is_empty() {
        None
    } else {
        crate::db::js_value(&r.text)
    };
    if !r.ok() {
        let err = json.as_ref().and_then(|j| j.get("error"));
        let code_msg = err
            .and_then(|e| e.get("message"))
            .map(js_string)
            .filter(|m| !m.is_empty());
        let what = code_msg.map(|m| format!(": {m}")).unwrap_or_default();
        let msg = match r.status {
            401 => format!("Club Log refused the token{what}"),
            403 => format!("Club Log refused the request{what}"),
            429 => format!("Club Log's request limit was reached{what}"),
            s => format!("Club Log answered HTTP {s}{what}"),
        };
        return Err(CErr {
            msg: slice(&redact(&msg, token, "[token]"), 400),
            status: r.status,
            retry_after_s: retry_after_s(&r),
        });
    }
    json.ok_or_else(|| CErr {
        msg: format!("Club Log answered HTTP {} without JSON", r.status),
        status: r.status,
        retry_after_s: None,
    })
}

pub struct RunOpts {
    pub retry_errors: bool,
    pub allow_deletes: bool,
    pub manual: bool,
    pub gap_ms: Option<u64>,
    pub cap: Option<usize>,
}

#[derive(Clone)]
struct Prev {
    qso_id: i64,
    call: String,
    qsoid: Option<String>,
    hash: String,
    status: String,
    uploaded_at: Option<String>,
    matched_at: Option<String>,
    error: Option<String>,
}

#[derive(Clone)]
struct Item {
    id: i64,
    call: String,
    adif: String,
    hash: String,
    prev: Option<Prev>,
}

struct Plan {
    send: Vec<Item>,
    problems: Vec<(Item, String)>,
    gone: Vec<Prev>,
    current: usize,
    held: usize,
}

fn prev_map(c: &rusqlite::Connection) -> Vec<Prev> {
    let Ok(mut st) = c.prepare("SELECT * FROM clublog_qsos") else {
        return vec![];
    };
    let Ok(rows) = st.query_map([], |r| {
        let t = |n: &str| r.get_ref(n).map(crate::db::text).ok().flatten();
        Ok(Prev {
            qso_id: r.get("qso_id")?,
            call: t("call").unwrap_or_default(),
            qsoid: t("qsoid"),
            hash: t("hash").unwrap_or_default(),
            status: t("status").unwrap_or_default(),
            uploaded_at: t("uploaded_at"),
            matched_at: t("matched_at"),
            error: t("error"),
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

/// `record(cfg, r)`: the callsign, the ADIF and its hash.
fn record(stations: &[Station], f: &LogRow) -> Res<(String, String, String)> {
    let r = &f.row;
    let st = stations
        .iter()
        .find(|s| s.id == r.station)
        .expect("a station of the profile");
    let adif = qrz_adif(
        &clublog_fields(
            &row_of(r),
            r.lotw_qsl,
            r.lotw_qsl_date.as_deref(),
            &st.callsign,
            f.card.as_ref(),
        )
        .map_err(|e| e.to_string())?,
    );
    let hash = sha1_hex(&adif);
    Ok((st.callsign.to_uppercase(), adif, hash))
}

/// What Club Log should get, and what should come off it.
fn plan(svc: &Svc, retry_errors: bool) -> Res<Plan> {
    let prev = prev_map(svc.c);
    let by_id: HashMap<i64, &Prev> = prev.iter().map(|p| (p.qso_id, p)).collect();
    let mut out = Plan {
        send: vec![],
        problems: vec![],
        gone: vec![],
        current: 0,
        held: 0,
    };
    let mut seen = std::collections::HashSet::new();
    let now = crate::lotw::now_ms();
    for f in log_rows(svc.c, None).map_err(|e| e.to_string())? {
        let r = &f.row;
        // damaged: left out, and never taken for one that was deleted
        if !r.readable() {
            seen.insert(r.id);
            continue;
        }
        if off_reason(&svc.stations, r).is_some() {
            continue;
        }
        seen.insert(r.id);
        let (call, adif, hash) = record(&svc.stations, &f)?;
        let p = by_id.get(&r.id).map(|p| (*p).clone());
        let item = Item {
            id: r.id,
            call: call.clone(),
            adif,
            hash: hash.clone(),
            prev: p.clone(),
        };
        if let Some(bad) = upload_problem(&r.full_fields(), now) {
            if p.as_ref()
                .is_some_and(|p| p.hash == hash && p.status == "error")
            {
                out.held += 1;
            } else {
                out.problems.push((item, bad));
            }
            continue;
        }
        if p.as_ref().is_some_and(|p| {
            p.hash == hash && p.call == call && (p.status == "uploaded" || !retry_errors)
        }) {
            out.current += 1;
            continue;
        }
        out.send.push(item);
    }
    for p in &prev {
        if !seen.contains(&p.qso_id) {
            out.gone.push(p.clone());
        }
    }
    Ok(out)
}

/// `clublogSync`. Err is what the TypeScript throws.
pub fn clublog_sync(svc: &Svc, opts: &RunOpts) -> Res<Value> {
    let Some(token) = svc.clublog_token() else {
        return Err("Club Log is not linked: set CLUBLOG_TOKEN".into());
    };
    let hold = svc
        .get_state("clublog.hold_until")
        .filter(|h| !h.is_empty());
    if let Some(h) = &hold
        && w1giv_core::adif::iso_ms(h).is_some_and(|t| t > super::common::clock())
    {
        return Err(format!(
            "Club Log asked to wait: waiting until {} UTC",
            h.chars().skip(11).take(5).collect::<String>()
        ));
    }
    if !opts.manual && svc.get_state("clublog.refused_token").as_deref() == Some(&token_id(&token))
    {
        return Err(
            "Club Log refused the token earlier: replace CLUBLOG_TOKEN, or sync by hand to try it again"
                .into(),
        );
    }
    if let Some(none) = svc.no_stations() {
        return Err(none);
    }
    if !svc
        .log()
        .try_lock("clublog", 120)
        .map_err(|e| e.message())?
    {
        return Err("another Club Log sync is running (lock in the state table)".into());
    }
    let lock = crate::locks::Guard::new(svc.c, "clublog");
    let r = run(svc, &token, opts);
    drop(lock);
    Ok(r)
}

type Obj = Map<String, Value>;

struct Runner<'a, 'b> {
    svc: &'a Svc<'b>,
    token: String,
    gap: u64,
    requests: u32,
}

impl Runner<'_, '_> {
    fn call(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, CErr> {
        if self.requests > 0 {
            sleep(self.gap);
        }
        self.requests += 1;
        request(self.svc, &self.token, method, path, body)
    }
}

fn n(o: &Obj, k: &str) -> i64 {
    o.get(k).and_then(Value::as_i64).unwrap_or(0)
}

fn add(o: &mut Obj, k: &str, d: i64) {
    let v = n(o, k) + d;
    o.insert(k.into(), json!(v));
}

fn upsert(svc: &Svc, r: &Prev, warning: Option<&str>, at: &str) {
    let _ = svc.c.execute(
        "INSERT INTO clublog_qsos (qso_id, call, qsoid, hash, status, uploaded_at, error, warning, matched_at, at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(qso_id) DO UPDATE SET call = excluded.call, qsoid = excluded.qsoid, hash = excluded.hash,
         status = excluded.status, uploaded_at = excluded.uploaded_at, error = excluded.error, warning = excluded.warning, matched_at = excluded.matched_at, at = excluded.at",
        rusqlite::params![
            r.qso_id, r.call, r.qsoid, r.hash, r.status, r.uploaded_at, r.error, warning, r.matched_at, at
        ],
    );
}

fn queue_delete(svc: &Svc, qsoid: &str, call: &str, at: &str) {
    let _ = svc.c.execute(
        "INSERT OR IGNORE INTO clublog_deletes (qsoid, call, at) VALUES (?, ?, ?)",
        rusqlite::params![qsoid, call, at],
    );
}

fn run(svc: &Svc, token: &str, opts: &RunOpts) -> Value {
    let mut res: Obj = Map::new();
    res.insert("ok".into(), json!(true));
    res.insert("started".into(), json!(now_iso()));
    res.insert("finished".into(), json!(""));
    for k in [
        "uploaded",
        "duplicates",
        "refused",
        "left",
        "deleted",
        "matched",
        "unmatched",
    ] {
        res.insert(k.into(), json!(0));
    }
    let mut rn = Runner {
        svc,
        token: token.to_string(),
        gap: opts.gap_ms.unwrap_or_else(|| gap(svc.app, GAP_MS)),
        requests: 0,
    };
    let mut reasons: indexmap::IndexMap<String, i64> = indexmap::IndexMap::new();
    let mut bad_calls: indexmap::IndexMap<String, String> = indexmap::IndexMap::new();
    let body = (|| -> Result<(), CErr> {
        let p = plan(svc, opts.retry_errors)?;
        let at = now_iso();
        // a QSO that cannot go: said once, not sent; an old copy comes off
        for (it, why) in &p.problems {
            let why = format!("Not sent: {why}");
            if let Some(q) = it.prev.as_ref().and_then(|p| p.qsoid.as_ref()) {
                queue_delete(svc, q, &it.prev.as_ref().unwrap().call, &at);
            }
            upsert(
                svc,
                &Prev {
                    qso_id: it.id,
                    call: it.call.clone(),
                    qsoid: None,
                    hash: it.hash.clone(),
                    status: "error".into(),
                    uploaded_at: it.prev.as_ref().and_then(|p| p.uploaded_at.clone()),
                    matched_at: it.prev.as_ref().and_then(|p| p.matched_at.clone()),
                    error: Some(why.clone()),
                },
                None,
                &at,
            );
            *reasons.entry(why).or_insert(0) += 1;
            add(&mut res, "refused", 1);
        }
        // many gone at once is more likely a profile dropped from stations.yaml than a real clear-out
        let many = MASS_DELETE.max((p.current as f64 * 0.05).ceil() as usize);
        if p.gone.len() > many && !opts.allow_deletes {
            res.insert("ok".into(), json!(false));
            res.insert("error".into(), json!(format!(
                "{} QSOs left the log since the last run; nothing was taken off Club Log. If that is right, run w1giv clublog sync --allow-deletes",
                p.gone.len()
            )));
        } else {
            for g in &p.gone {
                if let Some(q) = &g.qsoid {
                    queue_delete(svc, q, &g.call, &at);
                }
                let _ = svc
                    .c
                    .execute("DELETE FROM clublog_qsos WHERE qso_id = ?", [g.qso_id]);
            }
        }
        let cap = opts.cap.unwrap_or(UPLOAD_CAP);
        let send: Vec<&Item> = p.send.iter().take(cap).collect();
        res.insert("left".into(), json!(p.send.len()));
        let mut by_call: indexmap::IndexMap<String, Vec<&Item>> = indexmap::IndexMap::new();
        for it in send {
            by_call.entry(it.call.clone()).or_default().push(it);
        }
        for (cs, items) in &by_call {
            for chunk in items.chunks(BATCH) {
                let qsos: Vec<Value> = chunk
                    .iter()
                    .map(|it| json!({ "call": cs, "adif": it.adif }))
                    .collect();
                let reply = match rn.call("POST", "/qso/batch", Some(&json!({ "qsos": qsos }))) {
                    Ok(v) => v,
                    Err(e) if e.status == 403 => {
                        bad_calls.insert(cs.clone(), e.msg);
                        break;
                    }
                    Err(e) => return Err(e),
                };
                let results: Vec<Value> = reply
                    .get("results")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if results.len() != chunk.len() {
                    return Err(CErr::plain(format!(
                        "Club Log answered {} results for {} QSOs",
                        results.len(),
                        chunk.len()
                    )));
                }
                let when = now_iso();
                svc.c
                    .execute_batch("BEGIN IMMEDIATE")
                    .map_err(|e| e.to_string())?;
                for (k, it) in chunk.iter().enumerate() {
                    let r = &results[k];
                    let st = r
                        .get("status")
                        .map(js_string)
                        .unwrap_or_default()
                        .to_lowercase();
                    let st = if r.get("status").is_none_or(Value::is_null) {
                        String::new()
                    } else {
                        st
                    };
                    let qsoid = match r.get("qsoid") {
                        None | Some(Value::Null) => None,
                        Some(v) => Some(js_string(v)).filter(|s| !s.is_empty()),
                    };
                    add(&mut res, "left", -1);
                    let prev = it.prev.as_ref();
                    // marked only as it was read: another run may have written this row meanwhile
                    let cur: Option<(String, String, Option<String>)> = svc
                        .c
                        .query_row(
                            "SELECT hash, status, qsoid FROM clublog_qsos WHERE qso_id = ?",
                            [it.id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .ok();
                    if cur.is_some_and(|(hash, status, qsoid)| {
                        prev.is_none_or(|p| {
                            p.hash != hash || p.status != status || p.qsoid != qsoid
                        })
                    }) {
                        continue;
                    }
                    if st == "created" || st == "updated" || st == "duplicate" {
                        let keep = prev.filter(|p| &p.call == cs).and_then(|p| p.qsoid.clone());
                        // an edit Club Log took as a new contact: its old copy comes off (unless it is the same one)
                        if let (Some(p), Some(q)) = (prev, &qsoid)
                            && p.qsoid.as_ref().is_some_and(|o| !o.is_empty() && o != q)
                        {
                            queue_delete(svc, p.qsoid.as_ref().unwrap(), &p.call, &when);
                        }
                        if let Some(p) = prev
                            && p.qsoid.as_ref().is_some_and(|o| !o.is_empty())
                            && &p.call != cs
                            && qsoid.is_none()
                        {
                            queue_delete(svc, p.qsoid.as_ref().unwrap(), &p.call, &when);
                        }
                        let warning = r
                            .get("warning")
                            .filter(|w| super::common::truthy(w))
                            .map(|w| slice(&js_string(w), 300));
                        upsert(
                            svc,
                            &Prev {
                                qso_id: it.id,
                                call: cs.clone(),
                                qsoid: qsoid.or(keep),
                                hash: it.hash.clone(),
                                status: "uploaded".into(),
                                uploaded_at: if st == "duplicate" {
                                    prev.and_then(|p| p.uploaded_at.clone())
                                        .or(Some(when.clone()))
                                } else {
                                    Some(when.clone())
                                },
                                matched_at: prev.and_then(|p| p.matched_at.clone()),
                                error: None,
                            },
                            warning.as_deref(),
                            &when,
                        );
                        add(
                            &mut res,
                            if st == "duplicate" {
                                "duplicates"
                            } else {
                                "uploaded"
                            },
                            1,
                        );
                    } else {
                        let msg = r
                            .get("message")
                            .filter(|m| super::common::truthy(m))
                            .map(js_string)
                            .unwrap_or_else(|| {
                                format!(
                                    "Club Log answered {}",
                                    if st.is_empty() { "nothing" } else { &st }
                                )
                            });
                        let why = slice(&redact(&msg, token, "[token]"), 300);
                        upsert(
                            svc,
                            &Prev {
                                qso_id: it.id,
                                call: cs.clone(),
                                qsoid: prev.and_then(|p| p.qsoid.clone()),
                                hash: it.hash.clone(),
                                status: "error".into(),
                                uploaded_at: prev.and_then(|p| p.uploaded_at.clone()),
                                matched_at: prev.and_then(|p| p.matched_at.clone()),
                                error: Some(why.clone()),
                            },
                            None,
                            &when,
                        );
                        *reasons.entry(why).or_insert(0) += 1;
                        add(&mut res, "refused", 1);
                    }
                }
                if let Err(e) = svc.c.execute_batch("COMMIT") {
                    if !svc.c.is_autocommit() {
                        let _ = svc.c.execute_batch("ROLLBACK");
                    }
                    return Err(CErr::plain(e.to_string()));
                }
            }
        }
        let deleted = send_deletes(&mut rn, svc)?;
        res.insert("deleted".into(), json!(deleted));
        let mut calls: Vec<String> = vec![];
        for s in &svc.stations {
            let c = s.callsign.to_uppercase();
            if !calls.contains(&c) {
                calls.push(c);
            }
        }
        for cs in calls {
            if bad_calls.contains_key(&cs) {
                continue;
            }
            match pull_matches(&mut rn, svc, &cs) {
                Ok((m, u)) => {
                    add(&mut res, "matched", m);
                    add(&mut res, "unmatched", u);
                }
                Err(e) if e.status == 403 => {
                    bad_calls.insert(cs, e.msg);
                }
                Err(e) => return Err(e),
            }
        }
        if rn.requests > 0 {
            svc.set_state("clublog.refused_token", "");
        }
        if !bad_calls.is_empty() {
            res.insert("ok".into(), json!(false));
            let mut parts: Vec<String> = vec![];
            if let Some(e) = res
                .get("error")
                .and_then(Value::as_str)
                .filter(|e| !e.is_empty())
            {
                parts.push(e.to_string());
            }
            parts.extend(bad_calls.iter().map(|(c, m)| format!("{c}: {m}")));
            res.insert("error".into(), json!(parts.join("; ")));
        }
        Ok(())
    })();
    if let Err(e) = body {
        res.insert("ok".into(), json!(false));
        res.insert("error".into(), json!(redact(&e.msg, token, "[token]")));
        if e.status == 401 {
            svc.set_state("clublog.refused_token", &token_id(token));
        }
        if e.status == 429 {
            let at = crate::lotw::now_ms() + e.retry_after_s.unwrap_or(300) * 1000;
            svc.set_state("clublog.hold_until", &w1giv_core::log::iso_from_ms(at));
        }
    }
    res.insert("finished".into(), json!(now_iso()));
    if !reasons.is_empty() {
        let detail = json!({ "reasons": reasons.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<String, Value>>() });
        svc.event(
            "clublog",
            false,
            &format!("Club Log: {} QSOs refused", n(&res, "refused")),
            Some(&detail),
        );
    }
    let parts = [
        format!("{} uploaded", n(&res, "uploaded")),
        format!("{} already there", n(&res, "duplicates")),
        format!("{} refused", n(&res, "refused")),
        format!("{} left", n(&res, "left")),
        format!("{} deleted", n(&res, "deleted")),
        format!("{} new matches", n(&res, "matched")),
    ];
    let error = res.get("error").and_then(Value::as_str).map(String::from);
    let detail = Value::Object(res.clone());
    svc.event(
        "clublog",
        res["ok"].as_bool().unwrap_or(false) && n(&res, "refused") == 0,
        &format!(
            "Club Log: {}{}",
            parts.join(", "),
            error.map(|e| format!("; stopped: {e}")).unwrap_or_default()
        ),
        Some(&detail),
    );
    svc.set_state(
        "clublog.last",
        &w1giv_core::jsutil::to_json(&detail).unwrap_or_default(),
    );
    detail
}

/// Send the queued deletes, except a qsoid a QSO here still holds.
fn send_deletes(rn: &mut Runner, svc: &Svc) -> Result<i64, CErr> {
    let _ = svc.c.execute_batch(
        "DELETE FROM clublog_deletes WHERE qsoid IN (SELECT qsoid FROM clublog_qsos WHERE qsoid IS NOT NULL)",
    );
    let ids: Vec<String> = {
        let mut q = svc
            .c
            .prepare("SELECT qsoid FROM clublog_deletes ORDER BY id")
            .map_err(|e| e.to_string())?;
        q.query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect()
    };
    let mut total = 0;
    for chunk in ids.chunks(BATCH) {
        // deleted or not found: either way it is not on Club Log any more
        let qsoids: Vec<Value> = chunk
            .iter()
            .map(|q| {
                if digits(q) {
                    let f = w1giv_core::jsutil::number(q);
                    if f.abs() < 9e15 {
                        json!(f as i64)
                    } else {
                        serde_json::to_value(w1giv_core::jsutil::Num(f)).unwrap_or(json!(q))
                    }
                } else {
                    json!(q)
                }
            })
            .collect();
        rn.call("POST", "/qso/deletions", Some(&json!({ "qsoids": qsoids })))?;
        for q in chunk {
            let _ = svc
                .c
                .execute("DELETE FROM clublog_deletes WHERE qsoid = ?", [q]);
        }
        total += chunk.len() as i64;
    }
    Ok(total)
}

fn pick(o: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = o.get(*k)
            && !v.is_null()
        {
            let s = js_string(v);
            if !trim(&s).is_empty() {
                return trim(&s).to_string();
            }
        }
    }
    String::new()
}

/// A Club Log band ("20", "20m", 70 for 70 cm) as the log writes it ("20M", "70CM").
pub fn log_band(b: &str) -> String {
    let v: String = trim(b)
        .to_uppercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let numeric = !v.is_empty()
        && v.chars().all(|c| c.is_ascii_digit() || c == '.')
        && v.matches('.').count() <= 1
        && !v.starts_with('.')
        && !v.ends_with('.');
    if numeric {
        if ["70", "23", "13"].contains(&v.as_str()) {
            format!("{v}CM")
        } else {
            format!("{v}M")
        }
    } else {
        v
    }
}

/// The QSO a Club Log match is about: same callsign's stations, call, band, mode group, within 15 minutes.
fn match_row(svc: &Svc, own_call: &str, m: &Value) -> Option<QsoRow> {
    let call = pick(m, &["dxcall", "call", "callsign", "worked"]).to_uppercase();
    let when = pick(m, &["qsodate", "datetime", "qso_datetime", "time", "date"]);
    let JsDate::Ms(t) = parse_js_date(&when, svc.tz.as_deref()) else {
        return None;
    };
    if call.is_empty() {
        return None;
    }
    let iso = w1giv_core::log::iso_from_ms(t);
    let mut rec = w1giv_core::adif::AdifRecord::new();
    rec.insert("CALL".into(), call);
    rec.insert("QSO_DATE".into(), iso[..10].replace('-', ""));
    rec.insert("TIME_ON".into(), iso[11..19].replace(':', ""));
    rec.insert("BAND".into(), log_band(&pick(m, &["band"])));
    rec.insert("MODE".into(), pick(m, &["mode"]).to_uppercase());
    rec.insert("SUBMODE".into(), pick(m, &["submode"]).to_uppercase());
    let c = core(&rec)?;
    let stations: Vec<&str> = svc
        .stations
        .iter()
        .filter(|s| s.callsign.to_uppercase() == own_call)
        .map(|s| s.id.as_str())
        .collect();
    if stations.is_empty() {
        return None;
    }
    let at = |ms: i64| w1giv_core::log::iso_from_ms(ms).replace(".000Z", "Z");
    let sql = format!(
        "SELECT * FROM qsos WHERE station IN ({}) AND call = ? AND band = ? AND ts BETWEEN ? AND ?",
        stations.iter().map(|_| "?").collect::<Vec<_>>().join(",")
    );
    let mut args: Vec<String> = stations.iter().map(|s| s.to_string()).collect();
    args.extend([
        c.call.clone(),
        c.band.clone(),
        at(t - MATCH_MS),
        at(t + MATCH_MS),
    ]);
    let mut q = svc.c.prepare(&sql).ok()?;
    let found: Vec<QsoRow> = q
        .query_map(rusqlite::params_from_iter(args.iter()), QsoRow::from_row)
        .ok()?
        .filter_map(Result::ok)
        .collect();
    // a mode Club Log names that the log does not know still matches on time; a known one must be the same group
    let mut hits: Vec<QsoRow> = found
        .into_iter()
        .filter(|r| !r.is_busted() && (c.mode.is_empty() || r.mode_group == c.mode_group))
        .collect();
    hits.sort_by_key(|r| {
        w1giv_core::adif::timestamp_ms(&r.ts)
            .map(|x| (x - t).abs())
            .unwrap_or(i64::MAX)
    });
    hits.into_iter().next()
}

/// `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn pull_matches(rn: &mut Runner, svc: &Svc, cs: &str) -> Result<(i64, i64), CErr> {
    let key = format!("clublog.{cs}.matches_since");
    let last = svc.get_state(&key).filter(|v| !v.is_empty());
    let started = now_iso();
    let mut q: Vec<(String, String)> = vec![("limit".into(), "5000".into())];
    // a day of overlap, as Club Log advises, so a match made during the last look is not missed
    if let Some(l) = last {
        let t = match parse_js_date(&l, svc.tz.as_deref()) {
            JsDate::Ms(t) => t,
            _ => return Err(CErr::plain("Invalid time value".into())),
        };
        q.push((
            "since".into(),
            w1giv_core::log::iso_from_ms(t - 86_400_000).replace(".000Z", "Z"),
        ));
    }
    let (mut matched, mut unmatched) = (0, 0);
    let mut cursor: Option<String> = None;
    loop {
        if let Some(c) = &cursor {
            match q.iter_mut().find(|(k, _)| k == "cursor") {
                Some(slot) => slot.1 = c.clone(),
                None => q.push(("cursor".into(), c.clone())),
            }
        }
        let qs = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(q.iter())
            .finish();
        let page = rn.call(
            "GET",
            &format!("/logs/{}/matches?{qs}", encode_uri_component(cs)),
            None,
        )?;
        for m in page
            .get("matches")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let Some(r) = match_row(svc, cs, &m) else {
                unmatched += 1;
                continue;
            };
            let n = svc
                .c
                .execute(
                    "UPDATE clublog_qsos SET matched_at = ? WHERE qso_id = ? AND matched_at IS NULL",
                    rusqlite::params![started, r.id],
                )
                .map_err(|e| e.to_string())?;
            if n > 0 {
                matched += 1;
            }
        }
        cursor = page
            .get("next_cursor")
            .filter(|c| super::common::truthy(c))
            .map(js_string);
        if cursor.is_none() {
            break;
        }
    }
    svc.set_state(&key, &started);
    Ok((matched, unmatched))
}

#[allow(dead_code)]
fn _unused(_: &Log) {}
