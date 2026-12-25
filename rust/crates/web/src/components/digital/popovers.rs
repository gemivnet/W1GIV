//! The two small panels in the page's header: which events make a sound, and the keyboard shortcuts
//! (web/src/components/digital/Popovers.tsx). Nothing here sends a request.
use super::alerts::*;
use crate::{api::reminders::notify_state, util::*};
use leptos::prelude::*;
use wasm_bindgen::JsCast;

#[component]
fn Pop(
    label: &'static str,
    #[prop(into)] text: ViewFn,
    #[prop(optional)] title: &'static str,
    #[prop(into)] open: Signal<bool>,
    set_open: Callback<bool>,
    children: ChildrenFn,
) -> impl IntoView {
    let node = NodeRef::<leptos::html::Div>::new();
    listen(&win(), "pointerdown", move |e: web_sys::Event| {
        if !open.get_untracked() {
            return;
        }
        let inside = node.get_untracked().zip(e.target()).is_some_and(|(n, t)| {
            t.dyn_into::<web_sys::Node>()
                .is_ok_and(|t| n.contains(Some(&t)))
        });
        if !inside {
            set_open.run(false);
        }
    });
    view! {
        <div node_ref=node style="position: relative">
            <button type="button" class="ss-btn" aria-expanded=move || open.get().to_string() aria-label=label title=title on:click=move |_| set_open.run(!open.get_untracked()) style="padding: 0 10px; font-size: 12px; height: 30px">{move || text.run()}</button>
            {move || open.get().then(|| view! { <div class="dg-pop" role="dialog" aria-label=label>{children()}</div> })}
        </div>
    }
}

#[component]
pub fn SoundsButton(
    #[prop(into)] said: Signal<Vec<Said>>,
    alerts: Alerts,
    #[prop(into)] audio: Signal<AudioReady>,
    #[prop(into)] open: Signal<bool>,
    set_open: Callback<bool>,
) -> impl IntoView {
    let perm = RwSignal::new(notify_state());
    let ask = move |_| {
        if notify_state() != "unsupported" {
            if let Ok(p) = web_sys::Notification::request_permission() {
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
                    perm.sset(notify_state());
                });
            }
        }
    };
    let s = alerts.settings;
    let any =
        move || ALERT_KINDS.iter().enumerate().any(|(i, _)| s.get().on[i]) && s.get().volume > 0.0;
    let text = ViewFn::from(move || {
        if !any() {
            view! { "Sounds off" }.into_any()
        } else if audio.get() == AudioReady::Locked {
            view! { <span style="color: var(--warn-ink)">"Sounds: click to start"</span> }
                .into_any()
        } else {
            view! { "Sounds on" }.into_any()
        }
    });
    view! {
        <Pop label="Sounds and notifications" open=open set_open=set_open title="Sounds and notifications" text=text>
            <b style="font-size: 14px">"Sounds"</b>
            {move || (audio.get() == AudioReady::Locked).then(|| view! { <div style="font-size: 12px; color: var(--warn-ink)">"The browser holds sound back until you click once anywhere on this page."</div> })}
            {move || (audio.get() == AudioReady::No).then(|| view! { <div style="font-size: 12px; color: var(--warn-ink)">"This browser cannot play sounds."</div> })}
            {ALERT_KINDS.iter().enumerate().map(|(i, k)| { let k = *k; view! {
                <div style="display: flex; align-items: center; gap: 8px">
                    <label class="ss-check" style="display: flex; align-items: center; gap: 8px; flex: 1"><input type="checkbox" prop:checked=move || s.get().on[i] on:change=move |e| { let mut n = s.get_untracked(); n.on[i] = checked_of(&e); alerts.set(n); } /><span>{k.label()}<span class="ss-muted" style="display: block; font-size: 12px">{k.sound()}</span></span></label>
                    <button type="button" class="ss-btn" style="height: 26px; font-size: 12px; padding: 0 8px" aria-label=format!("Hear the sound for: {}", k.label()) on:click=move |_| { unlock_audio(); let v = s.get_untracked().volume; if !play_tone(k, v) { after(250, move || { play_tone(k, v); }); } }>"Hear it"</button>
                </div> } }).collect_view()}
            <label style="display: flex; align-items: center; gap: 10px">"Volume"<input type="range" min="0" max="100" step="5" aria-label="Volume" prop:value=move || (s.get().volume * 100.0).round().to_string() on:input=move |e| { let mut n = s.get_untracked(); n.volume = value_of(&e).parse::<f64>().unwrap_or(0.0) / 100.0; alerts.set(n); } style="flex: 1" /><span class="m ss-muted" style="font-size: 12px; width: 36px; text-align: right">{move || format!("{}%", (s.get().volume * 100.0).round())}</span></label>
            {move || { let l = said.get(); (!l.is_empty()).then(|| view! {
                <div style="border-top: 1px solid var(--line); padding-top: 10px; font-size: 12px; display: flex; flex-direction: column; gap: 4px">
                    <b>"The last sounds"</b>
                    {l.into_iter().map(|x| view! { <div style="display: flex; gap: 8px"><span class="m ss-muted">{utc_iso_of(x.at)}</span><span title=x.kind.sound()>{x.text.clone()}</span></div> }).collect_view()}
                </div> }) }}
            <div style="border-top: 1px solid var(--line); padding-top: 10px; font-size: 12px; color: var(--ink-2); display: flex; flex-direction: column; gap: 8px">
                <span>"Sounds play while the Digital page is open. New stations sound once you can call them, and follow the filters above the list; with Looking for set to Anyone, only a new DXCC, CQ zone or state that can probably hear you. Each is announced once in half an hour."</span>
                {move || match perm.get() {
                    "granted" => view! { "The same events also show as a browser notification while you are on another tab." }.into_any(),
                    "denied" => view! { "Browser notifications are blocked for this site; its settings in the browser can allow them." }.into_any(),
                    "unsupported" => view! { "Browser notifications need a secure (https) address." }.into_any(),
                    _ => view! { <span>"A browser notification can show these while you are on another tab."</span><button type="button" class="ss-btn" on:click=ask style="align-self: flex-start">"Allow notifications"</button> }.into_any(),
                }}
            </div>
        </Pop>
    }
}

/// HH:MM:SS UTC of a time in ms.
fn utc_iso_of(ms: f64) -> String {
    js_sys::Date::new(&ms.into())
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
        .chars()
        .skip(11)
        .take(8)
        .collect()
}

const KEYS: [(&str, &str); 4] = [
    ("Up, Down", "Move through the stations you can answer"),
    ("Enter", "Call the marked station"),
    ("Esc", "Halt TX"),
    ("?", "Show or hide this"),
];
#[component]
pub fn HelpButton(#[prop(into)] open: Signal<bool>, set_open: Callback<bool>) -> impl IntoView {
    view! {
        <Pop label="Keyboard shortcuts" open=open set_open=set_open text=ViewFn::from(|| view! { "?" }) title="Keyboard shortcuts (?)">
            <b style="font-size: 14px">"Keyboard"</b>
            <div style="display: grid; grid-template-columns: 84px 1fr; gap: 7px 12px">{KEYS.iter().map(|(k, v)| view! { <span class="m" style="font-weight: 600">{*k}</span><span>{*v}</span> }).collect_view()}</div>
            <div class="ss-muted" style="font-size: 12px">"They rest while you type in a field. During a contact, calling someone else or CQ needs the key a second time."</div>
        </Pop>
    }
}
