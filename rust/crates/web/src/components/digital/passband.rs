//! Where the decodes sit in the audio passband, the last four periods top to bottom, with RX and TX markers and the
//! quiet spots the server suggests for our own signal (web/src/components/digital/Passband.tsx).
//! A click on an empty spot sends POST /api/wsjtx/configure {rxDf} (a receive offset only, never transmits) through
//! the screen's `on_set_rx`, and only while WSJT-X is online (Passband.tsx:20, Digital.tsx onSetRx).
use super::logic::*;
use crate::api::{digital::Quiet, wsjtx::*};
use leptos::prelude::*;
use wasm_bindgen::JsCast;

fn pct(hz: f64, max: f64) -> String {
    format!("{}%", (hz / 3000.0 * 100.0).clamp(0.0, max))
}

#[component]
pub fn Passband(
    inst: Memo<Option<WInstance>>,
    #[prop(into)] quiet: Signal<Vec<Quiet>>,
    on_pick: Callback<i64>,
    on_set_rx: Callback<f64>,
    #[prop(into)] can_set_rx: Signal<bool>,
    #[prop(into)] answerable: Callback<WDecode, bool>,
) -> impl IntoView {
    // Everything below follows these memos, which only change when what they hold changes: the section and the decode
    // buttons stay the same elements across polls (a press must reach the button it landed on), and each decode button is
    // keyed by the decode itself (its seq), never by its position in the list.
    let present = Memo::new(move |_| inst.get().is_some());
    let parts = Memo::new(move |_| inst.get().map(|i| recent_periods(&i)));
    let periods = Memo::new(move |_| {
        parts
            .get()
            .map(|p| p.0.into_iter().rev().collect::<Vec<String>>())
            .unwrap_or_default()
    });
    let recent = Memo::new(move |_| parts.get().map(|p| p.1).unwrap_or_default());
    let sent = Memo::new(move |_| parts.get().map(|p| p.2).unwrap_or_default());
    let rx_df = Memo::new(move |_| inst.get().and_then(|i| i.status).map(|s| s.rx_df));
    let tx_df = Memo::new(move |_| inst.get().and_then(|i| i.status).map(|s| s.tx_df));
    let spots = Memo::new(move |_| quiet.get().into_iter().take(3).collect::<Vec<Quiet>>());
    let idx = move |u: &str| {
        periods
            .get()
            .iter()
            .position(|p| p == u)
            .map(|i| i as f64)
            .unwrap_or(-1.0)
    };
    view! {
        {move || present.get().then(|| {
            view! {
                <section class="ss-panel" aria-label="Passband" style="padding: 12px 14px 10px; display: flex; flex-direction: column; gap: 6px">
                    <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                        <span class="ss-label">{move || format!("Passband · last {} periods, newest on top", if periods.get().is_empty() { 4 } else { periods.get().len() })}</span>
                        {move || { let spots = spots.get(); (!spots.is_empty()).then(|| view! { <span style="font-size: 12px; color: var(--ink-2)" title={spots.iter().map(|q| format!("{} Hz: {}", num(q.df), q.text)).collect::<Vec<_>>().join("\n")}>"Quiet now: "<span class="m" style="font-weight: 600">{spots.iter().map(|q| commas(q.df)).collect::<Vec<_>>().join(", ")}" Hz"</span>" "<span class="ss-muted">"(Call CQ moves to a clear spot by itself)"</span></span> }) }}
                        <div style="flex: 1"></div>
                        {move || rx_df.get().map(|r| view! { <span style="font-size: 12px; color: var(--muted)">"RX "<span class="m" style="color: var(--good-ink); font-weight: 600">{commas(r)}" Hz"</span>" · TX "<span class="m" style="color: var(--bad-ink); font-weight: 600">{commas(tx_df.get().unwrap_or(0.0))}" Hz"</span></span> })}
                    </div>
                    <div title=move || if can_set_rx.get() { "Click an empty spot to move the Rx offset there" } else { "" }
                        on:click=move |e: web_sys::MouseEvent| {
                            if !can_set_rx.get_untracked() { return; }
                            let (Some(t), Some(c)) = (e.target(), e.current_target()) else { return };
                            if t != c { return; }
                            let Ok(el) = c.dyn_into::<web_sys::Element>() else { return };
                            let r = el.get_bounding_client_rect();
                            let hz = (((e.client_x() as f64 - r.left()) / r.width()) * 3000.0 / 10.0).round() * 10.0;
                            on_set_rx.run(hz.clamp(100.0, 3000.0));
                        }
                        style=move || format!("position: relative; height: 132px; border-radius: var(--radius-md); overflow: hidden; background: var(--band-bg); border: 1px solid var(--band-line);{}", if can_set_rx.get() { " cursor: crosshair" } else { "" })>
                        {[33, 66, 99].map(|y| view! { <div style=format!("position: absolute; left: 0; right: 0; top: {y}px; height: 1px; background: var(--band-line); pointer-events: none")></div> })}
                        {move || spots.get().iter().enumerate().map(|(i, q)| view! {
                            <div aria-hidden="true" style=format!("position: absolute; top: 0; bottom: 0; left: {}; width: {}%; min-width: 12px; background: var(--band-quiet); border-left: 1px dashed var(--good-ink); border-right: 1px dashed var(--good-ink); pointer-events: none", pct(q.df, 98.5), 50.0 / 3000.0 * 100.0)>
                                {(i == 0).then(|| view! { <span style="position: absolute; bottom: 2px; left: 100%; margin-left: 3px; font-size: 10px; color: var(--good-ink); white-space: nowrap">"quiet"</span> })}
                            </div> }).collect_view()}
                        <For each=move || recent.get() key=|d| d.seq let:d0>
                            {
                                let seq = d0.seq;
                                // this button's decode, looked up by its seq each time: a poll that brings a different
                                // list changes this button's values, never which decode a press answers
                                let cur = Memo::new(move |_| recent.get().into_iter().find(|x| x.seq == seq));
                                let can_answer = Memo::new(move |_| cur.get().is_some_and(|d| answerable.run(d)));
                                view! { <button type="button" tabindex="-1"
                                    title=move || cur.get().map(|d| format!("{} · {} dB · {} Hz{}", d.message, num(d.snr), num(d.df), if can_answer.get() { " · click to answer" } else { "" })).unwrap_or_default()
                                    aria-label=move || cur.get().map(|d| d.message).unwrap_or_default()
                                    on:click=move |_| { if can_answer.get_untracked() { on_pick.run(seq); } }
                                    style=move || cur.get().map(|d| {
                                        let bg = if matches!(d.needed.as_deref(), Some("entity") | Some("grid")) { "var(--band-new)" } else if d.snr >= -5.0 { "var(--band-strong)" } else if d.snr <= -18.0 { "var(--band-weak)" } else { "var(--band-mid)" };
                                        format!("position: absolute; left: {}; top: {}px; width: 12px; height: 21px; padding: 0; border-radius: 3px; border: {}; cursor: {}; opacity: {}; background: {bg}", pct(d.df, 98.5), idx(&d.utc) * 33.0 + 6.0, if d.to_me { "2px solid var(--band-me)" } else { "none" }, if can_answer.get() { "pointer" } else { "default" }, if d.cq && !can_answer.get() { "0.35" } else { "1" })
                                    }).unwrap_or_default()></button> }
                            }
                        </For>
                        {move || sent.get().iter().map(|x| view! {
                            <div title=format!("You: {}", x.message) style=format!("position: absolute; left: {}; top: {}px; height: 21px; display: flex; align-items: center; gap: 4px; pointer-events: none", pct(x.df, 80.0), idx(&x.utc) * 33.0 + 6.0)>
                                <span style="width: 12px; height: 21px; border-radius: 3px; background: var(--band-tx)"></span>
                                <span class="m" style="font-size: 11px; font-weight: 600; color: var(--bad-ink); background: color-mix(in srgb, var(--surface) 85%, transparent); padding: 0 3px; border-radius: 3px; white-space: nowrap">{format!("You: {}", x.message)}</span>
                            </div> }).collect_view()}
                        {move || periods.get().iter().enumerate().map(|(r, u)| view! { <span class="m" style=format!("position: absolute; right: 4px; top: {}px; font-size: 10px; color: var(--muted); pointer-events: none", r * 33 + 2)>{fmt_utc(u)}</span> }).collect_view()}
                        {move || rx_df.get().map(|r| view! { <div style=format!("position: absolute; top: 0; bottom: 0; left: {}; width: 2px; background: var(--good-ink); pointer-events: none", pct(r, 98.5))></div> })}
                        {move || tx_df.get().map(|t| view! { <div style=format!("position: absolute; top: 0; bottom: 0; left: {}; width: 2px; background: var(--band-tx); pointer-events: none", pct(t, 98.5))></div> })}
                    </div>
                    <div class="m" style="display: flex; justify-content: space-between; font-size: 11px; color: var(--muted)">
                        <span>"0"</span><span>"500"</span><span>"1000"</span><span>"1500"</span><span>"2000"</span><span>"2500"</span><span>"3000 Hz"</span>
                    </div>
                </section>
            }
        })}
    }
}
