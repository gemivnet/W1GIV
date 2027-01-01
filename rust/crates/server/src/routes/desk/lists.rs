//! The reads: what to send, what to check, the tracking list, one station, the record and the paper awards.

use super::data::{Card, Q, Station, World, iso};
use super::settings::Settings;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use w1giv_core::adif::iso_ms;
use w1giv_core::awards::US_STATES;
use w1giv_core::dxcc::Cty;
use w1giv_core::qsl::us_post;
use w1giv_core::qsl_card::{PER_CARD, address_lines, pick_contacts};
use w1giv_core::qsl_who::{Rate, Verdict, score};

const STATE_NAMES: [&str; 50] = [
    "Alabama",
    "Alaska",
    "Arizona",
    "Arkansas",
    "California",
    "Colorado",
    "Connecticut",
    "Delaware",
    "Florida",
    "Georgia",
    "Hawaii",
    "Idaho",
    "Illinois",
    "Indiana",
    "Iowa",
    "Kansas",
    "Kentucky",
    "Louisiana",
    "Maine",
    "Maryland",
    "Massachusetts",
    "Michigan",
    "Minnesota",
    "Mississippi",
    "Missouri",
    "Montana",
    "Nebraska",
    "Nevada",
    "New Hampshire",
    "New Jersey",
    "New Mexico",
    "New York",
    "North Carolina",
    "North Dakota",
    "Ohio",
    "Oklahoma",
    "Oregon",
    "Pennsylvania",
    "Rhode Island",
    "South Carolina",
    "South Dakota",
    "Tennessee",
    "Texas",
    "Utah",
    "Vermont",
    "Virginia",
    "Washington",
    "West Virginia",
    "Wisconsin",
    "Wyoming",
];

pub fn state_name(code: &str) -> String {
    US_STATES
        .iter()
        .position(|s| *s == code)
        .and_then(|i| STATE_NAMES.get(i))
        .map_or(code.to_string(), |s| s.to_string())
}

/// Answered of settled cards (answered, or unanswered past the limit), by country and by the verdict at mailing.
#[derive(Default)]
pub struct Learned {
    pub country: HashMap<i64, Rate>,
    pub verdict: HashMap<String, Rate>,
    pub all: Rate,
    /// Days from mailing to their card, for the answered ones.
    pub days: Vec<i64>,
}

pub fn learned(w: &World) -> Learned {
    let mut out = Learned::default();
    for c in &w.cards {
        let (Some(sent), Some(q)) = (c.sent_at.as_deref(), w.q(c.qso_id)) else {
            continue;
        };
        let Some(sent) = iso_ms(sent) else { continue };
        // a card of theirs that came before ours went is no answer to it
        // (by the day: a day he picked is kept as its noon)
        let day = |t: &str| t.chars().take(10).collect::<String>();
        let went = c.sent_at.as_deref().map(day);
        let answer = c
            .got_at()
            .map(String::as_str)
            .filter(|r| Some(day(r)) >= went)
            .and_then(iso_ms);
        let limit = w.limit(c);
        if c.got_at().is_some() && answer.is_none() {
            continue;
        }
        if answer.is_none() && (w.now - sent) / 86_400_000 < limit {
            continue;
        }
        let answered = u32::from(answer.is_some());
        if let Some(r) = answer {
            out.days.push(((r - sent) / 86_400_000).max(0));
        }
        let add = |r: &mut Rate| {
            r.mailed += 1;
            r.answered += answered;
        };
        add(&mut out.all);
        if let Some(d) = q.dxcc {
            add(out.country.entry(d).or_default());
        }
        if !c.verdict.is_empty() {
            add(out.verdict.entry(c.verdict.clone()).or_default());
        }
    }
    out.days.sort_unstable();
    out
}

pub fn contact_json(q: &Q) -> Value {
    json!({
        "id": q.row.id, "ts": q.row.ts, "band": q.row.band, "mode": q.mode, "confirmed": q.confirmed,
        "station": q.row.station, "busted": q.busted,
        "rstSent": q.fields.get("RST_SENT").and_then(Value::as_str), "rstRcvd": q.fields.get("RST_RCVD").and_then(Value::as_str),
    })
}

fn evidence(s: &Station) -> Value {
    Value::Array(
        s.judgement
            .evidence
            .iter()
            .map(
                |e| json!({ "source": e.source, "words": e.words, "date": e.date, "says": e.says }),
            )
            .collect(),
    )
}

/// "City, ST" at home, "City, Country" abroad, else the country.
fn place(w: &World, s: &Station) -> String {
    let q = w.contacts(&s.call, false).first().copied();
    let entity = q.map(|q| q.entity.clone()).unwrap_or_default();
    let mut city = s.look.map(|l| l.field("city")).unwrap_or_default();
    let abroad = q.and_then(|q| q.dxcc).is_some_and(|d| d != 291);
    let home = s.look.map(|l| l.field("state")).unwrap_or_default();
    let state = q
        .and_then(|q| q.state.clone())
        .unwrap_or_else(|| home.clone());
    // worked in another state than the home address: that city is not in it
    if !abroad && !home.is_empty() && !home.eq_ignore_ascii_case(&state) {
        city.clear();
    }
    // a state where it is a two letter code, else the country
    let second = if state.is_empty() || (abroad && state.len() != 2) {
        entity
    } else {
        state
    };
    [city, second]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn name(s: &Station) -> String {
    s.look.map(|l| l.field("name")).unwrap_or_default()
}

/// The fields every list shares for a station.
pub fn row(w: &World, s: &Station, picks: &[&Q], score_of: i64) -> Value {
    let q = w.contacts(&s.call, false).first().copied();
    let lines = s
        .address
        .as_ref()
        .map(|(a, _)| address_lines(a, &s.mail_to, s.overseas, 4))
        .filter(|l| !l.is_empty());
    json!({
        "call": s.call,
        "name": name(s),
        "place": place(w, s),
        "entity": q.map(|q| q.entity.clone()).unwrap_or_default(),
        "dxcc": q.and_then(|q| q.dxcc),
        "state": q.and_then(|q| q.state.clone()),
        "away": picks.first().and_then(|q| super::sheet::away(q)),
        "overseas": s.overseas,
        "stamp": if s.overseas { "intl" } else { "us" },
        "verdict": s.judgement.verdict.id(),
        "verdictLabel": s.judgement.verdict.label(),
        "evidence": evidence(s),
        "contacts": w.contacts(&s.call, false).len(),
        "picks": picks.iter().map(|q| contact_json(q)).collect::<Vec<_>>(),
        "mailTo": s.mail_to,
        "addressFound": s.address_found,
        "address": lines,
        "moved": s.moved,
        "overdue": s.judgement.overdue,
        "score": score_of,
    })
}

/// The contacts for a card among `from`: unconfirmed band or mode first, then newest. All logged under one call:
/// a card says who it is to, and K7QQQ/7 is not K7QQQ.
pub fn picks<'a>(from: &[&'a Q], n: usize) -> Vec<&'a Q> {
    let best: Vec<_> = from.iter().map(|q| World::contact(q)).collect();
    let call = pick_contacts(&best, 1)
        .first()
        .and_then(|id| from.iter().find(|q| q.row.id == *id))
        .map(|q| q.row.call.to_uppercase());
    let from: Vec<&'a Q> = from
        .iter()
        .filter(|q| Some(q.row.call.to_uppercase()) == call)
        .copied()
        .collect();
    let all: Vec<_> = from.iter().map(|q| World::contact(q)).collect();
    pick_contacts(&all, n)
        .into_iter()
        .filter_map(|id| from.iter().find(|q| q.row.id == id).copied())
        .collect()
}

struct Candidate<'a> {
    station: Station<'a>,
    state: Option<String>,
    dxcc: Option<i64>,
    score: i64,
    newest: String,
    contacts: Vec<&'a Q>,
}

pub fn send(w: &World, cty: &Cty, settings: &Settings) -> Value {
    let (paper_states, paper_countries) = w.paper();
    let anywhere = w.confirmed_anywhere();
    let rates = learned(w);
    let per_card = (settings.layout.contact_rows as usize).min(PER_CARD);
    let mut flying_states = HashSet::new();
    let mut flying_countries = HashSet::new();
    for c in w.cards.iter().filter(|c| w.on_its_way(c)) {
        for q in c.qsos().filter_map(|id| w.q(id)) {
            if let Some(s) = &q.state {
                flying_states.insert(s.clone());
            }
            if let Some(d) = q.dxcc {
                flying_countries.insert(d);
            }
        }
    }
    let (mut bureau, mut suspected, mut confirmed_no, mut confirmed_abroad, mut unlooked) =
        (0, 0, 0, 0, 0);
    let mut hidden = vec![];
    let mut envelope = vec![];
    let mut pool = vec![];
    for base in w.by_base.keys() {
        let contacts = w.contacts(base, true);
        let Some(first) = contacts.first() else {
            continue;
        };
        // already exchanged or on its way: that is the tracking list's
        if w.cards_of(base).any(|c| c.state() != "none") {
            continue;
        }
        if let Some(until) = w.snoozes.get(&(base.clone(), "hide".into())) {
            hidden
                .push(json!({ "call": base, "until": until.chars().take(10).collect::<String>() }));
            continue;
        }
        let station = w.station(base, cty);
        let dxcc = first.dxcc;
        let overseas = dxcc.is_some_and(|d| !us_post(d as f64));
        if overseas && dxcc.is_some_and(|d| anywhere.contains(&d)) {
            confirmed_abroad += 1;
            continue;
        }
        let state = first.state.clone();
        if station.look.is_none_or(|l| !l.looked) {
            unlooked += 1;
        }
        let country_rate = dxcc
            .and_then(|d| rates.country.get(&d).copied())
            .unwrap_or_default();
        let verdict_rate = rates
            .verdict
            .get(station.judgement.verdict.id())
            .copied()
            .unwrap_or_default();
        let score = score(
            &station.judgement,
            station.address.is_some(),
            country_rate,
            verdict_rate,
        );
        let c = Candidate {
            newest: first.row.ts.clone(),
            state,
            dxcc,
            score,
            contacts,
            station,
        };
        match c.station.judgement.verdict {
            Verdict::ConfirmedNo => confirmed_no += 1,
            Verdict::SuspectedNo => suspected += 1,
            Verdict::Bureau => bureau += 1,
            Verdict::Envelope | Verdict::Online => envelope.push(c),
            _ => pool.push(c),
        }
    }
    let sure = |c: &Candidate| c.contacts.iter().any(|q| q.row.lotw_qsl == 1);
    pool.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            // the state is certain where LoTW says it
            .then(sure(b).cmp(&sure(a)))
            .then(b.newest.cmp(&a.newest))
            .then(a.station.call.cmp(&b.station.call))
    });
    envelope.sort_by(|a, b| a.station.call.cmp(&b.station.call));

    // the best station for each state and country still wanted
    let mut state_best: Vec<(String, usize, Vec<String>)> = vec![];
    let mut country_best: Vec<(i64, usize, Vec<String>)> = vec![];
    let mut others = vec![];
    for (i, c) in pool.iter().enumerate() {
        let wanted_state = c
            .state
            .as_ref()
            .filter(|s| !paper_states.contains_key(*s) && !flying_states.contains(*s));
        // the home country is covered by its states
        let wanted_country = c
            .dxcc
            .filter(|d| *d != 291 && c.state.is_none())
            .filter(|d| !paper_countries.contains_key(d) && !flying_countries.contains(d));
        let placed = if let Some(s) = wanted_state {
            match state_best.iter_mut().find(|b| b.0 == *s) {
                Some(b) => {
                    b.2.push(c.station.call.clone());
                    false
                }
                None => {
                    state_best.push((s.clone(), i, vec![]));
                    true
                }
            }
        } else if let Some(d) = wanted_country {
            match country_best.iter_mut().find(|b| b.0 == d) {
                Some(b) => {
                    b.2.push(c.station.call.clone());
                    false
                }
                None => {
                    country_best.push((d, i, vec![]));
                    true
                }
            }
        } else {
            false
        };
        if !placed && c.station.judgement.verdict.replies() {
            others.push(i);
        }
    }
    let out = |i: usize, want: String, alternates: &[String]| {
        let c = &pool[i];
        let chosen = picks(&c.contacts, per_card);
        let mut v = row(w, &c.station, &chosen, c.score);
        v["want"] = want.into();
        v["alternates"] = json!(alternates.iter().take(6).collect::<Vec<_>>());
        v["state"] = json!(c.state);
        v
    };
    let new_state: Vec<Value> = state_best
        .iter()
        .map(|(s, i, alt)| out(*i, format!("New state: {}", state_name(s)), alt))
        .collect();
    let new_country: Vec<Value> = country_best
        .iter()
        .map(|(_, i, alt)| {
            let entity = pool[*i]
                .contacts
                .first()
                .map(|q| q.entity.clone())
                .unwrap_or_default();
            out(*i, format!("New country: {entity}"), alt)
        })
        .collect();
    let others: Vec<Value> = others
        .into_iter()
        .map(|i| out(i, "Replies direct".into(), &[]))
        .collect();
    let envelope: Vec<Value> = envelope
        .iter()
        .map(|c| {
            let chosen = picks(&c.contacts, per_card);
            let mut v = row(w, &c.station, &chosen, c.score);
            v["want"] = c.station.judgement.verdict.label().into();
            v["state"] = json!(c.state);
            v
        })
        .collect();
    hidden.sort_by(|a, b| a["call"].as_str().cmp(&b["call"].as_str()));
    json!({
        "newState": new_state, "newCountry": new_country, "others": others, "envelope": envelope, "hidden": hidden,
        "counts": {
            "paperStatesWaiting": waiting(w).0, "paperCountriesWaiting": waiting(w).1,
            "paperStates": paper_states.len(), "paperCountries": paper_countries.len(), "bureau": bureau,
            "suspected": suspected, "confirmedNo": confirmed_no, "overseasConfirmed": confirmed_abroad,
            "unlooked": unlooked,
        },
    })
}

pub fn check(w: &World, cty: &Cty) -> Value {
    let mut out = vec![];
    let mut calls: Vec<&String> = w.by_base.keys().collect();
    calls.sort();
    for base in calls {
        if w.snoozes.contains_key(&(base.clone(), "ask".into())) {
            continue;
        }
        let cards: Vec<&Card> = w.cards_of(base).collect();
        if w.contacts(base, true).is_empty() && cards.is_empty() {
            continue;
        }
        let s = w.station(base, cty);
        // what he has decided is not asked again
        if w.marks.contains_key(base) && !s.judgement.mark_cleared {
            continue;
        }
        let mut reasons = vec![];
        if s.judgement.overdue {
            reasons.push("overdue");
        }
        // an address matters while a card may still be written to it
        if s.moved.is_some()
            && s.judgement.verdict.takes_postcard()
            && !cards.iter().any(|c| c.sent_at.is_some())
        {
            reasons.push("moved");
        }
        if s.judgement.verdict == Verdict::SuspectedNo && !s.judgement.overdue {
            reasons.push("suspected");
        }
        if reasons.is_empty() {
            continue;
        }
        let contacts = w.contacts(base, false);
        let chosen = picks(&contacts, 1);
        let mut v = row(w, &s, &chosen, 0);
        v["reasons"] = json!(reasons);
        out.push(v);
    }
    let rank = |v: &Value| match v["reasons"][0].as_str() {
        Some("overdue") => 0,
        Some("moved") => 1,
        _ => 2,
    };
    out.sort_by_key(rank);
    Value::Array(out)
}

pub fn marks(w: &World) -> Value {
    let mut all: Vec<_> = w.marks.iter().collect();
    all.sort_by(|a, b| b.1.date.cmp(&a.1.date).then(a.0.cmp(b.0)));
    Value::Array(
        all.into_iter()
            .map(|(call, m)| {
                json!({
                    "call": call, "mark": if m.yes { "yes" } else { "no" }, "reason": m.reason,
                    "date": m.date.chars().take(10).collect::<String>(),
                    "name": w.looks.get(call).map(|l| l.field("name")).unwrap_or_default(),
                })
            })
            .collect(),
    )
}

/// The contacts their card confirms: this card's own receipt, or the card of theirs that answered it.
fn theirs(w: &World, c: &Card) -> Vec<Value> {
    let from = match &c.answer {
        Some(a) => w.cards.iter().find(|x| x.id == a.0),
        None => c.rcvd_at.is_some().then_some(c),
    };
    from.map_or_else(Vec::new, |x| {
        w.confirms(x).into_iter().map(contact_json).collect()
    })
}

pub fn card_json(w: &World, c: &Card, cty: &Cty) -> Value {
    let q = w.q(c.qso_id);
    let base = q.map(|q| q.base.clone()).unwrap_or_default();
    let s = w.station(&base, cty);
    let waiting = match (c.sent_at.as_deref().and_then(iso_ms), c.got_at()) {
        (Some(t), None) => Some(((w.now - t) / 86_400_000).max(0)),
        _ => None,
    };
    let dest = w.destination(c, &base, s.judgement.manager.as_deref().unwrap_or(""), cty);
    let limit = w.limit(c);
    json!({
        "id": c.id, "call": base, "name": name(&s), "place": place(w, &s), "state": c.state(),
        "entity": q.map(|q| q.entity.clone()).unwrap_or_default(),
        "route": c.route, "via": c.via, "mailTo": dest.to, "reason": c.reason, "note": c.note,
        "queuedAt": c.queued_at, "writtenAt": c.written_at, "sentAt": c.sent_at, "rcvdAt": c.got_at(),
        "postageCents": c.postage_cents,
        "stamp": match (c.route.as_str(), c.stamp.as_str()) {
            ("bureau", _) => "",
            (_, "") if dest.overseas => "intl",
            (_, "") => "us",
            (_, s) => s,
        },
        "away": c.qsos().filter_map(|id| w.q(id)).find_map(super::sheet::away),
        "owed": c.owed(), "remark": c.remark, "busted": c.qsos().filter_map(|id| w.q(id)).all(|q| q.busted),
        "contacts": c.qsos().filter_map(|id| w.q(id)).map(contact_json).collect::<Vec<_>>(),
        "waitingDays": waiting,
        "overdue": waiting.is_some_and(|d| d >= limit),
        "verdict": s.judgement.verdict.id(), "verdictLabel": s.judgement.verdict.label(),
        "noReply": c.no_reply,
        "theirs": theirs(w, c),
    })
}

/// Every card that is not an empty row, stage by stage: to write in the order of the copy sheet, to mail as written,
/// waiting with the longest first, received with the newest first.
pub fn cards(w: &World, cty: &Cty) -> Value {
    let mut all: Vec<&Card> = w
        .cards
        .iter()
        .filter(|c| c.state() != "none" && !c.folded)
        .collect();
    let place = |c: &Card| match c.state() {
        "write" => (0, c.queued_at.clone()),
        "written" => (1, c.written_at.clone()),
        "mailed" => (2, c.sent_at.clone()),
        _ => (3, c.got_at().cloned()),
    };
    all.sort_by(|a, b| {
        let (x, y) = (place(a), place(b));
        let by_time = x.1.cmp(&y.1).then(a.id.cmp(&b.id));
        let by_time = if x.0 == 3 { by_time.reverse() } else { by_time };
        x.0.cmp(&y.0).then(by_time)
    });
    Value::Array(all.into_iter().map(|c| card_json(w, c, cty)).collect())
}

fn rate_json(name: String, r: Rate) -> Value {
    json!({ "name": name, "settled": r.mailed, "answered": r.answered })
}

pub fn stats(w: &World) -> Value {
    let l = learned(w);
    let mut years: std::collections::BTreeMap<String, (u32, i64, u32)> = Default::default();
    let year = |s: &str| s.chars().take(4).collect::<String>();
    for c in &w.cards {
        if let Some(s) = &c.sent_at {
            let y = years.entry(year(s)).or_default();
            y.0 += 1;
            y.1 += c.postage_cents.unwrap_or(0).max(0);
        }
        if let Some(r) = &c.rcvd_at {
            years.entry(year(r)).or_default().2 += 1;
        }
    }
    // cards whose contacts were deleted were still mailed, paid for and received
    for (sent, rcvd, cents) in &w.kept {
        if let Some(s) = sent {
            let y = years.entry(year(s)).or_default();
            y.0 += 1;
            y.1 += (*cents).max(0);
        }
        if let Some(r) = rcvd {
            years.entry(year(r)).or_default().2 += 1;
        }
    }
    let entity = |d: i64| {
        w.qsos
            .iter()
            .find(|q| q.dxcc == Some(d))
            .map_or(format!("DXCC {d}"), |q| q.entity.clone())
    };
    let mut countries: Vec<(i64, Rate)> = l.country.iter().map(|(k, v)| (*k, *v)).collect();
    countries.sort_by(|a, b| b.1.mailed.cmp(&a.1.mailed).then(a.0.cmp(&b.0)));
    let mut verdicts: Vec<(&String, &Rate)> = l.verdict.iter().collect();
    verdicts.sort_by(|a, b| b.1.mailed.cmp(&a.1.mailed).then(a.0.cmp(b.0)));
    let label = |id: &str| {
        [
            Verdict::ConfirmedYes,
            Verdict::Replies,
            Verdict::Manager,
            Verdict::Probably,
            Verdict::Unknown,
            Verdict::Electronic,
            Verdict::Envelope,
            Verdict::Online,
            Verdict::Bureau,
            Verdict::SuspectedNo,
            Verdict::ConfirmedNo,
        ]
        .into_iter()
        .find(|v| v.id() == id)
        .map_or(id.to_string(), |v| v.label().to_string())
    };
    json!({
        "years": years.into_iter().rev().map(|(y, (mailed, cents, received))| json!({ "year": y, "mailed": mailed, "cents": cents, "received": received })).collect::<Vec<_>>(),
        "overall": rate_json("All cards".into(), l.all),
        "medianDays": l.days.get(l.days.len() / 2),
        "byCountry": countries.into_iter().map(|(d, r)| rate_json(entity(d), r)).collect::<Vec<_>>(),
        "byVerdict": verdicts.into_iter().map(|(v, r)| rate_json(label(v), *r)).collect::<Vec<_>>(),
    })
}

pub fn awards(w: &World) -> Value {
    let (states, countries) = w.paper();
    let states: Vec<Value> = US_STATES
        .iter()
        .map(|s| {
            let got = states.get(*s);
            json!({ "state": s, "name": state_name(s), "call": got.map(|g| &g.0), "date": got.map(|g| &g.1) })
        })
        .collect();
    let mut countries: Vec<Value> = countries
        .into_iter()
        .map(|(dxcc, (entity, call, date))| json!({ "dxcc": dxcc, "entity": entity, "call": call, "date": date }))
        .collect();
    countries.sort_by(|a, b| a["entity"].as_str().cmp(&b["entity"].as_str()));
    json!({ "states": states, "countries": countries })
}

/// (states, countries) no card has confirmed yet that a mailed card may still bring.
fn waiting(w: &World) -> (usize, usize) {
    let (states, countries) = w.paper();
    // mailed and still waiting, for a state or country no card has confirmed yet
    let mut states_out = HashSet::new();
    let mut countries_out = HashSet::new();
    for c in w
        .cards
        .iter()
        .filter(|c| c.state() == "mailed" && w.on_its_way(c))
    {
        for q in c.qsos().filter_map(|id| w.q(id)).filter(|q| !q.busted) {
            if let Some(s) = q.state.as_ref().filter(|_| q.for_was)
                && !states.contains_key(s)
            {
                states_out.insert(s);
            }
            if let Some(d) = q.dxcc.filter(|_| q.for_dxcc)
                && !countries.contains_key(&d)
            {
                countries_out.insert(d);
            }
        }
    }
    (states_out.len(), countries_out.len())
}

/// The counts at the top of the page. `need`: stamps the cards still to be mailed take.
pub fn overview(w: &World, cty: &Cty, settings: &Settings) -> Value {
    let (states, countries) = w.paper();
    let (states_out, countries_out) = waiting(w);
    let mut n: HashMap<&str, u32> = HashMap::new();
    let (mut need_us, mut need_intl, mut owed, mut overdue) = (0, 0, 0, 0);
    for c in w.cards.iter().filter(|c| !c.folded) {
        *n.entry(c.state()).or_default() += 1;
        owed += u32::from(c.owed());
        if c.state() == "mailed"
            && let Some(t) = c.sent_at.as_deref().and_then(iso_ms)
        {
            overdue += u32::from((w.now - t) / 86_400_000 >= w.limit(c));
        }
        // the stamp each card itself will take: none in the bureau's parcel, its manager's country when it has one
        if c.open() && c.route != "bureau" {
            let base = w.q(c.qso_id).map(|q| q.base.clone()).unwrap_or_default();
            let named = w.station(&base, cty).judgement.manager.unwrap_or_default();
            if w.destination(c, &base, &named, cty).overseas {
                need_intl += 1;
            } else {
                need_us += 1;
            }
        }
    }
    let count = |k: &str| n.get(k).copied().unwrap_or(0);
    json!({
        "today": iso(w.now).chars().take(10).collect::<String>(),
        "states": states.len(), "countries": countries.len(),
        "statesWaiting": states_out, "countriesWaiting": countries_out,
        "toWrite": count("write"), "written": count("written"), "mailed": count("mailed"),
        "answered": count("answered"), "received": count("received"), "owed": owed, "overdue": overdue,
        "needUs": need_us, "needIntl": need_intl,
        "stockUs": settings.stock_us, "stockIntl": settings.stock_intl,
        "postageUs": settings.postage_us, "postageIntl": settings.postage_intl,
    })
}
