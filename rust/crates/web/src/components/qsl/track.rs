//! Tracking: what is to write, written, mailed and answered; mailing a batch; cards that arrive; totals and how often
//! they reply.
use super::shared::*;
use crate::api::{
    self,
    qsl_desk::{self, Card, Stats},
};
use crate::router::A;
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::{future::Future, pin::Pin, rc::Rc};

async fn run(
    what: String,
    method: &'static str,
    body: Value,
    pg: Page,
    done: &'static str,
) -> Option<Value> {
    let r = match method {
        "PUT" => qsl_desk::put_(&what, &body).await,
        "DELETE" => qsl_desk::delete_(&what).await,
        _ => qsl_desk::post_(&what, &body).await,
    };
    match r {
        Ok(v) => {
            let mut said = done.to_string();
            if v["markCleared"] == true {
                said.push_str(" Your \"does not direct QSL\" mark is cleared.");
            }
            say(said, Tone::Ok);
            pg.changed();
            Some(v)
        }
        Err(e) => {
            say(e.message, Tone::Bad);
            None
        }
    }
}

async fn mail(ids: Vec<i64>, at: String, stamp: String, pg: Page) {
    let b = json!({ "ids": ids, "at": at, "stamp": stamp });
    match qsl_desk::post_("mail", &b).await {
        Err(e) => say(e.message, Tone::Bad),
        Ok(v) => {
            pg.changed();
            let done: Vec<i64> = v["mailed"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect();
            let cents = v["cents"].as_i64().unwrap_or(0);
            if done.is_empty() {
                say("Already marked mailed.", Tone::Info);
                return;
            }
            let words = format!(
                "{} {} marked mailed, {} postage.",
                done.len(),
                crate::util::plural(done.len() as i64, "card", "cards"),
                dollars(cents)
            );
            say_undo(
                words,
                Tone::Ok,
                Some(Rc::new(move || {
                    let done = done.clone();
                    Box::pin(async move {
                        let r = qsl_desk::post_("unmail", &json!({ "ids": done })).await;
                        pg.changed();
                        r.map(|_| String::new()).map_err(|e| e.message)
                    }) as Pin<Box<dyn Future<Output = Result<String, String>>>>
                })),
            );
        }
    }
}

fn state_words(s: &str) -> &'static str {
    match s {
        "write" => "To write",
        "written" => "Written",
        "mailed" => "Mailed",
        "answered" => "Answered",
        "owed" => "Their card came: write yours",
        "received" => "Received",
        _ => "",
    }
}

#[component]
fn Item(c: Card, sel: RwSignal<BTreeSet<i64>>) -> impl IntoView {
    let pg = page();
    let id = c.id;
    let call = c.call.clone();
    let (c1, c2, c3, c4, c5) = (
        call.clone(),
        call.clone(),
        call.clone(),
        call.clone(),
        call.clone(),
    );
    let (sent, got) = (day(&c.sent_at), day(&c.rcvd_at));
    let can_mail = matches!(c.state.as_str(), "write" | "written" | "owed");
    let act = move |what: &'static str, method: &'static str, body: Value, done: &'static str| {
        let path = what.replace("{id}", &id.to_string());
        spawn_local(async move {
            run(path, method, body, pg, done).await;
        });
    };
    let via = RwSignal::new(c.via.clone());
    let reason = RwSignal::new(c.reason.clone());
    let note = RwSignal::new(c.note.clone());
    let old = move |b: Value| {
        spawn_local(async move {
            match crate::api::qsl::update(id, &b).await {
                Ok(_) => {
                    say("Saved.", Tone::Ok);
                    pg.changed();
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let dates = [
        ("Queued", day(&c.queued_at)),
        ("Written", day(&c.written_at)),
        ("Mailed", day(&c.sent_at)),
        ("Theirs arrived", day(&c.rcvd_at)),
    ]
    .into_iter()
    .filter(|(_, d)| !d.is_empty())
    .map(|(l, d)| format!("{l} {d}"))
    .collect::<Vec<_>>()
    .join(" · ");
    view! { <li class="qsl-row">
        {can_mail.then(|| view! { <input type="checkbox" class="qsl-pick" aria-label=format!("Select {c1}") prop:checked=move || sel.get().contains(&id)
            on:change=move |e| { let on = checked_of(&e); sel.update(|s| { if on { s.insert(id); } else { s.remove(&id); } }); } /> })}
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" on:click=move |_| pg.station.set(Some(c2.clone()))>{call.clone()}</button>
                <Qrz call=c.call.clone() />
                <span>{c.name.clone()}</span><span class="ss-muted">{c.place.clone()}</span>
                <span class=match c.state.as_str() { "answered" => "ss-tag ss-good", "owed" => "ss-tag ss-warn", _ => "ss-tag" }>{state_words(&c.state)}</span>
                <span class="ss-tag">{stamp_name(&c.stamp)}</span>
                {(!c.via.is_empty()).then(|| view! { <span class="ss-tag ss-info">"via "{c.via.clone()}</span> })}
                {c.overdue.then(|| view! { <span class="ss-tag ss-warn">"No answer"</span> })}
            </div>
            <div class="ss-muted qsl-small">{dates}{match crate::util::mailed_later(c.sent_at.as_deref()) { Some(day) => Some(format!(" · mailed on {day}")), None => c.waiting_days.map(|d| format!(" · waiting {d} days")) }}{c.postage_cents.filter(|p| *p > 0).map(|p| format!(" · {}", dollars(p)))}</div>
            <div class="ss-muted qsl-small">{c.contacts.iter().map(contact_line).collect::<Vec<_>>().join("; ")}{(!c.reason.is_empty()).then(|| format!(" · {}", c.reason))}</div>
            <details class="qsl-adjust"><summary>"Manager and notes"</summary>
                <div class="qsl-filters">
                    <label class="qsl-field"><span class="ss-label">"QSL manager"</span><input class="ss-input m" prop:value=move || via.get() on:input=move |e| via.set(value_of(&e).to_uppercase())
                        on:change=move |_| { let v = via.get_untracked(); old(if v.is_empty() { json!({ "route": "direct", "via": "" }) } else { json!({ "route": "manager", "via": v }) }); } /></label>
                    <label class="qsl-field"><span class="ss-label">"Why"</span><input class="ss-input" prop:value=move || reason.get() on:input=move |e| reason.set(value_of(&e)) on:change=move |_| old(json!({ "reason": reason.get_untracked() })) /></label>
                    <label class="qsl-field qsl-grow"><span class="ss-label">"Note"</span><input class="ss-input" prop:value=move || note.get() on:input=move |e| note.set(value_of(&e)) on:change=move |_| old(json!({ "note": note.get_untracked() })) /></label>
                </div>
            </details>
        </div>
        <div class="qsl-actions">
            {(c.state == "write" || c.state == "owed").then(|| view! { <A to=format!("/qsl?tab=write&ids={id}") class="ss-btn">"Copy sheet"</A> })}
            {can_mail.then(|| view! { <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| spawn_local(mail(vec![id], String::new(), "auto".into(), pg))>"Mailed today"</button> })}
            {(c.state == "written").then(|| view! { <button type="button" class="ss-btn" on:click=move |_| act("card/{id}", "PUT", json!({ "written": false }), "Back to the cards to write.")>"Not written"</button> })}
            {(c.sent_at.is_some()).then(|| view! { <button type="button" class="ss-btn" on:click=move |_| { let (call, sent) = (c4.clone(), sent.clone()); spawn_local(async move {
                if confirm(ask_body(&format!("{call} was not mailed?"), &format!("The mailing date {sent} and the postage go. Both stay in the station's history."), "Not mailed", true)).await { run("unmail".into(), "POST", json!({ "ids": [id] }), pg, "Not mailed after all.").await; } }); }>"Not mailed"</button> })}
            {if c.rcvd_at.is_none() {
                view! { <button type="button" class="ss-btn" on:click=move |_| act("received", "POST", json!({ "cardId": id }), "Their card is in.")>"Their card came"</button> }.into_any()
            } else {
                view! { <button type="button" class="ss-btn" on:click=move |_| { let (call, got) = (c5.clone(), got.clone()); spawn_local(async move {
                    if confirm(ask_body(&format!("{call}'s card did not arrive?"), &format!("The date {got} goes. It stays in the station's history."), "Not received", true)).await { run("not-received".into(), "POST", json!({ "cardId": id }), pg, "Marked as not received.").await; } }); }>"Not received"</button> }.into_any()
            }}
            {(c.state == "owed").then(|| view! { <button type="button" class="ss-btn" on:click=move |_| act("card/{id}", "PUT", json!({ "noReply": true }), "No reply owed.")>"No reply needed"</button> })}
            {(c.rcvd_at.is_none()).then(|| view! { <button type="button" class="ss-btn" on:click=move |_| { let call = c3.clone(); spawn_local(async move {
                if confirm(ask_body(&format!("Take {call} out?"), "The card record goes. The contacts stay in the log.", "Remove", true)).await { run(format!("card/{id}"), "DELETE", json!({}), pg, "Removed.").await; } }); }>"Remove"</button> })}
        </div>
    </li> }
}

/// A card for any contact by hand (an old one too), or theirs that arrived.
#[component]
fn ByHand() -> impl IntoView {
    let pg = page();
    let typed = RwSignal::new(String::new());
    let asked = RwSignal::new(String::new());
    let station = use_load(move || {
        pg.tick.track();
        let c = asked.get();
        async move {
            if c.is_empty() {
                return Ok(Default::default());
            }
            qsl_desk::station(&c).await
        }
    });
    view! { <details class="ss-panel qsl-panel"><summary>"A card arrived, or add one by hand"</summary>
        <form class="qsl-filters" on:submit=move |e| { e.prevent_default(); asked.set(typed.get_untracked().trim().to_uppercase()); }>
            <label class="qsl-field"><span class="ss-label">"Callsign"</span><input class="ss-input m" prop:value=move || typed.get() on:input=move |e| typed.set(value_of(&e).to_uppercase()) /></label>
            <button type="submit" class="ss-btn">"Find contacts"</button>
        </form>
        {move || { let c = asked.get(); (!c.is_empty()).then(|| render(station, move |s| {
            if s.all_contacts.is_empty() { return view! { <p class="ss-muted">"No contact with that call in the log."</p> }.into_any(); }
            let call = s.row.call.clone();
            view! { <ul class="qsl-list">{s.all_contacts.into_iter().take(30).map(|c| { let id = c.id; let call = call.clone(); view! { <li class="qsl-row"><span>{contact_line(&c)}</span><div class="qsl-actions">
                <button type="button" class="ss-btn" on:click=move |_| spawn_local(async move { run("received".into(), "POST", json!({ "qsoId": id }), pg, "Their card is in.").await; })>"Their card came"</button>
                <button type="button" class="ss-btn" on:click=move |_| { let call = call.clone(); spawn_local(async move { if let Some(v) = run("queue".into(), "POST", json!({ "items": [{ "call": call, "qsoIds": [id] }] }), pg, "").await { let why = v["skipped"][0]["why"].as_str().map(str::to_string); say(why.unwrap_or_else(|| "Added to the cards to write.".into()), Tone::Info); } }); }>"Add a card"</button>
            </div></li> } }).collect_view()}</ul> }.into_any()
        })) }}
    </details> }
}

fn rate(r: &qsl_desk::Rate) -> String {
    if r.settled == 0 {
        "none settled yet".into()
    } else {
        format!(
            "{} of {} ({}%)",
            r.answered,
            r.settled,
            (100 * r.answered + r.settled / 2) / r.settled
        )
    }
}

#[component]
fn Numbers() -> impl IntoView {
    let pg = page();
    let load = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Stats>("stats")
    });
    view! { <section class="ss-panel qsl-panel" aria-label="Totals and replies">
        <div class="qsl-head"><h2>"Totals and replies"</h2></div>
        {render(load, |d| {
            let table = |title: &'static str, rows: Vec<qsl_desk::Rate>| (!rows.is_empty()).then(|| view! {
                <div class="ss-table-wrap"><table class="ss-table"><thead><tr><th>{title}</th><th>"Answered"</th></tr></thead>
                <tbody>{rows.into_iter().map(|r| view! { <tr><td>{r.name.clone()}</td><td class="m">{rate(&r)}</td></tr> }).collect_view()}</tbody></table></div> });
            view! {
                <p>"Replies: "{rate(&d.overall)}{d.median_days.map(|m| format!(". Usually {m} days."))}<span class="ss-muted">" A card counts once it is answered or past the waiting time."</span></p>
                {if d.years.is_empty() { view! { <div class="ss-empty">"Nothing mailed or received yet."</div> }.into_any() } else { view! {
                    <div class="ss-table-wrap"><table class="ss-table"><thead><tr><th>"Year"</th><th>"Mailed"</th><th>"Postage"</th><th>"Received"</th></tr></thead>
                    <tbody>{d.years.into_iter().map(|y| view! { <tr><td class="m">{y.year}</td><td class="m">{y.mailed}</td><td class="m">{dollars(y.cents)}</td><td class="m">{y.received}</td></tr> }).collect_view()}</tbody></table></div> }.into_any() }}
                {table("By country", d.by_country)}
                {table("By verdict when mailed", d.by_verdict)}
            }.into_any()
        })}
    </section> }
}

#[component]
pub fn TrackTab() -> impl IntoView {
    let pg = page();
    let load = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Vec<Card>>("cards")
    });
    let which = RwSignal::new("open".to_string());
    let sel = RwSignal::new(BTreeSet::<i64>::new());
    let at = RwSignal::new(String::new());
    let stamp = RwSignal::new("auto".to_string());
    let shown = RwSignal::new(40usize);
    let q = RwSignal::new(String::new());
    let pick = move |c: &Card| {
        let w = which.get();
        let text = q.get();
        (match w.as_str() {
            "open" => matches!(c.state.as_str(), "write" | "written" | "owed"),
            "mailed" => c.state == "mailed",
            "in" => matches!(c.state.as_str(), "answered" | "received"),
            _ => true,
        }) && (text.is_empty() || c.call.contains(&text) || c.name.to_uppercase().contains(&text))
    };
    view! {
        <section class="ss-panel qsl-panel" aria-label="Cards">
            <div class="qsl-filters">
                <Seg label="Which cards" value=which options=pairs(&[("open", "To send"), ("mailed", "Waiting"), ("in", "Arrived"), ("all", "All")]) on_change=Callback::new(move |v| { which.set(v); sel.set(BTreeSet::new()); }) />
                <label class="qsl-field qsl-grow"><span class="ss-label">"Search"</span><input class="ss-input" type="search" placeholder="Call or name" on:input=move |e| q.set(value_of(&e).to_uppercase()) /></label>
            </div>
            {move || { let ids: Vec<i64> = sel.get().into_iter().collect(); let n = ids.len(); (n > 0).then(|| { let (i1, i2, i3) = (ids.clone(), ids.clone(), ids.clone()); view! { <div class="qsl-bar" role="group" aria-label="Selected cards">
                <span>{n}" selected"</span>
                <label class="qsl-field"><span class="ss-label">"Mailed on"</span><input class="ss-input" type="date" prop:value=move || at.get() on:change=move |e| at.set(value_of(&e)) /></label>
                <label class="qsl-field"><span class="ss-label">"Stamp"</span><select class="ss-input" on:change=move |e| stamp.set(value_of(&e))><option value="auto">"Each card's own"</option><option value="us">"US postcard"</option><option value="intl">"International"</option></select></label>
                <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { let ids = i1.clone(); spawn_local(async move { mail(ids, at.get_untracked(), stamp.get_untracked(), pg).await; sel.try_set(BTreeSet::new()); }); }>"Mark mailed"</button>
                <a class="ss-btn" href=api::qsl::labels_url(&i2, "address") target="_blank" rel="noreferrer">"Address labels"</a>
                <a class="ss-btn" href=api::qsl::labels_url(&i3, "qso") target="_blank" rel="noreferrer">"QSO labels"</a>
            </div> } }) }}
            {render(load, move |d| {
                let d2 = d.clone();
                let list = Memo::new(move |_| d2.iter().filter(|c| pick(c)).cloned().collect::<Vec<_>>());
                view! {
                    {move || { let l = list.get(); if l.is_empty() { return view! { <div class="ss-empty">{if d.is_empty() { "No cards yet. Add stations to the queue from To send." } else { "No card here." }}</div> }.into_any(); }
                        let all: Vec<i64> = l.iter().filter(|c| matches!(c.state.as_str(), "write" | "written" | "owed")).map(|c| c.id).collect();
                        view! {
                            {(all.len() > 1).then(|| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| sel.set(all.iter().copied().collect())>"Select all to send"</button> })}
                            <ul class="qsl-list">{l.into_iter().take(shown.get()).map(|c| view! { <Item c=c sel=sel /> }).collect_view()}</ul>
                        }.into_any() }}
                    {move || (shown.get() < list.get().len()).then(|| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| shown.update(|s| *s += 80)>"Show more"</button> })}
                }.into_any()
            })}
        </section>
        <ByHand />
        <Numbers />
    }
}
