//! Pieces the pages share: the cards, the verdict chip, the evidence in its own words, money, one change with its undo.
use crate::api::qsl_desk::{self, Card, Contact, Evidence, Layout, Overview};
use crate::components::calllink::qrz_url;
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use serde_json::Value;
use std::{future::Future, pin::Pin, rc::Rc};
use wasm_bindgen::JsCast;

/// Given by the page: a change anywhere reads the counts and the cards again, and whichever page watches `tick`.
#[derive(Clone, Copy)]
pub struct Page {
    pub tick: RwSignal<u32>,
    /// The station whose details are open.
    pub station: RwSignal<Option<String>>,
    /// "A card arrived" is open, for this call when one is known.
    pub arrived: RwSignal<Option<String>>,
    pub cards: Load<Vec<Card>>,
    /// Where the focus goes when the row that was pressed has left its list: that row, the one after, the one before.
    after: StoredValue<Vec<String>>,
    /// A card layout being edited, kept while another page of the card manager is open.
    pub draft: StoredValue<Option<Layout>>,
}
impl Page {
    pub fn new() -> Page {
        let tick = RwSignal::new(0);
        let cards = use_load(move || {
            tick.track();
            qsl_desk::get_::<Vec<Card>>("cards")
        });
        Page {
            tick,
            station: RwSignal::new(None),
            arrived: RwSignal::new(None),
            cards,
            after: StoredValue::new(vec![]),
            draft: StoredValue::new(None),
        }
    }
    pub fn changed(&self) {
        self.tick.try_update(|t| *t += 1);
    }
    /// Note the row of the pressed control: call it before the change is sent.
    pub fn hold(&self) {
        let Some(row) = doc()
            .active_element()
            .and_then(|e| e.closest(".qsl-row").ok().flatten())
        else {
            return;
        };
        let id = |e: Option<web_sys::Element>| e.and_then(|e| e.get_attribute("data-row"));
        let rows = [
            id(Some(row.clone())),
            id(row.next_element_sibling()),
            id(row.previous_element_sibling()),
        ];
        self.after
            .try_set_value(rows.into_iter().flatten().collect());
    }
    /// The list was drawn again: when the pressed control went with its row, go on from the next one.
    pub fn refocus(&self) {
        let rows = self.after.get_value();
        if rows.is_empty() {
            return;
        }
        let after = self.after;
        request_animation_frame(move || {
            let lost = doc()
                .active_element()
                .is_none_or(|e| e.tag_name().eq_ignore_ascii_case("body"));
            after.try_set_value(vec![]);
            if !lost {
                return;
            }
            let row = rows.iter().find_map(|id| {
                doc()
                    .query_selector(&format!("[data-row=\"{id}\"] .qsl-call"))
                    .ok()
                    .flatten()
            });
            let to = row.or_else(|| {
                doc()
                    .query_selector(".qsl-panel h2[tabindex]")
                    .ok()
                    .flatten()
            });
            if let Some(e) = to.and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
                let _ = e.focus();
            }
        });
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

/// A change to send: the method, the route under the card manager, the body.
#[derive(Clone)]
pub struct Change(pub &'static str, pub String, pub Value);

impl Change {
    pub async fn send(&self) -> crate::api::ApiResult<Value> {
        match self.0 {
            "PUT" => qsl_desk::put_(&self.1, &self.2).await,
            "DELETE" => qsl_desk::delete_(&self.1).await,
            _ => qsl_desk::post_(&self.1, &self.2).await,
        }
    }
}

/// Send a change, say what it did, and offer the way back that `undo` makes of the answer.
pub async fn change(
    c: Change,
    done: String,
    undo: impl FnOnce(&Value) -> Option<Change>,
    pg: Page,
) -> Option<Value> {
    pg.hold();
    match c.send().await {
        Err(e) => {
            say(e.message, Tone::Bad);
            None
        }
        Ok(v) => {
            let mut said = done;
            if v["markCleared"] == true {
                said.push_str(" Your \"does not direct QSL\" mark is cleared.");
            }
            let back = undo(&v).map(|back| {
                Rc::new(move || {
                    let back = back.clone();
                    Box::pin(async move {
                        let r = back.send().await;
                        pg.changed();
                        r.map(|_| String::new()).map_err(|e| e.message)
                    }) as Pin<Box<dyn Future<Output = Result<String, String>>>>
                }) as UndoFn
            });
            say_undo(said, Tone::Ok, back);
            pg.changed();
            Some(v)
        }
    }
}

/// The stages a card goes through, as the page and its address name them.
pub fn stage_of(state: &str) -> (&'static str, &'static str) {
    match state {
        "write" => ("write", "To write"),
        "written" => ("mail", "To mail"),
        "mailed" => ("waiting", "Waiting"),
        _ => ("received", "Received"),
    }
}

/// What to buy when the cards still to go need more stamps than are left.
pub fn stamps_short(o: &Overview) -> Option<String> {
    let short = |have: Option<i64>, need: i64, what: &str, price: i64| {
        have.filter(|h| *h < need).map(|h| {
            format!(
                "{} more {what} {} needed ({h} left, {need} cards to go, {}).",
                need - h,
                if need - h == 1 { "stamp" } else { "stamps" },
                dollars((need - h) * price)
            )
        })
    };
    let all: Vec<String> = [
        short(o.stock_us, o.need_us, "US postcard", o.postage_us),
        short(o.stock_intl, o.need_intl, "international", o.postage_intl),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!all.is_empty()).then(|| all.join(" "))
}
