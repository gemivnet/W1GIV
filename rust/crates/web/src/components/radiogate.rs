//! When the active radio drops, the radio pages say so once and the parts that need the radio go grey and inert
//! (web/src/components/RadioGate.tsx). Everything else keeps working: Halt TX reaches WSJT-X without the radio link.
use crate::{
    api::{
        rigs::{RigState, use_rig_state},
        wsjtx,
    },
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

const DOWN_AFTER_MS: f64 = 4000.0;
#[derive(Clone, Copy)]
pub struct RadioDown(pub Signal<bool>);
#[derive(Clone, Copy)]
pub struct GateRig(pub RwSignal<Option<RigState>>);
/// Is the active radio not answering (for 4 s or more)? Safety state: without a gate around the page, or with a gate that
/// is already gone, the radio is not known, and not known means down (refuse), never "fine".
pub fn use_radio_down() -> Signal<bool> {
    match use_context::<RadioDown>() {
        Some(d) => {
            let d = d.0;
            Signal::derive(move || d.try_get().unwrap_or(true))
        }
        None => Signal::stored(true),
    }
}
/// The gate's live view of the active radio. Without a gate (or with a dead one) it reads as an offline radio, so
/// nothing that transmits is offered.
pub fn use_gate_rig() -> Signal<Option<RigState>> {
    let offline = || {
        Some(RigState {
            status: "offline".into(),
            ..Default::default()
        })
    };
    match use_context::<GateRig>() {
        Some(g) => {
            let g = g.0;
            Signal::derive(move || g.try_get().unwrap_or_else(offline))
        }
        None => Signal::stored(offline()),
    }
}

/// The part of a page that is no use without the radio: grey and inert while it is down.
#[component]
pub fn RadioPart(#[prop(optional, into)] style: String, children: Children) -> impl IntoView {
    let down = use_radio_down();
    view! { <div inert=move || down.get() style=move || format!("{style}{}", if down.get() { "; filter: grayscale(1); opacity: 0.4; user-select: none" } else { "" })>{children()}</div> }
}

#[component]
pub fn RadioGate(children: Children) -> impl IntoView {
    let s = use_rig_state("active");
    let offline = Memo::new(move |_| {
        s.get()
            .map_or(false, |s| s.status == "offline" && !s.unreachable)
    });
    let since = RwSignal::new(None::<f64>);
    let now = RwSignal::new(now_ms());
    let asked = RwSignal::new(None::<f64>);
    let err = RwSignal::new(String::new());
    Effect::new(move |_| {
        if offline.get() {
            since.update(|x| {
                if x.is_none() {
                    *x = Some(now_ms());
                }
            });
        } else {
            since.set(None);
            asked.set(None);
            err.set(String::new());
        }
    });
    every(1000, move || {
        if offline.get_untracked() {
            now.set(now_ms());
        }
    });
    // a memo: it wakes what reads it only when it flips, not on each second's tick
    let down = Memo::new(move |_| {
        offline.get()
            && since
                .get()
                .map_or(false, |t| now.get() - t >= DOWN_AFTER_MS)
    });
    provide_context(RadioDown(down.into()));
    provide_context(GateRig(s));
    let restart = move |_| {
        err.set(String::new());
        spawn_local(async move {
            match wsjtx::restart_rig().await {
                Ok(_) => asked.sset(Some(now_ms())),
                Err(e) => err.sset(e.message),
            }
        });
    };
    let waited = move || {
        asked
            .get()
            .map_or(0.0, |a| ((now.get() - a) / 1000.0).round())
    };
    // The banner is built once when the radio goes down and stays the same elements while it is down: the clock ticking
    // changes its text, never the button under the pointer.
    let down_for = move || {
        let mins = ((now.get() - since.get().unwrap_or(now.get())) / 60_000.0).round();
        if mins < 1.0 {
            String::new()
        } else if mins < 90.0 {
            format!(" for {mins} min")
        } else {
            format!(" for {} h", (mins / 60.0).round())
        }
    };
    let note = move || {
        if !err.get().is_empty() {
            err.get()
        } else if asked.get().is_some() {
            if waited() < 45.0 {
                format!(
                    "Restarting the radio link on the PC, the radio and WSJT-X: {} s, usually about 30.",
                    waited()
                )
            } else {
                "Still no answer: is the radio on and its USB cable in?".into()
            }
        } else {
            "Turn it on and this page picks it up. Restart radio restarts its link, tries to switch it on over USB, and restarts WSJT-X.".into()
        }
    };
    let banner = move || {
        down.get().then(|| {
            view! {
                <div class="ss-panel" role="status" aria-label="Radio" style="padding: 10px 14px; background: var(--sunken); display: flex; gap: 6px 12px; align-items: center; flex-wrap: wrap; font-size: 13px">
                    <span title=move || s.get().and_then(|s| s.error)><b>"The radio is off or not answering"</b>{down_for}"."</span>
                    <span style=move || format!("color: {}; font-size: 12px; flex: 1 1 260px", if err.get().is_empty() { "var(--muted)" } else { "var(--bad-ink)" })>{note}</span>
                    <button class="ss-btn" on:click=restart disabled=move || asked.get().is_some() && waited() < 45.0>{move || if asked.get().is_some() && waited() < 45.0 { "Restarting…" } else { "Restart radio" }}</button>
                </div>
            }
        })
    };
    view! { {banner} {children()} }
}
