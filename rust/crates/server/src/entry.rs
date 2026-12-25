//! Logging by hand: what saving a QSO from the Operate form would do (`checkEntry` of `src/features/logentry.ts`).

use crate::db::QsoRow;
use crate::log::{Log, R};
use serde_json::Value;
use w1giv_core::adif::AdifRecord;
use w1giv_core::config::{Station, StationKind};
use w1giv_core::jsutil;
use w1giv_core::log::*;
use w1giv_core::qso::{FUTURE_MS, adif_mode, band_edges, band_from_freq, core, is_call};
use w1giv_core::stations::{assign_station, live_station, local_day};

/// A mobile's reported position only fits a QSO made just now.
const HERE_MS: i64 = 15 * 60_000;
const FIRST_YEAR: i32 = 1945;

pub struct Checked<'a> {
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    pub rec: AdifRecord,
    pub station: Option<&'a Station>,
    pub choices: Vec<&'a Station>,
    pub duplicates: Vec<QsoRow>,
}

/// `String(v ?? '').trim()` of a field of the body.
pub fn t(e: &Value, k: &str) -> String {
    match e.get(k) {
        None | Some(Value::Null) => String::new(),
        Some(v) => jsutil::trim(&js_string(v)).to_string(),
    }
}

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

/// `/\s/g` removed.
fn drop_space(s: &str) -> String {
    s.chars()
        .filter(|c| !((c.is_whitespace() && *c != '\u{85}') || *c == '\u{feff}'))
        .collect()
}

pub(crate) struct Pos {
    pub(crate) grid: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) county: Option<String>,
}

pub(crate) fn position_of(log: &Log, s: &Station) -> Pos {
    if s.kind == StationKind::Mobile
        && let Some(raw) = log
            .get_state(&format!("station.{}.position", s.id))
            .filter(|r| !r.is_empty())
        && let Some(Value::Object(m)) = crate::db::js_value(&raw)
    {
        let g = |k: &str| m.get(k).filter(|v| !v.is_null()).map(js_string);
        return Pos {
            grid: g("grid"),
            state: g("state"),
            county: g("county"),
        };
    }
    Pos {
        grid: Some(s.grid.clone()),
        state: s.state.clone(),
        county: s.county.clone(),
    }
}

/// Turn a form entry into an ADIF record and say what is wrong with it, where it lands and what it may repeat.
pub fn check_entry<'a>(log: &Log<'a>, e: &Value) -> R<Checked<'a>> {
    let (mut problems, mut warnings) = (vec![], vec![]);
    let mut rec = AdifRecord::new();
    let now = log.now_ms;

    let call = drop_space(&t(e, "call").to_uppercase());
    if call.is_empty() {
        problems.push("Type a callsign.".into());
    } else if !is_call(&call) {
        problems.push(format!("{call} is not a callsign."));
    }
    rec.insert("CALL".into(), call.clone());

    let live = t(e, "when").to_lowercase() == "now";
    let mut at = now;
    if !live {
        let when = t(e, "when");
        let w = when.strip_suffix(['Z', 'z']).unwrap_or(&when).to_string();
        let b = w.as_bytes();
        let d = |i: usize, n: usize| -> Option<u32> {
            let s = b.get(i..i + n)?;
            s.iter()
                .all(u8::is_ascii_digit)
                .then(|| w[i..i + n].parse().ok())
                .flatten()
        };
        let shape = (b.len() == 16 || b.len() == 19)
            && b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b'T'
            && b[13] == b':'
            && (b.len() == 16 || b[16] == b':');
        let parsed = if shape {
            (|| {
                let (y, mo, da, h, mi) = (d(0, 4)?, d(5, 2)?, d(8, 2)?, d(11, 2)?, d(14, 2)?);
                let s = if b.len() == 19 { d(17, 2)? } else { 0 };
                let dt =
                    chrono::NaiveDate::from_ymd_opt(y as i32, mo, da)?.and_hms_opt(h, mi, s)?;
                Some((y as i32, dt.and_utc().timestamp_millis()))
            })()
        } else {
            None
        };
        match parsed {
            None => {
                problems.push("Give the UTC date and time.".into());
                at = now;
            }
            Some((year, ms)) => {
                at = ms;
                if ms > now + FUTURE_MS {
                    problems.push("That is in the future. The date and time are UTC.".into());
                } else if year < FIRST_YEAR {
                    problems.push(format!("That is before {FIRST_YEAR}."));
                }
            }
        }
    }
    let ts = iso_from_ms(at);
    rec.insert("QSO_DATE".into(), ts[..10].replace('-', ""));
    rec.insert("TIME_ON".into(), ts[11..19].replace(':', ""));

    let freq = t(e, "freq").replacen(',', ".", 1);
    let band = t(e, "band").to_uppercase();
    if !freq.is_empty() {
        let numeric = {
            let (i, f) = match freq.split_once('.') {
                Some((i, f)) => (i, Some(f)),
                None => (freq.as_str(), None),
            };
            !i.is_empty()
                && i.bytes().all(|c| c.is_ascii_digit())
                && f.is_none_or(|f| !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()))
        };
        let on = if numeric {
            band_from_freq(Some(&freq))
        } else {
            None
        };
        match on {
            None => problems.push(format!("{freq} MHz is not on an amateur band.")),
            Some(on) if !band.is_empty() && band != on => problems.push(format!(
                "{freq} MHz is on {}, not {}.",
                on.to_lowercase(),
                band.to_lowercase()
            )),
            _ => {}
        }
        if let Some(on) = on {
            rec.insert("BAND".into(), on.to_string());
            rec.insert("FREQ".into(), jsutil::to_fixed(jsutil::number(&freq), 6));
        }
    } else if band.is_empty() {
        problems.push("Give the band or the frequency.".into());
    } else if band_edges(&band).is_none() {
        problems.push(format!("{} is not an amateur band.", band.to_lowercase()));
    } else {
        rec.insert("BAND".into(), band.clone());
    }

    let mode = t(e, "mode").to_uppercase();
    if !mode_ok(&mode) {
        problems.push("Pick the mode.".into());
    } else {
        let m = adif_mode(&mode, None);
        rec.insert("MODE".into(), m.mode);
        if let Some(s) = m.submode {
            rec.insert("SUBMODE".into(), s);
        }
    }

    let grid = t(e, "grid");
    if !grid.is_empty() && !grid_ok(&grid) {
        problems.push("Their grid is a 4, 6 or 8 character locator.".into());
    }
    let state = t(e, "state").to_uppercase();
    if !state.is_empty() && !state_ok(&state) {
        problems.push("Their state is the two letter code.".into());
    }
    let power = match watts(&t(e, "power")) {
        Ok(p) => p,
        Err(_) => {
            problems.push("Power is in watts, for example 100.".into());
            String::new()
        }
    };
    for (k, v) in [
        ("RST_SENT", t(e, "rstSent")),
        ("RST_RCVD", t(e, "rstRcvd")),
        ("NAME", t(e, "name")),
        ("GRIDSQUARE", grid.clone()),
        ("QTH", t(e, "qth")),
        ("STATE", state.clone()),
        ("COMMENT", t(e, "comment")),
        ("TX_PWR", power),
        ("MY_RIG", t(e, "rig")),
        ("MY_ANTENNA", t(e, "antenna")),
    ] {
        if !v.is_empty() {
            rec.insert(k.into(), v);
        }
    }

    // Which station: the one live now, the one picked, else the one whose dates cover the day
    let stations = log.stations;
    let open: Vec<&Station> = stations.iter().filter(|s| !s.archive).collect();
    let day = local_day(&ts, log.tz).unwrap_or_default();
    let covers = |s: &Station| {
        nonempty(&s.from).is_none_or(|f| day.as_str() >= f)
            && nonempty(&s.to).is_none_or(|t| day.as_str() <= t)
    };
    let profile = e.get("profile").filter(|v| js_truthy(v));
    let st: Option<&Station> = if let Some(p) = profile {
        let st = p.as_str().and_then(|p| stations.iter().find(|s| s.id == p));
        if st.is_none() {
            problems.push("That station profile does not exist.".into());
        }
        st
    } else if live {
        let st = live_station(stations, &day);
        if st.is_none() {
            problems.push("No live station profile to log to.".into());
        }
        st
    } else {
        let id = assign_station(&rec, stations, log.tz);
        let st = stations.iter().find(|s| s.id == id);
        if st.is_none() {
            problems.push(format!(
                "No one station profile covers {day}. Pick the station."
            ));
        }
        st
    };
    if let Some(st) = st {
        let span = format!(
            "{} to {}",
            st.from.as_deref().unwrap_or("the start"),
            st.to.as_deref().unwrap_or("now")
        );
        if st.archive {
            problems.push(format!(
                "{day} belongs to {}, an archived station. Nothing new is logged there.",
                st.name
            ));
        } else if !covers(st) {
            if live {
                warnings.push(format!(
                    "{} is dated {span}, so this stays off LoTW until the profile's dates are fixed.",
                    st.name
                ));
            } else {
                problems.push(format!(
                    "{} is dated {span}, and this QSO is on {day}.",
                    st.name
                ));
            }
        }
        // Placed by its date, it carries no grid of its own; placed by hand, or made now, it says where it was made.
        if live || profile.is_some() || st.kind == StationKind::Mobile {
            rec.insert("STATION_CALLSIGN".into(), st.callsign.clone());
            rec.insert("MY_GRIDSQUARE".into(), st.grid.clone());
        }
        if st.kind == StationKind::Mobile {
            let my_grid = t(e, "myGrid");
            let my_state = t(e, "myState").to_uppercase();
            let here = ((now - at).abs() <= HERE_MS).then(|| position_of(log, st));
            if !my_grid.is_empty() {
                // /^[A-R]{2}\d{2}([A-X]{2})?$/i
                if !(my_grid.len() == 4 || my_grid.len() == 6) || !grid_ok(&my_grid) {
                    problems.push("My grid is a 4 or 6 character locator.".into());
                }
                rec.insert("MY_GRIDSQUARE".into(), my_grid);
                if !my_state.is_empty() {
                    rec.insert("MY_STATE".into(), my_state);
                }
            } else if let Some(h) = here {
                if let Some(g) = h.grid {
                    rec.insert("MY_GRIDSQUARE".into(), g);
                }
                let hs = h.state.filter(|s| !s.is_empty());
                if let Some(s) = &hs {
                    rec.insert("MY_STATE".into(), s.clone());
                }
                if let Some(c) = h.county.filter(|c| !c.is_empty()) {
                    rec.insert(
                        "MY_CNTY".into(),
                        match &hs {
                            Some(s) => format!("{s},{c}"),
                            None => c,
                        },
                    );
                }
            } else if !st.archive {
                problems.push(format!("{} moves. Give the grid you were in.", st.name));
            }
        }
        if st.kind == StationKind::Mobile
            && st.dxcc.0 == 291.0
            && rec.get("MY_STATE").is_none_or(String::is_empty)
            && st.upload
        {
            warnings.push("Without the state you were in, it stays off LoTW.".into());
        }
        // the log sorts by grid and date itself: it must agree, or the QSO would move by itself later
        if !st.archive && assign_station(&rec, stations, log.tz) != st.id {
            problems.push(format!(
                "The date and grid do not put this QSO on {}. Check the profile's dates on the Stations page.",
                st.name
            ));
        }
        if !call.is_empty() && call == st.callsign.to_uppercase() {
            problems.push(format!("{call} is your own call."));
        }
    }

    let duplicates = match core(&rec) {
        Some(c) if is_call(&c.call) => log.probable_duplicates(&c)?,
        _ => vec![],
    };
    Ok(Checked {
        problems,
        warnings,
        rec,
        station: st,
        choices: open,
        duplicates,
    })
}
