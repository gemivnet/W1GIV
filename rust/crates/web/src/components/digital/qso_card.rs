//! "In QSO": what WSJT-X and the radio are doing in detail, with the less used controls. The short version is the
//! strip (web/src/components/digital/QsoCard.tsx).
//!
//! Requests: "Stop auto TX" POST /api/wsjtx/halt {autoOnly: true} (QsoCard.tsx:41, always enabled); "Spot me" POST
//! /api/spots/self, only while WSJT-X is online with a dial frequency (:42-46); "More power for a repeated report"
//! POST /api/wsjtx/boost (:51); Advanced: REPEATS POST /api/wsjtx/tries, SWR guard POST /api/wsjtx/swr, free text
//! POST /api/wsjtx/freetext {send: true} (:58-75), plus everything in panels.rs.
use super::{act, act_async, logic::*, panels::*};
use crate::{
    api::{psk::spot_me, wsjtx::*},
    components::calllink::CallLink,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

#[component]
fn Meter(inst: Memo<Option<WInstance>>, data: Signal<Option<WsjtxReply>>) -> impl IntoView {
    view! {
        {move || {
            let (inst, data) = (inst.get()?, data.get()?);
            let m = inst.meter.clone()?;
            let st = inst.status.clone();
            if now_ms() - ms(&m.at) >= 300_000.0 || (m.swr.is_none() && m.fwd.is_none()) { return None; }
            let lim = data.swr.clone();
            let tx = st.as_ref().is_some_and(|s| s.transmitting);
            let peak = m.peak_swr.or(m.swr);
            let tone = match peak { None => "ss-tag", Some(p) if p >= lim.stop => "ss-tag ss-bad", Some(p) if p >= lim.warn => "ss-tag ss-warn", _ => "ss-tag ss-good" };
            Some(view! {
                <div style="display: flex; gap: 8px; align-items: center; flex-wrap: wrap; font-size: 12px">
                    <span class="ss-label" style="width: 52px">{if tx { "TX now" } else { "Last TX" }}</span>
                    {m.fwd.map(|f| view! { <span class="ss-tag m">{format!("{} W out", num(f))}</span> })}
                    {peak.map(|p| view! { <span class=format!("{tone} m") title=format!("Warns at {}, stops TX at {}", num(lim.warn), num(lim.stop))>{format!("SWR {:.1}{}", if tx { m.swr.unwrap_or(p) } else { p }, if p >= lim.warn { if p >= lim.stop { " stopped" } else { " high" } } else { "" })}</span> })}
                    {m.alc.map(|a| view! { <span class={if a > 0.3 { "ss-tag ss-warn m" } else { "ss-tag m" }} title="ALC: near zero is a clean signal; the drive is set automatically to keep it there">{format!("ALC {}%", (a * 100.0).round())}</span> })}
                    {match data.audio.clone() {
                        Some(a) if a.helper && a.volume.is_some() => view! { <span class="ss-tag m" title=match &a.reason { Some(r) if !r.is_empty() => format!("Last change: {r}"), _ => "Set automatically from the ALC reading".to_string() }>{format!("drive {}% auto", (a.volume.unwrap() * 100.0).round())}</span> }.into_any(),
                        _ => view! { <span class="ss-tag ss-warn" title="The helper on the WSJT-X computer that sets the audio level is not running">"drive: helper off"</span> }.into_any(),
                    }}
                </div>
            })
        }}
    }
}

#[component]
pub fn QsoCard(
    inst: Memo<Option<WInstance>>,
    #[prop(into)] data: Signal<Option<WsjtxReply>>,
    #[prop(into)] advanced: Signal<bool>,
) -> impl IntoView {
    let free = RwSignal::new(String::new());
    let row = "display: flex; gap: 8px; align-items: center; flex-wrap: wrap";
    let id = move || inst.get().map(|i| i.id).unwrap_or_default();
    // WSJT-X keeps the last call in its box for hours: only one on the air now, or heard lately, is a contact
    let st = Memo::new(move |_| {
        let i = inst.get()?;
        let raw = i.status.clone()?;
        let n = i.decodes.len();
        let current = raw.tx_enabled
            || raw.transmitting
            || i.decodes[n.saturating_sub(150)..]
                .iter()
                .any(|d| !d.old() && d.call.as_deref() == Some(raw.dx_call.as_str()));
        Some(if current {
            raw
        } else {
            WStatus {
                dx_call: String::new(),
                dx_grid: String::new(),
                tx_message: String::new(),
                ..raw
            }
        })
    });
    let adv_key = Memo::new(move |_| {
        let d = data.get().unwrap_or_default();
        (d.tries_limit, d.swr.warn, d.swr.stop)
    });
    view! {
        <section class="ss-panel" aria-label="Current QSO" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <div style=row>
                <h2>"In QSO"</h2>
                {move || match st.get() {
                    Some(s) if !s.dx_call.is_empty() => view! { {crate::components::calllink::call_link(s.dx_call.clone(), if s.dial_hz != 0.0 { Some(s.dial_hz / 1e6) } else { None }, Some(s.mode.clone()), s.dx_grid.clone(), "font-size: 15px; color: var(--info-ink)".into())} }.into_any(),
                    _ => view! { <span style="font-size: 15px; font-weight: 600; color: var(--muted)">"nobody yet"</span> }.into_any(),
                }}
                {move || st.get().filter(|s| !s.dx_grid.is_empty()).map(|s| view! { <span class="ss-tag m">{s.dx_grid.clone()}</span> })}<div style="flex: 1"></div>
                {move || st.get().map(|s| view! { <span class=if s.transmitting { "ss-tag ss-bad" } else if s.tx_enabled { "ss-tag ss-warn" } else { "ss-tag" }>{if s.transmitting { "Transmitting" } else if s.tx_enabled { "TX enabled" } else { "TX off" }}</span> })}
            </div>
            {move || st.get().filter(|s| advanced.get() || !s.dx_call.is_empty() || !s.tx_message.is_empty() || s.tx_watchdog).map(|s| view! {
                <div class="m" style="background: var(--sunken); border-radius: var(--radius-lg); padding: 10px 12px; font-size: 12px; line-height: 1.7; color: var(--ink-2)">
                    {if advanced.get() { Some(view! { <div>{format!("RX {} Hz · TX {} Hz{}", num(s.rx_df), num(s.tx_df), if s.report.is_empty() { String::new() } else { format!(" · report {}", s.report) })}</div> }.into_any()) }
                        else if !s.report.is_empty() && !s.dx_call.is_empty() { Some(view! { <div>{format!("Report {}", s.report)}</div> }.into_any()) } else { None }}
                    // WSJT-X reports the message sent last until the next transmission starts: it is not the next one
                    {(!s.tx_message.is_empty()).then(|| if s.transmitting { view! { <div style="color: var(--bad-ink)">{format!("Now: {}", s.tx_message)}</div> }.into_any() } else { view! { <div style="color: var(--muted)">{format!("Last sent: {}", s.tx_message)}</div> }.into_any() })}
                    {s.tx_watchdog.then(|| view! { <div style="color: var(--warn-ink)">"The TX watchdog stopped transmitting."</div> })}
                    {(advanced.get() && !s.config.is_empty()).then(|| view! { <div style="color: var(--muted)">{format!("Configuration {}", s.config)}{(!s.de_call.is_empty()).then(|| view! { " · "<CallLink call=s.de_call.clone() style="font-weight: 400" />{format!(" {}", s.de_grid)} })}</div> })}
                </div> })}
            {move || inst.get().and_then(|i| i.notice.clone().filter(|n| now_ms() - ms(&n.at) < if n.level.as_deref() == Some("bad") { 600_000.0 } else { 120_000.0 })).map(|n| {
                let lvl = n.level.clone().unwrap_or_default();
                view! { <div role=if lvl == "bad" { "alert" } else { "status" } style=format!("font-size: 12px; font-weight: {}; color: {}; background: {}; border-radius: var(--radius-md); padding: 6px 10px", if lvl == "bad" { 600 } else { 400 }, match lvl.as_str() { "bad" => "var(--bad-ink)", "warn" => "var(--warn-ink)", _ => "var(--ink-2)" }, match lvl.as_str() { "bad" => "var(--bad-soft)", "warn" => "var(--warn-soft)", _ => "var(--sunken)" })>{n.text.clone()}</div> }
            })}
            {move || inst.get().filter(|i| !i.notices.is_empty()).map(|i| view! {
                <details style="font-size: 12px; color: var(--ink-2)">
                    <summary style="cursor: pointer; color: var(--muted)">{format!("What the server did ({})", i.notices.len())}</summary>
                    <div style="display: flex; flex-direction: column; gap: 3px; margin-top: 6px">
                        {i.notices.iter().map(|n| view! { <div><span class="m" style="color: var(--muted)">{n.at.chars().skip(11).take(8).collect::<String>()}</span>" "<span style=match n.level.as_deref() { Some("bad") => "color: var(--bad-ink)", Some("warn") => "color: var(--warn-ink)", _ => "" }>{n.text.clone()}</span></div> }).collect_view()}
                    </div>
                </details> })}
            <Meter inst=inst data=data />
            <div style=row>
                <button class="ss-btn" style="box-shadow: inset 0 0 0 1px var(--line-strong)" on:click=move |_| { let id = id(); act(async move { halt(&id, true, "Stop auto TX").await }, |_| "Auto TX turned off in WSJT-X. A transmission under way finishes.".into()); } title="No more transmissions after this one">"Stop auto TX"</button>
                <button class="ss-btn" disabled=move || !inst.get().is_some_and(|i| i.online) || !st.get().is_some_and(|s| s.dial_hz != 0.0) title="Posts one spot of your signal (dial plus audio offset) to the DX cluster: at most once per band every 15 minutes"
                    on:click=move |_| {
                        let Some(s) = st.get_untracked() else { return };
                        let (hz, mode) = (s.dial_hz + s.tx_df, s.mode.clone());
                act(async move { spot_me(hz, &mode).await }, |r| match r.result.as_str() {
                            "echo" => format!("Spotted: {}. The cluster shows it.", r.sent.chars().skip(3).collect::<String>()),
                            "refused" => format!("The cluster refused the spot: {}", r.reply.last().cloned().unwrap_or_default()),
                            _ => format!("Sent \"{}\"; the cluster did not echo it back{}.", r.sent, if r.reply.is_empty() { String::new() } else { format!(" (it said: {})", r.reply.last().cloned().unwrap_or_default()) }),
                        });
                    }>"Spot me"</button>
            </div>
            {move || data.get().and_then(|d| d.boost).map(|b| view! {
                <label class="ss-check" style="display: flex; align-items: center; gap: 8px; font-size: 13px" title="When a station has not copied your report, the power doubles, up to 50 W, for the repeat, and goes back when the contact ends. 40 to 10 m.">
                    <input type="checkbox" prop:checked=b.on on:change=move |e| { let on = checked_of(&e); act(async move { set_boost(on).await }, move |_| if on { "Repeated reports go out at double power, up to 50 W.".into() } else { "Repeated reports go out at the same power.".into() }); } />
                    "More power for a repeated report"
                </label> })}
            {move || advanced.get().then(|| {
                // the settings below are built from these three values only: a poll that changes nothing here leaves the
                // boxes alone (the page is polled every second, and a box being typed in must keep its focus)
                let (tl, warn, stop) = adv_key.get();
                let mut list: Vec<i64> = vec![1, 2, 3, 4, 6];
                if tl != 0 && !list.contains(&tl) { list.push(tl); }
                list.sort();
                let swr_cur = format!("{},{}", num(warn), num(stop));
                let mut swr_opts: Vec<String> = vec![swr_cur.clone()];
                for v in ["1.5,2", "2,2.5", "2,3", "2.5,3", "3,4"] { if !swr_opts.contains(&v.to_string()) { swr_opts.push(v.to_string()); } }
                let tries_text = move || inst.get().and_then(|i| i.tries).filter(|t| t.n != 0).map(|t| format!("{}: {} sent{}", t.call, t.n, if t.stopped { ", stopped" } else { "" })).unwrap_or("after they answer; the first call is set by Tries, at the top".into());
                view! {
                    <div style=row>
                        <span class="ss-label" style="width: 52px">"Repeats"</span>
                        <select class="ss-input" style="width: auto" aria-label="Times each message of a contact is sent" title="Once they have answered: how many times each message is sent before transmit stops"
                            on:change=move |e| { let n: i64 = value_of(&e).parse().unwrap_or(0); act(async move { set_tries(n, false).await }, move |_| if n != 0 { format!("During a contact each message is sent up to {}.", if n == 1 { "once".to_string() } else { format!("{n} times") }) } else { "WSJT-X keeps calling until its watchdog.".into() }); }>
                            {list.into_iter().map(|x| view! { <option value=x.to_string() selected=x == tl>{format!("{x} then stop")}</option> }).collect_view()}<option value="0" selected=tl == 0>"keep calling"</option>
                        </select>
                        <span style="font-size: 11px; color: var(--muted)">{tries_text}</span>
                    </div>
                    <div style=row>
                        <span class="ss-label" style="width: 52px">"SWR"</span>
                        <select class="ss-input" style="width: auto" aria-label="SWR guard"
                            on:change=move |e| { let v = value_of(&e); let p: Vec<f64> = v.split(',').map(|x| x.parse().unwrap_or(0.0)).collect(); let (Some(&w), Some(&x)) = (p.first(), p.get(1)) else { return }; act(async move { set_swr(w, x).await }, move |_| format!("Warn at SWR {}, stop TX at {}.", num(w), num(x))); }>
                            {swr_opts.into_iter().map(|v| { let (a, b) = v.split_once(',').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default(); let sel = v == swr_cur; view! { <option value=v.clone() selected=sel>{format!("warn {a}, stop {b}")}</option> } }).collect_view()}
                        </select>
                        <span style="font-size: 11px; color: var(--muted)">"read from the radio during every transmission"</span>
                    </div>
                    <WsjtxSettings inst=inst />
                    <form style="display: flex; gap: 6px" on:submit=move |e| {
                        e.prevent_default();
                        let t = free.get_untracked().to_uppercase();
                        let id = id();
                        let was_on = inst.get_untracked().and_then(|i| i.status).is_some_and(|s| s.tx_enabled);
                        spawn_local(async move {
                            let r = free_text(&id, &t, true).await;
                            if r.is_ok() { free.sset(String::new()); }
                            act_async(async { r }, |r| free_text_said(&t, was_on || r.enable_tx.as_deref() == Some("helper"))).await;
                        });
                    }>
                        <input class="ss-input m" aria-label="Free text message" maxlength="13" placeholder="Free text, 13 characters" prop:value=move || free.get() on:input=move |e| free.set(value_of(&e).to_uppercase()) style="flex: 1" />
                        <button class="ss-btn" type="submit" disabled=move || !inst.get().is_some_and(|i| i.online) || free.get().trim().is_empty()>"Send"</button>
                    </form>
                }
            })}
        </section>
    }
}
