//! QRZ Logbook sync (`src/qrzlog/client.ts`, `record.ts`, `sync.ts`): one logbook per station profile, each with its own
//! API key (`QRZ_LOGBOOKS`). A run per linked station: STATUS, INSERT every QSO that needs it one at a time, DELETE the
//! ones that left, then FETCH the confirmations since the last good pull.

use super::common::{Res, Svc, digits, gap, now_iso, redact, send, sleep, slice, user_agent};
use crate::db::QsoRow;
use crate::log::{Log, QrzPatch};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;
use w1giv_core::adif::{AdifRecord, parse_adif_str};
use w1giv_core::config::Station;
use w1giv_core::jsutil::trim;
use w1giv_core::qso::{core, upload_problem};
use w1giv_core::records::{Row, qrz_adif, qrz_fields, sha1_hex};

/// QSOs uploaded per run, all books together.
pub const UPLOAD_CAP: i64 = 1000;
/// A QRZ confirmation matches a QSO on the same station, call, band and mode group, starting within this.
pub const QRZ_MATCH_MS: i64 = 15 * 60 * 1000;

/// What `qrzPost` made of an answer.
pub struct Reply {
    pub result: String,
    pub reason: Option<String>,
    pub logid: Option<String>,
    pub count: Option<i64>,
    pub records: Vec<AdifRecord>,
    pub raw: HashMap<String, String>,
}

fn unescape_html(s: &str) -> String {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"&(lt|gt|quot|#39|apos|amp);").unwrap());
    RE.replace_all(s, |c: &regex::Captures| {
        match &c[1] {
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            "#39" | "apos" => "'",
            _ => "&",
        }
        .to_string()
    })
    .into_owned()
}

/// `decodeURIComponent`, or none when it throws.
fn decode_uri_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = |x: u8| (x as char).to_digit(16);
            let (a, c) = (
                b.get(i + 1).and_then(|x| h(*x)),
                b.get(i + 2).and_then(|x| h(*x)),
            );
            out.push((a? * 16 + c?) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A value as sent: URL-decoded only when it is URL-encoded (QRZ's reasons come with plain spaces).
fn value(v: &str) -> String {
    static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"%[0-9A-Fa-f]{2}").unwrap());
    if !HEX.is_match(v) {
        return v.to_string();
    }
    decode_uri_component(&v.replace('+', " ")).unwrap_or_else(|| v.to_string())
}

/// `text.trim().split(/&(?=[A-Z][A-Z0-9_]*=)/)` into key and value.
fn pairs(text: &str) -> Vec<(String, String)> {
    let t = trim(text);
    let b = t.as_bytes();
    let starts_key = |at: usize| -> bool {
        let mut i = at;
        if !b.get(i).is_some_and(u8::is_ascii_uppercase) {
            return false;
        }
        i += 1;
        while b
            .get(i)
            .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
        {
            i += 1;
        }
        b.get(i) == Some(&b'=')
    };
    let mut parts: Vec<&str> = vec![];
    let mut from = 0;
    for i in 0..b.len() {
        if b[i] == b'&' && starts_key(i + 1) {
            parts.push(&t[from..i]);
            from = i + 1;
        }
    }
    parts.push(&t[from..]);
    let mut out: Vec<(String, String)> = vec![];
    for p in parts {
        let Some(i) = p.find('=') else { continue };
        if i == 0 {
            continue;
        }
        let (k, v) = (p[..i].to_string(), p[i + 1..].to_string());
        match out.iter_mut().find(|(n, _)| *n == k) {
            Some(slot) => slot.1 = v,
            None => out.push((k, v)),
        }
    }
    out
}

/// `parseReply`.
pub fn parse_reply(text: &str) -> Reply {
    let raw0 = pairs(text);
    let mut raw: indexmap::IndexMap<String, String> = indexmap::IndexMap::new();
    for (k, v) in &raw0 {
        raw.insert(k.clone(), if k == "ADIF" { v.clone() } else { value(v) });
    }
    // STATUS puts the book's details in DATA, itself key=value pairs
    if let Some(d) = raw.get("DATA").filter(|d| d.contains('=')).cloned() {
        for (k, v) in pairs(&d) {
            if !raw.contains_key(&k) {
                raw.insert(k, value(&v));
            }
        }
    }
    let mut records = vec![];
    if let Some((_, adif)) = raw0.iter().find(|(k, _)| k == "ADIF") {
        let mut a = adif.clone();
        if !a.contains('<') && !a.contains("&lt;") {
            a = value(&a);
        }
        records = parse_adif_str(&unescape_html(&a)).records;
    }
    let count = raw
        .get("COUNT")
        .filter(|c| digits(trim(c)))
        .and_then(|c| trim(c).parse::<i64>().ok());
    let pick = |k: &str| {
        raw.get(k)
            .map(|v| trim(v).to_string())
            .filter(|v| !v.is_empty())
    };
    Reply {
        result: trim(
            raw.get("RESULT")
                .or_else(|| raw.get("STATUS"))
                .map(String::as_str)
                .unwrap_or(""),
        )
        .to_uppercase(),
        reason: pick("REASON"),
        logid: pick("LOGID").or_else(|| pick("LOGIDS")),
        count,
        records,
        raw: raw.into_iter().collect(),
    }
}

pub fn is_auth(r: &Reply) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)invalid api key|api key (is )?(invalid|required)|access denied").unwrap()
    });
    r.result == "AUTH"
        || r.raw
            .get("STATUS")
            .is_some_and(|s| s.to_uppercase() == "AUTH")
        || RE.is_match(r.reason.as_deref().unwrap_or(""))
}

pub fn is_duplicate(r: &Reply) -> bool {
    r.reason
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
        .contains("duplicate")
}

/// The QRZ logbook address (`QRZ_LOGBOOK_URL`).
fn api(svc: &Svc) -> String {
    svc.app
        .settings
        .var("QRZ_LOGBOOK_URL")
        .filter(|v| !v.is_empty())
        .unwrap_or("https://logbook.qrz.com/api")
        .to_string()
}

/// `qrzPost`: the key goes in the form body only.
pub fn qrz_post(svc: &Svc, key: &str, form: &[(&str, &str)]) -> Res<Reply> {
    let mut body = url::form_urlencoded::Serializer::new(String::new());
    body.append_pair("KEY", key);
    for (k, v) in form {
        body.append_pair(k, v);
    }
    let body = body.finish();
    if form
        .iter()
        .any(|(k, v)| *k == "ACTION" && matches!(*v, "INSERT" | "DELETE"))
    {
        svc.own("qrz")?;
    }
    let ua = user_agent(svc.app);
    let r = send(Duration::from_secs(30), |c| {
        c.post(api(svc))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("User-Agent", ua)
            .body(body)
    })
    .map_err(|e| format!("QRZ did not answer: {}", redact(&e, key, "[key]")))?;
    if !r.ok() {
        return Err(format!("QRZ answered HTTP {}", r.status));
    }
    Ok(parse_reply(&r.text))
}

pub fn key_hint(key: &str) -> String {
    let u: Vec<u16> = key.encode_utf16().collect();
    format!(
        "…{}",
        String::from_utf16_lossy(&u[u.len().saturating_sub(4)..])
    )
}

/// Linked stations, in stations.yaml order.
pub fn linked_stations<'a>(svc: &'a Svc, books: &HashMap<String, String>) -> Vec<&'a Station> {
    svc.stations
        .iter()
        .filter(|s| books.get(&s.id).is_some_and(|k| !k.is_empty()))
        .collect()
}

pub struct RunOpts {
    pub station: Option<String>,
    pub retry_errors: bool,
    pub delay_ms: Option<u64>,
    pub cap: Option<i64>,
}

type Obj = Map<String, Value>;

fn count_new(c: &rusqlite::Connection, station: &str) -> i64 {
    c.query_row(
        "SELECT COUNT(*) n FROM qsos WHERE station = ? AND qrz_status = 'new'",
        [station],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn num(o: &Obj, k: &str) -> i64 {
    o.get(k).and_then(Value::as_i64).unwrap_or(0)
}

fn bump(o: &mut Obj, k: &str) {
    let n = num(o, k) + 1;
    o.insert(k.into(), json!(n));
}

/// `qrzSync`: the whole QRZ sync under its own lock. Err is what the TypeScript throws.
pub fn qrz_sync(svc: &Svc, opts: &RunOpts) -> Res<Value> {
    let locked = svc.log().try_lock("qrz", 120).map_err(|e| e.message())?;
    if !locked {
        return Err("another QRZ sync is running (lock in the state table)".into());
    }
    let lock = crate::locks::Guard::new(svc.c, "qrz");
    let r = locked_run(svc, opts);
    drop(lock);
    r
}

fn locked_run(svc: &Svc, opts: &RunOpts) -> Res<Value> {
    let started = now_iso();
    let keys = svc.qrz_books();
    let mut list = linked_stations(svc, &keys);
    if let Some(id) = &opts.station {
        list.retain(|s| &s.id == id);
    }
    // an edit since the last run sends that QSO again
    svc.log().qrz_refresh(None).map_err(|e| e.message())?;
    if opts.retry_errors {
        for st in &list {
            let _ = svc.c.execute(
                "UPDATE qsos SET qrz_status = 'new', qrz_error = NULL WHERE station = ? AND qrz_status = 'error'",
                [&st.id],
            );
        }
    }
    let mut budget = opts.cap.unwrap_or(UPLOAD_CAP);
    let mut out: Vec<Value> = vec![];
    for st in list {
        let key = keys[&st.id].clone();
        let mut run: Obj = Map::new();
        run.insert("station".into(), json!(st.id));
        for (k, v) in [
            ("ok", json!(true)),
            ("uploaded", json!(0)),
            ("duplicates", json!(0)),
            ("errors", json!(0)),
            ("left", json!(0)),
            ("confirmed", json!(0)),
            ("matched", json!(0)),
            ("unmatched", json!(0)),
        ] {
            run.insert(k.into(), v);
        }
        let step = (|| -> Res<()> {
            check_book(svc, st, &key)?;
            let mut tried = 0i64;
            let up = upload_book(svc, st, &key, budget, &mut run, &mut tried, opts);
            budget -= tried;
            up?;
            let (confirmed, matched, unmatched) = pull_book(svc, st, &key)?;
            run.insert("confirmed".into(), json!(confirmed));
            run.insert("matched".into(), json!(matched));
            run.insert("unmatched".into(), json!(unmatched));
            Ok(())
        })();
        if let Err(e) = step {
            run.insert("ok".into(), json!(false));
            run.insert("error".into(), json!(redact(&e, &key, "[key]")));
            run.insert("left".into(), json!(count_new(svc.c, &st.id)));
            if num(&run, "errors") > 0 {
                svc.event(
                    "qrz",
                    false,
                    &format!(
                        "QRZ {}: {} QSOs refused before the book stopped",
                        st.id,
                        num(&run, "errors")
                    ),
                    None,
                );
            }
        }
        let n = |k: &str| num(&run, k);
        let deleted = n("deleted");
        let error = run.get("error").and_then(Value::as_str).map(String::from);
        let ok = run["ok"].as_bool().unwrap_or(false);
        let summary = format!(
            "{}: {} uploaded, {} already in QRZ, {} refused, {} left{}; {} new confirmations, {} QRZ records not in the log{}",
            st.id,
            n("uploaded"),
            n("duplicates"),
            n("errors"),
            n("left"),
            if deleted > 0 {
                format!(", {deleted} deleted")
            } else {
                String::new()
            },
            n("confirmed"),
            n("unmatched"),
            error
                .as_ref()
                .map(|e| format!("; stopped: {e}"))
                .unwrap_or_default()
        );
        let detail = Value::Object(run.clone());
        svc.event(
            "qrz",
            ok && n("errors") == 0,
            &format!("QRZ {summary}"),
            Some(&detail),
        );
        let mut last: Obj = Map::new();
        last.insert("at".into(), json!(now_iso()));
        for (k, v) in &run {
            last.insert(k.clone(), v.clone());
        }
        svc.set_state(
            &format!("qrz.{}.last", st.id),
            &w1giv_core::jsutil::to_json(&Value::Object(last)).unwrap_or_default(),
        );
        out.push(detail);
    }
    let res = json!({
        "ok": out.iter().all(|b| b["ok"].as_bool().unwrap_or(false)),
        "books": out,
        "started": started,
        "finished": now_iso(),
    });
    svc.set_state(
        "qrz.last",
        &w1giv_core::jsutil::to_json(&res).unwrap_or_default(),
    );
    Ok(res)
}

fn s_of(r: &Reply, k: &str) -> Option<String> {
    r.raw
        .get(k)
        .map(|v| trim(v).to_string())
        .filter(|v| !v.is_empty())
}

/// STATUS: a bad key stops the book here; a good one notes the book's call and size.
fn check_book(svc: &Svc, st: &Station, key: &str) -> Res<()> {
    let r = qrz_post(svc, key, &[("ACTION", "STATUS")])?;
    if is_auth(&r) {
        return Err(format!(
            "QRZ refused the API key for {}{}",
            st.id,
            r.reason
                .as_ref()
                .map(|x| format!(" ({})", redact(x, key, "[key]")))
                .unwrap_or_default()
        ));
    }
    if r.result != "OK" {
        return Err(format!(
            "QRZ STATUS failed: {}",
            redact(r.reason.as_deref().unwrap_or(&r.result), key, "[key]")
        ));
    }
    let numv = |k: &str| {
        r.raw
            .get(k)
            .filter(|v| digits(trim(v)))
            .and_then(|v| trim(v).parse::<i64>().ok())
    };
    let mut info: Obj = Map::new();
    if let Some(c) = s_of(&r, "CALLSIGN")
        .map(|c| c.to_uppercase())
        .or_else(|| s_of(&r, "OWNER").map(|c| c.to_uppercase()))
    {
        info.insert("callsign".into(), json!(c));
    }
    if let Some(n) = numv("COUNT") {
        info.insert("count".into(), json!(n));
    }
    if let Some(n) = numv("CONFIRMED") {
        info.insert("confirmed".into(), json!(n));
    }
    if let Some(d) = s_of(&r, "START_DATE") {
        info.insert("startDate".into(), json!(d));
    }
    if let Some(d) = s_of(&r, "END_DATE") {
        info.insert("endDate".into(), json!(d));
    }
    info.insert("checkedAt".into(), json!(now_iso()));
    svc.set_state(
        &format!("qrz.{}.book", st.id),
        &w1giv_core::jsutil::to_json(&Value::Object(info)).unwrap_or_default(),
    );
    Ok(())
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

/// Upload a book's queue, counting into `run` as it goes (an AUTH or network stop keeps what was done).
fn upload_book(
    svc: &Svc,
    st: &Station,
    key: &str,
    budget: i64,
    run: &mut Obj,
    count: &mut i64,
    opts: &RunOpts,
) -> Res<()> {
    let total = count_new(svc.c, &st.id);
    let rows: Vec<QsoRow> = if budget > 0 {
        let mut q = svc
            .c
            .prepare(
                "SELECT * FROM qsos WHERE station = ? AND qrz_status = 'new' ORDER BY ts LIMIT ?",
            )
            .map_err(|e| e.to_string())?;
        q.query_map(rusqlite::params![st.id, budget], QsoRow::from_row)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter(QsoRow::readable)
            .collect()
    } else {
        vec![]
    };
    run.insert("left".into(), json!(total));
    let mut reasons: indexmap::IndexMap<String, i64> = indexmap::IndexMap::new();
    // QRZ refuses a record whose STATION_CALLSIGN is not the book's call: the book's call comes from STATUS
    let call = svc.log().qrz_call(st);
    delete_gone(svc, st, key, run, opts)?;
    let delay = opts.delay_ms.unwrap_or_else(|| gap(svc.app, 300));
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            sleep(delay);
        }
        let adif = qrz_adif(&qrz_fields(&row_of(row), &call).map_err(|e| e.to_string())?);
        let hash = sha1_hex(&adif);
        let bad = upload_problem(&row.full_fields(), crate::lotw::now_ms());
        if let Some(bad) = bad {
            let _ = svc.log().set_qrz(
                row.id,
                &QrzPatch {
                    status: "error".into(),
                    error: Some(Some(format!("Not sent: {bad}"))),
                    hash: Some(hash),
                    ..Default::default()
                },
            );
            *reasons.entry(bad).or_insert(0) += 1;
            bump(run, "errors");
            let left = num(run, "left") - 1;
            run.insert("left".into(), json!(left));
            continue;
        }
        let mut form: Vec<(&str, &str)> = vec![("ACTION", "INSERT"), ("ADIF", &adif)];
        // QRZ has a version of it already (with no log id, because QRZ only ever said "duplicate"): replace that one
        let replace = row.qrz_logid.as_deref().is_some_and(|v| !v.is_empty())
            || row
                .qrz_uploaded_at
                .as_deref()
                .is_some_and(|v| !v.is_empty());
        if replace {
            form.push(("OPTION", "REPLACE"));
        }
        let r = qrz_post(svc, key, &form).map_err(|e| format!("{e} after {count} QSOs"))?;
        if is_auth(&r) {
            return Err(format!(
                "QRZ refused the API key for {} after {count} QSOs",
                st.id
            ));
        }
        *count += 1;
        let left = num(run, "left") - 1;
        run.insert("left".into(), json!(left));
        let now = now_iso();
        // a QSO confirmed before keeps its confirmation through a replace
        let done = if row
            .qrz_confirmed_at
            .as_deref()
            .is_some_and(|v| !v.is_empty())
        {
            "confirmed"
        } else {
            "uploaded"
        };
        let cur = svc.log().qso(row.id).map_err(|e| e.message())?;
        if cur
            .as_ref()
            .is_none_or(|c| c.station != st.id || c.is_busted())
        {
            // deleted, moved or marked busted while it was on its way: what QRZ just took comes off again
            let took = if r.result == "OK" || r.result == "REPLACE" {
                r.logid.clone()
            } else {
                None
            };
            if let Some(took) = took {
                let seen: bool = svc
                    .c
                    .query_row(
                        "SELECT 1 FROM qrz_deletes WHERE station = ? AND logid = ?",
                        rusqlite::params![st.id, took],
                        |_| Ok(()),
                    )
                    .is_ok();
                if !seen {
                    let _ = svc.c.execute(
                        "INSERT INTO qrz_deletes (station, logid, at) VALUES (?, ?, ?)",
                        rusqlite::params![st.id, took, now],
                    );
                }
            }
            continue;
        }
        // marked only as it was read: another run, or a confirmation pull, may have written it meanwhile
        if cur
            .as_ref()
            .is_some_and(|c| c.qrz_status != row.qrz_status || c.qrz_logid != row.qrz_logid)
        {
            continue;
        }
        if r.result == "OK" || r.result == "REPLACE" {
            let _ = svc.log().set_qrz(
                row.id,
                &QrzPatch {
                    status: done.into(),
                    logid: Some(r.logid.clone().or_else(|| row.qrz_logid.clone())),
                    uploaded_at: Some(now),
                    error: Some(None),
                    hash: Some(hash),
                    ..Default::default()
                },
            );
            bump(run, "uploaded");
        } else if is_duplicate(&r) && !replace {
            let _ = svc.log().set_qrz(
                row.id,
                &QrzPatch {
                    status: done.into(),
                    uploaded_at: Some(row.qrz_uploaded_at.clone().unwrap_or(now)),
                    error: Some(None),
                    hash: Some(hash),
                    ..Default::default()
                },
            );
            bump(run, "duplicates");
        } else {
            let reason = slice(
                &redact(
                    &r.reason.clone().unwrap_or_else(|| {
                        format!(
                            "QRZ answered {}",
                            if r.result.is_empty() {
                                "nothing"
                            } else {
                                &r.result
                            }
                        )
                    }),
                    key,
                    "[key]",
                ),
                300,
            );
            let _ = svc.log().set_qrz(
                row.id,
                &QrzPatch {
                    status: "error".into(),
                    error: Some(Some(reason.clone())),
                    hash: Some(hash),
                    ..Default::default()
                },
            );
            *reasons.entry(reason).or_insert(0) += 1;
            bump(run, "errors");
        }
    }
    if !reasons.is_empty() {
        let detail = json!({ "reasons": reasons.into_iter().map(|(k, v)| (k, json!(v))).collect::<Map<String, Value>>() });
        svc.event(
            "qrz",
            false,
            &format!("QRZ {}: {} QSOs refused", st.id, num(run, "errors")),
            Some(&detail),
        );
    }
    Ok(())
}

/// Take QSOs that left this station (deleted, or moved to another station's book) off its QRZ book.
fn delete_gone(svc: &Svc, st: &Station, key: &str, run: &mut Obj, opts: &RunOpts) -> Res<()> {
    let gone: Vec<(i64, String)> = {
        let mut q = svc
            .c
            .prepare("SELECT id, logid FROM qrz_deletes WHERE station = ? ORDER BY id")
            .map_err(|e| e.to_string())?;
        q.query_map([&st.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect()
    };
    static NOT_FOUND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)not found|no such|invalid logid").unwrap());
    let mut refused: indexmap::IndexMap<String, i64> = indexmap::IndexMap::new();
    for (id, logid) in gone {
        let r = qrz_post(svc, key, &[("ACTION", "DELETE"), ("LOGIDS", &logid)])?;
        if is_auth(&r) {
            return Err(format!("QRZ refused the API key for {}", st.id));
        }
        // OK, or QRZ no longer has it: either way it is off the book
        if r.result == "OK" || NOT_FOUND.is_match(r.reason.as_deref().unwrap_or("")) {
            let _ = svc.c.execute("DELETE FROM qrz_deletes WHERE id = ?", [id]);
            bump(run, "deleted");
        } else {
            let why = slice(
                &redact(
                    &r.reason.clone().unwrap_or_else(|| {
                        format!(
                            "QRZ answered {}",
                            if r.result.is_empty() {
                                "nothing"
                            } else {
                                &r.result
                            }
                        )
                    }),
                    key,
                    "[key]",
                ),
                200,
            );
            *refused.entry(why).or_insert(0) += 1;
        }
        sleep(opts.delay_ms.unwrap_or_else(|| gap(svc.app, 300)));
    }
    // kept for the next run, and said
    if !refused.is_empty() {
        let n: i64 = refused.values().sum();
        let detail = json!({ "reasons": refused.into_iter().map(|(k, v)| (k, json!(v))).collect::<Map<String, Value>>() });
        svc.event(
            "qrz",
            false,
            &format!("QRZ {}: {n} deletes refused, tried again next run", st.id),
            Some(&detail),
        );
    }
    Ok(())
}

/// QRZ's QSL date (YYYYMMDD) as YYYY-MM-DD; today when it gives none.
fn qsl_date(d: Option<&String>) -> String {
    let v = trim(d.map(String::as_str).unwrap_or(""));
    if v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &v[..4], &v[4..6], &v[6..8])
    } else {
        super::common::today()
    }
}

fn pull_book(svc: &Svc, st: &Station, key: &str) -> Res<(i64, i64, i64)> {
    // "since3": every log reads all its confirmations once more, for the states (`take_state`)
    let state_key = format!("qrz.{}.since3", st.id);
    let since = svc.get_state(&state_key).filter(|s| !s.is_empty());
    let run_day = super::common::today();
    let option = match &since {
        Some(s) => format!("MODSINCE:{s};STATUS:CONFIRMED;TYPE:ADIF"),
        // QRZ answers "no records" to STATUS:CONFIRMED;TYPE:ADIF (2027-01-01); ADIF is what it sends anyway
        None => "STATUS:CONFIRMED".to_string(),
    };
    let r = qrz_post(svc, key, &[("ACTION", "FETCH"), ("OPTION", &option)])?;
    if is_auth(&r) {
        return Err(format!(
            "QRZ refused the API key for {} on the confirmation pull",
            st.id
        ));
    }
    static NONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)no (records|results|qsos)|nothing").unwrap());
    let empty = r.records.is_empty()
        && (r.count == Some(0) || NONE.is_match(r.reason.as_deref().unwrap_or("")));
    if r.result != "OK" && !empty {
        return Err(format!(
            "QRZ FETCH failed: {}",
            redact(r.reason.as_deref().unwrap_or(&r.result), key, "[key]")
        ));
    }
    let (mut confirmed, mut matched, mut unmatched) = (0, 0, 0);
    let log = svc.log();
    svc.c
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let body = (|| -> Res<()> {
        for rec in &r.records {
            let status = trim(
                rec.get("APP_QRZLOG_STATUS")
                    .map(String::as_str)
                    .unwrap_or("C"),
            )
            .to_uppercase();
            if status != "C" {
                continue;
            }
            let Some(row) = match_qrz(svc, &st.id, rec) else {
                unmatched += 1;
                continue;
            };
            matched += 1;
            take_state(svc, &row, rec)?;
            let date = qsl_date(rec.get("APP_QRZLOG_QSLDATE"));
            // the log id this log uploaded under stays (it is what a REPLACE targets); else learn QRZ's
            let logid = row.qrz_logid.clone().filter(|v| !v.is_empty()).or_else(|| {
                rec.get("APP_QRZLOG_LOGID")
                    .map(|v| trim(v).to_string())
                    .filter(|v| !v.is_empty())
            });
            // a busted call keeps 'skip'; a QSO waiting to be sent again keeps its place in the queue
            let cur = row.qrz_status.clone().unwrap_or_default();
            let status = if cur == "skip" || cur == "new" {
                cur.clone()
            } else {
                "confirmed".to_string()
            };
            if cur != "confirmed"
                && !row
                    .qrz_confirmed_at
                    .as_deref()
                    .is_some_and(|v| !v.is_empty())
            {
                confirmed += 1;
            }
            let err = if status == "confirmed" {
                None
            } else {
                row.qrz_error.clone()
            };
            log.set_qrz(
                row.id,
                &QrzPatch {
                    status,
                    logid: Some(logid),
                    confirmed_at: Some(Some(date)),
                    error: Some(err),
                    ..Default::default()
                },
            )
            .map_err(|e| e.message())?;
        }
        Ok(())
    })();
    match body {
        Ok(()) => svc.c.execute_batch("COMMIT").map_err(|e| e.to_string())?,
        Err(e) => {
            if !svc.c.is_autocommit() {
                let _ = svc.c.execute_batch("ROLLBACK");
            }
            return Err(e);
        }
    }
    // QRZ says how many it has; fewer records than that means a cut-off reply: pull the same window again next time
    let short = r.count.is_some_and(|n| n > r.records.len() as i64);
    if short {
        svc.event(
            "qrz",
            false,
            &format!(
                "QRZ {}: the confirmation pull returned {} of {} records; the next run asks again",
                st.id,
                r.records.len(),
                r.count.unwrap_or(0)
            ),
            None,
        );
    } else {
        svc.set_state(&state_key, &run_day);
    }
    Ok((confirmed, matched, unmatched))
}

/// A confirmed record carries the other station's state and county, which the log often lacks (FT8 sends neither, and
/// LoTW has them only once confirmed there). Taken only where the log has no state; LoTW's word still wins later.
fn take_state(svc: &Svc, row: &QsoRow, rec: &AdifRecord) -> Res<()> {
    let of = |k: &str| rec.get(k).map(|v| trim(v)).filter(|v| !v.is_empty());
    let Some(state) = of("STATE") else {
        return Ok(());
    };
    let mut sql = String::from(
        "UPDATE qsos SET fields = json_set(fields, '$.STATE', ?1), updated_at = ?2 WHERE id = ?3",
    );
    let county = of("CNTY");
    if county.is_some() {
        sql = sql.replace("?1)", "?1, '$.CNTY', ?4)");
    }
    sql.push_str(
        " AND json_valid(fields) AND coalesce(json_extract(fields, '$.STATE'), '') = '' AND coalesce(json_extract(iif(json_valid(defaults), defaults, NULL), '$.STATE'), '') = ''",
    );
    let (state, now) = (state.to_uppercase(), now_iso());
    match county {
        Some(c) => svc
            .c
            .execute(&sql, rusqlite::params![state, now, row.id, c]),
        None => svc.c.execute(&sql, rusqlite::params![state, now, row.id]),
    }
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The QSO a QRZ record is: by QRZ log id, else call, band, mode group and start within 15 minutes, on this station.
pub fn match_qrz(svc: &Svc, station: &str, rec: &AdifRecord) -> Option<QsoRow> {
    let id = rec
        .get("APP_QRZLOG_LOGID")
        .map(|v| trim(v).to_string())
        .filter(|v| !v.is_empty());
    if let Some(id) = id
        && let Ok(row) = svc.c.query_row(
            "SELECT * FROM qsos WHERE station = ? AND qrz_logid = ?",
            rusqlite::params![station, id],
            QsoRow::from_row,
        )
    {
        return Some(row);
    }
    let c = core(rec)?;
    let t = w1giv_core::adif::timestamp_ms(&c.ts)?;
    let iso = |ms: i64| w1giv_core::log::iso_from_ms(ms).replace(".000Z", "Z");
    let mut q = svc
        .c
        .prepare(
            "SELECT * FROM qsos WHERE station = ? AND call = ? AND band = ? AND ts BETWEEN ? AND ?",
        )
        .ok()?;
    let rows: Vec<QsoRow> = q
        .query_map(
            rusqlite::params![
                station,
                c.call,
                c.band,
                iso(t - QRZ_MATCH_MS),
                iso(t + QRZ_MATCH_MS)
            ],
            QsoRow::from_row,
        )
        .ok()?
        .filter_map(Result::ok)
        .collect();
    let mut hits: Vec<QsoRow> = rows
        .into_iter()
        .filter(|r| r.mode_group == c.mode_group && !r.is_busted())
        .collect();
    hits.sort_by_key(|r| {
        w1giv_core::adif::timestamp_ms(&r.ts)
            .map(|x| (x - t).abs())
            .unwrap_or(i64::MAX)
    });
    hits.into_iter().next()
}

/// Whether one QRZ run is going: the lock row, the same test as `qrzBusy`.
pub fn busy(svc: &Svc, name: &str) -> bool {
    svc.get_state(&format!("lock.{name}"))
        .filter(|v| !v.is_empty())
        .and_then(|v| crate::db::js_value(&v))
        .is_some_and(|row| crate::locks::live(&row, 120, super::common::clock()))
}

#[allow(dead_code)]
fn _unused(_: &Log) {}
