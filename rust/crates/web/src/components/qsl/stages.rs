//! The stages of a card: to write, to mail, waiting, received. A card is in exactly one, each row has one thing to do next
//! and the rest under More. Also the search over all stages, and "A card arrived".
use super::mark::set_mark;
use super::shared::*;
use crate::api::{
    self,
    qsl_desk::{self, Card},
};
use crate::router::A;
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", plural(n as i64, one, many))
}

/// Mark cards mailed. True when they are: the choice made for them can go then, and only then.
async fn mail(ids: Vec<i64>, at: String, stamp: String, pg: Page) -> bool {
    // an empty day is today in the station's own time zone
    let at = if at == local_today() {
        String::new()
    } else {
        at
    };
    pg.hold();
    let b = json!({ "ids": ids, "at": at, "stamp": stamp });
    let v = match qsl_desk::post_("mail", &b).await {
        Ok(v) => v,
        Err(e) => {
            say(e.message, Tone::Bad);
            return false;
        }
    };
    let done: Vec<i64> = v["mailed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    if done.is_empty() {
        say("Already marked mailed.", Tone::Info);
    } else {
        let words = format!(
            "{} marked mailed, {} postage. Now under Waiting.",
            count(done.len(), "card", "cards"),
            dollars(v["cents"].as_i64().unwrap_or(0))
        );
        let back = Change("POST", "unmail".into(), json!({ "ids": done }));
        say_undo(
            words,
            Tone::Ok,
            Some(std::rc::Rc::new(move || {
                let back = back.clone();
                Box::pin(async move {
                    let r = back.send().await;
                    pg.changed();
                    r.map(|_| String::new()).map_err(|e| e.message)
                })
            })),
        );
    }
    pg.changed();
    true
}

fn put(id: i64, b: Value) -> Change {
    Change("PUT", format!("card/{id}"), b)
}

/// Their card came for one of ours.
async fn came(id: i64, call: String, pg: Page) {
    change(
        Change("POST", "received".into(), json!({ "cardId": id })),
        format!("{call}'s card is in."),
        |_| {
            Some(Change(
                "POST",
                "not-received".into(),
                json!({ "cardId": id }),
            ))
        },
        pg,
    )
    .await;
}

/// How the card goes out, and what to remember about it: saved with one press, so a typed word is never lost.
#[component]
fn Edit(c: Card, open: RwSignal<bool>) -> impl IntoView {
    let pg = page();
    let id = c.id;
    let call = c.call.clone();
    let route = RwSignal::new(
        if c.route == "bureau" {
            "bureau"
        } else if c.mail_to != c.call {
            "manager"
        } else {
            "direct"
        }
        .to_string(),
    );
    let was = route.get_untracked();
    let manager = if c.mail_to != c.call {
        c.mail_to.clone()
    } else {
        String::new()
    };
    let via = RwSignal::new(manager.clone());
    let reason = RwSignal::new(c.reason.clone());
    let note = RwSignal::new(c.note.clone());
    let submit = move || {
        let (r, v) = (
            route.get_untracked(),
            via.get_untracked().trim().to_uppercase(),
        );
        if r == "manager" && v.is_empty() {
            say("Which manager? Type the callsign.", Tone::Bad);
            return;
        }
        let mut b = json!({ "reason": reason.get_untracked(), "note": note.get_untracked() });
        if r != was || (r == "manager" && v != manager) {
            b["route"] = r.clone().into();
            // their words may name a manager: the station's own call says to pass them by
            b["via"] = if r == "manager" { v } else { call.clone() }.into();
        }
        pg.hold();
        spawn_local(async move {
            match api::qsl::update(id, &b).await {
                Ok(_) => {
                    say("Saved.", Tone::Ok);
                    open.try_set(false);
                    pg.changed();
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    view! { <form class="qsl-filters" on:submit=move |e| { e.prevent_default(); submit(); }>
        <label class="qsl-field"><span class="ss-label">"Send it"</span>
            <select class="ss-input" on:change=move |e| route.set(value_of(&e))>
                {[("direct", "Straight to them"), ("manager", "To their QSL manager"), ("bureau", "Through the bureau")].into_iter().map(|(v, l)| view! { <option value=v selected=route.get_untracked() == v>{l}</option> }).collect_view()}
            </select></label>
        {move || (route.get() == "manager").then(|| view! { <label class="qsl-field"><span class="ss-label">"QSL manager"</span><input class="ss-input m" prop:value=via.get_untracked() on:input=move |e| via.set(value_of(&e)) /></label> })}
        <label class="qsl-field"><span class="ss-label">"Why this card"</span><input class="ss-input" maxlength="80" prop:value=reason.get_untracked() on:input=move |e| reason.set(value_of(&e)) /></label>
        <label class="qsl-field qsl-grow"><span class="ss-label">"Note"</span><input class="ss-input" maxlength="500" prop:value=note.get_untracked() on:input=move |e| note.set(value_of(&e)) /></label>
        <button type="submit" class="ss-btn">"Save"</button>
    </form> }
}

/// Everything else that can be done with a card in its stage.
#[component]
fn More(c: Card, open: RwSignal<bool>) -> impl IntoView {
    let pg = page();
    let id = c.id;
    let call = StoredValue::new(c.call.clone());
    let act = move |ch: Change, done: &str, undo: Option<Change>| {
        let done = done.replace("{call}", &call.get_value());
        spawn_local(async move {
            change(ch, done, move |_| undo, pg).await;
        });
    };
    let btn = |label: &'static str, f: Box<dyn Fn() + Send + Sync>| {
        view! { <button type="button" class="ss-btn" on:click=move |_| f()>{label}</button> }
            .into_any()
    };
    let mut all: Vec<AnyView> = vec![];
    let (write, written, mailed) = (
        c.state == "write",
        c.state == "written",
        c.state == "mailed",
    );
    if write {
        all.push(btn(
            "Already written",
            Box::new(move || {
                act(
                    put(id, json!({ "written": true })),
                    "{call} is written. Now under To mail.",
                    Some(put(id, json!({ "written": false }))),
                )
            }),
        ));
        all.push(btn(
            "Write next",
            Box::new(move || {
                act(
                    put(id, json!({ "first": true })),
                    "{call} is first in the list.",
                    None,
                )
            }),
        ));
    }
    if written {
        all.push(btn(
            "Mailed today, only this one",
            Box::new(move || {
                spawn_local(async move {
                    mail(vec![id], String::new(), "auto".into(), pg).await;
                })
            }),
        ));
        all.push(btn(
            "Not written yet",
            Box::new(move || {
                act(
                    put(id, json!({ "written": false })),
                    "{call} is back under To write.",
                    Some(put(id, json!({ "written": true }))),
                )
            }),
        ));
    }
    if (write || written) && !c.owed {
        all.push(btn(
            "Their card came",
            Box::new(move || spawn_local(came(id, call.get_value(), pg))),
        ));
    }
    if c.owed {
        all.push(btn(
            "No reply needed",
            Box::new(move || {
                act(
                    put(id, json!({ "noReply": true })),
                    "No card goes to {call}. Now under Received.",
                    Some(put(id, json!({ "noReply": false }))),
                )
            }),
        ));
    }
    if mailed {
        all.push(btn(
            "Does not direct QSL",
            Box::new(move || {
                spawn_local(set_mark(
                    call.get_value(),
                    "no".into(),
                    "No card back".into(),
                    pg.tick,
                ))
            }),
        ));
    }
    if let Some(sent) = c.sent_at.clone() {
        let day: String = sent.chars().take(10).collect();
        all.push(btn("Not mailed", Box::new(move || { let day = day.clone(); spawn_local(async move {
            let call = call.get_value();
            if confirm(ask_body(&format!("{call} was not mailed?"), &format!("The mailing date {day} and the postage go. Both stay in the station's history."), "Not mailed", true)).await {
                change(Change("POST", "unmail".into(), json!({ "ids": [id] })), format!("{call} is not mailed after all."), |_| None, pg).await;
            } }); })));
    }
    if let Some(got) = c.rcvd_at.clone() {
        let day: String = got.chars().take(10).collect();
        all.push(btn(
            "Their card did not come",
            Box::new(move || {
                let day = day.clone();
                spawn_local(async move {
                    let call = call.get_value();
                    if confirm(ask_body(
                        &format!("{call}'s card did not arrive?"),
                        &format!("The date {day} goes. It stays in the station's history."),
                        "Not received",
                        true,
                    ))
                    .await
                    {
                        change(
                            Change("POST", "not-received".into(), json!({ "cardId": id })),
                            format!("{call}'s card is marked as not received."),
                            |_| None,
                            pg,
                        )
                        .await;
                    }
                });
            }),
        ));
    }
    if write || written {
        all.push(btn(
            "Take off the list",
            Box::new(move || {
                spawn_local(async move {
                    let call = call.get_value();
                    change(
                        Change("DELETE", format!("card/{id}"), json!({})),
                        format!("{call} is off the list."),
                        |v| {
                            v.get("card")
                                .map(|c| Change("POST", "put-back".into(), json!({ "card": c })))
                        },
                        pg,
                    )
                    .await;
                })
            }),
        ));
    }
    view! { <div class="qsl-extra" id=format!("more-{id}")>
        <div class="qsl-actions">{all}</div>
        <Edit c=c open=open />
    </div> }
}

/// One card. `stage` is said when the list holds several.
#[component]
fn Item(
    c: Card,
    #[prop(optional)] stage: bool,
    /// The cards left out of the mailing, on the page that mails them.
    #[prop(optional)]
    left: Option<RwSignal<BTreeSet<i64>>>,
) -> impl IntoView {
    let pg = page();
    let id = c.id;
    let (c1, c2, c3) = (c.call.clone(), c.call.clone(), c.call.clone());
    let open = RwSignal::new(false);
    let (to, name) = stage_of(&c.state);
    let dates = [
        ("Queued", day(&c.queued_at), c.state == "write"),
        ("Written", day(&c.written_at), true),
        ("Mailed", day(&c.sent_at), true),
        ("Theirs came", day(&c.rcvd_at), true),
    ]
    .into_iter()
    .filter(|(_, d, on)| *on && !d.is_empty())
    .map(|(l, d, _)| format!("{l} {d}"))
    .chain(
        c.waiting_days
            .filter(|_| mailed_later(c.sent_at.as_deref()).is_none())
            .map(|d| format!("waiting {} {}", d, plural(d, "day", "days"))),
    )
    .chain(c.postage_cents.filter(|p| *p > 0).map(dollars))
    .collect::<Vec<_>>()
    .join(" · ");
    let extra = c.clone();
    let settled = matches!(c.state.as_str(), "answered" | "received");
    view! { <li class="qsl-row" data-row=id.to_string()>
        {left.map(|left| view! { <input type="checkbox" class="qsl-pick" aria-label=format!("Mail {c1}") prop:checked=move || !left.get().contains(&id)
            on:change=move |e| { let on = checked_of(&e); left.update(|s| { if on { s.remove(&id); } else { s.insert(id); } }); } /> })}
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" aria-label=format!("Details of {c2}") on:click=move |_| pg.station.set(Some(c2.clone()))>{c.call.clone()}</button>
                <Qrz call=c.call.clone() />
                <span>{c.name.clone()}</span><span class="ss-muted">{c.place.clone()}</span>
                {stage.then(|| view! { <span class="ss-tag ss-info">{name}</span> })}
                {c.owed.then(|| view! { <span class="ss-tag ss-good">"Their card is here"</span> })}
                {(c.state == "received" && c.no_reply).then(|| view! { <span class="ss-tag">"No reply needed"</span> })}
                {c.overdue.then(|| view! { <span class="ss-tag ss-warn">"Past the usual time"</span> })}
                {if c.route == "bureau" { Some(view! { <span class="ss-tag">"Bureau"</span> }.into_any()) } else if c.mail_to != c.call && !c.mail_to.is_empty() { Some(view! { <span class="ss-tag ss-info">"via "{c.mail_to.clone()}</span> }.into_any()) } else { None }}
                {(!settled && c.stamp == "intl").then(|| view! { <span class="ss-tag">"International stamp"</span> })}
                {c.busted.then(|| view! { <span class="ss-tag ss-warn">"Call may be wrong"</span> })}
            </div>
            <div class="ss-muted qsl-small">{dates}</div>
            <div class="ss-muted qsl-small">{c.contacts.iter().map(contact_line).collect::<Vec<_>>().join("; ")}{(!c.reason.is_empty()).then(|| format!(" · {}", c.reason))}{(!c.note.is_empty()).then(|| format!(" · {}", c.note))}</div>
            {c.away.clone().filter(|_| !settled).map(|a| view! { <div class="qsl-small qsl-warn">{a}</div> })}
        </div>
        <div class="qsl-actions">
            {match c.state.as_str() {
                "write" => Some(view! { <A to=format!("/qsl?tab=sheet&at={id}") class="ss-btn">"Write"</A> }.into_any()),
                "mailed" => Some(view! { <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| spawn_local(came(id, c3.clone(), pg))>"Their card came"</button> }.into_any()),
                "received" => Some(view! { <button type="button" class="ss-btn" on:click=move |_| { let call = c3.clone(); spawn_local(async move {
                    change(put(id, json!({ "noReply": false })), format!("{call} is under To write."), |_| Some(put(id, json!({ "noReply": true }))), pg).await; }); }>"Reply after all"</button> }.into_any()),
                _ => None,
            }}
            {stage.then(|| view! { <A to=format!("/qsl?tab={to}") class="ss-btn">"Open "{name}</A> })}
            <button type="button" class="ss-btn" aria-label=format!("More for {}", c.call) aria-expanded=move || open.get().to_string() aria-controls=format!("more-{id}") on:click=move |_| open.update(|o| *o = !*o)>"More"</button>
        </div>
        {move || open.get().then(|| view! { <More c=extra.clone() open=open /> })}
    </li> }
}

/// Cards as rows. A row is made again only when its own card changed, so nothing else on the page is lost to a change.
#[component]
fn Rows(
    #[prop(into)] list: Signal<Vec<Card>>,
    #[prop(optional)] stage: bool,
    #[prop(optional)] left: Option<RwSignal<BTreeSet<i64>>>,
) -> impl IntoView {
    let pg = page();
    let shown = RwSignal::new(60usize);
    Effect::new(move |_| {
        list.with(|_| ());
        pg.refocus();
    });
    let rows = move || -> Vec<Card> { list.get().into_iter().take(shown.get()).collect() };
    let row = move |c: Card| match left {
        Some(left) => view! { <Item c=c left=left /> }.into_any(),
        None => view! { <Item c=c stage=stage /> }.into_any(),
    };
    view! {
        <ul class="qsl-list"><For each=rows key=|c| format!("{c:?}") children=row /></ul>
        {move || { let more = list.get().len().saturating_sub(shown.get()); (more > 0).then(|| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| shown.update(|s| *s += 100)>"Show more ("{more}" left)"</button> }) }}
    }
}

/// The cards the page holds, or that they are not there yet.
fn cards(pg: Page) -> (Signal<Vec<Card>>, impl IntoView) {
    let list = Memo::new(move |_| pg.cards.state.get().data.unwrap_or_default());
    let state = Memo::new(move |_| {
        let s = pg.cards.state.get();
        (s.data.is_some(), s.error, s.stale.is_some())
    });
    let note = move || {
        match state.get() {
        (false, Some(e), _) => {
            view! { <Failed error=e retry=pg.cards.reloader() /> }.into_any()
        }
        (false, None, _) => view! { <Loading /> }.into_any(),
        (true, _, true) => view! { <div class="ss-banner ss-warn" role="status"><p>"Not refreshed just now, so this may be out of date."</p><button type="button" class="ss-btn ss-btn-sm" on:click=move |_| pg.cards.reload()>"Try again"</button></div> }.into_any(),
        _ => ().into_any(),
    }
    };
    (list.into(), note)
}

fn ready(pg: Page) -> Memo<bool> {
    Memo::new(move |_| pg.cards.state.with(|s| s.data.is_some()))
}

#[component]
fn Panel(
    title: &'static str,
    #[prop(into)] n: Signal<usize>,
    #[prop(into)] empty: String,
    children: ChildrenFn,
    #[prop(optional, into)] actions: ViewFn,
) -> impl IntoView {
    let ok = ready(page());
    let empty = StoredValue::new(empty);
    let children = StoredValue::new(children);
    let some = Memo::new(move |_| n.get() > 0);
    view! { <section class="ss-panel qsl-panel" aria-label=title>
        <div class="qsl-head"><h2 tabindex="-1">{title}</h2><span class="ss-muted">{move || ok.get().then(|| n.get())}</span>{actions.run()}</div>
        {move || (ok.get() && !some.get()).then(|| view! { <div class="ss-empty">{empty.get_value()}</div> })}
        {move || some.get().then(|| children.with_value(|c| c()))}
    </section> }
}

#[component]
pub fn ToWrite() -> impl IntoView {
    let (all, note) = cards(page());
    let list = Memo::new(move |_| {
        all.get()
            .into_iter()
            .filter(|c| c.state == "write")
            .collect::<Vec<_>>()
    });
    let n = Memo::new(move |_| list.get().len());
    view! {
        {note}
        <Panel title="To write" n=n empty="No card waits to be written. Choose stations under QSOs."
            actions=move || (n.get() > 0).then(|| view! { <A to="/qsl?tab=sheet" class="ss-btn ss-btn-primary">{move || match n.get() { 1 => "Write it".to_string(), n => format!("Write all {n}") }}</A> })>
            <p class="ss-muted qsl-small">"In the order the copy sheet shows them. A written card moves on to To mail."</p>
            <Rows list=list />
        </Panel>
    }
}

#[component]
pub fn ToMail() -> impl IntoView {
    let pg = page();
    let (all, note) = cards(pg);
    let list = Memo::new(move |_| {
        all.get()
            .into_iter()
            .filter(|c| c.state == "written")
            .collect::<Vec<_>>()
    });
    let n = Memo::new(move |_| list.get().len());
    // every written card is mailed unless its tick is taken off
    let left = RwSignal::new(BTreeSet::<i64>::new());
    let ids = Memo::new(move |_| {
        let left = left.get();
        list.get()
            .iter()
            .map(|c| c.id)
            .filter(|id| !left.contains(id))
            .collect::<Vec<_>>()
    });
    let at = RwSignal::new(local_today());
    let stamp = RwSignal::new("auto".to_string());
    let busy = RwSignal::new(false);
    let go = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let (i, a, s) = (
            ids.get_untracked(),
            at.get_untracked(),
            stamp.get_untracked(),
        );
        spawn_local(async move {
            if mail(i, a, s, pg).await {
                left.try_set(BTreeSet::new());
                at.try_set(local_today());
                stamp.try_set("auto".into());
            }
            busy.try_set(false);
        });
    };
    view! {
        {note}
        <Panel title="To mail" n=n empty="No written card waits for the mail. Cards come here from To write.">
            <div class="qsl-bar" role="group" aria-label="Mail the ticked cards">
                <label class="qsl-field"><span class="ss-label">"Mailed on"</span><input class="ss-input" type="date" prop:value=move || at.get() on:change=move |e| { at.try_set(value_of(&e)); } /></label>
                <label class="qsl-field"><span class="ss-label">"Stamp"</span><select class="ss-input" prop:value=move || stamp.get() on:change=move |e| { stamp.try_set(value_of(&e)); }><option value="auto">"Each card's own"</option><option value="us">"US postcard on all"</option><option value="intl">"International on all"</option></select></label>
                <button type="button" class="ss-btn ss-btn-primary" disabled=move || busy.get() || ids.get().is_empty() on:click=go>{move || match ids.get().len() { 0 => "Nothing ticked".to_string(), k => format!("Mark {k} mailed") }}</button>
                {move || { let i = ids.get(); (!i.is_empty()).then(|| view! {
                    <a class="ss-btn" href=api::qsl::labels_url(&i, "address") target="_blank" rel="noreferrer">"Address labels"</a>
                    <a class="ss-btn" href=api::qsl::labels_url(&i, "qso") target="_blank" rel="noreferrer">"QSO labels"</a>
                }) }}
            </div>
            <Rows list=list left=left />
        </Panel>
    }
}

#[component]
pub fn WaitingTab() -> impl IntoView {
    let (all, note) = cards(page());
    let of = move |late: bool| {
        Memo::new(move |_| {
            all.get()
                .into_iter()
                .filter(|c| c.state == "mailed" && c.overdue == late)
                .collect::<Vec<_>>()
        })
    };
    let (late, rest) = (of(true), of(false));
    let n = Memo::new(move |_| late.get().len());
    let m = Memo::new(move |_| rest.get().len());
    view! {
        {note}
        {move || (n.get() > 0).then(|| view! { <Panel title="Past the usual time" n=n empty="">
            <p class="ss-muted qsl-small">"No card back in the time theirs usually take. Nothing changes until you say so: under More you can mark a station that does not send cards."</p>
            <Rows list=late />
        </Panel> })}
        <Panel title="Waiting for their card" n=m empty="No card is on its way to a reply.">
            <Rows list=rest />
        </Panel>
    }
}

#[component]
pub fn ReceivedTab() -> impl IntoView {
    let (all, note) = cards(page());
    let list = Memo::new(move |_| {
        all.get()
            .into_iter()
            .filter(|c| matches!(c.state.as_str(), "answered" | "received"))
            .collect::<Vec<_>>()
    });
    let n = Memo::new(move |_| list.get().len());
    view! {
        {note}
        <Panel title="Received" n=n empty="No card has come back yet. When one does, press A card arrived."
            actions=move || view! { <A to="/qsl?tab=cards" class="ss-btn">"Pictures"</A> }>
            <Rows list=list />
        </Panel>
    }
}

/// Every stage at once, by call, name, place or manager.
#[component]
pub fn Found(#[prop(into)] text: Signal<String>) -> impl IntoView {
    let pg = page();
    let (all, note) = cards(pg);
    let list = Memo::new(move |_| {
        let t = text.get().trim().to_uppercase();
        all.get()
            .into_iter()
            .filter(|c| {
                [&c.call, &c.name, &c.place, &c.mail_to]
                    .iter()
                    .any(|x| x.to_uppercase().contains(&t))
            })
            .collect::<Vec<_>>()
    });
    let n = Memo::new(move |_| list.get().len());
    view! {
        {note}
        <Panel title="Found" n=n empty="No card here.">
            <Rows list=list stage=true />
        </Panel>
        {move || { let t = text.get().trim().to_uppercase(); let call = t.len() > 2 && t.chars().any(|c| c.is_ascii_digit()) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '/');
            call.then(|| { let c = t.clone(); view! { <p><button type="button" class="ss-btn" on:click=move |_| pg.station.set(Some(c.clone()))>"Everything about "{t}</button></p> } }) }}
    }
}

/// A card is in the mail: whose is it, and for which contact.
#[component]
pub fn ArrivedDialog(call: String) -> impl IntoView {
    let pg = page();
    let typed = RwSignal::new(call.clone());
    let asked = RwSignal::new(call);
    let at = RwSignal::new(local_today());
    let no_reply = RwSignal::new(false);
    // what their card names, as ticked; another station is another card
    let named = RwSignal::new(BTreeSet::<i64>::new());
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
    let dlg = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = dlg.get()
            && !d.open()
        {
            let _ = d.show_modal();
        }
    });
    let shut = move || {
        if let Some(d) = dlg.get_untracked() {
            d.close();
        }
    };
    let take = move |call: String| {
        let mut day = at.get_untracked();
        if day == local_today() {
            day.clear();
        }
        let ids: Vec<i64> = named.get_untracked().into_iter().collect();
        let b = json!({ "qsoIds": ids, "at": day, "noReply": no_reply.get_untracked() });
        spawn_local(async move {
            let done = change(
                Change("POST", "received".into(), b),
                format!("{call}'s card is in."),
                |v| {
                    let id = v["card"]["id"].as_i64()?;
                    let all = v["cardIds"].clone();
                    Some(Change(
                        "POST",
                        "not-received".into(),
                        json!({ "cardId": id, "cardIds": all }),
                    ))
                },
                pg,
            )
            .await;
            if done.is_some() {
                shut();
            }
        });
    };
    view! { <dialog node_ref=dlg class="ss-dialog qsl-dialog" aria-label="A card arrived" on:keydown=|e| e.stop_propagation() on:close=move |_| { pg.arrived.try_set(None); }>
        <div class="qsl-head"><h2>"A card arrived"</h2><button type="button" class="ss-btn" on:click=move |_| shut()>"Close"</button></div>
        <form class="qsl-filters" on:submit=move |e| { e.prevent_default(); named.set(BTreeSet::new()); asked.set(typed.get_untracked().trim().to_uppercase()); }>
            <label class="qsl-field"><span class="ss-label">"Callsign on the card"</span><input class="ss-input m" autocapitalize="characters" autocomplete="off" prop:value=move || typed.get() on:input=move |e| { typed.try_set(value_of(&e).to_uppercase()); } /></label>
            <button type="submit" class="ss-btn ss-btn-primary">"Find"</button>
            <label class="qsl-field"><span class="ss-label">"Arrived on"</span><input class="ss-input" type="date" prop:value=move || at.get() on:change=move |e| { at.try_set(value_of(&e)); } /></label>
        </form>
        {move || (!asked.get().is_empty()).then(|| render(station, move |s| {
            if s.all_contacts.is_empty() { return view! { <p class="ss-muted">"No contact with that call in the log."</p> }.into_any(); }
            let call = s.row.call.clone();
            let on = |state: &str| -> BTreeSet<i64> { s.cards.iter().filter(|c| c.state == state).flat_map(|c| c.contacts.iter().map(|x| x.id)).collect() };
            let (waiting, open, answered) = (on("mailed"), &on("write") | &on("written"), &on("answered") | &on("received"));
            let sent = !waiting.is_empty() || !answered.is_empty();
            let mut list = s.all_contacts.clone();
            // the contacts on the card he mailed come first: theirs is most likely for one of those
            list.sort_by_key(|c| (!waiting.contains(&c.id), !open.contains(&c.id)));
            view! {
                <p>{[s.row.name.clone(), s.row.place.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")}</p>
                <p class="ss-muted">"Tick every contact their card shows, after checking date, time, band, mode and report. Only those count as confirmed by it."</p>
                {(!sent).then(|| view! { <label class="ss-check"><input type="checkbox" prop:checked=move || no_reply.get() on:change=move |e| { no_reply.try_set(checked_of(&e)); } />"No card goes back to them"</label> })}
                <ul class="qsl-list">{list.into_iter().take(40).map(|c| { let id = c.id; let tag = if waiting.contains(&id) { Some("On the card you mailed") } else if open.contains(&id) { Some("On your card to go") } else if answered.contains(&id) { Some("Their card is already in") } else { None };
                    let report = [c.rst_rcvd.clone().map(|r| format!("your report {r}")), c.rst_sent.clone().map(|r| format!("theirs {r}"))].into_iter().flatten().collect::<Vec<_>>().join(", ");
                    view! { <li class="qsl-row">
                    <div class="qsl-main"><label class="ss-check"><input type="checkbox" prop:checked=move || named.get().contains(&id) on:change=move |e| { let on = checked_of(&e); named.try_update(|n| if on { n.insert(id); } else { n.remove(&id); }); } /><span class="m">{contact_line(&c)}</span></label>
                        <div class="qsl-line">{(!report.is_empty()).then(|| view! { <span class="ss-muted">{report}</span> })}{tag.map(|t| view! { <span class="ss-tag ss-info">{t}</span> })}</div></div>
                </li> } }).collect_view()}</ul>
                <div class="qsl-actions"><button type="button" class="ss-btn ss-btn-primary" disabled=move || named.get().is_empty() on:click={ let call = call.clone(); move |_| take(call.clone()) }>{move || match named.get().len() { 0 => "Their card names these".to_string(), 1 => "Their card names this 1 contact".to_string(), n => format!("Their card names these {n} contacts") }}</button></div>
            }.into_any()
        }))}
    </dialog> }
}
