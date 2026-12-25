//! Scanner: a scan runs on the server (/api/scanner), stepping a rig through memory groups or a frequency range over
//! rigctld and stopping on signal. This page starts and steers it, shows what it hears and the hit log.
//! Port of web/src/screens/Scanner.tsx.
//!
//! Radio-affecting requests (same conditions as React):
//!   - Start scanning: POST /api/scanner/start. Button disabled unless a rigctld rig exists, rig_control_why is empty and
//!     there is something to scan (Scanner.tsx:91, `Setup`). The page is also wrapped by the RadioGate in main.rs.
//!   - Hold / Resume / Skip / Lock out / Stop: POST /api/scanner/{pause,resume,skip,lockout,stop}, only while a scan runs
//!     (Scanner.tsx:120-123, `NowHearing`). Clear lockouts: POST /api/scanner/lockout {clear} (Scanner.tsx:154).
//!   - Work (a hit): POST /api/rigs/{rig}/set {freq, mode}, then opens Operate at that frequency. Disabled while a scan
//!     runs; it tunes, it does not transmit (Scanner.tsx:165-171, `Hits`).
//!   - GET /api/scanner every 700 ms while a scan runs, else every 5 s (Scanner.tsx:23).
use crate::{
    api::{
        rigs,
        scanner::{self as sc, ScanHit, ScanList, ScanState, ScannerView},
    },
    router::{self, A},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn mhz(hz: f64) -> String {
    format!("{:.*}", if hz % 1000.0 != 0.0 { 4 } else { 3 }, hz / 1e6)
}
fn dur(s: i64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}
fn js_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
fn status_of(s: &str) -> (&'static str, &'static str) {
    match s {
        "scanning" => ("Scanning", "ss-tag ss-info"),
        "holding" => ("Signal", "ss-tag ss-good"),
        "paused" => ("Paused", "ss-tag ss-warn"),
        "error" => ("Stopped on an error", "ss-tag ss-bad"),
        _ => ("Stopped", "ss-tag"),
    }
}
fn number(t: &str) -> f64 {
    t.trim().parse::<f64>().unwrap_or(f64::NAN)
}

#[component]
fn Setup(lists: Memo<Vec<ScanList>>, on_started: Callback<()>) -> impl IntoView {
    let rigl = use_load(|| rigs::list());
    let rig = RwSignal::new(None::<i64>);
    let src = RwSignal::new("memories".to_string());
    let groups = RwSignal::new(BTreeSet::<String>::new());
    let range = RwSignal::new((
        "146.400".to_string(),
        "147.600".to_string(),
        "15".to_string(),
        "FM".to_string(),
    ));
    let threshold = RwSignal::new(-30.0f64);
    let dwell = RwSignal::new("250".to_string());
    let hang = RwSignal::new("2".to_string());
    let err = RwSignal::new(String::new());
    let ctl = Memo::new(move |_| {
        rigl.state
            .get()
            .data
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.control == "rigctld")
            .collect::<Vec<_>>()
    });
    Effect::new(move |_| {
        let c = ctl.get();
        if rig.get_untracked().is_none() && !c.is_empty() {
            rig.set(Some(c.iter().find(|r| r.active).unwrap_or(&c[0]).id));
        }
    });
    let why = move || {
        let c = ctl.get();
        if c.is_empty() {
            String::new()
        } else {
            rigs::rig_control_why(c.iter().find(|r| Some(r.id) == rig.get()))
        }
    };
    let nothing = move || {
        if src.get() == "memories" {
            groups.get().is_empty()
        } else {
            let r = range.get();
            !(number(&r.0) > 0.0 && number(&r.1) > number(&r.0) && number(&r.2) > 0.0)
        }
    };
    let start = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let mut body = json!({ "rig": rig.get_untracked(), "threshold": threshold.get_untracked(), "dwellMs": number(&dwell.get_untracked()), "hangS": number(&hang.get_untracked()) });
        if src.get_untracked() == "range" {
            let r = range.get_untracked();
            body["range"] = json!({ "fromHz": (number(&r.0) * 1e6).round(), "toHz": (number(&r.1) * 1e6).round(), "stepHz": (number(&r.2) * 1000.0).round(), "mode": r.3 });
        } else {
            body["groups"] = json!(groups.get_untracked().into_iter().collect::<Vec<_>>());
        }
        spawn_local(async move {
            match sc::start(&body).await {
                Ok(_) => {
                    err.sset(String::new());
                    on_started.srun(());
                }
                Err(x) => err.sset(x.message),
            }
        });
    };
    let lbl = |t: String, el: AnyView, w: u32| view! { <label style=format!("display: flex; flex-direction: column; gap: 4px; flex: 1 1 {w}px; min-width: 0")><span class="ss-label">{t}</span>{el}</label> };
    view! {
        <form class="ss-panel" aria-label="Start a scan" on:submit=start style="padding: 16px 18px; display: flex; flex-direction: column; gap: 14px">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <h2>"Start a scan"</h2>
                <Seg label="Scan" value=src options=pairs(&[("memories", "Memory groups"), ("range", "Frequency range")]) on_change=Callback::new(move |v| src.set(v)) />
                <div style="flex: 1"></div>
                {move || { let s = rigl.state.get(); if s.error.is_some() { view! { <span style="font-size: 12px; color: var(--muted)">"Rigs unavailable"</span> }.into_any() }
                    else if ctl.get().is_empty() && s.data.is_some() { view! { <span style="font-size: 12px; color: var(--muted)">"No rig is under rig control. Set one up on the "<A to="/rigs">"Rigs"</A>" page."</span> }.into_any() }
                    else { view! { <select class="ss-input" aria-label="Rig" on:change=move |e| rig.set(value_of(&e).parse().ok()) style="width: auto">{ctl.get().into_iter().map(|r| { let id = r.id; view! { <option value=id.to_string() selected=move || rig.get() == Some(id)>{r.name}</option> } }).collect_view()}</select> }.into_any() } }}
            </div>
            {move || if src.get() == "memories" {
                if lists.get().is_empty() { view! { <div style="font-size: 13px; color: var(--muted)">"No memories yet. Add channels on the "<A to="/memories">"Memories"</A>" page; each group becomes a scan list."</div> }.into_any() } else {
                    view! { <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 8px">
                        {lists.get().into_iter().map(|l| { let g = l.group.clone(); let g2 = g.clone(); let g3 = g.clone(); let ch = l.channels;
                            view! { <label class="ss-check" style=move || format!("display: flex; gap: 10px; align-items: flex-start; padding: 10px 12px; border-radius: 10px; border: 1px solid var(--line); background: {}; cursor: {}; opacity: {}", if groups.get().contains(&g3) { "var(--accent-soft)" } else { "var(--surface)" }, if ch != 0 { "pointer" } else { "default" }, if ch != 0 { "1" } else { "0.55" })>
                                <input type="checkbox" disabled=ch == 0 prop:checked=move || groups.get().contains(&g) on:change=move |e| { let on = checked_of(&e); groups.update(|n| { if on { n.insert(g2.clone()); } else { n.remove(&g2); } }); } />
                                <span style="display: flex; flex-direction: column; gap: 2px">
                                    <span style="font-weight: 600; font-size: 13px">{if l.group.is_empty() { "Ungrouped".to_string() } else { l.group.clone() }}</span>
                                    <span style="font-size: 12px; color: var(--muted)">{format!("{} channel{} · {} to {}{}", l.channels, if l.channels == 1 { "" } else { "s" }, mhz(l.lo), mhz(l.hi), if l.skipped != 0 { format!(" · {} digital left out", l.skipped) } else { String::new() })}</span>
                                </span>
                            </label> } }).collect_view()}
                    </div> }.into_any() }
            } else {
                view! { <div style="display: flex; gap: 12px; flex-wrap: wrap">
                    {lbl("From MHz".into(), view! { <input class="ss-input m" prop:value=move || range.get().0 on:input=move |e| range.update(|r| r.0 = value_of(&e)) /> }.into_any(), 120)}
                    {lbl("To MHz".into(), view! { <input class="ss-input m" prop:value=move || range.get().1 on:input=move |e| range.update(|r| r.1 = value_of(&e)) /> }.into_any(), 120)}
                    {lbl("Step kHz".into(), view! { <input class="ss-input m" prop:value=move || range.get().2 on:input=move |e| range.update(|r| r.2 = value_of(&e)) /> }.into_any(), 90)}
                    {lbl("Mode".into(), view! { <select class="ss-input" on:change=move |e| range.update(|r| r.3 = value_of(&e))>{["FM", "AM", "USB", "LSB", "CW", "WFM"].iter().map(|m| view! { <option value=*m selected=move || range.get().3 == *m>{*m}</option> }).collect_view()}</select> }.into_any(), 90)}
                </div> }.into_any()
            }}
            <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-end">
                {move || { let t = threshold.get(); lbl(format!("Stop at {} ({})", rigs::fmt_s(t), if t < 0.0 { format!("{} dB below S9", -t) } else if t > 0.0 { format!("{t} dB over S9") } else { "S9".into() }), view! { <input type="range" min="-54" max="30" step="6" prop:value=move || js_num(threshold.get()) on:input=move |e| threshold.set(number(&value_of(&e))) /> }.into_any(), 220) }}
                {lbl("Listen per channel (ms)".into(), view! { <input class="ss-input m" prop:value=move || dwell.get() on:input=move |e| dwell.set(value_of(&e)) /> }.into_any(), 110)}
                {lbl("Hang time (s)".into(), view! { <input class="ss-input m" prop:value=move || hang.get() on:input=move |e| hang.set(value_of(&e)) /> }.into_any(), 90)}
                <button class="ss-btn ss-btn-primary" type="submit" disabled=move || ctl.get().is_empty() || !why().is_empty() || nothing()>"Start scanning"</button>
            </div>
            {move || { let w = why(); (!w.is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--muted)">{w}</div> }) }}
            <div style="font-size: 12px; color: var(--muted)">"The scan runs on the server and keeps going with this page closed. It retunes the radio, so stop it before you operate."</div>
            {move || (!err.get().is_empty()).then(|| view! { <div role="alert" class="ss-tag ss-bad" style="height: auto; padding: 5px 10px; white-space: normal; align-self: flex-start">{err.get()}</div> })}
        </form>
    }
}

fn act(
    err: RwSignal<String>,
    reload: Callback<()>,
    fut: impl std::future::Future<Output = Result<ScanState, crate::api::ApiError>> + 'static,
) {
    spawn_local(async move {
        match fut.await {
            Ok(_) => {
                err.sset(String::new());
                reload.srun(());
            }
            Err(e) => err.sset(e.message),
        }
    });
}

#[component]
fn NowHearing(
    scan: Signal<ScanState>,
    reload: Callback<()>,
    err: RwSignal<String>,
) -> impl IntoView {
    // The controls and the lockout line stay the same elements across polls (a press that lands while a poll arrives must not
    // hit a replaced button): they depend on memos that only change when what they show changes. The readings are rebuilt.
    let live_m = Memo::new(move |_| sc::running(Some(&scan.get())));
    let paused_m = Memo::new(move |_| scan.get().status == "paused");
    let locked = Memo::new(move |_| scan.get().lockouts);
    let readings = move || {
        let s = scan.get();
        let live = live_m.get_untracked();
        let held = s
            .since
            .as_deref()
            .map(|x| ((now_ms() - js_sys::Date::parse(x)) / 1000.0).round() as i64)
            .unwrap_or(0);
        // one bar per channel (a long range is folded into at most 120 bars, each its loudest channel)
        let per = (s.channels.len() as f64 / 120.0).ceil().max(1.0) as usize;
        let nbars = (s.channels.len() as f64 / per as f64).ceil() as usize;
        let bars: Vec<(f64, bool, bool, String)> = (0..nbars)
            .map(|i| {
                let chunk = &s.channels[i * per..((i + 1) * per).min(s.channels.len())];
                let db = chunk
                    .iter()
                    .map(|c| s.levels.get(&js_num(c.freq)).map_or(-60.0, |l| l.db))
                    .fold(-60.0, f64::max);
                (
                    db,
                    chunk
                        .iter()
                        .any(|c| s.current.as_ref().map_or(false, |x| x.freq == c.freq)),
                    chunk.iter().all(|c| s.lockouts.contains(&c.freq)),
                    chunk[0].name.clone(),
                )
            })
            .collect();
        let threshold = s.threshold;
        let out: Vec<_> = s
            .untunable
            .iter()
            .filter(|u| u.why == "coverage")
            .cloned()
            .collect();
        let refd: Vec<_> = s
            .untunable
            .iter()
            .filter(|u| u.why == "refused")
            .cloned()
            .collect();
        let names = |l: &Vec<crate::api::scanner::Untunable>| {
            l.iter()
                .take(6)
                .map(|u| u.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
                + &if l.len() > 6 {
                    format!(" and {} more", l.len() - 6)
                } else {
                    String::new()
                }
        };
        let nbar = bars.len();
        view! {
            {s.current.clone().map(|c| view! {
                <div style="display: flex; align-items: baseline; gap: 14px; flex-wrap: wrap">
                    {if s.source == "range" { view! { <span class="m" style="font-size: 26px; font-weight: 700">{mhz(c.freq)}" MHz"</span> }.into_any() } else { view! {
                        <span style="font-size: 26px; font-weight: 700">{c.name.clone()}</span>
                        <span class="m" style="font-size: 20px; color: var(--ink-2)">{mhz(c.freq)}" MHz"</span> }.into_any() }}
                    <span class="ss-tag">{c.mode.clone()}</span>
                    {s.level.map(|l| view! { <span class="m" style="font-size: 14px">{rigs::fmt_s(l)}</span> })}
                    {(s.status == "holding").then(|| view! { <span class="m" style="font-size: 14px; color: var(--muted)">"for "{dur(held)}</span> })}
                </div>
            })}
            {(((s.tx) || s.note.as_deref().map_or(false, |n| !n.is_empty())) && live).then(|| view! { <div role="status" class=if s.tx { "ss-tag ss-warn" } else { "ss-tag" } style="height: auto; padding: 5px 10px; white-space: normal; align-self: flex-start">{if s.tx { format!("Holding while you transmit.{}", s.note.as_deref().filter(|n| !n.is_empty()).map(|n| format!(" {n}")).unwrap_or_default()) } else { s.note.clone().unwrap_or_default() }}</div> })}
            {(!s.untunable.is_empty()).then(|| view! { <div role="status" style="font-size: 12px; color: var(--muted)">
                {(!out.is_empty()).then(|| view! { <div>"Left out, outside this radio's coverage: "{names(&out)}"."</div> })}
                {(!refd.is_empty()).then(|| view! { <div>"Locked out, the radio would not tune them: "{names(&refd)}"."</div> })}
            </div> })}
            {s.error.clone().filter(|e| !e.is_empty()).map(|e| view! { <div role="alert" class="ss-tag ss-bad" style="height: auto; padding: 5px 10px; white-space: normal; align-self: flex-start">{e}</div> })}
            <div role="img" aria-label=format!("Signal per channel, {nbar} bars") style="display: flex; align-items: flex-end; gap: 2px; height: 90px; border-bottom: 1px solid var(--line)">
                {bars.into_iter().map(|(db, hot, locked, label)| view! {
                    <div title=format!("{label}: {}{}", if db <= -60.0 { "not read yet".to_string() } else { rigs::fmt_s(db) }, if locked { " · locked out" } else { "" })
                        style=format!("flex: 1; min-width: 1px; height: {}%; border-radius: 2px 2px 0 0; background: {}", ((db + 60.0) / 90.0 * 100.0).round().max(3.0), if locked { "var(--line)" } else if hot { "var(--accent-ink)" } else if db >= threshold { "var(--data-green)" } else { "var(--worked)" })></div>
                }).collect_view()}
            </div>
        }
    };
    view! {
        <section class="ss-panel" aria-label="Now hearing" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 14px">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <h2>"Now hearing"</h2><span class=move || status_of(&scan.get().status).1>{move || status_of(&scan.get().status).0}</span>
                <span style="font-size: 12px; color: var(--muted)">{move || { let s = scan.get(); format!("{} · {} channels · stop at {}", s.label, s.channels.len(), rigs::fmt_s(s.threshold)) }}</span>
                <div style="flex: 1"></div>
                {move || live_m.get().then(|| if paused_m.get() { view! { <button class="ss-btn" type="button" on:click=move |_| act(err, reload, sc::resume())>"Resume"</button> }.into_any() } else { view! { <button class="ss-btn" type="button" on:click=move |_| act(err, reload, sc::pause())>"Hold"</button> }.into_any() })}
                {move || live_m.get().then(|| view! { <button class="ss-btn" type="button" on:click=move |_| act(err, reload, sc::skip())>"Skip"</button> })}
                {move || live_m.get().then(|| view! { <button class="ss-btn" type="button" on:click=move |_| act(err, reload, sc::lockout())>"Lock out"</button> })}
                {move || live_m.get().then(|| view! { <button class="ss-btn ss-btn-primary" type="button" on:click=move |_| act(err, reload, sc::stop())>"Stop"</button> })}
            </div>
            {readings}
            <div style="display: flex; gap: 14px; flex-wrap: wrap; font-size: 12px; color: var(--muted)">
                <span>{move || { let s = scan.get(); format!("{} steps · {} hits since {}", s.steps, s.hits, intl(js_sys::Date::parse(&s.started_at), "", r#"{"hour":"numeric","minute":"2-digit","second":"2-digit"}"#)) }}</span>
                {move || { let l = locked.get(); (!l.is_empty()).then(|| view! { <span>{format!("{} locked out: {}{} ", l.len(), l.iter().take(6).map(|f| mhz(*f)).collect::<Vec<_>>().join(", "), if l.len() > 6 { "…" } else { "" })}<button type="button" on:click=move |_| act(err, reload, sc::clear_lockouts()) class="linkbtn" aria-label="Clear the lockouts">"Clear"</button></span> }) }}
            </div>
            {move || (!err.get().is_empty()).then(|| view! { <div role="alert" style="font-size: 12px; color: var(--warn-ink)">{err.get()}</div> })}
        </section>
    }
}

#[component]
fn Hits(hits: Memo<Vec<ScanHit>>, scanning: Memo<bool>, on_clear: Callback<()>) -> impl IntoView {
    let sort = RwSignal::new(("at", true));
    // Scanner.tsx:165 tune: put the radio on what was heard and open the log form there. Listening only: nothing is keyed.
    let tune = move |h: ScanHit| {
        spawn_local(async move {
            match rigs::set(
                &h.rig.to_string(),
                &json!({ "freq": h.freq, "mode": h.mode }),
            )
            .await
            {
                Ok(_) => {
                    say(
                        format!("Radio on {} MHz {}.", mhz(h.freq), h.mode),
                        Tone::Ok,
                    );
                    router::go(&format!(
                        "/?freq={}&mode={}",
                        js_num(h.freq / 1e6),
                        enc(&h.mode)
                    ));
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let sorted = move || {
        let (key, desc) = sort.get();
        let mut v = hits.get();
        v.sort_by(|a, b| {
            let c = match key {
                "name" => a.name.cmp(&b.name),
                "freq" => a
                    .freq
                    .partial_cmp(&b.freq)
                    .unwrap_or(std::cmp::Ordering::Equal),
                "seconds" => a.seconds.cmp(&b.seconds),
                "peak" => a
                    .peak
                    .unwrap_or(0.0)
                    .partial_cmp(&b.peak.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal),
                _ => js_sys::Date::parse(&a.at)
                    .partial_cmp(&js_sys::Date::parse(&b.at))
                    .unwrap_or(std::cmp::Ordering::Equal),
            };
            if desc { c.reverse() } else { c }
        });
        v
    };
    let th = move |key: &'static str, label: &'static str| {
        view! {
        <th aria-sort=move || { let (k, d) = sort.get(); if k == key { if d { "descending" } else { "ascending" } } else { "none" } }>
            <button type="button" on:click=move |_| sort.update(|s| *s = if s.0 == key { (key, !s.1) } else { (key, key == "at" || key == "seconds") }) style="border: 0; background: none; padding: 0; font: inherit; color: inherit; cursor: pointer">{label}{move || { let (k, d) = sort.get(); if k == key { if d { " ↓" } else { " ↑" } } else { "" } }}</button>
        </th> }
    };
    view! {
        <section class="ss-panel" aria-label="Activity" style="overflow: hidden">
            <div style="display: flex; align-items: center; gap: 8px; padding: 14px 16px 6px"><h2>"Activity"</h2><div style="flex: 1"></div>
                {move || (hits.get().len() > 0).then(|| view! { <button class="ss-btn" type="button" style="height: 28px" on:click=move |_| { spawn_local(async move { let n = hits.get_untracked().len(); if confirm(ask_body("Clear the activity log?", &format!("{n} stop{} on a signal will be forgotten. The log of contacts is not touched.", if n == 1 { "" } else { "s" }), "Clear", true)).await { match sc::clear_hits().await { Ok(_) => { say("Activity log cleared.", Tone::Ok); on_clear.srun(()); } Err(e) => say(e.message, Tone::Bad) } } }); }>"Clear"</button> })}</div>
            {move || if hits.get().is_empty() { view! { <div class="ss-empty">"Nothing heard yet. Each stop on a signal is logged here with how long it lasted."</div> }.into_any() } else { view! {
                <div style="overflow-x: auto; max-height: 480px; overflow-y: auto"><table class="ss-table">
                    <thead><tr>{th("at", "Local")}{th("name", "Channel")}{th("freq", "MHz")}<th>"Mode"</th>{th("seconds", "Length")}{th("peak", "Peak")}<th><span class="ss-sr">"Action"</span></th></tr></thead>
                    <tbody>{move || sorted().into_iter().map(|h| { let h2 = h.clone(); let nm = h.name.clone(); view! {
                        <tr><td class="m">{intl(js_sys::Date::parse(&h.at), "", r#"{"month":"short","day":"numeric","hour":"2-digit","minute":"2-digit","second":"2-digit"}"#)}</td>
                            <td style="font-weight: 600">{h.name.clone()}</td><td class="m">{mhz(h.freq)}</td><td>{h.mode.clone()}</td><td class="m">{dur(h.seconds)}</td><td class="m">{h.peak.map(rigs::fmt_s).unwrap_or_default()}</td>
                            <td style="text-align: right"><button class="ss-btn" type="button" style="height: 26px; font-size: 12px; padding: 0 9px" disabled=move || scanning.get() title=move || if scanning.get() { "Stop the scan first: it would move the radio away again" } else { "Tunes the radio there and opens the log form. It does not transmit." } aria-label=format!("Work {nm}") on:click=move |_| tune(h2.clone())>"Work"</button></td></tr>
                    } }).collect_view()}</tbody>
                </table></div> }.into_any() }}
        </section>
    }
}

#[component]
pub fn Scanner() -> impl IntoView {
    let v = RwSignal::new(None::<ScannerView>);
    let err = RwSignal::new(None::<String>);
    let setup = RwSignal::new(false);
    let load = move || {
        spawn_local(async move {
            match sc::get_view().await {
                Ok(x) => {
                    // only what changed is written: a signal set to an equal value still wakes everything reading it
                    if v.try_get_untracked().flatten().as_ref() != Some(&x) {
                        v.sset(Some(x));
                    }
                    if err.try_get_untracked().flatten().is_some() {
                        err.sset(None);
                    }
                }
                Err(e) => {
                    if err.try_get_untracked().flatten().as_deref() != Some(e.message.as_str()) {
                        err.sset(Some(e.message));
                    }
                }
            }
        })
    };
    let live = Memo::new(move |_| sc::running(v.get().and_then(|x| x.scan).as_ref()));
    // Scanner.tsx:23: again at once when a scan starts or ends, then every 700 ms while it runs, else every 5 s
    let last = std::rc::Rc::new(std::cell::Cell::new(now_ms()));
    {
        let last = last.clone();
        Effect::new(move |_| {
            live.get();
            last.set(now_ms());
            load();
        });
    }
    every(100, move || {
        let gap = if live.get_untracked() { 700.0 } else { 5000.0 };
        if now_ms() - last.get() >= gap {
            last.set(now_ms());
            load();
        }
    });
    let reload = Callback::new(move |_| load());
    let now_err = RwSignal::new(String::new());
    let loaded = Memo::new(move |_| v.get().is_some());
    let show_setup = Memo::new(move |_| {
        v.get().map_or(false, |x| x.scan.is_none() || setup.get()) && !live.get()
    });
    let lists = Memo::new(move |_| v.get().map(|x| x.lists).unwrap_or_default());
    let hits = Memo::new(move |_| v.get().map(|x| x.hits).unwrap_or_default());
    // the failure only matters while there is nothing to show yet; as a memo it does not wake the page on each poll
    let first_err = Memo::new(move |_| if loaded.get() { None } else { err.get() });
    let has_scan = Memo::new(move |_| v.get().map_or(false, |x| x.scan.is_some()));
    let scan = Signal::derive(move || v.get().and_then(|x| x.scan).unwrap_or_default());
    // made here, on the page's own owner: one made inside a view closure would be disposed when that closure re-runs
    let on_clear = Callback::new(move |_| load());
    let on_started = Callback::new(move |_| {
        setup.sset(false);
        load();
    });
    view! {
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Scanner"</h1>
            <span style="font-size: 13px; color: var(--muted)">"Steps the radio over rig control and stops where it hears something"</span>
            <div style="flex: 1"></div>
            {move || (v.get().map_or(false, |x| x.scan.is_some()) && !live.get() && !setup.get()).then(|| view! { <button class="ss-btn ss-btn-primary" type="button" on:click=move |_| setup.set(true)>"New scan"</button> })}
        </header>
        {move || match (loaded.get(), first_err.get()) {
            (false, Some(e)) => view! { <div class="ss-panel"><Failed error=e retry=reload /></div> }.into_any(),
            (false, None) => view! { <div class="ss-panel"><Loading /></div> }.into_any(),
            (true, _) => view! {
                {move || show_setup.get().then(|| view! { <Setup lists=lists on_started=on_started /> })}
                {move || has_scan.get().then(|| view! { <NowHearing scan=scan reload=reload err=now_err /> })}
                <Hits hits=hits scanning=live on_clear=on_clear />
            }.into_any(),
        }}
    }
}
