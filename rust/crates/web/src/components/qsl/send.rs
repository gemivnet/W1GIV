//! QSOs, where a card starts: a new state or country first, one station each, then everyone else who replies direct. Stations that want an
//! envelope have their own list, never this one.
use super::shared::*;
use crate::api::qsl_desk::{self, Row, Send_};
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::{future::Future, pin::Pin, rc::Rc};

#[derive(Clone, Copy)]
struct Filters {
    place: RwSignal<String>,
    state: RwSignal<String>,
    verdict: RwSignal<String>,
    text: RwSignal<String>,
    sort: RwSignal<String>,
}

impl Filters {
    fn apply(&self, rows: &[Row]) -> Vec<Row> {
        let (place, state, verdict) = (self.place.get(), self.state.get(), self.verdict.get());
        let text = self.text.get().trim().to_uppercase();
        let mut out: Vec<Row> = rows
            .iter()
            .filter(|r| match place.as_str() {
                "us" => !r.overseas,
                "over" => r.overseas,
                _ => true,
            })
            .filter(|r| state.is_empty() || r.state.as_deref() == Some(state.as_str()))
            .filter(|r| verdict.is_empty() || r.verdict == verdict)
            .filter(|r| {
                text.is_empty()
                    || [&r.call, &r.name, &r.place, &r.entity, &r.want]
                        .iter()
                        .any(|x| x.to_uppercase().contains(&text))
            })
            .cloned()
            .collect();
        match self.sort.get().as_str() {
            "call" => out.sort_by(|a, b| a.call.cmp(&b.call)),
            "new" => out.sort_by(|a, b| {
                b.picks
                    .iter()
                    .map(|c| &c.ts)
                    .max()
                    .cmp(&a.picks.iter().map(|c| &c.ts).max())
            }),
            "state" => out.sort_by(|a, b| (&a.state, &a.call).cmp(&(&b.state, &b.call))),
            "score" => out.sort_by(|a, b| b.score.cmp(&a.score)),
            // as the server grouped them
            _ => {}
        }
        out
    }
}

async fn snooze(call: String, pg: Page) {
    pg.hold();
    match qsl_desk::put_("snooze", &json!({ "call": call, "kind": "hide" })).await {
        Err(e) => say(e.message, Tone::Bad),
        Ok(_) => {
            pg.changed();
            let back = json!({ "call": call, "kind": "hide", "off": true });
            say_undo(
                format!("{call} hidden for 90 days."),
                Tone::Ok,
                Some(Rc::new(move || {
                    let back = back.clone();
                    Box::pin(async move {
                        let r = qsl_desk::put_("snooze", &back).await;
                        pg.changed();
                        r.map(|_| String::new()).map_err(|e| e.message)
                    }) as Pin<Box<dyn Future<Output = Result<String, String>>>>
                })),
            );
        }
    }
}

pub async fn queue(calls: Vec<String>, pg: Page) -> bool {
    pg.hold();
    match qsl_desk::post_("queue", &json!({ "calls": calls })).await {
        Err(e) => {
            say(e.message, Tone::Bad);
            false
        }
        Ok(v) => {
            let n = v["queued"].as_array().map_or(0, Vec::len);
            let skipped: Vec<String> = v["skipped"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s: &Value| {
                    format!(
                        "{}: {}",
                        s["call"].as_str().unwrap_or(""),
                        s["why"].as_str().unwrap_or("")
                    )
                })
                .collect();
            let words = match (n, calls.as_slice()) {
                (1, [call]) => format!("{call} is under To write."),
                _ => format!(
                    "{n} {} added under To write.",
                    plural(n as i64, "card", "cards")
                ),
            };
            say(
                if skipped.is_empty() {
                    words
                } else {
                    format!("{words} {}", skipped.join(". "))
                },
                Tone::Ok,
            );
            pg.changed();
            true
        }
    }
}

/// The ticked calls by name: a search may have taken some of them off the screen.
fn selected(s: &BTreeSet<String>) -> String {
    let some: Vec<&str> = s.iter().take(8).map(String::as_str).collect();
    let more = s.len() - some.len();
    format!(
        "{} selected: {}{}",
        s.len(),
        some.join(", "),
        if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        }
    )
}

#[component]
fn Station(r: Row, sel: RwSignal<BTreeSet<String>>, selectable: bool) -> impl IntoView {
    let pg = page();
    let (c1, c2, c3, c4, c5) = (
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
    );
    let address = match (r.address.is_some(), r.address_found) {
        (true, _) => None,
        (false, Some(_)) => Some("No address found"),
        (false, None) => Some("Not looked up yet"),
    };
    view! { <li class="qsl-row" data-row=r.call.clone()>
        {selectable.then(|| view! { <input type="checkbox" class="qsl-pick" aria-label=format!("Select {c1}")
            prop:checked=move || sel.get().contains(&c2)
            on:change=move |e| { let on = checked_of(&e); sel.update(|s| { if on { s.insert(c3.clone()); } else { s.remove(&c3); } }); } /> })}
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" aria-label=format!("Details of {c4}") on:click=move |_| pg.station.set(Some(c4.clone()))>{r.call.clone()}</button>
                <Qrz call=r.call.clone() />
                <span>{r.name.clone()}</span>
                <span class="ss-muted">{r.place.clone()}</span>
            </div>
            <div class="qsl-line">
                <span class="qsl-want">{r.want.clone()}</span>
                <Verdict id=r.verdict.clone() label=r.verdict_label.clone() />
                <span class="ss-tag">{stamp_name(&r.stamp)}</span>
                {address.map(|a| view! { <span class="ss-tag ss-warn">{a}</span> })}
                {r.moved.is_some().then(|| view! { <span class="ss-tag ss-warn">"Address differs"</span> })}
            </div>
            {r.away.clone().map(|a| view! { <div class="qsl-small qsl-warn">{a}</div> })}
            <Why list=r.evidence.clone() first_only=true />
            <div class="ss-muted qsl-small">{r.contacts}" "{plural(r.contacts as i64, "contact", "contacts")}": "{r.picks.iter().map(contact_line).collect::<Vec<_>>().join("; ")}</div>
            {(!r.alternates.is_empty()).then(|| view! { <div class="ss-muted qsl-small">"Also there: "{r.alternates.join(", ")}</div> })}
        </div>
        <div class="qsl-actions">
            {selectable.then(|| { let c = c5.clone(); view! { <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { let c = c.clone(); spawn_local(async move { queue(vec![c], pg).await; }); }>"Add to write list"</button> } })}
            <button type="button" class="ss-btn" on:click=move |_| spawn_local(snooze(c5.clone(), pg))>"Not now"</button>
        </div>
    </li> }
}

#[component]
fn Group(
    title: &'static str,
    empty: &'static str,
    rows: Vec<Row>,
    sel: RwSignal<BTreeSet<String>>,
    selectable: bool,
) -> impl IntoView {
    let shown = RwSignal::new(40usize);
    let n = rows.len();
    let calls: Vec<String> = rows.iter().map(|r| r.call.clone()).collect();
    view! { <section class="ss-panel qsl-panel" aria-label=title>
        <div class="qsl-head"><h2>{title}</h2><span class="ss-muted">{n}</span>
            {(selectable && n > 0).then(|| view! { <button type="button" class="ss-btn" on:click=move |_| { let calls = calls.clone(); sel.update(|s| { if calls.iter().all(|c| s.contains(c)) { for c in &calls { s.remove(c); } } else { s.extend(calls.iter().cloned()); } }); }>"Select all"</button> })}</div>
        {(n == 0).then(|| view! { <div class="ss-empty">{empty}</div> })}
        <ul class="qsl-list">{move || rows.iter().take(shown.get()).cloned().map(|r| view! { <Station r=r sel=sel selectable=selectable /> }).collect_view()}</ul>
        {move || (shown.get() < n).then(|| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| shown.update(|s| *s += 80)>"Show more ("{n - shown.get()}" left)"</button> })}
    </section> }
}

#[component]
pub fn SendTab() -> impl IntoView {
    let pg = page();
    let load = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Send_>("send")
    });
    let f = Filters {
        place: RwSignal::new(String::new()),
        state: RwSignal::new(String::new()),
        verdict: RwSignal::new(String::new()),
        text: RwSignal::new(String::new()),
        sort: RwSignal::new(String::new()),
    };
    let sel = RwSignal::new(BTreeSet::<String>::new());
    let states = Memo::new(move |_| {
        load.state.get().data.map_or(vec![], |d| {
            let mut s: Vec<String> = [&d.new_state, &d.others, &d.envelope]
                .into_iter()
                .flatten()
                .filter_map(|r| r.state.clone())
                .collect();
            s.sort();
            s.dedup();
            s
        })
    });
    view! {
        <div class="qsl-filters">
            <Seg label="Where" value=f.place options=pairs(&[("", "All"), ("us", "US"), ("over", "Overseas")]) on_change=Callback::new(move |v| f.place.set(v)) />
            <label class="qsl-field"><span class="ss-label">"State"</span>
                <select class="ss-input" on:change=move |e| f.state.set(value_of(&e))>
                    <option value="">"Any"</option>
                    {move || states.get().into_iter().map(|s| { let cur = f.state.get_untracked() == s; view! { <option value=s.clone() selected=cur>{s.clone()}</option> } }).collect_view()}
                </select></label>
            <label class="qsl-field"><span class="ss-label">"Verdict"</span>
                <select class="ss-input" on:change=move |e| f.verdict.set(value_of(&e))>
                    <option value="">"Any"</option>
                    {[("confirmed_yes", "You say they do"), ("replies", "Replies"), ("manager", "Through a manager"), ("probably", "Probably"), ("electronic", "Electronic only"), ("unknown", "Unknown")].into_iter().map(|(v, l)| view! { <option value=v>{l}</option> }).collect_view()}
                </select></label>
            <label class="qsl-field"><span class="ss-label">"Sort"</span>
                <select class="ss-input" on:change=move |e| f.sort.set(value_of(&e))>
                    {[("", "As suggested"), ("score", "Most likely to reply"), ("new", "Newest contact"), ("call", "Callsign"), ("state", "State")].into_iter().map(|(v, l)| view! { <option value=v>{l}</option> }).collect_view()}
                </select></label>
            <label class="qsl-field qsl-grow"><span class="ss-label">"Search"</span>
                <input class="ss-input" type="search" placeholder="Call, name or place" on:input=move |e| f.text.set(value_of(&e)) /></label>
        </div>
        {move || { let n = sel.get().len(); (n > 0).then(|| view! { <div class="qsl-bar" role="status">
            <span>{selected(&sel.get())}</span>
            <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { let calls: Vec<String> = sel.get_untracked().into_iter().collect(); spawn_local(async move { if queue(calls, pg).await { sel.try_set(BTreeSet::new()); } }); }>"Add "{n}" to write list"</button>
            <button type="button" class="ss-btn" on:click=move |_| sel.set(BTreeSet::new())>"Clear"</button>
        </div> }) }}
        {render(load, move |d| {
            let c = d.counts.clone();
            let hidden = d.hidden.clone();
            Effect::new(move |_| pg.refocus());
            view! {
                <p class="ss-muted qsl-small">
                    "DXCC and WAS on paper: "{c.paper_states}" of 50 states ("{c.paper_states_waiting}" more mailed and waiting), "
                    {c.paper_countries}" of 100 countries ("{c.paper_countries_waiting}" more mailed and waiting). "
                    "Left out: "{c.bureau}" bureau only, "{c.suspected}" that may not reply, "{c.confirmed_no}" you marked, "{c.overseas_confirmed}" overseas already confirmed."
                    {(c.unlooked > 0).then(|| format!(" {} not looked up yet.", c.unlooked))}
                </p>
                {move || view! {
                    <Group title="New state" empty="No station here would give a new state by paper." rows=f.apply(&d.new_state) sel=sel selectable=true />
                    <Group title="New country" empty="No station here would give a new country by paper." rows=f.apply(&d.new_country) sel=sel selectable=true />
                    <Group title="Others who reply direct" empty="Nobody else is known to reply direct." rows=f.apply(&d.others) sel=sel selectable=true />
                    <Group title="Asks for more than a postcard" empty="No station asks for an envelope, money or a request online." rows=f.apply(&d.envelope) sel=sel selectable=false />
                }}
                {(!hidden.is_empty()).then(|| view! { <details class="ss-panel qsl-panel"><summary>"Not now ("{hidden.len()}")"</summary>
                    <ul class="qsl-list">{hidden.into_iter().map(|h| { let c = h.call.clone(); view! { <li class="qsl-row"><span class="m">{h.call}</span><span class="ss-muted">"hidden until "{h.until}</span>
                        <button type="button" class="ss-btn" on:click=move |_| { let c = c.clone(); spawn_local(async move { match qsl_desk::put_("snooze", &json!({ "call": c, "kind": "hide", "off": true })).await { Ok(_) => pg.changed(), Err(e) => say(e.message, Tone::Bad) } }); }>"Show again"</button></li> } }).collect_view()}</ul></details> })}
            }.into_any()
        })}
    }
}
