//! Paper QSL cards: `src/features/qsl.ts`. Suggestions, advice, a card that needs advice and address labels ask the
//! callsign lookup (`routes/lookup.rs`, which goes to the TypeScript server only for QRZ without the unit `lookup`):
//! what they read from the log is read first, then the lookup is asked with nothing held, then they answer or write.

use super::Req;
use super::feature::{Cx, R, Stop, bad, body_object, id_of, ok, read, read_value, write};
use super::lookup::lookup_value;
use super::write::Out;
use crate::db::{self, QsoRow};
use crate::log::{next_id_sql, use_id};
use crate::respond::{Reply, SECURITY_HEADERS};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{Method, Response, header};
use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use w1giv_core::contest::{text, utc_time};
use w1giv_core::jsutil::{self, Num};
use w1giv_core::log::{iso_from_ms, js_string};
use w1giv_core::qsl::{self, us_post};

const DEFAULT_POSTAGE: (f64, f64) = (78.0, 170.0);

/// `/api/qsl/<kind>/<id><tail>`.
fn item<'a>(p: &'a str, kind: &str) -> Option<(i64, &'a str)> {
    let rest = p
        .strip_prefix("/api/qsl/")?
        .strip_prefix(kind)?
        .strip_prefix('/')?;
    let end = rest.find('/').unwrap_or(rest.len());
    Some((id_of(&rest[..end])?, &rest[end..]))
}

pub fn is_read(p: &str) -> bool {
    matches!(p, "/api/qsl/summary" | "/api/qsl/cards" | "/api/qsl/scans")
        || item(p, "qso").is_some_and(|(_, t)| t.is_empty())
        || item(p, "scans").is_some_and(|(_, t)| t == "/image")
        || p == "/api/qsl/suggest"
        || item(p, "cards").is_some_and(|(_, t)| t == "/advice")
}

pub fn is_write(req: &Req) -> bool {
    let p = req.path.as_str();
    let whole = |k: &str| item(p, k).is_some_and(|(_, t)| t.is_empty());
    let tail = |k: &str, x: &str| item(p, k).is_some_and(|(_, t)| t == x);
    match req.method {
        Method::POST => {
            matches!(
                p,
                "/api/qsl/cards" | "/api/qsl/cards/sent" | "/api/qsl/scans"
            ) || tail("qso", "/received")
                || tail("scans", "/match")
        }
        Method::PUT => p == "/api/qsl/settings" || whole("cards") || whole("scans"),
        Method::DELETE => whole("cards") || whole("scans"),
        _ => false,
    }
}

// ── rows ──────────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct CardRow {
    id: i64,
    qso_id: i64,
    route: String,
    via: String,
    reason: String,
    queued_at: Option<String>,
    sent_at: Option<String>,
    postage_cents: Option<f64>,
    enclosed: String,
    rcvd_at: Option<String>,
    rcvd_route: Option<String>,
    note: String,
}

fn card(r: &Row) -> rusqlite::Result<CardRow> {
    Ok(CardRow {
        id: r.get("id")?,
        qso_id: r.get("qso_id")?,
        route: r.get("route")?,
        via: r.get("via")?,
        reason: r.get("reason")?,
        queued_at: r.get("queued_at")?,
        sent_at: r.get("sent_at")?,
        postage_cents: r.get("postage_cents")?,
        enclosed: r.get("enclosed")?,
        rcvd_at: r.get("rcvd_at")?,
        rcvd_route: r.get("rcvd_route")?,
        note: r.get("note")?,
    })
}

fn card_row(cx: &Cx, id: f64) -> R<Option<CardRow>> {
    Ok(cx
        .c()
        .query_row("SELECT * FROM qsl_cards WHERE id = ?", [id], card)
        .optional()?)
}

fn card_for(cx: &Cx, qso_id: f64) -> R<Option<CardRow>> {
    Ok(cx
        .c()
        .query_row("SELECT * FROM qsl_cards WHERE qso_id = ?", [qso_id], card)
        .optional()?)
}

/// The card a contact is one of the other contacts of (`qsl_card_qsos`, the card manager's). The call must still be
/// the card's: a deleted contact's id may be used again. TypeScript has no such table and answers no card.
fn shared_card(cx: &Cx, qso_id: i64) -> R<Option<CardRow>> {
    if !crate::db::has_table(cx.c(), "qsl_card_qsos") {
        return Ok(None);
    }
    let found = cx
        .c()
        .query_row(
            "SELECT c.*, m.call AS main_call, q.call AS own_call FROM qsl_card_qsos e JOIN qsl_cards c ON c.id = e.card_id JOIN qsos m ON m.id = c.qso_id JOIN qsos q ON q.id = e.qso_id WHERE e.qso_id = ? ORDER BY c.id DESC LIMIT 1",
            [qso_id],
            |r| Ok((card(r)?, r.get::<_, String>("main_call")?, r.get::<_, String>("own_call")?)),
        )
        .optional()?;
    Ok(found
        .filter(|(_, m, o)| {
            crate::routes::lookup::home_call(&m.to_uppercase())
                == crate::routes::lookup::home_call(&o.to_uppercase())
        })
        .map(|f| f.0))
}

/// `log.qso(Number(x))`.
fn qso(cx: &Cx, id: f64) -> R<Option<QsoRow>> {
    if id != id.trunc() || id.abs() >= 9e15 {
        return Ok(None);
    }
    Ok(cx.log.qso(id as i64)?)
}

fn record(text: &str) -> R<Map<String, Value>> {
    serde_json::from_str(text).map_err(|_| Stop::Forward)
}

/// A field of a QSO: None when absent; anything but text is the TypeScript server's.
fn field<'a>(f: &'a Map<String, Value>, k: &str) -> R<Option<&'a str>> {
    match f.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        _ => Err(Stop::Forward),
    }
}

/// (DXCC number, entity name) of a QSO.
pub(super) fn entity_of(cx: &Cx, q: &QsoRow) -> R<(Option<f64>, Option<String>)> {
    let f = record(&q.fields)?;
    let r = cx.app.cty(cx.c()).resolve(&q.call);
    let adif = field(&f, "DXCC")?.map(jsutil::number).filter(|n| *n > 0.0);
    let dxcc = adif.or_else(|| r.as_ref().map(|r| r.dxcc));
    let named = match adif {
        Some(a) if r.as_ref().map(|r| r.dxcc) != Some(a) => field(&f, "COUNTRY")?.map(String::from),
        _ => r.map(|r| r.entity),
    };
    let entity = match named {
        Some(n) => Some(n),
        None => field(&f, "COUNTRY")?.map(String::from),
    };
    Ok((dxcc, entity))
}

fn busted(q: &QsoRow) -> R<bool> {
    Ok(record(&q.fields)?
        .get("APP_W1GIV_BUSTED")
        .and_then(Value::as_str)
        == Some("Y"))
}

#[derive(Default)]
struct Confirmed {
    lotw: HashSet<u64>,
    paper: HashSet<u64>,
}

/// DXCC entities confirmed for one station by the award rules (the live one when none is given).
fn confirmed_entities(cx: &Cx, station: Option<&str>) -> R<Confirmed> {
    let station = station.filter(|s| !s.is_empty());
    let (home, scope) = w1giv_core::awards::award_scope(cx.stations, station, &cx.today());
    let ids: Option<HashSet<String>> = home.map(|_| scope.dxcc.stations.into_iter().collect());
    let mut out = Confirmed::default();
    let mut st = cx.c().prepare("SELECT q.*, c.rcvd_at FROM qsos q LEFT JOIN qsl_cards c ON c.qso_id = q.id WHERE q.lotw_qsl = 1 OR c.rcvd_at IS NOT NULL")?;
    let rows = st
        .query_map([], |r| {
            Ok((QsoRow::from_row(r)?, r.get::<_, Option<String>>("rcvd_at")?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (q, rcvd) in rows {
        if busted(&q)? || ids.as_ref().is_some_and(|i| !i.contains(&q.station)) {
            continue;
        }
        let Some(dxcc) = entity_of(cx, &q)?.0 else {
            continue;
        };
        if q.lotw_qsl != 0 {
            out.lotw.insert(dxcc.to_bits());
        }
        if rcvd.is_some_and(|x| !x.is_empty()) {
            out.paper.insert(dxcc.to_bits());
        }
    }
    Ok(out)
}

/// `confirmedBy`: each station's worked out once.
#[derive(Default)]
struct By(HashMap<String, Confirmed>);

impl By {
    fn of(&mut self, cx: &Cx, station: &str) -> R<&Confirmed> {
        if !self.0.contains_key(station) {
            let c = confirmed_entities(cx, Some(station))?;
            self.0.insert(station.to_string(), c);
        }
        Ok(&self.0[station])
    }
}

/// A card as the page shows it.
struct Card {
    row: CardRow,
    call: String,
    ts: String,
    band: String,
    mode: String,
    freq: Option<String>,
    rst_sent: String,
    rst_rcvd: String,
    station: String,
    entity: Option<String>,
    dxcc: Option<f64>,
    lotw_confirmed: bool,
    waiting_days: Option<f64>,
    scans: Vec<i64>,
}

impl Card {
    fn json(&self) -> Value {
        let c = &self.row;
        json!({
            "id": c.id, "qsoId": c.qso_id, "route": c.route, "via": c.via, "reason": c.reason,
            "queuedAt": c.queued_at, "sentAt": c.sent_at, "postageCents": c.postage_cents.map(Num),
            "enclosed": c.enclosed, "rcvdAt": c.rcvd_at, "rcvdRoute": c.rcvd_route, "note": c.note,
            "qso": { "call": self.call, "ts": self.ts, "band": self.band, "mode": self.mode, "freq": self.freq,
                "rstSent": self.rst_sent, "rstRcvd": self.rst_rcvd, "station": self.station },
            "entity": self.entity, "dxcc": self.dxcc.map(Num),
            "domestic": self.dxcc.is_some_and(us_post), "lotwConfirmed": self.lotw_confirmed,
            "waitingDays": self.waiting_days.map(Num), "scans": self.scans,
        })
    }
}

fn to_card(cx: &Cx, row: CardRow, conf: Option<&mut By>) -> R<Card> {
    let q = qso(cx, row.qso_id as f64)?.ok_or(Stop::Forward)?;
    let f = record(&q.fields)?;
    let (dxcc, entity) = entity_of(cx, &q)?;
    let scans = cx
        .c()
        .prepare("SELECT id FROM qsl_scans WHERE card_id = ? ORDER BY id")?
        .query_map([row.id], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    let lotw_confirmed = match (dxcc, conf) {
        (Some(d), Some(by)) => by.of(cx, &q.station)?.lotw.contains(&d.to_bits()),
        _ => false,
    };
    let set = |v: &Option<String>| v.as_deref().filter(|x| !x.is_empty()).map(String::from);
    let waiting_days = match (set(&row.sent_at), set(&row.rcvd_at)) {
        (Some(sent), None) => Some(
            w1giv_core::adif::iso_ms(&sent)
                .map(|t| ((cx.clock - t) as f64 / 86_400_000.0).floor().max(0.0))
                .ok_or(Stop::Forward)?,
        ),
        _ => None,
    };
    Ok(Card {
        call: q.call.clone(),
        ts: q.ts.clone(),
        band: q.band.clone(),
        mode: if q.submode.is_empty() {
            q.mode.clone()
        } else {
            q.submode.clone()
        },
        freq: q.freq.clone(),
        rst_sent: field(&f, "RST_SENT")?.unwrap_or("").into(),
        rst_rcvd: field(&f, "RST_RCVD")?.unwrap_or("").into(),
        station: q.station.clone(),
        entity,
        dxcc,
        lotw_confirmed,
        waiting_days,
        scans,
        row,
    })
}

// ── reads ─────────────────────────────────────────────────────────────────────────────────────────────────────────

struct Settings {
    return_address: String,
    us: f64,
    intl: f64,
}

fn settings(cx: &Cx) -> Settings {
    let n = |k: &str, d: f64| {
        let v = cx.log.get_state(k).map_or(0.0, |x| jsutil::number(&x));
        if v.is_finite() && v > 0.0 { v } else { d }
    };
    Settings {
        return_address: cx.log.get_state("qsl.return").unwrap_or_default(),
        us: n("qsl.postage.us", DEFAULT_POSTAGE.0),
        intl: n("qsl.postage.intl", DEFAULT_POSTAGE.1),
    }
}

impl Settings {
    fn json(&self) -> Value {
        json!({ "returnAddress": self.return_address, "postageUs": Num(self.us), "postageIntl": Num(self.intl) })
    }
}

fn summary(cx: &Cx) -> R<Reply> {
    let one = |sql: &str, args: &[&str]| -> R<Num> {
        Ok(Num(cx.c().query_row(
            sql,
            rusqlite::params_from_iter(args.iter()),
            |r| r.get::<_, f64>(0),
        )?))
    };
    let year = jsutil::slice16(&iso_from_ms(cx.clock), 0, 4);
    Ok(ok(json!({
        "toSend": one("SELECT COUNT(*) n FROM qsl_cards WHERE queued_at IS NOT NULL AND sent_at IS NULL", &[])?,
        "toSendDirect": one("SELECT COUNT(*) n FROM qsl_cards WHERE queued_at IS NOT NULL AND sent_at IS NULL AND route != 'bureau'", &[])?,
        "awaiting": one("SELECT COUNT(*) n FROM qsl_cards WHERE sent_at IS NOT NULL AND rcvd_at IS NULL", &[])?,
        "received": one("SELECT COUNT(*) n FROM qsl_cards WHERE rcvd_at IS NOT NULL", &[])?,
        "postageYear": one("SELECT COALESCE(SUM(postage_cents), 0) n FROM qsl_cards WHERE substr(sent_at, 1, 4) = ?", &[&year])?,
        "postageAll": one("SELECT COALESCE(SUM(postage_cents), 0) n FROM qsl_cards", &[])?,
        "unmatchedScans": one("SELECT COUNT(*) n FROM qsl_scans WHERE card_id IS NULL", &[])?,
        "year": year,
        "settings": settings(cx).json(),
    })))
}

fn list_cards(cx: &Cx, tab: &str) -> R<Reply> {
    let which = match tab {
        "await" => "sent_at IS NOT NULL AND rcvd_at IS NULL ORDER BY sent_at",
        "recv" => "rcvd_at IS NOT NULL ORDER BY rcvd_at DESC",
        _ => "queued_at IS NOT NULL AND sent_at IS NULL ORDER BY route, queued_at",
    };
    let rows = cx
        .c()
        .prepare(&format!(
            "SELECT * FROM qsl_cards WHERE qso_id IN (SELECT id FROM qsos) AND {which}"
        ))?
        .query_map([], card)?
        .collect::<Result<Vec<_>, _>>()?;
    let mut by = By::default();
    let mut out = vec![];
    for r in rows {
        out.push(to_card(cx, r, Some(&mut by))?.json());
    }
    Ok(ok(Value::Array(out)))
}

/// What the lookup cache already knows about how a call confirms: (paper, LoTW).
fn cached_qsl(cx: &Cx, call: &str) -> R<(Option<bool>, Option<bool>)> {
    let (mut paper, mut lotw) = (None, None);
    if !db::has_table(cx.c(), "lookup_cache") {
        return Ok((paper, lotw));
    }
    let rows = cx
        .c()
        .prepare("SELECT data FROM lookup_cache WHERE call = ? AND found = 1 AND data IS NOT NULL")?
        .query_map([call.to_uppercase()], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for data in rows {
        let v = db::js_value(&data).ok_or(Stop::Forward)?;
        let Some(f) = v.get("fields") else { continue };
        let flag = |k: &str| f.get(k).and_then(Value::as_bool);
        paper = paper.or(flag("qslPaper"));
        lotw = lotw.or(flag("qslLotw"));
    }
    Ok((paper, lotw))
}

/// Before a card goes in the queue: reasons it may not be worth the postage.
fn card_warnings(cx: &Cx, qso_id: i64) -> R<Vec<String>> {
    let Some(q) = cx.log.qso(qso_id)? else {
        return Ok(vec![]);
    };
    let mut out = vec![];
    if busted(&q)? {
        out.push("This QSO is marked busted.".to_string());
    }
    let (dxcc, entity) = entity_of(cx, &q)?;
    let conf = confirmed_entities(cx, Some(&q.station))?;
    let name = entity
        .filter(|e| !e.is_empty())
        .map_or("This entity".to_string(), |e| qsl::title_name(&e));
    let has = |s: &HashSet<u64>| dxcc.is_some_and(|d| s.contains(&d.to_bits()));
    if q.lotw_qsl == 1 {
        out.push("This QSO is already confirmed on LoTW.".into());
    } else if has(&conf.lotw) {
        out.push(format!("{name} is already confirmed on LoTW."));
    } else if has(&conf.paper) {
        out.push(format!("{name} is already confirmed by a card."));
    }
    let f = record(&q.fields)?;
    let logged = field(&f, "DXCC")?.is_some_and(|x| jsutil::number(x) > 0.0);
    if !logged && dxcc.is_some() && !has(&conf.lotw) {
        out.push(
            "The entity comes from the callsign only. Check the QSO before you send a card.".into(),
        );
    }
    let (paper, lotw) = cached_qsl(cx, &q.call)?;
    if paper == Some(false) {
        out.push(format!(
            "{} says on QRZ that they do not return paper cards.",
            q.call
        ));
    }
    if lotw == Some(true) {
        out.push(format!(
            "{} uses LoTW, which confirms without a card.",
            q.call
        ));
    }
    Ok(out)
}

fn for_qso(cx: &Cx, id: i64) -> R<Reply> {
    let card = match card_for(cx, id as f64)? {
        Some(c) => Some(c),
        // the card manager puts up to three contacts on one card: this one may be on another contact's
        None => shared_card(cx, id)?,
    };
    let card = match card {
        Some(c) => to_card(cx, c, Some(&mut By::default()))?.json(),
        None => Value::Null,
    };
    Ok(ok(
        json!({ "card": card, "warnings": card_warnings(cx, id)? }),
    ))
}

// ── scans ─────────────────────────────────────────────────────────────────────────────────────────────────────────

struct Scan {
    id: i64,
    file: String,
    mime: String,
    call: String,
    note: String,
    uploaded_at: String,
    card_id: Option<i64>,
}

fn scan(r: &Row) -> rusqlite::Result<Scan> {
    Ok(Scan {
        id: r.get("id")?,
        file: r.get("file")?,
        mime: r.get("mime")?,
        call: r.get("call")?,
        note: r.get("note")?,
        uploaded_at: r.get("uploaded_at")?,
        card_id: r.get("card_id")?,
    })
}

fn scan_row(cx: &Cx, id: i64) -> R<Option<Scan>> {
    Ok(cx
        .c()
        .query_row("SELECT * FROM qsl_scans WHERE id = ?", [id], scan)
        .optional()?)
}

fn scan_view(cx: &Cx, s: &Scan) -> R<Value> {
    let mut candidates = vec![];
    if !s.call.is_empty() {
        let mut st = cx.c().prepare("SELECT id, call, ts, band, mode, submode FROM qsos WHERE call = ? ORDER BY ts DESC LIMIT 8")?;
        let mut q = st.query([&s.call])?;
        while let Some(r) = q.next()? {
            let sub: String = r.get("submode")?;
            let mode = if sub.is_empty() { r.get("mode")? } else { sub };
            candidates.push(json!({ "qsoId": r.get::<_, i64>("id")?, "ts": r.get::<_, String>("ts")?, "band": r.get::<_, String>("band")?, "mode": mode }));
        }
    }
    Ok(
        json!({ "id": s.id, "call": s.call, "note": s.note, "uploadedAt": s.uploaded_at, "cardId": s.card_id, "candidates": candidates }),
    )
}

fn unmatched(cx: &Cx) -> R<Reply> {
    let rows = cx
        .c()
        .prepare("SELECT * FROM qsl_scans WHERE card_id IS NULL ORDER BY uploaded_at")?
        .query_map([], scan)?
        .collect::<Result<Vec<_>, _>>()?;
    let out = rows
        .iter()
        .map(|s| scan_view(cx, s))
        .collect::<R<Vec<_>>>()?;
    Ok(ok(Value::Array(out)))
}

fn image(cx: &Cx, id: i64) -> R<Reply> {
    let Some(s) = scan_row(cx, id)?.filter(|s| !s.file.is_empty()) else {
        return Ok(Reply::json(404, &json!({ "error": "no such scan" })));
    };
    let Ok(bytes) = std::fs::read(cx.app.data_dir.join("qsl-scans").join(&s.file)) else {
        return Ok(Reply::json(404, &json!({ "error": "scan file missing" })));
    };
    Ok(Reply {
        status: 200,
        headers: vec![("cache-control".into(), "private, max-age=86400".into())],
        content_type: s.mime,
        body: bytes,
    })
}

pub async fn route_read(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    let p = req.path.as_str();
    match p {
        "/api/qsl/summary" => read(app, summary).await,
        "/api/qsl/cards" => {
            let tab = db::query_get(&req.query, "tab").unwrap_or_default();
            read(app, move |cx| list_cards(cx, &tab)).await
        }
        "/api/qsl/scans" => read(app, unmatched).await,
        "/api/qsl/suggest" => suggestions(app).await,
        _ => {
            if let Some((id, "/advice")) = item(p, "cards") {
                return card_advice(app, id).await;
            }
            if let Some((id, "")) = item(p, "qso") {
                return read(app, move |cx| for_qso(cx, id)).await;
            }
            let (id, "/image") = item(p, "scans")? else {
                return None;
            };
            read(app, move |cx| image(cx, id)).await
        }
    }
}

// ── route advice from the lookup ──────────────────────────────────────────────────────────────────────────────────

/// `adviseCard`: how a station confirms, and the card route that fits. None: the TypeScript server's.
struct Advice {
    manager: Option<String>,
    route: &'static str,
    json: Map<String, Value>,
}

async fn advise(app: &Arc<AppState>, call: &str, dxcc: Option<f64>, via: &str) -> Option<Advice> {
    let l = lookup_value(app, call, false).await?;
    let upper = call.to_uppercase();
    let log_via = jsutil::trim(via).to_uppercase();
    let filled = |s: String| Some(s).filter(|s| !s.is_empty());
    let manager = filled(log_via.clone()).or_else(|| {
        l["qsl"]["manager"]
            .as_str()
            .and_then(|m| filled(m.to_uppercase()))
    });
    let flag = |k: &str| l["qsl"][k].as_bool();
    let (paper, lotw, eqsl) = (flag("paper"), flag("lotw"), flag("eqsl"));
    let route = match (&manager, paper) {
        (Some(_), p) if p != Some(false) => "manager",
        (_, Some(false)) => "bureau",
        _ if dxcc.is_some_and(us_post) => "direct",
        _ => "bureau",
    };
    let mut alternatives = vec![];
    if lotw == Some(true) {
        alternatives.push("LoTW");
    }
    if eqsl == Some(true) {
        alternatives.push("eQSL");
    }
    let mut notes = vec![];
    if paper == Some(false) {
        notes.push("Does not return paper cards".to_string());
    }
    if let Some(m) = &manager {
        notes.push(format!("QSL via {m}"));
    }
    if !alternatives.is_empty() {
        notes.push(format!(
            "Confirms on {}, an alternative to a card",
            alternatives.join(" and ")
        ));
    }
    let to = match &manager {
        Some(m) if l["call"].as_str() != Some(m) => m.clone(),
        _ => upper.clone(),
    };
    let address = if to == upper {
        address_of(&to, &l)
    } else {
        address_of(&to, &lookup_value(app, &to, false).await?)
    };
    let manager_from = if !log_via.is_empty() {
        json!("log")
    } else if manager.is_some() {
        l["from"]["qslVia"].clone()
    } else {
        Value::Null
    };
    let qrz_url = l.get("qrzUrl")?.clone();
    let json = json!({
        "call": upper, "manager": manager, "managerFrom": manager_from, "lotw": lotw, "eqsl": eqsl, "paper": paper,
        "route": route, "direct": paper != Some(false), "address": address, "alternatives": alternatives, "notes": notes,
        "qrzUrl": qrz_url,
    });
    let Value::Object(json) = json else {
        return None;
    };
    Some(Advice {
        manager,
        route,
        json,
    })
}

fn address_of(to: &str, lookup: &Value) -> Value {
    match lookup.get("address").filter(|a| a.is_object()) {
        Some(a) => json!({ "to": to, "lines": a["lines"], "from": a["from"] }),
        None => Value::Null,
    }
}

/// What a suggestion says of its QSO.
struct Pick {
    dxcc: f64,
    qso: QsoRow,
    via: String,
    entity: Option<String>,
    n: i64,
    from_call: bool,
}

/// One QSO per entity neither LoTW nor a card has confirmed, the newest, not already on a card: the first `limit`.
fn picks(cx: &Cx, limit: usize) -> R<Vec<Pick>> {
    let (home, scope) = w1giv_core::awards::award_scope(cx.stations, None, &cx.today());
    let ids: Option<HashSet<String>> = home.map(|_| scope.dxcc.stations.into_iter().collect());
    let conf = confirmed_entities(cx, None)?;
    let carded: HashSet<i64> = cx
        .c()
        .prepare("SELECT qso_id FROM qsl_cards")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut carded_entities = HashSet::new();
    let mut best: Vec<Pick> = vec![];
    let mut at: HashMap<u64, usize> = HashMap::new();
    let rows = cx
        .c()
        .prepare("SELECT * FROM qsos ORDER BY ts DESC")?
        .query_map([], QsoRow::from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    for q in rows {
        if busted(&q)? || ids.as_ref().is_some_and(|i| !i.contains(&q.station)) {
            continue;
        }
        let (Some(dxcc), entity) = entity_of(cx, &q)? else {
            continue;
        };
        let key = dxcc.to_bits();
        if conf.lotw.contains(&key) || conf.paper.contains(&key) {
            continue;
        }
        if carded.contains(&q.id) {
            carded_entities.insert(key);
            continue;
        }
        let f = record(&q.fields)?;
        let from_call = !field(&f, "DXCC")?.is_some_and(|x| jsutil::number(x) > 0.0);
        if let Some(&i) = at.get(&key) {
            let b = &mut best[i];
            b.n += 1;
            b.from_call &= from_call;
        } else {
            let via = field(&f, "QSL_VIA")?.unwrap_or("").to_string();
            at.insert(key, best.len());
            best.push(Pick {
                dxcc,
                qso: q,
                via,
                entity,
                n: 1,
                from_call,
            });
        }
    }
    best.retain(|b| !carded_entities.contains(&b.dxcc.to_bits()));
    best.truncate(limit);
    Ok(best)
}

/// GET /api/qsl/suggest: the lookups four at a time, as the TypeScript `pool` does.
async fn suggestions(app: &Arc<AppState>) -> Option<Reply> {
    let picks = match read_value(app, |cx| picks(cx, 30)).await? {
        Ok(p) => p,
        Err(refused) => return Some(refused),
    };
    let free = Arc::new(tokio::sync::Semaphore::new(4));
    let mut asked = tokio::task::JoinSet::new();
    for (i, p) in picks.iter().enumerate() {
        let (app, free) = (app.clone(), free.clone());
        let (call, dxcc, via) = (p.qso.call.clone(), p.dxcc, p.via.clone());
        asked.spawn(async move {
            let _turn = free.acquire().await.ok()?;
            Some((i, advise(&app, &call, Some(dxcc), &via).await?))
        });
    }
    let mut advice: Vec<Option<Advice>> = picks.iter().map(|_| None).collect();
    while let Some(done) = asked.join_next().await {
        let (i, a) = done.ok()??;
        advice[i] = Some(a);
    }
    let mut out = vec![];
    for (p, a) in picks.into_iter().zip(advice) {
        let a = a?;
        let q = p.qso;
        let mode = if q.submode.is_empty() {
            q.mode
        } else {
            q.submode
        };
        let entity = p.entity.as_deref().unwrap_or("Entity");
        out.push(json!({
            "qsoId": q.id, "call": q.call, "ts": q.ts, "band": q.band, "mode": mode, "entity": p.entity, "dxcc": Num(p.dxcc),
            "qsos": p.n, "via": a.manager.clone().unwrap_or_default(), "route": a.route, "advice": a.json,
            "reason": format!("{entity} not confirmed"), "fromCall": p.from_call,
        }));
    }
    Some(Reply::json(200, &Value::Array(out)))
}

/// What the lookup needs of a QSO: its call, entity and QSL_VIA.
fn advice_of(cx: &Cx, q: &QsoRow) -> R<(String, Option<f64>, String)> {
    let f = record(&q.fields)?;
    let via = field(&f, "QSL_VIA")?.unwrap_or("").to_string();
    Ok((q.call.clone(), entity_of(cx, q)?.0, via))
}

/// GET /api/qsl/cards/:id/advice. The address is the one the address label prints.
async fn card_advice(app: &Arc<AppState>, id: i64) -> Option<Reply> {
    let asked = read_value(app, move |cx| {
        let Some(c) = card_row(cx, id as f64)? else {
            return bad("no such card");
        };
        let q = qso(cx, c.qso_id as f64)?.ok_or(Stop::Forward)?;
        let (call, dxcc, logged) = advice_of(cx, &q)?;
        let via = if c.via.is_empty() {
            logged
        } else {
            c.via.clone()
        };
        let to = if c.route == "manager" && !c.via.is_empty() {
            c.via
        } else {
            call.clone()
        };
        Ok((call, dxcc, via, to))
    })
    .await?;
    let (call, dxcc, via, to) = match asked {
        Ok(x) => x,
        Err(refused) => return Some(refused),
    };
    let mut a = advise(app, &call, dxcc, &via).await?;
    if a.json["address"]["to"].as_str() != Some(&to) {
        let l = lookup_value(app, &to, false).await?;
        a.json.insert("address".into(), address_of(&to, &l));
    }
    Some(Reply::json(200, &Value::Object(a.json)))
}

/// POST /api/qsl/cards for a QSO with no card yet: the route and via left out come from the lookup. The body to queue,
/// or None when this server cannot say.
async fn advised(app: &Arc<AppState>, mut b: Map<String, Value>) -> Option<Map<String, Value>> {
    if b.contains_key("route") && b.contains_key("via") {
        return Some(b);
    }
    let qso_id = number(b.get("qsoId"));
    let asked = read_value(app, move |cx| {
        let Some(q) = qso(cx, qso_id)? else {
            return Ok(None);
        };
        if card_for(cx, q.id as f64)?.is_some() {
            return Ok(None);
        }
        Ok(Some(advice_of(cx, &q)?))
    })
    .await?
    .ok()?;
    let Some((call, dxcc, via)) = asked else {
        return Some(b);
    };
    let a = advise(app, &call, dxcc, &via).await?;
    if matches!(b.get("route"), None | Some(Value::Null)) {
        b.insert("route".into(), a.route.into());
    }
    if !b.contains_key("via") {
        b.insert("via".into(), a.manager.unwrap_or_default().into());
    }
    Some(b)
}

// ── card labels ───────────────────────────────────────────────────────────────────────────────────────────────────

fn label_html(cx: &Cx, ids: &str) -> R<Reply> {
    let mut cards = vec![];
    for id in ids.split(',').map(jsutil::number) {
        if id == id.trunc()
            && id > 0.0
            && id.is_finite()
            && let Some(row) = card_row(cx, id)?
        {
            cards.push(to_card(cx, row, None)?);
        }
    }
    let my_call = cx
        .stations
        .iter()
        .find(|s| !s.archive)
        .or(cx.stations.first())
        .map_or(String::new(), |s| s.callsign.to_uppercase());
    let live = w1giv_core::stations::live_station(cx.stations, &cx.today());
    let mut cells = vec![];
    for c in &cards {
        let iso = iso_from_ms(w1giv_core::adif::iso_ms(&c.ts).ok_or(Stop::Forward)?);
        let st = cx.log.station(&c.station);
        let from = match (st, live) {
            (Some(st), Some(live)) if st.id != live.id => {
                Some((st.grid.as_str(), st.state.as_deref()))
            }
            _ => None,
        };
        let label = qsl::Label {
            call: &c.call,
            route: &c.row.route,
            via: &c.row.via,
            iso: &iso,
            freq: c.freq.as_deref(),
            band: &c.band,
            mode: &c.mode,
            rst_sent: &c.rst_sent,
            from,
            received: c.row.rcvd_at.as_deref().is_some_and(|x| !x.is_empty()),
        };
        cells.push(qsl::qso_label(&my_call, &label).ok_or(Stop::Forward)?);
    }
    Ok(html(qsl::label_page(&cells, None)))
}

fn html(page: String) -> Reply {
    Reply {
        status: 200,
        headers: vec![],
        content_type: "text/html; charset=utf-8".into(),
        body: page.into_bytes(),
    }
}

/// The envelope labels: who each card goes to is read from the log, then looked up one after the other.
async fn address_labels(app: &Arc<AppState>, ids: String) -> Option<Reply> {
    let asked = read_value(app, move |cx| {
        let mut to = vec![];
        for id in ids.split(',').map(jsutil::number) {
            if id == id.trunc()
                && id > 0.0
                && id.is_finite()
                && let Some(row) = card_row(cx, id)?
            {
                let c = to_card(cx, row, None)?;
                let manager = c.row.route == "manager" && !c.row.via.is_empty();
                to.push(if manager { c.row.via } else { c.call });
            }
        }
        let my_call = cx
            .stations
            .iter()
            .find(|s| !s.archive)
            .or(cx.stations.first())
            .map_or(String::new(), |s| s.callsign.to_uppercase());
        Ok((to, my_call, settings(cx).return_address))
    })
    .await?;
    let (to, my_call, ret) = match asked {
        Ok(x) => x,
        Err(refused) => return Some(refused),
    };
    let mut cells = vec![];
    for who in &to {
        let l = lookup_value(app, who, false).await?;
        cells.push(qsl::address_label(who, &address_lines(&l)));
    }
    Some(html(qsl::label_page(&cells, Some((&my_call, &ret)))))
}

fn address_lines(lookup: &Value) -> Vec<String> {
    lookup["address"]["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

/// GET /api/qsl/labels: sent as it is, with no ETag, cache or compression headers, as the TypeScript writes it. None:
/// not this route, or the TypeScript server's.
pub async fn labels(app: &Arc<AppState>, req: &Req) -> Option<Response<Body>> {
    if req.path != "/api/qsl/labels" {
        return None;
    }
    let ids = db::query_get(&req.query, "ids").unwrap_or_default();
    let reply = if db::query_get(&req.query, "kind").as_deref() == Some("address") {
        address_labels(app, ids).await?
    } else {
        read(app, move |cx| label_html(cx, &ids)).await?
    };
    let mut res = Response::builder()
        .status(reply.status)
        .header(header::CONTENT_TYPE, reply.content_type)
        .header(header::CONTENT_LENGTH, reply.body.len());
    for (k, v) in SECURITY_HEADERS {
        res = res.header(k, v);
    }
    res.body(Body::from(reply.body)).ok()
}

// ── changes ───────────────────────────────────────────────────────────────────────────────────────────────────────

fn number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(x)) => f64::from(u8::from(*x)),
        Some(v) => jsutil::number(&js_string(v)),
    }
}

fn via_of(v: &str) -> String {
    jsutil::slice16(jsutil::trim(&v.to_uppercase()), 0, 20)
}

/// Queue a card for a QSO (or update the one already there).
fn queue_card(cx: &Cx, b: &Map<String, Value>) -> R<i64> {
    let qso_id = number(b.get("qsoId"));
    let Some(q) = qso(cx, qso_id)? else {
        return bad("no such QSO");
    };
    let f = record(&q.fields)?;
    let (dxcc, _) = entity_of(cx, &q)?;
    let ex = card_for(cx, qso_id)?;
    let now = iso_from_ms(cx.clock);
    // null means empty; left out, the card keeps its own
    let via = via_of(&match b.get("via") {
        Some(v) => text(Some(v)),
        None => match &ex {
            Some(e) => e.via.clone(),
            None => field(&f, "QSL_VIA")?.unwrap_or("").to_string(),
        },
    });
    let fallback = match &ex {
        Some(e) => e.route.clone(),
        None if !via.is_empty() => "manager".into(),
        None if dxcc.is_some_and(us_post) => "direct".into(),
        None => "bureau".into(),
    };
    let route = qsl::route_of(&text(b.get("route")), &fallback);
    let reason = match b.get("reason") {
        Some(v) => text(Some(v)),
        None => ex.as_ref().map(|e| e.reason.clone()).unwrap_or_default(),
    };
    let reason = jsutil::slice16(&reason, 0, 80);
    if let Some(ex) = ex {
        cx.c().execute(
            "UPDATE qsl_cards SET route = ?, via = ?, reason = ?, queued_at = COALESCE(queued_at, ?) WHERE id = ?",
            params![route, via, reason, now, ex.id],
        )?;
        return Ok(ex.id);
    }
    cx.c().execute(
        &format!(
            "INSERT INTO qsl_cards (id, qso_id, route, via, reason, queued_at, enclosed, note, created_at) VALUES ({}, ?, ?, ?, ?, ?, ?, ?, ?)",
            next_id_sql("qsl_cards")
        ),
        params![qso_id, route, via, reason, now, "", "", now],
    )?;
    Ok(use_id(cx.c(), "qsl_cards", cx.c().last_insert_rowid())?)
}

fn shown(cx: &Cx, id: i64) -> R<Card> {
    let row = card_row(cx, id as f64)?.ok_or(Stop::Forward)?;
    to_card(cx, row, Some(&mut By::default()))
}

/// POST /api/qsl/cards: queued here when nothing has to be asked of the lookup.
fn queue(cx: &Cx, b: &Map<String, Value>) -> R<Reply> {
    let q = qso(cx, number(b.get("qsoId")))?;
    let needs_advice = match &q {
        Some(q) => {
            card_for(cx, q.id as f64)?.is_none()
                && !(b.contains_key("route") && b.contains_key("via"))
        }
        None => false,
    };
    if needs_advice {
        return Err(Stop::Forward);
    }
    let id = queue_card(cx, b)?;
    Ok(ok(shown(cx, id)?.json()))
}

/// A time from the body, `fallback` when there is none.
fn to_date(v: Option<&Value>, fallback: i64) -> R<String> {
    match v {
        None | Some(Value::Null) => Ok(iso_from_ms(fallback)),
        Some(Value::String(s)) if s.is_empty() => Ok(iso_from_ms(fallback)),
        // what only JavaScript's reader takes (or refuses) is the TypeScript server's
        Some(v) => utc_time(&js_string(v))
            .map(iso_from_ms)
            .ok_or(Stop::Forward),
    }
}

fn default_postage(cx: &Cx, c: &CardRow) -> R<f64> {
    if c.route == "bureau" {
        return Ok(0.0);
    }
    let s = settings(cx);
    let q = qso(cx, c.qso_id as f64)?.ok_or(Stop::Forward)?;
    let (dxcc, _) = entity_of(cx, &q)?;
    Ok(if dxcc.is_some_and(us_post) {
        s.us
    } else {
        s.intl
    })
}

/// The card manager keeps whether he emptied the manager by hand, so none is put back (its own table).
fn hand_cleared(cx: &Cx, card: i64, was: &str, is: &str) -> R<()> {
    if (was.is_empty() && is.is_empty()) || !crate::db::has_table(cx.c(), "qsl_card_notes") {
        return Ok(());
    }
    cx.c().execute(
        "INSERT INTO qsl_card_notes (card_id, via_cleared) VALUES (?1, ?2) ON CONFLICT(card_id) DO UPDATE SET via_cleared = ?2",
        params![card, is.is_empty()],
    )?;
    Ok(())
}

/// Change a card.
fn update_card(cx: &Cx, id: f64, b: &Map<String, Value>) -> R<Card> {
    let Some(c) = card_row(cx, id)? else {
        return bad("no such card");
    };
    let now = cx.clock;
    let mut next = c.clone();
    if let Some(v) = b.get("route") {
        next.route = qsl::route_of(&text(Some(v)), &c.route);
    }
    if let Some(v) = b.get("via") {
        next.via = via_of(&text(Some(v)));
    }
    if let Some(v) = b.get("reason") {
        next.reason = jsutil::slice16(&text(Some(v)), 0, 80);
    }
    if let Some(v) = b.get("note") {
        next.note = jsutil::slice16(&text(Some(v)), 0, 500);
    }
    match b.get("sent") {
        Some(Value::Bool(false)) => {
            next.sent_at = None;
            next.postage_cents = None;
            next.enclosed = String::new();
        }
        Some(v) => {
            let s = v.as_object();
            let get = |k: &str| s.and_then(|s| s.get(k));
            next.sent_at = Some(to_date(get("at"), now)?);
            next.queued_at = next.queued_at.or_else(|| next.sent_at.clone());
            next.postage_cents = Some(match get("postageCents") {
                Some(x) => {
                    let n = number(Some(x));
                    let n = if n.is_nan() { 0.0 } else { jsutil::round(n) };
                    if n >= 9e15 {
                        return Err(Stop::Forward);
                    }
                    if n > 0.0 { n } else { 0.0 }
                }
                None => default_postage(cx, &next)?,
            });
            if let Some(x) = get("enclosed") {
                next.enclosed = jsutil::slice16(&js_string(x), 0, 60);
            }
        }
        None => {}
    }
    match b.get("rcvd") {
        Some(Value::Bool(false)) => {
            next.rcvd_at = None;
            next.rcvd_route = None;
        }
        Some(v) => {
            let r = v.as_object();
            let get = |k: &str| r.and_then(|r| r.get(k));
            next.rcvd_at = Some(to_date(get("at"), now)?);
            next.rcvd_route = Some(qsl::route_of(&text(get("route")), &next.route));
        }
        None => {}
    }
    if b.get("skip") == Some(&Value::Bool(true)) {
        next.queued_at = None;
    }
    if b.contains_key("via") {
        hand_cleared(cx, c.id, &c.via, &next.via)?;
    }
    cx.c().execute(
        "UPDATE qsl_cards SET route = ?, via = ?, reason = ?, note = ?, queued_at = ?, sent_at = ?, postage_cents = ?, enclosed = ?,
    rcvd_at = ?, rcvd_route = ? WHERE id = ?",
        params![next.route, next.via, next.reason, next.note, next.queued_at, next.sent_at, next.postage_cents, next.enclosed, next.rcvd_at, next.rcvd_route, id],
    )?;
    shown(cx, c.id)
}

/// `{ x: b.x }` where an absent value stays absent.
fn pick(from: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|k| from.get(*k).map(|v| ((*k).to_string(), v.clone())))
        .collect()
}

/// A card arrived for a QSO: mark it received, and queue a reply when none was sent.
fn receive(cx: &Cx, qso_id: f64, b: &Map<String, Value>, reply: bool) -> R<Card> {
    let ex = card_for(cx, qso_id)?;
    let had = ex.is_some();
    let id = match ex {
        Some(e) => to_card(cx, e, None)?.row.id,
        None => {
            let mut q = pick(b, &["route"]);
            q.insert(
                "qsoId".into(),
                serde_json::to_value(Num(qso_id)).map_err(|_| Stop::Forward)?,
            );
            q.insert("reason".into(), json!("Reply to their card"));
            let id = queue_card(cx, &q)?;
            shown(cx, id)?.row.id
        }
    };
    if !had && !reply {
        cx.c()
            .execute("UPDATE qsl_cards SET queued_at = NULL WHERE id = ?", [id])?;
    }
    let mut change = Map::new();
    change.insert("rcvd".into(), Value::Object(pick(b, &["at", "route"])));
    update_card(cx, id as f64, &change)
}

fn mark_sent(cx: &Cx, b: &Map<String, Value>) -> R<Reply> {
    let mut ids = vec![];
    for n in b.get("ids").and_then(Value::as_array).into_iter().flatten() {
        let n = number(Some(n));
        if card_row(cx, n)?.is_some() {
            ids.push(n);
        }
    }
    let mut change = Map::new();
    change.insert("sent".into(), Value::Object(pick(b, &["at"])));
    let mut total = 0.0;
    for id in &ids {
        total += update_card(cx, *id, &change)?
            .row
            .postage_cents
            .unwrap_or(0.0);
    }
    Ok(ok(json!({ "sent": ids.len(), "postageCents": Num(total) })))
}

fn delete_card(cx: &Cx, id: i64) -> R<Reply> {
    if card_row(cx, id as f64)?.is_none() {
        return bad("no such card");
    }
    cx.c().execute(
        "UPDATE qsl_scans SET card_id = NULL WHERE card_id = ?",
        [id],
    )?;
    cx.c().execute("DELETE FROM qsl_cards WHERE id = ?", [id])?;
    Ok(ok(json!({ "deleted": id })))
}

fn put_settings(cx: &Cx, b: &Map<String, Value>) -> R<Reply> {
    // everything is checked before anything is saved
    let mut save: Vec<(&str, String)> = vec![];
    if let Some(v) = b.get("returnAddress") {
        save.push(("qsl.return", jsutil::slice16(&text(Some(v)), 0, 300)));
    }
    for (k, key) in [
        ("postageUs", "qsl.postage.us"),
        ("postageIntl", "qsl.postage.intl"),
    ] {
        let Some(v) = b.get(k) else { continue };
        let v = jsutil::round(number(Some(v)));
        if !(v > 0.0 && v < 10_000.0) {
            return bad(format!("{k} is in cents"));
        }
        save.push((key, jsutil::number_to_string(v)));
    }
    for (k, v) in save {
        cx.log.set_state(k, &v)?;
    }
    Ok(ok(settings(cx).json()))
}

fn call_of(v: Option<&Value>) -> String {
    let s: String = text(v)
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '/')
        .collect();
    jsutil::slice16(&s, 0, 20)
}

/// (mime, extension, bytes) of a `data:` URL in the plain base64 form; other forms Node reads are the TypeScript's.
fn data_url(s: &str) -> R<Option<(&'static str, &'static str, Vec<u8>)>> {
    let kinds = [
        ("image/jpeg", "jpg"),
        ("image/png", "png"),
        ("image/webp", "webp"),
    ];
    let Some((mime, ext, data)) = kinds.iter().find_map(|(mime, ext)| {
        let data = s
            .strip_prefix("data:")?
            .strip_prefix(mime)?
            .strip_prefix(";base64,")?;
        Some((*mime, *ext, data))
    }) else {
        return Ok(None);
    };
    if data.is_empty()
        || !data
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
    {
        return Ok(None);
    }
    let bare = data.trim_end_matches('=');
    let pad = data.len() - bare.len();
    if bare.contains('=')
        || pad > 2
        || (pad > 0 && !data.len().is_multiple_of(4))
        || bare.len() % 4 == 1
    {
        return Err(Stop::Forward);
    }
    let engine = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let bytes = engine.decode(data).map_err(|_| Stop::Forward)?;
    Ok(Some((mime, ext, bytes)))
}

fn add_scan(cx: &Cx, b: &Map<String, Value>) -> R<Reply> {
    let image = text(b.get("image"));
    let Some((mime, ext, bytes)) = data_url(&image)? else {
        return bad("send image as a data URL (JPEG, PNG or WebP)");
    };
    if bytes.len() < 100 || bytes.len() > 12 * 1024 * 1024 {
        return bad("the image must be under 12 MB");
    }
    let looks = match ext {
        "jpg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "png" => bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        _ => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
    };
    if !looks {
        return bad(format!("that is not a {} image", ext.to_uppercase()));
    }
    let dir = cx.app.data_dir.join("qsl-scans");
    std::fs::create_dir_all(&dir).map_err(|_| Stop::Forward)?;
    cx.c().execute(
        &format!(
            "INSERT INTO qsl_scans (id, file, mime, call, note, uploaded_at) VALUES ({}, ?, ?, ?, ?, ?)",
            next_id_sql("qsl_scans")
        ),
        params![
            "",
            mime,
            call_of(b.get("call")),
            jsutil::slice16(&text(b.get("note")), 0, 200),
            iso_from_ms(cx.clock)
        ],
    )?;
    let id = use_id(cx.c(), "qsl_scans", cx.c().last_insert_rowid())?;
    let file = format!("{id}.{ext}");
    // noted before it is written: a change that is not committed takes its file away again
    cx.written.borrow_mut().push(dir.join(&file));
    std::fs::write(dir.join(&file), bytes).map_err(|_| Stop::Forward)?;
    cx.c().execute(
        "UPDATE qsl_scans SET file = ? WHERE id = ?",
        params![file, id],
    )?;
    let s = scan_row(cx, id)?.ok_or(Stop::Forward)?;
    Ok(ok(scan_view(cx, &s)?))
}

fn name_scan(cx: &Cx, id: i64, b: &Map<String, Value>) -> R<Reply> {
    let n = cx.c().execute(
        "UPDATE qsl_scans SET call = ? WHERE id = ?",
        params![call_of(b.get("call")), id],
    )?;
    if n == 0 {
        return bad("no such scan");
    }
    let s = scan_row(cx, id)?.ok_or(Stop::Forward)?;
    Ok(ok(scan_view(cx, &s)?))
}

fn match_scan(cx: &Cx, id: i64, b: &Map<String, Value>) -> R<Reply> {
    if scan_row(cx, id)?.is_none() {
        return bad("no such scan");
    }
    let qso_id = number(b.get("qsoId"));
    if qso(cx, qso_id)?.is_none() {
        return bad("no such QSO");
    }
    let card = receive(cx, qso_id, &pick(b, &["route", "at"]), true)?;
    let call = qso(cx, qso_id)?.ok_or(Stop::Forward)?.call;
    cx.c().execute(
        "UPDATE qsl_scans SET card_id = ?, call = ? WHERE id = ?",
        params![card.row.id, call, id],
    )?;
    Ok(ok(shown(cx, card.row.id)?.json()))
}

fn delete_scan(cx: &Cx, id: i64) -> R<Reply> {
    let Some(s) = scan_row(cx, id)? else {
        return bad("no such scan");
    };
    cx.c()
        .execute("DELETE FROM qsl_scans WHERE id = ?", [s.id])?;
    // the file only once the row is gone for good
    if !s.file.is_empty() {
        cx.doomed
            .borrow_mut()
            .push(cx.app.data_dir.join("qsl-scans").join(&s.file));
    }
    Ok(ok(json!({ "deleted": s.id })))
}

/// A change, answered here or handed back.
pub async fn route_write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: Vec<u8>) -> Out {
    let p = req.path.clone();
    let method = req.method.clone();
    let (mut ct, mut body) = (ct, body);
    // a new card is filled from the lookup first, with nothing held
    if method == Method::POST && p == "/api/qsl/cards" {
        let Ok(b) = body_object(ct.as_deref(), &body) else {
            return Out::Forward;
        };
        let Some(b) = advised(app, b).await else {
            return Out::Forward;
        };
        let Ok(text) = serde_json::to_vec(&b) else {
            return Out::Forward;
        };
        (ct, body) = (Some("application/json".into()), text);
    }
    write(app, move |cx| {
        let p = p.as_str();
        let b = || body_object(ct.as_deref(), &body);
        if method == Method::DELETE {
            return match (item(p, "cards"), item(p, "scans")) {
                (Some((id, _)), _) => delete_card(cx, id),
                (_, Some((id, _))) => delete_scan(cx, id),
                _ => Err(Stop::Forward),
            };
        }
        match p {
            "/api/qsl/cards" => queue(cx, &b()?),
            "/api/qsl/cards/sent" => mark_sent(cx, &b()?),
            "/api/qsl/scans" => add_scan(cx, &b()?),
            "/api/qsl/settings" => put_settings(cx, &b()?),
            _ => {
                if let Some((id, tail)) = item(p, "qso").filter(|(_, t)| *t == "/received") {
                    let _ = tail;
                    // a list has JavaScript's own `at`, which is no date
                    if json_list(ct.as_deref(), &body) {
                        return bad("not a date");
                    }
                    let b = b()?;
                    let reply = b.get("reply") != Some(&Value::Bool(false));
                    return Ok(ok(receive(
                        cx,
                        id as f64,
                        &pick(&b, &["at", "route"]),
                        reply,
                    )?
                    .json()));
                }
                if let Some((id, _)) = item(p, "cards") {
                    return Ok(ok(update_card(cx, id as f64, &b()?)?.json()));
                }
                match item(p, "scans") {
                    Some((id, "")) => name_scan(cx, id, &b()?),
                    Some((id, "/match")) => match_scan(cx, id, &b()?),
                    _ => Err(Stop::Forward),
                }
            }
        }
    })
    .await
}

fn json_list(ct: Option<&str>, body: &[u8]) -> bool {
    ct.is_some_and(|t| t.starts_with("application/json"))
        && matches!(
            serde_json::from_slice::<serde_json::Value>(body),
            Ok(serde_json::Value::Array(_))
        )
}
