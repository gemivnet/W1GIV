//! Station profiles: stations.yaml through /api/stations, per-station counts from /api/status, a mobile profile's position,
//! and each profile's QRZ logbook (web/src/screens/Stations.tsx).
use crate::{
    api::{self, CertInfo, Station, StationSummary, profiles, qrz},
    app::{app, live_station},
    router::A,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

const SETS: [&str; 6] = [
    "Call suffix",
    "Grid",
    "County / state",
    "CQ + ITU zones",
    "LoTW station location",
    "Which awards a QSO counts toward",
];
fn kind_name(k: &str) -> &'static str {
    match k {
        "portable" => "Portable",
        "mobile" => "Mobile",
        _ => "Home",
    }
}
fn today() -> String {
    String::from(js_sys::Date::new_0().to_iso_string())
        .chars()
        .take(10)
        .collect()
}

fn cert_line(certs: &Value, call: &str) -> (String, Option<String>) {
    let Some(arr) = certs.as_array() else {
        return if certs.is_null() {
            ("Checking…".into(), None)
        } else {
            (
                "Could not read the certificate".into(),
                certs
                    .get("error")
                    .and_then(|e| e.as_str())
                    .map(String::from),
            )
        };
    };
    let list: Vec<CertInfo> = arr
        .iter()
        .filter_map(|c| serde_json::from_value(c.clone()).ok())
        .collect();
    let Some(c) = list.iter().find(|x| x.call.eq_ignore_ascii_case(call)) else {
        return (format!("No certificate for {call}"), None);
    };
    (
        format!(
            "{}{}",
            c.status.replace('-', " "),
            c.expires
                .as_ref()
                .filter(|e| !e.is_empty())
                .map(|e| format!(" · expires {}", date(e)))
                .unwrap_or_default()
        ),
        c.qso_from.as_ref().filter(|f| !f.is_empty()).map(|f| {
            format!(
                "Covers QSOs {} to {}",
                date(f),
                c.qso_to
                    .as_ref()
                    .filter(|t| !t.is_empty())
                    .map(|t| date(t))
                    .unwrap_or("open".into())
            )
        }),
    )
}

fn qrz_row(z: Option<&qrz::QrzStation>) -> AnyView {
    let Some(z) = z else {
        return view! { <span class="ss-muted">"Checking…"</span> }.into_any();
    };
    if !z.linked {
        return view! { <span class="ss-muted" title="QRZ_LOGBOOKS on the server: stationId=APIKEY, comma separated">"Not linked: add its API key"</span> }.into_any();
    }
    let c = z.counts.clone();
    let title = z.book.as_ref().and_then(|b| b.callsign.clone()).map(|cs| {
        format!(
            "QRZ logbook of {cs}{}",
            z.book
                .as_ref()
                .and_then(|b| b.count)
                .map(|n_| format!(", {} QSOs on QRZ", n(n_)))
                .unwrap_or_default()
        )
    });
    view! {
        <span style="display: inline-flex; gap: 6px; flex-wrap: wrap; align-items: center">
            <span title=title>"Linked ("{z.key_hint.clone().unwrap_or_default()}")"</span>
            <span class="ss-tag ss-info">{n(c.uploaded + c.confirmed)}" uploaded"</span>
            <span class="ss-tag ss-good">{n(c.confirmed)}" confirmed"</span>
            {(c.new > 0).then(|| view! { <span class="ss-tag ss-warn">{n(c.new)}" to upload"</span> })}
            {(c.error > 0).then(|| view! { <span class="ss-tag ss-bad" title="Open the logbook with the QRZ error filter to see why">{n(c.error)}" refused"</span> })}
            {z.last_error.clone().map(|e| view! { <span class="ss-tag ss-bad" title=e>"Last run stopped"</span> })}
        </span> }.into_any()
}

#[component]
fn Kv(rows: Vec<(String, AnyView, bool)>) -> impl IntoView {
    view! { <dl class="ss-kv" style="grid-template-columns: 96px 1fr; gap: 7px 12px">{rows.into_iter().map(|(k, v, mono)| view! { <dt>{k}</dt><dd class=mono.then_some("m") style="min-width: 0">{v}</dd> }).collect_view()}</dl> }
}

#[component]
fn MobilePosition(s: Station) -> impl IntoView {
    let a = app();
    let grid = RwSignal::new(
        s.here
            .as_ref()
            .map(|h| h.grid.clone())
            .unwrap_or(s.grid.clone()),
    );
    let state = RwSignal::new(
        s.here
            .as_ref()
            .and_then(|h| h.state.clone())
            .unwrap_or_default(),
    );
    let county = RwSignal::new(
        s.here
            .as_ref()
            .and_then(|h| h.county.clone())
            .unwrap_or_default(),
    );
    let note = RwSignal::new(String::new());
    let id = s.id.clone();
    let save = move |src: &'static str, g: String| {
        let id = id.clone();
        spawn_local(async move {
            match profiles::position(&id, &json!({ "grid": g, "state": state.get_untracked(), "county": county.get_untracked(), "source": src })).await {
                Ok(p) => { grid.sset(p.grid.clone()); note.sset(format!("Now {}{}. New QSOs carry it.", p.grid, if src == "gps" { " from GPS" } else { "" })); a.refresh.srun(()); }
                Err(e) => note.sset(e.message),
            }
        });
    };
    let save2 = save.clone();
    let at = s.here.as_ref().and_then(|h| h.at.clone());
    view! {
        <form on:submit=move |e| { e.prevent_default(); save("typed", grid.get_untracked()); } style="display: flex; flex-direction: column; gap: 8px; background: var(--sunken); border-radius: 10px; padding: 10px">
            <span class="ss-label">"Where you are now"{at.map(|a| format!(" · set {} UTC {}", &a.chars().skip(11).take(5).collect::<String>(), &a.chars().take(10).collect::<String>()))}</span>
            <div style="display: flex; gap: 6px; flex-wrap: wrap">
                <input class="ss-input m" aria-label="Grid now" prop:value=move || grid.get() on:input=move |e| grid.set(value_of(&e)) style="width: 90px" />
                <input class="ss-input" aria-label="State now" placeholder="State" prop:value=move || state.get() on:input=move |e| state.set(value_of(&e).to_uppercase()) style="width: 62px" />
                <input class="ss-input" aria-label="County now" placeholder="County" prop:value=move || county.get() on:input=move |e| county.set(value_of(&e)) style="flex: 1; min-width: 90px" />
            </div>
            <div style="display: flex; gap: 6px; flex-wrap: wrap">
                <button class="ss-btn" type="submit" style="height: 30px">"Set"</button>
                <button class="ss-btn" type="button" style="height: 30px" on:click=move |_| { let save2 = save2.clone(); spawn_local(async move { match profiles::gps_grid().await { Ok(g) => { grid.sset(g.clone()); save2("gps", g); } Err(e) => note.sset(e) } }); }>"Use my location"</button>
            </div>
            {move || { let n_ = note.get(); (!n_.is_empty()).then(|| view! { <span role="status" style="font-size: 12px; color: var(--ink-2)">{n_}</span> }) }}
        </form>
    }
}

#[component]
fn ProfileCard(
    s: Station,
    sum: Option<StationSummary>,
    live: bool,
    certs: Value,
    qrz: Option<Option<qrz::QrzStation>>,
    on_edit: Callback<()>,
) -> impl IntoView {
    let t = today();
    let planned = !s.archive
        && s.from
            .as_deref()
            .map_or(false, |f| !f.is_empty() && f > t.as_str());
    let over = !s.archive
        && s.to
            .as_deref()
            .map_or(false, |x| !x.is_empty() && x < t.as_str());
    let (st_label, st_cls) = if s.archive {
        ("Legacy archive".to_string(), "ss-tag")
    } else if live {
        ("Active".into(), "ss-tag ss-good")
    } else if planned {
        (
            format!("Planned · {}", date(s.from.as_deref().unwrap_or(""))),
            "ss-tag ss-info",
        )
    } else if over {
        ("Over".into(), "ss-tag")
    } else {
        ("Not current".into(), "ss-tag")
    };
    let loc = [
        s.county
            .as_ref()
            .filter(|c| !c.is_empty())
            .map(|c| format!("{c} County")),
        s.state.clone().filter(|c| !c.is_empty()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    let zones = [
        s.cq_zone.filter(|z| *z != 0).map(|z| format!("CQ {z}")),
        s.itu_zone.filter(|z| *z != 0).map(|z| format!("ITU {z}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let since = sum
        .as_ref()
        .and_then(|x| x.first.clone())
        .map(|f| f.chars().take(4).collect::<String>())
        .or_else(|| s.from.as_ref().map(|f| f.chars().take(4).collect()));
    let qsos = match &sum {
        Some(x) => format!(
            "{}{}",
            n(x.total),
            since
                .filter(|_| !s.archive)
                .map(|y| format!(" · since {y}"))
                .unwrap_or_default()
        ),
        None => "None yet".into(),
    };
    let lotw = if s.archive {
        "Imported, read-only".to_string()
    } else if s.upload {
        s.tqsl_location
            .as_ref()
            .filter(|l| !l.is_empty())
            .map(|l| format!("Location “{l}”"))
            .unwrap_or("Uploads, no location set".into())
    } else {
        "Not uploaded".into()
    };
    let (cert_text, cert_title) = cert_line(&certs, &s.callsign);
    let mobile = s.kind == "mobile";
    let mut rows: Vec<(String, AnyView, bool)> = vec![
        (
            "Kind".into(),
            kind_name(&s.kind).to_string().into_any(),
            false,
        ),
        (
            "Grid".into(),
            if mobile {
                format!(
                    "{} now · per QSO",
                    s.here
                        .as_ref()
                        .map(|h| h.grid.clone())
                        .unwrap_or(s.grid.clone())
                )
            } else {
                s.grid.clone()
            }
            .into_any(),
            true,
        ),
        ("Location".into(), loc.into_any(), false),
        ("Zones".into(), zones.into_any(), false),
        (
            "LoTW".into(),
            if mobile && s.upload {
                "One location per grid, made at upload".to_string()
            } else {
                lotw
            }
            .into_any(),
            false,
        ),
        ("Contacts".into(), qsos.into_any(), true),
    ];
    if (s.from.is_some() || s.to.is_some()) && !s.archive {
        rows.insert(
            1,
            (
                "Dates".into(),
                format!(
                    "{} to {}",
                    s.from
                        .as_deref()
                        .filter(|f| !f.is_empty())
                        .map(date)
                        .unwrap_or("open".into()),
                    s.to.as_deref()
                        .filter(|f| !f.is_empty())
                        .map(date)
                        .unwrap_or("open".into())
                )
                .into_any(),
                true,
            ),
        );
    }
    if s.archive {
        if let Some(x) = sum.as_ref().filter(|x| x.first.is_some()) {
            rows.push((
                "Dates".into(),
                format!(
                    "{} to {}",
                    date(x.first.as_deref().unwrap_or("")),
                    date(x.last.as_deref().or(x.first.as_deref()).unwrap_or(""))
                )
                .into_any(),
                true,
            ));
        }
    }
    if !s.archive && s.upload {
        let up: AnyView = match &sum { Some(x) => view! {
            <span style="display: inline-flex; gap: 6px; flex-wrap: wrap">
                {(x.to_upload > 0).then(|| view! { <span class="ss-tag ss-warn">{n(x.to_upload)}" to upload"</span> })}
                {(x.uploaded > 0).then(|| view! { <span class="ss-tag ss-info">{n(x.uploaded)}" uploaded"</span> })}
                {(x.in_lotw > 0).then(|| view! { <span class="ss-tag ss-info">{n(x.in_lotw)}" in LoTW"</span> })}
                {(x.confirmed > 0).then(|| view! { <span class="ss-tag ss-good">{n(x.confirmed)}" confirmed"</span> })}
                {(x.total == 0).then(|| view! { <span class="ss-tag">"Nothing logged yet"</span> })}
            </span> }.into_any(), None => view! { <span class="ss-tag">"Nothing logged yet"</span> }.into_any() };
        rows.push(("Upload".into(), up, false));
        rows.push((
            "Certificate".into(),
            view! { <span title=cert_title>{cert_text}</span> }.into_any(),
            false,
        ));
    }
    // None: /api/qrz failed, so say nothing rather than guess
    let qrz_linked = qrz
        .as_ref()
        .and_then(|z| z.as_ref())
        .map_or(false, |z| z.linked);
    if let Some(z) = &qrz {
        rows.push(("QRZ logbook".into(), qrz_row(z.as_ref()), false));
    }
    let rig_ant = [
        s.rig.clone().filter(|r| !r.is_empty()),
        s.antenna.clone().filter(|r| !r.is_empty()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" on ");
    let note = if s.archive {
        format!(
            "Pulled from LoTW. Kept as history: no rig, antenna or power fields, nothing new can be logged to it, and nothing goes to LoTW again.{}",
            if qrz_linked {
                " Its QRZ logbook still gets the whole history."
            } else {
                ""
            }
        )
    } else {
        format!(
            "{}{}",
            if live {
                "New QSOs are logged here."
            } else if planned {
                "Takes over as the live profile on its first day."
            } else if s.kind != "fixed"
                && s.from.as_deref().unwrap_or("").is_empty()
                && s.to.as_deref().unwrap_or("").is_empty()
            {
                "Not live: give it the days you will be out, and it takes over on those days."
            } else {
                "Not the current profile: its dates do not cover today."
            },
            if rig_ant.is_empty() {
                String::new()
            } else {
                format!(" {rig_ant}.")
            }
        )
    };
    let (id, name, name2, callsign) = (
        s.id.clone(),
        s.name.clone(),
        s.name.clone(),
        s.callsign.clone(),
    );
    let archive = s.archive;
    let s2 = s.clone();
    view! {
        <section class="ss-panel" aria-label=name style=format!("padding: 16px 18px; display: flex; flex-direction: column; gap: 12px;{}", if live { " border-color: var(--accent-ink)" } else { "" })>
            <div style="display: flex; align-items: flex-start; gap: 8px">
                <div style="flex: 1; min-width: 0"><h2 style="font-size: 17px; font-weight: 700">{name2.clone()}</h2><div class="m" style="font-size: 13px; color: var(--ink-2); margin-top: 2px">{callsign}</div></div>
                <span class=st_cls>{st_label}</span>
            </div>
            <Kv rows=rows />
            {(mobile && !archive).then(|| view! { <MobilePosition s=s2.clone() /> })}
            <div style="font-size: 12px; color: var(--muted); line-height: 1.5; border-top: 1px solid var(--line); padding-top: 10px; display: flex; flex-direction: column; gap: 6px; margin-top: auto">
                <span>{note}</span>
                <span style="display: flex; gap: 14px"><A to=format!("/logbook?station={}", enc(&id)) style="font-weight: 500">"Open in logbook"</A><button type="button" class="linkbtn" aria-label=format!("Edit {name2}") on:click=move |_| on_edit.run(()) style="font-weight: 500">"Edit"</button></span>
            </div>
        </section>
    }
}

#[derive(Clone, PartialEq)]
struct Form {
    kind: String,
    name: String,
    callsign: String,
    grid: String,
    from: String,
    to: String,
    state: String,
    county: String,
    cq: String,
    itu: String,
    rig: String,
    antenna: String,
    upload: bool,
    archive: bool,
    tqsl: String,
}

#[component]
fn ProfileForm(
    s: Option<Station>,
    kind: String,
    qsos: i64,
    on_done: Callback<Option<String>>,
) -> impl IntoView {
    let a = app();
    let st = s.clone();
    let blank_from = if kind == "fixed" {
        String::new()
    } else {
        today()
    };
    let init = match &s {
        Some(s) => Form {
            kind: s.kind.clone(),
            name: s.name.clone(),
            callsign: s.callsign.clone(),
            grid: s.grid.clone(),
            from: s.from.clone().unwrap_or_default(),
            to: s.to.clone().unwrap_or_default(),
            state: s.state.clone().unwrap_or_default(),
            county: s.county.clone().unwrap_or_default(),
            cq: s.cq_zone.map(|z| z.to_string()).unwrap_or_default(),
            itu: s.itu_zone.map(|z| z.to_string()).unwrap_or_default(),
            rig: s.rig.clone().unwrap_or_default(),
            antenna: s.antenna.clone().unwrap_or_default(),
            upload: s.upload,
            archive: s.archive,
            tqsl: s.tqsl_location.clone().unwrap_or_default(),
        },
        None => Form {
            kind: kind.clone(),
            name: if kind == "mobile" {
                "Mobile".into()
            } else {
                String::new()
            },
            callsign: a
                .stations
                .get_untracked()
                .iter()
                .find(|x| !x.archive)
                .map(|x| x.callsign.clone())
                .unwrap_or_default(),
            grid: String::new(),
            from: blank_from.clone(),
            to: blank_from,
            state: String::new(),
            county: String::new(),
            cq: String::new(),
            itu: String::new(),
            rig: String::new(),
            antenna: String::new(),
            upload: true,
            archive: false,
            tqsl: String::new(),
        },
    };
    let f = RwSignal::new(init);
    let err = RwSignal::new(String::new());
    let k = move || f.get().kind;
    let submit = {
        let st = st.clone();
        move |e: web_sys::SubmitEvent| {
            e.prevent_default();
            let v = f.get_untracked();
            // '' asks the server to derive the zone from the state and grid
            let zone = |z: &str| {
                if z.is_empty() {
                    json!("")
                } else {
                    z.parse::<i64>().map(|x| json!(x)).unwrap_or(json!(z))
                }
            };
            let body = json!({ "kind": v.kind, "name": v.name, "callsign": v.callsign, "grid": v.grid, "from": v.from, "to": v.to, "state": v.state, "county": v.county, "cqZone": zone(&v.cq), "ituZone": zone(&v.itu), "rig": v.rig, "antenna": v.antenna, "upload": v.upload, "archive": v.archive, "tqslLocation": v.tqsl });
            let st = st.clone();
            spawn_local(async move {
                let r = match &st {
                    Some(s) => profiles::update(&s.id, &body).await,
                    None => profiles::create(&body).await,
                };
                match r {
                    Ok(r) => on_done.srun(Some(format!(
                        "{} saved to stations.yaml{}.",
                        r.name,
                        r.tqsl_location
                            .filter(|l| r.upload && !l.is_empty())
                            .map(|l| format!(", LoTW location \"{l}\""))
                            .unwrap_or_default()
                    ))),
                    Err(x) => err.sset(x.message),
                }
            });
        }
    };
    let field = move |label: &'static str,
                      get: fn(&Form) -> String,
                      set: fn(&mut Form, String),
                      mono: bool,
                      typ: &'static str,
                      ph: &'static str,
                      w: i32| {
        view! {
        <label style=format!("display: flex; flex-direction: column; gap: 4px; min-width: 0; flex: 1 1 {w}px")><span class="ss-label">{label}</span>
            <input class=if mono { "ss-input m" } else { "ss-input" } type=typ placeholder=(!ph.is_empty()).then_some(ph) prop:value=move || get(&f.get()) on:input=move |e| f.update(|x| set(x, value_of(&e))) /></label> }
    };
    let title_name = s.as_ref().map(|s| s.name.clone());
    let sname = s.as_ref().map(|s| s.name.clone()).unwrap_or_default();
    let sid = s.as_ref().map(|s| s.id.clone());
    let del = move |_| {
        let (sid, sname) = (sid.clone(), sname.clone());
        spawn_local(async move {
            if confirm(Ask {
                title: format!("Delete {sname}?"),
                body: Some("It has no QSOs, so nothing in the log changes.".into()),
                action: Some("Delete".into()),
                danger: true,
            })
            .await
            {
                if let Some(id) = sid {
                    match profiles::remove(&id).await {
                        Ok(_) => on_done.srun(Some(format!("{sname} deleted."))),
                        Err(x) => err.sset(x.message),
                    }
                }
            }
        });
    };
    let editing = s.is_some();
    view! {
        <form class="ss-panel" aria-label=title_name.clone().map(|n_| format!("Edit {n_}")).unwrap_or("New profile".into()) on:submit=submit style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <h2>{title_name.clone().map(|n_| format!("Edit {n_}")).unwrap_or("New profile".into())}</h2>
                <Seg label="Kind" value=Signal::derive(k) options=pairs(&[("fixed", "Home"), ("portable", "Portable"), ("mobile", "Mobile")]) on_change=Callback::new(move |v: String| f.update(|x| { if v == "portable" && x.from.is_empty() { x.from = today(); x.to = today(); } x.kind = v; })) />
                <div style="flex: 1"></div>
                <span style="font-size: 12px; color: var(--muted)">{move || match k().as_str() { "portable" => "One place for a while: Field Day, a park, a trip. It is the live profile on its days.", "mobile" => "The grid changes per QSO; set where you are as you go. It is the live profile on its days.", _ => "A home station." }}</span>
            </div>
            <div style="display: flex; gap: 12px; flex-wrap: wrap">
                {move || field("Name", |f| f.name.clone(), |f, v| f.name = v, false, "text", if k() == "portable" { "Field Day 2027" } else { "" }, 200)}
                {move || field("Callsign", |f| f.callsign.clone(), |f, v| f.callsign = v, true, "text", if k() == "mobile" { "with /M if you sign it" } else { "" }, 140)}
                {move || field(if k() == "mobile" { "Starting grid" } else { "Grid" }, |f| f.grid.clone(), |f, v| f.grid = v, true, "text", "DM79wa", 110)}
                {field("First day", |f| f.from.clone(), |f, v| f.from = v, false, "date", "", 150)}
                {field("Last day", |f| f.to.clone(), |f, v| f.to = v, false, "date", "", 150)}
            </div>
            <div style="display: flex; gap: 12px; flex-wrap: wrap">
                {move || (k() != "mobile").then(|| field("State", |f| f.state.clone(), |f, v| f.state = v, false, "text", "IL", 70))}
                {move || (k() != "mobile").then(|| field("County", |f| f.county.clone(), |f, v| f.county = v, false, "text", "", 150))}
                {field("CQ zone", |f| f.cq.clone(), |f, v| f.cq = v, true, "text", "from state", 90)}
                {field("ITU zone", |f| f.itu.clone(), |f, v| f.itu = v, true, "text", "from grid", 90)}
                {field("Rig", |f| f.rig.clone(), |f, v| f.rig = v, false, "text", "", 140)}
                {field("Antenna", |f| f.antenna.clone(), |f, v| f.antenna = v, false, "text", "", 140)}
            </div>
            <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: center; font-size: 13px">
                <label class="ss-check" style="display: flex; gap: 6px; align-items: center"><input type="checkbox" prop:checked=move || f.get().upload disabled=move || f.get().archive on:change=move |e| f.update(|x| x.upload = checked_of(&e)) />" Upload to LoTW"</label>
                {editing.then(|| view! { <label class="ss-check" style="display: flex; gap: 6px; align-items: center"><input type="checkbox" prop:checked=move || f.get().archive on:change=move |e| f.update(|x| x.archive = checked_of(&e)) />" Archive (history only)"</label> })}
                {move || (f.get().upload && !f.get().archive).then(|| view! { <label style="display: flex; gap: 6px; align-items: center; flex: 1 1 260px"><span style="color: var(--muted)">"TQSL location"</span><input class="ss-input" prop:value=move || f.get().tqsl placeholder="made from the call and grid" on:input=move |e| f.update(|x| x.tqsl = value_of(&e)) style="flex: 1" /></label> })}
            </div>
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" class="ss-tag ss-bad" style="height: auto; padding: 5px 10px; white-space: normal; align-self: flex-start">{e}</div> }) }}
            <div style="display: flex; gap: 8px; flex-wrap: wrap">
                <button class="ss-btn ss-btn-primary" type="submit">{if editing { "Save" } else { "Add profile" }}</button>
                <button class="ss-btn" type="button" on:click=move |_| on_done.run(None)>"Cancel"</button>
                {(editing && qsos == 0).then(|| view! { <button class="ss-btn" type="button" on:click=del.clone()>"Delete"</button> })}
            </div>
        </form>
    }
}

#[component]
pub fn Stations() -> impl IntoView {
    let a = app();
    let narrow = use_narrow();
    let editing = RwSignal::new(None::<(Option<Station>, String)>);
    let qz = use_load(|| qrz::state());
    // Profiles that overlap in a way the assignment rules cannot settle
    let warn = use_load(move || {
        a.stations.track();
        profiles::warnings()
    });
    let qrz_busy = RwSignal::new(false);
    let before = RwSignal::new(None::<String>);
    let syncing = move || qrz_busy.get() || qz.state.get().data.map_or(false, |d| d.running);
    // a long run answers 202: poll until it is done, then say how it went
    Effect::new(move |_| {
        if qz.state.get().data.map_or(false, |d| d.running) {
            after(3000, move || qz.reload());
        }
    });
    Effect::new(move |_| {
        if let (Some(b), Some(d)) = (before.get(), qz.state.get().data) {
            if !d.running {
                if let Some(r) = d.last_run {
                    if r.finished != b {
                        before.set(None);
                        qrz_busy.set(false);
                        say(qrz::run_line(&r), if r.ok { Tone::Ok } else { Tone::Warn });
                    }
                }
            }
        }
    });
    let sync_qrz = move |_| {
        qrz_busy.set(true);
        spawn_local(async move {
            match qrz::sync().await {
                Ok(None) => {
                    before.sset(Some(
                        qz.state
                            .try_get_untracked()
                            .and_then(|s| s.data)
                            .and_then(|d| d.last_run.map(|r| r.finished))
                            .unwrap_or_default(),
                    ));
                    say(
                        "QRZ sync running: a long queue takes a few minutes. This page updates when it is done.",
                        Tone::Info,
                    );
                    qz.reload();
                }
                Ok(Some(run)) => {
                    say(
                        qrz::run_line(&run),
                        if run.ok { Tone::Ok } else { Tone::Warn },
                    );
                    qrz_busy.sset(false);
                    qz.reload();
                }
                Err(e) => {
                    say(format!("QRZ sync failed: {}", e.message), Tone::Bad);
                    qrz_busy.sset(false);
                    qz.reload();
                }
            }
        });
    };
    let any_linked = move || {
        qz.state
            .get()
            .data
            .map_or(false, |d| d.stations.iter().any(|z| z.linked))
    };
    let done = Callback::new(move |msg: Option<String>| {
        editing.set(None);
        if let Some(m) = msg {
            say(m, Tone::Ok);
            a.refresh.run(());
        }
    });
    view! {
        <PageHeader title="Station Profiles" sub="Where you were when you made the contact">
            {move || any_linked().then(|| view! { <button class="ss-btn" disabled=syncing on:click=sync_qrz>{move || if syncing() { "Syncing QRZ…" } else { "Sync QRZ now" }}</button> })}
            <button class="ss-btn ss-btn-primary" on:click=move |_| editing.set(Some((None, "portable".into())))>"New profile"</button>
        </PageHeader>
        {move || warn.state.get().data.map(|w| w.into_iter().map(|(ids, text)| view! { <div role="alert" class="ss-tag ss-warn" style="height: auto; padding: 8px 12px; font-size: 13px; white-space: normal; line-height: 1.45" data-ids=ids.join("|")>{text}</div> }).collect_view())}
        <div style="display: flex; align-items: center; gap: 14px; background: var(--sunken); border-radius: 12px; padding: 12px 16px; font-size: 13px; color: var(--ink-2); flex-wrap: wrap">
            <span class="ss-label">"A profile sets"</span>
            {move || if narrow.get() {
                let parts: Vec<String> = SETS.iter().enumerate().map(|(i, x)| { let cap = x.chars().next().map_or(false, |c| c.is_ascii_uppercase()) && x.split(' ').next().map_or(false, |w| w.chars().all(|c| c.is_ascii_alphabetic()) && w.chars().skip(1).all(|c| c.is_ascii_lowercase())); if i > 0 && cap { let mut c = x.chars(); format!("{}{}", c.next().unwrap().to_lowercase(), c.as_str()) } else { x.to_string() } }).collect();
                view! { <span>{parts.join(", ")}"."</span> }.into_any()
            } else { SETS.iter().enumerate().map(|(i, x)| view! { {(i > 0).then(|| view! { <span style="color: var(--line-strong)">"·"</span> })}<span>{*x}</span> }).collect_view().into_any() }}
        </div>
        {move || editing.get().map(|(s, kind)| { let q = s.as_ref().map(|s| a.status.get_untracked().and_then(|st| st.stations.iter().find(|x| x.station == s.id).map(|x| x.total)).unwrap_or(0)).unwrap_or(0); view! { <ProfileForm s=s kind=kind qsos=q on_done=done /> } })}
        {move || {
            let sts = a.stations.get();
            if sts.is_empty() { return view! { <div class="ss-panel"><Loading what="Loading station profiles" /></div> }.into_any(); }
            let live = live_station(&sts, &local_today());
            let status = a.status.get();
            let sums = |id: &str| status.as_ref().and_then(|s| s.stations.iter().find(|x| x.station == id).cloned());
            let certs = status.as_ref().map(|s| s.certificates.clone()).unwrap_or(Value::Null);
            let mut order = sts.clone();
            order.sort_by(|x, y| x.archive.cmp(&y.archive).then((y.id == live.as_ref().map(|l| l.id.clone()).unwrap_or_default()).cmp(&(x.id == live.as_ref().map(|l| l.id.clone()).unwrap_or_default()))).then(y.from.clone().unwrap_or_default().cmp(&x.from.clone().unwrap_or_default())));
            let qs = qz.state.get();
            let cards = order.into_iter().map(|s| {
                let q: Option<Option<qrz::QrzStation>> = if qs.error.is_some() && qs.data.is_none() { None } else { Some(qs.data.as_ref().map(|d| d.stations.iter().find(|z| z.station == s.id).cloned().unwrap_or(qrz::QrzStation { linked: false, ..Default::default() }))) };
                let is_live = Some(s.id.clone()) == live.as_ref().map(|l| l.id.clone());
                let s2 = s.clone();
                view! { <ProfileCard s=s.clone() sum=sums(&s.id) live=is_live certs=certs.clone() qrz=q on_edit=Callback::new(move |_| editing.set(Some((Some(s2.clone()), s2.kind.clone())))) /> }
            }).collect_view();
            let adds = [("portable", "Plan an outing", "Field Day, a park, a trip: one grid for some days"), ("mobile", "Mobile", "The grid follows you, QSO by QSO")].into_iter().map(|(k, t, sub)| view! {
                <button on:click=move |_| editing.set(Some((None, k.to_string()))) style="border: 1.5px dashed var(--line-strong); border-radius: var(--radius-lg); background: var(--surface); display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 6px; font: inherit; color: var(--ink-2); cursor: pointer; min-height: 200px; padding: 16px; text-align: center">
                    <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="var(--accent-ink)" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14 M5 12h14" /></svg>
                    <span style="font-size: 14px; font-weight: 600">{t}</span><span style="font-size: 12px; color: var(--muted)">{sub}</span>
                </button> }).collect_view();
            view! { <div style="display: grid; grid-template-columns: repeat(auto-fill, minmax(min(300px, 100%), 1fr)); gap: 16px">{cards}{adds}</div> }.into_any()
        }}
    }
}
