//! NanoVNA on the Antennas page: the analyser on the shack PC driven from here (calibrate, measure, live SWR), each scan's
//! numbers and curves, and what changed against the baseline and the previous scan from the same place
//! (web/src/components/VnaPanel.tsx). Nothing here transmits: the NanoVNA measures only, and every action that talks to
//! the analyser (calibrate, measure, live) runs on a click.
use crate::{
    api::{
        self,
        rigs::Antenna,
        vna::{self, *},
    },
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use send_wrapper::SendWrapper;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wasm_bindgen::{JsCast, closure::Closure};

const BLUE: &str = "var(--data-blue)";
const ORANGE: &str = "var(--data-orange)";
const GREEN: &str = "var(--data-teal)";
const GRID: &str = "var(--line)";
const MUTED: &str = "var(--muted)";
const PLACES: [&str; 6] = [
    "shack",
    "junction",
    "feedpoint",
    "arrestor",
    "ground block",
    "bench",
];
const FLD: &str = "display: flex; flex-direction: column; gap: 4px";
const SOFT: &str = "padding: 12px 14px; display: flex; flex-direction: column; gap: 10px";

/// (colour, label, dash)
fn role(r: &str) -> (&'static str, &'static str, Option<&'static str>) {
    match r {
        "baseline" => (ORANGE, "Baseline", Some("5 4")),
        "previous" => (GREEN, "Previous", Some("2 3")),
        _ => (BLUE, "This scan", None),
    }
}
fn level(l: &str) -> (&'static str, &'static str) {
    match l {
        "watch" => ("ss-tag ss-warn", "Watch"),
        "changed" => ("ss-tag ss-bad", "Changed"),
        _ => ("ss-tag ss-good", "OK"),
    }
}
fn fmt_swr(s: f64) -> String {
    if s < 10.0 {
        format!("{s:.2}")
    } else if s < 100.0 {
        format!("{s:.0}")
    } else {
        ">99".into()
    }
}
fn fmt_mhz(m: f64) -> String {
    format!("{m:.3}")
        .parse::<f64>()
        .map(|x| x.to_string())
        .unwrap_or_default()
}
fn when(iso: &str) -> String {
    intl(
        js_sys::Date::parse(iso),
        "en-US",
        r#"{"month":"short","day":"numeric","year":"numeric","hour":"numeric","minute":"2-digit"}"#,
    )
}
fn ago(days: f64) -> String {
    if days < 1.0 / 24.0 {
        "just now".into()
    } else if days < 1.0 {
        format!("{} h ago", (days * 24.0).round())
    } else {
        format!("{} days ago", days.round())
    }
}
fn z_text(z: &Option<Z>) -> String {
    match z {
        Some(z) => format!(
            "{:.1} {} j{:.1} Ω",
            z.r,
            if z.x >= 0.0 { "+" } else { "-" },
            z.x.abs()
        ),
        None => String::new(),
    }
}
/// An SWR range; past 20 the top is just "20+" (that far out, small errors swing it to infinity).
fn range_swr(r: (f64, f64)) -> String {
    if r.0 >= 20.0 {
        "over 20".into()
    } else {
        format!(
            "{} to {}",
            fmt_swr(r.0),
            if r.1 >= 20.0 {
                "20+".to_string()
            } else {
                fmt_swr(r.1)
            }
        )
    }
}
fn js(x: f64) -> String {
    format!("{x}")
}

/// The width of a box, kept up to date (at least `min`).
fn use_width(min: f64) -> (NodeRef<leptos::html::Div>, RwSignal<f64>) {
    let node = NodeRef::<leptos::html::Div>::new();
    let w = RwSignal::new(600.0);
    let keep: StoredValue<Option<SendWrapper<(web_sys::ResizeObserver, Closure<dyn Fn()>)>>> =
        StoredValue::new(None);
    Effect::new(move |_| {
        if let Some(el) = node.get() {
            if keep.with_value(|k| k.is_some()) {
                return;
            }
            let e: web_sys::Element = el.clone().unchecked_into();
            let e2 = e.clone();
            let cb = Closure::<dyn Fn()>::new(move || w.set(min.max(e2.client_width() as f64)));
            if let Ok(ro) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
                ro.observe(&e);
                keep.set_value(Some(SendWrapper::new((ro, cb))));
            }
        }
    });
    on_cleanup(move || {
        let _ = keep.try_with_value(|k| {
            if let Some(k) = k {
                k.0.disconnect();
            }
        });
    });
    (node, w)
}

// ---- charts ----

const SWR_TICKS: [f64; 9] = [1.0, 1.5, 2.0, 3.0, 5.0, 10.0, 20.0, 50.0, 100.0];
fn swr_top(curves: &[Vec<f64>]) -> f64 {
    let worst = curves.iter().flatten().fold(3.0f64, |m, v| m.max(*v));
    [3.0, 5.0, 10.0, 20.0, 50.0, 100.0]
        .into_iter()
        .find(|t| worst <= 0.98 * t)
        .unwrap_or(100.0)
}
#[derive(Clone, Debug)]
pub struct Curve {
    pub f: Vec<f64>,
    pub swr: Vec<f64>,
    pub role: String,
}
fn curve(f: &[f64], swr: &[f64], role: &str) -> Curve {
    Curve {
        f: f.to_vec(),
        swr: swr.to_vec(),
        role: role.into(),
    }
}
fn overlay(an: &Analysis, name: &str) -> Vec<Curve> {
    an.overlays
        .iter()
        .filter(|o| o.name == name)
        .map(|o| curve(&o.f, &o.swr, &o.role))
        .collect()
}

#[component]
fn SwrPlot(
    curves: Vec<Curve>,
    lo: f64,
    hi: f64,
    #[prop(optional)] bands: Vec<(String, f64, f64)>,
    #[prop(optional)] markers: Vec<f64>,
    #[prop(default = 190.0)] height: f64,
    #[prop(optional, into)] title: String,
) -> impl IntoView {
    let (bx, w) = use_width(280.0);
    let curves = StoredValue::new(curves);
    let bands = StoredValue::new(bands);
    let markers = StoredValue::new(markers);
    view! {
        <div node_ref=bx style="display: flex; flex-direction: column; gap: 2px">
            {(!title.is_empty()).then(|| view! { <div style="font-size: 12px; font-weight: 600">{title}</div> })}
            {move || {
                let w = w.get();
                let curves = curves.get_value();
                let (x0, x1, y0, y1) = (38.0, w - 8.0, 18.0, height - 22.0);
                let inr: Vec<Vec<f64>> = curves.iter().map(|c| c.swr.iter().enumerate().filter(|(i, _)| c.f[*i] >= lo && c.f[*i] <= hi).map(|(_, s)| *s).collect()).collect();
                let top = swr_top(&inr);
                let x = move |f: f64| x0 + ((f - lo) / (if hi - lo == 0.0 { 1.0 } else { hi - lo })) * (x1 - x0);
                let y = move |s: f64| y1 - (s.max(1.0).min(top * 1.4).ln() / top.ln()) * (y1 - y0);
                let span = hi - lo;
                let dec = if span >= 10.0 { 0 } else if span >= 1.0 { 1 } else if span >= 0.1 { 2 } else { 3 };
                let nt = if w < 460.0 { 3 } else { 6 };
                // axis labels at least 13 px apart, always keeping 1 and 2
                let mut yt: Vec<f64> = vec![];
                for t in SWR_TICKS.into_iter().filter(|t| *t <= top) {
                    if t == 2.0 || yt.iter().all(|u| (y(*u) - y(t)).abs() >= 13.0) {
                        if t == 2.0 {
                            if let Some(k) = yt.iter().position(|u| (y(*u) - y(2.0)).abs() < 13.0 && *u != 1.0) {
                                yt.remove(k);
                            }
                        }
                        yt.push(t);
                    }
                }
                let ticks: Vec<f64> = (0..nt).map(|i| lo + (span * i as f64) / (nt as f64 - 1.0)).collect();
                let mut best: Option<(f64, f64)> = None;
                if let Some(n) = curves.iter().find(|c| c.role == "now") {
                    for (i, f) in n.f.iter().enumerate() {
                        if *f >= lo && *f <= hi && best.map_or(true, |b| n.swr[i] < b.1) {
                            best = Some((*f, n.swr[i]));
                        }
                    }
                }
                let label = format!("SWR from {} to {} MHz{}.", fmt_mhz(lo), fmt_mhz(hi), best.map(|b| format!(", best {} at {} MHz", fmt_swr(b.1), fmt_mhz(b.0))).unwrap_or_default());
                let mut end = -1e9f64;
                let band_views = bands.get_value().into_iter().filter(|b| b.2 >= lo && b.1 <= hi).map(|(name, blo, bhi)| {
                    let cx = (x(lo.max(blo)) + x(hi.min(bhi))) / 2.0;
                    let half = name.chars().count() as f64 * 3.2;
                    let show = cx - half > end + 4.0;
                    if show {
                        end = cx + half;
                    }
                    view! { <g>
                        <rect x=js(x(lo.max(blo))) y=js(y0) width=js((x(hi.min(bhi)) - x(lo.max(blo))).max(1.0)) height=js(y1 - y0) fill="var(--sunken)" />
                        {show.then(|| view! { <text x=js(cx) y=js(y0 - 5.0) text-anchor="middle" font-size="10.5" fill=MUTED>{name.clone()}</text> })}
                    </g> }
                }).collect_view();
                let grid_d = SWR_TICKS.into_iter().filter(|t| *t <= top).map(|t| format!("M{} {:.1}H{}", x0, y(t), x1)).collect::<Vec<_>>().join(" ");
                let mk = markers.get_value().into_iter().filter(|m| *m >= lo && *m <= hi).map(|m| view! { <path d=format!("M{:.1} {}V{}", x(m), y0, y1) stroke="var(--line-strong)" stroke-dasharray="3 3" /> }).collect_view();
                let curve_views = curves.iter().rev().map(|c| {
                    let d = c.f.iter().enumerate().filter(|(_, f)| **f >= lo && **f <= hi).enumerate().map(|(i, (j, f))| format!("{}{:.1} {:.1}", if i > 0 { "L" } else { "M" }, x(*f), y(c.swr[j]))).collect::<Vec<_>>().join(" ");
                    let (col, _, dash) = role(&c.role);
                    view! { <path d=d fill="none" stroke=col stroke-width=if c.role == "now" { "2" } else { "1.5" } stroke-dasharray=dash /> }
                }).collect_view();
                let best_v = best.map(|b| {
                    let right = x(b.0) > w - 110.0;
                    view! { <circle cx=js(x(b.0)) cy=js(y(b.1)) r="3.5" fill=BLUE />
                        <text x=js(if right { x(b.0) - 6.0 } else { x(b.0) + 6.0 }) y=js((y0 + 10.0).max(y(b.1) - 6.0)) text-anchor=if right { "end" } else { "start" } font-size="11" fill="var(--info-ink)" font-family="ui-monospace,monospace">{fmt_swr(b.1)}" @ "{fmt_mhz(b.0)}</text> }
                });
                view! {
                    <svg viewBox=format!("0 0 {w} {height}") role="img" aria-label=label style=format!("width: 100%; height: {height}px; display: block")>
                        {band_views}
                        <g stroke=GRID stroke-width="1"><path d=grid_d /></g>
                        <path d=format!("M{} {:.1}H{}", x0, y(2.0), x1) stroke="var(--line-strong)" stroke-width="1" />
                        {mk}
                        <g font-size="10.5" fill=MUTED font-family="ui-monospace,monospace">
                            {yt.iter().map(|t| view! { <text x="4" y=js(y(*t) + 4.0)>{js(*t)}</text> }).collect_view()}
                            {ticks.iter().enumerate().map(|(i, f)| view! { <text x=js(x(*f)) y=js(height - 6.0) text-anchor=if i == 0 { "start" } else if i == ticks.len() - 1 { "end" } else { "middle" }>{format!("{:.*}", dec, f)}</text> }).collect_view()}
                        </g>
                        {curve_views}
                        {best_v}
                    </svg>
                }
            }}
        </div>
    }
}

fn gamma_of(z: &Z, z0: f64) -> (f64, f64) {
    let (ar, br) = (z.r - z0, z.r + z0);
    let den = br * br + z.x * z.x;
    ((ar * br + z.x * z.x) / den, (z.x * br - ar * z.x) / den)
}

#[component]
fn Smith(curves: Vec<(String, Vec<(f64, f64)>)>, dots: Vec<(String, (f64, f64))>) -> impl IntoView {
    let (s, c) = (260.0f64, 130.0f64);
    let r = s / 2.0 - 14.0;
    let xx = move |re: f64| c + re * r;
    let yy = move |im: f64| c - im * r;
    let rs = [0.2, 0.5, 1.0, 2.0, 5.0];
    view! {
        <svg viewBox=format!("0 0 {s} {s}") role="img" aria-label="Impedance on a Smith chart" style="width: 100%; max-width: 300px; display: block">
            <defs><clipPath id="smith-clip"><circle cx=js(c) cy=js(c) r=js(r) /></clipPath></defs>
            <g fill="none" stroke=GRID>
                {rs.iter().map(|q| view! { <circle cx=js(xx(q / (1.0 + q))) cy=js(c) r=js(r / (1.0 + q)) /> }).collect_view()}
                <g clip-path="url(#smith-clip)">{rs.iter().flat_map(|q| [1.0, -1.0].map(|sg| view! { <circle cx=js(xx(1.0)) cy=js(yy(sg / q)) r=js(r / q) /> })).collect_view()}</g>
                <path d=format!("M{} {}H{}", xx(-1.0), c, xx(1.0)) />
            </g>
            <circle cx=js(c) cy=js(c) r=js(r) fill="none" stroke="var(--line-strong)" />
            <circle cx=js(c) cy=js(c) r=js(r / 3.0) fill="none" stroke="var(--line-strong)" stroke-dasharray="3 3" />
            <text x=js(c + r / 3.0 * 0.75) y=js(c - r / 3.0 * 0.75) font-size="10.5" fill=MUTED>"SWR 2"</text>
            <text x=js(c) y="11" text-anchor="middle" font-size="10.5" fill=MUTED>"inductive (+jX)"</text>
            <text x=js(c) y=js(s - 3.0) text-anchor="middle" font-size="10.5" fill=MUTED>"capacitive (-jX)"</text>
            {curves.iter().rev().map(|(ro, pts)| {
                let d = pts.iter().enumerate().map(|(i, (re, im))| format!("{}{:.1} {:.1}", if i > 0 { "L" } else { "M" }, xx(*re), yy(*im))).collect::<Vec<_>>().join(" ");
                let (col, _, dash) = role(ro);
                view! { <path d=d fill="none" stroke=col stroke-width=if ro == "now" { "1.6" } else { "1.2" } stroke-dasharray=dash /> }
            }).collect_view()}
            {dots.iter().map(|(label, g)| view! { <g><circle cx=js(xx(g.0)) cy=js(yy(g.1)) r="3.2" fill=BLUE stroke="var(--surface)" /><text x=js(xx(g.0) + 5.0) y=js(yy(g.1) - 4.0) font-size="10.5" fill="var(--ink)">{label.clone()}</text></g> }).collect_view()}
        </svg>
    }
}

#[component]
fn DtfPlot(dtf: Dtf) -> impl IntoView {
    let (bx, w) = use_width(280.0);
    let dtf = StoredValue::new(dtf);
    view! {
        <div node_ref=bx>{move || {
            let w = w.get();
            let dtf = dtf.get_value();
            let (h, x0, x1, y0, y1) = (180.0f64, 38.0, w - 8.0, 10.0, 180.0 - 22.0);
            let max = dtf.ft.last().copied().unwrap_or(1.0);
            let x = move |ft: f64| x0 + (ft / max) * (x1 - x0);
            let y = move |db: f64| y0 + (-(db.min(0.0).max(-60.0)) / 60.0) * (y1 - y0);
            let nt = if w < 460.0 { 4 } else { 7 };
            let ticks: Vec<f64> = (0..nt).map(|i| (max * i as f64) / (nt as f64 - 1.0)).collect();
            let mut shown: Vec<DtfPeak> = dtf.peaks.iter().filter(|p| p.ft <= max).cloned().collect();
            shown.sort_by(|a, b| b.db.partial_cmp(&a.db).unwrap_or(std::cmp::Ordering::Equal));
            shown.truncate(5);
            let grid = [0.0, -10.0, -20.0, -30.0, -40.0, -50.0, -60.0].iter().map(|d| format!("M{} {:.1}H{}", x0, y(*d), x1)).collect::<Vec<_>>().join(" ");
            let d = dtf.ft.iter().enumerate().map(|(i, f)| format!("{}{:.1} {:.1}", if i > 0 { "L" } else { "M" }, x(*f), y(dtf.db[i]))).collect::<Vec<_>>().join(" ");
            view! {
                <svg viewBox=format!("0 0 {w} {h}") role="img" aria-label=format!("Reflections along the coax; the far end at {} ft", dtf.far_end_ft.map(|f| format!("{f:.1}")).unwrap_or("?".into())) style=format!("width: 100%; height: {h}px; display: block")>
                    <g stroke=GRID><path d=grid /></g>
                    <g font-size="10.5" fill=MUTED font-family="ui-monospace,monospace">
                        {[0.0, -20.0, -40.0, -60.0].iter().map(|d| view! { <text x="4" y=js(y(*d) + 4.0)>{js(*d)}</text> }).collect_view()}
                        {ticks.iter().enumerate().map(|(i, t)| view! { <text x=js(x(*t)) y=js(h - 6.0) text-anchor=if i == 0 { "start" } else if i == ticks.len() - 1 { "end" } else { "middle" }>{format!("{t:.0} ft")}</text> }).collect_view()}
                    </g>
                    <path d=d fill="none" stroke=BLUE stroke-width="1.6" />
                    {shown.iter().map(|p| view! { <g><circle cx=js(x(p.ft)) cy=js(y(p.db)) r="3" fill=BLUE /><text x=js(x(p.ft)) y=js(y(p.db) - 6.0) text-anchor="middle" font-size="10.5" fill="var(--ink)">{format!("{:.1} ft", p.ft)}</text></g> }).collect_view()}
                </svg>
            }
        }}</div>
    }
}

// ---- the panel ----

/// The scan to open on: the antenna at the shack end, not a check of an arrestor or the bench, whichever came last.
pub fn opening(l: &[ScanItem]) -> Option<i64> {
    l.iter()
        .rfind(|s| s.location == "shack")
        .or_else(|| {
            l.iter()
                .rfind(|s| s.location == "junction" || s.location == "feedpoint")
        })
        .or_else(|| l.last())
        .map(|s| s.id)
}
const OLD_DAYS: f64 = 60.0;
/// What every scan of this antenna has against it, in words; '' when at least one is good.
fn trust(scans: &[ScanItem]) -> String {
    let Some(last) = scans.last() else {
        return String::new();
    };
    let days = (now_ms() - js_sys::Date::parse(&last.taken)) / 86_400_000.0;
    let mut out: Vec<String> = vec![];
    if scans.iter().all(|s| s.changed_since.is_some()) {
        let w = when(last.changed_since.as_deref().unwrap_or(""));
        let cut = w.rfind(',').map(|i| w[..i].to_string()).unwrap_or(w);
        out.push(format!(
            "Every scan is from before the antenna was changed on {cut}"
        ));
    }
    if scans.iter().all(|s| s.cal == "none") {
        out.push("no scan here is known to be calibrated, so the figures can be off".into());
    } else if scans.iter().all(|s| s.cal != "fresh") {
        out.push(
            "no scan here was calibrated the day it was taken, so the figures can be off".into(),
        );
    }
    if days > OLD_DAYS {
        out.push(format!("the newest is {} days old", days.round()));
    }
    if out.is_empty() {
        return String::new();
    }
    let t = out.join("; ");
    let mut c = t.chars();
    let first: String = c
        .next()
        .map(|x| x.to_uppercase().collect())
        .unwrap_or_default();
    format!(
        "{first}{}. Calibrate and measure again for current figures.",
        c.as_str()
    )
}

/// Run an action; a failure shows in the panel's error line.
async fn act(err: RwSignal<String>, f: impl std::future::Future<Output = Result<(), String>>) {
    err.set(String::new());
    if let Err(e) = f.await {
        err.sset(e);
    }
}
fn es(e: api::ApiError) -> String {
    e.message
}

#[component]
pub fn VnaPanel(antenna: Memo<Antenna>, on_scan: Callback<Option<Analysis>>) -> impl IntoView {
    let id = antenna.get_untracked().id;
    let st = RwSignal::new(None::<VnaStatus>);
    let profs = RwSignal::new(None::<Profiles>);
    let scans = RwSignal::new(Vec::<ScanItem>::new());
    let sel = RwSignal::new(None::<i64>);
    let an = RwSignal::new(None::<Analysis>);
    let mode = RwSignal::new(None::<&'static str>);
    let err = RwSignal::new(String::new());
    let file = NodeRef::<leptos::html::Input>::new();
    let profile = Memo::new(move |_| {
        profs
            .get()
            .and_then(|p| p.profiles.into_iter().find(|x| x.antenna_id == id))
            .map(|p| p.profile)
    });
    let busy = Memo::new(move |_| {
        st.get()
            .and_then(|s| s.job)
            .map_or(false, |j| j.finished.is_none())
    });

    let load_status = move || {
        spawn_local(async move {
            if let Ok(s) = vna::status().await {
                st.sset(Some(s));
            }
        })
    };
    let load_scans = move |pick: Option<i64>| {
        spawn_local(async move {
            match vna::scans(id).await {
                Ok(l) => {
                    let o = pick.or_else(|| opening(&l));
                    scans.sset(l);
                    sel.sset(o);
                }
                Err(e) => err.sset(e.message),
            }
        })
    };
    load_status();
    spawn_local(async move {
        match vna::profiles().await {
            Ok(p) => profs.sset(Some(p)),
            Err(e) => err.sset(e.message),
        }
    });
    load_scans(None);
    Effect::new(move |_| match sel.get() {
        None => an.set(None),
        Some(s) => {
            spawn_local(async move {
                match vna::scan(s).await {
                    Ok(a) => an.sset(Some(a)),
                    Err(e) => err.sset(e.message),
                }
            });
        }
    });
    Effect::new(move |_| on_scan.run(an.get()));
    // status: every 10 s, every second while a job runs
    Effect::new(
        move |prev: Option<SendWrapper<gloo_timers::callback::Interval>>| {
            drop(prev);
            let ms = if busy.get() { 1000 } else { 10_000 };
            SendWrapper::new(gloo_timers::callback::Interval::new(ms, move || {
                load_status()
            }))
        },
    );
    let wait_job = move || async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(700).await;
            let s = vna::status().await.map_err(es)?;
            st.sset(Some(s.clone()));
            if s.job.as_ref().map_or(true, |j| j.finished.is_some()) {
                return Ok::<Option<Job>, String>(s.job);
            }
        }
    };
    let cal_age = Memo::new(move |_| {
        st.get()
            .and_then(|s| s.calibration.iter().map(|c| c.age_days).reduce(f64::min))
    });
    let import = move |f: web_sys::File| {
        spawn_local(async move {
            let name = f.name();
            let text = match wasm_bindgen_futures::JsFuture::from(f.text()).await {
                Ok(t) => t.as_string().unwrap_or_default(),
                Err(_) => String::new(),
            };
            if let Some(i) = file.try_get_untracked().flatten() {
                i.set_value("");
            }
            let mut pick = None;
            act(err, async {
                let (nid, dup) = vna::import_file(id, &name, &text, "").await.map_err(es)?;
                say(
                    if dup {
                        format!("{name} was already imported.")
                    } else {
                        format!("{name} imported.")
                    },
                    Tone::Ok,
                );
                pick = Some(nid);
                Ok(())
            })
            .await;
            if pick.is_some() {
                load_scans(pick);
            }
        })
    };
    let toggle = move |m: &'static str| {
        mode.set(if mode.get_untracked() == Some(m) {
            None
        } else {
            Some(m)
        })
    };
    let tab = move |m: &'static str| {
        move || {
            if mode.get() == Some(m) {
                "ss-btn ss-btn-primary"
            } else {
                "ss-btn"
            }
        }
    };
    let agent_chip = move || {
        st.get().map(|s| if !s.agent.online { view! { <span class="ss-tag ss-bad">"PC helper not running"</span> }.into_any() }
        else if !s.agent.present { view! { <span class="ss-tag ss-warn">"NanoVNA not plugged in"</span> }.into_any() }
        else { view! { <span class="ss-tag ss-good">"NanoVNA on "{s.agent.port.clone().unwrap_or_default()}{s.device.as_ref().map(|d| format!(" · {}", d.firmware)).unwrap_or_default()}</span> }.into_any() })
    };
    view! {
        <section class="ss-panel" aria-label="NanoVNA" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 14px">
            <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                <h2 style="margin-right: 4px">"NanoVNA · "{move || antenna.get().name}</h2>
                {agent_chip}
                {move || st.get().map(|_| { let a = cal_age.get(); view! { <span class=match a { None => "ss-tag ss-warn", Some(x) if x > 7.0 => "ss-tag ss-warn", _ => "ss-tag" }>{match a { None => "Not calibrated".to_string(), Some(x) => format!("Calibrated {}", ago(x)) }}</span> } })}
                {move || st.get().and_then(|s| s.tx_held).map(|t| view! { <span class="ss-tag ss-warn" title=t>"Transmit held"</span> })}
                <div style="flex: 1"></div>
                <input node_ref=file aria-label="NanoVNA file to import" type="file" accept=".s1p,.s2p,.json" hidden on:change=move |_| { if let Some(f) = file.get_untracked().and_then(|i| i.files()).and_then(|l| l.get(0)) { import(f); } } />
                {move || profile.get().is_some().then(|| view! {
                    <button class=tab("calibrate") aria-expanded=move || (mode.get() == Some("calibrate")).to_string() disabled=move || busy.get() && mode.get() != Some("calibrate") on:click=move |_| toggle("calibrate")>"Calibrate"</button>
                    <button class=tab("measure") aria-expanded=move || (mode.get() == Some("measure")).to_string() disabled=move || busy.get() && mode.get() != Some("measure") on:click=move |_| toggle("measure")>"Measure"</button>
                    <button class=tab("live") aria-expanded=move || (mode.get() == Some("live")).to_string() disabled=move || busy.get() on:click=move |_| toggle("live")>"Live SWR"</button>
                })}
                <button class="ss-btn" on:click=move |_| { if let Some(i) = file.get_untracked() { i.click(); } }>"Import"</button>
                {move || profile.get().is_some().then(|| view! { <button class=tab("settings") aria-expanded=move || (mode.get() == Some("settings")).to_string() on:click=move |_| toggle("settings")>"Settings"</button> })}
            </div>
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div class="soft" role="alert" style="padding: 8px 12px; font-size: 13px; color: var(--bad-ink)">{e}</div> }) }}
            {move || st.get().filter(|s| s.agent.online && s.agent.error.is_some()).map(|s| view! { <div class="soft" style="padding: 8px 12px; font-size: 13px">"Last problem on the PC: "{s.agent.error.clone().unwrap_or_default()}</div> })}
            {move || { let (p, pr) = (profs.get(), profile.get()); match (p, pr) {
                (Some(p), None) => view! { <SetUp profs=p antenna=antenna done=Callback::new(move |np: Profile| {
                    profs.update(|x| if let Some(x) = x { x.profiles.push(ProfileOf { antenna_id: id, profile: np }); });
                    mode.set(None);
                }) /> }.into_any(),
                _ => ().into_any() } }}
            {move || profile.get().map(|pr| match mode.get() {
                Some("calibrate") => view! { <Calibrate st=st err=err /> }.into_any(),
                Some("measure") => view! { <Measure profile=pr antenna=antenna st=st err=err done=Callback::new(move |nid: i64| { mode.set(None); load_scans(Some(nid)); say("Scan saved.", Tone::Info); }) /> }.into_any(),
                Some("live") => view! { <Live profile=pr antenna=antenna /> }.into_any(),
                Some("settings") => profs.get().map(|ps| view! { <Settings profile=pr profs=ps antenna=antenna err=err saved=Callback::new(move |np: Profile| {
                    profs.update(|x| if let Some(x) = x { for q in x.profiles.iter_mut() { if q.antenna_id == id { q.profile = np.clone(); } } });
                    mode.set(None);
                    if let Some(s) = sel.get_untracked() { spawn_local(async move { if let Ok(a) = vna::scan(s).await { an.sset(Some(a)); } }); }
                    say("Settings saved.", Tone::Info);
                }) /> }.into_any()).unwrap_or(().into_any()),
                _ => ().into_any() })}
            {move || (busy.get() && mode.get().is_none()).then(|| st.get().and_then(|s| s.job).map(|j| view! { <Progress job=j /> }))}
            {move || { let t = trust(&scans.get()); (!t.is_empty()).then(|| view! { <div class="soft" role="status" style="padding: 10px 14px; font-size: 13px"><b>"Check these figures."</b>" "{t}</div> }) }}
            {move || match an.get() {
                Some(a) => view! { <ScanView an=a /> }.into_any(),
                None => (scans.get().is_empty() && profile.get().is_some()).then(|| view! { <div class="ss-empty">"No scans of this antenna yet. Calibrate, then Measure; or import a .s1p file."</div> }).into_any() }}
            {move || { let l = scans.get(); (!l.is_empty()).then(|| view! { <History scans=l sel=sel pick=Callback::new(move |i| sel.set(Some(i))) err=err reload=Callback::new(move |_| load_scans(sel.get_untracked())) /> }) }}
        </section>
    }
}

#[component]
fn SetUp(profs: Profiles, antenna: Memo<Antenna>, done: Callback<Profile>) -> impl IntoView {
    let tpl = RwSignal::new(
        profs
            .templates
            .first()
            .map(|t| t.0.clone())
            .unwrap_or_default(),
    );
    let e = RwSignal::new(String::new());
    let opts: Vec<(String, String)> = profs.templates.clone();
    view! {
        <div class="soft" style="padding: 12px 14px; display: flex; gap: 10px; align-items: flex-end; flex-wrap: wrap">
            <label style=format!("{FLD}; flex: 1 1 260px")><span class="ss-label">"What kind of antenna is "{move || antenna.get().name}"?"</span>
                <select class="ss-input" on:change=move |x| tpl.set(value_of(&x))>{opts.into_iter().map(|(k, l)| { let k1 = k.clone(); let sel = move || tpl.get() == k1; view! { <option value=k prop:selected=sel>{l}</option> } }).collect_view()}</select></label>
            <button class="ss-btn ss-btn-primary" on:click=move |_| { let t = tpl.get_untracked(); let id = antenna.get_untracked().id; spawn_local(async move { match vna::save_profile(id, &json!({ "template": t })).await { Ok(p) => done.srun(p), Err(x) => e.sset(x.message) } }); }>"Set up the NanoVNA for it"</button>
            {move || { let x = e.get(); (!x.is_empty()).then(|| view! { <span role="alert" style="color: var(--bad-ink); font-size: 13px">{x}</span> }) }}
        </div>
    }
}

#[component]
fn Progress(job: Job) -> impl IntoView {
    let pct = if job.total > 0.0 {
        (100.0 * job.done / job.total).round()
    } else {
        0.0
    };
    view! {
        <div style="display: flex; flex-direction: column; gap: 6px" role="status">
            <div style="font-size: 13px">{job.label.clone()}": "{job.text.clone()}</div>
            <div style="height: 6px; background: var(--sunken); border-radius: 3px"><div style=format!("width: {pct}%; height: 6px; background: {BLUE}; border-radius: 3px; transition: width .4s")></div></div>
        </div>
    }
}

fn std_text(s: &str) -> &'static str {
    match s {
        "open" => "the OPEN standard",
        "short" => "the SHORT standard",
        _ => "the LOAD (50 Ω) standard",
    }
}
#[component]
fn Calibrate(st: RwSignal<Option<VnaStatus>>, err: RwSignal<String>) -> impl IntoView {
    let init = st
        .get_untracked()
        .and_then(|s| s.calibrating)
        .map(|c| {
            if c.done.iter().any(|x| x == "short") {
                "load"
            } else if c.done.iter().any(|x| x == "open") {
                "short"
            } else {
                "open"
            }
        })
        .unwrap_or("open");
    let step = RwSignal::new(init);
    let result = RwSignal::new(None::<(bool, Vec<String>, Option<f64>, Option<f64>)>);
    let running = RwSignal::new(false);
    let job = Memo::new(move |_| {
        st.get()
            .and_then(|s| s.job)
            .filter(|j| j.finished.is_none() && j.kind == "calibrate")
    });
    let go = move |s: &'static str| {
        spawn_local(act(err, async move {
            running.set(true);
            result.set(None);
            let r: Result<(), String> = async {
                vna::calibrate(s).await.map_err(es)?;
                let j = loop {
                    gloo_timers::future::TimeoutFuture::new(700).await;
                    let x = vna::status().await.map_err(es)?;
                    st.sset(Some(x.clone()));
                    if x.job.as_ref().map_or(true, |j| j.finished.is_some()) {
                        break x.job;
                    }
                };
                if let Some(e) = j
                    .as_ref()
                    .and_then(|j| j.error.clone())
                    .filter(|e| !e.is_empty())
                {
                    return Err(e);
                }
                let r = j.and_then(|j| j.result);
                let ok = r.as_ref().and_then(|r| r["ok"].as_bool());
                if s != "load" {
                    step.sset(if s == "open" { "short" } else { "load" });
                } else if ok == Some(false) {
                    let pr = r
                        .as_ref()
                        .and_then(|r| r["problems"].as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    result.sset(Some((false, pr, None, None)));
                    step.sset("open");
                } else {
                    result.sset(Some((
                        true,
                        vec![],
                        r.as_ref().and_then(|r| r["loadRlDb"].as_f64()),
                        r.as_ref().and_then(|r| r["grids"].as_f64()),
                    )));
                    step.sset("done");
                }
                Ok(())
            }
            .await;
            running.sset(false);
            r
        }))
    };
    view! {
        <div class="soft" style=SOFT>
            <div aria-label="Calibration steps" role="group" style="display: flex; gap: 6px">
                {["open", "short", "load"].into_iter().enumerate().map(|(i, s)| view! { <span class=move || { let c = step.get(); if c == s { "ss-tag ss-info" } else if ["short", "load", "done"].iter().position(|x| *x == c).map_or(false, |p| p >= i) { "ss-tag ss-good" } else { "ss-tag" } }>{i + 1}" "{s.to_uppercase()}</span> }).collect_view()}
            </div>
            {move || { let s = step.get(); (s != "done").then(|| view! {
                <div style="font-size: 13px">"Screw "{std_text(s)}" onto "<b>"PORT 1 (S11)"</b>", then measure it. One calibration covers every antenna that has NanoVNA settings. Recalibrate each session: the NanoVNA drifts with temperature."</div>
                <div style="display: flex; gap: 8px">
                    <button class="ss-btn ss-btn-primary" disabled=move || running.get() || job.get().is_some() on:click=move |_| go(s)>"Measure "{s.to_uppercase()}</button>
                    {(s != "open").then(|| view! { <button class="ss-btn" disabled=move || running.get() on:click=move |_| spawn_local(act(err, async move { vna::cancel_cal().await.map_err(es)?; step.sset("open"); Ok(()) }))>"Start over"</button> })}
                </div> }) }}
            {move || job.get().map(|j| view! { <Progress job=j /> })}
            {move || result.get().map(|(ok, pr, rl, grids)| if ok { let g = grids.unwrap_or(0.0); let rlv = rl.unwrap_or(99.0); view! { <div role="status" style="font-size: 13px">{format!("Calibrated {} sweep{}. Reading the LOAD again on every sweep gives {} dB at worst{} (a repeat check, not a test of the standards themselves). Put your SMA-to-coax adapter on PORT 1 and use the same one every time.", js(g), if g == 1.0 { "" } else { "s" }, rl.map(|x| format!("{x:.0}")).unwrap_or_default(), if rlv < 30.0 { ": something moved between readings; check the LOAD is screwed on firmly and calibrate again" } else { ", so nothing moved while it was taken" })}</div> }.into_any() } else { view! { <div role="alert" style="font-size: 13px; color: var(--bad-ink)">"Not saved: "{pr.join("; ")}". Start again with the OPEN."</div> }.into_any() })}
        </div>
    }
}

#[component]
fn Measure(
    profile: Profile,
    antenna: Memo<Antenna>,
    st: RwSignal<Option<VnaStatus>>,
    err: RwSignal<String>,
    done: Callback<i64>,
) -> impl IntoView {
    let place = RwSignal::new(profile.location.clone());
    let note = RwSignal::new(String::new());
    let running = RwSignal::new(false);
    let job = Memo::new(move |_| {
        st.get()
            .and_then(|s| s.job)
            .filter(|j| j.finished.is_none() && j.kind == "measure")
    });
    let go = move || {
        spawn_local(act(err, async move {
            running.set(true);
            let id = antenna.get_untracked().id;
            let r: Result<(), String> = async {
                vna::measure(id, &place.get_untracked(), &note.get_untracked())
                    .await
                    .map_err(es)?;
                let j = loop {
                    gloo_timers::future::TimeoutFuture::new(700).await;
                    let x = vna::status().await.map_err(es)?;
                    st.sset(Some(x.clone()));
                    if x.job.as_ref().map_or(true, |j| j.finished.is_some()) {
                        break x.job;
                    }
                };
                if let Some(e) = j
                    .as_ref()
                    .and_then(|j| j.error.clone())
                    .filter(|e| !e.is_empty())
                {
                    return Err(e);
                }
                if let Some(sid) = j
                    .and_then(|j| j.result)
                    .and_then(|r| r["scanId"].as_i64())
                    .filter(|x| *x != 0)
                {
                    done.srun(sid);
                }
                Ok(())
            }
            .await;
            running.sset(false);
            r
        }))
    };
    let usual = profile.location.clone();
    view! {
        <div class="soft" style=SOFT>
            <div style="font-size: 13px">{profile.connect.clone()}" Never connect the NanoVNA to a radio. Transmitting is held while it measures."</div>
            <div style="display: flex; gap: 10px; flex-wrap: wrap; align-items: flex-end">
                <label style=format!("{FLD}; flex: 0 1 170px")><span class="ss-label">"Measured at"</span>
                    <input class="ss-input" list="vna-places" prop:value=move || place.get() on:input=move |e| place.set(value_of(&e)) /></label>
                <datalist id="vna-places">{PLACES.iter().map(|p| view! { <option value=*p></option> }).collect_view()}</datalist>
                <label style=format!("{FLD}; flex: 1 1 240px")><span class="ss-label">"Note"</span>
                    <input class="ss-input" prop:value=move || note.get() on:input=move |e| note.set(value_of(&e)) placeholder="after trimming the ends 6 inches" /></label>
                <button class="ss-btn ss-btn-primary" disabled=move || running.get() || job.get().is_some() || place.get().trim().is_empty() on:click=move |_| go()>"Measure"</button>
            </div>
            <div style="font-size: 12px; color: var(--muted)">"Scans are compared only with scans from the same place. The usual place for this antenna is the "{usual}"."</div>
            {move || job.get().map(|j| view! { <Progress job=j /> })}
        </div>
    }
}

#[component]
fn Live(profile: Profile, antenna: Memo<Antenna>) -> impl IntoView {
    let names: Vec<String> = profile
        .sweeps
        .iter()
        .map(|s| s.name.clone())
        .chain(profile.bands.iter().cloned())
        .collect();
    let sweep = RwSignal::new(
        profile
            .bands
            .first()
            .cloned()
            .or_else(|| names.first().cloned())
            .unwrap_or_default(),
    );
    let on = RwSignal::new(false);
    let frame = RwSignal::new(None::<LiveFrame>);
    let e = RwSignal::new(String::new());
    let id = antenna.get_untracked().id;
    let cur: StoredValue<Option<Arc<AtomicBool>>> = StoredValue::new(None);
    // Reads only while Start is on: one request after another, each answered when the analyser has swept.
    Effect::new(move |_| {
        if let Some(Some(old)) = cur.try_get_value() {
            old.store(false, Ordering::SeqCst);
        }
        let tok = Arc::new(AtomicBool::new(true));
        cur.set_value(Some(tok.clone()));
        let sw = sweep.get();
        if !on.get() {
            return;
        }
        spawn_local(async move {
            while tok.load(Ordering::SeqCst) {
                match vna::live(id, &sw).await {
                    Ok(f) => {
                        if tok.load(Ordering::SeqCst) {
                            frame.sset(Some(f));
                            e.sset(String::new());
                        }
                    }
                    Err(x) => {
                        if tok.load(Ordering::SeqCst) {
                            e.sset(x.message);
                            on.sset(false);
                        }
                        return;
                    }
                }
            }
        });
    });
    on_cleanup(move || {
        if let Some(Some(t)) = cur.try_get_value() {
            t.store(false, Ordering::SeqCst);
        }
    });
    view! {
        <div class="soft" style=SOFT>
            <div style="display: flex; gap: 10px; align-items: flex-end; flex-wrap: wrap">
                <label style=format!("{FLD}; flex: 0 1 200px")><span class="ss-label">"Sweep"</span>
                    <select class="ss-input" on:change=move |x| sweep.set(value_of(&x))>{names.into_iter().map(|n| { let (n2, n3) = (n.clone(), n.clone()); view! { <option value=n2 prop:selected=move || sweep.get() == n3>{n}</option> } }).collect_view()}</select></label>
                <button class=move || if on.get() { "ss-btn ss-btn-danger" } else { "ss-btn ss-btn-primary" } on:click=move |_| on.set(!on.get_untracked())>{move || if on.get() { "Stop" } else { "Start" }}</button>
                <span style="font-size: 12px; color: var(--muted)">"For trimming an antenna, or wiggling connectors to find a bad one. Transmitting is held while it runs."</span>
            </div>
            {move || { let x = e.get(); (!x.is_empty()).then(|| view! { <div role="alert" style="font-size: 13px; color: var(--bad-ink)">{x}</div> }) }}
            {move || frame.get().filter(|f| !f.f.is_empty()).map(|f| { let (lo, hi) = (f.f[0], f.f[f.f.len() - 1]);
                view! {
                    <SwrPlot curves=vec![curve(&f.f, &f.swr, "now")] lo=lo hi=hi markers=f.markers.clone() height=220.0 />
                    <div style="font-size: 12px; color: var(--muted)">{match &f.calibrated { Some(c) => format!("Calibrated ({c})."), None => "Not calibrated for this range: the NanoVNA's raw reading.".to_string() }}{if f.z0 != 50.0 { format!(" Against {} Ω.", js(f.z0)) } else { String::new() }}</div>
                } })}
        </div>
    }
}

#[component]
fn Settings(
    profile: Profile,
    profs: Profiles,
    antenna: Memo<Antenna>,
    err: RwSignal<String>,
    saved: Callback<Profile>,
) -> impl IntoView {
    let p = RwSignal::new(profile.clone());
    let markers = RwSignal::new(
        profile
            .markers
            .iter()
            .map(|m| js(*m))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let tpl = RwSignal::new(String::new());
    let ham: Vec<String> = profs
        .bands
        .iter()
        .filter(|b| b.ends_with('m') || b.ends_with("cm"))
        .cloned()
        .collect();
    let coax: Vec<(String, CoaxInfo)> = profs.coax.clone();
    let templates: Vec<(String, String)> = profs.templates.clone();
    let (coax2, ham2) = (profs.coax.clone(), ham.clone());
    let id = antenna.get_untracked().id;
    let num = |s: String| s.trim().parse::<f64>().unwrap_or(0.0);
    let save = move || {
        spawn_local(act(err, async move {
            let mut pr = p.get_untracked();
            pr.markers = markers
                .get_untracked()
                .split(|c: char| c == ' ' || c == ',' || c == ';')
                .filter_map(|m| m.parse::<f64>().ok())
                .filter(|m| *m > 0.0)
                .collect();
            let r = vna::save_profile(id, &json!({ "profile": pr }))
                .await
                .map_err(es)?;
            saved.srun(r);
            Ok(())
        }))
    };
    view! {
        <div class="soft" style="padding: 12px 14px; display: flex; flex-direction: column; gap: 12px">
            <div style="display: flex; gap: 10px; flex-wrap: wrap">
                <label style=format!("{FLD}; flex: 1 1 160px")><span class="ss-label">"Judged as"</span>
                    <select class="ss-input" on:change=move |e| p.update(|x| x.kind = value_of(&e))>
                        <option value="multiband" prop:selected=move || p.get().kind == "multiband">"Multiband, tuner-fed"</option><option value="resonant" prop:selected=move || p.get().kind == "resonant">"Resonant"</option><option value="broadband" prop:selected=move || p.get().kind == "broadband">"Broadband (TV)"</option></select></label>
                <label style=format!("{FLD}; flex: 1 1 130px")><span class="ss-label">"Coax"</span>
                    <select class="ss-input" on:change=move |e| { let k = value_of(&e); let vf = coax2.iter().find(|c| c.0 == k).map(|c| c.1.vf); p.update(|x| { x.coax.kind = k; if let Some(v) = vf { x.coax.vf = v; } }); }>
                        {coax.into_iter().map(|(k, c)| { let k2 = k.clone(); view! { <option value=k prop:selected=move || p.get().coax.kind == k2>{c.label}</option> } }).collect_view()}</select></label>
                <label style=format!("{FLD}; flex: 0 1 110px")><span class="ss-label">"Coax length, ft"</span>
                    <input class="ss-input" inputmode="decimal" prop:value=move || p.get().coax.length_ft.map(js).unwrap_or_default() placeholder="from the echo" on:input=move |e| { let v = value_of(&e); p.update(|x| x.coax.length_ft = if v.is_empty() { None } else { Some(num(v)) }); } /></label>
                <label style=format!("{FLD}; flex: 0 1 90px")><span class="ss-label">"Velocity"</span>
                    <input class="ss-input" inputmode="decimal" prop:value=move || js(p.get().coax.vf) on:input=move |e| p.update(|x| x.coax.vf = num(value_of(&e))) /></label>
                <label style=format!("{FLD}; flex: 0 1 80px")><span class="ss-label">"Z0, Ω"</span>
                    <input class="ss-input" inputmode="decimal" prop:value=move || js(p.get().z0) on:input=move |e| p.update(|x| x.z0 = num(value_of(&e))) /></label>
                <label style=format!("{FLD}; flex: 0 1 80px")><span class="ss-label">"Reads"</span>
                    <input class="ss-input" inputmode="numeric" prop:value=move || js(p.get().average) on:input=move |e| p.update(|x| x.average = num(value_of(&e))) /></label>
                <label style=format!("{FLD}; flex: 0 1 140px")><span class="ss-label">"Usual place"</span>
                    <input class="ss-input" list="vna-places" prop:value=move || p.get().location on:input=move |e| p.update(|x| x.location = value_of(&e)) /></label>
                <label style=format!("{FLD}; flex: 1 1 140px")><span class="ss-label">"Markers, MHz"</span>
                    <input class="ss-input" prop:value=move || markers.get() on:input=move |e| markers.set(value_of(&e)) placeholder="146.52, 446" /></label>
            </div>
            <div style="display: flex; flex-direction: column; gap: 6px">
                <span class="ss-label">"Bands (each gets its own zoomed sweep)"</span>
                <div style="display: flex; gap: 6px; flex-wrap: wrap">{ham.iter().cloned().map(|b| { let (b1, b2, b3, h2) = (b.clone(), b.clone(), b.clone(), ham2.clone());
                    view! { <button type="button" class=move || if p.get().bands.contains(&b1) { "ss-tag ss-info" } else { "ss-tag" } style="border: 0; cursor: pointer" on:click=move |_| p.update(|x| { x.bands = if x.bands.contains(&b2) { x.bands.iter().filter(|y| **y != b2).cloned().collect() } else { h2.iter().filter(|y| **y == b2 || x.bands.contains(*y)).cloned().collect() }; }) aria-pressed=move || p.get().bands.contains(&b3).to_string()>{b}</button> } }).collect_view()}</div>
            </div>
            {move || { let x = p.get(); view! { <div style="font-size: 12px; color: var(--muted)">"Other sweeps: "{{ let s = x.sweeps.iter().map(|s| format!("{} ({}-{} MHz, {} points)", s.name, js(s.start), js(s.stop), js(s.points))).collect::<Vec<_>>().join(", "); if s.is_empty() { "none".to_string() } else { s } }}{x.dtf_sweep.as_ref().map(|d| format!("; distance to fault from {d}")).unwrap_or_default()}". A new or changed sweep needs a fresh calibration."</div> } }}
            <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                <select class="ss-input" aria-label="Template" style="width: auto" on:change=move |e| tpl.set(value_of(&e))><option value="">"Start from a template..."</option>{templates.into_iter().map(|(k, l)| view! { <option value=k>{l}</option> }).collect_view()}</select>
                <button class="ss-btn" disabled=move || tpl.get().is_empty() on:click=move |_| { let t = tpl.get_untracked(); spawn_local(act(err, async move { let r = vna::save_profile(id, &json!({ "template": t })).await.map_err(es)?; markers.sset(r.markers.iter().map(|m| js(*m)).collect::<Vec<_>>().join(", ")); p.sset(r); Ok(()) })); }>"Apply template"</button>
                <div style="flex: 1"></div>
                <button class="ss-btn ss-btn-primary" on:click=move |_| save()>"Save"</button>
            </div>
        </div>
    }
}

fn band_cell(b: &BandRow, kind: &str) -> String {
    if kind == "multiband" {
        return b.tuner.clone();
    }
    if kind == "broadband" {
        return format!(
            "median {}; under 2:1 across {:.0}%",
            fmt_swr(b.swr_median),
            b.pct_le2
        );
    }
    let mut parts: Vec<String> = vec![];
    if let Some(d) = &b.dip {
        let pct = 100.0 * (d.f / ((b.lo + b.hi) / 2.0) - 1.0);
        parts.push(format!(
            "resonance {} MHz{}",
            fmt_mhz(d.f),
            if pct.abs() >= 1.0 && b.swr_worst > 2.0 {
                format!(
                    " ({:.1}% {})",
                    pct.abs(),
                    if pct < 0.0 {
                        "low: shorten"
                    } else {
                        "high: lengthen"
                    }
                )
            } else {
                String::new()
            }
        ));
    }
    parts.push(match &b.bw2 {
        Some(w) => format!("2:1 from {} to {}", fmt_mhz(w.0), fmt_mhz(w.1)),
        None => "never 2:1 in the band".into(),
    });
    parts.join("; ")
}

const TD: &str = "padding: 6px 12px; font-family: ui-monospace,monospace";
#[component]
fn ScanView(an: Analysis) -> impl IntoView {
    let kind = an.profile.kind.clone();
    let zooms: Vec<Sweep> = an
        .sweeps
        .iter()
        .filter(|s| !s.bands.is_empty())
        .cloned()
        .collect();
    let wide: Vec<Sweep> = an
        .sweeps
        .iter()
        .filter(|s| s.bands.is_empty())
        .cloned()
        .collect();
    let shown_bands: Vec<(String, f64, f64)> = an
        .bands
        .iter()
        .map(|b| (b.band.clone(), b.lo, b.hi))
        .collect();
    let mut roles: Vec<String> = vec!["now".into()];
    for o in &an.overlays {
        if !roles.contains(&o.role) {
            roles.push(o.role.clone());
        }
    }
    let any_ant = an.bands.iter().any(|b| b.at_antenna.is_some());
    let smith_sweeps: Vec<Sweep> = if !zooms.is_empty() {
        zooms.clone()
    } else {
        wide.iter().take(1).cloned().collect()
    };
    let findings: Vec<(Finding, String)> = an
        .comparisons
        .iter()
        .flat_map(|c| {
            c.findings
                .iter()
                .filter(|f| f.level != "ok")
                .map(|f| (f.clone(), c.role.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    let plot = |s: &Sweep, bands: Vec<(String, f64, f64)>, h: f64, an: &Analysis| {
        let mut cs = vec![curve(&s.f, &s.swr, "now")];
        cs.extend(overlay(an, &s.name));
        view! { <SwrPlot title=format!("{} · {} to {} MHz", s.name, fmt_mhz(s.start), fmt_mhz(s.stop)) curves=cs lo=s.start hi=s.stop bands=bands height=h /> }
    };
    let head_chip = match &an.verdict { Some(v) => { let (c, l) = level(v); view! { <span class=c>{l}" against earlier scans"</span> }.into_any() } None => view! { <span class="ss-tag">"First scan from the "{an.scan.location.clone()}": the baseline"</span> }.into_any() };
    let legend = roles.iter().map(|r| { let (col, label, dash) = role(r); let extra = if r != "now" { an.comparisons.iter().find(|c| &c.role == r).map(|c| format!(" {}", when(&c.scan.taken))).unwrap_or_default() } else { String::new() };
        view! { <span style="display: flex; align-items: center; gap: 6px"><span style=format!("width: 16px; border-top: 2px {} {}", if dash.is_some() { "dashed" } else { "solid" }, col)></span>{label}{extra}</span> } }).collect_view();
    let find_v = (!findings.is_empty()).then(|| view! { <div class="soft" style="padding: 8px 12px; display: flex; flex-direction: column; gap: 4px; font-size: 13px">
        {findings.iter().map(|(f, role)| { let (c, l) = level(&f.level); view! { <div><span class=c style="margin-right: 6px">{l}</span>{f.item.clone()}": "{f.before.clone()}" → "{f.now.clone()}" ("{if f.change.is_empty() { String::new() } else { format!("{}, ", f.change) }}"against the "{role.clone()}")"{f.hint.as_ref().map(|h| format!(". {h}")).unwrap_or_default()}</div> } }).collect_view()}</div> });
    let table = (!an.bands.is_empty()).then(|| {
        let note = an.bands.iter().find(|b| b.at_antenna.is_some()).and_then(|b| b.at_antenna.clone()).map(|a| view! { <div style="font-size: 12px; color: var(--muted); padding: 6px 12px">
            {format!("Through {:.0} ft of {}{}, at each band's centre, with typical datasheet loss. ", a.length_ft, an.profile.coax.kind, if a.length_from == "echo" { " (length from the far-end echo)" } else { "" })}
            {if an.scan.location == "shack" { "Worked back from the shack. Where the sweep can pick the far end's own reflection out by its distance (VHF and up), that alone is used and the range covers the coax losing 20 % less to 20 % more than its datasheet. Otherwise every reflection on the line counts as the far end's, and where the coax loses more than 2 dB each way or the mismatch is big the figure is not shown: a scan at the junction or feedpoint measures it directly." } else { "Measured at the antenna end of the coax." }}
            {if kind == "multiband" { " The tuner's own loss comes on top." } else { "" }}</div> });
        let rows = an.bands.iter().map(|b| {
            let far = b.at_antenna.as_ref().map(|a| if a.uncertain { view! { <span title="Through this much coax loss, or with this big a mismatch, the figure cannot be worked out from the shack">"not measurable here"</span> }.into_any() }
                else if let Some(r) = a.swr_range { let g = a.gated.clone().unwrap_or_default(); view! { <span title=format!("The far end's own reflection, picked out by its distance, over {} to {} MHz; the range is the coax losing 20 % less to 20 % more than its datasheet", fmt_mhz(g.lo / 1e6), fmt_mhz(g.hi / 1e6))>{range_swr(r)}</span> }.into_any() }
                else { fmt_swr(a.swr_antenna).into_any() });
            let reach = b.at_antenna.as_ref().map(|a| if a.uncertain { String::new() } else if let Some(r) = a.reach_range { format!("{:.0} to {:.0}%", r.0, r.1) } else { format!("{:.0}%", a.reach_pct) });
            view! { <tr style="border-top: 1px solid var(--line)">
                <td style="padding: 6px 12px; font-weight: 600">{b.band.clone()}</td>
                <td style=TD>{fmt_swr(b.swr_lo)}" / "{fmt_swr(b.swr_mid)}" / "{fmt_swr(b.swr_hi)}</td>
                <td style=TD title=z_text(&b.z_best)>{fmt_swr(b.swr_best)}" @ "{fmt_mhz(b.f_best)}</td>
                {any_ant.then(|| view! { <td style=TD>{far}</td> })}
                {any_ant.then(|| view! { <td style=TD>{reach}</td> })}
                <td style="padding: 6px 12px; color: var(--ink-2)">{band_cell(b, &kind)}</td>
            </tr> } }).collect_view();
        view! { <div style="overflow-x: auto">
            <table class="ss-table" style="width: 100%; border-collapse: collapse; font-size: 13px">
                <thead><tr><th>"Band"</th><th>"SWR low / mid / high"</th><th>"Best"</th>{any_ant.then(|| view! { <th title="At the band centre, at the far end of the coax">"At the coax's far end"</th> })}{any_ant.then(|| view! { <th title="Share of the power leaving the radio (or tuner) that reaches the far end of the coax; tuner, ladder line and choke losses are not in it">"Reaches the far end"</th> })}<th>{if kind == "multiband" { "Tuner" } else { "Notes" }}</th></tr></thead>
                <tbody>{rows}</tbody>
            </table>{note}</div> }
    });
    let spikes = an.spikes.clone().filter(|s| !s.is_empty()).map(|s| view! { <div style="font-size: 12px; color: var(--muted)">{if s.len() == 1 { "One point jumps".to_string() } else { format!("{} points jump", s.len()) }}" away from both neighbours, the analyser's own spurs ("{s.iter().take(4).map(|x| format!("{} MHz", fmt_mhz(x.f))).collect::<Vec<_>>().join(", ")}{if s.len() > 4 { ", ..." } else { "" }}"): left out of the band figures."</div> });
    let markers = (!an.markers.is_empty()).then(|| view! { <div style="font-size: 13px; display: flex; gap: 16px; flex-wrap: wrap">{an.markers.iter().map(|m| view! { <span><b>{fmt_mhz(m.f)}" MHz"</b>": SWR "{fmt_swr(m.swr)}", return loss "{format!("{:.1}", m.rl)}" dB"{m.z.as_ref().map(|_| format!(", {}", z_text(&m.z))).unwrap_or_default()}</span> }).collect_view()}</div> });
    let plain = zooms.is_empty().then(|| {
        wide.iter()
            .map(|s| plot(s, shown_bands.clone(), 200.0, &an))
            .collect_view()
    });
    let zoom_v = (!zooms.is_empty()).then(|| view! { <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(240px, 1fr)); gap: 14px">
        {zooms.iter().map(|s| { let b = s.bands.first().and_then(|n| an.bands.iter().find(|b| &b.band == n)); let title = b.map(|b| format!("{} · {}", b.band, if kind == "multiband" { format!("SWR {}-{}", fmt_swr(b.swr_best), fmt_swr(b.swr_worst)) } else { format!("best {} @ {}", fmt_swr(b.swr_best), fmt_mhz(b.f_best)) })).unwrap_or(s.name.clone());
            let mut cs = vec![curve(&s.f, &s.swr, "now")]; cs.extend(overlay(&an, &s.name));
            view! { <SwrPlot title=title curves=cs lo=s.start hi=s.stop bands=b.map(|b| vec![(String::new(), b.lo, b.hi)]).unwrap_or_default() height=150.0 /> } }).collect_view()}</div> });
    let sum_label = {
        let v: Vec<&str> = [
            if !zooms.is_empty() && !wide.is_empty() {
                "Full sweep"
            } else {
                ""
            },
            if smith_sweeps.iter().any(|s| s.smith.is_some()) {
                "Smith chart"
            } else {
                ""
            },
            if an.dtf.is_some() {
                "distance to fault"
            } else {
                ""
            },
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        if v.is_empty() {
            "More".to_string()
        } else {
            v.join(", ")
        }
    };
    let full = (!zooms.is_empty()).then(|| {
        wide.iter()
            .map(|s| plot(s, shown_bands.clone(), 200.0, &an))
            .collect_view()
    });
    let smith = smith_sweeps.iter().any(|s| s.smith.is_some()).then(|| {
        let cs: Vec<(String, Vec<(f64, f64)>)> = smith_sweeps.iter().filter_map(|s| s.smith.clone().map(|p| ("now".to_string(), p))).collect();
        let dots: Vec<(String, (f64, f64))> = an.bands.iter().filter_map(|b| b.z_best.as_ref().map(|z| (b.band.clone(), gamma_of(z, an.profile.z0)))).collect();
        view! { <div style="flex: 0 1 300px; min-width: 220px"><div style="font-size: 12px; font-weight: 600; margin-bottom: 4px">{format!("Impedance (Smith chart, {} Ω at the centre)", js(an.profile.z0))}</div><Smith curves=cs dots=dots /></div> } });
    let dtf = an.dtf.clone().map(|d| { let (vf, res, far) = (d.vf, d.res_ft, d.far_end_ft);
        view! { <div style="flex: 1 1 340px; min-width: 260px"><div style="font-size: 12px; font-weight: 600; margin-bottom: 4px">"Distance to fault · each bump is a reflection: connector, joint, damage, the antenna"</div><DtfPlot dtf=d />
            <div style="font-size: 12px; color: var(--muted)">{format!("Velocity factor {}, resolution about {:.1} ft.{}", js(vf), res, far.map(|f| format!(" The far end shows at {f:.1} ft.")).unwrap_or_default())}</div></div> } });
    let (sid, ant, taken) = (
        an.scan.id,
        an.scan.antenna.clone(),
        an.scan.taken.chars().take(10).collect::<String>(),
    );
    view! {
        <div style="display: flex; flex-direction: column; gap: 14px">
            <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                <span style="font-size: 14px; font-weight: 600">{when(&an.scan.taken)}</span>
                <span class="ss-tag">"at the "{an.scan.location.clone()}</span>
                <span style="font-size: 12px; color: var(--muted)">{an.scan.source_label.clone()}{if an.scan.note.is_empty() { String::new() } else { format!(" · {}", an.scan.note) }}</span>
                <div style="flex: 1"></div>
                {head_chip}
                <a class="ss-btn" style="height: 26px; font-size: 12px" href=format!("/api/vna/scans/{sid}.s1p") download=format!("{ant}-{taken}.s1p")>".s1p"</a>
            </div>
            <div style="display: flex; gap: 14px; flex-wrap: wrap; font-size: 12px; color: var(--ink-2)">{legend}</div>
            {find_v}{table}{spikes}{markers}{plain}{zoom_v}
            <details>
                <summary style="cursor: pointer; font-size: 13px; font-weight: 600">{sum_label}</summary>
                <div style="margin-top: 10px">{full}</div>
                <div style="display: flex; gap: 18px; flex-wrap: wrap; align-items: flex-start">{smith}{dtf}</div>
            </details>
        </div>
    }
}

#[component]
fn History(
    scans: Vec<ScanItem>,
    sel: RwSignal<Option<i64>>,
    pick: Callback<i64>,
    err: RwSignal<String>,
    reload: Callback<()>,
) -> impl IntoView {
    let all = RwSignal::new(false);
    let list: Vec<ScanItem> = scans.into_iter().rev().collect();
    let n = list.len();
    let list = StoredValue::new(list);
    view! {
        <div style="display: flex; flex-direction: column">
            <span class="ss-label" style="padding: 4px 0 6px">"All scans"</span>
            {move || { let l = list.get_value(); let take = if all.get() { l.len() } else { 5 }; l.into_iter().take(take).map(|s| {
                let (s1, s2, s3, s4) = (s.clone(), s.clone(), s.clone(), s.clone());
                let sid = s.id;
                let del = move || { let s = s4.clone(); spawn_local(async move {
                    if confirm(Ask { title: "Delete this scan?".into(), body: Some(format!("{}, at the {}{}. This cannot be undone.", when(&s.taken), s.location, if s.baseline { ". It is the baseline the others are compared with" } else { "" })), action: Some("Delete".into()), danger: true }).await {
                        act(err, async move { vna::remove_scan(s.id).await.map_err(es)?; reload.srun(()); Ok(()) }).await;
                    } }); };
                view! { <div style=move || format!("display: flex; align-items: center; gap: 10px; flex-wrap: wrap; min-height: 34px; border-top: 1px solid var(--line); font-size: 12px; padding: 0 6px;{}", if sel.get() == Some(sid) { " background: var(--accent-soft)" } else { "" })>
                    <button type="button" class="linkbtn" aria-current=move || (sel.get() == Some(sid)).then(|| "true") on:click=move |_| pick.run(sid) style="font-weight: 600; width: 150px; color: var(--ink); text-align: left; flex: none">{when(&s.taken)}</button>
                    <span class="ss-tag" style="height: 20px">{s.location.clone()}</span>
                    {s.baseline.then(|| view! { <span class="ss-tag ss-info" style="height: 20px">"baseline"</span> })}
                    {(s.cal != "fresh").then(|| view! { <span class="ss-tag ss-warn" title=s.cal_taken.as_ref().map(|c| format!("Calibrated {}", when(c))).unwrap_or_default() style="height: 20px">{if s.cal == "old" { "old calibration" } else { "calibration unknown" }}</span> })}
                    <span style="flex: 1 1 180px; min-width: min(180px, 100%); color: var(--muted)">{s.note.clone()}</span>
                    {(!s.baseline).then(|| view! { <button class="ss-btn" style="height: 24px; padding: 0 8px; font-size: 12px" on:click=move |_| { spawn_local(act(err, async move { vna::set_baseline(s1.id).await.map_err(es)?; reload.srun(()); Ok(()) })); }>"Make baseline"</button> })}
                    <button class="ss-btn" style="height: 24px; padding: 0 8px; font-size: 12px" aria-label=format!("Delete the scan of {}", when(&s2.taken)) on:click=move |_| del()>"Delete"</button>
                </div> } }).collect_view() }}
            {(n > 5).then(|| view! { <button type="button" class="linkbtn" style="align-self: flex-start; padding: 8px 6px; font-size: 12px" on:click=move |_| all.update(|a| *a = !*a)>{move || if all.get() { "Show fewer".to_string() } else { format!("Show all {n}") }}</button> })}
        </div>
    }
}
