//! Memories: one channel library (database), planned per radio, CHIRP CSV in and out through the backend.
//! Write to radio / Read from radio run as a job on the server over rigctld. Port of web/src/screens/Memories.tsx.
//!
//! Radio-affecting requests (the same conditions as React):
//!   - `RadioLink` "Read from radio": POST /api/rigs/{id}/radio/read, button disabled while the rig cannot be
//!     controlled (rig_control_why) or a job runs (Memories.tsx:68, here `RadioLink`). The server moves the VFO and puts it back.
//!   - `RadioLink` "Write to radio": POST /api/rigs/{id}/radio/write, disabled while rig_control_why, a job running, or
//!     nothing planned (Memories.tsx:69). It writes memory channels only; nothing is transmitted.
//!   - GET /api/rigs/{id}/radio once per radio shown, and every 500 ms only while a job runs (Memories.tsx:55-60).
//!   - "Add to the library": POST /api/rigs/{id}/radio/import (library only, Memories.tsx:95).
//! Library writes (no radio): memories create/update/delete, channel plan assign/unassign/update, verified marks,
//! virtual banks, CHIRP import. None of them touches a radio until Write to radio.
use crate::components::ss::Progress;
use crate::{
    api::{
        memories::{self as mem, Channel, Memory, RadioJob, VBank, VBankChoice, VBankLayout},
        rigs::{self, Rig},
    },
    router::query_state,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::JsCast;

// Categories in the order the page lists them; any other category follows
const GROUPS: &[&str] = &[
    "Repeaters",
    "Simplex",
    "Ham HF",
    "HF nets",
    "Satellites",
    "Public safety",
    "Interop",
    "Public service",
    "Federal",
    "Utilities",
    "Airports",
    "Military air",
    "Air shows",
    "HF air",
    "HF military",
    "HF marine",
    "Railroad",
    "Marine",
    "Weather",
    "Time signals",
    "GMRS/FRS",
    "MURS",
    "Business",
    "Venues",
    "Media",
    "Events",
    "Broadcast AM",
    "Broadcast FM",
    "Broadcast TV",
    "Shortwave",
    "Data",
    "Nets",
];
// NFM is 12.5 kHz FM (most public safety and rail); DV is D-STAR; C4FM, DMR, P25 and NXDN are listen-with-the-right-radio modes;
// DATA and ATSC are not voice (a scan skips them)
const MODES: &[&str] = &[
    "FM", "NFM", "AM", "NAM", "USB", "LSB", "CW", "CWR", "RTTY", "DV", "C4FM", "DMR", "P25",
    "NXDN", "WFM", "DATA", "ATSC",
];
const TONE_MODES: &[(&str, &str)] = &[
    ("", "None"),
    ("Tone", "Tone (send)"),
    ("TSQL", "Tone squelch"),
    ("DTCS", "DCS"),
    ("Cross", "Cross"),
];
const DUPLEX: &[(&str, &str)] = &[
    ("", "Simplex or offset"),
    ("split", "Split (own TX)"),
    ("off", "Receive only"),
];
const SORTS: &[(&str, &str)] = &[
    ("cat", "Category"),
    ("near", "Nearest"),
    ("freq", "Frequency"),
    ("name", "Name"),
];
const VFILTER: &[(&str, &str)] = &[
    ("all", "All"),
    ("none", "Not checked"),
    ("rx", "Heard"),
    ("txrx", "Worked"),
    ("scan", "Scanner heard"),
];

type Draft = BTreeMap<&'static str, String>;
const DKEYS: &[&str] = &[
    "n", "f", "mode", "off", "tone", "group", "toneMode", "ctone", "dtcs", "rxDtcs", "pol",
    "cross", "duplex", "tx", "dataMode", "filter", "tstep", "skip", "dv", "ur", "r1", "r2", "lat",
    "lon", "site", "notes",
];
fn blank() -> Draft {
    let mut d: Draft = DKEYS.iter().map(|k| (*k, String::new())).collect();
    d.insert("mode", "FM".into());
    d.insert("group", "Simplex".into());
    d
}
fn js_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
fn f1(x: Option<f64>) -> String {
    x.map(|x| format!("{x:.1}")).unwrap_or_default()
}
fn oi(x: Option<i64>) -> String {
    x.map(|x| x.to_string()).unwrap_or_default()
}
fn of(x: Option<f64>) -> String {
    x.map(js_num).unwrap_or_default()
}
fn to_draft(m: &Memory) -> Draft {
    let mut d = blank();
    let mut s = |k: &'static str, v: String| {
        d.insert(k, v);
    };
    s("n", m.name.clone());
    s(
        "f",
        mem::fmt_mhz(m.freq, if m.freq % 1000.0 != 0.0 { 4 } else { 3 }),
    );
    s("mode", m.mode.clone());
    s(
        "off",
        if m.offset == 0.0 || m.duplex == "split" {
            String::new()
        } else if m.offset.abs() >= 100e6 {
            js_num(m.offset)
        } else {
            js_num(m.offset / 1e6)
        },
    );
    s("tone", f1(m.tone));
    s("group", m.group.clone());
    s("toneMode", m.tone_mode.clone());
    s("ctone", f1(m.ctone));
    s("dtcs", mem::dcs3(m.dtcs));
    s("rxDtcs", mem::dcs3(m.rx_dtcs));
    s("pol", m.dtcs_polarity.clone());
    s("cross", m.cross_mode.clone());
    s(
        "duplex",
        if m.duplex == "split" || m.duplex == "off" {
            m.duplex.clone()
        } else {
            String::new()
        },
    );
    s(
        "tx",
        if m.duplex == "split" {
            mem::fmt_mhz(m.freq + m.offset, 4)
        } else {
            String::new()
        },
    );
    s(
        "dataMode",
        if m.data_mode {
            "1".into()
        } else {
            String::new()
        },
    );
    s("filter", oi(m.filter));
    s("tstep", of(m.tstep));
    s("skip", m.skip.clone());
    s("dv", oi(m.dv_code));
    s("ur", m.urcall.clone());
    s("r1", m.rpt1call.clone());
    s("r2", m.rpt2call.clone());
    s("lat", of(m.lat));
    s("lon", of(m.lon));
    s("site", m.site.clone());
    s("notes", m.notes.clone());
    d
}
/// `Number(text.replace(',', '.'))` for a non-empty text, null otherwise.
fn num_or(t: &str) -> Value {
    if t.trim().is_empty() {
        return Value::Null;
    }
    js_number(&t.replacen(',', ".", 1))
}
fn js_number(t: &str) -> Value {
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
fn mhz_hz(t: &str) -> Value {
    match rigs::parse_mhz(t) {
        Some(m) => json!((m * 1e6).round() as i64),
        None => Value::Null,
    }
}
fn from_draft(d: &Draft) -> Value {
    let g = |k: &str| d.get(k).cloned().unwrap_or_default();
    let split = g("duplex") == "split";
    let off: String = g("off")
        .replacen('−', "-", 1)
        .replacen(',', ".", 1)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut v = json!({
        "name": g("n").trim(), "freq": mhz_hz(&g("f")), "mode": g("mode"),
        // as typed: the server reads the unit (under 100 is MHz, like +0.6 or 5; under 100000 kHz, like 600)
        "offset": if split { json!(0) } else if off.is_empty() { json!(0) } else { js_number(&off) },
        "duplex": if split || g("duplex") == "off" { g("duplex") } else { String::new() },
        "toneMode": g("toneMode"), "tone": num_or(&g("tone")), "ctone": num_or(&g("ctone")),
        "dtcs": if g("dtcs").trim().is_empty() { Value::Null } else { json!(g("dtcs").trim()) },
        "rxDtcs": if g("rxDtcs").trim().is_empty() { Value::Null } else { json!(g("rxDtcs").trim()) },
        "dtcsPolarity": g("pol"), "crossMode": if g("toneMode") == "Cross" { g("cross") } else { String::new() },
        "dataMode": !g("dataMode").is_empty(), "filter": num_or(&g("filter")), "tstep": num_or(&g("tstep")), "skip": g("skip"), "dvCode": num_or(&g("dv")),
        "urcall": g("ur"), "rpt1call": g("r1"), "rpt2call": g("r2"), "lat": num_or(&g("lat")), "lon": num_or(&g("lon")), "site": g("site"), "notes": g("notes"), "group": g("group"),
    });
    if split {
        v["txFreq"] = mhz_hz(&g("tx"));
    }
    v
}
fn verified_text(m: &Memory) -> &'static str {
    match m.verified.as_ref().map(|v| v.state.as_str()) {
        Some("txrx") => "Worked",
        Some("rx") => "Heard",
        _ => "",
    }
}
fn day(iso: &str) -> String {
    iso.chars().take(10).collect()
}
fn radio_label(r: &Rig) -> String {
    if r.model.is_empty() {
        r.name.clone()
    } else {
        r.model.clone()
    }
}
fn fld(w: &str) -> String {
    format!("flex: 0 1 {w}; display: flex; flex-direction: column; gap: 4px")
}
fn dec_for(freq: f64) -> usize {
    if freq % 1000.0 != 0.0 { 4 } else { 3 }
}
type UndoFn = Rc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<String, String>>>>>;

#[derive(Clone, Copy)]
struct Cx {
    mems: Load<Vec<Memory>>,
    vbs: Load<Vec<VBank>>,
}
impl Cx {
    /// Run a change; say `done` when it went through, and reload the library and virtual banks (Memories.tsx:256 act).
    async fn act(
        self,
        fut: impl Future<Output = Result<(), String>>,
        done: Option<String>,
    ) -> bool {
        match fut.await {
            Ok(()) => {
                if let Some(d) = done {
                    say(d, Tone::Ok);
                }
                self.mems.reload();
                self.vbs.reload();
                true
            }
            Err(e) => {
                say(e, Tone::Bad);
                false
            }
        }
    }
    fn reload_all(self) {
        self.mems.reload();
        self.vbs.reload();
    }
}
fn es<T>(r: Result<T, crate::api::ApiError>) -> Result<T, String> {
    r.map_err(|e| e.message)
}

/// Write the plan into the radio or read its memories, over rigctld. Disabled with the reason when the radio has no link.
#[component]
fn RadioLink(r: Rig, planned: Signal<usize>, on_imported: Callback<String>) -> impl IntoView {
    let job = RwSignal::new(None::<RadioJob>);
    let err = RwSignal::new(String::new());
    let id = r.id;
    let running = move || job.get().map_or(false, |j| j.status == "running");
    // Memories.tsx:55: the job on the server, once when the radio is shown
    spawn_local(async move {
        if let Ok(j) = mem::radio_job(id).await {
            job.sset(j);
        }
    });
    // Memories.tsx:56-60: asked again every 500 ms only while it runs
    every(500, move || {
        if job.get_untracked().map_or(false, |j| j.status == "running") {
            spawn_local(async move {
                if let Ok(j) = mem::radio_job(id).await {
                    job.sset(j);
                }
            });
        }
    });
    let why = rigs::rig_control_why(Some(&r));
    let (why1, why2, why3) = (why.clone(), why.clone(), why.clone());
    let label = radio_label(&r);
    let go = move |write: bool| {
        err.set(String::new());
        spawn_local(async move {
            let res = if write {
                mem::radio_write(id).await
            } else {
                mem::radio_read(id).await
            };
            match res {
                Ok(j) => job.sset(Some(j)),
                Err(e) => err.sset(e.message),
            }
        });
    };
    view! {
        <div style="display: flex; flex-direction: column; gap: 8px">
            <div style="display: flex; gap: 8px; flex-wrap: wrap">
                <button class="ss-btn" style="flex: 1; justify-content: center" disabled=move || !why1.is_empty() || running() on:click=move |_| go(false)>"Read from radio"</button>
                <button class="ss-btn ss-btn-primary" style="flex: 1; justify-content: center" disabled=move || !why2.is_empty() || running() || planned.get() == 0 on:click=move |_| go(true)>"Write to radio"</button>
            </div>
            {(!why3.is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--muted)">{why3.clone()}" Export for CHIRP works without it."</div> })}
            {move || (!err.get().is_empty()).then(|| view! { <div role="alert" style="font-size: 12px; color: var(--warn-ink)">{err.get()}</div> })}
            {move || job.get().map(|j| {
                let failed: Vec<_> = if j.kind == "write" { j.results.iter().filter(|x| !x.ok).cloned().collect() } else { vec![] };
                let warned: Vec<_> = if j.kind == "write" { j.results.iter().filter(|x| x.ok && !x.warnings.is_empty()).cloned().collect() } else { vec![] };
                let label = label.clone();
                let head: AnyView = if j.status == "running" {
                    view! {
                        <span>{if j.kind == "write" { "Writing" } else { "Reading" }}" channel "{j.done + 1}" of "{j.total}</span>
                        <Progress value={j.done as f64 / j.total as f64 * 100.0} style="height: 4px; background: var(--line); border-radius: 2px; overflow: visible" fill="border-radius: 2px" />
                    }.into_any()
                } else if j.status == "error" {
                    view! { <span style="color: var(--warn-ink)">"Stopped after "{j.done}" of "{j.total}": "{j.error.clone().unwrap_or_default()}</span> }.into_any()
                } else if j.kind == "write" {
                    view! { <span>"Wrote "{j.results.iter().filter(|x| x.ok).count()}" of "{j.total}" channels, "{j.results.iter().filter(|x| x.verified == Some(true)).count()}" read back and checked. Names stay as they were: hamlib cannot set them."</span> }.into_any()
                } else {
                    view! { <span>"Read "{j.read.len()}" channels with something in them out of "{j.total}"."</span> }.into_any()
                };
                let restore_bad = j.restore.as_ref().filter(|x| !x.ok && !j.error.as_deref().unwrap_or("").contains("VFO")).map(|x| format!("The VFO was not fully put back: {}.", if x.warnings.is_empty() { "check the radio".to_string() } else { x.warnings.join("; ") }));
                let restore_warn = j.restore.as_ref().filter(|x| x.ok && !x.warnings.is_empty()).map(|x| format!("VFO put back, with warnings: {}.", x.warnings.join("; ")));
                let prev: Vec<String> = if j.kind == "write" { j.results.iter().filter(|x| x.ok && x.previous.is_some()).map(|x| format!("{:03} {} · {}", x.channel, x.name.clone().unwrap_or_default(), match x.previous.as_ref().unwrap() { Some(p) => format!("replaced: {} {}", mem::fmt_mhz(p.freq, 3), p.mode), None => "was empty".into() })).collect() } else { vec![] };
                let reads: Vec<String> = if j.kind == "read" && j.status == "done" { j.read.iter().take(8).map(|c| format!("{:03} {} {}{}{}", c.channel, mem::fmt_mhz(c.freq, 4), c.mode, if c.offset != 0.0 { format!(" {}", mem::fmt_offset(c.offset)) } else { String::new() }, match c.tone { Some(t) if t != 0.0 => format!(" {} {t:.1}", c.tone_mode), _ => String::new() })).collect() } else { vec![] };
                let more = if j.kind == "read" && j.status == "done" && j.read.len() > 8 { Some(j.read.len() - 8) } else { None };
                let can_import = j.kind == "read" && j.status == "done" && !j.read.is_empty();
                view! {
                    <div role="status" class="ss-well" style="padding: 8px 10px; font-size: 12px; display: flex; flex-direction: column; gap: 4px">
                        {head}
                        {j.note.clone().map(|n| view! { <span style="color: var(--muted)">{n}</span> })}
                        {restore_bad.map(|t| view! { <span style="color: var(--warn-ink)">{t}</span> })}
                        {restore_warn.map(|t| view! { <span style="color: var(--muted)">{t}</span> })}
                        {prev.into_iter().map(|t| view! { <span class="m" style="color: var(--ink-2)">{t}</span> }).collect_view()}
                        {failed.into_iter().map(|x| view! { <span style="color: var(--warn-ink)">{format!("{:03} {}: {}", x.channel, x.name.clone().unwrap_or_default(), x.error.clone().unwrap_or_default())}</span> }).collect_view()}
                        {warned.into_iter().map(|x| view! { <span style="color: var(--muted)">{format!("{:03} {}: {}", x.channel, x.name.clone().unwrap_or_default(), x.warnings.join(", "))}</span> }).collect_view()}
                        {reads.into_iter().map(|t| view! { <span class="m">{t}</span> }).collect_view()}
                        {more.map(|m| view! { <span style="color: var(--muted)">"and "{m}" more"</span> })}
                        {can_import.then(|| { let label = label.clone(); view! { <button class="ss-btn ss-btn-sm" style="align-self: flex-start" on:click=move |_| {
                            let label = label.clone();
                            spawn_local(async move {
                                match mem::radio_import(id).await {
                                    Ok(x) => on_imported.srun(format!("Added {} channels from {} to the library and its plan{}.", x.added, label, if x.skipped != 0 { format!("; {} were already planned", x.skipped) } else { String::new() })),
                                    Err(e) => err.sset(e.message),
                                }
                            });
                        }>"Add to the library"</button> } })}
                    </div>
                }
            })}
        </div>
    }
}

/// A radio's virtual banks: a name and a run of channels each, kept by W1GIV. Made from what is on the radio (nothing
/// moves), changed here, or laid out again with free channels at the end of each (shown first: channels move).
#[component]
fn VBankEditor(r: Rig, banks: Memo<Vec<VBank>>, on_changed: Callback<()>) -> impl IntoView {
    let rows = RwSignal::new(BTreeMap::<i64, (String, String, String)>::new());
    let nu = RwSignal::new((String::new(), String::new(), String::new()));
    let plan = RwSignal::new(None::<VBankLayout>);
    let (rid, rlabel) = (r.id, radio_label(&r));
    let run = move |fut: Pin<Box<dyn Future<Output = Result<(), String>>>>,
                    done: Option<String>,
                    after: Option<Box<dyn FnOnce()>>| {
        spawn_local(async move {
            match fut.await {
                Ok(()) => {
                    if let Some(d) = done {
                        say(d, Tone::Ok);
                    }
                    on_changed.srun(());
                    if let Some(a) = after {
                        a();
                    }
                }
                Err(e) => say(e, Tone::Bad),
            }
        });
    };
    let small = "height: 26px";
    let cell = |w: u32| format!("width: {w}px; flex: 0 0 {w}px");
    let rl = rlabel.clone();
    let apply = move || {
        let Some(p) = plan.get_untracked() else {
            return;
        };
        let rl = rl.clone();
        spawn_local(async move {
            let body = format!(
                "{} channel{} change{}{}. Program the radio again afterwards.",
                p.moved,
                if p.moved == 1 { "" } else { "s" },
                if p.moved == 1 { "s" } else { "" },
                if p.took_out.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", and {} unverified entr{} off this radio (they stay in the library)",
                        p.took_out.len(),
                        if p.took_out.len() == 1 {
                            "y comes"
                        } else {
                            "ies come"
                        }
                    )
                }
            );
            if !confirm(ask_body(
                &format!("Lay out {rl} again?"),
                &body,
                "Lay out",
                false,
            ))
            .await
            {
                return;
            }
            match mem::layout_vbanks(rid, true, Some(p.spare)).await {
                Ok(_) => {
                    say(
                        format!(
                            "{rl} laid out with {} free channels in each virtual bank.",
                            p.spare
                        ),
                        Tone::Ok,
                    );
                    on_changed.srun(());
                    plan.sset(None);
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let rl2 = rlabel.clone();
    view! {
        <div class="ss-well" style="padding: 8px 10px; display: flex; flex-direction: column; gap: 6px; font-size: 12px">
            <span style="color: var(--muted)">"A virtual bank is a run of channels W1GIV keeps together. The same name on another radio keeps the same order there."</span>
            {move || banks.get().into_iter().map(|b| {
                let id = b.id;
                let bname = b.name.clone();
                let val = { let b = b.clone(); move || rows.with(|m| m.get(&id).cloned()).unwrap_or((b.name.clone(), b.first_label.clone(), b.last_label.clone())) };
                let (v1, v2, v3, v4) = (val.clone(), val.clone(), val.clone(), val.clone());
                let edit = move |k: u8, v: String| { let mut c = val(); match k { 0 => c.0 = v, 1 => c.1 = v, _ => c.2 = v }; rows.update(|m| { m.insert(id, c); }); };
                let (e1, e2, e3) = (edit.clone(), edit.clone(), edit);
                let (bn1, bn2, bn3) = (bname.clone(), bname.clone(), bname.clone());
                view! {
                    <form style="display: flex; gap: 4px; align-items: center; flex-wrap: wrap" on:submit=move |ev| {
                        ev.prevent_default();
                        let v = v4();
                        let body = json!({ "name": v.0, "first": v.1, "last": v.2 });
                        run(Box::pin(async move { es(mem::update_vbank(id, &body).await).map(|_| ()) }), Some(format!("{} saved.", v.0)), Some(Box::new(move || { rows.update(|m| { m.remove(&id); }); })));
                    }>
                        <input class="ss-input ss-input-sm" aria-label="Virtual bank name" prop:value=move || v1().0 on:input=move |e| e1(0, value_of(&e)) style="flex: 1 1 120px" />
                        <input class="ss-input ss-input-sm m" aria-label=format!("{bn1} first channel") prop:value=move || v2().1 on:input=move |e| e2(1, value_of(&e)) style=cell(52) />
                        <input class="ss-input ss-input-sm m" aria-label=format!("{bn2} last channel") prop:value=move || v3().2 on:input=move |e| e3(2, value_of(&e)) style=cell(52) />
                        {move || rows.with(|m| m.contains_key(&id)).then(|| view! { <button class="ss-btn ss-btn-xs" type="submit" style=small>"Save"</button> })}
                        <button class="ss-btn ss-btn-xs" type="button" style=small aria-label=format!("Delete the virtual bank {bn3}") on:click={ let bn = bname.clone(); move |_| { let bn = bn.clone(); run(Box::pin(async move { es(mem::remove_vbank(id).await).map(|_| ()) }), Some(format!("{bn} deleted. Its channels stay as they are.")), None) } }>"Delete"</button>
                    </form>
                }
            }).collect_view()}
            <form style="display: flex; gap: 4px; align-items: center; flex-wrap: wrap" on:submit=move |ev| {
                ev.prevent_default();
                let (n, f, l) = nu.get_untracked();
                let body = json!({ "name": n, "first": f, "last": l });
                run(Box::pin(async move { es(mem::create_vbank(rid, &body).await).map(|_| ()) }), Some(format!("{} added.", n.trim())), Some(Box::new(move || nu.set(Default::default()))));
            }>
                <input class="ss-input ss-input-sm" aria-label="New virtual bank name" placeholder="New virtual bank" prop:value=move || nu.get().0 on:input=move |e| nu.update(|x| x.0 = value_of(&e)) style="flex: 1 1 120px" />
                <input class="ss-input ss-input-sm m" aria-label="New virtual bank first channel" placeholder="First" prop:value=move || nu.get().1 on:input=move |e| nu.update(|x| x.1 = value_of(&e)) style=cell(52) />
                <input class="ss-input ss-input-sm m" aria-label="New virtual bank last channel" placeholder="Last" prop:value=move || nu.get().2 on:input=move |e| nu.update(|x| x.2 = value_of(&e)) style=cell(52) />
                <button class="ss-btn ss-btn-xs" type="submit" style=small disabled=move || { let n = nu.get(); n.0.trim().is_empty() || n.1.trim().is_empty() || n.2.trim().is_empty() }>"Add"</button>
            </form>
            <div style="display: flex; gap: 6px; flex-wrap: wrap">
                {move || banks.get().is_empty().then(|| { let rl = rl2.clone(); view! { <button class="ss-btn ss-btn-xs" style=small on:click=move |_| {
                    let rl = rl.clone();
                    run(Box::pin(async move { let made = es(mem::seed_vbanks(rid).await)?; say(format!("{} virtual banks made from the categories on {rl}. Nothing moved.", made.len()), Tone::Ok); Ok(()) }), None, None)
                }>"Make from categories"</button> } })}
                {move || (!banks.get().is_empty()).then(|| view! { <button class="ss-btn ss-btn-xs" style=small on:click=move |_| { spawn_local(async move { match mem::layout_vbanks(rid, false, None).await { Ok(p) => plan.sset(Some(p)), Err(e) => say(e.message, Tone::Bad) } }); }>"Lay out with 2 free in each"</button> })}
            </div>
            {move || plan.get().map(|p| {
                let apply = apply.clone();
                view! {
                    <div role="status" style="display: flex; flex-direction: column; gap: 3px; border-top: 1px solid var(--line); padding-top: 6px">
                        {p.banks.iter().map(|b| view! { <span class="m">{format!("{}: {} to {}, {} entries{}", b.name, b.from, b.to, b.entries, if b.took_out.is_empty() { String::new() } else { format!("; off: {}", b.took_out.iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(", ")) })}</span> }).collect_view()}
                        <span>{if p.moved != 0 { format!("{} channels change.", p.moved) } else { "Nothing moves.".into() }}{if p.took_out.is_empty() { String::new() } else { format!(" {} unverified entries come off to make room; verified ones never do.", p.took_out.len()) }}</span>
                        <div style="display: flex; gap: 6px">
                            <button class="ss-btn ss-btn-primary ss-btn-xs" style=small disabled=p.moved == 0 on:click=move |_| apply()>"Apply"</button>
                            <button class="ss-btn ss-btn-xs" style=small on:click=move |_| plan.set(None)>"Cancel"</button>
                        </div>
                    </div>
                }
            })}
        </div>
    }
}

/// Put the selected entry at the end of a virtual bank on the radios ticked: each shows its room, the unverified entry
/// that would come off when the bank is full, or why it cannot hold the entry.
#[component]
fn AddToVBank(e: Memory, names: Vec<String>, on_done: Callback<()>) -> impl IntoView {
    let eid = e.id;
    let ename = e.name.clone();
    let default = names
        .iter()
        .find(|n| n.to_lowercase() == e.group.to_lowercase())
        .or(names.first())
        .cloned()
        .unwrap_or_default();
    let name = RwSignal::new(default);
    let choices = RwSignal::new(None::<Vec<VBankChoice>>);
    let ticked = RwSignal::new(BTreeSet::<i64>::new());
    let busy = RwSignal::new(false);
    let radios_n = e.radios.len();
    let _ = radios_n;
    Effect::new(move |_| {
        let n = name.get();
        choices.set(None);
        ticked.set(BTreeSet::new());
        spawn_local(async move {
            let c = mem::vbank_choices(eid, &n).await.unwrap_or_default();
            if name.try_get_untracked().as_ref() == Some(&n) {
                choices.sset(Some(c));
            }
        });
    });
    let usable = |c: &VBankChoice| {
        c.on.is_none() && c.refuse.is_none() && (!c.bank.full || c.bank.drop_candidate.is_some())
    };
    let status = |c: &VBankChoice| -> String {
        if let Some(on) = &c.on {
            format!("already on {on}")
        } else if let Some(rf) = &c.refuse {
            format!("cannot hold it: {rf}")
        } else if c.bank.full {
            match &c.bank.drop_candidate {
                Some(d) => format!("full: {} comes off (not verified)", d.name),
                None => "full, and every entry in it is verified".into(),
            }
        } else {
            format!(
                "{} free{}",
                c.bank.free,
                if c.rx_only {
                    ", receive only there"
                } else {
                    ""
                }
            )
        }
    };
    let add = move || {
        let Some(cs) = choices.get_untracked() else {
            return;
        };
        let ename = ename.clone();
        busy.set(true);
        // everything the loop needs is read now: a bank is never skipped because the page was left half way
        let nm = name.get_untracked();
        let want = ticked.get_untracked();
        let cs: Vec<_> = cs.into_iter().filter(|x| want.contains(&x.rig)).collect();
        spawn_local(async move {
            let (mut done, mut bad) = (vec![], vec![]);
            for c in cs.iter() {
                match mem::assign_to_vbank(eid, c.rig, &nm, c.bank.full).await {
                    Ok(s) => done.push(format!(
                        "{} {}{}",
                        c.rig_name,
                        s.label,
                        s.took_out
                            .map(|t| format!(" ({} came off)", t.name))
                            .unwrap_or_default()
                    )),
                    Err(err) => bad.push(format!("{}: {}", c.rig_name, err.message)),
                }
            }
            busy.sset(false);
            let text = [
                if done.is_empty() {
                    String::new()
                } else {
                    format!("{ename} added to {nm} on {}.", done.join(", "))
                },
                bad.join(" "),
            ]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
            say(text, if bad.is_empty() { Tone::Ok } else { Tone::Warn });
            on_done.srun(());
        });
    };
    view! {
        <div style="flex: 1 1 100%; display: flex; flex-direction: column; gap: 4px; font-size: 12px; padding-bottom: 3px">
            <label style="display: flex; gap: 6px; align-items: center; flex-wrap: wrap"><span class="ss-label">"Add to virtual bank"</span>
                <select class="ss-input ss-input-sm" on:change=move |ev| name.set(value_of(&ev)) style="width: auto">
                    {names.iter().map(|n| { let n2 = n.clone(); view! { <option value=n.clone() selected=move || name.get() == n2>{n.clone()}</option> } }).collect_view()}
                </select></label>
            {move || match choices.get() {
                None => view! { <span style="color: var(--muted)">"Checking the radios"</span> }.into_any(),
                Some(cs) => {
                    let any = cs.iter().any(|c| usable(c));
                    view! {
                        {cs.into_iter().map(|c| {
                            let ok = usable(&c);
                            let rig = c.rig;
                            let st = status(&c);
                            view! { <label class="ss-check" style=format!("display: flex; gap: 6px; align-items: center; min-height: 26px; color: {}", if ok { "var(--ink)" } else { "var(--muted)" })>
                                <input type="checkbox" disabled=!ok prop:checked=move || ticked.get().contains(&rig) on:change=move |ev| { let on = checked_of(&ev); ticked.update(|t| { if on { t.insert(rig); } else { t.remove(&rig); } }); } />
                                <span style="font-weight: 500">{c.rig_name.clone()}</span><span>{st}</span>
                            </label> }
                        }).collect_view()}
                        {any.then(|| { let add = add.clone(); view! { <button class="ss-btn ss-btn-sm" style="align-self: flex-start; padding: 0 10px" disabled=move || ticked.get().is_empty() || busy.get() on:click=move |_| add()>{move || { let n = ticked.get().len(); format!("Add to {} radio{}", if n == 0 { String::new() } else { n.to_string() }, if n == 1 { "" } else { "s" }) }}</button> } })}
                    }.into_any()
                }
            }}
        </div>
    }
}

#[derive(Clone, PartialEq)]
struct Slot {
    ch: i64,
    c: Channel,
    m: Memory,
}

/// Rows of the library drawn at first, and added by each "Show more".
const ROWS: usize = 200;

/// A radio's channels are drawn this many at a time, a turn of the page between them: 500 at once held it for a third of
/// a second.
const PART: usize = 60;

/// The buttons beside a channel, by its place in its bank.
type Controls = Arc<dyn Fn(usize, &Slot) -> AnyView + Send + Sync>;

/// How many channels are drawn so far: `PART` at first, then more until all of `total` are.
fn drawn_bit_by_bit(total: usize) -> RwSignal<usize> {
    let drawn = RwSignal::new(PART);
    if total > PART {
        leptos::task::spawn_local(async move {
            let mut n = PART;
            while n < total {
                gloo_timers::future::TimeoutFuture::new(0).await;
                n += PART;
                // the page or the list may be gone by now
                if drawn.try_set(n).is_some() {
                    return;
                }
            }
        });
    }
    drawn
}

#[component]
pub fn Memories() -> impl IntoView {
    let mems = use_load(|| mem::list());
    let rigsl = use_load(|| rigs::list());
    let vbs = use_load(|| mem::vbanks());
    let cx = Cx { mems, vbs };
    let vb_edit = RwSignal::new(false);
    let (radio, set_radio) = query_state("radio", "");
    let (group, set_group) = query_state("group", "All");
    let (sort, set_sort) = query_state("sort", "cat");
    let (vf, set_vf) = query_state("verified", "all");
    let sel_id = RwSignal::new(None::<i64>);
    let form = RwSignal::new(None::<(Option<i64>, Draft)>);
    let dropping = RwSignal::new(false);
    let q = RwSignal::new(String::new());
    let more = RwSignal::new(false);
    let rename = RwSignal::new(None::<(i64, String)>);
    let file = NodeRef::<leptos::html::Input>::new();
    let narrow = use_narrow();

    // a library of thousands is drawn a part at a time: all of it at once held the page for over half a second
    let shown = RwSignal::new(ROWS);
    Effect::new(move |_| {
        (q.track(), group.track(), sort.track(), vf.track());
        shown.set(ROWS);
    });
    let lib = Memo::new(move |_| mems.state.get().data.unwrap_or_default());
    let all_rigs = Memo::new(move |_| rigsl.state.get().data.unwrap_or_default());
    // Only radios that have memory channels: a rig with no channel count (an HF rig, an SDR) has nothing to plan.
    let radios = Memo::new(move |_| {
        all_rigs
            .get()
            .into_iter()
            .filter(|r| r.kind != "accessory" && r.channels.unwrap_or(0) > 0)
            .collect::<Vec<_>>()
    });
    let rsel = Memo::new(move |_| {
        let (l, p) = (radios.get(), radio.get());
        l.iter()
            .find(|x| x.id.to_string() == p)
            .or_else(|| l.iter().find(|x| x.active))
            .or_else(|| l.first())
            .cloned()
    });
    let name_of = move |id: i64| {
        all_rigs
            .get()
            .iter()
            .find(|y| y.id == id)
            .map(radio_label)
            .unwrap_or_else(|| format!("#{id}"))
    };
    let slots = Memo::new(move |_| {
        let Some(r) = rsel.get() else { return vec![] };
        let mut v: Vec<Slot> = lib
            .get()
            .into_iter()
            .flat_map(|m| {
                m.radios
                    .iter()
                    .filter(|s| s.rig == r.id)
                    .map(|s| Slot {
                        ch: s.channel,
                        c: s.clone(),
                        m: m.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        v.sort_by_key(|s| s.ch);
        v
    });
    let in_group = Memo::new(move |_| {
        let g = group.get();
        if g == "All" {
            lib.get()
        } else {
            lib.get().into_iter().filter(|e| e.group == g).collect()
        }
    });
    let rows = Memo::new(move |_| {
        let words: Vec<String> = q
            .get()
            .trim()
            .to_lowercase()
            .split_whitespace()
            .map(String::from)
            .collect();
        let matched: Vec<Memory> = if words.is_empty() {
            in_group.get()
        } else {
            in_group
                .get()
                .into_iter()
                .filter(|e| {
                    let t = format!(
                        "{} {} {} {} {}",
                        e.name,
                        mem::fmt_mhz(e.freq, 4),
                        e.mode,
                        e.site,
                        e.notes
                    )
                    .to_lowercase();
                    words.iter().all(|w| t.contains(w.as_str()))
                })
                .collect()
        };
        let v = vf.get();
        let mut kept: Vec<Memory> = matched
            .into_iter()
            .filter(|e| {
                v == "all"
                    || (if v == "none" {
                        e.verified.is_none()
                    } else if v == "scan" {
                        e.heard.is_some() && e.verified.is_none()
                    } else {
                        e.verified.as_ref().map_or(false, |x| x.state == v)
                    })
            })
            .collect();
        let s = sort.get();
        if s != "cat" {
            kept.sort_by(|a, b| match s.as_str() {
                "near" => a
                    .distance_mi
                    .unwrap_or(f64::INFINITY)
                    .partial_cmp(&b.distance_mi.unwrap_or(f64::INFINITY))
                    .unwrap_or(std::cmp::Ordering::Equal),
                "freq" => a
                    .freq
                    .partial_cmp(&b.freq)
                    .unwrap_or(std::cmp::Ordering::Equal),
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            });
        }
        kept
    });
    let groups = Memo::new(move |_| {
        let l = lib.get();
        let mut out: Vec<String> = GROUPS
            .iter()
            .filter(|g| l.iter().any(|e| e.group == **g))
            .map(|g| g.to_string())
            .collect();
        for e in &l {
            if !e.group.is_empty() && !out.contains(&e.group) {
                out.push(e.group.clone());
            }
        }
        out
    });
    let all_banks = Memo::new(move |_| vbs.state.get().data.unwrap_or_default());
    let bank_names = Memo::new(move |_| {
        let mut m = BTreeMap::<String, String>::new();
        for b in all_banks.get() {
            m.insert(b.name.to_lowercase(), b.name);
        }
        let mut v: Vec<String> = m.into_values().collect();
        v.sort_by_key(|a| a.to_lowercase());
        v
    });
    let my_banks = Memo::new(move |_| {
        let Some(r) = rsel.get() else { return vec![] };
        let mut v: Vec<VBank> = all_banks
            .get()
            .into_iter()
            .filter(|b| b.rig == r.id)
            .collect();
        v.sort_by_key(|b| b.first);
        v
    });
    let sel = Memo::new(move |_| {
        sel_id
            .get()
            .and_then(|i| lib.get().into_iter().find(|e| e.id == i))
    });
    let in_radios = move |e: &Memory| {
        let rs = radios.get();
        if rs.len() > 1 && rs.iter().all(|x| e.radios.iter().any(|s| s.rig == x.id)) {
            format!("All {}", rs.len())
        } else {
            e.radios
                .iter()
                .map(|s| format!("{} {}", name_of(s.rig), s.label))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };

    // Memories.tsx:259 assign
    let assign = move |id: i64| {
        let Some(r) = rsel.get_untracked() else {
            return;
        };
        let e = lib.get_untracked().into_iter().find(|x| x.id == id);
        if let Some(have) = e
            .as_ref()
            .and_then(|e| e.radios.iter().find(|s| s.rig == r.id))
        {
            say(
                format!(
                    "{} is already in {} on channel {}.",
                    e.as_ref().unwrap().name,
                    radio_label(&r),
                    have.label
                ),
                Tone::Info,
            );
            return;
        }
        spawn_local(async move {
            cx.act(
                async {
                    let s = es(mem::assign(id, r.id, None, json!({})).await)?;
                    say(
                        format!(
                            "{} put on {} channel {}{}{}.",
                            e.map(|e| e.name).unwrap_or_default(),
                            radio_label(&r),
                            s.label,
                            if s.name.is_empty() {
                                String::new()
                            } else {
                                format!(" as \"{}\"", s.name)
                            },
                            if s.rx_only {
                                ", receive only on this radio"
                            } else {
                                ""
                            }
                        ),
                        Tone::Info,
                    );
                    Ok(())
                },
                None,
            )
            .await;
        });
    };
    let add_group = move |radio_r: Rig| {
        spawn_local(async move {
            let g = group.get_untracked();
            let in_g = in_group.get_untracked().len();
            let _ = in_g;
            cx.act(
                async {
                    let x = es(mem::plan_group(radio_r.id, &g).await)?;
                    let list = |l: &Vec<String>| {
                        l.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
                            + &if l.len() > 5 {
                                format!(" and {} more", l.len() - 5)
                            } else {
                                String::new()
                            }
                    };
                    let parts = [
                        format!(
                            "{} {} entries put on {}{}.",
                            x.added,
                            g,
                            radio_label(&radio_r),
                            if x.already != 0 {
                                format!(", {} were already on it", x.already)
                            } else {
                                String::new()
                            }
                        ),
                        if x.outside.is_empty() {
                            String::new()
                        } else {
                            format!("Outside what it receives: {}.", list(&x.outside))
                        },
                        if x.mode.is_empty() {
                            String::new()
                        } else {
                            format!("Its memories cannot hold: {}.", list(&x.mode))
                        },
                        if x.full.is_empty() {
                            String::new()
                        } else {
                            format!("No channels left for: {}.", list(&x.full))
                        },
                    ];
                    let warn = !x.outside.is_empty() || !x.mode.is_empty() || !x.full.is_empty();
                    say(
                        parts
                            .into_iter()
                            .filter(|p| !p.is_empty())
                            .collect::<Vec<_>>()
                            .join(" "),
                        if warn { Tone::Warn } else { Tone::Ok },
                    );
                    Ok(())
                },
                None,
            )
            .await;
        });
    };
    let mark = move |e: Memory, state: &'static str| {
        let r = rsel.get_untracked();
        spawn_local(async move {
            let done = if !state.is_empty() {
                format!(
                    "{} marked {}{}.",
                    e.name,
                    if state == "txrx" { "worked" } else { "heard" },
                    r.as_ref()
                        .map(|r| format!(" on {}", radio_label(r)))
                        .unwrap_or_default()
                )
            } else {
                format!("{}: mark cleared.", e.name)
            };
            cx.act(
                async {
                    es(mem::set_verified(e.id, state, r.as_ref().map(|r| r.id)).await).map(|_| ())
                },
                Some(done),
            )
            .await;
        });
    };
    let channel_set = move |e: Memory, v: Value| async move {
        let Some(r) = rsel.get_untracked() else {
            return;
        };
        cx.act(
            async { es(mem::update_channel(e.id, r.id, &v).await).map(|_| ()) },
            None,
        )
        .await;
    };
    let save = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        let Some((id, d)) = form.get_untracked() else {
            return;
        };
        let body = from_draft(&d);
        spawn_local(async move {
            cx.act(
                async {
                    let m = match id {
                        Some(i) => es(mem::update_memory(i, &body).await)?,
                        None => es(mem::create_memory(&body).await)?,
                    };
                    sel_id.sset(Some(m.id));
                    form.sset(None);
                    say(format!("{} saved.", m.name), Tone::Ok);
                    if group
                        .try_get_untracked()
                        .is_some_and(|g| g != "All" && g != m.group)
                    {
                        set_group.srun("All".into());
                    }
                    Ok(())
                },
                None,
            )
            .await;
        });
    };
    // Memories.tsx:296 remove
    let remove = move |e: Memory| {
        spawn_local(async move {
            // the server reads a small offset as MHz or kHz, so one under 100 kHz could not be put back as it was: ask first
            let can_undo = e.offset == 0.0 || e.offset.abs() >= 100_000.0;
            if !can_undo && !confirm(ask_body(&format!("Delete {}?", e.name), "It goes from the library and from every radio's channel plan. This cannot be undone.", "Delete", true)).await { return; }
            let id = e.id;
            if !cx
                .act(async { es(mem::remove_memory(id).await).map(|_| ()) }, None)
                .await
            {
                return;
            }
            sel_id.sset(None);
            let undo: Option<UndoFn> = if can_undo {
                let e2 = e.clone();
                Some(Rc::new(move || {
                    let e = e2.clone();
                    Box::pin(async move {
                        let body = json!({ "name": e.name, "freq": e.freq, "mode": e.mode, "offset": e.offset, "toneMode": e.tone_mode, "tone": e.tone, "ctone": e.ctone, "dtcs": e.dtcs, "rxDtcs": e.rx_dtcs, "dtcsPolarity": e.dtcs_polarity, "crossMode": e.cross_mode, "duplex": e.duplex, "dataMode": e.data_mode, "filter": e.filter, "tstep": e.tstep, "skip": e.skip, "dvCode": e.dv_code, "urcall": e.urcall, "rpt1call": e.rpt1call, "rpt2call": e.rpt2call, "group": e.group, "notes": e.notes, "lat": e.lat, "lon": e.lon, "site": e.site });
                        let m = es(mem::create_memory(&body).await)?;
                        for s in &e.radios {
                            es(mem::assign(
                                m.id,
                                s.rig,
                                Some(json!(s.channel)),
                                json!({ "name": s.name, "settings": s.settings }),
                            )
                            .await)?;
                        }
                        mems.reload();
                        Ok(format!("{} is back.", e.name))
                    }) as Pin<Box<dyn Future<Output = Result<String, String>>>>
                }))
            } else {
                None
            };
            say_undo(
                format!(
                    "{} deleted from the library and every radio's plan.",
                    e.name
                ),
                Tone::Info,
                undo,
            );
        });
    };
    let import_csv = move |f: web_sys::File| {
        spawn_local(async move {
            let text = match wasm_bindgen_futures::JsFuture::from(f.text()).await {
                Ok(t) => t.as_string().unwrap_or_default(),
                Err(_) => return,
            };
            if let Some(i) = file.try_get_untracked().flatten() {
                i.set_value("");
            }
            let fname = f.name();
            cx.act(async {
                let res = es(mem::import_chirp(&text).await)?;
                let parts = [
                    if res.rows != 0 { format!("{fname}: {} entries added to the library{}.", res.added, if res.skipped != 0 { format!(", {} already there", res.skipped) } else { String::new() }) } else if !res.rejected.is_empty() { format!("{fname}: no usable channels.") } else { format!("{fname}: no channels found. Expected a CHIRP CSV export.") },
                    if res.moved.is_empty() { String::new() } else { format!("Moved to a free channel (their Location was taken or not valid): {}.", res.moved.iter().map(|m| format!("{} {} to {:03}", m.name, m.location.map(|l| l.to_string()).unwrap_or("none".into()), m.channel)).collect::<Vec<_>>().join(", ")) },
                    if res.rejected.is_empty() { String::new() } else { format!("Not imported: {}.", res.rejected.join("; ")) },
                ];
                say(parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" "), if res.rejected.is_empty() { Tone::Ok } else { Tone::Warn });
                Ok(())
            }, None).await;
        });
    };
    let valid = move || {
        form.get().map_or(false, |(_, d)| {
            !d["n"].trim().is_empty() && rigs::parse_mhz(&d["f"]).unwrap_or(0.0) > 0.0
        })
    };
    let next_free = move || {
        let t: BTreeSet<i64> = slots.get().iter().map(|s| s.ch).collect();
        let mut c = 1;
        while t.contains(&c) {
            c += 1;
        }
        c
    };
    let dset = move |k: &'static str| {
        move |e: web_sys::Event| {
            form.update(|f| {
                if let Some((_, d)) = f {
                    d.insert(k, value_of(&e));
                }
            })
        }
    };
    let dget = move |k: &'static str| {
        form.with(|f| {
            f.as_ref()
                .and_then(|(_, d)| d.get(k).cloned())
                .unwrap_or_default()
        })
    };
    let error = Memo::new(move |_| mems.state.get().error.or(rigsl.state.get().error));
    let ready =
        Memo::new(move |_| mems.state.get().data.is_some() && rigsl.state.get().data.is_some());
    let sel_style = "height: 26px; font-size: 12px; padding: 0 10px";

    view! {
           {move || {
               if ready.get() { return ().into_any(); }
               view! { <PageHeader title="Memories" />{match error.get() { Some(e) => view! { <Failed error=e retry=Callback::new(move |_| { mems.reload(); rigsl.reload(); }) /> }.into_any(), None => view! { <Loading /> }.into_any() }} }.into_any()
           }}
           {move || ready.get().then(|| view! {
           <PageHeader title="Memories" sub="One library, pushed to every radio">
               <input node_ref=file aria-label="CHIRP CSV file to import" type="file" accept=".csv,text/csv" hidden on:change=move |e| { let t = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()); if let Some(f) = t.and_then(|i| i.files()).and_then(|l| l.get(0)) { import_csv(f); } } />
               <button class="ss-btn" on:click=move |_| { if let Some(i) = file.get_untracked() { i.click(); } }>"Import CHIRP CSV"</button>
               <a class="ss-btn" href=mem::chirp_url(None) download style="text-decoration: none">"Export CHIRP CSV"</a>
               <button class="ss-btn ss-btn-primary" on:click=move |_| form.set(Some((None, blank())))>"New entry"</button>
           </PageHeader>
           <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
               <nav aria-label="Library categories" style=move || format!("flex: {}; display: flex; flex-direction: column; gap: 2px", if narrow.get() { "1 1 100%" } else { "0 0 180px" })>
                   <span class="ss-label" style="padding: 0 10px 6px">"Categories"</span>
                   {move || {
                       let l = lib.get();
                       std::iter::once(("All".to_string(), l.len())).chain(groups.get().into_iter().map(|g| { let c = l.iter().filter(|e| e.group == g).count(); (g, c) })).map(|(g, c)| {
                           let gl = g.to_lowercase();
    let (g1, g2, g3) = (g.clone(), g.clone(), g.clone());
                           view! { <a href=format!("#{}", gl) aria-current=move || (group.get() == g1).then_some("true") on:click=move |e| { e.prevent_default(); set_group.run(g2.clone()); }
                               style=move || { let on = group.get() == g3; format!("display: flex; align-items: center; height: {}px; padding: 0 10px; margin: 0; border-radius: var(--radius-md); text-decoration: none; color: var(--ink); font-size: 13px; font-weight: {}; background: {}", if narrow.get() { 44 } else { 32 }, if on { 600 } else { 500 }, if on { "var(--accent-soft)" } else { "transparent" }) }>
                               <span style="flex: 1">{g}</span><span class="m" style="font-size: 12px; color: var(--muted)">{c}</span>
                           </a> }
                       }).collect_view()
                   }}
               </nav>
               <section class="ss-panel" aria-label="Library entries" style="flex: 1 1 480px; min-width: 0; overflow: hidden">
                   <div style="display: flex; align-items: center; gap: 8px; padding: 12px 14px 6px; flex-wrap: wrap">
                       <h2>{move || { let g = group.get(); if g == "All" { "All entries".to_string() } else { g } }}</h2><div style="flex: 1"></div>
                       <input class="ss-input ss-input-sm" type="search" aria-label="Search the library" placeholder="Search name, MHz, place, notes" prop:value=move || q.get() on:input=move |e| q.set(value_of(&e)) style="flex: 0 1 220px" />
                       <select class="ss-input ss-input-sm" aria-label="Sort" on:change=move |e| set_sort.run(value_of(&e)) style="flex: 0 0 auto; width: auto">{SORTS.iter().map(|(v, l)| view! { <option value=*v selected=move || sort.get() == *v>"Sort: "{*l}</option> }).collect_view()}</select>
                       <select class="ss-input ss-input-sm" aria-label="Verified" on:change=move |e| set_vf.run(value_of(&e)) style="flex: 0 0 auto; width: auto">{VFILTER.iter().map(|(v, l)| view! { <option value=*v selected=move || vf.get() == *v>{if *v == "all" { "Verified: all".to_string() } else { l.to_string() }}</option> }).collect_view()}</select>
                       {move || rsel.get().map(|r| view! { <span style="font-size: 12px; color: var(--muted)">{if narrow.get() { format!("Tap a row, then use Add to {}", radio_label(&r)) } else { format!("Drag rows onto a radio, or select a row and use Add to {}", radio_label(&r)) }}</span> })}
                   </div>
                   {move || form.get().is_some().then(|| view! {
                       <form on:submit=save style="display: flex; gap: 8px; flex-wrap: wrap; align-items: flex-end; padding: 8px 14px 12px; border-bottom: 1px solid var(--line)">
                           <label style="flex: 2 1 160px; display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Name"</span><input class="ss-input" autofocus prop:value=move || dget("n") on:input=dset("n") /></label>
                           <label style="flex: 1 1 90px; display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Freq (MHz)"</span><input class="ss-input m" inputmode="decimal" prop:value=move || dget("f") on:input=dset("f") placeholder="146.520" /></label>
                           <label style="flex: 0 1 80px; display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Mode"</span>
                               <select class="ss-input" on:change=dset("mode")>{move || { let cur = dget("mode"); let mut l: Vec<String> = vec![cur.clone()]; for m in MODES { if *m != cur { l.push(m.to_string()); } } l.into_iter().map(|m| { let on = m == cur; let m2 = m.clone(); view! { <option value=m2 selected=on>{m}</option> } }).collect_view() }}</select></label>
                           <label style="flex: 0 1 80px; display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Offset"</span><input class="ss-input m" prop:value=move || dget("off") on:input=dset("off") placeholder="+0.6" /></label>
                           <label style="flex: 0 1 80px; display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Tone"</span><input class="ss-input m" prop:value=move || dget("tone") on:input=dset("tone") placeholder="100.0" /></label>
                           <label style="flex: 1 1 110px; display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Category"</span>
                               <input class="ss-input" list="mem-groups" prop:value=move || dget("group") on:input=dset("group") />
                               <datalist id="mem-groups">{move || { let mut l: Vec<String> = GROUPS.iter().map(|g| g.to_string()).collect(); for g in groups.get() { if !l.contains(&g) { l.push(g); } } l.into_iter().map(|g| view! { <option value=g></option> }).collect_view() }}</datalist></label>
                           <button type="button" class="ss-btn" aria-expanded=move || more.get().to_string() on:click=move |_| more.update(|m| *m = !*m)>{move || if more.get() { "Fewer fields" } else { "All fields" }}</button>
                           {move || more.get().then(|| view! {
                               <div style="flex: 1 1 100%; display: flex; gap: 8px; flex-wrap: wrap; align-items: flex-end">
                                   <label style=fld("120px")><span class="ss-label">"Tone mode"</span><select class="ss-input" on:change=dset("toneMode")>{TONE_MODES.iter().map(|(v, l)| view! { <option value=*v selected=move || dget("toneMode") == *v>{*l}</option> }).collect_view()}</select></label>
                                   <label style=fld("80px")><span class="ss-label">"RX tone"</span><input class="ss-input m" prop:value=move || dget("ctone") on:input=dset("ctone") placeholder="same" /></label>
                                   <label style=fld("70px")><span class="ss-label">"DCS"</span><input class="ss-input m" prop:value=move || dget("dtcs") on:input=dset("dtcs") placeholder="023" /></label>
                                   <label style=fld("70px")><span class="ss-label">"RX DCS"</span><input class="ss-input m" prop:value=move || dget("rxDtcs") on:input=dset("rxDtcs") placeholder="same" /></label>
                                   <label style=fld("70px")><span class="ss-label">"Polarity"</span><select class="ss-input" on:change=dset("pol")>{["", "NN", "NR", "RN", "RR"].iter().map(|v| view! { <option value=*v selected=move || dget("pol") == *v>{if v.is_empty() { "NN" } else { v }}</option> }).collect_view()}</select></label>
                                   {move || (dget("toneMode") == "Cross").then(|| view! { <label style=fld("120px")><span class="ss-label">"Cross mode"</span><select class="ss-input" on:change=dset("cross")>{std::iter::once("").chain(mem::CROSS_MODES.iter().copied()).map(|v| view! { <option value=v selected=move || dget("cross") == v>{if v.is_empty() { "Pick one" } else { v }}</option> }).collect_view()}</select></label> })}
                                   <label style=fld("140px")><span class="ss-label">"Duplex"</span><select class="ss-input" on:change=dset("duplex")>{DUPLEX.iter().map(|(v, l)| view! { <option value=*v selected=move || dget("duplex") == *v>{*l}</option> }).collect_view()}</select></label>
                                   {move || (dget("duplex") == "split").then(|| view! { <label style=fld("100px")><span class="ss-label">"TX freq (MHz)"</span><input class="ss-input m" prop:value=move || dget("tx") on:input=dset("tx") /></label> })}
                                   <label style=fld("70px")><span class="ss-label">"Step kHz"</span><input class="ss-input m" prop:value=move || dget("tstep") on:input=dset("tstep") placeholder="5" /></label>
                                   <label style=fld("70px")><span class="ss-label">"Filter"</span><select class="ss-input" on:change=dset("filter")>{["", "1", "2", "3"].iter().map(|v| view! { <option value=*v selected=move || dget("filter") == *v>{if v.is_empty() { "Default".to_string() } else { format!("FIL{v}") }}</option> }).collect_view()}</select></label>
                                   <label style=fld("90px")><span class="ss-label">"Skip"</span><select class="ss-input" on:change=dset("skip")>{[("", "Scan it"), ("S", "Skip"), ("P", "Priority")].iter().map(|(v, l)| view! { <option value=*v selected=move || dget("skip") == *v>{*l}</option> }).collect_view()}</select></label>
                                   <label class="ss-check" style="display: flex; align-items: center; gap: 6px; height: 34px; font-size: 13px"><input type="checkbox" prop:checked=move || !dget("dataMode").is_empty() on:change=move |e| { let on = checked_of(&e); form.update(|f| if let Some((_, d)) = f { d.insert("dataMode", if on { "1".into() } else { String::new() }); }); } />"Data mode"</label>
                                   {move || (dget("mode") == "DV").then(|| view! {
                                       <label style=fld("60px")><span class="ss-label">"DV code"</span><input class="ss-input m" prop:value=move || dget("dv") on:input=dset("dv") placeholder="0" /></label>
                                       <label style=fld("90px")><span class="ss-label">"UR"</span><input class="ss-input m" prop:value=move || dget("ur") on:input=dset("ur") placeholder="CQCQCQ" /></label>
                                       <label style=fld("90px")><span class="ss-label">"RPT1"</span><input class="ss-input m" prop:value=move || dget("r1") on:input=dset("r1") /></label>
                                       <label style=fld("90px")><span class="ss-label">"RPT2"</span><input class="ss-input m" prop:value=move || dget("r2") on:input=dset("r2") /></label>
                                   })}
                                   <label style=fld("90px")><span class="ss-label">"Lat"</span><input class="ss-input m" prop:value=move || dget("lat") on:input=dset("lat") /></label>
                                   <label style=fld("90px")><span class="ss-label">"Lon"</span><input class="ss-input m" prop:value=move || dget("lon") on:input=dset("lon") /></label>
                                   <label style=fld("160px")><span class="ss-label">"Site"</span><input class="ss-input" prop:value=move || dget("site") on:input=dset("site") placeholder="what the position is" /></label>
                                   <label style=format!("{}; flex: 1 1 260px", fld("260px"))><span class="ss-label">"Notes"</span><input class="ss-input" prop:value=move || dget("notes") on:input=dset("notes") /></label>
                               </div>
                           })}
                           <button type="button" class="ss-btn" on:click=move |_| form.set(None)>"Cancel"</button>
                           <button type="submit" class="ss-btn ss-btn-primary" disabled=move || !valid()>{move || if form.get().and_then(|f| f.0).is_some() { "Save" } else { "Add" }}</button>
                       </form>
                   })}
                   {move || sel.get().map(|s| {
                       let sid = s.id;
                       let (s1, s2, s3, s4, s5, s6, s7) = (s.clone(), s.clone(), s.clone(), s.clone(), s.clone(), s.clone(), s.clone());
                       let r = rsel.get();
                       let rl = r.as_ref().map(radio_label);
                       let on_rig = s.verified.as_ref().and_then(|v| v.rig).map(|i| name_of(i));
                       let vtext = match &s.verified { Some(v) => format!("{}{}, {}", verified_text(&s), on_rig.map(|n| format!(" on {n}")).unwrap_or_default(), day(&v.at)), None => "Not checked".into() };
                       let tt = mem::tone_text(&s);
                       let detail = [
                           Some(s.group.clone()),
                           (!s.site.is_empty()).then(|| format!("{}{}", s.site, if s.distance_mi.is_some() { format!(", {}", mem::dist_text(&s)) } else { String::new() })),
                           (!tt.is_empty()).then(|| format!("Tone {tt}")),
                           Some(if s.duplex == "split" { format!("Split, TX {}", mem::fmt_mhz(s.freq + s.offset, 4)) } else if s.duplex == "off" { "Receive only".into() } else { String::new() }),
                           s.tstep.filter(|x| *x != 0.0).map(|x| format!("Step {} kHz", js_num(x))),
                           s.filter.filter(|x| *x != 0).map(|x| format!("FIL{x}")),
                           s.data_mode.then(|| "Data mode".to_string()),
                           Some(if s.skip == "S" { "Skipped in scans".into() } else if s.skip == "P" { "Priority".into() } else { String::new() }),
                           (!s.urcall.is_empty() || !s.rpt1call.is_empty()).then(|| format!("UR {} RPT1 {} RPT2 {}", s.urcall, s.rpt1call, s.rpt2call)),
                           Some(s.notes.clone()),
                       ].into_iter().flatten().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                       let heard_chip = s.heard.clone().filter(|_| s.verified.is_none()).map(|h| format!("Scanner heard activity {} on {}", day(&h.at), name_of(h.rig)));
                       let names = bank_names.get();
                       view! {
                           <div style="display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin: 4px 14px 8px; background: var(--accent-soft); border: 1px solid var(--accent-soft); border-radius: var(--radius-lg); padding: 5px 6px 5px 12px; font-size: 13px">
                               <span style=move || format!("font-weight: 600; flex: {}; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding-top: {}px", if narrow.get() { "1 1 100%" } else { "1" }, if narrow.get() { 3 } else { 0 })>{s.name.clone()}</span>
                               {rl.clone().map(|l| view! { <button class="ss-btn" style=sel_style on:click=move |_| assign(sid)>"Add to "{l}</button> })}
                               <button class="ss-btn" style=sel_style on:click=move |_| { form.set(Some((Some(s1.id), to_draft(&s1)))); }>"Edit"</button>
                               <button class="ss-btn ss-btn-danger" style=sel_style on:click=move |_| remove(s2.clone())>"Remove"</button>
                               <button class="ss-btn" style=sel_style on:click=move |_| sel_id.set(None)>"Clear"</button>
                               <div style="flex: 1 1 100%; display: flex; gap: 6px; flex-wrap: wrap; align-items: center; font-size: 12px">
                                   <span class="ss-label">"Verified"</span>
                                   <span>{vtext}</span>
                                   <button class="ss-btn ss-btn-xs"  on:click=move |_| mark(s3.clone(), "rx")>"Heard"{rl.clone().map(|l| format!(" on {l}"))}</button>
                                   <button class="ss-btn ss-btn-xs"  on:click=move |_| mark(s4.clone(), "txrx")>"Worked"{rl.clone().map(|l| format!(" on {l}"))}</button>
                                   {s.verified.is_some().then(|| view! { <button class="ss-btn ss-btn-xs"  on:click=move |_| mark(s5.clone(), "")>"Clear mark"</button> })}
                                   {heard_chip.map(|t| view! { <span class="ss-tag ss-info">{t}</span> })}
                               </div>
                               {(!names.is_empty()).then(|| view! { <AddToVBank e=s6.clone() names=names.clone() on_done=Callback::new(move |_| cx.reload_all()) /> })}
                               <div style="flex: 1 1 100%; font-size: 12px; color: var(--ink-2); padding-bottom: 3px; white-space: pre-wrap; overflow-wrap: anywhere">{detail}</div>
                           </div>
                       }
                   })}
                   <div style="overflow-x: auto">
                       {move || {
                           let rws = rows.get();
                           if rws.is_empty() {
                               let l = lib.get();
                               let qt = q.get(); let g = group.get();
                               let t = if l.is_empty() { "The library is empty. Add an entry or import a CHIRP CSV.".to_string() } else if !qt.trim().is_empty() { format!("Nothing in {} matches \"{}\".", if g == "All" { "the library".to_string() } else { g }, qt.trim()) } else { format!("No entries in {g}.") };
                               return view! { <div class="ss-empty">{t}</div> }.into_any();
                           }
                           let n = rws.len();
                           view! {
                               <table class="ss-table">
                                   <thead><tr><th>"Name"</th><th>"Freq"</th><th>"Mode"</th><th>"Offset"</th><th>"Tone"</th><th>"Distance"</th><th>"In radios"</th></tr></thead>
                                   <tbody>
                                       {move || rws.iter().take(shown.get()).cloned().map(|e| {
                                           let id = e.id;
                                           let toggle = move || sel_id.update(|s| *s = if *s == Some(id) { None } else { Some(id) });
                                           let t2 = toggle.clone();
                                           let chip = if e.verified.is_some() { Some(view! { <span class="ss-tag ss-good" style="margin-left: 6px; font-size: 11px">{verified_text(&e)}</span> }.into_any()) } else if e.heard.is_some() { Some(view! { <span class="ss-tag" style="margin-left: 6px; font-size: 11px" title="The scanner stopped on it: mark it Heard if it was">"Scanner heard"</span> }.into_any()) } else { None };
                                           let offs = if e.duplex == "off" { "RX only".to_string() } else if e.duplex == "split" { "Split".into() } else { mem::fmt_offset(e.offset) };
                                           view! {
                                               <tr class="click" draggable="true" aria-selected=move || (sel_id.get() == Some(id)).to_string() tabindex="0"
                                                   on:dragstart=move |ev: web_sys::DragEvent| { if let Some(dt) = ev.data_transfer() { let _ = dt.set_data("text/plain", &id.to_string()); dt.set_effect_allowed("copy"); } }
                                                   on:click=move |_| toggle()
                                                   on:keydown=move |ev: web_sys::KeyboardEvent| { if ev.key() == "Enter" || ev.key() == " " { ev.prevent_default(); t2(); } }
                                                   style=move || format!("background: {}", if sel_id.get() == Some(id) { "var(--accent-soft)" } else { "transparent" })>
                                                   <td style="font-weight: 500">{e.name.clone()}{chip}</td><td class="m">{mem::fmt_mhz(e.freq, dec_for(e.freq))}</td><td>{e.mode.clone()}</td><td class="m">{offs}</td><td class="m">{mem::tone_text(&e)}</td>
                                                   <td class="m" style="font-size: 12px; white-space: nowrap" title=e.site.clone()>{mem::dist_text(&e)}</td>
                                                   <td style="color: var(--muted); font-size: 12px">{in_radios(&e)}</td>
                                               </tr>
                                           }
                                       }).collect_view()}
                                   </tbody>
                               </table>
                               {move || (shown.get() < n).then(|| view! { <button type="button" class="ss-btn" style="margin: 10px 14px" on:click=move |_| shown.update(|s| *s += ROWS)>{format!("Show more ({} of {} shown)", shown.get(), n)}</button> })}
                           }.into_any()
                       }}
                   </div>
               </section>
               <section class="ss-panel" aria-label="Radio memory"
                   on:dragover=move |e: web_sys::DragEvent| { e.prevent_default(); dropping.set(true); }
                   on:dragleave=move |_| dropping.set(false)
                   on:drop=move |e: web_sys::DragEvent| { e.prevent_default(); dropping.set(false); let id = e.data_transfer().and_then(|d| d.get_data("text/plain").ok()).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0); if id != 0 { assign(id); } }
                   style=move || format!("flex: 0 1 380px; min-width: min(320px, 100%); padding: 14px 16px; display: flex; flex-direction: column; gap: 12px; outline-offset: -4px{}", if dropping.get() { "; outline: 2px dashed var(--accent-ink)" } else { "" })>
                   {move || match rsel.get() {
                       None => view! { <div class="ss-empty">"No radio with memory channels yet. Set the channel count for a radio on the Rigs page."</div> }.into_any(),
                       Some(r) => {
                           let rid = r.id;
                           let rl = radio_label(&r);
                           let setting_keys: Vec<String> = r.profile.settings.keys().cloned().collect();
                           let prof = r.profile.clone();
                           let rname = r.name.clone();
                           let rchan = r.channels;
                           let r_for_slots = r.clone();
                           // a change after the first drawing draws the list in one go: in parts it would jump
                           let whole = StoredValue::new(false);
                           let r_link = r.clone();
                           let r_vb = r.clone();
                           let opts: Vec<(String, String)> = radios.get().iter().map(|x| (x.id.to_string(), radio_label(x))).collect();
                           let rl_a = rl.clone();
                           view! {
                               <Seg label="Radio" value=Signal::derive(move || rid.to_string()) options=opts on_change=set_radio />
                               <div style="display: flex; align-items: center; gap: 8px">
                                   <h2>{rname}</h2><div style="flex: 1"></div>
                                   <span class="ss-tag ss-info">{move || slots.get().len()}" used"</span>
                                   <button class="ss-btn ss-btn-sm" style="padding: 0 10px" aria-expanded=move || vb_edit.get().to_string() on:click=move |_| vb_edit.update(|v| *v = !*v)>{move || format!("Virtual banks{}", if my_banks.get().is_empty() { String::new() } else { format!(" ({})", my_banks.get().len()) })}</button>
                               </div>
                               {move || vb_edit.get().then(|| view! { <VBankEditor r=r_vb.clone() banks=my_banks on_changed=Callback::new(move |_| cx.reload_all()) /> })}
                               <div style="font-size: 12px; color: var(--muted)">{move || {
                                   let p = &prof;
                                   format!("{}{} · {} used{}", rchan.filter(|c| *c != 0).map(|c| format!("{c} channels")).unwrap_or("Channels".into()),
                                       if p.banks.is_empty() { String::new() } else { format!(" in {} {} to {}, {} each", if p.bank_word.is_empty() { "banks".to_string() } else { format!("{}s", p.bank_word) }, p.banks.split(',').next().unwrap_or(""), p.banks.split(',').last().unwrap_or(""), p.bank_size.map(|x| x.to_string()).unwrap_or_default()) },
                                       slots.get().len(),
                                       match p.name_len { Some(n) if n != 0 => format!(" · names up to {n} characters"), Some(_) => " · no names".into(), None => String::new() })
                               }}</div>
                               <div style="display: flex; flex-direction: column">
                                   {move || {
                                       let r = r_for_slots.clone();
                                       let sl = slots.get();
                                       let banks = my_banks.get();
                                       let keys = setting_keys.clone();
                                       let nar = narrow.get();
                                       let of_radio = StoredValue::new((r, keys));
                                       let row = move |s: &Slot, ctl: Option<AnyView>| of_radio.with_value(|(r, keys)| slot_row(cx, r, s, ctl, nar, keys, rename, channel_set));
                                       let drawn = whole.with_value(|w| if *w { RwSignal::new(usize::MAX) } else { drawn_bit_by_bit(sl.len()) });
                                       whole.set_value(!sl.is_empty());
                                       // the rows from `from` on, built once their turn has come
                                       let part = move |from: usize, rows: Vec<Slot>, ctl: Option<Controls>| {
                                           let due = Memo::new(move |_| drawn.get() > from);
                                           view! { {move || due.get().then(|| rows.iter().enumerate().map(|(i, s)| row(s, ctl.as_ref().map(|c| c(i, s)))).collect_view())} }.into_any()
                                       };
                                       let parts = move |from: usize, rows: Vec<Slot>, ctl: Option<Controls>| rows.chunks(PART).enumerate().map(|(k, c)| {
                                           let at = k * PART;
                                           let ctl = ctl.clone().map(|f| -> Controls { Arc::new(move |i, s| f(at + i, s)) });
                                           part(from + at, c.to_vec(), ctl)
                                       }).collect_view();
                                       if banks.is_empty() { return parts(0, sl, None).into_any(); }
                                       let in_bank = |b: &VBank| sl.iter().filter(|s| s.ch >= b.first && s.ch <= b.last).cloned().collect::<Vec<_>>();
                                       let loose: Vec<Slot> = sl.iter().filter(|s| !banks.iter().any(|b| s.ch >= b.first && s.ch <= b.last)).cloned().collect();
                                       let mut before = 0;
                                       let not_banked = sl.len() - loose.len();
                                       let arrow = "height: 22px; width: 22px; padding: 0; font-size: 11px; justify-content: center";
                                       view! {
                                           {banks.iter().map(|b| {
                                               let rws = in_bank(b);
                                               let last = rws.len().saturating_sub(1);
                                               let from = before;
                                               before += rws.len();
                                               view! { <div role="group" aria-label=format!("Virtual bank {}", b.name)>
                                                   <div style="display: flex; align-items: center; gap: 8px; min-height: 30px; border-top: 1px solid var(--line); font-size: 12px; background: var(--sunken); padding: 0 6px">
                                                       <span style="font-weight: 600; flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">{b.name.clone()}</span>
                                                       <span class="m" style="color: var(--muted)">{format!("{}-{}", b.first_label, b.last_label)}</span>
                                                       {if b.full { view! { <span class="ss-tag ss-warn">"Full"</span> }.into_any() } else { view! { <span class="ss-tag">{b.free}" free"</span> }.into_any() }}
                                                   </div>
                                                   {
                                                       let (bk, all) = (b.clone(), rws.clone());
                                                       let ctl: Controls = Arc::new(move |i, s| {
                                                           let (bk, bk3, rws2, rws3) = (bk.clone(), bk.clone(), all.clone(), all.clone());
                                                           let (n1, n2, bname, bn2) = (s.m.name.clone(), s.m.name.clone(), bk.name.clone(), bk.name.clone());
                                                           view! { <span style="display: flex; gap: 2px">
                                                               <button class="ss-btn" style=arrow aria-label=format!("Move {n1} up in {bname}") disabled=i == 0 on:click=move |_| move_entry(cx, bk.clone(), rws2.clone(), i, -1)>"▲"</button>
                                                               <button class="ss-btn" style=arrow aria-label=format!("Move {n2} down in {bn2}") disabled=i == last on:click=move |_| move_entry(cx, bk3.clone(), rws3.clone(), i, 1)>"▼"</button>
                                                           </span> }.into_any()
                                                       });
                                                       parts(from, rws, Some(ctl))
                                                   }
                                               </div> }
                                           }).collect_view()}
                                           {(!loose.is_empty()).then(|| view! { <div role="group" aria-label="Not in a virtual bank">
                                               <div style="display: flex; align-items: center; min-height: 30px; border-top: 1px solid var(--line); font-size: 12px; font-weight: 600; padding: 0 6px; color: var(--muted)">"Not in a virtual bank"</div>
                                               {parts(not_banked, loose, None)}
                                           </div> })}
                                       }.into_any()
                                   }}
                                   {let pr = r.profile.clone(); move || (rchan.filter(|c| *c != 0).is_none() || (slots.get().len() as i64) < rchan.unwrap_or(0)).then(|| view! {
                                       <div style="display: flex; align-items: center; gap: 10px; height: 34px; border-top: 1px solid var(--line); font-size: 13px">
                                           <span class="m" style="width: 30px; color: var(--muted); font-size: 12px">{mem::channel_label(&pr, next_free())}</span>
                                           <span style="flex: 1; color: var(--muted)">"Empty"</span>
                                       </div>
                                   })}
                               </div>
                               <div style="display: flex; gap: 8px; flex-wrap: wrap">
                                   {move || { let g = group.get(); let n = in_group.get().len(); (g != "All" && n > 0).then(|| { let r = r.clone(); view! { <button class="ss-btn" style="flex: 1; justify-content: center" on:click=move |_| add_group(r.clone())>{format!("Add all {n} in {}", if g.is_empty() { "Uncategorized".to_string() } else { g.clone() })}</button> } }) }}
                                   <a class="ss-btn" href=mem::chirp_url(Some(rid)) download style="flex: 1; justify-content: center; text-decoration: none">"Export for CHIRP"</a>
                               </div>
                               <RadioLink r=r_link planned=Signal::derive(move || slots.get().len()) on_imported=Callback::new(move |m: String| { say(m, Tone::Ok); mems.reload(); }) />
                               {let _ = rl_a; }
                           }.into_any()
                       }
                   }}
               </section>
           </div>
           })}
       }
}

/// Memories.tsx:245 move: swap with the neighbour, the same virtual bank on other radios follows.
fn move_entry(cx: Cx, b: VBank, rows: Vec<Slot>, i: usize, dir: i64) {
    spawn_local(async move {
        let mut ids: Vec<i64> = rows.iter().map(|x| x.m.id).collect();
        let j = (i as i64 + dir) as usize;
        if i >= ids.len() || j >= ids.len() {
            return;
        }
        ids.swap(i, j);
        let name = rows[i].m.name.clone();
        cx.act(
            async {
                let changed = es(mem::order_vbank(b.id, &ids).await)?;
                let others = changed.iter().filter(|x| x.rig != b.rig).count();
                say(
                    format!(
                        "{name} moved in {}{}. Program the radios again to match.",
                        b.name,
                        if others > 0 {
                            format!(
                                ", here and on {others} other radio{}",
                                if others == 1 { "" } else { "s" }
                            )
                        } else {
                            String::new()
                        }
                    ),
                    Tone::Ok,
                );
                Ok(())
            },
            None,
        )
        .await;
    });
}

#[allow(clippy::too_many_arguments)]
fn slot_row<F, Fut>(
    cx: Cx,
    r: &Rig,
    s: &Slot,
    ctl: Option<AnyView>,
    narrow: bool,
    keys: &[String],
    rename: RwSignal<Option<(i64, String)>>,
    channel_set: F,
) -> AnyView
where
    F: Fn(Memory, Value) -> Fut + Copy + Send + Sync + 'static,
    Fut: Future<Output = ()> + 'static,
{
    let (mid, rl) = (s.m.id, radio_label(r));
    let (rid, rname_len) = (r.id, r.profile.name_len.filter(|x| *x != 0));
    let m_for_rename = s.m.clone();
    let m_for_remove = s.m.clone();
    let (ch, c) = (s.ch, s.c.clone());
    let c2 = c.clone();
    let vtext = verified_text(&s.m);
    let mname = s.m.name.clone();
    let mname_btn = mname.clone();
    let shown = c.shown.clone();
    let warn = c.warnings.join("; ");
    let (w1, w2) = (warn.clone(), warn);
    let freq = mem::fmt_mhz(s.m.freq, dec_for(s.m.freq));
    let verified = s.m.verified.is_some();
    let key_views = keys.iter().map(|k| {
        let (k2, k3) = (k.clone(), k.clone());
        let cur = c.settings.get(k).cloned().unwrap_or_default();
        let m = s.m.clone();
        let cs = c.settings.clone();
        let options: Vec<String> = r.profile.settings.get(k).cloned().unwrap_or_default();
        view! {
            <select class="ss-input ss-input-sm" aria-label=format!("{k} on channel {}", c.label) style="padding: 0 28px 0 4px; width: auto"
                on:change=move |ev| { let val = value_of(&ev); let mut v = cs.clone(); if val.is_empty() { v.remove(&k3); } else { v.insert(k3.clone(), val); } let m = m.clone(); spawn_local(channel_set(m, json!({ "settings": v }))); }>
                <option value="" selected=cur.is_empty()>{k2.clone()}": default"</option>
                {options.into_iter().map(|o| { let on = o == cur; let o2 = o.clone(); view! { <option value=o2 selected=on>{k2.clone()}": "{o}</option> } }).collect_view()}
            </select>
        }
    }).collect_view();
    let label = c.label.clone();
    let name_for_unassign = s.m.name.clone();
    let (undo_name, undo_settings, undo_label) =
        (c.name.clone(), c.settings.clone(), c.label.clone());
    let rl2 = rl.clone();
    view! {
        <div style=format!("display: flex; align-items: center; gap: 10px; flex-wrap: wrap; min-height: {}px; border-top: 1px solid var(--line); font-size: 13px; padding: 3px 0", if narrow { 50 } else { 34 })>
            {ctl}
            <span class="m" style="width: 30px; color: var(--muted); font-size: 12px">{label}</span>
            {verified.then(|| view! { <span role="img" aria-label=vtext title=vtext style="width: 7px; height: 7px; border-radius: 4px; background: var(--good-ink); flex: 0 0 7px"></span> })}
            {move || match rename.get() {
                Some((id, _)) if id == mid => {
                    let m = m_for_rename.clone();
                    view! {
                        <form style="flex: 1; display: flex; gap: 4px" on:submit=move |ev| { ev.prevent_default(); let v = rename.get_untracked().map(|x| x.1).unwrap_or_default(); let m = m.clone(); spawn_local(async move { channel_set(m, json!({ "name": v.trim() })).await; rename.sset(None); }); }>
                            <input class="ss-input ss-input-sm" autofocus aria-label="Channel name" prop:value=move || rename.get().map(|x| x.1).unwrap_or_default() maxlength=rname_len.map(|x| x.to_string()) on:input=move |ev| rename.set(Some((mid, value_of(&ev)))) style="flex: 1" />
                            <button class="ss-btn ss-btn-sm" type="submit">"Save"</button>
                        </form>
                    }.into_any()
                }
                _ => { let (shown, mname) = (shown.clone(), mname.clone()); let sh = shown.clone(); view! {
                    <button class="m" title=format!("{mname}: rename the channel name") on:click=move |_| rename.set(Some((mid, sh.clone())))
                        style="flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 500; text-align: left; background: none; border: 0; padding: 0; color: var(--ink); cursor: text">{shown}</button>
                }.into_any() }
            }}
            <span class="m" style="font-size: 12px; color: var(--ink-2)">{freq}</span>
            {c.rx_only.then(|| view! { <span class="ss-tag" title=w1.clone()>"RX only"</span> })}
            {c.no_tone.then(|| view! { <span class="ss-tag ss-warn" title=w2.clone()>"No tone"</span> })}
            {c.misfit.clone().map(|m| view! { <span class="ss-tag ss-bad" title=m>"Does not fit"</span> })}
            {(!keys.is_empty()).then(|| view! { <span style="flex: 1 1 100%; display: flex; gap: 6px; flex-wrap: wrap; padding-left: 40px">{key_views}</span> })}
            <button class="ss-btn ss-btn-xs" aria-label=format!("Take {} out of {}", mname_btn, rl)  on:click=move |_| {
                let (m, rl, nm, label) = (m_for_remove.clone(), rl2.clone(), name_for_unassign.clone(), undo_label.clone());
                let (un, us) = (undo_name.clone(), undo_settings.clone());
                spawn_local(async move {
                    if cx.act(async { es(mem::unassign(m.id, rid).await).map(|_| ()) }, None).await {
                        let mid = m.id;
                        let undo: UndoFn = Rc::new(move || { let (un, us, label, nm) = (un.clone(), us.clone(), label.clone(), nm.clone()); Box::pin(async move {
                            es(mem::assign(mid, rid, Some(json!(ch)), json!({ "name": un, "settings": us })).await)?;
                            cx.mems.reload();
                            Ok(format!("{nm} is back on channel {label}."))
                        }) });
                        say_undo(format!("{} taken out of {rl}.", m.name), Tone::Info, Some(undo));
                    }
                });
            }>"Remove"</button>
        </div>
    }.into_any()
}
