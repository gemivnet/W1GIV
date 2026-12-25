//! Change a QSO. One LoTW has not been sent changes in place, and so does one whose LoTW match the change leaves alone
//! (same call, band and kind of mode, within 30 minutes). Any other change of those makes a corrected QSO. The form
//! says which, before saving (web/src/components/log/EditQso.tsx).
use super::fields::*;
use crate::{
    api::{
        self, Qso,
        logentry::{self, Edited},
    },
    ui::*,
    util::{SafeRun, SafeSet},
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Map, Value, json};

pub fn sent_to_lotw(q: &Qso) -> bool {
    q.lotw.sent.unwrap_or_else(|| {
        q.lotw.uploaded_at.as_ref().map_or(false, |u| !u.is_empty())
            || q.lotw.status == "uploaded"
            || q.lotw.status == "in_lotw"
    })
}
/// How LoTW pairs modes (src/qso.ts).
fn kind(m: &str) -> &'static str {
    if m == "CW" {
        "CW"
    } else if [
        "SSB",
        "USB",
        "LSB",
        "AM",
        "FM",
        "DIGITALVOICE",
        "C4FM",
        "DMR",
        "DSTAR",
        "FREEDV",
    ]
    .contains(&m)
    {
        "PHONE"
    } else if ["SSTV", "ATV", "FAX"].contains(&m) {
        "IMAGE"
    } else {
        "DATA"
    }
}
/// LoTW's copy still matches after this edit, so a sent QSO changes in place.
pub fn keeps_match(q: &Qso, e: &Map<String, Value>) -> bool {
    let was = if q.field("APP_W1GIV_SENT_TS").is_empty() {
        q.time.clone()
    } else {
        q.field("APP_W1GIV_SENT_TS").to_string()
    };
    let s = |k: &str| e.get(k).and_then(|v| v.as_str());
    s("call").map_or(true, |c| c == q.call)
        && s("band").map_or(true, |b| b == q.band)
        && s("mode").map_or(true, |m| kind(m) == kind(&q.mode_name()))
        && s("time").map_or(true, |t| {
            (js_sys::Date::parse(t) - js_sys::Date::parse(&was)).abs() <= 30.0 * 60_000.0
        })
}
/// What changed, as the server's edit: an untouched time (shown to the minute) must not move the QSO.
pub fn changes(before: &Values, v: &Values) -> Map<String, Value> {
    let mut e = Map::new();
    for k in [
        "call", "band", "mode", "rstSent", "rstRcvd", "grid", "name", "qth", "comment", "state",
        "power", "rig", "antenna",
    ] {
        if v.get(k) != before.get(k) {
            e.insert(k.into(), json!(v.get(k)));
        }
    }
    if v.freq != before.freq {
        e.insert(
            "freq".into(),
            json!(match api::rigs::parse_mhz(&v.freq) {
                Some(m) => m.to_string(),
                None => v.freq.clone(),
            }),
        );
    }
    let pt = parse_time(&v.time);
    let time = if pt.is_empty() { v.time.clone() } else { pt };
    if v.date != before.date || time != before.time {
        e.insert(
            "time".into(),
            json!(format!(
                "{}T{}Z",
                v.date,
                if time.len() == 5 {
                    format!("{time}:00")
                } else {
                    time
                }
            )),
        );
    }
    e
}

#[component]
pub fn EditQso(
    q: Qso,
    #[prop(optional)] archive: bool,
    on_done: Callback<Edited>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let sent = sent_to_lotw(&q);
    let before = Values {
        call: q.call.clone(),
        date: q.time.chars().take(10).collect(),
        time: q.time.chars().skip(11).take(5).collect(),
        band: q.band.clone(),
        mode: q.mode_name(),
        freq: q
            .freq
            .as_ref()
            .and_then(|f| f.parse::<f64>().ok())
            .map(|f| f.to_string())
            .unwrap_or_default(),
        rst_sent: q.field("RST_SENT").into(),
        rst_rcvd: q.field("RST_RCVD").into(),
        grid: q.field("GRIDSQUARE").into(),
        name: q.field("NAME").into(),
        qth: q.field("QTH").into(),
        state: q.field("STATE").into(),
        comment: q.field("COMMENT").into(),
        power: q.field("TX_PWR").into(),
        rig: q.field("MY_RIG").into(),
        antenna: q.field("MY_ANTENNA").into(),
    };
    let v = RwSignal::new(before.clone());
    let err = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let (b2, q2) = (before.clone(), q.clone());
    let e = Memo::new(move |_| changes(&b2, &v.get()));
    let nchg = move || e.get().len();
    let core = move || {
        ["call", "band", "mode", "time"]
            .iter()
            .any(|k| e.get().contains_key(*k))
    };
    let corrected = {
        let q = q.clone();
        move || core() && sent && !keeps_match(&q, &e.get())
    };
    let refused = {
        let c = corrected.clone();
        move || c() && archive
    };
    let loses = {
        let c = corrected.clone();
        let conf = q.lotw.confirmed;
        move || c() && conf
    };
    let linked = q.qrz.as_ref().map_or(true, |z| z.linked != Some(false));
    let status_new = q.lotw.status == "new";
    let what = {
        let (c, r, l) = (corrected.clone(), refused.clone(), loses.clone());
        move || -> String {
            if nchg() == 0 {
                "Nothing changed yet.".into()
            } else if r() {
                "LoTW has this QSO from an archived station, and a corrected one could not be sent. The call, band, mode and time stay as they are.".into()
            } else if l() {
                "LoTW has confirmed this QSO. Saving this gives that confirmation up: the corrected contact is added as a new QSO, which uploads, and this one is marked busted.".into()
            } else if c() {
                "LoTW already has the old version and keeps it. Saving adds the corrected contact as a new QSO, which uploads, and marks this one busted so it stops counting. QRZ drops the old one and gets the new one.".into()
            } else if sent {
                format!(
                    "LoTW keeps what it was sent: it is not sent again for this, and its match there is not affected. It changes here{}.",
                    if linked {
                        ", and QRZ gets the new version with its next sync"
                    } else {
                        ""
                    }
                )
            } else {
                format!(
                    "LoTW has not seen this QSO, so it changes in place{}{}.",
                    if status_new {
                        " and uploads as corrected"
                    } else {
                        ""
                    },
                    if linked {
                        ". QRZ gets the new version with its next sync"
                    } else {
                        ""
                    }
                )
            }
        }
    };
    let set = Callback::new(move |p: Patch| {
        v.update(|x| {
            for (k, val) in p {
                x.put(k, val);
            }
        })
    });
    let (c1, l1) = (corrected.clone(), loses.clone());
    let save = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        err.set(String::new());
        if nchg() == 0 {
            on_cancel.run(());
            return;
        }
        let x = v.get_untracked();
        let ed = e.get_untracked();
        if ed.contains_key("time") && (x.date.is_empty() || parse_time(&x.time).is_empty()) {
            err.set("Give the UTC date and time.".into());
            return;
        }
        let (c, l, q) = (c1(), l1(), q2.clone());
        spawn_local(async move {
            if c && !confirm(Ask { title: "Save as a corrected QSO?".into(), danger: l, body: Some(format!("{}LoTW keeps the old version for good. The corrected contact with {} is added as a new QSO, which uploads, and this one is marked busted.", if l { "You lose this confirmation: LoTW confirmed the old version, and the new one starts over. " } else { "" }, x.call)), action: Some("Save corrected".into()) }).await { return; }
            busy.sset(true);
            let mut ed = ed;
            if l {
                ed.insert("loseConfirmation".into(), json!(true));
            }
            match logentry::edit_qso(&q, &ed).await {
                Ok(r) => on_done.srun(r),
                Err(x) => err.sset(format!("Not saved: {}", x.message)),
            }
            busy.sset(false);
        });
    };
    let c3 = corrected.clone();
    let c4 = corrected.clone();
    view! {
        <form class="ss-panel" aria-label="Edit QSO" on:submit=save style="padding: 14px 16px; display: flex; flex-direction: column; gap: 12px">
            <div style=FIELD_GRID><QsoFields v=v set=set defaults=Signal::derive(|| None) /></div>
            <div aria-live="polite" style=move || format!("font-size: 13px; color: {}", if c3() { "var(--warn-ink)" } else { "var(--muted)" })>{what}</div>
            {move || { let t = err.get(); (!t.is_empty()).then(|| view! { <div role="alert" style="font-size: 13px; color: var(--bad-ink)">{t}</div> }) }}
            <div style="display: flex; gap: 8px; justify-content: flex-end">
                <button class="ss-btn" type="button" on:click=move |_| on_cancel.run(())>"Cancel"</button>
                <button class="ss-btn ss-btn-primary" type="submit" disabled=move || busy.get() || nchg() == 0 || refused()>{move || if busy.get() { "Saving…" } else if c4() { "Save as a corrected QSO" } else { "Save" }}</button>
            </div>
        </form>
    }
}
