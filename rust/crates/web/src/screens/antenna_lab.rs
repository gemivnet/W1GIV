//! Antennas: the antenna inventory and the NanoVNA (driven from here through the shack PC helper: calibrate, measure, live
//! SWR, every scan compared with earlier ones from the same place). On-air comparisons live on the Performance page
//! (web/src/screens/AntennaLab.tsx).
use crate::{
    api::{
        perf,
        rigs::{self, Antenna},
        vna::Analysis,
    },
    components::vna::VnaPanel,
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const FLD: &str = "display: flex; flex-direction: column; gap: 4px";
fn state_cls(s: &str) -> &'static str {
    match s {
        "up" => "ss-tag ss-good",
        "planned" => "ss-tag ss-info",
        _ => "ss-tag",
    }
}
fn state_label(s: &str) -> String {
    match s {
        "up" => "Up",
        "retired" => "Retired",
        "planned" => "Planned",
        "stored" => "Stored",
        o => o,
    }
    .to_string()
}
#[derive(Clone, Default)]
struct AntDraft {
    name: String,
    kind: String,
    bands: String,
    status: String,
    notes: String,
}
fn blank() -> AntDraft {
    AntDraft {
        status: "up".into(),
        ..Default::default()
    }
}

struct Check {
    at: String,
    band: String,
    swrs: Vec<f64>,
    first_fwd: f64,
}
/// The last SWR check per band (/api/tune), only the ones that hold points.
async fn load_tune() -> Result<Vec<Check>, String> {
    let m: BTreeMap<String, Value> = crate::api::get("/api/tune").await.map_err(|e| e.message)?;
    Ok(m.into_values()
        .filter_map(|v| {
            let pts = v["points"].as_array().filter(|a| !a.is_empty())?;
            let tune_swr = |p: &Value| match p["swr"].as_f64() {
                None => None,
                Some(s) => match p["fwd"].as_f64() {
                    Some(f) if f < 1.0 => None,
                    _ => Some(s),
                },
            };
            Some(Check {
                at: v["at"].as_str().unwrap_or("").into(),
                band: v["band"].as_str().unwrap_or("").into(),
                swrs: pts.iter().filter_map(tune_swr).collect(),
                first_fwd: pts[0]["fwd"].as_f64().unwrap_or(0.0),
            })
        })
        .collect())
}
fn same_band(a: &str, b: &str) -> bool {
    a.trim().to_uppercase() == b.trim().to_uppercase()
}
fn tune_words(c: &Check) -> (String, &'static str) {
    let lo = c.swrs.iter().cloned().reduce(f64::min);
    let hi = c.swrs.iter().cloned().reduce(f64::max);
    let text = match (lo, hi) {
        (Some(l), Some(h)) => {
            if l == h {
                format!("{l:.2}")
            } else {
                format!("{l:.2} to {h:.2}")
            }
        }
        _ => format!("No reading ({} W out)", c.first_fwd),
    };
    (
        text,
        match hi {
            None => "ss-tag ss-warn",
            Some(h) if h >= 3.0 => "ss-tag ss-bad",
            Some(h) if h >= 2.0 => "ss-tag ss-warn",
            _ => "ss-tag ss-good",
        },
    )
}
fn fmt_swr(s: f64) -> String {
    if s < 10.0 {
        format!("{s:.1}")
    } else if s < 100.0 {
        format!("{s:.0}")
    } else {
        ">99".into()
    }
}

#[component]
pub fn AntennaLab() -> impl IntoView {
    let ants = use_load(|| rigs::antennas());
    let (picked, set_picked) = query_state("antenna", "");
    let scan = RwSignal::new(None::<Analysis>);
    let form = RwSignal::new(None::<(Option<i64>, AntDraft)>);
    let name_in = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if form.get().is_some() {
            if let Some(i) = name_in.get() {
                let _ = i.focus();
            }
        }
    });
    let list = Memo::new(move |_| ants.state.get().data.unwrap_or_default());
    let sel = Memo::new(move |_| {
        let (l, p) = (list.get(), picked.get());
        l.iter()
            .find(|a| a.id.to_string() == p)
            .or_else(|| l.iter().find(|a| a.status == "up"))
            .or_else(|| l.first())
            .cloned()
    });
    let sel_id = Memo::new(move |_| sel.get().map(|a| a.id));
    let set_sel =
        move |id: Option<i64>| set_picked.srun(id.map(|i| i.to_string()).unwrap_or_default());
    let save = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        let Some((id, d)) = form.get_untracked() else {
            return;
        };
        let bands: Vec<String> = d
            .bands
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let body = json!({ "name": d.name, "type": d.kind, "bands": bands, "status": d.status, "notes": d.notes });
        spawn_local(async move {
            let r = match id {
                Some(i) => rigs::update_antenna(i, &body).await,
                None => rigs::create_antenna(&body).await,
            };
            match r {
                Ok(a) => {
                    set_sel(Some(a.id));
                    form.sset(None);
                    ants.reload();
                    say(format!("{} saved.", d.name), Tone::Ok);
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let remove = move |a: Antenna| {
        spawn_local(async move {
            if !confirm(Ask { title: format!("Delete {}?", a.name), body: Some("Its NanoVNA scans go with it, and rigs using it as a preset lose the preset. This cannot be undone.".into()), action: Some("Delete".into()), danger: true }).await { return; }
            form.sset(None);
            match rigs::remove_antenna(a.id).await {
                Ok(_) => {
                    set_sel(None);
                    ants.reload();
                    say(format!("{} deleted.", a.name), Tone::Ok);
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        })
    };
    let sub = |a: &Antenna| {
        let s = [a.kind.clone(), a.bands.join(" ")]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        if !s.is_empty() {
            s
        } else if !a.notes.is_empty() {
            a.notes.clone()
        } else {
            " ".into()
        }
    };
    let upd = move |f: &dyn Fn(&mut AntDraft)| {
        form.update(|x| {
            if let Some((_, d)) = x {
                f(d)
            }
        })
    };
    let on_scan = Callback::new(move |a: Option<Analysis>| scan.set(a));
    view! {
        {move || { let s = ants.state.get(); match (s.data.is_some(), s.error) {
            (false, Some(e)) => view! { <PageHeader title="Antennas" /><Failed error=e retry=ants.reloader() /> }.into_any(),
            (false, None) => view! { <PageHeader title="Antennas" /><Loading /> }.into_any(),
            _ => view! {
                <PageHeader title="Antennas" sub="Your antennas, measured with the NanoVNA from here. To compare antennas on the air, add each setup as a variant on the Performance page.">
                    <A to="/performance" class="ss-btn">"Compare on the air"</A>
                </PageHeader>
                <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
                    <style>"@media (max-width: 820px) { .al-ants { flex: 1 1 100% !important; } }"</style>
                    <section class="ss-panel al-ants" aria-label="Antennas" style="flex: 0 1 260px; min-width: min(230px, 100%); padding: 12px 14px; display: flex; flex-direction: column; gap: 2px">
                        <span class="ss-label" style="padding: 2px 0 8px">"Antennas"</span>
                        {move || list.get().is_empty().then(|| view! { <div style="font-size: 13px; color: var(--muted); padding: 4px 0 8px">"No antennas yet."</div> })}
                        {move || list.get().into_iter().map(|a| { let id = a.id; let st = a.status.clone(); let sb = sub(&a);
                            view! { <a href=format!("#ant-{id}") aria-current=move || (sel_id.get() == Some(id)).then(|| "true") on:click=move |e: web_sys::MouseEvent| { e.prevent_default(); set_sel(Some(id)); form.set(None); }
                                style=move || format!("display: flex; flex-direction: column; gap: 2px; padding: 9px 10px; margin: 0; border-radius: 8px; text-decoration: none; color: var(--ink); background: {}", if sel_id.get() == Some(id) { "var(--accent-soft)" } else { "transparent" })>
                                <span style="display: flex; align-items: center; gap: 6px"><span style="font-size: 13px; font-weight: 600; flex: 1">{a.name.clone()}</span><span class=state_cls(&st)>{state_label(&st)}</span></span>
                                <span style="font-size: 12px; color: var(--muted)">{sb}</span>
                            </a> } }).collect_view()}
                        <div style="display: flex; gap: 6px; padding-top: 8px">
                            <button class="ss-btn" style="flex: 1; justify-content: center; height: 28px" on:click=move |_| form.set(Some((None, blank())))>"Add antenna"</button>
                            {move || sel.get().map(|a| view! { <button class="ss-btn" style="height: 28px" on:click=move |_| form.set(Some((Some(a.id), AntDraft { name: a.name.clone(), kind: a.kind.clone(), bands: a.bands.join(", "), status: a.status.clone(), notes: a.notes.clone() })))>"Edit"</button> })}
                        </div>
                    </section>
                    <div style="flex: 1 1 600px; min-width: 0; display: flex; flex-direction: column; gap: 16px">
                        {move || form.get().map(|(fid, d)| { let title = match fid { Some(i) => format!("Edit {}", list.get().iter().find(|a| a.id == i).map(|a| a.name.clone()).unwrap_or(format!("#{i}"))), None => "Add antenna".into() };
                            view! { <form class="ss-panel" on:submit=save style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                                <h2>{title}</h2>
                                <div style="display: flex; gap: 10px; flex-wrap: wrap">
                                    <label style=format!("{FLD}; flex: 2 1 180px")><span class="ss-label">"Name"</span><input node_ref=name_in class="ss-input" prop:value=d.name.clone() on:input=move |e| upd(&|x| x.name = value_of(&e)) placeholder="Ladder line doublet" /></label>
                                    <label style=format!("{FLD}; flex: 1 1 140px")><span class="ss-label">"Type"</span><input class="ss-input" prop:value=d.kind.clone() on:input=move |e| upd(&|x| x.kind = value_of(&e)) placeholder="Doublet" /></label>
                                    <label style=format!("{FLD}; flex: 0 1 120px")><span class="ss-label">"Status"</span>
                                        <select class="ss-input" on:change=move |e| upd(&|x| x.status = value_of(&e))>{["up", "retired", "planned", "stored"].into_iter().map(|s| { let cur = d.status == s; view! { <option value=s prop:selected=cur>{state_label(s)}</option> } }).collect_view()}</select></label>
                                </div>
                                <div style="display: flex; gap: 10px; flex-wrap: wrap">
                                    <label style=format!("{FLD}; flex: 1 1 180px")><span class="ss-label">"Bands"</span><input class="ss-input" prop:value=d.bands.clone() on:input=move |e| upd(&|x| x.bands = value_of(&e)) placeholder="40m, 20m, 10m" /></label>
                                    <label style=format!("{FLD}; flex: 2 1 220px")><span class="ss-label">"Notes"</span><input class="ss-input" prop:value=d.notes.clone() on:input=move |e| upd(&|x| x.notes = value_of(&e)) /></label>
                                </div>
                                <div style="display: flex; gap: 8px; justify-content: flex-end">
                                    {fid.is_some().then(|| view! { <button type="button" class="ss-btn ss-btn-danger" style="margin-right: auto" on:click=move |_| { if let Some(a) = sel.get_untracked() { remove(a); } }>"Delete"</button> })}
                                    <button type="button" class="ss-btn" on:click=move |_| form.set(None)>"Cancel"</button>
                                    <button type="submit" class="ss-btn ss-btn-primary" disabled=move || form.get().map_or(true, |(_, d)| d.name.trim().is_empty())>"Save"</button>
                                </div>
                            </form> } })}
                        {move || match sel_id.get() {
                            None => view! { <div class="ss-panel ss-empty">"Add an antenna to measure it."</div> }.into_any(),
                            Some(id) => { let am = Memo::new(move |_| list.get().into_iter().find(|a| a.id == id).unwrap_or_default());
                                view! { <VnaPanel antenna=am on_scan=on_scan /><OnAir antenna=am scan=scan /> }.into_any() } }}
                    </div>
                </div>
            }.into_any() } } }
    }
}

/// The same antenna elsewhere: what the radio measured on its bands (Tune & SWR), and how it does on the air (Performance).
#[component]
fn OnAir(antenna: Memo<Antenna>, scan: RwSignal<Option<Analysis>>) -> impl IntoView {
    let tune = use_load(|| async {
        load_tune()
            .await
            .map(|v| std::sync::Arc::new(v))
            .map_err(|m| crate::api::ApiError {
                status: 0,
                message: m,
                body: None,
            })
    });
    let vars = use_load(|| perf::variants());
    let id = antenna.get_untracked().id;
    view! {
        <section class="ss-panel" aria-label="This antenna on the radio and on the air" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
            <h2>"On the radio and on the air"</h2>
            {move || {
                let a = antenna.get();
                let sc = scan.get().filter(|s| s.scan.antenna_id == id);
                let mut bands: Vec<String> = vec![];
                for b in a.bands.iter().map(|b| b.to_lowercase()).chain(sc.iter().flat_map(|s| s.bands.iter().map(|b| b.band.to_lowercase()))) { if !bands.contains(&b) { bands.push(b); } }
                if bands.is_empty() { return view! { <div class="ss-muted" style="font-size: 13px">"List this antenna's bands (Edit) to see its SWR checks here."</div> }.into_any(); }
                let ts = tune.state.get();
                let terr = ts.error.is_some();
                let checks = ts.data.clone();
                let rows = bands.iter().map(|b| {
                    let t = checks.as_ref().and_then(|c| c.iter().find(|r| same_band(&r.band, b)));
                    let v = sc.as_ref().and_then(|s| s.bands.iter().find(|x| same_band(&x.band, b)));
                    let radio = match t { Some(t) => { let (text, cls) = tune_words(t); let day: String = t.at.chars().take(10).collect(); view! { <span class=cls>{text}</span>" "<A to=format!("/tune?band={}", enc(&t.band))>{day}</A> }.into_any() } None => view! { <span class="ss-muted">{if terr { "not known right now" } else { "none yet" }}</span> }.into_any() };
                    view! { <tr><td style="font-weight: 600">{b.clone()}</td><td class="m">{match v { Some(v) => format!("{} / {}", fmt_swr(v.swr_best), fmt_swr(v.swr_mid)).into_any(), None => view! { <span class="ss-muted">"no scan"</span> }.into_any() }}</td><td>{radio}</td></tr> } }).collect_view();
                view! { <div style="overflow-x: auto"><table class="ss-table">
                    <thead><tr><th>"Band"</th><th title="Lowest SWR in the band, and at its middle, in the scan shown">"NanoVNA best / mid"</th><th>"Radio check"</th></tr></thead>
                    <tbody>{rows}</tbody></table></div> }.into_any() }}
            <div class="ss-muted" style="font-size: 12px">"The NanoVNA sees the antenna and its coax. The radio sees them through the tuner, so its SWR should be lower. Its checks are per band: with two antennas on a band, it is the one connected that day."</div>
            {move || { let a = antenna.get(); let s = vars.state.get();
                let first = a.bands.first().map(|b| format!("?band={}", enc(&b.to_uppercase()))).unwrap_or_default();
                let tune_btn = view! { <A class="ss-btn" to=format!("/tune{first}")>"Tune & SWR"</A> };
                view! { <div style="display: flex; gap: 8px; align-items: center; flex-wrap: wrap; font-size: 13px">
                    {if s.error.is_some() { view! { <span class="ss-muted">"Performance: not known right now"</span> }.into_any() } else if let Some(vs) = s.data {
                        let mine: Vec<_> = vs.into_iter().filter(|v| v.antenna_id == Some(a.id)).collect();
                        if !mine.is_empty() { view! { <span>"On the air:"</span>{mine.into_iter().map(|v| view! { <A class="ss-btn" to=format!("/performance?period=v:{}", v.id)>{v.name.clone()}{if v.current { " (in use)" } else { "" }}</A> }).collect_view()} }.into_any() }
                        else { view! { <span class="ss-muted">"Not followed on the air yet."</span><A class="ss-btn" to=format!("/performance?add={}", a.id)>"Add it as a variant"</A> }.into_any() }
                    } else { ().into_any() }}
                    {tune_btn}
                </div> } }}
        </section>
    }
}
