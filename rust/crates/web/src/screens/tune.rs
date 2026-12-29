//! Tune & SWR: key a short low-power carrier on the active radio and read its SWR, forward power and ALC, at the
//! current frequency or across the band (a sweep). The server (src/features/tune.ts) puts frequency, mode and power
//! back afterwards and always unkeys. A tuner (manual or an AH-4) is adjusted while the carrier is on.
//! Port of web/src/screens/Tune.tsx.
//!
//! THIS SCREEN KEYS THE RADIO. Requests and the exact conditions (the same as React):
//!   - "Tune": POST /api/tune/tuner (the radio's own TUNE button). Disabled unless the radio is online and answering,
//!     nothing else is running, and the band is not 60 m (Tune.tsx:123, here `press_tune`).
//!   - "Check SWR here": POST /api/tune {mode, watts, seconds}. Disabled unless online and nothing else running (Tune.tsx:152).
//!   - "Sweep <band> (7 points)": POST /api/tune {mode, watts, seconds <= 2, lo, hi, points: 7}. Disabled unless online,
//!     nothing running and the dial is inside a known band; not shown on 60 m (Tune.tsx:153).
//!   - "Tune on band change": POST /api/tune/auto {on}; reverted when the server refuses (Tune.tsx:47-52).
//!   - Reads: GET /api/tune (last checks), GET /api/tune/auto, GET /api/rigs/antennas.
//! The power list is 5 W and 9 W on 60 m, else 5 to 25 W; a power not in the list falls back to the largest one below it.
use crate::{
    api::{
        rigs::{self, use_rig_state},
        tune::{self as tn, CheckResult, Point, Tuned, same_band, swr_tone, tune_swr, tune_words},
    },
    bandplan::BANDS,
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

fn mhz(hz: f64) -> String {
    format!("{:.3}", hz / 1e6)
}
fn js(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
fn swr_word(s: Option<f64>, p: Option<&Point>) -> String {
    match s {
        None => match p {
            Some(p) if tune_swr(p).is_none() => {
                format!("No reading ({} W out)", js(p.fwd.unwrap_or(0.0)))
            }
            _ => "No reading".into(),
        },
        Some(s) if s >= 3.0 => "too high: do not transmit".into(),
        Some(s) if s >= 2.0 => "high: tune before you transmit".into(),
        Some(s) if s >= 1.5 => "fine".into(),
        _ => "good".into(),
    }
}
fn at_short(at: &str) -> String {
    at.chars().take(16).collect::<String>().replace('T', " ")
}

#[component]
fn SwrChart(r: CheckResult) -> impl IntoView {
    let hover = RwSignal::new(None::<usize>);
    let pts: Vec<(f64, f64, Option<f64>, Option<f64>)> = r
        .points
        .iter()
        .filter_map(|p| tune_swr(p).map(|s| (p.freq, s, p.fwd, p.alc)))
        .collect();
    if pts.len() < 2 {
        return ().into_any();
    }
    let (w, h, l, b, t, rr) = (640.0, 220.0, 40.0, 28.0, 10.0, 24.0);
    let lo = r.points[0].freq;
    let hi = r.points.last().unwrap().freq;
    let x = move |f: f64| l + (f - lo) / (hi - lo) * (w - l - rr);
    let y = move |s: f64| t + (1.0 - (s.min(4.0) - 1.0) / 3.0) * (h - t - b);
    let poly = pts
        .iter()
        .map(|p| format!("{},{}", x(p.0), y(p.1)))
        .collect::<Vec<_>>()
        .join(" ");
    let (pts2, pts3) = (pts.clone(), pts.clone());
    let band = r.band.to_lowercase();
    view! {
        <div style="position: relative">
            <svg viewBox=format!("0 0 {w} {h}") role="group" aria-label=format!("SWR across {band}") style="width: 100%; height: auto; display: block">
                {[1.0, 1.5, 2.0, 3.0, 4.0].into_iter().map(|tk| view! { <g><line x1=js(l) x2=js(w - rr) y1=js(y(tk)) y2=js(y(tk)) stroke=if tk == 2.0 { "color-mix(in srgb, var(--data-orange) 55%, var(--surface))" } else if tk == 3.0 { "color-mix(in srgb, var(--bad-ink) 55%, var(--surface))" } else { "var(--line)" } stroke-dasharray=(tk == 2.0 || tk == 3.0).then_some("4 3") /><text x=js(l - 6.0) y=js(y(tk) + 4.0) font-size="11" text-anchor="end" fill="var(--muted)">{if tk == 4.0 { "4+".to_string() } else { js(tk) }}</text></g> }).collect_view()}
                {r.points.iter().map(|p| view! { <text x=js(x(p.freq)) y=js(h - 8.0) font-size="11" text-anchor="middle" fill="var(--muted)" style="font-family: var(--font-mono)">{mhz(p.freq)}</text> }).collect_view()}
                <polyline points=poly fill="none" stroke="var(--data-blue)" stroke-width="2" />
                {pts2.iter().enumerate().map(|(i, p)| { let (cx, cy, s) = (x(p.0), y(p.1), p.1); let fill = if s >= 3.0 { "var(--bad-ink)" } else if s >= 2.0 { "var(--data-orange)" } else { "var(--data-blue)" }; let radius = move || if hover.get() == Some(i) { "6" } else { "4.5" }; view! {
                    <g tabindex="0" role="img" aria-label=format!("{} MHz, SWR {:.2}", mhz(p.0), s) on:focus=move |_| hover.set(Some(i)) on:blur=move |_| hover.set(None) on:mouseenter=move |_| hover.set(Some(i)) on:mouseleave=move |_| hover.set(None)>
                        <circle cx=js(cx) cy=js(cy) r="14" fill="transparent" />
                        <circle cx=js(cx) cy=js(cy) r=radius fill=fill stroke="var(--surface)" stroke-width="2" />
                    </g> } }).collect_view()}
            </svg>
            {move || hover.get().map(|i| { let p = pts3[i]; view! { <div class="ss-panel" role="tooltip" style=format!("position: absolute; left: {}%; top: {}%; transform: translate(-50%, calc(-100% - 12px)); padding: 6px 9px; font-size: 12px; pointer-events: none; white-space: nowrap", x(p.0) / w * 100.0, y(p.1) / h * 100.0)>
                <div class="m" style="font-weight: 700">{mhz(p.0)}" MHz"</div>
                <div>{format!("SWR {:.2} · {} W out{}", p.1, p.2.map(js).unwrap_or("–".into()), p.3.map(|a| format!(" · ALC {}%", (a * 100.0).round())).unwrap_or_default())}</div>
            </div> } })}
        </div>
    }.into_any()
}

#[component]
pub fn Tune() -> impl IntoView {
    let rig = use_rig_state("active");
    let last = use_load(|| async { tn::load_tune().await });
    let ants = use_load(|| rigs::antennas());
    let (want, set_want) = query_state("band", "");
    let push = |t: String, tone: Tone| say(t, tone);
    let mode = RwSignal::new("RTTY".to_string());
    let watts = RwSignal::new(10.0f64);
    let seconds = RwSignal::new(3.0f64);
    let busy = RwSignal::new(String::new());
    // auto-tune on a band change (server: src/features/tune.ts)
    let auto = RwSignal::new(None::<bool>);
    spawn_local(async move {
        if let Ok(on) = tn::auto_get().await {
            auto.sset(Some(on));
        }
    });
    let set_auto_on = move |on: bool| {
        auto.set(Some(on));
        spawn_local(async move {
            match tn::auto_set(on).await {
                Ok(_) => push(
                    if on {
                        "Tunes by itself on a band change."
                    } else {
                        "No tuning on a band change."
                    }
                    .into(),
                    Tone::Ok,
                ),
                Err(e) => {
                    auto.sset(Some(!on));
                    push(format!("Not saved: {}", e.message), Tone::Bad);
                }
            }
        });
    };
    let result = RwSignal::new(None::<CheckResult>);
    let band = Memo::new(move |_| {
        rig.get()
            .and_then(|r| r.freq)
            .filter(|f| *f != 0.0)
            .and_then(|f| BANDS.iter().find(|b| f / 1e6 >= b.lo && f / 1e6 <= b.hi))
    });
    let online = Memo::new(move |_| {
        rig.get()
            .map_or(false, |r| r.status == "online" && !r.unreachable)
    });
    // US 60 m: 9.1 W from the radio in the segment, and a sweep across the band would leave the channels
    let on60 = Memo::new(move |_| band.get().map_or(false, |b| b.adif == "60M"));
    let powers = Memo::new(move |_| {
        if on60.get() {
            vec![5.0, 9.0]
        } else {
            vec![5.0, 10.0, 15.0, 20.0, 25.0]
        }
    });
    let w = Memo::new(move |_| {
        let p = powers.get();
        let c = watts.get();
        if p.contains(&c) {
            c
        } else {
            p.iter().cloned().filter(|x| *x <= c).fold(p[0], f64::max)
        }
    });
    let tuned = RwSignal::new(None::<Tuned>);
    // the radio's own TUNE button (Tune.tsx:60)
    let press_tune = move || {
        busy.set("Tuning".into());
        tuned.set(None);
        spawn_local(async move {
            match tn::press_tuner().await {
                Ok(r) => {
                    if r.keyed {
                        push(
                            format!(
                                "Tuned{}.",
                                r.swr.map(|s| format!(": SWR {s:.1}")).unwrap_or_default()
                            ),
                            if r.swr.map_or(false, |s| s >= 2.0) {
                                Tone::Warn
                            } else {
                                Tone::Ok
                            },
                        );
                    }
                    for x in &r.warnings {
                        push(x.clone(), Tone::Warn);
                    }
                    tuned.sset(Some(r));
                }
                Err(e) => push(e, Tone::Bad),
            }
            busy.sset(String::new());
        });
    };
    // Tune.tsx:73 run
    let run = move |body: serde_json::Value, what: String| {
        busy.set(what.clone());
        push(
            format!(
                "{what}: transmitting a {} W carrier.",
                js(w.get_untracked())
            ),
            Tone::Tx,
        );
        spawn_local(async move {
            match tn::check(&body).await {
                Ok(r) => {
                    result.sset(Some(r.clone()));
                    set_want.srun(String::new());
                    last.reload();
                    let worst = r
                        .points
                        .iter()
                        .map(|p| tune_swr(p).unwrap_or(0.0))
                        .fold(0.0, f64::max);
                    push(
                        format!(
                            "{what} done: {}. Radio put back.",
                            if worst != 0.0 {
                                format!("SWR {worst:.1}")
                            } else {
                                "no SWR reading".into()
                            }
                        ),
                        if worst == 0.0 {
                            Tone::Warn
                        } else if worst >= 3.0 {
                            Tone::Bad
                        } else if worst >= 2.0 {
                            Tone::Warn
                        } else {
                            Tone::Ok
                        },
                    );
                    for x in &r.warnings {
                        push(x.clone(), Tone::Warn);
                    }
                }
                Err(e) => push(e, Tone::Bad),
            }
            busy.sset(String::new());
        });
    };
    let rows = Memo::new(move |_| {
        let mut v: Vec<CheckResult> = last
            .state
            .get()
            .data
            .map(|m| m.into_values().collect())
            .unwrap_or_default();
        v.sort_by(|a, b| b.at.cmp(&a.at));
        v
    });
    // this visit's check, else the band asked for (?band=), else the most recent one stored
    let shown = Memo::new(move |_| {
        let wnt = want.get();
        let asked = if wnt.is_empty() {
            None
        } else {
            rows.get().into_iter().find(|r| same_band(&r.band, &wnt))
        };
        result.get().or(asked).or_else(|| {
            if wnt.is_empty() {
                rows.get().first().cloned()
            } else {
                None
            }
        })
    });
    let up = Memo::new(move |_| {
        ants.state
            .get()
            .data
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.status == "up")
            .collect::<Vec<_>>()
    });
    view! {
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Tune & SWR"</h1><div style="flex: 1"></div>
            {move || rig.get().and_then(|r| r.freq.filter(|f| *f != 0.0).map(|f| (f, r.mode.clone()))).map(|(f, m)| view! { <span class="ss-tag m">{format!("{} MHz · {}{}", mhz(f), m.unwrap_or_default(), band.get().map(|b| format!(" · {}", b.adif.to_lowercase())).unwrap_or_default())}</span> })}
            <span class=move || if online.get() { "ss-tag ss-good" } else { "ss-tag ss-warn" }>{move || if online.get() { "Radio online".to_string() } else { format!("Radio {}", rig.get().map(|r| r.status).filter(|s| !s.is_empty()).unwrap_or("not reachable".into())) }}</span>
        </header>
        <div data-shot="tune" style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
            <section class="ss-panel" style="flex: 1 1 100%; padding: 16px 18px; display: flex; gap: 16px; align-items: center; flex-wrap: wrap">
                <button class="ss-btn ss-btn-primary" style="font-size: 18px; padding: 12px 28px" disabled=move || !online.get() || !busy.get().is_empty() || on60.get() on:click=move |_| press_tune()>{move || if busy.get() == "Tuning" { "Tuning…" } else { "Tune" }}</button>
                <div style="font-size: 13px; color: var(--ink-2)">
                    {move || if on60.get() { "Not on 60m: the tuner's carrier would sit off the channel centre. Use the SWR check below.".into_any() }
                        else if let Some(t) = tuned.get() { if t.keyed { view! { "Tuned on "{band.get().map(|b| b.adif.to_lowercase())}{t.swr.map(|s| view! { ": SWR "<b class="m">{format!("{s:.1}")}</b> })}{t.fwd.map(|f| format!(" at {} W", js(f)))}"." }.into_any() } else { "The radio did not transmit: check that the tuner is connected and on.".into_any() } }
                        else { "Presses the radio's TUNE button: the tuner matches the antenna on this frequency. WSJT-X auto TX is turned off first.".into_any() }}
                </div>
                {move || auto.get().map(|a| view! { <label class="ss-check" style="display: flex; align-items: center; gap: 6px; font-size: 13px; margin-left: auto" title="When WSJT-X changes to another HF or 6m band, press Tune by itself (not 60m, not WSPR)"><input type="checkbox" prop:checked=a on:change=move |e| set_auto_on(checked_of(&e)) />"Tune on band change"</label> })}
            </section>
            <section class="ss-panel" style="flex: 1 1 420px; padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                <h2>"SWR check"</h2>
                <div style="display: flex; gap: 10px; flex-wrap: wrap; align-items: center">
                    <label class="ss-label">"Mode "<select class="ss-input" on:change=move |e| mode.set(value_of(&e))>{["RTTY", "FM", "AM"].iter().map(|m| view! { <option value=*m selected=move || mode.get() == *m>{*m}</option> }).collect_view()}</select></label>
                    <label class="ss-label">"Power "<select class="ss-input" on:change=move |e| watts.set(value_of(&e).parse().unwrap_or(10.0))>{move || powers.get().into_iter().map(|x| view! { <option value=js(x) selected=w.get() == x>{format!("{} W", js(x))}</option> }).collect_view()}</select></label>
                    <label class="ss-label">"Length "<select class="ss-input" on:change=move |e| seconds.set(value_of(&e).parse().unwrap_or(3.0))>{[2.0, 3.0, 5.0, 10.0].into_iter().map(|s| view! { <option value=js(s) selected=move || seconds.get() == s>{format!("{} s", js(s))}</option> }).collect_view()}</select></label>
                </div>
                <div style="display: flex; gap: 8px; flex-wrap: wrap">
                    <button class="ss-btn ss-btn-primary" disabled=move || !online.get() || !busy.get().is_empty() on:click=move |_| run(json!({ "mode": mode.get_untracked(), "watts": w.get_untracked(), "seconds": seconds.get_untracked() }), "SWR check".into())>{move || if busy.get() == "SWR check" { "Transmitting…".to_string() } else { format!("Check SWR here ({} s)", js(seconds.get())) }}</button>
                    {move || (!on60.get()).then(|| view! { <button class="ss-btn" disabled=move || !online.get() || !busy.get().is_empty() || band.get().is_none() on:click=move |_| { if let Some(b) = band.get_untracked() { run(json!({ "mode": mode.get_untracked(), "watts": w.get_untracked(), "seconds": seconds.get_untracked().min(2.0), "lo": b.lo * 1e6, "hi": b.hi * 1e6, "points": 7 }), format!("Sweep of {}", b.adif.to_lowercase())); } }>{move || if busy.get().starts_with("Sweep") { "Sweeping…".to_string() } else { format!("Sweep {} (7 points)", band.get().map(|b| b.adif.to_lowercase()).unwrap_or("band".into())) }}</button> })}
                </div>
                <div style="font-size: 12px; color: var(--muted); line-height: 1.5">
                    "Transmits an unmodulated carrier, which is legal anywhere on the band for a short test, on the radio's frequency at the power chosen, then puts the radio's frequency, mode and power back. WSJT-X auto TX is turned off first. For a manual tuner: start a 10 s carrier and adjust for the lowest SWR. RTTY gives a steady carrier on the IC-7100; if no power shows, try FM. FM and AM are used only in the phone segments; elsewhere the check keys RTTY."
                </div>
            </section>
            <section class="ss-panel" style="flex: 1 1 420px; padding: 16px 18px; display: flex; flex-direction: column; gap: 10px; min-height: 160px">
                <h2>"Result"</h2>
                {move || { let s = shown.get(); (s.is_some() && result.get().is_none()).then(|| { let s = s.unwrap(); view! { <div style="font-size: 12px; color: var(--muted)">{format!("Last check on {}, {} UTC", s.band.to_lowercase(), at_short(&s.at))}</div> } }) }}
                {move || match shown.get() {
                    None => { let e = last.state.get().error; view! { <div style="font-size: 13px; color: var(--muted)">{match e { Some(e) => format!("Not loaded: {e}"), None => if !want.get().is_empty() && !rows.get().is_empty() { format!("No check on {} yet.", want.get().to_lowercase()) } else { "No check run yet.".into() } }}</div> }.into_any() }
                    Some(s) if s.points.len() == 1 => { let one = s.points[0].clone(); let sw = tune_swr(&one); view! {
                        <div style="display: flex; gap: 24px; align-items: baseline; flex-wrap: wrap">
                            <div><div class="ss-label">"SWR"</div><div class="m" style="font-size: 40px; font-weight: 700">{sw.map(|x| format!("{x:.2}")).unwrap_or("–".into())}</div><span class=swr_tone(sw)>{swr_word(sw, Some(&one))}</span></div>
                            <div><div class="ss-label">"Out"</div><div class="m" style="font-size: 22px; font-weight: 600">{one.fwd.map(js).unwrap_or("–".into())}" W"</div></div>
                            <div><div class="ss-label">"ALC"</div><div class="m" style="font-size: 22px; font-weight: 600">{one.alc.map(|a| format!("{}%", (a * 100.0).round())).unwrap_or("–".into())}</div></div>
                            <div style="font-size: 12px; color: var(--muted)">{format!("{} MHz · {} · {} W set", mhz(one.freq), s.mode, js(s.watts))}</div>
                        </div> }.into_any() }
                    Some(s) => {
                        let real: Vec<&Point> = s.points.iter().filter(|p| tune_swr(p).is_some()).collect();
                        let note = if real.is_empty() { view! { <span class="ss-tag ss-warn" style="align-self: flex-start">{format!("No reading ({} W out): no SWR was measured", js(s.points.first().and_then(|p| p.fwd).unwrap_or(0.0)))}</span> }.into_any() } else {
                            let best = real.iter().fold(real[0], |m, p| if tune_swr(p).unwrap() < tune_swr(m).unwrap() { *p } else { m });
                            let missing = s.points.len() - real.len();
                            view! { <div style="font-size: 12px; color: var(--muted)">{format!("Lowest SWR {:.2} at {} MHz.{} Dashed lines: 2 (warn) and 3 (WSJT-X transmit stops).", tune_swr(best).unwrap(), mhz(best.freq), if missing > 0 { format!(" {missing} point{} had no reading.", if missing > 1 { "s" } else { "" }) } else { String::new() })}</div> }.into_any() };
                        view! { <SwrChart r=s.clone() />{note} }.into_any()
                    }
                }}
                {move || shown.get().map(|s| s.warnings.into_iter().map(|w| view! { <div style="font-size: 12px; color: var(--warn-ink)">{w}</div> }).collect_view())}
            </section>
        </div>
        <section class="ss-panel" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px">
            <h2>"Last check per band"</h2>
            <div style="font-size: 12px; color: var(--muted)">"Antennas up for each band: follow one to its NanoVNA scans."</div>
            {move || if rows.get().is_empty() { view! { <div style="font-size: 13px; color: var(--muted)">"None yet."</div> }.into_any() } else { view! {
                <div style="overflow-x: auto"><table class="ss-table"><thead><tr><th>"Band"</th><th>"When"</th><th>"Points"</th><th>"SWR"</th><th>"Out"</th><th>"Antenna"</th></tr></thead><tbody>
                    {rows.get().into_iter().map(|r| {
                        let (text, cls) = tune_words(&r);
                        let on = shown.get().map_or(false, |s| s.band == r.band && s.at == r.at);
                        let here: Vec<_> = up.get().into_iter().filter(|a| a.bands.iter().any(|b| same_band(b, &r.band))).collect();
                        let band = r.band.clone();
                        view! { <tr style=on.then_some("background: var(--accent-soft)")>
                            <td style="font-weight: 600"><button type="button" class="linkbtn" aria-pressed=on.to_string() title="Show this check above" on:click=move |_| { result.set(None); set_want.run(band.clone()); } style="font-weight: 600">{if r.band.is_empty() { "other".to_string() } else { r.band.to_lowercase() }}</button></td>
                            <td class="m" style="color: var(--muted)">{at_short(&r.at)}" UTC"</td><td>{match (r.points.first(), r.points.last()) { (Some(a), _) if r.points.len() == 1 => mhz(a.freq), (Some(a), Some(b)) => format!("{} to {}", mhz(a.freq), mhz(b.freq)), _ => "–".into() }}</td>
                            <td><span class=cls>{text}</span></td><td class="m">{r.points.first().and_then(|p| p.fwd).map(js).unwrap_or("–".into())}" W"</td>
                            <td>{here.into_iter().enumerate().map(|(i, a)| view! { <span>{(i > 0).then_some(", ")}<A to=format!("/antenna-lab?antenna={}", a.id) title="Its NanoVNA scans">{a.name}</A></span> }).collect_view()}</td>
                        </tr> }
                    }).collect_view()}
                </tbody></table></div> }.into_any() }}
        </section>
    }
}
