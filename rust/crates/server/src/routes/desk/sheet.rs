//! The copy sheet: one card at a time, its boxes in the order of the card, the address in block capitals, what is
//! missing or odd, and remarks to choose from.

use super::data::{Card, Q, World, shared};
use super::lists::{contact_json, state_name};
use super::settings;
use crate::db::{self};
use crate::respond::Reply;
use crate::routes::feature::{Cx, R, ok};
use serde_json::{Value, json};
use w1giv_core::adif::iso_ms;
use w1giv_core::geo::{grid_to_lat_lon, path_to};
use w1giv_core::jsutil;
use w1giv_core::qsl_card::{
    QslVia, SheetContact, SheetData, address_lines, boxes, short_us_address,
};
use w1giv_core::qsl_who::Verdict;
use w1giv_core::qsl_words::refuses_lotw;

/// How far it was. Exact only with six characters of both grids: four are a field some 200 km wide. The lookup's grid is
/// used where it is the finer form of the one logged, or where none is logged by a station at home.
fn distance(cx: &Cx, q: &Q, their_grid: &str) -> Option<String> {
    let f = q.row.full_fields();
    let mine = f.get("MY_GRIDSQUARE").cloned().or_else(|| {
        cx.stations
            .iter()
            .find(|s| s.id == q.row.station)
            .map(|s| s.grid.clone())
    })?;
    let logged = f
        .get("GRIDSQUARE")
        .map(|g| g.trim().to_uppercase())
        .unwrap_or_default();
    let home = their_grid.trim().to_uppercase();
    let theirs = if logged.is_empty() {
        q.row.call.eq_ignore_ascii_case(&q.base).then_some(home)?
    } else if logged.len() < home.len() && home.starts_with(&logged) {
        home
    } else {
        logged
    };
    let km = path_to(grid_to_lat_lon(&mine)?, grid_to_lat_lon(&theirs)?).km;
    let mi = km * 0.621_371;
    Some(if mine.trim().len() >= 6 && theirs.len() >= 6 {
        format!(
            "{} km ({} mi) between us",
            jsutil::to_fixed(km, 0),
            jsutil::to_fixed(mi, 0)
        )
    } else {
        let tens = |v: f64| jsutil::to_fixed((v / 10.0).round() * 10.0, 0);
        format!("About {} km ({} mi) between us", tens(km), tens(mi))
    })
}

/// Solar flux, A and K of the hour nearest the contact, within half a day.
fn solar(cx: &Cx, q: &Q) -> Option<String> {
    if !db::has_table(cx.c(), "perf_solar") {
        return None;
    }
    let t = iso_ms(&q.row.ts)?;
    let (sfi, a, k): (Option<f64>, Option<f64>, Option<f64>) = cx
        .c()
        .query_row(
            "SELECT sfi, a, k FROM perf_solar WHERE at BETWEEN ?1 - 43200000 AND ?1 + 43200000 ORDER BY ABS(at - ?1) LIMIT 1",
            [t],
            |r| Ok((r.get(0).ok(), r.get(1).ok(), r.get(2).ok())),
        )
        .ok()?;
    let part = |n: &str, v: Option<f64>| {
        v.filter(|v| v.is_finite())
            .map(|v| format!("{n} {}", jsutil::number_to_string(v)))
    };
    let out: Vec<String> = [part("SFI", sfi), part("A", a), part("K", k)]
        .into_iter()
        .flatten()
        .collect();
    (!out.is_empty()).then(|| out.join(" "))
}

/// The first contact with a state or a country, when one of these is it: the first from any of his stations, and only
/// when it is certain. An earlier contact in the US whose state is not known may have been there.
fn first_with(w: &World, on: &[&Q]) -> Option<String> {
    let oldest = |same: &dyn Fn(&Q) -> bool| {
        w.qsos
            .iter()
            .rev()
            .find(|q| !q.busted && same(q))
            .map(|q| q.row.id)
    };
    for q in on {
        if let Some(s) = &q.state
            && oldest(&|x| {
                x.state.as_ref() == Some(s) || (x.dxcc == Some(291) && x.state.is_none())
            }) == Some(q.row.id)
        {
            return Some(format!("My first contact with {}", state_name(s)));
        }
        if let Some(d) = q.dxcc
            && d != 291
            && !q.entity.is_empty()
            && oldest(&|x| x.dxcc == Some(d)) == Some(q.row.id)
        {
            return Some(format!("My first contact with {}", q.entity));
        }
    }
    None
}

/// What to say of a contact made away from their home, whose state is therefore not known.
pub fn away(q: &Q) -> Option<String> {
    let (logged, home, state) = q.elsewhere.as_ref()?;
    let state = state_name(state);
    Some(format!(
        "Their home is in {state} ({home}), but they sent grid {logged}: they were elsewhere, so this contact does not count for {state}."
    ))
}

fn one(cx: &Cx, w: &World, s: &settings::Settings, c: &Card) -> Value {
    let cty = cx.app.cty(cx.c());
    let on: Vec<&Q> = c.qsos().filter_map(|id| w.q(id)).collect();
    let mut on = on;
    on.sort_by(|a, b| b.row.ts.cmp(&a.row.ts));
    // what the layout has no row for is not written: nothing on the card may speak of it
    let rows = s.layout.contact_rows.max(1) as usize;
    let left_off = on.len().saturating_sub(rows);
    let all = on.clone();
    on.truncate(rows);
    let base = w.q(c.qso_id).map(|q| q.base.clone()).unwrap_or_default();
    let station = w.station(&base, &cty);
    let their_grid = station.look.map(|l| l.field("grid")).unwrap_or_default();
    let mut remarks: Vec<String> = vec![];
    if let Some(f) = first_with(w, &on) {
        remarks.push(f);
    }
    if let Some(q) = on.first() {
        if let Some(d) = distance(cx, q, &their_grid) {
            remarks.push(d);
        }
        if let Some(sun) = solar(cx, q) {
            remarks.push(sun);
        }
    }
    remarks.push("Thanks for the contact, 73".into());
    // never chosen: the first suggestion. An empty choice stays empty.
    let remark = c
        .remark
        .clone()
        .unwrap_or_else(|| remarks.first().cloned().unwrap_or_default());
    let contacts: Vec<SheetContact> = on
        .iter()
        .map(|q| {
            let f = q.row.full_fields();
            let g = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
            let grid = g("MY_GRIDSQUARE");
            SheetContact {
                ts: q.row.ts.clone(),
                band: q.row.band.clone(),
                freq: q.row.freq.clone().unwrap_or_default(),
                mode: q.mode.clone(),
                rst_sent: g("RST_SENT"),
                rst_rcvd: g("RST_RCVD"),
                rig: g("MY_RIG"),
                antenna: g("MY_ANTENNA"),
                power: g("TX_PWR"),
                my_grid: if grid.is_empty() {
                    cx.stations
                        .iter()
                        .find(|x| x.id == q.row.station)
                        .map(|x| x.grid.clone())
                        .unwrap_or_default()
                } else {
                    grid
                },
            }
        })
        .collect();
    // their own words about LoTW: the QRZ line and the sentences of their page
    let refuses = station
        .judgement
        .evidence
        .iter()
        .filter(|e| matches!(e.source, "QRZ QSL info" | "QRZ bio"))
        .any(|e| refuses_lotw(&e.words))
        // or QRZ's own flag, when nothing they wrote speaks of LoTW
        || station.look.is_some_and(|l| {
            l.raw
                .as_ref()
                .and_then(|r| r.get("lotw"))
                .and_then(Value::as_str)
                == Some("0")
        }) && !station
            .judgement
            .evidence
            .iter()
            .any(|e| e.words.to_uppercase().contains("LOTW"));
    let qsl_via = QslVia::decide(
        on.iter().any(|q| q.row.lotw_qsl != 1),
        refuses,
        c.qsl_via.as_deref(),
    );
    // "To radio" is the call as it is logged (K7QQQ/7): that of the card's main contact
    let used = w
        .q(c.qso_id)
        .map_or_else(|| base.clone(), |q| q.row.call.to_uppercase());
    let mut logged: Vec<String> = on.iter().map(|q| q.row.call.to_uppercase()).collect();
    logged.sort();
    logged.dedup();
    // the card goes to the address of whoever handles it
    let dest = w.destination(
        c,
        &base,
        station.judgement.manager.as_deref().unwrap_or(""),
        &cty,
    );
    let (to, address, overseas) = (dest.to.clone(), dest.address.clone(), dest.overseas);
    let data = SheetData {
        call: used,
        via: if to == base {
            String::new()
        } else {
            to.clone()
        },
        contacts,
        answering: c.rcvd_at.is_some(),
        qsl_via,
        remark: remark.clone(),
    };
    // "ATTN" is for whoever the card goes to: the station, or its manager
    let lines = address
        .as_ref()
        .map(|(a, _)| address_lines(a, &to, overseas, s.layout.address_lines as usize))
        .unwrap_or_default();
    let mut problems: Vec<String> = vec![];
    if logged.len() > 1 {
        problems.push(format!(
            "The contacts on this card are logged as {}. Check \"To radio\" before writing.",
            logged.join(" and ")
        ));
    }
    if c.via.is_empty() && to != base {
        problems.push(format!(
            "Addressed to {to}, the QSL manager their words name. To send it to them directly, choose Straight to them under More on the To write page."
        ));
    }
    if left_off > 0 {
        problems.push(format!(
            "The card layout has {rows} contact rows: {left_off} more on this card {} not written.",
            if left_off == 1 { "is" } else { "are" }
        ));
    }
    if c.route == "bureau" {
        problems.push("This card is marked to go by the bureau, not as a postcard.".into());
    }
    for q in on.iter().filter(|q| q.busted) {
        problems.push(format!(
            "The contact with {} on this card is marked as a busted call.",
            q.row.call.to_uppercase()
        ));
    }
    for q in &on {
        if let Some(t) = away(q) {
            problems.push(t);
        }
    }
    if data.contacts.iter().any(|c| c.rst_sent.is_empty()) {
        problems.push("No report sent is logged for a contact".into());
    }
    // the station's gear of today is filled in where the log says none: a year on it may be another
    if on.iter().any(|q| {
        !["MY_RIG", "MY_ANTENNA"]
            .iter()
            .all(|k| q.fields.contains_key(*k))
            && iso_ms(&q.row.ts).is_some_and(|t| w.now - t > 365 * 86_400_000)
    }) {
        problems.push("The radio and antenna are your station's settings, not from the log of that day: check them for a contact this old.".into());
    }
    if lines.is_empty() {
        problems.push(if dest.looked {
            format!("No mailing address found for {to}. Check QRZ.")
        } else {
            format!("{to} has not been looked up yet. Check QRZ.")
        });
    }
    if overseas
        && !lines.is_empty()
        && address
            .as_ref()
            .is_some_and(|(a, _)| a.country.trim().is_empty())
    {
        problems.push("The address has no country. Check QRZ before writing it.".into());
    }
    if !overseas && !lines.is_empty() && address.as_ref().is_some_and(|(a, _)| short_us_address(a))
    {
        problems.push("The address has no state or a short ZIP. Check QRZ.".into());
    }
    if let Some(l) = &station.licence {
        problems.push(format!(
            "Their FCC licence is {}. A card may not reach them.",
            l.to_lowercase()
        ));
    }
    if let Some(m) = &station.moved {
        problems.push(format!("Address differs: {m}"));
    }
    let live = w1giv_core::stations::live_station(cx.stations, &cx.today()).map(|x| x.id.clone());
    let mut away: Vec<String> = on
        .iter()
        .filter(|q| live.as_ref().is_some_and(|l| *l != q.row.station))
        .filter_map(|q| cx.stations.iter().find(|s| s.id == q.row.station))
        .map(|s| match &s.state {
            Some(st) => format!("{}, {st}", s.grid),
            None => s.grid.clone(),
        })
        .collect();
    away.dedup();
    if !away.is_empty() {
        problems.push(format!(
            "Contact from another location: {}. Write it on the card.",
            away.join("; ")
        ));
    }
    match station.judgement.verdict {
        Verdict::ConfirmedNo => {
            problems.push("You marked this station as not sending cards".into())
        }
        Verdict::Online => {
            problems.push("This station asks for card requests online (OQRS)".into())
        }
        Verdict::Envelope => problems.push("This station asks for an envelope or money".into()),
        Verdict::SuspectedNo => {
            problems.push("This station may not reply. See the evidence.".into())
        }
        _ => {}
    }
    json!({
        "cardId": c.id, "call": base, "to": to, "rows": s.layout.contact_rows, "name": address.as_ref().map(|(a, _)| a.name.clone()),
        "boxes": serde_json::to_value(boxes(&s.layout, &data)).unwrap_or(Value::Null),
        "address": lines, "stamp": if c.route == "bureau" { "" } else if overseas { "intl" } else { "us" },
        "problems": problems, "remarks": remarks, "remark": remark,
        "contacts": all.iter().map(|q| contact_json(q)).collect::<Vec<_>>(),
        "others": w.contacts(&base, false).iter().filter(|q| !c.qsos().any(|id| id == q.row.id)).map(|q| contact_json(q)).collect::<Vec<_>>(),
        "written": c.written_at.is_some(), "state": c.state(),
        "qrzUrl": format!("https://www.qrz.com/db/{}", to.replace('/', "%2F")),
    })
}

/// The cards asked for, in that order; without any, every card still to be written, oldest first.
pub fn sheet(cx: &Cx, ids: &str) -> R<Reply> {
    let w = shared(cx)?;
    let s = settings::load(cx);
    let asked: Vec<i64> = ids
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .take(200)
        .collect();
    // a sheet holds 200; the page says how many there are in all and asks again
    let mut total = asked.len();
    let cards: Vec<&Card> = if asked.is_empty() {
        let mut v: Vec<&Card> = w.cards.iter().filter(|c| c.state() == "write").collect();
        v.sort_by(|a, b| a.queued_at.cmp(&b.queued_at).then(a.id.cmp(&b.id)));
        total = v.len();
        v.truncate(200);
        v
    } else {
        asked
            .iter()
            .filter_map(|id| w.cards.iter().find(|c| c.id == *id))
            .collect()
    };
    let sheets: Vec<Value> = cards.into_iter().map(|c| one(cx, &w, &s, c)).collect();
    Ok(ok(
        json!({ "layout": s.layout, "layoutDamaged": s.layout_damaged, "sheets": sheets, "total": total, "myCall": w.my_call }),
    ))
}
