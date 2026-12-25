//! Noise: how loud each band is with nobody on it. A scan of all HF that the operator starts (src/features/noise.ts
//! steps the radio, receive only, and puts it back), and the log kept while WSJT-X runs FT8 or FT4.
//! Port of web/src/screens/Noise.tsx.
//!
//! Radio-affecting requests (same conditions as React):
//!   - "Scan HF": POST /api/noise/scan, only after the confirm question, button disabled while the radio is not online
//!     (Noise.tsx:261-265 and :278, `ScanCard`). The server steps the radio receive only and puts it back.
//!   - "Stop the scan": POST /api/noise/scan/stop while an HF scan runs (Noise.tsx:266, :277).
//!   - "Check now" (Quick check): POST /api/noise/quick {label}; disabled while any scan runs or the radio is not online;
//!     Enter in the label box does the same under the same two conditions (Noise.tsx:211-212, :225-226, `QuickCard`).
//!   - Delete a scan: DELETE /api/noise/scans/{id} after a confirm (inventory only).
//!   - Reads only: GET /api/noise (2 s while a scan runs, else 30 s), GET /api/noise/audio every 2 s,
//!     GET /api/noise/scans/{id} (every 3 s while that scan runs).
use crate::{
    api::{
        noise::{
            self as nz, AudioLive, BandFloor, LogPoint, NoiseView, Point, ScanDetail, ScanState,
            dbm, s_meter,
        },
        rigs::use_rig_state,
    },
    router::query_state,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::rc::Rc;

fn mhz(hz: f64) -> String {
    format!("{:.3}", hz / 1e6)
}
fn when(iso: &str) -> String {
    intl(
        js_sys::Date::parse(iso),
        "",
        r#"{"month":"short","day":"numeric","hour":"numeric","minute":"2-digit"}"#,
    )
}
fn bnd(b: &str) -> String {
    b.to_lowercase()
}
/// Seconds per step, as measured on the radio (about 20 ms a command, 200 ms for the meter to settle).
const STEP_S: f64 = 0.36;
fn diff_words(d: f64) -> String {
    let r = d.round();
    if r == 0.0 {
        "about the same".into()
    } else if r > 0.0 {
        format!("{r} dB louder")
    } else {
        format!("{} dB quieter", -r)
    }
}
fn diff_tone(d: f64) -> &'static str {
    if d >= 10.0 {
        "var(--bad-ink)"
    } else if d >= 4.0 {
        "var(--warn-ink)"
    } else {
        "var(--good-ink)"
    }
}
fn adb(v: f64) -> String {
    format!("{v:.1} dB")
}
fn f1(x: f64) -> String {
    format!("{x:.1}")
}
fn js(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
const W: f64 = 900.0;
const TOOLTIP: &str =
    "padding: 6px 9px; font-size: 12px; pointer-events: none; white-space: nowrap";
fn tip_style(xv: f64) -> String {
    format!(
        "position: absolute; left: {}%; top: 8px; transform: {}; {TOOLTIP}",
        xv / W * 100.0,
        if xv > W * 0.7 {
            "translateX(calc(-100% - 10px))"
        } else {
            "translateX(10px)"
        }
    )
}
/// The pointer's x inside the svg viewBox (900 wide), from a mouse event on a rect that is a child of the svg.
fn svg_x(e: &web_sys::MouseEvent) -> Option<f64> {
    use wasm_bindgen::JsCast;
    let el = e.current_target()?.dyn_into::<web_sys::Element>().ok()?;
    let svg = el.parent_element()?;
    let b = svg.get_bounding_client_rect();
    Some((e.client_x() as f64 - b.left()) / b.width() * W)
}
fn legend(color: &str, sw: &str, dash: Option<&str>, text: &str) -> impl IntoView {
    view! { <span><svg width="22" height="8" aria-hidden="true"><line x1="0" x2="22" y1="4" y2="4" stroke=color.to_string() stroke-width=sw.to_string() stroke-dasharray=dash.map(String::from) /></svg>" "{text.to_string()}</span> }
}
fn y_ticks(lo: f64, hi: f64, step: f64) -> Vec<f64> {
    (0..=((hi - lo) / step).floor() as i64)
        .map(|i| lo + i as f64 * step)
        .collect()
}

/// The receive audio across the same scan: every step and the floor per 500 kHz, on its own scale (dB of full scale).
#[component]
fn AudioScanChart(d: ScanDetail) -> impl IntoView {
    let (h, l, r, t, b) = (200.0, 52.0, 128.0, 12.0, 30.0);
    let (lo, hi) = (1.8e6, 30e6);
    let pts: Vec<(f64, f64, f64)> = d
        .points
        .iter()
        .filter_map(|p| p.audio.map(|a| (p.hz, p.db, a)))
        .collect();
    if pts.len() < 2 {
        return ().into_any();
    }
    let segs = d
        .audio
        .as_ref()
        .map(|a| a.segments.clone())
        .unwrap_or_default();
    let hover = RwSignal::new(None::<(f64, f64, f64)>);
    let vs: Vec<f64> = pts.iter().map(|p| p.2).collect();
    let y_lo = (vs.iter().cloned().fold(f64::INFINITY, f64::min) / 5.0).floor() * 5.0 - 5.0;
    let y_hi = (vs.iter().cloned().fold(f64::NEG_INFINITY, f64::max) / 5.0).ceil() * 5.0 + 5.0;
    let x = move |hz: f64| l + (hz - lo) / (hi - lo) * (W - l - r);
    let y = move |v: f64| t + (y_hi - v) / (y_hi - y_lo) * (h - t - b);
    let step = if y_hi - y_lo > 40.0 { 10.0 } else { 5.0 };
    let floor_path: String = segs
        .iter()
        .enumerate()
        .map(|(i, g)| {
            format!(
                "{}{:.1},{:.1}H{:.1}",
                if i > 0 { "L" } else { "M" },
                x(g.from.max(lo)),
                y(g.floor),
                x(g.to.min(hi))
            )
        })
        .collect();
    let poly: String = pts
        .iter()
        .map(|p| format!("{:.1},{:.1}", x(p.0), y(p.2)))
        .collect::<Vec<_>>()
        .join(" ");
    let pts2 = pts.clone();
    let last_floor = segs.last().map(|g| y(g.floor) + 4.0);
    view! {
        <div>
            <div style="font-size: 13px; font-weight: 600; margin: 4px 0 2px">"The same scan, by the radio's receive audio"</div>
            <div style="overflow-x: auto"><div style="position: relative; min-width: 720px">
                <svg viewBox=format!("0 0 {W} {h}") role="img" aria-label="Receive audio noise across HF; the table below has the floor per band" style="width: 100%; height: auto; display: block">
                    {d.bands.iter().map(|bd| view! { <rect x=js(x(bd.from)) y=js(t) width=js((x(bd.to) - x(bd.from)).max(2.0)) height=js(h - t - b) fill="var(--sunken)" /> }).collect_view()}
                    {y_ticks(y_lo, y_hi, step).into_iter().map(|tk| view! { <g><line x1=js(l) x2=js(W - r) y1=js(y(tk)) y2=js(y(tk)) stroke="var(--line)" /><text x=js(l - 6.0) y=js(y(tk) + 4.0) font-size="11" text-anchor="end" fill="var(--muted)">{js(tk)}</text></g> }).collect_view()}
                    {[2, 5, 10, 15, 20, 25, 30].into_iter().map(|m| view! { <text x=js(x(m as f64 * 1e6)) y=js(h - 10.0) font-size="11" text-anchor="middle" fill="var(--muted)">{m}" MHz"</text> }).collect_view()}
                    <polyline points=poly fill="none" stroke="color-mix(in srgb, var(--data-violet) 45%, var(--surface))" stroke-width="1" />
                    <path d=floor_path fill="none" stroke="var(--data-violet)" stroke-width="2" />
                    {last_floor.map(|yy| view! { <text x=js(W - r + 6.0) y=js(yy) font-size="11" font-weight="600" fill="var(--ink)">"Audio floor"</text> })}
                    {move || hover.get().map(|p| view! { <g pointer-events="none"><line x1=js(x(p.0)) x2=js(x(p.0)) y1=js(t) y2=js(h - b) stroke="var(--line-strong)" /><circle cx=js(x(p.0)) cy=js(y(p.2)) r="4.5" fill="var(--data-violet)" stroke="var(--surface)" stroke-width="2" /></g> })}
                    <rect x=js(l) y=js(t) width=js(W - l - r) height=js(h - t - b) fill="transparent" on:mouseleave=move |_| hover.set(None) on:mousemove=move |e| {
                        let Some(px) = svg_x(&e) else { return };
                        let hz = lo + (px - l) / (W - l - r) * (hi - lo);
                        let mut best = pts2[0];
                        for p in &pts2 { if (p.0 - hz).abs() < (best.0 - hz).abs() { best = *p; } }
                        hover.set(Some(best));
                    } />
                </svg>
                {move || hover.get().map(|p| view! { <div class="ss-panel" role="tooltip" style=tip_style(x(p.0))>
                    <div class="m" style="font-weight: 700">{mhz(p.0)}" MHz"</div>
                    <div>"Audio "{adb(p.2)}</div>
                    <div style="color: var(--muted)">"S-meter "{s_meter(p.1)}</div>
                </div> })}
            </div></div>
            <div style="display: flex; gap: 18px; flex-wrap: wrap; font-size: 12px; color: var(--ink-2); margin-top: 6px">
                {legend("color-mix(in srgb, var(--data-violet) 45%, var(--surface))", "1.5", None, "Every step")}
                {legend("var(--data-violet)", "2", None, "Audio floor, per 500 kHz")}
            </div>
        </div>
    }.into_any()
}

/// What the receive audio hears right now, a value a second for the last 10 minutes: for switching things off one by one.
#[component]
fn ListenCard(freq: Signal<Option<f64>>) -> impl IntoView {
    let a = RwSignal::new(None::<AudioLive>);
    let hover = RwSignal::new(None::<(f64, f64, bool)>);
    let load = move || {
        spawn_local(async move {
            if let Ok(x) = nz::live(10).await {
                a.sset(Some(x));
            }
        })
    };
    load();
    every(2000, load);
    let (h, l, r, t, b) = (180.0, 52.0, 20.0, 12.0, 28.0);
    view! {
        <section class="ss-panel" aria-label="Listening now" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 12px">
            <div style="display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap">
                <h2 style="margin: 0">"Listening now"</h2>
                {move || freq.get().filter(|f| *f != 0.0).map(|f| view! { <span style="font-size: 13px; color: var(--muted)">{mhz(f)}" MHz, receive audio"</span> })}
                <div style="flex: 1"></div>
                {move || a.get().and_then(|x| x.now).map(|n| view! { <span class="m" style="font-size: 22px; font-weight: 700">{adb(n)}</span> })}
            </div>
            {move || match a.get() {
                None => view! { <Loading /> }.into_any(),
                Some(x) if x.helper == "never" || x.helper == "silent" => view! { <p style="margin: 0; color: var(--muted)">"The PC beside the radio is not sending audio levels"{x.last_at.as_deref().map(|l| format!(" (last at {})", when(l))).unwrap_or_default()}". Its task w1giv noise audio has to be running."</p> }.into_any(),
                Some(x) if x.helper == "error" => view! { <p style="margin: 0; color: var(--bad-ink)">"The PC cannot listen to the radio: "{x.error.clone().unwrap_or_default()}</p> }.into_any(),
                Some(x) => {
                    let pts: Vec<(f64, f64, bool)> = x.series.iter().filter(|p| !p.tx).map(|p| (p.t, p.db, p.clipped)).collect();
                    let now = now_ms();
                    let t0 = now - 10.0 * 60_000.0;
                    let vs: Vec<f64> = pts.iter().map(|p| p.1).collect();
                    let (y_lo, y_hi) = if vs.is_empty() { (-80.0, -40.0) } else { ((vs.iter().cloned().fold(f64::INFINITY, f64::min) / 5.0).floor() * 5.0 - 5.0, (vs.iter().cloned().fold(f64::NEG_INFINITY, f64::max) / 5.0).ceil() * 5.0 + 5.0) };
                    let xs = move |tt: f64| l + (tt - t0) / (now - t0) * (W - l - r);
                    let ys = move |v: f64| t + (y_hi - v) / (y_hi - y_lo) * (h - t - b);
                    let step = if y_hi - y_lo > 40.0 { 10.0 } else { 5.0 };
                    let mut path = String::new();
                    for (i, p) in pts.iter().enumerate() { path += &format!("{}{:.1},{:.1}", if i > 0 && p.0 - pts[i - 1].0 <= 2000.0 { "L" } else { "M" }, xs(p.0), ys(p.1)); }
                    let pts2 = pts.clone();
                    view! {
                        <p style="margin: 0; font-size: 13px; color: var(--ink-2)">"The noise in the radio's receive audio, under any signals, once a second. Switch one thing off at a time and watch for a drop: 3 dB is half the noise power. Seconds while you transmit are left out."</p>
                        {(pts.len() > 1).then(|| view! { <div style="overflow-x: auto"><div style="position: relative; min-width: 600px">
                            <svg viewBox=format!("0 0 {W} {h}") role="img" aria-label="Receive audio noise over the last 10 minutes" style="width: 100%; height: auto; display: block">
                                {y_ticks(y_lo, y_hi, step).into_iter().map(|tk| view! { <g><line x1=js(l) x2=js(W - r) y1=js(ys(tk)) y2=js(ys(tk)) stroke="var(--line)" /><text x=js(l - 6.0) y=js(ys(tk) + 4.0) font-size="11" text-anchor="end" fill="var(--muted)">{js(tk)}</text></g> }).collect_view()}
                                {[10, 8, 6, 4, 2, 0].into_iter().map(|m| view! { <text x=js(xs(now - m as f64 * 60_000.0)) y=js(h - 8.0) font-size="11" text-anchor="middle" fill="var(--muted)">{if m != 0 { format!("{m} min ago") } else { "now".into() }}</text> }).collect_view()}
                                <path d=path fill="none" stroke="var(--data-violet)" stroke-width="2" />
                                {move || hover.get().map(|p| view! { <circle cx=js(xs(p.0)) cy=js(ys(p.1)) r="4.5" fill="var(--data-violet)" stroke="var(--surface)" stroke-width="2" pointer-events="none" /> })}
                                <rect x=js(l) y=js(t) width=js(W - l - r) height=js(h - t - b) fill="transparent" on:mouseleave=move |_| hover.set(None) on:mousemove=move |e| {
                                    let Some(px) = svg_x(&e) else { return };
                                    let tt = t0 + (px - l) / (W - l - r) * (now - t0);
                                    let mut best = pts2[0];
                                    for p in &pts2 { if (p.0 - tt).abs() < (best.0 - tt).abs() { best = *p; } }
                                    hover.set(Some(best));
                                } />
                            </svg>
                            {move || hover.get().map(|p| view! { <div class="ss-panel" role="tooltip" style=tip_style(xs(p.0))>
                                <div style="font-weight: 700">{intl(p.0, "", r#"{"hour":"numeric","minute":"2-digit","second":"2-digit"}"#)}</div>
                                <div>{adb(p.1)}{if p.2 { ", too loud for the audio (clipped)" } else { "" }}</div>
                            </div> })}
                        </div></div> })}
                    }.into_any()
                }
            }}
        </section>
    }
}

/// Noise across 1.8 to 30 MHz: every reading, the floor, and typical levels for a house and for quiet countryside.
#[component]
fn ScanChart(d: ScanDetail) -> impl IntoView {
    let (h, l, r, t, b) = (280.0, 52.0, 128.0, 22.0, 30.0);
    let (lo, hi) = (1.8e6, 30e6);
    let pts = d.points.clone();
    let ref_at = |hz: f64, c: f64, k: f64| {
        -174.0 + 10.0 * 3000f64.log10() + (c - k * (hz / 1e6).log10()) + 73.0
    };
    let refs = [
        ("Typical house", 72.5, 27.7, "var(--data-neutral)"),
        ("Quiet countryside", 53.6, 28.6, "var(--line-strong)"),
    ];
    let mut ys: Vec<f64> = pts.iter().map(|p| p.db).collect();
    ys.push(ref_at(hi, 53.6, 28.6));
    let y_lo = (-60.0f64)
        .max((ys.iter().cloned().fold(f64::INFINITY, f64::min) / 6.0).floor() * 6.0 - 6.0);
    let y_hi = 60.0f64
        .min((ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max) / 6.0).ceil() * 6.0 + 6.0);
    let x = move |hz: f64| l + (hz - lo) / (hi - lo) * (W - l - r);
    let y = move |v: f64| {
        let c = v.min(y_hi).max(y_lo);
        t + (y_hi - c) / (y_hi - y_lo) * (h - t - b)
    };
    let ticks: Vec<f64> = [-48.0, -36.0, -24.0, -12.0, 0.0, 20.0, 40.0]
        .into_iter()
        .filter(|t| *t >= y_lo && *t <= y_hi)
        .collect();
    let hover = RwSignal::new(None::<(f64, f64)>);
    let segs = d.segments.clone();
    let floor_at = {
        let segs = segs.clone();
        move |hz: f64| {
            segs.iter()
                .find(|s| hz >= s.from && hz < s.to)
                .map(|s| s.floor)
        }
    };
    let ref_path = move |c: f64, k: f64| {
        (0..57)
            .map(|i| {
                let hz = lo + i as f64 / 56.0 * (hi - lo);
                format!(
                    "{}{:.1},{:.1}",
                    if i > 0 { "L" } else { "M" },
                    x(hz),
                    y(ref_at(hz, c, k))
                )
            })
            .collect::<String>()
    };
    // the labels at the right end, pushed apart so none sits on another
    let mut ends: Vec<(String, f64, bool)> = refs
        .iter()
        .map(|rf| (rf.0.to_string(), y(ref_at(hi, rf.1, rf.2)), false))
        .collect();
    if let Some(g) = segs.last() {
        ends.push(("Your floor".into(), y(g.floor), true));
    }
    ends.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    for i in 1..ends.len() {
        ends[i].1 = ends[i].1.max(ends[i - 1].1 + 14.0);
    }
    let floor_path: String = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            format!(
                "{}{:.1},{:.1}H{:.1}",
                if i > 0 { "L" } else { "M" },
                x(s.from.max(lo)),
                y(s.floor),
                x(s.to.min(hi))
            )
        })
        .collect();
    let poly: String = pts
        .iter()
        .map(|p| format!("{:.1},{:.1}", x(p.hz), y(p.db)))
        .collect::<Vec<_>>()
        .join(" ");
    let pts2 = pts.clone();
    view! {
        <div>
            <div style="overflow-x: auto"><div style="position: relative; min-width: 720px">
                <svg viewBox=format!("0 0 {W} {h}") role="img" aria-label="Noise across HF; the table below has the same numbers per band" style="width: 100%; height: auto; display: block">
                    {d.bands.iter().map(|bd| view! { <g>
                        <rect x=js(x(bd.from)) y=js(t) width=js((x(bd.to) - x(bd.from)).max(2.0)) height=js(h - t - b) fill="var(--sunken)" />
                        <text x=js((x(bd.from) + x(bd.to)) / 2.0) y=js(t - 7.0) font-size="10" text-anchor="middle" fill="var(--muted)">{bnd(&bd.band)}</text>
                    </g> }).collect_view()}
                    {ticks.into_iter().map(|tk| view! { <g><line x1=js(l) x2=js(W - r) y1=js(y(tk)) y2=js(y(tk)) stroke="var(--line)" /><text x=js(l - 6.0) y=js(y(tk) + 4.0) font-size="11" text-anchor="end" fill="var(--muted)">{s_meter(tk)}</text></g> }).collect_view()}
                    {[2, 5, 10, 15, 20, 25, 30].into_iter().map(|m| view! { <text x=js(x(m as f64 * 1e6)) y=js(h - 10.0) font-size="11" text-anchor="middle" fill="var(--muted)">{m}" MHz"</text> }).collect_view()}
                    {refs.iter().map(|rf| view! { <path d=ref_path(rf.1, rf.2) fill="none" stroke=rf.3 stroke-width="1.5" stroke-dasharray="5 4" /> }).collect_view()}
                    {ends.into_iter().map(|e| view! { <text x=js(W - r + 6.0) y=js(e.1 + 4.0) font-size="11" font-weight=if e.2 { "600" } else { "400" } fill=if e.2 { "var(--ink)" } else { "var(--ink-2)" }>{e.0}</text> }).collect_view()}
                    <polyline points=poly fill="none" stroke="color-mix(in srgb, var(--data-blue) 45%, var(--surface))" stroke-width="1" />
                    <path d=floor_path fill="none" stroke="var(--data-blue)" stroke-width="2" />
                    {move || hover.get().map(|p| view! { <g pointer-events="none"><line x1=js(x(p.0)) x2=js(x(p.0)) y1=js(t) y2=js(h - b) stroke="var(--line-strong)" /><circle cx=js(x(p.0)) cy=js(y(p.1)) r="4.5" fill="var(--data-blue)" stroke="var(--surface)" stroke-width="2" /></g> })}
                    <rect x=js(l) y=js(t) width=js(W - l - r) height=js(h - t - b) fill="transparent" on:mouseleave=move |_| hover.set(None) on:mousemove=move |e| {
                        let Some(px) = svg_x(&e) else { return };
                        let hz = lo + (px - l) / (W - l - r) * (hi - lo);
                        let mut best = &pts2[0];
                        for p in &pts2 { if (p.hz - hz).abs() < (best.hz - hz).abs() { best = p; } }
                        hover.set(Some((best.hz, best.db)));
                    } />
                </svg>
                {move || hover.get().map(|p| { let fl = floor_at(p.0); view! { <div class="ss-panel" role="tooltip" style=tip_style(x(p.0))>
                    <div class="m" style="font-weight: 700">{mhz(p.0)}" MHz"</div>
                    <div>{s_meter(p.1)}", about "{dbm(p.1)}" dBm"</div>
                    {fl.map(|f| view! { <div style="color: var(--muted)">"Floor here "{s_meter(f)}</div> })}
                </div> } })}
            </div></div>
            <div style="display: flex; gap: 18px; flex-wrap: wrap; font-size: 12px; color: var(--ink-2); margin-top: 6px">
                {legend("color-mix(in srgb, var(--data-blue) 45%, var(--surface))", "1.5", None, "Every reading (stations and broadcasters stick up)")}
                {legend("var(--data-blue)", "2", None, "Your floor, per 500 kHz")}
                {legend("var(--data-neutral)", "1.5", Some("5 4"), "Typical levels (ITU-R P.372)")}
            </div>
        </div>
    }
}

#[component]
fn BandTable(bands: Vec<BandFloor>) -> impl IntoView {
    let audio = bands.iter().any(|b| b.audio_floor.is_some());
    view! {
        <div style="overflow-x: auto"><table class="ss-table">
            <thead><tr><th>"Band"</th><th>"Noise floor"</th><th>"Estimated power"</th><th>"Typical house"</th><th>"Compared with a typical house"</th>{audio.then(|| view! { <th>"Audio floor"</th> })}</tr></thead>
            <tbody>{bands.into_iter().filter(|b| b.floor.is_some()).map(|b| {
                let f = b.floor.unwrap();
                let d = f - b.refs.residential;
                view! { <tr>
                    <td>{bnd(&b.band)}</td><td class="m">{s_meter(f)}</td><td class="m">{dbm(f)}" dBm"</td><td class="m">{s_meter(b.refs.residential)}</td>
                    <td style=format!("color: {}; font-weight: 600", diff_tone(d))>{diff_words(d)}</td>
                    {audio.then(|| view! { <td class="m">{b.audio_floor.map(adb).unwrap_or("none".into())}</td> })}
                </tr> }
            }).collect_view()}</tbody>
        </table></div>
    }
}

/// Switch one thing off, check: the hot spots of the house noise read again in about 10 seconds.
#[component]
fn QuickCard(v: Memo<NoiseView>, rig_online: Memo<bool>, on_change: Callback<()>) -> impl IntoView {
    let label = RwSignal::new(String::new());
    let live = move || v.get().scan.filter(|s| s.status == "scanning");
    let mine = move || live().filter(|s| s.kind.as_deref() == Some("quick"));
    // Noise.tsx:211 go
    let go = move || {
        let l = label.get_untracked();
        spawn_local(async move {
            match nz::quick(&l).await {
                Ok(_) => on_change.srun(()),
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let fmt_diff = |x: f64| {
        if x.round() <= 0.0 {
            "at the quiet level".to_string()
        } else {
            format!("{} dB above quiet", x.round())
        }
    };
    let verdict = |share: Option<f64>| {
        share.map(|s| {
            if s < 0.2 {
                ("Quiet", "var(--good-ink)")
            } else if s > 0.7 {
                ("Noisy", "var(--bad-ink)")
            } else {
                ("Partly quieter", "var(--warn-ink)")
            }
        })
    };
    // the section is rebuilt when what it shows changes, not on every poll: a name being typed in it keeps its focus
    let shown = Memo::new(move |_| {
        let q = v.get().quick?;
        let vv = v.get();
        let (quiet, loud) = match &q.references {
            Some(r) => (
                vv.scans.iter().find(|x| x.id == r.quiet).cloned(),
                vv.scans.iter().find(|x| x.id == r.loud).cloned(),
            ),
            None => (None, None),
        };
        Some((q, quiet, loud))
    });
    move || {
        let (q, quiet, loud) = shown.get()?;
        let have = q.references.is_some() && !q.spots.is_empty();
        Some(view! {
            <section class="ss-panel" aria-label="Quick check" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 12px">
                <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                    <h2 style="margin: 0">"Quick check"</h2>
                    <span style="font-size: 13px; color: var(--muted)">"about 10 seconds"</span>
                </div>
                {if !have { view! { <p style="margin: 0; color: var(--muted)">"It needs two full scans to compare: one with the noise and one without it (with the breakers off, say). Then it reads just the frequencies where they differ most."</p> }.into_any() } else { view! {
                    <p style="margin: 0; font-size: 13px; color: var(--ink-2)">{format!("Reads the {} frequencies where the scan of {} was loudest above the quiet scan of {} ({} MHz), three times each. Switch one thing off or on, name it, and check. WSJT-X transmit is held during the check.", q.spots.len(), loud.as_ref().map(|x| when(&x.started)).unwrap_or("?".into()), quiet.as_ref().map(|x| when(&x.started)).unwrap_or("?".into()), q.spots.iter().map(|x| mhz(x.hz)).collect::<Vec<_>>().join(", "))}</p>
                    <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                        <input aria-label="What you switched" placeholder="What you switched (breaker 7 off, purifier on)" prop:value=move || label.get() on:input=move |e| label.set(value_of(&e)) on:keydown=move |e: web_sys::KeyboardEvent| { if e.key() == "Enter" && live().is_none() && rig_online.get_untracked() { go(); } } style="flex: 1 1 260px; height: 32px" />
                        <button class="ss-btn ss-btn-primary" type="button" disabled=move || live().is_some() || !rig_online.get() title=move || if live().is_some() { "A scan is running" } else if rig_online.get() { "Reads the hot spots, receive only, then puts the radio back" } else { "The radio is not reachable" } on:click=move |_| go()>{move || match mine() { Some(m) => format!("Checking {} of {}", m.done, m.total), None => "Check now".into() }}</button>
                    </div>
                    {(!q.checks.is_empty()).then(|| view! { <div style="overflow-x: auto"><table class="ss-table">
                        <thead><tr><th>"When"</th><th>"What you switched"</th><th>"Result"</th><th>"Noise at the hot spots"</th><th>"Share of the house noise"</th></tr></thead>
                        <tbody>{q.checks.iter().map(|c| {
                            let vd = if c.status == "done" { verdict(c.share) } else { None };
                            view! { <tr>
                                <td class="m">{intl(js_sys::Date::parse(&c.started), "", r#"{"hour":"numeric","minute":"2-digit","second":"2-digit"}"#)}</td>
                                <td>{c.label.clone().unwrap_or("none given".into())}</td>
                                <td style=format!("font-weight: 600; color: {}", vd.map(|x| x.1).unwrap_or(""))>{match vd { Some(x) => x.0.to_string(), None => if c.status == "scanning" { "Checking".into() } else if c.status == "error" { format!("Failed: {}", c.error.clone().unwrap_or_default()) } else { "Stopped".into() } }}</td>
                                <td class="m">{c.above.map(fmt_diff).unwrap_or("none".into())}</td>
                                <td class="m">{c.share.map(|s| format!("{}%", (s * 100.0).round())).unwrap_or("none".into())}</td>
                            </tr> }
                        }).collect_view()}</tbody>
                    </table></div> })}
                }.into_any() }}
            </section>
        })
    }
}

#[component]
fn Progress(s: ScanState) -> impl IntoView {
    let left = (((s.total - s.done) as f64 * STEP_S) / 60.0)
        .round()
        .max(0.0);
    let txt = match &s.tx {
        serde_json::Value::String(t) if t == "unknown" => view! { "The radio does not say whether it is transmitting, so the scan waits and does not retune." }.into_any(),
        serde_json::Value::String(_) => view! { "The radio is transmitting: the scan waits and does not retune." }.into_any(),
        _ => view! { "At "<span class="m">{s.hz.map(mhz).unwrap_or("...".into())}</span>" MHz"{s.db.map(|d| format!(", {}", s_meter(d))).unwrap_or_default()}". "{s.done}" of "{s.total}" steps, about "{left}" min left." }.into_any(),
    };
    view! {
        <div style="display: flex; flex-direction: column; gap: 6px">
            <div style="height: 6px; background: var(--line); border-radius: 3px; overflow: hidden"><div style=format!("width: {}%; height: 100%; background: var(--data-blue)", s.done as f64 / (s.total.max(1) as f64) * 100.0)></div></div>
            <div style="font-size: 13px; color: var(--ink-2)">
                {txt}
                {s.before.as_ref().map(|b| format!(" Afterwards the radio goes back to {} MHz {}.", mhz(b.freq), b.mode.clone().unwrap_or_default()))}
            </div>
        </div>
    }
}

#[component]
fn ScanCard(v: Memo<NoiseView>, rig_online: Memo<bool>, on_change: Callback<()>) -> impl IntoView {
    let live = Memo::new(move |_| {
        v.get()
            .scan
            .filter(|s| s.status == "scanning" && s.kind.as_deref() != Some("quick"))
    });
    let (pick, set_pick) = query_state("scan", "");
    let scans = Memo::new(move |_| v.get().scans);
    let shown = Memo::new(move |_| {
        pick.get()
            .parse::<i64>()
            .ok()
            .filter(|x| *x != 0)
            .or_else(|| live.get().map(|l| l.id))
            .or_else(|| v.get().scans.iter().find(|s| s.done > 0).map(|s| s.id))
            .unwrap_or(0)
    });
    let d = RwSignal::new(None::<ScanDetail>);
    let err = RwSignal::new(String::new());
    let seqn = Rc::new(std::cell::Cell::new(0u32));
    let last = Rc::new(std::cell::Cell::new(now_ms()));
    let load = {
        let (seqn, last) = (seqn.clone(), last.clone());
        move || {
            last.set(now_ms());
            let id = shown.get_untracked();
            let g = seqn.get();
            let seqn = seqn.clone();
            if id == 0 {
                d.set(None);
                return;
            }
            spawn_local(async move {
                let r = nz::scan(id).await;
                if seqn.get() != g {
                    return;
                }
                match r {
                    Ok(x) => {
                        d.sset(Some(x));
                        err.sset(String::new());
                    }
                    Err(e) => err.sset(e.message),
                }
            });
        }
    };
    {
        let (seqn, load) = (seqn.clone(), load.clone());
        Effect::new(move |_| {
            shown.get();
            live.get().map(|l| (l.id, l.status));
            seqn.set(seqn.get() + 1);
            load();
        });
    }
    {
        let last = last.clone();
        every(500, move || {
            if live
                .get_untracked()
                .map_or(false, |l| l.id == shown.get_untracked())
                && now_ms() - last.get() >= 3000.0
            {
                load();
            }
        });
    }
    // Noise.tsx:261 start
    let start = move || {
        let mins = ((v.get_untracked().steps * STEP_S) / 60.0).round();
        spawn_local(async move {
            if !confirm(ask_body("Scan all of HF?", &format!("The radio leaves your frequency for about {mins} minutes and steps from 1.8 to 30 MHz. It only listens. WSJT-X transmit is stopped and held until the scan ends, so you click again afterwards. The tuner is in bypass, and the preamp and attenuator are off, during the scan. All of them are put back after it, with the frequency and mode."), "Scan", false)).await { return; }
            match nz::start().await {
                Ok(_) => {
                    set_pick.srun(String::new());
                    on_change.srun(());
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let stop = move || {
        spawn_local(async move {
            match nz::stop().await {
                Ok(_) => on_change.srun(()),
                Err(e) => say(e.message, Tone::Bad),
            }
        })
    };
    view! {
        <section class="ss-panel" aria-label="Scan" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 14px">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <h2 style="margin: 0">"Across HF"</h2>
                {move || d.get().map(|dd| { let s = dd.scan; view! { <span style="font-size: 13px; color: var(--muted)">{if live.get().map_or(false, |l| l.id == s.id) { "Scanning now".to_string() } else { format!("Scan of {}", when(&s.started)) }}</span> } })}
                <div style="flex: 1"></div>
                {move || (scans.get().len() > 1).then(|| view! { <select aria-label="Show an earlier scan" on:change=move |e| set_pick.run(value_of(&e)) style="height: 30px">
                    {scans.get().iter().map(|x| { let id = x.id; view! { <option value=id.to_string() selected=move || shown.get() == id>{format!("{}{}{}", when(&x.started), x.label.as_deref().filter(|l| !l.is_empty()).map(|l| format!(", {l}")).unwrap_or_default(), if x.status == "stopped" { " (stopped)" } else if x.status == "error" { " (failed)" } else { "" })}</option> } }).collect_view()}
                </select> })}
                {move || if live.get().is_some() { view! { <button class="ss-btn ss-btn-primary" type="button" on:click=move |_| stop()>"Stop the scan"</button> }.into_any() }
                    else { view! { <button class="ss-btn ss-btn-primary" type="button" disabled=move || !rig_online.get() title=move || if rig_online.get() { "Steps the radio across 1.8 to 30 MHz, receive only, then puts it back" } else { "The radio is not reachable" } on:click=move |_| start()>"Scan HF"</button> }.into_any() }}
            </div>
            {move || live.get().map(|l| view! { <Progress s=l /> })}
            {move || (!err.get().is_empty()).then(|| view! { <Failed error=err.get() /> })}
            {move || (shown.get() == 0 && live.get().is_none()).then(|| view! { <p style="margin: 0; color: var(--muted)">"No scans yet. Scan HF steps the radio from 1.8 to 30 MHz, listening only, and shows how loud the noise is on every band."</p> })}
            {move || d.get().filter(|x| x.points.len() > 1).map(|x| view! { <ScanChart d=x /> })}
            {move || d.get().map(|x| view! { <AudioScanChart d=x /> })}
            {move || d.get().filter(|x| !x.bands.is_empty()).map(|x| view! { <BandTable bands=x.bands /> })}
            {move || d.get().map(|dd| {
                let s = dd.scan;
                let is_live = live.get().map_or(false, |l| l.id == s.id);
                let sid = s.id; let sstart = s.started.clone();
                view! { <p style="margin: 0; font-size: 12px; color: var(--muted)">
                    {format!("{} of {} steps, PKTUSB at {} Hz, {}preamp and attenuator off{}{}.", s.done, s.total, js(s.passband), if s.bypassed == Some(true) { "tuner in bypass, " } else { "" }, s.preamp_before.filter(|p| *p != 0.0).map(|p| format!(" (the preamp was on at {} dB and was put back)", js(p))).unwrap_or_default(), if s.nb.as_deref() == Some("1") { ", noise blanker on" } else { "" })}
                    {(s.bypassed != Some(true)).then(|| view! { <strong style="color: var(--ink-2); font-weight: 600">{if s.bypassed == Some(false) { " The tuner could not be put in bypass," } else { " The tuner was not in bypass for this scan," }}" so bands other than the one it was tuned for may read wrong. "</strong> })}
                    {s.error.as_deref().filter(|e| !e.is_empty()).map(|e| format!(" Stopped: {e}.")).unwrap_or_default()}
                    {s.restore.as_ref().filter(|r| !r.ok).map(|r| format!(" Putting the radio back: {}.", r.warnings.join("; "))).unwrap_or_default()}
                    " "
                    {(!is_live).then(|| view! { <button class="ss-btn" type="button" style="height: 24px; font-size: 12px; padding: 0 8px; margin-left: 6px" on:click=move |_| { let st = sstart.clone(); spawn_local(async move { if confirm(ask_body("Delete this scan?", &format!("The scan of {} will be forgotten.", when(&st)), "Delete", true)).await { match nz::remove(sid).await { Ok(_) => { set_pick.srun(String::new()); on_change.srun(()); } Err(e) => say(e.message, Tone::Bad) } } }); }>"Delete"</button> })}
                </p> }
            })}
        </section>
    }
}

/// The log for one band over the days shown: one dot per reading, the typical house level dashed.
#[component]
fn LogChart(series: Vec<LogPoint>, ref_db: f64) -> impl IntoView {
    let (h, l, r, t, b) = (200.0, 52.0, 110.0, 12.0, 30.0);
    let hover = RwSignal::new(None::<usize>);
    let pts: Vec<LogPoint> = series
        .into_iter()
        .filter(|p| p.preamp.map_or(true, |x| x == 0.0) && p.att.map_or(true, |x| x == 0.0))
        .collect();
    if pts.len() < 2 {
        return ().into_any();
    }
    let (t0, t1) = (pts[0].at, pts[pts.len() - 1].at);
    let mut ys: Vec<f64> = pts.iter().map(|p| p.db).collect();
    ys.push(ref_db);
    let y_lo = (ys.iter().cloned().fold(f64::INFINITY, f64::min) / 6.0).floor() * 6.0 - 6.0;
    let y_hi = (ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max) / 6.0).ceil() * 6.0 + 6.0;
    let x = move |tt: f64| l + (tt - t0) / (t1 - t0).max(1.0) * (W - l - r);
    let y = move |v: f64| t + (y_hi - v) / (y_hi - y_lo) * (h - t - b);
    let ticks: Vec<f64> = [-48.0, -36.0, -24.0, -12.0, 0.0, 20.0, 40.0]
        .into_iter()
        .filter(|t| *t >= y_lo && *t <= y_hi)
        .collect();
    let changes: Vec<&LogPoint> = pts
        .iter()
        .enumerate()
        .filter(|(i, p)| *i > 0 && p.setup != pts[i - 1].setup)
        .map(|(_, p)| p)
        .collect();
    let long = t1 - t0 > 2.0 * 86_400_000.0;
    let days: Vec<f64> = (0..8).map(|i| t0 + i as f64 / 7.0 * (t1 - t0)).collect();
    let pts2 = pts.clone();
    let pts3 = pts.clone();
    view! {
        <div style="overflow-x: auto"><div style="position: relative; min-width: 720px">
            <svg viewBox=format!("0 0 {W} {h}") role="img" aria-label="Noise readings over time on this band" style="width: 100%; height: auto; display: block">
                {ticks.into_iter().map(|tk| view! { <g><line x1=js(l) x2=js(W - r) y1=js(y(tk)) y2=js(y(tk)) stroke="var(--line)" /><text x=js(l - 6.0) y=js(y(tk) + 4.0) font-size="11" text-anchor="end" fill="var(--muted)">{s_meter(tk)}</text></g> }).collect_view()}
                {days.into_iter().map(|tt| view! { <text x=js(x(tt)) y=js(h - 10.0) font-size="11" text-anchor="middle" fill="var(--muted)">{intl(tt, "", if long { r#"{"month":"short","day":"numeric"}"# } else { r#"{"hour":"numeric","minute":"2-digit"}"# })}</text> }).collect_view()}
                <line x1=js(l) x2=js(W - r) y1=js(y(ref_db)) y2=js(y(ref_db)) stroke="var(--data-neutral)" stroke-width="1.5" stroke-dasharray="5 4" />
                <text x=js(W - r + 6.0) y=js(y(ref_db) + 4.0) font-size="11" fill="var(--ink-2)">"Typical house"</text>
                {changes.into_iter().map(|p| view! { <g><line x1=js(x(p.at)) x2=js(x(p.at)) y1=js(t) y2=js(h - b) stroke="var(--data-orange)" stroke-dasharray="3 3" /><text x=js(x(p.at) + 4.0) y=js(t + 10.0) font-size="10" fill="var(--warn-ink)">{p.setup.clone().unwrap_or_default()}</text></g> }).collect_view()}
                {pts2.iter().enumerate().map(|(i, p)| { let (cx, cy) = (x(p.at), y(p.db)); view! { <circle cx=js(cx) cy=js(cy) r=move || if hover.get() == Some(i) { "4.5" } else { "2.5" } fill="var(--data-blue)" stroke=move || if hover.get() == Some(i) { "var(--surface)" } else { "none" } stroke-width="2" /> } }).collect_view()}
                <rect x=js(l) y=js(t) width=js(W - l - r) height=js(h - t - b) fill="transparent" on:mouseleave=move |_| hover.set(None) on:mousemove=move |e| {
                    let Some(px) = svg_x(&e) else { return };
                    let tt = t0 + (px - l) / (W - l - r) * (t1 - t0);
                    let mut best = 0;
                    for (i, p) in pts3.iter().enumerate() { if (p.at - tt).abs() < (pts3[best].at - tt).abs() { best = i; } }
                    hover.set(Some(best));
                } />
            </svg>
            {move || hover.get().map(|i| { let p = pts[i].clone(); view! { <div class="ss-panel" role="tooltip" style=tip_style(x(p.at))>
                <div style="font-weight: 700">{intl(p.at, "", r#"{"weekday":"short","hour":"numeric","minute":"2-digit"}"#)}</div>
                <div>{s_meter(p.db)}", about "{dbm(p.db)}" dBm"</div>
                {p.setup.clone().filter(|s| !s.is_empty()).map(|s| view! { <div style="color: var(--muted)">{s}</div> })}
            </div> } })}
        </div></div>
    }.into_any()
}

#[component]
fn LogCard(v: Memo<NoiseView>, pick: Signal<String>, set_pick: Callback<String>) -> impl IntoView {
    view! { {move || {
    let l = v.get().log;
    let p = pick.get();
    let sel = l.bands.iter().find(|b| b.band == p).cloned();
    view! {
    <section class="ss-panel" aria-label="While you operate" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 14px">
        <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
            <h2 style="margin: 0">"While you operate"</h2>
            <span style="font-size: 13px; color: var(--muted)">{format!("last {} days, {} reading{}", l.days, l.count, if l.count == 1 { "" } else { "s" })}</span>
        </div>
        <p style="margin: 0; font-size: 13px; color: var(--ink-2)">"Once a minute while WSJT-X runs FT8 or FT4, the S-meter and the receive audio are read in the last second of a period, after the signals stop. Nothing is retuned."{if l.skipped != 0 { format!(" {} reading{} with the preamp or attenuator on are left out.", l.skipped, if l.skipped == 1 { "" } else { "s" }) } else { String::new() }}</p>
        {if l.bands.is_empty() { view! { <p style="margin: 0; color: var(--muted)">"No readings yet. They start the next time WSJT-X runs FT8 or FT4 with the radio in PKTUSB at 3 kHz."</p> }.into_any() } else { view! {
            <div style="overflow-x: auto"><table class="ss-table">
                <thead><tr><th>"Band"</th><th>"Noise floor"</th><th>"Compared with a typical house"</th><th>"Audio"</th><th>"By antenna setup"</th><th>"Readings"</th></tr></thead>
                <tbody>{l.bands.iter().map(|b| {
                    let m = b.median.unwrap_or(0.0);
                    let d = m - b.refs.residential;
                    let (b1, b2) = (b.band.clone(), b.band.clone());
                    view! { <tr class="click" tabindex="0" on:keydown=move |e: web_sys::KeyboardEvent| { if e.key() == "Enter" { set_pick.run(b1.clone()); } } style=if b.band == p { "background: var(--sunken)" } else { "" } on:click=move |_| set_pick.run(b2.clone())>
                        <td>{bnd(&b.band)}</td><td class="m">{s_meter(m)}" "<span style="color: var(--muted)">{format!("({} dBm)", dbm(m))}</span></td>
                        <td style=format!("color: {}; font-weight: 600", diff_tone(d))>{diff_words(d)}</td>
                        <td class="m">{b.audio.map(adb).unwrap_or("none".into())}</td>
                        <td style="font-size: 12px">{b.setups.iter().map(|s| view! { <div>{s.name.clone()}": "<span class="m">{s.median.map(s_meter).unwrap_or("none".into())}</span>" "<span style="color: var(--muted)">{format!("({})", s.n)}</span></div> }).collect_view()}</td>
                        <td class="m">{b.n}</td>
                    </tr> }
                }).collect_view()}</tbody>
            </table></div>
            {sel.and_then(|s| l.series.clone().map(|series| view! { <div style="font-size: 13px; font-weight: 600">{bnd(&s.band)}" over time"</div><LogChart series=series ref_db=s.refs.residential /> }))}
        }.into_any() }}
    </section> } }} }
}

#[component]
pub fn Noise() -> impl IntoView {
    let rig = use_rig_state("active");
    let (pick, set_pick) = query_state("band", "");
    let v = RwSignal::new(None::<NoiseView>);
    let err = RwSignal::new(String::new());
    let tick = RwSignal::new(0u32);
    let vm = Memo::new(move |_| v.get().unwrap_or_default());
    // the page below is rebuilt only when it goes from loading to loaded (or to failed), never on a poll
    let loaded = Memo::new(move |_| v.get().is_some());
    let failed = Memo::new(move |_| {
        if loaded.get() {
            String::new()
        } else {
            err.get()
        }
    });
    let live = Memo::new(move |_| {
        v.get()
            .and_then(|x| x.scan)
            .map_or(false, |s| s.status == "scanning")
    });
    let busiest = Memo::new(move |_| {
        let mut b = v.get().map(|x| x.log.bands).unwrap_or_default();
        b.sort_by(|a, c| c.n.cmp(&a.n));
        b.first().map(|x| x.band.clone()).unwrap_or_default()
    });
    let band_shown = Memo::new(move |_| {
        let p = pick.get();
        if p.is_empty() { busiest.get() } else { p }
    });
    let last = std::rc::Rc::new(std::cell::Cell::new(now_ms()));
    let seqn = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let load = {
        let (last, seqn) = (last.clone(), seqn.clone());
        move || {
            last.set(now_ms());
            let b = band_shown.get_untracked();
            let g = seqn.get();
            let seqn = seqn.clone();
            spawn_local(async move {
                let r = nz::get_view(&b, 7).await;
                if seqn.get() != g {
                    return;
                }
                match r {
                    Ok(x) => {
                        // only what changed is written: an equal value still wakes everything reading the signal
                        if v.try_get_untracked().flatten().as_ref() != Some(&x) {
                            v.sset(Some(x));
                        }
                        if err.try_get_untracked().is_some_and(|e| !e.is_empty()) {
                            err.sset(String::new());
                        }
                    }
                    Err(e) => {
                        if err.try_get_untracked().as_deref() != Some(e.message.as_str()) {
                            err.sset(e.message);
                        }
                    }
                }
            });
        }
    };
    {
        let (seqn, load) = (seqn.clone(), load.clone());
        Effect::new(move |_| {
            band_shown.get();
            live.get();
            tick.get();
            seqn.set(seqn.get() + 1);
            load();
        });
    }
    every(500, move || {
        if now_ms() - last.get()
            >= if live.get_untracked() {
                2000.0
            } else {
                30_000.0
            }
        {
            load();
        }
    });
    let rig_online = Memo::new(move |_| rig.get().map_or(false, |r| r.status == "online"));
    let on_change = Callback::new(move |_| tick.update(|t| *t += 1));
    let freq = Signal::derive(move || {
        rig.get()
            .filter(|r| r.status == "online")
            .and_then(|r| r.freq)
    });
    view! {
        <div style="display: flex; flex-direction: column; gap: 18px">
            <PageHeader title="Noise" sub="How loud your bands are with nobody on them" />
            <p style="margin: 0; font-size: 13px; color: var(--muted); max-width: 820px">"Levels come from the radio's S-meter, taking S9 as -73 dBm and 6 dB per S-unit, so the dBm figures are estimates. Comparing bands, hours and antenna setups with each other is the reliable part. Typical levels are the ITU-R P.372 medians for a residential area and for quiet countryside, in the same 3 kHz filter."</p>
            <p style="margin: 0; font-size: 13px; color: var(--muted); max-width: 820px">"The receive audio is a second meter, in dB of the audio's full scale. It moves in tenths of a dB and keeps going where the S-meter shows S0, but the radio's AGC (which cannot be switched off over CAT) holds it back once the noise is loud, where the S-meter is the better guide. Compare audio readings only with each other, at the same RF gain."</p>
            {move || if loaded.get() { view! {
                <ListenCard freq=freq />
                <QuickCard v=vm rig_online=rig_online on_change=on_change />
                <ScanCard v=vm rig_online=rig_online on_change=on_change />
                <LogCard v=vm pick=Signal::from(band_shown) set_pick=set_pick />
            }.into_any() } else if !failed.get().is_empty() { view! { <div class="ss-panel"><Failed error=failed.get() retry=Callback::new(move |_| tick.update(|t| *t += 1)) /></div> }.into_any() } else { view! { <div class="ss-panel"><Loading /></div> }.into_any() }}
        </div>
    }
}
