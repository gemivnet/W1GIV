//! Pieces the tabs share: the verdict chip, the evidence in its own words, money, and the page's "look again".
use crate::api::qsl_desk::{Contact, Evidence};
use crate::components::calllink::qrz_url;
use crate::util::*;
use leptos::prelude::*;

/// Given by the page: a change anywhere reloads the counts at the top, and whichever tab watches `tick`.
#[derive(Clone, Copy)]
pub struct Page {
    pub tick: RwSignal<u32>,
    /// The station whose details are open.
    pub station: RwSignal<Option<String>>,
}
impl Page {
    pub fn changed(&self) {
        self.tick.try_update(|t| *t += 1);
    }
}
pub fn page() -> Page {
    expect_context()
}

pub fn chip(verdict: &str) -> &'static str {
    match verdict {
        "confirmed_yes" | "replies" => "ss-tag ss-good",
        "manager" | "probably" => "ss-tag ss-info",
        "envelope" | "suspected_no" => "ss-tag ss-warn",
        "confirmed_no" => "ss-tag ss-bad",
        _ => "ss-tag",
    }
}

#[component]
pub fn Verdict(#[prop(into)] id: String, #[prop(into)] label: String) -> impl IntoView {
    view! { <span class=chip(&id)>{label}</span> }
}

/// The station's own page on QRZ, in a new tab.
#[component]
pub fn Qrz(#[prop(into)] call: String) -> impl IntoView {
    view! { <a href=qrz_url(&call) target="_blank" rel="noreferrer" aria-label=format!("{call} on QRZ, opens in a new tab")>"QRZ"</a> }
}

/// Each piece of evidence with its exact words, where they come from and when.
#[component]
pub fn Why(list: Vec<Evidence>, #[prop(optional)] first_only: bool) -> impl IntoView {
    let n = if first_only { 1 } else { usize::MAX };
    view! { <ul class="qsl-why">{list.into_iter().take(n).map(|e| {
        let says = !e.says.is_empty() && e.says != e.words;
        view! { <li>
            <span class="qsl-src">{e.source.clone()}{e.date.clone().filter(|d| !d.is_empty()).map(|d| format!(", {d}"))}</span>
            <q>{e.words.clone()}</q>
            {says.then(|| view! { <span class="ss-muted">{e.says.clone()}</span> })}
        </li> }
    }).collect_view()}</ul> }
}

pub fn contact_line(c: &Contact) -> String {
    format!(
        "{} {} · {} {}",
        date(&c.ts),
        utc(&c.ts),
        band(&c.band),
        c.mode
    )
}

pub fn dollars(cents: i64) -> String {
    format!("${:.2}", cents as f64 / 100.0)
}

pub fn stamp_name(s: &str) -> &'static str {
    match s {
        "intl" => "International stamp",
        "" => "Bureau, no postcard stamp",
        _ => "US postcard stamp",
    }
}

/// `2026-12-28`, or nothing.
pub fn day(t: &Option<String>) -> String {
    t.as_deref()
        .map(|t| t.chars().take(10).collect())
        .unwrap_or_default()
}
