//! The boxes of a QSO, shared by adding one and changing one (web/src/components/log/fields.tsx).
use super::list::band_name;
use crate::{
    api::{self, logentry::Defaults},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// The ADIF bands and their edges in MHz (the server's table is src/qso.ts).
pub const BAND_EDGES: &[(&str, f64, f64)] = &[
    ("160M", 1.8, 2.0),
    ("80M", 3.5, 4.0),
    ("60M", 5.06, 5.45),
    ("40M", 7.0, 7.3),
    ("30M", 10.1, 10.15),
    ("20M", 14.0, 14.35),
    ("17M", 18.068, 18.168),
    ("15M", 21.0, 21.45),
    ("12M", 24.89, 24.99),
    ("10M", 28.0, 29.7),
    ("6M", 50.0, 54.0),
    ("4M", 70.0, 71.0),
    ("2M", 144.0, 148.0),
    ("1.25M", 222.0, 225.0),
    ("70CM", 420.0, 450.0),
    ("33CM", 902.0, 928.0),
    ("23CM", 1240.0, 1300.0),
    ("13CM", 2300.0, 2450.0),
    ("9CM", 3300.0, 3500.0),
    ("6CM", 5650.0, 5925.0),
    ("3CM", 10000.0, 10500.0),
];
pub fn band_of_mhz(mhz: f64) -> &'static str {
    BAND_EDGES
        .iter()
        .find(|(_, lo, hi)| mhz >= *lo && mhz <= *hi)
        .map(|b| b.0)
        .unwrap_or("")
}
/// Modes to pick from; the server files each one under its ADIF mode and submode.
pub const MODE_LIST: &[&str] = &[
    "USB", "LSB", "CW", "AM", "FM", "FT8", "FT4", "RTTY", "PSK31", "JS8", "JT65", "Q65", "MSK144",
    "FST4", "OLIVIA", "SSTV", "DMR", "C4FM", "DSTAR", "FREEDV", "SSB",
];
/// The usual report for a mode, filled in when a QSO is added.
pub fn usual_rst(m: &str) -> &'static str {
    if m == "CW" || m == "RTTY" {
        "599"
    } else if [
        "USB", "LSB", "SSB", "AM", "FM", "DMR", "C4FM", "DSTAR", "FREEDV",
    ]
    .contains(&m)
    {
        "59"
    } else {
        ""
    }
}

/// "1432", "932" and "14:32" as "14:32" (seconds kept); "" when it is not a time.
pub fn parse_time(text: &str) -> String {
    let t = text.trim();
    if !t.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return String::new();
    }
    let digits = |s: &str, n: usize| {
        s.len() >= n && s.is_char_boundary(n) && s[..n].chars().all(|c| c.is_ascii_digit())
    };
    for hl in [2usize, 1] {
        if !digits(t, hl) {
            continue;
        }
        let h = &t[..hl];
        let mut r = &t[hl..];
        if let Some(x) = r.strip_prefix(':') {
            r = x;
        }
        if !digits(r, 2) {
            continue;
        }
        let m = &r[..2];
        let mut r = &r[2..];
        let mut sec = None;
        if !r.is_empty() {
            if let Some(x) = r.strip_prefix(':') {
                r = x;
            }
            if !digits(r, 2) || r.len() != 2 {
                continue;
            }
            sec = Some(r);
        }
        let (hn, mn, sn): (u32, u32, u32) = (
            h.parse().unwrap_or(99),
            m.parse().unwrap_or(99),
            sec.map(|s| s.parse().unwrap_or(99)).unwrap_or(0),
        );
        if hn > 23 || mn > 59 || sn > 59 {
            return String::new();
        }
        return format!(
            "{:02}:{}{}",
            hn,
            m,
            sec.map(|s| format!(":{s}")).unwrap_or_default()
        );
    }
    String::new()
}
/// A UTC date and time as the local day and hour, for "that was Tue evening here".
pub fn local_words(date: &str, time: &str) -> String {
    let t = if time.len() == 5 {
        format!("{time}:00")
    } else {
        time.to_string()
    };
    let ms = js_sys::Date::parse(&format!("{date}T{t}Z"));
    if ms.is_nan() {
        return String::new();
    }
    intl(
        ms,
        "en-US",
        r#"{"weekday":"short","month":"short","day":"numeric","hour":"numeric","minute":"2-digit"}"#,
    )
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Values {
    pub call: String,
    pub date: String,
    pub time: String,
    pub band: String,
    pub mode: String,
    pub freq: String,
    pub rst_sent: String,
    pub rst_rcvd: String,
    pub grid: String,
    pub name: String,
    pub qth: String,
    pub state: String,
    pub comment: String,
    pub power: String,
    pub rig: String,
    pub antenna: String,
}
impl Values {
    pub fn get(&self, k: &str) -> String {
        match k {
            "call" => &self.call,
            "date" => &self.date,
            "time" => &self.time,
            "band" => &self.band,
            "mode" => &self.mode,
            "freq" => &self.freq,
            "rstSent" => &self.rst_sent,
            "rstRcvd" => &self.rst_rcvd,
            "grid" => &self.grid,
            "name" => &self.name,
            "qth" => &self.qth,
            "state" => &self.state,
            "comment" => &self.comment,
            "power" => &self.power,
            "rig" => &self.rig,
            "antenna" => &self.antenna,
            _ => return String::new(),
        }
        .clone()
    }
    pub fn put(&mut self, k: &str, v: String) {
        match k {
            "call" => self.call = v,
            "date" => self.date = v,
            "time" => self.time = v,
            "band" => self.band = v,
            "mode" => self.mode = v,
            "freq" => self.freq = v,
            "rstSent" => self.rst_sent = v,
            "rstRcvd" => self.rst_rcvd = v,
            "grid" => self.grid = v,
            "name" => self.name = v,
            "qth" => self.qth = v,
            "state" => self.state = v,
            "comment" => self.comment = v,
            "power" => self.power = v,
            "rig" => self.rig = v,
            "antenna" => self.antenna = v,
            _ => {}
        }
    }
}
pub type Patch = Vec<(&'static str, String)>;

fn label(text: &'static str, style: &str, input: impl IntoView + 'static) -> impl IntoView {
    view! { <label style=format!("display: flex; flex-direction: column; gap: 5px; min-width: 0; {style}")><span class="ss-label">{text}</span>{input}</label> }
}
fn pick(values: Vec<String>, now: &str) -> Vec<String> {
    if !now.is_empty() && !values.iter().any(|v| v == now) {
        let mut o = vec![now.to_string()];
        o.extend(values);
        o
    } else {
        values
    }
}

/// My rig, power and antenna. `defaults`: what the station fills in when a box is left alone.
#[component]
pub fn MineFields(
    v: RwSignal<Values>,
    set: Callback<Patch>,
    #[prop(into)] defaults: Signal<Option<Defaults>>,
) -> impl IntoView {
    let rigs = use_load(|| async { Ok(api::rigs::list().await.unwrap_or_default()) });
    let ants = use_load(|| async { Ok(api::rigs::antennas().await.unwrap_or_default()) });
    let rig_names = move || {
        rigs.state
            .get()
            .data
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.kind == "transceiver")
            .map(|r| {
                (
                    if r.model.is_empty() {
                        r.name.clone()
                    } else {
                        r.model.clone()
                    },
                    r.name.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    view! {
        {label("Rig", "", view! { <select class="ss-input" prop:value=move || v.get().rig on:change=move |e| set.run(vec![("rig", value_of(&e))])>
            <option value="">{move || defaults.get().filter(|d| !d.rig.is_empty()).map(|d| format!("{} (station)", d.rig)).unwrap_or("Station's own".into())}</option>
            {move || { let cur = v.get().rig; let names = rig_names(); (!cur.is_empty() && !names.iter().any(|r| r.0 == cur)).then(|| view! { <option value=cur.clone()>{cur.clone()}</option> }) }}
            {move || rig_names().into_iter().map(|(val, text)| view! { <option value=val.clone() selected=move || v.get().rig == val>{text}</option> }).collect_view()}
        </select> })}
        {label("Power, W", "", view! { <input class="ss-input m" inputmode="decimal" prop:value=move || v.get().power on:input=move |e| set.run(vec![("power", value_of(&e))]) /> })}
        {label("Antenna", "", view! { <select class="ss-input" prop:value=move || v.get().antenna on:change=move |e| set.run(vec![("antenna", value_of(&e))])>
            <option value="">{move || defaults.get().filter(|d| !d.antenna.is_empty()).map(|d| format!("{} (station)", d.antenna)).unwrap_or("Station's own".into())}</option>
            {move || { let mut names: Vec<String> = vec![]; for a in ants.state.get().data.unwrap_or_default() { if !names.contains(&a.name) { names.push(a.name); } }
                pick(names, &v.get().antenna).into_iter().map(|a| { let a2 = a.clone(); view! { <option selected=move || v.get().antenna == a2>{a}</option> } }).collect_view() }}
        </select> })}
    }
}

/// Every box. `defaults` as in MineFields.
#[component]
pub fn QsoFields(
    v: RwSignal<Values>,
    set: Callback<Patch>,
    #[prop(into)] defaults: Signal<Option<Defaults>>,
    #[prop(optional)] autofocus: bool,
) -> impl IntoView {
    let text = move |k: &'static str,
                     name: &'static str,
                     style: &'static str,
                     cls: &'static str,
                     upper: bool,
                     extra: Option<&'static str>| {
        label(
            name,
            style,
            view! {
            <input class=cls autocomplete="off" spellcheck="false" maxlength=extra prop:value=move || v.get().get(k) on:input=move |e| { let x = value_of(&e); set.run(vec![(k, if upper { x.to_uppercase() } else { x })]); } /> },
        )
    };
    // React's autoFocus calls focus() on every mount; the browser's autofocus attribute only works once per page
    let call_box = NodeRef::<leptos::html::Input>::new();
    if autofocus {
        call_box.on_load(|el| {
            let _ = el.focus();
        });
    }
    let set_freq = move |t: String| {
        let mhz = api::rigs::parse_mhz(&t);
        let b = mhz.map(band_of_mhz).unwrap_or("");
        set.run(if b.is_empty() {
            vec![("freq", t)]
        } else {
            vec![("freq", t), ("band", b.to_string())]
        });
    };
    let set_band = move |b: String| {
        let mhz = api::rigs::parse_mhz(&v.get_untracked().freq);
        set.run(if mhz.map_or(false, |m| band_of_mhz(m) != b) {
            vec![("band", b), ("freq", String::new())]
        } else {
            vec![("band", b)]
        });
    };
    let t = move || parse_time(&v.get().time);
    let bad_time = move || v.get().time.trim().len() >= 4 && t().is_empty();
    let local = move || {
        let x = v.get();
        let tt = t();
        if !x.date.is_empty() && !tt.is_empty() {
            local_words(&x.date, &tt)
        } else {
            String::new()
        }
    };
    view! {
        {label("Callsign", "grid-column: span 2", view! { <input class="ss-input m" autocomplete="off" spellcheck="false" node_ref=call_box prop:value=move || v.get().call on:input=move |e| set.run(vec![("call", value_of(&e).to_uppercase().split_whitespace().collect::<String>())]) /> })}
        {label("UTC date", "", view! { <input class="ss-input m" type="date" autocomplete="off" style="padding: 0 8px" prop:value=move || v.get().date on:input=move |e| set.run(vec![("date", value_of(&e))]) /> })}
        {label("UTC time", "", view! { <input class="ss-input m" autocomplete="off" inputmode="numeric" placeholder="14:32" prop:value=move || v.get().time aria-invalid=move || bad_time().to_string()
            on:input=move |e| set.run(vec![("time", value_of(&e))]) on:blur=move |_| { let tt = t(); if !tt.is_empty() && tt != v.get_untracked().time { set.run(vec![("time", tt)]); } } /> })}
        <div style=move || format!("grid-column: 1 / -1; font-size: 12px; color: {}; margin-top: -6px", if bad_time() { "var(--warn-ink)" } else { "var(--muted)" })>
            {move || if bad_time() { "Time as 14:32, in UTC.".to_string() } else if !local().is_empty() { format!("{} your time.", local()) } else { "Date and time are UTC.".to_string() }}</div>
        {label("MHz", "", view! { <input class="ss-input m" autocomplete="off" inputmode="decimal" placeholder="14.205" prop:value=move || v.get().freq on:input=move |e| set_freq(value_of(&e)) /> })}
        {label("Band", "", view! { <select class="ss-input" prop:value=move || v.get().band on:change=move |e| set_band(value_of(&e))>
            <option value="">"Pick"</option>
            {move || pick(BAND_EDGES.iter().map(|b| b.0.to_string()).collect(), &v.get().band).into_iter().map(|b| { let b2 = b.clone(); view! { <option value=b.clone() selected=move || v.get().band == b2>{band_name(&b)}</option> } }).collect_view()}</select> })}
        {label("Mode", "", view! { <select class="ss-input" prop:value=move || v.get().mode on:change=move |e| set.run(vec![("mode", value_of(&e))])>
            <option value="">"Pick"</option>
            {move || pick(MODE_LIST.iter().map(|m| m.to_string()).collect(), &v.get().mode).into_iter().map(|m| { let m2 = m.clone(); view! { <option selected=move || v.get().mode == m2>{m}</option> } }).collect_view()}</select> })}
        {text("rstSent", "RST sent", "", "ss-input m", false, None)}
        {text("rstRcvd", "RST rcvd", "", "ss-input m", false, None)}
        {text("name", "Name", "grid-column: span 2", "ss-input", false, None)}
        {text("grid", "Grid", "", "ss-input m", false, None)}
        {text("qth", "QTH", "", "ss-input", false, None)}
        {text("state", "State", "", "ss-input m", true, Some("3"))}
        <MineFields v=v set=set defaults=defaults />
        {text("comment", "Comment", "grid-column: 1 / -1", "ss-input", false, None)}
    }
}

pub const FIELD_GRID: &str = "display: grid; grid-template-columns: repeat(auto-fill,minmax(136px,1fr)); gap: 12px; align-items: start";
