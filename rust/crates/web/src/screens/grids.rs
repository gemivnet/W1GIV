//! Map: what was contacted and what was heard, by grid square, DXCC entity, CQ zone, ITU zone, or US state and Canadian
//! province, over a world map that zooms and drags (web/src/screens/Grids.tsx). Heard comes in two layers, stations WSJT-X
//! decoded here and stations that heard us (PSK Reporter, WSPRnet); places heard but never worked stand out.
use crate::{
    api::{self, digital},
    app::{app, live_station},
    components::calllink::CallLink,
    router::{A, go, query_state},
    topo,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use serde::Deserialize;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Contact {
    id: i64,
    call: String,
    band: String,
    mode: String,
    at: String,
    confirmed: bool,
    lotw: bool,
    qrz: bool,
    clublog: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct HeardCall {
    call: String,
    bands: Vec<String>,
    last: f64,
    best: Option<i64>,
    n: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Heard {
    n: i64,
    calls: Vec<HeardCall>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct HeardSrc {
    rx: Option<Heard>,
    tx: Option<Heard>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Region {
    id: String,
    contacts: Vec<Contact>,
    heard: HeardSrc,
    at: Option<(f64, f64)>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Reply {
    kind: String,
    home: Option<String>,
    regions: Vec<Region>,
    names: BTreeMap<String, String>,
    unplaced: i64,
    total: i64,
    span: String,
}

/// An outline file: labels, and rings as whole hundredths of a degree (lon, lat, ...).
#[derive(Default, Deserialize)]
#[serde(default)]
struct OutlineFile {
    labels: BTreeMap<String, (f64, f64)>,
    regions: BTreeMap<String, Vec<Vec<i64>>>,
}
/// The outline file drawn: one path per region, and all of them as one.
struct Shapes {
    labels: BTreeMap<String, (f64, f64)>,
    paths: BTreeMap<String, String>,
    lines: String,
}

const KINDS: [(&str, &str, &str, &str); 5] = [
    ("grid", "Grid squares", "grid", "grids"),
    ("dxcc", "DXCC", "entity", "entities"),
    ("cq", "CQ zones", "CQ zone", "CQ zones"),
    ("itu", "ITU zones", "ITU zone", "ITU zones"),
    (
        "state",
        "States and provinces",
        "state or province",
        "states and provinces",
    ),
];
const SPANS: [(&str, &str); 4] = [
    ("1d", "24 h"),
    ("7d", "7 days"),
    ("90d", "90 days"),
    ("all", "All"),
];
const BANDS: [&str; 16] = [
    "160M", "80M", "60M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M", "2M", "1.25M",
    "70CM", "33CM", "23CM",
];
const VIA: [(&str, &str); 4] = [
    ("both", "Either"),
    ("lotw", "LoTW"),
    ("qrz", "QRZ"),
    ("clublog", "Club Log"),
];
const VIA_KEY: &str = "map.via";
fn via_name(v: &str) -> &'static str {
    match v {
        "lotw" => "LoTW",
        "qrz" => "QRZ",
        "clublog" => "Club Log match",
        _ => "LoTW or QRZ",
    }
}
/// A region's contacts confirm it when one of them is confirmed by the choice (the Both choice was taken off on
/// 2026-12-21; a browser that remembered it shows Either).
fn confirms(cs: &[&Contact]) -> bool {
    cs.iter().any(|c| c.confirmed)
}
fn region_name(kind: &str, id: &str, names: &BTreeMap<String, String>) -> String {
    match kind {
        "cq" => format!("CQ zone {id}"),
        "itu" => format!("ITU zone {id}"),
        _ => names.get(id).cloned().unwrap_or_else(|| id.to_string()),
    }
}

// ── the map: degrees, longitude by latitude, drawn a little taller so the middle latitudes look right ──
const K: f64 = 1.3;
fn yy(lat: f64) -> f64 {
    (90.0 - lat) * K
}
fn xx(lon: f64) -> f64 {
    lon + 180.0
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
const FULL: View = View {
    x: 0.0,
    y: 8.0 * K,
    w: 360.0,
    h: 150.0 * K,
};
fn views() -> [(&'static str, &'static str, View); 3] {
    [
        ("world", "World", FULL),
        (
            "na",
            "North America",
            View {
                x: 45.0,
                y: yy(62.0),
                w: 85.0,
                h: 42.0 * K,
            },
        ),
        (
            "eu",
            "Europe",
            View {
                x: 165.0,
                y: yy(66.0),
                w: 66.0,
                h: 34.0 * K,
            },
        ),
    ]
}
const FIELD: &str = "ABCDEFGHIJKLMNOPQR";
/// South-west corner of a 4-character grid.
fn corner(g: &str) -> (f64, f64) {
    let c: Vec<char> = g.chars().collect();
    let f = |i: usize| {
        c.get(i)
            .and_then(|ch| FIELD.find(*ch))
            .map(|p| p as f64)
            .unwrap_or(-1.0)
    };
    let d = |i: usize| {
        c.get(i)
            .and_then(|ch| ch.to_digit(10))
            .map(|v| v as f64)
            .unwrap_or(f64::NAN)
    };
    (f(0) * 20.0 - 180.0 + d(2) * 2.0, f(1) * 10.0 - 90.0 + d(3))
}
const C_CONFIRMED: &str = "var(--map-confirmed)";
const C_WORKED: &str = "var(--map-worked)";
const C_OTHER: &str = "var(--map-other)";
const C_RX: &str = "var(--map-rx)";
const C_TX: &str = "var(--map-tx)";
const C_NOW: &str = "var(--map-now)";

/// A ring that steps over the date line carries on past 180 degrees, and is drawn again one turn over.
fn ring_path(pts: &[(f64, f64)]) -> String {
    let mut off = 0.0;
    let xs: Vec<f64> = pts
        .iter()
        .enumerate()
        .map(|(i, (lo, _))| {
            let step = if i > 0 { lo - pts[i - 1].0 } else { 0.0 };
            if step > 180.0 {
                off -= 360.0;
            } else if step < -180.0 {
                off += 360.0;
            }
            lo + off
        })
        .collect();
    // one that goes all the way round (Antarctica) is closed along the pole
    let round = off.abs() > 180.0;
    let draw = |by: f64| -> String {
        let mut s = String::new();
        for (i, x) in xs.iter().enumerate() {
            s.push_str(&format!(
                "{}{:.2},{:.2}",
                if i > 0 { 'L' } else { 'M' },
                xx(x + by),
                yy(pts[i].1)
            ));
        }
        if round {
            s.push_str(&format!(
                "V{}H{}",
                yy(-90.0),
                xx(xs.first().copied().unwrap_or(0.0) + by)
            ));
        }
        s.push('Z');
        s
    };
    let lo = xs.iter().cloned().fold(f64::INFINITY, f64::min);
    let hi = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let mut out = draw(0.0);
    if hi > 180.01 {
        out.push_str(&draw(-360.0));
    }
    if lo < -180.01 {
        out.push_str(&draw(360.0));
    }
    out
}
fn shapes_of(f: OutlineFile) -> Shapes {
    let paths: BTreeMap<String, String> = f
        .regions
        .iter()
        .map(|(id, rings)| {
            (
                id.clone(),
                rings
                    .iter()
                    .map(|r| {
                        ring_path(
                            &(0..r.len() / 2)
                                .map(|i| (r[2 * i] as f64 / 100.0, r[2 * i + 1] as f64 / 100.0))
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<String>(),
            )
        })
        .collect();
    let lines = paths.values().cloned().collect::<String>();
    Shapes {
        labels: f.labels,
        paths,
        lines,
    }
}
impl PartialEq for Shapes {
    fn eq(&self, o: &Self) -> bool {
        std::ptr::eq(self, o)
    }
}
thread_local! {
    static OUTLINES: RefCell<BTreeMap<String, Arc<Shapes>>> = RefCell::new(BTreeMap::new());
    static BASE: RefCell<Option<Rc<(String, String)>>> = const { RefCell::new(None) };
}
async fn outlines(kind: &str) -> api::ApiResult<Arc<Shapes>> {
    let name = if kind == "state" { "states" } else { kind };
    if let Some(s) = OUTLINES.with(|o| o.borrow().get(name).cloned()) {
        return Ok(s);
    }
    let f: OutlineFile = api::get(&format!("/maps/{name}.json")).await?;
    let s = Arc::new(shapes_of(f));
    OUTLINES.with(|o| o.borrow_mut().insert(name.to_string(), s.clone()));
    Ok(s)
}
/// The land and the borders between countries, drawn once.
fn map_paths() -> Rc<(String, String)> {
    BASE.with(|b| {
        b.borrow_mut()
            .get_or_insert_with(|| {
                let land: String = topo::land_rings().iter().map(|r| ring_path(r)).collect();
                let line = |pts: &Vec<(f64, f64)>| {
                    pts.iter()
                        .enumerate()
                        .map(|(i, (lo, la))| {
                            format!(
                                "{}{:.2},{:.2}",
                                if i > 0 && (lo - pts[i - 1].0).abs() < 180.0 {
                                    'L'
                                } else {
                                    'M'
                                },
                                xx(*lo),
                                yy(*la)
                            )
                        })
                        .collect::<String>()
                };
                let borders: String = topo::border_lines().iter().map(line).collect();
                Rc::new((land, borders))
            })
            .clone()
    })
}
fn clamp(v: View) -> View {
    let w = v.w.max(12.0).min(360.0);
    let h = v.h * (w / v.w);
    View {
        w,
        h,
        x: v.x.min(360.0 - w).max(0.0),
        y: v.y.min((180.0 * K - h).max(0.0)).max(0.0),
    }
}
fn zoomed(v: View, k: f64, fx: f64, fy: f64) -> View {
    let w = (v.w * k).max(12.0).min(360.0);
    let h = v.h * (w / v.w);
    clamp(View {
        x: v.x + fx * (v.w - w),
        y: v.y + fy * (v.h - h),
        w,
        h,
    })
}

#[derive(Clone, PartialEq)]
struct Mark {
    id: String,
    color: &'static str,
    title: String,
    opacity: Option<f64>,
    at: Option<(f64, f64)>,
}
struct Drag {
    x: f64,
    y: f64,
    v: View,
    moved: bool,
    id: i32,
}

#[component]
fn MapSvg(
    kind: Memo<String>,
    shapes: Memo<Option<Arc<Shapes>>>,
    view: RwSignal<View>,
    marks: Memo<Vec<Mark>>,
    home: Memo<Option<String>>,
    picked: Signal<String>,
    on_pick: Callback<String>,
    label: Memo<String>,
) -> impl IntoView {
    let svg = NodeRef::<leptos::svg::Svg>::new();
    let drag: Arc<Mutex<Option<Drag>>> = Arc::new(Mutex::new(None));
    let base = map_paths();
    let (land, borders) = (base.0.clone(), base.1.clone());
    // the wheel zooms about the pointer, and the page does not scroll
    Effect::new(move |_| {
        let Some(el) = svg.get() else { return };
        let target: web_sys::EventTarget = (*el).clone().into();
        let el2 = web_sys::Element::from((*el).clone());
        listen(&target, "wheel", move |e: web_sys::WheelEvent| {
            e.prevent_default();
            let r = el2.get_bounding_client_rect();
            let (fx, fy) = (
                (e.client_x() as f64 - r.left()) / r.width(),
                (e.client_y() as f64 - r.top()) / r.height(),
            );
            let k = (e.delta_y() * 0.0015).max(-0.5).min(0.5).exp();
            view.update(|v| *v = zoomed(*v, k, fx, fy));
        });
    });
    let close = Memo::new(move |_| view.get().w < 100.0);
    let near = Memo::new(move |_| view.get().w < 90.0);
    let thin = move || view.get().w / 1400.0;
    let font = move || (view.get().w * 0.02).min(5.0).max(1.0);
    let pick = {
        let drag = drag.clone();
        move |id: String| {
            if !drag.lock().unwrap().as_ref().map_or(false, |d| d.moved) {
                on_pick.run(id);
            }
        }
    };
    let (pick_a, pick_b) = (pick.clone(), pick.clone());
    let (d1, d2, d3, d4, d5) = (
        drag.clone(),
        drag.clone(),
        drag.clone(),
        drag.clone(),
        drag.clone(),
    );
    let grid_lines = move || {
        if kind.get() != "grid" || !close.get() {
            return String::new();
        }
        let v = view.get();
        let mut s = String::new();
        for x in (0..=180)
            .map(|i| i * 2)
            .filter(|x| x % 20 != 0 && (*x as f64) >= v.x - 2.0 && (*x as f64) <= v.x + v.w)
        {
            s.push_str(&format!("M{x},0V{}", 180.0 * K));
        }
        for l in (0..=180)
            .filter(|l| l % 10 != 0 && (*l as f64 * K) >= v.y - K && (*l as f64 * K) <= v.y + v.h)
        {
            s.push_str(&format!("M0,{}H360", l as f64 * K));
        }
        s
    };
    let major: String = (0..19)
        .map(|i| format!("M{},0V{}M0,{}H360", i * 20, 180.0 * K, (i * 10) as f64 * K))
        .collect();
    view! {
        <svg node_ref=svg viewBox=move || { let v = view.get(); format!("{} {} {} {}", v.x, v.y, v.w, v.h) } role="img" aria-label=move || label.get()
            style=move || { let v = view.get(); format!("display: block; width: 100%; aspect-ratio: {} / {}; background: var(--map-sea); border-radius: var(--radius-lg); cursor: grab; touch-action: none", v.w, v.h) }
            on:pointerdown=move |e: web_sys::PointerEvent| { *d1.lock().unwrap() = Some(Drag { x: e.client_x() as f64, y: e.client_y() as f64, v: view.get_untracked(), moved: false, id: e.pointer_id() }); }
            on:pointermove=move |e: web_sys::PointerEvent| {
                let mut g = d2.lock().unwrap();
                let Some(d) = g.as_mut() else { return };
                if d.id != e.pointer_id() { return; }
                let Some(el) = svg.get_untracked() else { return };
                let (dx, dy) = (e.client_x() as f64 - d.x, e.client_y() as f64 - d.y);
                if !d.moved && dx.hypot(dy) < 5.0 { return; }
                if !d.moved { d.moved = true; let _ = web_sys::Element::from((*el).clone()).set_pointer_capture(e.pointer_id()); }
                let r = web_sys::Element::from((*el).clone()).get_bounding_client_rect();
                let v0 = d.v;
                view.set(clamp(View { x: v0.x - dx / r.width() * v0.w, y: v0.y - dy / r.height() * v0.h, ..v0 }));
            }
            on:pointerup=move |_| { let d = d3.clone(); let cur = d.lock().unwrap().as_ref().map(|x| x.id); after(0, move || { if d.lock().unwrap().as_ref().map(|x| x.id) == cur { *d.lock().unwrap() = None; } }); }
            on:pointercancel=move |_| { *d4.lock().unwrap() = None; }
            on:pointerleave=move |_| { let moved = d5.lock().unwrap().as_ref().map_or(false, |d| d.moved); if !moved { *d5.lock().unwrap() = None; } }>
            <path d=land fill="var(--map-land)" stroke="var(--map-coast)" stroke-width=move || thin().to_string() />
            <path d=borders fill="none" stroke="var(--map-border)" stroke-width=move || thin().to_string() />
            {move || { let pick_a = pick_a.clone(); let major = major.clone(); (kind.get() == "grid").then(move || view! {
                <path d=grid_lines.clone() stroke="var(--map-grid)" stroke-width=move || (thin() * 0.8).to_string() fill="none" pointer-events="none" />
                <path d=major.clone() stroke="var(--map-grid-major)" stroke-width=move || thin().to_string() fill="none" pointer-events="none" />
                {(0..18usize).flat_map(|i| (0..18usize).map(move |j| (i, j))).map(|(i, j)| view! {
                    <text x=(i * 20 + 10).to_string() y=move || (yy((j * 10) as f64 - 85.0) + font() * 0.35).to_string() font-size=move || font().to_string() font-weight="600" fill="var(--map-text)" opacity="0.45" text-anchor="middle" pointer-events="none">{format!("{}{}", &FIELD[i..i + 1], &FIELD[j..j + 1])}</text>
                }).collect_view()}
                {move || marks.get().into_iter().map(|m| {
                    let (cx, cy) = corner(&m.id); let (x, y) = (xx(cx), yy(cy + 1.0));
                    let (id, id2, id3) = (m.id.clone(), m.id.clone(), m.id.clone());
                    let pick = pick_a.clone();
                    let color = m.color; let txt = if color == C_OTHER { "var(--map-strong)" } else { "var(--map-on-fill)" };
                    view! { <g on:click=move |_| pick(id.clone()) style="cursor: pointer">
                        <title>{m.title.clone()}</title>
                        <rect x=x.to_string() y=y.to_string() width="2" height=K.to_string() fill=color fill-opacity=m.opacity.unwrap_or(0.85).to_string()
                            stroke=move || if picked.get() == id2 { "var(--ink)" } else { "var(--map-edge)" } stroke-width=move || (if picked.get() == id3 { thin() * 3.0 } else { thin() }).to_string() />
                        {let idt = m.id.clone(); move || near.get().then(|| view! { <text x=(x + 1.0).to_string() y=(y + K / 2.0 + 0.19).to_string() font-size="0.55" font-weight="700" fill=txt text-anchor="middle" pointer-events="none">{idt.clone()}</text> })}
                    </g> }
                }).collect_view()}
                {move || home.get().map(|h| { let (cx, cy) = corner(&h); view! { <rect x=xx(cx).to_string() y=yy(cy + 1.0).to_string() width="2" height=K.to_string() fill="none" stroke="var(--map-home)" stroke-width=move || (thin() * 2.5).max(0.12).to_string() pointer-events="none" /> } })}
            }) }}
            {move || (kind.get() != "grid").then(|| shapes.get().map(|sh| {
                let k = kind.get();
                let sh2 = sh.clone(); let labels: Vec<(String, (f64, f64))> = sh.labels.iter().map(|(a, b)| (a.clone(), *b)).collect(); let (k1, k3) = (k.clone(), k.clone());
                let pick = pick_b.clone();
                view! {
                    {marks.get().into_iter().filter_map(|m| {
                        let id = m.id.clone(); let (id2, id3) = (id.clone(), id.clone());
                        let pick = pick.clone();
                        let stroke = move || if picked.get() == id2 { "var(--ink)" } else { "var(--map-edge)" };
                        if let Some(d) = sh.paths.get(&m.id) {
                            return Some(view! { <path d=d.clone() fill=m.color fill-opacity=m.opacity.unwrap_or(0.75).to_string() stroke=stroke stroke-width=move || (if picked.get() == id3 { thin() * 3.0 } else { thin() }).to_string() on:click=move |_| pick(id.clone()) style="cursor: pointer"><title>{m.title.clone()}</title></path> }.into_any());
                        }
                        // an entity too small for an outline: a dot where the country file puts it
                        let at = m.at?;
                        Some(view! { <circle cx=xx(at.0).to_string() cy=yy(at.1).to_string() r=move || (view.get().w / 260.0).max(0.25).to_string() fill=m.color stroke=stroke stroke-width=move || (thin() * 1.5).to_string() on:click=move |_| pick(id.clone()) style="cursor: pointer"><title>{m.title.clone()}</title></circle> }.into_any())
                    }).collect_view()}
                    {(!sh2.lines.is_empty() && k1 != "dxcc").then(|| view! { <path d=sh2.lines.clone() fill="none" stroke=if k1 == "state" { "var(--map-region)" } else { "var(--map-zone)" } stroke-width=move || (thin() * if k1 == "state" { 1.0 } else { 1.3 }).to_string() pointer-events="none" /> })}
                    {let k2 = k3; move || (k2 == "cq" || k2 == "itu" || (k2 == "state" && close.get())).then(|| labels.iter().map(|(id, (lon, lat))| {
                        let lon = *lon; let lat = *lat;
                        let text = if k2 == "state" { id.chars().skip(3).collect::<String>() } else { id.clone() };
                        let st = k2 == "state";
                        view! { <text x=xx(lon).to_string() y=move || (yy(lat) + font() * 0.35).to_string() font-size=move || (if st { font() * 0.6 } else { font() }).to_string() font-weight="700" fill="var(--map-strong)" opacity="0.6" text-anchor="middle" pointer-events="none">{text}</text> }
                    }).collect_view())}
                    {move || home.get().and_then(|h| sh.paths.get(&h).cloned()).map(|d| view! { <path d=d fill="none" stroke="var(--map-home)" stroke-width=move || (thin() * 2.5).max(0.12).to_string() pointer-events="none" /> })}
                }
            }))}
        </svg>
    }
}

fn key(c: &'static str, label: String, boxed: &'static str) -> impl IntoView {
    view! { <span style="display: inline-flex; gap: 6px; align-items: center"><span style=format!("width: 14px; height: 10px; border-radius: 2px; background: {c}; box-sizing: border-box; {boxed}")></span>{label}</span> }
}
fn heard_line(h: &HeardCall) -> String {
    let iso = iso_string(h.last as f64);
    format!(
        "{}, {}{}",
        h.bands
            .iter()
            .map(|b| band(b))
            .collect::<Vec<_>>()
            .join(", "),
        ago(Some(&iso)),
        h.best
            .map(|b| format!(", best {}{b} dB", if b > 0 { "+" } else { "" }))
            .unwrap_or_default()
    )
}
fn some_calls(h: &Option<Heard>, label: &str) -> Option<String> {
    h.as_ref().map(|h| {
        format!(
            "{label}: {}{}",
            h.calls
                .iter()
                .take(5)
                .map(|c| c.call.clone())
                .collect::<Vec<_>>()
                .join(", "),
            if h.n > 5 {
                format!(" and {} more", h.n - 5)
            } else {
                String::new()
            }
        )
    })
}

#[component]
pub fn Grids() -> impl IntoView {
    let a = app();
    let narrow = use_narrow();
    let (kind_q, set_kind) = query_state("map", "grid");
    let (station, set_station) = query_state("station", "");
    let (band_q, set_band) = query_state("band", "");
    let (picked, set_picked) = query_state("grid", "");
    let (heard_q, set_heard) = query_state("heard", "");
    let (span_q, set_span) = query_state("span", "7d");
    let kind = Memo::new(move |_| {
        let k = kind_q.get();
        if KINDS.iter().any(|x| x.0 == k) {
            k
        } else {
            "grid".to_string()
        }
    });
    let meta = Memo::new(move |_| {
        let k = kind.get();
        *KINDS.iter().find(|x| x.0 == k).unwrap()
    });
    let span = Memo::new(move |_| {
        let s = span_q.get();
        if SPANS.iter().any(|x| x.0 == s) {
            s
        } else {
            "7d".to_string()
        }
    });
    let layers = Memo::new(move |_| {
        heard_q
            .get()
            .split(',')
            .filter(|s| *s == "rx" || *s == "tx")
            .map(String::from)
            .collect::<Vec<_>>()
    });
    let toggle = move |s: &'static str| {
        let l = layers.get_untracked();
        set_heard.run(if l.iter().any(|x| x == s) {
            l.into_iter()
                .filter(|x| x != s)
                .collect::<Vec<_>>()
                .join(",")
        } else {
            l.into_iter()
                .chain([s.to_string()])
                .collect::<Vec<_>>()
                .join(",")
        });
    };
    let band_sel = Memo::new(move |_| {
        let b = band_q.get();
        if BANDS.contains(&b.as_str()) {
            b
        } else {
            String::new()
        }
    });
    let via = RwSignal::new(
        local_get(VIA_KEY)
            .filter(|v| VIA.iter().any(|x| x.0 == v))
            .unwrap_or_else(|| "both".into()),
    );
    let pick_via = Callback::new(move |v: String| {
        local_set(VIA_KEY, &v);
        via.set(v);
    });
    let q = use_load(move || {
        let (k, st, b, sp, h, v) = (
            kind.get(),
            station.get(),
            band_sel.get(),
            span.get(),
            layers.get().join(","),
            via.get(),
        );
        async move {
            api::get::<Reply>(&format!(
                "/api/maps{}",
                api::query(&[
                    ("kind", k),
                    ("span", sp),
                    ("heard", h),
                    ("via", v),
                    ("station", st),
                    ("band", b)
                ])
            ))
            .await
        }
    });
    let sq = use_load(move || {
        let k = kind.get();
        async move {
            if k == "grid" {
                Ok(None)
            } else {
                outlines(&k).await.map(Some)
            }
        }
    });
    // on the air: who WSJT-X hears, from the advice the Digital page uses (for the live station's log only)
    let air = use_poll(|| digital::advice(), 10_000);
    let view_sig = RwSignal::new(if kind.get_untracked() == "state" {
        views()[1].2
    } else {
        FULL
    });
    let d = Memo::new(move |_| q.state.get().data.filter(|r| r.kind == kind.get()));
    let shapes = Memo::new(move |_| {
        if kind.get() == "grid" {
            None
        } else {
            sq.state.get().data.flatten()
        }
    });
    let on = move |r: &Region| -> Vec<Contact> {
        let b = band_sel.get();
        r.contacts
            .iter()
            .filter(|c| b.is_empty() || c.band == b)
            .cloned()
            .collect()
    };
    let air_band = Memo::new(move |_| {
        air.state
            .get()
            .data
            .map(|a| a.band.to_uppercase())
            .unwrap_or_default()
    });
    // heard now and never contacted (grid map, with a band picked: not contacted on it, and only while the radio is there)
    let now = Memo::new(move |_| {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let b = band_sel.get();
        if kind.get() == "grid" && station.get().is_empty() && (b.is_empty() || b == air_band.get())
        {
            if let Some(ad) = air.state.get().data {
                for (call, c) in &ad.calls {
                    if let Some(g) = &c.grid {
                        if g.have == "no" || (!b.is_empty() && g.have == "other-band") {
                            m.entry(g.g.clone()).or_default().push(call.clone());
                        }
                    }
                }
            }
        }
        m
    });
    let tally = Memo::new(move |_| {
        let Some(d) = d.get() else { return vec![] };
        let mut t: Vec<(String, BTreeSet<String>)> = vec![];
        for r in &d.regions {
            for c in &r.contacts {
                match t.iter_mut().find(|x| x.0 == c.band) {
                    Some(x) => {
                        x.1.insert(r.id.clone());
                    }
                    None => t.push((c.band.clone(), BTreeSet::from([r.id.clone()]))),
                }
            }
        }
        let mut v: Vec<(String, usize)> = t.into_iter().map(|(b, s)| (b, s.len())).collect();
        v.sort_by_key(|(b, _)| BANDS.iter().position(|x| x == b).unwrap_or(99));
        v
    });
    // (marks, regions heard but never contacted)
    let built = Memo::new(move |_| {
        let Some(d) = d.get() else {
            return (vec![], 0usize);
        };
        let (k, b, v, now) = (kind.get(), band_sel.get(), via.get(), now.get());
        let mut marks: Vec<Mark> = vec![];
        let mut heard_new = 0;
        for r in &d.regions {
            let cs = on(r);
            let name = region_name(&k, &r.id, &d.names);
            let heard_text = [
                some_calls(&r.heard.rx, "heard here"),
                some_calls(&r.heard.tx, "heard you"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; ");
            let (rx, tx) = (r.heard.rx.is_some(), r.heard.tx.is_some());
            if k == "grid" && now.contains_key(&r.id) && cs.is_empty() {
                continue;
            }
            if !cs.is_empty() {
                let refs: Vec<&Contact> = cs.iter().collect();
                let mut calls: Vec<String> = vec![];
                for c in &cs {
                    if !calls.contains(&c.call) {
                        calls.push(c.call.clone());
                    }
                }
                let mut bs: Vec<String> = vec![];
                for c in &cs {
                    let n = band(&c.band);
                    if !bs.contains(&n) {
                        bs.push(n);
                    }
                }
                marks.push(Mark {
                    id: r.id.clone(),
                    at: r.at,
                    color: if confirms(&refs) {
                        C_CONFIRMED
                    } else {
                        C_WORKED
                    },
                    opacity: None,
                    title: format!(
                        "{name}: {} ({}){}",
                        calls.into_iter().take(6).collect::<Vec<_>>().join(", "),
                        bs.join(", "),
                        if heard_text.is_empty() {
                            String::new()
                        } else {
                            format!("; {heard_text}")
                        }
                    ),
                });
            } else if rx || tx {
                heard_new += 1;
                marks.push(Mark {
                    id: r.id.clone(),
                    at: r.at,
                    color: if rx { C_RX } else { C_TX },
                    opacity: None,
                    title: format!(
                        "{name}: {}; {heard_text}",
                        if b.is_empty() {
                            "never contacted".to_string()
                        } else {
                            format!("not contacted on {}", band(&b))
                        }
                    ),
                });
            } else if !r.contacts.is_empty() {
                marks.push(Mark {
                    id: r.id.clone(),
                    at: r.at,
                    color: C_OTHER,
                    opacity: Some(0.7),
                    title: format!("{name}: contacted, but not on {}", band(&b)),
                });
            }
        }
        for (grid, calls) in &now {
            marks.push(Mark {
                id: grid.clone(),
                at: None,
                color: C_NOW,
                opacity: None,
                title: format!("{grid}: new, heard now: {}", calls.join(", ")),
            });
        }
        (marks, heard_new)
    });
    let marks = Memo::new(move |_| built.get().0);
    let counts = Memo::new(move |_| {
        let Some(d) = d.get() else { return (0, 0) };
        let v = via.get();
        let cnt = d.regions.iter().filter(|r| !on(r).is_empty()).count();
        let conf = d
            .regions
            .iter()
            .filter(|r| {
                let cs = on(r);
                confirms(&cs.iter().collect::<Vec<_>>())
            })
            .count();
        (cnt, conf)
    });
    let heard_on = Memo::new(move |_| station.get().is_empty() && !layers.get().is_empty());
    let home = Memo::new(move |_| d.get().and_then(|d| d.home));
    let label = Memo::new(move |_| {
        format!(
            "World map of {}: {} contacted{}",
            meta.get().3,
            counts.get().0,
            if heard_on.get() {
                format!(", {} heard and not contacted", built.get().1)
            } else {
                String::new()
            }
        )
    });
    let zoom = move |k: f64| view_sig.update(|v| *v = zoomed(*v, k, 0.5, 0.5));
    let find = move |_| {
        local_set(
            "digital.looking",
            if band_sel.get_untracked().is_empty() {
                "grid"
            } else {
                "gridband"
            },
        );
        go("/digital");
    };
    let live_name = move || {
        live_station(&a.stations.get(), &local_today())
            .map(|l| format!(" ({})", l.name))
            .unwrap_or_default()
    };
    let stations_opts = move || {
        let live = live_station(&a.stations.get(), &local_today()).map(|l| l.id);
        a.stations.get().into_iter().filter(|s| Some(&s.id) != live.as_ref()).map(|s| view! { <option value=s.id.clone() selected=move || station.get() == s.id>{format!("{} · {}", s.name, s.grid)}</option> }).collect_view()
    };
    let via_opts: Vec<(String, String)> = VIA
        .iter()
        .map(|x| (x.0.to_string(), x.1.to_string()))
        .collect();
    let span_opts: Vec<(String, String)> = SPANS
        .iter()
        .map(|x| (x.0.to_string(), x.1.to_string()))
        .collect();
    let so = StoredValue::new(span_opts.clone());
    let kind_opts: Vec<(String, String)> = KINDS
        .iter()
        .map(|k| (k.0.to_string(), k.1.to_string()))
        .collect();
    let area_opts: Vec<(String, String)> = views()
        .iter()
        .map(|v| (v.0.to_string(), v.1.to_string()))
        .collect();
    let on_kind = Callback::new(move |v: String| {
        set_kind.run(v.clone());
        set_picked.run(String::new());
        let cur = view_sig.get_untracked();
        if v == "state" && cur == FULL {
            view_sig.set(views()[1].2);
        } else if v != "state" && cur == views()[1].2 {
            view_sig.set(FULL);
        }
    });
    let area_value = Signal::derive(move || {
        let v = view_sig.get();
        views()
            .iter()
            .find(|x| x.2 == v)
            .map(|x| x.0.to_string())
            .unwrap_or_default()
    });
    let sel = move || {
        let p = picked.get();
        if p.is_empty() {
            return None;
        }
        let d = d.get()?;
        let r = d.regions.iter().find(|r| r.id == p).cloned();
        Some((
            region_name(&kind.get(), &p, &d.names),
            p.clone(),
            r.clone().map(|r| r.contacts).unwrap_or_default(),
            r.map(|r| r.heard).unwrap_or_default(),
            now.get().get(&p).cloned().unwrap_or_default(),
            d.span.clone(),
        ))
    };
    view! {
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"Map"</h1>
            <label class="ss-btn" style="padding-right: 6px"><span style="color: var(--muted)">"Contacts from"</span>
                <select aria-label="Station" on:change=move |e| set_station.run(value_of(&e)) style="border: 0; background: transparent; font: inherit; font-size: 13px; font-weight: 500; color: var(--ink); max-width: 220px">
                    <option value="" selected=move || station.get().is_empty()>"Live station"{live_name}</option>
                    {stations_opts}
                    <option value="all" selected=move || station.get() == "all">"Every station"</option>
                </select></label>
            <div style="flex: 1"></div>
            {move || (kind.get() == "grid").then(|| view! { <button type="button" class="ss-btn ss-btn-primary" on:click=find title=if band_sel.get().is_empty() { "Opens Digital showing only stations in a grid you have never contacted on any band" } else { "Opens Digital showing only stations in a grid you have not contacted on the band the radio is on" }>"Look for new grids in FT8"</button> })}
        </header>
        <section class="ss-panel" aria-label="Map" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 12px">
            <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                <Seg label="Map" value=Signal::derive(move || kind.get()) options=kind_opts on_change=on_kind />
                <span style="display: flex; align-items: center; gap: 8px; font-size: 13px; color: var(--muted)" title="Whose confirmations count as confirmed on this map. Either: LoTW or QRZ is enough.">"Confirmed by "<Seg label="Confirmed by" value=via options=via_opts.clone() on_change=pick_via /></span>
                <div style="flex: 1"></div>
                {move || station.get().is_empty().then(|| view! {
                    <span style="font-size: 13px; color: var(--muted)">"Heard"</span>
                    <button type="button" class=move || if layers.get().iter().any(|x| x == "rx") { "ss-btn ss-btn-primary" } else { "ss-btn" } aria-pressed=move || layers.get().iter().any(|x| x == "rx").to_string() on:click=move |_| toggle("rx") title="Stations WSJT-X decoded here">"By me"</button>
                    <button type="button" class=move || if layers.get().iter().any(|x| x == "tx") { "ss-btn ss-btn-primary" } else { "ss-btn" } aria-pressed=move || layers.get().iter().any(|x| x == "tx").to_string() on:click=move |_| toggle("tx") title="Stations that reported hearing you to PSK Reporter or WSPRnet">"Heard me"</button>
                    {move || (!layers.get().is_empty()).then(|| view! { <Seg label="Heard in the last" value=Signal::derive(move || span.get()) options=so.get_value() on_change=set_span /> })}
                })}
            </div>
            {move || {
                let qs = q.state.get(); let ss = sq.state.get(); let k = kind.get();
                if let (true, Some(e)) = (d.get().is_none(), qs.error.clone()) { return view! { <Failed error=e retry=q.reloader() /> }.into_any(); }
                if let (true, Some(e)) = (k != "grid", ss.error.clone()) { return view! { <Failed error=format!("Map outlines: {e}") retry=sq.reloader() /> }.into_any(); }
                if d.get().is_none() || (k != "grid" && shapes.get().is_none()) { return view! { <Loading /> }.into_any(); }
                view! {
                    <div style="display: flex; gap: 6px; flex-wrap: wrap" role="group" aria-label="Band">
                        {move || { let d = d.get().unwrap_or_default(); let all = d.regions.iter().filter(|r| !r.contacts.is_empty()).count(); std::iter::once((String::new(), all)).chain(tally.get()).map(|(b, c)| {
                            let (b1, b2, b3) = (b.clone(), b.clone(), b.clone());
                            view! { <button type="button" class=move || if b1 == band_sel.get() { "ss-btn ss-btn-primary" } else { "ss-btn" } aria-pressed=move || (b2 == band_sel.get()).to_string() on:click=move |_| set_band.run(b3.clone())>{if b.is_empty() { "All bands".to_string() } else { band(&b) }}" "<span class="m">{n(c as i64)}</span></button> }
                        }).collect_view() }}
                    </div>
                    <div style="display: flex; align-items: center; gap: 6px 12px; flex-wrap: wrap">
                        <span><b class="m" style="font-size: 20px">{move || n(counts.get().0 as i64)}</b>" "<span style="font-size: 13px; color: var(--muted)">{move || { let (c, f) = counts.get(); let b = band_sel.get(); format!("{}{}, {} confirmed{}", if c == 1 { meta.get().2 } else { meta.get().3 }, if b.is_empty() { String::new() } else { format!(" on {}", band(&b)) }, n(f as i64), if heard_on.get() { format!(", {} heard but {}", n(built.get().1 as i64), if b.is_empty() { "never contacted".to_string() } else { format!("not contacted on {}", band(&b)) }) } else { String::new() }) }}</span></span>
                        <div style="flex: 1"></div>
                        <Seg label="Area" value=area_value options=area_opts.clone() on_change=Callback::new(move |v: String| { if let Some(x) = views().iter().find(|x| x.0 == v) { view_sig.set(x.2); } }) />
                        <button type="button" class="ss-btn" aria-label="Zoom in" on:click=move |_| zoom(0.6)>"+"</button>
                        <button type="button" class="ss-btn" aria-label="Zoom out" on:click=move |_| zoom(1.0 / 0.6)>"−"</button>
                    </div>
                    <MapSvg kind=kind shapes=shapes view=view_sig marks=marks home=home picked=Signal::derive(move || picked.get()) on_pick=Callback::new(move |id: String| { let cur = picked.get_untracked(); set_picked.run(if id == cur { String::new() } else { id }); }) label=label />
                    <div style="display: flex; gap: 6px 16px; flex-wrap: wrap; font-size: 12px; color: var(--ink-2)">
                        {move || { let v = via.get(); let b = band_sel.get(); let ho = heard_on.get(); let l = layers.get(); let (rx, tx) = (l.iter().any(|x| x == "rx"), l.iter().any(|x| x == "tx")); let k = kind.get(); let m = meta.get(); let d = d.get().unwrap_or_default(); view! {
                            {key(C_CONFIRMED, format!("Confirmed ({})", via_name(&v)), "")}{key(C_WORKED, "Contacted, not confirmed".to_string(), "")}{(!b.is_empty()).then(|| key(C_OTHER, "Contacted on other bands only".into(), ""))}
                            {(ho && rx).then(|| key(C_RX, "Heard here, not contacted".into(), ""))}{(ho && tx).then(|| key(C_TX, (if rx { "Only heard you, not contacted" } else { "Heard you, not contacted" }).to_string(), ""))}
                            {(k == "grid" && station.get().is_empty()).then(|| key(C_NOW, "New, heard now".into(), ""))}{key("transparent", "You".into(), "border: 2px solid var(--map-home)")}
                            {(d.unplaced > 0).then(|| view! { <span style="color: var(--muted)">{n(d.unplaced)}" of "{n(d.total)}" contacts "{if k == "grid" { "have no grid in the log".to_string() } else { format!("could not be placed in a {}", m.2) }}", so they are not on the map."</span> })}
                        } }}
                    </div>
                    {move || (!station.get().is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--muted)">"Heard stations show on the live station's map only: they were heard from where the station is now."</div> })}
                    {move || { let k = kind.get(); (heard_on.get() && k != "grid" && k != "dxcc").then(|| view! { <div style="font-size: 12px; color: var(--muted)">"Heard stations are placed by the grid square they sent, else by callsign. A square near a border can land in the neighbouring "{meta.get().2}"."</div> }) }}
                }.into_any()
            }}
        </section>
        {move || sel().filter(|_| d.get().is_some()).map(|(name, _id, contacts, heard, now_calls, dspan)| {
            let b = band_sel.get(); let k = kind.get();
            let span_label = SPANS.iter().find(|x| x.0 == dspan).map(|x| x.1).unwrap_or("");
            let nc = contacts.len();
            let rows = contacts.iter().map(|c| {
                        let by: Vec<String> = [(c.lotw, "LoTW"), (c.qrz, "QRZ"), (c.clublog, "Club Log")].into_iter().filter(|x| x.0).map(|x| x.1.to_string()).collect();
                        let dt = date(&c.at);
                        view! { <div style="display: flex; gap: 12px; padding: 6px 0; border-top: 1px solid var(--line); font-size: 13px; flex-wrap: wrap"><CallLink call=c.call.clone() /><span>{band(&c.band)}" "{c.mode.clone()}</span><A to=format!("/qso/{}", c.id)>{dt}</A><span class=if c.confirmed { "ss-tag ss-good" } else { "ss-tag" }>{if by.is_empty() { "Not confirmed".to_string() } else { format!("Confirmed: {}", by.join(", ")) }}</span></div> }
                    }).collect_view();
            view! {
                <section class="ss-panel" aria-label=name.clone() style="padding: 14px 16px">
                    <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap"><h2 class=if k == "grid" { "m" } else { "" }>{name.clone()}</h2><span style="font-size: 13px; color: var(--muted)">{if nc > 0 { format!("{} contact{}", n(nc as i64), if nc == 1 { "" } else { "s" }) } else { "Never contacted".to_string() }}</span><div style="flex: 1"></div><button type="button" class="ss-btn" on:click=move |_| set_picked.run(String::new())>"Close"</button></div>
                    {(!now_calls.is_empty()).then(|| view! { <div style="font-size: 13px; padding-top: 6px">"Heard now on "{band(&air_band.get())}": "{now_calls.iter().map(|c| view! { <span style="margin-right: 8px"><CallLink call=c.clone() /></span> }).collect_view()}</div> })}
                    {[("rx", heard.rx.clone()), ("tx", heard.tx.clone())].into_iter().filter_map(|(s, h)| h.map(|h| (s, h))).map(|(s, h)| view! {
                        <div style="padding-top: 8px">
                            <div style=format!("font-size: 12px; font-weight: 600; color: {}", if s == "rx" { C_RX } else { C_TX })>{if s == "rx" { "Heard here" } else { "Heard you" }}" in the "{if span_label == "All" { "whole log".to_string() } else { format!("last {span_label}") }}{if b.is_empty() { String::new() } else { format!(" on {}", band(&b)) }}": "{n(h.n)}" station"{if h.n == 1 { "" } else { "s" }}{if h.n > h.calls.len() as i64 { format!(", the {} heard last", h.calls.len()) } else { String::new() }}</div>
                            <div style=format!("display: grid; grid-template-columns: repeat(auto-fill, minmax({}px, 1fr)); gap: 2px 16px; padding-top: 4px; font-size: 13px", if narrow.get() { 160 } else { 230 })>
                                {h.calls.iter().map(|c| view! { <div><CallLink call=c.call.clone() />" "<span style="color: var(--muted); font-size: 12px">{heard_line(c)}</span></div> }).collect_view()}
                            </div>
                        </div> }).collect_view()}
                    <div style="max-height: 300px; overflow-y: auto; padding-top: 6px">{rows}</div>
                </section>
            }
        })}
        {move || { let nw = now.get(); (kind.get() == "grid" && station.get().is_empty() && !nw.is_empty()).then(|| view! {
            <section class="ss-panel" aria-label="New grids heard now" style="padding: 14px 16px">
                <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap"><h2>"New grids heard now"</h2><span class="ss-tag">{band(&air_band.get())}</span></div>
                <div style=format!("display: grid; grid-template-columns: repeat(auto-fill, minmax({}px, 1fr)); gap: 4px 16px; padding-top: 8px; font-size: 13px", if narrow.get() { 140 } else { 180 })>
                    {nw.iter().map(|(g, calls)| view! { <div><b class="m">{g.clone()}</b>" "{calls.iter().map(|c| view! { <span style="margin-left: 6px"><CallLink call=c.clone() /></span> }).collect_view()}</div> }).collect_view()}
                </div>
            </section> }) }}
    }
}
