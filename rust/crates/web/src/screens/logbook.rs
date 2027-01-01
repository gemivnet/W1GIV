//! Logbook: every QSO from every station, live from /api/qsos. Archive stations show dimmed and read-only.
//! LoTW, QRZ Logbook, Club Log, HamQTH and World Radio League state side by side (web/src/screens/Logbook.tsx).
use crate::{
    api::{self, Qso, logentry, logsvc, qrz},
    app::app,
    components::{
        calllink::CallLink,
        icon::Icon,
        log::{addqso::AddQso, imports::Imports, list::*},
        statuscard::StatusCard,
        statusicon::{StatusIcon, StatusKey},
    },
    geo::grid_path,
    router::{A, go, query_of, query_state, router},
    status::sync_line,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::{cell::Cell, rc::Rc};
use wasm_bindgen::JsCast;

const PAGE: i64 = 50;
const QRZ_F: &[(&str, &str)] = &[
    ("", "QRZ: Any"),
    ("confirmed", "QRZ confirmed"),
    ("uploaded", "QRZ uploaded"),
    ("new", "QRZ to upload"),
    ("error", "QRZ error"),
    ("skip", "QRZ skipped"),
];
const CL_F: &[(&str, &str)] = &[
    ("", "Club Log: Any"),
    ("matched", "Club Log matched"),
    ("unmatched", "Club Log, no match yet"),
    ("error", "Not on Club Log"),
];
const HQ_F: &[(&str, &str)] = &[
    ("", "HamQTH: Any"),
    ("matched", "HamQTH matched"),
    ("unmatched", "HamQTH, no match"),
    ("error", "Not on HamQTH"),
];
const WRL_F: &[(&str, &str)] = &[
    ("", "WRL: Any"),
    ("uploaded", "On World Radio League"),
    ("error", "Not on World Radio League"),
];
const MON: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Phone date: "Dec 8" this year, "Jun 22 '24" before, never an ambiguous 24-06-22.
fn short_date(iso: &str) -> String {
    let d = js_sys::Date::new(&iso.into());
    if d.get_time().is_nan() {
        return iso.chars().take(10).collect();
    }
    let md = format!("{} {}", MON[d.get_utc_month() as usize], d.get_utc_date());
    if d.get_utc_full_year() == js_sys::Date::new_0().get_utc_full_year() {
        md
    } else {
        format!("{md} '{:02}", d.get_utc_full_year() % 100)
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
struct Who {
    #[serde(default)]
    name: String,
    #[serde(default)]
    place: String,
    #[serde(default)]
    grid: Option<String>,
}

fn sel_filter(
    id: &'static str,
    label: &'static str,
    value: Signal<String>,
    set: Callback<String>,
    list: &'static [(&'static str, &'static str)],
) -> impl IntoView {
    view! { <select class="ss-input ss-input-sm flt" aria-label=label id=id prop:value=move || value.get() on:change=move |e| set.run(value_of(&e))>
    {list.iter().map(|(v, t)| { let v = *v; view! { <option value=v selected=move || value.get() == v>{*t}</option> } }).collect_view()}</select> }
}

/// A button that opens a small panel under it; a click elsewhere or Esc closes it.
#[component]
fn Menu(
    label: &'static str,
    #[prop(into)] text: Signal<String>,
    open: RwSignal<bool>,
    #[prop(optional)] flt: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let node = NodeRef::<leptos::html::Div>::new();
    let button = NodeRef::<leptos::html::Button>::new();
    listen(&win(), "pointerdown", move |e: web_sys::Event| {
        let inside = || {
            node.get_untracked().zip(e.target()).is_some_and(|(n, t)| {
                t.dyn_into::<web_sys::Node>()
                    .is_ok_and(|t| n.contains(Some(&t)))
            })
        };
        if open.get_untracked() && !inside() {
            open.set(false);
        }
    });
    let key = move |e: web_sys::KeyboardEvent| {
        if e.key() == "Escape" && open.get_untracked() {
            e.stop_propagation();
            open.set(false);
            if let Some(b) = button.get_untracked() {
                let _ = b.focus();
            }
        }
    };
    view! {
        <div node_ref=node class="ss-pop ss-pop-end lb-menu" on:keydown=key>
            <button node_ref=button type="button" class=if flt { "ss-btn flt" } else { "ss-btn" } aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o)>
                {move || text.get()}<Icon name="chevron" size=14 color="currentColor".to_string() width=2.0 /></button>
            {move || open.get().then(|| view! { <div class="ss-pop-box lb-pop" role="group" aria-label=label>{children()}</div> })}
        </div>
    }
}

#[component]
pub fn Logbook() -> impl IntoView {
    let a = app();
    let narrow = use_narrow();
    let (view_q, set_view) = query_state("view", "all");
    let (station, set_station) = query_state("station", "");
    let (band_f, set_band) = query_state("band", "");
    let (mode_f, set_mode) = query_state("mode", "");
    let (confirmed, set_confirmed) = query_state("confirmed", "");
    let (qrz_f, set_qrz) = query_state("qrz", "");
    let (cl_f, set_cl) = query_state("clublog", "");
    let (hq_f, set_hq) = query_state("hamqth", "");
    let (wrl_f, set_wrl) = query_state("wrl", "");
    let (archive_f, set_archive) = query_state("archive", "1");
    let (q, set_q) = query_state("q", "");
    let (page_q, set_page_q) = query_state("page", "1");
    let (undo_q, set_undo) = query_state("undo", "");
    let (add, set_add) = query_state("add", "");
    let undo = move || undo_q.get().parse::<i64>().unwrap_or(0);
    let page = move || (page_q.get().parse::<f64>().unwrap_or(1.0).floor().max(1.0) as i64) - 1;
    let text = RwSignal::new(q.get_untracked());
    let sel = RwSignal::new(BTreeSet::<i64>::new());
    let busy = RwSignal::new(String::new());
    let note = RwSignal::new(String::new());
    let stamp = RwSignal::new(0u32);
    let card_stamp = RwSignal::new(0u32);
    let file = NodeRef::<leptos::html::Input>::new();

    // a changed filter starts at the first page with nothing selected
    let filter = move |set: Callback<String>| {
        Callback::new(move |v: String| {
            set.run(v);
            set_page_q.run("1".into());
            sel.set(BTreeSet::new());
        })
    };
    let set_page = move |p: i64| {
        set_page_q.run((p + 1).to_string());
        win().scroll_to_with_x_and_y(0.0, 0.0);
    };
    // the search box follows the URL (a link, Back), and the URL follows the box a moment after typing stops
    let pushed = RwSignal::new(q.get_untracked());
    Effect::new(move |_| {
        let v = q.get();
        if v != pushed.get_untracked() {
            pushed.set(v.clone());
            text.set(v);
        }
    });
    let latest = Rc::new(Cell::new(0u32));
    Effect::new(move |_| {
        let t = text.get();
        if t == pushed.get_untracked() {
            return;
        }
        let g = latest.get() + 1;
        latest.set(g);
        let latest = latest.clone();
        after(250, move || {
            if latest.get() == g && text.try_get_untracked().as_ref() == Some(&t) {
                pushed.sset(t.clone());
                filter(set_q).srun(t);
            }
        });
    });

    let facets = use_load(|| api::facets());
    let qrz_state = use_load(|| async { Ok(qrz::state().await.ok()) });
    let cl_state = use_load(|| async { Ok(logsvc::state("clublog").await.ok()) });
    let hq_state = use_load(|| async { Ok(logsvc::state("hamqth").await.ok()) });
    let wrl_state = use_load(|| async { Ok(logsvc::state("wrl").await.ok()) });
    let r = router();
    let search = Memo::new(move |_| list_search(&query_of(&r.path.get())));
    let list = use_load(move || {
        let search = search.get();
        let pg = page();
        let mut params = list_params(&search);
        params.push(("limit", PAGE.to_string()));
        params.push(("offset", (pg * PAGE).to_string()));
        async move { api::qsos(&params).await }
    });
    let held = use_load(|| async { Ok(logentry::held_count().await) });
    let archived = move || {
        a.stations
            .get()
            .into_iter()
            .filter(|s| s.archive)
            .map(|s| s.id)
            .collect::<BTreeSet<_>>()
    };
    let total = move || {
        a.status
            .get()
            .map(|s| s.stations.iter().map(|x| x.total).sum::<i64>())
    };
    let rows = move || list.state.get().data.map(|d| d.0).unwrap_or_default();
    let matches = move || list.state.get().data.map(|d| d.1).unwrap_or(0);

    // who each call is: the QSO's own NAME and QTH first; else the lookup (today's holder of the call), asked only for
    // contacts on live stations (an archive's old calls may have changed hands, and each lookup costs a QRZ query)
    let calls_key = Memo::new(move |_| {
        let ar = archived();
        let mut seen = vec![];
        for r in rows() {
            if !ar.contains(&r.station)
                && r.field("NAME").is_empty()
                && r.field("QTH").is_empty()
                && !seen.contains(&r.call)
            {
                seen.push(r.call.clone());
            }
        }
        seen.join(",")
    });
    let who = use_load(move || {
        let k = calls_key.get();
        async move {
            if k.is_empty() {
                Ok(BTreeMap::<String, Who>::new())
            } else {
                api::get::<BTreeMap<String, Who>>(&format!("/api/who?calls={}", enc(&k))).await
            }
        }
    });
    // the server answers at once for every call it has looked up before; a new one takes it a moment, or has no name at all
    let tries = RwSignal::new((String::new(), 0u32));
    Effect::new(move |_| {
        let key = calls_key.get();
        let st = who.state.get();
        let count = st.data.as_ref().map(|d| d.len()).unwrap_or(0);
        let (k, nn) = tries.get_untracked();
        let nn = if k != key { 0 } else { nn };
        tries.update_untracked(|t| *t = (key.clone(), nn));
        if key.is_empty() || st.loading || count >= key.split(',').count() || nn >= 5 {
            return;
        }
        after_scoped(1500 * 2u32.pow(nn), move || {
            if calls_key.try_get_untracked().as_ref() == Some(&key) {
                tries.try_update_untracked(|t| *t = (key, nn + 1));
                who.reload();
            }
        });
    });

    let reload = move || {
        list.reload();
        (a.refresh).srun(());
        card_stamp.supdate(|x| *x += 1);
    };
    let waiting = move || {
        a.status
            .get()
            .map(|s| s.stations.iter().map(|x| x.to_upload).sum::<i64>())
            .unwrap_or(0)
    };
    let qrz_on = move || {
        qrz_state
            .state
            .get()
            .data
            .flatten()
            .map_or(false, |d| d.stations.iter().any(|s| s.linked))
            || rows()
                .iter()
                .any(|r| r.qrz.as_ref().map_or(false, |z| z.linked == Some(true)))
    };
    let svc_on = move |l: Load<Option<logsvc::SvcState>>, f: fn(&Qso) -> Option<&api::Svc>| {
        l.state.get().data.flatten().map_or(false, |d| d.linked)
            || rows()
                .iter()
                .any(|r| f(r).map_or(false, |z| z.linked == Some(true)))
    };
    let cl_on = move || svc_on(cl_state, |r| r.clublog.as_ref());
    let hq_on = move || svc_on(hq_state, |r| r.hamqth.as_ref());
    let wrl_on = move || svc_on(wrl_state, |r| r.wrl.as_ref());
    let linked = move |l: Load<Option<logsvc::SvcState>>| {
        l.state.get().data.flatten().map_or(false, |d| d.linked)
    };
    let running = move |l: Load<Option<logsvc::SvcState>>| {
        l.state.get().data.flatten().map_or(false, |d| d.running)
    };

    let open = move |id: i64| go(&qso_url(id, &search.get_untracked()));
    let all_on = move || {
        let r = rows();
        let s = sel.get();
        !r.is_empty() && r.iter().all(|x| s.contains(&x.id))
    };
    let toggle = move |id: i64| {
        sel.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        })
    };

    let pull = move || {
        spawn_local(async move {
            busy.set("pull".into());
            note.set(String::new());
            match api::sync(false).await {
                Ok(_) => {
                    say("LoTW pull finished.", Tone::Ok);
                    reload();
                }
                Err(e) => note.sset(format!("LoTW pull failed: {}", e.message)),
            }
            busy.sset(String::new());
        })
    };
    let import_file = move |f: web_sys::File| {
        spawn_local(async move {
            busy.set("import".into());
            note.set(String::new());
            let name = f.name();
            let buf = match wasm_bindgen_futures::JsFuture::from(f.array_buffer()).await {
                Ok(b) => b.unchecked_into::<js_sys::ArrayBuffer>(),
                Err(_) => {
                    busy.sset(String::new());
                    return;
                }
            };
            match logentry::import_adif(&name, &buf).await {
                Ok(r) => {
                    note.sset(if r.held_count > 0 {
                        format!(
                            "{} QSO{} in the log but will not go to LoTW: {}{}",
                            n(r.held_count),
                            if r.held_count == 1 { " is" } else { "s are" },
                            r.held
                                .iter()
                                .take(3)
                                .map(|h| format!("{}: {}", h.call, h.why))
                                .collect::<Vec<_>>()
                                .join(" "),
                            if r.held_count > 3 {
                                format!(" And {} more.", n(r.held_count - 3))
                            } else {
                                String::new()
                            }
                        )
                    } else if r.records > 0 {
                        String::new()
                    } else {
                        format!("{name} has no QSOs in it. Is it an ADIF file?")
                    });
                    stamp.supdate(|x| *x += 1);
                    reload();
                }
                Err(e) => {
                    let refused = e
                        .body
                        .as_ref()
                        .and_then(|b| b.get("refused"))
                        .and_then(|r| r.as_array())
                        .cloned();
                    note.sset(format!(
                        "{name}: {}{}",
                        e.message,
                        refused
                            .filter(|r| !r.is_empty())
                            .map(|r| format!(
                                " ({} records refused, e.g. {})",
                                r.len(),
                                r[0].get("reason").and_then(|x| x.as_str()).unwrap_or("")
                            ))
                            .unwrap_or_default()
                    ));
                }
            }
            busy.sset(String::new());
            if let Some(i) = file.try_get_untracked().flatten() {
                i.set_value("");
            }
        })
    };
    let upload = move || {
        spawn_local(async move {
            let w = waiting();
            if !confirm(Ask {
                title: format!(
                    "Send {} QSO{} to LoTW now?",
                    n(w),
                    if w == 1 { "" } else { "s" }
                ),
                body: Some("LoTW keeps what it is sent for good.".into()),
                action: Some("Upload".into()),
                danger: false,
            })
            .await
            {
                return;
            }
            busy.sset("upload".into());
            say("Uploading to LoTW. It takes about a minute.", Tone::Info);
            match api::sync(true).await {
                Ok(r) => say(
                    sync_line(&r),
                    if r.get("ok").and_then(|o| o.as_bool()).unwrap_or(false) {
                        Tone::Ok
                    } else {
                        Tone::Warn
                    },
                ),
                // a proxy in front gives up long before LoTW answers; the server carries on
                Err(e) => note.sset(if [502, 504, 524].contains(&e.status) {
                    "Still uploading on the server. Reload in a minute to see the result.".into()
                } else {
                    format!("LoTW upload failed: {}", e.message)
                }),
            }
            busy.sset(String::new());
            reload();
        })
    };
    /// A sync the server goes on with after answering: look every 3 s (10 minutes at most), then its last run.
    async fn when_done<R, Fut: std::future::Future<Output = Option<(bool, Option<R>)>>>(
        state: impl Fn() -> Fut,
        tick: impl Fn(),
    ) -> Option<R> {
        for _ in 0..200 {
            gloo_timers::future::TimeoutFuture::new(3000).await;
            let s = state().await;
            tick();
            if let Some((running, last)) = s {
                if !running {
                    return last;
                }
            }
        }
        None
    }
    let sync_qrz = move || {
        spawn_local(async move {
            busy.set("qrz".into());
            note.set(String::new());
            match qrz::sync().await {
                Ok(Some(r)) => say(qrz::run_line(&r), if r.ok { Tone::Ok } else { Tone::Warn }),
                Ok(None) => {
                    say(
                        "QRZ sync running. A long queue takes a few minutes.",
                        Tone::Info,
                    );
                    let last = when_done(
                        || async { qrz::state().await.ok().map(|s| (s.running, s.last_run)) },
                        move || card_stamp.supdate(|x| *x += 1),
                    )
                    .await;
                    if let Some(l) = last {
                        say(qrz::run_line(&l), if l.ok { Tone::Ok } else { Tone::Warn });
                    }
                }
                Err(e) => note.sset(format!("QRZ sync failed: {}", e.message)),
            }
            busy.sset(String::new());
            qrz_state.reload();
            reload();
        })
    };
    // also sends again what the service refused before
    let sync_svc = move |svc: &'static str,
                         name: &'static str,
                         wait: &'static str,
                         st: Load<Option<logsvc::SvcState>>| {
        spawn_local(async move {
            busy.set(svc.into());
            note.set(String::new());
            match logsvc::sync(svc, true).await {
                Ok(Some(r)) => say(
                    logsvc::run_line(svc, &r),
                    if r.ok { Tone::Ok } else { Tone::Warn },
                ),
                Ok(None) => {
                    say(wait, Tone::Info);
                    let last = when_done(
                        || async move {
                            logsvc::state(svc)
                                .await
                                .ok()
                                .map(|s| (s.running, s.last_run))
                        },
                        move || card_stamp.supdate(|x| *x += 1),
                    )
                    .await;
                    if let Some(l) = last {
                        say(
                            logsvc::run_line(svc, &l),
                            if l.ok { Tone::Ok } else { Tone::Warn },
                        );
                    }
                }
                Err(e) => note.sset(format!("{name} sync failed: {}", e.message)),
            }
            busy.sset(String::new());
            st.reload();
            reload();
        })
    };
    let select_all = move || {
        spawn_local(async move {
            busy.set("select".into());
            let mut params = list_params(&search.get_untracked());
            params.retain(|_| true);
            match logentry::qso_ids(&params).await {
                Ok(ids) => sel.sset(ids.into_iter().collect()),
                Err(e) => note.sset(e.message),
            }
            busy.sset(String::new());
        })
    };
    // exports come from the server: LoTW and card state in their own ADIF fields, internal fields left out
    let export_all = move || logentry::adif_url(&list_params(&search.get()));
    let export_selected = move || {
        spawn_local(async move {
            let ids: Vec<i64> = sel.get_untracked().into_iter().collect();
            match logentry::export_ids(&ids).await {
                Ok(t) => download(&format!("w1giv-{}-qsos.adi", ids.len()), &t),
                Err(e) => note.sset(e.message),
            }
        })
    };
    /// On a row: Enter opens it, the arrows move, the space bar selects. Keys in its links and boxes are theirs.
    let row_key = move |e: web_sys::KeyboardEvent, id: i64| {
        if e.target() != e.current_target() {
            return;
        }
        let cur = e
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
        let key = e.key();
        let to = match key.as_str() {
            "ArrowDown" => cur.and_then(|c| c.next_element_sibling()),
            "ArrowUp" => cur.and_then(|c| c.previous_element_sibling()),
            _ => None,
        };
        if key == "Enter" {
            open(id);
        } else if key == " " {
            toggle(id);
        } else if let Some(t) = to.and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = t.focus();
        } else {
            return;
        }
        e.prevent_default();
    };
    let btn_dark = "background: var(--ink-2); color: var(--ground)";
    let (sync_open, more_open) = (RwSignal::new(false), RwSignal::new(false));
    let sync_text = Signal::derive(move || {
        let b = busy.get();
        if b == "pull" {
            "Pulling…".to_string()
        } else if b == "upload" {
            "Uploading…".into()
        } else if ["qrz", "clublog", "hamqth", "wrl"].contains(&b.as_str()) {
            "Syncing…".into()
        } else if waiting() > 0 {
            format!("Sync ({} for LoTW)", n(waiting()))
        } else {
            "Sync".into()
        }
    });
    // how many of the filters inside are on, so a short list is never a riddle
    let more_text = Signal::derive(move || {
        let on = [qrz_f.get(), cl_f.get(), hq_f.get(), wrl_f.get()]
            .iter()
            .filter(|x| !x.is_empty())
            .count()
            + usize::from(archive_f.get() == "0");
        if on > 0 {
            format!("More filters ({on} on)")
        } else {
            "More filters".into()
        }
    });
    let view_opts = pairs(&[
        ("all", "All"),
        ("month", "This month"),
        ("unconfirmed", "Unconfirmed"),
        ("upload", "To upload"),
    ]);

    view! {
        <PageHeader title="Logbook" sub_node=view! { {move || total().map(|t| format!("{} contacts · {} station profiles", n(t), a.stations.get().len()))} }.into_any()>
            <label style="position: relative; display: flex; align-items: center">
                <span style="position: absolute; left: 10px; display: flex"><Icon name="search" size=14 color="var(--muted)".to_string() width=2.0 /></span>
                <input aria-label="Search log" placeholder="Call, grid, state, note" prop:value=move || text.get() on:input=move |e| text.set(value_of(&e))
                    style="height: 32px; width: 240px; border: 1px solid var(--line-strong); border-radius: var(--radius-md); padding: 0 10px 0 30px; font: inherit; font-size: 13px" />
            </label>
            <button class="ss-btn ss-btn-primary" type="button" aria-expanded=move || (!add.get().is_empty()).to_string() on:click=move |_| set_add.run(if add.get_untracked().is_empty() { "1".into() } else { String::new() })>{move || if add.get().is_empty() { "Add QSO" } else { "Close the form" }}</button>
            <input node_ref=file type="file" accept=".adi,.adif,.txt" hidden on:change=move |e| { if let Some(f) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()).and_then(|i| i.files()).and_then(|l| l.get(0)) { import_file(f); } } />
            <button class="ss-btn" disabled=move || !busy.get().is_empty() on:click=move |_| { if let Some(i) = file.get() { i.click(); } }>{move || if busy.get() == "import" { "Importing…" } else { "Import ADIF" }}</button>
            <a class="ss-btn" href=export_all download>"Export ADIF"</a>
            <Menu label="Sync the log" text=sync_text open=sync_open>
                <button class="ss-btn" disabled=move || !busy.get().is_empty() on:click=move |_| { sync_open.set(false); pull(); }>{move || if busy.get() == "pull" { "Pulling…" } else { "Pull from LoTW" }}</button>
                <button class="ss-btn" disabled=move || { !busy.get().is_empty() || waiting() == 0 } title=move || { if waiting() > 0 { "Sign and send what is waiting to LoTW" } else { "Nothing is waiting for LoTW" } } on:click=move |_| { sync_open.set(false); upload(); }>{move || if busy.get() == "upload" { "Uploading…".to_string() } else if waiting() > 0 { format!("Upload {} now", n(waiting())) } else { "Upload now".to_string() }}</button>
                {move || qrz_on().then(|| view! { <button class="ss-btn" disabled=move || !busy.get().is_empty() || qrz_state.state.get().data.flatten().map_or(false, |d| d.running) on:click=move |_| { sync_open.set(false); sync_qrz(); }>{move || if busy.get() == "qrz" { "Syncing…" } else { "Sync QRZ" }}</button> })}
                {move || linked(cl_state).then(|| view! { <button class="ss-btn" disabled=move || !busy.get().is_empty() || running(cl_state) title="Send what Club Log is missing, including QSOs it refused before" on:click=move |_| { sync_open.set(false); sync_svc("clublog", "Club Log", "Club Log sync running. A long queue takes a minute or two.", cl_state); }>{move || if busy.get() == "clublog" { "Syncing…" } else { "Sync Club Log" }}</button> })}
                {move || linked(hq_state).then(|| view! { <button class="ss-btn" disabled=move || !busy.get().is_empty() || running(hq_state) title="Send what HamQTH is missing, including QSOs it refused before. HamQTH emails you when more than 200 go at once" on:click=move |_| { sync_open.set(false); sync_svc("hamqth", "HamQTH", "HamQTH sync running. A long queue takes a few minutes.", hq_state); }>{move || if busy.get() == "hamqth" { "Syncing…" } else { "Sync HamQTH" }}</button> })}
                {move || linked(wrl_state).then(|| view! { <button class="ss-btn" disabled=move || !busy.get().is_empty() || running(wrl_state) title="Send what World Radio League is missing, including QSOs it refused before" on:click=move |_| { sync_open.set(false); sync_svc("wrl", "World Radio League", "World Radio League sync running. A whole log takes a few minutes.", wrl_state); }>{move || if busy.get() == "wrl" { "Syncing…" } else { "Sync WRL" }}</button> })}
            </Menu>
        </PageHeader>

        <StatusCard stamp=card_stamp />

        {move || (!add.get().is_empty()).then(|| view! { <section class="ss-panel" aria-label="Add a QSO" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
            <h2>"Add a QSO"</h2><AddQso draft="logbook.add" on_saved=Callback::new(move |_| reload()) /></section> })}

        {move || (undo() > 0).then(|| view! { <div class="ss-well" role="status" style="font-size: 13px; display: flex; gap: 10px; align-items: center">"QSO deleted."
            <button class="ss-btn" type="button" on:click=move |_| { let u = undo(); spawn_local(async move { match logentry::restore(u).await {
                Ok(r) => { (a.refresh).srun(()); go(&format!("/qso/{}", r.get("id").and_then(|i| i.as_i64()).unwrap_or(0))); }
                Err(e) => { note.sset(e.message); set_undo.srun(String::new()); } } }); }>"Undo"</button></div> })}
        <Imports stamp=stamp on_undone=Callback::new(move |_| reload()) />
        {move || { let t = note.get(); (!t.is_empty()).then(|| view! { <div class="ss-well" role="status" style="font-size: 13px">{t}</div> }) }}
        {move || { let h = held.state.get().data.unwrap_or(0); (h > 0).then(|| view! { <div class="ss-well" role="status" style="font-size: 13px">
            {h}" QSO"{if h == 1 { "" } else { "s" }}" from WSJT-X "{if h == 1 { "is" } else { "are" }}" held for review and not in the log yet. "<A to="/digital">"Review on the Digital page"</A>"."</div> }) }}
        {move || { let lu = a.status.get().map(|s| s.last_upload).unwrap_or(Value::Null); let failed = lu.get("ok").and_then(|o| o.as_bool()) == Some(false);
            (view_q.get() == "upload" && failed).then(|| { let at = lu.get("at").and_then(|x| x.as_str()).unwrap_or("").to_string(); let retry = a.status.get().and_then(|s| s.retry).and_then(|r| r.get("at").and_then(|x| x.as_str()).map(String::from));
                view! { <div class="ss-well" role="status" style="font-size: 13px; color: var(--warn-ink)">
                    "The last LoTW upload failed ("{date(&at)}" "{utc(&at)}" UTC): "{lu.get("summary").and_then(|x| x.as_str()).unwrap_or("").to_string()}"."{match retry { Some(r) => format!(" The server {} again at {} UTC.", if lu.get("summary").and_then(|x| x.as_str()).is_some_and(|x| x.contains(crate::status::NIGHTLY)) { "looks" } else { "tries" }, utc(&r)), None => " It tries again with the nightly sync.".to_string() }}</div> } }) }}

        <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
            <Seg label="Saved views" value=view_q options=view_opts on_change=filter(set_view) />
            <div style="width: 1px; height: 20px; background: var(--line); margin: 0 4px"></div>
            <select class="ss-input ss-input-sm flt lb-station" aria-label="Station" prop:value=move || station.get() on:change=move |e| filter(set_station).run(value_of(&e))>
                <option value="">"Station: All"</option>
                {move || a.stations.get().into_iter().map(|s| { let id = s.id.clone(); view! { <option value=s.id.clone() selected=move || station.get() == id>{s.name.clone()}</option> } }).collect_view()}
                {move || { let s = station.get(); (!s.is_empty() && !a.stations.get().iter().any(|x| x.id == s)).then(|| { let t = if s == "unassigned" { "No station".to_string() } else { s.clone() }; view! { <option value=s.clone() selected=true>{t}</option> } }) }}
            </select>
            <select class="ss-input ss-input-sm flt" aria-label="Band" prop:value=move || band_f.get() on:change=move |e| filter(set_band).run(value_of(&e))>
                <option value="">"Band: All"</option>
                {move || facets.state.get().data.map(|f| f.bands).unwrap_or_default().into_iter().map(|b| { let b2 = b.clone(); view! { <option value=b.clone() selected=move || band_f.get() == b2>{band_name(&b)}</option> } }).collect_view()}
            </select>
            <select class="ss-input ss-input-sm flt" aria-label="Mode" prop:value=move || mode_f.get() on:change=move |e| filter(set_mode).run(value_of(&e))>
                <option value="">"Mode: All"</option>
                {move || facets.state.get().data.map(|f| f.modes).unwrap_or_default().into_iter().map(|m| { let m2 = m.clone(); view! { <option value=m.clone() selected=move || mode_f.get() == m2>{m.clone()}</option> } }).collect_view()}
            </select>
            <select class="ss-input ss-input-sm flt" aria-label="Confirmed" prop:value=move || confirmed.get() on:change=move |e| filter(set_confirmed).run(value_of(&e)) disabled=move || view_q.get() == "unconfirmed">
                <option value="">"Confirmed: Any"</option><option value="yes">"Confirmed"</option><option value="no">"Not confirmed"</option>
            </select>
            <Menu label="More filters" text=more_text open=more_open flt=true>
            {move || qrz_on().then(|| sel_filter("f-qrz", "QRZ logbook", qrz_f, filter(set_qrz), QRZ_F))}
            {move || cl_on().then(|| sel_filter("f-cl", "Club Log", cl_f, filter(set_cl), CL_F))}
            {move || hq_on().then(|| sel_filter("f-hq", "HamQTH", hq_f, filter(set_hq), HQ_F))}
            {move || wrl_on().then(|| sel_filter("f-wrl", "World Radio League", wrl_f, filter(set_wrl), WRL_F))}
            <label class="ss-check" style="display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink-2)">
                <input type="checkbox" prop:checked=move || archive_f.get() != "0" on:change=move |e| filter(set_archive).run(if checked_of(&e) { "1".into() } else { "0".into() }) />"Show archive stations"
            </label>
            </Menu>
        </div>

        {move || (!sel.get().is_empty()).then(|| view! {
            <div style="display: flex; align-items: center; gap: 12px; background: var(--ink); color: var(--ground); border-radius: var(--radius-lg); padding: 8px 10px 8px 14px; font-size: 13px; flex-wrap: wrap">
                <span style="font-weight: 600">{n(sel.get().len() as i64)}" selected"</span>
                {move || (all_on() && (sel.get().len() as i64) < matches()).then(|| view! { <button class="ss-btn ss-btn-sm" style=btn_dark disabled=move || !busy.get().is_empty() on:click=move |_| select_all()>"Select all "{n(matches())}" that match"</button> })}
                <div style="flex: 1"></div>
                <button class="ss-btn ss-btn-sm" style=btn_dark on:click=move |_| sel.set(BTreeSet::new())>"Clear"</button>
                <button class="ss-btn ss-btn-sm" style=btn_dark on:click=move |_| export_selected()>"Export ADIF"</button>
                {move || (sel.get().len() == 1).then(|| view! { <button class="ss-btn ss-btn-sm" style=btn_dark on:click=move |_| { if let Some(id) = sel.get_untracked().iter().next().copied() { crate::components::qsl::mark::write_card(String::new(), Some(id)); } }>"Write card"</button> })}
            </div> })}

        <section class="ss-panel" aria-label="Contacts" style="overflow: hidden">
            {move || {
                let st = list.state.get();
                if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=list.reloader() /> }.into_any(); }
                let Some((rows, total)) = st.data.clone() else { return view! { <Loading /> }.into_any() };
                let pg = page();
                let table = if rows.is_empty() {
                    view! { <div class="ss-empty">{if pg > 0 { view! { "Nothing on this page. "<button class="ss-btn" on:click=move |_| set_page(0)>"First page"</button> }.into_any() } else { "No contacts match.".into_any() }}</div> }.into_any()
                } else {
                    let wide = !narrow.get();
                    let stations = a.stations.get();
                    let ar = archived();
                    let st_of = |id: &str| stations.iter().find(|s| s.id == id).cloned();
                    let show_pwr = wide && rows.iter().any(|r| !r.field("TX_PWR").is_empty());
                    let varies = |k: &str| rows.iter().map(|r| r.field(k).to_string()).collect::<BTreeSet<_>>().len() > 1;
                    let show_station = wide && stations.iter().filter(|s| !s.archive).count() > 1 && rows.iter().map(|r| r.station.clone()).collect::<BTreeSet<_>>().len() > 1;
                    let (show_rig, show_ant) = (wide && varies("MY_RIG"), wide && varies("MY_ANTENNA"));
                    let (zo, ko, ho, wo) = (qrz_on(), cl_on(), hq_on(), wrl_on());
                    let wm = who.state.get().data.unwrap_or_default();
                    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
                    let body = rows.iter().cloned().map(|r| {
                        let old = ar.contains(&r.station);
                        let dim = if old { "color: var(--muted);" } else { "" };
                        let sti = st_of(&r.station);
                        let bust = r.field("APP_W1GIV_BUSTED") == "Y";
                        let own = [r.field("NAME"), r.field("QTH")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                        let (who_text, who_title, holder) = if !own.is_empty() { (own, "From the QSO".to_string(), false) } else { let w = wm.get(&r.call).cloned().unwrap_or_default(); let t = [w.name, w.place].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · "); let ti = if t.is_empty() { String::new() } else { "Current holder of the call, from the lookup".to_string() }; (t, ti, true) };
                        // no grid sent: measured to their callbook address
                        let sent_grid = r.field("GRIDSQUARE").to_string();
                        let (to_grid, grid_tip) = if !sent_grid.is_empty() { (sent_grid.clone(), Some(sent_grid)) } else { let g = wm.get(&r.call).and_then(|w| w.grid.clone()).unwrap_or_default(); let t = (!g.is_empty()).then(|| format!("{g}, their callbook address")); (g, t) };
                        let who_tip = [who_text.clone(), who_title.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("\n");
                        let when_txt = if wide { date(&r.time) } else { format!("{} {}", short_date(&r.time), utc(&r.time)) };
                        let id = r.id;
                        let mode = r.mode_name();
                        let aria = format!("{}, {} {}, {} {} UTC", r.call, band_name(&r.band), mode, date(&r.time), utc(&r.time));
                        let tr_bg = move || if sel.get().contains(&id) { "background: var(--accent-soft)" } else if old { "background: var(--sunken)" } else { "" };
                        let href = qso_url(id, &search.get_untracked());
                        view! {
                            <tr class="click" tabindex="0" aria-label=aria style=tr_bg on:keydown=move |e| row_key(e, id) on:click=move |_| open(id)>
                                <td on:click=|e| e.stop_propagation()><input type="checkbox" aria-label=format!("Select {}", r.call) prop:checked=move || sel.get().contains(&id) on:change=move |_| toggle(id) /></td>
                                <td class="m" title=sti.as_ref().map(|s| format!("{} · {}", s.name, s.grid)) style=format!("{dim} white-space: nowrap")><A to=href attr:tabindex="-1" on:click=|e: web_sys::MouseEvent| e.stop_propagation() style="color: inherit; text-decoration: none">{when_txt}</A></td>
                                {wide.then(|| view! { <td class="m" style=dim.to_string()>{utc(&r.time)}</td> })}
                                <td class="m" style="font-weight: 600; white-space: nowrap"><CallLink call=r.call.clone() style=format!("color: var(--ink); text-decoration: {}", if bust { "line-through" } else { "none" }) />{bust.then(|| view! { <span class="ss-tag ss-bad" style="margin-left: 6px" title="A busted call: it does not count for awards">"Busted"</span> })}</td>
                                {wide.then(|| view! {
                                    <td style=format!("font-size: 12px; color: {}; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 0", if holder { "var(--muted)" } else { "var(--ink-2)" }) title=who_tip.clone()>{who_text.clone()}</td>
                                    <td class="m lb2" style=format!("font-size: 12px; {dim} white-space: nowrap; text-align: right") title=grid_tip.clone()>{grid_path(&sti.as_ref().map(|s| s.grid.clone()).unwrap_or_default(), &to_grid)}</td> })}
                                {if wide { view! { <td>{band_name(&r.band)}</td><td>{mode.clone()}</td> }.into_any() } else { view! { <td>{band_name(&r.band)}" "{mode.clone()}</td> }.into_any() }}
                                {wide.then(|| view! { <td class="m lb2">{logsvc::rst(&r)}</td>
                                    {show_rig.then(|| view! { <td class="lb3 cut" title=(!r.field("MY_RIG").is_empty()).then(|| r.field("MY_RIG").to_string()) style=format!("{dim} white-space: nowrap")>{r.field("MY_RIG").to_string()}</td> })}
                                    {show_ant.then(|| view! { <td class="lb3 cut" title=(!r.field("MY_ANTENNA").is_empty()).then(|| r.field("MY_ANTENNA").to_string()) style=format!("{dim} white-space: nowrap")>{r.field("MY_ANTENNA").to_string()}</td> })} })}
                                {show_pwr.then(|| view! { <td class="m lb3" style=dim.to_string()>{let p = r.field("TX_PWR"); if p.is_empty() { String::new() } else { format!("{} W", p.parse::<f64>().map(|x| x.round() as i64).unwrap_or(0)) }}</td> })}
                                {show_station.then(|| view! { <td class="lb2" style="white-space: nowrap"><span class=if old { "ss-tag" } else { "ss-tag ss-info" }>{match &sti { Some(s) => format!("{}{}", s.grid, if old { " · archive" } else { "" }), None => r.station.clone() }}</span></td> })}
                                <td class="sv"><StatusIcon service="LoTW" state=Some(logsvc::lotw_state(&r)) /></td>
                                {zo.then(|| view! { <td class="sv"><StatusIcon service="QRZ" state=logsvc::qrz_chip(&r) /></td> })}
                                {ko.then(|| view! { <td class="sv"><StatusIcon service="Club Log" state=logsvc::chip(&r, "clublog") /></td> })}
                                {ho.then(|| view! { <td class="sv"><StatusIcon service="HamQTH" state=logsvc::chip(&r, "hamqth") /></td> })}
                                {wo.then(|| view! { <td class="sv"><StatusIcon service="World Radio League" state=logsvc::chip(&r, "wrl") /></td> })}
                            </tr> }
                    }).collect_view();
                    let all = { let s = sel.get(); ids.iter().all(|i| s.contains(i)) };
                    view! {
                        <div style="overflow-x: auto">
                            <style>".lb-t th, .lb-t td { padding: 8px 8px; } .lb-t .cut { max-width: 110px; overflow: hidden; text-overflow: ellipsis; }
                                .lb-t .sv { text-align: center; }
                                @media (max-width: 1500px) { .lb-t .lb3 { display: none; } }
                                @media (max-width: 1240px) { .lb-t .lb2 { display: none; } }
                                @media (max-width: 820px) { .lb-t th, .lb-t td { padding: 8px 4px; font-size: 12px; } .lb-t th:first-child, .lb-t td:first-child { padding-left: 8px; } .lb-t th:last-child, .lb-t td:last-child { padding-right: 8px; } }"</style>
                            <table class="ss-table lb-t">
                                <thead><tr>
                                    <th style="width: 20px"><input type="checkbox" aria-label="Select all on this page" prop:checked=all on:change=move |_| { if all { sel.set(BTreeSet::new()) } else { sel.set(ids.iter().copied().collect()) } } /></th>
                                    <th>{if wide { "Date" } else { "UTC" }}</th>{wide.then(|| view! { <th>"UTC"</th> })}<th>"Call"</th>
                                    {wide.then(|| view! { <th style="width: 34%">"Name · place"</th><th class="lb2" style="text-align: right">"Distance"</th> })}
                                    {if wide { view! { <th>"Band"</th><th>"Mode"</th><th class="lb2">"RST"</th>{show_rig.then(|| view! { <th class="lb3">"Rig"</th> })}{show_ant.then(|| view! { <th class="lb3">"Antenna"</th> })} }.into_any() } else { view! { <th>"Band"</th> }.into_any() }}
                                    {show_pwr.then(|| view! { <th class="lb3">"Power"</th> })}{show_station.then(|| view! { <th class="lb2">"Station"</th> })}
                                    <th class="sv">"LoTW"</th>{zo.then(|| view! { <th class="sv">"QRZ"</th> })}
                                    {ko.then(|| view! { <th class="sv" title="Club Log">{if wide { "Club Log" } else { "CL" }}</th> })}
                                    {ho.then(|| view! { <th class="sv" title="HamQTH">{if wide { "HamQTH" } else { "HQ" }}</th> })}
                                    {wo.then(|| view! { <th class="sv" title="World Radio League">"WRL"</th> })}
                                </tr></thead>
                                <tbody>{body}</tbody>
                            </table>
                        </div> }.into_any()
                };
                view! {
                    {table}
                    {(total > 0).then(|| view! { <StatusKey matches=cl_on() || hq_on() /> })}
                    {(total > 0).then(|| view! {
                        <div style="display: flex; align-items: center; padding: 10px 14px; font-size: 12px; color: var(--muted); gap: 10px; flex-wrap: wrap">
                            <span>"Showing "{n(pg * PAGE + 1)}"–"{n(((pg + 1) * PAGE).min(total))}" of "{n(total)}</span>
                            <div style="flex: 1"></div>
                            <span>"Archive rows are history: nothing new is logged or uploaded there."</span>
                            <button class="ss-btn ss-btn-sm" disabled={pg == 0} on:click=move |_| set_page(pg - 1)>"Previous"</button>
                            <button class="ss-btn ss-btn-sm" disabled={(pg + 1) * PAGE >= total} on:click=move |_| set_page(pg + 1)>"Next"</button>
                        </div> })}
                }.into_any()
            }}
        </section>
    }
}
