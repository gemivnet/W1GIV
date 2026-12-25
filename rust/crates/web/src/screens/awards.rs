//! Awards: DXCC, WAS, WAZ, VUCC, counted live by /api/awards for one station (web/src/screens/Awards.tsx), with the
//! detail card (web/src/components/awards/AwardDetail.tsx): who is on the air for a square now, and the contacts behind it.
use crate::{
    api::{
        self, awards as aw_api,
        contest::{self, NOT_CHECKED},
        next_endorsement,
        spots::spot_freq,
    },
    app::{app, live_station},
    components::{
        calllink::CallLink,
        spots::{buttons_for, use_tune_work},
    },
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

const DXCC_CURRENT: i64 = 340;
const STATES: &str = "AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY";
const BANDS: [&str; 20] = [
    "2190M", "630M", "160M", "80M", "60M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M",
    "4M", "2M", "1.25M", "70CM", "33CM", "23CM", "13CM",
];
fn band_idx(b: &str) -> usize {
    BANDS
        .iter()
        .position(|x| x.eq_ignore_ascii_case(b))
        .unwrap_or(99)
}
const VIA_KEY: &str = "awards.via";
fn plural_n(x: i64, one: &str) -> String {
    format!("{} {}{}", n(x), one, if x == 1 { "" } else { "s" })
}
fn list_of(xs: &[String], max: usize) -> String {
    format!(
        "{}{}",
        xs.iter().take(max).cloned().collect::<Vec<_>>().join(", "),
        if xs.len() > max {
            format!(" and {} more", xs.len() - max)
        } else {
            String::new()
        }
    )
}

#[component]
fn Tile(
    name: String,
    conf: i64,
    worked: i64,
    goal: i64,
    tag: AnyView,
    next: String,
    #[prop(optional)] scope: String,
) -> impl IntoView {
    let cp = (conf as f64 / goal as f64 * 100.0).min(100.0);
    let wp = (worked as f64 / goal as f64 * 100.0).min(100.0);
    view! {
        <div class="ss-panel" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px; min-width: 0">
            <div style="display: flex; align-items: center; gap: 6px"><span class="ss-label">{name}</span><div style="flex: 1"></div>{tag}</div>
            <div style="display: flex; align-items: baseline; gap: 6px; flex-wrap: wrap">
                <span class="m" style="font-size: 28px; font-weight: 600">{n(conf)}</span>
                <span style="font-size: 13px; color: var(--muted)">"of "{n(goal)}" · "{n(worked)}" worked"</span>
            </div>
            <div role="img" aria-label=format!("{conf} confirmed, {worked} worked, of {goal}") style="height: 6px; border-radius: 3px; background: var(--sunken); position: relative; overflow: hidden">
                <div style=format!("position: absolute; left: 0; top: 0; bottom: 0; width: {wp}%; background: var(--worked)")></div>
                <div style=format!("position: absolute; left: 0; top: 0; bottom: 0; width: {cp}%; background: var(--accent-ink)")></div>
            </div>
            <div style="font-size: 12px; color: var(--muted)">{next}</div>
            {(!scope.is_empty()).then(|| view! { <div style="font-size: 11px; color: var(--muted)">{scope.clone()}</div> })}
        </div>
    }
}
fn legend(bg: &'static str, label: &'static str, border: &'static str) -> impl IntoView {
    view! { <span style="display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink-2)"><span style=format!("width: 10px; height: 10px; border-radius: 3px; background: {bg}; {}box-sizing: border-box", if border.is_empty() { String::new() } else { format!("border: {border}; ") })></span>{label}</span> }
}
fn chip_goal(done: bool, via: &str, enough: &str, warn_text: String, cls: &'static str) -> AnyView {
    if done {
        view! { <span class="ss-tag ss-good" title=enough.to_string()>{if via == "lotw" { "Qualifies" } else { "Goal reached" }}</span> }.into_any()
    } else {
        view! { <span class=cls>{warn_text}</span> }.into_any()
    }
}
const KIND: &[(&str, &str)] = &[
    ("dxcc", "DXCC entity"),
    ("state", "Worked All States"),
    ("zone", "CQ zone"),
    ("grid", "VUCC grid"),
];

#[component]
fn AwardDetail(
    kind: String,
    k: String,
    name: String,
    #[prop(into)] band_s: String,
    station: String,
    via: String,
    station_name: String,
    close: Callback<()>,
) -> impl IntoView {
    let (kd, kk, bb, ss, vv) = (
        kind.clone(),
        k.clone(),
        band_s.clone(),
        station.clone(),
        via.clone(),
    );
    let q = use_poll(
        move || {
            let (kd, kk, bb, ss, vv) = (kd.clone(), kk.clone(), bb.clone(), ss.clone(), vv.clone());
            async move { aw_api::detail(&kd, &kk, &bb, &ss, &vv).await }
        },
        60_000,
    );
    let cont = use_poll(|| contest::no_spotting_help(), 60_000);
    let tw = use_tune_work();
    let el = NodeRef::<leptos::html::Section>::new();
    Effect::new(move |_| {
        if let Some(e) = el.get() {
            let o = web_sys::ScrollIntoViewOptions::new();
            o.set_block(web_sys::ScrollLogicalPosition::Nearest);
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            e.scroll_into_view_with_scroll_into_view_options(&o);
        }
    });
    let kind_name = KIND.iter().find(|x| x.0 == kind).map(|x| x.1).unwrap_or("");
    let (kind2, k2) = (kind.clone(), k.clone());
    let d = Memo::new(move |_| {
        q.state
            .get()
            .data
            .filter(|d| d.kind == kind2 && d.key == k2)
    });
    let status = move || {
        d.get().map(|d| {
            if d.confirmed {
                ("ss-tag ss-good", "Confirmed")
            } else if d.worked {
                ("ss-tag ss-warn", "Worked, not confirmed")
            } else {
                ("ss-tag ss-info", "Missing")
            }
        })
    };
    let (name1, band1, kind_n) = (name.clone(), band_s.clone(), kind.clone());
    let kind_s = kind.clone();
    view! {
        <section node_ref=el class="ss-panel" aria-label=format!("{name} details") style="padding: 14px 16px; display: flex; flex-direction: column; gap: 12px; scroll-margin-top: 70px; box-shadow: 0 0 0 2px var(--accent-ink)">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <span style="font-size: 18px; font-weight: 700">{name1}</span>
                <span style="font-size: 13px; color: var(--muted)">{kind_name}{if band1.is_empty() { String::new() } else { format!(" on {}", band(&band1)) }}</span>
                {move || status().map(|(c, t)| view! { <span class=c>{t}</span> })}
                <div style="flex: 1"></div>
                <button type="button" class="ss-btn" on:click=move |_| close.run(())>"Close"</button>
            </div>
            {move || {
                let Some(d) = d.get() else {
                    return match q.state.get().error { Some(e) => view! { <Failed error=e retry=q.reloader() /> }.into_any(), None => view! { <Loading /> }.into_any() };
                };
                let cs = cont.state.get();
                let spots_view: AnyView = if !d.live { view! { <div style="font-size: 13px; color: var(--muted)">"Spots are for your live station. These counts are for "{station_name.clone()}", so none are shown."</div> }.into_any() }
                    else if cs.data.is_none() { view! { <Loading /> }.into_any() }
                    else if let Some(Some(h)) = cs.data.clone() { view! { <div style="font-size: 13px; color: var(--muted)">{if h.unknown { NOT_CHECKED.to_string() } else { format!("Hidden while you log {} as not assisted.", h.title) }}</div> }.into_any() }
                    else if d.spots.is_empty() { view! { <div style="font-size: 13px; color: var(--muted)">"Nobody spotted right now."{if kind_n == "state" { " A spot shows here once its state is known, from its park or from a callsign lookup." } else { "" }}</div> }.into_any() }
                    else { d.spots.iter().take(8).map(|s| { let (c, f, m) = (s.call.clone(), s.freq, s.mode.clone()); view! {
                        <div style="display: flex; align-items: center; gap: 10px; padding: 7px 0; border-top: 1px solid var(--line); font-size: 13px">
                            <div style="flex: 1; min-width: 0"><CallLink call=c freq=f / 1000.0 mode=m /><div class="m" style="font-size: 12px; color: var(--muted)">{spot_freq(s.freq)}" "{s.mode.clone()}{s.park.as_ref().map(|p| format!(" · {p}")).unwrap_or_default()}</div></div>
                            {buttons_for(tw, s)}
                        </div> } }).collect_view().into_any() };
                let n_contacts = d.contacts.len();
                let more = (d.live && matches!(cs.data, Some(None)) && d.spots.len() > 8).then(|| view! { <div style="font-size: 12px; color: var(--muted); padding-top: 6px">"and "{d.spots.len() - 8}" more"</div> });
                let lbl = if d.total > 0 { format!("{} {} in the log", n(d.total), if d.total == 1 { "contact" } else { "contacts" }) } else { "In the log".to_string() };
                let contacts: AnyView = if d.total == 0 { view! { <div style="font-size: 13px; color: var(--muted)">"No contact counts for it yet."</div> }.into_any() } else { view! {
                    <div style="max-height: 280px; overflow-y: auto">
                        {d.contacts.clone().into_iter().map(|c| { let chip = if c.confirmed { format!("Confirmed · {}", [c.lotw.unwrap_or(false).then_some("LoTW"), c.qrz.unwrap_or(false).then_some("QRZ")].into_iter().flatten().collect::<Vec<_>>().join(" + ")) } else if c.derived { "State from lookup".to_string() } else { "Not confirmed".to_string() };
                            view! { <div style="display: flex; align-items: center; gap: 10px; padding: 7px 0; border-top: 1px solid var(--line); font-size: 13px">
                                <div style="flex: 1; min-width: 0"><CallLink call=c.call.clone() />" "<span style="color: var(--ink-2)">{band(&c.band)}" "{c.mode.clone()}</span><div style="font-size: 12px"><A to=format!("/qso/{}", c.id)>{date(&c.time)}</A></div></div>
                                <span class=if c.confirmed { "ss-tag ss-good" } else { "ss-tag ss-warn" } title=c.derived.then_some("The state comes from the callsign lookup, so it counts as worked only")>{chip}</span>
                            </div> } }).collect_view()}
                        {(d.total > n_contacts as i64).then(|| view! { <div style="font-size: 12px; color: var(--muted); padding-top: 6px">"The newest "{n_contacts}" are shown."</div> })}
                    </div> }.into_any() };
                view! {
                    <div style="display: flex; gap: 24px; flex-wrap: wrap; align-items: flex-start">
                        <div style="flex: 1 1 340px; min-width: 0"><div class="ss-label" style="margin-bottom: 4px">"On the air now"</div>{spots_view}{more}</div>
                        <div style="flex: 1 1 340px; min-width: 0"><div class="ss-label" style="margin-bottom: 4px">{lbl}</div>{contacts}</div>
                    </div> }.into_any()
            }}
        </section>
    }
}

#[component]
pub fn Awards() -> impl IntoView {
    let a = app();
    let narrow = use_narrow();
    let (station, set_station) = query_state("station", "");
    let (pick, set_pick) = query_state("pick", "");
    let (dx_show, set_dx_show) = query_state("dxcc", "worked");
    let (was_band, set_was_band) = query_state("wasband", "");
    let (vucc_pick, set_vucc_pick) = query_state("vucc", "");
    let find = RwSignal::new(String::new());
    let was_mode = RwSignal::new(String::new());
    let via = RwSignal::new(
        local_get(VIA_KEY)
            .filter(|v| ["lotw", "qrz", "both"].contains(&v.as_str()))
            .unwrap_or_else(|| "lotw".into()),
    );
    let pick_via = Callback::new(move |v: String| {
        local_set(VIA_KEY, &v);
        via.set(v);
    });
    let miss = use_load(move || {
        let s = station.get();
        async move { aw_api::missing(&s).await }
    });
    let awl = use_load(move || {
        let (s, v) = (station.get(), via.get());
        async move { api::awards_full(&s, &v).await }
    });
    let name_of = move |id: &str| {
        a.stations
            .get()
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let stations_opts = move || {
        a.stations.get().into_iter().map(|s| view! { <option value=s.id.clone() selected=move || station.get() == s.id>{format!("{} · {}", s.name, s.grid)}</option> }).collect_view()
    };
    let live_name = move || {
        live_station(&a.stations.get(), &local_today())
            .map(|l| format!(" ({})", l.name))
            .unwrap_or_default()
    };
    let states: Vec<String> = STATES.split(' ').map(String::from).collect();
    view! {
        <style>".aw-t th { text-align: right; padding: 6px 10px; } .aw-t td { text-align: right; padding: 6px 10px; }
            .aw-t th:first-child, .aw-t td:first-child { text-align: left; }
            .aw-states { display: grid; grid-template-columns: repeat(10, minmax(0, 1fr)); gap: 6px; }
            @media (max-width: 560px) { .aw-states { grid-template-columns: repeat(6, minmax(0, 1fr)); } }
            .aw-cell { height: 34px; min-width: 0; padding: 0; border-radius: 7px; font-size: 12px; font-weight: 600; box-sizing: border-box; cursor: pointer; }
            .aw-cell[aria-pressed=true] { outline: 2px solid var(--ink); outline-offset: 1px; }
            .aw-link { border: 0; background: none; padding: 0; font: inherit; font-weight: 500; color: var(--accent-ink); cursor: pointer; text-align: left; }
            .aw-tiles { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; }
            @media (max-width: 1100px) { .aw-tiles { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
            @media (max-width: 560px) { .aw-tiles { grid-template-columns: minmax(0, 1fr); } }"</style>
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Awards"</h1>
            <label class="ss-btn" style="padding-right: 6px">
                <span style="color: var(--muted)">"Counting from"</span>
                <select aria-label="Station" on:change=move |e| set_station.run(value_of(&e)) style="border: 0; background: transparent; font: inherit; font-size: 13px; font-weight: 500; color: var(--ink); cursor: pointer; padding: 0; max-width: 240px">
                    <option value="" selected=move || station.get().is_empty()>"Live station"{live_name}</option>
                    {stations_opts}
                </select>
            </label>
            <span style="display: flex; align-items: center; gap: 8px; font-size: 13px; color: var(--muted)" title="Whose confirmations count. Either: one from LoTW or QRZ is enough.">"Confirmed by "<Seg label="Confirmed by" value=via options=pairs(&[("lotw", "LoTW"), ("qrz", "QRZ"), ("both", "Either")]) on_change=pick_via /></span>
            <div style="flex: 1"></div>
            {move || awl.state.get().data.map(|d| view! { <span style="font-size: 13px; color: var(--muted)">{n(d.totals.qsos)}" contacts · "{n(d.totals.confirmed)}" confirmed · "{plural_n(d.totals.bands, "band")}" · "{plural_n(d.totals.modes, "mode")}</span> })}
        </header>
        {move || {
            let st = awl.state.get();
            let Some(d) = st.data else {
                return view! { <section class="ss-panel">{match st.error { Some(e) => view! { <Failed error=e retry=awl.reloader() /> }.into_any(), None => view! { <Loading /> }.into_any() }}</section> }.into_any();
            };
            let dx = d.dxcc.clone();
            let v = via.get();
            let enough = if v == "lotw" { "Enough LoTW confirmations to apply" } else { "The ARRL awards and WAZ take LoTW confirmations, not QRZ ones: switch to LoTW to see what you can apply with" };
            let next_dx = if dx.confirmed < 100 { format!("{} more confirmed for the DXCC award", 100 - dx.confirmed) } else if dx.confirmed >= DXCC_CURRENT { "Every current entity confirmed".to_string() } else { format!("{} more confirmed for the {} endorsement", next_endorsement(dx.confirmed) - dx.confirmed, next_endorsement(dx.confirmed)) };
            let dx_waiting = dx.worked - dx.confirmed;
            let scope_line = |s: Option<&api::AwardScope>| s.map(|sc| format!("{}: {}", sc.rule, sc.stations.iter().map(|i| name_of(i)).collect::<Vec<_>>().join(", ")));
            let derived: BTreeSet<String> = d.was.states.iter().filter(|s| s.derived == Some(true)).map(|s| s.state.clone()).collect();
            let combos = d.was.combos.clone().unwrap_or_default();
            let mut was_bands: Vec<String> = combos.keys().filter_map(|k| k.split('|').next().map(String::from)).collect::<BTreeSet<_>>().into_iter().collect();
            was_bands.sort_by_key(|b| band_idx(b));
            let was_modes: Vec<String> = combos.keys().filter_map(|k| k.split('|').nth(1).map(String::from)).collect::<BTreeSet<_>>().into_iter().collect();
            let (wb, wm) = (was_band.get(), was_mode.get());
            let was_list: Vec<api::StateRow> = if wb.is_empty() && wm.is_empty() { d.was.states.clone() } else {
                combos.iter().filter(|(k, _)| { let mut p = k.split('|'); let (b, m) = (p.next().unwrap_or(""), p.next().unwrap_or("")); (wb.is_empty() || b == wb) && (if wm.is_empty() { m != "FT8" } else { m == wm }) }).flat_map(|(_, v)| v.clone()).collect()
            };
            let conf: BTreeSet<String> = was_list.iter().filter(|s| s.confirmed).map(|s| s.state.clone()).collect();
            let worked: BTreeSet<String> = was_list.iter().map(|s| s.state.clone()).collect();
            let was_conf = states.iter().filter(|s| conf.contains(*s)).count() as i64;
            let was_worked = states.iter().filter(|s| worked.contains(*s)).count() as i64;
            let needed: Vec<String> = states.iter().filter(|s| !worked.contains(*s)).cloned().collect();
            let waiting: Vec<String> = states.iter().filter(|s| worked.contains(*s) && !conf.contains(*s)).cloned().collect();
            let mut band_rows: Vec<(String, api::WorkedConf)> = dx.by_band.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            band_rows.sort_by_key(|(b, _)| band_idx(b));
            let missing = dx_show.get() == "missing";
            let q = find.get().trim().to_lowercase();
            let has = |t: &str| t.to_lowercase().contains(&q);
            let show = dx_show.get();
            let mut entities: Vec<api::Entity> = dx.entities.iter().filter(|e| (match show.as_str() { "waiting" => !e.confirmed, "confirmed" => e.confirmed, _ => true }) && has(&format!("{} {}", e.country, e.dxcc))).cloned().collect();
            entities.sort_by(|a, b| (if a.country.is_empty() { "~".to_string() } else { a.country.clone() }).to_lowercase().cmp(&(if b.country.is_empty() { "~".to_string() } else { b.country.clone() }).to_lowercase()));
            let miss_list: Vec<aw_api::MissingEntity> = miss.state.get().data.map(|m| m.entities.into_iter().filter(|e| has(&format!("{} {}", e.country, e.prefix))).collect()).unwrap_or_default();
            let mut state_band: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
            for (k, list) in &combos {
                let mut p = k.split('|'); let (b, m) = (p.next().unwrap_or("").to_string(), p.next().unwrap_or(""));
                if m == "FT8" { continue; }
                let x = state_band.entry(b).or_default();
                for s in list { if STATES.split(' ').any(|t| t == s.state) { x.0.insert(s.state.clone()); if s.confirmed { x.1.insert(s.state.clone()); } } }
            }
            // VUCC: the band with the most grids (6m when nothing above it has a grid yet).
            let mut vb: Vec<(&String, &api::Vucc)> = d.vucc.iter().collect();
            vb.sort_by(|(a, x), (b, y)| y.worked.cmp(&x.worked).then(band_idx(a).cmp(&band_idx(b))));
            let vp = vucc_pick.get();
            let vucc: (String, api::Vucc) = if let Some(x) = d.vucc.get(&vp) { (vp.clone(), x.clone()) } else if let Some((b, x)) = vb.first() { ((*b).clone(), (*x).clone()) } else { ("6M".into(), api::Vucc { goal: 100, ..Default::default() }) };
            let vucc_waiting = vucc.1.grids.iter().filter(|g| !g.confirmed).count();
            let z_conf: BTreeSet<i64> = d.waz.zones.iter().filter(|z| z.confirmed).map(|z| z.zone).collect();
            let z_worked: BTreeSet<i64> = d.waz.zones.iter().map(|z| z.zone).collect();
            let z_needed: Vec<String> = (1..=40).filter(|z| !z_worked.contains(z)).map(|z| z.to_string()).collect();
            let z_waiting: Vec<String> = z_worked.iter().filter(|z| !z_conf.contains(z)).map(|z| z.to_string()).collect();
            let pk = pick.get();
            let mut pp = pk.splitn(3, ':');
            let (pkind, pkey, pband) = (pp.next().unwrap_or("").to_string(), pp.next().unwrap_or("").to_string(), pp.next().unwrap_or("").to_string());
            let open = !pkey.is_empty() && ["dxcc", "state", "zone", "grid"].contains(&pkind.as_str());
            let open_name = if !open { String::new() } else if pkind == "dxcc" { dx.entities.iter().find(|e| e.dxcc == pkey).map(|e| e.country.clone()).filter(|c| !c.is_empty()).or_else(|| miss.state.get().data.and_then(|m| m.entities.iter().find(|e| e.dxcc == pkey).map(|e| e.country.clone()))).unwrap_or_else(|| format!("DXCC {pkey}")) } else if pkind == "zone" { format!("Zone {pkey}") } else { pkey.clone() };
            let open_band = if !open { String::new() } else if pkind == "grid" { pband.clone() } else if pkind == "state" { wb.clone() } else { String::new() };
            let state_style = |s: &str| if conf.contains(s) { "background: var(--accent-ink); color: var(--surface); border: 1.5px solid var(--accent-ink)" } else if worked.contains(s) { "background: var(--worked); color: var(--worked-ink); border: 1.5px solid var(--worked)" } else { "background: var(--surface); color: var(--ink-2); border: 1.5px solid var(--line-strong)" };
            let station_v = station.get();
            let dx_tag = if dx.confirmed >= 100 { chip_goal(true, &v, enough, String::new(), "") } else { view! { <span class="ss-tag ss-info">"In progress"</span> }.into_any() };
            let was_next = if !needed.is_empty() { format!("{} still needed{}", list_of(&needed, 6), if waiting.is_empty() { String::new() } else { format!(". {} waiting for a confirmation", waiting.len()) }) } else if !waiting.is_empty() { format!("{} worked, waiting for a confirmation", waiting.join(", ")) } else { "All 50 states confirmed".into() };
            let vucc_next = if vucc.1.worked == 0 { format!("No grids logged on {} yet", band(&vucc.0)) } else if vucc_waiting > 0 { format!("{vucc_waiting} {} waiting for a confirmation", if vucc_waiting == 1 { "grid" } else { "grids" }) } else { "Every worked grid confirmed".into() };
            let waz_next = if !z_needed.is_empty() { if z_needed.len() == 40 { "No zones worked yet".to_string() } else { format!("Zones {} never worked{}", list_of(&z_needed, 6), if z_waiting.is_empty() { String::new() } else { format!(". {} waiting for a confirmation", n(z_waiting.len() as i64)) }) } } else if !z_waiting.is_empty() { format!("Zones {} waiting for a confirmation", list_of(&z_waiting, 6)) } else { "All 40 zones confirmed".into() };
            let all_bands: Vec<String> = { let mut s: BTreeSet<String> = band_rows.iter().map(|(b, _)| b.to_uppercase()).collect(); for k in state_band.keys() { s.insert(k.clone()); } let mut v: Vec<String> = s.into_iter().collect(); v.sort_by_key(|b| band_idx(b)); v };
            let (vband, vworked_total) = (vucc.0.clone(), vucc.1.clone());
            let vucc_bands: Vec<String> = { let mut k: Vec<String> = d.vucc.keys().cloned().collect(); k.sort_by_key(|b| band_idx(b)); k };
            let vopts: Vec<(String, String)> = vucc_bands.iter().map(|b| (b.clone(), band(b))).collect();
            let wbopts = was_bands.clone(); let wmopts = was_modes.clone();
            let miss_state = miss.state.get();
            let dxn = if missing { miss_list.len() } else { entities.len() };
            view! {
                <div class="aw-tiles">
                    <Tile name="DXCC mixed".to_string() conf=dx.confirmed worked=dx.worked goal=DXCC_CURRENT tag=dx_tag next=format!("{next_dx}{}", if dx_waiting > 0 { format!(". {} worked and waiting for a confirmation", n(dx_waiting)) } else { String::new() }) scope=scope_line(d.scope.as_ref().map(|s| &s.dxcc)).unwrap_or_default() />
                    <Tile name="Worked All States".to_string() conf=was_conf worked=was_worked goal=50 tag=chip_goal(was_conf >= 50, &v, enough, format!("{} to go", 50 - was_conf), "ss-tag ss-warn") next=was_next scope=scope_line(d.scope.as_ref().map(|s| &s.was)).unwrap_or_default() />
                    <Tile name=format!("VUCC · {}", band(&vucc.0).to_uppercase()) conf=vucc.1.confirmed worked=vucc.1.worked goal=vucc.1.goal tag=chip_goal(vucc.1.confirmed >= vucc.1.goal, &v, enough, format!("{} to go", vucc.1.goal - vucc.1.confirmed), "ss-tag ss-info") next=vucc_next scope=scope_line(d.scope.as_ref().map(|s| &s.vucc)).unwrap_or_default() />
                    <Tile name="WAZ".to_string() conf=z_conf.len() as i64 worked=z_worked.len() as i64 goal=40 tag=chip_goal(z_conf.len() >= 40, &v, enough, format!("{} to go", 40 - z_conf.len()), "ss-tag ss-warn") next=waz_next scope=scope_line(d.scope.as_ref().map(|s| &s.waz)).unwrap_or_default() />
                </div>
                {(v != "lotw").then(|| view! { <div style="font-size: 13px; color: var(--muted)">{if v == "both" { "Counting a contact confirmed by LoTW or QRZ." } else { "Counting only contacts confirmed on QRZ." }}" DXCC, WAS, VUCC and WAZ applications take LoTW confirmations, not QRZ ones. QRZ confirmations count for QRZ's own awards."</div> })}
                {if open { view! { <AwardDetail kind=pkind.clone() k=pkey.clone() name=open_name.clone() band_s=open_band.clone() station=station_v.clone() via=v.clone() station_name=name_of(d.station.as_deref().filter(|s| !s.is_empty()).unwrap_or(&station_v)) close=Callback::new(move |_| set_pick.run(String::new())) /> }.into_any() }
                  else { view! { <div style="font-size: 13px; color: var(--muted)">"Tap a state, entity, zone or grid to see who is on the air for it now and the contacts behind it."</div> }.into_any() }}
                <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
                    <div style="flex: 1 1 520px; min-width: 0; display: flex; flex-direction: column; gap: 16px">
                        <section class="ss-panel" aria-label="Worked All States" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                            <div style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
                                <h2>"Worked All States"</h2>
                                <select class="ss-input" aria-label="WAS band" style="width: auto" on:change=move |e| set_was_band.run(value_of(&e))><option value="" selected=wb.is_empty()>"All bands"</option>{wbopts.iter().map(|b| { let sel = *b == wb; view! { <option value=b.clone() selected=sel>{b.to_lowercase()}</option> } }).collect_view()}</select>
                                <select class="ss-input" aria-label="WAS mode" style="width: auto" on:change=move |e| was_mode.set(value_of(&e))><option value="" selected=wm.is_empty()>"All modes"</option>{wmopts.iter().map(|m| { let sel = *m == wm; let label = if m == "DATA" { "Digital".to_string() } else if m == "PHONE" { "Phone".into() } else { m.clone() }; view! { <option value=m.clone() selected=sel>{label}</option> } }).collect_view()}</select>
                                <div style="flex: 1"></div>
                                {legend("var(--accent-ink)", "Confirmed", "")}{legend("var(--worked)", "Worked", "")}{legend("transparent", "Needed", "1.5px solid var(--line-strong)")}
                            </div>
                            <div class="aw-states">
                                {states.iter().map(|s| { let s = s.clone(); let title = format!("{s}: {}", if conf.contains(&s) { "confirmed" } else if worked.contains(&s) { if derived.contains(&s) { "worked; the state comes from the callsign lookup, not the QSO" } else { "worked, not confirmed" } } else { "needed" }); let pressed = pk == format!("state:{s}"); let st = state_style(&s); let key = format!("state:{s}");
                                    view! { <button type="button" class="m aw-cell" aria-pressed=pressed.to_string() title=title style=st on:click=move |_| set_pick.run(key.clone())>{s.clone()}</button> } }).collect_view()}
                            </div>
                            <div style="font-size: 13px; color: var(--ink-2)">
                                {(!derived.is_empty()).then(|| view! { <span style="color: var(--muted)">{derived.iter().cloned().collect::<Vec<_>>().join(", ")}": the state comes from the callsign lookup, so it counts as worked only."</span> })}
                                {d.busted.filter(|b| *b > 0).map(|b| view! { <span style="color: var(--muted)">" "{plural_n(b, "busted call")}" left out."</span> })}
                            </div>
                        </section>
                        <section class="ss-panel" aria-label="DXCC entities" style="overflow: hidden">
                            <div style="display: flex; align-items: center; gap: 8px; padding: 14px 16px 8px; flex-wrap: wrap">
                                <h2>"DXCC entities"</h2>
                                <Seg label="DXCC status" value=Signal::derive(move || { let s = dx_show.get(); if ["worked", "waiting", "confirmed", "missing"].contains(&s.as_str()) { s } else { "worked".into() } }) options=pairs(&[("worked", "Worked"), ("waiting", "Not confirmed"), ("confirmed", "Confirmed"), ("missing", "Missing")]) on_change=set_dx_show />
                                <input class="ss-input" aria-label="Find an entity" placeholder="Find" prop:value=move || find.get() on:input=move |e| find.set(value_of(&e)) style="width: 120px; height: 30px" />
                                <div style="flex: 1"></div>
                                <span style="font-size: 12px; color: var(--muted)">{n(dxn as i64)}" "{if dxn == 1 { "entity" } else { "entities" }}</span>
                            </div>
                            {if missing {
                                if let (None, Some(e)) = (&miss_state.data, miss_state.error.clone()) { view! { <Failed error=e retry=miss.reloader() /> }.into_any() }
                                else if miss_state.data.is_none() { view! { <Loading /> }.into_any() }
                                else if miss_list.is_empty() { view! { <div class="ss-empty">{if !q.is_empty() { "No missing entity matches." } else { "Every current entity is worked." }}</div> }.into_any() }
                                else { view! { <div style="max-height: 420px; overflow-y: auto; overflow-x: auto"><table class="ss-table">
                                    <thead><tr><th>"Entity"</th><th>"Prefix"</th>{(!narrow.get()).then(|| view! { <th>"Continent"</th> })}<th>"Zone"</th></tr></thead>
                                    <tbody>{miss_list.iter().map(|e| { let key = format!("dxcc:{}", e.dxcc); view! { <tr><td style="white-space: normal"><button type="button" class="aw-link" on:click=move |_| set_pick.run(key.clone())>{e.country.clone()}</button></td><td class="m">{e.prefix.clone()}</td>{(!narrow.get()).then(|| view! { <td>{e.cont.clone()}</td> })}<td class="m">{e.cqz}</td></tr> } }).collect_view()}</tbody>
                                </table></div> }.into_any() }
                            } else if entities.is_empty() { view! { <div class="ss-empty">{if !q.is_empty() { "No entity matches." } else if show == "waiting" { "Every worked entity is confirmed." } else { "No entities for this station yet." }}</div> }.into_any() }
                            else { view! { <div style="max-height: 420px; overflow-y: auto; overflow-x: auto">
                                <table class="ss-table"><thead><tr><th>"Entity"</th><th>"Bands"</th><th>"Status"</th></tr></thead>
                                <tbody>{entities.iter().map(|e| {
                                    let cb = e.confirmed_bands.clone();
                                    let mut bs = e.bands.clone(); bs.sort_by_key(|b| band_idx(b));
                                    let key = format!("dxcc:{}", e.dxcc);
                                    view! { <tr>
                                        <td style="white-space: normal"><button type="button" class="aw-link" on:click=move |_| set_pick.run(key.clone())>{if e.country.is_empty() { format!("DXCC {}", e.dxcc) } else { e.country.clone() }}</button></td>
                                        <td style=format!("white-space: normal; min-width: {}px", if narrow.get() { 90 } else { 160 })>{bs.iter().enumerate().map(|(i, b)| { let c = cb.contains(b); view! { <span title=if c { "Confirmed" } else { "Worked, not confirmed" } style=format!("color: {}", if c { "var(--ink)" } else { "var(--warn-ink)" })>{if i > 0 { ", " } else { "" }}{band(b)}</span> } }).collect_view()}</td>
                                        <td style=format!("white-space: {}", if narrow.get() { "normal" } else { "nowrap" })><span class=if e.confirmed { "ss-tag ss-good" } else { "ss-tag ss-warn" }>{if e.confirmed { "Confirmed" } else { "Not confirmed" }}</span>
                                            {(!e.confirmed && e.from_call == Some(true)).then(|| view! { <span class="ss-tag" style="margin: 2px 0" title="No QSO with this entity carries a DXCC field: it comes from the callsign prefix. Check the QSO.">"From the call"</span> })}</td>
                                    </tr> } }).collect_view()}</tbody></table>
                                <div style="font-size: 12px; color: var(--muted); padding: 8px 16px">"Bands in "<span style="color: var(--warn-ink)">"brown"</span>" are worked, not confirmed."</div>
                            </div> }.into_any() }}
                        </section>
                    </div>
                    <div style="flex: 0 1 420px; min-width: min(320px, 100%); display: flex; flex-direction: column; gap: 16px">
                        <section class="ss-panel" aria-label="By band" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 8px">
                            <h2>"By band"</h2>
                            {if band_rows.is_empty() { view! { <div style="font-size: 13px; color: var(--muted)">"Nothing counted yet."</div> }.into_any() } else { view! {
                                <table class="ss-table aw-t"><thead><tr><th></th><th colspan="2" style="text-align: center">"DXCC"</th><th colspan="2" style="text-align: center">"States"</th></tr>
                                    <tr><th>"Band"</th><th>"Worked"</th><th>"Conf."</th><th>"Worked"</th><th>"Conf."</th></tr></thead>
                                <tbody>{all_bands.iter().map(|b| { let c = band_rows.iter().find(|(x, _)| x.to_uppercase() == *b).map(|x| x.1.clone()).unwrap_or_default(); let st = state_band.get(b);
                                    view! { <tr><td style="font-weight: 500; white-space: nowrap">{band(b)}</td><td class="m">{c.worked}</td><td class="m" style="font-weight: 600">{c.confirmed}</td><td class="m">{st.map_or(0, |s| s.0.len())}</td><td class="m" style="font-weight: 600">{st.map_or(0, |s| s.1.len())}</td></tr> } }).collect_view()}</tbody></table> }.into_any() }}
                        </section>
                        <section class="ss-panel" aria-label="CQ zones" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
                            <h2>"CQ zones"</h2>
                            <div style="display: grid; grid-template-columns: repeat(8, minmax(0, 1fr)); gap: 5px">
                                {(1..=40i64).map(|z| { let st = if z_conf.contains(&z) { "background: var(--accent-ink); color: var(--surface); border: 1.5px solid var(--accent-ink)" } else if z_worked.contains(&z) { "background: var(--worked); color: var(--worked-ink); border: 1.5px solid var(--worked)" } else { "background: var(--surface); color: var(--ink-2); border: 1.5px solid var(--line-strong)" }; let key = format!("zone:{z}");
                                    view! { <button type="button" class="m aw-cell" aria-pressed=(pk == key).to_string() title=format!("Zone {z}: {}", if z_conf.contains(&z) { "confirmed" } else if z_worked.contains(&z) { "worked, not confirmed" } else { "needed" }) style=st on:click=move |_| set_pick.run(key.clone())>{z}</button> } }).collect_view()}
                            </div>
                        </section>
                        <section class="ss-panel" aria-label="Grids" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
                            <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap"><h2>"Grids"</h2>
                                {(d.vucc.len() > 1).then(|| view! { <Seg label="VUCC band" value=vband.clone() options=vopts.clone() on_change=set_vucc_pick /> })}</div>
                            {if vworked_total.grids.is_empty() { view! { <div style="font-size: 13px; color: var(--muted)">"No grids logged on 6m or up yet."</div> }.into_any() } else { view! {
                                <div style="display: flex; flex-wrap: wrap; gap: 5px; max-height: 190px; overflow-y: auto; padding: 2px">
                                    {vworked_total.grids.iter().map(|g| { let key = format!("grid:{}:{}", g.grid, vband); let st = if g.confirmed { "background: var(--accent-ink); color: var(--surface); border: 0" } else { "background: var(--worked); color: var(--worked-ink); border: 0" };
                                        view! { <button type="button" class="m aw-cell" aria-pressed=(pk == key).to_string() title=if g.confirmed { "Confirmed" } else { "Worked, not confirmed" } style=format!("width: 54px; height: 30px; {st}") on:click=move |_| set_pick.run(key.clone())>{g.grid.clone()}</button> } }).collect_view()}
                                </div> }.into_any() }}
                        </section>
                    </div>
                </div>
            }.into_any()
        }}
    }
}
