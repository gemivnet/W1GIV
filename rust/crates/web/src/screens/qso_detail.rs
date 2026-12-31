//! QSO detail: one contact from /api/qsos/<id>, every ADIF field, its LoTW history, other contacts with the call,
//! and a callsign lookup with each field's source (web/src/screens/QsoDetail.tsx).
use crate::components::ss::Dot;
use crate::{
    api::{
        self, Qso, Station, logentry, logsvc,
        lookup::{self, Lookup},
        qsl,
    },
    app::app,
    components::{
        calllink::CallLink,
        log::{editqso::*, list::*, outlook::*},
    },
    geo::*,
    router::{A, go, query_of, router},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::rc::Rc;

fn adif_date(d: &str) -> String {
    if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8])
    } else {
        d.chars().take(10).collect()
    }
}
fn adif_time(t: &str) -> String {
    if t.len() >= 4 && t.chars().take(4).all(|c| c.is_ascii_digit()) {
        format!("{}:{}", &t[..2], &t[2..4])
    } else {
        String::new()
    }
}
fn path(from: &str, to: &str) -> String {
    let (Some(a), Some(b)) = (grid_to_lat_lon(from), grid_to_lat_lon(to)) else {
        return String::new();
    };
    let (km, br) = path_to(&a, &b);
    format!("{} · {}°", miles(km), br.round() as i64)
}
/// "UNITED STATES OF AMERICA" to "United States of America"; mixed case is left alone.
fn title(s: &str) -> String {
    if s.is_empty() || s != s.to_uppercase() {
        return s.to_string();
    }
    s.to_lowercase()
        .split(' ')
        .map(|w| {
            if ["of", "and", "the"].contains(&w) {
                w.to_string()
            } else {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn source(s: &str) -> String {
    if s.starts_with("lotw") {
        "LoTW download".into()
    } else if let Some(r) = s.strip_prefix("import:") {
        format!("ADIF import · {r}")
    } else if s.starts_with("operate") {
        "Operate".into()
    } else if s == "manual" {
        "Added by hand".into()
    } else if s == "restore" {
        "Put back after a delete".into()
    } else if s.starts_with("api") {
        "Logged in the app".into()
    } else if s.starts_with("wsjtx") {
        "WSJT-X auto-log".into()
    } else if s.starts_with("contest") {
        "Contest log".into()
    } else if s.starts_with("edit") {
        "Corrected in the app".into()
    } else if s == "import" {
        "ADIF import".into()
    } else {
        s.to_string()
    }
}
/// 14.074.000 from MHz text.
fn freq(f: &str) -> String {
    match f.parse::<f64>() {
        // "inf" and "nan" are numbers to the parser and have no point
        Ok(m) if m.is_finite() => {
            let s = format!("{m:.6}");
            let (a, b) = s.split_once('.').unwrap();
            format!("{a}.{}.{}", &b[..3], &b[3..6])
        }
        _ => f.to_string(),
    }
}

struct Ev {
    title: String,
    sub: String,
    d: String,
    c: &'static str,
}
fn ev(
    title: impl Into<String>,
    sub: impl Into<String>,
    d: impl Into<String>,
    c: &'static str,
) -> Ev {
    Ev {
        title: title.into(),
        sub: sub.into(),
        d: d.into(),
        c,
    }
}
fn strip_ns(e: &str) -> String {
    e.strip_prefix("Not sent: ").unwrap_or(e).to_string()
}
fn timeline(q: &Qso) -> Vec<Ev> {
    const G: &str = "var(--data-green)";
    const B: &str = "var(--data-blue)";
    const N: &str = "var(--line-strong)";
    const R: &str = "var(--bad-ink)";
    let mut out = vec![ev("Logged", source(&q.source), date(&q.time), N)];
    let f = |k: &str| q.field(k).to_string();
    let busted = q.field("APP_W1GIV_BUSTED") == "Y";
    if let Some(u) = q.lotw.uploaded_at.as_ref().filter(|u| !u.is_empty()) {
        out.push(ev(
            "LoTW uploaded",
            "Signed and sent from this app",
            adif_date(u),
            B,
        ));
    }
    if !f("APP_LOTW_RXQSO").is_empty() {
        out.push(ev(
            "In LoTW",
            "LoTW has the record",
            adif_date(&f("APP_LOTW_RXQSO")),
            B,
        ));
    }
    if q.lotw.status == "new" {
        out.push(ev(
            "Not uploaded yet",
            if q.lotw.sent == Some(true) {
                "Sent before, but LoTW never showed it: it goes again"
            } else {
                "Goes out with the next LoTW upload"
            },
            "",
            N,
        ));
    }
    if q.lotw.status == "not_for_upload" {
        out.push(ev(
            "Held from LoTW",
            if busted {
                "A busted call is never sent".to_string()
            } else {
                q.lotw
                    .problem
                    .clone()
                    .filter(|p| !p.is_empty())
                    .unwrap_or("This station does not upload".into())
            },
            "",
            N,
        ));
    }
    if q.lotw.confirmed {
        out.push(ev(
            "Confirmed in LoTW",
            format!("{} uploaded a matching record", q.call),
            adif_date(q.lotw.confirmed_on.as_deref().unwrap_or("")),
            G,
        ));
    } else if q.lotw.status == "uploaded" || q.lotw.status == "in_lotw" {
        out.push(ev(
            "Awaiting confirmation",
            format!("No matching record from {} yet", q.call),
            "",
            N,
        ));
    }
    if f("QSL_RCVD") == "Y" && !q.lotw.confirmed {
        out.push(ev(
            "QSL received",
            if f("QSL_RCVD_VIA").is_empty() {
                "Marked received in the log".to_string()
            } else {
                format!("Via {}", f("QSL_RCVD_VIA"))
            },
            adif_date(&f("QSLRDATE")),
            G,
        ));
    }
    if let Some(z) = q.qrz.as_ref().filter(|z| z.linked != Some(false)) {
        const Q: &str = "var(--data-violet)";
        let logid = z.logid.clone().filter(|l| !l.is_empty());
        if let Some(u) = z.uploaded_at.as_ref().filter(|u| !u.is_empty()) {
            out.push(ev(
                "QRZ uploaded",
                match &logid {
                    Some(l) => format!("In the QRZ logbook, log id {l}"),
                    None => "In the QRZ logbook".into(),
                },
                adif_date(u),
                Q,
            ));
        }
        if z.status == "new" {
            out.push(ev(
                if logid.is_some() {
                    "QRZ update waiting"
                } else {
                    "Not on QRZ yet"
                },
                if logid.is_some() {
                    "Changed since it went up: QRZ gets the new version next sync"
                } else {
                    "Goes to QRZ with the next sync"
                },
                "",
                N,
            ));
        }
        if z.status == "error" {
            out.push(ev(
                "QRZ refused it",
                z.error.clone().unwrap_or("No reason given".into()),
                "",
                R,
            ));
        }
        if z.status == "skip" {
            out.push(ev(
                "Not sent to QRZ",
                if busted {
                    "A busted call"
                } else {
                    "Made before QRZ logging began"
                },
                "",
                N,
            ));
        }
        if let Some(c) = z.confirmed_on.as_ref().filter(|c| !c.is_empty()) {
            out.push(ev(
                "Confirmed on QRZ",
                "Shown only: awards count LoTW confirmations",
                c.clone(),
                G,
            ));
        }
    }
    if let Some(c) = q.clublog.as_ref().filter(|c| c.linked == Some(true)) {
        if let Some(u) = c.uploaded_at.as_ref().filter(|u| !u.is_empty()) {
            out.push(ev(
                "Club Log uploaded",
                match c.qsoid.as_ref().filter(|i| !i.is_empty()) {
                    Some(i) => format!("In the Club Log log, QSO id {i}"),
                    None => "In the Club Log log".into(),
                },
                adif_date(u),
                B,
            ));
        }
        if let Some(m) = c.matched_at.as_ref().filter(|m| !m.is_empty()) {
            out.push(ev(
                "Matched in Club Log",
                format!(
                    "{} logged it there too. Shown only: awards count LoTW confirmations",
                    q.call
                ),
                adif_date(m),
                G,
            ));
        }
        if c.status == "error" {
            let e = c.error.clone().unwrap_or_default();
            out.push(if e.starts_with("Not sent") {
                ev("Not sent to Club Log", strip_ns(&e), "", R)
            } else {
                ev(
                    "Club Log refused it",
                    if e.is_empty() {
                        "No reason given".into()
                    } else {
                        e
                    },
                    "",
                    R,
                )
            });
        }
    }
    if let Some(h) = q.hamqth.as_ref().filter(|c| c.linked == Some(true)) {
        if let Some(u) = h.uploaded_at.as_ref().filter(|u| !u.is_empty()) {
            out.push(ev("HamQTH uploaded", "In the HamQTH log", adif_date(u), B));
        }
        if let Some(m) = h.matched_at.as_ref().filter(|m| !m.is_empty()) {
            out.push(ev("Found in their HamQTH log", format!("{} has a QSO with you on this date and band there. Shown only: awards never count it", q.call), adif_date(m), G));
        }
        if h.status == "error" {
            let e = h.error.clone().unwrap_or_default();
            out.push(if e.starts_with("Not sent") {
                ev("Not sent to HamQTH", strip_ns(&e), "", R)
            } else {
                ev(
                    "HamQTH refused it",
                    if e.is_empty() {
                        "No reason given".into()
                    } else {
                        e
                    },
                    "",
                    R,
                )
            });
        }
    }
    if let Some(w) = q.wrl.as_ref().filter(|c| c.linked == Some(true)) {
        if let Some(u) = w.uploaded_at.as_ref().filter(|u| !u.is_empty()) {
            out.push(ev(
                "World Radio League uploaded",
                "In the World Radio League log",
                adif_date(u),
                B,
            ));
        }
        if w.status == "error" {
            let e = w.error.clone().unwrap_or_default();
            out.push(if e.starts_with("Not sent") {
                ev("Not sent to World Radio League", strip_ns(&e), "", R)
            } else {
                ev(
                    "World Radio League refused it",
                    if e.is_empty() {
                        "No reason given".into()
                    } else {
                        e
                    },
                    "",
                    R,
                )
            });
        }
    }
    if f("QSL_SENT") == "Y" {
        out.push(ev(
            "QSL sent",
            if f("QSL_SENT_VIA").is_empty() {
                "Marked sent in the log".to_string()
            } else {
                format!("Via {}", f("QSL_SENT_VIA"))
            },
            adif_date(&f("QSLSDATE")),
            B,
        ));
    }
    if busted {
        out.push(ev(
            "Busted call",
            if f("APP_W1GIV_CORRECTED_BY").is_empty() {
                "It no longer counts for awards".to_string()
            } else {
                format!(
                    "Corrected as QSO {}; this one no longer counts",
                    f("APP_W1GIV_CORRECTED_BY")
                )
            },
            "",
            R,
        ));
    }
    out
}
/// The Club Log line (label, title) for the QSO page.
fn clublog_text(q: &Qso) -> Option<(String, String)> {
    let c = q.clublog.as_ref().filter(|c| c.linked == Some(true))?;
    let e = c.error.clone().unwrap_or_default();
    Some(match c.status.as_str() {
        "uploaded" => {
            if c.matched_at.is_some() {
                (
                    "Uploaded, matched".into(),
                    format!(
                        "{} has this QSO in their Club Log log too (shown only: awards count LoTW)",
                        q.call
                    ),
                )
            } else {
                ("Uploaded".into(), "In the Club Log log".into())
            }
        }
        "error" => (
            if e.starts_with("Not sent") {
                e
            } else {
                format!(
                    "Refused: {}",
                    if e.is_empty() { "no reason given" } else { &e }
                )
            },
            "Not sent again until the QSO changes".into(),
        ),
        "changed" => (
            "Update waiting".into(),
            "Changed since it went up: Club Log gets the new version with its next sync".into(),
        ),
        "skip" => (
            format!("Not sent: {}", c.why.clone().unwrap_or_default())
                .trim_end_matches(": ")
                .to_string(),
            "This QSO stays off Club Log".into(),
        ),
        _ => (
            "To upload".into(),
            "Goes to Club Log with the next sync".into(),
        ),
    })
}

#[component]
fn Crumb(id: i64, q: Option<Qso>, list: String) -> impl IntoView {
    let near = use_load({
        let list = list.clone();
        move || {
            let list = list.clone();
            async move { Ok(logentry::neighbors(id, &list_params(&list)).await.ok()) }
        }
    });
    let book = format!(
        "/logbook{}",
        if list.is_empty() {
            String::new()
        } else {
            format!("?{list}")
        }
    );
    let l2 = list.clone();
    let step = move |to: Option<i64>, text: &'static str| match to {
        None => {
            view! { <button class="ss-btn" type="button" disabled=true>{text}</button> }.into_any()
        }
        Some(t) => view! { <A class="ss-btn" to=qso_url(t, &l2)>{text}</A> }.into_any(),
    };
    view! { <nav aria-label="Breadcrumb" style="font-size: 13px; color: var(--muted); display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
        <span><A to=book style="text-decoration: none">"Logbook"</A>" "<span aria-hidden="true">"›"</span>" "{match &q { Some(q) => q.call.clone(), None => format!("QSO {id}") }}</span>
        <span style="flex: 1"></span>
        {move || near.state.get().data.flatten().filter(|n| n.index >= 0).map(|nb| view! { <span>{n(nb.index + 1)}" of "{n(nb.total)}{if list.is_empty() { "" } else { " in this list" }}</span>{step(nb.newer, "‹ Newer")}{step(nb.older, "Older ›")} })}
    </nav> }
}

#[component]
pub fn QsoDetail(id: i64) -> impl IntoView {
    let r = router();
    let list = Memo::new(move |_| {
        web_sys::UrlSearchParams::new_with_str(&query_of(&r.path.get()))
            .ok()
            .and_then(|p| p.get("list"))
            .unwrap_or_default()
    });
    let one = use_load(move || async move {
        match api::qso(id).await {
            Ok(q) => Ok(Some(q)),
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    });
    move || {
        let list = list.get();
        let st = one.state.get();
        let book = format!(
            "/logbook{}",
            if list.is_empty() {
                String::new()
            } else {
                format!("?{list}")
            }
        );
        if let Some(e) = st.error.clone() {
            return view! { <Crumb id=id q=None list=list.clone() /><section class="ss-panel"><Failed error=e retry=one.reloader() /></section> }.into_any();
        }
        match st.data.clone() {
            None => view! { <Crumb id=id q=None list=list.clone() /><section class="ss-panel"><Loading /></section> }.into_any(),
            Some(None) => view! { <Crumb id=id q=None list=list.clone() /><section class="ss-panel"><div class="ss-empty">"This QSO does not exist. "<A to=book>"Back to the logbook"</A></div></section> }.into_any(),
            Some(Some(q)) => view! { <Crumb id=id q=Some(q.clone()) list=list.clone() /><Detail q=q list=list.clone() on_changed=one.reloader() /> }.into_any(),
        }
    }
}

fn kv(rows: Vec<(&'static str, Option<AnyView>, bool)>) -> impl IntoView {
    view! { <dl class="ss-kv">{rows.into_iter().filter_map(|(k, v, m)| v.map(|v| view! { <dt>{k}</dt><dd class=m.then_some("m") style="min-width: 0; overflow-wrap: anywhere">{v}</dd> })).collect_view()}</dl> }
}
fn s(x: impl Into<String>) -> Option<AnyView> {
    let x: String = x.into();
    if x.is_empty() {
        None
    } else {
        Some(x.into_any())
    }
}

#[component]
fn Detail(q: Qso, list: String, on_changed: Callback<()>) -> impl IntoView {
    let a = app();
    let editing = RwSignal::new(false);
    let msg = RwSignal::new(String::new());
    let busted = q.field("APP_W1GIV_BUSTED") == "Y";
    let sent = sent_to_lotw(&q);
    let st: Option<Station> = a
        .stations
        .get_untracked()
        .into_iter()
        .find(|x| x.id == q.station);
    let book = format!(
        "/logbook{}",
        if list.is_empty() {
            String::new()
        } else {
            format!("?{list}")
        }
    );
    let (qq, ll) = (q.clone(), list.clone());
    let remove = move || {
        let q = qq.clone();
        let list = ll.clone();
        spawn_local(async move {
            let ask = if sent {
                Ask {
                    title: format!("Mark the QSO with {} busted?", q.call),
                    body: Some(format!(
                        "{}LoTW already has it and keeps it. Here it no longer counts, and it comes off QRZ.",
                        if q.lotw.confirmed {
                            "You lose this confirmation. "
                        } else {
                            ""
                        }
                    )),
                    action: Some("Mark busted".into()),
                    danger: true,
                }
            } else {
                Ask {
                    title: format!("Delete the QSO with {}?", q.call),
                    body: Some("It comes off QRZ too.".into()),
                    action: Some("Delete".into()),
                    danger: true,
                }
            };
            if !confirm(ask).await {
                return;
            }
            match logentry::delete_qso(&q).await {
                Ok(r) => {
                    (a.refresh).srun(());
                    if r.deleted {
                        let call = q.call.clone();
                        let l2 = list.clone();
                        let undo: Option<
                            Rc<
                                dyn Fn() -> std::pin::Pin<
                                    Box<dyn std::future::Future<Output = Result<String, String>>>,
                                >,
                            >,
                        > =
                            r.undo.map(|u| {
                                let call = call.clone();
                                let l2 = l2.clone();
                                Rc::new(move || {
                                    let call = call.clone();
                                    let l2 = l2.clone();
                                    Box::pin(async move {
                                        match logentry::restore(u).await {
                                            Ok(x) => {
                                                (a.refresh).srun(());
                                                go(&qso_url(
                                                    x.get("id")
                                                        .and_then(|i| i.as_i64())
                                                        .unwrap_or(0),
                                                    &l2,
                                                ));
                                                Ok(format!("The QSO with {call} is back."))
                                            }
                                            Err(e) => Err(e.message),
                                        }
                                    })
                                        as std::pin::Pin<
                                            Box<
                                                dyn std::future::Future<
                                                        Output = Result<String, String>,
                                                    >,
                                            >,
                                        >
                                }) as Rc<dyn Fn() -> _>
                            });
                        say_undo(
                            format!("The QSO with {} is deleted.", q.call),
                            Tone::Info,
                            undo,
                        );
                        go(&format!(
                            "/logbook{}",
                            if list.is_empty() {
                                String::new()
                            } else {
                                format!("?{list}")
                            }
                        ));
                    } else {
                        msg.sset("Marked busted.".into());
                        on_changed.srun(());
                    }
                }
                Err(e) => msg.sset(e.message),
            }
        });
    };
    let qq = q.clone();
    let unbust = move || {
        let q = qq.clone();
        spawn_local(async move {
            if !confirm(Ask {
                title: format!("Undo busted for {}?", q.call),
                body: Some(
                    "It counts again, goes back to QRZ, and is sent to LoTW if it never was."
                        .into(),
                ),
                action: Some("Undo busted".into()),
                danger: false,
            })
            .await
            {
                return;
            }
            match logentry::unbust(q.id).await {
                Ok(_) => {
                    msg.sset("Not busted any more.".into());
                    (a.refresh).srun(());
                    on_changed.srun(());
                }
                Err(e) => msg.sset(e.message),
            }
        });
    };
    let call = q.call.clone();
    let others = use_load({
        let c = call.clone();
        move || {
            let c = c.clone();
            async move { api::qsos(&[("call", c), ("limit", "20".into())]).await }
        }
    });
    let lk = use_load({
        let c = call.clone();
        move || {
            let c = c.clone();
            async move { lookup::lookup(&c).await }
        }
    });
    let f = |k: &str| q.field(k).to_string();
    let mut used: Vec<&str> = vec![];
    let mut v = |keys: &[&'static str]| -> String {
        used.extend(keys);
        keys.iter()
            .find_map(|k| Some(q.field(k)).filter(|x| !x.is_empty()).map(String::from))
            .unwrap_or_default()
    };
    let name = v(&["NAME"]);
    let qth = v(&["QTH"]);
    let country = title(&v(&["COUNTRY"]));
    let grid = v(&["GRIDSQUARE"]);
    let state = v(&["STATE"]);
    let sub = [name.clone(), qth, state, country.clone(), grid.clone()]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    v(&[
        "CALL",
        "BAND",
        "MODE",
        "SUBMODE",
        "FREQ",
        "QSO_DATE",
        "TIME_ON",
        "QSO_DATE_OFF",
    ]);
    let off = adif_time(&v(&["TIME_OFF"]));
    let (rs, rr) = (v(&["RST_SENT"]), v(&["RST_RCVD"]));
    let (dxcc, cq, itu) = (v(&["DXCC"]), v(&["CQZ"]), v(&["ITUZ"]));
    let my_grid = v(&["MY_GRIDSQUARE"]);
    let cnty = v(&["CNTY"]);
    let pwr = v(&["TX_PWR"]);
    let my_rig = v(&["MY_RIG"]);
    let my_ant = v(&["MY_ANTENNA"]);
    let oper = v(&["OPERATOR", "STATION_CALLSIGN"]);
    let _ = v(&["COMMENT"]);
    let _ = v(&["NOTES"]);
    let notes: Vec<String> = [f("COMMENT"), f("NOTES")]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect();
    let mut rest: Vec<String> = q
        .fields
        .keys()
        .filter(|k| !used.contains(&k.as_str()))
        .cloned()
        .collect();
    rest.sort_by(|a, b| {
        a.starts_with("APP_")
            .cmp(&b.starts_with("APP_"))
            .then(a.cmp(b))
    });
    let total_fields = q.fields.len();
    let lstate = logsvc::lotw_state(&q);
    let z = logsvc::qrz_chip(&q);
    let cl = clublog_text(&q);
    let hq = logsvc::chip(&q, "hamqth");
    let wl = logsvc::chip(&q, "wrl");
    let events = timeline(&q);
    let lk_dxcc = move |d: String| -> AnyView {
        let data = lk.state.get().data;
        let nm = if !country.is_empty() {
            country.clone()
        } else if let Some(l) = data.as_ref().filter(|l| l.dxcc == d.parse::<i64>().ok()) {
            l.entity.clone().unwrap_or_default()
        } else {
            String::new()
        };
        let num = d.parse::<i64>().unwrap_or(0);
        (if nm.is_empty() {
            format!("DXCC {num}")
        } else {
            format!("{nm} ({num})")
        })
        .into_any()
    };
    let country2 = title(q.field("COUNTRY"));
    let q_st_grid = st.as_ref().map(|s| s.grid.clone()).unwrap_or_default();
    let dist = path(
        if my_grid.is_empty() {
            &q_st_grid
        } else {
            &my_grid
        },
        &grid,
    );
    let (q_time, q_call, q_mode) = (q.time.clone(), q.call.clone(), q.mode_name());
    let st2 = st.clone();
    let contact_dxcc = move || -> Option<AnyView> {
        if !dxcc.is_empty() {
            return Some(lk_dxcc(dxcc.clone()));
        }
        if !country2.is_empty() {
            return Some(country2.clone().into_any());
        }
        lk.state.get().data.and_then(|l| l.dxcc.map(|d| view! { {l.entity.clone().unwrap_or_default()}" ("{d}") "<span style="color: var(--muted)">"· from the callsign"</span> }.into_any()))
    };
    let freq_txt = q
        .freq
        .as_ref()
        .filter(|x| !x.is_empty())
        .map(|x| format!("{} MHz", freq(x)))
        .unwrap_or_default();
    let rst = if rs.is_empty() && rr.is_empty() {
        String::new()
    } else {
        format!(
            "{} / {}",
            if rs.is_empty() { "?" } else { &rs },
            if rr.is_empty() { "?" } else { &rr }
        )
    };
    let zones = [
        if cq.is_empty() {
            String::new()
        } else {
            format!("CQ {}", cq.parse::<i64>().unwrap_or(0))
        },
        if itu.is_empty() {
            String::new()
        } else {
            format!("ITU {}", itu.parse::<i64>().unwrap_or(0))
        },
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let time_txt = format!(
        "{}{} UTC",
        utc(&q_time),
        if !off.is_empty() && off != utc(&q_time) {
            format!(" – {off}")
        } else {
            String::new()
        }
    );
    let titled = |t: &str, c: Option<AnyView>| {
        c.map(|c| {
            let t = t.to_string();
            view! { <span title=t>{c}</span> }.into_any()
        })
    };
    let _ = titled;
    let mine_profile = match &st2 { Some(s) => Some(view! { {s.name.clone()}" · "{s.grid.clone()}{s.archive.then(|| view! { " "<span class="ss-tag">"Archive"</span> })} }.into_any()), None => s(q.station.clone()) };
    let span_t = |lbl: String, t: String, extra: String| -> AnyView {
        view! { <span title=t>{lbl}{extra}</span> }.into_any()
    };
    let mine_rows = vec![
        ("Profile", mine_profile, false),
        (
            "Rig",
            s(if my_rig.is_empty() {
                st2.as_ref().and_then(|x| x.rig.clone()).unwrap_or_default()
            } else {
                my_rig
            }),
            false,
        ),
        (
            "Antenna",
            s(if my_ant.is_empty() {
                st2.as_ref()
                    .and_then(|x| x.antenna.clone())
                    .unwrap_or_default()
            } else {
                my_ant
            }),
            false,
        ),
        (
            "Power",
            s(if pwr.is_empty() {
                String::new()
            } else {
                format!(
                    "{} W",
                    pwr.parse::<f64>().map(|x| x.round() as i64).unwrap_or(0)
                )
            }),
            true,
        ),
        (
            "Operator",
            s(if oper.is_empty() {
                st2.as_ref().map(|x| x.callsign.clone()).unwrap_or_default()
            } else {
                oper
            }),
            true,
        ),
        ("My grid", s(my_grid.clone()), true),
        ("Logged via", s(source(&q.source)), false),
        (
            "QRZ logbook",
            match &z {
                Some(z) => Some(span_t(
                    z.label.to_string(),
                    z.title.clone(),
                    if q.qrz.as_ref().map_or(false, |x| x.status == "error") {
                        q.qrz
                            .as_ref()
                            .and_then(|x| x.error.clone())
                            .map(|e| format!(": {e}"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    },
                )),
                None => {
                    if q.qrz.as_ref().map_or(false, |x| x.linked == Some(false)) {
                        s("This profile has no QRZ logbook")
                    } else {
                        None
                    }
                }
            },
            false,
        ),
        (
            "QRZ log id",
            s(q.qrz
                .as_ref()
                .and_then(|x| x.logid.clone())
                .unwrap_or_default()),
            true,
        ),
        (
            "Club Log",
            cl.as_ref()
                .map(|(l, t)| span_t(l.clone(), t.clone(), String::new())),
            false,
        ),
        (
            "Club Log QSO id",
            s(q.clublog
                .as_ref()
                .and_then(|x| x.qsoid.clone())
                .unwrap_or_default()),
            true,
        ),
        (
            "HamQTH",
            hq.as_ref().map(|h| {
                span_t(
                    h.label.to_string(),
                    h.title.clone(),
                    q.hamqth
                        .as_ref()
                        .filter(|x| x.status == "error")
                        .and_then(|x| x.error.clone())
                        .map(|e| format!(": {}", strip_ns(&e)))
                        .unwrap_or_default(),
                )
            }),
            false,
        ),
        (
            "World Radio League",
            wl.as_ref().map(|h| {
                span_t(
                    h.label.to_string(),
                    h.title.clone(),
                    q.wrl
                        .as_ref()
                        .filter(|x| x.status == "error")
                        .and_then(|x| x.error.clone())
                        .map(|e| format!(": {}", strip_ns(&e)))
                        .unwrap_or_default(),
                )
            }),
            false,
        ),
    ];
    let outlook_l = lotw_outlook(&q, st.as_ref());
    let outlook_q = qrz_outlook(&q);
    let q_edit = q.clone();
    let archive = st.as_ref().map_or(false, |x| x.archive);
    let l_book = if list.is_empty() {
        "/logbook".to_string()
    } else {
        format!("/logbook?{list}")
    };
    let l_edit = list.clone();
    let corrected_by = f("APP_W1GIV_CORRECTED_BY");
    let contest = f("CONTEST_ID");
    let call_for_others = q_call.clone();
    let qid = q.id;
    let other_rows = move || {
        others
            .state
            .get()
            .data
            .map(|d| d.0)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.id != qid)
            .collect::<Vec<_>>()
    };
    let rest_title = if rest.is_empty() {
        format!("All fields ({total_fields})")
    } else {
        format!(
            "{} more ADIF {}",
            rest.len(),
            if rest.len() == 1 { "field" } else { "fields" }
        )
    };
    let rest_empty = rest.is_empty();
    let rest_rows = rest
        .iter()
        .map(|k| (k.clone(), q.field(k).to_string()))
        .collect::<Vec<_>>();
    let (rm, ub) = (remove.clone(), unbust.clone());
    view! {
        <header style="display: flex; align-items: flex-end; gap: 16px; flex-wrap: wrap">
            <div style="min-width: 0">
                <h1 class="m" style="font-size: 38px; font-weight: 600; letter-spacing: -0.02em; line-height: 1"><CallLink call=q_call.clone() class="" /></h1>
                {(!sub.is_empty()).then(|| view! { <div style="font-size: 15px; color: var(--ink-2); margin-top: 6px">{sub.clone()}</div> })}
            </div>
            <div style="display: flex; gap: 6px; padding-bottom: 4px; flex-wrap: wrap">
                <span class=chip_cls(lstate.kind)>{lstate.label}{if q.lotw.confirmed { " · LoTW" } else { "" }}</span>
                {z.as_ref().map(|z| view! { <span class=chip_cls(z.kind) title=z.title.clone()>"QRZ · "{z.label}</span> })}
                {archive.then(|| view! { <span class="ss-tag">"Archive station"</span> })}
                {(!contest.is_empty()).then(|| view! { <span class="ss-tag ss-info">{contest.clone()}</span> })}
            </div>
            <div style="flex: 1"></div>
            {busted.then(|| { let ub = ub.clone(); view! { <button class="ss-btn" type="button" on:click=move |_| ub()>"Undo busted"</button> } })}
            {(!busted).then(|| view! { <button class="ss-btn" type="button" on:click=move |_| editing.update(|e| *e = !*e)>{move || if editing.get() { "Close" } else { "Edit" }}</button> })}
            {(!busted).then(|| { let rm = rm.clone(); view! { <button class="ss-btn" type="button" on:click=move |_| rm()>{if sent { "Mark busted" } else { "Delete" }}</button> } })}
            <A class="ss-btn" to=l_book>"Back to logbook"</A>
        </header>
        {move || { let t = msg.get(); (!t.is_empty()).then(|| view! { <div class="ss-well" role="status" style="font-size: 13px">{t}</div> }) }}
        {busted.then(|| view! { <div class="ss-well" role="status" style="font-size: 13px; color: var(--warn-ink)">
            "This QSO is marked busted. "{if sent { "It stays in LoTW as it was sent, but it" } else { "It" }}" no longer counts for awards and is off QRZ."
            {(!corrected_by.is_empty()).then(|| view! { " The corrected contact is "<A to=format!("/qso/{corrected_by}")>"QSO "{corrected_by.clone()}</A>"." })}</div> })}
        {move || editing.get().then(|| { let l = l_edit.clone(); view! { <EditQso q=q_edit.clone() archive=archive on_cancel=Callback::new(move |_| editing.set(false)) on_done=Callback::new(move |r: logentry::Edited| {
            editing.set(false); (a.refresh).run(());
            if r.busted.is_some() { msg.set("LoTW already has the old version, so the corrected contact was added as a new QSO and this one is marked busted.".into()); go(&qso_url(r.id, &l)); }
            else { msg.set("Saved.".into()); on_changed.run(()); } }) /> } })}

        <div class="qd-g3" style="display: grid; grid-template-columns: repeat(3,minmax(0,1fr)); gap: 16px">
            <section class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px; min-width: 0">
                <h2>"Contact"</h2>
                {move || kv(vec![
                    ("Date", s(date(&q_time)), true), ("Time on / off", s(time_txt.clone()), true), ("Frequency", s(freq_txt.clone()), true),
                    ("Band · mode", s(format!("{} · {}", band_name(&q.band), q_mode)), false), ("RST sent / rcvd", s(rst.clone()), true), ("Distance", s(dist.clone()), true),
                    ("DXCC", contact_dxcc(), false), ("County", s(cnty.clone()), false), ("Zones", s(zones.clone()), false)])}
            </section>
            <section class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px; min-width: 0">
                <h2>"My station"</h2>
                {kv(mine_rows)}
            </section>
            <section class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px; min-width: 0">
                <h2>"Confirmations"</h2>
                <div style="display: grid; grid-template-columns: 44px 1fr; gap: 6px 10px; font-size: 13px; background: var(--sunken); border-radius: var(--radius-lg); padding: 10px 12px">
                    <b style="font-weight: 600">"LoTW"</b><span>{outlook_l}</span>
                    {(!outlook_q.is_empty()).then(|| view! { <b style="font-weight: 600">"QRZ"</b><span>{outlook_q.clone()}</span> })}
                </div>
                <ol style="list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 12px">
                    {events.into_iter().map(|e| view! { <li style="display: flex; gap: 12px">
                        <Dot color=e.c size=10 style="margin-top: 4px" />
                        <div style="flex: 1; min-width: 0"><div style="font-size: 13px; font-weight: 600">{e.title}</div><div style="font-size: 12px; color: var(--muted); overflow-wrap: anywhere">{e.sub}</div></div>
                        <span class="m" style="font-size: 12px; color: var(--muted)">{e.d}</span></li> }).collect_view()}
                </ol>
            </section>
        </div>

        <div class="qd-g2" style="display: grid; grid-template-columns: 2fr 1fr; gap: 16px; align-items: start">
            <details class="ss-panel" aria-label="All fields" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px; min-width: 0">
                <summary style="cursor: pointer; display: flex; align-items: center; gap: 8px; flex-wrap: wrap"><h2 style="display: inline">{rest_title}</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"Show the raw record, station defaults included"</span></summary>
                {if rest_empty { view! { <div style="font-size: 13px; color: var(--muted)">"Every field is shown above."</div> }.into_any() } else {
                    view! { <dl class="ss-kv qd-kv" style="grid-template-columns: minmax(120px,max-content) minmax(0,1fr)">
                        {rest_rows.into_iter().map(|(k, v)| view! { <dt class="m" style="font-size: 12px">{k}</dt><dd class="m" style="font-size: 12px; min-width: 0; overflow-wrap: anywhere">{v}</dd> }).collect_view()}</dl> }.into_any() }}
            </details>
            <div style="display: flex; flex-direction: column; gap: 16px; min-width: 0">
                <LookupCard call=q_call.clone() state=lk />
                <PaperCard qso_id=q.id />
                <section class="ss-panel qsl-panel" aria-label="Does this station send cards"><h2>"Do they send cards"</h2><button type="button" class="ss-btn ss-btn-primary" on:click={let c = q.call.clone(); let id = q.id; move |_| crate::components::qsl::mark::write_card(c.clone(), Some(id))}>"Write card"</button><crate::components::qsl::mark::MarkControl call=q.call.clone() /></section>
                <section class="ss-panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 8px">
                    <h2>"Notes"</h2>
                    {if notes.is_empty() { view! { <p style="margin: 0; font-size: 13px; color: var(--muted)">"No comment or notes on this contact."</p> }.into_any() }
                     else { notes.iter().map(|t| view! { <p style="margin: 0; font-size: 13px; color: var(--ink-2); line-height: 1.5">{t.clone()}</p> }).collect_view().into_any() }}
                </section>
                <section class="ss-panel" aria-label=format!("Other contacts with {}", q_call.clone()) style="overflow: hidden">
                    <div style="padding: 14px 16px 6px; display: flex; gap: 8px; align-items: center"><h2 style="flex: 1">"Other contacts with "{q_call.clone()}</h2><A to=format!("/logbook?q={}", enc(&call_for_others)) style="font-size: 12px">"Open in logbook"</A></div>
                    {let q_call_in = q_call.clone(); move || { let q_call = q_call_in.clone(); let st = others.state.get();
                        if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=others.reloader() /> }.into_any(); }
                        let Some((_, total)) = st.data.clone() else { return view! { <Loading /> }.into_any() };
                        let rows = other_rows();
                        view! {
                            {if rows.is_empty() { view! { <div style="padding: 6px 16px 16px; font-size: 13px; color: var(--muted)">"This is the only contact with "{q_call.clone()}"."</div> }.into_any() } else {
                                view! { <table class="ss-table"><tbody>{rows.into_iter().map(|r| { let id = r.id; let rl = logsvc::lotw_state(&r); let d0 = date(&r.time); view! {
                                    <tr class="click" on:click=move |_| go(&format!("/qso/{id}"))>
                                        <td class="m"><A to=format!("/qso/{id}") on_click=Callback::new(|_| ()) style="text-decoration: none">{d0}</A></td>
                                        <td>{band_name(&r.band)}" · "{r.mode_name()}</td>
                                        <td style="text-align: right"><span class=chip_cls(rl.kind)>{rl.label}</span></td></tr> } }).collect_view()}</tbody></table> }.into_any() }}
                            {(total > 20).then(|| view! { <div style="padding: 8px 16px 12px; font-size: 12px; color: var(--muted)">"Showing the latest 20 of "{n(total)}"."</div> })}
                        }.into_any() }}
                </section>
            </div>
        </div>
        <style>"@media (max-width: 1180px) { .qd-g3, .qd-g2 { grid-template-columns: minmax(0,1fr) !important; } }
            @media (max-width: 520px) { .qd-kv { grid-template-columns: minmax(0,1fr) !important; gap: 2px 0 !important; } .qd-kv > dd { margin-bottom: 8px; } }"</style>
    }
}
fn chip_cls(kind: &str) -> &'static str {
    match kind {
        "confirmed" => "ss-tag ss-good",
        "waiting" => "ss-tag ss-warn",
        "sent" | "there" | "matched" => "ss-tag ss-info",
        "problem" => "ss-tag ss-bad",
        _ => "ss-tag",
    }
}

#[component]
fn LookupCard(call: String, state: Load<Lookup>) -> impl IntoView {
    let call2 = call.clone();
    view! { <section class="ss-panel" aria-label=format!("Lookup for {}", call.clone()) style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px; min-width: 0">
        {move || { let st = state.state.get(); let l = st.data.clone();
            view! {
                <div style="display: flex; align-items: center; gap: 8px"><h2>"Lookup"</h2><div style="flex: 1"></div>
                    {l.as_ref().and_then(|l| l.home_call.clone()).map(|h| view! { <span class="m" style="font-size: 12px; color: var(--muted)">"as "{h}</span> })}</div>
                {if let Some(e) = st.error.clone() { view! { <Failed error=e retry=state.reloader() /> }.into_any() } else if let Some(l) = l { lookup_body(&call2, l).into_any() } else { view! { <Loading /> }.into_any() }}
            } }}
    </section> }
}
fn lookup_body(call: &str, l: Lookup) -> impl IntoView {
    let o = |x: &Option<String>| x.clone().unwrap_or_default();
    let rows: Vec<(&str, Vec<&str>, String)> = vec![
        ("Name", vec!["name"], o(&l.name)),
        (
            "Location",
            vec!["city", "state", "zip"],
            [
                o(&l.city),
                [o(&l.state), o(&l.zip)]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            ]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        ),
        ("Country", vec!["country"], o(&l.country)),
        ("Grid", vec!["grid"], o(&l.grid)),
        (
            "License",
            vec!["licenseClass", "licenseStatus"],
            [o(&l.license_class), o(&l.license_status)]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
        ),
        (
            "Granted / expires",
            vec!["granted", "expires"],
            if l.granted.is_some() || l.expires.is_some() {
                format!(
                    "{} / {}",
                    l.granted.clone().unwrap_or("?".into()),
                    l.expires.clone().unwrap_or("?".into())
                )
            } else {
                String::new()
            },
        ),
        ("Previous call", vec!["previousCall"], o(&l.previous_call)),
        (
            "Zones",
            vec!["cqz", "ituz"],
            [
                l.cqz.map(|c| format!("CQ {c}")).unwrap_or_default(),
                l.ituz.map(|c| format!("ITU {c}")).unwrap_or_default(),
            ]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        ),
    ];
    let rows: Vec<(String, String, String)> = rows
        .into_iter()
        .filter(|r| !r.2.is_empty())
        .map(|(k, fields, v)| {
            let mut srcs: Vec<String> = vec![];
            for f in &fields {
                if let Some(s) = l.from.get(*f) {
                    let n = lookup::source_label(s);
                    if !srcs.contains(&n) {
                        srcs.push(n);
                    }
                }
            }
            let note = fields
                .iter()
                .filter_map(|f| l.notes.get(*f).cloned())
                .collect::<Vec<_>>()
                .join("; ");
            (
                k.to_string(),
                v,
                format!(
                    "{}{}",
                    srcs.join(", "),
                    if note.is_empty() {
                        String::new()
                    } else {
                        format!(" · {note}")
                    }
                ),
            )
        })
        .collect();
    let failed: Vec<String> = l
        .sources
        .iter()
        .filter(|s| s.status == "error")
        .map(|s| {
            format!(
                "{} unavailable: {}",
                lookup::source_label(&s.source),
                s.detail.clone().unwrap_or("error".into())
            )
        })
        .collect();
    let has_rows = !rows.is_empty();
    let qsl_l = lookup::qsl_line(&l.qsl);
    view! {
        {(!l.found).then(|| view! { <div style="font-size: 13px; color: var(--muted)">"No license record found for "{l.home_call.clone().unwrap_or(call.to_string())}"."{if has_rows { " Country from the callsign prefix." } else { "" }}</div> })}
        {has_rows.then(|| view! { <dl class="ss-kv" style="grid-template-columns: minmax(96px,max-content) minmax(0,1fr)">
            {rows.into_iter().map(|(k, v, src)| view! { <dt>{k}</dt><dd style="min-width: 0; overflow-wrap: anywhere">{v}<span style="display: block; font-size: 11px; color: var(--muted)">{src}</span></dd> }).collect_view()}</dl> })}
        {qsl_l.map(|t| view! { <div style="font-size: 13px"><span style="color: var(--muted)">"QSL: "</span>{t}</div> })}
        {l.address.as_ref().filter(|a| !a.lines.is_empty()).map(|a| view! { <div style="font-size: 13px; line-height: 1.45"><div class="ss-label" style="margin-bottom: 2px">"Mailing address"</div>{a.lines.iter().map(|x| view! { <div>{x.clone()}</div> }).collect_view()}</div> })}
        {l.found.then(|| view! { <a href=l.qrz_url.clone() target="_blank" rel="noreferrer" style="font-size: 13px">"Open on QRZ"</a> })}
        {(!failed.is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--muted)">{failed.join(". ")}</div> })}
    }
}

/// The paper card for this QSO: queue one, mark it mailed or received (/api/qsl).
#[component]
fn PaperCard(qso_id: i64) -> impl IntoView {
    let st = use_load(move || qsl::for_qso(qso_id));
    let err = RwSignal::new(String::new());
    let act = move |r: api::ApiResult<qsl::Card>| match r {
        Ok(_) => {
            err.sset(String::new());
            st.reload();
        }
        Err(e) => err.sset(e.message),
    };
    view! { <section class="ss-panel" aria-label="Paper card" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
        <div style="display: flex; align-items: center; gap: 8px"><h2>"Paper card"</h2><div style="flex: 1"></div><A to="/qsl" style="font-size: 12px">"QSL Cards"</A></div>
        {move || { let s = st.state.get();
            if let Some(e) = s.error.clone() { return view! { <Failed error=e retry=st.reloader() /> }.into_any(); }
            let Some(d) = s.data.clone() else { return view! { <Loading /> }.into_any() };
            match d.card {
                None => { let w = d.warnings.clone(); let w2 = w.clone(); view! {
                    <div style="font-size: 13px; color: var(--muted)">"No card sent or received for this contact."</div>
                    {(!w.is_empty()).then(|| view! { <ul style="margin: 0; padding-left: 18px; font-size: 12px; color: var(--warn-ink)">{w.iter().map(|x| view! { <li>{x.clone()}</li> }).collect_view()}</ul> })}
                    <div style="display: flex; gap: 8px; flex-wrap: wrap">
                        <button class="ss-btn" type="button" on:click=move |_| { let w = w2.clone(); spawn_local(async move {
                            if !w.is_empty() && !confirm(Ask { title: "Queue a card anyway?".into(), body: Some(w.join(" ")), action: Some("Queue it".into()), danger: false }).await { return; }
                            act(qsl::queue(&serde_json::json!({ "qsoId": qso_id })).await); }); }>"Queue a card"</button>
                        <button class="ss-btn" type="button" on:click=move |_| spawn_local(async move { act(qsl::received(qso_id, &serde_json::json!({})).await); })>"Their card arrived"</button>
                    </div> }.into_any() }
                Some(c) => { let (id, sent, queued, rcvd) = (c.id, c.sent_at.is_some(), c.queued_at.is_some(), c.rcvd_at.is_some()); view! {
                    <div style="display: grid; grid-template-columns: 90px 1fr; gap: 6px 12px; font-size: 13px">
                        <span style="color: var(--muted)">"Route"</span><span>{qsl::route_name(&c.route)}{if c.via.is_empty() { String::new() } else { format!(" via {}", c.via) }}</span>
                        <span style="color: var(--muted)">"Sent"</span><span>{match &c.sent_at { Some(a) => format!("{}{}", a.chars().take(10).collect::<String>(), c.postage_cents.filter(|p| *p > 0).map(|p| format!(" · {}", qsl::dollars(p))).unwrap_or_default()), None => if queued { "Queued to send".into() } else { "Not sending".into() } }}</span>
                        <span style="color: var(--muted)">"Received"</span><span>{match &c.rcvd_at { Some(a) => a.chars().take(10).collect::<String>(), None => match (crate::util::mailed_later(c.sent_at.as_deref()), c.waiting_days) { (Some(day), _) => format!("Mailed on {day}"), (None, Some(d)) => format!("Waiting {d} days"), _ => "No".into() } }}</span>
                    </div>
                    {c.scans.first().map(|s| view! { <a href=qsl::scan_url(*s) target="_blank" rel="noreferrer"><img src=qsl::scan_url(*s) alt=format!("QSL card from {}", c.qso.call) style="width: 100%; border-radius: var(--radius-md); border: 1px solid var(--line)" /></a> })}
                    <div style="display: flex; gap: 8px; flex-wrap: wrap">
                        {(!sent && queued).then(|| view! { <button class="ss-btn" type="button" on:click=move |_| spawn_local(async move { act(qsl::update(id, &serde_json::json!({ "sent": {} })).await); })>"Mark mailed"</button> })}
                        {(!rcvd).then(|| view! { <button class="ss-btn" type="button" on:click=move |_| spawn_local(async move { act(qsl::update(id, &serde_json::json!({ "rcvd": {} })).await); })>"Their card arrived"</button> })}
                    </div> }.into_any() }
            } }}
        {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="status" style="font-size: 12px; color: var(--warn-ink)">{e}</div> }) }}
    </section> }
}
