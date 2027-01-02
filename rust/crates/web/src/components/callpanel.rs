//! The callsign panel: who a station is, how far, every contact with it, and what another one would be good for
//! (web/src/components/CallPanel.tsx). It takes the menu's place beside the page, so nothing it opens from is lost.
//! It never transmits.
use crate::{
    api::{self, Qso, lookup, wsjtx},
    app::{app, live_station},
    bandplan::{BANDS, band_of_mhz},
    callpanel::*,
    components::{
        calllink::{base_call, qrz_url},
        clock::UtcClock,
        txmeter::TxMeter,
    },
    geo::*,
    router::{A, route_of, router},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::BTreeMap;
use wasm_bindgen::JsCast;

fn busted(q: &Qso) -> bool {
    q.field("APP_W1GIV_BUSTED") == "Y"
}

#[derive(Clone, Default, PartialEq)]
struct History {
    rows: Vec<Qso>,
    old: Vec<Qso>,
}
/// Every contact with this operator, portable calls included, newest first; those from an archived station apart.
async fn history(call: String) -> api::ApiResult<History> {
    let base = base_call(&call);
    let live = api::qsos(&[
        ("q", base.clone()),
        ("limit", "500".into()),
        ("archive", "false".into()),
    ])
    .await?;
    let all = api::qsos(&[("q", base.clone()), ("limit", "500".into())]).await?;
    let mine = |x: Vec<Qso>| -> Vec<Qso> {
        x.into_iter()
            .filter(|q| base_call(&q.call) == base)
            .collect()
    };
    let rows = mine(live.0);
    let ids: Vec<i64> = rows.iter().map(|q| q.id).collect();
    Ok(History {
        old: mine(all.0)
            .into_iter()
            .filter(|q| !ids.contains(&q.id))
            .collect(),
        rows,
    })
}

#[component]
fn Worked(rows: Vec<Qso>) -> impl IntoView {
    let good: Vec<Qso> = rows.into_iter().filter(|q| !busted(q)).collect();
    if good.is_empty() {
        return view! { <div style="font-size: 13px">"Never worked."</div> }.into_any();
    }
    let mut by: BTreeMap<String, Vec<Qso>> = BTreeMap::new();
    for q in &good {
        by.entry(format!("{}|{}", q.band, q.mode_name()))
            .or_default()
            .push(q.clone());
    }
    let order = |b: &str| {
        BANDS
            .iter()
            .position(|x| x.adif == b.to_uppercase())
            .unwrap_or(99)
    };
    let mut lines: Vec<Vec<Qso>> = by.into_values().collect();
    lines.sort_by(|a, b| {
        order(&a[0].band)
            .cmp(&order(&b[0].band))
            .then(a[0].mode_name().cmp(&b[0].mode_name()))
    });
    let head = format!(
        "Worked {}, last {}.{}",
        if good.len() == 1 {
            "once".to_string()
        } else {
            format!("{} times", good.len())
        },
        date(&good[0].time),
        if good.iter().any(|q| q.lotw.confirmed) {
            ""
        } else {
            " Not confirmed on LoTW."
        }
    );
    view! {
        <div style="font-size: 13px">{head}</div>
        <div style="overflow-x: auto">
            <table class="ss-table cp-table">
                <thead><tr><th>"Band, last"</th><th>"QSL"</th></tr></thead>
                <tbody>{lines.into_iter().map(|l| {
                    let q = l[0].clone();
                    let lotw = l.iter().any(|x| x.lotw.confirmed);
                    let qrz = l.iter().any(|x| x.qrz.as_ref().map_or(false, |z| z.status == "confirmed"));
                    view! { <tr>
                        <td>{band(&q.band)}" "{q.mode_name()}{(l.len() > 1).then(|| view! { <span class="ss-muted">" ×"{l.len()}</span> })}
                            <div class="m" style="white-space: nowrap; font-size: 11px"><A to=format!("/qso/{}", q.id) title="Open this contact">{date(&q.time)}</A></div></td>
                        <td><span style="display: inline-flex; flex-direction: column; gap: 3px; align-items: flex-start">
                            {lotw.then(|| view! { <span class="ss-tag ss-good" style="padding: 0 5px">"LoTW"</span> })}{qrz.then(|| view! { <span class="ss-tag ss-good" style="padding: 0 5px">"QRZ"</span> })}{(!lotw && !qrz).then(|| view! { <span class="ss-muted">"no"</span> })}
                        </span></td></tr> }
                }).collect_view()}</tbody>
            </table>
        </div>
    }.into_any()
}

#[component]
fn Panel(info: CallInfo, path: String) -> impl IntoView {
    let a = app();
    let narrow = use_narrow();
    let boxr = NodeRef::<leptos::html::Aside>::new();
    let call = info.call.clone();
    let c1 = call.clone();
    let look = use_load(move || {
        let c = c1.clone();
        async move { lookup::lookup(&c).await }
    });
    let c2 = call.clone();
    let past = use_load(move || history(c2.clone()));
    let aw = use_load(|| api::awards_full("", "lotw"));
    let at: RwSignal<Option<Option<String>>> = RwSignal::new(None);
    let l = Memo::new(move |_| {
        look.state
            .get()
            .data
            .filter(|d| d.call.to_uppercase() == call.to_uppercase() || true)
    });
    let info2 = info.clone();
    Effect::new(move |_| {
        if let Some(_l) = l.get() {
            let i = info2.clone();
            spawn_local(async move {
                at.sset(api::awards::place(&i.call, i.grid.as_deref().unwrap_or("")).await);
            });
        }
    });
    Effect::new({
        let c = info.call.clone();
        move |_| {
            if let Some(b) = boxr.get() {
                let o = web_sys::FocusOptions::new();
                o.set_prevent_scroll(true);
                let _ = b.focus_with_options(&o);
            }
            remember_call(&c);
        }
    });
    let mhz = info.freq;
    let band_name = mhz.and_then(band_of_mhz);
    let halt = move |_| {
        spawn_local(async move {
            match api::wsjtx::halt("", false, "call panel").await {
                Ok(_) => say("Halt TX sent to WSJT-X.", Tone::Tx),
                Err(e) => say(format!("Halt TX failed: {}", e.message), Tone::Bad),
            }
        })
    };
    let info_h = info.clone();
    let info_p = info.clone();
    let info_w = info.clone();
    let c_title = info.call.clone();
    let c_close = info.call.clone();
    let c_link = info.call.clone();
    let c_lb = info.call.clone();
    let c_dlg = info.call.clone();
    let c_path = info.call.clone();
    let path_digital = path == "/digital";
    view! {
        <aside node_ref=boxr tabindex="-1" class="callpanel" role="dialog" aria-label=format!("Station {c_dlg}")
            on:keydown=move |e: web_sys::KeyboardEvent| { e.stop_propagation(); if e.repeat() && e.key() == "Enter" { e.prevent_default(); } if e.key() == "Escape" { e.prevent_default(); close_call(); } }>
            {move || (!narrow.get()).then(|| view! { <div style="display: flex; flex-direction: column; gap: 6px"><UtcClock size=30 /><TxMeter /></div> })}
            <div style="display: flex; align-items: center; gap: 10px">
                <h2 class="m" style="font-size: 24px; flex: 1; min-width: 0; overflow-wrap: anywhere">{c_title}</h2>
                {move || (narrow.get() && path_digital).then(|| view! { <button type="button" class="ss-btn ss-btn-danger" on:click=halt>"Halt TX"</button> })}
                <button type="button" class="ss-btn" aria-label=format!("Close {c_close}") on:click=move |_| close_call()>"Close"</button>
            </div>
            <div aria-live="polite" style="display: flex; flex-direction: column; gap: 4px">
                {move || {
                    let st = look.state.get();
                    match (st.data, st.error) {
                        (None, Some(e)) => view! { <div class="ss-muted" style="font-size: 13px">"Lookup failed: "{e}" "<button type="button" class="ss-btn" on:click=move |_| look.reload()>"Try again"</button></div> }.into_any(),
                        (None, None) => view! { <div class="ss-muted" style="font-size: 13px">"Looking up…"</div> }.into_any(),
                        (Some(l), _) => {
                            let place = [l.city.clone(), l.state.clone(), l.entity.clone().or(l.country.clone())].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                            let qsl = lookup::qsl_line(&l.qsl);
                            let logged = past.state.get().data.and_then(|h| h.rows.iter().chain(h.old.iter()).find(|q| !q.field("GRIDSQUARE").is_empty()).map(|q| q.field("GRIDSQUARE").to_string()));
                            view! {
                                <div style="font-size: 16px; font-weight: 600">{l.name.clone().unwrap_or_else(|| if l.found { "No name listed".into() } else { "Name not known".into() })}</div>
                                {(!place.is_empty()).then(|| view! { <div style="font-size: 13px">{place.clone()}</div> })}
                                <PathLine l=l.clone() info=info_p.clone() logged=logged />
                                {l.utc_offset.map(|o| view! { <div class="ss-muted" style="font-size: 13px">"Their time "{lookup::local_time(o)}</div> })}
                                {qsl.map(|q| view! { <div class="ss-muted" style="font-size: 13px">"QSL: "{q}</div> })}
                                <button type="button" class="ss-btn ss-btn-primary" on:click={let c = l.call.clone(); move |_| { close_call(); crate::components::qsl::mark::write_card(c.clone(), None); }}>"Write card"</button>
                                <crate::components::qsl::mark::MarkControl call=l.call.clone() />
                            }.into_any()
                        }
                    }
                }}
            </div>
            <section aria-label="Needed for" style="display: flex; flex-wrap: wrap; gap: 6px">
                {move || {
                    let (Some(awd), Some(l), Some(at)) = (aw.state.get().data, look.state.get().data, at.get()) else {
                        return (aw.state.get().error.is_some() || look.state.get().error.is_some()).then(|| view! { <span class="ss-muted" style="font-size: 13px">"What it is needed for is not known right now."</span> }.into_any());
                    };
                    Some(match needs_for(&awd, l.dxcc, l.entity.as_deref(), at.as_deref(), band_name) {
                        None => view! { <span class="ss-muted" style="font-size: 13px">"Country not known, so no award check."</span> }.into_any(),
                        Some(ns) => ns.into_iter().map(|x| view! { <span class=match x.tone { "new" => "ss-tag ss-info", "unconfirmed" => "ss-tag ss-warn", _ => "ss-tag" } style="white-space: normal; height: auto; min-height: 22px">{x.text}</span> }).collect_view().into_any(),
                    })
                }}
            </section>
            <section aria-label="Contacts" style="display: flex; flex-direction: column; gap: 8px">
                {move || {
                    let st = past.state.get();
                    match (st.data, st.error) {
                        (None, Some(e)) => view! { <div class="ss-muted" style="font-size: 13px">"Log not loaded: "{e}</div> }.into_any(),
                        (None, None) => view! { <div class="ss-muted" style="font-size: 13px">"Checking the log…"</div> }.into_any(),
                        (Some(h), _) => {
                            let sts = a.stations.get();
                            let mut names: Vec<String> = vec![];
                            for q in h.old.iter().filter(|q| !busted(q)) { if let Some(s) = sts.iter().find(|s| s.id == q.station && s.archive) { if !names.contains(&s.name) { names.push(s.name.clone()); } } }
                            view! { <Worked rows=h.rows.clone() />{(!names.is_empty()).then(|| view! { <div class="ss-muted" style="font-size: 12px">"Also worked from "{names.join(" and ")}", not counted."</div> })} }.into_any()
                        }
                    }
                }}
            </section>
            <div style="display: flex; flex-direction: column; gap: 8px">
                <A class="ss-btn ss-btn-primary" to=work_url(&info_w) style="justify-content: center" title="Fills in the log form. It does not tune or transmit.">"Open in log form"</A>
                <div style="display: flex; gap: 8px; flex-wrap: wrap">
                    <A class="ss-btn" to=logbook_url(&base_call(&c_lb)) style="flex: 1; justify-content: center">"See in logbook"</A>
                    <a class="ss-btn" href=qrz_url(&c_link) target="_blank" rel="noreferrer" style="flex: 1; justify-content: center">"Open on QRZ"</a>
                </div>
            </div>
        </aside>
    }
}

#[component]
fn PathLine(l: lookup::Lookup, info: CallInfo, logged: Option<String>) -> impl IntoView {
    let a = app();
    let known = info.grid.is_some() || l.grid.is_some() || l.lat.is_some() || logged.is_some();
    let ci = info.call.clone();
    let cty = use_load(move || {
        let c = ci.clone();
        async move {
            if known {
                Ok(None)
            } else {
                Ok(lookup::dxcc_resolve(&c).await.ok())
            }
        }
    });
    move || {
        let sts = a.stations.get();
        let me = live_station(&sts, &local_today());
        let from = me.as_ref().and_then(|m| {
            grid_to_lat_lon(
                m.here
                    .as_ref()
                    .map(|h| h.grid.as_str())
                    .filter(|g| !g.is_empty())
                    .unwrap_or(&m.grid),
            )
        })?;
        let heard = info.grid.as_deref().and_then(grid_to_lat_lon);
        let home = l.grid.as_deref().and_then(grid_to_lat_lon);
        let point = match (l.lat, l.lon) {
            (Some(lat), Some(lon)) => Some(LatLon { lat, lon }),
            _ => None,
        };
        let log = logged.as_deref().and_then(grid_to_lat_lon);
        let middle = cty
            .state
            .get()
            .data
            .flatten()
            .filter(|c| ![291, 1, 15, 150].contains(&c.dxcc))
            .map(|c| LatLon {
                lat: c.lat,
                lon: c.lon,
            });
        let has = (
            heard.is_some(),
            home.is_some(),
            point.is_some(),
            log.is_some(),
        );
        let to = heard.or(home).or(point.map(|p| p)).or(log).or(middle)?;
        let (km, bearing) = path_to(&from, &to);
        let rough = !has.0
            && !has.1
            && (if has.2 {
                l.from.get("lat").map_or(false, |s| s == "cty")
            } else {
                !has.3
            });
        let note = if rough {
            format!(
                "to the middle of {}",
                l.entity.clone().unwrap_or_else(|| "the country".into())
            )
        } else if has.0 {
            format!(
                "to {}, as heard",
                info.grid.clone().unwrap_or_default().to_uppercase()
            )
        } else if !has.1 && !has.2 && has.3 {
            format!("to {}, from your log", logged.clone().unwrap_or_default())
        } else {
            String::new()
        };
        Some(
            view! { <div style="font-size: 13px"><b class="m">{miles(km)}</b>" at "<b class="m">{bearing.round() as i64}"°"</b>" "<span class="ss-muted">{note}</span></div> },
        )
    }
}

/// Mounted once, in the shell: never inside the row a call sits in, so nothing clicked here can reach that row.
#[component]
pub fn CallPanel() -> impl IntoView {
    let open = open_signal();
    let r = router();
    let page = Memo::new(move |_| route_of(&r.path.get()));
    // another page: the panel's job is done (its own buttons lead to other pages)
    let was = std::cell::RefCell::new(page.get_untracked());
    Effect::new(move |_| {
        let p = page.get();
        let mut w = was.borrow_mut();
        if *w != p {
            *w = p;
            close_call();
        }
    });
    let last = std::cell::RefCell::new(open.get_untracked());
    Effect::new(move |_| {
        let now = open.get();
        let before = last.replace(now.clone());
        if before.is_some() && now.is_none() {
            let at = doc().active_element();
            if let Some(at) = at {
                if at.tag_name() != "BODY" && at.closest(".callpanel").ok().flatten().is_none() {
                    return;
                }
            }
            match before.and_then(|b| b.from) {
                Some(f) if f.is_connected() => {
                    let o = web_sys::FocusOptions::new();
                    o.set_prevent_scroll(true);
                    let _ = f.focus_with_options(&o);
                }
                _ => {
                    if let Some(m) = doc()
                        .get_element_by_id("main")
                        .and_then(|m| m.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        let _ = m.focus();
                    }
                }
            }
        }
    });
    for k in ["click", "dblclick", "mousedown", "pointerdown"] {
        listen_capture(&win(), k, move |e: web_sys::Event| {
            if swallows(
                e.target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .as_ref(),
            ) {
                e.stop_propagation();
                e.prevent_default();
            }
        });
    }
    // Escape from anywhere, not only inside the panel; the page still gets the key too
    listen(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        if e.key() == "Escape"
            && doc()
                .query_selector("dialog[open]")
                .ok()
                .flatten()
                .is_none()
        {
            close_call();
        }
    });
    listen_capture(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        if swallows_key(
            &e.key(),
            e.repeat(),
            e.target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .as_ref(),
        ) {
            e.stop_propagation();
            e.prevent_default();
        }
    });
    move || {
        open.get().map(|o| {
            let p = page.get_untracked();
            view! { <Panel info=o.info.clone() path=p /> }
        })
    }
}
pub fn use_call_panel() -> Signal<bool> {
    let o = open_signal();
    Signal::derive(move || o.get().is_some())
}
