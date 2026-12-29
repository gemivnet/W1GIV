//! Check these: stations that may not send cards, cards unanswered past the limit, addresses that differ. Nothing is
//! decided without a press. Below, every mark with its date and reason.
use super::mark::{MarkButtons, set_mark};
use super::shared::*;
use crate::api::qsl_desk::{self, MarkRow, Row};
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use std::{future::Future, pin::Pin, rc::Rc};

fn reason(r: &str) -> &'static str {
    match r {
        "overdue" => "No card back within the usual time",
        "moved" => "The address differs between sources",
        _ => "What they wrote suggests no cards",
    }
}

async fn later(call: String, pg: Page) {
    match qsl_desk::put_("snooze", &json!({ "call": call, "kind": "ask" })).await {
        Err(e) => say(e.message, Tone::Bad),
        Ok(_) => {
            pg.changed();
            let back = json!({ "call": call, "kind": "ask", "off": true });
            say_undo(
                format!("Asking about {call} again in 30 days."),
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

#[component]
fn Ask_(r: Row) -> impl IntoView {
    let pg = page();
    let done = pg.tick;
    let (c0, c1, c2, c3) = (
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
    );
    let why: Vec<&str> = r.reasons.iter().map(|x| reason(x)).collect();
    let why = why.join(". ");
    let note = why.clone();
    view! { <li class="qsl-row">
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" on:click=move |_| pg.station.set(Some(c0.clone()))>{r.call.clone()}</button>
                <Qrz call=r.call.clone() />
                <span>{r.name.clone()}</span><span class="ss-muted">{r.place.clone()}</span>
                <Verdict id=r.verdict.clone() label=r.verdict_label.clone() />
            </div>
            <div class="qsl-want">{why}</div>
            {r.moved.clone().map(|m| view! { <div>{m}</div> })}
            <Why list=r.evidence.clone() />
        </div>
        <div class="qsl-actions">
            <button type="button" class="ss-btn" on:click=move |_| spawn_local(set_mark(c1.clone(), "no", note.clone(), done))>"Does not direct QSL"</button>
            <button type="button" class="ss-btn" on:click=move |_| spawn_local(set_mark(c2.clone(), "yes", String::new(), done))>"They do reply"</button>
            <button type="button" class="ss-btn" on:click=move |_| spawn_local(later(c3.clone(), pg))>"Ask me later"</button>
        </div>
    </li> }
}

#[component]
fn MarkItem(m: MarkRow) -> impl IntoView {
    let pg = page();
    let done = pg.tick;
    let reason = RwSignal::new(m.reason.clone());
    let (c0, c1, c2) = (m.call.clone(), m.call.clone(), m.call.clone());
    let (mark, kept, date) = (m.mark.clone(), m.reason.clone(), m.date.clone());
    let save = move || {
        let r = reason.get_untracked();
        if r == kept {
            return;
        }
        let b = json!({ "call": c1, "mark": mark, "reason": r, "date": format!("{date}T12:00:00.000Z") });
        spawn_local(async move {
            match qsl_desk::put_("mark", &b).await {
                Ok(_) => {
                    say("Reason saved.", Tone::Ok);
                    pg.changed();
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    view! { <li class="qsl-row">
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" on:click=move |_| pg.station.set(Some(c0.clone()))>{m.call.clone()}</button>
                <Qrz call=m.call.clone() />
                <span>{m.name.clone()}</span>
                <span class=if m.mark == "no" { "ss-tag ss-bad" } else { "ss-tag ss-good" }>{if m.mark == "no" { "Does not direct QSL" } else { "Does direct QSL" }}</span>
                <span class="ss-muted m">{m.date.clone()}</span>
            </div>
            <label class="qsl-field"><span class="ss-label">"Reason"</span>
                <input class="ss-input" maxlength="200" prop:value=move || reason.get() on:input=move |e| reason.set(value_of(&e)) on:change=move |_| save() /></label>
        </div>
        <MarkButtons call=c2 mark=m.mark.clone() done=done reason=m.reason.clone() />
    </li> }
}

#[component]
pub fn CheckTab() -> impl IntoView {
    let pg = page();
    let asks = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Vec<Row>>("check")
    });
    let marks = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Vec<MarkRow>>("marks")
    });
    let q = RwSignal::new(String::new());
    let shown = RwSignal::new(30usize);
    view! {
        <section class="ss-panel qsl-panel" aria-label="Check these">
            <div class="qsl-head"><h2>"Check these"</h2></div>
            {render(asks, move |d| {
                let n = d.len();
                if n == 0 { return view! { <div class="ss-empty">"Nothing to check. Stations that may not send cards, cards with no answer and changed addresses show here."</div> }.into_any(); }
                view! { <ul class="qsl-list">{move || d.iter().take(shown.get()).cloned().map(|r| view! { <Ask_ r=r /> }).collect_view()}</ul>
                    {move || (shown.get() < n).then(|| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| shown.update(|s| *s += 60)>"Show more"</button> })} }.into_any()
            })}
        </section>
        <section class="ss-panel qsl-panel" aria-label="Your marks">
            <div class="qsl-head"><h2>"Your marks"</h2>
                <input class="ss-input" type="search" aria-label="Search your marks" placeholder="Call, name or reason" on:input=move |e| q.set(value_of(&e).to_uppercase()) /></div>
            {render(marks, move |d| {
                if d.is_empty() { return view! { <div class="ss-empty">"No marks yet. Only you set them."</div> }.into_any(); }
                view! { <ul class="qsl-list">{move || { let w = q.get(); d.iter().filter(|m| w.is_empty() || [&m.call, &m.name, &m.reason].iter().any(|x| x.to_uppercase().contains(&w))).cloned().map(|m| view! { <MarkItem m=m /> }).collect_view() }}</ul> }.into_any()
            })}
        </section>
    }
}
