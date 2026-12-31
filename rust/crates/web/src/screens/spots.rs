//! Spots & propagation: live spots from the DX cluster, POTA and (optionally) RBN, marked against the log; solar data
//! and band conditions from N0NBH; "who hears me" from RBN skimmers (web/src/screens/Spots.tsx).
use crate::components::ss::{Dot, Progress};
use crate::{
    api::{
        self, contest, psk, reminders, rigs, solar,
        spots::{self, SpotQuery},
    },
    app::{app, live_station},
    components::{calllink::CallLink, heard::HeardCard, spots::use_tune_work},
    geo::miles,
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;

const FILTERS: [(&str, &str); 3] = [
    ("needed", "Needed"),
    ("unconfirmed", "Not confirmed"),
    ("all", "All"),
];
const AWARDS: [(&str, &str); 5] = [
    ("", "Any award"),
    ("DXCC", "DXCC"),
    ("WAS", "States (WAS)"),
    ("WAZ", "Zones (WAZ)"),
    ("VUCC", "Grids (VUCC)"),
];
const SOURCES: [(&str, &str); 4] = [
    ("cluster", "DX cluster"),
    ("rbn", "RBN"),
    ("pota", "POTA"),
    ("hamalert", "HamAlert"),
];
const BAND_ORDER: [&str; 15] = [
    "160M", "80M", "60M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M", "2M", "1.25M",
    "70CM", "23CM",
];
const MON: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const PAGE: usize = 50;
fn hhmm(iso: &str) -> String {
    format!(
        "{}{}",
        iso.get(11..13).unwrap_or(""),
        iso.get(14..16).unwrap_or("")
    )
}
/// "9 Dec 1748".
fn solar_when(iso: &str) -> String {
    let d: usize = iso.get(8..10).and_then(|x| x.parse().ok()).unwrap_or(0);
    let m: usize = iso.get(5..7).and_then(|x| x.parse().ok()).unwrap_or(1);
    format!("{} {} {}", d, MON[m.clamp(1, 12) - 1], hhmm(iso))
}
fn dash<T: ToString>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or("?".into())
}
fn num(v: Option<f64>) -> String {
    v.map(|x| {
        if x.fract() == 0.0 {
            format!("{}", x as i64)
        } else {
            x.to_string()
        }
    })
    .unwrap_or("?".into())
}

#[component]
fn SolarCard(solar: Load<solar::Solar>) -> impl IntoView {
    view! {
        <section class="ss-panel" aria-label="Solar" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 12px">
            <h2>"Solar"</h2>
            {move || { let st = solar.state.get();
                match (st.data, st.error) {
                    (None, Some(e)) => view! { <div style="font-size: 13px; color: var(--muted)">{if e.starts_with("no solar data") { "No solar data yet: the server fetches it from N0NBH once an hour.".to_string() } else { format!("Could not load: {e}") }}</div> }.into_any(),
                    (None, None) => view! { <Loading /> }.into_any(),
                    (Some(d), _) => {
                        let tiles = [("SFI", num(d.sfi)), ("SSN", num(d.sunspots)), ("A / K", format!("{} / {}", num(d.a), num(d.k))), ("X-RAY", if d.xray.is_empty() { "?".into() } else { d.xray.clone() })];
                        let mut bits = vec![];
                        if !d.geomag_field.is_empty() { let g = d.geomag_field.to_lowercase(); bits.push(format!("Geomagnetic field {}", g.strip_prefix("vr ").map(|r| format!("very {r}")).unwrap_or(g))); }
                        if !d.signal_noise.is_empty() { bits.push(format!("noise {}", d.signal_noise)); }
                        let line = format!("{}{}", bits.join(", "), if bits.is_empty() { "" } else { ". " });
                        let upd = match &d.updated { Some(u) => format!("{} UTC, {}", solar_when(u), ago(Some(u))), None => d.updated_text.clone() };
                        let warn: Vec<String> = [d.stale.clone(), d.error.as_ref().map(|e| format!("The last fetch failed: {e}"))].into_iter().flatten().collect();
                        view! {
                            <div style="display: grid; grid-template-columns: repeat(4,minmax(0,1fr)); gap: 8px">
                                {tiles.into_iter().map(|(k, v)| view! { <div class="ss-well" style="padding: 8px 10px"><div class="ss-label">{k}</div><div class="m" style="font-size: 18px; font-weight: 600">{v}</div></div> }).collect_view()}
                            </div>
                            <div style="font-size: 12px; color: var(--muted)">{line}"Updated "{upd}" by "<a href="https://www.hamqsl.com/solar.html" target="_blank" rel="noreferrer">"N0NBH, hamqsl.com"</a>"."</div>
                            {(!warn.is_empty()).then(|| view! { <div class="ss-tag ss-warn" role="status" style="height: auto; padding: 5px 10px; white-space: normal; align-self: flex-start">{warn.join(". ")}"."</div> })}
                        }.into_any()
                    }
                } }}
        </section>
    }
}

#[component]
fn BandsCard(solar: Load<solar::Solar>) -> impl IntoView {
    view! {
        <section class="ss-panel" aria-label="Band conditions" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <h2>"Band conditions right now"</h2>
            {move || { let st = solar.state.get();
                match st.data {
                    None => view! { <div style="font-size: 13px; color: var(--muted)">{if st.loading { "Loading…" } else { "No band conditions yet." }}</div> }.into_any(),
                    Some(d) => view! {
                        <div style="display: flex; align-items: center; gap: 10px"><span class="ss-label" style="flex: 1">"Bands"</span><span class="ss-label" style="width: 52px; text-align: center">"Day"</span><span class="ss-label" style="width: 52px; text-align: center">"Night"</span></div>
                        {d.bands.iter().map(|b| view! { <div style="display: flex; align-items: center; gap: 10px; font-size: 13px; min-height: 28px"><span style="flex: 1">{solar::band_range(&b.band)}</span>
                            {[b.day.clone(), b.night.clone()].into_iter().map(|c| { let c2 = c.clone().unwrap_or("?".into()); view! { <span class=solar::condition_cls(c.as_deref()) style="width: 52px; justify-content: center">{c2}</span> } }).collect_view()}</div> }).collect_view()}
                        {d.vhf.iter().map(|v| { let closed = v.value == "Band Closed"; view! { <div style="display: flex; align-items: center; gap: 10px; font-size: 13px; min-height: 24px"><span style="flex: 1">{solar::vhf_label(v)}</span><span class=if closed { "ss-tag" } else { "ss-tag ss-good" }>{if closed { "Closed".to_string() } else { v.value.clone() }}</span></div> } }).collect_view()}
                    }.into_any(),
                } }}
        </section>
    }
}

#[component]
pub fn Spots() -> impl IntoView {
    let a = app();
    let narrow = use_narrow();
    let (fq, set_f) = query_state("show", "needed");
    let f = move || {
        let v = fq.get();
        if v == "all" || v == "unconfirmed" {
            v
        } else {
            "needed".to_string()
        }
    };
    let (off_q, set_off) = query_state("off", "");
    let off_list = move || {
        off_q
            .get()
            .split(',')
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let (band, set_band) = query_state("band", "");
    let (award, set_award) = query_state("award", "");
    let (mine_q, set_mine) = query_state("rigs", "");
    let (calls_q, set_calls) = query_state("calls", "");
    let tw = use_tune_work();
    let alerts = reminders::use_spot_alerts();
    let contest = use_poll(|| contest::no_spotting_help(), 60_000);
    let anyway = RwSignal::new(false);
    let shown = RwSignal::new(PAGE);
    let status = use_poll(|| spots::status(), 15_000);
    let on = move || {
        let off = off_list();
        let st = status.state.get().data.map(|s| s.sources);
        SOURCES
            .iter()
            .map(|s| s.0)
            .filter(|k| {
                !off.iter().any(|o| o == k)
                    && st
                        .as_ref()
                        .and_then(|m| m.get(*k))
                        // HamAlert is listed only once its login is set
                        .map_or(*k != "hamalert", |x| x.enabled)
            })
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let query = move || SpotQuery {
        source: Some(on()),
        needed: f() == "needed",
        new_calls: f() == "needed" && calls_q.get() == "1",
        award: award.get(),
        status: if f() == "unconfirmed" {
            "unconfirmed".into()
        } else {
            String::new()
        },
        ..Default::default()
    };
    Effect::new(move |_| {
        on();
        f();
        band.get();
        calls_q.get();
        award.get();
        mine_q.get();
        shown.set(PAGE);
    });
    let raw = use_poll(
        move || {
            let mut q = query();
            q.band = band.get();
            q.limit = 200;
            async move { spots::list(&q).await }
        },
        15_000,
    );
    let bands = use_poll(
        move || {
            let q = query();
            async move { spots::bands(&q).await }
        },
        15_000,
    );
    let heard = use_poll(|| spots::heard(), 30_000);
    let solar = use_poll(|| solar::get_solar(), 10 * 60_000);
    let mine = move || {
        tw.rigs
            .state
            .get()
            .data
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.kind == "transceiver")
            .collect::<Vec<_>>()
    };
    let hidden = move || contest.state.get().data.flatten().is_some() && !anyway.get();
    let call = move || {
        live_station(&a.stations.get(), &local_today())
            .map(|s| s.callsign)
            .unwrap_or("this station".into())
    };
    let any_connected = move || {
        status
            .state
            .get()
            .data
            .map_or(false, |s| s.sources.values().any(|x| x.connected))
    };
    let spots_list = move || {
        let mut l = raw.state.get().data.unwrap_or_default();
        if mine_q.get() == "1" {
            let m = mine();
            l.retain(|s| m.iter().any(|r| rigs::rig_can_work(r, &s.band, &s.mode)));
        }
        l
    };

    view! {
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Spots & Propagation"</h1>
            <Seg label="Show" value=Signal::derive(f) options=pairs(&FILTERS) on_change=set_f large=true />
            <select class="ss-input" aria-label="Award" prop:value=move || award.get() on:change=move |e| set_award.run(value_of(&e)) style="width: auto">{AWARDS.iter().map(|(v, l)| view! { <option value=*v selected=move || award.get() == *v>{*l}</option> }).collect_view()}</select>
            <label class="ss-check" style="display: flex; align-items: center; gap: 6px; font-size: 13px"><input type="checkbox" prop:checked=move || mine_q.get() == "1" on:change=move |e| set_mine.run(if checked_of(&e) { "1".into() } else { String::new() }) />"My rigs can work"</label>
            {move || (f() == "needed" && award.get().is_empty()).then(|| view! { <label class="ss-check" title="Also list calls you have never worked, in countries and bands you already have" style="display: flex; align-items: center; gap: 6px; font-size: 13px"><input type="checkbox" prop:checked=move || calls_q.get() == "1" on:change=move |e| set_calls.run(if checked_of(&e) { "1".into() } else { String::new() }) />"Never contacted too"</label> })}
            <div style="flex: 1"></div>
            <button type="button" class="ss-btn" aria-pressed=move || alerts.on.get().to_string() disabled=move || alerts.perm.get() == "unsupported" on:click=move |_| alerts.set(!alerts.on.get_untracked())
                title="A browser notification when a new DXCC entity or state that your rigs can work is spotted. At most one per station and band an hour, while W1GIV is open.">"Alerts: "{move || if alerts.on.get() { "on" } else { "off" }}</button>
            <span style="display: inline-flex; gap: 12px; flex-wrap: wrap; flex-basis: 100%">{SOURCES.iter().map(|(key, label)| {
                let key = *key;
                let s = move || status.state.get().data.and_then(|d| d.sources.get(key).cloned());
                let off = move || s().map_or(key == "hamalert", |x| !x.enabled);
                let tip = move || match s() { None if key == "hamalert" => "Set your HamAlert login in Settings: your own alerts from hamalert.org then show here".into(), None => String::new(), Some(x) if !x.enabled => if key == "rbn" { "RBN is off on the server (W1GIV_RBN=1 turns it on)".into() } else { "Off on the server".into() },
                    Some(x) if x.connected => format!("Connected{}, last spot {}", x.target.as_ref().map(|t| format!(" to {t}")).unwrap_or_default(), ago(x.last_spot.as_deref())), Some(x) => format!("Not connected{}", x.last_error.map(|e| format!(": {e}")).unwrap_or_default()) };
                view! { <label class="ss-check" title=tip style=move || format!("display: flex; align-items: center; gap: 6px; font-size: 13px;{}", if off() { " color: var(--muted)" } else { "" })>
                    <input type="checkbox" prop:checked=move || !off_list().iter().any(|o| o == key) && !off() disabled=off on:change=move |e| { let mut l = off_list(); if checked_of(&e) { l.retain(|k| k != key); } else { l.push(key.to_string()); } set_off.run(l.join(",")); } />{*label}
                    {move || s().filter(|x| x.enabled).map(|x| view! { <Dot color={if x.connected { "var(--good-ink)" } else { "var(--line-strong)" }} size=6 attr:role="img" attr:aria-label=if x.connected { "connected" } else { "not connected" } /> })}</label> }
            }).collect_view()}</span>
        </header>

        {move || (alerts.on.get() && alerts.perm.get() == "denied").then(|| view! { <div class="ss-well" role="status" style="font-size: 13px">"Alerts are on, but this browser blocks notifications for W1GIV. Allow them in the site settings."</div> })}
        {move || if let Some(h) = contest.state.get().data.flatten().filter(|_| hidden()) { Some(view! { <div class="ss-well" role="status" style="font-size: 13px; display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
            <span style="flex: 1 1 260px">{if h.unknown { view! { <span>{contest::NOT_CHECKED}</span> }.into_any() } else { view! { <span>"You are logging "{h.title}" as not assisted, so spots are hidden. "<A to="/contest">"Change that in the contest log"</A>"."</span> }.into_any() }}</span>
            <button type="button" class="ss-btn" on:click=move |_| anyway.set(true)>"Show anyway"</button></div> }) } else { None }}

        <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
            {move || (!hidden()).then(|| view! {
                <section class="ss-panel" aria-label="Spots" style="flex: 1 1 620px; min-width: 0; overflow: hidden">
                    <div style="display: flex; align-items: center; gap: 8px; padding: 12px 14px 6px; flex-wrap: wrap">
                        <h2>"Live spots"</h2><span style="font-size: 12px; color: var(--muted)">{move || { let n_ = tw.no_ctl(); if n_.is_empty() { "Work tunes the rig and opens the log form".to_string() } else { format!("Tune is off. {n_} Work opens the log form.") } }}</span>
                        <div style="flex: 1"></div>
                        {move || status.state.get().data.map(|s| view! { <span style="font-size: 12px; color: var(--muted)">"Last spot "{ago(s.last_spot.as_deref())}</span> })}
                    </div>
                    {move || { let mut bl: Vec<(String, i64)> = bands.state.get().data.unwrap_or_default().into_iter().collect();
                        bl.sort_by_key(|(b, _)| BAND_ORDER.iter().position(|x| x == b).map(|p| p as i64).unwrap_or(-1));
                        (!bl.is_empty()).then(|| view! { <div role="group" aria-label="Band activity" style="display: flex; gap: 6px; padding: 4px 14px 8px; flex-wrap: wrap">
                            <button type="button" class=move || if band.get().is_empty() { "ss-tag ss-info" } else { "ss-tag" } aria-pressed=move || band.get().is_empty().to_string() style="border: 0; cursor: pointer" on:click=move |_| set_band.run(String::new())>"All bands"</button>
                            {bl.into_iter().map(|(b, c)| { let (b1, b2, b3) = (b.clone(), b.clone(), b.clone()); view! { <button type="button" class=move || if band.get() == b1 { "ss-tag ss-info" } else { "ss-tag" } aria-pressed=move || (band.get() == b2).to_string() style="border: 0; cursor: pointer" on:click=move |_| { let cur = band.get_untracked(); set_band.run(if cur == b3 { String::new() } else { b3.clone() }) }>{crate::util::band(&b)}" "<span class="m" style="font-size: 13px">{c}</span></button> } }).collect_view()}</div> }) }}
                    {move || {
                        let st = raw.state.get();
                        if let Some(e) = st.error.clone().filter(|_| st.data.is_none()) { return view! { <Failed error=e retry=raw.reloader() /> }.into_any(); }
                        if st.data.is_none() || contest.state.get().data.is_none() { return view! { <Loading what="Loading spots" /> }.into_any(); }
                        let list = spots_list();
                        if list.is_empty() {
                            let on_n = on().len(); let total = status.state.get().data.map_or(0, |s| s.spots);
                            let msg = if on_n == 0 { "Every source is switched off." } else if total == 0 { if any_connected() || status.state.get().data.is_none() { "No spots yet." } else { "No spots yet: no spot source is connected." } }
                                else if mine_q.get() == "1" && mine().is_empty() { "No transceiver in the rig inventory yet. Add one in Rigs." }
                                else if f() == "all" { "No spots match these filters." } else if f() == "unconfirmed" { "Nothing on the air right now that waits for a confirmation." } else { "Nothing on the air right now that you need." };
                            return view! { <div class="ss-empty">{msg}{(f() != "all" && total > 0).then(|| view! { <div style="margin-top: 8px"><button type="button" class="ss-btn" on:click=move |_| set_f.run("all".into())>"Show all spots"</button></div> })}</div> }.into_any();
                        }
                        let len = list.len();
                        let rows = list.into_iter().take(shown.get()).map(|s| {
                            let y = spots::why(&s);
                            let w_label = if s.needed.as_deref() == Some("band") && y.label == "Country new on band" { spots::need_label(&spots::SpotNeed { award: "DXCC".into(), status: "new".into(), band: Some(s.band.clone()), ..Default::default() }) } else { y.label.clone() };
                            let aw = s.awards.clone().unwrap_or_default();
                            let rest: Vec<&spots::SpotNeed> = aw.iter().filter(|x| spots::need_label(x) != w_label && !(s.needed.as_deref() == Some("band") && x.award == "DXCC")).collect();
                            let also2 = rest.first().map(|r| format!("also {}{}", { let l = spots::need_label(r); if l.starts_with("New") { format!("new{}", &l[3..]) } else { l } }, if rest.len() > 1 { format!(" and {} more", rest.len() - 1) } else { String::new() })).unwrap_or_default();
                            let spotter = s.spotter.trim_end_matches("-#").to_string();
                            let more = if s.source == "rbn" && s.count > 1 { format!(" · {} reports", s.count) } else if s.source == "hamalert" { " · your HamAlert alert".to_string() } else { String::new() };
                            let also: Vec<String> = s.sources.iter().filter(|x| **x != s.source).map(|x| SOURCES.iter().find(|y| y.0 == x).map(|y| y.1.to_string()).unwrap_or(x.clone())).collect();
                            let tip = [s.park_name.as_ref().map(|pn| format!("{} {}{}", s.park.clone().unwrap_or_default(), pn, s.location.as_ref().map(|l| format!(" ({l})")).unwrap_or_default())), s.park.as_ref().and_then(|_| s.entity.clone()), Some(s.comment.clone()), y.title.clone()].into_iter().flatten().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("\n");
                            let hh = hhmm(&s.time);
                            let hot = s.needed.as_deref() == Some("entity") || aw.iter().any(|x| x.status == "new" && x.award == "DXCC" && x.band.is_none());
                            let fl = s.freq / 1000.0;
                            let sub = [s.state.clone().or(Some(s.entity.clone().unwrap_or("Unknown".into()))), s.park.clone()].into_iter().flatten().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                            let ytitle = y.title.clone();
                            let cls = y.cls;
                            view! { <tr title=tip class=hot.then_some("hot")>
                                {(!narrow.get()).then(|| view! { <td class="m" style="color: var(--muted)">{hh.clone()}</td> })}
                                <td class="m" style=format!("white-space: nowrap;{}", if narrow.get() { " font-size: 12px" } else { "" })>{format!("{:.1}", s.freq)}<div style="font-size: 11px; color: var(--muted)">{s.mode.clone()}</div></td>
                                <td><CallLink call=s.call.clone() freq=fl mode=s.mode.clone() />
                                    {narrow.get().then(|| view! { <div style="font-size: 11px; font-weight: 400; color: var(--muted); font-family: var(--font-sans); max-width: 110px; overflow: hidden; text-overflow: ellipsis">{sub}</div> })}
                                    {narrow.get().then(|| view! { <span class=cls title=ytitle.clone() style="white-space: normal; height: auto; padding: 2px 6px; line-height: 1.2; font-family: var(--font-sans)">{w_label.clone()}</span> })}</td>
                                {(!narrow.get()).then(|| view! {
                                    <td>{s.entity.clone().map(|e| e.into_any()).unwrap_or_else(|| view! { <span style="color: var(--muted)">"Unknown"</span> }.into_any())}
                                        {s.state.clone().map(|st| view! { <span title=if s.state_from.as_deref() == Some("park") { "The state the park is in" } else { "The state on the license, from the callsign lookup" } style="color: var(--muted)">" · "{st}</span> })}
                                        {s.park.clone().map(|p| view! { <span class="m" style="font-size: 11px; color: var(--muted)" title=s.park_name.clone().unwrap_or_default()>" · "{p}</span> })}
                                        <div class="m" style="font-size: 11px; color: var(--muted)">{(!spotter.is_empty()).then(|| view! { "by "<CallLink call=spotter.clone() style="font-weight: 400" /> })}{more.clone()}{(!also.is_empty()).then(|| format!(", also {}", also.join(", ")))}</div></td>
                                    <td><span class=cls title=ytitle.clone()>{w_label.clone()}</span>{(!also2.is_empty()).then(|| view! { <div style="font-size: 11px; color: var(--muted)">{also2.clone()}</div> })}</td> })}
                                <td>{view! { <crate::components::spots::TuneWorkButtons tw=tw call=s.call.clone() khz=s.freq mode=s.mode.clone() /> }}</td></tr> }
                        }).collect_view();
                        let more = (len > shown.get()).then(|| view! { <div style="display: flex; align-items: center; gap: 10px; padding: 10px 14px; border-top: 1px solid var(--line); font-size: 13px; color: var(--muted)">"Showing "{shown.get()}" of "{len}<button class="ss-btn" type="button" style="height: 28px" on:click=move |_| shown.update(|s| *s += PAGE)>"Show more"</button></div> });
                        view! { <div style="overflow-x: auto">
                            <style>".sp-t tr { background: var(--surface); } .sp-t tr.hot { background: var(--accent-soft); } .sp-t th, .sp-t td { padding: 7px 8px; white-space: normal; }
                              .sp-t th:first-child, .sp-t td:first-child { padding-left: 14px; }
                              .sp-t td:last-child, .sp-t th:last-child { position: sticky; right: 0; background: inherit; padding-right: 14px; white-space: nowrap; text-align: right; }
                              @media (max-width: 820px) { .sp-t th, .sp-t td { padding: 7px 5px; } .sp-t td:last-child, .sp-t th:last-child { padding-right: 10px; } }"</style>
                            <table class="ss-table sp-t" style="width: 100%"><thead><tr>{(!narrow.get()).then(|| view! { <th>"UTC"</th> })}<th>"kHz"</th><th>"Call"</th>{(!narrow.get()).then(|| view! { <th>"Entity"</th><th>"Need"</th> })}<th></th></tr></thead><tbody>{rows}</tbody></table>
                            {more}</div> }.into_any()
                    }}
                </section> })}

            <div style="flex: 0 1 380px; min-width: min(300px, 100%); display: flex; flex-direction: column; gap: 16px">
                <HeardCard minutes=60 size=360 bands=true />
                {move || heard.state.get().data.filter(|h| h.enabled && !h.bands.is_empty()).map(|h| {
                    let max = h.bands.iter().map(|b| b.reporters).max().unwrap_or(1).max(1) as f64;
                    view! { <section class="ss-panel" aria-label="Who hears me" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
                        <div style="display: flex; align-items: center"><h2>"Who hears "{call()}</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"Last 30 min"</span></div>
                        <div style="display: grid; grid-template-columns: 52px 1fr auto auto; gap: 8px 12px; font-size: 13px; align-items: center">
                            <span class="ss-label">"Band"</span><span class="ss-label">"Reporters"</span><span class="ss-label">"Farthest"</span><span class="ss-label">"Best"</span>
                            {h.bands.iter().map(|b| view! { <span style="font-weight: 600">{crate::util::band(&b.band)}</span>
                                <Progress value={b.reporters as f64 / max * 100.0} style="height: 8px; border-radius: 4px" fill="border-radius: 0" attr:title=format!("{} reporters", b.reporters) />
                                <span class="m" style="font-size: 12px">{b.farthest_km.map(miles).unwrap_or_default()}</span>
                                <span class="m" style="font-size: 12px">{b.best_snr.map(|s| format!("{}{} dB", if s > 0.0 { "+" } else { "" }, s)).unwrap_or_default()}</span> }).collect_view()}
                        </div>
                        <div style="font-size: 12px; color: var(--muted)">"From Reverse Beacon Network skimmers, which hear CW and RTTY only. Distance is estimated from the skimmer's callsign area."</div>
                    </section> } })}
                <SolarCard solar=solar />
                <BandsCard solar=solar />
            </div>
        </div>
    }
}
