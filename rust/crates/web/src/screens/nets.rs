//! Nets & skeds: week and month calendar of followed directory nets, your own nets and skeds, and hamfests (contests are on
//! the Contest page) (all from /api/nets/calendar), the detail card with check-in, the area net directory and upcoming
//! hamfests (web/src/screens/Nets.tsx). Tune moves the radio only on a click, and only with a computer controlled active rig.
use crate::components::ss::Field;
use crate::{
    api::{self, nets::*, reminders as rm},
    components::{calllink::CallLink, tunelog::TuneLog},
    router::A,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

const DOW: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];
const DAY_NAMES: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MON: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const BANDS: [&str; 10] = [
    "160M", "80M", "40M", "20M", "10M", "6M", "2M", "1.25M", "70CM", "23CM",
];
const BOX: &str = "background: var(--sunken); border-radius: var(--radius-lg); padding: 10px 12px";
fn kind_bg(k: &str) -> &'static str {
    match k {
        "net" => "var(--kind-net)",
        "sked" => "var(--kind-sked)",
        "contest" => "none",
        "hamfest" => "var(--kind-hamfest)",
        _ => "var(--kind-sat)",
    }
}

// ─── Date helpers on "YYYY-MM-DD" ────────────────────────────────────────────
fn num(s: &str, a: usize, b: usize) -> f64 {
    s.get(a..b)
        .and_then(|x| x.parse::<f64>().ok())
        .unwrap_or(f64::NAN)
}
fn utc_of(d: &str) -> f64 {
    utc_of_day(d)
}
fn iso(ms: f64) -> String {
    iso_string(ms).chars().take(10).collect()
}
fn add_days(d: &str, n: i64) -> String {
    iso(utc_of(d) + n as f64 * 86_400_000.0)
}
fn wday(d: &str) -> usize {
    js_sys::Date::new(&utc_of(d).into()).get_utc_day() as usize
}
fn monday(d: &str) -> String {
    add_days(d, -(((wday(d) + 6) % 7) as i64))
}
fn month_start(d: &str) -> String {
    format!("{}01", d.chars().take(8).collect::<String>())
}
fn month_end(d: &str) -> String {
    add_days(&month_start(&add_days(&month_start(d), 40)), -1)
}
fn dnum(d: &str) -> i64 {
    num(d, 8, 10) as i64
}
fn short(d: &str) -> String {
    format!(
        "{} {}",
        MON[(num(d, 5, 7) as usize).saturating_sub(1).min(11)],
        dnum(d)
    )
}
fn span(a: &str, b: &str) -> i64 {
    ((utc_of(b) - utc_of(a)) / 86_400_000.0).round() as i64
}
fn is_iso_date(s: &str) -> bool {
    let c: Vec<char> = s.chars().collect();
    c.len() == 10
        && c.iter().enumerate().all(|(i, x)| {
            if i == 4 || i == 7 {
                *x == '-'
            } else {
                x.is_ascii_digit()
            }
        })
}
fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}
fn zone_label(z: &str) -> String {
    // the four US zone names as in Nets.tsx ZONES, matched by their two parts
    match z.split_once('/') {
        Some(("America", "Chicago")) => "Central time",
        Some(("America", "New_York")) => "Eastern time",
        Some(("America", "Denver")) => "Mountain time",
        Some(("America", "Los_Angeles")) => "Pacific time",
        _ => z,
    }
    .to_string()
}
fn zone_abbr(ms: f64, zone: &str) -> String {
    use wasm_bindgen::JsCast;
    let o = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&o, &"timeZone".into(), &zone.into());
    let _ = js_sys::Reflect::set(&o, &"timeZoneName".into(), &"short".into());
    let Some(f) = date_format(&js_sys::Array::of1(&"en-US".into()), &o) else {
        return String::new();
    };
    let Ok(func) = js_sys::Reflect::get(&f, &"formatToParts".into()) else {
        return String::new();
    };
    let Ok(parts) = func
        .unchecked_into::<js_sys::Function>()
        .call1(&f, &js_sys::Date::new(&ms.into()))
    else {
        return String::new();
    };
    js_sys::Array::from(&parts)
        .iter()
        .find(|p| {
            js_sys::Reflect::get(p, &"type".into())
                .ok()
                .and_then(|t| t.as_string())
                .as_deref()
                == Some("timeZoneName")
        })
        .and_then(|p| js_sys::Reflect::get(&p, &"value".into()).ok())
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}
fn local_hm(t: &str, zone: &str) -> String {
    intl(
        js_sys::Date::parse(t),
        "en-GB",
        &json!({ "timeZone": zone, "hour": "2-digit", "minute": "2-digit", "hourCycle": "h23" })
            .to_string(),
    )
}
fn status_word(s: &str) -> String {
    if s == "cancelled" {
        "Canceled".into()
    } else {
        cap(s)
    }
}
fn status_cls(s: &str) -> String {
    format!(
        "ss-tag {}",
        if s == "confirmed" {
            "ss-good"
        } else if s == "cancelled" {
            "ss-bad"
        } else {
            "ss-warn"
        }
    )
}
fn range_label(month: bool, from: &str, to: &str) -> String {
    if month {
        return format!(
            "{} {}",
            MONTH_NAMES[(num(from, 5, 7) as usize).saturating_sub(1).min(11)],
            from.get(..4).unwrap_or(from)
        );
    }
    format!(
        "{} - {}, {}",
        short(from),
        if from.get(..7) == to.get(..7) {
            dnum(to).to_string()
        } else {
            short(to)
        },
        to.get(..4).unwrap_or(to)
    )
}
fn s_of(o: &Option<String>) -> &str {
    o.as_deref().unwrap_or("")
}
fn nstr(x: f64) -> String {
    format!("{x}")
}

// ─── What a day shows ────────────────────────────────────────────────────────
#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    kind: String,
    t: String,
    n: String,
    f: String,
    cancelled: bool,
    e: Option<CalEvent>,
    passes: Option<Vec<CalEvent>>,
    day: Option<String>,
    marker: bool,
}
fn max_el(e: &CalEvent) -> i64 {
    let t = s_of(&e.time_text);
    t.find("Max ")
        .map(|i| {
            t[i + 4..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .and_then(|d| d.parse().ok())
        .unwrap_or(0)
}
fn sat_name(e: &CalEvent) -> String {
    e.title
        .strip_suffix(" pass")
        .unwrap_or(&e.title)
        .to_string()
}

fn items_for(day: &str, events: &[CalEvent]) -> Vec<Item> {
    let on: Vec<&CalEvent> = events
        .iter()
        .filter(|e| e.date.as_str() <= day && e.end_date.as_deref().unwrap_or(&e.date) >= day)
        .collect();
    let label = |e: &CalEvent| -> String {
        if e.end_date.is_none() || day == e.date {
            return e.time.clone().unwrap_or_else(|| "All day".into());
        }
        if Some(day) == e.end_date.as_deref() {
            if let Some(t) = e.end_time.as_ref().filter(|t| !t.is_empty()) {
                return format!("Until {t}");
            }
        }
        "All day".into()
    };
    let sub = |e: &CalEvent| -> String {
        if e.kind == "hamfest" {
            return if e.cancelled {
                "Canceled".into()
            } else {
                s_of(&e.location).to_string()
            };
        }
        if e.kind == "sat" {
            return [
                s_of(&e.mode).to_string(),
                s_of(&e.time_text)
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .to_string(),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        }
        let a = [s_of(&e.freq), s_of(&e.mode)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if a.is_empty() {
            s_of(&e.location).to_string()
        } else {
            a
        }
    };
    let mut items: Vec<Item> = vec![];
    // Satellite passes on one day become one entry: a dozen a day would push everything else off the screen.
    let passes: Vec<&CalEvent> = on.iter().copied().filter(|e| e.kind == "sat").collect();
    let mut pass_at: Option<usize> = None;
    for e in &on {
        if e.kind == "sat" && passes.len() > 1 {
            if pass_at.is_none() {
                pass_at = Some(items.len());
            }
            continue;
        }
        items.push(Item {
            id: e.id.clone(),
            kind: e.kind.clone(),
            t: label(e),
            n: if e.kind == "sked" {
                format!("Sked · {}", e.title)
            } else {
                e.title.clone()
            },
            f: sub(e),
            cancelled: e.cancelled,
            e: Some((*e).clone()),
            passes: None,
            day: None,
            marker: false,
        });
    }
    if passes.len() > 1 {
        let mut sorted = passes.clone();
        sorted.sort_by(|a, b| max_el(b).cmp(&max_el(a)));
        let best = sorted
            .iter()
            .take(2)
            .map(|p| format!("{} {}°", sat_name(p), max_el(p)))
            .collect::<Vec<_>>()
            .join(", ");
        items.insert(
            pass_at.unwrap_or(0),
            Item {
                id: format!("sats:{day}"),
                kind: "sat".into(),
                day: Some(day.to_string()),
                t: format!(
                    "{} to {}",
                    s_of(&passes[0].time),
                    s_of(&passes[passes.len() - 1].time)
                ),
                n: format!("{} good passes", passes.len()),
                f: format!("Best: {best}"),
                cancelled: false,
                e: None,
                passes: Some(passes.iter().map(|p| (*p).clone()).collect()),
                marker: false,
            },
        );
    }
    // In time order, all-day and carried-over entries first.
    let key = |it: &Item| -> String {
        let c: Vec<char> = it.t.chars().collect();
        if c.len() >= 5
            && c[0].is_ascii_digit()
            && c[1].is_ascii_digit()
            && c[2] == ':'
            && c[3].is_ascii_digit()
            && c[4].is_ascii_digit()
        {
            c[..5].iter().collect()
        } else {
            String::new()
        }
    };
    items.sort_by(|a, b| key(a).cmp(&key(b)));
    items
}

#[component]
fn EventButton(
    it: Item,
    on: Signal<bool>,
    pick: Callback<Item>,
    #[prop(optional)] compact: bool,
) -> impl IntoView {
    let bg = kind_bg(&it.kind);
    let (n, t, f, cancelled) = (it.n.clone(), it.t.clone(), it.f.clone(), it.cancelled);
    let it2 = it.clone();
    view! {
        <button type="button" aria-pressed=move || on.get().to_string() on:click=move |_| pick.run(it2.clone())
            style=move || format!("display: flex; flex-direction: column; gap: 1px; padding: {}; border-radius: {}px; border: 0; font: inherit; text-align: left; cursor: pointer; color: var(--ink); background: {bg}; {} min-width: 0", if compact { "4px 6px" } else { "7px 8px" }, if compact { 6 } else { 8 }, if on.get() { "box-shadow: inset 0 0 0 2px var(--accent-ink);" } else { "" })>
            <span class="m" style="font-size: 11px; color: var(--ink-2)">{t}</span>
            <span style=format!("font-size: {}px; font-weight: 600; line-height: 1.3; {} overflow-wrap: anywhere", if compact { 11 } else { 12 }, if cancelled { "text-decoration: line-through;" } else { "" })>{n}</span>
            {(!compact && !f.is_empty()).then(|| view! { <span style="font-size: 11px; color: var(--ink-2); overflow-wrap: anywhere">{f.clone()}</span> })}
        </button>
    }
}

// ─── Detail card ─────────────────────────────────────────────────────────────
fn when_line(e: &CalEvent, cal: &Calendar, now: f64) -> String {
    let mut head = DAY_NAMES[wday(&e.date)].to_string();
    if span(&cal.from, &cal.to) > 7 {
        head += &format!(" {}", short(&e.date));
    }
    if let Some(ed) = &e.end_date {
        head += &format!(" - {}", short(ed));
    }
    let mut parts = vec![head];
    if let Some(st) = e.start.as_ref().filter(|s| !s.is_empty()) {
        let ms = js_sys::Date::parse(st);
        parts.push(format!("{} {}", s_of(&e.time), zone_abbr(ms, &cal.zone)));
        let h = (ms - now) / 3_600_000.0;
        if h > 0.0 && h < 48.0 {
            parts.push(if h < 1.0 {
                format!("in {} min", ((h * 60.0).round()).max(1.0))
            } else {
                format!("in {} h", h.round())
            });
        }
    } else if let Some(t) = e.time_text.as_ref().filter(|s| !s.is_empty()) {
        parts.push(t.to_string());
    } else if let Some(t) = e.time.as_ref().filter(|s| !s.is_empty()) {
        parts.push(t.clone());
    }
    parts.join(" · ")
}
fn links(l: &[String]) -> Option<AnyView> {
    if l.is_empty() {
        return None;
    }
    Some(view! { <div style="display: flex; gap: 12px; flex-wrap: wrap; font-size: 13px">{l.iter().map(|x| { let label = x.strip_prefix("https://").or(x.strip_prefix("http://")).unwrap_or(x); let label = label.strip_prefix("www.").unwrap_or(label); let label = label.strip_suffix('/').unwrap_or(label).to_string(); view! { <a href=x.clone() target="_blank" rel="noreferrer">{label}</a> } }).collect_view()}</div> }.into_any())
}
/// Net control is free text ("W1ABC", "rotating"): only a single callsign becomes a QRZ link.
fn is_call(s: &str) -> bool {
    let s = s.trim().to_uppercase();
    let (main, suffix) = match s.split_once('/') {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (s.clone(), None),
    };
    if let Some(sf) = &suffix {
        if sf.is_empty() || !sf.chars().all(|c| c.is_ascii_alphanumeric()) {
            return false;
        }
    }
    let c: Vec<char> = main.chars().collect();
    if c.len() < 3
        || !c.iter().all(|x| x.is_ascii_alphanumeric())
        || !c.last().unwrap().is_ascii_alphabetic()
    {
        return false;
    }
    // [A-Z0-9]{1,3} digit [A-Z0-9]{0,3} letter
    (0..c.len()).any(|d| {
        c[d].is_ascii_digit() && (1..=3).contains(&d) && c.len() - d - 2 <= 3 && c.len() - d >= 2
    })
}
fn boxes(items: Vec<(&'static str, AnyView, bool)>) -> impl IntoView {
    view! { <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(150px,1fr)); gap: 10px">
        {items.into_iter().map(|(l, v, mono)| view! { <div style=BOX><div class="ss-label">{l}</div><div class=if mono { "m" } else { "" } style="font-size: 15px; font-weight: 600">{v}</div></div> }).collect_view()}
    </div> }
}
fn txt(s: impl Into<String>) -> AnyView {
    let s: String = s.into();
    view! { {s} }.into_any()
}

/// Reminder for a followed directory net: off, or a notification some minutes before it starts.
#[component]
fn DirReminder(#[prop(into)] net_key: String, note: Callback<String>) -> impl IntoView {
    let k = net_key.clone();
    let st = use_load(move || async { rm::settings().await });
    let perm = RwSignal::new(rm::notify_state());
    let key = net_key.clone();
    let pick = move |v: String| {
        let m = if v.is_empty() {
            None
        } else {
            v.parse::<i64>().ok()
        };
        if m.is_some() && perm.get_untracked() == "default" {
            spawn_local(async move {
                if let Ok(p) = web_sys::Notification::request_permission() {
                    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
                }
                perm.sset(rm::notify_state());
            });
        }
        let key = key.clone();
        spawn_local(async move {
            match rm::set_net(&key, m).await {
                Ok(_) => {
                    st.reload();
                    note.srun(match m {
                        None => "Reminder off.".to_string(),
                        Some(m) => format!("Reminder set: {m} min before."),
                    });
                }
                Err(e) => note.srun(format!("Not saved: {}", e.message)),
            }
        });
    };
    view! {
        <dl class="ss-kv"><dt>"Reminder"</dt><dd>
            <select class="ss-input ss-input-sm" aria-label="Reminder" on:change=move |ev| pick(value_of(&ev)) disabled=move || st.state.get().data.is_none() style="width: auto">
                {let cur = move || st.state.get().data.and_then(|d| d.nets.get(&k).copied()); [None, Some(0), Some(5), Some(10), Some(15), Some(30), Some(60)].into_iter().map(|m| { let cur = cur.clone(); view! { <option value=m.map(|m| m.to_string()).unwrap_or_default() selected=move || cur().map(|c| c as i64) == m>{match m { None => "Off".to_string(), Some(0) => "At the start".to_string(), Some(m) => format!("{m} min before") }}</option> } }).collect_view()}
            </select>
            {move || (perm.get() == "denied").then(|| view! { <span style="font-size: 12px; color: var(--muted); margin-left: 8px">"Notifications are blocked for this site in the browser."</span> })}
        </dd></dl>
    }
}

#[component]
fn NetDetail(
    e: CalEvent,
    cal: Calendar,
    now: Signal<f64>,
    on_change: Callback<()>,
    note: Callback<String>,
    edit: Callback<i64>,
) -> impl IntoView {
    let heard_open = RwSignal::new(false);
    let heard = RwSignal::new(
        e.checked_in
            .as_ref()
            .map(|c| c.heard.clone())
            .unwrap_or_default(),
    );
    let busy = RwSignal::new(false);
    let opens_at = if let Some(s) = e.start.as_ref().filter(|s| !s.is_empty()) {
        js_sys::Date::parse(s) - 30.0 * 60_000.0
    } else {
        js_sys::Date::parse(&format!("{}T00:00:00", e.date))
    };
    let open = move || now.get() >= opens_at;
    let ev = e.clone();
    let run = move |f: std::pin::Pin<Box<dyn std::future::Future<Output = api::ApiResult<()>>>>,
                    ok: String| {
        busy.set(true);
        spawn_local(async move {
            match f.await {
                Ok(()) => {
                    note.srun(ok);
                    heard_open.sset(false);
                    on_change.srun(());
                }
                Err(err) => note.srun(format!("Not saved: {}", err.message)),
            }
            busy.sset(false);
        });
    };
    let mine = e.source == "mine";
    let tone = e
        .tone
        .clone()
        .filter(|t| !t.is_empty())
        .map(|t| {
            if t.parse::<f64>().is_ok() && t.chars().all(|c| c.is_ascii_digit() || c == '.') {
                format!("{t} Hz")
            } else {
                t
            }
        })
        .unwrap_or_default();
    let about = if mine {
        s_of(&e.notes).to_string()
    } else {
        let i = s_of(&e.info);
        if !i.is_empty() && i.chars().any(|c| c.is_whitespace()) {
            i.to_string()
        } else {
            String::new()
        }
    };
    let ncs = match e.ncs.as_ref().filter(|n| !n.is_empty()) {
        Some(n) => {
            if is_call(n) {
                view! { <CallLink call=n.trim().to_uppercase() /> }.into_any()
            } else {
                txt(n.clone())
            }
        }
        None => txt("Not set"),
    };
    let stats = e.checkins.clone().filter(|s| s.count > 0);
    let a_box = if mine {
        ("Net control", ncs, true)
    } else {
        (
            "Sponsor",
            txt(e
                .sponsor
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Not listed".into())),
            false,
        )
    };
    let b_box = match &stats {
        Some(s) => (
            "Your check-ins",
            txt(format!("{} of last {}", s.count, s.of)),
            true,
        ),
        None => ("Your check-ins", txt("None yet"), false),
    };
    let c_box = if mine {
        (
            "Reminder",
            txt(match e.reminder_min {
                Some(m) => format!("{} min before", nstr(m)),
                None => "Off".into(),
            }),
            false,
        )
    } else {
        (
            "Schedule",
            txt(e
                .schedule
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Not listed".into())),
            false,
        )
    };
    let tune_freqs: Vec<String> = if !e.freqs.is_empty() {
        e.freqs.clone()
    } else {
        e.freq.clone().into_iter().collect()
    };
    let (e1, e2, e3, e4) = (e.clone(), e.clone(), e.clone(), e.clone());
    let checked = e.checked_in.clone();
    let is_checked = checked.is_some();
    view! {
        {boxes(vec![a_box, b_box, c_box])}
        {(!mine && (!s_of(&e.location).is_empty() || !s_of(&e.type_).is_empty() || e.freqs.len() > 1)).then(|| view! { <dl class="ss-kv">
            {(!s_of(&e.location).is_empty()).then(|| view! { <dt>"Location"</dt><dd>{e.location.clone()}</dd> })}
            {(!s_of(&e.type_).is_empty()).then(|| view! { <dt>"Type"</dt><dd>{e.type_.clone()}</dd> })}
            {(e.freqs.len() > 1).then(|| view! { <dt>"Frequencies"</dt><dd class="m">{e.freqs.join(", ")}</dd> })}
        </dl> })}
        {(mine && (!tone.is_empty() || !s_of(&e.mode).is_empty())).then(|| view! { <dl class="ss-kv"><dt>"Mode"</dt><dd>{[s_of(&e.mode).to_string(), tone.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")}</dd></dl> })}
        <TuneLog freqs=tune_freqs mode=s_of(&e.mode).to_string() name=e.title.clone() note=note />
        {(!mine).then(|| view! { <DirReminder net_key=e.ref_.clone() note=note /> })}
        {(!about.is_empty()).then(|| view! { <div style="font-size: 13px; color: var(--ink-2); line-height: 1.5; white-space: pre-wrap">{about.clone()}</div> })}
        {links(&e.links)}
        {checked.map(|c| view! { <div class="ss-well" style="font-size: 13px">"Checked in at "{local_hm(&c.at, &cal.zone)}{if c.heard.is_empty() { String::new() } else { format!(" · stations heard: {}", c.heard.split(|ch: char| ch.is_whitespace() || ch == ',').filter(|s| !s.is_empty()).count()) }}</div> })}
        {move || heard_open.get().then(|| { let (ev, run) = (e1.clone(), run.clone()); view! {
            <form on:submit=move |s: web_sys::SubmitEvent| { s.prevent_default(); let (ev, h) = (ev.clone(), heard.get_untracked()); run(Box::pin(async move { check_in(&ev, Some(&h)).await.map(|_| ()) }), "Stations heard saved with the check-in.".into()); } style="display: flex; flex-direction: column; gap: 8px">
                <label class="ss-label" for="heard">"Stations heard (calls, one per line or separated by spaces)"</label>
                <textarea id="heard" class="ss-input m" prop:value=move || heard.get() on:input=move |x| heard.set(value_of(&x)) rows="4" style="height: auto; padding: 10px"></textarea>
                <div style="display: flex; gap: 8px"><button class="ss-btn ss-btn-primary" disabled=move || busy.get() || heard.get().trim().is_empty()>"Save list"</button><button type="button" class="ss-btn" on:click=move |_| heard_open.set(false)>"Cancel"</button></div>
            </form> } })}
        <div style="display: flex; gap: 8px; flex-wrap: wrap">
            <button class="ss-btn ss-btn-primary" disabled=move || busy.get() || !open() || is_checked title=move || if open() { None } else { Some("Check-in opens 30 minutes before the net") }
                on:click={ let (ev, run) = (e2.clone(), run.clone()); move |_| { let ev = ev.clone(); run(Box::pin(async move { check_in(&ev, None).await.map(|_| ()) }), "Check-in recorded.".into()); } }>{if is_checked { "Checked in" } else { "Check in" }}</button>
            <button class="ss-btn" disabled=move || busy.get() || !open() title=move || if open() { None } else { Some("Opens 30 minutes before the net") } on:click=move |_| heard_open.set(true)>"Log list of stations heard"</button>
            <div style="flex: 1"></div>
            {if mine { let id = e4.ref_.parse::<i64>().unwrap_or(0); view! { <button class="ss-btn" on:click=move |_| edit.run(id)>"Edit"</button> }.into_any() }
              else { let (r, t, run) = (e4.ref_.clone(), e4.title.clone(), run.clone()); view! { <button class="ss-btn" disabled=move || busy.get() on:click=move |_| { let (r, t) = (r.clone(), t.clone()); let msg = format!("{t} is off your calendar."); run(Box::pin(async move { follow(&r, false).await.map(|_| ()) }), msg); }>"Unfollow"</button> }.into_any() }}
        </div>
    }
}

fn card(label: String, body: AnyView) -> AnyView {
    view! { <section id="nets-detail" class="ss-panel" aria-label=label style="flex: 1 1 560px; min-width: 0; padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">{body}</section> }.into_any()
}
fn detail(
    it: Option<Item>,
    cal: Calendar,
    now: Signal<f64>,
    on_change: Callback<()>,
    note: Callback<String>,
    edit: Callback<i64>,
) -> AnyView {
    let Some(it) = it else {
        return card("Details".into(), view! { <div class="ss-empty">"Nothing on the calendar in this range. Follow nets in Browse directory, or add your own with New net or New sked."</div> }.into_any());
    };
    if let Some(passes) = it.passes.clone() {
        let day = it.day.clone().unwrap_or_default();
        return card("Satellite passes".into(), view! {
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <div><div class="ss-label">{DAY_NAMES[wday(&day)]}" · satellite passes"</div><div style="font-size: 18px; font-weight: 700; margin-top: 2px">{it.n.clone()}</div></div>
                <div style="flex: 1"></div><span class="ss-tag ss-info">"Satellite passes"</span>
            </div>
            <div>{passes.iter().map(|p| view! { <div style="display: flex; gap: 12px; padding: 8px 0; border-top: 1px solid var(--line); align-items: baseline">
                <span class="m" style="font-size: 12px; color: var(--muted); flex: 0 0 auto; white-space: nowrap">{s_of(&p.time).to_string()}" to "{s_of(&p.end_time).to_string()}</span>
                <div style="flex: 1; min-width: 0"><span style="font-size: 13px; font-weight: 600">{sat_name(p)}</span><div style="font-size: 12px; color: var(--muted)">{[s_of(&p.mode), s_of(&p.time_text)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")}</div></div>
            </div> }).collect_view()}</div>
            <div style="font-size: 12px; color: var(--muted)">"Local times. The calendar shows the passes you set a reminder for on the Satellites page. "<A to="/satellites">"Open in Satellites"</A></div>
        }.into_any());
    }
    let Some(e) = it.e.clone() else {
        return card("Details".into(), txt(""));
    };
    let title = e.title.clone();
    let head = {
        let (e1, cal1) = (e.clone(), cal.clone());
        view! {
        <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
            <div style="min-width: 0"><div class="ss-label">{move || when_line(&e1, &cal1, now.get())}</div><div style=format!("font-size: 18px; font-weight: 700; margin-top: 2px; {}", if e.cancelled { "text-decoration: line-through" } else { "" })>{it.n.clone()}</div></div>
            <div style="flex: 1"></div>
            {((e.kind == "net" || e.kind == "sked") && !s_of(&e.freq).is_empty()).then(|| view! { <span class="ss-tag m">{s_of(&e.freq).to_string()}{if e.kind == "sked" && !s_of(&e.mode).is_empty() { format!(" {}", s_of(&e.mode)) } else { String::new() }}</span> })}
            {(e.kind == "net").then(|| view! { <span class="ss-tag">{if e.source == "mine" { "Your net" } else { "Directory net" }}</span> })}
            {(e.kind == "sked" && !s_of(&e.status).is_empty()).then(|| view! { <span class=status_cls(s_of(&e.status))>{status_word(s_of(&e.status))}</span> })}
            {(e.kind == "hamfest").then(|| if e.cancelled { view! { <span class="ss-tag ss-bad">"Canceled"</span> }.into_any() } else { view! { <span class="ss-tag">"Hamfest"</span> }.into_any() })}
            {(e.kind == "sat").then(|| view! { <span class="ss-tag ss-info">"Satellite pass"</span> })}
        </div> }
    };
    let body: AnyView = match e.kind.as_str() {
        "net" => view! { <NetDetail e=e.clone() cal=cal.clone() now=now on_change=on_change note=note edit=edit /> }.into_any(),
        "sked" => {
            let id = e.ref_.parse::<i64>().unwrap_or(0);
            let call = if is_call(&e.title) { Some(e.title.trim().to_uppercase()) } else { None };
            let sfreqs: Vec<String> = e.freq.clone().into_iter().collect();
            let repeats = if is_iso_date(s_of(&e.schedule)) { "Once".to_string() } else { s_of(&e.schedule).to_string() };
            let rem = match e.reminder_min { Some(m) => format!("{} min before", nstr(m)), None => "Off".into() };
            view! {
                {boxes(vec![("With", txt(e.title.clone()), true), ("Repeats", txt(repeats), false), ("Reminder", txt(rem), false)])}
                {(!s_of(&e.notes).is_empty()).then(|| view! { <div style="font-size: 13px; color: var(--ink-2); line-height: 1.5; white-space: pre-wrap">{e.notes.clone()}</div> })}
                {match call { Some(c) => view! { <TuneLog freqs=sfreqs.clone() mode=s_of(&e.mode).to_string() call=c name=e.title.clone() note=note /> }.into_any(), None => view! { <TuneLog freqs=sfreqs.clone() mode=s_of(&e.mode).to_string() name=e.title.clone() note=note /> }.into_any() }}
                <div style="display: flex; gap: 8px"><button class="ss-btn" on:click=move |_| edit.run(id)>"Edit"</button></div>
            }.into_any()
        }
        "hamfest" => view! {
            {boxes(vec![("Date", txt(s_of(&e.schedule)), false), ("Hours", txt(e.time_text.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "Not listed".into())), false), ("At the door", txt(e.price.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "Not listed".into())), false)])}
            <dl class="ss-kv">
                <dt>"Location"</dt><dd>{e.location.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "Not listed".into())}</dd>
                {(!s_of(&e.address).is_empty()).then(|| view! { <dt>"Address"</dt><dd>{e.address.clone()}</dd> })}
                {(!s_of(&e.info).is_empty()).then(|| view! { <dt>"Note"</dt><dd>{e.info.clone()}</dd> })}
            </dl>
            {links(&e.links)}
        }.into_any(),
        "sat" => view! {
            <dl class="ss-kv"><dt>"Pass"</dt><dd>{s_of(&e.time).to_string()}" to "{s_of(&e.end_time).to_string()}" · "{s_of(&e.time_text).to_string()}</dd></dl>
            {(!s_of(&e.mode).is_empty()).then(|| view! { <dl class="ss-kv"><dt>"Mode"</dt><dd>{e.mode.clone()}</dd></dl> })}
            <div><A to="/satellites">"Open in Satellites"</A></div>
        }.into_any(),
        _ => txt(""),
    };
    card(title, view! { {head}{body} }.into_any())
}

// ─── New net / New sked form ─────────────────────────────────────────────────
#[derive(Clone, PartialEq)]
struct FormState {
    kind: String,
    net: Option<MyNet>,
}

#[component]
fn NetForm(
    st: FormState,
    today: String,
    done: Callback<String>,
    cancel: Callback<()>,
) -> impl IntoView {
    let n = st.net.clone();
    let sked = st.kind == "sked";
    let g = |f: &dyn Fn(&MyNet) -> String| n.as_ref().map(f).unwrap_or_default();
    let name = RwSignal::new(g(&|n| n.name.clone()));
    let freq = RwSignal::new(g(&|n| n.freq.clone()));
    let mode = RwSignal::new(g(&|n| n.mode.clone()));
    let tone = RwSignal::new(g(&|n| n.tone.clone()));
    let recurrence = RwSignal::new(match &n {
        Some(n) => n.recurrence.clone(),
        None => {
            if sked {
                today.clone()
            } else {
                String::new()
            }
        }
    });
    let time = RwSignal::new(g(&|n| n.time.clone()));
    let ncs = RwSignal::new(g(&|n| n.ncs.clone()));
    let notes = RwSignal::new(g(&|n| n.notes.clone()));
    let status = RwSignal::new(match &n {
        Some(n) if !n.status.is_empty() => n.status.clone(),
        _ => {
            if sked {
                "proposed".into()
            } else {
                String::new()
            }
        }
    });
    let following = RwSignal::new(n.as_ref().map_or(true, |n| n.following));
    let reminder = RwSignal::new(match &n {
        Some(n) => n.reminder_min.map(nstr).unwrap_or_default(),
        None => "10".into(),
    });
    let once = RwSignal::new(sked && n.as_ref().map_or(true, |n| is_iso_date(&n.recurrence)));
    let err = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let kind = st.kind.clone();
    let id = n.as_ref().map(|n| n.id);
    let nname = n.as_ref().map(|n| n.name.clone());
    let submit = {
        let kind = kind.clone();
        move |ev: web_sys::SubmitEvent| {
            ev.prevent_default();
            busy.set(true);
            err.set(String::new());
            let rem_min: Option<f64> = {
                let r = reminder.get_untracked();
                if r.trim().is_empty() {
                    None
                } else {
                    r.trim().parse::<f64>().ok()
                }
            };
            let body = json!({ "kind": kind, "name": name.get_untracked(), "freq": freq.get_untracked(), "mode": mode.get_untracked(), "tone": tone.get_untracked(), "recurrence": recurrence.get_untracked(), "time": time.get_untracked(), "ncs": ncs.get_untracked(),
            "notes": notes.get_untracked(), "status": status.get_untracked(), "following": following.get_untracked(), "reminderMin": rem_min });
            spawn_local(async move {
                let r = match id {
                    Some(id) => update(id, &body).await,
                    None => create(&body).await,
                };
                match r {
                    Ok(s) => done.srun(format!("{} saved.", s.name)),
                    Err(e) => err.sset(e.message),
                }
                busy.sset(false);
            });
        }
    };
    let del = {
        let nname = nname.clone();
        move |_| {
            let (Some(id), Some(nm)) = (id, nname.clone()) else {
                return;
            };
            spawn_local(async move {
                if !confirm(ask(&format!("Delete {nm}?"), "Delete", true)).await {
                    return;
                }
                match remove(id).await {
                    Ok(_) => done.srun(format!("{nm} deleted.")),
                    Err(e) => err.sset(e.message),
                }
            });
        }
    };
    let field = |label: &'static str, input: AnyView, wide: bool| view! { <Field label=label style=if wide { "grid-column: 1 / -1" } else { "" }>{input}</Field> };
    let aria = match &nname {
        Some(n) => format!("Edit {n}"),
        None => {
            if sked {
                "New sked".into()
            } else {
                "New net".into()
            }
        }
    };
    let title = match &nname {
        Some(_) => format!("Edit {}", if sked { "sked" } else { "net" }),
        None => {
            if sked {
                "New sked".into()
            } else {
                "New net".into()
            }
        }
    };
    let today2 = today.clone();
    view! {
        <form class="ss-panel" aria-label=aria on:submit=submit style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
            <h2>{title}</h2>
            <div style="display: grid; grid-template-columns: repeat(auto-fill,minmax(180px,1fr)); gap: 12px">
                {field(if sked { "Station or group" } else { "Name" }, view! { <input class="ss-input" prop:value=move || name.get() on:input=move |e| name.set(value_of(&e)) required placeholder=if sked { "K1ABC" } else { "Club 2 m net" } /> }.into_any(), false)}
                {field("Frequency (MHz)", view! { <input class="ss-input m" prop:value=move || freq.get() on:input=move |e| freq.set(value_of(&e)) placeholder="146.940" /> }.into_any(), false)}
                {field("Mode", view! { <input class="ss-input" prop:value=move || mode.get() on:input=move |e| mode.set(value_of(&e)) placeholder=if sked { "SSB" } else { "FM" } /> }.into_any(), false)}
                {(!sked).then(|| field("Tone (Hz)", view! { <input class="ss-input m" prop:value=move || tone.get() on:input=move |e| tone.set(value_of(&e)) placeholder="103.5" /> }.into_any(), false))}
                {move || if sked && once.get() { field("Date", view! { <input class="ss-input" type="date" prop:value=move || { let r = recurrence.get(); if is_iso_date(&r) { r } else { String::new() } } on:input=move |e| recurrence.set(value_of(&e)) required /> }.into_any(), false) }
                    else { field("Days", view! { <input class="ss-input" prop:value=move || recurrence.get() on:input=move |e| recurrence.set(value_of(&e)) required placeholder="Tuesday, Weekdays, 1st & 3rd Sunday" /> }.into_any(), false) }}
                {field("Time (24 h)", view! { <input class="ss-input m" prop:value=move || time.get() on:input=move |e| time.set(value_of(&e)) placeholder="20:00" /> }.into_any(), false)}
                {(!sked).then(|| field("Net control", view! { <input class="ss-input m" prop:value=move || ncs.get() on:input=move |e| ncs.set(value_of(&e)) placeholder="N0CALL" /> }.into_any(), false))}
                {sked.then(|| field("Status", view! { <select class="ss-input" on:change=move |e| status.set(value_of(&e))><option value="proposed" selected=move || status.get() == "proposed">"Proposed"</option><option value="confirmed" selected=move || status.get() == "confirmed">"Confirmed"</option><option value="cancelled" selected=move || status.get() == "cancelled">"Canceled"</option></select> }.into_any(), false))}
                {field("Reminder (min before)", view! { <input class="ss-input m" inputmode="numeric" prop:value=move || reminder.get() on:input=move |e| reminder.set(value_of(&e)) placeholder="10" /> }.into_any(), false)}
                {field("Notes", view! { <textarea class="ss-input" prop:value=move || notes.get() on:input=move |e| notes.set(value_of(&e)) rows="2" style="height: auto; padding: 10px"></textarea> }.into_any(), true)}
            </div>
            <div style="display: flex; gap: 12px; align-items: center; flex-wrap: wrap; font-size: 13px">
                <label class="ss-check" style="display: flex; gap: 6px; align-items: center"><input type="checkbox" prop:checked=move || following.get() on:change=move |e| following.set(checked_of(&e)) />" Show on my calendar"</label>
                {sked.then(|| view! { <button type="button" class="ss-btn" on:click=move |_| { let o = once.get_untracked(); once.set(!o); recurrence.set(if o { String::new() } else { today2.clone() }); }>{move || if once.get() { "Repeats instead" } else { "One date instead" }}</button> })}
            </div>
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" style="font-size: 13px; color: var(--bad-ink)">{e}</div> }) }}
            <div style="display: flex; gap: 8px">
                <button class="ss-btn ss-btn-primary" disabled=move || busy.get()>"Save"</button>
                <button type="button" class="ss-btn" on:click=move |_| cancel.run(())>"Cancel"</button>
                <div style="flex: 1"></div>
                {id.map(|_| view! { <button type="button" class="ss-btn ss-btn-danger" on:click=del.clone()>"Delete"</button> })}
            </div>
        </form>
    }
}

// ─── Browse directory ────────────────────────────────────────────────────────
fn fmt_day(t: &str) -> String {
    intl(
        js_sys::Date::parse(t),
        "en-US",
        r#"{"month":"short","day":"numeric","year":"numeric"}"#,
    )
}
fn source_line(s: &SourceState, what: &str) -> String {
    if !s.configured {
        return format!("No {what} is configured.");
    }
    let Some(ok) = s.ok_at.as_ref().filter(|x| !x.is_empty()) else {
        return match s.error.as_ref().filter(|e| !e.is_empty()) {
            Some(e) => format!("Could not fetch the {what} yet: {e}"),
            None => format!("The {what} has not been fetched yet."),
        };
    };
    let base = format!(
        "{}fetched {}",
        s.updated
            .as_ref()
            .filter(|u| !u.is_empty())
            .map(|u| format!("Sheet updated {u} · "))
            .unwrap_or_default(),
        fmt_day(ok)
    );
    match s.error.as_ref().filter(|e| !e.is_empty()) {
        Some(e) => format!("{base}. The last fetch failed ({e}), so this is that copy."),
        None => base,
    }
}

#[component]
fn Directory(note: Callback<String>) -> impl IntoView {
    let q = RwSignal::new(String::new());
    let qd = RwSignal::new(String::new());
    let day = RwSignal::new("All".to_string());
    let band_sel = RwSignal::new(String::new());
    let dir = use_load(move || {
        let (q, d, b) = (qd.get(), day.get(), band_sel.get());
        async move { directory(&q, if d == "All" { "" } else { &d }, &b).await }
    });
    let busy = RwSignal::new(String::new());
    let toggle = move |n: DirectoryNet| {
        busy.set(n.key.clone());
        spawn_local(async move {
            match follow(&n.key, !n.following).await {
                Ok(_) => {
                    note.srun(if n.following {
                        format!("{} is off your calendar.", n.name)
                    } else {
                        format!("{} is on your calendar. Pick a reminder under it.", n.name)
                    });
                    dir.reload();
                }
                Err(e) => note.srun(format!("Not saved: {}", e.message)),
            }
            busy.sset(String::new());
        });
    };
    let days = opts(&["All", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
    view! {
        <section class="ss-panel" aria-label="Net directory" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
            <div style="display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap">
                <h2>"Area net directory"</h2>
                <span style="font-size: 13px; color: var(--ink-2)">"Follow a net to put it on your calendar and be reminded of it."</span>
                {move || dir.state.get().data.map(|d| view! { <span style="font-size: 12px; color: var(--muted)">{source_line(&d.source, "net directory")}</span> })}
            </div>
            <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap">
                <input class="ss-input" style="flex: 1 1 220px; width: auto" placeholder="Search name, club, place or frequency" prop:value=move || q.get() on:input=move |e| { let v = value_of(&e); q.set(v.clone()); after(250, move || { if q.try_get_untracked().as_ref() == Some(&v) { qd.sset(v); } }); } aria-label="Search the directory" />
                <Seg label="Day" value=Signal::derive(move || day.get()) options=days on_change=Callback::new(move |v| day.set(v)) />
                <select class="ss-input" style="width: auto" on:change=move |e| band_sel.set(value_of(&e)) aria-label="Band">
                    <option value="">"All bands"</option>
                    {BANDS.iter().map(|b| view! { <option value=*b>{band(b)}</option> }).collect_view()}
                </select>
            </div>
            {move || { let s = dir.state.get();
                match (s.data, s.error) {
                    (None, Some(e)) => view! { <Failed error=e retry=dir.reloader() /> }.into_any(),
                    (None, None) => view! { <Loading what="Loading the directory" /> }.into_any(),
                    (Some(d), _) => if d.nets.is_empty() { view! { <div class="ss-empty">{if d.source.ok_at.as_ref().map_or(false, |x| !x.is_empty()) { "No nets match.".to_string() } else { source_line(&d.source, "net directory") }}</div> }.into_any() } else {
                        let followed = d.nets.iter().filter(|n| n.following).count();
                        view! { <div>
                            <div class="ss-label" style="font-size: 12px; padding: 0 0 6px">{d.nets.len()}" nets · "{followed}" followed"</div>
                            {d.nets.iter().cloned().map(|n| { let (n1, n2) = (n.clone(), n.clone()); let key = n.key.clone(); let tg = toggle.clone();
                                view! { <div style="display: flex; gap: 12px; padding: 10px 0; border-top: 1px solid var(--line); align-items: center; flex-wrap: wrap">
                                    <div style="width: 150px; flex: 0 0 auto">
                                        <div style="font-size: 13px; font-weight: 600">{if n.day.is_empty() { "No day listed".to_string() } else { n.day.clone() }}</div>
                                        <div class="m" style="font-size: 12px; color: var(--muted)">{n.at.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| if n.time.is_empty() { "No time listed".into() } else { n.time.clone() })}</div>
                                    </div>
                                    <div style="flex: 1 1 240px; min-width: 0">
                                        <div style="font-size: 13px; font-weight: 600; display: flex; gap: 6px; align-items: center; flex-wrap: wrap">
                                            {n.name.clone()}
                                            {n.flagged.then(|| view! { <span class="ss-tag ss-warn" title="The day or time in the sheet could not be read, so it is not on the calendar">"Schedule not understood"</span> })}
                                            {(n.schedule == "unscheduled").then(|| view! { <span class="ss-tag">"Unscheduled"</span> })}
                                        </div>
                                        <div style="font-size: 12px; color: var(--muted)">{[n.sponsor.clone(), n.location.clone(), n.type_.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")}</div>
                                    </div>
                                    <div class="m" style="flex: 1 1 150px; font-size: 12px; color: var(--ink-2); min-width: 0">{n.freqs.iter().map(|f| view! { <div>{f.text.clone()}{if f.label.is_empty() { String::new() } else { format!(" ({})", f.label) }}</div> }).collect_view()}</div>
                                    <button class=if n.following { "ss-btn" } else { "ss-btn ss-btn-primary" } style="width: 96px; justify-content: center" disabled=move || busy.get() == key aria-pressed=n.following.to_string() on:click=move |_| tg(n1.clone())>{if n.following { "Following" } else { "Follow" }}</button>
                                    {n.following.then(|| view! { <div style="flex-basis: 100%"><DirReminder net_key=n2.key.clone() note=note /></div> })}
                                </div> } }).collect_view()}
                        </div> }.into_any() },
                } }}
        </section>
    }
}

// ─── Side panels ─────────────────────────────────────────────────────────────
#[component]
fn Skeds(
    list: Vec<MyNet>,
    today: String,
    edit: Callback<i64>,
    note: Callback<String>,
) -> impl IntoView {
    let sort_key = |n: &MyNet| {
        format!(
            "{} {}",
            if is_iso_date(&n.recurrence) {
                n.recurrence.clone()
            } else {
                "9".into()
            },
            n.time
        )
    };
    let mut skeds: Vec<MyNet> = list
        .iter()
        .filter(|n| n.kind == "sked" && !(is_iso_date(&n.recurrence) && n.recurrence < today))
        .cloned()
        .collect();
    skeds.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    let nets: Vec<MyNet> = list.iter().filter(|n| n.kind == "net").cloned().collect();
    let when = {
        let today = today.clone();
        move |r: &str| {
            if is_iso_date(r) {
                if span(&today, r) >= 0 && span(&today, r) < 7 {
                    format!("{} {}", &DAY_NAMES[wday(r)][..3], dnum(r))
                } else {
                    short(r)
                }
            } else {
                r.to_string()
            }
        }
    };
    let row = move |n: MyNet, right: AnyView| {
        let id = n.id;
        let call = if is_call(&n.name) {
            Some(n.name.trim().to_uppercase())
        } else {
            None
        };
        let freqs: Vec<String> = if n.freq.is_empty() {
            vec![]
        } else {
            vec![n.freq.clone()]
        };
        view! { <div style="border-top: 1px solid var(--line); padding-bottom: 9px"><button type="button" on:click=move |_| edit.run(id) title=format!("Edit {}", n.name) style="display: flex; gap: 12px; padding: 9px 0; border: 0; background: none; font: inherit; color: inherit; text-align: left; cursor: pointer; width: 100%; align-items: flex-start">
            <div style="width: 74px; flex: 0 0 auto"><div style="font-size: 13px; font-weight: 600">{when(&n.recurrence)}</div><div class="m" style="font-size: 12px; color: var(--muted)">{if n.time.is_empty() { "Any time".to_string() } else { n.time.clone() }}</div></div>
            <div style="flex: 1; min-width: 0"><div class=if n.kind == "sked" { "m" } else { "" } style="font-size: 13px; font-weight: 600">{n.name.clone()}</div><div style="font-size: 12px; color: var(--muted)">{[format!("{} {}", n.freq, n.mode).trim().to_string(), n.notes.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")}</div></div>
            {right}
        </button>
        {match call { Some(c) => view! { <TuneLog freqs=freqs mode=n.mode.clone() call=c name=n.name.clone() note=note /> }.into_any(), None => view! { <TuneLog freqs=freqs mode=n.mode.clone() name=n.name.clone() note=note /> }.into_any() }}
        </div> }
    };
    view! {
        <section class="ss-panel" aria-label="Skeds" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 4px">
            <h2 style="margin-bottom: 8px">"Skeds"</h2>
            {skeds.is_empty().then(|| view! { <div class="ss-empty" style="padding: 12px 0">"No skeds yet. New sked adds one."</div> })}
            {skeds.iter().cloned().map(|s| { let r = if s.status.is_empty() { view! { <span></span> }.into_any() } else { view! { <span class=status_cls(&s.status)>{status_word(&s.status)}</span> }.into_any() }; row(s, r) }).collect_view()}
            {(!nets.is_empty()).then(|| view! {
                <h2 style="margin: 14px 0 8px">"Your nets"</h2>
                {nets.iter().cloned().map(|n| { let r = view! { <span class=if n.following { "ss-tag ss-info" } else { "ss-tag" }>{if n.following { "On calendar" } else { "Hidden" }}</span> }.into_any(); row(n, r) }).collect_view()}
            })}
        </section>
    }
}

#[component]
fn Hamfests(list: Vec<Hamfest>, source: SourceState) -> impl IntoView {
    let all = RwSignal::new(false);
    let total = list.len();
    let dates = |h: &Hamfest| match (&h.start, &h.end) {
        (Some(s), Some(e)) if e != s => format!(
            "{} - {}",
            short(s),
            if e.get(5..7) == s.get(5..7) {
                dnum(e).to_string()
            } else {
                short(e)
            }
        ),
        (Some(s), _) => short(s),
        _ => h.date_text.clone(),
    };
    let list2 = list.clone();
    view! {
        <section class="ss-panel" aria-label="Upcoming hamfests" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 4px">
            <h2 style="margin-bottom: 2px">"Upcoming hamfests"</h2>
            <div style="font-size: 12px; color: var(--muted); margin-bottom: 6px">{source_line(&source, "hamfest list")}</div>
            {(list.is_empty() && source.ok_at.as_ref().map_or(false, |x| !x.is_empty())).then(|| view! { <div class="ss-empty" style="padding: 12px 0">"No upcoming hamfests in the list."</div> })}
            {move || list2.iter().take(if all.get() { usize::MAX } else { 6 }).map(|h| view! {
                <div style="display: flex; gap: 12px; padding: 9px 0; border-top: 1px solid var(--line); align-items: flex-start">
                    <div style="width: 74px; flex: 0 0 auto">
                        <div style="font-size: 13px; font-weight: 600">{dates(h)}</div>
                        <div class="m" style="font-size: 12px; color: var(--muted)">{h.start.as_ref().map(|s| s.chars().take(4).collect::<String>())}</div>
                    </div>
                    <div style="flex: 1; min-width: 0">
                        <div style=format!("font-size: 13px; font-weight: 600; {}", if h.cancelled { "text-decoration: line-through" } else { "" })>
                            {match h.link.as_ref().filter(|l| !l.is_empty()) { Some(l) => view! { <a href=l.clone() target="_blank" rel="noreferrer" style="color: inherit">{h.name.clone()}</a> }.into_any(), None => view! { {h.name.clone()} }.into_any() }}
                        </div>
                        <div style="font-size: 12px; color: var(--muted)">{[h.location.clone(), h.state.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")}{if h.price.is_empty() { String::new() } else { format!(" · {}", h.price) }}</div>
                        {(h.cancelled && !h.comment.is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--muted)">{h.comment.clone()}</div> })}
                    </div>
                    {h.cancelled.then(|| view! { <span class="ss-tag ss-bad">"Canceled"</span> })}
                </div> }).collect_view()}
            {(total > 6).then(|| view! { <button class="ss-btn" style="align-self: flex-start; margin-top: 6px" on:click=move |_| all.update(|a| *a = !*a)>{move || if all.get() { "Show fewer".to_string() } else { format!("Show all {total}") }}</button> })}
        </section>
    }
}

// ─── Up next ─────────────────────────────────────────────────────────────────
/// "On now", "In 25 min", "In 2 h 10 min", else the day and time.
fn when_text(e: &CalEvent, now: f64, today: &str) -> String {
    let t = e
        .start
        .as_ref()
        .map(|s| js_sys::Date::parse(s))
        .unwrap_or(f64::NAN);
    if !t.is_finite() {
        return if e.date == today {
            "Today".into()
        } else {
            short(&e.date)
        };
    }
    let min = ((t - now) / 60_000.0).round() as i64;
    if min <= 0 {
        return "On now".into();
    }
    if min < 60 {
        return format!("In {min} min");
    }
    if min < 180 {
        return format!("In {} h {} min", min / 60, min % 60);
    }
    // the calendar has not answered yet: no "today" to say it against
    if today.is_empty() {
        return format!("{} {}", short(&e.date), s_of(&e.time))
            .trim()
            .to_string();
    }
    let day = if e.date == today {
        "Today".to_string()
    } else if e.date == add_days(today, 1) {
        "Tomorrow".into()
    } else {
        DAY_NAMES[wday(&e.date)].to_string()
    };
    format!("{day} {}", s_of(&e.time)).trim().to_string()
}

#[component]
fn UpNext(now: Signal<f64>, today: Signal<String>, note: Callback<String>) -> impl IntoView {
    let tick = Memo::new(move |_| (now.get() / 60_000.0).floor() as i64);
    let next = use_load(move || {
        tick.get();
        async { next_all(5).await }
    });
    view! {
        <section class="ss-panel" aria-label="Up next" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <div style="display: flex; align-items: baseline; gap: 2px 8px; flex-wrap: wrap">
                <h2 style="margin: 0; font-size: 17px; white-space: nowrap">"Up next"</h2>
                <span style="font-size: 12px; color: var(--muted)">"The next nets in the directory and your own, each at its next time"</span>
            </div>
            {move || { let s = next.state.get(); match (s.data, s.error) {
                (None, Some(e)) => view! { <Failed error=e retry=next.reloader() /> }.into_any(),
                (None, None) => view! { <Loading what="Loading the next nets" /> }.into_any(),
                (Some(list), _) => if list.is_empty() { view! { <div style="font-size: 13px; color: var(--muted)">"No nets in the next two days."</div> }.into_any() } else {
                    let (nw, td) = (now.get(), today.get());
                    list.into_iter().map(|e| { let w = when_text(&e, nw, &td); let on_now = w == "On now"; let freqs: Vec<String> = if !e.freqs.is_empty() { e.freqs.clone() } else { e.freq.clone().into_iter().collect() };
                        view! { <div style=format!("{BOX}; display: flex; gap: 12px; align-items: center; flex-wrap: wrap")>
                            <div style="flex: 1 1 220px; min-width: 0">
                                <div style="display: flex; gap: 8px; align-items: baseline; flex-wrap: wrap">
                                    <span style=format!("font-size: 13px; font-weight: 600; color: {}; min-width: 84px", if on_now { "var(--good-ink)" } else { "var(--info-ink)" })>{w}</span>
                                    <span style="font-size: 15px; font-weight: 600">{if e.kind == "sked" { format!("Sked · {}", e.title) } else { e.title.clone() }}</span>
                                    {e.following.then(|| view! { <span class="ss-tag ss-good">"Following"</span> })}
                                    {e.cancelled.then(|| view! { <span class="ss-tag ss-bad">"Canceled"</span> })}
                                </div>
                                <div style="font-size: 12px; color: var(--ink-2); margin-top: 2px">{[s_of(&e.freq), s_of(&e.mode), s_of(&e.sponsor)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")}</div>
                            </div>
                            <TuneLog freqs=freqs mode=s_of(&e.mode).to_string() name=e.title.clone() note=note />
                        </div> } }).collect_view().into_any() },
            } }}
        </section>
    }
}

// ─── Screen ──────────────────────────────────────────────────────────────────
#[component]
pub fn Nets() -> impl IntoView {
    let range = RwSignal::new("Week".to_string());
    let anchor = RwSignal::new(None::<String>);
    let browse = RwSignal::new(None::<bool>); // None: the directory until a net is followed
    let form = RwSignal::new(None::<FormState>);
    let sel_id = RwSignal::new(None::<String>);
    let set_msg = Callback::new(|t: String| say(t, Tone::Info));
    let now = RwSignal::new(now_ms());
    every(60_000, move || now.set(now_ms()));

    let from = Memo::new(move |_| {
        anchor.get().map(|a| {
            if range.get() == "Week" {
                monday(&a)
            } else {
                month_start(&a)
            }
        })
    });
    let to = Memo::new(move |_| {
        from.get().map(|f| {
            if range.get() == "Week" {
                add_days(&f, 6)
            } else {
                month_end(&f)
            }
        })
    });
    let cal = use_load(move || {
        let (f, t, r) = (from.get(), to.get(), range.get());
        async move {
            match f {
                Some(f) => calendar(&f, &t.unwrap_or_default(), "").await,
                None => calendar("", "", if r == "Week" { "week" } else { "month" }).await,
            }
        }
    });
    let mine_l = use_load(|| mine());
    let ham = use_load(|| hamfests(true));
    let dir_all = use_load(move || {
        browse.get();
        async { directory("", "", "").await }
    });
    // directory nets followed and own nets on the calendar; only when there is a directory to follow from
    let followed = Memo::new(move |_| {
        let d = dir_all.state.get().data?;
        let m = mine_l.state.get().data?;
        if d.nets.is_empty() {
            return None;
        }
        Some(
            d.nets.iter().filter(|x| x.following).count()
                + m.iter().filter(|x| x.kind == "net" && x.following).count(),
        )
    });
    let deciding = Memo::new(move |_| {
        let (d, m) = (dir_all.state.get(), mine_l.state.get());
        browse.get().is_none()
            && anchor.get().is_none()
            && ((d.loading && d.data.is_none()) || (m.loading && m.data.is_none()))
    });
    let browsing = Memo::new(move |_| browse.get().unwrap_or(followed.get() == Some(0)));
    // The first load asks the server for "this week", so today follows the server's zone (and its demo clock).
    Effect::new(move |_| {
        if anchor.get().is_none() {
            if let Some(c) = cal.state.get().data {
                anchor.set(Some(c.today));
            }
        }
    });
    let refresh = Callback::new(move |_: ()| {
        cal.reload();
        mine_l.reload();
    });
    let c = Memo::new(move |_| cal.state.get().data);
    let today = Signal::derive(move || c.get().map(|c| c.today).unwrap_or_default());
    let days = Memo::new(move |_| {
        let mut out = vec![];
        if let Some(c) = c.get() {
            let mut d = c.from.clone();
            while d <= c.to && out.len() < 400 {
                out.push(d.clone());
                d = add_days(&d, 1);
            }
        }
        out
    });
    let by_day = Memo::new(move |_| {
        let evs: Vec<CalEvent> = c
            .get()
            .map(|c| {
                c.events
                    .into_iter()
                    .filter(|e| e.kind != "contest")
                    .collect()
            })
            .unwrap_or_default();
        days.get()
            .into_iter()
            .map(|d| {
                let it = items_for(&d, &evs);
                (d, it)
            })
            .collect::<Vec<_>>()
    });
    // Default selection: the next net or sked from now, else the first thing in view.
    let sel = Memo::new(move |_| {
        let all: Vec<Item> = by_day.get().into_iter().flat_map(|x| x.1).collect();
        let (nw, td) = (now.get(), today.get());
        let id = sel_id.get();
        all.iter()
            .find(|i| Some(&i.id) == id.as_ref())
            .cloned()
            .or_else(|| {
                all.iter()
                    .find(|i| {
                        i.e.as_ref().map_or(false, |e| {
                            (i.kind == "net" || i.kind == "sked")
                                && match e.start.as_ref().filter(|s| !s.is_empty()) {
                                    Some(s) => js_sys::Date::parse(s) > nw - 3_600_000.0,
                                    None => e.date >= td,
                                }
                        })
                    })
                    .cloned()
            })
            .or_else(|| {
                all.iter()
                    .find(|i| i.kind == "net" || i.kind == "sked")
                    .cloned()
            })
            .or_else(|| {
                all.iter()
                    .find(|i| {
                        i.e.as_ref()
                            .map(|e| e.end_date.clone().unwrap_or(e.date.clone()))
                            .or(i.day.clone())
                            .unwrap_or_default()
                            >= td
                    })
                    .cloned()
            })
    });
    let sel_key = Memo::new(move |_| sel.get().map(|s| s.id));
    let step = move |dir: i64| {
        let Some(a) = anchor.get_untracked() else {
            return;
        };
        sel_id.set(None);
        anchor.set(Some(if range.get_untracked() == "Week" {
            add_days(&a, 7 * dir)
        } else {
            month_start(&add_days(&month_start(&a), if dir > 0 { 32 } else { -1 }))
        }));
    };
    let edit = Callback::new(move |id: i64| {
        if let Some(n) = mine_l
            .state
            .get_untracked()
            .data
            .and_then(|l| l.into_iter().find(|x| x.id == id))
        {
            form.set(Some(FormState {
                kind: n.kind.clone(),
                net: Some(n),
            }));
            browse.set(Some(false));
            let o = web_sys::ScrollToOptions::new();
            o.set_top(0.0);
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            win().scroll_to_with_scroll_to_options(&o);
        }
    });
    let pick = Callback::new(move |it: Item| {
        sel_id.set(Some(it.id));
        if win()
            .inner_width()
            .ok()
            .and_then(|w| w.as_f64())
            .unwrap_or(1000.0)
            <= 760.0
        {
            after(0, || {
                if let Some(el) = doc().get_element_by_id("nets-detail") {
                    let o = web_sys::ScrollIntoViewOptions::new();
                    o.set_behavior(web_sys::ScrollBehavior::Smooth);
                    o.set_block(web_sys::ScrollLogicalPosition::Start);
                    el.scroll_into_view_with_scroll_into_view_options(&o);
                }
            });
        }
    });
    let lead = Memo::new(move |_| {
        c.get()
            .filter(|_| range.get() == "Month")
            .map(|c| (wday(&c.from) + 6) % 7)
            .unwrap_or(0)
    });
    let range_opts = opts(&["Week", "Month"]);
    let on_range = Callback::new(move |r: String| {
        range.set(r);
        sel_id.set(None);
    });
    view! {
        <style>".nets-week { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 8px; }
            .nets-month { display: grid; grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 6px; min-width: 680px; }
            .nets-side { flex: 0 1 380px; min-width: min(300px, 100%); display: flex; flex-direction: column; gap: 16px; }
            @media (max-width: 760px) { .nets-week { grid-template-columns: 1fr; } .nets-week > div { min-height: 0 !important; } .nets-side { flex: 1 1 100%; } }"</style>
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Nets & Skeds"</h1>
            {move || (!browsing.get()).then(|| view! { <Seg label="Range" value=Signal::derive(move || range.get()) options=range_opts.clone() on_change=on_range large=true /> })}
            {move || (!browsing.get()).then(|| c.get().map(|c| { let r = range.get().to_lowercase(); let (r1, r2) = (r.clone(), r.clone()); let (today_c, in_range) = (c.today.clone(), !(c.today < c.from || c.today > c.to)); view! {
                <span style="display: inline-flex; align-items: center; gap: 6px">
                    <button class="ss-btn" style="padding: 0 10px" aria-label=format!("Previous {r1}") on:click=move |_| step(-1)>"‹"</button>
                    <button class="ss-btn" style="padding: 0 10px" aria-label=format!("Next {r2}") on:click=move |_| step(1)>"›"</button>
                    {(!in_range).then(|| view! { <button class="ss-btn" on:click=move |_| { anchor.set(Some(today_c.clone())); sel_id.set(None); }>"Today"</button> })}
                </span>
                <span style="font-size: 14px; color: var(--muted)">{range_label(range.get() == "Month", &c.from, &c.to)}" · "{zone_label(&c.zone)}</span>
            } }))}
            <div style="flex: 1"></div>
            <button class="ss-btn" aria-pressed=move || browsing.get().to_string() on:click=move |_| { let b = browsing.get_untracked(); if b { refresh.run(()); } browse.set(Some(!b)); form.set(None); }>{move || if browsing.get() { "Back to calendar" } else { "Browse directory" }}</button>
            <button class="ss-btn" on:click=move |_| { form.set(Some(FormState { kind: "net".into(), net: None })); browse.set(Some(false)); }>"New net"</button>
            <button class="ss-btn ss-btn-primary" on:click=move |_| { form.set(Some(FormState { kind: "sked".into(), net: None })); browse.set(Some(false)); }>"New sked"</button>
        </header>
        {move || form.get().map(|f| { let key = format!("{}-{}", f.kind, f.net.as_ref().map(|n| n.id.to_string()).unwrap_or("new".into())); let _ = key; view! { <NetForm st=f today=today.get_untracked() cancel=Callback::new(move |_| form.set(None)) done=Callback::new(move |m: String| { form.set(None); set_msg.run(m); refresh.run(()); }) /> } })}
        {move || (!browsing.get() && followed.get() == Some(0)).then(|| { let n = dir_all.state.get().data.map(|d| d.nets.len()).unwrap_or(0); view! {
            <section class="ss-panel" aria-label="Follow nets" style="padding: 14px 16px; display: flex; gap: 12px; align-items: center; flex-wrap: wrap; background: var(--accent-soft)">
                <div style="flex: 1 1 280px"><div style="font-size: 15px; font-weight: 600">"You do not follow any nets yet"</div>
                    <div style="font-size: 13px; color: var(--ink-2); margin-top: 2px">"The directory lists "{n}" nets in the area. The ones you follow show up here with their times, a Tune button and a reminder."</div></div>
                <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { browse.set(Some(true)); form.set(None); }>"Choose nets to follow"</button>
            </section> } })}
        {move || form.get().is_none().then(|| view! { <UpNext now=now.into() today=today note=set_msg /> })}
        {move || if deciding.get() { view! { <Loading what="Loading the nets" /> }.into_any() }
            else if browsing.get() { view! {
                <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
                    <div style="flex: 1 1 560px; min-width: 0"><Directory note=set_msg /></div>
                    <div class="nets-side">{move || { let s = ham.state.get(); match (s.data, s.error) { (_, Some(e)) if false => view! { <Failed error=e retry=ham.reloader() /> }.into_any(), (Some(h), _) => view! { <Hamfests list=h.hamfests source=h.source /> }.into_any(), (None, Some(e)) => view! { <Failed error=e retry=ham.reloader() /> }.into_any(), _ => txt("") } }}</div>
                </div> }.into_any() }
            else { let s = cal.state.get(); match (c.get(), s.error) {
                (_, Some(e)) if c.get().is_none() => view! { <Failed error=e retry=cal.reloader() /> }.into_any(),
                (None, _) => view! { <Loading what="Loading the calendar" /> }.into_any(),
                (Some(c), _) => view! {
                    {if range.get() == "Week" { view! {
                        <section class="ss-panel nets-week" aria-label="Week" style="padding: 12px">
                            {by_day.get().into_iter().map(|(d, items)| { let is_today = d == c.today; let dd = d.clone();
                                view! { <div style=format!("display: flex; flex-direction: column; gap: 6px; min-height: 230px; border-radius: var(--radius-lg); padding: 8px; background: {}; min-width: 0", if is_today { "var(--accent-soft)" } else { "var(--sunken)" })>
                                    <div style="display: flex; align-items: baseline; gap: 6px; padding: 0 2px 4px">
                                        <span class="ss-label">{DOW[(wday(&dd) + 6) % 7]}</span>
                                        <span style=format!("font-size: 17px; font-weight: {}; color: {}", if is_today { 700 } else { 600 }, if is_today { "var(--info-ink)" } else { "var(--ink)" })>{dnum(&dd)}</span>
                                    </div>
                                    {items.into_iter().map(|it| { let id = it.id.clone(); view! { <EventButton it=it on=Signal::derive(move || sel_key.get().as_ref() == Some(&id)) pick=pick /> } }).collect_view()}
                                </div> } }).collect_view()}
                        </section> }.into_any() } else { view! {
                        <section class="ss-panel" aria-label="Month" style="padding: 12px; overflow-x: auto">
                            <div class="nets-month">
                                {DOW.iter().map(|d| view! { <span class="ss-label" style="padding: 0 4px">{*d}</span> }).collect_view()}
                                {(0..lead.get()).map(|_| view! { <div></div> }).collect_view()}
                                {by_day.get().into_iter().map(|(d, items)| { let is_today = d == c.today;
                                    view! { <div style=format!("display: flex; flex-direction: column; gap: 4px; min-height: 92px; border-radius: var(--radius-md); padding: 6px; background: {}; min-width: 0", if is_today { "var(--accent-soft)" } else { "var(--sunken)" })>
                                        <span style=format!("font-size: 13px; font-weight: {}; color: {}", if is_today { 700 } else { 600 }, if is_today { "var(--info-ink)" } else { "var(--ink)" })>{dnum(&d)}</span>
                                        {items.into_iter().map(|it| { let id = it.id.clone(); view! { <EventButton it=it on=Signal::derive(move || sel_key.get().as_ref() == Some(&id)) pick=pick compact=true /> } }).collect_view()}
                                    </div> } }).collect_view()}
                            </div>
                        </section> }.into_any() }}
                    {(!c.directory.configured).then(|| view! { <div style="font-size: 12px; color: var(--muted)">"No net directory is configured, so only your own nets and skeds can go on the calendar."</div> })}
                }.into_any() } } }
        {move || (!browsing.get() && !deciding.get()).then(|| view! {
            <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
                {move || c.get().map(|cl| { let _ = sel_key.get(); detail(sel.get_untracked(), cl, now.into(), refresh, set_msg, edit) })}
                <div class="nets-side">
                    {move || { let s = mine_l.state.get(); match (s.data, s.error) { (Some(l), _) => view! { <Skeds list=l today=today.get() edit=edit note=set_msg /> }.into_any(), (None, Some(e)) => view! { <Failed error=e retry=mine_l.reloader() /> }.into_any(), _ => txt("") } }}
                    {move || { let s = ham.state.get(); match (s.data, s.error) { (Some(h), _) => view! { <Hamfests list=h.hamfests source=h.source /> }.into_any(), (None, Some(e)) => view! { <Failed error=e retry=ham.reloader() /> }.into_any(), _ => txt("") } }}
                </div>
            </div> })}
    }
}
