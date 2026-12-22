//! Virtual banks (`src/features/rigs/vbanks.ts`): named runs of channels on a radio.

use super::*;
use w1giv_core::rigs::vbank::{self, Bank, Member, SPARE, SeedSlot};

pub(super) struct Stored {
    pub rig: f64,
    pub bank: Bank,
}

struct Rig {
    name: String,
    channels: Option<f64>,
    profile: Profile,
}

fn rig_info(c: &Connection, rig: f64) -> R<Rig> {
    let got = rows(
        c,
        "SELECT name, channels, profile FROM rigs_rigs WHERE id = ?",
        params![rig],
        |r| {
            Ok(Rig {
                name: string_of(r, 0)?,
                channels: number_at(r, 1)?,
                profile: fit::stored_profile(&string_at(r, 2)?.unwrap_or_default())?,
            })
        },
    )?
    .pop();
    match got {
        Some(r) => Ok(r),
        None => bad(format!("no rig {}", ns(rig))),
    }
}

fn select(c: &Connection, tail: &str, args: impl rusqlite::Params) -> R<Vec<Stored>> {
    rows(
        c,
        &format!("SELECT id, rig_id, name, first_ch, last_ch FROM rigs_vbanks {tail}"),
        args,
        |r| {
            Ok(Stored {
                rig: number_of(r, 1)?,
                bank: Bank {
                    id: number_of(r, 0)?,
                    name: string_of(r, 2)?,
                    first: number_of(r, 3)?,
                    last: number_of(r, 4)?,
                },
            })
        },
    )
}

pub(super) fn rows_of(c: &Connection, rig: Option<f64>) -> R<Vec<Stored>> {
    match rig {
        None => select(c, "ORDER BY rig_id, first_ch", []),
        Some(rig) => select(c, "WHERE rig_id = ? ORDER BY first_ch", params![rig]),
    }
}

fn row_by_id(c: &Connection, id: f64) -> R<Stored> {
    select(c, "WHERE id = ?", params![id])?
        .pop()
        .ok_or(E::Missing)
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn members_of(c: &Connection, b: &Stored) -> R<Vec<Member>> {
    rows(
        c,
        "SELECT s.memory_id id, s.channel, m.name, COALESCE(m.verified, '') IN ('rx', 'txrx') v FROM rigs_memory_slots s JOIN rigs_memories m ON m.id = s.memory_id WHERE s.rig_id = ? AND s.channel BETWEEN ? AND ? ORDER BY s.channel",
        params![b.rig, b.bank.first, b.bank.last],
        |r| {
            Ok(Member {
                id: number_of(r, 0)?,
                channel: number_of(r, 1)?,
                name: string_of(r, 2)?,
                verified: number_at(r, 3)? == Some(1.0),
            })
        },
    )
}

/// `VBankJson`.
pub(super) struct Json {
    name: String,
    rig: f64,
    value: Value,
}

impl Json {
    pub(super) fn json(&self) -> Value {
        self.value.clone()
    }
}

fn describe(c: &Connection, r: &Stored, info: &Rig) -> R<Json> {
    let members = members_of(c, r)?;
    let b = &r.bank;
    let size = b.last - b.first + 1.0;
    let used = members.len() as f64;
    let full = used >= size;
    let cand = if full {
        vbank::last_unverified(&members)
    } else {
        None
    };
    Ok(Json {
        name: b.name.clone(),
        rig: r.rig,
        value: json!({
            "id": b.id, "rig": r.rig, "name": b.name, "first": b.first, "last": b.last,
            "firstLabel": fit::channel_label(&info.profile, b.first), "lastLabel": fit::channel_label(&info.profile, b.last),
            "size": size, "used": used, "free": (size - used).max(0.0), "full": full,
            "members": members.iter().map(|m| m.id).collect::<Vec<_>>(),
            "dropCandidate": cand.map(|m| json!({ "id": m.id, "name": m.name })),
        }),
    })
}

pub(super) fn list(c: &Connection, rig: Option<f64>) -> R<Vec<Json>> {
    let mut infos: HashMap<u64, Rig> = HashMap::new();
    let mut out = vec![];
    for r in rows_of(c, rig)? {
        let info = match infos.entry(r.rig.to_bits()) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(rig_info(c, r.rig)?),
        };
        out.push(describe(c, &r, info)?);
    }
    Ok(out)
}

fn get(c: &Connection, id: f64) -> R<Json> {
    let r = row_by_id(c, id)?;
    let info = rig_info(c, r.rig)?;
    describe(c, &r, &info)
}

fn channel_of(info: &Rig, v: Option<&Value>, what: &str) -> R<f64> {
    let ch = match v {
        Some(v @ Value::Number(_)) => js_number(v),
        None | Some(Value::Null) => f64::NAN,
        Some(Value::String(s)) if s.is_empty() => f64::NAN,
        Some(v) => fit::channel_from_label(&info.profile, &js_string(v)).unwrap_or(f64::NAN),
    };
    if !(ch == ch.trunc() && (1.0..=MAX_SAFE).contains(&ch)) {
        let why = match v {
            None => "missing".to_string(),
            Some(Value::String(s)) if s.is_empty() => "missing".to_string(),
            Some(v) => format!("{} is not one of the radio's channels", js_string(v)),
        };
        return bad(format!("{what}: {why}"));
    }
    if let Some(n) = info.channels.filter(|n| truthy_f(*n))
        && ch > n
    {
        return bad(format!(
            "{what}: {} is past the radio's {} channels",
            fit::channel_label(&info.profile, ch),
            ns(n)
        ));
    }
    Ok(ch)
}

fn check_range(
    c: &Connection,
    rig: f64,
    info: &Rig,
    name: &str,
    first: f64,
    last: f64,
    except: Option<f64>,
) -> R<()> {
    let p = &info.profile;
    let label = |ch| fit::channel_label(p, ch);
    if last < first {
        return bad(format!(
            "{name}: the last channel ({}) comes before the first ({})",
            label(last),
            label(first)
        ));
    }
    if fit::bank_index(p, first) != fit::bank_index(p, last) {
        let word = if p.bank_word.is_empty() {
            "bank"
        } else {
            &p.bank_word
        };
        return bad(format!(
            "{name}: {}-{} crosses from one {word} into the next: a virtual bank stays inside one of the radio's {word}s",
            label(first),
            label(last)
        ));
    }
    for o in rows_of(c, Some(rig))? {
        let o = o.bank;
        if except == Some(o.id) {
            continue;
        }
        if same_name(&o.name, name) {
            return bad(format!(
                "{} already has a virtual bank called {}",
                info.name, o.name
            ));
        }
        if first <= o.last && last >= o.first {
            return bad(format!(
                "{name}: {}-{} overlaps {} ({}-{})",
                label(first),
                label(last),
                o.name,
                label(o.first),
                label(o.last)
            ));
        }
    }
    Ok(())
}

fn name_of(v: Option<&Value>) -> R<String> {
    if !matches!(v, None | Some(Value::Null | Value::String(_))) {
        return bad("name must be text");
    }
    let t = match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => jsutil::trim(&w1giv_core::rigs::collapse_space(&js_string(v))).to_string(),
    };
    if t.is_empty() {
        return bad("a virtual bank needs a name");
    }
    if len16(&t) > 40 {
        return bad("a virtual bank name holds at most 40 characters");
    }
    Ok(t)
}

/// Make a virtual bank on a radio, or change one. Channels never move.
pub(super) fn save(
    c: &Connection,
    b: &Map<String, Value>,
    rig: Option<f64>,
    id: Option<f64>,
) -> R<Json> {
    let base = match id {
        Some(i) => Some(row_by_id(c, i)?),
        None => None,
    };
    let Some(rig) = base.as_ref().map(|b| b.rig).or(rig) else {
        return bad("rig is required");
    };
    let info = rig_info(c, rig)?;
    let old = base.as_ref().map(|x| &x.bank);
    let name = match old {
        Some(o) if !b.contains_key("name") => o.name.clone(),
        _ => name_of(b.get("name"))?,
    };
    let first = match old {
        Some(o) if !b.contains_key("first") => o.first,
        _ => channel_of(&info, b.get("first"), "first channel")?,
    };
    let last = match old {
        Some(o) if !b.contains_key("last") => o.last,
        _ => channel_of(&info, b.get("last"), "last channel")?,
    };
    check_range(c, rig, &info, &name, first, last, old.map(|o| o.id))?;
    let id = match old {
        Some(o) => {
            c.execute(
                "UPDATE rigs_vbanks SET name = ?, first_ch = ?, last_ch = ?, updated_at = ? WHERE id = ?",
                params![name, first, last, now(), o.id],
            )?;
            o.id
        }
        None => {
            c.execute(
                "INSERT INTO rigs_vbanks (rig_id, name, first_ch, last_ch, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
                params![rig, name, first, last, now(), now()],
            )?;
            c.last_insert_rowid() as f64
        }
    };
    get(c, id)
}

pub(super) fn delete(c: &Connection, id: f64) -> R<Value> {
    row_by_id(c, id)?;
    c.execute("DELETE FROM rigs_vbanks WHERE id = ?", params![id])?;
    Ok(json!({ "ok": true }))
}

/// Put the entries of each bank on its channels in order, by way of negative numbers so they can trade places.
fn place_all(c: &Connection, rig: f64, plan: &[(f64, &[Member])]) -> R<usize> {
    let mut upd =
        c.prepare("UPDATE rigs_memory_slots SET channel = ? WHERE rig_id = ? AND memory_id = ?")?;
    let mut moved = 0;
    for (_, order) in plan {
        for m in order.iter() {
            upd.execute(params![-m.id, rig, m.id])?;
        }
    }
    for (first, order) in plan {
        for (i, m) in order.iter().enumerate() {
            let to = first + i as f64;
            upd.execute(params![to, rig, m.id])?;
            if m.channel != to {
                moved += 1;
            }
        }
    }
    Ok(moved)
}

/// The bank's own order, with no gaps.
fn normalize(c: &Connection, r: &Stored, order: Option<Vec<Member>>) -> R<usize> {
    let members = match order {
        Some(m) => m,
        None => members_of(c, r)?,
    };
    if members.len() as f64 > r.bank.last - r.bank.first + 1.0 {
        return bad(format!("{} holds more entries than channels", r.bank.name));
    }
    place_all(c, r.rig, &[(r.bank.first, &members)])
}

pub(super) fn reorder(c: &Connection, id: f64, ids: Option<&Value>) -> R<Value> {
    let r = row_by_id(c, id)?;
    let list: Vec<f64> = match ids {
        Some(Value::Array(a)) => a.iter().map(js_number).collect(),
        _ => vec![],
    };
    savepoint(c, || {
        let members = members_of(c, &r)?;
        let want: HashMap<u64, &Member> = members.iter().map(|m| (m.id.to_bits(), m)).collect();
        let rank: HashMap<u64, usize> = list
            .iter()
            .enumerate()
            .map(|(i, x)| (x.to_bits(), i))
            .collect();
        if list.len() != members.len()
            || rank.len() != list.len()
            || list.iter().any(|x| !want.contains_key(&x.to_bits()))
        {
            return bad(format!(
                "the new order must list each of the {} entries in {} once",
                members.len(),
                r.bank.name
            ));
        }
        let mut changed = vec![];
        let order = list.iter().map(|x| want[&x.to_bits()].clone()).collect();
        if normalize(c, &r, Some(order))? > 0 {
            changed.push(r.bank.id);
        }
        for o in rows_of(c, None)? {
            if o.bank.id == r.bank.id || !same_name(&o.bank.name, &r.bank.name) {
                continue;
            }
            let theirs = members_of(c, &o)?;
            let mut shared: Vec<&Member> = theirs
                .iter()
                .filter(|m| rank.contains_key(&m.id.to_bits()))
                .collect();
            shared.sort_by_key(|m| rank[&m.id.to_bits()]);
            let mut next = shared.into_iter();
            let merged = theirs
                .iter()
                .map(|m| {
                    if rank.contains_key(&m.id.to_bits()) {
                        next.next().unwrap_or(m).clone()
                    } else {
                        m.clone()
                    }
                })
                .collect();
            if normalize(c, &o, Some(merged))? > 0 {
                changed.push(o.bank.id);
            }
        }
        Ok(Value::Array(
            changed
                .into_iter()
                .map(|x| get(c, x).map(|v| v.value))
                .collect::<R<_>>()?,
        ))
    })
}

/// A new entry at the end of a radio's virtual bank; with `make_room` a full bank first gives up its last unverified
/// one, which comes back if the new one is refused.
#[allow(clippy::too_many_arguments)]
pub(super) fn assign_to(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    memory_id: f64,
    rig: f64,
    bank: &str,
    make_room: bool,
    with: With<'_>,
) -> R<Value> {
    let took = savepoint(c, || {
        let info = rig_info(c, rig)?;
        let Some(r) = rows_of(c, Some(rig))?
            .into_iter()
            .find(|x| same_name(&x.bank.name, bank))
        else {
            return bad(format!("{} has no virtual bank called {bank}", info.name));
        };
        let on = rows(
            c,
            "SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?",
            params![rig, memory_id],
            |r| number_of(r, 0),
        )?
        .pop();
        if let Some(on) = on {
            return bad(format!(
                "it is already on {}, channel {}",
                info.name,
                fit::channel_label(&info.profile, on)
            ));
        }
        let mut members = members_of(c, &r)?;
        let size = r.bank.last - r.bank.first + 1.0;
        let mut took = None;
        if members.len() as f64 >= size {
            let cand = vbank::last_unverified(&members).cloned();
            match cand {
                Some(cand) if make_room => {
                    c.execute(
                        "DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?",
                        params![rig, cand.id],
                    )?;
                    members.retain(|m| m.id != cand.id);
                    took = Some(json!({ "id": cand.id, "name": cand.name }));
                }
                cand => {
                    let room = match cand {
                        Some(x) => format!(
                            ": taking out {}, which is not verified, would make room",
                            x.name
                        ),
                        None => ", and every entry in it is verified".to_string(),
                    };
                    return bad(format!(
                        "{} on {} is full ({} channels){room}",
                        r.bank.name,
                        info.name,
                        ns(size)
                    ));
                }
            }
        }
        place_all(c, rig, &[(r.bank.first, &members)])?;
        let at = r.bank.first + members.len() as f64;
        assign(c, memory_id, rig, Some(at), with)?;
        // the bank closes any gap
        normalize(c, &row_by_id(c, r.bank.id)?, None)?;
        Ok(took)
    })?;
    let mut out = slot_json(app, c, stations, memory_id, rig)?;
    out["tookOut"] = took.unwrap_or(Value::Null);
    Ok(out)
}

/// For one entry: every radio with a virtual bank of this name, and whether it can take it.
pub(super) fn choices(
    app: &AppState,
    c: &Connection,
    stations: &[Station],
    memory_id: f64,
    name: &str,
) -> R<Value> {
    let mem = list_memories(app, c, stations)?
        .into_iter()
        .find(|m| m.m.id == memory_id)
        .ok_or(E::Missing)?;
    let want = jsutil::trim(name).to_lowercase();
    let mut out = vec![];
    for b in list(c, None)? {
        if b.name.to_lowercase() != want {
            continue;
        }
        let rig = rigs_json(c, Some(b.rig))?.pop().ok_or(E::Forward)?;
        let text = |k: &str| rig[k].as_str().unwrap_or_default().to_string();
        let model = text("model");
        let f = fit_of(&rig_fit_info(c, b.rig)?.fit, &mem.m.e);
        let on = mem
            .radios
            .iter()
            .find(|r| r.rig == b.rig)
            .map(|r| r.label.clone());
        out.push(json!({
            "rig": b.rig, "rigName": if model.is_empty() { text("name") } else { model },
            "bank": b.value, "on": on, "refuse": f.refuse, "rxOnly": f.rx_only,
        }));
    }
    Ok(Value::Array(out))
}

pub(super) fn seed(c: &Connection, rig: f64) -> R<Value> {
    let info = rig_info(c, rig)?;
    if !rows_of(c, Some(rig))?.is_empty() {
        return bad(format!(
            "{} has virtual banks already: change those, or delete them to start again",
            info.name
        ));
    }
    let slots = rows(
        c,
        "SELECT s.channel, m.grp, m.freq_hz FROM rigs_memory_slots s JOIN rigs_memories m ON m.id = s.memory_id WHERE s.rig_id = ? ORDER BY s.channel",
        params![rig],
        |r| {
            Ok(SeedSlot {
                channel: number_of(r, 0)?,
                group: string_of(r, 1)?,
                band: w1giv_core::qso::band_of_mhz(number_of(r, 2)? / 1e6)
                    .unwrap_or_default()
                    .to_string(),
            })
        },
    )?;
    if slots.is_empty() {
        return bad(format!("{} has no channels in its plan yet", info.name));
    }
    savepoint(c, || {
        let mut out = vec![];
        for (name, first, last) in vbank::seed_runs(&info.profile, &slots) {
            let b = object(json!({ "name": name, "first": first, "last": last }));
            out.push(save(c, &b, Some(rig), None)?.value);
        }
        Ok(Value::Array(out))
    })
}

pub(super) fn layout(c: &Connection, rig: f64, spare: Option<f64>, apply: bool) -> R<Value> {
    let info = rig_info(c, rig)?;
    let spare = spare.map_or(SPARE, f64::trunc);
    if !(0.0..=50.0).contains(&spare) {
        return bad("spare must be 0 to 50 free channels a bank");
    }
    let stored = rows_of(c, Some(rig))?;
    if stored.is_empty() {
        return bad(format!("{} has no virtual banks yet", info.name));
    }
    let mut banks = vec![];
    for r in stored {
        let members = members_of(c, &r)?;
        banks.push((r.bank, members));
    }
    let occupied = rows(
        c,
        "SELECT channel FROM rigs_memory_slots WHERE rig_id = ? ORDER BY channel",
        params![rig],
        |r| number_of(r, 0),
    )?;
    let plan = vbank::layout(&info.profile, info.channels, spare, banks, &occupied)?;
    let label = |ch| fit::channel_label(&info.profile, ch);
    let mut out_banks = vec![];
    let mut took_out = vec![];
    let mut moved = 0;
    for b in &plan {
        let entry = |m: &Member| json!({ "id": m.id, "name": m.name });
        out_banks.push(json!({
            "id": b.bank.id, "name": b.bank.name,
            "from": format!("{}-{}", label(b.bank.first), label(b.bank.last)),
            "to": format!("{}-{}", label(b.first), label(b.last)),
            "first": b.first, "last": b.last, "entries": b.order.len(),
            "tookOut": b.taken_out.iter().map(entry).collect::<Vec<_>>(),
        }));
        for m in &b.taken_out {
            took_out.push(json!({ "id": m.id, "name": m.name, "bank": b.bank.name }));
        }
        moved += b
            .order
            .iter()
            .enumerate()
            .filter(|(i, m)| m.channel != b.first + *i as f64)
            .count();
    }
    moved += took_out.len();
    if apply {
        savepoint(c, || {
            for b in &plan {
                for m in &b.taken_out {
                    c.execute(
                        "DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?",
                        params![rig, m.id],
                    )?;
                }
            }
            let range =
                "UPDATE rigs_vbanks SET first_ch = ?, last_ch = ?, updated_at = ? WHERE id = ?";
            // ranges first under temporary numbers, so two banks never overlap on the way
            for b in &plan {
                c.execute(range, params![-b.last, -b.first, now(), b.bank.id])?;
            }
            for b in &plan {
                c.execute(range, params![b.first, b.last, now(), b.bank.id])?;
            }
            let places: Vec<(f64, &[Member])> =
                plan.iter().map(|b| (b.first, b.order.as_slice())).collect();
            place_all(c, rig, &places)?;
            Ok(())
        })?;
    }
    Ok(
        json!({ "rig": rig, "spare": spare, "applied": apply, "banks": out_banks, "tookOut": took_out, "moved": moved }),
    )
}
