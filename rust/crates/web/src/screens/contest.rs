//! Contest: the calendar (/api/contests, WA7BNM feed) and contest logging (/api/contest: sessions, dupes, score, band
//! map, Cabrillo). F-keys key CW through the active rig over rigctld (web/src/screens/Contest.tsx).
use crate::{
    api::{
        self,
        contest::{self, *},
        models::Contest as Item,
        rigs,
    },
    bandplan::{BANDS, band_target, sideband},
    components::{calllink::CallLink, icon::Icon},
    router::{go, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::{cell::Cell, collections::BTreeMap, rc::Rc};

type M = BTreeMap<String, String>;
const LOCAL_FMT: &str =
    r#"{"weekday":"short","month":"short","day":"numeric","hour":"numeric","minute":"2-digit"}"#;
const LOCAL_TIME: &str = r#"{"hour":"numeric","minute":"2-digit"}"#;
const UTC_DAY: &str = r#"{"month":"short","day":"numeric","timeZone":"UTC"}"#;
const UTC_STAMP: &str = r#"{"weekday":"short","month":"short","day":"numeric","timeZone":"UTC"}"#;
fn parse(iso: &str) -> f64 {
    js_sys::Date::parse(iso)
}
fn z(ms: f64) -> String {
    let d = js_sys::Date::new(&ms.into());
    format!("{:02}{:02}Z", d.get_utc_hours(), d.get_utc_minutes())
}
fn same_day(a: f64, b: f64) -> bool {
    js_sys::Date::new(&a.into()).to_date_string() == js_sys::Date::new(&b.into()).to_date_string()
}
/// The browser's zone as a short label (CST, GMT+1), so local times never pass for UTC.
fn zone_label(ms: f64) -> String {
    let s = intl(ms, "", r#"{"timeZoneName":"short"}"#);
    s.rsplit(", ")
        .next()
        .map(|x| x.rsplit(' ').next().unwrap_or(x).to_string())
        .unwrap_or_default()
}
fn iso_of(ms: f64) -> String {
    String::from(js_sys::Date::new(&ms.into()).to_iso_string())
}
fn span(c: &Item) -> (String, String) {
    let Some(start) = c.start.as_deref().filter(|s| !s.is_empty()) else {
        return (String::new(), c.when.clone());
    };
    let s = parse(start);
    let e = c.end.as_deref().filter(|x| !x.is_empty()).map(parse);
    let local = format!(
        "{} {}",
        match e {
            Some(e) => format!(
                "{} to {}",
                intl(s, "", LOCAL_FMT),
                if same_day(s, e) {
                    intl(e, "", LOCAL_TIME)
                } else {
                    intl(e, "", LOCAL_FMT)
                }
            ),
            None => intl(s, "", LOCAL_FMT),
        },
        zone_label(s)
    );
    let utc = format!(
        "{}{}, {}{}",
        z(s),
        e.map(|e| format!("–{}", z(e))).unwrap_or_default(),
        intl(s, "en-US", UTC_DAY),
        match e {
            Some(e) if iso_of(e)[..10] != iso_of(s)[..10] =>
                format!(" to {}", intl(e, "en-US", UTC_DAY)),
            _ => String::new(),
        }
    );
    (local, utc)
}
fn left(end: Option<&str>, now: f64) -> String {
    let Some(end) = end else { return String::new() };
    let m = ((parse(end) - now) / 60000.0).round().max(0.0) as i64;
    if m >= 60 {
        format!("{} h {} m left", m / 60, m % 60)
    } else {
        format!("{m} m left")
    }
}
fn until(start: &str, now: f64) -> String {
    let m = ((parse(start) - now) / 60000.0).round().max(0.0) as i64;
    if m < 60 {
        format!("in {m} m")
    } else if m < 48 * 60 {
        format!("in {} h", (m as f64 / 60.0).round())
    } else {
        format!("in {} days", (m as f64 / 1440.0).round())
    }
}
fn hhmm_z(iso: &str) -> String {
    iso.chars().skip(11).take(5).collect()
}
fn stamp_z(iso: &str) -> String {
    format!(
        "{} {} UTC",
        intl(parse(iso), "en-US", UTC_STAMP),
        hhmm_z(iso)
    )
}

/// Open this contest's log, or the form for a new one filled in from its title.
#[component]
fn StartLog(title: String) -> impl IntoView {
    let t = title.clone();
    view! { <button type="button" class="ss-btn" style="height: 28px; font-size: 12px; padding: 0 9px" aria-label=format!("Log {title}") on:click=move |_| {
        go(&format!("/contest?start={}", enc(&t)));
        after(50, || { if let Some(e) = doc().get_element_by_id("contest-log") { let o = web_sys::ScrollIntoViewOptions::new(); o.set_behavior(web_sys::ScrollBehavior::Smooth); o.set_block(web_sys::ScrollLogicalPosition::Start); e.scroll_into_view_with_scroll_into_view_options(&o); } });
    }>"Log it"</button> }
}

fn contest_row(c: Item, now: f64, live: bool) -> impl IntoView {
    let (local, utc) = span(&c);
    let chip: AnyView = if live {
        view! { <span class="ss-tag ss-good">{let l = left(c.end.as_deref(), now); if l.is_empty() { "On now".to_string() } else { l }}</span> }.into_any()
    } else if let Some(s) = c.start.as_deref().filter(|s| !s.is_empty()) {
        view! { <span class="ss-tag">{until(s, now)}</span> }.into_any()
    } else {
        ().into_any()
    };
    view! {
    <li style="display: flex; align-items: flex-start; gap: 10px; padding: 9px 0; border-top: 1px solid var(--line)">
        <div style="flex: 1; min-width: 0">
            <a href=c.link.clone() target="_blank" rel="noopener noreferrer" style="font-size: 13px; font-weight: 600; text-decoration: none; display: inline-flex; align-items: center; gap: 5px">{c.title.clone()}<Icon name="external" size=12 width=2.0 /></a>
            <div style="font-size: 12px; color: var(--muted); margin-top: 2px">
                {(!local.is_empty()).then(|| view! { <span>{local.clone()}</span><span aria-hidden="true">" · "</span> })}<span class="m" style="white-space: nowrap">{utc}</span></div>
        </div>
        {chip}<StartLog title=c.title.clone() />
    </li> }
}

#[component]
fn Calendar() -> impl IntoView {
    let cal = use_load(|| api::contests());
    let now = RwSignal::new(now_ms());
    every(60_000, move || now.set(now_ms()));
    let major = RwSignal::new(true);
    let narrow = use_narrow();
    view! {
    <section class="ss-panel" aria-label="Contest calendar" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px">
        <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
            <h2>"Contest calendar"</h2>
            <Seg label="Contests" value=Signal::derive(move || if major.get() { "Major".to_string() } else { "All".into() }) options=opts(&["Major", "All"]) on_change=Callback::new(move |v: String| major.set(v == "Major")) />
            {move || { let d = cal.state.get().data.unwrap_or_default(); let hidden = if major.get() { d.iter().filter(|c| !c.major).count() } else { 0 }; (hidden > 0).then(|| view! { <span style="font-size: 12px; color: var(--muted)">{hidden}" smaller "{if hidden == 1 { "contest" } else { "contests" }}" hidden"</span> }) }}
            <div style="flex: 1"></div>
            <span style="font-size: 12px; color: var(--muted)">"Next 8 days from the "<a href="https://www.contestcalendar.com/" target="_blank" rel="noopener noreferrer">"WA7BNM Contest Calendar"</a></span>
        </div>
        {move || { let st = cal.state.get();
            if let Some(e) = st.error.clone().filter(|_| st.data.is_none()) { return view! { <Failed error=format!("contest calendar unavailable ({e})") retry=cal.reloader() /> }.into_any(); }
            let Some(data) = st.data else { return view! { <Loading what="Loading the contest calendar" /> }.into_any() };
            let nw = now.get();
            let all: Vec<Item> = data.into_iter().filter(|c| !major.get() || c.major).collect();
            let on_now: Vec<Item> = all.iter().filter(|c| c.start.is_some() && c.end.is_some() && parse(c.start.as_deref().unwrap()) <= nw && nw < parse(c.end.as_deref().unwrap())).cloned().collect();
            let mut next: Vec<Item> = all.iter().filter(|c| c.start.as_deref().map_or(true, |s| s.is_empty() || parse(s) > nw)).cloned().collect();
            next.sort_by(|a, b| { let k = |c: &Item| c.start.as_deref().filter(|s| !s.is_empty()).map(parse).unwrap_or(f64::INFINITY); k(a).partial_cmp(&k(b)).unwrap_or(std::cmp::Ordering::Equal) });
            let (n_on, n_next) = (on_now.len(), next.len());
            view! { <div style="display: flex; gap: 24px; flex-wrap: wrap; align-items: flex-start">
                <div style="flex: 1 1 300px; min-width: 0">
                    <div style="display: flex; align-items: center; gap: 8px; margin-bottom: 2px"><span class="ss-label">"On now"</span><span class="ss-tag ss-good" style="height: 18px; font-size: 11px">{n_on}</span></div>
                    {if on_now.is_empty() { view! { <div style="font-size: 13px; color: var(--muted); padding: 9px 0; border-top: 1px solid var(--line)">"Nothing running right now."</div> }.into_any() } else { view! { <ul style="list-style: none; margin: 0; padding: 0">{on_now.into_iter().map(|c| contest_row(c, nw, true)).collect_view()}</ul> }.into_any() }}
                </div>
                <div style="flex: 2 1 420px; min-width: 0">
                    <div style="display: flex; align-items: center; gap: 8px; margin-bottom: 2px"><span class="ss-label">"Coming up"</span><span class="ss-tag" style="height: 18px; font-size: 11px">{n_next}</span></div>
                    {if next.is_empty() { view! { <div style="font-size: 13px; color: var(--muted); padding: 9px 0; border-top: 1px solid var(--line)">"No contests listed for the next few days."</div> }.into_any() } else { view! { <ul style=format!("list-style: none; margin: 0; padding: 0;{}", if narrow.get() { "" } else { " max-height: 340px; overflow-y: auto" })>{next.into_iter().map(|c| contest_row(c, nw, false)).collect_view()}</ul> }.into_any() }}
                </div></div> }.into_any()
        }}
    </section> }
}

fn band_of_khz(khz: f64) -> Option<&'static str> {
    BANDS
        .iter()
        .find(|b| khz / 1000.0 >= b.lo && khz / 1000.0 <= b.hi)
        .map(|b| b.adif)
}
const DIGITAL: [&str; 6] = ["RTTY", "FT8", "FT4", "PSK31", "JS8", "MFSK"];
/// The radio's mode as a logged one; 'DATA' when it is on a data mode, which could be any of several.
fn ham_mode(m: Option<&str>) -> String {
    match m {
        None | Some("") => "CW".into(),
        Some(m) if m.starts_with("CW") => "CW".into(),
        Some(m) if m.starts_with("RTTY") => "RTTY".into(),
        Some(m) if m.starts_with("PKT") => "DATA".into(),
        Some(m) if m.starts_with("AM") => "AM".into(),
        Some(m) if m.contains("FM") => "FM".into(),
        Some(m) => m.to_string(),
    }
}
fn is_phone(m: &str) -> bool {
    ["USB", "LSB", "SSB", "FM", "AM"].contains(&m)
}
fn rst_of(m: &str) -> &'static str {
    if is_phone(m) { "59" } else { "599" }
}
fn exch(d: &ContestDef, x: &M, side: &str) -> String {
    (if side == "sent" { &d.sent } else { &d.rcvd })
        .iter()
        .filter_map(|f| x.get(&f.key).filter(|v| !v.is_empty()).cloned())
        .collect::<Vec<_>>()
        .join(" ")
}
/// CW messages for the F-keys. {MY} own call, {CALL} the call in the entry, {EXCH} the sent exchange.
const KEYS: [(&str, &str, &str); 8] = [
    ("F1", "CQ", "CQ TEST {MY} {MY}"),
    ("F2", "Exchange", "{CALL} {EXCH}"),
    ("F3", "TU", "TU {MY}"),
    ("F4", "My call", "{MY}"),
    ("F5", "His call", "{CALL}"),
    ("F6", "Repeat", "{EXCH} {EXCH}"),
    ("F7", "AGN?", "AGN?"),
    ("F8", "QRZ?", "QRZ?"),
];

fn lbl_col(extra: &str) -> String {
    format!("display: flex; flex-direction: column; gap: 4px;{extra}")
}

#[component]
fn NewSession(
    on_made: Callback<Session>,
    #[prop(optional, into)] start_title: String,
) -> impl IntoView {
    let defs = use_load(|| contest::defs());
    let sug = use_load(|| contest::suggest());
    let def = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let sent = RwSignal::new(M::new());
    // Spots are on across the app, so a new log starts Assisted: hiding them is the operator's choice, never a surprise
    let cat = RwSignal::new(M::from([
        ("operator".into(), "SINGLE-OP".into()),
        ("power".into(), "LOW".into()),
        ("mode".into(), "MIXED".into()),
        ("assisted".into(), "ASSISTED".into()),
    ]));
    let cab_name = RwSignal::new(String::new());
    let err = RwSignal::new(String::new());
    let st = start_title.clone();
    // The contest on now picks the rules and, when its title names one (", SSB", "RTTY"), the mode
    Effect::new({
        let st = st.clone();
        move |_| {
            if let Some(first) = sug.state.get().data.and_then(|d| d.into_iter().next()) {
                if st.is_empty() && def.get_untracked().is_empty() {
                    def.set(first.def);
                    title.set(first.title);
                    if let Some(m) = first.mode {
                        cat.update(|c| {
                            c.insert("mode".into(), m);
                        });
                    }
                }
            }
        }
    });
    // A contest picked in the calendar
    if !st.is_empty() {
        title.set(st.clone());
        let st2 = st.clone();
        spawn_local(async move {
            match contest::match_title(&st2).await {
                Ok(m) => {
                    def.sset(m.def);
                    cat.supdate(|c| {
                        c.insert("mode".into(), m.mode.unwrap_or("MIXED".into()));
                    });
                }
                Err(_) => def.sset("GENERIC".into()),
            }
        });
    }
    let cal = use_load(|| api::contests());
    let begins = move || {
        let t = title.get();
        cal.state.get().data.and_then(|d| {
            d.into_iter()
                .find(|c| {
                    c.title == t
                        && c.start.is_some()
                        && c.end.as_deref().map_or(true, |e| parse(e) > now_ms())
                })
                .and_then(|c| c.start)
        })
    };
    let name_ok = move || {
        let c = cab_name.get();
        c.is_empty()
            || (c.len() <= 32
                && c.chars()
                    .all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == '-'))
    };
    let cur = move || {
        let id = {
            let d = def.get();
            if d.is_empty() {
                "GENERIC".to_string()
            } else {
                d
            }
        };
        defs.state
            .get()
            .data
            .and_then(|l| l.into_iter().find(|x| x.id == id))
    };
    let sel = move |k: &'static str, options: Vec<(&'static str, &'static str)>| {
        view! {
        <label style=lbl_col("")><span class="ss-label">{ let mut c = k.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }</span>
            <select class="ss-input" prop:value=move || cat.get().get(k).cloned().unwrap_or_default() on:change=move |e| { let v = value_of(&e); cat.update(|c| { c.insert(k.into(), v); }); }>{options.into_iter().map(|(v, l)| view! { <option value=v selected=move || cat.get().get(k).map_or(false, |x| x == v)>{l}</option> }).collect_view()}</select></label> }
    };
    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let Some(d) = cur() else { return };
        let fields: Vec<Field> = d
            .sent
            .iter()
            .filter(|f| f.kind != "rst" && f.kind != "serial")
            .cloned()
            .collect();
        let blank: Vec<String> = fields
            .iter()
            .filter(|f| {
                !f.optional
                    && sent
                        .get_untracked()
                        .get(&f.key)
                        .map_or(true, |v| v.trim().is_empty())
            })
            .map(|f| f.label.to_lowercase())
            .collect();
        if !blank.is_empty() {
            err.set(format!("Type what you send: {}.", blank.join(", ")));
            return;
        }
        if !name_ok() {
            err.set(
                "The Cabrillo contest name is letters, digits and hyphens, at most 32 characters."
                    .into(),
            );
            return;
        }
        let t = title.get_untracked();
        let mut body = json!({ "def": d.id, "title": if t.is_empty() { d.name.clone() } else { t }, "sent": sent.get_untracked(), "category": cat.get_untracked() });
        if !cab_name.get_untracked().is_empty() {
            body["cabrillo"] = json!(cab_name.get_untracked());
        }
        spawn_local(async move {
            match contest::create(&body).await {
                Ok(s) => on_made.srun(s),
                Err(x) => err.sset(x.message),
            }
        });
    };
    let st_title = start_title.clone();
    view! {
    <form class="ss-panel" aria-label="Start a contest" on:submit=submit style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
        <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap"><h2>{if st_title.is_empty() { "Log a contest".to_string() } else { format!("Log {st_title}") }}</h2>
            {let has = !st_title.is_empty(); move || (!has).then(|| sug.state.get().data.filter(|d| !d.is_empty()).map(|d| view! { <span style="font-size: 12px; color: var(--muted)">"On now or soon: "{d.iter().map(|x| if x.sessions > 1 { format!("{}, {} sessions", x.title, x.sessions) } else { x.title.clone() }).collect::<Vec<_>>().join("; ")}</span> })).flatten()}</div>
        {move || { let s = defs.state.get();
            if let Some(e) = s.error.clone().filter(|_| s.data.is_none()) { return view! { <Failed error=e retry=defs.reloader() /> }.into_any(); }
            let Some(list) = s.data else { return view! { <Loading /> }.into_any() };
            let d = cur();
            let fields: Vec<Field> = d.as_ref().map(|d| d.sent.iter().filter(|f| f.kind != "rst" && f.kind != "serial").cloned().collect()).unwrap_or_default();
            let note = d.as_ref().and_then(|d| d.note.clone().map(|n| (n, d.generic)));
            let name_ph = d.as_ref().map(|d| d.name.clone()).unwrap_or_default();
            view! {
                <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(180px,1fr)); gap: 12px">
                    <label style=lbl_col("")><span class="ss-label">"Contest rules"</span>
                        <select class="ss-input" prop:value=move || { let d = def.get(); if d.is_empty() { "GENERIC".to_string() } else { d } } on:change=move |e| { def.set(value_of(&e)); sent.set(M::new()); }>{list.iter().map(|x| view! { <option value=x.id.clone()>{x.name.clone()}</option> }).collect_view()}</select></label>
                    <label style=lbl_col("")><span class="ss-label">"Name"</span><input class="ss-input" prop:value=move || title.get() placeholder=name_ph on:input=move |e| title.set(value_of(&e)) /></label>
                    <label style=lbl_col("")><span class="ss-label">"Cabrillo contest name"</span>
                        <input class="ss-input m" prop:value=move || cab_name.get() placeholder="Automatic" aria-invalid=move || (!name_ok()).to_string() maxlength="32"
                            title="Leave it empty and the name follows the contest and the mode you work. Type the sponsor's name for a state QSO party (OH-QSO-PARTY)."
                            on:input=move |e| cab_name.set(value_of(&e).to_uppercase().split_whitespace().collect::<Vec<_>>().join("-")) /></label>
                    {fields.into_iter().map(|f| { let k = f.key.clone(); let k2 = f.key.clone(); view! { <label style=lbl_col("")><span class="ss-label">"You send: "{f.label}</span>
                        <input class="ss-input m" prop:value=move || sent.get().get(&k).cloned().unwrap_or_default() on:input=move |e| { let v = value_of(&e).to_uppercase(); sent.update(|s| { s.insert(k2.clone(), v); }); } /></label> } }).collect_view()}
                </div>
                <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(150px,1fr)); gap: 12px">
                    {sel("operator", vec![("SINGLE-OP", "Single operator"), ("MULTI-OP", "Multi operator"), ("CHECKLOG", "Check log only")])}
                    {sel("power", vec![("LOW", "Low power"), ("HIGH", "High power"), ("QRP", "QRP")])}
                    {sel("mode", vec![("MIXED", "Follow the QSOs"), ("CW", "CW"), ("PH", "Phone"), ("DG", "Digital")])}
                    {sel("assisted", vec![("ASSISTED", "Assisted"), ("NON-ASSISTED", "Not assisted")])}
                </div>
                {note.map(|(n_, generic)| if generic { view! { <div class="soft" style="font-size: 13px; padding: 8px 12px"><b>"Generic scoring. "</b>{n_}</div> }.into_any() } else { view! { <div style="font-size: 12px; color: var(--muted)">{n_}</div> }.into_any() })}
                {move || begins().filter(|b| parse(b) > now_ms()).map(|b| view! { <div class="soft" style="font-size: 13px; padding: 8px 12px">"It starts "{stamp_z(&b)}", "{until(&b, now_ms())}". You can set the log up now; a QSO before then would not count."</div> })}
                {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="status" class="ss-tag ss-bad" style="height: auto; padding: 5px 10px; white-space: normal; align-self: flex-start">{e}</div> }) }}
                <div><button class="ss-btn ss-btn-primary" type="submit">"Start logging"</button></div>
            }.into_any() }}
    </form> }
}

/// What you send, when the log was started without it: the exchange is worth nothing with a hole in it.
#[component]
fn SentForm(id: i64, session: Session, fields: Vec<Field>, done: Callback<()>) -> impl IntoView {
    let v = RwSignal::new(M::new());
    let err = RwSignal::new(String::new());
    let keys: Vec<String> = fields.iter().map(|f| f.key.clone()).collect();
    let full = move || {
        keys.iter()
            .all(|k| v.get().get(k).map_or(false, |x| !x.trim().is_empty()))
    };
    let full2 = full.clone();
    let labels = fields
        .iter()
        .map(|f| f.label.to_lowercase())
        .collect::<Vec<_>>()
        .join(", ");
    view! {
    <form class="soft" aria-label="What you send" style="font-size: 13px; padding: 10px 14px; display: flex; gap: 10px; align-items: center; flex-wrap: wrap"
        on:submit=move |e| { e.prevent_default(); if full2() { let mut s = session.sent.clone(); s.extend(v.get_untracked()); spawn_local(async move { match contest::update(id, &json!({ "sent": s })).await { Ok(_) => done.srun(()), Err(x) => err.sset(x.message) } }); } }>
        <span><b>"What do you send?"</b>" This log has no "{labels}" yet."</span>
        {fields.into_iter().map(|f| { let (k, k2) = (f.key.clone(), f.key.clone()); view! { <input class="ss-input m" aria-label=f.label.clone() placeholder=f.label.clone() prop:value=move || v.get().get(&k).cloned().unwrap_or_default() on:input=move |e| { let x = value_of(&e).to_uppercase(); v.update(|m| { m.insert(k2.clone(), x); }); } style="width: 110px" /> } }).collect_view()}
        <button class="ss-btn" disabled=move || !full()>"Save"</button>
        {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <span role="alert">{e}</span> }) }}
    </form> }
}

#[component]
fn Logger(id: i64, on_ended: Callback<()>) -> impl IntoView {
    let view_s = RwSignal::new(None::<SessionView>);
    let err = RwSignal::new(String::new());
    let reload = Callback::new(move |_: ()| {
        spawn_local(async move {
            match contest::get_session(id).await {
                Ok(v) => {
                    view_s.sset(Some(v));
                    err.sset(String::new());
                }
                Err(e) => err.sset(e.message),
            }
        });
    });
    reload.run(());
    let rs = rigs::use_rig_state("active");
    let online = move || rs.get().map_or(false, |r| r.status == "online");
    let man_band = RwSignal::new("20M".to_string());
    let man_mode = RwSignal::new("CW".to_string());
    let man_freq = RwSignal::new(String::new());
    // the hand-set band must be one this contest uses (a VHF contest starts on 6 m, not 20 m)
    Effect::new(move |_| {
        if let Some(v) = view_s.get() {
            let bs = &v.def.bands;
            if !bs.is_empty() && !bs.contains(&man_band.get()) {
                man_band.set(if bs.iter().any(|b| b == "20M") {
                    "20M".into()
                } else {
                    bs[0].clone()
                });
            }
        }
    });
    let freq = move || -> Option<f64> {
        if online() {
            rs.get()
                .and_then(|r| r.freq)
                .filter(|f| *f != 0.0)
                .map(|f| f / 1000.0)
        } else {
            man_freq.get().parse::<f64>().ok().filter(|f| *f != 0.0)
        }
    };
    let band = move || {
        freq()
            .and_then(band_of_khz)
            .map(String::from)
            .unwrap_or(man_band.get())
    };
    let data_mode = RwSignal::new(String::new());
    let digital = move || {
        view_s
            .get()
            .map(|v| {
                v.def
                    .modes
                    .into_iter()
                    .filter(|m| DIGITAL.contains(&m.as_str()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let radio_mode = move || {
        if online() {
            ham_mode(rs.get().and_then(|r| r.mode).as_deref())
        } else {
            man_mode.get()
        }
    };
    // the radio says only "data": the one digital mode the contest has, else the one picked here (never a guess)
    let mode = move || {
        let r = radio_mode();
        if r != "DATA" {
            return r;
        }
        let d = digital();
        if d.len() == 1 {
            d[0].clone()
        } else if d.contains(&data_mode.get()) {
            data_mode.get()
        } else {
            "DATA".into()
        }
    };
    Effect::new(move |_| {
        if let Some(v) = view_s.get() {
            let ms = &v.def.modes;
            if !ms.is_empty() && !ms.contains(&man_mode.get()) {
                man_mode.set(ms[0].clone());
            }
        }
    });
    let call = RwSignal::new(String::new());
    let rcvd = RwSignal::new(M::new());
    let editing = RwSignal::new(None::<ContestQso>);
    let chk = RwSignal::new(None::<Check>);
    let msg = RwSignal::new(String::new());
    let call_ref = NodeRef::<leptos::html::Input>::new();
    let c_up = move || call.get().trim().to_uppercase();
    // What the call check filled in: when the call changes, those values go (a busted call's zone must not stay)
    let prefilled = StoredValue::new(M::new());
    let drop_prefill = move |r: &mut M| {
        for (k, v) in prefilled.get_value() {
            if r.get(&k) == Some(&v) {
                r.remove(&k);
            }
        }
        prefilled.set_value(M::new());
    };
    let gen1 = Rc::new(Cell::new(0u32));
    {
        let gen1 = gen1.clone();
        Effect::new(move |_| {
            let (c, b, m, ed) = (c_up(), band(), mode(), editing.get().is_some());
            let g = gen1.get() + 1;
            gen1.set(g);
            if c.len() < 3 {
                chk.set(None);
                if !ed {
                    rcvd.update(|r| drop_prefill(r));
                }
                return;
            }
            let gen1 = gen1.clone();
            after(250, move || {
                if gen1.get() != g {
                    return;
                }
                spawn_local(async move {
                    match contest::check(id, &c, &b, &m, &M::new(), None).await {
                        Ok(ch) => {
                            if gen1.get() == g && !ed {
                                rcvd.supdate(|r| {
                                    drop_prefill(r);
                                    let mut took = M::new();
                                    for (k, v) in &ch.prefill {
                                        if r.get(k).map_or(true, |x| x.is_empty()) {
                                            r.insert(k.clone(), v.clone());
                                            took.insert(k.clone(), v.clone());
                                        }
                                    }
                                    prefilled.sset_value(took);
                                });
                            }
                        }
                        Err(_) => chk.sset(None),
                    }
                });
            });
        });
    }
    // and again with what has been typed so far: dupe, new multipliers, and anything that cannot be right
    let gen2 = Rc::new(Cell::new(0u32));
    {
        let gen2 = gen2.clone();
        Effect::new(move |_| {
            let (c, b, m, r, f) = (c_up(), band(), mode(), rcvd.get(), freq());
            let g = gen2.get() + 1;
            gen2.set(g);
            if c.len() < 3 {
                chk.set(None);
                return;
            }
            let gen2 = gen2.clone();
            after(250, move || {
                if gen2.get() != g {
                    return;
                }
                spawn_local(async move {
                    match contest::check(id, &c, &b, &m, &r, f).await {
                        Ok(ch) => {
                            if gen2.get() == g {
                                chk.sset(Some(ch));
                            }
                        }
                        Err(_) => {
                            if gen2.get() == g {
                                chk.sset(None);
                            }
                        }
                    }
                });
            });
        });
    }
    // refused once with a reason: Enter again on the same entry logs it as it is
    let asked = RwSignal::new(String::new());
    // Not assisted means no spotting help: no band map (the Spots page and the alerts follow the same setting)
    let assisted = move || {
        view_s.get().map_or(false, |v| {
            v.session
                .category
                .get("assisted")
                .map_or(false, |a| a == "ASSISTED")
        })
    };
    let bm = use_load(move || {
        let (a, b) = (assisted(), band());
        async move {
            if a {
                contest::band_map(id, &b).await
            } else {
                Ok(vec![])
            }
        }
    });
    every(30_000, move || bm.reload());
    let clear = move || {
        call.sset(String::new());
        rcvd.sset(M::new());
        prefilled.sset_value(M::new());
        editing.sset(None);
        chk.sset(None);
        if let Some(i) = call_ref.try_get().flatten() {
            let _ = i.focus();
        }
    };
    let start_title_set = move |_: ()| {};
    let _ = start_title_set;

    move || {
        let Some(v) = view_s.get() else {
            let e = err.get();
            return if !e.is_empty() {
                view! { <Failed error=e retry=reload /> }.into_any()
            } else {
                view! { <Loading what="Loading the contest log" /> }.into_any()
            };
        };
        let (s, d, stats) = (v.session.clone(), v.def.clone(), v.stats.clone());
        let rf = d.rcvd.clone();
        let md = mode();
        let sent_now = {
            let mut m = s.sent.clone();
            for f in d.sent.iter().filter(|f| f.kind == "serial") {
                m.insert(f.key.clone(), v.next_serial.to_string());
            }
            for f in d.sent.iter().filter(|f| f.kind == "rst") {
                m.insert(
                    f.key.clone(),
                    if md == "CW" {
                        "5NN".into()
                    } else {
                        rst_of(&md).to_string()
                    },
                );
            }
            m
        };
        let sent_text = exch(&d, &sent_now, "sent");
        let digital_l = digital();
        let (d1, s1, st1) = (d.clone(), s.clone(), sent_text.clone());
        let pick_spot = move |b: BandSpot| {
            call.set(b.call.clone());
            rcvd.set(M::new());
            prefilled.set_value(M::new());
            if online() {
                let t = rigs::spot_tune(b.freq, &b.mode);
                let cur = rs.get_untracked().and_then(|r| r.mode);
                // on RTTY or a data mode already: which of the two this operator uses is set, so only the frequency moves
                let keep = cur
                    .as_deref()
                    .map_or(false, |m| m.starts_with("PKT") || m.starts_with("RTTY"))
                    && t.mode == Some("PKTUSB");
                let tune = rigs::Tune {
                    freq: t.freq,
                    mode: t.mode.filter(|m| !keep && Some(*m) != cur.as_deref()),
                };
                spawn_local(async move {
                    if let Err(x) = rigs::set_active_rig(&tune).await {
                        msg.sset(format!("Not tuned: {}", x.message));
                    }
                });
            }
            if let Some(i) = call_ref.get() {
                let _ = i.focus();
            }
        };
        let submit = {
            let (d, md, digital_l) = (d.clone(), md.clone(), digital_l.clone());
            move |e: web_sys::SubmitEvent| {
                e.prevent_default();
                let c = c_up();
                if c.is_empty() {
                    return;
                }
                if md == "DATA" && editing.get_untracked().is_none() {
                    msg.set(if !digital_l.is_empty() {
                        "Not logged: the radio is on a data mode. Pick which one above.".into()
                    } else {
                        format!(
                            "Not logged: the radio is on a data mode, and this contest is {} only.",
                            if d.modes.iter().any(|m| m == "CW")
                                && d.modes.iter().any(|m| m == "USB")
                            {
                                "CW and phone"
                            } else if d.modes.iter().any(|m| m == "CW") {
                                "CW"
                            } else {
                                "phone"
                            }
                        )
                    });
                    return;
                }
                let (b, f, r) = (band(), freq(), rcvd.get_untracked());
                let entry = format!("{c}|{b}|{md}|{r:?}");
                let ed = editing.get_untracked();
                let force = asked.get_untracked() == entry;
                let md = md.clone();
                spawn_local(async move {
                    let res: Result<String, api::ApiError> = async {
                        if let Some(ed) = &ed {
                            let r =
                                contest::edit(id, ed.id, &json!({ "call": c, "rcvd": r })).await?;
                            Ok(format!(
                                "QSO {} fixed. Main logbook: {}.{}",
                                ed.n,
                                r.main_log,
                                if r.qso.problems.is_empty() {
                                    String::new()
                                } else {
                                    format!(" Check it: {}.", r.qso.problems.join("; "))
                                }
                            ))
                        } else {
                            let mut body =
                                json!({ "call": c, "freq": f, "band": b, "mode": md, "rcvd": r });
                            if force {
                                body["force"] = json!(true);
                            }
                            let q = contest::log(id, &body).await?;
                            Ok(format!(
                                "{} logged{}{}{}.",
                                q.call,
                                if q.dupe {
                                    " as a dupe, 0 points".to_string()
                                } else {
                                    format!(", {} pts", q.points)
                                },
                                if q.new_mults.is_empty() {
                                    String::new()
                                } else {
                                    format!(
                                        ", new mult {}",
                                        q.new_mults
                                            .iter()
                                            .map(|m| m
                                                .split_once(':')
                                                .map(|x| x.1)
                                                .unwrap_or(m)
                                                .to_string())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )
                                },
                                q.out
                                    .map(|o| format!(". It does not count: {o}"))
                                    .unwrap_or_default()
                            ))
                        }
                    }
                    .await;
                    match res {
                        Ok(m) => {
                            msg.sset(m);
                            asked.sset(String::new());
                            clear();
                            reload.srun(());
                            bm.reload();
                        }
                        Err(x) => {
                            if x.body
                                .as_ref()
                                .and_then(|b| b.get("confirm"))
                                .and_then(|c| c.as_bool())
                                == Some(true)
                            {
                                asked.sset(entry);
                                msg.sset(format!(
                                    "Not logged yet: {}. Press Enter again to log it anyway.",
                                    x.message
                                ));
                            } else {
                                msg.sset(format!("Not logged: {}", x.message));
                            }
                        }
                    }
                });
            }
        };
        let fkey = {
            let (s, st) = (s1.clone(), st1.clone());
            let md = md.clone();
            move |k: &'static str, text: &'static str| {
                if !online() {
                    msg.set(format!(
                        "{k}: the active rig is not under rig control, so nothing was keyed."
                    ));
                    return;
                }
                if md != "CW" {
                    msg.set(format!(
                        "{k}: the radio is in {md}; the F-keys key CW only."
                    ));
                    return;
                }
                let st = if let Some(r) = st.strip_prefix("599 ") {
                    format!("5NN {r}")
                } else {
                    st.clone()
                };
                let t = text
                    .replace("{MY}", &s.callsign)
                    .replace("{CALL}", &c_up())
                    .replace("{EXCH}", &st)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if t.is_empty() {
                    return;
                }
                spawn_local(async move {
                    match contest::send_cw(&t).await {
                        Ok(_) => msg.sset(format!("{k}: sent \"{t}\".")),
                        Err(x) => msg.sset(format!("{k}: {}", x.message)),
                    }
                });
            }
        };
        let (fkey2, md2) = (fkey.clone(), md.clone());
        let on_key = move |e: web_sys::KeyboardEvent| {
            let k = e.key();
            if k.len() == 2 && k.starts_with('F') {
                if let Some(i) = k[1..].parse::<usize>().ok().filter(|i| (1..=8).contains(i)) {
                    e.prevent_default();
                    if e.repeat() {
                        return;
                    } /* a held key sends once */
                    let kk = KEYS[i - 1];
                    fkey2(kk.0, kk.2);
                }
            }
            if k == "Escape" {
                if online() && md2 == "CW" {
                    spawn_local(async {
                        let _ = contest::stop_cw().await;
                    });
                }
                clear();
            }
        };
        let set_help = {
            let s = s.clone();
            move |val: String| {
                let s = s.clone();
                spawn_local(async move {
                    if val == "Shown"
                        && !s
                            .category
                            .get("assisted")
                            .map_or(false, |a| a == "ASSISTED")
                        && !confirm(ask_body(
                            "Show spots?",
                            "Using them puts your entry in the Assisted category.",
                            "Show spots",
                            false,
                        ))
                        .await
                    {
                        return;
                    }
                    let mut c = s.category.clone();
                    c.insert(
                        "assisted".into(),
                        if val == "Shown" {
                            "ASSISTED".into()
                        } else {
                            "NON-ASSISTED".into()
                        },
                    );
                    match contest::update(id, &json!({ "category": c })).await {
                        Ok(_) => reload.srun(()),
                        Err(x) => msg.sset(format!("Not saved: {}", x.message)),
                    }
                });
            }
        };
        let end = {
            let s = s.clone();
            move |_| {
                let s = s.clone();
                spawn_local(async move {
                    if !confirm(ask_body(
                        &format!("End {}?", s.title),
                        "The log stays and can still be exported.",
                        "End contest",
                        false,
                    ))
                    .await
                    {
                        return;
                    }
                    let _ = contest::update(id, &json!({ "end": true })).await;
                    on_ended.srun(());
                });
            }
        };
        let wait = s
            .from
            .as_deref()
            .map(|f| parse(f) - now_ms())
            .unwrap_or(0.0);
        let blank: Vec<Field> = d
            .sent
            .iter()
            .filter(|f| {
                f.kind != "rst"
                    && f.kind != "serial"
                    && !f.optional
                    && s.sent.get(&f.key).map_or(true, |x| x.is_empty())
            })
            .cloned()
            .collect();
        let off_band = online()
            && freq().map_or(false, |f| {
                f != 0.0 && !d.bands.iter().any(|b| Some(b.as_str()) == band_of_khz(f))
            });
        let go_band = {
            let (d, md) = (d.clone(), md.clone());
            move |_| {
                let Some(b) = BANDS
                    .iter()
                    .find(|x| d.bands.first().map_or(false, |f| f == x.adif))
                else {
                    return;
                };
                let want = if md == "CW" || !d.modes.iter().any(|m| m == "USB") {
                    if d.modes.iter().any(|m| m == "CW") {
                        "CW"
                    } else {
                        "DATA"
                    }
                } else {
                    sideband(b.lo)
                };
                let (mhz, tm) = band_target(b, want);
                let tune = rigs::Tune {
                    freq: (mhz * 1e6).round() as i64,
                    mode: Some(if tm == "DATA" { "PKTUSB" } else { tm }),
                };
                spawn_local(async move {
                    if let Err(x) = rigs::set_active_rig(&tune).await {
                        msg.sset(format!("Not tuned: {}", x.message));
                    }
                });
            }
        };
        let max_rate = stats
            .hourly
            .iter()
            .map(|h| h.qsos)
            .max()
            .unwrap_or(1)
            .max(1);
        let ended = s.ended_at.is_some();
        let inp =
            "height: 52px; font-size: 22px; font-weight: 600; border-radius: 10px; padding: 0 12px";
        let rf_cols = rf.iter().map(|_| "1fr").collect::<Vec<_>>().join(" ");
        let qsos = v.qsos.clone();
        let cat_line = [
            s.category.get("operator"),
            s.category.get("power"),
            s.category.get("mode"),
        ]
        .into_iter()
        .flatten()
        .filter(|x| !x.is_empty())
        .map(|x| x.to_lowercase().replace('-', " "))
        .collect::<Vec<_>>()
        .join(" · ");
        let rig_chip = if online() {
            format!(
                "{} · {}",
                fmt_freq(rs.get().and_then(|r| r.freq).unwrap_or(0.0)),
                md
            )
        } else {
            "Rig not connected: band and mode set here".to_string()
        };
        let (d_a, s_a, d_b) = (d.clone(), s.clone(), d.clone());
        let band_now = band();
        view! {
            <div on:keydown=on_key style="display: flex; flex-direction: column; gap: 16px">
                <div style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
                    <span class="ss-btn" style="cursor: default"><span style="font-weight: 600">{s.title.clone()}</span><span style="color: var(--muted)">{cat_line}</span></span>
                    <span class=if ended { "ss-tag" } else { "ss-tag ss-good" }>{if ended { "Ended" } else { "Logging" }}</span>
                    <div style="flex: 1"></div>
                    <span class="ss-tag m">{rig_chip}</span>
                    <a class="ss-btn" href=contest::cabrillo_url(id) download title=format!("CONTEST: {}", s.cabrillo)>"Export Cabrillo"</a>
                    {(!ended).then(|| view! { <button class="ss-btn" type="button" on:click=end>"End contest"</button> })}
                </div>
                {(wait > 0.0 && !ended).then(|| view! { <div class="soft" role="status" style="font-size: 13px; padding: 10px 14px"><b>"Not started."</b>" "{s.title.clone()}" starts "{stamp_z(s.from.as_deref().unwrap_or(""))}", "{until(s.from.as_deref().unwrap_or(""), now_ms())}". A QSO before then does not count."</div> })}
                {s.to.as_deref().filter(|t| parse(t) <= now_ms() && !ended).map(|t| view! { <div class="soft" role="status" style="font-size: 13px; padding: 10px 14px"><b>"It is over."</b>" "{s.title.clone()}" ended "{stamp_z(t)}". Export the Cabrillo file, then press End contest."</div> })}
                {(!blank.is_empty() && !ended).then(|| view! { <SentForm id=id session=s_a.clone() fields=blank.clone() done=reload /> })}
                {(off_band && !ended).then(|| view! { <div class="soft" role="status" style="font-size: 13px; padding: 10px 14px; display: flex; gap: 10px; align-items: center; flex-wrap: wrap">
                    <span style="flex: 1 1 220px"><b>"The radio is on "{band_now.to_lowercase()}"."</b>" This contest uses "{d_a.bands.iter().map(|b| b.to_lowercase()).collect::<Vec<_>>().join(", ")}"."</span>
                    <button type="button" class="ss-btn" on:click=go_band>"Go to "{d_a.bands[0].to_lowercase()}</button></div> })}
                {d.generic.then(|| view! { <div class="soft" style="font-size: 13px; padding: 10px 14px"><b>"Generic scoring."</b>" "{d_b.note.clone().unwrap_or_default()}</div> })}

                <div class="ct-stats" style="display: grid; grid-template-columns: repeat(5,minmax(0,1fr)); gap: 12px">
                    <div class="ss-panel" style="padding: 12px 14px"><div class="ss-label">"QSOs"</div><div class="m" style="font-size: 26px; font-weight: 600">{n(stats.qsos)}</div></div>
                    <div class="ss-panel" style="padding: 12px 14px"><div class="ss-label">"Mults"</div><div class="m" style="font-size: 26px; font-weight: 600">{if d.mult_name.is_some() { stats.mults.to_string() } else { "·".into() }}</div></div>
                    <div class="ss-panel" style="padding: 12px 14px"><div class="ss-label">{if d.generic { "Points (generic)" } else { "Claimed score" }}</div><div class="m" style="font-size: 26px; font-weight: 600">{n(stats.score)}</div></div>
                    <div class="ss-panel" style="padding: 12px 14px"><div class="ss-label">"Rate · last 10"</div><div class="m" style="font-size: 26px; font-weight: 600">{stats.rate10}<span style="font-size: 13px; color: var(--muted); font-weight: 500">" /hr"</span></div></div>
                    <div class="ss-panel" style="padding: 12px 14px"><div class="ss-label">"Rate · last 60"</div><div class="m" style="font-size: 26px; font-weight: 600">{stats.rate60}<span style="font-size: 13px; color: var(--muted); font-weight: 500">" /hr"</span></div></div>
                </div>

                <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
                    <div style="flex: 1 1 600px; min-width: 0; display: flex; flex-direction: column; gap: 16px">
                        <form class="ss-panel" aria-label="Entry" on:submit=submit style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                            {(!online()).then(|| { let (bands, modes) = (d.bands.clone(), d.modes.clone()); view! { <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                                <select class="ss-input" aria-label="Band" prop:value=move || man_band.get() on:change=move |e| man_band.set(value_of(&e)) style="width: auto">{bands.into_iter().map(|b| { let b2 = b.clone(); view! { <option value=b.clone() selected=move || man_band.get() == b2>{b.to_lowercase()}</option> } }).collect_view()}</select>
                                <select class="ss-input" aria-label="Mode" prop:value=move || man_mode.get() on:change=move |e| man_mode.set(value_of(&e)) style="width: auto">{modes.into_iter().filter(|m| m != "SSB").map(|m| { let m2 = m.clone(); view! { <option value=m.clone() selected=move || man_mode.get() == m2>{m.clone()}</option> } }).collect_view()}</select>
                                <input class="ss-input m" aria-label="Frequency in kHz" placeholder="kHz (optional)" prop:value=move || man_freq.get() on:input=move |e| man_freq.set(value_of(&e).chars().filter(|c| c.is_ascii_digit() || *c == '.').collect()) style="width: 140px" /></div> } })}
                            {(radio_mode() == "DATA" && digital_l.len() > 1).then(|| { let dl = digital_l.clone(); let md = md.clone(); view! { <label style="display: flex; gap: 8px; align-items: center; font-size: 13px; flex-wrap: wrap">"The radio is on a data mode. Which one?"
                                <select class="ss-input" prop:value=if md == "DATA" { String::new() } else { md.clone() } on:change=move |e| data_mode.set(value_of(&e)) style="width: auto"><option value="">"Pick one"</option>{dl.iter().map(|m| view! { <option>{m.clone()}</option> }).collect_view()}</select></label> } })}
                            <div class="ct-entry" style=format!("display: grid; grid-template-columns: 2fr {rf_cols}; gap: 12px")>
                                <label style="display: flex; flex-direction: column; gap: 5px; min-width: 0"><span class="ss-label">"Call"</span>
                                    <input node_ref=call_ref class="ss-input m" autofocus autocomplete="off" spellcheck="false" prop:value=move || call.get() on:input=move |e| call.set(value_of(&e).to_uppercase().split_whitespace().collect::<String>())
                                        style=move || format!("{inp};{}", if chk.get().and_then(|c| c.dupe).is_some() { " border-color: var(--warn-ink); box-shadow: 0 0 0 3px var(--warn-soft)" } else { "" }) /></label>
                                {rf.iter().map(|f| { let (k1, k2, k3, k4, kind) = (f.key.clone(), f.key.clone(), f.key.clone(), f.key.clone(), f.kind.clone()); let md = md.clone();
                                    view! { <label style="display: flex; flex-direction: column; gap: 5px; min-width: 0"><span class="ss-label">{f.label.clone()}</span>
                                        <input class="ss-input m" autocomplete="off" prop:value=move || rcvd.get().get(&k1).cloned().unwrap_or_default()
                                            placeholder=move || if kind == "rst" { rst_of(&md).to_string() } else { chk.get().and_then(|c| c.hints.get(&k2).cloned()).map(|h| format!("{h}?")).unwrap_or_default() }
                                            title=move || chk.get().and_then(|c| c.hints.get(&k3).map(|_| "A guess from the call area. Type the zone they send.".to_string()))
                                            on:input=move |e| { let v = value_of(&e).to_uppercase(); rcvd.update(|r| { r.insert(k4.clone(), v); }); } style=inp /></label> } }).collect_view()}
                            </div>
                            {move || { let c = c_up(); let ck = chk.get();
                                if let Some(dp) = ck.as_ref().and_then(|c| c.dupe.clone()) {
                                    view! { <div role="status" style="display: flex; align-items: center; gap: 10px; background: var(--warn-soft); border-radius: 10px; padding: 10px 12px; font-size: 13px; color: var(--warn-ink)">
                                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="var(--warn-ink)" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 3l10 18H2z M12 10v5 M12 18h.01" /></svg>
                                        <span><span style="font-weight: 600">"Dupe."</span>" "<CallLink call=c.clone() />" worked on "{dp.band.to_lowercase()}" "{dp.mode.clone()}" at "{hhmm_z(&dp.ts)}" UTC. Press Enter to log anyway (0 points)."</span></div> }.into_any()
                                } else if let (Some(ck), true) = (ck.as_ref(), c.len() >= 3) {
                                    let parts: Vec<String> = [ck.entity.clone().unwrap_or_default(), if ck.points != 0 { format!("{} pts", ck.points) } else { String::new() }, if ck.new_mults.is_empty() { String::new() } else { format!("new mult {}", ck.new_mults.join(", ")) }, if ck.worked.is_empty() { String::new() } else { format!("worked on {}", ck.worked.iter().map(|w| w.band.to_lowercase()).collect::<Vec<_>>().join(", ")) }].into_iter().filter(|x| !x.is_empty()).collect();
                                    view! { <div role="status" class="soft" style="padding: 10px 12px; font-size: 13px">{if parts.is_empty() { "Not worked yet.".to_string() } else { parts.join(" · ") }}</div> }.into_any()
                                } else { ().into_any() } }}
                            {move || chk.get().filter(|c| !c.problems.is_empty() && c_up().len() >= 3).map(|c| view! { <div role="alert" style="background: var(--warn-soft); border-radius: 10px; padding: 10px 12px; font-size: 13px; color: var(--warn-ink)"><b>"Check:"</b>" "{c.problems.join("; ")}"."</div> })}
                            {move || { let m = msg.get(); (!m.is_empty()).then(|| { let col = if m.starts_with("Not logged") { "var(--warn-ink)" } else { "var(--ink-2)" }; view! { <div role="status" aria-live="polite" style=format!("font-size: 13px; color: {col}")>{m}</div> } }) }}
                            {move || editing.get().map(|e| view! { <div style="font-size: 12px; color: var(--muted)">"Fixing QSO "{e.n}". Enter saves, Esc cancels."</div> })}
                            <button type="submit" hidden>"Log"</button>
                            <div style="display: flex; gap: 8px; flex-wrap: wrap">
                                {KEYS.iter().map(|(k, label, text)| { let (k, text, fk) = (*k, *text, fkey.clone()); view! { <button type="button" class="ss-btn fk" title=text on:click=move |_| fk(k, text)><span class="ss-label">{k}</span><span style="font-size: 13px; font-weight: 500">{*label}</span></button> } }).collect_view()}
                            </div>
                            <div style="font-size: 12px; color: var(--muted)">"You send: "<span class="m">{if sent_text.is_empty() { "nothing set".to_string() } else { sent_text.clone() }}</span>". F-keys key CW on the radio, Esc stops and clears."</div>
                        </form>

                        <section class="ss-panel" aria-label="Contest log" style="overflow: hidden">
                            <div style="display: flex; align-items: center; padding: 12px 14px 6px; gap: 8px; flex-wrap: wrap"><h2>"Log"</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"Also written to the main logbook, tagged "{s.cabrillo.clone()}</span></div>
                            {if qsos.is_empty() { view! { <div class="ss-empty">"No QSOs yet. Type a call and press Enter."</div> }.into_any() } else { view! {
                                <div style="overflow-x: auto; max-height: 520px; overflow-y: auto"><table class="ss-table ct-t">
                                    <thead><tr><th>"#"</th><th>"UTC"</th><th>"Call"</th><th>"Freq"</th><th>"Mode"</th><th>"Sent"</th><th>"Rcvd"</th><th>"Mult"</th><th>"Pts"</th><th></th></tr></thead>
                                    <tbody>{qsos.iter().take(200).cloned().map(|q| { let (q1, q2) = (q.clone(), q.clone()); let dd = d.clone();
                                        let state: AnyView = if let Some(o) = &q.out { view! { <span class="ss-tag ss-warn" title=format!("Does not count: {o}")>{if o.starts_with("deleted") { "Deleted" } else { "No credit" }}</span> }.into_any() } else if !q.problems.is_empty() { view! { <span class="ss-tag ss-warn" title=q.problems.join("; ") style="margin-right: 3px">"Check"</span> }.into_any() } else { ().into_any() };
                                        let mults: AnyView = if q.dupe { view! { <span class="ss-tag">"Dupe"</span> }.into_any() } else { q.new_mults.iter().map(|m| view! { <span class="ss-tag ss-info" style="margin-right: 3px">{m.split_once(':').map(|x| x.1).unwrap_or(m).to_string()}</span> }).collect_view().into_any() };
                                        view! { <tr style=format!("opacity: {}", if q.dupe || q.out.is_some() { 0.85 } else { 1.0 })>
                                            <td class="m" style="color: var(--muted)">{q.n}</td><td class="m">{hhmm_z(&q.ts)}</td><td><CallLink call=q.call.clone() /></td>
                                            <td class="m">{match q.freq { Some(f) if f != 0.0 => fmt_freq(f * 1000.0), _ => q.band.to_lowercase() }}</td><td>{q.mode.clone()}</td><td class="m">{exch(&dd, &q.sent, "sent")}</td><td class="m">{exch(&dd, &q.rcvd, "rcvd")}</td>
                                            <td>{state}{mults}</td><td class="m">{q.points}</td>
                                            <td style="white-space: nowrap">
                                                <button class="ss-btn" type="button" title=q.out.as_deref().map_or(false, |o| o.starts_with("deleted")).then_some("Deleted in the logbook. Fix, then Enter, puts it back.") style="height: 24px; padding: 0 8px; font-size: 12px" on:click=move |_| { editing.set(Some(q1.clone())); call.set(q1.call.clone()); rcvd.set(q1.rcvd.clone()); if let Some(i) = call_ref.get() { let _ = i.focus(); } }>"Fix"</button>" "
                                                <button class="ss-btn" type="button" style="height: 24px; padding: 0 8px; font-size: 12px" on:click=move |_| { let q = q2.clone(); spawn_local(async move {
                                                    if confirm(Ask { title: format!("Delete {} (QSO {})?", q.call, q.n), body: None, action: Some("Delete".into()), danger: true }).await {
                                                        if let Ok(r) = contest::remove(id, q.id).await { msg.sset(if r.main_log.starts_with("kept") { format!("QSO {} deleted from the contest log. The main logbook {}.", q.n, r.main_log.replace("kept: ", "keeps it: ")) } else { format!("QSO {} deleted.", q.n) }); reload.srun(()); } } }); }>"Delete"</button>
                                            </td></tr> } }).collect_view()}</tbody></table></div> }.into_any() }}
                        </section>
                    </div>

                    <div style="flex: 0 1 340px; min-width: min(290px, 100%); display: flex; flex-direction: column; gap: 16px">
                        <section class="ss-panel" aria-label="Rate" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
                            <div style="display: flex; align-items: center"><h2>"QSOs per hour"</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"UTC"</span></div>
                            <div role="img" aria-label=format!("QSOs per hour: {}", stats.hourly.iter().map(|h| format!("{}Z {}", h.hour, h.qsos)).collect::<Vec<_>>().join(", ")) style="display: flex; align-items: flex-end; gap: 5px; height: 100px">
                                {let last = stats.hourly.len().saturating_sub(1); stats.hourly.iter().enumerate().map(|(i, h)| view! { <div title=format!("{}Z: {}", h.hour, h.qsos) style=format!("flex: 1; height: {}px; border-radius: 3px 3px 0 0; background: {}", ((h.qsos as f64 / max_rate as f64) * 92.0).round().max(2.0), if i == last { "var(--accent-ink)" } else { "var(--worked)" })></div> }).collect_view()}
                            </div>
                            <div class="m" style="display: flex; justify-content: space-between; font-size: 11px; color: var(--muted)">{[0usize, 3, 6, 9, 11].iter().map(|i| view! { <span>{stats.hourly.get(*i).map(|h| h.hour.clone()).unwrap_or_default()}</span> }).collect_view()}</div>
                        </section>

                        <section class="ss-panel" aria-label="Band map" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 2px">
                            <div style="display: flex; align-items: center; gap: 8px; margin-bottom: 6px; flex-wrap: wrap"><h2>{move || if assisted() { format!("Band map · {}", band().to_lowercase()) } else { "Spotting help".to_string() }}</h2><div style="flex: 1"></div>
                                {if ended { view! { <span class="ss-tag">{if assisted() { "Assisted" } else { "Not assisted" }}</span> }.into_any() } else { view! { <Seg label="Spotting help" value=Signal::derive(move || if assisted() { "Shown".to_string() } else { "Hidden".into() }) options=opts(&["Hidden", "Shown"]) on_change=Callback::new(set_help) /> }.into_any() }}</div>
                            <div style=move || format!("font-size: 12px; color: var(--muted); margin-bottom: {}", if assisted() { "4px" } else { "0" })>{move || if assisted() { "Your entry is in the Assisted category." } else { "Your entry is not assisted, so the band map, the Spots page and spot alerts stay hidden. Show them and the entry becomes Assisted." }}</div>
                            {let pick = pick_spot.clone(); move || { if !assisted() { return ().into_any(); } let st = bm.state.get();
                                if st.error.is_some() && st.data.is_none() { return view! { <div style="font-size: 13px; color: var(--muted)">"Spots unavailable."</div> }.into_any(); }
                                let Some(list) = st.data else { return view! { <Loading /> }.into_any() };
                                if list.is_empty() { return view! { <div style="font-size: 13px; color: var(--muted)">"No spots on "{band().to_lowercase()}" right now."</div> }.into_any(); }
                                let pick = pick.clone();
                                list.into_iter().map(|b| { let (b1, b2) = (b.clone(), b.clone()); let (p1, p2) = (pick.clone(), pick.clone());
                                    // A row, not a button: the call inside is its own QRZ link. The row puts the call in the entry and tunes.
                                    view! { <div role="button" tabindex="0" on:click=move |_| p1(b1.clone()) on:keydown=move |e: web_sys::KeyboardEvent| { if e.key() == "Enter" || e.key() == " " { e.prevent_default(); p2(b2.clone()); } }
                                        style=format!("display: flex; align-items: center; gap: 10px; height: 30px; border-top: 1px solid var(--line); font-size: 13px; color: var(--ink); opacity: {}; cursor: pointer", if b.tag == "Dupe" { 0.75 } else { 1.0 })>
                                        <span class="m" style="font-size: 12px; color: var(--muted); width: 62px">{format!("{:.3}", b.freq / 1000.0)}</span>
                                        <span style="flex: 1; min-width: 0"><CallLink call=b.call.clone() freq=b.freq / 1000.0 mode=b.mode.clone() /></span>
                                        <span class=match b.tag.as_str() { "Mult" => "ss-tag ss-info", "New" => "ss-tag ss-good", _ => "ss-tag" }>{b.tag.clone()}</span></div> } }).collect_view().into_any() }}
                        </section>

                        {d.mult_name.clone().map(|mn| view! {
                            <section class="ss-panel" aria-label="Needed" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px">
                                <h2>{if v.needed.is_some() { "Mults still needed" } else { "Multipliers" }}</h2>
                                {match &v.needed {
                                    Some(nl) if nl.is_empty() => view! { <div style="font-size: 13px; color: var(--muted)">"Every one worked."</div> }.into_any(),
                                    Some(nl) => view! { <div style="display: flex; flex-wrap: wrap; gap: 6px">{nl.iter().map(|m| view! { <span class="ss-tag">{m.clone()}</span> }).collect_view()}</div> }.into_any(),
                                    None => view! { <div style="font-size: 13px; color: var(--muted)">{mn}": "{stats.mults}" so far. The list is open ended, so there is no needed list."</div> }.into_any() }}
                            </section> })}
                    </div>
                </div>
            </div> }.into_any()
    }
}

#[component]
fn Logging(on_logging: Callback<bool>) -> impl IntoView {
    let list = use_load(|| contest::sessions());
    let (start, set_start) = query_state("start", "");
    let pick = RwSignal::new(None::<i64>);
    let fresh = RwSignal::new(false);
    Effect::new(move |_| {
        if !start.get().is_empty() {
            pick.set(None);
        }
    });
    let active = move || {
        list.state
            .get()
            .data
            .and_then(|l| l.into_iter().find(|s| s.ended_at.is_none()))
    };
    // Picked in the calendar: its own running log if there is one, else a new log
    let id = move || -> Option<i64> {
        let st = start.get();
        let same = if st.is_empty() {
            None
        } else {
            list.state.get().data.and_then(|l| {
                l.into_iter()
                    .find(|s| s.ended_at.is_none() && s.title == st)
            })
        };
        pick.get().or_else(|| {
            if !st.is_empty() {
                same.map(|s| s.id)
            } else if fresh.get() {
                None
            } else {
                active().map(|s| s.id)
            }
        })
    };
    Effect::new(move |_| {
        let i = id();
        on_logging.run(
            i.is_some()
                && !list
                    .state
                    .get()
                    .data
                    .and_then(|l| l.into_iter().find(|s| Some(s.id) == i))
                    .map_or(false, |s| s.ended_at.is_some()),
        );
    });
    move || {
        let st = list.state.get();
        if let Some(e) = st.error.clone().filter(|_| st.data.is_none()) {
            return view! { <Failed error=e retry=list.reloader() /> }.into_any();
        }
        let Some(all) = st.data else {
            return view! { <Loading /> }.into_any();
        };
        let past: Vec<Session> = all
            .iter()
            .filter(|s| s.ended_at.is_some())
            .cloned()
            .collect();
        let cur = id();
        let s_title = start.get();
        let act = active();
        view! {
            <div id="contest-log" style="display: flex; flex-direction: column; gap: 16px; scroll-margin-top: 70px">
                {(!s_title.is_empty() && cur.is_none()).then(|| act.map(|a| view! { <div class="soft" role="status" style="padding: 8px 12px; font-size: 13px; display: flex; gap: 10px; align-items: center; flex-wrap: wrap"><span style="flex: 1 1 220px">"Your "{a.title}" log is still running."</span><button type="button" class="ss-btn" on:click=move |_| set_start.run(String::new())>"Back to it"</button></div> })).flatten()}
                {match cur {
                    Some(i) => view! { <Logger id=i on_ended=Callback::new(move |_| { pick.set(None); fresh.set(true); set_start.run(String::new()); list.reload(); }) /> }.into_any(),
                    None => view! { <NewSession start_title=s_title.clone() on_made=Callback::new(move |s: Session| { fresh.set(false); pick.set(Some(s.id)); set_start.run(String::new()); list.reload(); }) /> }.into_any() }}
            </div>
            {(!past.is_empty()).then(|| view! {
                <section class="ss-panel" aria-label="Earlier contests" style="padding: 12px 16px; display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                    <span class="ss-label">"Earlier"</span>
                    {past.iter().take(8).map(|s| { let sid = s.id; view! { <button type="button" class="ss-btn" on:click=move |_| { set_start.run(String::new()); pick.set(Some(sid)); } style="height: 28px; font-size: 12px">{s.title.clone()}" · "{s.started_at.chars().take(10).collect::<String>()}" · "{s.qsos.unwrap_or(0)}" QSOs"</button> } }).collect_view()}
                    {cur.map(|_| view! { <button type="button" class="ss-btn" on:click=move |_| { set_start.run(String::new()); pick.set(None); fresh.set(true); } style="height: 28px; font-size: 12px">"New contest"</button> })}
                </section> })}
        }.into_any()
    }
}

#[component]
pub fn Contest() -> impl IntoView {
    // while a log is open the calendar is out of the way
    let logging = RwSignal::new(false);
    let cal = RwSignal::new(false);
    view! {
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Contest"</h1><div style="flex: 1"></div>
            {move || logging.get().then(|| view! { <button type="button" class="ss-btn" aria-expanded=move || cal.get().to_string() on:click=move |_| cal.update(|c| *c = !*c)>{move || if cal.get() { "Hide the calendar" } else { "Contest calendar" }}</button> })}
        </header>
        {move || (!logging.get() || cal.get()).then(|| view! { <Calendar /> })}
        <Logging on_logging=Callback::new(move |b| logging.set(b)) />
        <style>".ct-t th { padding: 7px 12px; } .ct-t td { padding: 7px 12px; }
        @media (max-width: 1000px) { .ct-stats { grid-template-columns: repeat(3, minmax(0, 1fr)) !important; } }
        @media (max-width: 560px) { .ct-stats { grid-template-columns: repeat(2, minmax(0, 1fr)) !important; } .ct-entry { grid-template-columns: minmax(0,1fr) minmax(0,1fr) !important; } .ct-entry > label:first-child { grid-column: 1 / -1; } }"</style>
    }
}
