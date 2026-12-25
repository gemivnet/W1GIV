//! "Heard by": PSK Reporter receivers that decoded us on this band and mode in the last 30 minutes, as numbers and a map
//! (web/src/components/HeardCard.tsx, HeardMap.tsx). An azimuthal equidistant map centred on the station: every point sits
//! at its true distance and beam heading. SNR as one blue scale, weak light to strong dark; hover for the detail.
use crate::{
    api::psk::{self, Receiver, SNR_STEPS, fmt_snr, snr_color},
    geo::miles,
    topo,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

const R: f64 = std::f64::consts::PI / 180.0;
/// Azimuthal equidistant: (lon, lat) to (x, y) in km from the centre, y up.
fn project(lat0: f64, lon0: f64, lat: f64, lon: f64) -> (f64, f64) {
    let (f0, f, dl) = (lat0 * R, lat * R, (lon - lon0) * R);
    let cosc = f0.sin() * f.sin() + f0.cos() * f.cos() * dl.cos();
    let c = cosc.clamp(-1.0, 1.0).acos();
    let k = if c < 1e-9 { 1.0 } else { c / c.sin() };
    (
        6371.0 * k * f.cos() * dl.sin(),
        6371.0 * k * (f0.cos() * f.sin() - f0.sin() * f.cos() * dl.cos()),
    )
}
const MI: f64 = 1.609344;
/// Ring spacing in km, a round number of miles.
fn nice_ring(km: f64) -> f64 {
    [5000.0, 2500.0, 2000.0, 1000.0, 500.0]
        .iter()
        .find(|m| km / (**m * MI) >= 2.0)
        .copied()
        .unwrap_or(250.0)
        * MI
}

#[component]
pub fn HeardMap(
    lat: f64,
    lon: f64,
    receivers: Vec<Receiver>,
    #[prop(default = 420)] size: i32,
) -> impl IntoView {
    let hover = RwSignal::new(None::<usize>);
    let pts: Vec<Receiver> = receivers
        .into_iter()
        .filter(|r| r.lat.is_some() && r.lon.is_some())
        .collect();
    let far = pts.iter().map(|r| r.km.unwrap_or(0.0)).fold(0.0, f64::max);
    let max_km = (far * 1.15).max(2500.0).min(20000.0);
    let size_f = size as f64;
    let half = size_f / 2.0;
    let s = (half - 14.0) / max_km;
    let xy = move |la: f64, lo: f64| {
        let (x, y) = project(lat, lon, la, lo);
        (half + x * s, half - y * s)
    };
    let mut land = String::new();
    for ring in topo::land_rings() {
        let mut prev_far = true;
        for (lo, la) in ring {
            let (x, y) = project(lat, lon, la, lo);
            let far_now = x.hypot(y) > max_km * 1.6;
            land.push_str(&format!(
                "{}{:.1},{:.1}",
                if prev_far || far_now { 'M' } else { 'L' },
                half + x * s,
                half - y * s
            ));
            prev_far = far_now;
        }
    }
    let step = nice_ring(max_km);
    let ring_kms: Vec<f64> = (0..(max_km / step).floor() as i64)
        .map(|i| (i + 1) as f64 * step)
        .collect();
    let id = format!("clip{size}");
    let mut sorted: Vec<(usize, Receiver)> = pts.iter().cloned().enumerate().collect(); // strongest drawn last, on top
    sorted.sort_by(|a, b| {
        a.1.best
            .unwrap_or(-99.0)
            .partial_cmp(&b.1.best.unwrap_or(-99.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let n_pts = pts.len();
    let pts2 = pts.clone();
    view! {
        <div style=format!("position: relative; width: 100%; max-width: {size}px")>
            <svg viewBox=format!("0 0 {size} {size}") role="img" aria-label=format!("Map of {n_pts} stations that heard us") style="width: 100%; height: auto; display: block">
                <defs><clipPath id=id.clone()><circle cx=half cy=half r=half-14.0 /></clipPath></defs>
                <circle cx=half cy=half r=half-14.0 fill="var(--map-sea)" stroke="var(--map-grid-major)" />
                <g clip-path=format!("url(#{id})")>
                    <path d=land fill="none" stroke="var(--map-coast)" stroke-width="0.8" />
                    {ring_kms.iter().map(|k| view! { <circle cx=half cy=half r=k * s fill="none" stroke="var(--map-grid-major)" stroke-dasharray="3 3" /> }).collect_view()}
                    {[0.0, 45.0, 90.0, 135.0].iter().map(|a| { let t = a * R; let r = half - 14.0; view! { <line x1=half - r * t.sin() y1=half + r * t.cos() x2=half + r * t.sin() y2=half - r * t.cos() stroke="var(--map-grid)" /> } }).collect_view()}
                    {sorted.into_iter().map(|(i, r)| { let (x, y) = xy(r.lat.unwrap(), r.lon.unwrap()); let label = format!("{} {}, best {}", r.call, r.km.map(miles).unwrap_or("distance unknown".into()), fmt_snr(r.best));
                        view! { <circle cx=x cy=y r=move || if hover.get() == Some(i) { 7 } else { 5 } fill=snr_color(r.best) stroke="var(--map-edge)" stroke-width="2"
                            on:mouseenter=move |_| hover.set(Some(i)) on:mouseleave=move |_| hover.set(None) on:focus=move |_| hover.set(Some(i)) on:blur=move |_| hover.set(None) tabindex="0" aria-label=label style="cursor: default" /> } }).collect_view()}
                </g>
                {ring_kms.iter().map(|k| view! { <text x=half + 3.0 y=half - k * s - 3.0 font-size="9" fill="var(--map-text)" style="font-family: var(--font-mono)">{format!("{} mi", n((k / MI).round() as i64))}</text> }).collect_view()}
                {["N", "E", "S", "W"].iter().enumerate().map(|(i, c)| { let t = i as f64 * 90.0 * R; let r = half - 5.0; view! { <text x=half + r * t.sin() y=half - r * t.cos() + 3.5 font-size="10" font-weight="600" fill="var(--muted)" text-anchor="middle">{*c}</text> } }).collect_view()}
                <circle cx=half cy=half r="5" fill="var(--map-home)" stroke="var(--map-edge)" stroke-width="2" />
            </svg>
            {move || hover.get().and_then(|i| pts2.get(i).cloned()).map(|h| {
                let (x, y) = xy(h.lat.unwrap(), h.lon.unwrap());
                let (left, top) = (x / size_f * 100.0, y / size_f * 100.0);
                view! { <div role="tooltip" class="ss-panel" style=format!("position: absolute; left: {left}%; top: {top}%; transform: translate({}, -50%); padding: 6px 9px; font-size: 12px; line-height: 1.45; pointer-events: none; white-space: nowrap; z-index: 2", if left > 60.0 { "calc(-100% - 10px)" } else { "10px" })>
                    <div style="font-weight: 700" class="m">{h.call.clone()}" "<span style="font-weight: 400; color: var(--muted)">{h.grid.clone()}</span></div>
                    <div>{match h.km { Some(k) => format!("{} at {}°", miles(k), h.bearing.map(|b| b.to_string()).unwrap_or_default()), None => "no grid".into() }}" · "{h.country.clone()}</div>
                    <div class="m">"best "{fmt_snr(h.best)}" · last "{fmt_snr(h.snr)}" · "{h.reports}"×"</div>
                    <div style="color: var(--muted)">{h.band.to_lowercase()}" "{h.mode.clone()}" · "{utc(&h.at)}" UTC"</div>
                </div> }
            })}
        </div>
    }
}

/// The SNR scale under a map.
#[component]
pub fn SnrLegend() -> impl IntoView {
    view! {
        <div style="display: flex; gap: 10px; flex-wrap: wrap; font-size: 11px; color: var(--muted); align-items: center">
            <span>"Best SNR at their end"</span>
            {SNR_STEPS.iter().map(|(_, c, t)| view! { <span style="display: flex; gap: 4px; align-items: center"><span style=format!("width: 10px; height: 10px; border-radius: 5px; background: {c}")></span>{*t}</span> }).collect_view()}
            <span style="display: flex; gap: 4px; align-items: center"><span style="width: 10px; height: 10px; border-radius: 5px; background: var(--map-home)"></span>"you"</span>
        </div>
    }
}

fn ago_min(iso: Option<&str>) -> String {
    match iso {
        Some(i) => {
            let t = js_sys::Date::parse(i);
            if t.is_nan() {
                "not yet".into()
            } else {
                format!("{} min ago", ((now_ms() - t) / 60000.0).round().max(0.0))
            }
        }
        None => "not yet".into(),
    }
}

/// Whether the server reports what we decode to PSK Reporter (so the stations we hear see us on the map too).
#[component]
fn UploadSwitch() -> impl IntoView {
    let r = use_poll(|| psk::get_upload(), 60_000);
    let now = RwSignal::new(None::<psk::Upload>);
    let err = RwSignal::new(String::new());
    move || {
        let u = now.get().or(r.state.get().data)?;
        let flip = move |e: web_sys::Event| {
            err.set(String::new());
            let on = checked_of(&e);
            spawn_local(async move {
                match psk::set_upload(on).await {
                    Ok(x) => now.sset(Some(x)),
                    Err(e) => err.sset(e.message),
                }
            });
        };
        let note = if !err.get().is_empty() {
            format!("Could not change it: {}", err.get())
        } else if !u.on {
            String::new()
        } else if let Some(e) = &u.last_error {
            format!("Last send failed: {e}")
        } else if let Some(t) = &u.last_sent_at {
            format!(
                "{} sent, last {}{}",
                u.sent,
                ago_min(Some(t)),
                if u.queued > 0 {
                    format!(", {} waiting", u.queued)
                } else {
                    String::new()
                }
            )
        } else if u.queued > 0 {
            format!("{} waiting, sent every 5 minutes", u.queued)
        } else {
            "nothing decoded yet".into()
        };
        Some(
            view! { <label class="ss-check" style="display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--ink-2); flex-wrap: wrap">
            <input type="checkbox" prop:checked=u.on on:change=flip />"Report what I decode to PSK Reporter"
            <span style=format!("color: {}", if u.last_error.is_some() { "var(--warn-ink)" } else { "var(--muted)" })>{note}</span></label> },
        )
    }
}

#[component]
pub fn HeardCard(
    #[prop(optional, into)] band: String,
    #[prop(optional, into)] mode: String,
    #[prop(default = 30)] minutes: i64,
    #[prop(default = true)] map: bool,
    #[prop(default = 340)] size: i32,
    #[prop(optional)] bands: bool,
) -> impl IntoView {
    let (b1, m1) = (band.clone(), mode.clone());
    let r = use_poll(
        move || {
            let (b, m) = (b1.clone(), m1.clone());
            async move { psk::get_psk(minutes, &b, &m).await }
        },
        60_000,
    );
    let (band_c, mode_c) = (band.clone(), mode.clone());
    view! {
        <section class="ss-panel" aria-label="Heard by" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <div style="display: flex; align-items: center; gap: 8px">
                <h2>"Heard by"</h2>{(!band_c.is_empty()).then(|| view! { <span class="ss-tag">{band_c.to_lowercase()}{if mode_c.is_empty() { String::new() } else { format!(" {mode_c}") }}</span> })}<div style="flex: 1"></div>
                <span style="font-size: 12px; color: var(--muted)">"last "{minutes}" min · PSK Reporter"</span>
            </div>
            <UploadSwitch />
            {move || { let st = r.state.get();
                match (st.data, st.error) {
                    (None, Some(_)) => view! { <div style="font-size: 13px; color: var(--warn-ink)">"Could not load PSK Reporter data."</div> }.into_any(),
                    (None, None) => view! { <div style="font-size: 13px; color: var(--muted)">"Loading…"</div> }.into_any(),
                    (Some(d), _) if !d.enabled => view! { <div style="font-size: 13px; color: var(--muted)">"PSK Reporter polling is off on the server."</div> }.into_any(),
                    (Some(d), _) => {
                        let mut top: Vec<Receiver> = d.receivers.iter().filter(|x| x.km.is_some()).cloned().collect();
                        top.sort_by(|a, b| b.km.partial_cmp(&a.km).unwrap_or(std::cmp::Ordering::Equal));
                        let mut seen: Vec<String> = vec![]; top.retain(|x| if seen.contains(&x.call) { false } else { seen.push(x.call.clone()); true }); top.truncate(5);
                        let stats = [("Stations", d.summary.receivers.to_string()), ("Median", fmt_snr(d.summary.median)), ("Best", fmt_snr(d.summary.best)), ("Farthest", d.summary.farthest_km.filter(|k| *k != 0.0).map(miles).unwrap_or("–".into()))];
                        let body: AnyView = if d.summary.receivers == 0 { view! { <div style="font-size: 13px; color: var(--muted)">"Nobody has reported "{d.call.clone()}" here yet. Reports reach PSK Reporter a few minutes after you transmit."</div> }.into_any() } else {
                            let from = d.from.clone().filter(|f| f.lat.is_some());
                            view! {
                                {from.filter(|_| map).map(|f| view! { <HeardMap lat=f.lat.unwrap() lon=f.lon.unwrap_or(0.0) receivers=d.receivers.clone() size=size /> })}
                                {map.then(|| view! { <SnrLegend /> })}
                                {(bands && !d.bands.is_empty()).then(|| view! { <table class="ss-table" style="font-size: 12px"><thead><tr><th>"Band"</th><th>"Stations"</th><th>"Median"</th><th>"Best"</th><th style="text-align: right">"Farthest"</th></tr></thead>
                                    <tbody>{d.bands.iter().map(|b| view! { <tr><td style="font-weight: 600">{b.band.to_lowercase()}</td><td class="m">{b.receivers}</td><td class="m">{fmt_snr(b.median)}</td><td class="m">{fmt_snr(b.best)}</td><td class="m" style="text-align: right">{b.farthest_km.filter(|k| *k != 0.0).map(miles).unwrap_or_default()}</td></tr> }).collect_view()}</tbody></table> })}
                                <div class="ss-label">"Farthest"</div>
                                <div style="display: flex; flex-direction: column; gap: 4px; font-size: 12px">
                                    {top.iter().map(|x| view! { <div style="display: flex; gap: 8px"><span class="m" style="font-weight: 600; width: 78px">{x.call.clone()}</span><span style="flex: 1; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap">{x.country.clone()}</span><span class="m">{miles(x.km.unwrap())}</span><span class="m" style="width: 52px; text-align: right">{fmt_snr(x.best)}</span></div> }).collect_view()}
                                </div> }.into_any() };
                        view! {
                            <div style="display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px">
                                {stats.into_iter().map(|(k, v)| view! { <div><div class="ss-label">{k}</div><div class="m" style="font-size: 17px; font-weight: 600">{v}</div></div> }).collect_view()}
                            </div>
                            {body}
                            <div style="font-size: 11px; color: var(--muted)">"Checked "{ago_min(d.ok_at.as_deref())}", every 10 minutes."{d.error.clone().map(|e| format!(" Last try failed: {e}"))}</div>
                        }.into_any()
                    }
                } }}
        </section>
    }
}
