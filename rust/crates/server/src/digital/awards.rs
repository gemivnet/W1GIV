//! What a contact would do for the live station's awards, and what the log already has with a call
//! (`digital/awards.ts`). Read from the award rules in `w1giv_core::awards`, again only when the log changes.

use super::{Ctx, R, lock, lotw, maybe_text, row, rows, text};
use crate::routes::awards::{award_rows, places};
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use w1giv_core::awards::{self, AwardContact, AwardContacts, Hint, Place, Via};
use w1giv_core::digital::rank::{GridHave, Have, Kind, Weak, Why, Worked};
use w1giv_core::dxcc::{Cty, us_cq_zone};
use w1giv_core::jsutil::{self, number_to_string};
use w1giv_core::spots::split_call;

fn state_name(s: &str) -> &'static str {
    const NAMES: &str = "AL Alabama,AK Alaska,AZ Arizona,AR Arkansas,CA California,CO Colorado,CT Connecticut,DE Delaware,FL Florida,GA Georgia,HI Hawaii,ID Idaho,IL Illinois,IN Indiana,IA Iowa,KS Kansas,KY Kentucky,LA Louisiana,ME Maine,MD Maryland,MA Massachusetts,MI Michigan,MN Minnesota,MS Mississippi,MO Missouri,MT Montana,NE Nebraska,NV Nevada,NH New Hampshire,NJ New Jersey,NM New Mexico,NY New York,NC North Carolina,ND North Dakota,OH Ohio,OK Oklahoma,OR Oregon,PA Pennsylvania,RI Rhode Island,SC South Carolina,SD South Dakota,TN Tennessee,TX Texas,UT Utah,VT Vermont,VA Virginia,WA Washington,WV West Virginia,WI Wisconsin,WY Wyoming";
    NAMES
        .split(',')
        .find(|x| x.get(..2) == Some(s))
        .map_or("undefined", |x| &x[3..])
}

/// `W1AW/4`, `W1AW/7` and the rest are different operations under one call.
fn worked_key(call: &str) -> String {
    let (base, _) = split_call(call);
    if base == "W1AW" {
        call.to_uppercase()
    } else {
        base
    }
}

/// Who has confirmed something.
#[derive(Debug, Clone, Copy, Default)]
struct By {
    lotw: bool,
    qrz: bool,
}

struct Entity {
    by: By,
    bands: HashSet<String>,
}

pub struct Need {
    sig: String,
    checked: Mutex<i64>,
    entities: HashMap<String, Entity>,
    states: HashMap<String, By>,
    zones: HashSet<i64>,
    grids: HashMap<String, HashSet<String>>,
    worked: HashMap<String, Worked>,
    /// Every grid contacted, with each band and who confirmed it there.
    squares: HashMap<String, HashMap<String, By>>,
    memo: Mutex<HashMap<String, Arc<Vec<Why>>>>,
}

/// The places of the lookup cache, and the lookup key, each asked again after 5 s.
#[derive(Default)]
pub struct PlaceCache {
    key: Option<(i64, String)>,
    places: Option<(String, Arc<HashMap<String, Place>>)>,
}

fn lookup_key(cx: &Ctx) -> String {
    if let Some((at, key)) = &lock(&cx.state().places).key
        && (0..5000).contains(&(cx.now - at))
    {
        return key.clone();
    }
    let key = row(
        cx.c,
        "SELECT COUNT(*) AS n, MAX(at) AS at, SUM(found) AS f FROM lookup_cache",
        [],
        |r| {
            Ok(format!(
                "{}|{}|{}",
                text(r, 0)?,
                maybe_text(r, 1)?.unwrap_or("null".into()),
                maybe_text(r, 2)?.unwrap_or("null".into())
            ))
        },
    )
    .ok()
    .flatten()
    .unwrap_or_default();
    lock(&cx.state().places).key = Some((cx.now, key.clone()));
    key
}

/// `cachedPlaces`.
pub fn cached_places(cx: &Ctx) -> R<Arc<HashMap<String, Place>>> {
    let key = lookup_key(cx);
    if key.is_empty() {
        return Ok(Arc::new(HashMap::new()));
    }
    if let Some((k, p)) = &lock(&cx.state().places).places
        && *k == key
    {
        return Ok(p.clone());
    }
    let p = Arc::new(match places(cx.c) {
        Some(p) => p,
        None => places_without_surrogates(cx.c)?,
    });
    lock(&cx.state().places).places = Some((key, p.clone()));
    Ok(p)
}

/// A callbook record with half an emoji in it, which JavaScript reads and serde does not: only its state and grid
/// are wanted, so every surrogate escape is read as "x".
fn places_without_surrogates(c: &rusqlite::Connection) -> R<HashMap<String, Place>> {
    static SURROGATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\u[dD][89a-fA-F][0-9a-fA-F]{2}").unwrap());
    let rows_ = rows(
        c,
        "SELECT call, data FROM lookup_cache WHERE found = 1 AND data IS NOT NULL",
        [],
        |r| {
            Ok((
                text(r, 0)?,
                SURROGATE.replace_all(&text(r, 1)?, r"\u0078").into_owned(),
            ))
        },
    )?;
    Ok(awards::build_places(&rows_))
}

/// The country file of this log.
pub(crate) fn cty(cx: &Ctx) -> Arc<Cty> {
    cx.app.cty(cx.c)
}

/// The US state of a call, as `stateOf` answers with a grid as the only hint.
pub(crate) fn state_of(cx: &Ctx, call: &str, hint: &Hint) -> R<Option<String>> {
    Ok(awards::state_of(Some(&cty(cx)), &*cached_places(cx)?, call, hint).state)
}

fn str_of(v: &Value) -> String {
    w1giv_core::log::js_string(v)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn need(cx: &Ctx) -> R<Arc<Need>> {
    let old = lock(&cx.state().need).clone();
    if let Some(o) = &old
        && cx.now - *lock(&o.checked) < 2000
    {
        return Ok(o.clone());
    }
    let s = row(
        cx.c,
        "SELECT COUNT(*) AS n, MAX(updated_at) AS u, SUM(lotw_qsl) AS q, SUM(qrz_confirmed_at IS NOT NULL OR qrz_status = 'confirmed') AS z FROM qsos",
        [],
        |r| {
            let mut s = String::new();
            for i in 0..4 {
                s.push_str(&maybe_text(r, i)?.unwrap_or("null".into()));
                s.push('|');
            }
            Ok(s)
        },
    )?
    .unwrap_or_default();
    let today = cx.today();
    let (home, scope) = awards::award_scope(cx.stations, None, &today);
    let ids = home.as_ref().map(|_| scope.dxcc.stations.clone());
    let sig = format!("{s}{home:?}|{ids:?}|{}", lookup_key(cx));
    if let Some(o) = &old
        && o.sig == sig
    {
        *lock(&o.checked) = cx.now;
        return Ok(o.clone());
    }

    let rows_ = award_rows(cx.c)?;
    let places_ = cached_places(cx)?;
    let cty_ = cty(cx);
    let contacts = |via| {
        awards::award_contacts(
            &rows_,
            cx.stations,
            None,
            via,
            Some(&cty_),
            &places_,
            &today,
        )
    };
    let lotw_c: AwardContacts = contacts(Via::Lotw);
    let a = awards::awards(&lotw_c, Some(&cty_));
    let q = awards::awards(&contacts(Via::Qrz), Some(&cty_));
    let confirmed = |v: &Value, path: [&str; 2], key: &str| -> HashSet<String> {
        list(&v[path[0]][path[1]])
            .iter()
            .filter(|e| e["confirmed"] == Value::Bool(true))
            .map(|e| str_of(&e[key]))
            .collect()
    };
    let q_ent = confirmed(&q, ["dxcc", "entities"], "dxcc");
    let q_st = confirmed(&q, ["was", "states"], "state");

    let mut worked: HashMap<String, Worked> = HashMap::new();
    let filter = ids.as_ref().map_or(String::new(), |ids| {
        format!(" AND station IN ({})", vec!["?"; ids.len()].join(","))
    });
    let all = rows(
        cx.c,
        &format!(
            "SELECT call, band, ts FROM qsos WHERE coalesce(json_extract(iif(json_valid(fields), fields, NULL), '$.APP_W1GIV_BUSTED'), '') != 'Y'{filter} ORDER BY ts"
        ),
        rusqlite::params_from_iter(ids.iter().flatten()),
        |r| Ok((text(r, 0)?, text(r, 1)?, text(r, 2)?)),
    )?;
    for (call, band, ts) in all {
        let w = worked.entry(worked_key(&call)).or_insert(Worked {
            n: 0,
            last: String::new(),
            bands: vec![],
        });
        w.n += 1;
        w.last = ts;
        let b = band.to_uppercase();
        if !w.bands.contains(&b) {
            w.bands.push(b);
        }
    }

    // `gridContacts(log)`: the live station's scope, confirmed by either
    let mut squares: HashMap<String, HashMap<String, By>> = HashMap::new();
    for c in contacts(Via::Both)
        .contacts
        .iter()
        .filter(|c: &&AwardContact| c.use_vucc)
    {
        let Some(g) = c.grid.as_ref().filter(|g| !g.is_empty()) else {
            continue;
        };
        let by = squares
            .entry(g.clone())
            .or_default()
            .entry(c.band.to_uppercase())
            .or_default();
        by.lotw |= c.lotw;
        by.qrz |= c.qrz;
    }

    let entities = list(&a["dxcc"]["entities"])
        .iter()
        .map(|e| {
            let d = str_of(&e["dxcc"]);
            let entity = Entity {
                by: By {
                    lotw: e["confirmed"] == Value::Bool(true),
                    qrz: q_ent.contains(&d),
                },
                bands: list(&e["bands"])
                    .iter()
                    .map(|b| str_of(b).to_uppercase())
                    .collect(),
            };
            (d, entity)
        })
        .collect();
    let states = list(&a["was"]["states"])
        .iter()
        .map(|x| {
            let st = str_of(&x["state"]);
            let by = By {
                lotw: x["confirmed"] == Value::Bool(true),
                qrz: q_st.contains(&st),
            };
            (st, by)
        })
        .collect();
    let zones = list(&a["waz"]["zones"])
        .iter()
        .filter_map(|z| z["zone"].as_f64().map(|z| z as i64))
        .collect();
    let grids = a["vucc"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(b, v)| {
                    (
                        b.to_uppercase(),
                        list(&v["grids"])
                            .iter()
                            .map(|g| str_of(&g["grid"]))
                            .collect(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let n = Arc::new(Need {
        sig,
        checked: Mutex::new(cx.now),
        entities,
        states,
        zones,
        grids,
        worked,
        squares,
        memo: Mutex::new(HashMap::new()),
    });
    *lock(&cx.state().need) = Some(n.clone());
    Ok(n)
}

pub fn worked_of(cx: &Ctx, call: &str) -> R<Option<Worked>> {
    Ok(need(cx)?.worked.get(&worked_key(call)).cloned())
}

pub fn worked_on_band(cx: &Ctx, call: &str, band: &str) -> R<bool> {
    Ok(need(cx)?
        .worked
        .get(&worked_key(call))
        .is_some_and(|w| w.bands.contains(&band.to_uppercase())))
}

/// `/^[A-R]{2}\d{2}$/`.
fn square(g: &str) -> bool {
    w1giv_core::digital::grid4(g)
}

/// Whether a grid has been contacted: never, only on other bands, or on this one.
pub fn grid_have(cx: &Ctx, grid: Option<&str>, band: &str) -> R<Option<GridHave>> {
    let Some(g) = grid
        .map(|g| jsutil::slice16(g, 0, 4).to_uppercase())
        .filter(|g| square(g))
    else {
        return Ok(None);
    };
    let have = match need(cx)?.squares.get(&g) {
        None => Have::No,
        Some(s) if s.contains_key(&band.to_uppercase()) => Have::Yes,
        Some(_) => Have::OtherBand,
    };
    Ok(Some(GridHave { g, have }))
}

/// State and grid of a call from the lookup cache; nothing is asked over the net.
pub fn looked_up(cx: &Ctx, call: &str) -> R<(Option<String>, Option<String>)> {
    let c = call.to_uppercase();
    let state = state_of(cx, &c, &Hint::default())?;
    let grid = if split_call(&c).0 == c {
        cached_places(cx)?.get(&c).and_then(|p| p.grid.clone())
    } else {
        None
    };
    Ok((state, grid))
}

/// Which confirmations are missing, for a label.
fn missing(b: Option<By>) -> Option<&'static str> {
    match b {
        Some(By {
            lotw: false,
            qrz: false,
        }) => Some("LoTW, QRZ"),
        Some(By { lotw: false, .. }) => Some("LoTW"),
        Some(By { qrz: false, .. }) => Some("QRZ"),
        _ => None,
    }
}

const DAY: i64 = 86_400_000;

/// `Date.parse` of a day of the LoTW list.
fn day_ms(d: &str) -> Option<i64> {
    w1giv_core::adif::iso_ms(d).or_else(|| w1giv_core::adif::iso_ms(&format!("{d}T00:00:00Z")))
}

/// What the contact would move, in the owner's order: DXCC, CQ zone, state, grid; then what is only unconfirmed.
pub fn why_for(cx: &Ctx, call: &str, band: &str, grid: Option<&str>) -> R<Arc<Vec<Why>>> {
    let n = need(cx)?;
    let b = band.to_uppercase();
    let key = format!(
        "{call}|{b}|{}|{}",
        grid.unwrap_or(""),
        lotw::list_loaded(cx).unwrap_or_default()
    );
    if let Some(hit) = lock(&n.memo).get(&key) {
        return Ok(hit.clone());
    }
    let mut out: Vec<Why> = vec![];
    let cty = cty(cx);
    let r = cty.resolve(call);
    let us = r
        .as_ref()
        .is_some_and(|r| [291.0, 6.0, 110.0].contains(&r.dxcc));
    let state = state_of(
        cx,
        call,
        &Hint {
            grid,
            ..Hint::default()
        },
    )?;
    let arrl = b != "60M"; // 60 m counts for no DXCC or WAS
    let e = r
        .as_ref()
        .and_then(|r| n.entities.get(&number_to_string(r.dxcc)));
    // the station's LoTW habits matter only where LoTW is what is missing
    let l = lotw::lotw_of(cx, call)?;
    let lotw_weak = match &l {
        Some(None) => Some(Weak::None),
        Some(Some(last)) if day_ms(last).is_some_and(|t| t < cx.now - 365 * DAY) => {
            Some(Weak::Idle)
        }
        _ => None,
    };
    let can_confirm = !n
        .worked
        .get(&worked_key(call))
        .is_some_and(|w| w.bands.contains(&b));
    let add = |out: &mut Vec<Why>, kind, text: String, short: String, big, weak| {
        out.push(Why {
            kind,
            text,
            short: Some(short),
            big,
            weak,
        })
    };
    let unconfirmed = |out: &mut Vec<Why>, kind, what: String, short: &str, m: &str| {
        let weak = if m.contains("LoTW") { lotw_weak } else { None };
        let unsure = match weak {
            Some(Weak::None) => ", but they do not use LoTW".to_string(),
            Some(Weak::Idle) => format!(
                ", but they have sent LoTW nothing since {}",
                jsutil::slice16(l.clone().flatten().as_deref().unwrap_or(""), 0, 7)
            ),
            None => String::new(),
        };
        add(
            out,
            kind,
            format!(
                "{what}, no {} confirmation yet{unsure}",
                m.replacen(", ", " or ", 1)
            ),
            format!("{short} ({m})"),
            false,
            weak,
        );
    };
    if let Some(r) = &r
        && e.is_none()
        && arrl
    {
        let t = format!("New DXCC: {}", r.entity);
        add(&mut out, Kind::Entity, t.clone(), t, true, None);
    }
    let zone = r.as_ref().and_then(|r| {
        if us {
            state.as_deref().and_then(us_cq_zone).map(f64::from)
        } else {
            Some(r.cqz)
        }
    });
    if let Some(z) = zone
        && z != 0.0
        && !z.is_nan()
        && !(z.fract() == 0.0 && n.zones.contains(&(z as i64)))
    {
        let t = format!("New CQ zone: {}", number_to_string(z));
        add(&mut out, Kind::Zone, t.clone(), t, true, None);
    }
    if let Some(s) = &state
        && arrl
        && !n.states.contains_key(s)
    {
        add(
            &mut out,
            Kind::State,
            format!("New state: {}", state_name(s)),
            format!("New state: {s}"),
            true,
            None,
        );
    }
    let g = grid
        .map(|g| jsutil::slice16(g, 0, 4).to_uppercase())
        .filter(|g| !g.is_empty());
    let low = b.to_lowercase();
    if let Some(g) = &g
        && awards::vucc_goal(&b).is_some()
        && !n.grids.get(&b).is_some_and(|s| s.contains(g))
    {
        let t = format!("New grid {low}: {g}");
        add(&mut out, Kind::Grid, t.clone(), t, true, None);
    }
    let me = missing(e.map(|e| e.by));
    let ms = state
        .as_ref()
        .and_then(|s| missing(n.states.get(s).copied()));
    if let (Some(r), Some(_), Some(me)) = (&r, e, me)
        && arrl
        && can_confirm
    {
        unconfirmed(
            &mut out,
            Kind::EntityConfirm,
            format!("Unconfirmed DXCC: {}", r.entity),
            "Unconfirmed DXCC",
            me,
        );
    }
    if let (Some(s), Some(ms)) = (&state, ms)
        && arrl
        && can_confirm
    {
        unconfirmed(
            &mut out,
            Kind::StateConfirm,
            format!("Unconfirmed state: {}", state_name(s)),
            &format!("Unconfirmed state: {s}"),
            ms,
        );
    }
    let sq = g
        .as_ref()
        .filter(|g| square(g))
        .and_then(|g| n.squares.get(g));
    // in general: each of LoTW and QRZ has it confirmed on some band
    let any_band = sq.map(|s| {
        s.values().fold(By::default(), |a, b| By {
            lotw: a.lotw || b.lotw,
            qrz: a.qrz || b.qrz,
        })
    });
    let mg = missing(any_band);
    let mb = missing(sq.and_then(|s| s.get(&b).copied()));
    if let Some(g) = &g {
        if let Some(mg) = mg.filter(|_| can_confirm) {
            let t = format!("Unconfirmed grid: {g}");
            unconfirmed(&mut out, Kind::GridConfirm, t.clone(), &t, mg);
        } else if let Some(mb) = mb.filter(|_| can_confirm) {
            let t = format!("Unconfirmed grid {low}: {g}");
            unconfirmed(&mut out, Kind::GridBandConfirm, t.clone(), &t, mb);
        }
    }
    if let (Some(r), Some(e)) = (&r, e)
        && !b.is_empty()
        && arrl
        && !e.bands.contains(&b)
    {
        add(
            &mut out,
            Kind::EntityBand,
            format!("New DXCC on {low}: {}", r.entity),
            format!("New DXCC on {low}"),
            false,
            None,
        );
    }
    if !n.worked.contains_key(&worked_key(call)) {
        add(
            &mut out,
            Kind::Call,
            "Never contacted".into(),
            "Never contacted".into(),
            false,
            None,
        );
    }
    out.sort_by_key(Why::weak);
    let out = Arc::new(out);
    let mut memo = lock(&n.memo);
    if memo.len() > 4000 {
        memo.clear();
    }
    memo.insert(key, out.clone());
    Ok(out)
}

/// A number column that may be NULL.
pub(crate) fn maybe_number(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<Option<f64>> {
    super::number(r, i)
}
