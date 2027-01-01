//! The changes: marks, "ask me later", the queue, written, mailed, their card arrived. Each runs in one transaction,
//! on a [`World`] read before it took the log (see `write_planned`): nothing here reads the whole log.

use super::data::{Card, World, iso, shared};
use super::lists::{card_json, picks};
use super::settings;
use crate::log::{next_id_sql, use_id};
use crate::respond::Reply;
use crate::routes::feature::{Cx, Done, R, bad, ok};
use crate::routes::lookup::home_call;
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value, json};
use w1giv_core::adif::iso_ms;
use w1giv_core::qsl_card::PER_CARD;

pub type Body = Map<String, Value>;

/// A callsign from a request: letters, digits and slashes, or refused. The licensed call of a portable one.
pub fn call_of(v: Option<&Value>) -> R<String> {
    let c = v
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_uppercase();
    if c.is_empty() || c.len() > 20 || !c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/') {
        return bad("that is not a callsign");
    }
    Ok(home_call(&c))
}

fn text(b: &Body, k: &str, max: usize) -> String {
    b.get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| *c != '\0')
        .take(max)
        .collect()
}

pub fn ids(v: Option<&Value>) -> R<Vec<i64>> {
    let Some(a) = v.and_then(Value::as_array) else {
        return bad("which ones?");
    };
    if a.len() > 500 {
        return bad("500 at a time are the most");
    }
    let mut out = vec![];
    for x in a {
        match x.as_i64() {
            Some(n) if n > 0 => {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            _ => return bad("which ones?"),
        }
    }
    Ok(out)
}

/// The time as it is, unless it is another day where he lives: then that day, as a date he picks is kept.
pub fn his_day(cx: &Cx, at: &str) -> String {
    match iso_ms(at).and_then(|t| w1giv_core::stations::local_day_ms(t, cx.log.tz)) {
        Some(d) if d != day(at) => format!("{d}T12:00:00.000Z"),
        _ => at.to_string(),
    }
}

/// A day or a time as the log writes it; None for "now".
pub fn when(cx: &Cx, v: Option<&Value>) -> R<String> {
    if v.is_some_and(|v| !v.is_string() && !v.is_null()) {
        return bad("that is not a date");
    }
    let s = v.and_then(Value::as_str).unwrap_or("").trim();
    if s.is_empty() {
        return Ok(his_day(cx, &iso(cx.clock)));
    }
    let full = if s.len() == 10 {
        format!("{s}T12:00:00.000Z")
    } else {
        s.to_string()
    };
    match iso_ms(&full) {
        Some(t) if t <= cx.clock + 2 * 86_400_000 && t > 0 => Ok(iso(t)),
        Some(_) => bad("that day has not come"),
        None => bad("that is not a date"),
    }
}

fn history(cx: &Cx, call: &str, kind: &str, words: &str) -> R<()> {
    cx.c().execute(
        "INSERT INTO qsl_history (call, at, kind, words) VALUES (?, ?, ?, ?)",
        params![call, iso(cx.clock), kind, words],
    )?;
    Ok(())
}

pub fn mark(cx: &Cx, b: &Body) -> R<Reply> {
    let call = call_of(b.get("call"))?;
    let mark = b.get("mark").and_then(Value::as_str).unwrap_or("");
    let reason = text(b, "reason", 200);
    let previous: Option<(String, String, String)> = cx
        .c()
        .query_row(
            "SELECT mark, reason, set_at FROM qsl_marks WHERE call = ?",
            [&call],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    let via = mark.strip_prefix("via ").filter(|v| {
        (3..=15).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
    });
    match mark {
        "" => {
            cx.c()
                .execute("DELETE FROM qsl_marks WHERE call = ?", [&call])?;
            history(cx, &call, "Your mark was cleared", &reason)?;
        }
        _ if mark == "yes" || mark == "no" || via.is_some() => {
            // undo puts back the day it was set
            let at = match b.get("date").and_then(Value::as_str) {
                Some(d) if iso_ms(d).is_some() => d.to_string(),
                _ => iso(cx.clock),
            };
            cx.c().execute(
                "INSERT INTO qsl_marks (call, mark, reason, set_at) VALUES (?, ?, ?, ?) ON CONFLICT(call) DO UPDATE SET mark = excluded.mark, reason = excluded.reason, set_at = excluded.set_at",
                params![call, mark, reason, at],
            )?;
            history(
                cx,
                &call,
                &match via {
                    Some(v) => format!("You marked: does QSL via {v}"),
                    None if mark == "no" => "You marked: does not direct QSL".into(),
                    None => "You marked: does direct QSL".into(),
                },
                &reason,
            )?;
            // a decision answers "ask me later"
            cx.c().execute(
                "DELETE FROM qsl_snooze WHERE call = ? AND kind = 'ask'",
                [&call],
            )?;
        }
        _ => return bad("mark is yes, no, via a manager's call, or empty"),
    }
    Ok(ok(json!({
        "call": call, "mark": mark,
        "previous": previous.map(|(m, r, d)| json!({ "mark": m, "reason": r, "date": d })),
    })))
}

pub fn snooze(cx: &Cx, b: &Body) -> R<Reply> {
    let call = call_of(b.get("call"))?;
    let kind = b.get("kind").and_then(Value::as_str).unwrap_or("");
    let days = match kind {
        "ask" => 30,
        "hide" => 90,
        _ => return bad("kind is ask or hide"),
    };
    if b.get("off").and_then(Value::as_bool) == Some(true) {
        cx.c().execute(
            "DELETE FROM qsl_snooze WHERE call = ? AND kind = ?",
            [&call, &kind.to_string()],
        )?;
        return Ok(ok(json!({ "call": call, "kind": kind, "until": null })));
    }
    let until = iso(cx.clock + days * 86_400_000);
    cx.c().execute(
        "INSERT INTO qsl_snooze (call, kind, until) VALUES (?, ?, ?) ON CONFLICT(call, kind) DO UPDATE SET until = excluded.until",
        [&call, &kind.to_string(), &until],
    )?;
    Ok(ok(json!({ "call": call, "kind": kind, "until": until })))
}

fn note_row(cx: &Cx, card: i64) -> R<()> {
    cx.c().execute(
        "INSERT OR IGNORE INTO qsl_card_notes (card_id) VALUES (?)",
        [card],
    )?;
    Ok(())
}

fn new_card(
    cx: &Cx,
    qso: i64,
    route: &str,
    via: &str,
    reason: &str,
    queued: Option<&str>,
) -> R<i64> {
    let now = iso(cx.clock);
    cx.c().execute(
        &format!(
            "INSERT INTO qsl_cards (id, qso_id, route, via, reason, queued_at, enclosed, note, created_at) VALUES ({}, ?, ?, ?, ?, ?, '', '', ?)",
            next_id_sql("qsl_cards")
        ),
        params![qso, route, via, reason, queued, now],
    )?;
    Ok(use_id(cx.c(), "qsl_cards", cx.c().last_insert_rowid())?)
}

fn set_extras(cx: &Cx, card: i64, extras: &[i64]) -> R<()> {
    cx.c()
        .execute("DELETE FROM qsl_card_qsos WHERE card_id = ?", [card])?;
    for q in extras {
        cx.c().execute(
            "INSERT OR IGNORE INTO qsl_card_qsos (card_id, qso_id) VALUES (?, ?)",
            [card, *q],
        )?;
    }
    Ok(())
}

/// The contacts asked for, each one with this station and on no other card.
fn chosen(w: &World, base: &str, want: &[i64], card: Option<i64>, max: usize) -> R<Vec<i64>> {
    if want.is_empty() {
        return bad("pick at least one contact");
    }
    if want.len() > max {
        return bad(format!("this card holds {max} contacts"));
    }
    for id in want {
        if w.q(*id).is_none_or(|q| q.base != base || q.busted) {
            return bad(format!("that contact is not with {base}"));
        }
        let other = w.card_of.get(id).map(|i| &w.cards[*i]);
        if other.is_some_and(|c| Some(c.id) != card && c.state() != "none") {
            return bad("that contact is already on another card");
        }
    }
    Ok(want.to_vec())
}

/// The contacts a new card for this station would take, leaving out those already on a card.
/// `call`: only contacts logged under it.
fn free_picks(w: &World, base: &str, live: bool, max: usize, call: Option<&str>) -> Vec<i64> {
    let free: Vec<_> = w
        .contacts(base, live)
        .into_iter()
        .filter(|q| !q.busted && on_no_card(w, q.row.id))
        .filter(|q| call.is_none_or(|c| q.row.call.eq_ignore_ascii_case(c)))
        .collect();
    picks(&free, max.min(PER_CARD))
        .iter()
        .map(|q| q.row.id)
        .collect()
}

fn on_no_card(w: &World, qso: i64) -> bool {
    w.card_of
        .get(&qso)
        .is_none_or(|i| w.cards[*i].state() == "none")
}

/// Queue a card holding `picked` (not empty), the first as its main contact.
fn put_in_queue(
    cx: &Cx,
    w: &World,
    cty: &w1giv_core::dxcc::Cty,
    base: &str,
    picked: &[i64],
    reason: &str,
) -> R<i64> {
    let station = w.brief(base, cty);
    let (main, extras) = (picked[0], &picked[1..]);
    // a manager he emptied stays emptied
    let cleared = w.cards.iter().any(|c| c.qso_id == main && c.via_cleared);
    let manager = if cleared {
        String::new()
    } else {
        station.manager
    };
    let route = if manager.is_empty() {
        "direct"
    } else {
        "manager"
    };
    let now = iso(cx.clock);
    // a row left from a card not sent after all is used again
    let card = match w.cards.iter().find(|c| c.qso_id == main) {
        Some(c) => {
            cx.c().execute(
                "UPDATE qsl_cards SET route = ?, via = ?, reason = ?, queued_at = ?, note = '' WHERE id = ?",
                params![route, manager, reason, now, c.id],
            )?;
            c.id
        }
        None => new_card(cx, main, route, &manager, reason, Some(&now))?,
    };
    set_extras(cx, card, extras)?;
    note_row(cx, card)?;
    cx.c().execute(
        "UPDATE qsl_card_notes SET written_at = NULL, verdict = ?, no_reply = 0, qsl_via = NULL, remark = NULL WHERE card_id = ?",
        params![station.verdict, card],
    )?;
    Ok(card)
}

/// "Write card", from anywhere: the card waiting for this station, or a new one, with its contacts.
pub fn write(cx: &Cx, w: &World, b: &Body) -> R<Reply> {
    let cty = cx.app.cty(cx.c());
    let max = settings::load(cx).layout.contact_rows as usize;
    let qso = b.get("qsoId").and_then(Value::as_i64);
    let base = match qso.and_then(|id| w.q(id)) {
        Some(q) => q.base.clone(),
        None if qso.is_some() => return bad("no such contact"),
        None => crate::routes::lookup::home_call(&call_of(b.get("call"))?),
    };
    // the contact the button was pressed on, when it can go on a card
    let wanted = qso.filter(|id| w.q(*id).is_some_and(|q| !q.busted));
    if let Some(c) = w.cards_of(&base).find(|c| c.open()) {
        // why the contact asked for is not on the card that opens
        let mut note = None;
        if let Some(q) = wanted.and_then(|id| w.q(id))
            && !c.qsos().any(|x| x == q.row.id)
        {
            let id = q.row.id;
            let other = w
                .q(c.qso_id)
                .filter(|m| !m.row.call.eq_ignore_ascii_case(&q.row.call));
            if c.state() == "written" {
                note = Some("That card is already written, without this contact.".to_string());
            } else if let Some(m) = other {
                note = Some(format!(
                    "The card waiting is for {}: the contact logged as {} is not on it.",
                    m.row.call, q.row.call
                ));
            } else if on_no_card(w, id) && max > 1 {
                // it takes a free row, or the last one
                let mut extras: Vec<i64> = c.qsos().filter(|x| *x != c.qso_id).collect();
                extras.truncate(max.saturating_sub(2));
                extras.push(id);
                set_extras(cx, c.id, &extras)?;
            } else {
                note = Some("That contact is not on the card that opened.".to_string());
            }
        }
        return Ok(ok(json!({ "call": base, "cardId": c.id, "note": note })));
    }
    let call = wanted.and_then(|id| w.q(id)).map(|q| q.row.call.clone());
    let mut picked = free_picks(w, &base, true, max, call.as_deref());
    if picked.is_empty() {
        // asked for by hand: an old station's contact will do
        picked = free_picks(w, &base, false, max, call.as_deref());
    }
    if let Some(id) = wanted.filter(|id| on_no_card(w, *id))
        && !picked.contains(&id)
    {
        picked.truncate(max.saturating_sub(1));
        picked.insert(0, id);
    }
    if picked.is_empty() {
        return bad(if w.contacts(&base, false).is_empty() {
            format!("no contact with {base} in the log")
        } else {
            format!("every contact with {base} is already on a card")
        });
    }
    let card = put_in_queue(cx, w, &cty, &base, &picked, "")?;
    Ok(ok(json!({ "call": base, "cardId": card })))
}

pub fn queue(cx: &Cx, w: &World, b: &Body) -> R<Reply> {
    let items = match (b.get("items"), b.get("calls")) {
        (Some(Value::Array(a)), _) => a.clone(),
        (_, Some(Value::Array(a))) => a.iter().map(|c| json!({ "call": c })).collect(),
        _ => return bad("which stations?"),
    };
    if items.is_empty() || items.len() > 500 {
        return bad("1 to 500 stations at a time");
    }
    let cty = cx.app.cty(cx.c());
    let settings = settings::load(cx);
    let max = settings.layout.contact_rows as usize;
    let mut queued = vec![];
    let mut skipped = vec![];
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        let base = call_of(item.get("call"))?;
        if !seen.insert(base.clone()) {
            continue;
        }
        if let Some(c) = w.cards_of(&base).find(|c| c.open()) {
            skipped.push(json!({ "call": base, "why": "already in the queue", "cardId": c.id }));
            continue;
        }
        let picked = if item.get("qsoIds").is_some() {
            chosen(w, &base, &ids(item.get("qsoIds"))?, None, max)?
        } else {
            free_picks(w, &base, true, max, None)
        };
        if picked.is_empty() {
            skipped.push(json!({ "call": base, "why": "no contact to put on a card" }));
            continue;
        }
        let reason = text(item.as_object().unwrap_or(&Map::new()), "reason", 80);
        let card = put_in_queue(cx, w, &cty, &base, &picked, &reason)?;
        queued.push(json!({ "call": base, "cardId": card }));
    }
    Ok(ok(json!({ "queued": queued, "skipped": skipped })))
}

fn card(w: &World, id: i64) -> R<&Card> {
    match w.cards.iter().find(|c| c.id == id) {
        Some(c) => Ok(c),
        None => bad("no such card"),
    }
}

fn view(id: i64) -> Done {
    Done::Read(Box::new(move |cx| {
        let w = shared(cx)?;
        let cty = cx.app.cty(cx.c());
        Ok(ok(card_json(&w, card(&w, id)?, &cty)))
    }))
}

/// A yes or no: anything else is refused, never taken as no.
fn flag(b: &Body, key: &str) -> R<Option<bool>> {
    match b.get(key) {
        None => Ok(None),
        Some(Value::Bool(on)) => Ok(Some(*on)),
        Some(_) => bad(format!("{key} is true or false")),
    }
}

pub fn edit(cx: &Cx, w: &World, id: i64, b: &Body) -> R<Done> {
    let c = card(w, id)?;
    note_row(cx, id)?;
    if let Some(v) = b.get("contacts") {
        if c.sent_at.is_some() {
            return bad("this card is already in the mail");
        }
        let base = w.q(c.qso_id).map(|q| q.base.clone()).unwrap_or_default();
        let max = settings::load(cx).layout.contact_rows as usize;
        let want = chosen(w, &base, &ids(Some(v))?, Some(id), max)?;
        // the card stays on its main contact when that is still one of them
        let main = if want.contains(&c.qso_id) {
            c.qso_id
        } else {
            want[0]
        };
        if main != c.qso_id {
            // another card row, not in use, may hold the new main contact
            if let Some(other) = w.cards.iter().find(|x| x.qso_id == main && x.id != id) {
                // pictures and contacts of that unused row come over
                cx.c().execute(
                    "UPDATE qsl_scans SET card_id = ? WHERE card_id = ?",
                    [id, other.id],
                )?;
                cx.c()
                    .execute("DELETE FROM qsl_card_qsos WHERE card_id = ?", [other.id])?;
                cx.c()
                    .execute("DELETE FROM qsl_card_notes WHERE card_id = ?", [other.id])?;
                cx.c()
                    .execute("DELETE FROM qsl_cards WHERE id = ?", [other.id])?;
            }
            cx.c()
                .execute("UPDATE qsl_cards SET qso_id = ? WHERE id = ?", [main, id])?;
        }
        let extras: Vec<i64> = want.into_iter().filter(|x| *x != main).collect();
        set_extras(cx, id, &extras)?;
    }
    if let Some(v) = b.get("remark") {
        if !v.is_string() && !v.is_null() {
            return bad("remark is a text");
        }
        let remark = v.as_str().map(|s| {
            s.chars()
                .filter(|c| *c != '\0')
                .take(120)
                .collect::<String>()
        });
        cx.c().execute(
            "UPDATE qsl_card_notes SET remark = ? WHERE card_id = ?",
            params![remark, id],
        )?;
    }
    if let Some(v) = b.get("qslVia") {
        let chosen = match v {
            Value::Null => None,
            Value::Array(a) => Some(
                ["direct", "buro", "lotw"]
                    .iter()
                    .filter(|k| a.iter().any(|x| x.as_str() == Some(k)))
                    .copied()
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            _ => return bad("qslVia is a list of direct, buro, lotw"),
        };
        cx.c().execute(
            "UPDATE qsl_card_notes SET qsl_via = ? WHERE card_id = ?",
            params![chosen, id],
        )?;
    }
    if let Some(on) = flag(b, "written")? {
        if c.sent_at.is_some() {
            return bad("this card is already in the mail");
        }
        // a second press keeps the first day; back to the cards to write needs a place in that queue
        let at = on.then(|| {
            c.written_at
                .clone()
                .unwrap_or_else(|| his_day(cx, &iso(cx.clock)))
        });
        cx.c().execute(
            "UPDATE qsl_card_notes SET written_at = ? WHERE card_id = ?",
            params![at, id],
        )?;
        cx.c().execute(
            "UPDATE qsl_cards SET queued_at = COALESCE(queued_at, ?) WHERE id = ?",
            params![iso(cx.clock), id],
        )?;
    }
    if let Some(on) = flag(b, "noReply")? {
        if on && (c.rcvd_at.is_none() || c.sent_at.is_some()) {
            return bad("that is for a card of theirs we have not answered");
        }
        // the place in the queue stays: taking this back puts the card where it was
        cx.c().execute(
            "UPDATE qsl_card_notes SET no_reply = ? WHERE card_id = ?",
            params![i64::from(on), id],
        )?;
        if !on && c.sent_at.is_none() {
            cx.c().execute(
                "UPDATE qsl_cards SET queued_at = COALESCE(queued_at, ?) WHERE id = ?",
                params![iso(cx.clock), id],
            )?;
        }
    }
    if flag(b, "first")? == Some(true) {
        if c.state() != "write" {
            return bad("only a card still to be written has a place in that list");
        }
        let top = w
            .cards
            .iter()
            .filter(|x| x.state() == "write" && x.id != id)
            .filter_map(|x| x.queued_at.as_deref().and_then(iso_ms))
            .min();
        if let Some(t) = top {
            cx.c().execute(
                "UPDATE qsl_cards SET queued_at = ? WHERE id = ?",
                params![iso(t - 1), id],
            )?;
        }
    }
    Ok(view(id))
}

/// Put a card back that was just taken out: `card` is what [`remove`] answered with.
pub fn put_back(cx: &Cx, w: &World, b: &Body) -> R<Done> {
    let Some(v) = b.get("card").and_then(Value::as_object) else {
        return bad("which card?");
    };
    let want = ids(v.get("contacts"))?;
    let Some(base) = want.first().and_then(|id| w.q(*id)).map(|q| q.base.clone()) else {
        return bad("no such contact");
    };
    let max = settings::load(cx).layout.contact_rows as usize;
    let want = chosen(w, &base, &want, None, max.max(want.len().min(PER_CARD)))?;
    let time = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .and_then(iso_ms)
            .filter(|t| *t > 0 && *t <= cx.clock)
            .map(iso)
    };
    let route = match text(v, "route", 10).as_str() {
        "bureau" => "bureau",
        "manager" => "manager",
        _ => "direct",
    };
    let (via, reason) = (text(v, "via", 20), text(v, "reason", 80));
    let queued = time("queuedAt").unwrap_or_else(|| iso(cx.clock));
    // an empty row left on that contact makes room
    if let Some(old) = w.cards.iter().find(|c| c.qso_id == want[0]) {
        drop_card(cx, old.id)?;
    }
    let id = new_card(cx, want[0], route, &via, &reason, Some(&queued))?;
    set_extras(cx, id, &want[1..])?;
    note_row(cx, id)?;
    let remark = v
        .get("remark")
        .filter(|r| r.is_string())
        .map(|_| text(v, "remark", 120));
    let ticks = v
        .get("qslVia")
        .filter(|r| r.is_string())
        .map(|_| text(v, "qslVia", 40));
    cx.c().execute(
        "UPDATE qsl_card_notes SET written_at = ?, remark = ?, qsl_via = ?, verdict = ?, via_cleared = ? WHERE card_id = ?",
        params![
            time("writtenAt"),
            remark,
            ticks,
            text(v, "verdict", 30),
            v.get("viaCleared").and_then(Value::as_bool) == Some(true),
            id
        ],
    )?;
    cx.c().execute(
        "UPDATE qsl_cards SET note = ? WHERE id = ?",
        params![text(v, "note", 500), id],
    )?;
    Ok(view(id))
}

fn drop_card(cx: &Cx, id: i64) -> R<()> {
    cx.c().execute(
        "UPDATE qsl_scans SET card_id = NULL WHERE card_id = ?",
        [id],
    )?;
    for t in [
        "qsl_card_qsos",
        "qsl_card_notes",
        "qsl_receipts",
        "qsl_receipt_qsos",
    ] {
        cx.c()
            .execute(&format!("DELETE FROM {t} WHERE card_id = ?"), [id])?;
    }
    cx.c().execute("DELETE FROM qsl_cards WHERE id = ?", [id])?;
    Ok(())
}

/// Take a card out of the queue. One in the mail stays: its date and postage are the record of the year.
pub fn remove(cx: &Cx, w: &World, id: i64) -> R<Reply> {
    let c = card(w, id)?;
    if c.rcvd_at.is_some() {
        return bad("their card is on this one: use \"no reply\" instead");
    }
    if c.sent_at.is_some() {
        return bad("this card is already in the mail: use \"Not mailed\" first");
    }
    drop_card(cx, id)?;
    Ok(ok(json!({ "deleted": id, "card": {
        "contacts": c.qsos().collect::<Vec<_>>(), "route": c.route, "via": c.via, "viaCleared": c.via_cleared,
        "reason": c.reason, "note": c.note, "queuedAt": c.queued_at, "writtenAt": c.written_at,
        "remark": c.remark, "qslVia": c.qsl_via, "verdict": c.verdict,
    } })))
}

/// Change the count of a stamp; true when the count moved (not counted, or none left: no).
fn stock(cx: &Cx, stamp: &str, by: i64) -> R<bool> {
    let key = format!("qsl.stock.{stamp}");
    // not counted until he says how many he has
    if let Some(n) = cx
        .log
        .get_state(&key)
        .and_then(|v| v.trim().parse::<i64>().ok())
    {
        let next = (n + by).max(0);
        cx.log.set_state(&key, &next.to_string())?;
        return Ok(next != n);
    }
    Ok(false)
}

pub fn mail(cx: &Cx, w: &World, b: &Body) -> R<Reply> {
    let which = ids(b.get("ids"))?;
    let at = when(cx, b.get("at"))?;
    let forced = match b.get("stamp").and_then(Value::as_str).unwrap_or("auto") {
        "auto" | "" => None,
        "us" => Some("us"),
        "intl" => Some("intl"),
        _ => return bad("stamp is auto, us or intl"),
    };
    let cty = cx.app.cty(cx.c());
    let s = settings::load(cx);
    let (mut mailed, mut cents, mut skipped) = (vec![], 0, 0);
    for id in which {
        let c = card(w, id)?;
        // already mailed (a second press, another device): left as it is
        if c.sent_at.is_some() {
            skipped += 1;
            continue;
        }
        // (a day of leeway: the contact's date is UTC, the mailing day his own)
        let made = c
            .qsos()
            .filter_map(|x| w.q(x))
            .filter_map(|q| iso_ms(&q.row.ts))
            .max();
        if made
            .zip(iso_ms(&at))
            .is_some_and(|(m, a)| a < m - 86_400_000)
        {
            return bad("that day is before the contact on the card");
        }
        let base = w.q(c.qso_id).map(|q| q.base.clone()).unwrap_or_default();
        let station = w.brief(&base, &cty);
        // a card for the bureau goes in its parcel: no postcard stamp
        let stamp = match c.route.as_str() {
            "bureau" => "",
            _ => forced.unwrap_or(
                if w.destination(c, &base, &station.manager, &cty).overseas {
                    "intl"
                } else {
                    "us"
                },
            ),
        };
        let price = match stamp {
            "intl" => s.postage_intl,
            "us" => s.postage_us,
            _ => 0,
        };
        cx.c().execute(
            "UPDATE qsl_cards SET sent_at = ?, queued_at = COALESCE(queued_at, ?), postage_cents = ? WHERE id = ?",
            params![at, at, price, id],
        )?;
        note_row(cx, id)?;
        let took = !stamp.is_empty() && stock(cx, stamp, -1)?;
        cx.c().execute(
            "UPDATE qsl_card_notes SET stamp = ?, verdict = ?, written_at = COALESCE(written_at, ?), took_stamp = ?, mail_wrote = ? WHERE card_id = ?",
            params![stamp, station.verdict, at, took, c.written_at.is_none(), id],
        )?;
        cents += price;
        mailed.push(id);
    }
    Ok(ok(
        json!({ "mailed": mailed, "cents": cents, "alreadyMailed": skipped, "at": at }),
    ))
}

pub fn unmail(cx: &Cx, w: &World, b: &Body) -> R<Reply> {
    let which = ids(b.get("ids"))?;
    let mut undone = vec![];
    for id in which {
        let c = card(w, id)?;
        let Some(sent) = c.sent_at.as_deref() else {
            continue;
        };
        // what goes is kept in the station's history
        let base = w.q(c.qso_id).map(|q| q.base.clone()).unwrap_or_default();
        let cents = c.postage_cents.unwrap_or(0);
        history(
            cx,
            &base,
            "not mailed",
            &format!(
                "it was marked mailed on {}, {cents} cents postage",
                day(sent)
            ),
        )?;
        cx.c().execute(
            "UPDATE qsl_cards SET sent_at = NULL, postage_cents = NULL WHERE id = ?",
            [id],
        )?;
        // only what mailing did is undone
        if c.took_stamp {
            stock(cx, &c.stamp, 1)?;
        }
        cx.c().execute(
            "UPDATE qsl_card_notes SET stamp = '', written_at = CASE WHEN ?2 THEN NULL ELSE written_at END, took_stamp = NULL, mail_wrote = NULL WHERE card_id = ?1",
            params![id, c.mail_wrote],
        )?;
        undone.push(id);
    }
    Ok(ok(json!({ "unmailed": undone })))
}

fn day(at: &str) -> &str {
    at.get(..10).unwrap_or(at)
}

/// A "does not direct QSL" mark is cleared only by a card dated the day it was set or later, and comes back when that
/// date turns out to be earlier. True when this cleared one.
fn settle_mark(cx: &Cx, base: &str, card: i64, qso: i64, rcvd: &str) -> R<bool> {
    let now: Option<(String, String, String)> = cx
        .c()
        .query_row(
            "SELECT mark, reason, set_at FROM qsl_marks WHERE call = ?",
            [base],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match now {
        Some((mark, reason, set)) if mark == "no" && day(rcvd) >= day(&his_day(cx, &set)) => {
            cx.c()
                .execute("DELETE FROM qsl_marks WHERE call = ?", [base])?;
            cx.c().execute(
                "INSERT INTO qsl_receipts (card_id, qso_id, mark_reason, mark_at) VALUES (?, ?, ?, ?) ON CONFLICT(card_id) DO UPDATE SET mark_reason = excluded.mark_reason, mark_at = excluded.mark_at",
                params![card, qso, reason, set],
            )?;
            history(cx, base, "mark cleared", "their paper card arrived")?;
            Ok(true)
        }
        Some(_) => Ok(false),
        None => {
            let kept: Option<(Option<String>, Option<String>)> = cx
                .c()
                .query_row(
                    "SELECT mark_reason, mark_at FROM qsl_receipts WHERE card_id = ?",
                    [card],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((reason, Some(set))) = kept
                && day(rcvd) < day(&his_day(cx, &set))
            {
                restore_mark(cx, base, reason.as_deref().unwrap_or(""), &set)?;
                cx.c().execute(
                    "UPDATE qsl_receipts SET mark_reason = NULL, mark_at = NULL WHERE card_id = ?",
                    [card],
                )?;
            }
            Ok(false)
        }
    }
}

fn restore_mark(cx: &Cx, base: &str, reason: &str, set: &str) -> R<()> {
    let put = cx.c().execute(
        "INSERT OR IGNORE INTO qsl_marks (call, mark, reason, set_at) VALUES (?, 'no', ?, ?)",
        params![base, reason, set],
    )?;
    if put > 0 {
        history(cx, base, "mark restored", "their card was taken back")?;
    }
    Ok(())
}

/// Their paper card arrived for a contact: the card it answers is marked, or one is made (ours to write, unless no
/// reply is owed). `file`: the picture that says so, None when he does. What it changed is kept, so it can be
/// taken back. A "does not direct QSL" mark older than the card is cleared, and the answer says so.
pub fn arrived(
    cx: &Cx,
    w: &mut World,
    qso_id: i64,
    at: Option<&str>,
    no_reply: bool,
    file: Option<i64>,
) -> R<(i64, bool)> {
    let Some(q) = w.q(qso_id) else {
        return bad("no such contact");
    };
    let base = q.base.clone();
    let now = iso(cx.clock);
    // the contact named gets the receipt itself: never another contact's card
    let found = w
        .card_of
        .get(&qso_id)
        .map(|i| &w.cards[*i])
        .filter(|c| !c.gone);
    // their card for a contact from another place than the one already received is another card
    let found = found.filter(|c| {
        c.rcvd_at.is_none()
            || c.qso_id == qso_id
            || w.confirms(c)
                .first()
                .is_none_or(|t| t.state == q.state && t.dxcc == q.dxcc)
    });
    let ours_out = w
        .cards_of(&base)
        .any(|c| !c.gone && (c.sent_at.is_some() || c.queued_at.is_some()));
    let day_given = at.map(str::to_string);
    let had = found.and_then(|c| c.rcvd_at.clone());
    let when = day_given
        .or_else(|| had.clone())
        .unwrap_or_else(|| his_day(cx, &now));
    let made = found.is_none();
    let mut queued = false;
    let id = match found {
        Some(c) => {
            cx.c().execute(
                "UPDATE qsl_cards SET rcvd_at = ?, rcvd_route = COALESCE(rcvd_route, route) WHERE id = ?",
                params![when, c.id],
            )?;
            if c.sent_at.is_none() && c.queued_at.is_none() && !no_reply && c.rcvd_at.is_none() {
                cx.c().execute(
                    "UPDATE qsl_cards SET queued_at = ? WHERE id = ?",
                    params![now, c.id],
                )?;
                queued = true;
            }
            c.id
        }
        None => {
            let reason = "Reply to their card";
            let id = new_card(
                cx,
                qso_id,
                "direct",
                "",
                reason,
                (!no_reply && !ours_out).then_some(now.as_str()),
            )?;
            cx.c().execute(
                "UPDATE qsl_cards SET rcvd_at = ?, rcvd_route = 'direct' WHERE id = ?",
                params![when, id],
            )?;
            id
        }
    };
    if had.is_none() {
        cx.c().execute(
            "INSERT OR REPLACE INTO qsl_receipts (card_id, qso_id, file_id, made, queued) VALUES (?, ?, ?, ?, ?)",
            params![id, qso_id, file, made, queued],
        )?;
    } else if file.is_none() {
        // he says so himself: no picture is needed to keep it
        cx.c().execute(
            "UPDATE qsl_receipts SET file_id = NULL WHERE card_id = ?",
            [id],
        )?;
    }
    // what the change under way goes on to read
    if let Some(c) = w.cards.iter_mut().find(|c| c.id == id) {
        c.rcvd_at = Some(when.clone());
    }
    if had.is_none() {
        w.receipts.insert(id, qso_id);
    }
    note_row(cx, id)?;
    if no_reply {
        cx.c().execute(
            "UPDATE qsl_card_notes SET no_reply = 1 WHERE card_id = ?",
            [id],
        )?;
    }
    let cleared = settle_mark(cx, &base, id, qso_id, &when)?;
    Ok((id, cleared))
}

/// Take a card's receipt back, with all it did: the card made for it, the place in the queue, the cleared mark.
pub fn unreceive(cx: &Cx, w: &mut World, id: i64) -> R<()> {
    let Some(i) = w.cards.iter().position(|c| c.id == id) else {
        return Ok(());
    };
    let kept: Option<(bool, bool, Option<String>, Option<String>)> = cx
        .c()
        .query_row(
            "SELECT made, queued, mark_reason, mark_at FROM qsl_receipts WHERE card_id = ?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let c = w.cards[i].clone();
    let base = w.q(c.qso_id).map(|q| q.base.clone()).unwrap_or_default();
    cx.c().execute(
        "UPDATE qsl_cards SET rcvd_at = NULL, rcvd_route = NULL WHERE id = ?",
        [id],
    )?;
    w.cards[i].rcvd_at = None;
    if let Some(at) = &c.rcvd_at {
        history(
            cx,
            &base,
            "not received",
            &format!("their card was marked received on {}", day(at)),
        )?;
    }
    // "no reply needed" was said of that card of theirs
    cx.c().execute(
        "UPDATE qsl_card_notes SET no_reply = 0 WHERE card_id = ?",
        [id],
    )?;
    w.cards[i].no_reply = false;
    // a card he has written or mailed since stays as it is
    if c.sent_at.is_none() && c.written_at.is_none() {
        if kept.as_ref().is_some_and(|k| k.0) {
            cx.c().execute(
                "UPDATE qsl_scans SET card_id = NULL WHERE card_id = ?",
                [id],
            )?;
            cx.c()
                .execute("DELETE FROM qsl_card_qsos WHERE card_id = ?", [id])?;
            cx.c()
                .execute("DELETE FROM qsl_card_notes WHERE card_id = ?", [id])?;
            cx.c().execute("DELETE FROM qsl_cards WHERE id = ?", [id])?;
            w.cards[i].gone = true;
            w.cards[i].queued_at = None;
        } else if kept
            .as_ref()
            .map_or(c.reason == "Reply to their card", |k| k.1)
        {
            cx.c()
                .execute("UPDATE qsl_cards SET queued_at = NULL WHERE id = ?", [id])?;
            w.cards[i].queued_at = None;
        }
    }
    if let Some((_, _, reason, Some(set))) = kept {
        restore_mark(cx, &base, reason.as_deref().unwrap_or(""), &set)?;
    }
    for t in ["qsl_receipts", "qsl_receipt_qsos"] {
        cx.c()
            .execute(&format!("DELETE FROM {t} WHERE card_id = ?"), [id])?;
    }
    w.named.remove(&id);
    Ok(())
}

pub fn received(cx: &Cx, w: &mut World, b: &Body) -> R<Done> {
    let at = match b.get("at") {
        Some(v) if !v.is_null() && v.as_str() != Some("") => Some(when(cx, Some(v))?),
        _ => None,
    };
    let no_reply = flag(b, "noReply")? == Some(true);
    // what their card names: each card of his among them is answered by it, the rest go with the first
    let groups: Vec<Vec<i64>> = match b.get("qsoIds") {
        Some(v) => named_groups(w, &ids(Some(v))?)?,
        None => match (
            b.get("cardId").and_then(Value::as_i64),
            b.get("qsoId").and_then(Value::as_i64),
        ) {
            (Some(card_id), _) => vec![vec![card(w, card_id)?.qso_id]],
            (_, Some(q)) => vec![vec![q]],
            _ => return bad("which contact?"),
        },
    };
    let ticked = b.contains_key("qsoIds");
    let (mut done, mut cleared) = (Vec::new(), false);
    for group in &groups {
        let (id, mark) = arrived(cx, w, group[0], at.as_deref(), no_reply, None)?;
        cleared |= mark;
        if ticked {
            // one already named by a picture or an earlier press stays named
            cx.c().execute(
                "INSERT OR IGNORE INTO qsl_receipt_qsos (card_id, qso_id) SELECT card_id, qso_id FROM qsl_receipts WHERE card_id = ?",
                [id],
            )?;
            for q in group {
                cx.c().execute(
                    "INSERT OR IGNORE INTO qsl_receipt_qsos (card_id, qso_id) VALUES (?, ?)",
                    [id, *q],
                )?;
            }
        }
        done.push(id);
    }
    let id = done[0];
    Ok(Done::Read(Box::new(move |cx| {
        let w = shared(cx)?;
        let cty = cx.app.cty(cx.c());
        // the card of ours it answers, when it came for another contact than the one we wrote
        let of = w
            .cards
            .iter()
            .find(|c| c.answer.as_ref().is_some_and(|a| a.0 == id))
            .map_or(id, |c| c.id);
        Ok(ok(
            json!({ "card": card_json(&w, card(&w, of)?, &cty), "cardIds": done, "markCleared": cleared }),
        ))
    })))
}

/// The contacts their card names, split by which of his cards each is on.
fn named_groups(w: &World, want: &[i64]) -> R<Vec<Vec<i64>>> {
    let Some(base) = want.first().and_then(|id| w.q(*id)).map(|q| q.base.clone()) else {
        return bad("pick at least one contact");
    };
    if want.len() > 40 {
        return bad("that is more contacts than one card names");
    }
    let mut on: Vec<(i64, Vec<i64>)> = Vec::new();
    let mut loose = Vec::new();
    for id in want {
        if w.q(*id).is_none_or(|q| q.base != base || q.busted) {
            return bad(format!("that contact is not with {base}"));
        }
        let card = w.card_of.get(id).map(|i| &w.cards[*i]);
        match card.filter(|c| !c.gone && c.state() != "none") {
            Some(c) => match on.iter_mut().find(|g| g.0 == c.id) {
                Some(g) => g.1.push(*id),
                None => on.push((c.id, vec![*id])),
            },
            None => loose.push(*id),
        }
    }
    let mut out: Vec<Vec<i64>> = on.into_iter().map(|g| g.1).collect();
    match out.first_mut() {
        Some(first) => first.extend(loose),
        None => out.push(loose),
    }
    Ok(out)
}

/// "That card did not arrive after all."
pub fn not_received(cx: &Cx, w: &mut World, b: &Body) -> R<Done> {
    let Some(id) = b.get("cardId").and_then(Value::as_i64) else {
        return bad("which card?");
    };
    // one press marked several cards: one press takes them all back
    let all = match b.get("cardIds") {
        Some(v) => ids(Some(v))?,
        None => vec![id],
    };
    for one in all {
        // ours was answered by a card for another contact: that is the one taken back
        let of = card(w, one)?.answer.as_ref().map_or(one, |a| a.0);
        unreceive(cx, w, of)?;
    }
    Ok(Done::Read(Box::new(move |cx| {
        let w = shared(cx)?;
        let cty = cx.app.cty(cx.c());
        // the card may have existed only for that receipt
        match w.cards.iter().find(|c| c.id == id) {
            Some(c) => Ok(ok(card_json(&w, c, &cty))),
            None => Ok(ok(json!({ "deleted": id }))),
        }
    })))
}
