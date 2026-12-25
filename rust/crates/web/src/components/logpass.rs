//! "Log this pass": a satellite contact with what LoTW needs to match it (PROP_MODE SAT, the satellite's name, the uplink
//! and downlink bands) filled in from the pass (web/src/components/sats/LogPass.tsx and passRecord.ts).
use crate::{
    api::{self, sats::SatInfo},
    app::{app, live_station},
    bandplan,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Map, Value, json};

/// LoTW's own names where they differ from the name operators use.
fn lotw_sat(s: &str) -> String {
    if s == "ISS" {
        "ARISS".into()
    } else {
        s.to_string()
    }
}
fn pad(n: u32) -> String {
    format!("{n:02}")
}
fn is_grid(g: &str) -> bool {
    let c: Vec<char> = g.to_uppercase().chars().collect();
    let l = |i: usize, hi: char| c.get(i).map_or(false, |x| *x >= 'A' && *x <= hi);
    let d = |i: usize| c.get(i).map_or(false, |x| x.is_ascii_digit());
    if !(c.len() == 4 || c.len() == 6 || c.len() == 8) {
        return false;
    }
    l(0, 'R')
        && l(1, 'R')
        && d(2)
        && d(3)
        && (c.len() < 6 || (l(4, 'X') && l(5, 'X') && (c.len() == 6 || (d(6) && d(7)))))
}
/// "18:42" or "1842" as (hours, minutes).
fn parse_time(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let (h, m) = match s.split_once(':') {
        Some((h, m)) => (h.to_string(), m.to_string()),
        None => {
            if s.len() < 3 || s.len() > 4 {
                return None;
            }
            (s[..s.len() - 2].to_string(), s[s.len() - 2..].to_string())
        }
    };
    if h.is_empty()
        || h.len() > 2
        || m.len() != 2
        || !h.chars().all(|c| c.is_ascii_digit())
        || !m.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some((h.parse().ok()?, m.parse().ok()?))
}

/// BAND and FREQ are the uplink, BAND_RX and FREQ_RX the downlink. A linear transponder gives only the bands: the exact
/// frequency is wherever in the passband the contact was. A time later than now is yesterday's.
pub fn pass_record(
    sat: &SatInfo,
    call: &str,
    grid: &str,
    mode: &str,
    time: &str,
    sent: &str,
    rcvd: &str,
    now: f64,
) -> Result<Map<String, Value>, String> {
    let up = sat.primary.as_ref().and_then(|p| p.uplink.as_ref());
    let down = sat.primary.as_ref().and_then(|p| p.downlink.as_ref());
    let band = up.and_then(|u| bandplan::band_of_mhz(u.hz / 1e6));
    let (Some(up), Some(band)) = (up, band) else {
        return Err(format!(
            "No uplink frequency is known for {}, so the band cannot be filled in. Log it on the log page instead.",
            sat.sat
        ));
    };
    let call = call.trim().to_uppercase();
    if call.len() < 3
        || !call
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '/')
        || !call.chars().any(|c| c.is_ascii_digit())
    {
        return Err("Type the call first.".into());
    }
    let mut t = now;
    if !time.trim().is_empty() {
        let Some((h, m)) = parse_time(time).filter(|(h, m)| *h <= 23 && *m <= 59) else {
            return Err("Type the time as 18:42, in UTC.".into());
        };
        t = (now / 86_400_000.0).floor() * 86_400_000.0
            + h as f64 * 3_600_000.0
            + m as f64 * 60_000.0;
        if t > now + 60_000.0 {
            t -= 86_400_000.0;
        }
    }
    if !grid.is_empty() && !is_grid(grid) {
        return Err(
            "That grid does not look right. It is two letters and two digits, like DM79.".into(),
        );
    }
    let band_rx = down.and_then(|d| bandplan::band_of_mhz(d.hz / 1e6));
    let d = js_sys::Date::new(&t.into());
    let mut rec = Map::new();
    let mut put = |k: &str, v: String| {
        rec.insert(k.to_string(), Value::String(v));
    };
    put("CALL", call);
    put(
        "QSO_DATE",
        format!(
            "{}{}{}",
            d.get_utc_full_year(),
            pad(d.get_utc_month() + 1),
            pad(d.get_utc_date())
        ),
    );
    put(
        "TIME_ON",
        format!(
            "{}{}{}",
            pad(d.get_utc_hours()),
            pad(d.get_utc_minutes()),
            pad(d.get_utc_seconds())
        ),
    );
    put("BAND", band.to_string());
    if let Some(b) = band_rx {
        put("BAND_RX", b.to_string());
    }
    if sat.kind == "FM" {
        put("FREQ", format!("{:.6}", up.hz / 1e6));
        if let Some(dn) = down {
            put("FREQ_RX", format!("{:.6}", dn.hz / 1e6));
        }
    }
    put("MODE", mode.to_string());
    put("PROP_MODE", "SAT".into());
    put("SAT_NAME", lotw_sat(&sat.sat));
    if !grid.is_empty() {
        put("GRIDSQUARE", grid.to_uppercase());
    }
    if !sent.trim().is_empty() {
        put("RST_SENT", sent.trim().to_string());
    }
    if !rcvd.trim().is_empty() {
        put("RST_RCVD", rcvd.trim().to_string());
    }
    Ok(rec)
}

#[component]
pub fn LogPass(sats: Vec<SatInfo>, start: Option<SatInfo>) -> impl IntoView {
    let a = app();
    // Follows the pass on screen until something is typed: the form must not change satellite when the pass ends
    let held = RwSignal::new(None::<i64>);
    let (call, grid, time, mode_s, sent, rcvd) = (
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new("59".to_string()),
        RwSignal::new("59".to_string()),
    );
    let busy = RwSignal::new(false);
    let sats = StoredValue::new(sats);
    let start_norad = start.map(|s| s.norad);
    let current = move || {
        let l = sats.get_value();
        let want = held.get().or(start_norad);
        l.iter()
            .find(|s| Some(s.norad) == want)
            .cloned()
            .or_else(|| l.first().cloned())
    };
    let modes = move || {
        if current().map_or(false, |s| s.kind == "FM") {
            vec!["FM"]
        } else {
            vec!["SSB", "CW"]
        }
    };
    let md = move || {
        let m = mode_s.get();
        let l = modes();
        if l.contains(&m.as_str()) {
            m
        } else {
            l[0].to_string()
        }
    };
    let live = move || live_station(&a.stations.get(), &local_today());
    let save = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let (Some(si), Some(lv)) = (current(), live()) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let rec = match pass_record(
            &si,
            &call.get_untracked(),
            &grid.get_untracked(),
            &md(),
            &time.get_untracked(),
            &sent.get_untracked(),
            &rcvd.get_untracked(),
            now_ms(),
        ) {
            Ok(r) => r,
            Err(m) => {
                say(m, Tone::Warn);
                return;
            }
        };
        let mut rec = rec;
        rec.insert("STATION_CALLSIGN".into(), lv.callsign.clone().into());
        rec.insert(
            "MY_GRIDSQUARE".into(),
            lv.here
                .as_ref()
                .map(|h| h.grid.clone())
                .filter(|g| !g.is_empty())
                .unwrap_or(lv.grid.clone())
                .into(),
        );
        busy.set(true);
        spawn_local(async move {
            let (c, sn) = (
                rec.get("CALL")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                rec.get("SAT_NAME")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            );
            match api::post::<Value>("/api/qsos", &rec).await {
                Ok(done) => {
                    let added = done.get("added").and_then(|v| v.as_i64()).unwrap_or(0) > 0;
                    say(
                        if added {
                            format!("Logged {c} on {sn}.")
                        } else {
                            format!("{c} at this time was already in the log.")
                        },
                        if added { Tone::Ok } else { Tone::Warn },
                    );
                    if added {
                        call.sset(String::new());
                        grid.sset(String::new());
                        time.sset(String::new());
                    }
                }
                Err(x) => say(format!("Not logged: {}", x.message), Tone::Bad),
            }
            busy.sset(false);
        });
    };
    let field = |label: &'static str, input: AnyView| view! { <label style="display: flex; flex-direction: column; gap: 4px; min-width: 0"><span class="ss-label">{label}</span>{input}</label> };
    let hint = move || {
        if live().is_none() {
            return "No live station to log from.".to_string();
        }
        let Some(si) = current() else {
            return String::new();
        };
        match pass_record(&si, "N0CALL", "", &md(), "", "", "", now_ms()) {
            Err(e) => e,
            Ok(r) => {
                let g = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let b = g("BAND");
                let rx = if g("BAND_RX").is_empty() {
                    b.clone()
                } else {
                    g("BAND_RX")
                };
                format!(
                    "Logged as a satellite contact on {}: up on {}, down on {}, so LoTW can match it.",
                    g("SAT_NAME"),
                    band(&b),
                    band(&rx)
                )
            }
        }
    };
    view! {
        <form class="ss-panel" aria-label="Log this pass" on:submit=save style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
            <h2>"Log a satellite contact"</h2>
            <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(min(110px,100%),1fr)); gap: 10px">
                {field("Satellite", view! { <select class="ss-input" on:change=move |e| held.set(value_of(&e).parse().ok())>{move || { let cur = current().map(|s| s.norad); sats.get_value().into_iter().map(|s| view! { <option value=s.norad.to_string() selected=Some(s.norad) == cur>{s.sat.clone()}</option> }).collect_view() }}</select> }.into_any())}
                {field("Call", view! { <input class="ss-input m" prop:value=move || call.get() autocomplete="off" spellcheck="false" required on:input=move |e| { call.set(value_of(&e).to_uppercase().split_whitespace().collect::<String>()); held.set(current().map(|s| s.norad)); } /> }.into_any())}
                {field("Their grid", view! { <input class="ss-input m" prop:value=move || grid.get() maxlength="8" autocomplete="off" placeholder="DM79" on:input=move |e| grid.set(value_of(&e).to_uppercase().trim().to_string()) /> }.into_any())}
                {field("Mode", view! { <select class="ss-input" on:change=move |e| mode_s.set(value_of(&e))>{move || { let cur = md(); modes().into_iter().map(|m| view! { <option selected=m == cur>{m}</option> }).collect_view() }}</select> }.into_any())}
                {field("Sent", view! { <input class="ss-input m" prop:value=move || sent.get() on:input=move |e| sent.set(value_of(&e)) /> }.into_any())}
                {field("Rcvd", view! { <input class="ss-input m" prop:value=move || rcvd.get() on:input=move |e| rcvd.set(value_of(&e)) /> }.into_any())}
                {field("Time (UTC)", view! { <input class="ss-input m" prop:value=move || time.get() inputmode="numeric" placeholder="Now" on:input=move |e| time.set(value_of(&e)) /> }.into_any())}
            </div>
            <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap">
                <button class="ss-btn ss-btn-primary" type="submit" disabled=move || busy.get() || live().is_none()>"Log it"</button>
                <span style="font-size: 12px; color: var(--muted); flex: 1 1 220px">{hint}</span>
            </div>
        </form>
    }
}
