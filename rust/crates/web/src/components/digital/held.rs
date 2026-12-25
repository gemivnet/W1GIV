//! QSOs WSJT-X logged that the server kept back, and what to show before WSJT-X is linked
//! (web/src/components/digital/Held.tsx).
//!
//! Requests: "Try again" / "Retry" POST /api/wsjtx/pending/retry (Held.tsx:13); "Log anyway" POST
//! /api/wsjtx/pending/log {id} (:14); "Discard" / "Remove" DELETE /api/wsjtx/pending/{id}, after the browser's own
//! confirm (:15); "Start WSJT-X" POST /api/wsjtx/start (:80), which transmits nothing.
use crate::{
    api::wsjtx::{self, WPending},
    components::calllink::CallLink,
    ui::{Tone, say},
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

fn when(p: &WPending) -> String {
    let d = if p.date.len() == 8 && p.date.bytes().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &p.date[..4], &p.date[4..6], &p.date[6..])
    } else {
        p.date.clone()
    };
    let t = if p.time.len() >= 4 && p.time.as_bytes()[..4].iter().all(|c| c.is_ascii_digit()) {
        format!("{}:{}", &p.time[..2], &p.time[2..4])
    } else {
        p.time.clone()
    };
    format!(
        "{d} {t} UTC · {} {}{}{}",
        p.band.to_lowercase(),
        p.mode,
        if p.my_grid.is_empty() {
            String::new()
        } else {
            format!(" · from {}", p.my_grid)
        },
        if p.station_call.is_empty() {
            String::new()
        } else {
            format!(" as {}", p.station_call)
        }
    )
}
fn say_info(t: impl Into<String>) {
    say(t, Tone::Info);
}

/// Ones no live station profile took (retried after a profile is fixed), and ones the server never heard the station
/// call for (Log anyway or Discard, one at a time).
#[component]
pub fn Held(#[prop(into)] list: Signal<Vec<WPending>>, reload: Callback<()>) -> impl IntoView {
    let retry = move |id: Option<i64>| {
        spawn_local(async move {
            match wsjtx::retry(id).await {
                Ok(n) => say_info(if n != 0 {
                    format!("{n} held QSO{} logged.", if n == 1 { "" } else { "s" })
                } else {
                    "Still no station profile takes them.".to_string()
                }),
                Err(e) => say_info(e.message),
            }
            reload.srun(());
        });
    };
    let log_anyway = move |p: WPending| {
        spawn_local(async move {
            match wsjtx::log_anyway(p.id).await {
                Ok(_) => {
                    say_info(format!("{} logged.", p.call));
                    reload.srun(());
                }
                Err(e) => say_info(e.message),
            }
        });
    };
    let discard = move |p: WPending| {
        if !win()
            .confirm_with_message(&format!(
                "Discard the QSO with {}? It will not be logged.",
                p.call
            ))
            .unwrap_or(false)
        {
            return;
        }
        spawn_local(async move {
            match wsjtx::drop_pending(p.id).await {
                Ok(_) => {
                    say_info(format!("{} discarded.", p.call));
                    reload.srun(());
                }
                Err(e) => say_info(e.message),
            }
        });
    };
    let small = "height: 24px; font-size: 12px; padding: 0 8px";
    let row = "display: flex; align-items: center; gap: 10px; font-size: 12px; flex-wrap: wrap";
    let more = |n: usize| {
        (n > 10).then(|| view! { <div style="font-size: 12px; color: var(--muted)">{format!("and {} more", n - 10)}</div> })
    };
    view! {
        <section class="ss-panel" role="alert" aria-label="Held QSOs" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; border-color: var(--warn-ink)">
            <h2>{move || { let n = list.get().len(); format!("{n} QSO{} from WSJT-X not logged", if n == 1 { "" } else { "s" }) }}</h2>
            {move || {
                let l = list.get();
                let waiting: Vec<WPending> = l.iter().filter(|p| p.kind == "await73").cloned().collect();
                let unheard: Vec<WPending> = l.iter().filter(|p| p.kind == "unheard").cloned().collect();
                let profile: Vec<WPending> = l.iter().filter(|p| p.kind == "profile").cloned().collect();
                let w = (!waiting.is_empty()).then(|| {
                    let n = waiting.len();
                    view! {
                        <div style="font-size: 12px; color: var(--ink-2)">"You sent RR73 and have not heard their 73. It logs by itself if their 73 comes within 10 minutes."</div>
                        {waiting.into_iter().take(10).map(|p| { let (a, b) = (p.clone(), p.clone()); view! {
                            <div style=row>
                                <CallLink call=p.call.clone() />
                                <span class="m" style="color: var(--muted); flex: 1; min-width: 150px">{when(&p)}</span>
                                <button class="ss-btn" style=small on:click=move |_| log_anyway(a.clone())>"Log anyway"</button>
                                <button class="ss-btn" style=small on:click=move |_| discard(b.clone())>"Discard"</button>
                            </div> } }).collect_view()}
                        {more(n)}
                    }
                });
                let u = (!unheard.is_empty()).then(|| {
                    let n = unheard.len();
                    view! {
                        <div style="font-size: 12px; color: var(--ink-2)">"The server never decoded these stations calling you, or was not receiving WSJT-X at the time. WSJT-X may have logged a leftover DX call. Log the real ones and discard the rest."</div>
                        {unheard.into_iter().take(10).map(|p| { let (a, b) = (p.clone(), p.clone()); view! {
                            <div style=row>
                                <CallLink call=p.call.clone() />
                                <span class="m" style="color: var(--muted)">{when(&p)}</span>
                                <span style="color: var(--warn-ink); flex: 1; min-width: 200px">{p.reason.clone()}</span>
                                <button class="ss-btn" style=small on:click=move |_| log_anyway(a.clone())>"Log anyway"</button>
                                <button class="ss-btn" style=small on:click=move |_| discard(b.clone())>"Discard"</button>
                            </div> } }).collect_view()}
                        {more(n)}
                    }
                });
                let pr = (!profile.is_empty()).then(|| {
                    let n = profile.len();
                    view! {
                        <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                            <div style="font-size: 12px; color: var(--ink-2); flex: 1">"No live station profile matched these, so they are not in the log yet. Fix the profile (or the grid and call in WSJT-X), then try again."</div>
                            <button class="ss-btn" on:click=move |_| retry(None)>"Try again"</button>
                        </div>
                        {profile.into_iter().take(10).map(|p| { let (id, b) = (p.id, p.clone()); view! {
                            <div style=row>
                                <CallLink call=p.call.clone() />
                                <span class="m" style="color: var(--muted)">{when(&p)}</span>
                                <span style="color: var(--warn-ink); flex: 1; min-width: 200px">{p.reason.clone()}</span>
                                <button class="ss-btn" style=small on:click=move |_| retry(Some(id))>"Retry"</button>
                                <button class="ss-btn" style=small on:click=move |_| discard(b.clone())>"Remove"</button>
                            </div> } }).collect_view()}
                        {more(n)}
                    }
                });
                view! { {w}{u}{pr} }
            }}
        </section>
    }
}

/// Start WSJT-X through the station app, for when it quit or runs without sending (POST /api/wsjtx/start). The app
/// starts it; a hung one is halted, closed and the radio unkeyed first. Starting WSJT-X transmits nothing.
#[component]
pub fn StartWsjtx(#[prop(optional)] compact: bool) -> impl IntoView {
    let asked: RwSignal<Option<f64>> = RwSignal::new(None);
    let now = RwSignal::new(now_ms());
    let err = RwSignal::new(String::new());
    every(1000, move || {
        if asked.get_untracked().is_some() {
            now.set(now_ms());
        }
    });
    let waited = move || {
        asked
            .get()
            .map(|a| ((now.get() - a) / 1000.0).round())
            .unwrap_or(0.0)
    };
    let busy = move || asked.get().is_some() && waited() < 45.0;
    let start = move |_| {
        err.set(String::new());
        spawn_local(async move {
            match wsjtx::start().await {
                Ok(_) => {
                    asked.sset(Some(now_ms()));
                    now.sset(now_ms());
                }
                Err(e) => err.sset(e.message),
            }
        });
    };
    let line = move || {
        if !err.get().is_empty() {
            err.get()
        } else if asked.get().is_some() {
            if busy() {
                format!(
                    "Starting WSJT-X on the station computer: {} s, it usually sends within 30.",
                    waited()
                )
            } else {
                "Still not heard from WSJT-X. The Station Computer page shows what the station app says.".to_string()
            }
        } else {
            String::new()
        }
    };
    view! {
        <div style="display: flex; gap: 6px 12px; align-items: center; flex-wrap: wrap">
            <button type="button" class="ss-btn" on:click=start disabled=busy>{move || if busy() { "Starting…" } else { "Start WSJT-X" }}</button>
            {move || { let l = line(); (!l.is_empty() || !compact).then(|| view! { <span style=format!("font-size: 12px; color: {}; flex: 1 1 240px", if err.get().is_empty() { "var(--muted)" } else { "var(--bad-ink)" })>{if l.is_empty() { "The station app starts it; one that runs without sending is closed first. Nothing transmits.".to_string() } else { l }}</span> }) }}
        </div>
    }
}

#[component]
pub fn Setup(
    port: i64,
    error: Option<String>,
    host: Option<String>,
    last_heard: Option<String>,
    #[prop(optional)] helper: bool,
) -> impl IntoView {
    if error.is_none() {
        if let Some(lh) = last_heard.clone().filter(|s| !s.is_empty()) {
            let today = lh.chars().take(10).collect::<String>()
                == utc_iso().chars().take(10).collect::<String>();
            let at: String = lh.chars().skip(11).take(5).collect();
            let day: String = lh.chars().take(10).collect();
            return view! {
                <section class="ss-panel" aria-label="WSJT-X not sending" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 8px; max-width: 720px">
                    <h2>"WSJT-X is not sending right now"</h2>
                    <div style="font-size: 13px; color: var(--ink-2); line-height: 1.6">
                        {format!("Last heard {}{at} UTC. {}; it links again by itself (UDP Server {}, port {port}).", if today { String::new() } else { format!("{day} ") }, if helper { "Start it here, or on the computer next to the radio" } else { "Start WSJT-X on the computer next to the radio" }, host.clone().unwrap_or("this server's address".into()))}
                    </div>
                    {helper.then(|| view! { <StartWsjtx /> })}
                </section>
            }.into_any();
        }
    }
    view! {
        <section class="ss-panel" aria-label="Link WSJT-X" style="padding: 18px 20px; display: flex; flex-direction: column; gap: 10px; max-width: 720px">
            <h2>"Link WSJT-X"</h2>
            {match error {
                Some(e) => view! { <div style="font-size: 13px; color: var(--warn-ink)">{format!("The server could not listen for WSJT-X on UDP port {port}: {e}")}</div> }.into_any(),
                None => view! {
                    <div style="font-size: 13px; color: var(--ink-2); line-height: 1.6">"Nothing has been heard from WSJT-X yet. In WSJT-X (or JTDX) on the computer next to the radio, open File, Settings, Reporting, and set:"</div>
                    <div class="m" style="background: var(--sunken); border-radius: 10px; padding: 10px 12px; font-size: 13px; line-height: 1.8">
                        <div>{format!("UDP Server: {}", host.clone().unwrap_or("this server's address on the home network".into()))}</div>
                        <div>{format!("UDP Server port number: {port}")}</div>
                        <div>"Accept UDP requests: on"</div>
                    </div>
                    <div style="font-size: 12px; color: var(--muted)">"Decodes show here within one period. Logging a QSO in WSJT-X puts it in the logbook, and clicking a CQ here answers it."</div>
                }.into_any(),
            }}
        </section>
    }.into_any()
}
