//! Station Computer: the paired station apps (station/ in the repo) that run rigctld and WSJT-X beside the radio, what
//! each found (serial ports, sound devices, WSJT-X, hamlib), how its jobs are, its version against this server's, and
//! the radio and sound devices it should use (/api/station/*) (web/src/screens/Station.tsx).
use crate::{
    api::setup::{self, Agent},
    components::stationpair::{StartWsjtx, StationPair},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

const BAUDS: [i64; 6] = [4800, 9600, 19200, 38400, 57600, 115200];
const JOBS: [(&str, &str, &str); 4] = [
    (
        "drive",
        "Transmit audio level",
        "Keeps ALC low by setting the radio sound card's playback level.",
    ),
    (
        "noise",
        "Receive noise meter",
        "Listens to the receive audio for the Noise page. Receive only.",
    ),
    (
        "vna",
        "NanoVNA",
        "Runs the Antennas page's sweeps when a NanoVNA is plugged in.",
    ),
    (
        "clock",
        "Radio clock",
        "Sets the radio's clock when it is more than 2 minutes off.",
    ),
];
const CIV_MODELS: [(&str, &str, &str); 8] = [
    ("IC-735", "IC-735", "04"),
    ("IC-275", "IC-275A/E/H", "10"),
    ("IC-375", "IC-375A", "12"),
    ("IC-475", "IC-475A/E/H", "14"),
    ("IC-575", "IC-575A/H", "16"),
    ("IC-1275", "IC-1275A/E", "18"),
    ("IC-R7000", "IC-R7000", "08"),
    ("IC-R7100", "IC-R7100", "34"),
];

fn s_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}
fn i_of(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(|x| x.as_i64())
}
fn put(c: &mut Value, path: &[&str], v: Option<Value>) {
    let mut cur = c;
    for k in &path[..path.len() - 1] {
        // settings of a shape this page does not know are not indexed into
        if !cur.is_object() {
            *cur = json!({});
        }
        if !cur.get(*k).map_or(false, |x| x.is_object()) {
            cur[*k] = json!({});
        }
        cur = &mut cur[*k];
    }
    let last = path[path.len() - 1];
    if !cur.is_object() {
        *cur = json!({});
    }
    match v {
        Some(v) => {
            cur[last] = v;
        }
        None => {
            if let Some(o) = cur.as_object_mut() {
                o.remove(last);
            }
        }
    }
}
fn lbl_col(flex: &str) -> String {
    format!("display: flex; flex-direction: column; gap: 4px; flex: {flex}")
}
fn strs(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

#[component]
fn JobLine(jobs: Value) -> impl IntoView {
    let list: Vec<(String, Value)> = jobs
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    if list.is_empty() {
        return view! { <span class="ss-muted">"No report yet"</span> }.into_any();
    }
    view! { <span style="display: inline-flex; gap: 6px; flex-wrap: wrap">{list.into_iter().map(|(k, j)| { let st = s_of(&j, "state"); let cls = if st == "ok" { "ss-tag ss-good" } else if st == "off" || st == "waiting" { "ss-tag" } else { "ss-tag ss-warn" }; view! { <span class=cls title=s_of(&j, "detail")>{k}": "{st}</span> } }).collect_view()}</span> }.into_any()
}

/// A CI-V bus (CT-17) with old Icoms on one serial port; each radio gets a rigctld port the Rigs page can use.
#[component]
fn CivFields(a: Agent, c: RwSignal<Value>) -> impl IntoView {
    let serial: Vec<Value> = a
        .devices
        .get("serial")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let host = a
        .addresses
        .first()
        .cloned()
        .or(a.host.clone())
        .unwrap_or("this computer".into());
    let id = a.id;
    let a2 = a.clone();
    view! {
        <fieldset style="border: 0; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 10px">
            <legend class="ss-label" style="margin-bottom: 6px">"CI-V BUS (old Icoms on one interface, such as a CT-17)"</legend>
            {move || { let civ = c.get().get("civ").cloned().filter(|x| x.is_object());
                match civ {
                    None => view! { <div><button class="ss-btn" type="button" on:click=move |_| c.update(|v| put(v, &["civ"], Some(json!({ "port": "", "radios": [] }))))>"Add a CI-V bus"</button></div> }.into_any(),
                    Some(civ) => {
                        let radios: Vec<Value> = civ.get("radios").and_then(|r| r.as_array()).cloned().unwrap_or_default();
                        let next_port = { let r2 = radios.clone(); let rp = c.get().get("radio").and_then(|r| i_of(r, "rigctldPort")).unwrap_or(4532); move || { let mut p = 4533; while r2.iter().any(|r| i_of(r, "tcp") == Some(p)) || p == rp { p += 1; } p } };
                        let serial = serial.clone(); let a = a2.clone(); let host = host.clone();
                        view! {
                            <div style="display: flex; gap: 10px; flex-wrap: wrap; align-items: flex-end">
                                <label style=lbl_col("1 1 200px")><span class="ss-label">"Serial port"</span>
                                    <input class="ss-input m" list=format!("civports-{id}") prop:value=s_of(&civ, "port") on:change=move |e| { let v = value_of(&e); c.update(|x| put(x, &["civ", "port"], Some(json!(v)))); } placeholder=if serial.is_empty() { "COM9 or /dev/serial/by-id/..." } else { "Choose or type" } />
                                    <datalist id=format!("civports-{id}")>{serial.iter().map(|s| view! { <option value=s_of(s, "path")>{s_of(s, "name")}</option> }).collect_view()}</datalist></label>
                                <label style=lbl_col("0 1 110px")><span class="ss-label">"Baud"</span>
                                    <select class="ss-input" prop:value=i_of(&civ, "baud").unwrap_or(1200).to_string() on:change=move |e| { let v: i64 = value_of(&e).parse().unwrap_or(1200); c.update(|x| put(x, &["civ", "baud"], Some(json!(v)))); }>{[300, 1200, 4800, 9600, 19200].iter().map(|b| view! { <option value=b.to_string() selected=i_of(&civ, "baud").unwrap_or(1200) == *b>{*b}</option> }).collect_view()}</select></label>
                                <button class="ss-btn" type="button" on:click=move |_| c.update(|x| put(x, &["civ"], None))>"Remove the bus"</button>
                            </div>
                            {radios.iter().cloned().enumerate().map(|(i, r)| {
                                let tcp = i_of(&r, "tcp").unwrap_or(0); let model = s_of(&r, "model");
                                let st = a.civ.get("radios").and_then(|x| x.as_array()).and_then(|l| l.iter().find(|x| i_of(x, "tcp") == Some(tcp) && s_of(x, "model") == model).cloned());
                                let set_r = move |k: &'static str, v: Option<Value>| c.update(|x| { if let Some(o) = x.pointer_mut(&format!("/civ/radios/{i}")).filter(|o| o.is_object()) { match v { Some(v) => { o[k] = v; } None => { if let Some(m) = o.as_object_mut() { m.remove(k); } } } } });
                                let ph = CIV_MODELS.iter().find(|m| m.0 == model).map(|m| m.2).unwrap_or("");
                                let status: AnyView = match &st { None => view! { <span class="ss-muted">"Saved settings reach the station app within a minute"</span> }.into_any(),
                                    Some(s) => match s.get("answering").and_then(|x| x.as_bool()) { Some(true) => view! { <span class="ss-tag ss-good">"Answering"</span> }.into_any(), Some(false) => view! { <span style="color: var(--warn-ink)">"Not answering"{Some(s_of(s, "detail")).filter(|d| !d.is_empty()).map(|d| format!(": {d}"))}</span> }.into_any(), None => view! { <span class="ss-muted">"Not asked yet"</span> }.into_any() } };
                                let (m1, m2) = (model.clone(), model.clone());
                                view! { <div style="display: flex; gap: 10px; flex-wrap: wrap; align-items: flex-end">
                                    <label style=lbl_col("1 1 160px")><span class="ss-label">"Radio"</span><select class="ss-input" prop:value=model.clone() on:change=move |e| set_r("model", Some(json!(value_of(&e))))>{CIV_MODELS.iter().map(|m| view! { <option value=m.0 selected=m.0 == m1>{m.1}</option> }).collect_view()}</select></label>
                                    <label style=lbl_col("0 1 110px")><span class="ss-label">"CI-V address"</span><input class="ss-input m" prop:value=s_of(&r, "address") placeholder=ph on:input=move |e| { let v = value_of(&e); set_r("address", if v.is_empty() { None } else { Some(json!(v)) }) } /></label>
                                    <label style=lbl_col("0 1 110px")><span class="ss-label">"rigctld port"</span><input class="ss-input m" type="number" prop:value=tcp on:input=move |e| set_r("tcp", Some(json!(value_of(&e).parse::<i64>().unwrap_or(0))))/></label>
                                    <span style="flex: 2 1 220px; font-size: 13px; padding-bottom: 8px">{status}<span class="ss-muted">" · Rigs page address "{host.clone()}":"{tcp}</span></span>
                                    <button class="ss-btn" type="button" aria-label=format!("Remove {m2}") on:click=move |_| c.update(|x| { if let Some(l) = x.pointer_mut("/civ/radios").and_then(|l| l.as_array_mut()) { if i < l.len() { l.remove(i); } } })>"Remove"</button>
                                </div> } }).collect_view()}
                            <div><button class="ss-btn" type="button" on:click=move |_| { let p = next_port(); c.update(|x| { if let Some(l) = x.pointer_mut("/civ/radios").and_then(|l| l.as_array_mut()) { l.push(json!({ "model": "IC-R7100", "tcp": p })); } }); }>"Add a radio on this bus"</button></div>
                            <span class="ss-muted" style="font-size: 12px">"Frequency, mode, memories and the S-meter (where the radio has one) over CI-V. Nothing on this bus can transmit. Turn CI-V transceive off on each radio and give every radio its own address."</span>
                        }.into_any()
                    }
                } }}
        </fieldset>
    }
}

#[component]
fn AgentCard(a: Agent, server: String, on_change: Callback<()>) -> impl IntoView {
    let c = RwSignal::new(a.config.clone());
    let name = RwSignal::new(a.name.clone());
    let err = RwSignal::new(String::new());
    let filter = RwSignal::new(String::new());
    let id = a.id;
    let radio_i = move |k: &str| c.get().get("radio").and_then(|r| i_of(r, k));
    let radio_s = move |k: &str| c.get().get("radio").map(|r| s_of(r, k)).unwrap_or_default();
    let set_radio = move |k: &'static str, v: Option<Value>| {
        c.update(|x| {
            if !x.get("radio").map_or(false, |r| r.is_object()) {
                x["radio"] = json!({ "model": 0, "port": "" });
            }
            put(x, &["radio", k], v)
        })
    };
    let models = a.models.clone().unwrap_or_default();
    let has_models = !models.is_empty();
    let (m2, name_a, name_b) = (models.clone(), a.name.clone(), a.name.clone());
    let save = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        err.set(String::new());
        let mut config = c.get_untracked();
        match config.get("radio").cloned() {
            Some(r) if i_of(&r, "model").unwrap_or(0) != 0 => {
                let p = s_of(&r, "port").trim().to_string();
                put(&mut config, &["radio", "port"], Some(json!(p)));
            }
            _ => put(&mut config, &["radio"], None),
        }
        let nm = name.get_untracked();
        spawn_local(async move {
            match setup::update_agent(id, &nm, &config).await {
                Ok(_) => {
                    say(
                        format!("{nm} saved. The station app picks it up within a minute."),
                        Tone::Ok,
                    );
                    on_change.srun(());
                }
                Err(x) => err.sset(x.message),
            }
        });
    };
    let unpair = move |_| {
        let nm = name_a.clone();
        spawn_local(async move {
            if !confirm(ask_body(
                &format!("Unpair {nm}?"),
                "Its station app stops being able to talk to this server until it is paired again.",
                "Unpair",
                true,
            ))
            .await
            {
                return;
            }
            match setup::unpair(id).await {
                Ok(_) => on_change.srun(()),
                Err(x) => say(x.message, Tone::Bad),
            }
        });
    };
    let serial: Vec<Value> = a
        .devices
        .get("serial")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let wsj = a.wsjtx.clone();
    let wsjtx_line: AnyView = if wsj.get("found").and_then(|x| x.as_bool()).unwrap_or(false) {
        let v = Some(s_of(&wsj, "version"))
            .filter(|v| !v.is_empty())
            .unwrap_or("found".into());
        view! { <span>{v}{if wsj.get("running").and_then(|x| x.as_bool()).unwrap_or(false) { " · running" } else { " · not running" }}</span> }.into_any()
    } else {
        view! { <span><span style="color: var(--warn-ink)">"Not found: install WSJT-X"</span></span> }
            .into_any()
    };
    let show_start = a.online
        && wsj.get("found").and_then(|x| x.as_bool()).unwrap_or(false)
        && !wsj
            .get("running")
            .and_then(|x| x.as_bool())
            .unwrap_or(false)
        && a.config
            .get("wsjtx")
            .and_then(|w| w.get("manage"))
            .and_then(|x| x.as_bool())
            != Some(false)
        && a.radio
            .get("present")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
    let hl = if a
        .hamlib
        .get("found")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
    {
        view! { <dd>{Some(s_of(&a.hamlib, "version")).filter(|v| !v.is_empty()).unwrap_or("found".into())}</dd> }.into_any()
    } else {
        view! { <dd><span style="color: var(--warn-ink)">"rigctld not found"</span></dd> }
            .into_any()
    };
    let present = a
        .radio
        .get("present")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let radio_line = format!(
        "{}{}",
        if present {
            if a.radio
                .get("answering")
                .and_then(|x| x.as_bool())
                .unwrap_or(false)
            {
                "Connected and answering"
            } else {
                "Connected, not answering"
            }
        } else {
            "Not connected (off or unplugged)"
        },
        Some(s_of(&a.radio, "detail"))
            .filter(|d| !d.is_empty())
            .map(|d| format!(" · {d}"))
            .unwrap_or_default()
    );
    let plat = match a.platform.as_deref() {
        Some("win32") => "Windows".to_string(),
        Some("linux") => "Linux".into(),
        Some(p) => p.to_string(),
        None => "?".into(),
    };
    let upd = a.update.clone();
    let ver = format!(
        "{}{}",
        a.version
            .as_ref()
            .map(|v| format!("Version {v}"))
            .unwrap_or("Version unknown".into()),
        if !a.up_to_date {
            format!(
                " · server is {server}{}",
                Some(s_of(&upd, "state"))
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(", {s}"))
                    .unwrap_or_default()
            )
        } else {
            String::new()
        }
    );
    let devs = |k: &str| strs(&a.devices, k);
    let (play, cap) = (devs("playback"), devs("capture"));
    let a_civ = a.clone();
    view! {
        <form class="ss-panel" aria-label=name_b on:submit=save style="padding: 16px 18px; display: flex; flex-direction: column; gap: 14px">
            <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap">
                <input class="ss-input" aria-label="Name" prop:value=move || name.get() on:input=move |e| name.set(value_of(&e)) style="font-weight: 600; font-size: 15px; flex: 0 1 240px" />
                <span class=if a.online { "ss-tag ss-good" } else { "ss-tag ss-bad" }>{if a.online { "Online".to_string() } else if a.last_seen.is_some() { format!("Last seen {}", ago(a.last_seen.as_deref())) } else { "Never seen".into() }}</span>
                <span class="ss-tag">{plat}{a.host.as_ref().map(|h| format!(" · {h}"))}</span>
                <span class=if a.up_to_date { "ss-tag" } else { "ss-tag ss-warn" } title=Some(s_of(&upd, "detail")).filter(|t| !t.is_empty())>{ver}</span>
            </div>
            <dl class="ss-kv" style="grid-template-columns: 110px 1fr; gap: 6px 12px">
                <dt>"WSJT-X"</dt><dd style="display: flex; flex-direction: column; gap: 6px">{wsjtx_line}{show_start.then(|| view! { <StartWsjtx compact=true /> })}</dd>
                <dt>"hamlib"</dt>{hl}
                <dt>"Radio"</dt><dd>{radio_line}</dd>
                <dt>"Jobs"</dt><dd><JobLine jobs=a.jobs.clone() /></dd>
            </dl>
            {(!a.problems.is_empty()).then(|| view! { <ul style="margin: 0; padding-left: 18px; color: var(--warn-ink)">{a.problems.iter().map(|p| view! { <li>{p.clone()}</li> }).collect_view()}</ul> })}
            <fieldset style="border: 0; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 10px">
                <legend class="ss-label" style="margin-bottom: 6px">"RADIO (hamlib rigctld on this computer)"</legend>
                <div style="display: flex; gap: 10px; flex-wrap: wrap">
                    <label style=lbl_col("2 1 260px")><span class="ss-label">"Model"</span>
                        {if has_models { let ms = m2.clone(); view! {
                            <input class="ss-input" placeholder="Type to search, for example IC-7300" prop:value=move || filter.get() on:input=move |e| filter.set(value_of(&e)) aria-label="Search radio models" />
                            <select class="ss-input" prop:value=move || radio_i("model").filter(|m| *m != 0).map(|m| m.to_string()).unwrap_or_default() on:change=move |e| set_radio("model", Some(json!(value_of(&e).parse::<i64>().unwrap_or(0)))) aria-label="Radio model">
                                <option value="">{let ms = ms.clone(); move || radio_i("model").and_then(|m| ms.iter().find(|x| x.model == m).map(|x| format!("{} {}", x.maker, x.name))).unwrap_or("Choose the radio".into())}</option>
                                {let ms = ms.clone(); move || { let f = filter.get().to_lowercase(); ms.iter().filter(|m| f.is_empty() || format!("{} {} {}", m.maker, m.name, m.model).to_lowercase().contains(&f)).take(200).map(|m| view! { <option value=m.model.to_string()>{format!("{} {} ({})", m.maker, m.name, m.model)}</option> }).collect_view() }}
                            </select> }.into_any() } else { view! { <input class="ss-input m" type="number" placeholder="hamlib model number" prop:value=move || radio_i("model").filter(|m| *m != 0).map(|m| m.to_string()).unwrap_or_default() on:input=move |e| set_radio("model", Some(json!(value_of(&e).parse::<i64>().unwrap_or(0)))) /> }.into_any() }}
                    </label>
                    <label style=lbl_col("1 1 200px")><span class="ss-label">"Serial port"</span>
                        <input class="ss-input m" list=format!("ports-{id}") prop:value=move || radio_s("port") on:input=move |e| set_radio("port", Some(json!(value_of(&e)))) placeholder=if serial.is_empty() { "COM6 or /dev/serial/by-id/..." } else { "Choose or type" } />
                        <datalist id=format!("ports-{id}")>{serial.iter().map(|s| view! { <option value=s_of(s, "path")>{s_of(s, "name")}</option> }).collect_view()}</datalist></label>
                    <label style=lbl_col("0 1 110px")><span class="ss-label">"Baud"</span>
                        <select class="ss-input" prop:value=move || radio_i("baud").unwrap_or(19200).to_string() on:change=move |e| set_radio("baud", Some(json!(value_of(&e).parse::<i64>().unwrap_or(19200))))>{BAUDS.iter().map(|b| view! { <option value=b.to_string() selected=*b == 19200>{*b}</option> }).collect_view()}</select></label>
                    <label style=lbl_col("0 1 110px")><span class="ss-label">"CI-V address"</span>
                        <input class="ss-input m" placeholder="Icom only" prop:value=move || radio_s("civ") on:input=move |e| { let v = value_of(&e); set_radio("civ", if v.is_empty() { None } else { Some(json!(v)) }) } /></label>
                </div>
            </fieldset>
            <CivFields a=a_civ c=c />
            <div style="display: flex; gap: 10px; flex-wrap: wrap">
                {[("playback", "Sound to the radio (transmit)", play), ("capture", "Sound from the radio (receive)", cap)].into_iter().map(|(k, label, devs)| view! {
                    <label style=lbl_col("1 1 260px")><span class="ss-label">{label}</span>
                        <select class="ss-input" prop:value=move || c.get().get("audio").map(|x| s_of(x, k)).unwrap_or_default() on:change=move |e| { let v = value_of(&e); c.update(|x| put(x, &["audio", k], if v.is_empty() { None } else { Some(json!(v)) })); }>
                            <option value="">{if devs.is_empty() { "No devices reported yet" } else { "Choose a device" }}</option>
                            {devs.iter().map(|d| view! { <option value=d.clone()>{d.clone()}</option> }).collect_view()}</select></label> }).collect_view()}
            </div>
            <div style="display: flex; flex-direction: column; gap: 6px">
                <label class="ss-check" style="display: flex; gap: 8px; align-items: center"><input type="checkbox" prop:checked=move || c.get().get("wsjtx").and_then(|w| w.get("manage")).and_then(|x| x.as_bool()) != Some(false) on:change=move |e| { let v = checked_of(&e); c.update(|x| put(x, &["wsjtx", "manage"], Some(json!(v)))); } />" Start WSJT-X and rigctld when the radio is connected, stop them when it goes"</label>
                {JOBS.iter().map(|(k, label, help)| view! { <label class="ss-check" style="display: flex; gap: 8px; align-items: center" title=*help><input type="checkbox" prop:checked=move || c.get().get("jobs").and_then(|w| w.get(*k)).and_then(|x| x.as_bool()) != Some(false) on:change=move |e| { let v = checked_of(&e); c.update(|x| put(x, &["jobs", k], Some(json!(v)))); } />" "{*label}" "<span class="ss-muted" style="font-size: 12px">{*help}</span></label> }).collect_view()}
                <label class="ss-check" style="display: flex; gap: 8px; align-items: center"><input type="checkbox" prop:checked=move || c.get().get("autoUpdate").and_then(|x| x.as_bool()) != Some(false) on:change=move |e| { let v = checked_of(&e); c.update(|x| put(x, &["autoUpdate"], Some(json!(v)))); } />" Update to this server's version by itself, only when nothing has transmitted for 30 minutes"</label>
            </div>
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" style="color: var(--bad-ink); font-size: 13px">{e}</div> }) }}
            <div style="display: flex; gap: 10px"><button class="ss-btn ss-btn-primary" type="submit">"Save"</button><button class="ss-btn" type="button" on:click=unpair>"Unpair"</button></div>
        </form>
    }
}

#[component]
pub fn Station() -> impl IntoView {
    let load = use_poll(|| setup::agents(), 15_000);
    view! {
        <div style="display: flex; flex-direction: column; gap: 18px; max-width: 900px">
            <PageHeader title="Station Computer" sub="The computer beside the radio: it runs rigctld and WSJT-X and does what WSJT-X's network link cannot." />
            {move || { let s = load.state.get(); s.error.filter(|_| s.data.is_none()).map(|e| view! { <Failed error=e retry=load.reloader() /> }) }}
            {move || { let s = load.state.get(); (s.data.is_none() && s.error.is_none()).then(|| view! { <Loading /> }) }}
            {move || load.state.get().data.map(|d| { let srv = d.server.version.clone(); let n_ = d.agents.len();
                view! {
                    {d.agents.into_iter().map(|a| view! { <AgentCard a=a server=srv.clone() on_change=load.reloader() /> }).collect_view()}
                    <section class="ss-panel" aria-label="Pair a station computer" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                        <h2 style="margin: 0; font-size: 15px">{if n_ > 0 { "Pair another station computer" } else { "Pair the station computer" }}</h2>
                        <StationPair />
                    </section> } })}
        </div>
    }
}
