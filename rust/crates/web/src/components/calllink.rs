//! A callsign that opens the side panel (web/src/components/CallLink.tsx). It is still a link to the station's QRZ page,
//! so ctrl click, middle click and "open in new tab" go there.
use crate::{
    callpanel::{CallInfo, open_call},
    util::enc,
};
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// The call QRZ files a station under: the longest slash part that looks like a callsign.
pub fn base_call(call: &str) -> String {
    let up = call.to_uppercase();
    let parts: Vec<&str> = up.split('/').filter(|p| !p.is_empty()).collect();
    let mut calls: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| {
            p.chars().any(|c| c.is_ascii_digit())
                && p.chars().any(|c| c.is_ascii_alphabetic())
                && p.len() >= 3
        })
        .collect();
    calls.sort_by_key(|c| std::cmp::Reverse(c.len()));
    calls
        .first()
        .or(parts.first())
        .map(|s| s.to_string())
        .unwrap_or_else(|| call.to_uppercase())
}
pub fn qrz_url(call: &str) -> String {
    format!("https://www.qrz.com/db/{}", enc(&base_call(call)))
}

/// Clicks and keys do not reach the row underneath: rows open a QSO, and on Digital a row TRANSMITS.
#[component]
pub fn CallLink(
    #[prop(into)] call: String,
    #[prop(default = "m")] class: &'static str,
    #[prop(optional, into)] style: String,
    #[prop(optional)] freq: Option<f64>,
    #[prop(optional, into)] mode: Option<String>,
    #[prop(optional, into)] grid: Option<String>,
) -> impl IntoView {
    let href = qrz_url(&call);
    let title = format!("{call}: history, lookup and QRZ");
    let c = call.clone();
    view! {
        <a href=href target="_blank" rel="noreferrer" class=class aria-haspopup="dialog" title=title
            style=format!("color: inherit; text-decoration: none; font-weight: 600; {style}")
            on:click=move |e: web_sys::MouseEvent| {
                e.stop_propagation();
                if e.meta_key() || e.ctrl_key() || e.shift_key() || e.button() != 0 { return; }
                e.prevent_default();
                let from = e.current_target().and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok());
                open_call(CallInfo { call: c.clone(), freq, mode: mode.clone(), grid: grid.clone() }, from);
            }
            on:auxclick=|e| e.stop_propagation() on:dblclick=|e| e.stop_propagation() on:keydown=|e| e.stop_propagation() on:keyup=|e| e.stop_propagation()>{call}</a>
    }
}

/// A call link with the dial frequency and mode when they are known (Leptos optional props take the inner value).
pub fn call_link(
    call: String,
    freq: Option<f64>,
    mode: Option<String>,
    grid: String,
    style: String,
) -> AnyView {
    let mode = mode.filter(|m| !m.is_empty());
    match (freq, mode) {
        (Some(f), Some(m)) => {
            view! { <CallLink call=call freq=f mode=m grid=grid style=style /> }.into_any()
        }
        (Some(f), None) => view! { <CallLink call=call freq=f grid=grid style=style /> }.into_any(),
        (None, Some(m)) => view! { <CallLink call=call mode=m grid=grid style=style /> }.into_any(),
        (None, None) => view! { <CallLink call=call grid=grid style=style /> }.into_any(),
    }
}
