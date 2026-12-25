//! Rigs: the station's real rig inventory (database), with live frequency, mode, S meter, power and SWR from hamlib's
//! rigctld (usually on the shack Pi) for rigs set to control = rigctld. Manual rigs are logged by name.
//! Port of web/src/screens/Rigs.tsx.
//!
//! Radio-affecting requests (the same as React, with the same conditions):
//!   - `Tune` form submit: POST /api/rigs/{id}/set  (Rigs.tsx:194-206, here `tune_go`). Only when the rig is online
//!     with a frequency (liveBox, Rigs.tsx:305), and the typed values parse (Rigs.tsx:196-200).
//!   - power alone: POST /api/rigs/{id}/set {power}, asked again on 409 up to 4 times (rigs.ts:146, api/rigs.rs set_power).
//!   - Make active: POST /api/rigs/{id}/activate (Rigs.tsx:383), only for a non accessory rig that is not active.
//! Inventory writes (no radio): POST /api/rigs, PUT /api/rigs/{id}, DELETE /api/rigs/{id} (after a confirm).
use crate::{
    api::rigs::{self, Antenna, Rig, RigState},
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const G: &str = "var(--data-green)";
const N: &str = "var(--line-strong)";
const Y: &str = "var(--data-orange)";
const TILE: &str = "background: var(--sunken); border-radius: 10px; padding: 10px 12px";
const FLD: &str = "display: flex; flex-direction: column; gap: 4px";
const MODES: &[&str] = &[
    "USB", "LSB", "CW", "CWR", "AM", "FM", "RTTY", "PKTUSB", "PKTLSB", "PKTFM",
];

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Ctl,
    Manual,
    Acc,
}
const GROUPS: [(Group, &str, &str); 3] = [
    (Group::Ctl, "Computer controlled", "rigctld on the shack Pi"),
    (Group::Manual, "Manual", "Picked when logging"),
    (Group::Acc, "Accessories", "Logged as part of chain"),
];
fn group_of(r: &Rig) -> Group {
    if r.kind == "accessory" {
        Group::Acc
    } else if r.control == "rigctld" {
        Group::Ctl
    } else {
        Group::Manual
    }
}
fn kind_name(k: &str) -> String {
    match k {
        "transceiver" => "Transceiver",
        "receiver" => "Receiver",
        "accessory" => "Accessory",
        o => o,
    }
    .to_string()
}
fn list_state(r: &Rig, s: Option<&RigState>) -> (String, &'static str) {
    if r.kind == "accessory" {
        return ("Accessory".into(), N);
    }
    if r.control != "rigctld" {
        return ("Manual".into(), N);
    }
    if s.map_or(false, |s| s.unreachable) {
        return ("Server not answering".into(), Y);
    }
    if r.rigctld.is_empty() || s.map_or(false, |s| s.status == "unconfigured") {
        return ("No address".into(), Y);
    }
    if let Some(s) = s {
        if s.status == "online" {
            if let Some(f) = s.freq.filter(|f| *f != 0.0) {
                return (
                    format!(
                        "{}{}",
                        fmt_freq(f),
                        s.mode
                            .as_deref()
                            .filter(|m| !m.is_empty())
                            .map(|m| format!(" {m}"))
                            .unwrap_or_default()
                    ),
                    G,
                );
            }
        }
        if s.status == "offline" {
            return ("Offline".into(), N);
        }
    }
    ("Connecting".into(), N)
}
fn short_date(iso: &str) -> String {
    intl(
        js_sys::Date::parse(iso),
        "en-US",
        r#"{"month":"short","day":"2-digit","timeZone":"UTC"}"#,
    )
}

// ── the form's draft: every field as typed ──
type Draft = BTreeMap<&'static str, String>;
const KEYS: &[&str] = &[
    "name",
    "maker",
    "model",
    "kind",
    "control",
    "rigctld",
    "hamlibModel",
    "civ",
    "maxPower",
    "bands",
    "modes",
    "channels",
    "coverage",
    "notes",
    "hardware",
    "firmware",
    "firmwareDate",
    "bootloader",
    "serial",
    "cable",
    "serviceNotes",
    "nameLen",
    "tx",
    "memModes",
    "ctcss",
    "dcs",
    "tones",
    "split",
    "maxOffsetMhz",
    "steps",
    "scanLists",
    "powers",
    "programming",
    "banks",
    "bankSize",
    "bankWord",
    "numberFrom",
    "bankInLabel",
    "settings",
];
fn blank() -> Draft {
    let mut d: Draft = KEYS.iter().map(|k| (*k, String::new())).collect();
    d.insert("kind", "transceiver".into());
    d.insert("control", "manual".into());
    d.insert("numberFrom", "1".into());
    d.insert("bankInLabel", "yes".into());
    d
}
fn yn(v: Option<bool>) -> String {
    match v {
        None => "",
        Some(true) => "yes",
        Some(false) => "no",
    }
    .into()
}
fn from_yn(v: &str) -> Value {
    match v {
        "yes" => json!(true),
        "no" => json!(false),
        _ => Value::Null,
    }
}
/// JS `String(number)`.
fn js_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
fn opt_num(x: Option<f64>) -> String {
    x.map(js_num).unwrap_or_default()
}
fn opt_int(x: Option<i64>) -> String {
    x.map(|x| x.to_string()).unwrap_or_default()
}
/// Channel settings as typed, one per line: "power: High, Low".
fn settings_text(o: &BTreeMap<String, Vec<String>>) -> String {
    o.iter()
        .map(|(k, v)| format!("{k}: {}", v.join(", ")))
        .collect::<Vec<_>>()
        .join("\n")
}
fn settings_from(t: &str) -> Value {
    let mut m = Map::new();
    for l in t.split('\n') {
        let mut p = l.split(':');
        let k = p.next().unwrap_or("").trim();
        if k.is_empty() {
            continue;
        }
        let rest: Vec<&str> = p.collect();
        let vals: Vec<Value> = rest
            .join(":")
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .map(|x| json!(x))
            .collect();
        m.insert(k.to_string(), Value::Array(vals));
    }
    Value::Object(m)
}
fn to_draft(r: &Rig) -> Draft {
    let p = &r.profile;
    let mut d = blank();
    let mut set = |k: &'static str, v: String| {
        d.insert(k, v);
    };
    set("name", r.name.clone());
    set("maker", r.maker.clone());
    set("model", r.model.clone());
    set("kind", r.kind.clone());
    set("control", r.control.clone());
    set("rigctld", r.rigctld.clone());
    set("hamlibModel", opt_int(r.hamlib_model));
    set("civ", r.civ.clone());
    set("maxPower", opt_num(r.max_power));
    set("bands", r.bands.join(", "));
    set("modes", r.modes.join(", "));
    set("channels", opt_int(r.channels));
    set("coverage", r.coverage.clone());
    set("notes", r.notes.clone());
    set("hardware", r.hardware.clone());
    set("firmware", r.firmware.clone());
    set("firmwareDate", r.firmware_date.clone());
    set("bootloader", r.bootloader.clone());
    set("serial", r.serial.clone());
    set("cable", r.cable.clone());
    set("serviceNotes", r.service_notes.clone());
    set("nameLen", opt_int(p.name_len));
    set("tx", p.tx.clone());
    set("memModes", p.mem_modes.join(", "));
    set("ctcss", yn(p.ctcss));
    set("dcs", yn(p.dcs));
    set(
        "tones",
        p.tones
            .iter()
            .map(|x| js_num(*x))
            .collect::<Vec<_>>()
            .join(", "),
    );
    set("split", yn(p.split));
    set("maxOffsetMhz", opt_num(p.max_offset_mhz));
    set(
        "steps",
        p.steps
            .iter()
            .map(|x| js_num(*x))
            .collect::<Vec<_>>()
            .join(", "),
    );
    set("scanLists", opt_int(p.scan_lists));
    set("powers", p.powers.clone());
    set("programming", p.programming.clone());
    set("banks", p.banks.clone());
    set("bankSize", opt_int(p.bank_size));
    set("bankWord", p.bank_word.clone());
    set("numberFrom", p.number_from.unwrap_or(1).to_string());
    set(
        "bankInLabel",
        if p.bank_in_label == Some(false) {
            "no"
        } else {
            "yes"
        }
        .into(),
    );
    set("settings", settings_text(&p.settings));
    d
}
/// JS `Number(text)` as a JSON number, null for NaN.
fn num(t: &str) -> Value {
    match t.trim().parse::<f64>() {
        Ok(x) if x.is_finite() => {
            if x.fract() == 0.0 && x.abs() < 1e15 {
                json!(x as i64)
            } else {
                json!(x)
            }
        }
        _ => Value::Null,
    }
}
fn opt_n(t: &str) -> Value {
    if t.is_empty() { Value::Null } else { num(t) }
}
fn csv(t: &str) -> Vec<Value> {
    t.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| json!(s))
        .collect()
}
fn csv_pos(t: &str) -> Vec<Value> {
    t.split(',')
        .map(|x| num(x))
        .filter(|v| v.as_f64().map_or(false, |x| x > 0.0))
        .collect()
}
fn from_draft(d: &Draft) -> Value {
    let g = |k: &str| d.get(k).cloned().unwrap_or_default();
    let t = |k: &str| g(k).trim().to_string();
    json!({
        "name": t("name"), "maker": t("maker"), "model": t("model"), "kind": g("kind"), "control": g("control"), "rigctld": t("rigctld"),
        "hamlibModel": opt_n(&g("hamlibModel")), "civ": t("civ"), "maxPower": opt_n(&g("maxPower")),
        "bands": csv(&g("bands")), "modes": csv(&g("modes")),
        "channels": opt_n(&g("channels")), "coverage": t("coverage"), "notes": g("notes"),
        "hardware": t("hardware"), "firmware": t("firmware"), "firmwareDate": t("firmwareDate"), "bootloader": t("bootloader"), "serial": t("serial"), "cable": t("cable"), "serviceNotes": g("serviceNotes"),
        "profile": {
            "nameLen": opt_n(&g("nameLen")), "tx": t("tx"), "memModes": csv(&g("memModes")),
            "ctcss": from_yn(&g("ctcss")), "dcs": from_yn(&g("dcs")), "tones": csv_pos(&g("tones")), "split": from_yn(&g("split")), "maxOffsetMhz": opt_n(&g("maxOffsetMhz")),
            "steps": csv_pos(&g("steps")), "scanLists": opt_n(&g("scanLists")),
            "powers": t("powers"), "programming": t("programming"), "banks": t("banks"), "bankSize": opt_n(&g("bankSize")), "bankWord": t("bankWord"),
            "numberFrom": if g("numberFrom") == "0" { 0 } else { 1 }, "bankInLabel": g("bankInLabel") != "no",
            "settings": settings_from(&g("settings")),
        },
    })
}

fn select_view(
    d: RwSignal<Draft>,
    k: &'static str,
    options: &'static [(&'static str, &'static str)],
    disabled: Signal<bool>,
) -> impl IntoView {
    view! {
        <select class="ss-input" on:change=move |e| d.update(|m| { m.insert(k, value_of(&e)); }) disabled=move || disabled.get()>
            {options.iter().map(|(v, l)| { let v = *v; view! { <option value=v selected=move || d.with(|m| m.get(k).map(|x| x.as_str()) == Some(v))>{*l}</option> } }).collect_view()}
        </select>
    }
}

#[component]
fn RigForm(
    title: String,
    initial: Draft,
    #[prop(default = "name")] focus: &'static str,
    on_cancel: Callback<()>,
    /// Runs the save; the callback it is given is called with the error text ("" when it went through).
    on_save: Callback<(Draft, Callback<String>)>,
) -> impl IntoView {
    let d = RwSignal::new(initial.clone());
    let err = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let focus_ref = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if let Some(i) = focus_ref.get() {
            let _ = i.focus();
        }
    });
    let get = move |k: &'static str| d.with(|m| m.get(k).cloned().unwrap_or_default());
    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        busy.set(true);
        err.set(String::new());
        on_save.run((
            d.get_untracked(),
            Callback::new(move |m: String| {
                busy.set(false);
                err.set(m);
            }),
        ));
    };
    let input = move |k: &'static str,
                      label: &'static str,
                      ph: &'static str,
                      mode: &'static str| {
        let r = (k == focus).then_some(focus_ref);
        view! {
            <label style=format!("{FLD}; flex: 1 1 140px")><span class="ss-label">{label}</span>
                <input class="ss-input" node_ref=r.unwrap_or_default() prop:value=move || get(k) on:input=move |e| d.update(|m| { m.insert(k, value_of(&e)); }) placeholder=ph inputmode=(!mode.is_empty()).then_some(mode) /></label>
        }
    };
    let never = Signal::stored(false);
    let ctl = move || get("control") == "rigctld";
    let open_profile = !(initial["nameLen"].is_empty()
        && initial["memModes"].is_empty()
        && initial["banks"].is_empty());
    let open_ref = !(initial["firmware"].is_empty()
        && initial["hardware"].is_empty()
        && initial["serial"].is_empty());
    view! {
        <form class="ss-panel" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px" on:submit=submit>
            <h2>{title}</h2>
            <div style="display: flex; gap: 10px; flex-wrap: wrap">
                {input("name", "Name", "Yaesu FT-101E", "")}
                {input("maker", "Maker", "Yaesu", "")}
                {input("model", "Model", "FT-101E", "")}
            </div>
            <div style="display: flex; gap: 10px; flex-wrap: wrap">
                <label style=format!("{FLD}; flex: 1 1 140px")><span class="ss-label">"Kind"</span>
                    {select_view(d, "kind", &[("transceiver", "Transceiver"), ("receiver", "Receiver"), ("accessory", "Accessory")], never)}</label>
                <label style=format!("{FLD}; flex: 1 1 140px")><span class="ss-label">"Control"</span>
                    {select_view(d, "control", &[("rigctld", "Computer"), ("manual", "Manual"), ("none", "None")], never)}</label>
                {input("maxPower", "Max power (W)", "100", "decimal")}
            </div>
            {move || ctl().then(|| view! {
                <div style="display: flex; gap: 10px; flex-wrap: wrap">
                    {input("rigctld", "rigctld address", "shack-pi.lan:4532", "")}
                    {input("hamlibModel", "Hamlib model", "3070", "numeric")}
                    {input("civ", "Serial / CI-V", "CI-V 88h, 19200 baud", "")}
                </div>
            })}
            <div style="display: flex; gap: 10px; flex-wrap: wrap">
                {input("bands", "Bands", "80m, 40m, 20m", "")}
                {input("modes", "Modes", "SSB, CW", "")}
                {input("channels", "Memory channels", "99", "numeric")}
            </div>
            <div style="display: flex; gap: 10px; flex-wrap: wrap">
                {input("coverage", "Receives (MHz)", "0.03-199.999, 400-470", "")}
                {input("tx", "Transmits (MHz)", "144-148, 420-450", "")}
            </div>
            <details open=open_profile>
                <summary class="ss-label" style="cursor: pointer; padding: 4px 0">"Profile: what its channels can hold"</summary>
                <div style="display: flex; flex-direction: column; gap: 10px; padding-top: 8px">
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        {input("nameLen", "Name length", "10", "numeric")}
                        {input("memModes", "Modes a channel stores", "FM, NFM, AM, USB", "")}
                        {input("steps", "Steps (kHz)", "2.5, 5, 12.5, 25", "")}
                    </div>
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        {[("ctcss", "CTCSS"), ("dcs", "DCS"), ("split", "Split TX")].into_iter().map(|(k, l)| view! {
                            <label style=format!("{FLD}; flex: 1 1 100px")><span class="ss-label">{l}</span>
                                {select_view(d, k, &[("", "Not known"), ("yes", "Yes"), ("no", "No")], never)}</label>
                        }).collect_view()}
                        {input("maxOffsetMhz", "Largest offset (MHz)", "10", "decimal")}
                    </div>
                    {move || (get("ctcss") == "yes").then(|| view! {
                        <div style="display: flex; gap: 10px; flex-wrap: wrap">
                            {input("tones", "CTCSS tones it has (empty: all 50)", "67.0, 71.9, 74.4", "")}
                        </div>
                    })}
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        {input("banks", "Banks", "A-E", "")}
                        {input("bankSize", "Channels per bank", "99", "numeric")}
                        {input("bankWord", "Maker's word for bank", "memory group", "")}
                        {input("scanLists", "Scan lists", "3", "numeric")}
                    </div>
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        <label style=format!("{FLD}; flex: 1 1 160px")><span class="ss-label">"First channel shows as"</span>
                            {select_view(d, "numberFrom", &[("1", "1 (001)"), ("0", "0 (000)")], never)}</label>
                        <label style=format!("{FLD}; flex: 1 1 220px")><span class="ss-label">"The radio shows a channel as"</span>
                            {select_view(d, "bankInLabel", &[("yes", "Bank and number (A23)"), ("no", "Plain number (345)")], Signal::derive(move || get("banks").trim().is_empty()))}</label>
                    </div>
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        {input("powers", "Power levels", "High 5 W, Low 1 W", "")}
                        {input("programming", "How channels get in", "CHIRP, CI-V, front panel only", "")}
                    </div>
                    <label style=FLD><span class="ss-label">"Channel settings (one per line: name: value, value)"</span>
                        <textarea class="ss-input" rows="3" prop:value=move || get("settings") on:input=move |e| d.update(|m| { m.insert("settings", value_of(&e)); }) placeholder="power: High, Low\nscanLists: 1, 2, 3, 1+2" style="height: auto; font-family: inherit"></textarea></label>
                </div>
            </details>
            <details open=open_ref>
                <summary class="ss-label" style="cursor: pointer; padding: 4px 0">"For reference: hardware and firmware"</summary>
                <div style="display: flex; flex-direction: column; gap: 10px; padding-top: 8px">
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        {input("hardware", "Hardware", "board or revision", "")}
                        {input("firmware", "Firmware", "name and version", "")}
                        {input("firmwareDate", "Flashed", "YYYY-MM-DD", "")}
                    </div>
                    <div style="display: flex; gap: 10px; flex-wrap: wrap">
                        {input("bootloader", "Bootloader", "", "")}
                        {input("serial", "Serial number", "", "")}
                        {input("cable", "Programming cable and port", "", "")}
                    </div>
                    <label style=FLD><span class="ss-label">"Service notes"</span><textarea class="ss-input" rows="2" prop:value=move || get("serviceNotes") on:input=move |e| d.update(|m| { m.insert("serviceNotes", value_of(&e)); }) style="height: auto; font-family: inherit"></textarea></label>
                </div>
            </details>
            <label style=FLD><span class="ss-label">"Notes"</span><input class="ss-input" prop:value=move || get("notes") on:input=move |e| d.update(|m| { m.insert("notes", value_of(&e)); }) /></label>
            {move || (!err.get().is_empty()).then(|| view! { <div role="alert" style="font-size: 12px; color: var(--bad-ink)">{err.get()}</div> })}
            <div style="display: flex; gap: 8px; justify-content: flex-end">
                <button type="button" class="ss-btn" on:click=move |_| on_cancel.run(())>"Cancel"</button>
                <button type="submit" class="ss-btn ss-btn-primary" disabled=move || get("name").trim().is_empty() || busy.get()>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
            </div>
        </form>
    }
}

/// The Tune box of a live rig (Rigs.tsx:187-221).
#[component]
fn TuneBox(rig: Rig, live: RwSignal<std::collections::HashMap<i64, RigState>>) -> impl IntoView {
    let f = RwSignal::new(String::new());
    // '' = keep the radio's mode: a mode remembered from when the page opened must not be sent with every change
    let m = RwSignal::new(String::new());
    let w = RwSignal::new(String::new());
    let msg = RwSignal::new(String::new());
    let note = RwSignal::new(String::new());
    let (id, max_power) = (rig.id, rig.max_power.filter(|p| *p != 0.0));
    let state = move || live.get().get(&id).cloned().unwrap_or_default();
    // Rigs.tsx:194 go()
    let tune_go = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let ft = f.get_untracked();
        let mhz = if ft.trim().is_empty() {
            None
        } else {
            rigs::parse_mhz(&ft)
        };
        if !ft.trim().is_empty() && mhz.is_none() {
            msg.set(format!(
                "\"{ft}\" is not a frequency: type it in MHz, like 14.074"
            ));
            return;
        }
        let wt = w.get_untracked();
        let watts = if wt.trim().is_empty() {
            None
        } else {
            rigs::parse_watts(&wt)
        };
        if !wt.trim().is_empty() && watts.is_none() {
            msg.set(format!("\"{wt}\" is not a power: type watts, like 9.1"));
            return;
        }
        let mode = m.get_untracked();
        if mhz.is_none() && mode.is_empty() && watts.is_none() {
            msg.set("Type a frequency, pick a mode or type a power.".into());
            return;
        }
        spawn_local(async move {
            let ptt = live
                .get_untracked()
                .get(&id)
                .map_or(false, |s| s.ptt == Some(true));
            if mhz.is_none() && mode.is_empty() && watts.is_some() && ptt {
                note.set(format!(
                    "{} W goes in when the transmission ends.",
                    js_num(watts.unwrap())
                ));
            }
            let r = if mhz.is_none() && mode.is_empty() && watts.is_some() {
                rigs::set_power(&id.to_string(), watts.unwrap()).await
            } else {
                let mut v = Map::new();
                if let Some(x) = mhz {
                    v.insert("freq".into(), json!((x * 1e6).round() as i64));
                }
                if !mode.is_empty() {
                    v.insert("mode".into(), json!(mode));
                }
                if let Some(x) = watts {
                    v.insert("power".into(), json!(x));
                }
                rigs::set(&id.to_string(), &Value::Object(v)).await
            };
            match r {
                Ok(st) => {
                    msg.sset(String::new());
                    note.sset(st.notice.unwrap_or_default());
                    f.sset(String::new());
                    w.sset(String::new());
                    m.sset(String::new());
                }
                Err(x) => {
                    msg.sset(x.message);
                    note.sset(String::new());
                }
            }
        });
    };
    let keep = move || match state().mode.filter(|x| !x.is_empty()) {
        Some(m) => format!("Keep {m}"),
        None => "Keep".into(),
    };
    let ph = move || {
        state()
            .power
            .map(js_num)
            .unwrap_or_else(|| format!("1-{}", js_num(max_power.unwrap_or(0.0))))
    };
    view! {
        <form on:submit=tune_go style="display: flex; gap: 8px; align-items: flex-end; flex-wrap: wrap">
            <label style=format!("{FLD}; flex: 1 1 120px")><span class="ss-label">"Tune to (MHz)"</span><input class="ss-input m" inputmode="decimal" prop:value=move || f.get() on:input=move |e| f.set(value_of(&e)) placeholder="14.074" /></label>
            <label style=format!("{FLD}; flex: 0 1 110px")><span class="ss-label">"Mode"</span>
                <select class="ss-input" on:change=move |e| m.set(value_of(&e))>
                    <option value="" selected=move || m.get().is_empty()>{move || keep()}</option>
                    {MODES.iter().map(|x| view! { <option value=*x selected=move || m.get() == *x>{*x}</option> }).collect_view()}
                </select></label>
            {max_power.map(|_| view! { <label style=format!("{FLD}; flex: 0 1 90px")><span class="ss-label">"Power (W)"</span><input class="ss-input m" inputmode="decimal" prop:value=move || w.get() on:input=move |e| w.set(value_of(&e).chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect()) placeholder=ph /></label> })}
            <button type="submit" class="ss-btn">"Set"</button>
            {move || (!msg.get().is_empty()).then(|| view! { <span role="alert" style="font-size: 12px; color: var(--bad-ink); flex-basis: 100%">{msg.get()}</span> })}
            {move || (!note.get().is_empty() && msg.get().is_empty()).then(|| view! { <span role="status" style="font-size: 12px; color: var(--muted); flex-basis: 100%">{note.get()}</span> })}
        </form>
    }
}

fn kv_rows(sel: &Rig) -> Vec<(String, String, bool)> {
    let p = &sel.profile;
    let mut c: Vec<(String, String, bool)> = vec![];
    let mut add = |k: &str, v: String, mono: bool| c.push((k.to_string(), v, mono));
    add(
        "Control",
        match sel.control.as_str() {
            "rigctld" => "rigctld (hamlib)",
            "manual" => "Manual",
            _ => "None",
        }
        .into(),
        false,
    );
    if sel.control == "rigctld" {
        add(
            "rigctld",
            if sel.rigctld.is_empty() {
                "Not set".into()
            } else {
                sel.rigctld.clone()
            },
            !sel.rigctld.is_empty(),
        );
        add(
            "Hamlib model",
            sel.hamlib_model
                .map(|x| x.to_string())
                .unwrap_or("Not set".into()),
            true,
        );
    }
    if !sel.civ.is_empty() {
        add("Serial / CI-V", sel.civ.clone(), false);
    }
    if let Some(mp) = sel.max_power.filter(|x| *x != 0.0) {
        add("Max power", format!("{} W", js_num(mp)), true);
    }
    if !sel.bands.is_empty() {
        add("Bands", sel.bands.join(" "), false);
    }
    if !sel.modes.is_empty() {
        add("Modes", sel.modes.join(" "), false);
    }
    if let Some(ch) = sel.channels.filter(|x| *x != 0) {
        add("Memories", format!("{ch} channels"), true);
    }
    if !sel.coverage.is_empty() {
        add("Receives", format!("{} MHz", sel.coverage), true);
    }
    if !p.tx.is_empty() {
        add("Transmits", format!("{} MHz", p.tx), true);
    }
    if !p.banks.is_empty() {
        let first = p.banks.split(',').next().unwrap_or("");
        let last = p.banks.split(',').last().unwrap_or("");
        add(
            "Banks",
            format!(
                "{first}-{last} of {}{}",
                p.bank_size.map(|x| x.to_string()).unwrap_or_default(),
                if p.bank_word.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", p.bank_word)
                }
            ),
            false,
        );
    }
    if let Some(nl) = p.name_len {
        add(
            "Channel names",
            if nl != 0 {
                format!("{nl} characters")
            } else {
                "None".into()
            },
            true,
        );
    }
    if !p.mem_modes.is_empty() {
        add("Channel modes", p.mem_modes.join(" "), false);
    }
    for (k, v) in [("CTCSS", p.ctcss), ("DCS", p.dcs), ("Split TX", p.split)] {
        if let Some(v) = v {
            add(k, if v { "Yes" } else { "No" }.into(), false);
        }
    }
    if let Some(sl) = p.scan_lists.filter(|x| *x != 0) {
        add("Scan lists", sl.to_string(), true);
    }
    if !p.powers.is_empty() {
        add("Power levels", p.powers.clone(), false);
    }
    if !p.programming.is_empty() {
        add("Programmed by", p.programming.clone(), false);
    }
    let fw = [
        sel.firmware.clone(),
        if sel.firmware_date.is_empty() {
            String::new()
        } else {
            format!("flashed {}", sel.firmware_date)
        },
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect::<Vec<_>>()
    .join(", ");
    for (k, v) in [
        ("Hardware", sel.hardware.clone()),
        ("Firmware", fw),
        ("Bootloader", sel.bootloader.clone()),
        ("Serial", sel.serial.clone()),
        ("Cable", sel.cable.clone()),
        ("Service", sel.service_notes.clone()),
    ] {
        if !v.is_empty() {
            add(k, v, false);
        }
    }
    c
}

#[derive(Clone, Copy, PartialEq)]
enum Editing {
    No,
    Name,
    Rigctld,
}

#[component]
pub fn Rigs() -> impl IntoView {
    let rigs = use_load(|| rigs::list());
    let ants = use_load(|| rigs::antennas());
    let live = rigs::use_all_rig_states();
    let (picked, set_picked) = query_state("rig", "");
    let adding = RwSignal::new(false);
    let editing = RwSignal::new(Editing::No);
    let preset_edit = RwSignal::new(None::<(String, String)>);
    let detail = NodeRef::<leptos::html::Section>::new();
    let to_detail = move || {
        after(16, move || {
            if let Some(el) = detail.try_get_untracked().flatten() {
                let o = web_sys::ScrollIntoViewOptions::new();
                o.set_behavior(web_sys::ScrollBehavior::Smooth);
                o.set_block(web_sys::ScrollLogicalPosition::Start);
                el.scroll_into_view_with_scroll_into_view_options(&o);
            }
        });
    };
    let sel_of = move |list: &Vec<Rig>| -> Option<Rig> {
        let p = picked.get();
        list.iter()
            .find(|r| r.id.to_string() == p)
            .or_else(|| list.iter().find(|r| r.active))
            .or_else(|| list.first())
            .cloned()
    };
    let set_sel =
        move |id: Option<i64>| set_picked.srun(id.map(|i| i.to_string()).unwrap_or_default());
    let pick = move |id: i64| {
        set_sel(Some(id));
        editing.set(Editing::No);
        preset_edit.set(None);
        if matches_media(PHONE) {
            to_detail();
        }
    };
    let act =
        move |fut: std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>>>>,
              done: Option<String>,
              then: Option<Box<dyn FnOnce()>>| {
            spawn_local(async move {
                match fut.await {
                    Ok(()) => {
                        if let Some(d) = done {
                            say(d, Tone::Ok);
                        }
                        rigs.reload();
                        if let Some(t) = then {
                            t();
                        }
                    }
                    Err(e) => say(e, Tone::Bad),
                }
            });
        };
    let remove = move |r: Rig| {
        spawn_local(async move {
            if !confirm(ask_body(&format!("Remove {}?", r.name), "Its memory channel plan goes with it. Contacts made with it stay in the log. This cannot be undone.", "Remove", true)).await {
                return;
            }
            match rigs::remove(r.id).await {
                Ok(_) => {
                    say(format!("{} removed.", r.name), Tone::Ok);
                    rigs.reload();
                    set_sel(None);
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    view! {
        {move || {
            let s = rigs.state.get();
            let Some(list) = s.data else {
                return view! { <PageHeader title="Rigs" />{match s.error { Some(e) => view! { <Failed error=e retry=rigs.reloader() /> }.into_any(), None => view! { <Loading /> }.into_any() }} }.into_any();
            };
            let antennas: Vec<Antenna> = ants.state.get().data.unwrap_or_default();
            let sel = sel_of(&list);
            let controllable = list.iter().filter(|r| r.kind != "accessory" && rigs::rig_controllable(r)).count();
            let no_address = list.iter().filter(|r| group_of(r) == Group::Ctl && !rigs::rig_controllable(r)).count();
            let manual = list.iter().filter(|r| group_of(r) == Group::Manual).count();
            let acc_count = list.iter().filter(|r| group_of(r) == Group::Acc).count();
            let sub = [format!("{controllable} controllable"), if no_address > 0 { format!("{no_address} waiting for an address") } else { String::new() }, format!("{manual} manual"), format!("{acc_count} {}", if acc_count == 1 { "accessory" } else { "accessories" })].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            let sel_id = sel.as_ref().map(|r| r.id);
            let list_for_groups = list.clone();
            view! {
                <PageHeader title="Rigs" sub=sub>
                    <button class="ss-btn ss-btn-primary" on:click=move |_| { adding.set(true); editing.set(Editing::No); }>"Add rig"</button>
                </PageHeader>
                <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
                    <section aria-label="Rig list" style="flex: 0 1 400px; min-width: min(320px, 100%); display: flex; flex-direction: column; gap: 16px">
                        {move || adding.get().then(|| view! {
                            <RigForm title="Add rig".to_string() initial=blank() on_cancel=Callback::new(move |_| adding.set(false))
                                on_save=Callback::new(move |(d, done): (Draft, Callback<String>)| {
                                    spawn_local(async move {
                                        match rigs::create(&from_draft(&d)).await {
                                            Ok(r) => { done.srun(String::new()); adding.sset(false); set_sel(Some(r.id)); say(format!("{} added.", r.name), Tone::Ok); rigs.reload(); }
                                            Err(e) => done.srun(e.message),
                                        }
                                    });
                                }) />
                        })}
                        {GROUPS.iter().map(|(g, label, subl)| {
                            let rows: Vec<Rig> = list_for_groups.iter().filter(|r| group_of(r) == *g).cloned().collect();
                            if rows.is_empty() { return ().into_any(); }
                            view! {
                                <div class="ss-panel" style="overflow: hidden">
                                    <div style="display: flex; align-items: center; gap: 8px; padding: 10px 14px; background: var(--sunken); border-bottom: 1px solid var(--line)">
                                        <span class="ss-label">{*label}</span><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">{*subl}</span>
                                    </div>
                                    {rows.into_iter().map(|r| {
                                        let id = r.id;
                                        let r2 = r.clone();
                                        let ls = Memo::new(move |_| list_state(&r2, live.get().get(&id)));
                                        let sub = {
                                            let v = [if !r.model.is_empty() && r.model != r.name { r.model.clone() } else { String::new() }, if r.control == "rigctld" { if r.rigctld.is_empty() { "rigctld, no address".into() } else { r.rigctld.clone() } } else { String::new() }, r.bands.iter().take(4).cloned().collect::<Vec<_>>().join(" ")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                                            if v.is_empty() { kind_name(&r.kind) } else { v }
                                        };
                                        let on = sel_id == Some(id);
                                        let href = format!("#rig-{id}");
                                        view! {
                                            <a href=href aria-current=on.then_some("true") on:click=move |e| { e.prevent_default(); pick(id); }
                                                style=format!("display: flex; align-items: center; gap: 12px; padding: 10px 14px; margin: 0; border-top: 1px solid var(--line); text-decoration: none; color: var(--ink); background: {}", if on { "var(--accent-soft)" } else { "transparent" })>
                                                <span style=move || format!("width: 8px; height: 8px; border-radius: 50%; flex: none; background: {}", ls.get().1) aria-hidden="true"></span>
                                                <div style="flex: 1; min-width: 0">
                                                    <div style="font-size: 14px; font-weight: 600; display: flex; align-items: center; gap: 6px">{r.name.clone()}{r.active.then(|| view! { <span class="ss-tag ss-info" style="height: 18px; font-size: 11px">"Active"</span> })}</div>
                                                    <div style="font-size: 12px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap">{sub}</div>
                                                </div>
                                                <span class="m" style="font-size: 12px; color: var(--ink-2)">{move || ls.get().0}</span>
                                            </a>
                                        }
                                    }).collect_view()}
                                </div>
                            }.into_any()
                        }).collect_view()}
                    </section>
                    {match sel {
                        None => view! { <div class="ss-panel ss-empty" style="flex: 1 1 520px">"No rigs yet. Add one, or send your inventory to POST /api/rigs/import."</div> }.into_any(),
                        Some(sel) => view! { {move || detail_view(sel.clone(), editing, preset_edit, adding, detail, live, antennas.clone(), rigs, act, remove, to_detail)} }.into_any(),
                    }}
                </div>
            }.into_any()
        }}
    }
}

#[allow(clippy::too_many_arguments)]
fn detail_view(
    sel: Rig,
    editing: RwSignal<Editing>,
    preset_edit: RwSignal<Option<(String, String)>>,
    adding: RwSignal<bool>,
    detail: NodeRef<leptos::html::Section>,
    live: RwSignal<std::collections::HashMap<i64, RigState>>,
    antennas: Vec<Antenna>,
    rigs: Load<Vec<Rig>>,
    act: impl Fn(
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>>>>,
        Option<String>,
        Option<Box<dyn FnOnce()>>,
    ) + Copy
    + Send
    + Sync
    + 'static,
    remove: impl Fn(Rig) + Copy + Send + Sync + 'static,
    to_detail: impl Fn() + Copy + Send + Sync + 'static,
) -> AnyView {
    let id = sel.id;
    if editing.get() != Editing::No {
        let focus = if editing.get() == Editing::Rigctld {
            "rigctld"
        } else {
            "name"
        };
        let name = sel.name.clone();
        return view! {
            <section node_ref=detail aria-label=format!("Edit {name}") style="scroll-margin-top: 64px; flex: 1 1 520px; min-width: 0">
                <RigForm title=format!("Edit {name}") initial=to_draft(&sel) focus=focus on_cancel=Callback::new(move |_| editing.set(Editing::No))
                    on_save=Callback::new(move |(d, done): (Draft, Callback<String>)| {
                        spawn_local(async move {
                            match rigs::update(id, &from_draft(&d)).await {
                                Ok(_) => { done.srun(String::new()); editing.sset(Editing::No); say("Saved.", Tone::Ok); rigs.reload(); }
                                Err(e) => done.srun(e.message),
                            }
                        });
                    }) />
            </section>
        }.into_any();
    }
    let st = move || live.get().get(&id).cloned();
    let sel_a = sel.clone();
    let status = move || -> AnyView {
        let sel = &sel_a;
        let st = st();
        if sel.kind == "accessory" {
            view! { <span class="ss-tag">"Accessory"</span> }.into_any()
        } else if sel.control != "rigctld" {
            view! { <span class="ss-tag">"Manual · not controlled"</span> }.into_any()
        } else if sel.rigctld.is_empty()
            || st.as_ref().map_or(false, |s| s.status == "unconfigured")
        {
            view! { <button type="button" class="ss-tag ss-warn" title="Open the Edit form to enter the rigctld address" style="border: 0; cursor: pointer; font: inherit; font-size: 12px; font-weight: 500" on:click=move |_| { editing.set(Editing::Rigctld); adding.set(false); to_detail(); }>"Set its address"</button> }.into_any()
        } else if st.as_ref().map_or(false, |s| s.unreachable) {
            view! { <span class="ss-tag ss-warn" role="alert">"Server not answering, this is the last reading"</span> }.into_any()
        } else if st.as_ref().map_or(false, |s| s.status == "online") {
            view! { <span class="ss-tag ss-good">{if st.unwrap().ptt == Some(true) { "Transmitting" } else { "Live · polled every second" }}</span> }.into_any()
        } else if st.as_ref().map_or(false, |s| s.status == "offline") {
            view! { <span class="ss-tag ss-warn">"Offline"</span> }.into_any()
        } else {
            view! { <span class="ss-tag">"Connecting"</span> }.into_any()
        }
    };
    let sel_c = sel.clone();
    let can = move || -> Vec<(String, bool)> {
        let sel = &sel_c;
        let st = st();
        if sel.control == "rigctld" && st.as_ref().map_or(false, |s| s.status == "online") {
            let s = st.unwrap();
            vec![
                ("Read / set freq".into(), true),
                (
                    if s.mode.is_some() {
                        "Read / set mode"
                    } else {
                        "No mode read"
                    }
                    .into(),
                    s.mode.is_some(),
                ),
                (
                    if s.strength.is_some() {
                        "S-meter read"
                    } else {
                        "No S-meter read"
                    }
                    .into(),
                    s.strength.is_some(),
                ),
                (
                    if s.power_level.is_some() {
                        "Power read"
                    } else {
                        "No power read"
                    }
                    .into(),
                    s.power_level.is_some(),
                ),
                (
                    if s.swr.is_some() {
                        "SWR read"
                    } else {
                        "No SWR read"
                    }
                    .into(),
                    s.swr.is_some(),
                ),
            ]
        } else if sel.control == "rigctld" {
            vec![("Freq and mode once rigctld answers".into(), false)]
        } else if sel.kind == "accessory" {
            vec![("Logged as part of the chain".into(), true)]
        } else {
            vec![
                ("Logged by name".into(), true),
                ("No freq read".into(), false),
                ("No mode read".into(), false),
                ("No power read".into(), false),
            ]
        }
    };
    let conn = kv_rows(&sel);
    let desc = [
        kind_name(&sel.kind),
        if !sel.maker.is_empty() && !sel.model.is_empty() {
            format!("{} {}", sel.maker, sel.model)
        } else {
            sel.model.clone()
        },
        sel.max_power
            .filter(|p| *p != 0.0)
            .map(|p| format!("{} W", js_num(p)))
            .unwrap_or_default(),
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let sel_l = sel.clone();
    let is_live = {
        let ctl = sel.control == "rigctld";
        Memo::new(move |_| {
            ctl && st().map_or(false, |s| {
                s.status == "online" && s.freq.map_or(false, |f| f != 0.0)
            })
        })
    };
    let live_box = move || -> AnyView {
        let sel = sel_l.clone();
        if is_live.get() {
            let big = "font-size: 18px; font-weight: 600; padding-bottom: 4px";
            let g = move || st().unwrap_or_default();
            view! {
                <div style="display: flex; flex-direction: column; gap: 12px; background: var(--sunken); border-radius: 12px; padding: 14px 16px">
                    <div style="display: flex; align-items: flex-end; gap: 16px; flex-wrap: wrap">
                        <div><div class="ss-label">"Frequency"</div><div class="m" style="font-size: 36px; font-weight: 500; letter-spacing: -0.02em">{move || fmt_freq(g().freq.unwrap_or(0.0))}</div></div>
                        {move || g().mode.filter(|m| !m.is_empty()).map(|m| view! { <div><div class="ss-label">"Mode"</div><div style=big>{m}</div></div> })}
                        {move || g().strength.map(|x| view! { <div><div class="ss-label">"S meter"</div><div class="m" style=big>{rigs::fmt_s(x)}</div></div> })}
                        {move || g().power_level.map(|pl| view! { <div><div class="ss-label">"Power set"</div><div class="m" style=big>{match g().power { Some(p) => format!("{} W", js_num(p)), None => format!("{}%", (pl * 100.0).round()) }}</div></div> })}
                        {move || g().swr.map(|x| view! { <div><div class="ss-label">"SWR"</div><div class="m" style=big>{format!("{x:.1}")}</div></div> })}
                    </div>
                    <TuneBox rig=sel live=live />
                </div>
            }.into_any()
        } else {
            let text = move || {
                let st = st();
                if sel.kind == "accessory" {
                    "Logged as part of the chain.".to_string()
                } else if sel.control != "rigctld" {
                    "Logged by name. Frequency and mode come from the QSO.".into()
                } else if sel.rigctld.is_empty() {
                    "This rig is set up for rigctld but has no address yet. Edit it and enter the address and port of the computer it is plugged into, for example shack-pc.lan:4532.".into()
                } else if st.as_ref().map_or(false, |s| s.status == "offline") {
                    format!(
                        "rigctld at {} did not answer{}. Check that the radio is on and the computer it is plugged into is running.",
                        sel.rigctld,
                        st.as_ref()
                            .and_then(|s| s.error.clone())
                            .filter(|e| !e.is_empty())
                            .map(|e| format!(": {e}"))
                            .unwrap_or_default()
                    )
                } else {
                    format!("Connecting to rigctld at {}.", sel.rigctld)
                }
            };
            view! { <div style="background: var(--sunken); border-radius: 12px; padding: 14px 16px; font-size: 13px; color: var(--ink-2); line-height: 1.5">{text}</div> }.into_any()
        }
    };
    let (s1, s2, s3, s4) = (sel.clone(), sel.clone(), sel.clone(), sel.clone());
    let name = sel.name.clone();
    view! {
        <section node_ref=detail aria-label=name.clone() style="scroll-margin-top: 64px; flex: 1 1 520px; min-width: 0; display: flex; flex-direction: column; gap: 16px">
            <div class="ss-panel" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 14px">
                <div style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
                    <div>
                        <h2 style="font-size: 22px; font-weight: 700; letter-spacing: -0.01em">{name.clone()}</h2>
                        <div style="font-size: 13px; color: var(--muted)">{desc}</div>
                    </div>
                    <div style="flex: 1"></div>
                    {status}
                    {(sel.kind != "accessory").then(|| if sel.active {
                        view! { <button class="ss-btn" disabled>"Active"</button> }.into_any()
                    } else {
                        let nm = s1.name.clone();
                        view! { <button class="ss-btn ss-btn-primary" on:click=move |_| act(Box::pin(async move { rigs::activate(id).await.map(|_| ()).map_err(|e| e.message) }), Some(format!("{nm} is the active rig.")), None)>"Make active"</button> }.into_any()
                    })}
                    <button class="ss-btn" on:click=move |_| { editing.set(Editing::Name); adding.set(false); }>"Edit"</button>
                    <button class="ss-btn ss-btn-danger" on:click=move |_| remove(s2.clone())>"Remove"</button>
                </div>
                {live_box}
                {(!sel.notes.is_empty()).then(|| view! { <div style="font-size: 13px; color: var(--ink-2)">{sel.notes.clone()}</div> })}
            </div>
            <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(260px,1fr)); gap: 16px">
                <div class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                    <h2>"Connection"</h2>
                    <dl class="ss-kv" style="grid-template-columns: 130px 1fr">
                        {conn.into_iter().flat_map(|(k, v, mono)| [view! { <dt>{k}</dt> }.into_any(), view! { <dd class=mono.then_some("m")>{v}</dd> }.into_any()]).collect_view()}
                    </dl>
                </div>
                <div class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                    <h2>"Can do"</h2>
                    <div style="display: flex; flex-wrap: wrap; gap: 6px">
                        {move || can().into_iter().map(|(l, ok)| view! { <span class=if ok { "ss-tag ss-good" } else { "ss-tag" }>{l}</span> }).collect_view()}
                    </div>
                    <div style="font-size: 12px; color: var(--muted); line-height: 1.5">"Unsupported values come from your session presets when you log."</div>
                </div>
            </div>
            {(sel.kind != "accessory").then(|| {
                let (a_id, a_name) = (s3.preset.antenna_id, s3.preset.antenna.clone());
                let pw = s3.preset.power;
                let (cur_ant, cur_pow) = (a_id.map(|x| x.to_string()).unwrap_or_default(), opt_num(pw));
                let (qc, ql) = (s3.qsos.count, s3.qsos.last.clone());
                let ants = antennas.clone();
                view! {
                <div class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
                    <div style="display: flex; align-items: center; gap: 8px">
                        <h2>"Logging presets"</h2><div style="flex: 1"></div>
                        {move || if preset_edit.get().is_some() {
                            view! {
                                <button class="ss-btn" style="height: 28px" on:click=move |_| preset_edit.set(None)>"Cancel"</button>
                                <button class="ss-btn ss-btn-primary" style="height: 28px" on:click=move |_| {
                                    let Some((a, p)) = preset_edit.get_untracked() else { return };
                                    act(Box::pin(async move {
                                        let body = json!({ "preset": { "antennaId": if a.is_empty() { Value::Null } else { num(&a) }, "power": if p.is_empty() { Value::Null } else { num(&p) } } });
                                        let r = rigs::update(id, &body).await.map(|_| ()).map_err(|e| e.message);
                                        if r.is_ok() { preset_edit.sset(None); }
                                        r
                                    }), Some("Presets saved.".into()), None);
                                }>"Save"</button>
                            }.into_any()
                        } else {
                            let (ca, cp) = (cur_ant.clone(), cur_pow.clone());
                            view! { <button class="ss-btn" style="height: 28px" on:click=move |_| preset_edit.set(Some((ca.clone(), cp.clone())))>"Edit"</button> }.into_any()
                        }}
                    </div>
                    <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(140px,1fr)); gap: 10px">
                        {move || if let Some((a, p)) = preset_edit.get() {
                            let ants = ants.clone();
                            view! {
                                <label style=format!("{TILE}; {FLD}")><span class="ss-label">"Antenna"</span>
                                    <select class="ss-input" style="height: 30px; font-size: 13px" on:change=move |e| preset_edit.update(|x| if let Some(x) = x { x.0 = value_of(&e); })>
                                        <option value="" selected=a.is_empty()>"None"</option>
                                        {ants.into_iter().map(|an| { let v = an.id.to_string(); let on = v == a; view! { <option value=v selected=on>{an.name}</option> } }).collect_view()}
                                    </select></label>
                                <label style=format!("{TILE}; {FLD}")><span class="ss-label">"Power (W)"</span>
                                    <input class="ss-input m" style="height: 30px; font-size: 13px" inputmode="decimal" prop:value=p on:input=move |e| preset_edit.update(|x| if let Some(x) = x { x.1 = value_of(&e); }) /></label>
                            }.into_any()
                        } else {
                            let an = match (a_id, a_name.clone()) { (Some(i), Some(n)) => view! { <A to=format!("/antenna-lab?antenna={i}") title="Its NanoVNA scans">{n}</A> }.into_any(), _ => "None".into_any() };
                            view! {
                                <div style=TILE><div class="ss-label">"Antenna"</div><div style="font-size: 14px; font-weight: 600">{an}</div></div>
                                <div style=TILE><div class="ss-label">"Power"</div><div class="m" style="font-size: 14px; font-weight: 600">{match pw.filter(|p| *p != 0.0) { Some(p) => format!("{} W", js_num(p)), None => "Not set".into() }}</div></div>
                            }.into_any()
                        }}
                        <div style=TILE><div class="ss-label">"QSOs"</div><div class="m" style="font-size: 14px; font-weight: 600">{format!("{}{}", n(qc), ql.as_deref().map(|l| format!(" · last {}", short_date(l))).unwrap_or_default())}</div></div>
                    </div>
                </div>
            }})}
        </section>
    }.into_any()
}
