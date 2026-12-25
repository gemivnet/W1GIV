//! The status card on the Logbook page: is everything working, in plain words. The server, LoTW, QRZ, Club Log, HamQTH
//! and World Radio League (how many QSOs still wait, when it last ran), feeds that stopped, and the reminder switch
//! (web/src/components/StatusCard.tsx).
use crate::{
    api::{self, logsvc, qrz, reminders},
    app::app,
    status::*,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use serde_json::Value;

fn dot(t: &str) -> &'static str {
    match t {
        "ok" => "var(--good-ink)",
        "warn" => "var(--warn-ink)",
        "bad" => "var(--bad-ink)",
        _ => "var(--line-strong)",
    }
}
/// Color is never the only sign: the words say it, and a problem is bold.
#[component]
fn Line(tone: &'static str, children: Children) -> impl IntoView {
    view! { <div style="display: flex; gap: 7px; align-items: baseline">
    <span aria-hidden="true" style=format!("width: 7px; height: 7px; border-radius: 50%; flex: none; background: {}", dot(tone))></span>
    <span style=format!("min-width: 0; overflow-wrap: anywhere; color: {}; font-weight: {}", if tone == "ok" || tone == "off" { "var(--muted)" } else { "var(--ink)" }, if tone == "bad" { 600 } else { 400 })>{children()}</span></div> }
}
/// Reminder notifications for this browser: shown when they need something.
#[component]
fn Notify() -> impl IntoView {
    let st = RwSignal::new(reminders::notify_state());
    move || {
        match st.get() {
        "unsupported" | "granted" => ().into_any(),
        "denied" => view! { <Line tone="off">"Reminders are blocked in the browser settings"</Line> }.into_any(),
        _ => view! { <Line tone="off">"Reminders are off. "<button type="button" class="linkbtn" on:click=move |_| { reminders::ask_permission(); after(1500, move || st.sset(reminders::notify_state())); }>"Turn on notifications"</button></Line> }.into_any() }
    }
}

/// On the Logbook page, under its header: the lines only. The page's own buttons push the log out; `stamp` changes when
/// one of them did, so the lines are read again at once.
#[component]
pub fn StatusCard(#[prop(into)] stamp: Signal<u32>) -> impl IntoView {
    let a = app();
    let health = use_load(move || {
        stamp.get();
        async {
            let v: Value = api::get("/api/health").await?;
            Ok(
                serde_json::from_value::<Vec<Feed>>(v.get("feeds").cloned().unwrap_or_default())
                    .unwrap_or_default(),
            )
        }
    });
    let qz = use_load(move || {
        stamp.get();
        qrz::state()
    });
    let cl = use_load(move || {
        stamp.get();
        logsvc::state("clublog")
    });
    let hq = use_load(move || {
        stamp.get();
        logsvc::state("hamqth")
    });
    let wl = use_load(move || {
        stamp.get();
        logsvc::state("wrl")
    });
    every(60_000, move || {
        if !doc().hidden() {
            health.reload();
            qz.reload();
            cl.reload();
            hq.reload();
            wl.reload();
        }
    });
    // while a run goes on, every 3 s, so "syncing now" turns into how it ended
    Effect::new(move |_| {
        if qz.state.get().data.map_or(false, |d| d.running) {
            after(3000, move || qz.reload());
        }
    });
    Effect::new(move |_| {
        if cl.state.get().data.map_or(false, |d| d.running) {
            after(3000, move || cl.reload());
        }
    });
    Effect::new(move |_| {
        if hq.state.get().data.map_or(false, |d| d.running) {
            after(3000, move || hq.reload());
        }
    });
    Effect::new(move |_| {
        if wl.state.get().data.map_or(false, |d| d.running) {
            after(3000, move || wl.reload());
        }
    });
    view! { <section aria-label="Status" class="ss-panel" style="padding: 10px 14px; display: flex; flex-wrap: wrap; gap: 4px 22px; font-size: 12px">
        {move || { let down = a.down.get(); let st = a.status.get(); let (tone, t) = if down { ("bad", "Server not answering") } else if st.is_some() { ("ok", "Server online") } else { ("off", "Connecting") }; view! { <Line tone=tone>{t}</Line> } }}
        {move || a.status.get().map(|st| { let w = lotw_words(&st, &health.state.get().data.unwrap_or_default()); view! { <Line tone=w.tone>{w.text}</Line> } })}
        {move || a.status.get().and_then(|st| { let certs: Vec<api::CertInfo> = st.certificates.as_array().map(|a| a.iter().filter_map(|c| serde_json::from_value(c.clone()).ok()).collect()).unwrap_or_default();
            if certs.iter().any(|c| c.status == "active") { None } else { Some(match certs.first() { Some(c) => format!("LoTW certificate for {} is {}", c.call, c.status.replace('-', " ")), None => "No LoTW certificate".into() }) } })
            .map(|t| view! { <Line tone="warn">{t}</Line> })}
        {move || { let s = qz.state.get(); match (s.data, s.error) { (Some(d), _) => { let w = qrz_words(&d); view! { <Line tone=w.tone>{w.text}</Line> }.into_any() } (None, Some(_)) => view! { <Line tone="off">"QRZ: no answer"</Line> }.into_any(), _ => ().into_any() } }}
        {move || cl.state.get().data.map(|d| svc_words("clublog", &d)).filter(|w| w.linked).map(|w| view! { <Line tone=w.tone>{w.text}</Line> })}
        {move || hq.state.get().data.map(|d| svc_words("hamqth", &d)).filter(|w| w.linked).map(|w| view! { <Line tone=w.tone>{w.text}</Line> })}
        {move || wl.state.get().data.map(|d| svc_words("wrl", &d)).filter(|w| w.linked).map(|w| view! { <Line tone=w.tone>{w.text}</Line> })}
        {move || stale_words(&health.state.get().data.unwrap_or_default()).into_iter().map(|t| view! { <Line tone="warn">{t}</Line> }).collect_view()}
        {move || (health.state.get().error.is_some() && !a.down.get()).then(|| view! { <Line tone="off">"Feeds: not known right now"</Line> })}
        {move || { let stale = health.state.get().stale.is_some() || qz.state.get().stale.is_some() || cl.state.get().stale.is_some() || hq.state.get().stale.is_some() || wl.state.get().stale.is_some(); (stale && !a.down.get()).then(|| view! { <Line tone="off">"Not refreshed just now"</Line> }) }}
        <Notify />
    </section> }
}
