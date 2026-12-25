//! Satellites: real pass predictions for the live station (CelesTrak elements, SGP4 on the server), the sky plot drawn from
//! each pass's computed track, the countdown from the browser clock, and uplink/downlink from the SatNOGS DB with Doppler
//! from the range rate. Arming Doppler tracking retunes the rig over rigctld from AOS to LOS (/api/sats/track)
//! (web/src/screens/Satellites.tsx). Nothing here arms, keys or moves a radio except the two buttons React has: Arm
//! Doppler tracking (only from 15 minutes before AOS, only with a computer controlled active rig) and Stop / nudges.
use crate::{
    api::{self, reminders as rm, rigs, sats::*},
    components::logpass::LogPass,
    router::query_state,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

const HOURS: i64 = 12;
/// Same as the server's doppler.ts ARM_LEAD_MS.
const ARM_LEAD_MS: f64 = 15.0 * 60_000.0;
const LOCKED: &str =
    "Manual tuning and the scanner are locked until the pass ends or you stop tracking.";
const MIN_EL: [(&str, &str); 4] = [("0", "Any"), ("15", "15°"), ("30", "30°"), ("45", "45°")];
// In use: the server's curated list of FM and linear satellites people actually work (sats.ts activeSet).
const MODES: [(&str, &str); 4] = [
    ("use", "In use"),
    ("fm", "FM"),
    ("linear", "Linear"),
    ("all", "All"),
];
fn shows(mode: &str, p: &SatPass) -> bool {
    match mode {
        "use" => p.active && p.kind != "Other",
        "fm" => p.kind == "FM",
        "linear" => p.kind == "Linear",
        _ => true,
    }
}
const DIRS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
fn dir(az: f64) -> &'static str {
    DIRS[(((az / 45.0 + 0.5).floor() as i64).rem_euclid(8)) as usize]
}
fn hhmm(iso: &str) -> String {
    iso.chars().skip(11).take(5).collect()
}
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// How long ago an ISO time was, in words.
fn ago_h(iso: &Option<String>, now: f64) -> String {
    let Some(iso) = iso.as_ref().filter(|s| !s.is_empty()) else {
        return "never".into();
    };
    let h = (now - js_sys::Date::parse(iso)) / 3_600_000.0;
    if h < 1.0 {
        "within the hour".into()
    } else if h < 24.0 {
        format!("{} h ago", h.floor())
    } else {
        format!("{} d ago", (h / 24.0).floor())
    }
}
/// Hz as the design writes frequencies: 436.795 (nominal) or 436.805.0 (tuned, to 100 Hz).
fn mhz(hz: f64) -> String {
    format!("{:.3}", hz / 1e6)
}
fn tuned(hz: f64) -> String {
    let h = js_round(hz / 100.0) as i64;
    format!(
        "{}.{:03}.{}",
        h.div_euclid(10000),
        h.div_euclid(10) % 1000,
        h % 10
    )
}
/// +1.2 / −0.4, rounded first so a tiny negative never shows as "−0" (it shows as "0").
fn signed(n: f64, digits: usize) -> String {
    let r: f64 = format!("{:.*}", digits, n).parse().unwrap_or(0.0);
    format!(
        "{}{:.*}",
        if r > 0.0 {
            "+"
        } else if r < 0.0 {
            "−"
        } else {
            ""
        },
        digits,
        r.abs()
    )
}
/// Sky position (az, el) to plot coordinates: zenith in the middle, horizon on the outer ring, north up.
fn xy(az: f64, el: f64) -> (f64, f64) {
    let r = 108.0 * (90.0 - el.max(0.0)) / 90.0;
    let a = az * std::f64::consts::PI / 180.0;
    (120.0 + r * a.sin(), 120.0 - r * a.cos())
}
/// Where the satellite is now along the track, if the pass is in progress.
fn live_at(track: &[TrackPoint], now: f64) -> Option<(f64, f64)> {
    let ts: Vec<f64> = track.iter().map(|x| js_sys::Date::parse(&x.t)).collect();
    let i = ts.iter().position(|x| *x > now)?;
    if i == 0 {
        return None;
    }
    let (a, b) = (&track[i - 1], &track[i]);
    let f = (now - ts[i - 1]) / (ts[i] - ts[i - 1]);
    let daz = ((b.az - a.az + 540.0).rem_euclid(360.0)) - 180.0;
    Some((
        (a.az + daz * f + 360.0).rem_euclid(360.0),
        a.el + (b.el - a.el) * f,
    ))
}
fn nstr(x: f64) -> String {
    format!("{x}")
}

#[component]
fn SkyPlot(p: SatPass, track: Vec<TrackPoint>, now: Signal<f64>) -> impl IntoView {
    let pts: Vec<(f64, f64)> = track.iter().map(|s| xy(s.az, s.el)).collect();
    let d = pts
        .iter()
        .enumerate()
        .map(|(i, (x, y))| format!("{}{:.1} {:.1}", if i > 0 { 'L' } else { 'M' }, x, y))
        .collect::<Vec<_>>()
        .join(" ");
    let (rx, ry) = pts[0];
    let (sx, sy) = pts[pts.len() - 1];
    let (px, py) = xy(p.max_az, p.max_el);
    let label = format!(
        "Sky plot: {} rises in the {}, peaks at {} degrees, sets in the {}",
        p.sat,
        dir(p.aos_az),
        js_round(p.max_el),
        dir(p.los_az)
    );
    view! {
        <svg viewBox="0 0 240 240" role="img" aria-label=label style="width: 240px; height: 240px; flex: none; max-width: 100%">
            <circle cx="120" cy="120" r="108" fill="var(--map-sea)" stroke="var(--line-strong)" />
            <circle cx="120" cy="120" r="72" fill="none" stroke="var(--map-grid-major)" />
            <circle cx="120" cy="120" r="36" fill="none" stroke="var(--map-grid-major)" />
            <path d="M120 12V228 M12 120H228" stroke="var(--map-grid-major)" />
            <g font-size="11" fill="var(--muted)" font-family="Inter,system-ui"><text x="116" y="10">"N"</text><text x="230" y="124">"E"</text><text x="116" y="239">"S"</text><text x="0" y="124">"W"</text></g>
            <path d=d fill="none" stroke="var(--data-blue)" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" />
            <circle cx=nstr(rx) cy=nstr(ry) r="5" fill="var(--data-green)" />
            <circle cx=nstr(sx) cy=nstr(sy) r="5" fill="var(--surface)" stroke="var(--muted)" stroke-width="2" />
            <circle cx=nstr(px) cy=nstr(py) r="4" fill="var(--data-blue)" />
            {move || live_at(&track, now.get()).map(|(az, el)| { let (cx, cy) = xy(az, el); view! { <circle cx=nstr(cx) cy=nstr(cy) r="7" fill="none" stroke="var(--data-blue)" stroke-width="2.5"><title>{format!("Now: {}° az, {}° el", js_round(az), js_round(el))}</title></circle> } })}
        </svg>
    }
}

#[component]
fn LinkCard(
    label: &'static str,
    l: Option<LinkInfo>,
    p: SatPass,
    track: Option<Vec<TrackPoint>>,
    now: Signal<f64>,
    up: bool,
) -> impl IntoView {
    view! {
        <section class="ss-panel" aria-label=label style="padding: 16px 18px; display: flex; flex-direction: column; gap: 8px">
            <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap"><span class="ss-label">{label}</span><div style="flex: 1"></div>{l.as_ref().and_then(|l| l.mode.clone()).filter(|m| !m.is_empty()).map(|m| view! { <span class="ss-tag ss-good">{m}</span> })}</div>
            {move || {
                // During the pass: the Doppler right now. Before it: what to tune at AOS. Until the path has loaded, the nominal frequency stands in.
                let now = now.get();
                let (aos, los) = (js_sys::Date::parse(&p.aos), js_sys::Date::parse(&p.los));
                let (rr, rate) = match &track { Some(t) => range_rate_at(t, now.max(aos).min(los)), None => (0.0, 0.0) };
                let at = if now < aos { "at AOS" } else { "now" };
                let f = l.as_ref().map_or(0.0, |l| doppler(l.hz, rr, up));
                // How fast the Doppler moves, Hz/s, from the change in range rate (km/s per second).
                let drift = l.as_ref().map_or(0.0, |l| (if up { 1.0 } else { -1.0 }) * l.hz * rate * 1000.0 / 299_792_458.0);
                let big = match &l { Some(l) => if track.is_some() { tuned(f) } else { mhz(l.hz) }, None => String::new() };
                let small = match &l {
                    Some(l) => format!("Nominal {}{}{}", mhz(l.hz), match (l.low_hz, l.high_hz) { (Some(lo), Some(hi)) if lo != 0.0 && hi != 0.0 => format!(" ({} to {})", mhz(lo), mhz(hi)), _ => String::new() },
                        if track.is_some() { format!(" · Doppler {} kHz {at} · drifting {} Hz/s", signed((f - l.hz) / 1000.0, 1), signed(drift, 0)) } else { String::new() }),
                    None => "No transponder data".to_string(),
                };
                view! { <div class="m" style="font-size: 30px; font-weight: 500; letter-spacing: -0.02em">{big}</div><div style="font-size: 12px; color: var(--muted)">{small}</div> }
            }}
        </section>
    }
}

fn track_label(s: &str) -> (&'static str, &'static str) {
    match s {
        "waiting" => ("Armed, waiting for AOS", "ss-tag ss-info"),
        "tracking" => ("Tracking", "ss-tag ss-good"),
        "done" => ("Pass over", "ss-tag"),
        "stopped" => ("Stopped", "ss-tag"),
        _ => ("Stopped on an error", "ss-tag ss-bad"),
    }
}

/// What the Doppler tracker is doing to the rig right now.
#[component]
fn TrackPanel(t: TrackState, reload: Callback<()>) -> impl IntoView {
    let (l, cls) = track_label(&t.status);
    let side = |label: &str, s: &Option<TrackSide>| {
        s.as_ref().map(|s| view! {
        <div style="display: flex; flex-direction: column; gap: 2px">
            <span class="ss-label">{label.to_string()}{s.mode.as_ref().filter(|m| !m.is_empty()).map(|m| format!(" · {m}")).unwrap_or_default()}</span>
            <span class="m" style="font-size: 18px; font-weight: 600">{format!("{:.4}", s.hz / 1e6)}</span>
            <span style="font-size: 12px; color: var(--muted)">{if s.hz - s.nominal_hz >= 0.0 { "+" } else { "" }}{format!("{:.2}", (s.hz - s.nominal_hz) / 1000.0)}" kHz from "{format!("{:.4}", s.nominal_hz / 1e6)}{if s.set.is_none() && t.status == "tracking" { " · not set" } else { "" }}</span>
        </div> })
    };
    let off = t.offset_hz;
    let nudge = move |d: f64| {
        spawn_local(async move {
            let _ = track_offset(off + d).await;
            reload.srun(());
        })
    };
    let is_tracking = t.status == "waiting" || t.status == "tracking";
    let sub = if t.status == "waiting" {
        format!(
            "AOS {} UTC, LOS {} UTC, peak {}°",
            hhmm(&t.aos),
            hhmm(&t.los),
            js_round(t.max_el)
        )
    } else if let Some(el) = t.el {
        format!(
            "Az {}° · El {}° · {} updates",
            t.az.map(nstr).unwrap_or_default(),
            nstr(el),
            t.updates
        )
    } else {
        String::new()
    };
    view! {
        <section class="ss-panel" aria-label="Doppler tracking" style="padding: 14px 18px; display: flex; gap: 20px; flex-wrap: wrap; align-items: center">
            <div style="display: flex; flex-direction: column; gap: 4px">
                <div style="display: flex; gap: 8px; align-items: center"><span style="font-weight: 700">{t.sat.clone()}</span><span class=cls>{l}</span></div>
                <span style="font-size: 12px; color: var(--muted)">{sub}</span>
            </div>
            {side("Receive", &t.down)}
            {(t.split != Some(false)).then(|| side("Transmit", &t.up))}
            {t.up.is_some().then(|| view! {
                <div style="display: flex; flex-direction: column; gap: 4px">
                    <span class="ss-label">"Passband offset "{if off >= 0.0 { "+" } else { "" }}{nstr(off)}" Hz"</span>
                    <span style="display: flex; gap: 4px">{[-1000.0, -100.0, 100.0, 1000.0].into_iter().map(|d| view! { <button class="ss-btn" type="button" style="height: 26px; padding: 0 8px; font-size: 12px" on:click=move |_| nudge(d)>{if d > 0.0 { "+" } else { "" }}{nstr(d)}</button> }).collect_view()}</span>
                </div> })}
            <div style="flex: 1"></div>
            {(t.tx == Some(true) && is_tracking).then(|| view! { <span class="ss-tag ss-warn">"Holding while you transmit"</span> })}
            {t.error.clone().or(t.note.clone()).filter(|s| !s.is_empty()).map(|m| view! { <span style=format!("font-size: 12px; color: {}; max-width: 360px", if t.error.is_some() { "var(--warn-ink)" } else { "var(--ink-2)" })>{m}</span> })}
            {is_tracking.then(|| view! { <button class="ss-btn" type="button" on:click=move |_| { spawn_local(async move { let _ = track_stop().await; reload.srun(()); }); }>"Stop"</button> })}
        </section>
    }
}

#[component]
pub fn Satellites() -> impl IntoView {
    let passes_q = use_load(|| passes(HOURS, 0));
    let sats_q = use_load(|| list());
    let now = RwSignal::new(now_ms());
    let (el_q, set_min_el) = query_state("el", "15");
    let min_el = Memo::new(move |_| {
        let q = el_q.get();
        if MIN_EL.iter().any(|x| x.0 == q) {
            q.parse::<f64>().unwrap_or(15.0)
        } else {
            15.0
        }
    });
    let (mode_q, set_mode) = query_state("mode", "use");
    let mode_f = Memo::new(move |_| {
        let q = mode_q.get();
        if MODES.iter().any(|x| x.0 == q) {
            q
        } else {
            "use".to_string()
        }
    });
    let sel_id = RwSignal::new(None::<String>);
    let link_sel = RwSignal::new(None::<(i64, usize)>);
    let set_note = |t: String| say(t, Tone::Info);
    let track = RwSignal::new(None::<TrackState>);
    let load_track = Callback::new(move |_: ()| {
        spawn_local(async move {
            if let Ok(r) = track_get().await {
                track.sset(r.track);
            }
        });
    });
    let is_tracking = Memo::new(move |_| tracking(&track.get()));
    Effect::new(move |_| {
        let t = is_tracking.get();
        load_track.run(());
        every(if t { 1000 } else { 10_000 }, move || load_track.run(()));
    });
    let rem = use_load(|| rm::settings());
    let perm = RwSignal::new(rm::notify_state());
    let ask_perm = move || {
        spawn_local(async move {
            if rm::notify_state() != "unsupported" {
                if let Ok(p) = web_sys::Notification::request_permission() {
                    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
                }
            }
            perm.sset(rm::notify_state());
        });
    };
    let rigs_q = use_load(|| rigs::list());
    let no_ctl = Memo::new(move |_| {
        rigs_q
            .state
            .get()
            .data
            .map(|l| rigs::rig_control_why(l.iter().find(|x| x.active)))
            .unwrap_or_default()
    });
    every(1000, move || now.set(now_ms()));
    // Refetch every 5 minutes so the window keeps moving and fresh elements are picked up.
    every(5 * 60_000, move || passes_q.reload());

    let shown = Memo::new(move |_| {
        let n = now.get();
        let (me, mf) = (min_el.get(), mode_f.get());
        passes_q
            .state
            .get()
            .data
            .map(|r| {
                r.passes
                    .into_iter()
                    .filter(|p| js_sys::Date::parse(&p.los) > n && p.max_el >= me && shows(&mf, p))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    let sel = Memo::new(move |_| {
        let l = shown.get();
        let id = sel_id.get();
        l.iter()
            .find(|p| Some(&p.id) == id.as_ref())
            .cloned()
            .or_else(|| l.first().cloned())
    });
    let sel_key = Memo::new(move |_| sel.get().map(|p| p.id));
    let si = Memo::new(move |_| {
        let s = sel.get()?;
        sats_q
            .state
            .get()
            .data?
            .sats
            .into_iter()
            .find(|x| x.norad == s.norad)
    });
    // The path of the picked pass only
    let track_q = use_load(move || {
        let s = sel_key.get().and_then(|_| sel.get_untracked());
        async move {
            match s {
                Some(p) => track_path(p.norad, &p.aos).await.map(Some),
                None => Ok(None),
            }
        }
    });
    let drawn = Memo::new(move |_| {
        let (s, t) = (sel.get()?, track_q.state.get().data.flatten()?);
        (!t.track.is_empty()
            && (js_sys::Date::parse(&t.track[0].t) - js_sys::Date::parse(&s.aos)).abs() < 180_000.0
            && t.id.starts_with(&format!("{}-", s.norad)))
        .then(|| t.track)
    });
    // within 2 min: a fresh set of elements moves the predicted AOS by a few seconds
    let reminder_of = move |p: &SatPass| {
        rem.state.get().data.and_then(|d| {
            d.sats.into_iter().find(|x| {
                x.norad == p.norad
                    && (js_sys::Date::parse(&x.aos) - js_sys::Date::parse(&p.aos)).abs() < 120_000.0
            })
        })
    };
    let remind = move |p: SatPass| {
        let set = reminder_of(&p);
        if set.is_none() && perm.get_untracked() == "default" {
            ask_perm();
        }
        let denied = perm.get_untracked() == "denied";
        spawn_local(async move {
            let r = match &set {
                Some(s) => rm::remove_sat(s.id).await.map(|_| ()),
                None => rm::add_sat(p.norad, &p.sat, &p.aos, &p.los, 5)
                    .await
                    .map(|_| ()),
            };
            match r {
                Ok(()) => {
                    rem.reload();
                    set_note(if set.is_some() {
                        format!("Reminder for the {} pass removed.", p.sat)
                    } else {
                        format!(
                            "You will get a notification 5 min before {} rises{}.",
                            p.sat,
                            if denied {
                                ", once notifications are allowed for this site"
                            } else {
                                ""
                            }
                        )
                    });
                }
                Err(e) => set_note(format!("Could not save the reminder: {}", e.message)),
            }
        });
    };
    let remind_a = remind.clone();
    let set_rems = Memo::new(move |_| {
        let n = now.get();
        let mut v: Vec<_> = rem
            .state
            .get()
            .data
            .map(|d| d.sats)
            .unwrap_or_default()
            .into_iter()
            .filter(|x| js_sys::Date::parse(&x.los) > n)
            .collect();
        v.sort_by(|a, b| a.aos.cmp(&b.aos));
        v
    });
    let loggable = Memo::new(move |_| {
        let sn = sel.get().map(|s| s.norad);
        let mut v: Vec<SatInfo> = sats_q
            .state
            .get()
            .data
            .map(|d| d.sats)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| {
                s.primary.as_ref().map_or(false, |p| p.uplink.is_some())
                    && (s.active || Some(s.norad) == sn)
                    && s.kind != "Other"
            })
            .collect();
        v.sort_by(|a, b| a.sat.cmp(&b.sat));
        v
    });
    // AO-7 and a few others carry more than one voice link: Doppler tracking follows the one picked
    let voice = Memo::new(move |_| {
        si.get()
            .and_then(|s| {
                s.primary
                    .clone()
                    .map(|p| std::iter::once(p).chain(s.also.clone()).collect::<Vec<_>>())
            })
            .unwrap_or_default()
    });
    let lk_i = Memo::new(move |_| {
        let v = voice.get();
        let n = sel.get().map(|s| s.norad);
        match link_sel.get() {
            Some((nn, i)) if Some(nn) == n && i < v.len() => i,
            _ => 0,
        }
    });
    let lk = Memo::new(move |_| voice.get().get(lk_i.get()).cloned());
    let in_pass = Memo::new(move |_| {
        sel.get()
            .map_or(false, |s| js_sys::Date::parse(&s.aos) <= now.get())
    });
    // The server arms only within 15 min of AOS, so the rig stays free for the operator until then
    let arm_from = Memo::new(move |_| {
        sel.get()
            .map_or(0.0, |s| js_sys::Date::parse(&s.aos) - ARM_LEAD_MS)
    });
    let too_early = Memo::new(move |_| sel.get().is_some() && now.get() < arm_from.get());
    let arm_note = move || {
        if sel.get().is_some() {
            format!(
                "Doppler tracking can be armed from {} UTC, 15 minutes before AOS. The rig stays yours until then.",
                hhmm(
                    &js_sys::Date::new(&arm_from.get().into())
                        .to_iso_string()
                        .as_string()
                        .unwrap_or_default()
                )
            )
        } else {
            String::new()
        }
    };
    let tracking_sel = move || {
        tracking(&track.get())
            && track
                .get()
                .map_or(false, |t| Some(t.norad) == sel.get().map(|s| s.norad))
    };

    let empty = move || {
        let me = min_el.get();
        let mut e = format!(
            "No passes {}for these satellites in the next {HOURS} hours.",
            if me > 0.0 {
                format!("above {me}° ")
            } else {
                String::new()
            }
        );
        if let Some(r) = passes_q.state.get().data {
            if r.grid.as_deref().unwrap_or("").is_empty() {
                e = "No live station with a grid in stations.yaml, so there is nowhere to predict passes for.".into();
            } else if r.tle_updated.is_none() {
                e = match &r.error {
                    Some(x) if !x.is_empty() => format!("No orbital elements yet: {x}"),
                    _ => {
                        "No orbital elements yet. They load from CelesTrak when the server starts."
                            .into()
                    }
                };
            }
        }
        e
    };
    let el_opts = pairs(&MIN_EL);
    let mode_opts = pairs(&MODES);
    let bell = move |p: SatPass| {
        let p2 = p.clone();
        let (p3, p4, p5) = (p.clone(), p.clone(), p.clone());
        let remind = remind.clone();
        view! {
        <button type="button" aria-pressed=move || reminder_of(&p2).is_some().to_string()
            aria-label=move || format!("{}: {} at {} UTC", if reminder_of(&p3).is_some() { "Remove the reminder" } else { "Remind me 5 minutes before" }, p3.sat, hhmm(&p3.aos))
            title=move || if reminder_of(&p4).is_some() { "Reminder set. Click to remove it." } else { "Remind me 5 minutes before" }
            on:click=move |_| remind(p5.clone())
            style=move || format!("width: 36px; height: 36px; border: 0; background: none; cursor: pointer; display: flex; align-items: center; justify-content: center; color: {}; flex: none", if reminder_of(&p).is_some() { "var(--accent-ink)" } else { "var(--line-strong)" })>
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9a6 6 0 0 1 12 0c0 6 2 7 2 7H4s2-1 2-7z M10 20a2 2 0 0 0 4 0" /></svg>
        </button> }
    };
    view! {
        <style>"@media (max-width: 820px) { .sat-passes { flex: 1 1 100% !important; } .sat-list { max-height: none !important; overflow-y: visible !important; } }"</style>
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Satellites"</h1>
            <span style="font-size: 14px; color: var(--muted)">{move || { let r = passes_q.state.get().data; format!("Passes over {} · elements updated {}", r.as_ref().and_then(|r| r.grid.clone()).filter(|g| !g.is_empty()).unwrap_or_else(|| "your grid".into()), ago_h(&r.and_then(|r| r.tle_updated), now.get())) }}</span>
            <div style="flex: 1"></div>
            <span style="display: inline-flex; align-items: center; gap: 6px"><span class="ss-label">"Peak at least"</span><Seg label="Lowest peak elevation" value=Signal::derive(move || nstr(min_el.get())) options=el_opts on_change=set_min_el /></span>
            <span style="display: inline-flex; align-items: center; gap: 6px"><span class="ss-label">"Satellites"</span><Seg label="Satellites" value=Signal::derive(move || mode_f.get()) options=mode_opts on_change=set_mode /></span>
        </header>
        {move || track.get().filter(|t| t.status != "stopped").map(|t| view! { <TrackPanel t=t reload=load_track /> })}
        {move || { let d = rem.state.get().data; let has_grid = passes_q.state.get().data.map_or(false, |r| r.grid.as_deref().map_or(false, |g| !g.is_empty())); (d.is_some() && has_grid).then(|| { let l = set_rems.get(); view! {
            <div class="soft" style="padding: 8px 12px; font-size: 13px; display: flex; gap: 8px; align-items: center; flex-wrap: wrap">
                {if l.is_empty() { view! { <span>"No pass reminders set. The bell beside a pass reminds you 5 minutes before it rises."</span> }.into_any() } else { view! {
                    <span style="font-weight: 600">"Reminders"</span>
                    {l.into_iter().map(|x| { let id = x.id; let sat = x.sat.clone(); view! { <span class="ss-tag ss-info" style="padding-right: 3px">{x.sat.clone()}" "{hhmm(&x.aos)}" UTC "<button type="button" aria-label=format!("Remove the reminder for {sat}") on:click=move |_| { spawn_local(async move { let _ = rm::remove_sat(id).await; rem.reload(); }); } style="border: 0; background: none; cursor: pointer; color: inherit; font: inherit; padding: 0 5px">"×"</button></span> } }).collect_view()}
                }.into_any() }}
            </div> } }) }}
        <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
            <section class="ss-panel sat-passes" aria-label="Upcoming passes" style="flex: 0 1 330px; min-width: min(280px, 100%); padding: 12px 14px; display: flex; flex-direction: column; gap: 2px">
                <div style="display: flex; align-items: center; padding: 2px 2px 8px"><h2>"Next "{HOURS}" hours"</h2></div>
                {move || { let s = passes_q.state.get(); (s.loading && s.data.is_none() && s.error.is_none()).then(|| view! { <Loading what="Predicting passes" /> }) }}
                {move || passes_q.state.get().error.map(|e| view! { <Failed error=e retry=passes_q.reloader() /> })}
                {move || (passes_q.state.get().data.is_some() && shown.get().is_empty()).then(|| view! { <div class="ss-empty">{empty()}</div> })}
                <div class="sat-list" style="display: flex; flex-direction: column; gap: 2px; max-height: min(760px, calc(100vh - 170px)); overflow-y: auto">
                    {move || { let cur = sel_key.get(); shown.get().into_iter().map(|p| {
                        let on = Some(&p.id) == cur.as_ref();
                        let id = p.id.clone();
                        let upcoming = js_sys::Date::parse(&p.aos) > now.get();
                        let big = if p.max_el >= 45.0 { "var(--good-ink)" } else if p.max_el >= 25.0 { "var(--ink)" } else { "var(--muted)" };
                        view! { <div style=format!("display: flex; align-items: center; border-radius: 8px; flex: none; background: {}", if on { "var(--accent-soft)" } else { "transparent" })>
                            <button type="button" aria-pressed=on.to_string() on:click=move |_| sel_id.set(Some(id.clone()))
                                style="flex: 1; min-width: 0; display: flex; align-items: center; gap: 12px; padding: 9px 4px 9px 10px; border: 0; font: inherit; text-align: left; cursor: pointer; color: var(--ink); background: transparent">
                                <div style="width: 46px"><div class="m" style="font-size: 13px; font-weight: 600">{hhmm(&p.aos)}</div><div style="font-size: 11px; color: var(--muted)">"UTC"</div></div>
                                <div style="flex: 1; min-width: 0"><div style="font-size: 13px; font-weight: 600">{p.sat.clone()}</div><div style="font-size: 12px; color: var(--muted)">{if p.mode.is_empty() { "No transmitter data".to_string() } else { p.mode.clone() }}" · "{js_round(p.duration_s / 60.0)}" min"</div></div>
                                <span class="m" title="Highest point of the pass" style=format!("font-size: 13px; font-weight: 600; color: {big}")>{js_round(p.max_el)}"°"</span>
                            </button>
                            {if upcoming { bell(p.clone()).into_any() } else { view! { <span style="width: 36px; flex: none"></span> }.into_any() }}
                        </div> }
                    }).collect_view() }}
                </div>
            </section>
            {move || sel.get().map(|s| {
                let s_a = s.clone(); let s_b = s.clone(); let s_c = s.clone(); let s_d = s.clone(); let s_e = s.clone(); let s_f = s.clone();
                let norad = s.norad;
                let remind_a = remind_a.clone();
                view! {
                <div style="flex: 1 1 620px; min-width: 0; display: flex; flex-direction: column; gap: 16px">
                    <section class="ss-panel" aria-label=format!("{} pass", s.sat) style="padding: 18px 20px; display: flex; gap: 24px; flex-wrap: wrap; align-items: center">
                        {move || match drawn.get() { Some(t) => view! { <SkyPlot p=s_a.clone() track=t now=now.into() /> }.into_any(),
                            None => view! { <div style="width: 240px; height: 240px; max-width: 100%">{match track_q.state.get().error { Some(e) => view! { <Failed error=e retry=track_q.reloader() /> }.into_any(), None => view! { <Loading /> }.into_any() }}</div> }.into_any() }}
                        <div style="flex: 1; min-width: min(260px, 100%); display: flex; flex-direction: column; gap: 12px">
                            <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap"><span style="font-size: 24px; font-weight: 700; letter-spacing: -0.01em">{s.sat.clone()}</span>
                                {move || { let v = voice.get(); if v.len() > 1 { view! { <select class="ss-input" aria-label="Transponder" style="width: auto; max-width: 100%" on:change=move |e| link_sel.set(Some((norad, value_of(&e).parse().unwrap_or(0))))>{v.iter().enumerate().map(|(i, x)| view! { <option value=i.to_string() selected=move || lk_i.get() == i>{x.description.clone()}</option> }).collect_view()}</select> }.into_any() }
                                    else { lk.get().map(|l| view! { <span class="ss-tag" style="white-space: normal; height: auto; min-height: 22px; padding: 3px 8px">{l.description.clone()}</span> }).into_any() } }}</div>
                            <div style="display: flex; gap: 24px; flex-wrap: wrap">
                                <div><div class="ss-label">{move || if in_pass.get() { "LOS" } else { "AOS" }}</div><div style="display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap"><span class="m" style="font-size: 26px; font-weight: 600">{let s = s_b.clone(); move || { let ip = in_pass.get(); countdown(((js_sys::Date::parse(if ip { &s.los } else { &s.aos }) - now.get()) / 1000.0).round().max(0.0) as i64) }}</span><span class="m" style="font-size: 15px; color: var(--ink-2)">{let s = s_b.clone(); move || format!("{} UTC", hhmm(if in_pass.get() { &s.los } else { &s.aos }))}</span></div></div>
                                <div><div class="ss-label">{move || if in_pass.get() { "Rose at" } else { "Rises" }}</div><div class="m" style="font-size: 18px; font-weight: 600; padding-top: 8px">{let s = s_c.clone(); move || format!("{}{}° {}", if in_pass.get() { format!("{} · ", hhmm(&s.aos)) } else { String::new() }, nstr(s.aos_az), dir(s.aos_az))}</div></div>
                                <div><div class="ss-label">"Peak"</div><div class="m" style="font-size: 18px; font-weight: 600; padding-top: 8px">{js_round(s.max_el)}"° · "{hhmm(&s.tca)}</div></div>
                                <div><div class="ss-label">"Length"</div><div class="m" style="font-size: 18px; font-weight: 600; padding-top: 8px">{js_round(s.duration_s / 60.0)}" min"</div></div>
                            </div>
                            <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                                {let s = s_d.clone(); move || if tracking_sel() {
                                    view! { <button class="ss-btn" on:click=move |_| { spawn_local(async move { match track_stop().await { Ok(_) => load_track.srun(()), Err(e) => say(e.message, Tone::Info) } }); }>"Stop Doppler tracking"</button> }.into_any()
                                } else {
                                    // Arming is the one thing on this page that can move a radio (from AOS, over rigctld): the server also holds it to 15 minutes before AOS.
                                    let s = s.clone();
                                    view! { <button class="ss-btn ss-btn-primary" disabled=move || !no_ctl.get().is_empty() || too_early.get() title=move || { let n = no_ctl.get(); if !n.is_empty() { n } else if too_early.get() { arm_note() } else { String::new() } }
                                        on:click=move |_| { let (s, link) = (s.clone(), lk.get_untracked().map(|l| l.description)); let ip = in_pass.get_untracked();
                                            spawn_local(async move { match track_arm(s.norad, &s.aos, link.as_deref()).await {
                                                Ok(t) => { track.sset(Some(t)); say(if ip { format!("Doppler tracking armed for {}: the rig follows it from now to LOS at {} UTC. {LOCKED}", s.sat, hhmm(&s.los)) } else { format!("Doppler tracking armed for {}: the rig follows it from AOS at {} UTC to LOS. {LOCKED}", s.sat, hhmm(&s.aos)) }, Tone::Info); }
                                                Err(e) => say(if e.message.starts_with("busy:") { e.message.clone() } else { format!("Not armed: {}", e.message) }, Tone::Info),
                                            } }); }>"Arm Doppler tracking"</button> }.into_any() }}
                                {let s = s_e.clone(); move || (!in_pass.get()).then(|| { let (s1, s2, s3) = (s.clone(), s.clone(), s.clone()); view! { <button class="ss-btn" aria-pressed=move || reminder_of(&s1).is_some().to_string() on:click=move |_| remind_a(s2.clone())>{move || if reminder_of(&s3).is_some() { "Reminder set · remove" } else { "Remind me 5 min before" }}</button> } })}
                                {move || { let n = no_ctl.get(); (n.is_empty() && too_early.get() && !tracking_sel()).then(|| view! { <span style="font-size: 12px; color: var(--muted); flex-basis: 100%">{arm_note()}</span> }) }}
                                {move || { let n = no_ctl.get(); (!n.is_empty() && !tracking_sel()).then(|| view! { <span style="font-size: 12px; color: var(--muted); flex-basis: 100%">{n}</span> }) }}
                            </div>
                        </div>
                    </section>
                    {move || { let l = lk.get(); let tr = drawn.get(); let p = s_f.clone(); view! {
                        <div style="display: grid; grid-template-columns: repeat(auto-fit,minmax(min(260px, 100%),1fr)); gap: 16px">
                            <LinkCard label="Uplink" l=l.as_ref().and_then(|x| x.uplink.clone()) p=p.clone() track=tr.clone() now=now.into() up=true />
                            <LinkCard label="Downlink" l=l.as_ref().and_then(|x| x.downlink.clone()) p=p track=tr now=now.into() up=false />
                        </div> } }}
                    <div style="font-size: 12px; color: var(--muted)">{move || { let v = voice.get(); match (lk.get(), v.first()) { (Some(l), Some(f)) if l != *f => format!("Log a pass uses {}. ", f.description), _ => String::new() } }}"Frequencies from the "<a href="https://db.satnogs.org/" target="_blank" rel="noreferrer">"SatNOGS DB"</a>" (CC BY-SA 4.0), updated "{move || ago_h(&sats_q.state.get().data.and_then(|d| d.tx_updated), now.get())}"."</div>
                </div> }
            })}
        </div>
        {move || { let l = loggable.get(); (!l.is_empty()).then(|| view! { <LogPass sats=l start=si.get() /> }) }}
    }
}
