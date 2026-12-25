//! The things he reaches for all the time, always on screen: mode, band, period clock, power, Call CQ and Halt TX
//! (web/src/components/digital/ActionBar.tsx). At the top on a computer, at the bottom on a phone. Halt TX is never
//! disabled: it goes to WSJT-X, not the radio.
//!
//! Requests this file can send (conditions as in React):
//!   - mode select: POST /api/wsjtx/configure {mode}, only while WSJT-X is online (select disabled otherwise)
//!     (ActionBar.tsx:61-62, here `mode_band`).
//!   - band select: POST /api/rigs/active/set {freq, mode: PKTUSB}, only when the radio is online and answering
//!     (select disabled otherwise), from the mode's own dial list (ActionBar.tsx:34-42).
//!   - power: POST /api/rigs/active/set {power}, radio online, a number typed and Set / Enter, or the suggested
//!     "Try N W" button (ActionBar.tsx:77-84, 88-95).
//!   - tries select: POST /api/wsjtx/tries {tries, first: true} (ActionBar.tsx:98-104).
//!   - Call CQ / Stop CQ / Halt TX only call back into the screen (screens/digital.rs).
use super::{act, act_async, hooks::use_now, logic::*};
use crate::{
    api::{
        digital::{BandAdvice, PowerAdvice},
        rigs::{self, RigState},
        wsjtx::*,
    },
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use send_wrapper::SendWrapper;
use serde_json::json;
use wasm_bindgen::{JsCast, prelude::Closure};

/// Seconds per T/R period: WSJT-X's own figure when it sends one, else the mode's.
fn period_s(mode: &str) -> f64 {
    match mode {
        "FT8" => 15.0,
        "FT4" => 7.5,
        "JT65" | "JT9" | "Q65" | "FST4" => 60.0,
        "WSPR" => 120.0,
        "MSK144" => 15.0,
        _ => 15.0,
    }
}

/// Where we are in the current T/R period. Periods start on the UTC minute, so it is the computer's clock modulo the period.
#[component]
pub fn PeriodClock(
    #[prop(into)] mode: Signal<String>,
    #[prop(into)] period: Signal<Option<f64>>,
    #[prop(into)] transmitting: Signal<bool>,
) -> impl IntoView {
    let now = use_now(250);
    let len = move || {
        period
            .get()
            .filter(|p| *p > 0.0)
            .unwrap_or_else(|| period_s(&mode.get()))
            * 1000.0
    };
    let into = move || now.get() % len();
    let left = move || ((len() - into()) / 1000.0).ceil();
    let even = move || (now.get() / len()).floor() % 2.0 == 0.0;
    let color = move || {
        if transmitting.get() {
            "var(--bad-ink)"
        } else {
            "var(--accent-ink)"
        }
    };
    view! {
        <div title=move || format!("{} period: {} s. This one is {}.", mode.get(), num(len() / 1000.0), if even() { "even (1st)" } else { "odd (2nd)" }) style="display: flex; align-items: center; gap: 8px; flex: 1 1 130px; min-width: 120px; max-width: 260px">
            <span class="m" style=move || format!("font-size: 13px; font-weight: 600; color: {}; width: 30px; text-align: right", color())>{move || format!("{}s", num(left()))}</span>
            <div style="flex: 1; height: 8px; background: var(--sunken); border-radius: 4px; overflow: hidden; min-width: 30px">
                <div style=move || format!("width: 100%; height: 100%; background: {}; transform-origin: left; transform: scaleX({})", color(), into() / len())></div>
            </div>
            <span class="m" style="font-size: 11px; color: var(--muted); width: 24px">{move || if transmitting.get() { "TX" } else if even() { "1st" } else { "2nd" }}</span>
        </div>
    }
}

#[component]
fn ModeBand(
    inst: Memo<Option<WInstance>>,
    #[prop(into)] rig_ok: Signal<bool>,
    #[prop(into)] bands: Signal<Vec<BandAdvice>>,
) -> impl IntoView {
    let st = move || inst.get().and_then(|i| i.status);
    let mode = Memo::new(move |_| {
        st().map(|s| s.mode)
            .filter(|m| !m.is_empty())
            .unwrap_or("FT8".into())
    });
    let online = move || inst.get().is_some_and(|i| i.online);
    // Hold the picked band until WSJT-X reports the new dial (it polls the rig about once a second)
    let want: RwSignal<Option<(String, f64)>> = RwSignal::new(None);
    let tick = use_now(1000);
    let reported = Memo::new(move |_| st().and_then(|s| band_of(s.dial_hz)).map(String::from));
    let band = Memo::new(move |_| {
        tick.track();
        match want.get() {
            Some((b, at)) if Some(&b) != reported.get().as_ref() && now_ms() - at < 8000.0 => {
                Some(b)
            }
            _ => reported.get(),
        }
    });
    let unknown = Memo::new(move |_| band.get().is_none());
    let dials = move || {
        let t = dial_table(&mode.get());
        if t.is_empty() { dial_table("FT8") } else { t }
    };
    let tune = move |b: String| {
        let Some(hz) = dials().iter().find(|(n, _)| *n == b).map(|(_, h)| *h) else {
            return;
        };
        want.set(Some((b.clone(), now_ms())));
        let m = mode.get_untracked();
        spawn_local(async move {
            let r = rigs::set("active", &json!({ "freq": hz, "mode": "PKTUSB" })).await;
            if r.is_err() {
                want.sset(None);
            }
            super::act_async(async { r }, |s| {
                format!(
                    "Radio tuned to {} ({b} {m}).{}",
                    dial(hz as f64),
                    s.notice
                        .as_ref()
                        .map(|n| format!(" {n}"))
                        .unwrap_or_default()
                )
            })
            .await;
        });
    };
    // "Which band now": what the last hour says about each band, beside its name
    let hint = move |b: &str| {
        bands
            .get()
            .iter()
            .find(|y| y.band.to_lowercase() == b.to_lowercase())
            .map(|x| {
                format!(
                    " · {}",
                    if x.text.is_empty() {
                        format!("{} hear you, {} heard", x.hear_you, x.you_hear)
                    } else {
                        x.text.clone()
                    }
                )
            })
            .unwrap_or_default()
    };
    view! {
        <select class="ss-input" aria-label="WSJT-X mode" disabled=move || !online() style="font-weight: 600; width: 86px; padding: 0 28px 0 6px"
            on:change=move |e| {
                let m = value_of(&e);
                if let Some(id) = inst.get_untracked().map(|i| i.id) {
                    let m2 = m.clone();
                    act(async move { configure_mode(&id, &m).await }, move |_| format!("WSJT-X switched to {m2}."));
                }
            }>
            {move || {
                let cur = mode.get();
                let mut all = vec![cur.clone()];
                for m in WSJTX_MODES { if m != cur { all.push(m.to_string()); } }
                all.into_iter().map(|m| { let sel = m == cur; view! { <option selected=sel>{m}</option> } }).collect_view()
            }}
        </select>
        <select class="ss-input" aria-label="Band" disabled=move || !rig_ok.get()
            title=move || if rig_ok.get() { let b = bands.get(); if b.is_empty() { "Band".to_string() } else { format!("The last hour: {}", b.iter().map(|b| format!("{} {}", b.band.to_lowercase(), if b.text.is_empty() { format!("{} hear you, {} heard", b.hear_you, b.you_hear) } else { b.text.clone() })).collect::<Vec<_>>().join("; ")) } } else { "The radio is not connected, so the band cannot be changed from here".to_string() }
            style="font-weight: 600; width: 86px; padding: 0 28px 0 6px" on:change=move |e| tune(value_of(&e))>
            // the options stay the same elements across polls; only their text and `selected` follow the data, so an open list
            // is not closed under the pointer and the band just picked is not forgotten
            {move || unknown.get().then(|| view! { <option value="" selected=true>{move || st().filter(|s| s.dial_hz > 0.0).map(|s| dial(s.dial_hz)).unwrap_or("Band?".into())}</option> })}
            {move || dials().iter().map(|(b, _)| { let b = b.to_string(); let (b1, b2) = (b.clone(), b.clone()); view! { <option value=b selected=move || band.get().as_deref() == Some(b1.as_str())>{move || if band.get().as_deref() == Some(b2.as_str()) { b2.clone() } else { format!("{b2}{}", hint(&b2)) }}</option> } }).collect_view()}
        </select>
    }
}

#[component]
pub fn ActionBar(
    inst: Memo<Option<WInstance>>,
    rig: Signal<Option<RigState>>,
    #[prop(into)] bands: Signal<Vec<BandAdvice>>,
    #[prop(into)] narrow: Signal<bool>,
    /// Calls to a station that has not answered; 0 is no limit.
    #[prop(into)]
    tries: Signal<Option<i64>>,
    /// A power to try.
    #[prop(into)]
    suggest: Signal<Option<PowerAdvice>>,
    on_halt: Callback<()>,
    on_cq: Callback<()>,
    on_stop_cq: Callback<()>,
    /// The station Call CQ would drop: one more click does it.
    #[prop(into)]
    cq_armed: Signal<Option<String>>,
) -> impl IntoView {
    let bar = NodeRef::<leptos::html::Div>::new();
    let keep: StoredValue<
        Option<SendWrapper<(web_sys::ResizeObserver, Closure<dyn Fn()>, &'static str)>>,
    > = StoredValue::new(None);
    let stop_watch = move || {
        let _ = keep.try_update_value(|k| {
            if let Some(k) = k.take() {
                k.0.disconnect();
                if let Some(h) = doc()
                    .document_element()
                    .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                {
                    let _ = h.style().remove_property(k.2);
                }
            }
        });
    };
    Effect::new(move |_| {
        let nar = narrow.get();
        let Some(el) = bar.get() else { return };
        stop_watch();
        let name = if nar { "--bottom-bar" } else { "--dg-bar" };
        let e: web_sys::HtmlElement = el.clone().unchecked_into();
        let e2 = e.clone();
        let set = move || {
            if let Some(h) = doc()
                .document_element()
                .and_then(|x| x.dyn_into::<web_sys::HtmlElement>().ok())
            {
                let _ = h
                    .style()
                    .set_property(name, &format!("{}px", e2.offset_height()));
            }
        };
        let cb = Closure::<dyn Fn()>::new(set);
        if let Ok(ro) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
            ro.observe(&e);
            keep.set_value(Some(SendWrapper::new((ro, cb, name))));
        }
    });
    on_cleanup(stop_watch);
    let watts = RwSignal::new(String::new());
    let want_tries: RwSignal<Option<i64>> = RwSignal::new(None);
    let asking: RwSignal<Option<f64>> = RwSignal::new(None);
    let ask_n = StoredValue::new(0u32);
    let set_power = move |w: f64, why: String| {
        let n = ask_n
            .try_update_value(|a| {
                *a += 1;
                *a
            })
            .unwrap_or(0);
        asking.set(Some(w));
        watts.set(String::new());
        spawn_local(async move {
            let r = rigs::set_power("active", w).await;
            if ask_n.try_get_value() == Some(n) {
                asking.sset(None);
            }
            act_async(async { r }, |s| {
                format!(
                    "Power set to {} W.{}{}",
                    num(w),
                    if why.is_empty() {
                        String::new()
                    } else {
                        format!(" {why}")
                    },
                    s.notice
                        .as_ref()
                        .map(|n| format!(" {n}"))
                        .unwrap_or_default()
                )
            })
            .await;
        });
    };
    let st = move || inst.get().and_then(|i| i.status);
    let rig_ok = Memo::new(move |_| {
        rig.get()
            .is_some_and(|r| r.status == "online" && !r.unreachable)
    });
    // Conditions as memos, so what is built on them is rebuilt when they flip and not on each poll: a button under the pointer
    // must still be the same button when the click lands (and Halt TX, Call CQ and the band list are such buttons).
    let rig_off = Memo::new(move |_| rig.get().is_some_and(|r| r.status == "offline"));
    let rig_offline = move || rig_off.get();
    let has_inst = Memo::new(move |_| inst.get().is_some());
    let running = Memo::new(move |_| inst.get().is_some_and(|i| i.run.is_some()));
    let online = Memo::new(move |_| inst.get().is_some_and(|i| i.online));
    let tries_m = Memo::new(move |_| tries.get());
    let suggest_m = Memo::new(move |_| suggest.get());
    let clock_m = Memo::new(move |_| {
        st().map(|s| {
            let per = inst.get().and_then(|i| i.period_s).or(if s.mode == "FT4" {
                Some(7.5)
            } else {
                s.tr_period
            });
            (s.mode.clone(), per, s.transmitting)
        })
    });
    let cq = Memo::new(move |_| {
        let s = st();
        cq_text(
            s.as_ref().map(|s| s.de_call.as_str()).unwrap_or(""),
            s.as_ref().map(|s| s.de_grid.as_str()).unwrap_or(""),
        )
    });
    let clock = move || -> AnyView {
        match clock_m.get() {
            Some((mode, per, tx)) => {
                view! { <PeriodClock mode=mode period=per transmitting=tx /> }.into_any()
            }
            None => view! { <div style="flex: 1"></div> }.into_any(),
        }
    };
    let power = move || -> AnyView {
        if !has_inst.get() {
            return ().into_any();
        }
        view! {
            <form class="dg-row" style="gap: 6px" on:submit=move |e| { e.prevent_default(); let w: f64 = watts.get_untracked().trim().parse().unwrap_or(0.0); if w != 0.0 { set_power(w, String::new()); } }>
                <input class="ss-input m" aria-label="Power in watts" inputmode="numeric"
                    placeholder=move || match (rig_ok.get(), rig.get().and_then(|r| r.power)) { (true, Some(p)) => format!("{} W", num(p)), _ => "W".to_string() }
                    title="Power in watts: type a number and press Enter" prop:value=move || watts.get() disabled=move || !rig_ok.get()
                    on:input=move |e| watts.set(value_of(&e).chars().filter(|c| c.is_ascii_digit()).take(4).collect()) style="width: 66px; padding: 0 8px" />
                {move || match suggest_m.get() {
                    Some(s) if rig_ok.get() && watts.get().is_empty() && asking.get().is_none() => {
                        let w = s.watts;
                        let why = s.why.clone();
                        view! { <button class="ss-btn" type="button" title=format!("{} Click to set {} W.", s.why, num(s.watts)) on:click=move |_| set_power(w, why.clone()) style="padding: 0 9px; color: var(--info-ink); white-space: nowrap">{format!("Try {} W", num(s.watts))}</button> }.into_any()
                    }
                    _ => view! { <button class="ss-btn" type="submit" disabled=move || !rig_ok.get() || watts.get().is_empty() style="padding: 0 9px">"Set"</button> }.into_any(),
                }}
                {move || (asking.get().is_some() && st().is_some_and(|s| s.transmitting)).then(|| view! { <span role="status" style="font-size: 12px; color: var(--muted); white-space: nowrap">{format!("{} W after TX", num(asking.get().unwrap_or(0.0)))}</span> })}
            </form>
        }.into_any()
    };
    let tries_box = move || -> AnyView {
        let (true, Some(t)) = (has_inst.get(), tries_m.get()) else {
            return ().into_any();
        };
        let cur = want_tries.get().unwrap_or(t);
        let mut list: Vec<i64> = vec![1, 2, 3, 4, 5, 6, 8, 10];
        if !list.contains(&t) {
            list.push(t);
        }
        list.sort_by_key(|n| if *n == 0 { 99 } else { *n });
        view! {
            <select class="ss-input" aria-label="Tries before giving up on a station" style="width: auto; padding: 0 28px 0 6px" title="How many times a station is called before giving up if it does not answer, the first call included. It does not change Call CQ."
                on:change=move |e| {
                    let n: i64 = value_of(&e).parse().unwrap_or(0);
                    want_tries.set(Some(n));
                    spawn_local(async move {
                        let r = set_tries(n, true).await;
                        after(2500, move || want_tries.sset(None));
                        act_async(async { r }, |_| if n != 0 { format!("A station that does not answer is called {}.", if n == 1 { "once".to_string() } else { format!("{n} times") }) } else { "A station is called until you halt.".to_string() }).await;
                    });
                }>
                {list.into_iter().map(|n| view! { <option value=n.to_string() selected=n == cur>{if n != 0 { format!("{n} {}", if n == 1 { "try" } else { "tries" }) } else { "no limit".to_string() }}</option> }).collect_view()}
            </select>
        }.into_any()
    };
    let cq_btn = move || -> AnyView {
        if running.get() && cq_armed.get().is_none() {
            return view! { <button class="ss-btn" on:click=move |_| on_stop_cq.run(()) style="border-color: var(--warn-ink); color: var(--warn-ink); font-weight: 600" title="Calling CQ again after each contact. This stops it; a contact under way is finished.">"Stop CQ"</button> }.into_any();
        }
        let armed = cq_armed.get();
        let title = if rig_offline() {
            "The radio is off or not answering".to_string()
        } else if let Some(a) = &armed {
            format!("Click again to drop {a} and call CQ")
        } else if !cq.get().is_empty() {
            format!(
                "Sends \"{}\" from the next period, and again after each contact, until you click Stop CQ",
                cq.get()
            )
        } else {
            "WSJT-X has not said its callsign yet".to_string()
        };
        view! {
            <button class="ss-btn ss-btn-primary" disabled=move || !online.get() || cq.get().is_empty() || rig_offline() on:click=move |_| on_cq.run(())
                style=if armed.is_some() { "background: var(--warn-ink); border-color: var(--warn-ink); color: var(--surface)" } else { "" } title=title>{match &armed { Some(a) => format!("Drop {a}?"), None => "Call CQ".to_string() }}</button>
        }.into_any()
    };
    let halt = move || view! { <button class="ss-btn ss-btn-delete dg-halt" on:click=move |_| on_halt.run(()) title="Stop transmitting now (Esc)" style="padding: 0 16px">"Halt TX"</button> };
    let mode_band = move || -> AnyView {
        if has_inst.get() {
            view! { <ModeBand inst=inst rig_ok=rig_ok bands=bands /> }.into_any()
        } else {
            ().into_any()
        }
    };
    view! {
        <div node_ref=bar class="dg-bar" role="toolbar" aria-label="Operating controls">
            {move || if narrow.get() {
                view! {
                    <div style="display: flex; flex-direction: column; gap: 6px">
                        <div class="dg-row">{clock}{tries_box}{power}</div>
                        <div class="dg-row">{mode_band}<div style="flex: 1"></div>{cq_btn}{halt}</div>
                    </div>
                }.into_any()
            } else {
                view! {
                    <div class="dg-row" style="flex-wrap: wrap">
                        {mode_band}
                        {move || st().filter(|s| s.dial_hz > 0.0).map(|s| view! { <span class="ss-tag m" title="Dial frequency">{dial(s.dial_hz)}</span> })}
                        {clock}{tries_box}{power}<div style="flex: 1"></div>
                        {cq_btn}{halt}
                    </div>
                }.into_any()
            }}
        </div>
    }
}
