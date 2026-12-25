//! Everything WSJT-X tells us and everything its UDP link lets us change, for the Digital page: the full status,
//! submode / period / tolerance / fast mode / Rx offset, setting up a QSO with any call, standard free-text messages,
//! band activity upkeep, configuration and location, and a short description of the mode
//! (web/src/components/WsjtxPanel.tsx).
//!
//! Requests (all Advanced only, all through WSJT-X's UDP link, none transmits by itself except a free text, which
//! goes out only while Enable Tx is on in WSJT-X): configure {submode | trPeriod | freqTolerance | fastMode | rxDf |
//! dxCall+dxGrid+generate} (WsjtxPanel.tsx:46-86), POST /api/wsjtx/freetext for the standard messages (:94),
//! replay / clear (:101-103), location (:106), configuration (:112). Every control is disabled while WSJT-X is offline.
use super::logic::num;
use super::{act, act_async};
use crate::{
    api::{modeinfo::mode_info, wsjtx::*},
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

/// What really happens to a free text: WSJT-X sends it only while Enable Tx is on, which no message from here can change.
pub fn free_text_said(text: &str, tx_on: bool) -> String {
    if tx_on {
        format!("\"{text}\" goes out from the next period.")
    } else {
        format!(
            "\"{text}\" is set in WSJT-X, but Enable Tx is off there, so it will not go out until you turn that on."
        )
    }
}
/// The standard free-text messages (13 characters at most), sent from the next period.
pub const QUICK_TEXTS: [&str; 8] = [
    "TNX 73 GL",
    "TU 73 GL",
    "TNX QSO 73",
    "73 GL OM",
    "PSE AGN",
    "QRZ?",
    "QRS",
    "NO QSO",
];

#[component]
pub fn WsjtxStatus(inst: Memo<Option<WInstance>>) -> impl IntoView {
    view! {
        {move || inst.get().and_then(|inst| {
            let st = inst.status.clone()?;
            // Clock check: if this computer's clock drifts, every decode's DT shifts the same way. FT8 copes with about ±1 s.
            let last = inst.decodes.last().map(|d| d.utc.clone());
            let mut dts: Vec<f64> = inst.decodes.iter().filter(|d| Some(&d.utc) == last.as_ref() && d.mode != "WSPR").map(|d| d.dt).collect();
            dts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let dt = if dts.len() >= 3 { Some(dts[dts.len() >> 1]) } else { None };
            let kv: Vec<(String, String)> = vec![
                ("Clock (DT)".into(), match dt { None => "not enough decodes".into(), Some(dt) => format!("{}{:.1} s median, {}", if dt >= 0.0 { "+" } else { "" }, dt, if dt.abs() < 0.5 { "good" } else if dt.abs() < 1.0 { "drifting, check the clock" } else { "off: sync the clock" }) }),
                ("Dial".into(), format!("{} MHz", dial(st.dial_hz))),
                ("Mode".into(), format!("{}{}{}", st.mode, if st.sub_mode.is_empty() { String::new() } else { format!(" {}", st.sub_mode) }, if !st.tx_mode.is_empty() && st.tx_mode != st.mode { format!(" · TX {}", st.tx_mode) } else { String::new() })),
                ("T/R period".into(), match st.tr_period { Some(p) if p != 0.0 => format!("{} s", num(p)), _ => "mode default".into() }),
                ("Fast mode".into(), if st.fast_mode { "on".into() } else { "off".into() }),
                ("Tolerance".into(), match st.freq_tolerance { Some(t) if t != 0.0 => format!("{} Hz", num(t)), _ => "not set".into() }),
                ("Offsets".into(), format!("RX {} Hz · TX {} Hz", num(st.rx_df), num(st.tx_df))),
                ("DX".into(), if st.dx_call.is_empty() { "none".into() } else { format!("{}{}{}", st.dx_call, if st.dx_grid.is_empty() { String::new() } else { format!(" {}", st.dx_grid) }, if st.report.is_empty() { String::new() } else { format!(" · sent {}", st.report) }) }),
                ("TX".into(), if st.transmitting { "transmitting".into() } else if st.tx_enabled { "enabled".into() } else { "off".into() }),
                ((if st.tx_enabled || st.transmitting { "Next TX" } else { "TX message" }).into(), if st.tx_message.is_empty() { "–".into() } else { st.tx_message.clone() }),
                ("Decoding".into(), if st.decoding { "yes, now".into() } else { "between decodes".into() }),
                ("Watchdog".into(), if st.tx_watchdog { "stopped TX".into() } else { "ok".into() }),
                ("Special op".into(), { let i = st.special_op.unwrap_or(0); SPECIAL_OP.get(i as usize).map(|s| s.to_string()).unwrap_or(i.to_string()) }),
                ("Me".into(), format!("{} {}", st.de_call, st.de_grid)),
                ("Configuration".into(), if st.config.is_empty() { "–".into() } else { st.config.clone() }),
                ("WSJT-X".into(), format!("{} at {}", if inst.version.is_empty() { "?" } else { &inst.version }, inst.address)),
            ];
            Some(view! {
                <div class="m" style="display: grid; grid-template-columns: max-content minmax(0,1fr); column-gap: 12px; row-gap: 3px; font-size: 12px">
                    {kv.into_iter().map(|(k, v)| view! { <span style="color: var(--muted)">{k}</span><span style="overflow-wrap: anywhere">{v}</span> }).collect_view()}
                </div>
            })
        })}
    }
}

const ROW: &str = "display: flex; gap: 8px; align-items: center; flex-wrap: wrap";
const LBL: &str = "width: 78px; flex: 0 0 auto";

/// What the settings panel shows of WSJT-X's status. The panel is rebuilt only when one of these changes, not on every poll
/// (which would take the focus out of the box being typed in).
#[derive(Clone, PartialEq)]
struct Shown {
    mode: String,
    sub_mode: String,
    tr_period: Option<f64>,
    freq_tolerance: Option<f64>,
    fast_mode: bool,
    rx_df: f64,
    tx_enabled: bool,
    de_grid: String,
    config: String,
}

#[component]
pub fn WsjtxSettings(inst: Memo<Option<WInstance>>) -> impl IntoView {
    let rx = RwSignal::new(String::new());
    let dx = RwSignal::new(String::new());
    let dx_grid = RwSignal::new(String::new());
    let grid = RwSignal::new(String::new());
    let cfg = RwSignal::new(String::new());
    let id = move || inst.get().map(|i| i.id).unwrap_or_default();
    let off = move || !inst.get().is_some_and(|i| i.online);
    let st = move || inst.get().and_then(|i| i.status);
    let shown = Memo::new(move |_| {
        st().map(|s| Shown {
            mode: s.mode,
            sub_mode: s.sub_mode,
            tr_period: s.tr_period,
            freq_tolerance: s.freq_tolerance,
            fast_mode: s.fast_mode,
            rx_df: s.rx_df,
            tx_enabled: s.tx_enabled,
            de_grid: s.de_grid,
            config: s.config,
        })
    });
    let conf = move |c: serde_json::Value, ok: String| {
        let id = id();
        act(async move { configure(&id, c).await }, move |_| ok);
    };
    // `act(...).then(() => reset)`: the reset happens whether it worked or not
    let conf_then = move |c: serde_json::Value, ok: String, then: Box<dyn FnOnce()>| {
        let id = id();
        spawn_local(async move {
            act_async(configure(&id, c), move |_| ok).await;
            then();
        });
    };
    view! {
        {move || shown.get().map(|s| {
            let mode = s.mode.clone();
            let sub = submodes(&mode);
            let per = tr_periods(&mode);
            view! {
                <div style="display: flex; flex-direction: column; gap: 10px">
                    {(sub.is_some() || per.is_some()).then(|| { let m1 = mode.clone(); let m2 = mode.clone(); let cur_sub = s.sub_mode.clone(); let tr = s.tr_period; view! {
                        <div style=ROW>
                            {sub.map(|list| { let m = m1.clone(); view! {
                                <span class="ss-label" style=LBL>"Submode"</span>
                                <select class="ss-input" aria-label="Submode" disabled=off on:change=move |e| { let v = value_of(&e); conf(json!({ "submode": v }), format!("{m} submode {v}.")); }>
                                    {{ let mut all: Vec<String> = vec![cur_sub.clone()]; for x in list { if !all.contains(&x.to_string()) { all.push(x.to_string()); } } all.into_iter().filter(|x| !x.is_empty()).map(|x| { let sel = x == cur_sub; view! { <option selected=sel>{x}</option> } }).collect_view() }}
                                </select> } })}
                            {per.map(|list| { let m = m2.clone(); view! {
                                <span class="ss-label">"Period"</span>
                                <select class="ss-input" aria-label="T/R period" disabled=off on:change=move |e| { let v = value_of(&e); conf(json!({ "trPeriod": v.parse::<f64>().unwrap_or(0.0) }), format!("{m} period {v} s.")); }>
                                    {tr.filter(|p| *p != 0.0).is_none().then(|| view! { <option value="" selected=true>"default"</option> })}
                                    {list.iter().map(|p| view! { <option value=p.to_string() selected=tr == Some(*p as f64)>{format!("{p} s")}</option> }).collect_view()}
                                </select> } })}
                        </div> } })}
                    {["Q65", "JT65", "JT9", "FST4"].contains(&mode.as_str()).then(|| { let tol = s.freq_tolerance; view! {
                        <div style=ROW><span class="ss-label" style=LBL>"Tolerance"</span>
                            <select class="ss-input" aria-label="Frequency tolerance" disabled=off on:change=move |e| { let v = value_of(&e); conf(json!({ "freqTolerance": v.parse::<f64>().unwrap_or(0.0) }), format!("Tolerance {v} Hz.")); }>
                                {tol.filter(|t| *t != 0.0).is_none().then(|| view! { <option value="" selected=true>"not set"</option> })}
                                {TOLERANCES.iter().map(|t| view! { <option value=t.to_string() selected=tol == Some(*t as f64)>{format!("{t} Hz")}</option> }).collect_view()}
                            </select></div> } })}
                    {["JT9", "MSK144"].contains(&mode.as_str()).then(|| { let fast = s.fast_mode; view! {
                        <label class="ss-check" style=format!("{ROW}; font-size: 13px")><input type="checkbox" prop:checked=fast disabled=off on:change=move |e| { let c = checked_of(&e); conf(json!({ "fastMode": c }), format!("Fast mode {}.", if c { "on" } else { "off" })); } />"Fast mode"</label> } })}
                    <form style=ROW on:submit=move |e| { e.prevent_default(); let v = rx.get_untracked(); conf_then(json!({ "rxDf": v.parse::<f64>().unwrap_or(0.0) }), format!("Rx offset {v} Hz."), Box::new(move || rx.set(String::new()))); }>
                        <span class="ss-label" style=LBL>"RX offset"</span>
                        <input class="ss-input m" aria-label="Rx offset in Hz" inputmode="numeric" placeholder=num(s.rx_df) prop:value=move || rx.get() disabled=off on:input=move |e| rx.set(value_of(&e).chars().filter(|c| c.is_ascii_digit()).collect()) style="width: 80px" />
                        <button class="ss-btn" type="submit" disabled=move || off() || rx.get().is_empty()>"Set"</button>
                        <span style="font-size: 11px; color: var(--muted)">"or click the passband"</span>
                    </form>
                    <form style=ROW on:submit=move |e| { e.prevent_default(); let (d, g) = (dx.get_untracked(), dx_grid.get_untracked()); let on = st().is_some_and(|s| s.tx_enabled); conf_then(json!({ "dxCall": d, "dxGrid": g, "generate": true }), format!("WSJT-X has its messages ready for {}. {}", d.to_uppercase(), if on { "Enable Tx is on, so it calls them in the next period." } else { "Nothing is sent until you turn Enable Tx on in WSJT-X, or click one of their rows here." }), Box::new(move || { dx.set(String::new()); dx_grid.set(String::new()); })); }>
                        <span class="ss-label" style=LBL>"Work a call"</span>
                        <input class="ss-input m" aria-label="DX call" placeholder="K1ABC" prop:value=move || dx.get() disabled=off on:input=move |e| dx.set(value_of(&e).to_uppercase()) style="width: 96px" />
                        <input class="ss-input m" aria-label="DX grid" placeholder="FN42" prop:value=move || dx_grid.get() disabled=off on:input=move |e| dx_grid.set(value_of(&e)) style="width: 70px" />
                        <button class="ss-btn" type="submit" disabled=move || off() || dx.get().chars().count() < 3 title="Puts the call and grid in WSJT-X and makes its standard messages. To transmit, turn Enable Tx on in WSJT-X">"Set up"</button>
                    </form>
                    <div style="display: flex; flex-direction: column; gap: 6px">
                        <span class="ss-label">{format!("Standard messages ({})", if s.tx_enabled { "sent from the next period" } else { "set only: Enable TX is off" })}</span>
                        <div style="display: flex; gap: 6px; flex-wrap: wrap">
                            {QUICK_TEXTS.iter().map(|t| { let t = t.to_string(); let tt = t.clone(); view! { <button class="ss-btn m" style="height: 28px; font-size: 12px; padding: 0 8px" disabled=off on:click=move |_| { let id = id(); let on = st().is_some_and(|s| s.tx_enabled); let t = tt.clone(); act(async move { free_text(&id, &t, true).await.map(|_| t) }, move |t| free_text_said(t, on)); }>{t}</button> } }).collect_view()}
                        </div>
                    </div>
                    <details>
                        <summary style="font-size: 13px; cursor: pointer; color: var(--ink-2)">"Band activity, location, configuration"</summary>
                        <div style="display: flex; flex-direction: column; gap: 8px; padding-top: 8px">
                            <div style=ROW>
                                <button class="ss-btn" disabled=off on:click=move |_| { let id = id(); act(async move { replay(&id).await }, |_| "WSJT-X is sending its band activity again.".into()); }>"Replay decodes"</button>
                                <button class="ss-btn" disabled=off on:click=move |_| { let id = id(); act(async move { crate::api::wsjtx::clear(&id, 0).await }, |_| "Band activity cleared.".into()); }>"Clear band activity"</button>
                                <button class="ss-btn" disabled=off on:click=move |_| { let id = id(); act(async move { crate::api::wsjtx::clear(&id, 2).await }, |_| "Both windows cleared in WSJT-X.".into()); }>"Clear both"</button>
                            </div>
                            <form style=ROW on:submit=move |e| { e.prevent_default(); let g = grid.get_untracked(); let id = id(); spawn_local(async move { let g2 = g.clone(); act_async(crate::api::wsjtx::location(&id, &g), move |_| format!("WSJT-X grid set to {g2} for this session.")).await; grid.sset(String::new()); }); }>
                                <span class="ss-label" style=LBL>"Grid"</span>
                                <input class="ss-input m" aria-label="My grid for this session" placeholder=s.de_grid.clone() prop:value=move || grid.get() disabled=off on:input=move |e| grid.set(value_of(&e)) style="width: 90px" />
                                <button class="ss-btn" type="submit" disabled=move || off() || grid.get().chars().count() < 4>"Set"</button>
                                <span style="font-size: 11px; color: var(--muted)">"portable: QSOs go to the profile with that grid"</span>
                            </form>
                            <form style=ROW on:submit=move |e| { e.prevent_default(); let c = cfg.get_untracked(); let id = id(); spawn_local(async move { let c2 = c.clone(); act_async(configuration(&id, &c), move |_| format!("Switching WSJT-X to configuration \"{c2}\".")).await; cfg.sset(String::new()); }); }>
                                <span class="ss-label" style=LBL>"Config"</span>
                                <input class="ss-input" aria-label="WSJT-X configuration name" placeholder=if s.config.is_empty() { "Default".to_string() } else { s.config.clone() } prop:value=move || cfg.get() disabled=off on:input=move |e| cfg.set(value_of(&e)) style="width: 140px" />
                                <button class="ss-btn" type="submit" disabled=move || off() || cfg.get().trim().is_empty()>"Switch"</button>
                            </form>
                        </div>
                    </details>
                </div>
            }
        })}
    }
}

#[component]
pub fn ModeCard(#[prop(into)] mode: Signal<String>) -> impl IntoView {
    view! {
        {move || mode_info(&mode.get()).map(|m| view! {
            <section class="ss-panel" aria-label=format!("About {}", mode.get()) style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px; font-size: 13px; line-height: 1.45">
                <div style="display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap"><h2>{m.name}</h2><span style="font-size: 12px; color: var(--muted)">{m.year}</span></div>
                <div>{m.r#use}</div>
                <div style="color: var(--ink-2)">{m.how}</div>
                <div class="m" style="display: grid; grid-template-columns: max-content minmax(0,1fr); column-gap: 12px; row-gap: 3px; font-size: 12px">
                    <span style="color: var(--muted)">"Period"</span><span>{m.period}</span>
                    <span style="color: var(--muted)">"Width"</span><span>{m.width}</span>
                    <span style="color: var(--muted)">"Decodes to"</span><span>{m.sensitivity}</span>
                    <span style="color: var(--muted)">"Dial"</span><span>{m.dials}</span>
                </div>
                <ul style="margin: 0; padding-left: 18px; color: var(--ink-2)">{m.standard.iter().map(|x| view! { <li>{*x}</li> }).collect_view()}</ul>
            </section>
        })}
    }
}
