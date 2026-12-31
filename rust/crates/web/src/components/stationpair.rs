//! Pairing a station computer: a one-time code, and how to install the station app (Windows or Linux) for this
//! server's version (web/src/components/StationPair.tsx). Used on the Station Computer page and in the setup steps.
use crate::{
    api::setup::{self, PairCode},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

#[component]
pub fn StationPair() -> impl IntoView {
    let v = use_load(|| setup::agents());
    let code = RwSignal::new(None::<PairCode>);
    let err = RwSignal::new(String::new());
    let site = win().location().origin().unwrap_or_default();
    let version = move || {
        v.state
            .get()
            .data
            .map(|d| d.server.version)
            .unwrap_or_default()
    };
    let released = move || setup::is_release(&version());
    let site2 = site.clone();
    view! {
        <div style="display: flex; flex-direction: column; gap: 12px">
            <ol style="margin: 0; padding-left: 20px; display: flex; flex-direction: column; gap: 8px">
                <li>"On the computer the radio is plugged into, install the station app."
                    <div style="display: flex; gap: 10px; flex-wrap: wrap; margin-top: 6px">
                        {move || if released() { view! { <a class="ss-btn" href=setup::installer_url(&version())>"Windows installer "{version()}</a> }.into_any() } else { view! { <span class="ss-muted">"This server is a development build: get the station app from the latest release."</span> }.into_any() }}
                        {move || released().then(|| view! { <a class="ss-btn" href=setup::release_url(&version()) target="_blank" rel="noreferrer">"Release page (Linux, checksums)"</a> })}
                        <a class="ss-btn" href=format!("{}/station/windows/", setup::DOCS_URL) target="_blank" rel="noreferrer">"Station setup guide"</a>
                    </div></li>
                <li>"Make a pairing code here and type it into the station app with this site's address, "<span class="m">{site}</span>". The code works once, for 30 minutes."</li>
            </ol>
            <div style="display: flex; gap: 12px; align-items: center; flex-wrap: wrap">
                <button class="ss-btn ss-btn-primary" on:click=move |_| { err.set(String::new()); spawn_local(async move { match setup::pair_code().await { Ok(c) => code.sset(Some(c)), Err(e) => err.sset(e.message) } }); }>{move || if code.get().is_some() { "Make another code" } else { "Make a pairing code" }}</button>
                {move || code.get().map(|c| view! { <span style="font-size: 24px; font-weight: 700; letter-spacing: 0.08em" class="m" aria-label=format!("Pairing code {}", c.code.chars().map(|x| x.to_string()).collect::<Vec<_>>().join(" "))>{c.code.clone()}</span> })}
                {move || code.get().map(|c| { let d = js_sys::Date::new(&c.expires_at.clone().into()); view! { <span class="ss-muted">"until "{String::from(d.to_locale_time_string_with_options("default", &js_sys::JSON::parse("{\"hour\":\"2-digit\",\"minute\":\"2-digit\"}").unwrap_or_default().into()))}</span> } })}
            </div>
            {move || code.get().filter(|_| released()).map(|c| { let v = version(); let s = site2.clone(); view! {
                <details><summary style="cursor: pointer">"Linux station (headless): the command"</summary>
                    <pre class="m" style="white-space: pre-wrap; font-size: 12px; background: var(--sunken); padding: 10px; border-radius: var(--radius-md); margin: 8px 0 0">{format!("curl -fsSLO {}/releases/download/v{v}/install-station.sh\nless install-station.sh   # read it first\nsudo sh install-station.sh --server {s} --code {} --version {v}", setup::REPO_URL, c.code)}</pre></details> } })}
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" style="color: var(--bad-ink); font-size: 13px">{e}</div> }) }}
        </div>
    }
}

/// Start WSJT-X through the station app, for when it quit or runs without sending (POST /api/wsjtx/start). The app
/// starts it; a hung one is halted, closed and the radio unkeyed first. Starting WSJT-X transmits nothing.
#[component]
pub fn StartWsjtx(#[prop(optional)] compact: bool) -> impl IntoView {
    let asked = RwSignal::new(None::<f64>);
    let now = RwSignal::new(now_ms());
    let err = RwSignal::new(String::new());
    Effect::new(move |_| {
        if asked.get().is_some() {
            every(1000, move || now.set(now_ms()));
        }
    });
    let waited = move || {
        asked
            .get()
            .map(|a| ((now.get() - a) / 1000.0).round() as i64)
            .unwrap_or(0)
    };
    let busy = move || asked.get().is_some() && waited() < 45;
    let line = move || {
        let e = err.get();
        if !e.is_empty() {
            e
        } else if asked.get().is_some() {
            if busy() {
                format!(
                    "Starting WSJT-X on the station computer: {} s, it usually sends within 30.",
                    waited()
                )
            } else {
                "Still not heard from WSJT-X. The Station Computer page shows what the station app says.".into()
            }
        } else {
            String::new()
        }
    };
    view! {
        <div style="display: flex; gap: 6px 12px; align-items: center; flex-wrap: wrap">
            <button type="button" class="ss-btn" disabled=busy on:click=move |_| { err.set(String::new()); spawn_local(async move { match crate::api::wsjtx::start().await { Ok(_) => { asked.sset(Some(now_ms())); now.sset(now_ms()); } Err(e) => err.sset(e.message) } }); }>{move || if busy() { "Starting…" } else { "Start WSJT-X" }}</button>
            {move || { let l = line(); (!l.is_empty() || !compact).then(|| view! { <span style=format!("font-size: 12px; color: {}; flex: 1 1 240px", if err.get().is_empty() { "var(--muted)" } else { "var(--bad-ink)" })>{if l.is_empty() { "The station app starts it; one that runs without sending is closed first. Nothing transmits.".to_string() } else { l }}</span> }) }}
        </div>
    }
}
