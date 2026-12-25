//! A QSO's state at LoTW, QRZ, Club Log, HamQTH or World Radio League as one icon in the lists. Each state has its own
//! shape as well as its color; the words are in the tooltip, the accessible name and the key under the list
//! (web/src/components/StatusIcon.tsx).
use crate::api::logsvc::ServiceState;
use leptos::prelude::*;

fn path(k: &str) -> &'static str {
    match k {
        "confirmed" => "M5 12.5l4.5 4.5L19 7.5",
        // two overlapping logs: the other station's log has it too, which is not a confirmation
        "matched" => "M9 6.5a5.5 5.5 0 1 0 .01 0 M15 6.5a5.5 5.5 0 1 0 .01 0",
        "there" => "M7 18.5h10a4 4 0 0 0 .6-7.95A6 6 0 0 0 6.1 9.8 4.4 4.4 0 0 0 7 18.5z",
        "sent" => "M12 19V5 M6 11l6-6 6 6",
        "waiting" => "M12 4a8 8 0 1 0 .01 0 M12 8v4.5l3 2",
        "off" => "M6 12h12",
        _ => "M12 5v8.5 M12 18.5h.01",
    }
}
fn cls(k: &str) -> &'static str {
    match k {
        "confirmed" => "ss-good",
        "matched" | "there" | "sent" => "ss-info",
        "waiting" => "ss-warn",
        "off" => "",
        _ => "ss-bad",
    }
}
const BOX: &str = "width: 24px; height: 22px; padding: 0; justify-content: center";
fn glyph(k: &'static str) -> impl IntoView {
    view! { <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width=if k == "confirmed" || k == "problem" { "3" } else { "2.2" } stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d=path(k) /></svg> }
}

#[component]
pub fn StatusIcon(service: &'static str, state: Option<ServiceState>) -> impl IntoView {
    state.map(|s| view! { <span role="img" class=format!("ss-tag {}", cls(s.kind)) style=BOX aria-label=format!("{service}: {}", s.label) title=format!("{service}: {}. {}", s.label, s.title)>{glyph(s.kind)}</span> })
}
const KEY: [(&str, &str); 7] = [
    ("confirmed", "Confirmed"),
    ("matched", "In their log too, not a confirmation"),
    ("there", "Uploaded, nothing from them yet"),
    ("sent", "Sent to LoTW, not seen there yet"),
    ("waiting", "To upload"),
    ("off", "Stays off"),
    ("problem", "Problem"),
];
/// What the icons mean: a phone has no tooltip.
#[component]
pub fn StatusKey(matches: bool) -> impl IntoView {
    view! { <div style="display: flex; flex-wrap: wrap; gap: 6px 14px; padding: 10px 14px 0; font-size: 12px; color: var(--muted)">
    {KEY.iter().filter(|(k, _)| *k != "matched" || matches).map(|(k, t)| view! { <span style="display: inline-flex; align-items: center; gap: 6px"><span class=format!("ss-tag {}", cls(k)) style=BOX>{glyph(k)}</span>{*t}</span> }).collect_view()}</div> }
}
