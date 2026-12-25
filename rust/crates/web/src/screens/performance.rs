//! Station Performance: is the station getting better? Everything here is collected by the server around the clock
//! (src/features/perf.ts). Judged against similar stations at the same moment, never across days: the headline numbers are
//! "you minus your neighbors". The server decides every word; this page only shows them (web/src/screens/Performance.tsx).
use crate::{
    api::{self, perf::*, rigs},
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use std::rc::Rc;
use wasm_bindgen::JsCast;

const AHEAD: &str = "var(--data-blue)";
const BEHIND: &str = "var(--data-orange)";
const MID: &str = "var(--line-strong)";
const MUTED: &str = "var(--muted)";
const INK: &str = "var(--ink)";
const TILE: &str = "background: var(--sunken); border-radius: 10px; padding: 10px 12px";
const SCROLL: &str = "overflow-x: auto; max-width: 100%";
fn js(x: f64) -> String {
    format!("{x}")
}
fn fmt_day(iso: &str) -> String {
    intl(
        js_sys::Date::parse(iso),
        "en-US",
        r#"{"month":"short","day":"numeric","hour":"numeric","minute":"2-digit"}"#,
    )
}
fn day_str(d: &js_sys::Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date()
    )
}
/// A station day runs from noon to noon (the server's rule too), so an evening's operating stays in one day.
fn station_day(ms: f64) -> String {
    let d = js_sys::Date::new(&ms.into());
    if d.get_hours() < 12 {
        d.set_date(d.get_date() - 1);
    }
    day_str(&d)
}
fn src_name(s: &str) -> &'static str {
    if s == "wspr" {
        "WSPR, both powers as declared"
    } else {
        "PSK Reporter, your antenna at 100 W vs theirs as run"
    }
}
fn word_color(w: &Option<String>) -> &'static str {
    match w.as_deref() {
        Some("ahead") => AHEAD,
        Some("behind") => BEHIND,
        Some("even") => INK,
        _ => MUTED,
    }
}
fn iso_of(ms: f64) -> String {
    js_sys::Date::new(&ms.into())
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
}
fn note(children: impl IntoView + 'static) -> impl IntoView {
    view! { <div style="font-size: 12px; color: var(--muted)">{children}</div> }
}
fn how(children: AnyView) -> impl IntoView {
    view! { <details><summary style="cursor: pointer; font-size: 12px; color: var(--muted)">"How this is worked out"</summary><div style="font-size: 12px; color: var(--muted); margin-top: 4px; display: flex; flex-direction: column; gap: 4px">{children}</div></details> }
}
/// A figure in a table cell: the dB and the percentage when there is enough, else how many comparisons so far.
fn cell_text(j: &Judged) -> String {
    if j.ok && j.pct.is_some() {
        format!("{} ({}%)", sdb(j.db, " dB"), js(j.pct.unwrap()))
    } else if j.pairs > 0 {
        format!("{} so far", j.pairs)
    } else {
        "–".into()
    }
}
fn ev(j: &Judged) -> String {
    if j.pairs > 0 {
        evidence(j)
    } else {
        String::new()
    }
}
fn wc(j: &Judged) -> &'static str {
    if j.ok { word_color(&j.word) } else { MUTED }
}

/// Period choices: every variant, then station days (noon to noon) and weeks.
fn period_options(variants: &[Variant]) -> Vec<(String, String)> {
    let now = now_ms();
    let mut v: Vec<(String, String)> = variants
        .iter()
        .map(|x| {
            (
                format!("v:{}", x.id),
                format!(
                    "{}{} (from {})",
                    if x.current { "Now: " } else { "" },
                    x.name,
                    intl(
                        js_sys::Date::parse(&x.effective),
                        "en-US",
                        r#"{"month":"short","day":"numeric"}"#
                    )
                ),
            )
        })
        .collect();
    v.push((
        format!("d:{}", station_day(now)),
        "Today (from noon)".into(),
    ));
    v.push((
        format!("d:{}", station_day(now - 86_400_000.0)),
        "Yesterday (noon to noon)".into(),
    ));
    v.push((
        format!("r:{},{}", iso_of(now - 7.0 * 86_400_000.0), iso_of(now)),
        "Last 7 days".into(),
    ));
    v.push((
        format!(
            "r:{},{}",
            iso_of(now - 14.0 * 86_400_000.0),
            iso_of(now - 7.0 * 86_400_000.0)
        ),
        "The 7 days before".into(),
    ));
    v.push(("pick".into(), "Pick a day…".into()));
    v
}

#[component]
fn PeriodPick(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    on_change: Callback<String>,
    variants: Vec<Variant>,
) -> impl IntoView {
    let variants = StoredValue::new(variants);
    view! {
        <label style="display: flex; flex-direction: column; gap: 4px; min-width: 0; flex: 1 1 200px">
            <span class="ss-label">{label}</span>
            <div style="display: flex; gap: 6px; flex-wrap: wrap">
                {move || { let opts = period_options(&variants.get_value()); let v = value.get(); let picking = v.starts_with("d:") && !opts.iter().any(|o| o.0 == v); let cur = if picking { "pick".to_string() } else { v.clone() };
                    view! {
                        <select class="ss-input" on:change=move |e| { let x = value_of(&e); on_change.run(if x == "pick" { format!("d:{}", station_day(now_ms() - 2.0 * 86_400_000.0)) } else { x }); } style="flex: 1 1 160px; min-width: 0">
                            {opts.into_iter().map(|(val, lab)| { let sel = val == cur; view! { <option value=val prop:selected=sel>{lab}</option> } }).collect_view()}
                        </select>
                        {picking.then(|| view! { <input class="ss-input" type="date" title="A day runs from noon to noon" prop:value=v[2..].to_string() on:change=move |e| { let x = value_of(&e); if !x.is_empty() { on_change.run(format!("d:{x}")); } } style="flex: 1 1 140px; min-width: 0" /> })}
                    } }}
            </div>
        </label>
    }
}

fn verdict_line(s: &Change) -> AnyView {
    let (text, tone) = verdict(s);
    let c = match tone {
        "good" => AHEAD,
        "bad" => BEHIND,
        _ => "var(--muted)",
    };
    view! { <div style=format!("font-size: 13px; font-weight: 600; color: {c}")>{match tone { "good" => "▲ ", "bad" => "▼ ", _ => "" }}{text}</div> }.into_any()
}

// ── Scorecard ──
fn score_tile(
    title: &'static str,
    j: &Judged,
    sub: &'static str,
    extra: Option<AnyView>,
) -> impl IntoView {
    let body: AnyView = if !j.ok || j.pct.is_none() {
        let t = not_enough(j);
        view! { <div style="font-size: 13px; color: var(--muted); padding: 6px 0">{t}</div> }
            .into_any()
    } else {
        view! {
        <div style="display: flex; align-items: baseline; flex-wrap: wrap; column-gap: 10px">
            <span class="m" style=format!("white-space: nowrap; font-size: 40px; font-weight: 700; line-height: 1.1; color: {}", word_color(&j.word))>{sdb(j.db, " dB")}</span>
            <span class="m" style="font-size: 15px; color: var(--ink-2)">{js(j.pct.unwrap())}"%"</span>
        </div>
        <div style="font-size: 13px">{standing(&j.word)}" (95% range "{sdb(j.lo, " dB")}" to "{sdb(j.hi, " dB")}")"</div> }.into_any()
    };
    view! {
    <div style=format!("{TILE}; flex: 1 1 240px; min-width: 0; display: flex; flex-direction: column; gap: 4px")>
        <div style="font-weight: 600">{title}</div>
        {note(sub)}
        {body}{extra}
        {(j.pairs > 0).then(|| note(evidence(j)))}
    </div> }
}

/// Eight compass wedges, each your standing against the neighbors toward that direction (same rule as the tiles).
#[component]
fn Rose(sc: Scorecard, #[prop(into)] side: Signal<&'static str>) -> impl IntoView {
    let (r, c) = (100.0f64, 110.0f64);
    let pt = move |deg: f64, rr: f64| {
        (
            c + rr * (deg * std::f64::consts::PI / 180.0).sin(),
            c - rr * (deg * std::f64::consts::PI / 180.0).cos(),
        )
    };
    let sc = StoredValue::new(sc);
    let fill = |j: &Judged| {
        if !j.ok {
            "var(--sunken)"
        } else {
            match j.word.as_deref() {
                Some("ahead") => "color-mix(in srgb, var(--data-blue) 55%, transparent)",
                Some("behind") => "color-mix(in srgb, var(--data-orange) 55%, transparent)",
                _ => "var(--map-other)",
            }
        }
    };
    view! { {move || { let sd = side.get(); let s = sc.get_value();
    let label = s.sectors.iter().map(|x| { let v = if sd == "tx" { &x.tx } else { &x.rx }; format!("{} {}", x.sector, if v.ok { sdb(v.db, " dB") } else { "not enough".into() }) }).collect::<Vec<_>>().join(", ");
    view! { <svg viewBox="0 0 220 220" width="220" height="220" role="img" aria-label=format!("{} by direction: {label}", if sd == "tx" { "Transmit" } else { "Receive" }) style="flex-shrink: 0; max-width: 100%">
        {s.sectors.iter().enumerate().map(|(i, x)| { let v = if sd == "tx" { &x.tx } else { &x.rx }; let mid = i as f64 * 45.0;
            let (x1, y1) = pt(mid - 22.5, r); let (x2, y2) = pt(mid + 22.5, r); let (tx, ty) = pt(mid, r * 0.64); let (lx, ly) = (tx, ty + 15.0);
            let title = format!("{}: {}", x.sector, if v.ok { format!("{} ({}%), {}, {}", sdb(v.db, " dB"), v.pct.map(js).unwrap_or("null".into()), standing(&v.word).to_lowercase(), evidence(v)) } else { not_enough(v) });
            view! { <g><title>{title}</title>
                <path d=format!("M{c},{c} L{x1},{y1} A{r},{r} 0 0 1 {x2},{y2} Z") fill=fill(v) stroke="var(--surface)" stroke-width="2" />
                <text x=js(tx) y=js(ty) text-anchor="middle" dominant-baseline="middle" font-size="13" font-weight="700" fill=INK>{if v.ok { sdb(v.db, "") } else { "–".into() }}</text>
                <text x=js(lx) y=js(ly) text-anchor="middle" dominant-baseline="middle" font-size="11" fill=INK>{x.sector.clone()}</text></g> } }).collect_view()}
        <circle cx=js(c) cy=js(c) r="3" fill=INK />
    </svg> } }} }
}

#[component]
fn ScoreCard(
    sc: Memo<Option<Scorecard>>,
    p: Signal<String>,
    set_p: Callback<String>,
    band: Signal<String>,
    set_band: Callback<String>,
    variants: Vec<Variant>,
    loading: Callback<(), AnyView>,
) -> impl IntoView {
    let side = RwSignal::new("tx");
    let vs = variants.clone();
    view! {
        <section class="ss-panel" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 12px; min-width: 0">
            <h2>"Scorecard"</h2>
            <div style="display: flex; gap: 12px; flex-wrap: wrap; align-items: flex-end">
                <PeriodPick label="Period" value=p on_change=set_p variants=vs />
                <label style="display: flex; flex-direction: column; gap: 4px">
                    <span class="ss-label">"Band"</span>
                    <select class="ss-input" on:change=move |e| set_band.run(value_of(&e))>
                        <option value="" prop:selected=move || band.get().is_empty()>"All bands"</option>
                        {move || { let b = band.get(); let list: Vec<String> = sc.get().map(|s| s.bands.iter().map(|x| x.band.clone()).collect()).unwrap_or_default(); let extra = (!b.is_empty() && !list.contains(&b)).then(|| b.clone());
                            list.into_iter().chain(extra).map(|x| { let sel = x == b; view! { <option value=x.clone() prop:selected=sel>{x.to_lowercase()}</option> } }).collect_view() }}
                    </select>
                </label>
            </div>
            {move || match sc.get() {
                None => loading.run(()),
                Some(s) => if s.psk.pairs + s.wspr.pairs + s.rx.pairs == 0 { view! { <div style="font-size: 13px; color: var(--muted)">"No comparisons with your neighbors in this period yet. They build up while you are on the air."</div> }.into_any() } else {
                    let other = if s.source == "wspr" { s.psk.clone() } else { s.wspr.clone() };
                    let extra: Option<AnyView> = (other.pairs > 0).then(|| note(format!("{}: {}", if s.source == "wspr" { "PSK Reporter" } else { "WSPR" }, if other.ok { format!("{} ({}%), {}", sdb(other.db, " dB"), other.pct.map(js).unwrap_or_default(), standing(&other.word).to_lowercase()) } else { not_enough(&other) })).into_any());
                    let s2 = s.clone();
                    let b = band.get();
                    view! {
                        <div style="display: flex; gap: 10px; flex-wrap: wrap">
                            {score_tile("Transmit", &s.tx, src_name(&s.source), extra)}
                            {score_tile("Receive", &s.rx, "WSJT-X decodes against a neighbor receiver, same sender and mode", None)}
                        </div>
                        {note("Only receivers that heard you are in the transmit figure: a receiver that heard a neighbor and not you is not counted against you.")}
                        {(s.source == "psk" && (s.power.set_only > 0 || s.power.none > 0)).then(|| note(format!("{}{}", if s.power.set_only > 0 { format!("{} reports used the power set on the radio, as there was no meter reading. ", s.power.set_only) } else { String::new() }, if s.power.none > 0 { format!("{} reports had no power at all and are left out.", s.power.none) } else { String::new() })))}
                        {s.previous.clone().map(|pv| view! {
                            <div style=format!("{TILE}; display: flex; flex-direction: column; gap: 4px")>
                                <div style="font-weight: 600">"Against the setup before: "{pv.label.clone()}</div>
                                <div style="display: grid; grid-template-columns: auto 1fr; gap: 2px 12px; align-items: baseline; font-size: 13px">
                                    <span>"Transmit"</span>{verdict_line(&pv.tx)}<span>"Near"</span>{verdict_line(&pv.near)}<span>"Far"</span>{verdict_line(&pv.far)}<span>"Receive"</span>{verdict_line(&pv.rx)}
                                </div>
                                {note(format!("Each neighbor heard in both periods is compared with itself on each band, and counts once. Transmit uses {}.", if pv.source == "wspr" { "WSPR" } else { "PSK Reporter" }))}
                            </div> })}
                        <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: center">
                            <div style="display: flex; flex-direction: column; gap: 8px; align-items: center; min-width: 0">
                                <div role="group" aria-label="Direction chart side" style="display: flex; gap: 4px">
                                    {["tx", "rx"].into_iter().map(|k| view! { <button type="button" class=move || if side.get() == k { "ss-btn ss-btn-primary" } else { "ss-btn" } aria-pressed=move || (side.get() == k).to_string() on:click=move |_| side.set(k)>{if k == "tx" { "Transmit" } else { "Receive" }}</button> }).collect_view()}
                                </div>
                                <Rose sc=s.clone() side=side />
                            </div>
                            <div style="flex: 1 1 260px; min-width: 0">
                                {move || { let sd = side.get(); let un = if sd == "tx" { s2.unplaced.tx } else { s2.unplaced.rx }; note(format!("By direction from you, in dB ({}). Blue is ahead, orange behind, gray even or not enough.{}", if sd == "tx" { "where the receivers are" } else { "where the senders are" }, if un > 0 { format!(" {un} comparisons have no known location.") } else { String::new() })) }}
                                <div style=SCROLL>
                                    <table class="ss-table" style="width: 100%; font-size: 12px; margin: 6px 0 10px">
                                        <thead><tr><th>"Distance"</th><th style="text-align: right">"Transmit"</th><th style="text-align: right">"Receive"</th></tr></thead>
                                        <tbody>{s.distance.iter().map(|d| view! { <tr><td>{d.label.clone()}</td>{[&d.tx, &d.rx].into_iter().map(|v| view! { <td class="m" title=ev(v) style=format!("text-align: right; color: {}", wc(v))>{cell_text(v)}</td> }).collect_view()}</tr> }).collect_view()}</tbody>
                                    </table>
                                </div>
                                {(b.is_empty() && !s.bands.is_empty()).then(|| view! { <div style=SCROLL>
                                    <table class="ss-table" style="width: 100%; font-size: 12px">
                                        <thead><tr><th>"Band"</th><th style="text-align: right">"Transmit"</th><th style="text-align: right">"Receive"</th></tr></thead>
                                        <tbody>{s.bands.iter().map(|bd| { let bn = bd.band.clone(); let bn2 = bd.band.clone(); view! { <tr>
                                            <td><button type="button" class="linkbtn" on:click=move |_| set_band.run(bn.clone()) title=format!("Show {} only", bn2.to_lowercase())>{bd.band.to_lowercase()}</button>{(bd.tx.pairs > 0).then(|| view! { <span style="color: var(--muted)">" "{if bd.source == "wspr" { "WSPR" } else { "PSK" }}</span> })}</td>
                                            {[&bd.tx, &bd.rx].into_iter().map(|v| view! { <td class="m" title=ev(v) style=format!("text-align: right; color: {}", wc(v))>{cell_text(v)}</td> }).collect_view()}
                                        </tr> } }).collect_view()}</tbody>
                                    </table></div> })}
                            </div>
                        </div>
                    }.into_any() },
            }}
            {how(view! {
                <span>"Your signal next to your neighbors'  (stations in your grid square, same receiver or same sender, same minutes, same mode). 0 dB (100%) is even, -3 dB is half their signal power (50%), +3 dB is twice (200%). Receivers that heard only them, or only you, cannot be compared and are left out."</span>
                <span>"Transmit uses WSPR when it has enough: both powers are as each station declares them. Otherwise PSK Reporter, with your signal as if 100 W reached the feed line (from the measured forward power less what the SWR reflects) and the neighbors as they run, so it is your antenna and power assumption against their whole station."</span>
                <span>"A figure needs at least 6 neighbors, 20 comparisons and 3 different hours. Each neighbor counts once, and the 95% range comes from how much the neighbors and the hours disagree, since one neighbor or one hour gives many values that move together. Ahead or behind only when that range is clear of zero and the difference is 1 dB or more."</span>
            }.into_any())}
        </section>
    }
}

// ── Compare two periods ──
fn bench_tile(
    title: &'static str,
    howt: &'static str,
    a: &Judged,
    b: &Judged,
    change: &Change,
) -> impl IntoView {
    let row = |lbl: &'static str, col: &'static str, j: &Judged| {
        view! {
        <span style=format!("color: {col}; font-weight: 600")>{lbl}</span>
        <span class="m">{if j.ok { format!("{} ({}%)", sdb(j.db, " dB"), j.pct.map(js).unwrap_or_default()) } else { format!("{} so far", j.pairs) }}</span>
        <span style="font-size: 11px; color: var(--muted)">{j.neighbors.len()}" nbrs · "{j.hours}" h"</span> }
    };
    view! { <div style=format!("{TILE}; display: flex; flex-direction: column; gap: 6px; flex: 1 1 240px; min-width: 0")>
        <div style="font-weight: 600">{title}</div>{note(howt)}
        {if a.pairs == 0 && b.pairs == 0 { note("No neighbor data in these periods yet.").into_any() } else { view! {
            <div style="display: grid; grid-template-columns: auto 1fr auto; gap: 2px 10px; font-size: 13px; align-items: baseline">{row("A", MUTED, a)}{row("B", AHEAD, b)}</div>
            {verdict_line(change)} }.into_any() }}
    </div> }
}
fn lnum(x: f64) -> String {
    js_sys::Number::from(x)
        .to_locale_string("en-US")
        .as_string()
        .unwrap_or_default()
}
fn context_table(c: &Compare, band: &CmpBand) -> impl IntoView {
    let (a, b) = (&band.a, &band.b);
    let n = |x: Option<f64>, u: &str| match x {
        None => "–".to_string(),
        Some(x) => format!("{}{u}", lnum(x)),
    };
    let swr = |s: &CompareSide| match s.tx.swr {
        None => "–".to_string(),
        Some(x) => format!(
            "{} / {}",
            js(x),
            s.tx.swr_peak.map(js).unwrap_or("null".into())
        ),
    };
    let rows: Vec<(&str, String, String)> = vec![
        (
            "Transmit time",
            n(a.tx.minutes, " min"),
            n(b.tx.minutes, " min"),
        ),
        (
            "Forward power (median)",
            n(a.tx.fwd, " W"),
            n(b.tx.fwd, " W"),
        ),
        (
            "Power set (median)",
            n(a.tx.watts, " W"),
            n(b.tx.watts, " W"),
        ),
        ("SWR on air (median / peak)", swr(a), swr(b)),
        (
            "Heard you (PSK Reporter)",
            a.psk_.stations.to_string(),
            b.psk_.stations.to_string(),
        ),
        (
            "  median SNR, as if 100 W",
            sdb(a.psk_.median_snr100_w, " dB"),
            sdb(b.psk_.median_snr100_w, " dB"),
        ),
        (
            "Heard you (WSPR / RBN)",
            format!("{} / {}", a.wspr_.stations, a.rbn.stations),
            format!("{} / {}", b.wspr_.stations, b.rbn.stations),
        ),
        (
            "You heard (WSJT-X)",
            a.rx_.stations.to_string(),
            b.rx_.stations.to_string(),
        ),
        ("QSOs", n(a.qsos, ""), n(b.qsos, "")),
        (
            "Solar flux / K max",
            format!("{} / {}", n(c.a.solar.sfi, ""), n(c.a.solar.k_max, "")),
            format!("{} / {}", n(c.b.solar.sfi, ""), n(c.b.solar.k_max, "")),
        ),
    ];
    view! { <details>
        <summary style="cursor: pointer; font-size: 13px; font-weight: 600">"Raw numbers (context only, they move with propagation)"</summary>
        {band.same_hours.map(|h| note(format!("{}% of the active time falls in the same hours of the UTC day in both periods.", js(h))))}
        <div style=SCROLL><table class="ss-table" style="font-size: 12px; border-collapse: collapse; width: 100%; max-width: 620px">
            <thead><tr><th style="text-align: left"></th><th class="ss-label" style="text-align: right">"A"</th><th class="ss-label" style="text-align: right">"B"</th></tr></thead>
            <tbody>{rows.into_iter().map(|(k, x, y)| view! { <tr style="border-top: 1px solid var(--line)"><td style="padding: 4px 0; white-space: pre">{k}</td><td class="m" style="text-align: right">{x}</td><td class="m" style="text-align: right">{y}</td></tr> }).collect_view()}</tbody>
        </table></div>
    </details> }
}
fn any_pairs(bd: &CmpBand) -> bool {
    [&bd.a, &bd.b]
        .iter()
        .any(|x| x.psk.pairs > 0 || x.rx.pairs > 0 || x.wspr.pairs > 0)
}

#[component]
fn CompareBody(variants: Vec<Variant>) -> impl IntoView {
    let cur = variants.iter().find(|v| v.current).cloned();
    let prev = cur.as_ref().and_then(|c| {
        variants
            .iter()
            .find(|v| v.until.as_deref() == Some(c.effective.as_str()))
            .cloned()
    });
    let opts = period_options(&variants);
    let find = |l: &str| {
        opts.iter()
            .find(|o| o.1.starts_with(l))
            .map(|o| o.0.clone())
            .unwrap_or_default()
    };
    let a = RwSignal::new(match (&prev, &cur) {
        (Some(p), Some(_)) => format!("v:{}", p.id),
        _ => find("Yesterday"),
    });
    let b = RwSignal::new(match (&prev, &cur) {
        (Some(_), Some(c)) => format!("v:{}", c.id),
        _ => find("Today"),
    });
    let res = use_load(move || {
        let (x, y) = (a.get(), b.get());
        async move { compare(&x, &y).await }
    });
    let (v1, v2) = (variants.clone(), variants.clone());
    view! {
        <div style="display: flex; flex-direction: column; gap: 12px">
            {note("Each figure is you minus your neighbors at the same moment; the change compares each neighbor with itself, so the band's mood and a different mix of neighbors cancel out.")}
            <div style="display: flex; gap: 12px; flex-wrap: wrap">
                <PeriodPick label="A (before)" value=a on_change=Callback::new(move |v| a.set(v)) variants=v1 />
                <PeriodPick label="B (after)" value=b on_change=Callback::new(move |v| b.set(v)) variants=v2 />
            </div>
            {move || { let s = res.state.get(); match (s.data, s.error) {
                (None, Some(e)) => view! { <Failed error=e retry=res.reloader() /> }.into_any(),
                (None, None) => view! { <Loading /> }.into_any(),
                (Some(d), _) => { let d = Rc::new(d); let dd = d.clone();
                    view! {
                        {if d.bands.is_empty() { note("No activity recorded in these periods.").into_any() } else { d.bands.iter().filter(|x| any_pairs(x)).map(|bd| view! {
                            <div style="border-top: 1px solid var(--line); padding-top: 12px; display: flex; flex-direction: column; gap: 10px">
                                <div style="display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap"><span style="font-weight: 700; font-size: 15px">{bd.band.to_lowercase()}</span></div>
                                <div style="display: flex; gap: 10px; flex-wrap: wrap">
                                    {bench_tile("Transmit, WSPR", "Same receiver, same 2-minute slot, both powers as declared", &bd.a.wspr, &bd.b.wspr, &bd.change.wspr)}
                                    {bench_tile("Transmit, PSK Reporter", "Same receiver within 5 minutes, yours as if 100 W, theirs as run", &bd.a.psk, &bd.b.psk, &bd.change.psk)}
                                    {bench_tile("Receive, WSJT-X", "Same sender and mode, a neighbor receiver, within 30 seconds", &bd.a.rx, &bd.b.rx, &bd.change.rx)}
                                </div>
                                {context_table(&d, bd)}
                            </div> }).collect_view().into_any() }}
                        {d.bands.iter().any(|x| !any_pairs(x)).then(|| { let rest: Vec<&CmpBand> = dd.bands.iter().filter(|x| !any_pairs(x)).collect(); view! { <details>
                            <summary style="cursor: pointer; font-size: 13px; color: var(--muted)">"No neighbor comparisons on "{rest.iter().map(|x| x.band.to_lowercase()).collect::<Vec<_>>().join(", ")}</summary>
                            {rest.iter().map(|bd| view! { <div style="margin-top: 8px"><div style="font-weight: 600; font-size: 13px">{bd.band.to_lowercase()}</div>{context_table(&dd, bd)}</div> }).collect_view()}
                        </details> } })}
                    }.into_any() } } }}
        </div>
    }
}

// ── Day by day ──
#[component]
fn TrendBody(variants: Vec<Variant>) -> impl IntoView {
    let band = RwSignal::new("40M".to_string());
    let res = use_load(move || {
        let b = band.get();
        async move { daily(&b, 90).await }
    });
    let hover = RwSignal::new(None::<Day>);
    let narrow = use_narrow();
    let cell_of = |j: &Judged| {
        if j.ok {
            format!(
                "{} ({}%)",
                sdb(j.db, " dB"),
                j.pct.map(js).unwrap_or_default()
            )
        } else if j.pairs > 0 {
            format!("{} so far", j.pairs)
        } else {
            "–".to_string()
        }
    };
    let bands: &'static [&'static str] = &[
        "160M", "80M", "60M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M",
    ];
    view! {
        <div style="display: flex; flex-direction: column; gap: 10px">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                {note("A day runs from noon to noon, judged like the scorecard. A day shows only with 6 neighbors, 20 comparisons and 3 hours.")}<div style="flex: 1"></div>
                <select class="ss-input" on:change=move |e| band.set(value_of(&e)) aria-label="Band" style="width: auto">{bands.iter().copied().map(|b| view! { <option value=b prop:selected=move || band.get() == b>{b.to_lowercase()}</option> }).collect_view()}</select>
            </div>
            {move || { let s = res.state.get(); match (s.data, s.error) {
                (None, Some(e)) => view! { <Failed error=e retry=res.reloader() /> }.into_any(),
                (None, None) => view! { <Loading /> }.into_any(),
                (Some(d), _) => {
                    let days = d.days.clone();
                    let pts: Vec<Day> = days.iter().filter(|x| x.tx.ok || x.rx.ok).cloned().collect();
                    let (w, h, l, r, t, bm) = (if narrow.get() { 340.0 } else { 1000.0 }, 200.0f64, 36.0f64, 24.0f64, 10.0f64, 26.0f64);
                    let vals: Vec<f64> = pts.iter().flat_map(|x| [if x.tx.ok { x.tx.db } else { None }, if x.rx.ok { x.rx.db } else { None }]).flatten().collect();
                    let span = vals.iter().fold(4.0f64, |m, v| m.max(v.abs()));
                    let t0 = days.first().map(|x| js_sys::Date::parse(&x.day)).unwrap_or(0.0); let t1 = days.last().map(|x| js_sys::Date::parse(&x.day)).unwrap_or(1.0);
                    let x = move |day: &str| l + ((js_sys::Date::parse(day) - t0) / (t1 - t0).max(1.0)) * (w - l - r);
                    let y = move |v: f64| t + (1.0 - (v + span) / (2.0 * span)) * (h - t - bm);
                    let marks: Vec<&Variant> = variants.iter().filter(|v| !days.is_empty() && js_sys::Date::parse(&v.effective) >= t0 && js_sys::Date::parse(&v.effective) <= t1 + 86_400_000.0).collect();
                    let mark_text = move |name: &str, mx: f64| { let (right, left) = (w - r - mx, mx - l); let end = left > right; let n = ((left.max(right) - 6.0) / 6.0).floor().max(0.0) as usize;
                        let chars: Vec<char> = name.chars().collect();
                        let txt: String = if chars.len() > n { chars[..n.saturating_sub(1).max(1).min(chars.len())].iter().collect::<String>() + "…" } else { name.to_string() };
                        view! { <text x=js(if end { mx - 4.0 } else { mx + 4.0 }) y=js(t + 9.0) font-size="11" text-anchor=if end { "end" } else { "start" } fill=MUTED>{txt}</text> } };
                    // day labels at least 44 px apart, always the last one
                    let mut labels: Vec<&Day> = vec![];
                    for dd in pts.iter().rev() { if labels.iter().all(|q| (x(&q.day) - x(&dd.day)).abs() >= 44.0) { labels.push(dd); } }
                    let dot = move |dd: &Day, tx: bool, col: &'static str| { let j = if tx { &dd.tx } else { &dd.rx }; match (j.ok, j.db) { (true, Some(v)) => Some(view! { <circle cx=js(x(&dd.day)) cy=js(y(v)) r="4" fill=col stroke="var(--surface)" stroke-width="2" /> }), _ => None } };
                    let band_s = band.get();
                    view! {
                        {if pts.is_empty() { note(format!("No day on {} has enough neighbor comparisons yet.", band_s.to_lowercase())).into_any() } else { view! {
                            <svg viewBox=format!("0 0 {w} {h}") style="width: 100%" role="img" aria-label=format!("Daily standing against the neighbors on {band_s}")>
                                {[-span, 0.0, span].into_iter().map(|v| view! { <g><line x1=js(l) x2=js(w - r) y1=js(y(v)) y2=js(y(v)) stroke=if v == 0.0 { MID } else { "var(--sunken)" } /><text x=js(l - 4.0) y=js(y(v) + 3.0) font-size="11" text-anchor="end" fill=MUTED>{sdb(Some(v.round()), "")}</text></g> }).collect_view()}
                                {marks.iter().map(|v| { let mx = x(&station_day(js_sys::Date::parse(&v.effective))); view! { <g><line x1=js(mx) x2=js(mx) y1=js(t) y2=js(h - bm) stroke=MUTED stroke-dasharray="3 3" /><title>{v.name.clone()}</title>{mark_text(&v.name, mx)}</g> } }).collect_view()}
                                {pts.iter().map(|dd| { let (d1, d2) = (dd.clone(), dd.clone()); view! { <g on:mouseenter=move |_| hover.set(Some(d1.clone())) on:mouseleave=move |_| hover.set(None)>
                                    <rect x=js(x(&dd.day) - 8.0) y=js(t) width="16" height=js(h - t - bm) fill="transparent" />{dot(&d2, true, AHEAD)}{dot(&d2, false, "var(--data-teal)")}</g> } }).collect_view()}
                                {labels.iter().map(|dd| view! { <text x=js((w - 18.0).min(18.0f64.max(x(&dd.day)))) y=js(h - 8.0) font-size="11" text-anchor="middle" fill=MUTED>{dd.day.chars().skip(5).collect::<String>()}</text> }).collect_view()}
                            </svg>
                            <div style="display: flex; gap: 14px; font-size: 12px; flex-wrap: wrap; align-items: center">
                                <span><span style=format!("display: inline-block; width: 10px; height: 10px; border-radius: 5px; background: {AHEAD}; margin-right: 4px")></span>"Transmit"</span>
                                <span><span style="display: inline-block; width: 10px; height: 10px; border-radius: 5px; background: var(--data-teal); margin-right: 4px"></span>"Receive"</span>
                                <span style="color: var(--muted)">{move || match hover.get() { Some(hv) => format!("{}: transmit {} ({}), receive {}, {} min on the air", hv.day, cell_of(&hv.tx), if hv.source == "wspr" { "WSPR" } else { "PSK" }, cell_of(&hv.rx), js(hv.tx_minutes)), None => "Hover a day for its numbers. Dashed lines: variant changes.".to_string() }}</span>
                            </div> }.into_any() }}
                        {(!days.is_empty()).then(|| { let orows: Vec<Vec<String>> = days.iter().map(|dd| { let o = |v: Option<f64>| v.map(js).unwrap_or("–".into()); vec![dd.day.clone(), cell_of(&dd.tx), if dd.tx.pairs > 0 { if dd.source == "wspr" { "WSPR".into() } else { "PSK".into() } } else { "–".into() }, dd.tx.neighbors.len().to_string(), dd.tx.hours.to_string(), cell_of(&dd.rx), dd.rx.neighbors.len().to_string(), dd.rx.hours.to_string(), js(dd.tx_minutes), o(dd.watts), o(dd.swr), js(dd.heard_by), js(dd.qsos), o(dd.sfi), o(dd.k_max)] }).collect();
                            view! { <details><summary style="cursor: pointer; font-size: 12px">"Table"</summary>
                            <div style=SCROLL><table class="ss-table" style="font-size: 12px; border-collapse: collapse; width: 100%">
                                <thead><tr>{["Day", "TX vs nbrs", "from", "nbrs", "h", "RX vs nbrs", "nbrs", "h", "TX min", "W", "SWR", "heard by", "QSOs", "SFI", "K"].iter().map(|hh| view! { <th class="ss-label" style="text-align: right; white-space: nowrap">{*hh}</th> }).collect_view()}</tr></thead>
                                <tbody>{orows.into_iter().map(|row| view! { <tr style="border-top: 1px solid var(--line)">{row.into_iter().map(|v| view! { <td class="m" style="text-align: right; padding: 3px 4px; white-space: nowrap">{v}</td> }).collect_view()}</tr> }).collect_view()}</tbody>
                            </table></div></details> } })}
                    }.into_any() } } }}
        </div>
    }
}

// ── Variants and collection ──
fn local_input(ms: f64) -> String {
    let d = js_sys::Date::new(&ms.into());
    iso_of(ms - d.get_timezone_offset() * 60_000.0)
        .chars()
        .take(16)
        .collect()
}
#[derive(Clone, Default)]
struct VForm {
    name: String,
    details: String,
    effective: String,
    antenna: Option<i64>,
    bands: Vec<String>,
    notes: String,
}
fn empty_form() -> VForm {
    VForm {
        effective: local_input(now_ms()),
        ..Default::default()
    }
}

#[component]
fn VariantsBody(
    variants: Vec<Variant>,
    reload: Callback<()>,
    add: Option<i64>,
    on_added: Callback<()>,
) -> impl IntoView {
    let ants = use_load(|| rigs::antennas());
    let form = RwSignal::new(add.map(|a| VForm {
        antenna: Some(a),
        ..empty_form()
    }));
    let editing = RwSignal::new(None::<i64>);
    let upd = move |f: &dyn Fn(&mut VForm)| {
        form.update(|x| {
            if let Some(x) = x {
                f(x)
            }
        })
    };
    let save = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        let Some(f) = form.get_untracked() else {
            return;
        };
        let body = json!({ "name": f.name, "details": f.details, "effective": iso_of(js_sys::Date::parse(&f.effective)), "antennaId": f.antenna, "bands": f.bands, "notes": f.notes });
        let ed = editing.get_untracked();
        spawn_local(async move {
            let r = match ed {
                Some(id) => save_variant(id, &body).await,
                None => add_variant(&body).await,
            };
            match r {
                Ok(_) => {
                    say(
                        if ed.is_some() {
                            "Variant saved."
                        } else {
                            "New variant: data from its effective date on counts toward it."
                        },
                        Tone::Ok,
                    );
                    form.sset(None);
                    editing.sset(None);
                    reload.srun(());
                    on_added.srun(());
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let edit = move |v: Variant| {
        editing.set(Some(v.id));
        form.set(Some(VForm {
            name: v.name,
            details: v.details,
            effective: local_input(js_sys::Date::parse(&v.effective)),
            antenna: v.antenna_id,
            bands: v.bands,
            notes: v.notes,
        }));
    };
    let remove = move |v: Variant| {
        spawn_local(async move {
            if let Err(e) = delete_variant(v.id).await {
                say(e.message, Tone::Bad);
                return;
            }
            reload.srun(());
            let vv = v.clone();
            let undo: Option<
                Rc<
                    dyn Fn() -> std::pin::Pin<
                        Box<dyn std::future::Future<Output = Result<String, String>>>,
                    >,
                >,
            > = Some(Rc::new(move || {
                let v = vv.clone();
                Box::pin(async move {
                    add_variant(&json!({ "name": v.name, "details": v.details, "effective": v.effective, "antennaId": v.antenna_id, "bands": v.bands, "notes": v.notes })).await.map_err(|e| e.message)?;
                    reload.srun(());
                    Ok(format!("\"{}\" is back.", v.name))
                })
            }));
            say_undo(
                format!(
                    "\"{}\" is deleted. Its data now counts toward the variant before it.",
                    v.name
                ),
                Tone::Info,
                undo,
            );
        })
    };
    let lab = |t: &'static str, wide: bool, inner: AnyView| view! { <label style=format!("display: flex; flex-direction: column; gap: 4px; {}", if wide { "grid-column: 1 / -1" } else { "" })><span class="ss-label">{t}</span>{inner}</label> };
    let vs = variants.clone();
    view! {
        <div style="display: flex; flex-direction: column; gap: 10px">
            <div style="display: flex; align-items: center; gap: 8px">
                {note("One entry per change to the antenna. Each runs from its date until the next one for the same bands.")}<div style="flex: 1"></div>
                {move || form.get().is_none().then(|| view! { <button class="ss-btn" type="button" on:click=move |_| { editing.set(None); form.set(Some(empty_form())); }>"New variant"</button> })}
            </div>
            {move || form.get().map(|f| view! {
                <form on:submit=save style=format!("{TILE}; display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: 10px")>
                    {lab("What it is", true, view! { <input class="ss-input" required prop:value=f.name.clone() placeholder="Dipole, flat top at 25 ft" on:input=move |e| upd(&|x| x.name = value_of(&e)) /> }.into_any())}
                    {lab("Effective from", false, view! { <input class="ss-input" type="datetime-local" required prop:value=f.effective.clone() on:input=move |e| upd(&|x| x.effective = value_of(&e)) /> }.into_any())}
                    {lab("Antenna", false, view! { <select class="ss-input" on:change=move |e| upd(&|x| x.antenna = value_of(&e).parse().ok())>
                        <option value="" prop:selected=f.antenna.is_none()>"(not set)"</option>{ants.state.get().data.unwrap_or_default().into_iter().map(|a| { let sel = f.antenna == Some(a.id); view! { <option value=a.id.to_string() prop:selected=sel>{a.name.clone()}</option> } }).collect_view()}
                    </select> }.into_any())}
                    {lab("BANDS (EMPTY = ALL)", false, view! { <input class="ss-input" prop:value=f.bands.join(", ") placeholder="40m, 20m" on:input=move |e| upd(&|x| x.bands = value_of(&e).split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(String::from).collect()) /> }.into_any())}
                    {lab("Details", true, view! { <textarea class="ss-input" rows="3" prop:value=f.details.clone() placeholder="Height, shape, feed line, tuner, where it runs" on:input=move |e| upd(&|x| x.details = value_of(&e))></textarea> }.into_any())}
                    <div style="display: flex; gap: 8px; grid-column: 1 / -1"><button class="ss-btn ss-btn-primary" type="submit">{if editing.get().is_some() { "Save" } else { "Add variant" }}</button><button class="ss-btn" type="button" on:click=move |_| { form.set(None); editing.set(None); on_added.run(()); }>"Cancel"</button></div>
                </form> })}
            {if vs.is_empty() { note("No variants yet. Add the antenna as it is now.").into_any() } else { vs.into_iter().map(|v| { let (v1, v2) = (v.clone(), v.clone()); let (n1, n2) = (v.name.clone(), v.name.clone());
                view! { <div style=format!("{TILE}; display: flex; gap: 10px; align-items: flex-start; flex-wrap: wrap")>
                    <div style="flex: 1 1 220px; min-width: 0; display: flex; flex-direction: column; gap: 3px">
                        <div style="font-weight: 600">{v.name.clone()}" "{v.current.then(|| view! { <span class="ss-tag ss-good" style="margin-left: 6px">"In use"</span> })}</div>
                        {note(format!("{} to {}{}", fmt_day(&v.effective), v.until.as_ref().map(|u| fmt_day(u)).unwrap_or_else(|| "now".into()), if v.bands.is_empty() { String::new() } else { format!(" · {}", v.bands.join(", ").to_lowercase()) }))}
                        {(!v.details.is_empty()).then(|| view! { <div style="font-size: 13px">{v.details.clone()}</div> })}
                    </div>
                    {v.antenna_id.map(|a| view! { <A class="ss-btn" style="height: 28px" to=format!("/antenna-lab?antenna={a}")>"NanoVNA scans"</A> })}
                    <button class="ss-btn" type="button" style="height: 28px" aria-label=format!("Edit {n1}") on:click=move |_| edit(v1.clone())>"Edit"</button>
                    <button class="ss-btn" type="button" style="height: 28px" aria-label=format!("Delete {n2}") on:click=move |_| remove(v2.clone())>"Delete"</button>
                </div> } }).collect_view().into_any() }}
        </div>
    }
}

#[component]
fn CollectingBody() -> impl IntoView {
    let res = use_load(|| status());
    view! { {render(res, |d| view! {
        <div style="display: flex; flex-direction: column; gap: 6px">
            <div style=SCROLL><table class="ss-table" style="font-size: 12px; border-collapse: collapse; width: 100%">
                <thead><tr><th class="ss-label" style="text-align: left">"Source"</th><th class="ss-label" style="text-align: right">"Rows"</th><th class="ss-label" style="text-align: right">"Latest"</th></tr></thead>
                <tbody>{d.sources.iter().map(|s| view! { <tr style="border-top: 1px solid var(--line)"><td style="padding: 4px 8px 4px 0; overflow-wrap: anywhere">{s.source.clone()}</td><td class="m" style="text-align: right">{lnum(s.rows)}</td><td style="text-align: right; padding-left: 8px; color: var(--muted); white-space: nowrap">{match s.last.as_ref().filter(|l| !l.is_empty()) { Some(l) => fmt_day(l), None => "–".into() }}</td></tr> }).collect_view()}</tbody>
            </table></div>
            {note("Kept for good. Neighbors come from PSK Reporter while you are on the air (it only answers with the last few minutes) and from wspr.live when you run WSPR.")}
        </div>
    }.into_any())} }
}

/// A section that folds to one line; open by default once there is something to show.
fn fold(title: String, open: bool, body: AnyView) -> impl IntoView {
    view! { <details open=open class="ss-panel" style="padding: 12px 16px; min-width: 0"><summary style="cursor: pointer; font-weight: 600; font-size: 15px">{title}</summary><div style="margin-top: 10px">{body}</div></details> }
}

/// A select laid out before the web font arrived keeps its text a pixel off: lay the selects out again once fonts are ready.
fn relayout_selects() {
    spawn_local(async move {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        if let Ok(fonts) = js_sys::Reflect::get(&doc, &"fonts".into()) {
            if let Ok(ready) = js_sys::Reflect::get(&fonts, &"ready".into()) {
                let _ = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(ready)).await;
            }
        }
        for _ in 0..2 {
            if let Ok(list) = doc.query_selector_all("select") {
                for i in 0..list.length() {
                    if let Some(el) = list
                        .item(i)
                        .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        let st = el.style();
                        let d = st.get_property_value("display").unwrap_or_default();
                        let _ = st.set_property("display", "none");
                        let _ = el.offset_height();
                        let _ = st.set_property("display", &d);
                    }
                }
            }
            gloo_timers::future::TimeoutFuture::new(400).await;
        }
    });
}

#[component]
pub fn Performance() -> impl IntoView {
    relayout_selects();
    let vs = use_load(|| variants());
    let (p, set_p) = query_state("period", "");
    let (band, set_band) = query_state("band", "");
    let (add, set_add) = query_state("add", "");
    let variants = Memo::new(move |_| vs.state.get().data.unwrap_or_default());
    // a variant that has since been deleted is no period
    let period = Memo::new(move |_| {
        let (pv, v) = (p.get(), variants.get());
        let gone = pv.starts_with("v:")
            && vs.state.get().data.is_some()
            && !v.iter().any(|x| format!("v:{}", x.id) == pv);
        let chosen = if gone { String::new() } else { pv };
        if !chosen.is_empty() {
            chosen
        } else if let Some(c) = v.iter().find(|x| x.current) {
            format!("v:{}", c.id)
        } else {
            period_options(&v)
                .into_iter()
                .find(|o| o.1 == "Last 7 days")
                .map(|o| o.0)
                .unwrap_or_default()
        }
    });
    let score_l = use_load(move || {
        let (pp, b, have) = (period.get(), band.get(), vs.state.get().data.is_some());
        async move {
            if have {
                score(&pp, &b).await.map(Some)
            } else {
                Ok(None)
            }
        }
    });
    let sc = Memo::new(move |_| score_l.state.get().data.flatten());
    // the folds open once there is a figure to show in them
    let has = Memo::new(move |_| sc.get().map_or(false, |s| s.tx.ok || s.rx.ok));
    let loading = Callback::new(move |_: ()| match score_l.state.get().error {
        Some(e) => view! { <Failed error=e retry=score_l.reloader() /> }.into_any(),
        None => view! { <Loading /> }.into_any(),
    });
    view! {
        <PageHeader title="Station Performance" sub="Judged against your neighbors at the same moment, never across days." />
        {move || { let s = vs.state.get(); match (s.data, s.error) {
            (None, Some(e)) => view! { <Failed error=e retry=vs.reloader() /> }.into_any(),
            (None, None) => view! { <Loading /> }.into_any(),
            (Some(v), _) => { let n = v.len(); let (v1, v2, v3) = (v.clone(), v.clone(), v.clone()); view! {
                <div style="display: flex; flex-direction: column; gap: 12px; min-width: 0">
                    <ScoreCard sc=sc p=Signal::derive(move || period.get()) set_p=set_p band=Signal::derive(move || band.get()) set_band=set_band variants=v.clone() loading=loading />
                    {move || fold("Compare two periods".into(), has.get(), view! { <CompareBody variants=v1.clone() /> }.into_any())}
                    {move || fold("Day by day".into(), has.get(), view! { <TrendBody variants=v2.clone() /> }.into_any())}
                    {let v3 = v3.clone(); let addn = add.get_untracked().parse::<i64>().ok().filter(|x| *x != 0); fold(format!("Antenna variants ({n})"), add.get_untracked().parse::<i64>().map_or(false, |x| x != 0), view! { <VariantsBody variants=v3 reload=vs.reloader() add=addn on_added=Callback::new(move |_| set_add.run(String::new())) /> }.into_any())}
                    {fold("Always collecting".into(), false, view! { <CollectingBody /> }.into_any())}
                </div> }.into_any() } } }}
    }
}
